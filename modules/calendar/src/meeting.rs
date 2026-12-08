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

    #[test]
    fn hosts_match_on_label_boundaries() {
        assert_eq!(find_meeting(&["https://notzoom.us/j/1"]), None);
        assert_eq!(
            find_meeting(&["https://meet.google.com.evil.example/x"]),
            None
        );
        assert_eq!(find_meeting(&["https://sub.meet.google.com/x"]), None);
        assert!(find_meeting(&["https://ACME.webex.com/meet/x"]).is_some());
        // Seen on the user's calendars: Kontur Talk in the location, Telemost in the notes.
        assert_eq!(
            find_meeting(&[
                "https://acme.ktalk.ru/abc",
                "https://telemost.yandex.ru/j/1"
            ]),
            Some("https://acme.ktalk.ru/abc".into())
        );
        assert!(find_meeting(&["https://telemost.yandex.ru/j/1"]).is_some());
        assert!(find_meeting(&["https://telemost.360.yandex.ru/j/1"]).is_some());
        assert_eq!(find_meeting(&["https://yandex.ru/maps/x"]), None);
        assert_eq!(
            find_meeting(&[r#"<a href="https://acme.zoom.us/j/1?pwd=x&amp;uname=y">Join</a>"#]),
            Some("https://acme.zoom.us/j/1?pwd=x&uname=y".into())
        );
        // Google's own extra links in a Meet invite are not meetings.
        assert_eq!(
            find_meeting(&["https://tel.meet/abc https://support.google.com/a/x"]),
            None
        );
        assert!(find_meeting(&["https://webex.com/meet/x"]).is_some());
    }

    #[test]
    fn slack_needs_a_huddle_path() {
        assert_eq!(find_meeting(&["https://app.slack.com/client/T1/C1"]), None);
        assert!(find_meeting(&["https://app.slack.com/huddle/T1/C1"]).is_some());
    }

    #[test]
    fn html_and_other_schemes() {
        assert_eq!(
            find_meeting(&[r#"<a href="https://meet.google.com/abc-defg-hij">Join</a>"#])
                .as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(find_meeting(&["ftp://zoom.us/j/1"]), None);
    }
}
