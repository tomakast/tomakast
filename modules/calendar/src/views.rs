//! The module's views: My Schedule, Calendars, the add-link form and the event detail.
//!
//! Feed text (titles, locations, notes) is untrusted and plain text (notes that are HTML are
//! made plain first, see [`crate::notes::plain`]): [`escape`] makes it inert in the views'
//! markdown. The one markdown it gets is in the event detail: [`escape_linked`]
//! turns the URLs in its notes into links that show the URL itself. The detail's attributes
//! are fields ([`detail_fields`]), plain text the UI shows as is.

use std::ops::Range;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use linkify::{LinkFinder, LinkKind};
use tomakast_core::{
    Accessory, Action, DetailField, DetailView, FieldKind, FormField, FormView, Icon, ListLayout,
    ListRow, ListView, SearchMode, ViewId, checked_url,
};

use crate::agenda::{schedule, time_range};
use crate::fetch::link_key;
use crate::model::{Access, Occurrence};
use crate::next::{calendar_icon, color_icon, event_actions};
use crate::notes;
use crate::state::{State, link_host};

/// View ids.
pub const SCHEDULE_VIEW: &str = "calendar/schedule";
pub const CALENDARS_VIEW: &str = "calendar/calendars";
pub const ADD_LINK_VIEW: &str = "calendar/add-link";
/// Prefix of an event detail's view id; the occurrence id follows.
pub const EVENT_VIEW: &str = "calendar/event:";

/// The form field holding the link.
pub const LINK_FIELD: &str = "link";
/// The Calendars row that opens the add-link form.
pub const ADD_ROW: &str = "add";
/// The My Schedule row shown with no source at all.
pub const CONNECT_ROW: &str = "connect";
/// The My Schedule row shown with no source and calendar access denied.
pub const ALLOW_ROW: &str = "allow-access";
/// Prefix of a system calendar's Calendars row id; its `calendarIdentifier` follows.
pub const SYSTEM_ROW: &str = "system:";
/// Where calendar access is given back (System Settings, Privacy, Calendars).
pub const PRIVACY_CALENDARS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars";

fn action(id: &str, title: &str) -> Action {
    Action {
        id: id.into(),
        title: title.into(),
        shortcut: None,
    }
}

fn refresh_action() -> Action {
    Action {
        shortcut: Some("mod+r".into()),
        ..action("refresh", "Refresh Calendars")
    }
}

/// `text` as inert markdown: special characters escaped and line breaks kept (a backslash
/// hard break within a paragraph, an empty line between paragraphs). Indentation is dropped,
/// or a line would turn into code.
pub fn escape(text: &str) -> String {
    escape_lines(text, false)
}

/// [`escape`], but the http, https and `mailto:` URLs in `text` become links whose text is
/// the URL itself, `[url](<url>)`. Only what the views may open (`checked_url`) and has no
/// `<` or `>` is linked; the rest stays escaped. A bare e-mail address stays text.
pub fn escape_linked(text: &str) -> String {
    escape_lines(text, true)
}

fn escape_lines(text: &str, links: bool) -> String {
    let lines: Vec<String> = text.lines().map(|l| escape_line(l.trim(), links)).collect();
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        out.push_str(line);
        match lines.get(i + 1) {
            None => {}
            Some(next) if line.is_empty() || next.is_empty() => out.push('\n'),
            Some(_) => out.push_str("\\\n"),
        }
    }
    out
}

fn escape_line(line: &str, links: bool) -> String {
    let mut out = String::with_capacity(line.len());
    let mut digits = true;
    let mut at = 0;
    for range in if links { links_in(line) } else { Vec::new() } {
        escape_text(&line[at..range.start], at == 0, &mut digits, &mut out);
        let url = &line[range.clone()];
        out.push('[');
        escape_text(url, false, &mut false, &mut out);
        out.push_str("](<");
        // Escaped, or the parser would read `\x` and `&amp;` in the destination as markup.
        for c in url.chars() {
            if matches!(c, '\\' | '&') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push_str(">)");
        digits = false;
        at = range.end;
    }
    escape_text(&line[at..], at == 0, &mut digits, &mut out);
    out
}

/// Appends `text` escaped to `out`; `line_start` when it starts the line, `digits` whether
/// all of the line before it is digits.
fn escape_text(text: &str, line_start: bool, digits: &mut bool, out: &mut String) {
    for (i, c) in text.chars().enumerate() {
        let special = match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '(' | ')' | '#' | '&' | '|' | '~'
            | '{' | '}' | '!' => true,
            // Only meaningful at the start of a line: a list, a rule, a setext heading.
            '-' | '+' | '=' => line_start && i == 0,
            // "1." starts a list.
            '.' => (i > 0 || !line_start) && *digits,
            _ => false,
        };
        *digits &= c.is_ascii_digit();
        if special {
            out.push('\\');
        }
        out.push(c);
    }
}

/// The byte ranges of the URLs in `line` that [`escape_linked`] links: http and https URLs,
/// and e-mail addresses right after `mailto:` (with it).
fn links_in(line: &str) -> Vec<Range<usize>> {
    const MAILTO: &str = "mailto:";
    let mut finder = LinkFinder::new();
    finder.kinds(&[LinkKind::Url, LinkKind::Email]);
    // The end of the last link taken: a `mailto:` may be the tail of the URL before it.
    let mut taken = 0;
    finder
        .links(line)
        .filter_map(|link| {
            let mut start = link.start();
            if *link.kind() == LinkKind::Email {
                let scheme = start
                    .checked_sub(MAILTO.len())
                    .and_then(|from| line.get(from..start))?;
                if !scheme.eq_ignore_ascii_case(MAILTO) {
                    return None;
                }
                start -= MAILTO.len();
            }
            let url = &line[start..link.end()];
            let take = start >= taken && !url.contains(['<', '>']) && checked_url(url).is_ok();
            take.then(|| {
                taken = link.end();
                start..link.end()
            })
        })
        .collect()
}

/// "Wednesday, 9 December · 10:00–10:30" in `tz` ("All day" for an all-day event).
pub fn when(o: &Occurrence, tz: Tz) -> String {
    let day = |t: DateTime<Utc>| t.with_timezone(&tz).format("%A, %-d %B").to_string();
    format!("{} \u{b7} {}", day(o.start), time_range(o, tz))
}

/// What "Copy Event Details" copies: title, time, calendar, location, meeting link, notes
/// (as plain text, see [`notes::plain`]).
pub fn details_text(o: &Occurrence, tz: Tz) -> String {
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
    let mut text = lines.join("\n");
    if let Some(notes) = plain_notes(o) {
        text.push_str("\n\n");
        text.push_str(notes.trim());
    }
    text
}

/// The event's attributes, for the top of the detail view and of the schedule's detail pane:
/// a line each with an icon, the time (`clock`), the meeting link (`link`), the location
/// (`map-pin`) and the calendar (`calendar`), each on one line, absent ones left out. The text
/// is the feed's own, plain (the UI shows it as is). A location that is the meeting link, or
/// holds nothing but it, is left out: the meeting line has it.
pub fn detail_fields(o: &Occurrence, tz: Tz) -> Vec<DetailField> {
    let mut fields = vec![DetailField {
        icon: Icon::Named("clock".into()),
        text: when(o, tz),
        link: None,
    }];
    let meeting = o.meeting.as_deref().map(one_line).filter(|m| !m.is_empty());
    if let Some(meeting) = &meeting {
        fields.push(field("link", meeting));
    }
    if let Some(location) = o
        .location
        .as_deref()
        .map(one_line)
        .filter(|l| !l.is_empty())
        .filter(|l| !meeting.as_deref().is_some_and(|m| only_link(l, m)))
    {
        fields.push(field("map-pin", &location));
    }
    let calendar = one_line(&o.calendar.name);
    if !calendar.is_empty() {
        fields.push(DetailField {
            icon: Icon::Named("calendar".into()),
            text: calendar,
            link: None,
        });
    }
    fields
}

/// A field showing `text` (one line). When `text` is one URL the views may open, its text is
/// the URL without its scheme and trailing slash, and it links to the URL; when it holds one
/// such URL among other text, the text stays and it links to that URL. Otherwise no link.
fn field(icon: &str, text: &str) -> DetailField {
    let (text, link) = match links_in(text).as_slice() {
        [range] if *range == (0..text.len()) => (short_url(text), Some(text.to_owned())),
        [range] => (text.to_owned(), Some(text[range.clone()].to_owned())),
        _ => (text.to_owned(), None),
    };
    DetailField {
        icon: Icon::Named(icon.into()),
        text,
        link,
    }
}

/// `url` without an `http://` or `https://` scheme and a trailing slash, as a link's text.
fn short_url(url: &str) -> String {
    let rest = ["https://", "http://"]
        .iter()
        .find_map(|scheme| {
            url.get(..scheme.len())
                .filter(|s| s.eq_ignore_ascii_case(scheme))
                .map(|_| &url[scheme.len()..])
        })
        .unwrap_or(url);
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() { url } else { rest }.to_owned()
}

/// Whether `location` holds nothing but the link `meeting` (and punctuation or spaces).
fn only_link(location: &str, meeting: &str) -> bool {
    // A location out of HTML may keep the `&amp;` the meeting link lost.
    let location = location.replace("&amp;", "&");
    let meeting = meeting.trim_end_matches('/');
    !meeting.is_empty()
        && location.contains(meeting)
        && !location
            .replace(meeting, "")
            .chars()
            .any(char::is_alphanumeric)
}

/// The event as markdown, under [`detail_fields`]: its notes as plain text, empty without
/// notes. The title is not in it: the detail view's header and the schedule's detail pane
/// show it above the fields. The notes are escaped; their http, https and `mailto:` URLs are
/// links showing themselves.
pub fn detail_markdown(o: &Occurrence) -> String {
    plain_notes(o)
        .map(|notes| escape_linked(&notes))
        .unwrap_or_default()
}

/// `text` on one line, its runs of whitespace (line breaks too) a single space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The event's notes as plain text, if they show anything.
fn plain_notes(o: &Occurrence) -> Option<std::borrow::Cow<'_, str>> {
    o.notes
        .as_deref()
        .map(notes::plain)
        .filter(|n| !n.trim().is_empty())
}

/// The detail "Open Event" pushes for an event with no URL to open.
pub fn event_view(o: &Occurrence, tz: Tz) -> DetailView {
    DetailView {
        id: ViewId(format!("{EVENT_VIEW}{}", o.id)),
        title: o.title.clone(),
        markdown: detail_markdown(o),
        fields: detail_fields(o, tz),
        metadata: Vec::new(),
        actions: Vec::new(),
    }
}

fn list(id: &str, title: &str, placeholder: &str, rows: Vec<ListRow>, detail: bool) -> ListView {
    ListView {
        filters: Vec::new(),
        id: ViewId(id.into()),
        title: title.into(),
        placeholder: placeholder.into(),
        search: SearchMode::CoreFilter,
        query: String::new(),
        revision: 0,
        rows,
        show_detail: detail,
        layout: ListLayout::Rows,
        footer_action: None,
        busy: false,
    }
}

fn plain_row(id: &str, title: &str, subtitle: Option<&str>, actions: Vec<Action>) -> ListRow {
    ListRow {
        id: id.into(),
        section: None,
        title: title.into(),
        subtitle: subtitle.map(str::to_owned),
        icon: None,
        accessories: Vec::new(),
        detail_markdown: None,
        detail_fields: Vec::new(),
        aspect: None,
        actions,
        pinned: false,
        missing: false,
    }
}

/// Whether anything feeds the schedule: a link or the system's calendars.
fn has_source(state: &State) -> bool {
    !state.links.is_empty() || state.access == Access::Granted
}

/// My Schedule: the next seven days by section, or the one row that connects a calendar
/// (or, with calendar access denied, opens the setting that gives it back).
/// A row's id is `<day>/<occurrence id>`: a multi-day event is in each of its days.
pub fn schedule_view(state: &State) -> ListView {
    let env = &state.env;
    let now = (env.now)();
    let all = state.occurrences();
    let mut rows = Vec::new();
    for day in &schedule(&all, now, env.tz) {
        for o in &day.events {
            let mut accessories = vec![Accessory::Text(time_range(o, env.tz))];
            if !o.all_day && o.start <= now && now < o.end {
                accessories.push(Accessory::Tag("Now".into()));
            }
            let mut actions = event_actions(o);
            actions.push(refresh_action());
            rows.push(ListRow {
                id: format!("{}/{}", day.date, o.id),
                section: Some(day.title.clone()),
                title: o.title.clone(),
                subtitle: o
                    .location
                    .clone()
                    .filter(|l| !l.is_empty())
                    .or_else(|| Some(o.calendar.name.clone()).filter(|n| !n.is_empty())),
                icon: Some(calendar_icon(o)),
                accessories,
                detail_markdown: Some(detail_markdown(o)),
                detail_fields: detail_fields(o, env.tz),
                aspect: None,
                actions,
                pinned: false,
                missing: false,
            });
        }
    }
    if rows.is_empty() {
        rows.push(if has_source(state) {
            plain_row(
                "empty",
                "Nothing scheduled",
                Some("No events in the next 7 days"),
                vec![refresh_action()],
            )
        } else if state.access == Access::Denied {
            plain_row(
                ALLOW_ROW,
                "Allow Calendar Access",
                Some("Let tomakast read your calendars in System Settings"),
                vec![action("open", "Open System Settings")],
            )
        } else {
            plain_row(
                CONNECT_ROW,
                "Connect a Calendar",
                Some("Add a calendar link to see your events"),
                vec![action("open", "Open Calendars")],
            )
        });
    }
    list(SCHEDULE_VIEW, "My Schedule", "Filter events", rows, true)
}

/// The occurrence id of a [`schedule_view`] row id.
pub fn schedule_occurrence_id(row_id: &str) -> Option<&str> {
    row_id.split_once('/').map(|(_, id)| id)
}

/// "3 min ago" for a time `then` seen at `now`.
fn ago(now: DateTime<Utc>, then: DateTime<Utc>) -> String {
    let secs = (now - then).num_seconds().max(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86_400),
    }
}

/// Calendars: the row that adds a link, one row per link (by its `link_key`, never the link
/// itself), then the system's calendars by account (Hide/Show only).
pub fn calendars_view(state: &State) -> ListView {
    let now = (state.env.now)();
    let mut rows = vec![plain_row(
        ADD_ROW,
        "Add Calendar Link\u{2026}",
        None,
        vec![action("add", "Add Calendar Link\u{2026}")],
    )];
    for status in &state.links {
        let key = link_key(&status.link);
        let hidden = state.settings.hidden.contains(&key);
        let accessory = match (&status.error, status.updated) {
            (Some(error), _) => Accessory::Tag(error.clone()),
            (None, Some(updated)) => Accessory::Text(format!("Updated {}", ago(now, updated))),
            (None, None) => Accessory::Text("Not updated yet".into()),
        };
        let toggle = if hidden {
            action("show", "Show")
        } else {
            action("hide", "Hide")
        };
        rows.push(ListRow {
            id: key,
            section: None,
            title: status
                .name
                .clone()
                .unwrap_or_else(|| link_host(&status.link)),
            subtitle: hidden.then(|| "Hidden".to_owned()),
            icon: None,
            accessories: vec![accessory],
            detail_markdown: None,
            detail_fields: Vec::new(),
            aspect: None,
            actions: vec![toggle, action("remove", "Remove"), refresh_action()],
            pinned: false,
            missing: false,
        });
    }
    for calendar in &state.system_calendars {
        let hidden = state.settings.hidden.contains(&calendar.id);
        let toggle = if hidden {
            action("show", "Show")
        } else {
            action("hide", "Hide")
        };
        rows.push(ListRow {
            id: format!("{SYSTEM_ROW}{}", calendar.id),
            section: Some(calendar.account.clone()).filter(|a| !a.is_empty()),
            title: calendar.title.clone(),
            subtitle: hidden.then(|| "Hidden".to_owned()),
            icon: Some(color_icon(Some(calendar.color.clone()))),
            accessories: Vec::new(),
            detail_markdown: None,
            detail_fields: Vec::new(),
            aspect: None,
            actions: vec![toggle],
            pinned: false,
            missing: false,
        });
    }
    list(CALENDARS_VIEW, "Calendars", "Filter calendars", rows, false)
}

/// The add-link form, with `error` under the field.
pub fn add_link_view(error: Option<String>) -> FormView {
    FormView {
        id: ViewId(ADD_LINK_VIEW.into()),
        title: "Add Calendar Link".into(),
        fields: vec![FormField {
            id: LINK_FIELD.into(),
            label: "Calendar link".into(),
            kind: FieldKind::Text {
                value: String::new(),
                placeholder: "Google: calendar settings \u{2192} Integrate calendar \u{2192} \
                              Secret address in iCal format"
                    .into(),
            },
            error,
        }],
        submit_title: "Add Calendar".into(),
    }
}
