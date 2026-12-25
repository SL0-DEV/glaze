//! Links without the parts that only follow the person who opens them.

/// Query names that name a campaign or a person, never what is shown.
const TRACKERS: &[&str] = &[
    "fbclid", "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "twclid", "ttclid", "li_fat_id",
    "mc_cid", "mc_eid", "_hsenc", "_hsmi", "hsctatracking", "mkt_tok", "igsh", "igshid", "vero_id", "oly_anon_id",
    "oly_enc_id", "rb_clickid", "s_cid", "ml_subscriber", "ml_subscriber_hash", "_openstat", "srsltid", "ref_src",
    "ref_url", "wickedid", "guccounter", "guce_referrer", "guce_referrer_sig", "spm", "scm", "__s", "epik",
];
/// The same, where only one site uses them so: the end of its host, and the names.
const BY_SITE: &[(&[&str], &[&str])] = &[
    (&["youtube.com", "youtu.be", "spotify.com"], &["si", "pp", "feature"]),
    (&["x.com", "twitter.com"], &["s", "t"]),
    (&["tiktok.com"], &["_t", "_r", "is_from_webapp", "sender_device", "sender_web_id"]),
    (&["reddit.com"], &["share_id", "rdt"]),
    (&["linkedin.com"], &["trk", "trackingid", "lipi", "refid"]),
];
/// Shops add these on every address they show.
const SHOP: &[&str] = &["ref", "ref_", "qid", "sr", "sprefix", "crid", "dib", "dib_tag", "keywords", "_encoding", "psc", "content-id"];

/// What `link` is without its trackers, and their names. `None` when it has none.
pub fn cleaned(link: &str) -> Option<(String, Vec<String>)> {
    let link = link.trim();
    let (_, after) = link.split_once("://")?;
    let host = after.split(['/', '?', '#']).next()?.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
    let on = |site: &str| host == site || host.ends_with(&format!(".{site}"));
    let shop = host.split('.').rev().take(3).any(|part| part == "amazon");
    let (address, fragment) = link.split_at(link.find('#').unwrap_or(link.len()));
    let (path, query) = address.split_once('?').unwrap_or((address, ""));

    let tracks = |name: &str| {
        let name = name.to_ascii_lowercase();
        name.starts_with("utm_")
            || TRACKERS.contains(&name.as_str())
            || BY_SITE.iter().any(|(sites, names)| names.contains(&name.as_str()) && sites.iter().any(|site| on(site)))
            || shop && (SHOP.contains(&name.as_str()) || name.starts_with("pf_rd_") || name.starts_with("pd_rd_"))
    };
    let mut gone = Vec::new();
    let kept: Vec<&str> = query
        .split('&')
        .filter(|part| {
            let name = part.split('=').next().unwrap_or(part);
            let tracks = tracks(name);
            if tracks {
                gone.push(name.to_owned());
            }
            !tracks && !part.is_empty()
        })
        .collect();
    // A shop's `/ref=…` is a part of the path.
    let path = match path.find("/ref=").filter(|_| shop) {
        Some(at) => {
            gone.push("ref".into());
            &path[..at]
        }
        None => path,
    };
    if gone.is_empty() {
        return None;
    }
    let mut out = path.to_owned();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    out.push_str(fragment);
    gone.dedup();
    Some((out, gone))
}

#[cfg(test)]
mod tests {
    use super::cleaned;

    #[test]
    fn trackers_go_and_everything_else_stays_as_it_was() {
        for (link, clean) in [
            ("https://a.example/p?utm_source=x&id=7&fbclid=abc#part", Some("https://a.example/p?id=7#part")),
            ("https://a.example/?q=a%20b&UTM_Campaign=1", Some("https://a.example/?q=a%20b")),
            ("https://a.example/p?gclid=1", Some("https://a.example/p")),
            ("https://www.youtube.com/watch?v=abc&si=xyz&t=42", Some("https://www.youtube.com/watch?v=abc&t=42")),
            ("https://x.com/a/status/1?s=20&t=zz", Some("https://x.com/a/status/1")),
            ("https://www.amazon.co.uk/Thing/dp/B01/ref=sr_1_3?crid=9&keywords=thing&th=1", Some("https://www.amazon.co.uk/Thing/dp/B01?th=1")),
            // The same names mean something elsewhere.
            ("https://a.example/search?s=20&t=zz&si=1&ref=main", None),
            ("https://notx.com/?s=1", None),
            ("https://a.example/ref=1?q=1", None),
            ("https://a.example/", None),
            ("no link", None),
        ] {
            assert_eq!(cleaned(link).map(|(link, _)| link).as_deref(), clean, "{link}");
        }
        let (_, gone) = cleaned("https://a.example/?utm_source=x&utm_medium=y&b=1").unwrap();
        assert_eq!(gone, ["utm_source", "utm_medium"]);
    }
}
