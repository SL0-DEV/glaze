//! Lossless byte slices. ASCII punctuation remains on its word; CJK scalars
//! and full-width punctuation are individual atoms. Dashes belong to the
//! preceding atom's separator. URLs, emails and leading CLI flags are opaque.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Atom<'a> {
    pub core: &'a str,
    pub trailing_sep: &'a str,
}

#[derive(Debug)]
pub struct Atoms<'a> {
    pub leading: &'a str,
    pub items: Vec<Atom<'a>>,
}

pub fn cjk(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff |
        0x20000..=0x323af | 0x3000..=0x303f | 0xff01..=0xff60 | 0xffe0..=0xffee)
}

impl<'a> Atoms<'a> {
    pub fn new(text: &'a str) -> Self {
        let first = text
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(text.len());
        let mut out = Self {
            leading: &text[..first],
            items: Vec::new(),
        };
        let mut pos = first;
        while pos < text.len() {
            let start = pos;
            let end = text[pos..]
                .find(char::is_whitespace)
                .map_or(text.len(), |n| pos + n);
            let token = &text[pos..end];
            let opaque = token.contains("://") || token.contains('@') || token.starts_with("--");
            if opaque {
                pos = end;
            } else {
                let ch = text[pos..].chars().next().expect("nonempty suffix");
                pos += ch.len_utf8();
                if !cjk(ch) {
                    while pos < end {
                        let ch = text[pos..].chars().next().expect("nonempty suffix");
                        if cjk(ch) || matches!(ch, '—' | '–') || text[pos..].starts_with("--") {
                            break;
                        }
                        pos += ch.len_utf8();
                    }
                }
            }
            let core_end = pos;
            while pos < text.len() {
                let ch = text[pos..].chars().next().expect("nonempty suffix");
                if ch.is_whitespace() || matches!(ch, '—' | '–') {
                    pos += ch.len_utf8();
                } else if text[pos..].starts_with("--") && pos == core_end {
                    pos += 2;
                } else {
                    break;
                }
            }
            out.items.push(Atom {
                core: &text[start..core_end],
                trailing_sep: &text[core_end..pos],
            });
        }
        out
    }

    pub fn model_words(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|a| format!("{}{}", a.core, a.trailing_sep.trim_end()))
            .collect()
    }
}
