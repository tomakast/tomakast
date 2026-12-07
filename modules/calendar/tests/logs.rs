//! What the module logs. Kept in its own test binary, all in one test: `tracing` caches
//! per-callsite interest process-wide, so code run on other test threads (without a
//! subscriber) could hide these events from the scoped one.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, TimeZone, Utc};
use chrono_tz::Europe::Berlin;
use tomakast_module_calendar::refresh::refresh_once;
use tomakast_module_calendar::{Cache, CalendarConfig, Env, FetchError, modules_with, parse_feed};

const LINK: &str = "https://calendar.example.com/private-secret/basic.ics";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 9, 8, 40, 0).unwrap()
}

fn unreachable_fetch(_: &str) -> Result<String, FetchError> {
    Err(FetchError::Unreachable)
}

fn status_fetch(_: &str) -> Result<String, FetchError> {
    Err(FetchError::Status(404))
}

/// Three events in unknown zones (two names), two with an end out of range.
fn odd_feed() -> String {
    let mut body = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\n");
    for (i, tzid) in ["Nowhere/One", "Nowhere/Two", "Nowhere/One"]
        .iter()
        .enumerate()
    {
        body.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:z{i}\r\nDTSTART;TZID={tzid}:20261208T100000\r\n\
             DTEND;TZID={tzid}:20261208T110000\r\nSUMMARY:z\r\nEND:VEVENT\r\n"
        ));
    }
    for i in 0..2 {
        body.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:h{i}\r\nDTSTART:20261208T100000Z\r\n\
             DURATION:P4000000000W\r\nSUMMARY:x\r\nEND:VEVENT\r\n"
        ));
    }
    body.push_str("END:VCALENDAR\r\n");
    body
}

fn odd_fetch(_: &str) -> Result<String, FetchError> {
    Ok(odd_feed())
}

/// Collects formatted log output in memory.
#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl LogBuffer {
    /// The warnings logged since the last call.
    fn take_warnings(&self) -> Vec<String> {
        let bytes = std::mem::take(&mut *self.0.lock().unwrap());
        let text = String::from_utf8(bytes).unwrap();
        assert!(
            !text.contains("private-secret"),
            "a link in the log:\n{text}"
        );
        text.lines()
            .filter(|l| l.contains(" WARN "))
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn offline_and_odd_feeds_warn_once() {
    let log = LogBuffer::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        // A link failing the same way pass after pass: one warning, when it starts failing.
        let dir = tempfile::tempdir().unwrap();
        let config_file = dir.path().join("config.toml");
        std::fs::write(&config_file, format!("[calendar]\nlinks = [\"{LINK}\"]\n")).unwrap();
        let env = Env {
            now,
            tz: Berlin,
            zone: || Some(Berlin),
            open: |_| Ok(()),
            fetch: unreachable_fetch,
        };
        let data_dir = dir.path().join("data");
        let cache = Cache::new(&data_dir);
        let (mut cal, _next) = modules_with(
            CalendarConfig {
                config_file,
                data_dir,
            },
            env,
        );
        cal.load();
        let shared = cal.shared();
        refresh_once(&shared, &cache);
        assert_eq!(log.take_warnings().len(), 1);
        refresh_once(&shared, &cache);
        refresh_once(&shared, &cache);
        assert_eq!(log.take_warnings(), Vec::<String>::new());
        // Failing another way is news.
        shared.lock().unwrap().env.fetch = status_fetch;
        refresh_once(&shared, &cache);
        assert_eq!(log.take_warnings().len(), 1);

        // Unknown zones and skipped events: parsing logs nothing; the link warns once for the
        // whole feed, and not again while each refresh reads the same.
        let start = Berlin
            .with_ymd_and_hms(2026, 12, 7, 0, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        parse_feed(
            &odd_feed(),
            "0123abcd",
            start..start + Duration::days(8),
            Berlin,
        )
        .unwrap();
        assert_eq!(log.take_warnings(), Vec::<String>::new());
        shared.lock().unwrap().env.fetch = odd_fetch;
        let refetch = || {
            // Not skipped as fresh: the clock is fixed.
            shared.lock().unwrap().links[0].updated = None;
            refresh_once(&shared, &cache);
        };
        refetch();
        let warnings = log.take_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        refetch();
        assert_eq!(log.take_warnings(), Vec::<String>::new());
    });
}
