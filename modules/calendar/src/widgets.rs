//! The Home widgets `next` and `today`, their search tiles, and what a click on them does.
//!
//! Core has no frame builder, so [`Frame`]s are put together here with a few helpers.
//! `next` is clicked through the strip's first-action click (its [`Frame::actions`]); the rows
//! of `today` through a canvas laid over each (only canvases get pointer events). Both end in
//! the same event actions as the Suggestions items.

use chrono::{DateTime, Utc};
use tomakast_core::{
    Action, Align, ButtonNode, CanvasNode, Color, ColorToken, Edges, Effect, Frame, Icon, IconNode,
    Justify, Layout, Node, NodeKind, PointerKind, QueryReading, TextAlign, TextNode, TextStyle,
    WidgetAnswer, WidgetContext, WidgetDecl, WidgetEvent, WidgetSize, params,
};

use crate::agenda::{relative, schedule, time_range, widget_next};
use crate::model::Occurrence;
use crate::next::{calendar_icon, event_actions, run_event_action};
use crate::state::State;

/// Padding of a tile, in logical pixels.
pub const PADDING: f32 = 10.;
/// Height of one row of the `today` widget.
pub const ROW_HEIGHT: f32 = 24.;
/// Width of the time column of a `today` row.
pub const TIME_WIDTH: f32 = 48.;
/// Size of the small icons beside a caption: the caption's own size.
pub const CAPTION_ICON: f32 = 12.;
/// Gap between a caption's icon and its text.
const ICON_GAP: f32 = 4.;
/// What `next` says with no event ahead.
pub const NO_EVENTS: &str = "No more events today";
/// What `today` says with nothing left of the day.
pub const NOTHING_LEFT: &str = "Nothing else today";
/// The `today` tile's action: opens the My Schedule view.
pub const SCHEDULE_ACTION: &str = "schedule";

/// Prefix of a `today` row's click target; the occurrence id follows.
const ROW: &str = "row:";
/// The Join button of the `single` next tile, and its action.
const JOIN: &str = "join";

/// Phrases the search tiles answer to. A query answers when each of its words starts a word
/// of one phrase, in order, so a phrase covers its shorter forms ("next events" covers "next",
/// "next ev", "events"); a query with a word the phrase lacks does not answer, hence the
/// longer phrases ("upcoming events", "my schedule"). Apostrophes are dropped on both sides:
/// "todays" finds "today's".
const TERMS: &[&str] = &[
    "calendar",
    "my schedule",
    "agenda",
    "today's schedule",
    "today's events",
    "upcoming events",
    "next events",
    "next meetings",
    "meetings",
];

pub fn decls() -> Vec<WidgetDecl> {
    vec![
        WidgetDecl {
            id: "next".into(),
            title: "Next Event".into(),
            sizes: vec![WidgetSize::Quarter, WidgetSize::Single],
            params: vec![],
        },
        WidgetDecl {
            id: "today".into(),
            title: "Today".into(),
            sizes: vec![WidgetSize::Single, WidgetSize::Double],
            params: vec![],
        },
    ]
}

/// Lowercase, without apostrophes.
fn normalized(text: &str) -> String {
    text.to_lowercase().replace(['\'', '\u{2019}'], "")
}

/// Whether `text` (three characters or more) answers one of the [`TERMS`]: each of its words
/// starts a word of the term, in order.
fn matches_text(text: &str) -> bool {
    let text = normalized(text.trim());
    text.chars().count() >= 3
        && TERMS.iter().any(|term| {
            let term = normalized(term);
            let mut words = term.split_whitespace();
            text.split_whitespace()
                .all(|query| words.any(|word| word.starts_with(query)))
        })
}

/// What the module remembers between calls: the last pointer press, and the event a `next`
/// tile was drawn with.
#[derive(Default)]
pub struct Memo {
    /// Widget and node of the last `Down`.
    down: Option<(String, String)>,
    /// Occurrence id of the event the last `next` frame showed.
    drawn_next: Option<String>,
}

/// The strip runs the first action of a tile on click and Enter; the rest are its menu.
fn next_actions(o: Option<&Occurrence>) -> Vec<Action> {
    o.map(event_actions).unwrap_or_default()
}

fn schedule_actions() -> Vec<Action> {
    vec![Action {
        id: SCHEDULE_ACTION.into(),
        title: "Open My Schedule".into(),
        shortcut: None,
    }]
}

/// Both tiles when the query, or a reading of it, answers one of the [`TERMS`].
pub fn answers(query: &str, readings: &[QueryReading], state: &State) -> Vec<WidgetAnswer> {
    let hit = std::iter::once(query)
        .chain(readings.iter().map(|r| r.text.as_str()))
        .any(matches_text);
    if !hit {
        return Vec::new();
    }
    let all = state.occurrences();
    let next = next_actions(widget_next(&all, (state.env.now)()));
    decls()
        .into_iter()
        .map(|d| WidgetAnswer {
            actions: if d.id == "next" {
                next.clone()
            } else {
                schedule_actions()
            },
            widget: d.id,
            params: params([]),
            size: None,
        })
        .collect()
}

/// Draws `widget`.
pub fn render(
    widget: &str,
    ctx: &WidgetContext,
    state: &State,
    memo: &mut Memo,
) -> anyhow::Result<Frame> {
    let now = (state.env.now)();
    let all = state.occurrences();
    match widget {
        "next" => {
            let next = widget_next(&all, now);
            memo.drawn_next = next.map(|o| o.id.clone());
            Ok(next_frame(next, ctx, state, now))
        }
        "today" => Ok(today_frame(&all, ctx, state, now)),
        other => anyhow::bail!("no widget {other}"),
    }
}

/// What an event of a tile does. `next`: the strip's click and Enter, and the Join button,
/// send an action, run on the event that was drawn. `today`: a click on a row (a press and a
/// release on the same row) joins, else opens, that event; `schedule` is the module's.
pub fn on_event(
    widget: &str,
    event: &WidgetEvent,
    state: &State,
    memo: &mut Memo,
) -> anyhow::Result<Vec<Effect>> {
    let all = state.occurrences();
    let found = match (widget, event) {
        ("next", WidgetEvent::Action { action, .. }) => {
            let id = memo.drawn_next.as_deref();
            return match id.and_then(|id| all.iter().find(|o| o.id == id)) {
                Some(o) => run_event_action(o, action, &state.env),
                None => Ok(Vec::new()),
            };
        }
        ("today", WidgetEvent::Pointer(p)) => match p.kind {
            PointerKind::Down => {
                memo.down = Some((widget.to_owned(), p.node.clone()));
                return Ok(Vec::new());
            }
            PointerKind::Up => {
                // The canvas sends an up wherever the press was: only a press and a release
                // on the same row is a click.
                if memo.down.take() != Some((widget.to_owned(), p.node.clone())) {
                    return Ok(Vec::new());
                }
                p.node
                    .strip_prefix(ROW)
                    .and_then(|id| all.iter().find(|o| o.id == id))
            }
            _ => return Ok(Vec::new()),
        },
        _ => return Ok(Vec::new()),
    };
    let Some(o) = found else {
        return Ok(Vec::new());
    };
    let action = if o.meeting.is_some() { "join" } else { "open" };
    run_event_action(o, action, &state.env)
}

#[derive(Default)]
struct Builder {
    nodes: Vec<Node>,
}

impl Builder {
    /// Adds `kind` under `parent` (`None` for the root); returns its index.
    fn add(&mut self, parent: Option<u32>, id: &str, kind: NodeKind) -> u32 {
        self.nodes.push(Node {
            id: id.into(),
            parent,
            grow: 0.,
            width: None,
            height: None,
            kind,
        });
        (self.nodes.len() - 1) as u32
    }

    fn node(&mut self, at: u32) -> &mut Node {
        &mut self.nodes[at as usize]
    }

    fn text(&mut self, parent: u32, text: &str, style: TextStyle, muted: bool, lines: u8) -> u32 {
        let color = Color::Token(if muted {
            ColorToken::Muted
        } else {
            ColorToken::Text
        });
        self.add(
            Some(parent),
            "",
            NodeKind::Text(TextNode {
                text: text.into(),
                style,
                color,
                align: TextAlign::Start,
                max_lines: lines,
                mono: false,
            }),
        )
    }

    /// A bundled icon `name`, [`CAPTION_ICON`] square; it keeps its width in a row. The frame
    /// model has no colour for an icon: the strip draws it in the text colour.
    fn icon(&mut self, parent: u32, name: &str) -> u32 {
        let at = self.add(
            Some(parent),
            "",
            NodeKind::Icon(IconNode {
                icon: Icon::Named(name.into()),
                size: CAPTION_ICON,
            }),
        );
        self.node(at).width = Some(CAPTION_ICON);
        at
    }

    /// A muted caption with the icon `name` before it, in a row of its own.
    fn captioned(&mut self, parent: u32, name: &str, text: &str) -> u32 {
        let row = self.add(
            Some(parent),
            "",
            NodeKind::Row(layout(0., ICON_GAP, Align::Center)),
        );
        self.icon(row, name);
        self.text(row, text, TextStyle::Caption, true, 1);
        row
    }

    /// An invisible canvas filling the overlay `parent`: it takes the clicks.
    fn click_target(&mut self, parent: u32, id: &str) {
        let at = self.add(
            Some(parent),
            id,
            NodeKind::Canvas(CanvasNode {
                focusable: false,
                commands: Vec::new(),
            }),
        );
        self.node(at).grow = 1.;
    }

    fn build(self, actions: Vec<Action>) -> Frame {
        Frame {
            nodes: self.nodes,
            animate: false,
            actions,
            images: Vec::new(),
        }
    }
}

fn layout(padding: f32, gap: f32, align: Align) -> Layout {
    Layout {
        padding: Edges {
            top: padding,
            right: padding,
            bottom: padding,
            left: padding,
        },
        gap,
        align,
        justify: Justify::Start,
    }
}

/// A frame of one muted line: the tile has nothing to show.
fn message(text: &str, actions: Vec<Action>) -> Frame {
    let mut b = Builder::default();
    let root = b.add(
        None,
        "",
        NodeKind::Column(Layout {
            justify: Justify::Center,
            ..layout(PADDING, 0., Align::Start)
        }),
    );
    b.text(root, text, TextStyle::Body, true, 2);
    b.build(actions)
}

/// "in 12 min", "in 1 h": minutes only under an hour, so it fits a quarter tile.
fn short_relative(start: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let minutes = (start - now).num_minutes();
    if minutes >= 60 {
        format!("in {} h", minutes / 60)
    } else {
        relative(start, now)
    }
}

/// The text column of a `next` tile; the title takes `lines` lines.
fn next_texts(
    b: &mut Builder,
    column: u32,
    o: &Occurrence,
    now: DateTime<Utc>,
    state: &State,
    lines: u8,
) {
    b.text(
        column,
        &short_relative(o.start, now),
        TextStyle::Title,
        false,
        1,
    );
    b.text(column, &o.title, TextStyle::Body, false, lines);
    b.captioned(column, "clock", &time_range(o, state.env.tz));
}

fn next_frame(
    next: Option<&Occurrence>,
    ctx: &WidgetContext,
    state: &State,
    now: DateTime<Utc>,
) -> Frame {
    let Some(o) = next else {
        return message(NO_EVENTS, Vec::new());
    };
    let single = ctx.width >= 2. * ctx.height;
    let mut b = Builder::default();
    if !single {
        let root = b.add(
            None,
            "",
            NodeKind::Column(layout(PADDING, 2., Align::Start)),
        );
        next_texts(&mut b, root, o, now, state, 1);
        return b.build(next_actions(next));
    }
    // The text on the left, the calendar and Join on the right, as the weather tile does.
    let root = b.add(
        None,
        "",
        NodeKind::Row(layout(PADDING, 12., Align::Stretch)),
    );
    let left = b.add(
        Some(root),
        "",
        NodeKind::Column(layout(0., 2., Align::Start)),
    );
    b.node(left).grow = 1.;
    next_texts(&mut b, left, o, now, state, 2);
    let right = b.add(
        Some(root),
        "",
        NodeKind::Column(Layout {
            justify: Justify::SpaceBetween,
            ..layout(0., 0., Align::End)
        }),
    );
    b.captioned(right, "calendar", &o.calendar.name);
    if o.meeting.is_some() {
        b.add(
            Some(right),
            JOIN,
            NodeKind::Button(ButtonNode {
                label: Some("Join".into()),
                icon: Some(Icon::Named("link".into())),
                action: JOIN.into(),
            }),
        );
    }
    b.build(next_actions(next))
}

/// How many rows of [`ROW_HEIGHT`] fit a tile of `height`.
pub fn rows_that_fit(height: f32) -> usize {
    ((height - 2. * PADDING) / ROW_HEIGHT).floor().max(0.) as usize
}

fn today_frame(
    all: &[Occurrence],
    ctx: &WidgetContext,
    state: &State,
    now: DateTime<Utc>,
) -> Frame {
    let tz = state.env.tz;
    let today = now.with_timezone(&tz).date_naive();
    let days = schedule(all, now, tz);
    // All-day events first, then by start, as My Schedule has them.
    let events: Vec<&Occurrence> = days
        .iter()
        .find(|d| d.date == today)
        .map(|d| d.events.clone())
        .unwrap_or_default();
    if events.is_empty() {
        return message(NOTHING_LEFT, schedule_actions());
    }
    let mut b = Builder::default();
    let root = b.add(
        None,
        "",
        NodeKind::Column(layout(PADDING, 0., Align::Stretch)),
    );
    for o in events.into_iter().take(rows_that_fit(ctx.height)) {
        let row = b.add(
            Some(root),
            "",
            NodeKind::Overlay(layout(0., 0., Align::Stretch)),
        );
        b.node(row).height = Some(ROW_HEIGHT);
        let content = b.add(Some(row), "", NodeKind::Row(layout(0., 8., Align::Center)));
        b.node(content).grow = 1.;
        let bar = b.add(
            Some(content),
            "",
            NodeKind::Icon(IconNode {
                icon: calendar_icon(o),
                size: 10.,
            }),
        );
        b.node(bar).width = Some(10.);
        let time = if o.all_day {
            "All day".to_owned()
        } else {
            o.start.with_timezone(&tz).format("%H:%M").to_string()
        };
        let time = b.text(content, &time, TextStyle::Caption, true, 1);
        b.node(time).width = Some(TIME_WIDTH);
        let title = b.text(content, &o.title, TextStyle::Body, false, 1);
        b.node(title).grow = 1.;
        // Which events have a call, at the end so the time column stays put.
        if o.meeting.is_some() {
            b.icon(content, "link");
        }
        b.click_target(row, &format!("{ROW}{}", o.id));
    }
    b.build(schedule_actions())
}
