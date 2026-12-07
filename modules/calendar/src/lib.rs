//! The calendar module: events from ICS links (and, on macOS, EventKit).

pub mod agenda;
pub mod fetch;
pub mod ics;
pub mod meeting;
pub mod model;

pub use fetch::{Cache, FetchError, LinkError, fetch, link_key, normalize_link};
pub use ics::{Feed, parse_feed};
pub use meeting::find_meeting;
pub use model::{CalendarRef, Occurrence, OpenWith};
