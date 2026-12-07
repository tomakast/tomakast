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
