//! The two modules over a temp data dir and config file, with the clock fixed and feeds
//! injected into the shared state (no thread, no network).

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration as StdDuration, SystemTime};

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Europe::{Berlin, London};
use chrono_tz::Tz;
use tomakast_core::CalendarSettings;
use tomakast_core::{Effect, ItemKind, Module};
use tomakast_module_calendar::refresh::refresh_once;
use tomakast_module_calendar::state::read_feed;
use tomakast_module_calendar::{
    Cache, CalendarConfig, CalendarModule, CalendarRef, Env, FetchError, NextEventModule,
    Occurrence, OpenWith, REFRESHED, State, TICK, link_key, modules_with, next_items,
};

const LINK: &str = "https://calendar.example.com/private-secret/basic.ics";

/// 2026-12-09T08:40Z, 09:40 in Berlin: twenty minutes before the standup.
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 9, 8, 40, 0).unwrap()
}

fn no_open(_: &str) -> anyhow::Result<()> {
    Ok(())
}

fn unreachable_fetch(_: &str) -> Result<String, FetchError> {
    Err(FetchError::Unreachable)
}

fn berlin() -> Option<Tz> {
    Some(Berlin)
}

fn env() -> Env {
    Env {
        now,
        tz: Berlin,
        zone: berlin,
        open: no_open,
        fetch: unreachable_fetch,
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    config_file: std::path::PathBuf,
    data_dir: std::path::PathBuf,
    cal: CalendarModule,
    next: NextEventModule,
}

fn setup(config: &str) -> Setup {
    setup_with(config, env())
}

fn setup_with(config: &str, env: Env) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join("config.toml");
    std::fs::write(&config_file, config).unwrap();
    let data_dir = dir.path().join("data");
    let (cal, next) = modules_with(
        CalendarConfig {
            config_file: config_file.clone(),
            data_dir: data_dir.clone(),
        },
        env,
    );
    Setup {
        _dir: dir,
        config_file,
        data_dir,
        cal,
        next,
    }
}

fn standup(meeting: Option<&str>) -> Occurrence {
    Occurrence {
        id: format!("{}:standup:0", link_key(LINK)),
        uid: "standup".into(),
        calendar: CalendarRef {
            key: link_key(LINK),
            name: "Work".into(),
            color: Some("#3366ff".into()),
        },
        title: "Standup".into(),
        start: Utc.with_ymd_and_hms(2026, 12, 9, 9, 0, 0).unwrap(),
        end: Utc.with_ymd_and_hms(2026, 12, 9, 9, 30, 0).unwrap(),
        all_day: false,
        location: None,
        notes: None,
        meeting: meeting.map(str::to_owned),
        cancelled: false,
        declined: false,
        open: OpenWith::Detail,
    }
}

fn with_state<T>(cal: &CalendarModule, f: impl FnOnce(&mut State) -> T) -> T {
    let shared = cal.shared();
    let mut state = shared.lock().unwrap();
    f(&mut state)
}

fn inject(cal: &CalendarModule, occurrences: Vec<Occurrence>) {
    with_state(cal, |s| {
        s.settings.links = vec![LINK.to_string()];
        s.feeds.insert(link_key(LINK), occurrences);
    });
}

fn action_ids(item: &tomakast_core::Item) -> Vec<&str> {
    item.actions.iter().map(|a| a.id.as_str()).collect()
}

#[test]
fn next_item_for_event_in_lead_time() {
    let s = setup("");
    inject(
        &s.cal,
        vec![standup(Some("https://meet.google.com/abc-defg-hij"))],
    );
    let items = with_state(&s.cal, |s| next_items(s));
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.id.as_str(), "calendar-next/1");
    assert_eq!(item.title, "Standup");
    assert_eq!(
        item.subtitle.as_deref(),
        Some("in 20 min \u{b7} 10:00\u{2013}10:30")
    );
    assert_eq!(item.kind, ItemKind::Command);
    assert_eq!(item.source.as_deref(), Some("Work"));
    assert_eq!(item.actions[0].title, "Join Meeting");
    assert_eq!(
        action_ids(item),
        ["join", "open", "copy-link", "copy-details"]
    );
    let titles: Vec<&str> = item.actions.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            "Join Meeting",
            "Open Event",
            "Copy Meeting Link",
            "Copy Event Details"
        ]
    );

    // Without a meeting link: Open Event leads, no link to copy.
    inject(&s.cal, vec![standup(None)]);
    let items = with_state(&s.cal, |s| next_items(s));
    assert_eq!(items[0].actions[0].title, "Open Event");
    assert_eq!(action_ids(&items[0]), ["open", "copy-details"]);
}

#[test]
fn no_next_item_when_off() {
    let s = setup("");
    inject(&s.cal, vec![standup(None)]);
    with_state(&s.cal, |s| s.settings.next_event = None);
    assert!(with_state(&s.cal, |s| next_items(s)).is_empty());
}

#[test]
fn hidden_link_events_are_left_out() {
    let s = setup("");
    inject(&s.cal, vec![standup(None)]);
    with_state(&s.cal, |s| s.settings.hidden = vec![link_key(LINK)]);
    assert!(with_state(&s.cal, |s| next_items(s)).is_empty());
    assert!(with_state(&s.cal, |s| s.occurrences()).is_empty());
}

const FEED: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//test//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup@test\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261209T090000Z\r\n\
DTEND:20261209T093000Z\r\n\
SUMMARY:Standup\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

fn config_with(next_event: &str) -> String {
    format!("[calendar]\nnext_event = \"{next_event}\"\nlinks = [\"{LINK}\"]\n")
}

#[test]
fn failed_fetch_keeps_cached_feed() {
    let mut s = setup(&config_with("30m"));
    Cache::new(&s.data_dir).store(LINK, FEED).unwrap();
    s.cal.load();
    let cached = with_state(&s.cal, |s| s.occurrences());
    assert_eq!(cached.len(), 1);
    assert_eq!(cached[0].title, "Standup");
    // No X-WR-CALNAME: the calendar is named by the link's host, never by the link.
    assert_eq!(cached[0].calendar.name, "calendar.example.com");

    refresh_once(&s.cal.shared(), &Cache::new(&s.data_dir));

    assert_eq!(with_state(&s.cal, |s| s.occurrences()), cached);
    let status = with_state(&s.cal, |s| s.links.clone());
    assert_eq!(status.len(), 1);
    assert_eq!(
        status[0].error.as_deref(),
        Some("Could not reach the calendar")
    );
    assert_eq!(status[0].name.as_deref(), Some("calendar.example.com"));
}

fn touch_later(path: &Path) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() + StdDuration::from_secs(5))
        .unwrap();
}

#[test]
fn config_change_applies_on_tick() {
    let mut s = setup(&config_with("30m"));
    s.cal.load();
    inject(&s.cal, vec![standup(None)]);
    s.cal.on_wake(TICK).unwrap();
    assert_eq!(with_state(&s.cal, |s| next_items(s)).len(), 1);

    std::fs::write(&s.config_file, config_with("off")).unwrap();
    touch_later(&s.config_file);
    let effects = s.cal.on_wake(TICK).unwrap();

    assert!(with_state(&s.cal, |s| next_items(s)).is_empty());
    // The feed of a link still configured is kept.
    assert_eq!(with_state(&s.cal, |s| s.occurrences()).len(), 1);
    assert!(effects.contains(&Effect::RedrawWidget("next".into())));
    assert!(effects.contains(&Effect::RedrawWidget("today".into())));
}

#[test]
fn next_actions_copy_and_open_detail() {
    let s = setup("");
    let mut next = s.next;
    inject(
        &s.cal,
        vec![standup(Some("https://meet.google.com/abc-defg-hij"))],
    );
    // What the core would have shown: the published item of slot 1.
    let item = with_state(&s.cal, |s| {
        tomakast_module_calendar::next::publish(s);
        next_items(s).remove(0)
    });

    let effects = next.run_action(&item, "copy-link").unwrap();
    assert_eq!(
        effects[0],
        Effect::CopyText("https://meet.google.com/abc-defg-hij".into())
    );
    assert!(matches!(&effects[1], Effect::Toast(t) if t.title == "Meeting link copied"));

    let effects = next.run_action(&item, "copy-details").unwrap();
    let Effect::CopyText(text) = &effects[0] else {
        panic!("{effects:?}")
    };
    assert!(text.contains("Standup"));
    assert!(text.contains("10:00\u{2013}10:30"));

    let effects = next.run_action(&item, "join").unwrap();
    assert_eq!(effects, [Effect::CloseWindow]);

    let effects = next.run_action(&item, "open").unwrap();
    assert!(
        matches!(&effects[0], Effect::PushView(tomakast_core::View::Detail(d)) if d.title == "Standup")
    );
}

/// The standup at 09:00Z and lunch at 12:00 floating (local) time.
const FLOATING_FEED: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//test//EN\r\n\
BEGIN:VEVENT\r\n\
UID:standup@test\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261209T090000Z\r\n\
DTEND:20261209T093000Z\r\n\
SUMMARY:Standup\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:lunch@test\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261209T120000\r\n\
DTEND:20261209T130000\r\n\
SUMMARY:Lunch\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

static IN_LONDON: AtomicBool = AtomicBool::new(false);

fn travelling_zone() -> Option<Tz> {
    Some(if IN_LONDON.load(Ordering::SeqCst) {
        London
    } else {
        Berlin
    })
}

fn start_of(occurrences: &[Occurrence], title: &str) -> DateTime<Utc> {
    occurrences.iter().find(|o| o.title == title).unwrap().start
}

#[test]
fn a_new_zone_moves_the_times_on_the_next_wake() {
    let mut s = setup_with(
        &config_with("30m"),
        Env {
            zone: travelling_zone,
            ..env()
        },
    );
    Cache::new(&s.data_dir).store(LINK, FLOATING_FEED).unwrap();
    s.cal.load();
    s.cal.on_wake(TICK).unwrap();
    let subtitle = |s: &Setup| with_state(&s.cal, |s| next_items(s)[0].subtitle.clone());
    assert_eq!(
        subtitle(&s).as_deref(),
        Some("in 20 min \u{b7} 10:00\u{2013}10:30")
    );
    let lunch = start_of(&with_state(&s.cal, |s| s.occurrences()), "Lunch");
    assert_eq!(lunch, Utc.with_ymd_and_hms(2026, 12, 9, 11, 0, 0).unwrap());

    IN_LONDON.store(true, Ordering::SeqCst);
    s.cal.on_wake(TICK).unwrap();

    assert_eq!(
        subtitle(&s).as_deref(),
        Some("in 20 min \u{b7} 09:00\u{2013}09:30")
    );
    // A floating time is read again, from the cache, in the new zone.
    let lunch = start_of(&with_state(&s.cal, |s| s.occurrences()), "Lunch");
    assert_eq!(lunch, Utc.with_ymd_and_hms(2026, 12, 9, 12, 0, 0).unwrap());
}

/// A standup every day at 09:00Z.
const DAILY_FEED: &str = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//test//EN\r\n\
BEGIN:VEVENT\r\n\
UID:daily@test\r\n\
DTSTAMP:20261201T000000Z\r\n\
DTSTART:20261201T090000Z\r\n\
DTEND:20261201T093000Z\r\n\
RRULE:FREQ=DAILY\r\n\
SUMMARY:Standup\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

static DAYS_LATER: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

fn moving_now() -> DateTime<Utc> {
    now() + chrono::Duration::days(DAYS_LATER.load(Ordering::SeqCst))
}

#[test]
fn offline_for_days_the_cached_feed_follows_the_window() {
    let mut s = setup_with(
        &config_with("30m"),
        Env {
            now: moving_now,
            ..env()
        },
    );
    Cache::new(&s.data_dir).store(LINK, DAILY_FEED).unwrap();
    s.cal.load();
    let last = |s: &Setup| {
        with_state(&s.cal, |s| s.occurrences())
            .iter()
            .map(|o| o.start)
            .max()
    };
    assert_eq!(
        last(&s),
        Some(Utc.with_ymd_and_hms(2026, 12, 16, 9, 0, 0).unwrap())
    );

    DAYS_LATER.store(3, Ordering::SeqCst);
    // The fetch fails (offline); the pass's wake reads the cached copy for the new window.
    refresh_once(&s.cal.shared(), &Cache::new(&s.data_dir));
    s.cal.on_wake(REFRESHED).unwrap();

    assert_eq!(
        last(&s),
        Some(Utc.with_ymd_and_hms(2026, 12, 19, 9, 0, 0).unwrap())
    );
    let status = with_state(&s.cal, |s| s.links[0].error.clone());
    assert_eq!(status.as_deref(), Some("Could not reach the calendar"));
}

fn feed_fetch(_: &str) -> Result<String, FetchError> {
    Ok(FEED.to_owned())
}

#[test]
fn refresh_stores_a_fetched_feed() {
    let mut s = setup_with(
        &config_with("30m"),
        Env {
            fetch: feed_fetch,
            ..env()
        },
    );
    s.cal.load();
    with_state(&s.cal, |s| {
        s.links[0].error = Some("Could not reach the calendar".into())
    });

    refresh_once(&s.cal.shared(), &Cache::new(&s.data_dir));

    let occurrences = with_state(&s.cal, |s| s.occurrences());
    assert_eq!(occurrences.len(), 1);
    assert_eq!(occurrences[0].title, "Standup");
    let status = with_state(&s.cal, |s| s.links[0].clone());
    assert_eq!(status.updated, Some(now()));
    assert_eq!(status.error, None);
    assert_eq!(status.name.as_deref(), Some("calendar.example.com"));
    assert_eq!(Cache::new(&s.data_dir).load(LINK).as_deref(), Some(FEED));
}

static FETCHES: AtomicUsize = AtomicUsize::new(0);

fn counting_fetch(_: &str) -> Result<String, FetchError> {
    FETCHES.fetch_add(1, Ordering::SeqCst);
    Ok(FEED.to_owned())
}

#[test]
fn a_link_fetched_a_moment_ago_is_not_fetched_again() {
    let mut s = setup_with(
        &config_with("30m"),
        Env {
            fetch: counting_fetch,
            ..env()
        },
    );
    s.cal.load();
    let refresh_after = |s: &Setup, updated: DateTime<Utc>| {
        with_state(&s.cal, |s| s.links[0].updated = Some(updated));
        refresh_once(&s.cal.shared(), &Cache::new(&s.data_dir));
        FETCHES.load(Ordering::SeqCst)
    };
    // Just added (or fetched by the pass before the poke): skipped.
    assert_eq!(refresh_after(&s, now() - chrono::Duration::seconds(30)), 0);
    assert_eq!(refresh_after(&s, now() - chrono::Duration::minutes(2)), 1);
    // A time ahead of the clock (a cache file's, the clock set back) is not fresh.
    assert_eq!(refresh_after(&s, now() + chrono::Duration::days(1)), 2);
}

static ZONE_UNREADABLE: AtomicBool = AtomicBool::new(false);

fn flaky_zone() -> Option<Tz> {
    (!ZONE_UNREADABLE.load(Ordering::SeqCst)).then_some(Berlin)
}

#[test]
fn an_unreadable_zone_keeps_the_last_one() {
    let mut s = setup_with(
        &config_with("30m"),
        Env {
            zone: flaky_zone,
            ..env()
        },
    );
    Cache::new(&s.data_dir).store(LINK, FLOATING_FEED).unwrap();
    s.cal.load();
    s.cal.on_wake(TICK).unwrap();
    let lunch = |s: &Setup| start_of(&with_state(&s.cal, |s| s.occurrences()), "Lunch");
    assert_eq!(
        lunch(&s),
        Utc.with_ymd_and_hms(2026, 12, 9, 11, 0, 0).unwrap()
    );

    ZONE_UNREADABLE.store(true, Ordering::SeqCst);
    s.cal.on_wake(TICK).unwrap();

    // Not read again in UTC (and back once the zone reads again).
    assert_eq!(with_state(&s.cal, |s| s.env.tz), Berlin);
    assert_eq!(
        lunch(&s),
        Utc.with_ymd_and_hms(2026, 12, 9, 11, 0, 0).unwrap()
    );
}

static IN_LONDON_TOO: AtomicBool = AtomicBool::new(false);

fn travelling_zone_too() -> Option<Tz> {
    Some(if IN_LONDON_TOO.load(Ordering::SeqCst) {
        London
    } else {
        Berlin
    })
}

/// A feed read again from the cache (without the lock) is dropped when a refresh pass stored
/// one meanwhile: that one is newer.
#[test]
fn a_reread_older_than_a_store_is_dropped() {
    let mut state = State::new(Env {
        zone: travelling_zone_too,
        ..env()
    });
    state.apply_settings(CalendarSettings {
        links: vec![LINK.to_owned()],
        ..CalendarSettings::default()
    });
    let feed = read_feed(FLOATING_FEED, LINK, &state.env).unwrap();
    state.store_feed(LINK, feed);

    IN_LONDON_TOO.store(true, Ordering::SeqCst);
    let stale = state.stale_feeds();
    assert!(stale.zone_changed);
    assert_eq!(stale.links.len(), 1);
    let (link, stored) = stale.links[0].clone();
    let reread = || read_feed(FLOATING_FEED, &link, &stale.env).unwrap();

    // A refresh pass stores the feed (without lunch) before the reread comes back.
    state.store_feed(LINK, read_feed(FEED, LINK, &stale.env).unwrap());
    assert!(!state.store_reread(&link, stored, reread()));
    let titles: Vec<String> = state.occurrences().into_iter().map(|o| o.title).collect();
    assert_eq!(titles, ["Standup"]);

    // With nothing stored meanwhile, the reread is kept.
    let stored = stale.links[0].1 + 1;
    assert!(state.store_reread(&link, stored, reread()));
    assert_eq!(state.occurrences().len(), 2);
}
