//! What both modules share: the settings, the links' state, their events.
//!
//! A link is a secret: `State`, `LinkStatus` and `CalendarSettings` are never logged.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use tomakast_core::CalendarSettings;
use tomakast_core::ModuleContext;

use crate::Env;
use crate::agenda::day_start;
use crate::fetch::{Cache, link_key, normalize_link};
use crate::ics::parse_feed;
use crate::model::{Access, Occurrence, SystemCalendar};

/// Days of events held in memory, from the start of today.
const WINDOW_DAYS: i64 = 8;

/// One `[calendar] links` entry as the module last saw it.
#[derive(Clone, PartialEq, Eq)]
pub struct LinkStatus {
    pub link: String,
    /// The feed's name (`X-WR-CALNAME`, else the link's host); `None` until a feed was read.
    pub name: Option<String>,
    /// The last successful fetch.
    pub updated: Option<DateTime<Utc>>,
    /// Why the last fetch failed (a [`crate::FetchError`] text, never the link).
    pub error: Option<String>,
    /// What the events in memory were read for; `None` until a feed was read.
    pub basis: Option<Basis>,
}

/// Names the calendar, never the link.
impl std::fmt::Debug for LinkStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.name.clone().unwrap_or_else(|| link_host(&self.link));
        f.debug_struct("LinkStatus")
            .field("calendar", &name)
            .field("key", &&link_key(&self.link)[..8])
            .field("updated", &self.updated)
            .field("error", &self.error)
            .finish()
    }
}

impl LinkStatus {
    pub fn new(link: &str) -> LinkStatus {
        LinkStatus {
            link: link.to_owned(),
            name: None,
            updated: None,
            error: None,
            basis: None,
        }
    }
}

pub struct State {
    pub settings: CalendarSettings,
    /// One per `settings.links` entry, in that order.
    pub links: Vec<LinkStatus>,
    /// The events of each link, by `link_key`.
    pub feeds: BTreeMap<String, Vec<Occurrence>>,
    /// The system's calendar access (EventKit, macOS, in the app bundle); `NotDetermined`
    /// wherever nothing was asked.
    pub access: Access,
    /// The system's calendars, by account.
    pub system_calendars: Vec<SystemCalendar>,
    /// The system calendars' events, the hidden ones left out.
    pub system: Vec<Occurrence>,
    pub env: Env,
    /// The `calendar-next` module's context, once that module started.
    pub next_ctx: Option<ModuleContext>,
    /// The events behind the published next-event items, slot 1 first.
    pub next: Vec<Occurrence>,
}

pub type Shared = Arc<Mutex<State>>;

/// Locks `shared`; a panic elsewhere does not make the state unusable.
pub fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl State {
    pub fn new(env: Env) -> State {
        State {
            settings: CalendarSettings::default(),
            links: Vec::new(),
            feeds: BTreeMap::new(),
            access: Access::NotDetermined,
            system_calendars: Vec::new(),
            system: Vec::new(),
            env,
            next_ctx: None,
            next: Vec::new(),
        }
    }

    /// The events of every calendar not hidden: the links' feeds, then the system's.
    pub fn occurrences(&self) -> Vec<Occurrence> {
        let hidden = &self.settings.hidden;
        let feeds = self
            .feeds
            .iter()
            .filter(|(key, _)| !hidden.contains(key))
            .flat_map(|(_, occurrences)| occurrences);
        let system = self
            .system
            .iter()
            .filter(|o| !hidden.contains(&o.calendar.key));
        feeds.chain(system).cloned().collect()
    }

    /// Takes `settings`: links no longer listed lose their status and events, new ones get a
    /// fresh status. Returns the new links.
    pub fn apply_settings(&mut self, mut settings: CalendarSettings) -> Vec<String> {
        settings.links = unique_links(settings.links);
        let mut old = std::mem::take(&mut self.links);
        let mut added = Vec::new();
        self.links = settings
            .links
            .iter()
            .map(|link| match old.iter().position(|s| &s.link == link) {
                Some(i) => old.swap_remove(i),
                None => {
                    added.push(link.clone());
                    LinkStatus::new(link)
                }
            })
            .collect();
        let keys: Vec<String> = settings.links.iter().map(|l| link_key(l)).collect();
        self.feeds.retain(|key, _| keys.contains(key));
        self.settings = settings;
        added
    }

    /// Stores a feed read for `link` (fetched or from the cache); ignored when the link is
    /// no longer listed.
    pub fn store_feed(&mut self, link: &str, feed: LinkFeed) {
        let Some(status) = self.links.iter_mut().find(|s| s.link == link) else {
            return;
        };
        status.name = Some(feed.name);
        status.basis = Some(feed.basis);
        self.feeds.insert(link_key(link), feed.occurrences);
    }

    /// Takes the system's zone now, and reads again from its cached copy each feed read for
    /// another window or zone: the day moved on, or the machine travelled. Offline the fetch
    /// would not do it. Without a cached copy that parses, the events in memory stay.
    pub fn follow_zone_and_day(&mut self, cache: &Cache) {
        let tz = (self.env.zone)();
        if tz != self.env.tz {
            tracing::info!(from = %self.env.tz, to = %tz, "calendar: the time zone changed");
            self.env.tz = tz;
        }
        let now = basis(&self.env);
        let env = self.env;
        let stale: Vec<String> = self
            .links
            .iter_mut()
            .filter(|s| s.basis.is_some_and(|b| b != now))
            .map(|s| {
                // Not tried again until the window or zone moves again.
                s.basis = Some(now);
                s.link.clone()
            })
            .collect();
        for link in stale {
            if let Some(feed) = read_cached(cache, &link, &env) {
                self.store_feed(&link, feed);
            }
        }
    }

    /// The status of `link`, if it is listed.
    pub fn status_mut(&mut self, link: &str) -> Option<&mut LinkStatus> {
        self.links.iter_mut().find(|s| s.link == link)
    }
}

/// `links` in their normalized form (an entry that does not normalize stays as written), each
/// once: a hand-edited duplicate is one calendar.
fn unique_links(links: Vec<String>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for link in links {
        let link = normalize_link(&link).unwrap_or(link);
        if !unique.contains(&link) {
            unique.push(link);
        }
    }
    unique
}

/// A link's feed as the module keeps it.
pub struct LinkFeed {
    pub name: String,
    pub occurrences: Vec<Occurrence>,
    pub basis: Basis,
}

/// What a feed's events depend on besides the feed: the window's start (the day) and the zone
/// (all-day and floating times).
pub type Basis = (DateTime<Utc>, Tz);

/// The window's start and the zone, now.
pub fn basis(env: &Env) -> Basis {
    (window(env).start, env.tz)
}

/// Start of today (local) to [`WINDOW_DAYS`] ahead.
pub fn window(env: &Env) -> Range<DateTime<Utc>> {
    let now = (env.now)();
    let start = day_start(now.with_timezone(&env.tz).date_naive(), env.tz);
    start..start + Duration::days(WINDOW_DAYS)
}

/// The link's host: the name of a feed without `X-WR-CALNAME`. The rest of the link (its
/// secret part) never shows.
pub fn link_host(link: &str) -> String {
    url::Url::parse(link)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "Calendar".to_owned())
}

/// Parses `body`, the feed of `link`, over today's window; a feed with no name is named by
/// the link's host.
pub fn read_feed(body: &str, link: &str, env: &Env) -> anyhow::Result<LinkFeed> {
    let window = window(env);
    let basis = (window.start, env.tz);
    let feed = parse_feed(body, &link_key(link), window, env.tz)?;
    let name = feed.name.unwrap_or_else(|| link_host(link));
    let mut occurrences = feed.occurrences;
    for o in &mut occurrences {
        if o.calendar.name.is_empty() {
            o.calendar.name.clone_from(&name);
        }
    }
    Ok(LinkFeed {
        name,
        occurrences,
        basis,
    })
}

/// The cached feed of `link`, if there is one and it parses.
pub fn read_cached(cache: &Cache, link: &str, env: &Env) -> Option<LinkFeed> {
    let body = cache.load(link)?;
    match read_feed(&body, link, env) {
        Ok(feed) => Some(feed),
        Err(_) => {
            tracing::warn!(
                calendar = &link_key(link)[..8],
                "calendar: the cached feed does not parse"
            );
            None
        }
    }
}
