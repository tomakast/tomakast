//! Events as the module shows them, whatever their source.

use chrono::{DateTime, Utc};

/// The calendar an occurrence belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarRef {
    /// Stable key of the source: the link key of an ICS link, the EventKit calendar id.
    pub key: String,
    pub name: String,
    /// `#rrggbb`.
    pub color: Option<String>,
}

/// What "Open event" does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenWith {
    /// The module's own detail view (ICS events have no reliable URL).
    Detail,
    Url(String),
}

/// One instance of an event: a single event, or one date of a recurring one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    /// `<calendar key>:<UID>:<original start unix>`.
    pub id: String,
    /// The iCalendar UID (EventKit: `calendarItemExternalIdentifier`, else `eventIdentifier`).
    /// Two copies of an event in different calendars share it. Empty: unknown, never merged.
    pub uid: String,
    pub calendar: CalendarRef,
    pub title: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// Start and end are local midnights then.
    pub all_day: bool,
    pub location: Option<String>,
    pub notes: Option<String>,
    /// The meeting link, see [`crate::meeting::find_meeting`].
    pub meeting: Option<String>,
    pub cancelled: bool,
    /// Declined by the calendar's owner.
    pub declined: bool,
    pub open: OpenWith,
}

/// Calendar access the system grants (EventKit on macOS). Elsewhere, and outside the app
/// bundle, it stays `NotDetermined`: nothing was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Access {
    #[default]
    NotDetermined,
    /// Denied, restricted, or write-only: no events to read.
    Denied,
    Granted,
}

/// A calendar of the system's (EventKit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemCalendar {
    /// EventKit's `calendarIdentifier`: the occurrences' `calendar.key`, the `hidden` entry.
    pub id: String,
    pub title: String,
    /// The account (EventKit source) it belongs to: "iCloud", "Google", "On My Mac".
    pub account: String,
    /// `#rrggbb`; empty when the colour is unknown.
    pub color: String,
}
