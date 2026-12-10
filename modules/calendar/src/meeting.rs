//! Meeting links in event text.

use linkify::{LinkFinder, LinkKind};
use url::Url;

/// Hosts of meeting links: exact, or `(domain, true)` for the domain and any subdomain.
const HOSTS: &[(&str, bool)] = &[
    ("meet.google.com", false),
    ("zoom.us", true),
    ("teams.microsoft.com", false),
    ("teams.live.com", false),
    ("webex.com", true),
    ("facetime.apple.com", false),
    ("whereby.com", false),
    ("meet.jit.si", false),
    ("around.co", false),
    ("bluejeans.com", false),
    ("chime.aws", false),
    ("telemost.yandex.ru", false),
    ("telemost.360.yandex.ru", false),
    ("ktalk.ru", true),
];

/// The first URL in `fields`, in the order given, whose host is a known meeting provider.
pub fn find_meeting(fields: &[&str]) -> Option<String> {
    let mut finder = LinkFinder::new();
    finder.kinds(&[LinkKind::Url]);
    fields
        .iter()
        .flat_map(|field| finder.links(field))
        .map(|link| link.as_str())
        .find(|link| is_meeting(link))
        // A link out of an HTML description's `href` keeps its `&amp;`; no URL means it.
        .map(|link| link.replace("&amp;", "&"))
}

fn is_meeting(link: &str) -> bool {
    let Ok(url) = Url::parse(link) else {
        return false;
    };
    if !matches!(url.scheme(), "https" | "http") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    if host == "app.slack.com" {
        return url.path().starts_with("/huddle");
    }
    HOSTS.iter().any(|&(domain, subdomains)| {
        host == domain
            || (subdomains
                && host
                    .strip_suffix(domain)
                    .is_some_and(|prefix| prefix.ends_with('.')))
    })
}

#[cfg(test)]
mod tests {
    use super::find_meeting;

    #[test]
    fn first_known_host_in_field_order() {
        assert_eq!(
            find_meeting(&[
                "",
                "Room 4",
                "See https://example.com/doc, then join https://acme.zoom.us/j/123?pwd=x.",
            ])
            .as_deref(),
            Some("https://acme.zoom.us/j/123?pwd=x")
        );
        assert_eq!(
            find_meeting(&[
                "https://meet.google.com/aaa-bbbb-ccc",
                "https://zoom.us/j/1"
            ])
            .as_deref(),
            Some("https://meet.google.com/aaa-bbbb-ccc")
        );
    }

    /// A meeting link is one on a known host, matched on whole labels, over http(s), also
    /// inside an anchor's href; Slack only with a huddle path; Google's extra links in a
    /// Meet invite are none.
    #[test]
    fn hosts_match_on_label_boundaries() {
        // (fields, the meeting link found)
        let cases: [(&[&str], Option<&str>); 15] = [
            (&["https://notzoom.us/j/1"], None),
            (&["https://meet.google.com.evil.example/x"], None),
            (&["https://sub.meet.google.com/x"], None),
            (
                &["https://ACME.webex.com/meet/x"],
                Some("https://ACME.webex.com/meet/x"),
            ),
            (
                &["https://webex.com/meet/x"],
                Some("https://webex.com/meet/x"),
            ),
            // Seen on the user's calendars: Kontur Talk in the location, Telemost in the notes.
            (
                &[
                    "https://acme.ktalk.ru/abc",
                    "https://telemost.yandex.ru/j/1",
                ],
                Some("https://acme.ktalk.ru/abc"),
            ),
            (
                &["https://telemost.yandex.ru/j/1"],
                Some("https://telemost.yandex.ru/j/1"),
            ),
            (
                &["https://telemost.360.yandex.ru/j/1"],
                Some("https://telemost.360.yandex.ru/j/1"),
            ),
            (&["https://yandex.ru/maps/x"], None),
            (
                &[r#"<a href="https://acme.zoom.us/j/1?pwd=x&amp;uname=y">Join</a>"#],
                Some("https://acme.zoom.us/j/1?pwd=x&uname=y"),
            ),
            (
                &[r#"<a href="https://meet.google.com/abc-defg-hij">Join</a>"#],
                Some("https://meet.google.com/abc-defg-hij"),
            ),
            (
                &["https://tel.meet/abc https://support.google.com/a/x"],
                None,
            ),
            (&["https://app.slack.com/client/T1/C1"], None),
            (
                &["https://app.slack.com/huddle/T1/C1"],
                Some("https://app.slack.com/huddle/T1/C1"),
            ),
            (&["ftp://zoom.us/j/1"], None),
        ];
        for (fields, want) in cases {
            assert_eq!(find_meeting(fields).as_deref(), want, "{fields:?}");
        }
    }
}
