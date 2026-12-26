use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Days, NaiveDate};
use glaze_calc::{currency, eval_raw};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, time::Duration};
use windows::{Win32::Globalization::*, core::PCWSTR};

fn region(field: u32) -> String {
    let mut value = [0u16; 32];
    // SAFETY: null chooses the user's region and the buffer is valid for its reported length.
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), field, Some(&mut value)) };
    String::from_utf16_lossy(&value[..(n.max(1) - 1) as usize])
}

#[derive(Clone)]
pub struct Format {
    pub decimal: String,
    pub(crate) group: String,
    pub(crate) sizes: Vec<usize>,
}
impl Default for Format {
    fn default() -> Self {
        Self {
            decimal: region(LOCALE_SDECIMAL),
            group: region(LOCALE_STHOUSAND),
            sizes: region(LOCALE_SGROUPING)
                .split(';')
                .filter_map(|n| n.parse().ok())
                .collect(),
        }
    }
}
impl Format {
    pub fn normalize(&self, s: &str) -> String {
        let mut out = String::new();
        let s: String = s
            .trim()
            .trim_end_matches('=')
            .replace(['−', '–'], "-")
            .replace('×', "*")
            .replace('÷', "/")
            .replace('π', "pi")
            .replace('٫', if self.group == "." { "," } else { "." })
            .replace('٪', "%")
            .replace(['٬', '\u{a0}', '\u{202f}'], "")
            .chars()
            .map(|c| match c {
                '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
                '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
                _ => c,
            })
            .collect();
        let mut tail = s.as_str();
        while let Some(c) = tail.chars().next() {
            if !c.is_ascii_digit() && !matches!(c, '.' | ',') {
                out.push(c);
                tail = &tail[c.len_utf8()..];
                continue;
            }
            let end = tail
                .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | ',' | '_'))
                .unwrap_or(tail.len());
            let num = &tail[..end];
            tail = &tail[end..];
            let decimal = num.rfind(['.', ',']).filter(|&i| {
                let sep = &num[i..i + 1];
                if num[..i].contains(sep) {
                    return false;
                }
                num[..i].contains(['.', ','])
                    || sep != self.group
                    || num.len() - i != 4
                    || !(1..=3).contains(&i)
                    || &num[..i] == "0"
            });
            let integer = &num[..decimal.unwrap_or(num.len())];
            let groups = integer.rsplit(['.', ',']).collect::<Vec<_>>();
            if groups.len() > 1
                && (groups.last().is_none_or(|g| g.is_empty())
                    || groups[..groups.len() - 1].iter().enumerate().any(|(i, g)| {
                        g.len() != 3 && !(i > 0 && g.len() == 2 && self.sizes.contains(&2))
                    }))
            {
                return String::new();
            }
            for (i, c) in num.char_indices() {
                if c.is_ascii_digit() {
                    out.push(c)
                } else if Some(i) == decimal {
                    out.push('.')
                }
            }
        }
        out
    }

    pub fn show(&self, number: &str) -> String {
        let (whole, frac) = number.split_once('.').unwrap_or((number, ""));
        let digits = whole.trim_start_matches('-');
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return number.to_owned();
        }
        let mut parts = vec![];
        let mut rest = digits;
        let mut width = 0;
        for &next in self.sizes.iter().chain(std::iter::repeat(&0)) {
            if next > 0 {
                width = next
            }
            if width == 0 || rest.len() <= width {
                break;
            }
            let (a, b) = rest.split_at(rest.len() - width);
            parts.push(b);
            rest = a;
        }
        parts.push(rest);
        parts.reverse();
        let mut shown = parts.join(&self.group);
        if whole.starts_with('-') {
            shown.insert(0, '-')
        }
        if !frac.is_empty() {
            shown.push_str(&self.decimal);
            shown.push_str(frac)
        }
        shown
    }
}

// Coefficient and decimal scale. Only leave decimal arithmetic for functions or a
// non-terminating quotient. Intermediate addition and subtraction never round.
#[derive(Clone, Copy)]
struct Decimal(i128, u32);
impl Decimal {
    fn scale(self, n: u32) -> Option<i128> {
        self.0.checked_mul(10i128.checked_pow(n - self.1)?)
    }
    fn clean(mut self) -> Self {
        while self.1 > 0 && self.0 % 10 == 0 {
            self.0 /= 10;
            self.1 -= 1
        }
        self
    }
    fn string(self) -> String {
        let Self(n, s) = self.clean();
        if s == 0 {
            return n.to_string();
        }
        let mut t = format!("{:0width$}", n.unsigned_abs(), width = s as usize + 1);
        t.insert(t.len() - s as usize, '.');
        if n < 0 {
            t.insert(0, '-')
        }
        t
    }
    fn op(self, op: u8, rhs: Self) -> Option<Self> {
        if op == b'*' {
            return Some(Self(self.0.checked_mul(rhs.0)?, self.1 + rhs.1).clean());
        }
        let scale = self.1.max(rhs.1);
        let (mut a, b) = (self.scale(scale)?, rhs.scale(scale)?);
        match op {
            b'+' => Some(Self(a.checked_add(b)?, scale)),
            b'-' => Some(Self(a.checked_sub(b)?, scale)),
            b'/' => {
                for s in 0..=32 {
                    if a.checked_rem(b)? == 0 {
                        return Some(Self(a.checked_div(b)?, s));
                    }
                    a = a.checked_mul(10)?;
                }
                None
            }
            _ => None,
        }
    }
}

fn exact(input: &str) -> Result<Option<String>> {
    fn parse(s: &mut &str, min: u8) -> Result<Option<Decimal>> {
        let neg = s.starts_with('-');
        if neg || s.starts_with('+') {
            *s = &s[1..]
        }
        let mut n = if let Some(inner) = s.strip_prefix('(') {
            *s = inner;
            let Some(n) = parse(s, 0)? else {
                return Ok(None);
            };
            let Some(end) = s.strip_prefix(')') else {
                return Ok(None);
            };
            *s = end;
            n
        } else {
            let i = s
                .find(|c: char| !c.is_ascii_digit() && c != '.')
                .unwrap_or(s.len());
            let t = &s[..i];
            let Ok(n) = t.replace('.', "").parse::<i128>() else {
                return Ok(None);
            };
            *s = &s[i..];
            Decimal(n, t.split_once('.').map_or(0, |(_, p)| p.len() as u32))
        };
        if neg {
            let Some(v) = n.0.checked_neg() else {
                return Ok(None);
            };
            n.0 = v
        }
        while let Some(&op) = s.as_bytes().first() {
            let prec = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                _ => break,
            };
            if prec < min {
                break;
            }
            *s = &s[1..];
            let Some(mut b) = parse(s, prec + 1)? else {
                return Ok(None);
            };
            if let Some(end) = s.strip_prefix('%') {
                if end.starts_with(|c: char| c.is_ascii_digit()) {
                    return Ok(None);
                }
                *s = end;
                b.1 += 2;
                if prec == 1 {
                    let Some(part) = n.op(b'*', b) else {
                        return Ok(None);
                    };
                    b = part
                }
            }
            ensure!(op != b'/' || b.0 != 0, "Cannot divide by zero");
            let Some(result) = n.op(op, b) else {
                return Ok(None);
            };
            n = result.clean()
        }
        Ok(Some(n))
    }
    let clean = input.replace(' ', "");
    let mut rest = clean.as_str();
    let Some(mut n) = parse(&mut rest, 0)? else {
        return Ok(None);
    };
    if rest == "%" {
        n.1 += 2
    } else if !rest.is_empty() {
        return Ok(None);
    }
    Ok(Some(n.string()))
}

fn precise(value: f64) -> String {
    if value == 0. {
        return "0".into();
    }
    let places = (13 - value.abs().log10().floor() as i32).clamp(0, 320) as usize;
    let s = format!("{value:.places$}");
    if places > 0 {
        s.trim_end_matches('0').trim_end_matches('.').into()
    } else {
        s
    }
}

#[derive(Deserialize, Serialize)]
pub struct Rates {
    rates: HashMap<String, f64>,
    #[serde(default)]
    time_last_update_unix: Option<i64>,
}
impl Rates {
    pub fn date(&self) -> String {
        self.time_last_update_unix
            .and_then(|s| DateTime::from_timestamp(s, 0))
            .map(|d| d.date_naive().to_string())
            .unwrap_or_else(|| "Date unavailable".into())
    }
    pub fn load(refresh: bool) -> Result<Self> {
        let path = glaze_bars::files::local("rates.json")?;
        let cache = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok());
        if !refresh
            && cache
                .as_ref()
                .is_some_and(|r| r.time_last_update_unix.is_some())
            && path
                .metadata()?
                .modified()?
                .elapsed()
                .is_ok_and(|age| age < Duration::from_secs(43200))
        {
            return cache.context("Rates unavailable");
        }
        let fresh: Result<Self, String> =
            glaze_plugin_weather::http::Http::new(Duration::from_secs(8))
                .get("https://open.er-api.com/v6/latest/USD")
                .json();
        if let Ok(table) = fresh
            && table.rates.len() > 20
        {
            let _ = glaze_bars::files::write_atomic(&path, &serde_json::to_vec(&table)?);
            return Ok(table);
        }
        cache.context("Connect to get exchange rates")
    }
}

pub fn money(s: &str) -> Option<currency::Asked> {
    let mut q = currency::asked(s.trim_start_matches('-'), || {
        Some(region(LOCALE_SINTLSYMBOL))
    })?;
    if s.starts_with('-') {
        q.amount = -q.amount
    }
    Some(q)
}

pub struct Answer {
    pub number: String,
    pub unit: String,
}
impl Answer {
    pub fn show(&self, f: &Format) -> String {
        format!("{}{}", f.show(&self.number), self.unit)
    }
}
pub fn evaluate(s: &str, rates: Option<&Rates>) -> Result<Answer> {
    ensure!(s.len() <= 256, "Shorten the expression");
    let plain = |number: String| {
        Ok(Answer {
            number,
            unit: String::new(),
        })
    };
    if let Some(a) = glaze_calc::units(s) {
        return Ok(Answer {
            number: a.copy,
            unit: a
                .value
                .find(' ')
                .map_or(String::new(), |i| a.value[i..].into()),
        });
    }
    if let Some(q) = money(s) {
        let rates = &rates.context("Waiting for exchange rates")?.rates;
        let rate = |code: &str| {
            rates
                .get(code)
                .copied()
                .filter(|v| *v > 0.)
                .context("Rate unavailable")
        };
        let v = q.amount / rate(&q.from)? * rate(&q.to)?;
        return Ok(Answer {
            number: format!("{v:.2}"),
            unit: format!(" {}", q.to),
        });
    }
    let lower = s.to_ascii_lowercase();
    for sep in ["% of ", " percent of ", "% off ", " percent off "] {
        if let Some((a, b)) = lower.split_once(sep) {
            let share = format!("({a})*({b})/100");
            let expr = if sep.contains("off") {
                format!("({b})-({share})")
            } else {
                share
            };
            if let Some(n) = exact(&expr)? {
                return plain(n);
            }
        }
    }
    if let Some(n) = exact(s)? {
        return plain(n);
    }
    if let Some(n) = eval_raw(s) {
        return plain(precise(n));
    }
    if let Some(a) = glaze_calc::number(s) {
        let unit = if a.value.ends_with('%') { "%" } else { "" };
        return Ok(Answer {
            number: a.copy,
            unit: unit.into(),
        });
    }
    bail!("Check the expression")
}

pub fn calculate(expression: &str) -> Result<String> {
    let f = Format::default();
    let s = f.normalize(expression);
    let rates = money(&s).map(|_| Rates::load(false)).transpose()?;
    let mut answer = evaluate(&s, rates.as_ref())?.show(&f);
    if let Some(r) = rates {
        answer.push_str(&format!(" · Exchange Rate API · {}", r.date()))
    }
    Ok(answer)
}

pub fn date(s: &str) -> Result<String> {
    let mut tokens = s.split_whitespace();
    let read = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").context("Use YYYY-MM-DD");
    let start = read(tokens.next().unwrap_or(""))?;
    let op = tokens.next().unwrap_or("");
    let value = tokens.next().unwrap_or("");
    ensure!(tokens.next().is_none(), "Check the dates");
    if op == "to" {
        let days = (read(value)? - start).num_days().abs();
        return Ok(format!("{days} day{}", if days == 1 { "" } else { "s" }));
    }
    let days = Days::new(value.parse().context("Enter a number of days")?);
    Ok(match op {
        "+" => start.checked_add_days(days),
        "-" => start.checked_sub_days(days),
        _ => None,
    }
    .context("Check the date and days")?
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_and_percent() {
        let n = |s| evaluate(s, None).unwrap().number;
        assert_eq!(n("0.1 + 0.2"), "0.3");
        assert_eq!(n("9007199254740993.01 - 9007199254740993"), "0.01");
        assert_eq!(n("80 + 12%"), "89.6");
        assert_eq!(n("200-10%-10%"), "162");
        assert_eq!(n("12% of 80"), "9.6");
        assert_eq!(n("0.0001% of 10"), "0.00001");
        assert_eq!(n("20% off 90"), "72");
        assert_eq!(n("2^10"), "1024");
        assert_eq!(n("15 km in miles"), "9.3206");
        assert_eq!(n("sqrt(2)"), "1.4142135623731");
        assert_eq!(
            evaluate("1/(2-2)", None).err().unwrap().to_string(),
            "Cannot divide by zero"
        );
    }
    #[test]
    fn regional_roundtrip() {
        let f = Format {
            decimal: ",".into(),
            group: ".".into(),
            sizes: vec![3, 0],
        };
        assert_eq!(f.show("-1234567.89"), "-1.234.567,89");
        assert_eq!(f.normalize("1,234.56 + 1.234,56"), "1234.56 + 1234.56");
        assert_eq!(f.normalize("0.125 × 0,5"), "0.125 * 0.5");
        assert_eq!(f.normalize("٢٫٥ + ١"), "2.5 + 1");
        assert_eq!(f.normalize("١٫٢٣٤ + ٢٥٪"), "1.234 + 25%");
        assert!(evaluate(&f.normalize("1.2.3"), None).is_err());
    }
    #[test]
    fn leap_days() {
        assert_eq!(date("2024-02-28 + 1").unwrap(), "2024-02-29");
        assert_eq!(date("2024-03-01 to 2024-02-28").unwrap(), "2 days");
    }
}
