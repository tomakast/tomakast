//! Moments: an instant in a time zone, from the injected `now` (the engine reads no clock).

use jiff::civil::{Date, DateTime, ISOWeekDate, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ZonedDateTime};

use super::units::{self, Unit};
use super::zones::{self, ZoneId};
use super::{Context, Value};

/// An instant, the zone it is shown in, and whether it is a whole day (`today`, `31 dec`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    pub unix: i64,
    pub zone: ZoneId,
    pub date_only: bool,
}

const OUT_OF_RANGE: &str = "date out of range";
const NOT_A_DATE: &str = "not a date";

/// Month names in English, any case: `jan` … `dec`, `sept` and the full names.
pub(crate) fn month(name: &str) -> Option<u8> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let name = name.to_ascii_lowercase();
    if name == "sept" {
        return Some(9);
    }
    MONTHS
        .iter()
        .position(|full| name == *full || (name.len() == 3 && full.starts_with(&name)))
        .map(|i| i as u8 + 1)
}

/// Weekday names in English, any case, spelled out (`sun` and `sat` are too common as
/// words): `0` is Monday.
pub(crate) fn weekday_word(name: &str) -> Option<u8> {
    const WEEKDAYS: [&str; 7] = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    WEEKDAYS
        .iter()
        .position(|day| name.eq_ignore_ascii_case(day))
        .map(|i| i as u8)
}

/// The moment as jiff sees it. Every [`Moment`] is built from a checked timestamp, so this
/// fails only for a `now` outside jiff's range.
fn zoned(m: &Moment) -> Result<ZonedDateTime, String> {
    let ts = Timestamp::from_second(m.unix).map_err(|_| OUT_OF_RANGE.to_string())?;
    Ok(ts.to_zoned_datetime(zones::tz(m.zone)))
}

fn moment(z: &ZonedDateTime, zone: ZoneId, date_only: bool) -> Moment {
    Moment {
        unix: z.timestamp().as_second(),
        zone,
        date_only,
    }
}

/// The current moment in `ctx.zone`. Not noted as reading the zone: the instant is the same
/// in every zone, and a moment with a time shows its zone.
pub fn now(ctx: &Context) -> Moment {
    Moment {
        unix: ctx.now,
        zone: ctx.zone,
        date_only: false,
    }
}

/// `today` is 0, `tomorrow` 1, `yesterday` -1: midnight in `ctx.zone`, date-only.
pub fn day(ctx: &Context, offset_days: i64) -> Result<Moment, String> {
    ctx.mark_zone();
    day_in(ctx, offset_days, ctx.zone)
}

/// [`day`] in `zone`: `today in Tokyo` is today's date in Tokyo.
pub fn day_in(ctx: &Context, offset_days: i64, zone: ZoneId) -> Result<Moment, String> {
    let now = Moment {
        unix: ctx.now,
        zone,
        date_only: false,
    };
    let today = zoned(&now)?
        .start_of_day()
        .map_err(|_| OUT_OF_RANGE.to_string())?;
    let day = add_span(&today, Span::new().try_days(offset_days))?;
    Ok(moment(&day, zone, true))
}

/// The date `m` shows, as a date in `zone`: `31 dec in Tokyo` is still 31 December.
pub fn date_in(m: Moment, zone: ZoneId) -> Result<Moment, String> {
    let midnight = zoned(&m)?
        .date()
        .to_zoned_datetime(zones::tz(zone))
        .map_err(|_| OUT_OF_RANGE.to_string())?;
    Ok(moment(&midnight, zone, true))
}

/// Today's date in `zone`, at that wall time.
pub fn at_clock(ctx: &Context, hour: u8, minute: u8, zone: ZoneId) -> Result<Moment, String> {
    let today = Timestamp::from_second(ctx.now)
        .map_err(|_| OUT_OF_RANGE.to_string())?
        .to_zoned_datetime(zones::tz(zone))
        .date();
    let time = Time::new(hour as i8, minute as i8, 0, 0).map_err(|_| "not a time".to_string())?;
    let at = today
        .to_datetime(time)
        .to_zoned_datetime(zones::tz(zone))
        .map_err(|_| OUT_OF_RANGE.to_string())?;
    Ok(moment(&at, zone, false))
}

/// Midnight in `ctx.zone`, date-only; a missing year is the current one.
pub fn on_date(ctx: &Context, day: u8, month: u8, year: Option<i32>) -> Result<Moment, String> {
    let year = match year {
        Some(year) => year,
        None => i32::from(zoned(&now(ctx))?.year()),
    };
    ctx.mark_zone();
    let year = i16::try_from(year).map_err(|_| NOT_A_DATE.to_string())?;
    let date = Date::new(year, month as i8, day as i8).map_err(|_| NOT_A_DATE.to_string())?;
    let midnight = date
        .to_zoned_datetime(zones::tz(ctx.zone))
        .map_err(|_| OUT_OF_RANGE.to_string())?;
    Ok(moment(&midnight, ctx.zone, true))
}

/// `m` plus `amount` of the time unit `unit`:
/// - a whole number of days or weeks adds civil days, which keeps the wall time across a
///   DST change;
/// - a whole number of months or years adds calendar months, clamped to the month end;
/// - anything else adds exact seconds (month and year at their average length) and
///   clears `date_only`.
pub fn add(m: Moment, amount: f64, unit: Unit) -> Result<Moment, String> {
    let civil = match unit.name {
        "day" => Some((1.0, false)),
        "week" => Some((7.0, false)),
        "month" => Some((1.0, true)),
        "year" => Some((12.0, true)),
        "fortnight" => Some((14.0, false)),
        "decade" => Some((120.0, true)),
        "century" => Some((1200.0, true)),
        _ => None,
    };
    if let Some((per, months)) = civil.filter(|_| amount.fract() == 0.0) {
        let n = whole(amount * per)?;
        let span = if months {
            Span::new().try_months(n)
        } else {
            Span::new().try_days(n)
        };
        let z = add_span(&zoned(&m)?, span)?;
        return Ok(moment(&z, m.zone, m.date_only));
    }
    let seconds = whole((amount * unit.factor).round())?;
    let unix = m
        .unix
        .checked_add(seconds)
        .filter(|&unix| Timestamp::from_second(unix).is_ok())
        .ok_or(OUT_OF_RANGE)?;
    Ok(Moment {
        unix,
        zone: m.zone,
        date_only: false,
    })
}

/// A whole `f64` as an `i64`, or out of range.
fn whole(n: f64) -> Result<i64, String> {
    // Far past jiff's ±10 000 years in any unit, and well inside `i64`.
    if n.is_finite() && n.abs() < 1e15 {
        Ok(n as i64)
    } else {
        Err(OUT_OF_RANGE.into())
    }
}

fn add_span(z: &ZonedDateTime, span: Result<Span, jiff::Error>) -> Result<ZonedDateTime, String> {
    span.and_then(|span| z.checked_add(span))
        .map_err(|_| OUT_OF_RANGE.to_string())
}

/// `a - b` as a duration value: whole civil days between two dates (across a DST change
/// too); otherwise exact, in days from one day up, else hours from one hour, else minutes.
pub fn between(a: Moment, b: Moment) -> Result<Value, String> {
    if a.date_only && b.date_only {
        return Ok(Value::with_unit(
            civil_days(&b, &a)? as f64,
            units::lookup("day"),
        ));
    }
    let seconds = (a.unix - b.unix) as f64;
    let unit = match seconds.abs() {
        s if s >= 86_400.0 => "day",
        s if s >= 3_600.0 => "h",
        _ => "min",
    };
    let unit = units::lookup(unit).expect("`day`, `h` and `min` are units");
    Ok(Value::with_unit(seconds / unit.factor, Some(unit)))
}

/// Calendar days from the date `a` shows to the date `b` shows.
pub(crate) fn civil_days(a: &Moment, b: &Moment) -> Result<i64, String> {
    Ok(day_number(b)? - day_number(a)?)
}

/// Days since 1970-01-01 of the date `m` shows in its zone.
fn day_number(m: &Moment) -> Result<i64, String> {
    let date = zoned(m)?.date();
    let (y, mo, d) = (
        i64::from(date.year()),
        i64::from(date.month()),
        i64::from(date.day()),
    );
    // Howard Hinnant's days_from_civil.
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Ok(era * 146_097 + doe - 719_468)
}

/// `days until 31 dec`: `day` and `week` count civil days from today, `workday` the Monday
/// to Friday days from tomorrow through the date; the other units count exact seconds from
/// now. A date written without a year that is already past means next year's (`roll`).
pub fn until(ctx: &Context, unit: Unit, target: Moment, roll: bool) -> Result<Value, String> {
    let today = day(ctx, 0)?;
    let target = if roll && civil_days(&today, &target)? < 0 {
        add(target, 1.0, unit_named("year"))?
    } else {
        target
    };
    let number = match unit.name {
        "day" => civil_days(&today, &target)? as f64,
        "week" => civil_days(&today, &target)? as f64 / 7.0,
        "workday" => workdays(day(ctx, 1)?, add(target, 1.0, unit_named("day"))?)? as f64,
        _ => (target.unix - ctx.now) as f64 / unit.factor,
    };
    Ok(Value::with_unit(number, Some(unit)))
}

/// `days since 1 march`: [`until`] the other way, from the date to today (or now). A date
/// written without a year that is still to come means last year's (`roll`).
pub fn since(ctx: &Context, unit: Unit, target: Moment, roll: bool) -> Result<Value, String> {
    let today = day(ctx, 0)?;
    let target = if roll && civil_days(&today, &target)? > 0 {
        add(target, -1.0, unit_named("year"))?
    } else {
        target
    };
    let number = match unit.name {
        "day" => civil_days(&target, &today)? as f64,
        "week" => civil_days(&target, &today)? as f64 / 7.0,
        "workday" => workdays(target, today)? as f64,
        _ => (ctx.now - target.unix) as f64 / unit.factor,
    };
    Ok(Value::with_unit(number, Some(unit)))
}

/// The period `days left in …` counts to the end of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Current {
    Today,
    Month,
    Year,
}

/// `days left in this month`: from today (days) or now (exact units) to the start of the
/// next period, the day and week counts of this month or year less today, so that on the
/// last day nothing is left; `workday` counts the Monday to Friday days from tomorrow
/// through the period's last day.
pub fn left(ctx: &Context, unit: Unit, current: Current) -> Result<Value, String> {
    let today = day(ctx, 0)?;
    let date = zoned(&today)?.date();
    let (first, step) = match current {
        Current::Today => (date, Span::new().try_days(1)),
        Current::Month => (date.first_of_month(), Span::new().try_months(1)),
        Current::Year => (date.first_of_year(), Span::new().try_years(1)),
    };
    let end = on_civil(ctx, next_start(first, step)?)?;
    let days = civil_days(&today, &end)? - i64::from(current != Current::Today);
    let number = match unit.name {
        "day" => days as f64,
        "week" => days as f64 / 7.0,
        "workday" => workdays(day(ctx, 1)?, end)? as f64,
        _ => (end.unix - ctx.now) as f64 / unit.factor,
    };
    Ok(Value::with_unit(number, Some(unit)))
}

/// `workdays in 2026`, `workdays in december`: the Monday to Friday days of a year, or of a
/// month of a year (this year when none is written).
pub fn workdays_in(ctx: &Context, month: Option<u8>, year: Option<i32>) -> Result<Value, String> {
    let year = match year {
        Some(year) => i16::try_from(year).map_err(|_| OUT_OF_RANGE.to_string())?,
        None => zoned(&now(ctx))?.year(),
    };
    let first =
        Date::new(year, month.map_or(1, |m| m as i8), 1).map_err(|_| OUT_OF_RANGE.to_string())?;
    let step = match month {
        Some(_) => Span::new().try_months(1),
        None => Span::new().try_years(1),
    };
    let end = next_start(first, step)?;
    let count = workdays(on_civil(ctx, first)?, on_civil(ctx, end)?)?;
    Ok(Value::with_unit(count as f64, Some(unit_named("workday"))))
}

/// `first` plus `step`: the start of the period after the one `first` starts.
fn next_start(first: Date, step: Result<Span, jiff::Error>) -> Result<Date, String> {
    step.and_then(|step| first.checked_add(step))
        .map_err(|_| OUT_OF_RANGE.to_string())
}

/// The Monday to Friday days in `[from, to)` by the civil dates they show; negative when
/// `to` comes first.
pub fn workdays(from: Moment, to: Moment) -> Result<i64, String> {
    let (a, b) = (day_number(&from)?, day_number(&to)?);
    Ok(if b < a {
        -weekdays_between(b, a)
    } else {
        weekdays_between(a, b)
    })
}

/// The Monday to Friday days among the day numbers `[a, b)`, `a <= b`.
fn weekdays_between(a: i64, b: i64) -> i64 {
    let days = b - a;
    let first = weekday_of(a);
    let rest = (0..days % 7).filter(|i| (first + i) % 7 < 5).count() as i64;
    days / 7 * 5 + rest
}

/// The weekday of a day number, Monday 0 (1970-01-01 was a Thursday).
fn weekday_of(day_number: i64) -> i64 {
    (day_number + 3).rem_euclid(7)
}

/// The first `weekday` on or after the date `m`: `from monday to friday` ends on the Friday
/// of that Monday's week.
pub fn weekday_from(m: Moment, weekday: u8) -> Result<Moment, String> {
    let from = weekday_of(day_number(&m)?);
    let offset = (i64::from(weekday) - from).rem_euclid(7);
    add(m, offset as f64, unit_named("day"))
}

/// Which day of a weekday's name: `monday` is the coming one (today included), `next
/// monday` the one in the next Monday-to-Sunday week, `last monday` in the previous one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Coming,
    Next,
    Last,
}

/// The date of a weekday (`0` is Monday) in the user's zone.
pub fn weekday(ctx: &Context, weekday: u8, which: Which) -> Result<Moment, String> {
    let today = day(ctx, 0)?;
    let now = weekday_of(day_number(&today)?);
    let weekday = i64::from(weekday);
    let offset = match which {
        Which::Coming => (weekday - now).rem_euclid(7),
        Which::Next => 7 - now + weekday,
        Which::Last => weekday - now - 7,
    };
    day(ctx, offset)
}

/// The ISO 8601 week `week` of `year` (this year when none is written), Monday to Sunday.
pub fn iso_week(ctx: &Context, week: u8, year: Option<i32>) -> Result<Value, String> {
    let year = match year {
        Some(year) => year,
        None => i32::from(zoned(&now(ctx))?.year()),
    };
    let monday = i16::try_from(year)
        .ok()
        .zip(i8::try_from(week).ok())
        .and_then(|(y, w)| ISOWeekDate::new(y, w, Weekday::Monday).ok())
        .ok_or_else(|| format!("no week {week} in {year}"))?
        .date();
    let sunday = monday
        .checked_add(Span::new().days(6))
        .map_err(|_| OUT_OF_RANGE.to_string())?;
    Ok(Value::Span(on_civil(ctx, monday)?, on_civil(ctx, sunday)?))
}

/// `zone`'s UTC offset less the user's, now, in hours.
pub fn offset_diff(ctx: &Context, zone: ZoneId) -> Result<Value, String> {
    ctx.mark_zone();
    let ts = Timestamp::from_second(ctx.now).map_err(|_| OUT_OF_RANGE.to_string())?;
    let offset = |zone: ZoneId| zones::tz(zone).to_offset(ts).seconds();
    let hours = f64::from(offset(zone) - offset(ctx.zone)) / 3600.0;
    Ok(Value::with_unit(hours, Some(unit_named("h"))))
}

/// `2024-03-15T14:30`: a wall time, given as unix seconds as if it were UTC, in the user's
/// zone.
pub fn local(ctx: &Context, wall: i64) -> Result<Moment, String> {
    ctx.mark_zone();
    let civil: DateTime = Timestamp::from_second(wall)
        .map_err(|_| OUT_OF_RANGE.to_string())?
        .to_zoned_datetime(TimeZone::UTC)
        .datetime();
    let at = civil
        .to_zoned_datetime(zones::tz(ctx.zone))
        .map_err(|_| OUT_OF_RANGE.to_string())?;
    Ok(moment(&at, ctx.zone, false))
}

/// Midnight of `date` in the user's zone, date-only.
fn on_civil(ctx: &Context, date: Date) -> Result<Moment, String> {
    ctx.mark_zone();
    let midnight = date
        .to_zoned_datetime(zones::tz(ctx.zone))
        .map_err(|_| OUT_OF_RANGE.to_string())?;
    Ok(moment(&midnight, ctx.zone, true))
}

/// A unit of the table by its name.
fn unit_named(name: &str) -> Unit {
    units::lookup(name).expect("a unit of the table")
}

/// `Thu, 19 Nov 2026, 17:42 MSK` with the zone's abbreviation (which can be numeric, `+04`),
/// or `Thu, 19 Nov 2026` for a date-only moment. Written by hand: jiff's `strftime` costs
/// about 32 KB of wasm.
pub fn format(m: &Moment) -> String {
    let Ok(z) = zoned(m) else {
        return OUT_OF_RANGE.into();
    };
    let date = format!("{}{}", day_text(&z), year_text(&z));
    if m.date_only {
        return date;
    }
    let info = z.time_zone().to_offset_info(z.timestamp());
    format!(
        "{date}, {:02}:{:02} {}",
        z.hour(),
        z.minute(),
        info.abbreviation()
    )
}

/// A week, `Mon, 26 Oct – Sun, 1 Nov 2026`; the first date carries its year only when the
/// years differ.
pub fn format_span(from: &Moment, to: &Moment) -> String {
    let (Ok(a), Ok(b)) = (zoned(from), zoned(to)) else {
        return OUT_OF_RANGE.into();
    };
    let first_year = if a.year() == b.year() {
        String::new()
    } else {
        year_text(&a)
    };
    format!(
        "{}{first_year} – {}{}",
        day_text(&a),
        day_text(&b),
        year_text(&b)
    )
}

/// `Thu, 19 Nov`.
fn day_text(z: &ZonedDateTime) -> String {
    const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let weekday = WEEKDAYS[z.weekday().to_monday_zero_offset() as usize];
    let month = MONTHS[(z.month() - 1) as usize];
    format!("{weekday}, {} {month}", z.day())
}

/// ` 2026`, the year with a space before it.
fn year_text(z: &ZonedDateTime) -> String {
    match z.year() {
        y if y < 0 => format!(" -{:04}", -i32::from(y)),
        y => format!(" {y:04}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A moment jiff cannot show: the helpers say so rather than count from day 0.
    #[test]
    fn day_counts_of_a_moment_out_of_range_are_errors() {
        let good = Moment {
            unix: 1_795_099_320,
            zone: zones::utc(),
            date_only: true,
        };
        let bad = Moment {
            unix: i64::MAX,
            ..good
        };
        let out = Some(OUT_OF_RANGE.to_string());
        assert_eq!(weekday_from(bad, 4).err(), out);
        assert_eq!(workdays(good, bad).err(), out);
        assert_eq!(workdays(bad, good).err(), out);
        assert_eq!(civil_days(&good, &bad).err(), out);
        assert_eq!(between(bad, good).err(), out);
        assert_eq!(workdays(good, good), Ok(0));
    }
}
