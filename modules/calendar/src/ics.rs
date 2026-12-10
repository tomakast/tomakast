//! ICS feeds: parsing and recurrence expansion into occurrences.
//!
//! `calcard` parses the feed and expands each event: `RRULE`, `RDATE`, `EXDATE`,
//! `RECURRENCE-ID` overrides (`RANGE=THISANDFUTURE` too) and zone names (IANA, Windows,
//! Olson paths, a `VTIMEZONE`'s `X-LIC-LOCATION` or `X-MICROSOFT-CDO-TZID`). The glue here:
//!
//! - Each `UID` is expanded on its own. calcard matches an override to its instance by
//!   `(SEQUENCE, RECURRENCE-ID)` across the whole calendar, as a CalDAV resource holds one
//!   `UID`; a feed holds thousands, and Google bumps `SEQUENCE` on overrides.
//! - Times are normalised before calcard sees them: `TZID`s are rewritten to the IANA names
//!   they resolve to (no `VTIMEZONE` has to travel with an event), a UTC `DTSTART` gets
//!   `TZID=UTC` (calcard would expand it in the default zone), and a wall time in a DST gap
//!   or overlap gets the offset RFC 5545 §3.3.5 gives it (calcard drops such an event).
//! - A rule without `COUNT` starts a whole number of periods before the window instead of
//!   years before it, and is cut a little after it; `UNTIL` is given in the wall time
//!   calcard compares it with. A feed-wide budget bounds the instances expanded.
//! - `EXDATE` and overrides are applied to `RDATE` instances too.
//! - The window, all-day dates as local midnights, the occurrence fields.

use crate::meeting::find_meeting;
use crate::model::{CalendarRef, Occurrence, OpenWith};
use calcard::common::PartialDateTime;
use calcard::common::timezone::Tz;
use calcard::icalendar::dates::TimeOrDelta;
use calcard::icalendar::timezone::TzResolver;
use calcard::icalendar::utils::strip_mailto_scheme;
use calcard::icalendar::{
    ICalendar, ICalendarComponent, ICalendarComponentType, ICalendarFrequency, ICalendarParameter,
    ICalendarParameterName, ICalendarParameterValue, ICalendarProperty, ICalendarStatus,
    ICalendarValue,
};
use chrono::{
    DateTime, Datelike, Days, LocalResult, NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Timelike,
    Utc,
};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

/// Instances one event may expand to. A rule starts just before the window, so only a
/// sub-minute rule or a huge `COUNT` gets near it (a minutely one takes about 15 000).
const EXPANSION_LIMIT: usize = 50_000;

/// Instances a whole feed may expand to. A legitimate feed uses a small part of it: 5000
/// daily series take about 65 000.
const FEED_EXPANSION_BUDGET: usize = 500_000;

/// A parsed feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feed {
    /// `X-WR-CALNAME`.
    pub name: Option<String>,
    /// The calendar's owner: `name` when it is an email address (Google's primary calendars).
    pub owner: Option<String>,
    /// The occurrences that overlap the window, by start.
    pub occurrences: Vec<Occurrence>,
    /// What was read in part; the module warns when it changes for a link.
    pub partial: Partial,
}

/// What of a feed is read in part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Partial {
    /// `TZID`s nobody knows: their times are read as local time.
    pub unknown_zones: BTreeSet<String>,
    /// Events skipped for invalid dates or rules.
    pub invalid: usize,
    /// Events skipped for an end out of range.
    pub out_of_range: usize,
    /// Series cut at the per-event limit.
    pub capped: usize,
    /// The feed-wide budget ran out: the later series are skipped.
    pub budget_spent: bool,
}

impl Partial {
    /// Nothing was read in part.
    pub fn is_empty(&self) -> bool {
        *self == Partial::default()
    }
}

/// Parses an ICS body into the occurrences overlapping `window`. Floating and all-day times
/// are read in `local`, and so is a `TZID` nobody knows (listed in [`Feed::partial`]). Logs
/// nothing: the feed is read every 5 minutes.
pub fn parse_feed(
    body: &str,
    calendar_key: &str,
    window: Range<DateTime<Utc>>,
    local: chrono_tz::Tz,
) -> anyhow::Result<Feed> {
    parse_feed_within(
        body,
        calendar_key,
        window,
        local,
        EXPANSION_LIMIT,
        FEED_EXPANSION_BUDGET,
    )
}

/// `parse_feed` with the instances one event may expand to and the feed-wide budget given.
fn parse_feed_within(
    body: &str,
    calendar_key: &str,
    window: Range<DateTime<Utc>>,
    local: chrono_tz::Tz,
    expansion_limit: usize,
    feed_budget: usize,
) -> anyhow::Result<Feed> {
    let mut ical = ICalendar::parse(body).map_err(|_| anyhow::anyhow!("not an iCalendar body"))?;
    let Some(root) = ical.components.first() else {
        anyhow::bail!("not an iCalendar body");
    };
    if root.component_type != ICalendarComponentType::VCalendar {
        anyhow::bail!("not an iCalendar body");
    }

    let name = other_text(root, "X-WR-CALNAME").filter(|s| !s.is_empty());
    let owner = name.clone().filter(|name| name.contains('@'));
    let calendar = CalendarRef {
        key: calendar_key.to_owned(),
        name: name.clone().unwrap_or_default(),
        color: other_text(root, "X-APPLE-CALENDAR-COLOR").and_then(|c| normalize_color(&c)),
    };
    let resolver = ical.build_owned_tz_resolver().with_default(local);
    let unknown_zones = unknown_zones(&ical, &resolver);

    // Events by UID, in feed order.
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    let mut by_uid: HashMap<String, usize> = HashMap::new();
    for (index, comp) in ical.components.iter().enumerate() {
        if comp.component_type != ICalendarComponentType::VEvent {
            continue;
        }
        let uid = comp
            .uid()
            .map_or_else(|| format!("#{index}"), str::to_owned);
        match by_uid.get(&uid) {
            Some(&group) => groups[group].1.push(index),
            None => {
                by_uid.insert(uid.clone(), groups.len());
                groups.push((uid, vec![index]));
            }
        }
    }

    let cut = window.end + Days::new(2);
    let ctx = Context {
        calendar: &calendar,
        owner: owner.as_deref(),
        resolver: &resolver,
        local,
        window: &window,
        out_of_range: Cell::new(0),
    };
    let mut occurrences = Vec::new();
    let mut budget = feed_budget;
    // What the feed's one warning counts: events skipped or cut short.
    let (mut invalid, mut capped, mut budget_spent) = (0, 0, false);
    for (uid, indices) in groups {
        let mut components: Vec<ICalendarComponent> = indices
            .into_iter()
            .map(|index| std::mem::take(&mut ical.components[index]))
            .collect();
        // calcard applies a RANGE=THISANDFUTURE override only when the series reaches its
        // RECURRENCE-ID, so such a series keeps its own start.
        let may_shift = !components.iter().any(|comp| {
            comp.property(&ICalendarProperty::RecurrenceId)
                .is_some_and(|rid| rid.has_parameter(&ICalendarParameterName::Range))
        });
        for comp in &mut components {
            ctx.prepare(comp, cut, may_shift);
        }
        let recurring = components
            .iter()
            .any(|comp| comp.has_property(&ICalendarProperty::Rrule));
        let limit = expansion_limit.min(budget);
        let single = ICalendar { components };
        let expanded = single.expand_dates(local, limit);
        budget = budget.saturating_sub(expanded.events.len());
        if recurring && expanded.events.len() >= limit {
            if limit < expansion_limit {
                budget_spent = true;
            } else {
                capped += 1;
            }
        }
        invalid += expanded.errors.len();
        let removed = ctx.removed_instances(&single.components);
        for event in expanded.events {
            let comp = &single.components[event.comp_id as usize];
            // calcard applies EXDATE and overrides to RRULE instances only, not to RDATEs.
            if !removed.is_empty()
                && !comp.is_recurrence_override()
                && removed.contains(&to_utc(event.start, ctx.start_zone(comp)))
            {
                continue;
            }
            if let Some(occurrence) = ctx.occurrence(&uid, comp, event.start, event.end) {
                occurrences.push(occurrence);
            }
        }
    }
    let partial = Partial {
        unknown_zones,
        invalid,
        out_of_range: ctx.out_of_range.get(),
        capped,
        budget_spent,
    };
    occurrences.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
    // An RDATE equal to DTSTART or to an RRULE instance is the same occurrence.
    occurrences.dedup_by(|a, b| a.id == b.id);

    Ok(Feed {
        name,
        owner,
        occurrences,
        partial,
    })
}

struct Context<'a> {
    calendar: &'a CalendarRef,
    owner: Option<&'a str>,
    resolver: &'a TzResolver<String>,
    local: chrono_tz::Tz,
    window: &'a Range<DateTime<Utc>>,
    /// Events skipped for an end out of range.
    out_of_range: Cell<usize>,
}

impl Context<'_> {
    /// Rewrites a component so calcard expands it right:
    ///
    /// - Drops `SEQUENCE`, so calcard matches overrides to instances by `RECURRENCE-ID` alone.
    /// - Rewrites each `TZID` to the IANA name it resolves to, and gives a UTC `DTSTART`
    ///   `TZID=UTC`: calcard takes an instance's zone from `DTSTART`'s `TZID` only.
    /// - With `may_shift`, moves a rule without `COUNT` to start a whole number of periods
    ///   before the window (see [`Context::shift_start`]).
    /// - Ends every rule at `cut` at the latest, and writes `UNTIL` as a wall time in the zone
    ///   of `DTSTART`: calcard compares it with the instances' wall times as they are, so a
    ///   UTC `UNTIL` would be off by the zone's offset.
    /// - Gives a wall time in a DST gap or overlap an explicit offset (see
    ///   [`Context::pin_ambiguous`]).
    fn prepare(&self, comp: &mut ICalendarComponent, cut: DateTime<Utc>, may_shift: bool) {
        comp.entries
            .retain(|entry| entry.name != ICalendarProperty::Sequence);
        self.normalize_zones(comp);
        let zone = self.start_zone(comp);
        if may_shift {
            self.shift_start(comp, zone);
        }
        self.pin_ambiguous(comp);
        let cut = cut.with_timezone(&zone).naive_local();
        for entry in &mut comp.entries {
            if entry.name != ICalendarProperty::Rrule {
                continue;
            }
            for value in &mut entry.values {
                if let ICalendarValue::RecurrenceRule(rule) = value {
                    let until = rule
                        .until
                        .as_ref()
                        .and_then(|until| until.to_date_time()?.to_date_time_with_tz(zone))
                        .map_or(cut, |until| {
                            until.with_timezone(&zone).naive_local().min(cut)
                        });
                    rule.until = Some(PartialDateTime::from_naive_timestamp(
                        until.and_utc().timestamp(),
                    ));
                }
            }
        }
    }

    /// Rewrites each `TZID` that resolves to an IANA zone (through a name, a Windows name or
    /// a `VTIMEZONE` alias) to that zone's name, and adds `TZID=UTC` to a UTC `DTSTART`.
    fn normalize_zones(&self, comp: &mut ICalendarComponent) {
        for entry in &mut comp.entries {
            for param in &mut entry.params {
                if param.name != ICalendarParameterName::Tzid {
                    continue;
                }
                let Some(tzid) = param.value.as_text() else {
                    continue;
                };
                if let Some(Tz::Tz(zone)) = self.resolver.resolve(tzid)
                    && zone.name() != tzid
                {
                    param.value = ICalendarParameterValue::Text(zone.name().to_owned());
                }
            }
            let utc_start = entry.name == ICalendarProperty::Dtstart
                && entry.tz_id().is_none()
                && entry
                    .values
                    .first()
                    .and_then(|value| value.as_partial_date_time())
                    .and_then(|dt| dt.to_date_time())
                    .is_some_and(|dt| dt.offset.is_some_and(|o| o.local_minus_utc() == 0));
            if utc_start {
                entry.params.push(ICalendarParameter::new(
                    ICalendarParameterName::Tzid,
                    "UTC".to_owned(),
                ));
            }
        }
    }

    /// calcard iterates a rule from `DTSTART`, so a daily rule from 2015 or a secondly one
    /// walks years of instances to reach the window. A rule without `COUNT` whose period is
    /// fixed in wall time (`WEEKLY` and finer) has the same instances from a start a whole
    /// number of periods later; `DTSTART` (and `DTEND`) move to the last such start that
    /// still leaves the event's duration and two days before the window. Overrides of
    /// earlier instances are kept as calcard keeps unmatched ones.
    fn shift_start(&self, comp: &mut ICalendarComponent, zone: Tz) {
        let Some(rule) = comp
            .property(&ICalendarProperty::Rrule)
            .and_then(|entry| entry.values.first())
            .and_then(|value| match value {
                ICalendarValue::RecurrenceRule(rule) => Some(rule),
                _ => None,
            })
        else {
            return;
        };
        if rule.count.is_some() {
            return;
        }
        let unit: i64 = match rule.freq {
            ICalendarFrequency::Secondly => 1,
            ICalendarFrequency::Minutely => 60,
            ICalendarFrequency::Hourly => 3600,
            ICalendarFrequency::Daily => 86_400,
            ICalendarFrequency::Weekly => 7 * 86_400,
            ICalendarFrequency::Monthly | ICalendarFrequency::Yearly => return,
        };
        let period = unit * i64::from(rule.interval.unwrap_or(1).max(1));
        let Some(start) = naive_of(comp, &ICalendarProperty::Dtstart) else {
            return;
        };
        let Some(duration) = self.duration(comp, start) else {
            return;
        };
        let Some(target) = self
            .window
            .start
            .with_timezone(&zone)
            .naive_local()
            .checked_sub_signed(duration)
            .and_then(|t| t.checked_sub_days(Days::new(2)))
        else {
            return;
        };
        // A series that ended before the target has nothing to skip; moving its start past
        // UNTIL would make calcard reject it.
        let until = rule
            .until
            .as_ref()
            .and_then(|until| until.to_date_time()?.to_date_time_with_tz(zone))
            .map(|until| until.with_timezone(&zone).naive_local());
        if start >= target || until.is_some_and(|until| until < target) {
            return;
        }
        let shift = TimeDelta::seconds((target - start).num_seconds() / period * period);
        for entry in &mut comp.entries {
            if !matches!(
                entry.name,
                ICalendarProperty::Dtstart | ICalendarProperty::Dtend
            ) {
                continue;
            }
            for value in &mut entry.values {
                if let ICalendarValue::PartialDateTime(dt) = value
                    && let Some(naive) = dt.to_date_time().map(|dt| dt.date_time)
                    && let Some(moved) = naive.checked_add_signed(shift)
                {
                    set_naive(dt, moved);
                }
            }
        }
    }

    /// `DTEND - DTSTART` in wall time, else `DURATION`, else a day; `None` when out of range.
    fn duration(&self, comp: &ICalendarComponent, start: NaiveDateTime) -> Option<TimeDelta> {
        let duration = if let Some(end) = naive_of(comp, &ICalendarProperty::Dtend) {
            end.signed_duration_since(start)
        } else if let Some(ICalendarValue::Duration(duration)) = comp
            .property(&ICalendarProperty::Duration)
            .and_then(|entry| entry.values.first())
        {
            duration.to_time_delta()?
        } else {
            TimeDelta::days(1)
        };
        Some(duration.max(TimeDelta::zero()))
    }

    /// A wall time in a DST gap or overlap gets the offset RFC 5545 §3.3.5 gives it (the
    /// earlier instant in an overlap, the offset before the change in a gap, so 02:30 in a
    /// spring-forward gap is 03:30). calcard reads such a value with `.single()` and drops the
    /// event when there is no single answer; with an offset it reads the instant, and the wall
    /// time stays as written for the rule.
    fn pin_ambiguous(&self, comp: &mut ICalendarComponent) {
        for entry in &mut comp.entries {
            if !matches!(
                entry.name,
                ICalendarProperty::Dtstart
                    | ICalendarProperty::Dtend
                    | ICalendarProperty::Rdate
                    | ICalendarProperty::Exdate
                    | ICalendarProperty::RecurrenceId
            ) {
                continue;
            }
            let Some(Tz::Tz(zone)) = entry.tz_id().and_then(|tzid| self.resolver.resolve(tzid))
            else {
                continue;
            };
            for value in &mut entry.values {
                let ICalendarValue::PartialDateTime(dt) = value else {
                    continue;
                };
                if !dt.has_time() || dt.has_zone() {
                    continue;
                }
                let Some(naive) = dt.to_date_time().map(|dt| dt.date_time) else {
                    continue;
                };
                if matches!(zone.from_local_datetime(&naive), LocalResult::Single(_)) {
                    continue;
                }
                let offset = (naive - resolve_local(&zone, naive).naive_utc()).num_seconds();
                let abs = offset.unsigned_abs();
                dt.tz_minus = offset < 0;
                dt.tz_hour = Some((abs / 3600) as u8);
                dt.tz_minute = Some((abs % 3600 / 60) as u8);
            }
        }
    }

    fn occurrence(
        &self,
        uid: &str,
        comp: &ICalendarComponent,
        start: DateTime<Tz>,
        end: TimeOrDelta<DateTime<Tz>, TimeDelta>,
    ) -> Option<Occurrence> {
        let all_day = comp
            .property(&ICalendarProperty::Dtstart)
            .and_then(|entry| entry.values.first())
            .and_then(|value| value.as_partial_date_time())
            .is_some_and(|dt| !dt.has_time());
        let start_tz = self.start_zone(comp);
        let span = if all_day {
            let first = start.naive_local().date();
            let last = match end {
                TimeOrDelta::Time(end) => Some(end.naive_local().date()),
                TimeOrDelta::Delta(delta) => {
                    first.checked_add_days(Days::new(delta.num_days().max(0) as u64))
                }
            };
            last.zip(first.checked_add_days(Days::new(1)))
                .map(|(last, next)| (self.midnight(first), self.midnight(last.max(next))))
        } else {
            let start_utc = to_utc(start, start_tz);
            match end {
                TimeOrDelta::Time(end) => Some(to_utc(end, start_tz)),
                TimeOrDelta::Delta(delta) => start_utc.checked_add_signed(delta),
            }
            .map(|end_utc| (start_utc, end_utc.max(start_utc)))
        };
        let Some((start_utc, end_utc)) = span else {
            self.out_of_range.set(self.out_of_range.get() + 1);
            return None;
        };
        let overlaps = start_utc < self.window.end
            && (end_utc > self.window.start
                || (end_utc == start_utc && start_utc >= self.window.start));
        if !overlaps {
            return None;
        }

        let original = self.original_start(comp).unwrap_or(start_utc);
        let location = text(comp, &ICalendarProperty::Location);
        let notes = text(comp, &ICalendarProperty::Description);
        let mut fields: Vec<String> = comp
            .properties(&ICalendarProperty::Conference)
            .filter_map(|entry| entry.values.first()?.as_text().map(str::to_owned))
            .collect();
        fields.extend(other_text(comp, "X-GOOGLE-CONFERENCE"));
        fields.extend(text(comp, &ICalendarProperty::Url));
        fields.extend(location.clone());
        fields.extend(notes.clone());
        let fields: Vec<&str> = fields.iter().map(String::as_str).collect();

        Some(Occurrence {
            id: format!("{}:{uid}:{}", self.calendar.key, original.timestamp()),
            uid: uid.to_string(),
            calendar: self.calendar.clone(),
            title: text(comp, &ICalendarProperty::Summary).unwrap_or_default(),
            start: start_utc,
            end: end_utc,
            all_day,
            location,
            notes,
            meeting: find_meeting(&fields),
            cancelled: comp.status() == Some(&ICalendarStatus::Cancelled),
            declined: self.owner.is_some_and(|owner| declined_by(comp, owner)),
            open: OpenWith::Detail,
        })
    }

    /// The start an override replaces: its `RECURRENCE-ID`. None for anything else, and for
    /// a `RANGE=THISANDFUTURE` override, which stands for several instances.
    fn original_start(&self, comp: &ICalendarComponent) -> Option<DateTime<Utc>> {
        let entry = comp.property(&ICalendarProperty::RecurrenceId)?;
        if entry.has_parameter(&ICalendarParameterName::Range) {
            return None;
        }
        let rid = entry.values.first()?.as_partial_date_time()?;
        self.instant(rid, self.entry_zone(comp, entry.tz_id()))
    }

    /// The instants one UID's `EXDATE`s and overrides take out of its instances.
    fn removed_instances(&self, components: &[ICalendarComponent]) -> HashSet<DateTime<Utc>> {
        let mut removed = HashSet::new();
        for comp in components {
            if comp.component_type != ICalendarComponentType::VEvent {
                continue;
            }
            if comp.is_recurrence_override() {
                removed.extend(self.original_start(comp));
                continue;
            }
            for entry in comp.properties(&ICalendarProperty::Exdate) {
                let tz = self.entry_zone(comp, entry.tz_id());
                removed.extend(
                    entry
                        .values
                        .iter()
                        .filter_map(|value| value.as_partial_date_time())
                        .filter_map(|dt| self.instant(dt, tz)),
                );
            }
        }
        removed
    }

    /// The zone of `DTSTART`, `local` when it has none or an unknown one.
    fn start_zone(&self, comp: &ICalendarComponent) -> Tz {
        self.entry_zone(comp, None)
    }

    /// The zone of a property with `tzid`, else of the component's `DTSTART`.
    fn entry_zone(&self, comp: &ICalendarComponent, tzid: Option<&str>) -> Tz {
        self.resolver.resolve_or_default(tzid.or_else(|| {
            comp.property(&ICalendarProperty::Dtstart)
                .and_then(|entry| entry.tz_id())
        }))
    }

    /// A date or date-time value in `tz` (a date is its midnight), as calcard reads instances.
    fn instant(&self, value: &PartialDateTime, tz: Tz) -> Option<DateTime<Utc>> {
        let dt = value.to_date_time()?.to_date_time_with_tz(tz)?;
        Some(to_utc(dt, tz))
    }

    fn midnight(&self, date: NaiveDate) -> DateTime<Utc> {
        resolve_local(&self.local, date.and_time(chrono::NaiveTime::MIN))
    }
}

/// calcard leaves a recurring instance floating when its wall time falls in a DST gap or
/// overlap; such a time is read in the event's zone here.
fn to_utc(dt: DateTime<Tz>, zone: Tz) -> DateTime<Utc> {
    if dt.timezone().is_floating() && !zone.is_floating() {
        resolve_local(&zone, dt.naive_local())
    } else {
        dt.with_timezone(&Utc)
    }
}

/// A wall time in `tz`: the earlier of two in an overlap, an hour later in a gap.
fn resolve_local<T: TimeZone>(tz: &T, naive: NaiveDateTime) -> DateTime<Utc> {
    tz.from_local_datetime(&naive)
        .earliest()
        .or_else(|| {
            let later = naive.checked_add_signed(TimeDelta::hours(1))?;
            tz.from_local_datetime(&later).earliest()
        })
        .map_or_else(|| naive.and_utc(), |dt| dt.with_timezone(&Utc))
}

/// The wall time of a component's date or date-time property, as written.
fn naive_of(comp: &ICalendarComponent, prop: &ICalendarProperty) -> Option<NaiveDateTime> {
    let value = comp
        .property(prop)?
        .values
        .first()?
        .as_partial_date_time()?;
    Some(value.to_date_time()?.date_time)
}

/// Writes a wall time into a date or date-time value, keeping its kind and offset.
fn set_naive(dt: &mut PartialDateTime, naive: NaiveDateTime) {
    let Ok(year) = u16::try_from(naive.year()) else {
        return;
    };
    let has_time = dt.has_time();
    dt.year = Some(year);
    dt.month = Some(naive.month() as u8);
    dt.day = Some(naive.day() as u8);
    if has_time {
        dt.hour = Some(naive.hour() as u8);
        dt.minute = Some(naive.minute() as u8);
        dt.second = Some(naive.second() as u8);
    }
}

fn declined_by(comp: &ICalendarComponent, owner: &str) -> bool {
    comp.properties(&ICalendarProperty::Attendee).any(|entry| {
        let is_owner = entry
            .values
            .first()
            .and_then(|value| value.as_text())
            .is_some_and(|address| strip_mailto_scheme(address).eq_ignore_ascii_case(owner));
        let declined = entry
            .parameter(&ICalendarParameterName::Partstat)
            .and_then(|value| value.as_text())
            .is_some_and(|status| status.eq_ignore_ascii_case("DECLINED"));
        is_owner && declined
    })
}

/// A property's text, `None` when absent or empty. Values calcard split on commas are
/// joined back.
fn text(comp: &ICalendarComponent, prop: &ICalendarProperty) -> Option<String> {
    entry_text(comp.property(prop)?.values.as_slice())
}

fn other_text(comp: &ICalendarComponent, name: &str) -> Option<String> {
    let entry = comp.entries.iter().find(
        |entry| matches!(&entry.name, ICalendarProperty::Other(n) if n.eq_ignore_ascii_case(name)),
    )?;
    entry_text(&entry.values)
}

fn entry_text(values: &[ICalendarValue]) -> Option<String> {
    let parts: Vec<&str> = values.iter().filter_map(|v| v.as_text()).collect();
    let joined = parts.join(",");
    let trimmed = joined.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// `#RRGGBB` or `#RRGGBBAA` (Apple) to `#rrggbb`.
fn normalize_color(value: &str) -> Option<String> {
    let hex = value.trim().strip_prefix('#')?;
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex[..6].to_ascii_lowercase()))
}

/// The `TZID`s no zone name or `VTIMEZONE` alias resolves; such times are read as local time.
fn unknown_zones(ical: &ICalendar, resolver: &TzResolver<String>) -> BTreeSet<String> {
    ical.components
        .iter()
        .filter(|comp| comp.component_type == ICalendarComponentType::VEvent)
        .flat_map(|comp| comp.entries.iter())
        .filter_map(|entry| entry.tz_id())
        .filter(|tzid| resolver.resolve(tzid).is_none())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Europe::Berlin;

    /// Series of 50 instances at most, 500 in the whole feed.
    fn parse(events: &str) -> Feed {
        let body =
            format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\n{events}END:VCALENDAR\r\n");
        // 2026-12-07T00:00 Europe/Berlin, 8 days.
        let start = Utc.with_ymd_and_hms(2026, 12, 6, 23, 0, 0).unwrap();
        parse_feed_within(
            &body,
            "0123abcd",
            start..start + Days::new(8),
            Berlin,
            50,
            500,
        )
        .unwrap()
    }

    #[test]
    fn the_feed_budget_skips_later_series() {
        let daily = "BEGIN:VEVENT\r\nUID:daily\r\nDTSTART:20261201T090000Z\r\n\
                     DTEND:20261201T093000Z\r\nRRULE:FREQ=DAILY\r\nSUMMARY:Daily\r\nEND:VEVENT\r\n";
        let daily_count = |feed: &Feed| {
            feed.occurrences
                .iter()
                .filter(|o| o.title == "Daily")
                .count()
        };
        let alone = parse(daily);
        assert_eq!(daily_count(&alone), 8);
        assert!(alone.partial.is_empty());

        // Ten series that each expand to the limit use up the budget.
        let mut events = String::new();
        for i in 0..10 {
            events.push_str(&format!(
                "BEGIN:VEVENT\r\nUID:s{i}\r\nDTSTART:20150101T000000Z\r\n\
                 DTEND:20150101T000001Z\r\nRRULE:FREQ=SECONDLY\r\nEND:VEVENT\r\n"
            ));
        }
        events.push_str(daily);
        let feed = parse(&events);
        assert_eq!(daily_count(&feed), 0);
        assert!(feed.partial.budget_spent);
        assert_eq!(feed.partial.capped, 10);
    }
}
