//! Calendar links: normalization, fetching and the on-disk cache.
//!
//! A link is a secret credential (a Google "secret address" grants read access), so it never
//! appears in logs or error strings; calendars are named by `link_key(link)[..8]`.

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use md5::{Digest, Md5};
use url::Url;

const MAX_BODY: u64 = 32 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkError {
    NotHttps,
    NotALink,
}

/// Trims the input and turns `webcal://` into `https://`; anything but https is refused.
pub fn normalize_link(input: &str) -> Result<String, LinkError> {
    let input = input.trim();
    let url = Url::parse(input).map_err(|_| LinkError::NotALink)?;
    let url = if url.scheme() == "webcal" {
        // A non-special scheme cannot be switched to a special one in place.
        let rest = &input[url.scheme().len()..];
        Url::parse(&format!("https{rest}")).map_err(|_| LinkError::NotALink)?
    } else {
        url
    };
    if url.scheme() != "https" {
        return Err(LinkError::NotHttps);
    }
    Ok(url.into())
}

/// MD5 hex of the link (32 chars): the cache file name; logs use the first 8.
pub fn link_key(link: &str) -> String {
    format!("{:x}", Md5::digest(link.as_bytes()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchError {
    Unreachable,
    Status(u16),
    TooLarge,
    NotACalendar,
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::Unreachable => write!(f, "Could not reach the calendar"),
            FetchError::Status(code) => write!(f, "The server answered {code}"),
            FetchError::TooLarge => write!(f, "The calendar is larger than 32 MB"),
            FetchError::NotACalendar => write!(f, "This link is not a calendar"),
        }
    }
}

impl std::error::Error for FetchError {}

/// Downloads the feed behind a link (normalized to https first).
pub fn fetch(link: &str) -> Result<String, FetchError> {
    match normalize_link(link) {
        Ok(url) => fetch_url(&url, true),
        Err(_) => {
            // The refresh pass warns when the link starts failing.
            tracing::debug!(calendar = &link_key(link)[..8], "calendar link refused");
            Err(FetchError::Unreachable)
        }
    }
}

/// `fetch` without the https check (tests talk to a local plain-http server). Logs nothing: the
/// refresh pass names a failing calendar, never by its URL or a `ureq` error's text.
fn fetch_url(url: &str, https_only: bool) -> Result<String, FetchError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(5)
        .https_only(https_only)
        .http_status_as_error(false)
        .user_agent("tomakast-calendar")
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|_| FetchError::Unreachable)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(FetchError::Status(status));
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .lossy_utf8(true)
        .read_to_string()
        .map_err(|e| match e {
            ureq::Error::BodyExceedsLimit(_) => FetchError::TooLarge,
            _ => FetchError::Unreachable,
        })?;
    if body
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with("BEGIN:VCALENDAR")
    {
        Ok(body)
    } else {
        Err(FetchError::NotACalendar)
    }
}

/// Creates the directory (and parents) readable by the owner only on Unix.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Last good copy of each feed: `<data_dir>/calendar/<link_key>.ics`.
pub struct Cache {
    dir: PathBuf,
}

impl Cache {
    pub fn new(data_dir: &Path) -> Cache {
        Cache {
            dir: data_dir.join("calendar"),
        }
    }

    fn path(&self, link: &str) -> PathBuf {
        self.dir.join(format!("{}.ics", link_key(link)))
    }

    pub fn load(&self, link: &str) -> Option<String> {
        std::fs::read_to_string(self.path(link)).ok()
    }

    /// Writes a private temp file (`tempfile` creates it 0600) and renames it into place.
    pub fn store(&self, link: &str, body: &str) -> std::io::Result<()> {
        create_private_dir(&self.dir)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        file.write_all(body.as_bytes())?;
        file.persist(self.path(link)).map_err(|e| e.error)?;
        Ok(())
    }

    /// When the cached copy was written.
    pub fn modified(&self, link: &str) -> Option<std::time::SystemTime> {
        std::fs::metadata(self.path(link))
            .and_then(|m| m.modified())
            .ok()
    }

    pub fn remove(&self, link: &str) {
        let _ = std::fs::remove_file(self.path(link));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;

    /// Answers one request with `response` and returns the server's port.
    fn serve_once(response: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(response.as_bytes());
            }
        });
        port
    }

    /// A link is trimmed and `webcal://` read as `https://`; plain http and what is no link
    /// are refused.
    #[test]
    fn normalize_link_accepts_https_only() {
        // (input, the link or why it is refused)
        for (input, want) in [
            ("  webcal://x.com/a.ics\n", Ok("https://x.com/a.ics")),
            ("http://x.com/a.ics", Err(LinkError::NotHttps)),
            ("hello", Err(LinkError::NotALink)),
        ] {
            assert_eq!(
                normalize_link(input).as_deref(),
                want.as_ref().map(|s| *s),
                "{input:?}"
            );
        }
    }

    #[test]
    fn fetch_error_never_contains_link() {
        let port =
            serve_once("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
        let err =
            fetch_url(&format!("http://127.0.0.1:{port}/secret-token.ics"), false).unwrap_err();
        assert_eq!(err, FetchError::NotACalendar);
        assert!(!err.to_string().contains("secret-token"));

        // Nothing listens here any more.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let err =
            fetch_url(&format!("http://127.0.0.1:{port}/secret-token.ics"), false).unwrap_err();
        assert_eq!(err, FetchError::Unreachable);
        assert!(!err.to_string().contains("secret-token"));
    }

    /// A calendar body is taken; another status than 2xx is reported with its code.
    #[test]
    fn fetch_takes_a_calendar_or_reports_the_status() {
        // (response, a calendar or the error)
        let cases: [(&'static str, Result<bool, FetchError>); 2] = [
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 28\r\nConnection: close\r\n\r\nBEGIN:VCALENDAR\r\nEND:VCALENDAR",
                Ok(true),
            ),
            (
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                Err(FetchError::Status(404)),
            ),
        ];
        for (response, want) in cases {
            let port = serve_once(response);
            let got = fetch_url(&format!("http://127.0.0.1:{port}/a.ics"), false);
            let got = got.map(|body| body.starts_with("BEGIN:VCALENDAR"));
            assert_eq!(got, want, "{response:?}");
        }
    }

    /// A listener that records whether anything connected to it.
    fn watch_connections() -> (u16, std::sync::mpsc::Receiver<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if listener.accept().is_ok() {
                let _ = tx.send(());
            }
        });
        (port, rx)
    }

    // The https-only path cannot be driven end to end without TLS, so this runs the helper with
    // `https_only = true` against plain-http servers: the first hop is already refused, and the
    // second listener (an http redirect target) must never be reached either.
    #[test]
    fn https_only_never_follows_to_http() {
        let (port2, reached) = watch_connections();
        let redirect: &'static str = Box::leak(
            format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port2}/x.ics\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .into_boxed_str(),
        );
        let port = serve_once(redirect);
        let err = fetch_url(&format!("http://127.0.0.1:{port}/a.ics"), true).unwrap_err();
        assert_eq!(err, FetchError::Unreachable);
        // Refused before any second hop: one would have connected before the error returned.
        assert!(reached.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[test]
    fn fetch_refuses_a_body_over_32_mib() {
        let len = MAX_BODY as usize + 1;
        let mut body = String::from("BEGIN:VCALENDAR\r\n");
        body.push_str(&"X".repeat(len - body.len()));
        let response: &'static str = Box::leak(
            format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}")
                .into_boxed_str(),
        );
        let port = serve_once(response);
        assert_eq!(
            fetch_url(&format!("http://127.0.0.1:{port}/a.ics"), false),
            Err(FetchError::TooLarge)
        );
    }

    #[test]
    fn cache_roundtrip_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let link = "https://x.com/a.ics";
        assert_eq!(cache.load(link), None);
        cache.store(link, "BEGIN:VCALENDAR").unwrap();
        assert_eq!(cache.load(link).as_deref(), Some("BEGIN:VCALENDAR"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = dir
                .path()
                .join("calendar")
                .join(format!("{}.ics", link_key(link)));
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let dir_mode = std::fs::metadata(dir.path().join("calendar"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(dir_mode & 0o777, 0o700);
        }
        cache.remove(link);
        assert_eq!(cache.load(link), None);
    }
}
