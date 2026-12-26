//! Links of plans: the first one in a text, and whether it leads to a call.

/// Hosts of calls and how their services are called. A host's own subdomains count too.
const SERVICES: [(&str, &str); 12] = [
    ("zoom.us", "Zoom"),
    ("zoom.com", "Zoom"),
    ("meet.google.com", "Google Meet"),
    ("teams.microsoft.com", "Teams"),
    ("teams.live.com", "Teams"),
    ("webex.com", "Webex"),
    ("facetime.apple.com", "FaceTime"),
    ("meet.jit.si", "Jitsi Meet"),
    ("whereby.com", "Whereby"),
    ("call.whatsapp.com", "WhatsApp"),
    ("discord.gg", "Discord"),
    ("gotomeeting.com", "GoTo Meeting"),
];

/// The host of an `https` link. Anything else is no link a plan may open: not a program's own
/// address, and none with a name before the host, which only pretends to lead somewhere.
pub fn host(link: &str) -> Option<&str> {
    let rest = link.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let name = host.split(':').next()?;
    let fine = !host.contains('@')
        && name.contains('.')
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    (fine && !link.contains(|c: char| c.is_control() || c.is_whitespace() || c == '"')).then_some(name)
}

/// The service a link calls through.
pub fn service(link: &str) -> Option<&'static str> {
    let host = host(link)?.to_ascii_lowercase();
    let under = |known: &str| host.strip_suffix(known).is_some_and(|before| before.is_empty() || before.ends_with('.'));
    SERVICES.iter().find(|(known, _)| under(known)).map(|(_, name)| *name)
}

/// The links in `text`, without the marks a sentence or a page puts around them.
pub fn links(text: &str) -> impl Iterator<Item = &str> {
    let begin = text.match_indices("https://").map(|(at, _)| at);
    begin.filter_map(|at| {
        let rest = &text[at..];
        let end = rest.find(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '\\' | '`')).unwrap_or(rest.len());
        let link = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'', '*']);
        host(link).map(|_| link)
    })
}

/// What a plan written as `title` is called and where it leads: its first link comes out of the
/// name, and a name that is only a link is called after what is behind it.
pub fn apart(title: &str) -> (String, Option<&str>) {
    let Some(link) = links(title).next() else { return (title.into(), None) };
    let rest = title.replacen(link, "", 1).split_whitespace().collect::<Vec<_>>().join(" ");
    (if rest.is_empty() { service(link).unwrap_or("Link").into() } else { rest }, Some(link))
}

/// The first link in `text` that leads to a call.
pub fn call(text: &str) -> Option<&str> {
    links(text).find(|link| service(link).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_calls_of_known_services_are_calls() {
        let text = "Agenda: https://docs.example.com/a (join <https://us02web.zoom.us/j/8123?pwd=x>), thanks.";
        assert_eq!(call(text), Some("https://us02web.zoom.us/j/8123?pwd=x"));
        assert_eq!(links(text).next(), Some("https://docs.example.com/a"));
        assert_eq!(service("https://meet.google.com/abc-defg-hij"), Some("Google Meet"));
        assert_eq!(service("https://TEAMS.microsoft.com/l/meetup-join/1"), Some("Teams"));
        assert_eq!(service("https://example.com"), None);
        // Close to one is not one.
        for link in ["https://zoom.us.example.com/j/1", "https://notzoom.us/j/1", "https://zoom.us@example.com/", "http://zoom.us/j/1", "zoommtg://zoom.us/join"] {
            assert_eq!(service(link), None, "{link}");
        }
    }
}
