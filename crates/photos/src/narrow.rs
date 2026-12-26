//! The filter over what is shown: when pictures were made, their file type and their size. All of
//! it is known without opening a file, so that a whole PC's pictures are narrowed down at once.
use crate::{app::Photos, library::Photo};
use glaze_app::{
    glaze_ui::{
        Role, TextRole,
        el::{self, Align, Axis, El, col, row, text, token},
        icons::Icon,
    },
    icons::FUNNEL,
    kit::{Button, ButtonKind, Popover},
    parts, when,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, SystemTime},
};

const DAY: Duration = Duration::from_secs(86_400);
const MB: u64 = 1 << 20;
/// Years with a choice of their own. Those before share one.
const YEARS: usize = 6;

/// One thing asked of a picture. Only one of each [`Group`] is on at a time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rule {
    /// From the last days; 1 is today.
    Days(u32),
    Year(u16),
    Before(u16),
    Type(&'static str),
    /// Larger than so many bytes.
    Over(u64),
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Group {
    When,
    Type,
    Size,
}
impl Rule {
    fn group(self) -> Group {
        match self {
            Self::Days(_) | Self::Year(_) | Self::Before(_) => Group::When,
            Self::Type(_) => Group::Type,
            Self::Over(_) => Group::Size,
        }
    }
    pub fn name(self) -> String {
        match self {
            Self::Days(1) => "Today".into(),
            Self::Days(n) => format!("Last {n} days"),
            Self::Year(year) => year.to_string(),
            Self::Before(year) => format!("Before {year}"),
            Self::Type(name) => name.into(),
            Self::Over(bytes) if bytes >= MB << 10 => format!("Over {} GB", bytes >> 30),
            Self::Over(bytes) => format!("Over {} MB", bytes / MB),
        }
    }
    fn fits(self, photo: &Facts) -> bool {
        match self {
            Self::Days(n) => photo.days < n,
            Self::Year(year) => photo.year == year,
            Self::Before(year) => photo.year < year,
            Self::Type(name) => photo.kind == name,
            Self::Over(bytes) => photo.bytes > bytes,
        }
    }
}

/// What the rules look at.
struct Facts {
    /// Midnights since it was made.
    days: u32,
    year: u16,
    kind: &'static str,
    bytes: u64,
}
impl Facts {
    fn of(photo: &Photo, tomorrow: SystemTime) -> Self {
        let age = tomorrow.duration_since(photo.changed).unwrap_or_default();
        Self {
            days: (age.as_secs() / DAY.as_secs()) as u32,
            year: when::local(photo.changed).wYear,
            kind: kind(&photo.path),
            bytes: photo.bytes,
        }
    }
}

/// A file's type by the name people know it by.
fn kind(path: &Path) -> &'static str {
    let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    match ending.as_str() {
        "jpg" | "jpeg" | "jfif" => "JPEG",
        "png" => "PNG",
        "webp" => "WebP",
        "gif" => "GIF",
        "heic" | "heif" => "HEIC",
        "avif" => "AVIF",
        "bmp" => "BMP",
        "tif" | "tiff" => "TIFF",
        "jxl" => "JPEG XL",
        "dng" | "cr2" | "cr3" | "nef" | "arw" => "RAW",
        "mp4" | "m4v" => "MP4",
        "mkv" => "MKV",
        "webm" => "WebM",
        "mov" => "MOV",
        "avi" => "AVI",
        "wmv" | "asf" => "WMV",
        "mpg" | "mpeg" | "m2ts" => "MPEG",
        _ => "Other",
    }
}

/// Leaves the pictures that fit every rule in `on`. The answer is what else can be chosen and how
/// many pictures each choice would leave beside the rules of the other groups; one that changes
/// nothing isn't offered.
pub fn narrow(photos: &mut Vec<Photo>, on: &[Rule], now: SystemTime) -> Vec<(Rule, usize)> {
    let clock = when::local(now);
    let today = Duration::from_secs(u64::from(clock.wHour) * 3600 + u64::from(clock.wMinute) * 60 + u64::from(clock.wSecond));
    let tomorrow = now - today + DAY;
    let facts: Vec<Facts> = photos.iter().map(|photo| Facts::of(photo, tomorrow)).collect();

    let years: BTreeSet<u16> = facts.iter().map(|photo| photo.year).collect();
    let mut types = BTreeMap::<&str, usize>::new();
    for photo in &facts {
        *types.entry(photo.kind).or_default() += 1;
    }
    let mut types: Vec<_> = types.into_iter().collect();
    types.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let mut rules: Vec<Rule> = [1, 7, 30].map(Rule::Days).into();
    rules.extend(years.iter().rev().take(YEARS).map(|year| Rule::Year(*year)));
    if years.len() > YEARS {
        rules.extend(years.iter().rev().nth(YEARS - 1).map(|year| Rule::Before(*year)));
    }
    rules.extend(types.iter().map(|(name, _)| Rule::Type(name)));
    rules.extend([MB, 10 * MB, 100 * MB, MB << 10].map(Rule::Over));
    // What is on can be taken back, even where nothing fits it.
    rules.extend(on.iter().filter(|rule| !rules.contains(rule)).copied().collect::<Vec<_>>());

    let beside = |group: Group, photo: &Facts| on.iter().filter(|rule| rule.group() != group).all(|rule| rule.fits(photo));
    let choices = rules
        .into_iter()
        .filter_map(|rule| {
            let (mut all, mut left) = (0, 0);
            for photo in facts.iter().filter(|photo| beside(rule.group(), photo)) {
                all += 1;
                left += usize::from(rule.fits(photo));
            }
            (on.contains(&rule) || (left > 0 && left < all)).then_some((rule, left))
        })
        .collect();

    let mut facts = facts.iter();
    photos.retain(|_| facts.next().is_some_and(|photo| on.iter().all(|rule| rule.fits(photo))));
    choices
}

/// Turns a rule on in place of its group's other one, or off again.
fn toggle(m: &mut Photos, rule: Rule) {
    let on = &mut m.library.rules;
    let was = on.contains(&rule);
    on.retain(|other| other.group() != rule.group());
    if !was {
        on.push(rule);
    }
    m.library.filter(&m.handle);
}
pub fn clear(m: &mut Photos) {
    m.narrowing = false;
    m.library.rules.clear();
    m.library.filter(&m.handle);
}

/// The button in the row of tools. With rules on it names them, where there is room for that, and a
/// cross takes them off.
pub fn button(m: &Photos) -> El<Photos> {
    let library = &m.library;
    let press = |m: &mut Photos| m.narrowing = !m.narrowing;
    // The panel hangs from all of it: it stays where it is when the names and the cross come.
    let place = row().min_w(0.0).align(Align::Center).overlay(panel(m));
    if library.rules.is_empty() {
        let tool = parts::tool(FUNNEL, "Filter", press);
        return place.child(parts::enabled(tool, !library.choices.is_empty() || m.narrowing));
    }
    let names: Vec<String> = library.rules.iter().map(|rule| rule.name()).collect();
    let names = names.join(", ");
    if m.window.size().0 < 860.0 {
        let tool = parts::tool(FUNNEL, format!("Filter: {names}"), press).key("tool/Filter");
        return place.child(parts::chosen(tool, true));
    }
    let open = row()
        .key("tool/Filter")
        .h(32.0)
        .min_w(0.0)
        .pad_x(8.0)
        .gap(7.0)
        .align(Align::Center)
        .radius(8.0)
        .role(Role::Button)
        .label(format!("Filter: {names}"))
        .cascade_ink()
        .on_press(press)
        .child(el::icon(FUNNEL).size(17.0))
        .child(text(names).font(TextRole::Callout).min_w(0.0));
    place
        .child(parts::chosen(open, true))
        .child(parts::tool(Icon::Close, "Take the filter off", clear))
}

/// Every choice as a small button, with how many pictures it leaves.
fn panel(m: &Photos) -> el::Overlay<Photos> {
    let library = &m.library;
    let mut body = col().w(312.0).gap(12.0).child(
        row()
            .h(28.0)
            .align(Align::Center)
            .child(text("Filter").font(TextRole::Headline).color(token::LABEL).grow(1.0))
            .children((!library.rules.is_empty()).then(|| {
                Button::new("Clear").key("clear").kind(ButtonKind::Plain).on_press(clear).build()
            })),
    );
    for (group, title) in [(Group::When, "When"), (Group::Type, "Type"), (Group::Size, "Size")] {
        let mut choices = library.choices.iter().filter(|(rule, _)| rule.group() == group).peekable();
        if choices.peek().is_none() {
            continue;
        }
        body = body.child(
            col()
                .gap(6.0)
                .child(text(title).font(TextRole::Footnote).color(token::SECONDARY))
                .child(row().w_full().gap(6.0).flow_wrap().focus_group(Axis::Horizontal).children(choices.map(|(rule, left)| {
                    let (rule, on) = (*rule, library.rules.contains(rule));
                    let count = text(parts::count(*left)).font(TextRole::Footnote);
                    let choice = row()
                        .key(format!("rule/{}", rule.name()))
                        .h(28.0)
                        .pad_x(10.0)
                        .gap(6.0)
                        .radius(8.0)
                        .align(Align::Center)
                        .role(Role::Button)
                        .label(format!("{}, {}", rule.name(), parts::counted(*left, "picture", "pictures")))
                        .on_press(move |m: &mut Photos| toggle(m, rule))
                        .child(text(rule.name()).font(TextRole::Callout));
                    if on {
                        parts::chosen(choice.cascade_ink().child(count), true)
                    } else {
                        choice.fill(token::FILL).color(token::LABEL).child(count.color(token::SECONDARY))
                    }
                }))),
        );
    }
    el::popover(Popover::new(body).build().key("narrow"))
        .open(m.narrowing)
        .take_focus()
        .align(Align::End)
        .on_dismiss(|m: &mut Photos| m.narrowing = false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_say_what_they_leave_and_those_that_change_nothing_are_not_offered() {
        let now = SystemTime::now();
        let photo = |name: &str, days: u64, bytes| Photo { path: name.into(), changed: now - DAY * days as u32, bytes };
        let all = [
            photo("a.jpg", 0, 2 * MB),
            photo("b.JPEG", 3, 30 * MB),
            photo("c.png", 3, 5),
            photo("d.dng", 800, 40 * MB),
        ];
        let after = |on: &[Rule]| {
            let mut photos = all.to_vec();
            let choices = narrow(&mut photos, on, now);
            let names: Vec<_> = photos.iter().map(Photo::name).collect();
            (names.join(" "), choices)
        };
        let left = |choices: &[(Rule, usize)], rule| choices.iter().find(|(r, _)| *r == rule).map(|(_, left)| *left);

        let (names, choices) = after(&[]);
        assert_eq!(names, "a.jpg b.JPEG c.png d.dng");
        assert_eq!(left(&choices, Rule::Days(1)), Some(1));
        assert_eq!(left(&choices, Rule::Days(7)), Some(3));
        assert_eq!(left(&choices, Rule::Type("JPEG")), Some(2));
        assert_eq!(left(&choices, Rule::Over(10 * MB)), Some(2));
        assert_eq!(left(&choices, Rule::Over(100 * MB)), None);

        // A group's own choices stay as they were, the others count what is left.
        let (names, choices) = after(&[Rule::Type("JPEG")]);
        assert_eq!(names, "a.jpg b.JPEG");
        assert_eq!(left(&choices, Rule::Type("RAW")), Some(1));
        assert_eq!(left(&choices, Rule::Over(10 * MB)), Some(1));
        assert_eq!(left(&choices, Rule::Days(7)), None, "both are from this week");

        assert_eq!(after(&[Rule::Type("JPEG"), Rule::Days(1)]).0, "a.jpg");
        // It can be taken back where nothing fits.
        let (names, choices) = after(&[Rule::Year(1999)]);
        assert_eq!((names.as_str(), left(&choices, Rule::Year(1999))), ("", Some(0)));
    }
}
