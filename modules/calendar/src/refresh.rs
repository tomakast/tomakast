//! Fetching every link: on start, every 5 minutes, and when poked (wake from sleep, "Refresh").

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
    /// [`poke`](Self::poke), each followed by `on_done`.
    pub fn start(shared: Shared, cache: Cache, on_done: impl Fn() + Send + 'static) -> Refresher {
        let (tx, rx) = mpsc::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("calendar-refresh".into())
            .spawn(move || {
                loop {
                    refresh_once(&shared, &cache);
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

    /// Asks for a pass now.
    pub fn poke(&self) {
        let _ = self.tx.send(());
    }
}

/// Fetches every link not [fresh](FRESH) once, without holding the lock while fetching. A
/// fetched feed replaces the link's events and its cache; a failure only sets the link's error,
/// its last events stay. A failure is a warning when it is news (the link worked, or failed
/// another way), else debug: offline, every pass fails the same way.
pub fn refresh_once(shared: &Shared, cache: &Cache) {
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
    for link in links {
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
        let refresher = Refresher::start(shared, Cache::new(dir.path()), move || {
            let _ = tx.send(());
        });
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
}
