//! Dates as the launcher shows them.

use std::fmt::Display;

use chrono::{DateTime, Datelike, TimeZone};

/// The modification time `mtime` as the file screens show it, at `now` (both Unix seconds) in
/// `tz`: "Today 14:05", "Yesterday", "12 Nov" this year, "12 Nov 2024" before (or after).
/// Nothing for 0: the index holds 0 when the time could not be read.
pub fn modified_label<Tz: TimeZone>(mtime: i64, now: i64, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    if mtime == 0 {
        return String::new();
    }
    let (Some(at), Some(now)) = (
        DateTime::from_timestamp(mtime, 0),
        DateTime::from_timestamp(now, 0),
    ) else {
        return String::new();
    };
    let (at, now) = (at.with_timezone(tz), now.with_timezone(tz));
    let (day, today) = (at.date_naive(), now.date_naive());
    if day == today {
        at.format("Today %H:%M").to_string()
    } else if today.pred_opt() == Some(day) {
        "Yesterday".to_string()
    } else if day.year() == today.year() {
        at.format("%-d %b").to_string()
    } else {
        at.format("%-d %b %Y").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn modified_date_labels() {
        // Three hours east of UTC: a time after local midnight is still the day before in
        // UTC, so the offset has to be applied.
        let tz = FixedOffset::east_opt(3 * 3600).unwrap();
        let at = |y, mo, d, h, mi| tz.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp();
        let now = at(2026, 11, 22, 14, 5);
        let cases = [
            (at(2026, 11, 22, 14, 5), "Today 14:05"),
            (at(2026, 11, 22, 0, 30), "Today 00:30"),
            (at(2026, 11, 21, 23, 59), "Yesterday"),
            (at(2026, 11, 21, 0, 0), "Yesterday"),
            (at(2026, 11, 20, 23, 59), "20 Nov"),
            (at(2026, 11, 12, 9, 0), "12 Nov"),
            (at(2026, 1, 3, 9, 0), "3 Jan"),
            (at(2024, 11, 12, 9, 0), "12 Nov 2024"),
            (at(2027, 2, 1, 9, 0), "1 Feb 2027"),
        ];
        for (mtime, label) in cases {
            assert_eq!(modified_label(mtime, now, &tz), label, "{mtime}");
        }
        // Across a new year, yesterday is still "Yesterday", and last year has its year.
        let new_year = at(2027, 1, 1, 10, 0);
        assert_eq!(
            modified_label(at(2026, 12, 31, 22, 0), new_year, &tz),
            "Yesterday"
        );
        assert_eq!(
            modified_label(at(2026, 12, 30, 22, 0), new_year, &tz),
            "30 Dec 2026"
        );
    }

    #[test]
    fn unknown_modified_time_shows_no_date() {
        let tz = FixedOffset::east_opt(0).unwrap();
        assert_eq!(modified_label(0, 1_800_000_000, &tz), "");
    }
}
