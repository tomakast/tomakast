//! EventKit: calendar access, the system calendars and their events.
//!
//! Used only from the installed app bundle: outside one (`cargo run`, `just try`) the system
//! would credit the prompt to the terminal. Every [`read`] makes one `EKEventStore`, only once
//! access is granted: a store made before the grant may keep returning nothing, and a fresh one
//! sees the edits made in Calendar.app since the last read.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use chrono::{DateTime, Days, Utc};
use chrono_tz::Tz;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{Bool, NSObjectProtocol};
use objc2::{msg_send, sel};
use objc2_core_graphics::{CGColor, CGColorRenderingIntent, CGColorSpace, kCGColorSpaceSRGB};
use objc2_event_kit::{
    EKAuthorizationStatus, EKCalendar, EKEntityType, EKEvent, EKEventStatus, EKEventStore,
    EKParticipantStatus,
};
use objc2_foundation::{NSArray, NSDate, NSError, NSString};
use url::Url;

use crate::agenda::day_start;
use crate::meeting::find_meeting;
pub use crate::model::{Access, SystemCalendar};
use crate::model::{CalendarRef, Occurrence, OpenWith};

/// Whether this process runs from an app bundle.
pub fn in_app_bundle() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_bundle_exe(&exe))
}

/// Whether `path`, an executable, sits in an app bundle (`*.app/Contents/MacOS/`).
fn is_bundle_exe(path: &Path) -> bool {
    let mut dirs = path.ancestors().skip(1);
    let (Some(macos), Some(contents), Some(app)) = (dirs.next(), dirs.next(), dirs.next()) else {
        return false;
    };
    macos.file_name() == Some("MacOS".as_ref())
        && contents.file_name() == Some("Contents".as_ref())
        && app.extension() == Some("app".as_ref())
}

/// The calendar access this process has now; asks nothing.
pub fn access() -> Access {
    // SAFETY: a class method without side effects.
    access_from(unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) })
}

/// Only full access reads events; write-only and restricted count as denied.
fn access_from(status: EKAuthorizationStatus) -> Access {
    if status == EKAuthorizationStatus::NotDetermined {
        Access::NotDetermined
    } else if status == EKAuthorizationStatus::FullAccess {
        Access::Granted
    } else {
        Access::Denied
    }
}

/// Asks for full access to events (the system prompt, shown once ever) and blocks up to
/// `timeout` for the answer: call it on a thread of its own. Returns the access then.
pub fn request_access(timeout: Duration) -> Access {
    autoreleasepool(|_| {
        // SAFETY: `new` of NSObject.
        let store = unsafe { EKEventStore::new() };
        // The completion runs on a dispatch queue of the framework's: no run loop to run here.
        wait_for(timeout, |answer| {
            let block = RcBlock::new(move |granted: Bool, _err: *mut NSError| {
                let _ = answer.send(granted.as_bool());
            });
            let completion = RcBlock::as_ptr(&block);
            // SAFETY: a block of the declared signature, alive until the call returns and
            // copied by the framework, which keeps it until it answers; the store outlives the
            // wait.
            unsafe {
                if store.respondsToSelector(sel!(requestFullAccessToEventsWithCompletion:)) {
                    store.requestFullAccessToEventsWithCompletion(completion);
                } else {
                    // Before macOS 14.
                    #[allow(deprecated)]
                    store.requestAccessToEntityType_completion(EKEntityType::Event, completion);
                }
            }
        });
    });
    access()
}

/// Calls `ask` with the sender of the answer, then waits up to `timeout` for it. `None` when
/// none came in time, or the sender was dropped unanswered.
fn wait_for<T>(timeout: Duration, ask: impl FnOnce(mpsc::Sender<T>)) -> Option<T> {
    let (answer, answered) = mpsc::channel();
    ask(answer);
    answered.recv_timeout(timeout).ok()
}

/// The access now and, with access granted, the system's calendars and the events overlapping
/// `window` in those not `hidden` (by `calendarIdentifier`), all-day ones as local midnights
/// in `tz`. One store for both.
/// Asks the system to pull its accounts (Google, iCloud, …) from their servers when its copy is
/// out of date, as Calendar.app's own refresh does. It returns at once; the sync runs in the
/// system's calendar agent, and what it brings shows on a later read (the minute poll).
pub fn sync() {
    if access() != Access::Granted {
        return;
    }
    autoreleasepool(|_| {
        // SAFETY: `new` of NSObject, then a method without arguments on it.
        unsafe { EKEventStore::new().refreshSourcesIfNecessary() };
    });
}

pub fn read(
    window: Range<DateTime<Utc>>,
    hidden: &BTreeSet<String>,
    tz: Tz,
) -> (Access, Vec<SystemCalendar>, Vec<Occurrence>) {
    let access = access();
    if access != Access::Granted {
        return (access, Vec::new(), Vec::new());
    }
    autoreleasepool(|_| {
        // SAFETY: `new` of NSObject.
        let store = unsafe { EKEventStore::new() };
        (
            access,
            calendars(&store),
            occurrences(&store, window, hidden, tz),
        )
    })
}

/// The store's event calendars, by account, then title.
pub fn calendars(store: &EKEventStore) -> Vec<SystemCalendar> {
    let mut calendars: Vec<SystemCalendar> = event_calendars(store)
        .iter()
        .map(|c| system_calendar(c))
        .collect();
    calendars.sort_by(|a, b| (&a.account, &a.title).cmp(&(&b.account, &b.title)));
    calendars
}

fn event_calendars(store: &EKEventStore) -> Vec<Retained<EKCalendar>> {
    // SAFETY: a store's getter.
    unsafe { store.calendarsForEntityType(EKEntityType::Event) }.to_vec()
}

fn system_calendar(calendar: &EKCalendar) -> SystemCalendar {
    // SAFETY: getters of a calendar the store handed over.
    unsafe {
        SystemCalendar {
            id: calendar.calendarIdentifier().to_string(),
            title: calendar.title().to_string(),
            account: calendar
                .source()
                .map(|s| s.title().to_string())
                .unwrap_or_default(),
            color: calendar_color(calendar).unwrap_or_default(),
        }
    }
}

/// The calendar's colour as `#rrggbb` (sRGB).
fn calendar_color(calendar: &EKCalendar) -> Option<String> {
    // SAFETY: a calendar's getter; the sRGB name is a constant of the framework.
    let (color, srgb) = unsafe {
        (
            calendar.CGColor()?,
            CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?,
        )
    };
    // SAFETY: valid colour and colour space, no options.
    let matched = unsafe {
        CGColor::new_copy_by_matching_to_color_space(
            Some(&srgb),
            CGColorRenderingIntent::RenderingIntentDefault,
            Some(&color),
            None,
        )
    }?;
    let count = CGColor::number_of_components(Some(&matched));
    let components = CGColor::components(Some(&matched));
    if components.is_null() {
        return None;
    }
    // SAFETY: the colour holds `count` components there, and outlives the slice.
    hex(unsafe { std::slice::from_raw_parts(components, count) })
}

/// `#rrggbb` of colour components in 0..=1: gray (and alpha), or red, green, blue (and alpha).
fn hex(components: &[f64]) -> Option<String> {
    let (r, g, b) = match *components {
        [gray] | [gray, _] => (gray, gray, gray),
        [r, g, b] | [r, g, b, _] => (r, g, b),
        _ => return None,
    };
    let byte = |c: f64| (c.clamp(0., 1.) * 255.).round() as u8;
    Some(format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b)))
}

/// Whether the current user declined, from the attendees' (is current user, status).
fn declined(attendees: impl IntoIterator<Item = (bool, EKParticipantStatus)>) -> bool {
    attendees
        .into_iter()
        .any(|(me, status)| me && status == EKParticipantStatus::Declined)
}

/// What "Open Event" opens: Calendar.app at the event. The id is `EKEvent::eventIdentifier`:
/// the spike (docs/experiments/2026-12-calendar-eventkit-spike.md, Results 4) found that
/// `calendarItemExternalIdentifier` only brings Calendar.app to the front.
pub fn event_url(event_id: &str) -> String {
    let mut url = Url::parse("ical://ekevent/").expect("a valid URL");
    // Percent-encodes what would end the path: `/`, `?`, `#`, space, `%`.
    url.path_segments_mut()
        .expect("a URL with a host has a path")
        .pop_if_empty()
        .push(event_id);
    url.set_query(Some("method=show&options=more"));
    url.into()
}

/// An event's fields, read out of EventKit.
struct EventFields {
    calendar: CalendarRef,
    /// `calendarItemExternalIdentifier`, else `eventIdentifier`. Occurrence ids are built from
    /// it, so it stays as it was to keep them stable.
    uid: String,
    /// `eventIdentifier`: what `ical://ekevent/` takes.
    event_id: Option<String>,
    /// `title`, `startDate` and `endDate` are `null_unspecified` in EventKit's headers, so
    /// they are read as maybe nil: objc2 panics on a nil it was told cannot be.
    title: Option<String>,
    start: Option<DateTime<Utc>>,
    end: Option<DateTime<Utc>>,
    /// The start before a recurring event's occurrence was moved.
    original_start: Option<DateTime<Utc>>,
    all_day: bool,
    location: Option<String>,
    notes: Option<String>,
    url: Option<String>,
    cancelled: bool,
    declined: bool,
}

/// The occurrence of an event; `None` without a start or an end. An all-day event spans local
/// midnights in `tz` (EventKit ends one at 23:59:59 of its last day). No title is an empty
/// one, as a feed's event without `SUMMARY`.
fn occurrence(f: EventFields, tz: Tz) -> Option<Occurrence> {
    let (f_start, f_end) = (f.start?, f.end?);
    let (start, end) = if f.all_day {
        let first = f_start.with_timezone(&tz).date_naive();
        let last = (f_end - chrono::Duration::seconds(1))
            .with_timezone(&tz)
            .date_naive()
            .max(first);
        (day_start(first, tz), day_start(last + Days::new(1), tz))
    } else {
        (f_start, f_end.max(f_start))
    };
    let non_empty = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let (location, notes, url) = (non_empty(f.location), non_empty(f.notes), non_empty(f.url));
    let meeting = find_meeting(&[
        url.as_deref().unwrap_or(""),
        location.as_deref().unwrap_or(""),
        notes.as_deref().unwrap_or(""),
    ]);
    Some(Occurrence {
        id: format!(
            "{}:{}:{}",
            f.calendar.key,
            f.uid,
            f.original_start.unwrap_or(f_start).timestamp()
        ),
        uid: f.uid,
        calendar: f.calendar,
        title: f.title.unwrap_or_default(),
        start,
        end,
        all_day: f.all_day,
        location,
        notes,
        meeting,
        cancelled: f.cancelled,
        declined: f.declined,
        open: f
            .event_id
            .filter(|id| !id.is_empty())
            .map_or(OpenWith::Detail, |id| OpenWith::Url(event_url(&id))),
    })
}

fn utc(date: &NSDate) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis((date.timeIntervalSince1970() * 1000.).round() as i64)
}

fn nsdate(t: DateTime<Utc>) -> Retained<NSDate> {
    NSDate::dateWithTimeIntervalSince1970(t.timestamp_millis() as f64 / 1000.)
}

/// The store's events overlapping `window` in the calendars not `hidden` (by
/// `calendarIdentifier`), all-day ones as local midnights in `tz`.
pub fn occurrences(
    store: &EKEventStore,
    window: Range<DateTime<Utc>>,
    hidden: &BTreeSet<String>,
    tz: Tz,
) -> Vec<Occurrence> {
    let shown: Vec<Retained<EKCalendar>> = event_calendars(store)
        .into_iter()
        // SAFETY: a calendar's getter.
        .filter(|c| !hidden.contains(&unsafe { c.calendarIdentifier() }.to_string()))
        .collect();
    if shown.is_empty() {
        return Vec::new();
    }
    let refs: Vec<CalendarRef> = shown
        .iter()
        .map(|c| {
            let c = system_calendar(c);
            CalendarRef {
                key: c.id,
                name: c.title,
                color: Some(c.color).filter(|c| !c.is_empty()),
            }
        })
        .collect();
    let calendars = NSArray::from_retained_slice(&shown);
    let (start, end) = (nsdate(window.start), nsdate(window.end));
    // SAFETY: valid dates and calendars of this store.
    let events = unsafe {
        let predicate =
            store.predicateForEventsWithStartDate_endDate_calendars(&start, &end, Some(&calendars));
        store.eventsMatchingPredicate(&predicate)
    };
    events
        .to_vec()
        .iter()
        .filter_map(|e| fields(e, &refs))
        .filter_map(|f| occurrence(f, tz))
        .collect()
}

fn fields(event: &EKEvent, calendars: &[CalendarRef]) -> Option<EventFields> {
    // SAFETY: getters of an event the store handed over.
    unsafe {
        let id = event.calendar()?.calendarIdentifier().to_string();
        let calendar = calendars.iter().find(|c| c.key == id)?.clone();
        let attendees = event.attendees().map(|a| a.to_vec()).unwrap_or_default();
        let external_id = event
            .calendarItemExternalIdentifier()
            .map(|s| s.to_string());
        let event_id = event.eventIdentifier().map(|s| s.to_string());
        // Declared non-null by objc2-event-kit, `null_unspecified` in the headers.
        let title: Option<Retained<NSString>> = msg_send![event, title];
        let start: Option<Retained<NSDate>> = msg_send![event, startDate];
        let end: Option<Retained<NSDate>> = msg_send![event, endDate];
        Some(EventFields {
            calendar,
            uid: external_id.or_else(|| event_id.clone()).unwrap_or_default(),
            event_id,
            title: title.map(|s| s.to_string()),
            start: start.and_then(|d| utc(&d)),
            end: end.and_then(|d| utc(&d)),
            original_start: event.occurrenceDate().and_then(|d| utc(&d)),
            all_day: event.isAllDay(),
            location: event.location().map(|s| s.to_string()),
            notes: event.notes().map(|s| s.to_string()),
            url: event
                .URL()
                .and_then(|u| u.absoluteString())
                .map(|s| s.to_string()),
            cancelled: event.status() == EKEventStatus::Canceled,
            declined: declined(
                attendees
                    .iter()
                    .map(|p| (p.isCurrentUser(), p.participantStatus())),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use chrono_tz::Europe::Berlin;
    use std::time::Instant;

    #[test]
    fn in_app_bundle_detects_path() {
        assert!(is_bundle_exe(Path::new(
            "/A/tomakast.app/Contents/MacOS/tomakast"
        )));
        assert!(!is_bundle_exe(Path::new("target/debug/tomakast")));
        assert!(!is_bundle_exe(Path::new(
            "/A/tomakast/Contents/MacOS/tomakast"
        )));
        assert!(!is_bundle_exe(Path::new(
            "/A/x.app/Contents/Resources/tomakast"
        )));
        assert!(!is_bundle_exe(Path::new("Contents/MacOS/tomakast")));
    }

    #[test]
    fn only_full_access_is_granted() {
        assert_eq!(
            access_from(EKAuthorizationStatus::NotDetermined),
            Access::NotDetermined
        );
        assert_eq!(
            access_from(EKAuthorizationStatus::FullAccess),
            Access::Granted
        );
        for status in [
            EKAuthorizationStatus::Denied,
            EKAuthorizationStatus::Restricted,
            EKAuthorizationStatus::WriteOnly,
        ] {
            assert_eq!(access_from(status), Access::Denied);
        }
    }

    #[test]
    fn colours_as_hex() {
        assert_eq!(hex(&[1., 0.5, 0., 1.]).as_deref(), Some("#ff8000"));
        assert_eq!(hex(&[0.2, 0.4, 0.6]).as_deref(), Some("#336699"));
        assert_eq!(hex(&[0.5, 1.]).as_deref(), Some("#808080"));
        // Extended range (wide gamut matched to sRGB) is clamped.
        assert_eq!(hex(&[1.2, -0.1, 0., 1.]).as_deref(), Some("#ff0000"));
        assert_eq!(hex(&[]), None);
        assert_eq!(hex(&[0., 0., 0., 0., 1.]), None);
    }

    #[test]
    fn declined_by_the_current_user_only() {
        use EKParticipantStatus as S;
        assert!(declined([(false, S::Accepted), (true, S::Declined)]));
        assert!(!declined([(false, S::Declined), (true, S::Accepted)]));
        assert!(!declined([(true, S::Tentative)]));
        assert!(!declined([]));
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> DateTime<Utc> {
        Berlin
            .with_ymd_and_hms(y, m, d, h, min, s)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn fields() -> EventFields {
        EventFields {
            calendar: CalendarRef {
                key: "CAL-1".into(),
                name: "Work".into(),
                color: Some("#ff8000".into()),
            },
            uid: "EXT-1".into(),
            event_id: Some("EXT-1".into()),
            title: Some("Standup".into()),
            start: Some(at(2026, 12, 8, 10, 0, 0)),
            end: Some(at(2026, 12, 8, 10, 15, 0)),
            original_start: None,
            all_day: false,
            location: Some("Room 4".into()),
            notes: Some("Join https://acme.zoom.us/j/1".into()),
            url: Some("https://meet.google.com/aaa-bbbb-ccc".into()),
            cancelled: false,
            declined: true,
        }
    }

    #[test]
    fn event_fields_to_occurrence() {
        let o = occurrence(fields(), Berlin).unwrap();
        assert_eq!(
            o.id,
            format!("CAL-1:EXT-1:{}", at(2026, 12, 8, 10, 0, 0).timestamp())
        );
        assert_eq!(o.calendar.key, "CAL-1");
        assert_eq!(o.calendar.name, "Work");
        assert_eq!(o.title, "Standup");
        assert_eq!(
            (o.start, o.end),
            (at(2026, 12, 8, 10, 0, 0), at(2026, 12, 8, 10, 15, 0))
        );
        assert!(!o.all_day && !o.cancelled && o.declined);
        assert_eq!(o.location.as_deref(), Some("Room 4"));
        // URL first, then location, then notes.
        assert_eq!(
            o.meeting.as_deref(),
            Some("https://meet.google.com/aaa-bbbb-ccc")
        );
        assert_eq!(
            o.open,
            OpenWith::Url("ical://ekevent/EXT-1?method=show&options=more".into())
        );
    }

    #[test]
    fn recurring_occurrences_keep_their_own_ids() {
        let mut moved = fields();
        moved.original_start = Some(at(2026, 12, 8, 9, 0, 0));
        assert_eq!(
            occurrence(moved, Berlin).unwrap().id,
            format!("CAL-1:EXT-1:{}", at(2026, 12, 8, 9, 0, 0).timestamp())
        );
    }

    #[test]
    fn meeting_from_notes_and_no_event_id() {
        let mut f = fields();
        f.url = Some(String::new());
        f.location = Some("  ".into());
        f.event_id = None;
        let o = occurrence(f, Berlin).unwrap();
        assert_eq!(o.meeting.as_deref(), Some("https://acme.zoom.us/j/1"));
        assert_eq!(o.location, None);
        assert_eq!(o.open, OpenWith::Detail);
    }

    #[test]
    fn all_day_spans_local_midnights() {
        // EventKit: two days, ending 23:59:59 on the second.
        let mut f = fields();
        f.all_day = true;
        f.start = Some(at(2026, 12, 8, 0, 0, 0));
        f.end = Some(at(2026, 12, 9, 23, 59, 59));
        let o = occurrence(f, Berlin).unwrap();
        assert!(o.all_day);
        assert_eq!(
            (o.start, o.end),
            (at(2026, 12, 8, 0, 0, 0), at(2026, 12, 10, 0, 0, 0))
        );
        // An end at midnight already is kept.
        let mut f = fields();
        f.all_day = true;
        f.start = Some(at(2026, 12, 8, 0, 0, 0));
        f.end = Some(at(2026, 12, 9, 0, 0, 0));
        let o = occurrence(f, Berlin).unwrap();
        assert_eq!(
            (o.start, o.end),
            (at(2026, 12, 8, 0, 0, 0), at(2026, 12, 9, 0, 0, 0))
        );
    }

    /// EventKit's headers leave these getters' nullability unspecified: a nil one is read as
    /// `None`, never a panic.
    #[test]
    fn nil_title_is_empty_and_nil_dates_skip_the_event() {
        let mut f = fields();
        f.title = None;
        assert_eq!(occurrence(f, Berlin).unwrap().title, "");
        let mut f = fields();
        f.start = None;
        assert_eq!(occurrence(f, Berlin), None);
        let mut f = fields();
        f.end = None;
        assert_eq!(occurrence(f, Berlin), None);
    }

    #[test]
    fn event_url_keeps_colon_and_at_literal() {
        assert_eq!(
            event_url("21558048-8E36-4F1C-A82D-1482E0D0943E:1qlie9dpjbjmt1brtcgi5afuuu@google.com"),
            "ical://ekevent/21558048-8E36-4F1C-A82D-1482E0D0943E:1qlie9dpjbjmt1brtcgi5afuuu@google.com?method=show&options=more"
        );
    }

    #[test]
    fn event_url_encodes_the_id() {
        assert_eq!(
            event_url("EXT-1"),
            "ical://ekevent/EXT-1?method=show&options=more"
        );
        assert_eq!(
            event_url("a/b+c=d?e f#g%h"),
            "ical://ekevent/a%2Fb+c=d%3Fe%20f%23g%25h?method=show&options=more"
        );
    }

    #[test]
    fn waits_for_an_answer_from_another_thread() {
        let answer = wait_for(Duration::from_secs(5), |answer| {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                answer.send(true).unwrap();
            });
        });
        assert_eq!(answer, Some(true));
    }

    #[test]
    fn gives_up_after_the_timeout() {
        let mut kept = None;
        let begun = Instant::now();
        let answer: Option<bool> =
            wait_for(Duration::from_millis(50), |answer| kept = Some(answer));
        assert_eq!(answer, None);
        assert!(begun.elapsed() >= Duration::from_millis(50));
        // A callback that is dropped unanswered ends the wait at once.
        let begun = Instant::now();
        let answer: Option<bool> = wait_for(Duration::from_secs(5), drop);
        assert_eq!(answer, None);
        assert!(begun.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn dates_round_trip() {
        let t = at(2026, 12, 8, 10, 0, 0);
        assert_eq!(utc(&nsdate(t)), Some(t));
    }
}
