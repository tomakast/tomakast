//! ICS parsing and recurrence expansion against hand-written fixtures.
//!
//! `google_meet.ics` and `fastmail.ics` are shaped after Google Calendar's and Fastmail's
//! public iCal exports (Google: `X-WR-CALNAME`, `X-WR-TIMEZONE`, the "Join with Google Meet"
//! block in `DESCRIPTION`, `X-GOOGLE-CONFERENCE`; Fastmail: the Cyrus `PRODID`, `VTIMEZONE`
//! blocks, `X-APPLE-CALENDAR-COLOR`, `DURATION`), not copied from a real feed.

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use chrono_tz::Europe::Berlin;
use std::ops::Range;
use tomakast_module_calendar::{Feed, Occurrence, parse_feed};

const KEY: &str = "0123abcd";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
}

fn berlin_midnight(y: i32, mo: u32, d: u32) -> DateTime<Utc> {
    Berlin
        .with_ymd_and_hms(y, mo, d, 0, 0, 0)
        .unwrap()
        .with_timezone(&Utc)
}

/// 2026-12-07T00:00 Europe/Berlin, 8 days.
fn window() -> Range<DateTime<Utc>> {
    let start = berlin_midnight(2026, 12, 7);
    start..start + Duration::days(8)
}

fn parse(name: &str) -> Feed {
    parse_in(name, window())
}

fn parse_in(name: &str, window: Range<DateTime<Utc>>) -> Feed {
    parse_feed(&fixture(name), KEY, window, Berlin).unwrap()
}

/// Occurrences starting on the given Berlin date.
fn on_day(feed: &Feed, date: NaiveDate) -> Vec<&Occurrence> {
    feed.occurrences
        .iter()
        .filter(|o| o.start.with_timezone(&Berlin).date_naive() == date)
        .collect()
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn titled<'a>(feed: &'a Feed, title: &str) -> Vec<&'a Occurrence> {
    feed.occurrences
        .iter()
        .filter(|o| o.title == title)
        .collect()
}

#[test]
fn weekly_rule_skips_exdate() {
    let feed = parse("weekly_exdate.ics");
    assert!(on_day(&feed, date(2026, 12, 7)).is_empty(), "{feed:#?}");
    let monday = on_day(&feed, date(2026, 12, 14));
    assert_eq!(monday.len(), 1, "{feed:#?}");
    assert_eq!(monday[0].start, utc(2026, 12, 14, 9, 0));
    assert_eq!(monday[0].end, utc(2026, 12, 14, 9, 30));
    assert_eq!(feed.occurrences.len(), 1, "{feed:#?}");
}

#[test]
fn moved_instance_replaces_original() {
    let feed = parse("moved.ics");
    let ours: Vec<_> = on_day(&feed, date(2026, 12, 7))
        .into_iter()
        .filter(|o| o.id.contains("weekly-1@example.com"))
        .collect();
    assert_eq!(ours.len(), 1, "{feed:#?}");
    assert_eq!(ours[0].start, utc(2026, 12, 7, 14, 0));
    assert_eq!(ours[0].end, utc(2026, 12, 7, 14, 30));
    assert_eq!(ours[0].title, "Weekly sync (moved)");
    // The id keeps the original start, so the instance stays the same item when moved.
    let original = utc(2026, 12, 7, 9, 0).timestamp();
    assert_eq!(ours[0].id, format!("{KEY}:weekly-1@example.com:{original}"));
    // The next week is untouched.
    let next: Vec<_> = on_day(&feed, date(2026, 12, 14))
        .into_iter()
        .filter(|o| o.id.contains("weekly-1@example.com"))
        .collect();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].start, utc(2026, 12, 14, 9, 0));
    // Another series at the same time keeps its own instance.
    let other = titled(&feed, "Other weekly");
    assert_eq!(other.len(), 2, "{feed:#?}");
    assert_eq!(other[0].start, utc(2026, 12, 7, 9, 0));
}

#[test]
fn cancelled_instance_is_marked() {
    let feed = parse("cancelled_instance.ics");
    let first = on_day(&feed, date(2026, 12, 7));
    assert_eq!(first.len(), 1);
    assert!(!first[0].cancelled);
    let second = on_day(&feed, date(2026, 12, 14));
    assert_eq!(second.len(), 1, "{feed:#?}");
    assert!(second[0].cancelled);
}

#[test]
fn all_day_is_local_midnight() {
    let feed = parse("all_day.ics");
    assert_eq!(feed.occurrences.len(), 1);
    let o = &feed.occurrences[0];
    assert!(o.all_day);
    assert_eq!(o.start, berlin_midnight(2026, 12, 8));
    assert_eq!(o.end, berlin_midnight(2026, 12, 9));
}

#[test]
fn dst_keeps_wall_clock() {
    let feed = parse_in("dst.ics", utc(2026, 10, 30, 0, 0)..utc(2026, 11, 4, 0, 0));
    let starts: Vec<_> = feed.occurrences.iter().map(|o| o.start).collect();
    assert!(starts.contains(&utc(2026, 10, 31, 13, 0)), "{starts:?}");
    assert!(starts.contains(&utc(2026, 11, 2, 14, 0)), "{starts:?}");
    assert_eq!(starts.len(), 5, "{starts:?}");
    // And the March change (2026-03-08): 09:00 EST is 14:00Z, 09:00 EDT is 13:00Z.
    let feed = parse_in("dst.ics", utc(2026, 3, 6, 0, 0)..utc(2026, 3, 10, 0, 0));
    let starts: Vec<_> = feed.occurrences.iter().map(|o| o.start).collect();
    assert_eq!(
        starts,
        [
            utc(2026, 3, 6, 14, 0),
            utc(2026, 3, 7, 14, 0),
            utc(2026, 3, 8, 13, 0),
            utc(2026, 3, 9, 13, 0)
        ]
    );
}

#[test]
fn declined_by_owner() {
    let feed = parse("declined.ics");
    assert_eq!(feed.name.as_deref(), Some("me@example.com"));
    assert_eq!(feed.owner.as_deref(), Some("me@example.com"));
    assert!(titled(&feed, "Declined by me")[0].declined);
    assert!(!titled(&feed, "Declined by someone else")[0].declined);
}

#[test]
fn endless_rule_expands_only_in_window() {
    let feed = parse("endless.ics");
    assert_eq!(feed.occurrences.len(), 8, "{feed:#?}");
    let w = window();
    for o in &feed.occurrences {
        assert!(o.start >= w.start && o.start < w.end, "{o:#?}");
        assert_eq!(
            o.start.with_timezone(&Berlin).format("%H:%M").to_string(),
            "09:00"
        );
    }
}

#[test]
fn two_endless_series_both_expand() {
    let feed = parse("two_endless.ics");
    assert_eq!(titled(&feed, "Daily A").len(), 8, "{feed:#?}");
    assert_eq!(titled(&feed, "Daily B").len(), 8, "{feed:#?}");
}

#[test]
fn rdate_instances_honour_exdate_and_overrides() {
    let feed = parse("rdate.ics");
    let starts: Vec<_> = feed
        .occurrences
        .iter()
        .map(|o| (o.start, o.title.as_str()))
        .collect();
    assert_eq!(
        starts,
        [
            (utc(2026, 12, 8, 9, 0), "Workshop"),
            (utc(2026, 12, 10, 15, 0), "Workshop (afternoon)"),
            (utc(2026, 12, 11, 9, 0), "Workshop"),
        ]
    );
}

#[test]
fn count_and_utc_until_end_the_series() {
    let feed = parse("count.ics");
    let mondays: Vec<_> = titled(&feed, "Five Mondays")
        .iter()
        .map(|o| o.start)
        .collect();
    assert_eq!(mondays, [utc(2026, 12, 7, 9, 0)]);
    // UNTIL=20261209T070000Z is exactly the 08:00 Berlin instance on Wednesday.
    let daily: Vec<_> = titled(&feed, "Until Wednesday")
        .iter()
        .map(|o| o.start)
        .collect();
    assert_eq!(
        daily,
        [
            utc(2026, 12, 7, 7, 0),
            utc(2026, 12, 8, 7, 0),
            utc(2026, 12, 9, 7, 0)
        ]
    );
}

#[test]
fn wall_time_in_a_dst_gap_moves_forward() {
    // 02:30 does not exist in Berlin on 2026-03-29; that instance runs at 03:30 CEST.
    let feed = parse_in(
        "dst_gap.ics",
        utc(2026, 3, 28, 0, 0)..utc(2026, 3, 31, 0, 0),
    );
    let starts: Vec<_> = feed.occurrences.iter().map(|o| o.start).collect();
    assert_eq!(
        starts,
        [
            utc(2026, 3, 28, 1, 30),
            utc(2026, 3, 29, 1, 30),
            utc(2026, 3, 30, 0, 30)
        ]
    );
}

/// A time is read in its zone: a floating one in the local zone, one ending in `Z` as UTC,
/// a Windows zone name as its IANA zone, an unknown TZID in the local zone.
#[test]
fn times_are_read_in_their_zone() {
    // (fixture, the event's title where the fixture has more than one, start, end)
    let cases = [
        (
            "floating.ics",
            None,
            utc(2026, 12, 8, 9, 0),
            Some(utc(2026, 12, 8, 10, 0)),
        ),
        (
            "utc.ics",
            None,
            utc(2026, 12, 8, 10, 0),
            Some(utc(2026, 12, 8, 11, 0)),
        ),
        (
            "odd_tzid.ics",
            Some("Outlook zone"),
            utc(2026, 12, 8, 9, 0),
            None,
        ),
        // 10:00 read as Europe/Berlin, the `local` zone.
        (
            "odd_tzid.ics",
            Some("Unknown zone"),
            utc(2026, 12, 9, 9, 0),
            None,
        ),
    ];
    for (fixture, title, start, end) in cases {
        let feed = parse(fixture);
        let found = match title {
            Some(title) => titled(&feed, title),
            None => feed.occurrences.iter().collect(),
        };
        assert_eq!(found.len(), 1, "{fixture} {title:?}");
        assert_eq!(found[0].start, start, "{fixture} {title:?}");
        if let Some(end) = end {
            assert_eq!(found[0].end, end, "{fixture} {title:?}");
        }
    }
}

#[test]
fn meet_link_found_in_description() {
    let feed = parse("google_meet.ics");
    assert_eq!(feed.name.as_deref(), Some("me@example.com"));
    assert_eq!(feed.owner.as_deref(), Some("me@example.com"));
    let o = titled(&feed, "Design review, round 2");
    assert_eq!(o.len(), 1, "{feed:#?}");
    let o = o[0];
    assert_eq!(o.start, utc(2026, 12, 8, 9, 0));
    assert_eq!(
        o.meeting.as_deref(),
        Some("https://meet.google.com/abc-defg-hij")
    );
    assert_eq!(o.location.as_deref(), Some("Room 4, Second floor"));
    let notes = o.notes.as_deref().unwrap();
    assert!(
        notes.starts_with("Agenda: the new launcher, part 2."),
        "{notes}"
    );
    assert!(notes.contains("\nJoin with Google Meet: https://meet.google.com/abc-defg-hij\n"));
    assert_eq!(
        o.id,
        format!(
            "{KEY}:3k5o2i0c1v6tq8d1h7f9e2a4b0@google.com:{}",
            o.start.timestamp()
        )
    );
    assert!(!o.declined);
}

/// The meeting link is looked for in CONFERENCE and X-GOOGLE-CONFERENCE, then URL, then
/// the location, then the description.
#[test]
fn meeting_search_order() {
    // (fixture, the event, its meeting link)
    for (fixture, title, meeting) in [
        (
            "meeting_order.ics",
            "Conference first",
            "https://acme.zoom.us/j/111",
        ),
        (
            "meeting_order.ics",
            "URL before location",
            "https://teams.microsoft.com/l/meetup-join/abc",
        ),
        // DESCRIPTION has a Zoom link first; X-GOOGLE-CONFERENCE comes earlier in the order.
        (
            "google_meet.ics",
            "Planning",
            "https://meet.google.com/xyz-wxyz-xyz",
        ),
    ] {
        let feed = parse(fixture);
        let o = titled(&feed, title);
        assert_eq!(o[0].meeting.as_deref(), Some(meeting), "{title}");
    }
    let feed = parse("google_meet.ics");
    let planning = titled(&feed, "Planning");
    assert_eq!(planning.len(), 1, "{feed:#?}");
    assert_eq!(planning[0].location, None);
}

#[test]
fn fastmail_feed_reads_name_color_rdate_and_duration() {
    let feed = parse("fastmail.ics");
    assert_eq!(feed.name.as_deref(), Some("Family"));
    assert_eq!(feed.owner, None);
    let lessons = titled(&feed, "Piano lesson");
    let starts: Vec<_> = lessons.iter().map(|o| o.start).collect();
    assert_eq!(starts, [utc(2026, 12, 9, 18, 0), utc(2026, 12, 11, 18, 0)]);
    for o in &lessons {
        assert_eq!(o.end - o.start, Duration::hours(1));
        assert_eq!(o.calendar.name, "Family");
        assert_eq!(o.calendar.color.as_deref(), Some("#3a429c"));
        assert_eq!(
            o.meeting.as_deref(),
            Some("https://us02web.zoom.us/j/5550100456?pwd=AbCdEf123")
        );
    }
    let birthday = titled(&feed, "Grandma's birthday");
    assert_eq!(birthday.len(), 1, "{feed:#?}");
    assert!(birthday[0].all_day);
    assert_eq!(birthday[0].start, berlin_midnight(2026, 12, 10));
    assert_eq!(birthday[0].end, berlin_midnight(2026, 12, 11));
}

#[test]
fn utc_recurring_rule_keeps_utc_exdate_and_override() {
    let feed = parse("utc_recurring.ics");
    let starts: Vec<_> = feed
        .occurrences
        .iter()
        .map(|o| (o.start, o.title.as_str()))
        .collect();
    assert_eq!(
        starts,
        [
            (utc(2026, 12, 7, 10, 0), "UTC daily"),
            (utc(2026, 12, 9, 15, 0), "UTC daily (moved)"),
        ]
    );
}

#[test]
fn dtstart_in_dst_overlap_or_gap_keeps_the_series() {
    // 02:30 on 2026-10-25 happens twice in Berlin: the first one, CEST, is 00:30Z.
    let feed = parse_in(
        "dtstart_dst.ics",
        utc(2026, 10, 24, 0, 0)..utc(2026, 10, 26, 0, 0),
    );
    let starts: Vec<_> = titled(&feed, "Starts in the overlap")
        .iter()
        .map(|o| o.start)
        .collect();
    assert_eq!(starts, [utc(2026, 10, 25, 0, 30)]);
    // Later Sundays are plain 02:30 CET.
    let feed = parse("dtstart_dst.ics");
    let starts: Vec<_> = titled(&feed, "Starts in the overlap")
        .iter()
        .map(|o| o.start)
        .collect();
    assert_eq!(starts, [utc(2026, 12, 13, 1, 30)]);
    // 02:30 on 2026-03-29 does not exist: 03:30 CEST (01:30Z), then 02:30 CEST.
    let feed = parse_in(
        "dtstart_dst.ics",
        utc(2026, 3, 28, 0, 0)..utc(2026, 4, 6, 0, 0),
    );
    let starts: Vec<_> = titled(&feed, "Starts in the gap")
        .iter()
        .map(|o| o.start)
        .collect();
    assert_eq!(starts, [utc(2026, 3, 29, 1, 30), utc(2026, 4, 5, 0, 30)]);
}

#[test]
fn rdate_equal_to_an_instance_is_one_occurrence() {
    let feed = parse("rdate_duplicates.ics");
    assert_eq!(titled(&feed, "RDATE is DTSTART").len(), 1, "{feed:#?}");
    let starts: Vec<_> = titled(&feed, "RDATE is an instance")
        .iter()
        .map(|o| o.start)
        .collect();
    assert_eq!(
        starts,
        [
            utc(2026, 12, 7, 9, 0),
            utc(2026, 12, 8, 9, 0),
            utc(2026, 12, 9, 9, 0)
        ]
    );
}

fn one_event(event: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\n{event}END:VCALENDAR\r\n")
}

#[test]
fn hostile_durations_do_not_panic() {
    for timing in [
        "DTSTART:20261208T100000Z\r\nDURATION:P4000000000W\r\n",
        "DTSTART:20261208T100000Z\r\nDURATION:-P4000000000W\r\n",
        "DTSTART;VALUE=DATE:20261208\r\nDURATION:P4000000000W\r\n",
    ] {
        let body = one_event(&format!(
            "BEGIN:VEVENT\r\nUID:h\r\n{timing}SUMMARY:x\r\nEND:VEVENT\r\n"
        ));
        let feed = parse_feed(&body, KEY, window(), Berlin).unwrap();
        assert!(feed.occurrences.is_empty(), "{timing}: {feed:#?}");
    }
}

/// The feed-wide budget (500 000 instances) is spent by ten secondly rules at the per-event
/// limit (50 000, all of them before the window): a series after them is skipped. About half
/// a second in a debug build.
#[test]
fn the_feed_budget_skips_later_series() {
    let daily = "BEGIN:VEVENT\r\nUID:daily\r\nDTSTART:20261201T090000Z\r\n\
                 DTEND:20261201T093000Z\r\nRRULE:FREQ=DAILY\r\nSUMMARY:Daily\r\nEND:VEVENT\r\n";
    let alone = parse_feed(&one_event(daily), KEY, window(), Berlin).unwrap();
    assert_eq!(titled(&alone, "Daily").len(), 8);

    let mut events = String::new();
    for i in 0..10 {
        events.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:s{i}\r\nDTSTART:20150101T000000Z\r\n\
             DTEND:20150101T000001Z\r\nRRULE:FREQ=SECONDLY\r\nEND:VEVENT\r\n"
        ));
    }
    events.push_str(daily);
    let feed = parse_feed(&one_event(&events), KEY, window(), Berlin).unwrap();
    assert!(titled(&feed, "Daily").is_empty());
}

#[test]
#[ignore = "timing: cargo test --release -p tomakast-module-calendar --test it ics:: -- --ignored"]
fn many_dense_rules_stay_in_budget() {
    let mut events = String::new();
    for i in 0..50 {
        events.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:s{i}\r\nDTSTART:20150101T000000Z\r\n\
             DTEND:20150101T000001Z\r\nRRULE:FREQ=SECONDLY\r\nEND:VEVENT\r\n"
        ));
    }
    let body = one_event(&events);
    let started = std::time::Instant::now();
    parse_feed(&body, KEY, window(), Berlin).unwrap();
    let elapsed = started.elapsed();
    eprintln!("50 secondly rules since 2015: {elapsed:?}");
    if !cfg!(debug_assertions) {
        assert!(
            elapsed < std::time::Duration::from_millis(300),
            "{elapsed:?}"
        );
    }
}

#[test]
#[ignore = "timing: cargo test --release -p tomakast-module-calendar --test it ics:: -- --ignored"]
fn many_zone_aliases_stay_fast() {
    // 2000 VTIMEZONEs whose TZIDs resolve only through X-LIC-LOCATION, each used by an event.
    let mut body = String::new();
    for i in 0..2000 {
        body.push_str(&format!(
            "BEGIN:VTIMEZONE\r\nTZID:Custom {i}\r\nX-LIC-LOCATION:Europe/Berlin\r\n\
             BEGIN:STANDARD\r\nDTSTART:16010101T000000\r\nTZOFFSETFROM:+0100\r\n\
             TZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n"
        ));
    }
    for i in 0..2000 {
        body.push_str(&format!(
            "BEGIN:VEVENT\r\nUID:e{i}\r\nDTSTART;TZID=Custom {i}:20261208T100000\r\n\
             DTEND;TZID=Custom {i}:20261208T110000\r\nEND:VEVENT\r\n"
        ));
    }
    let body = one_event(&body);
    let started = std::time::Instant::now();
    let feed = parse_feed(&body, KEY, window(), Berlin).unwrap();
    let elapsed = started.elapsed();
    eprintln!("2000 aliased zones and events: {elapsed:?}");
    assert_eq!(feed.occurrences.len(), 2000);
    assert!(
        feed.occurrences
            .iter()
            .all(|o| o.start == utc(2026, 12, 8, 9, 0))
    );
    if !cfg!(debug_assertions) {
        assert!(
            elapsed < std::time::Duration::from_millis(300),
            "{elapsed:?}"
        );
    }
}

#[test]
fn not_a_calendar_is_an_error() {
    assert!(parse_feed("<html>hello</html>", KEY, window(), Berlin).is_err());
}

/// A Google-shaped event of about 1 KB.
fn big_event(out: &mut String, uid: usize, timing: &str) {
    use std::fmt::Write;
    let filler = "Notes from the last meeting and the agenda for this one. ".repeat(11);
    write!(
        out,
        "BEGIN:VEVENT\r\n{timing}DTSTAMP:20261206T120000Z\r\n\
         ORGANIZER;CN=me@example.com:mailto:me@example.com\r\n\
         UID:big-{uid}@google.com\r\n\
         ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED;CN=me@exa\r\n mple.com;X-NUM-GUESTS=0:mailto:me@example.com\r\n\
         DESCRIPTION:"
    )
    .unwrap();
    let mut line = String::new();
    for (i, c) in filler.chars().enumerate() {
        if i > 0 && i % 70 == 0 {
            line.push_str("\r\n ");
        }
        line.push(c);
    }
    write!(
        out,
        "{line}\r\nLOCATION:Room {uid}\r\nSEQUENCE:0\r\nSTATUS:CONFIRMED\r\n\
         SUMMARY:Event {uid}\r\nTRANSP:OPAQUE\r\nEND:VEVENT\r\n"
    )
    .unwrap();
}

#[test]
#[ignore = "timing: cargo test --release -p tomakast-module-calendar --test it ics:: -- --ignored"]
fn big_feed_parses_in_budget() {
    let singles = 4500;
    let recurring = 500;
    let mut body = String::from(
        "BEGIN:VCALENDAR\r\nPRODID:-//Google Inc//Google Calendar 70.9054//EN\r\nVERSION:2.0\r\n\
         X-WR-CALNAME:me@example.com\r\n",
    );
    let w = window();
    let mut expected = 0;
    let base = utc(2025, 1, 1, 0, 0);
    for i in 0..singles {
        let start = base + Duration::minutes(450 * i as i64);
        let end = start + Duration::minutes(30);
        if start < w.end && end > w.start {
            expected += 1;
        }
        let timing = format!(
            "DTSTART:{}\r\nDTEND:{}\r\n",
            start.format("%Y%m%dT%H%M%SZ"),
            end.format("%Y%m%dT%H%M%SZ")
        );
        big_event(&mut body, i, &timing);
    }
    for i in 0..recurring {
        // Half daily since 2022 (8 in the window), half weekly on Mondays since 2019 (2).
        let (since, rule, n) = if i % 2 == 0 {
            ("20220103", "FREQ=DAILY", 8)
        } else {
            ("20190107", "FREQ=WEEKLY;BYDAY=MO", 2)
        };
        expected += n;
        let hour = 7 + i % 10;
        let timing = format!(
            "DTSTART;TZID=Europe/Berlin:{since}T{hour:02}0000\r\n\
             DTEND;TZID=Europe/Berlin:{since}T{hour:02}3000\r\nRRULE:{rule}\r\n"
        );
        big_event(&mut body, singles + i, &timing);
    }
    body.push_str("END:VCALENDAR\r\n");
    assert!(body.len() >= 5_000_000, "{} bytes", body.len());

    let started = std::time::Instant::now();
    let feed = parse_feed(&body, KEY, w, Berlin).unwrap();
    let elapsed = started.elapsed();
    eprintln!(
        "big feed: {} bytes, {} occurrences, parsed in {elapsed:?}",
        body.len(),
        feed.occurrences.len()
    );
    assert_eq!(feed.occurrences.len(), expected);
    if !cfg!(debug_assertions) {
        assert!(elapsed < std::time::Duration::from_secs(2), "{elapsed:?}");
    }
}
