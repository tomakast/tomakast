//! The calendar module: events from ICS links (and, on macOS, EventKit).
//!
//! Two modules share one [`State`]: `calendar` publishes the commands and keeps the feeds
//! fresh (a refresh thread, a minute tick); `calendar-next` holds only the next-event items,
//! so the daemon can pin them to the top of Suggestions and keep them out of usage.

pub mod agenda;
pub mod fetch;
pub mod ics;
pub mod meeting;
pub mod model;
pub mod next;
pub mod refresh;
pub mod state;
pub mod views;

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use tomakast_core::{
    Action, Effect, Icon, Item, ItemId, ItemKind, Module, ModuleContext, Settings,
};

pub use fetch::{Cache, FetchError, LinkError, fetch, link_key, normalize_link};
pub use ics::{Feed, parse_feed};
pub use meeting::find_meeting;
pub use model::{CalendarRef, Occurrence, OpenWith};
pub use next::next_items;
pub use refresh::Refresher;
pub use state::{LinkStatus, Shared, State};

/// The commands' provider.
pub const PROVIDER: &str = "calendar";
/// The next-event items' provider.
pub const NEXT_PROVIDER: &str = "calendar-next";

/// Wake-up token of the minute tick.
pub const TICK: u64 = 1;
/// Wake-up token of a finished refresh pass.
pub const REFRESHED: u64 = 2;

/// The wall clock moved this much past an expected tick: the machine slept, refresh now.
const SLEEP_JUMP: Duration = Duration::from_secs(2 * 60);

/// Where the module reads its settings and keeps its cache.
pub struct CalendarConfig {
    pub config_file: PathBuf,
    /// The cache lives in `calendar/` here.
    pub data_dir: PathBuf,
}

/// What tests replace: the clock, the zone, how URLs are opened and how links are fetched.
#[derive(Clone, Copy)]
pub struct Env {
    pub now: fn() -> DateTime<Utc>,
    pub tz: chrono_tz::Tz,
    pub open: fn(&str) -> anyhow::Result<()>,
    pub fetch: fn(&str) -> Result<String, FetchError>,
}

impl Env {
    /// The system clock and zone (UTC when the zone is unknown), the desktop's URL opener,
    /// the network.
    pub fn system() -> Env {
        Env {
            now: Utc::now,
            tz: local_zone(),
            open: tomakast_platform::open::open_url,
            fetch: fetch::fetch,
        }
    }
}

fn local_zone() -> chrono_tz::Tz {
    match iana_time_zone::get_timezone().map(|name| name.parse::<chrono_tz::Tz>()) {
        Ok(Ok(tz)) => tz,
        _ => {
            tracing::warn!("calendar: the local time zone is unknown; using UTC");
            chrono_tz::UTC
        }
    }
}

/// Both modules, sharing one state; register both, pin and exempt [`NEXT_PROVIDER`].
pub fn modules(config: CalendarConfig) -> (CalendarModule, NextEventModule) {
    modules_with(config, Env::system())
}

/// [`modules`] with `env` given.
pub fn modules_with(config: CalendarConfig, env: Env) -> (CalendarModule, NextEventModule) {
    let shared: Shared = Arc::new(Mutex::new(State::new(env)));
    let cache = Cache::new(&config.data_dir);
    let calendar = CalendarModule {
        config,
        cache,
        shared: shared.clone(),
        config_mtime: None,
        refresher: None,
        tick_stop: None,
    };
    (calendar, NextEventModule { shared })
}

/// The `calendar` module: the My Schedule and Calendars commands, the feeds, the tick.
pub struct CalendarModule {
    config: CalendarConfig,
    cache: Cache,
    shared: Shared,
    /// The config file's modification time when `[calendar]` was last read.
    config_mtime: Option<SystemTime>,
    refresher: Option<Refresher>,
    /// Dropped with the module: the tick thread ends.
    tick_stop: Option<mpsc::Sender<()>>,
}

impl CalendarModule {
    /// The state both modules share.
    pub fn shared(&self) -> Shared {
        self.shared.clone()
    }

    /// Reads `[calendar]` and every link's cached feed; starts no thread.
    pub fn load(&mut self) {
        self.reload();
    }

    fn config_mtime(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.config.config_file)
            .and_then(|m| m.modified())
            .ok()
    }

    /// Reads `[calendar]` again; links new to the module get their cached feed. Returns
    /// whether a link was added. On an unreadable file the last settings stay.
    fn reload(&mut self) -> bool {
        self.config_mtime = self.config_mtime();
        let settings = match Settings::load(&self.config.config_file) {
            Ok(settings) => settings.calendar,
            Err(_) => {
                // The error may quote the file, links included: not logged.
                tracing::warn!(
                    "calendar: the config file does not load; keeping the last settings"
                );
                return false;
            }
        };
        let (added, env) = {
            let mut state = state::lock(&self.shared);
            (state.apply_settings(settings), state.env)
        };
        let feeds: Vec<_> = added
            .iter()
            .filter_map(|link| state::read_cached(&self.cache, link, &env).map(|f| (link, f)))
            .collect();
        let mut state = state::lock(&self.shared);
        for (link, feed) in feeds {
            state.store_feed(link, feed);
        }
        !added.is_empty()
    }
}

fn command(local: &str, title: &str, keywords: &[&str]) -> Item {
    Item {
        id: ItemId::new(PROVIDER, local),
        title: title.into(),
        subtitle: None,
        keywords: keywords.iter().map(|&k| k.to_owned()).collect(),
        icon: Some(Icon::Named("calendar".into())),
        kind: ItemKind::Command,
        actions: vec![Action {
            id: "open".into(),
            title: "Open".into(),
            shortcut: None,
        }],
        source: None,
    }
}

fn command_items() -> Vec<Item> {
    vec![
        command(
            "schedule",
            "My Schedule",
            &[
                "schedule for today",
                "today",
                "agenda",
                "calendar",
                "events",
            ],
        ),
        command(
            "calendars",
            "Calendars",
            &["manage calendars", "add calendar", "calendar links"],
        ),
    ]
}

/// Time to the next minute boundary of the wall clock, a little past it, at least a second.
fn until_next_minute(now: SystemTime) -> Duration {
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let into = Duration::from_nanos((since.as_nanos() % 60_000_000_000) as u64);
    (Duration::from_secs(60) - into + Duration::from_millis(50)).max(Duration::from_secs(1))
}

/// Starts the `calendar-tick` thread: wakes the module with [`TICK`] at every minute boundary,
/// and pokes the refresher when the wall clock jumped (the machine slept). It ends when the
/// returned sender is dropped.
fn start_tick(ctx: ModuleContext, refresher: Refresher) -> mpsc::Sender<()> {
    let (stop, rx) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name("calendar-tick".into())
        .spawn(move || {
            loop {
                let wait = until_next_minute(SystemTime::now());
                let expected = SystemTime::now() + wait;
                match rx.recv_timeout(wait) {
                    Err(RecvTimeoutError::Timeout) => {}
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                }
                if SystemTime::now()
                    .duration_since(expected)
                    .is_ok_and(|late| late > SLEEP_JUMP)
                {
                    refresher.poke();
                }
                ctx.wake(TICK);
            }
        });
    if let Err(err) = spawned {
        tracing::error!(%err, "calendar: could not start the tick thread");
    }
    stop
}

impl Module for CalendarModule {
    fn id(&self) -> &str {
        PROVIDER
    }

    fn start(&mut self, ctx: ModuleContext) {
        self.load();
        ctx.replace_items(command_items());
        next::publish(&mut state::lock(&self.shared));
        let wake = ctx.clone();
        let refresher = Refresher::start(
            self.shared.clone(),
            Cache::new(&self.config.data_dir),
            move || wake.wake(REFRESHED),
        );
        self.tick_stop = Some(start_tick(ctx, refresher.clone()));
        self.refresher = Some(refresher);
    }

    fn run_action(&mut self, item: &Item, action_id: &str) -> anyhow::Result<Vec<Effect>> {
        // The My Schedule and Calendars views come with the next change.
        anyhow::bail!(
            "calendar: {} has no view yet ({action_id})",
            item.id.as_str()
        )
    }

    /// The minute tick and a finished refresh: `[calendar]` is read again when the config
    /// file changed, the next-event items are published, the widgets redrawn.
    // ponytail: the config file is polled each minute instead of the spec's `notify` watcher;
    // the module's own writes apply at once, hand edits within a minute; add a watcher if
    // that lag bothers anyone.
    fn on_wake(&mut self, token: u64) -> anyhow::Result<Vec<Effect>> {
        if token != TICK && token != REFRESHED {
            return Ok(Vec::new());
        }
        if self.config_mtime() != self.config_mtime
            && self.reload()
            && let Some(refresher) = &self.refresher
        {
            refresher.poke();
        }
        next::publish(&mut state::lock(&self.shared));
        Ok(vec![
            Effect::RedrawWidget("next".into()),
            Effect::RedrawWidget("today".into()),
        ])
    }
}

/// The `calendar-next` module: the next-event items, from the shared state.
pub struct NextEventModule {
    shared: Shared,
}

impl Module for NextEventModule {
    fn id(&self) -> &str {
        NEXT_PROVIDER
    }

    /// Keeps the context for the calendar module's publications and publishes once now:
    /// the two modules start in either order.
    fn start(&mut self, ctx: ModuleContext) {
        let mut state = state::lock(&self.shared);
        state.next_ctx = Some(ctx);
        next::publish(&mut state);
    }

    fn run_action(&mut self, item: &Item, action_id: &str) -> anyhow::Result<Vec<Effect>> {
        let (occurrence, env) = {
            let state = state::lock(&self.shared);
            (next::published(&state, &item.id), state.env)
        };
        let Some(occurrence) = occurrence else {
            anyhow::bail!("calendar: {} is no longer a next event", item.id.as_str());
        };
        next::run_event_action(&occurrence, action_id, &env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_waits_for_the_next_minute() {
        let at = |secs: u64, millis: u64| {
            UNIX_EPOCH + Duration::from_secs(60 * 1000 + secs) + Duration::from_millis(millis)
        };
        assert_eq!(until_next_minute(at(0, 0)), Duration::from_millis(60_050));
        assert_eq!(until_next_minute(at(20, 0)), Duration::from_millis(40_050));
        // Never a busy loop right before the boundary.
        assert_eq!(until_next_minute(at(59, 990)), Duration::from_secs(1));
    }
}
