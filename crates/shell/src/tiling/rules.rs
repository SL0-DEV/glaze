//! What is known of other programs' windows: `applications.txt`, from the list that komorebi's
//! users keep (APPLICATIONS.md).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    Exe,
    Class,
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Is,
    Isnt,
    Has,
    Begins,
    Ends,
}

/// How a window is treated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rule {
    /// It isn't arranged at all.
    pub ignore: bool,
    /// It stays where its program puts it.
    pub float: bool,
    /// It is arranged although it looks like a dialog.
    pub force: bool,
    /// It is a normal window although it is a layered one.
    pub layered: bool,
}

struct Known {
    all: Vec<(Of, How, String)>,
    rule: Rule,
}

pub struct Rules(Vec<Known>);

impl Rules {
    pub fn load() -> Self {
        Self(include_str!("applications.txt").lines().filter(|l| !l.starts_with('#')).filter_map(parse).collect())
    }

    pub fn of(&self, exe: &str, class: &str, title: &str) -> Rule {
        let [exe, class, title] = [exe, class, title].map(str::to_lowercase);
        let fits = |(of, how, value): &(Of, How, String)| {
            let there = match of {
                Of::Exe => &exe,
                Of::Class => &class,
                Of::Title => &title,
            };
            match how {
                How::Is => there == value,
                How::Isnt => there != value,
                How::Has => there.contains(value),
                How::Begins => there.starts_with(value),
                How::Ends => there.ends_with(value),
            }
        };
        self.0.iter().filter(|known| known.all.iter().all(fits)).fold(Rule::default(), |a, Known { rule: b, .. }| Rule {
            ignore: a.ignore | b.ignore,
            float: a.float | b.float,
            force: a.force | b.force,
            layered: a.layered | b.layered,
        })
    }
}

fn parse(line: &str) -> Option<Known> {
    let mut parts = line.split('\t');
    let what = parts.next()?;
    let has = |name| what.split(',').any(|w| w == name);
    let rule = Rule { ignore: has("ignore"), float: has("float"), force: has("force"), layered: has("layered") };
    let part = |part: &str| {
        let at = part.find(['=', '!', '~', '^', '$'])?;
        let of = match &part[..at] {
            "exe" => Of::Exe,
            "class" => Of::Class,
            "title" => Of::Title,
            _ => return None,
        };
        let how = match &part[at..=at] {
            "=" => How::Is,
            "!" => How::Isnt,
            "~" => How::Has,
            "^" => How::Begins,
            _ => How::Ends,
        };
        Some((of, how, part[at + 1..].to_lowercase()))
    };
    let all: Vec<_> = parts.map(part).collect::<Option<_>>()?;
    (rule != Rule::default() && !all.is_empty()).then_some(Known { all, rule })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_of_the_list_is_understood() {
        let lines = include_str!("applications.txt").lines().filter(|l| !l.starts_with('#')).count();
        let rules = Rules::load();
        assert_eq!(rules.0.len(), lines);
        assert!(rules.of("firefox.exe", "MozillaWindowClass", "Picture-in-Picture").float);
        assert_eq!(rules.of("other.exe", "Normal", "Picture-in-Picture"), Rule::default());
        assert!(rules.of("acad.exe", "Afx:123", "Drawing").float);
        assert_eq!(rules.of("other.exe", "Afx:123", "Drawing"), Rule::default());
    }
}
