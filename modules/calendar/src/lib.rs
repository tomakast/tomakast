//! The calendar module: events from ICS links (and, on macOS, EventKit).

pub mod ics;
pub mod meeting;
pub mod model;

pub use ics::{Feed, parse_feed};
pub use meeting::find_meeting;
pub use model::{CalendarRef, Occurrence, OpenWith};
