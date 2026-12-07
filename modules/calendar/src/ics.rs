//! ICS feeds: parsing and recurrence expansion into occurrences.
//!
//! `calcard` parses the feed and expands each event: `RRULE`, `RDATE`, `EXDATE`,
//! `RECURRENCE-ID` overrides (`RANGE=THISANDFUTURE` too) and zone names (IANA, Windows,
//! Olson paths, a `VTIMEZONE`'s `X-LIC-LOCATION` or `X-MICROSOFT-CDO-TZID`). The glue here:
//!
//! - Each `UID` is expanded on its own. calcard matches an override to its instance by
//!   `(SEQUENCE, RECURRENCE-ID)` across the whole calendar, as a CalDAV resource holds one
//!   `UID`; a feed holds thousands, and Google bumps `SEQUENCE` on overrides.
//! - Rules are cut a little after the window, so an endless rule stops there.
//! - The window, all-day dates as local midnights, the occurrence fields.

use crate::meeting::find_meeting;
use crate::model::{CalendarRef, Occurrence, OpenWith};
use calcard::common::PartialDateTime;
use calcard::common::timezone::Tz;
use calcard::icalendar::dates::TimeOrDelta;
use calcard::icalendar::timezone::TzResolver;
use calcard::icalendar::utils::strip_mailto_scheme;
use calcard::icalendar::{
    ICalendar, ICalendarComponent, ICalendarComponentType, ICalendarParameterName,
    ICalendarProperty, ICalendarStatus, ICalendarValue,
};
use chrono::{DateTime, Days, NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Utc};
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::str::FromStr;

/// Instances one event may expand to, counted from its first. With rules cut at the window,
/// only a sub-daily rule running for decades gets near it.
const EXPANSION_LIMIT: usize = 200_000;

/// A parsed feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feed {
    /// `X-WR-CALNAME`.
    pub name: Option<String>,
    /// The calendar's owner: `name` when it is an email address (Google's primary calendars).
    pub owner: Option<String>,
    /// The occurrences that overlap the window, by start.
    pub occurrences: Vec<Occurrence>,
}

/// Parses an ICS body into the occurrences overlapping `window`. Floating and all-day times
/// are read in `local`, and so is a `TZID` nobody knows (with a warning naming `calendar_key`).
pub fn parse_feed(
    body: &str,
    calendar_key: &str,
    window: Range<DateTime<Utc>>,
    local: chrono_tz::Tz,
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
    warn_unknown_zones(&ical, &resolver, calendar_key);

    // A VTIMEZONE whose TZID is not a zone name itself (an alias through X-LIC-LOCATION or
    // X-MICROSOFT-CDO-TZID) goes along with every event, so calcard resolves it there too.
    let aliases: Vec<ICalendarComponent> = ical
        .timezones()
        .filter(|tz| {
            tz.timezone()
                .is_some_and(|(id, _)| Tz::from_str(id).is_err())
        })
        .map(|tz| ICalendarComponent {
            component_type: ICalendarComponentType::VTimezone,
            entries: tz.entries.clone(),
            component_ids: Vec::new(),
        })
        .collect();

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

    let cut = PartialDateTime::from_utc_timestamp((window.end + Days::new(2)).timestamp());
    let ctx = Context {
        calendar: &calendar,
        owner: owner.as_deref(),
        resolver: &resolver,
        local,
        window: &window,
    };
    let mut occurrences = Vec::new();
    for (uid, indices) in groups {
        let mut components = aliases.clone();
        for index in indices {
            let mut comp = std::mem::take(&mut ical.components[index]);
            prepare(&mut comp, &cut);
            components.push(comp);
        }
        let single = ICalendar { components };
        let expanded = single.expand_dates(local, EXPANSION_LIMIT);
        if !expanded.errors.is_empty() {
            tracing::debug!(
                calendar = calendar_key,
                errors = expanded.errors.len(),
                "events skipped"
            );
        }
        for event in expanded.events {
            let comp = &single.components[event.comp_id as usize];
            if let Some(occurrence) = ctx.occurrence(&uid, comp, event.start, event.end) {
                occurrences.push(occurrence);
            }
        }
    }
    occurrences.sort_by(|a, b| a.start.cmp(&b.start).then_with(|| a.id.cmp(&b.id)));

    Ok(Feed {
        name,
        owner,
        occurrences,
    })
}

/// Drops `SEQUENCE`, so calcard matches overrides to instances by `RECURRENCE-ID` alone, and
/// ends every rule at `cut`.
fn prepare(comp: &mut ICalendarComponent, cut: &PartialDateTime) {
    comp.entries
        .retain(|entry| entry.name != ICalendarProperty::Sequence);
    let cut_at = cut.to_date_time().map(|dt| dt.date_time);
    for entry in &mut comp.entries {
        if entry.name != ICalendarProperty::Rrule {
            continue;
        }
        for value in &mut entry.values {
            if let ICalendarValue::RecurrenceRule(rule) = value {
                let until = rule
                    .until
                    .as_ref()
                    .and_then(|until| until.to_date_time())
                    .map(|dt| dt.date_time);
                if until.is_none() || until > cut_at {
                    rule.until = Some(cut.clone());
                }
            }
        }
    }
}

struct Context<'a> {
    calendar: &'a CalendarRef,
    owner: Option<&'a str>,
    resolver: &'a TzResolver<String>,
    local: chrono_tz::Tz,
    window: &'a Range<DateTime<Utc>>,
}

impl Context<'_> {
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
        let start_tz = self.resolver.resolve_or_default(
            comp.property(&ICalendarProperty::Dtstart)
                .and_then(|entry| entry.tz_id()),
        );
        let (start_utc, end_utc) = if all_day {
            let first = start.naive_local().date();
            let last = match end {
                TimeOrDelta::Time(end) => end.naive_local().date(),
                TimeOrDelta::Delta(delta) => first + Days::new(delta.num_days().max(0) as u64),
            }
            .max(first + Days::new(1));
            (self.midnight(first), self.midnight(last))
        } else {
            let start_utc = to_utc(start, start_tz);
            let end_utc = match end {
                TimeOrDelta::Time(end) => to_utc(end, start_tz),
                TimeOrDelta::Delta(delta) => start_utc + delta,
            }
            .max(start_utc);
            (start_utc, end_utc)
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
        let tz = self.resolver.resolve_or_default(entry.tz_id().or_else(|| {
            comp.property(&ICalendarProperty::Dtstart)
                .and_then(|entry| entry.tz_id())
        }));
        if !rid.has_time() {
            return Some(self.midnight(rid.to_date_time()?.date_time.date()));
        }
        Some(to_utc(rid.to_date_time()?.to_date_time_with_tz(tz)?, tz))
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
            tz.from_local_datetime(&(naive + TimeDelta::hours(1)))
                .earliest()
        })
        .map_or_else(|| naive.and_utc(), |dt| dt.with_timezone(&Utc))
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

/// Warns once per `TZID` that no zone name or `VTIMEZONE` alias resolves; such times are
/// read as local time.
fn warn_unknown_zones(ical: &ICalendar, resolver: &TzResolver<String>, calendar_key: &str) {
    let unknown: BTreeSet<&str> = ical
        .components
        .iter()
        .filter(|comp| comp.component_type == ICalendarComponentType::VEvent)
        .flat_map(|comp| comp.entries.iter())
        .filter_map(|entry| entry.tz_id())
        .filter(|tzid| resolver.resolve(tzid).is_none())
        .collect();
    for tzid in unknown {
        tracing::warn!(
            calendar = calendar_key,
            tzid,
            "unknown time zone, reading its times as local time"
        );
    }
}
