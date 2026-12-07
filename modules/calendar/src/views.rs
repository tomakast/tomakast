//! The module's views. For now only the event detail "Open Event" pushes for an ICS event.

use chrono::DateTime;
use chrono_tz::Tz;
use tomakast_core::{DetailView, ViewId};

use crate::agenda::time_range;
use crate::model::Occurrence;

/// Prefix of an event detail's view id; the occurrence id follows.
pub const EVENT_VIEW: &str = "calendar/event:";

/// "Wednesday, 9 December · 10:00–10:30" in `tz` ("All day" for an all-day event).
pub fn when(o: &Occurrence, tz: Tz) -> String {
    let day = |t: DateTime<chrono::Utc>| t.with_timezone(&tz).format("%A, %-d %B").to_string();
    format!("{} \u{b7} {}", day(o.start), time_range(o, tz))
}

/// The event's lines as plain text: title, time, calendar, location, meeting link.
fn lines(o: &Occurrence, tz: Tz) -> Vec<String> {
    let mut lines = vec![o.title.clone(), when(o, tz)];
    if !o.calendar.name.is_empty() {
        lines.push(format!("Calendar: {}", o.calendar.name));
    }
    if let Some(location) = o.location.as_deref().filter(|l| !l.is_empty()) {
        lines.push(format!("Location: {location}"));
    }
    if let Some(meeting) = &o.meeting {
        lines.push(format!("Meeting: {meeting}"));
    }
    lines
}

/// What "Copy Event Details" copies: the event's lines, then its notes.
pub fn details_text(o: &Occurrence, tz: Tz) -> String {
    let mut text = lines(o, tz).join("\n");
    if let Some(notes) = o.notes.as_deref().filter(|n| !n.trim().is_empty()) {
        text.push_str("\n\n");
        text.push_str(notes.trim());
    }
    text
}

/// The detail "Open Event" pushes for an event with no URL to open: the event's lines and its
/// notes as plain text (the view's markdown is inert: no HTML, no remote images).
pub fn event_view(o: &Occurrence, tz: Tz) -> DetailView {
    let mut paragraphs = lines(o, tz);
    paragraphs[0] = format!("# {}", o.title);
    if let Some(notes) = o.notes.as_deref().filter(|n| !n.trim().is_empty()) {
        paragraphs.push(notes.trim().to_owned());
    }
    DetailView {
        id: ViewId(format!("{EVENT_VIEW}{}", o.id)),
        title: o.title.clone(),
        markdown: paragraphs.join("\n\n"),
        metadata: Vec::new(),
        actions: Vec::new(),
    }
}
