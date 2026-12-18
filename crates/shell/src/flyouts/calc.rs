//! Instant calculator and unit converter for the launcher: evaluates arithmetic expressions
//! (`2 + 2 * 5`, `(144 / 12) + 3.5`, `15% of 240`, `2^10`, `sqrt(144)`) and common unit
//! conversions (`100 km to mi`, `72 f in c`, `5 kg to lb`, `256 mb to gb`, `6 ft to cm`,
//! `3 h to min`) in microseconds with no external dependencies.

/// A computed answer shown at the top of the launcher's results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// Formatted answer ready to display and copy (`"12"`, `"62.14 mi"`, `"22.22 °C"`).
    pub value: String,
    /// Exact text copied to the clipboard when chosen (`"12"`, `"62.14"`, `"22.22"`).
    pub copy: String,
    /// Short description of what was evaluated (`"= 2 + 2 * 5"`, `"100 km → mi"`).
    pub detail: String,
}

/// Evaluates `query` as a unit conversion or arithmetic expression, returning `None` for plain
/// numbers or ordinary app searches.
pub fn evaluate(query: &str) -> Option<Answer> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
        return None;
    }
    if let Some(converted) = convert_units(trimmed) {
        return Some(converted);
    }
    eval_math(trimmed)
}

// ---- Unit conversions --------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dimension {
    Length,
    Mass,
    Data,
    Time,
    Speed,
    Temperature,
}

#[derive(Debug, Clone, Copy)]
struct Unit {
    dim: Dimension,
    /// Display symbol (`"km"`, `"mi"`, `"°C"`).
    symbol: &'static str,
    /// Factor to the dimension's base unit (ignored for temperature).
    to_base: f64,
}

fn parse_unit(raw: &str) -> Option<Unit> {
    let u = raw.trim().to_ascii_lowercase();
    let u = u.strip_prefix('°').unwrap_or(&u);
    Some(match u {
        // Length (base: meter)
        "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => Unit { dim: Dimension::Length, symbol: "mm", to_base: 0.001 },
        "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => Unit { dim: Dimension::Length, symbol: "cm", to_base: 0.01 },
        "m" | "meter" | "meters" | "metre" | "metres" => Unit { dim: Dimension::Length, symbol: "m", to_base: 1.0 },
        "km" | "kilometer" | "kilometers" | "kilometre" | "kilometres" => Unit { dim: Dimension::Length, symbol: "km", to_base: 1000.0 },
        "in" | "inch" | "inches" => Unit { dim: Dimension::Length, symbol: "in", to_base: 0.0254 },
        "ft" | "foot" | "feet" => Unit { dim: Dimension::Length, symbol: "ft", to_base: 0.3048 },
        "yd" | "yard" | "yards" => Unit { dim: Dimension::Length, symbol: "yd", to_base: 0.9144 },
        "mi" | "mile" | "miles" => Unit { dim: Dimension::Length, symbol: "mi", to_base: 1609.344 },
        // Mass (base: kilogram)
        "mg" | "milligram" | "milligrams" => Unit { dim: Dimension::Mass, symbol: "mg", to_base: 1e-6 },
        "g" | "gram" | "grams" => Unit { dim: Dimension::Mass, symbol: "g", to_base: 0.001 },
        "kg" | "kilogram" | "kilograms" => Unit { dim: Dimension::Mass, symbol: "kg", to_base: 1.0 },
        "oz" | "ounce" | "ounces" => Unit { dim: Dimension::Mass, symbol: "oz", to_base: 0.028349523125 },
        "lb" | "lbs" | "pound" | "pounds" => Unit { dim: Dimension::Mass, symbol: "lb", to_base: 0.45359237 },
        // Data (base: byte, IEC binary powers for KiB/MiB/GiB/TiB and decimal SI for KB/MB/GB/TB)
        "b" | "byte" | "bytes" => Unit { dim: Dimension::Data, symbol: "B", to_base: 1.0 },
        "kb" => Unit { dim: Dimension::Data, symbol: "KB", to_base: 1_000.0 },
        "mb" => Unit { dim: Dimension::Data, symbol: "MB", to_base: 1_000_000.0 },
        "gb" => Unit { dim: Dimension::Data, symbol: "GB", to_base: 1_000_000_000.0 },
        "tb" => Unit { dim: Dimension::Data, symbol: "TB", to_base: 1_000_000_000_000.0 },
        "kib" => Unit { dim: Dimension::Data, symbol: "KiB", to_base: 1024.0 },
        "mib" => Unit { dim: Dimension::Data, symbol: "MiB", to_base: 1_048_576.0 },
        "gib" => Unit { dim: Dimension::Data, symbol: "GiB", to_base: 1_073_741_824.0 },
        "tib" => Unit { dim: Dimension::Data, symbol: "TiB", to_base: 1_099_511_627_776.0 },
        // Time (base: second)
        "ms" | "millisecond" | "milliseconds" => Unit { dim: Dimension::Time, symbol: "ms", to_base: 0.001 },
        "s" | "sec" | "secs" | "second" | "seconds" => Unit { dim: Dimension::Time, symbol: "s", to_base: 1.0 },
        "min" | "mins" | "minute" | "minutes" => Unit { dim: Dimension::Time, symbol: "min", to_base: 60.0 },
        "h" | "hr" | "hrs" | "hour" | "hours" => Unit { dim: Dimension::Time, symbol: "h", to_base: 3600.0 },
        "d" | "day" | "days" => Unit { dim: Dimension::Time, symbol: "d", to_base: 86_400.0 },
        "wk" | "week" | "weeks" => Unit { dim: Dimension::Time, symbol: "wk", to_base: 604_800.0 },
        // Speed (base: m/s)
        "m/s" | "mps" => Unit { dim: Dimension::Speed, symbol: "m/s", to_base: 1.0 },
        "km/h" | "kph" | "kmh" => Unit { dim: Dimension::Speed, symbol: "km/h", to_base: 1.0 / 3.6 },
        "mph" | "mi/h" => Unit { dim: Dimension::Speed, symbol: "mph", to_base: 0.44704 },
        "kn" | "kt" | "knot" | "knots" => Unit { dim: Dimension::Speed, symbol: "kn", to_base: 0.514444 },
        // Temperature
        "c" | "celsius" | "centigrade" => Unit { dim: Dimension::Temperature, symbol: "°C", to_base: 0.0 },
        "f" | "fahrenheit" => Unit { dim: Dimension::Temperature, symbol: "°F", to_base: 1.0 },
        "k" | "kelvin" => Unit { dim: Dimension::Temperature, symbol: "K", to_base: 2.0 },
        _ => return None,
    })
}

/// Parses `<number> <from-unit> (to|in|as|->) <to-unit>` (space between number and unit optional).
fn convert_units(query: &str) -> Option<Answer> {
    let lower = query.to_ascii_lowercase();
    let (lhs, rhs) = [" to ", " in ", " as ", " -> ", " => "]
        .iter()
        .find_map(|sep| {
            let idx = lower.find(sep)?;
            Some((query[..idx].trim(), query[idx + sep.len()..].trim()))
        })?;
    if lhs.is_empty() || rhs.is_empty() {
        return None;
    }
    let to_unit = parse_unit(rhs)?;
    let (amount, from_str) = split_number_and_unit(lhs)?;
    let from_unit = parse_unit(from_str)?;
    if from_unit.dim != to_unit.dim {
        return None;
    }
    let converted = if from_unit.dim == Dimension::Temperature {
        let celsius = match from_unit.symbol {
            "°C" => amount,
            "°F" => (amount - 32.0) * 5.0 / 9.0,
            "K" => amount - 273.15,
            _ => return None,
        };
        match to_unit.symbol {
            "°C" => celsius,
            "°F" => celsius * 9.0 / 5.0 + 32.0,
            "K" => celsius + 273.15,
            _ => return None,
        }
    } else {
        amount * from_unit.to_base / to_unit.to_base
    };
    if !converted.is_finite() {
        return None;
    }
    let num = format_number(converted);
    let from_num = format_number(amount);
    Some(Answer {
        value: format!("{num} {}", to_unit.symbol),
        copy: num,
        detail: format!("{from_num} {} → {}", from_unit.symbol, to_unit.symbol),
    })
}

fn split_number_and_unit(input: &str) -> Option<(f64, &str)> {
    let bytes = input.as_bytes();
    let mut end = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end += 1;
    }
    let mut seen_digit = false;
    let mut seen_dot = false;
    while end < bytes.len() {
        match bytes[end] {
            b'0'..=b'9' => {
                seen_digit = true;
                end += 1;
            }
            b'.' if !seen_dot => {
                seen_dot = true;
                end += 1;
            }
            b',' | b'_' if seen_digit => end += 1,
            _ => break,
        }
    }
    if !seen_digit {
        return None;
    }
    let num_str: String = input[..end]
        .chars()
        .filter(|&c| c != ',' && c != '_')
        .collect();
    let value: f64 = num_str.parse().ok()?;
    let unit = input[end..].trim();
    (!unit.is_empty() && value.is_finite()).then_some((value, unit))
}

// ---- Arithmetic expression evaluator -----------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(f64),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
    Ident(String),
}

fn eval_math(query: &str) -> Option<Answer> {
    // Support natural percentage phrasing: "15% of 240".
    let lower = query.to_ascii_lowercase();
    if let Some(idx) = lower.find("% of ") {
        let pct_str = query[..idx].trim();
        let rhs_str = query[idx + 5..].trim();
        if let (Some(pct), Some(rhs)) = (eval_raw(pct_str), eval_raw(rhs_str)) {
            let result = pct / 100.0 * rhs;
            if result.is_finite() {
                let formatted = format_number(result);
                return Some(Answer {
                    value: formatted.clone(),
                    copy: formatted,
                    detail: format!("{query}"),
                });
            }
        }
    }

    let tokens = tokenize(query)?;
    // Require at least one operator or function call so plain numbers like "2026" don't hijack search.
    let has_op = tokens.iter().any(|t| {
        matches!(
            t,
            Token::Plus
                | Token::Minus
                | Token::Star
                | Token::Slash
                | Token::Percent
                | Token::Caret
                | Token::Ident(_)
        )
    });
    if !has_op {
        return None;
    }
    // Reject single signed numbers like "-5" or "+10".
    if tokens.len() == 2
        && matches!(tokens[0], Token::Plus | Token::Minus)
        && matches!(tokens[1], Token::Num(_))
    {
        return None;
    }
    let mut parser = Parser { tokens: &tokens, pos: 0 };
    let result = parser.expr()?;
    if parser.pos != tokens.len() || !result.is_finite() {
        return None;
    }
    let formatted = format_number(result);
    Some(Answer {
        value: formatted.clone(),
        copy: formatted,
        detail: format!("= {query}"),
    })
}

fn eval_raw(query: &str) -> Option<f64> {
    let tokens = tokenize(query)?;
    let mut parser = Parser { tokens: &tokens, pos: 0 };
    let val = parser.expr()?;
    (parser.pos == tokens.len() && val.is_finite()).then_some(val)
}

fn tokenize(input: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        match c {
            '+' => { tokens.push(Token::Plus); i += 1; }
            '-' | '−' => { tokens.push(Token::Minus); i += 1; }
            '*' | '×' => { tokens.push(Token::Star); i += 1; }
            '/' | '÷' => { tokens.push(Token::Slash); i += 1; }
            '%' => { tokens.push(Token::Percent); i += 1; }
            '^' => { tokens.push(Token::Caret); i += 1; }
            '(' => { tokens.push(Token::LParen); i += 1; }
            ')' => { tokens.push(Token::RParen); i += 1; }
            '0'..='9' | '.' => {
                let start = i;
                let mut dot = false;
                while i < chars.len() {
                    match chars[i] {
                        '0'..='9' | '_' => i += 1,
                        '.' if !dot => { dot = true; i += 1; }
                        _ => break,
                    }
                }
                let text: String = chars[start..i].iter().filter(|&&ch| ch != '_').collect();
                let value = text.parse::<f64>().ok()?;
                tokens.push(Token::Num(value));
            }
            c if c.is_ascii_alphabetic() => {
                let start = i;
                while i < chars.len() && chars[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let ident: String = chars[start..i].iter().collect();
                let lower = ident.to_ascii_lowercase();
                // Allow only known math functions and constants so ordinary words fail fast.
                match lower.as_str() {
                    "pi" => tokens.push(Token::Num(std::f64::consts::PI)),
                    "e" => tokens.push(Token::Num(std::f64::consts::E)),
                    "sqrt" | "abs" | "sin" | "cos" | "tan" | "ln" | "log" | "floor" | "ceil"
                    | "round" => tokens.push(Token::Ident(lower)),
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    (!tokens.is_empty()).then_some(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&Token> {
        let tok = self.tokens.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    fn expr(&mut self) -> Option<f64> {
        let mut left = self.term()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Plus => {
                    self.next();
                    left += self.term()?;
                }
                Token::Minus => {
                    self.next();
                    left -= self.term()?;
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn term(&mut self) -> Option<f64> {
        let mut left = self.power()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Star => {
                    self.next();
                    left *= self.power()?;
                }
                Token::Slash => {
                    self.next();
                    let rhs = self.power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    left /= rhs;
                }
                Token::Percent => {
                    self.next();
                    let rhs = self.power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    left %= rhs;
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.next();
            let exp = self.power()?;
            Some(base.powf(exp))
        } else {
            Some(base)
        }
    }

    fn unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some(Token::Plus) => {
                self.next();
                self.unary()
            }
            Some(Token::Minus) => {
                self.next();
                Some(-self.unary()?)
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Option<f64> {
        match self.next()?.clone() {
            Token::Num(v) => Some(v),
            Token::LParen => {
                let inner = self.expr()?;
                matches!(self.next(), Some(Token::RParen)).then_some(inner)
            }
            Token::Ident(name) => {
                if !matches!(self.next(), Some(Token::LParen)) {
                    return None;
                }
                let arg = self.expr()?;
                if !matches!(self.next(), Some(Token::RParen)) {
                    return None;
                }
                Some(match name.as_str() {
                    "sqrt" => arg.sqrt(),
                    "abs" => arg.abs(),
                    "sin" => arg.sin(),
                    "cos" => arg.cos(),
                    "tan" => arg.tan(),
                    "ln" => arg.ln(),
                    "log" => arg.log10(),
                    "floor" => arg.floor(),
                    "ceil" => arg.ceil(),
                    "round" => arg.round(),
                    _ => return None,
                })
            }
            _ => None,
        }
    }
}

/// Formats `v` cleanly: integers without `.0`, decimals trimmed to at most 4 significant places
/// without trailing zeros, and negative zero normalized to `0`.
pub fn format_number(v: f64) -> String {
    let v = if v.abs() < 1e-12 { 0.0 } else { v };
    if v.fract().abs() < 1e-9 && v.abs() < 1e15 {
        return format!("{}", v.round() as i64);
    }
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_handles_precedence_functions_and_percentages() {
        assert_eq!(evaluate("2 + 2 * 5").unwrap().value, "12");
        assert_eq!(evaluate("(2 + 2) * 5").unwrap().value, "20");
        assert_eq!(evaluate("2^10").unwrap().value, "1024");
        assert_eq!(evaluate("sqrt(144)").unwrap().value, "12");
        assert_eq!(evaluate("15% of 240").unwrap().value, "36");
        assert_eq!(evaluate("10 / 0"), None);
        assert_eq!(evaluate("2026"), None, "plain numbers stay ordinary searches");
        assert_eq!(evaluate("spotify"), None);
    }

    #[test]
    fn unit_conversions_cover_length_mass_temp_data_and_time() {
        assert_eq!(evaluate("100 km to mi").unwrap().value, "62.1371 mi");
        assert_eq!(evaluate("32 f to c").unwrap().value, "0 °C");
        assert_eq!(evaluate("100 c in f").unwrap().value, "212 °F");
        assert_eq!(evaluate("1024 mib to gib").unwrap().value, "1 GiB");
        assert_eq!(evaluate("2.5 h to min").unwrap().value, "150 min");
        assert_eq!(evaluate("10 kg to km"), None, "mismatched dimensions");
    }
}
