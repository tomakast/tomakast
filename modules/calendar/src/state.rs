//! What both modules share: the settings, the links' state, their events.
//!
//! A link is a secret: `State`, `LinkStatus` and `CalendarSettings` are never logged.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use tomakast_core::CalendarSettings;
use tomakast_core::ModuleContext;

use crate::Env;
use crate::agenda::day_start;
use crate::fetch::{Cache, link_key, normalize_link};
use crate::ics::{Partial, parse_feed};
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
    /// How many feeds were stored for it: a feed read again before a later store is dropped.
    pub stored: u64,
    /// What of the last feed stored was read in part; warned about when it changes.
    pub partial: Partial,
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
            stored: 0,
            partial: Partial::default(),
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
    /// Where the refresh thread is, for the toasts of an asked-for refresh.
    pub pass: Pass,
}

/// The refresh thread's passes, numbered from 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pass {
    /// The last pass that started.
    pub started: u64,
    /// The last pass that ended.
    pub ended: u64,
    /// The link the started pass is on and how many it fetches (from 1); `(0, 0)` before
    /// its first.
    pub link: (usize, usize),
}

pub type Shared = Arc<Mutex<State>>;

/// Locks `shared`; a panic elsewhere does not make the state unusable.
pub fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Collapses the copies of one event, the same UID and start instant, into one: the user's
/// decision of 2026-12-07. Never matched on title or time alone. The kept copy is the first
/// from EventKit (the system's own account, and it opens in Calendar.app), else the first in
/// order; it keeps its own fields and place in the order. Nothing the copies carry decides
/// which wins: a feed can claim any UID, so its content (a meeting link, say) must never
/// displace the copy the user already trusts. Items are `(occurrence, from EventKit)`.
fn merge_copies<'a>(items: impl Iterator<Item = (&'a Occurrence, bool)>) -> Vec<Occurrence> {
    let mut kept: Vec<(&Occurrence, bool)> = Vec::new();
    let mut seen: HashMap<(&str, DateTime<Utc>), usize> = HashMap::new();
    for (o, system) in items {
        if o.uid.is_empty() {
            kept.push((o, system));
            continue;
        }
        match seen.entry((o.uid.as_str(), o.start)) {
            Entry::Vacant(e) => {
                e.insert(kept.len());
                kept.push((o, system));
            }
            Entry::Occupied(e) => {
                let slot = &mut kept[*e.get()];
                if system && !slot.1 {
                    *slot = (o, system);
                }
            }
        }
    }
    kept.into_iter().map(|(o, _)| o.clone()).collect()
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
            pass: Pass::default(),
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
        merge_copies(feeds.map(|o| (o, false)).chain(system.map(|o| (o, true))))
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
    /// no longer listed. What was read in part is a warning when it changed for the link (a
    /// feed is read every 5 minutes), else debug.
    pub fn store_feed(&mut self, link: &str, feed: LinkFeed) {
        let Some(status) = self.links.iter_mut().find(|s| s.link == link) else {
            return;
        };
        let partial = &feed.partial;
        if !partial.is_empty() {
            let (zones, invalid, out_of_range, capped, budget_spent) = (
                &partial.unknown_zones,
                partial.invalid,
                partial.out_of_range,
                partial.capped,
                partial.budget_spent,
            );
            // Unknown zones are read as local time; invalid and out-of-range events are
            // skipped; a capped series loses its later instances; with the budget spent, the
            // later series are skipped.
            if *partial != status.partial {
                tracing::warn!(calendar = %feed.name, unknown_zones = ?zones, invalid,
                    out_of_range, capped, budget_spent, "calendar: the feed is read in part");
            } else {
                tracing::debug!(calendar = %feed.name, unknown_zones = ?zones, invalid,
                    out_of_range, capped, budget_spent, "calendar: the feed is read in part");
            }
        }
        status.partial = feed.partial;
        status.name = Some(feed.name);
        status.basis = Some(feed.basis);
        status.stored += 1;
        self.feeds.insert(link_key(link), feed.occurrences);
    }

    /// Takes the system's zone now (the last one stays when it cannot be read), and finds the
    /// feeds read for another window or zone: the day moved on, or the machine travelled. Each
    /// is marked read for now, so a cache that does not parse is not tried again until the
    /// window or zone moves again.
    pub fn stale_feeds(&mut self) -> StaleFeeds {
        let mut zone_changed = false;
        if let Some(tz) = (self.env.zone)()
            && tz != self.env.tz
        {
            tracing::info!(from = %self.env.tz, to = %tz, "calendar: the time zone changed");
            self.env.tz = tz;
            zone_changed = true;
        }
        let now = basis(&self.env);
        let links = self
            .links
            .iter_mut()
            .filter(|s| s.basis.is_some_and(|b| b != now))
            .map(|s| {
                s.basis = Some(now);
                (s.link.clone(), s.stored)
            })
            .collect();
        StaleFeeds {
            zone_changed,
            links,
            env: self.env,
        }
    }

    /// Stores `feed`, read again for `link` without the lock, unless a feed was stored for it
    /// since [`stale_feeds`](Self::stale_feeds) counted `stored` (a refresh pass): that one
    /// is newer. Returns whether it was stored.
    pub fn store_reread(&mut self, link: &str, stored: u64, feed: LinkFeed) -> bool {
        let current = self
            .links
            .iter()
            .any(|s| s.link == link && s.stored == stored);
        if current {
            self.store_feed(link, feed);
        }
        current
    }

    /// The status of `link`, if it is listed.
    pub fn status_mut(&mut self, link: &str) -> Option<&mut LinkStatus> {
        self.links.iter_mut().find(|s| s.link == link)
    }
}

/// What [`State::stale_feeds`] found.
pub struct StaleFeeds {
    /// The system's zone changed.
    pub zone_changed: bool,
    /// The links to read again, each with its [`LinkStatus::stored`] count then.
    pub links: Vec<(String, u64)>,
    /// The env to read them with.
    pub env: Env,
}

/// Follows the system's zone and the day: each feed read for another window or zone is read
/// again from its cached copy (offline the fetch would not do it), without the lock held while
/// parsing. Without a cached copy that parses, the events in memory stay. Returns whether the
/// zone changed.
pub fn follow_zone_and_day(shared: &Shared, cache: &Cache) -> bool {
    let stale = lock(shared).stale_feeds();
    let feeds: Vec<_> = stale
        .links
        .into_iter()
        .filter_map(|(link, stored)| {
            let feed = read_cached(cache, &link, &stale.env)?;
            Some((link, stored, feed))
        })
        .collect();
    let mut state = lock(shared);
    for (link, stored, feed) in feeds {
        state.store_reread(&link, stored, feed);
    }
    stale.zone_changed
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
    pub partial: Partial,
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
        partial: feed.partial,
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

#[cfg(test)]
mod merge_tests {
    use super::*;
    use crate::model::{CalendarRef, OpenWith};

    fn env() -> Env {
        Env {
            now: Utc::now,
            tz: chrono_tz::UTC,
            zone: || None,
            open: |_| Ok(()),
            fetch: |_| Ok(String::new()),
        }
    }

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn occ(cal: &str, uid: &str, title: &str, start: &str) -> Occurrence {
        let start = at(start);
        Occurrence {
            id: format!("{cal}:{uid}:{}", start.timestamp()),
            uid: uid.into(),
            calendar: CalendarRef {
                key: cal.into(),
                name: cal.into(),
                color: None,
            },
            title: title.into(),
            start,
            end: start + Duration::hours(1),
            all_day: false,
            location: None,
            notes: None,
            meeting: None,
            cancelled: false,
            declined: false,
            open: OpenWith::Detail,
        }
    }

    fn state(system: Vec<Occurrence>) -> State {
        let mut s = State::new(env());
        s.system = system;
        s
    }

    const T: &str = "2026-12-08T10:00:00Z";

    /// Copies are one event only when both the UID and the start agree, in two EventKit
    /// calendars too; the first calendar's copy is kept.
    #[test]
    fn copies_are_one_by_uid_and_start() {
        // (case, the second copy's UID and start, events left)
        for (case, uid, start, left) in [
            ("the same UID and start", "u1", T, 1),
            (
                "the same UID at another start",
                "u1",
                "2026-12-09T10:00:00Z",
                2,
            ),
            ("another UID, the same title and start", "u2", T, 2),
        ] {
            let s = state(vec![
                occ("a", "u1", "Sync", T),
                occ("b", uid, "Sync", start),
            ]);
            let all = s.occurrences();
            assert_eq!(all.len(), left, "{case}");
            assert_eq!(all[0].calendar.key, "a", "{case}");
        }
    }

    #[test]
    fn eventkit_is_kept_then_the_first_and_a_link_decides_nothing() {
        // Two EventKit copies: the first, even when the second has a link.
        let mut with_link = occ("b", "u1", "Sync", T);
        with_link.meeting = Some("https://meet.example/x".into());
        let s = state(vec![occ("a", "u1", "Sync", T), with_link]);
        assert_eq!(s.occurrences()[0].calendar.key, "a");

        // A feed's copy and EventKit's: EventKit's.
        let mut s = state(vec![occ("sys", "u1", "Sync", T)]);
        s.feeds
            .insert("feed".into(), vec![occ("feed", "u1", "Sync", T)]);
        let all = s.occurrences();
        assert_eq!((all.len(), all[0].calendar.key.as_str()), (1, "sys"));

        // A feed claiming the UID with its own link never displaces EventKit's copy.
        let mut spoof = occ("feed", "u1", "Sync", T);
        spoof.meeting = Some("https://evil.example/join".into());
        s.feeds.insert("feed".into(), vec![spoof]);
        let all = s.occurrences();
        assert_eq!(all[0].calendar.key, "sys");
        assert_eq!(all[0].meeting, None);

        // Two feeds: the first in order, whatever the second carries.
        let mut s = state(Vec::new());
        s.feeds
            .insert("f1".into(), vec![occ("f1", "u1", "Sync", T)]);
        let mut linked = occ("f2", "u1", "Sync", T);
        linked.meeting = Some("https://meet.example/x".into());
        s.feeds.insert("f2".into(), vec![linked]);
        assert_eq!(s.occurrences()[0].calendar.key, "f1");
    }

    #[test]
    fn hiding_the_kept_copys_calendar_shows_the_other() {
        let mut s = state(vec![occ("a", "u1", "Sync", T)]);
        s.feeds
            .insert("feed".into(), vec![occ("feed", "u1", "Sync", T)]);
        assert_eq!(s.occurrences()[0].calendar.key, "a");
        s.settings.hidden = vec!["a".into()];
        let all = s.occurrences();
        assert_eq!((all.len(), all[0].calendar.key.as_str()), (1, "feed"));
    }
}
