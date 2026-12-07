//! Fetching every link: on start, every 5 minutes, and when poked (wake from sleep, "Refresh").

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::FetchError;
use crate::fetch::{Cache, link_key};
use crate::state::{Shared, lock, read_feed};

/// How often every link is fetched.
const INTERVAL: Duration = Duration::from_secs(5 * 60);

/// A link fetched less than this ago is not fetched again: the pass right after it was added,
/// a poke right after a pass.
const FRESH: chrono::Duration = chrono::Duration::minutes(1);

/// Whether a link last fetched at `updated` was fetched less than [`FRESH`] before `now`. A
/// time ahead of `now` (the clock set back) is not fresh.
fn fresh(updated: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    updated.is_some_and(|updated| {
        let age = now - updated;
        age >= chrono::Duration::zero() && age < FRESH
    })
}

/// The refresh thread's handle; the thread ends once every handle is dropped.
#[derive(Clone)]
pub struct Refresher {
    tx: mpsc::Sender<()>,
}

impl Refresher {
    /// Starts the `calendar-refresh` thread: a pass at once, then one every 5 minutes or on
    /// [`poke`](Self::poke), each followed by `on_done`. `State::pass` follows the passes;
    /// `on_link` is called as each link starts. A pass that panics ends as a failed one; the
    /// thread goes on.
    pub fn start(
        shared: Shared,
        cache: Cache,
        on_link: impl Fn() + Send + 'static,
        on_done: impl Fn() + Send + 'static,
    ) -> Refresher {
        let (tx, rx) = mpsc::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("calendar-refresh".into())
            .spawn(move || {
                loop {
                    let id = {
                        let mut state = lock(&shared);
                        state.pass.started += 1;
                        state.pass.link = (0, 0);
                        state.pass.started
                    };
                    let announce = |n, total| {
                        lock(&shared).pass.link = (n, total);
                        on_link();
                    };
                    let pass = || refresh_pass(&shared, &cache, &announce);
                    if catch_unwind(AssertUnwindSafe(pass)).is_err() {
                        // The panic's message may quote a link: not logged.
                        tracing::error!("calendar: a refresh pass panicked");
                        not_refreshed(&shared);
                    }
                    lock(&shared).pass.ended = id;
                    on_done();
                    match rx.recv_timeout(INTERVAL) {
                        Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                    // Pokes that came in meanwhile are served by the next pass.
                    while rx.try_recv().is_ok() {}
                }
            });
        if let Err(err) = spawned {
            tracing::error!(%err, "calendar: could not start the refresh thread");
        }
        Refresher { tx }
    }

    /// Asks for a pass now; `false` when the thread is gone (it could not start), so no pass
    /// will come.
    pub fn poke(&self) -> bool {
        self.tx.send(()).is_ok()
    }
}

/// After a panicked pass: each link the pass was to fetch and did not fails, so the toast that
/// ends "Refreshing calendars" says some did not refresh. A link that already has a reason
/// (from this pass or one before) keeps it.
fn not_refreshed(shared: &Shared) {
    let mut state = lock(shared);
    let now = (state.env.now)();
    for status in &mut state.links {
        if !fresh(status.updated, now) {
            status
                .error
                .get_or_insert_with(|| "Could not refresh the calendar".into());
        }
    }
}

/// Fetches every link not [fresh](FRESH) once, without holding the lock while fetching. A
/// fetched feed replaces the link's events and its cache; a failure only sets the link's error,
/// its last events stay. A failure is a warning when it is news (the link worked, or failed
/// another way), else debug: offline, every pass fails the same way.
pub fn refresh_once(shared: &Shared, cache: &Cache) {
    refresh_pass(shared, cache, &|_, _| {});
}

/// [`refresh_once`], calling `on_link(n, total)` as the `n`th of the `total` links it fetches
/// starts.
pub fn refresh_pass(shared: &Shared, cache: &Cache, on_link: &dyn Fn(usize, usize)) {
    let (links, env) = {
        let state = lock(shared);
        let now = (state.env.now)();
        let links: Vec<String> = state
            .links
            .iter()
            .filter(|s| !fresh(s.updated, now))
            .map(|s| s.link.clone())
            .collect();
        (links, state.env)
    };
    let total = links.len();
    for (i, link) in links.into_iter().enumerate() {
        on_link(i + 1, total);
        let result = (env.fetch)(&link).and_then(|body| {
            let feed = read_feed(&body, &link, &env).map_err(|_| FetchError::NotACalendar)?;
            Ok((body, feed))
        });
        let mut state = lock(shared);
        if state.status_mut(&link).is_none() {
            // Removed while it was fetched.
            continue;
        }
        match result {
            Ok((body, feed)) => {
                let name = feed.name.clone();
                state.store_feed(&link, feed);
                if let Some(status) = state.status_mut(&link) {
                    status.updated = Some((env.now)());
                    status.error = None;
                }
                drop(state);
                if let Err(err) = cache.store(&link, &body) {
                    tracing::warn!(calendar = %name, %err, "calendar: could not cache the feed");
                }
            }
            Err(err) => {
                if let Some(status) = state.status_mut(&link) {
                    let name = status
                        .name
                        .clone()
                        .unwrap_or_else(|| link_key(&link)[..8].to_owned());
                    let error = err.to_string();
                    if status.error.as_ref() == Some(&error) {
                        tracing::debug!(calendar = %name, %err, "calendar: refresh failed again");
                    } else {
                        tracing::warn!(calendar = %name, %err, "calendar: refresh failed");
                    }
                    status.error = Some(error);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Env;
    use crate::state::State;
    use std::sync::{Arc, Mutex};

    fn unreachable(_: &str) -> Result<String, FetchError> {
        Err(FetchError::Unreachable)
    }

    #[test]
    fn refresher_passes_at_start_and_on_poke() {
        let env = Env {
            fetch: unreachable,
            ..Env::system()
        };
        let shared: Shared = Arc::new(Mutex::new(State::new(env)));
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let refresher = Refresher::start(
            shared,
            Cache::new(dir.path()),
            || {},
            move || {
                let _ = tx.send(());
            },
        );
        let wait = Duration::from_secs(5);
        assert!(rx.recv_timeout(wait).is_ok(), "no pass at start");
        refresher.poke();
        assert!(rx.recv_timeout(wait).is_ok(), "no pass on poke");
        // Every handle gone: the thread ends, and `on_done` with it.
        drop(refresher);
        assert_eq!(
            rx.recv_timeout(wait),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }

    fn panics(_: &str) -> Result<String, FetchError> {
        panic!("fetch broke")
    }

    #[test]
    fn a_poke_with_no_thread_says_so() {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        assert!(!Refresher { tx }.poke());
    }

    fn with_links(fetch: fn(&str) -> Result<String, FetchError>, links: &[&str]) -> Shared {
        let mut state = State::new(Env {
            fetch,
            ..Env::system()
        });
        state.apply_settings(tomakast_core::CalendarSettings {
            links: links.iter().map(|l| l.to_string()).collect(),
            ..Default::default()
        });
        Arc::new(Mutex::new(state))
    }

    /// Each link the pass fetches is announced as it starts, with its place among them.
    #[test]
    fn a_pass_announces_each_link_it_fetches() {
        let shared = with_links(
            unreachable,
            &[
                "https://example.com/a.ics",
                "https://example.com/b.ics",
                "https://example.com/c.ics",
            ],
        );
        let dir = tempfile::tempdir().unwrap();
        let seen = Mutex::new(Vec::new());
        refresh_pass(&shared, &Cache::new(dir.path()), &|n, total| {
            seen.lock().unwrap().push((n, total))
        });
        assert_eq!(*seen.lock().unwrap(), [(1, 3), (2, 3), (3, 3)]);
    }

    /// After a panicked pass a link keeps the reason it already has; only a link the pass did
    /// not reach gets the generic one.
    #[test]
    fn a_panicked_pass_keeps_a_specific_error() {
        let shared = with_links(
            unreachable,
            &["https://example.com/a.ics", "https://example.com/b.ics"],
        );
        lock(&shared).links[0].error = Some("Could not reach the calendar".into());
        not_refreshed(&shared);
        let state = lock(&shared);
        assert_eq!(
            state.links[0].error.as_deref(),
            Some("Could not reach the calendar")
        );
        assert_eq!(
            state.links[1].error.as_deref(),
            Some("Could not refresh the calendar")
        );
    }

    /// A pass that panics ends like a failed one: `on_done` ends "Refreshing calendars" with
    /// "Some calendars did not refresh", and the thread lives on for the next pass.
    #[test]
    fn a_panicking_pass_ends_and_the_next_one_runs() {
        let env = Env {
            fetch: panics,
            ..Env::system()
        };
        let mut state = State::new(env);
        state.apply_settings(tomakast_core::CalendarSettings {
            links: vec!["https://example.com/cal.ics".into()],
            ..Default::default()
        });
        let shared: Shared = Arc::new(Mutex::new(state));
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let refresher = Refresher::start(
            shared.clone(),
            Cache::new(dir.path()),
            || {},
            move || {
                let _ = tx.send(());
            },
        );
        let wait = Duration::from_secs(5);
        assert!(
            rx.recv_timeout(wait).is_ok(),
            "the panicked pass did not end"
        );
        assert!(lock(&shared).links[0].error.is_some());
        refresher.poke();
        assert!(rx.recv_timeout(wait).is_ok(), "no pass after the panic");
    }
}
