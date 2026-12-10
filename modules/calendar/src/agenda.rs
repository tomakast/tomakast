//! What is next and what is today: pure functions over occurrences.

use chrono::{DateTime, Duration, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;

use crate::model::Occurrence;

/// How long an event stays "next" after it starts.
pub const AFTER_START: Duration = Duration::minutes(10);

const MAX_NEXT: usize = 3;
const SCHEDULE_DAYS: usize = 7;

/// Timed, not cancelled, not declined.
pub fn qualifies(o: &Occurrence) -> bool {
    !o.all_day && !o.cancelled && !o.declined
}

/// Events to show as "next" items: from `lead_minutes` before the start until
/// [`AFTER_START`] past it (or the end, if sooner). `None` means off.
pub fn next_events(
    all: &[Occurrence],
    now: DateTime<Utc>,
    lead_minutes: Option<u32>,
) -> Vec<&Occurrence> {
    let Some(lead) = lead_minutes else {
        return Vec::new();
    };
    let lead = Duration::minutes(i64::from(lead));
    let mut v: Vec<&Occurrence> = all
        .iter()
        .filter(|o| qualifies(o))
        .filter(|o| now >= o.start - lead && now < (o.start + AFTER_START).min(o.end))
        .collect();
    v.sort_by(|a, b| (a.start, &a.title, &a.id).cmp(&(b.start, &b.title, &b.id)));
    v.truncate(MAX_NEXT);
    v
}

/// The event for the "next" widget: no lead time, but starting within 24 hours.
pub fn widget_next(all: &[Occurrence], now: DateTime<Utc>) -> Option<&Occurrence> {
    all.iter()
        .filter(|o| qualifies(o))
        .filter(|o| {
            now < (o.start + AFTER_START).min(o.end) && o.start <= now + Duration::hours(24)
        })
        .min_by(|a, b| (a.start, &a.title, &a.id).cmp(&(b.start, &b.title, &b.id)))
}

/// One day of the schedule.
pub struct Day<'a> {
    pub date: NaiveDate,
    pub title: String,
    pub events: Vec<&'a Occurrence>,
}

/// Local midnight starting `date`; skips forward when the zone has no midnight that day.
pub(crate) fn day_start(date: NaiveDate, tz: Tz) -> DateTime<Utc> {
    (0..24)
        .find_map(|h| {
            tz.from_local_datetime(&date.and_hms_opt(h, 0, 0)?)
                .earliest()
        })
        .map_or_else(
            || Utc.from_utc_datetime(&date.and_time(NaiveTime::MIN)),
            |t| t.with_timezone(&Utc),
        )
}

/// The next seven days from today (local), empty days skipped.
pub fn schedule(all: &[Occurrence], now: DateTime<Utc>, tz: Tz) -> Vec<Day<'_>> {
    let today = now.with_timezone(&tz).date_naive();
    let mut days = Vec::new();
    for (i, date) in today.iter_days().take(SCHEDULE_DAYS).enumerate() {
        let from = day_start(date, tz);
        let to = day_start(date.succ_opt().unwrap_or(date), tz);
        let mut events: Vec<&Occurrence> = all
            .iter()
            .filter(|o| !o.cancelled && !o.declined)
            .filter(|o| o.start < to && (o.end > from || o.start >= from))
            .filter(|o| i > 0 || o.end > now)
            .collect();
        if events.is_empty() {
            continue;
        }
        events.sort_by(|a, b| {
            (!a.all_day, a.start, &a.title, &a.id).cmp(&(!b.all_day, b.start, &b.title, &b.id))
        });
        let title = match i {
            0 => "Today".to_string(),
            1 => "Tomorrow".to_string(),
            _ => date.format("%A").to_string(),
        };
        days.push(Day {
            date,
            title,
            events,
        });
    }
    days
}

/// "now", "in 12 min", "in 1 h", "in 1 h 5 min".
pub fn relative(start: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let m = (start - now).num_minutes();
    match m {
        ..=0 => "now".into(),
        1..=59 => format!("in {m} min"),
        _ if m % 60 == 0 => format!("in {} h", m / 60),
        _ => format!("in {} h {} min", m / 60, m % 60),
    }
}

/// "10:00–10:30" in `tz`, or "All day".
pub fn time_range(o: &Occurrence, tz: Tz) -> String {
    if o.all_day {
        return "All day".into();
    }
    let f = |t: DateTime<Utc>| t.with_timezone(&tz).format("%H:%M");
    format!("{}\u{2013}{}", f(o.start), f(o.end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CalendarRef, OpenWith};
    use chrono_tz::Europe::Berlin;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn occ(title: &str, start: DateTime<Utc>, end: DateTime<Utc>) -> Occurrence {
        Occurrence {
            id: title.into(),
            uid: title.into(),
            calendar: CalendarRef {
                key: "k".into(),
                name: "Cal".into(),
                color: None,
            },
            title: title.into(),
            start,
            end,
            all_day: false,
            location: None,
            notes: None,
            meeting: None,
            cancelled: false,
            declined: false,
            open: OpenWith::Detail,
        }
    }

    fn mins(o: &Occurrence, m: i64) -> DateTime<Utc> {
        o.start + Duration::minutes(m)
    }

    fn titles(v: &[&Occurrence]) -> Vec<String> {
        v.iter().map(|o| o.title.clone()).collect()
    }

    fn standup() -> Occurrence {
        occ("a", at("2026-12-09T10:00:00Z"), at("2026-12-09T10:30:00Z"))
    }

    /// An event is next from the lead time before its start until ten minutes after it, or
    /// its end if sooner; never with the lead off.
    #[test]
    fn next_shows_from_the_lead_time_until_ten_minutes_in() {
        let short = occ("s", at("2026-12-09T10:00:00Z"), at("2026-12-09T10:05:00Z"));
        // (event, minutes from its start, lead, shown)
        let cases = [
            (standup(), -31, Some(30), false),
            (standup(), -30, Some(30), true),
            (standup(), 9, Some(30), true),
            (standup(), 10, Some(30), false),
            (short.clone(), 4, Some(30), true),
            (short, 5, Some(30), false),
            (standup(), 0, None, false),
        ];
        for (event, minutes, lead, shown) in cases {
            let now = mins(&event, minutes);
            let next = next_events(std::slice::from_ref(&event), now, lead);
            assert_eq!(
                next.len(),
                usize::from(shown),
                "{} at {minutes} min, lead {lead:?}",
                event.title
            );
        }
    }

    #[test]
    fn next_skips_all_day_cancelled_declined() {
        let mut ad = standup();
        ad.all_day = true;
        let mut c = standup();
        c.cancelled = true;
        let mut d = standup();
        d.declined = true;
        let now = at("2026-12-09T10:00:00Z");
        assert!(next_events(&[ad.clone(), c.clone(), d.clone()], now, Some(30)).is_empty());
        assert!(!qualifies(&ad) && !qualifies(&c) && !qualifies(&d));
        assert!(qualifies(&standup()));
    }

    #[test]
    fn next_caps_at_three_in_start_order() {
        let all = [
            occ("d", at("2026-12-09T10:04:00Z"), at("2026-12-09T11:00:00Z")),
            occ("b", at("2026-12-09T10:02:00Z"), at("2026-12-09T11:00:00Z")),
            occ("a", at("2026-12-09T10:01:00Z"), at("2026-12-09T11:00:00Z")),
            occ("c", at("2026-12-09T10:03:00Z"), at("2026-12-09T11:00:00Z")),
        ];
        let got = next_events(&all, at("2026-12-09T10:00:00Z"), Some(30));
        assert_eq!(titles(&got), ["a", "b", "c"]);
    }

    #[test]
    fn widget_next_ignores_lead_but_not_24h() {
        let all = [standup()];
        // 23 h before: shown despite any lead.
        assert!(widget_next(&all, at("2026-12-08T11:00:00Z")).is_some());
        // 25 h before: not yet.
        assert!(widget_next(&all, at("2026-12-08T09:00:00Z")).is_none());
        assert!(widget_next(&all, mins(&all[0], 9)).is_some());
        assert!(widget_next(&all, mins(&all[0], 10)).is_none());
    }

    #[test]
    fn schedule_sections_today_tomorrow_weekday() {
        let all = [
            occ("t", at("2026-12-09T10:00:00Z"), at("2026-12-09T11:00:00Z")),
            occ("m", at("2026-12-10T10:00:00Z"), at("2026-12-10T11:00:00Z")),
            occ("w", at("2026-12-11T10:00:00Z"), at("2026-12-11T11:00:00Z")),
            occ(
                "far",
                at("2026-12-16T10:00:00Z"),
                at("2026-12-16T11:00:00Z"),
            ),
        ];
        let days = schedule(&all, at("2026-12-09T08:00:00Z"), Berlin);
        let got: Vec<_> = days.iter().map(|d| d.title.as_str()).collect();
        assert_eq!(got, ["Today", "Tomorrow", "Friday"]);
    }

    #[test]
    fn schedule_today_drops_finished() {
        let all = [
            occ(
                "done",
                at("2026-12-09T08:00:00Z"),
                at("2026-12-09T09:00:00Z"),
            ),
            occ(
                "going",
                at("2026-12-09T09:30:00Z"),
                at("2026-12-09T10:30:00Z"),
            ),
            occ(
                "later",
                at("2026-12-09T12:00:00Z"),
                at("2026-12-09T13:00:00Z"),
            ),
        ];
        let days = schedule(&all, at("2026-12-09T10:00:00Z"), Berlin);
        assert_eq!(titles(&days[0].events), ["going", "later"]);
    }

    #[test]
    fn schedule_shows_ongoing_from_yesterday() {
        let all = [occ(
            "night",
            at("2026-12-08T22:00:00Z"),
            at("2026-12-09T09:00:00Z"),
        )];
        let days = schedule(&all, at("2026-12-09T07:00:00Z"), Berlin);
        assert_eq!(days.len(), 1);
        assert_eq!(days[0].title, "Today");
        // A multi-day event shows on each day it covers.
        let long = [occ(
            "long",
            at("2026-12-09T10:00:00Z"),
            at("2026-12-10T10:00:00Z"),
        )];
        let days = schedule(&long, at("2026-12-09T07:00:00Z"), Berlin);
        let got: Vec<_> = days.iter().map(|d| d.title.as_str()).collect();
        assert_eq!(got, ["Today", "Tomorrow"]);
    }

    #[test]
    fn schedule_all_day_first() {
        let mut ad = occ("ad", at("2026-12-08T23:00:00Z"), at("2026-12-09T23:00:00Z"));
        ad.all_day = true;
        let all = [
            occ("t", at("2026-12-09T08:00:00Z"), at("2026-12-09T09:00:00Z")),
            ad,
        ];
        let days = schedule(&all, at("2026-12-09T07:00:00Z"), Berlin);
        assert_eq!(days.len(), 1);
        assert_eq!(titles(&days[0].events), ["ad", "t"]);
    }

    #[test]
    fn schedule_skips_cancelled_and_declined() {
        let mut c = standup();
        c.cancelled = true;
        let mut d = standup();
        d.declined = true;
        assert!(schedule(&[c, d], at("2026-12-09T07:00:00Z"), Berlin).is_empty());
    }

    #[test]
    fn relative_formats() {
        let now = at("2026-12-09T10:00:00Z");
        let r = |m: i64| relative(now + Duration::minutes(m), now);
        assert_eq!(r(0), "now");
        assert_eq!(relative(now + Duration::seconds(30), now), "now");
        assert_eq!(r(12), "in 12 min");
        assert_eq!(
            relative(now + Duration::seconds(12 * 60 + 59), now),
            "in 12 min"
        );
        assert_eq!(r(60), "in 1 h");
        assert_eq!(r(65), "in 1 h 5 min");
        assert_eq!(r(-3), "now");
    }

    #[test]
    fn time_range_formats() {
        // 09:00Z is 10:00 in Berlin in winter.
        let o = occ("a", at("2026-12-09T09:00:00Z"), at("2026-12-09T09:30:00Z"));
        assert_eq!(time_range(&o, Berlin), "10:00\u{2013}10:30");
        let mut ad = o.clone();
        ad.all_day = true;
        assert_eq!(time_range(&ad, Berlin), "All day");
    }

    #[test]
    fn widget_next_drops_ended_short_event() {
        let short = occ("s", at("2026-12-09T10:00:00Z"), at("2026-12-09T10:05:00Z"));
        let later = occ("l", at("2026-12-09T11:00:00Z"), at("2026-12-09T12:00:00Z"));
        let all = [short.clone(), later];
        let got = widget_next(&all, mins(&short, 4)).unwrap();
        assert_eq!(got.title, "s");
        let got = widget_next(&all, mins(&short, 5)).unwrap();
        assert_eq!(got.title, "l");
        assert!(widget_next(&all[..1], mins(&short, 5)).is_none());
    }

    #[test]
    fn equal_starts_order_by_title() {
        let (s, e) = (at("2026-12-09T10:00:00Z"), at("2026-12-09T11:00:00Z"));
        let all = [occ("c", s, e), occ("a", s, e), occ("b", s, e)];
        let now = at("2026-12-09T09:55:00Z");
        assert_eq!(titles(&next_events(&all, now, Some(30))), ["a", "b", "c"]);
        assert_eq!(widget_next(&all, now).unwrap().title, "a");
        let days = schedule(&all, at("2026-12-09T07:00:00Z"), Berlin);
        assert_eq!(titles(&days[0].events), ["a", "b", "c"]);
    }

    #[test]
    fn schedule_dst_day_boundaries() {
        // 23:30 local on the spring-forward (23 h) and fall-back (25 h) days.
        for (now, start, end) in [
            (
                "2026-03-29T08:00:00Z",
                "2026-03-29T21:30:00Z",
                "2026-03-29T21:45:00Z",
            ),
            (
                "2026-10-25T08:00:00Z",
                "2026-10-25T22:30:00Z",
                "2026-10-25T22:45:00Z",
            ),
        ] {
            let all = [occ("late", at(start), at(end))];
            let days = schedule(&all, at(now), Berlin);
            assert_eq!(days.len(), 1, "{now}");
            assert_eq!(days[0].title, "Today", "{now}");
        }
    }

    #[test]
    fn timed_event_ending_at_midnight_not_on_next_day() {
        // 23:00-00:00 Berlin on 2026-12-09.
        let all = [occ(
            "late",
            at("2026-12-09T22:00:00Z"),
            at("2026-12-09T23:00:00Z"),
        )];
        let days = schedule(&all, at("2026-12-09T07:00:00Z"), Berlin);
        assert_eq!(days.len(), 1);
        assert_eq!(days[0].title, "Today");
    }
}
