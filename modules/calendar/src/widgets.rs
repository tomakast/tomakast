//! The Home widgets `next` and `today`, their search tiles, and what a click on them does.
//!
//! Core has no frame builder, so [`Frame`]s are put together here with a few helpers. A tile
//! is clickable through a canvas laid over it (only canvases get pointer events); a button
//! sends an action. Both end in the same event action as the Suggestions items.

use chrono::{DateTime, Utc};
use tomakast_core::{
    Align, ButtonNode, CanvasNode, Color, ColorToken, Edges, Effect, Frame, IconNode, Justify,
    Layout, Node, NodeKind, PointerKind, QueryReading, TextAlign, TextNode, TextStyle,
    WidgetAnswer, WidgetContext, WidgetDecl, WidgetEvent, WidgetSize, params,
};

use crate::agenda::{relative, schedule, time_range, widget_next};
use crate::model::Occurrence;
use crate::next::{calendar_icon, run_event_action};
use crate::state::State;

/// Padding of a tile, in logical pixels.
pub const PADDING: f32 = 10.;
/// Height of one row of the `today` widget.
pub const ROW_HEIGHT: f32 = 24.;
/// What `next` says with no event ahead.
pub const NO_EVENTS: &str = "No more events today";
/// What `today` says with nothing left of the day.
pub const NOTHING_LEFT: &str = "Nothing else today";

/// The tile's whole-area click target.
const TILE: &str = "tile";
/// Prefix of a `today` row's click target; the occurrence id follows.
const ROW: &str = "row:";
/// The Join button of the `single` next tile, and its action.
const JOIN: &str = "join";

/// Words the search tiles answer to.
const TERMS: &[&str] = &[
    "calendar",
    "schedule",
    "agenda",
    "next meeting",
    "next event",
    "meeting",
    "events",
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

/// Whether `text` (three characters or more) starts a term or a word of one.
fn matches_text(text: &str) -> bool {
    let text = text.trim().to_lowercase();
    text.chars().count() >= 3
        && TERMS.iter().any(|term| {
            term.starts_with(&text) || term.split(' ').any(|word| word.starts_with(&text))
        })
}

/// Both tiles when the query, or a reading of it, starts one of the [`TERMS`].
pub fn answers(query: &str, readings: &[QueryReading]) -> Vec<WidgetAnswer> {
    let hit = std::iter::once(query)
        .chain(readings.iter().map(|r| r.text.as_str()))
        .any(matches_text);
    if !hit {
        return Vec::new();
    }
    decls()
        .into_iter()
        .map(|d| WidgetAnswer {
            widget: d.id,
            params: params([]),
            size: None,
            actions: vec![],
        })
        .collect()
}

/// Draws `widget`.
pub fn render(widget: &str, ctx: &WidgetContext, state: &State) -> anyhow::Result<Frame> {
    let now = (state.env.now)();
    let all = state.occurrences();
    match widget {
        "next" => Ok(next_frame(widget_next(&all, now), ctx, state, now)),
        "today" => Ok(today_frame(&all, ctx, state, now)),
        other => anyhow::bail!("no widget {other}"),
    }
}

/// What a click on a tile does: Join if the event has a meeting link, else Open Event.
pub fn on_event(widget: &str, event: &WidgetEvent, state: &State) -> anyhow::Result<Vec<Effect>> {
    let (node, action) = match event {
        WidgetEvent::Action { node, action } => (node.as_deref(), Some(action.as_str())),
        // The host lets the effect through only if this `up` completed a click.
        WidgetEvent::Pointer(p) if p.kind == PointerKind::Up => (Some(p.node.as_str()), None),
        _ => return Ok(Vec::new()),
    };
    let now = (state.env.now)();
    let all = state.occurrences();
    let found = match widget {
        "next" => widget_next(&all, now).cloned(),
        "today" => node
            .and_then(|n| n.strip_prefix(ROW))
            .and_then(|id| all.iter().find(|o| o.id == id).cloned()),
        _ => None,
    };
    let Some(occurrence) = found else {
        return Ok(Vec::new());
    };
    let action = match action {
        Some(action) => action,
        None if occurrence.meeting.is_some() => "join",
        None => "open",
    };
    run_event_action(&occurrence, action, &state.env)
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

    fn build(self) -> Frame {
        Frame {
            nodes: self.nodes,
            animate: false,
            actions: Vec::new(),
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
fn message(text: &str) -> Frame {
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
    b.build()
}

fn next_frame(
    next: Option<&Occurrence>,
    ctx: &WidgetContext,
    state: &State,
    now: DateTime<Utc>,
) -> Frame {
    let Some(o) = next else {
        return message(NO_EVENTS);
    };
    let single = ctx.width >= 2. * ctx.height;
    let mut b = Builder::default();
    let root = b.add(None, "", NodeKind::Overlay(layout(0., 0., Align::Stretch)));
    let column = b.add(
        Some(root),
        "",
        NodeKind::Column(layout(PADDING, 4., Align::Start)),
    );
    b.node(column).grow = 1.;
    b.text(column, &relative(o.start, now), TextStyle::Value, false, 1);
    b.text(column, &o.title, TextStyle::Title, false, 2);
    b.text(
        column,
        &time_range(o, state.env.tz),
        TextStyle::Caption,
        true,
        1,
    );
    if single {
        b.text(column, &o.calendar.name, TextStyle::Caption, true, 1);
        if o.meeting.is_some() {
            b.add(
                Some(column),
                JOIN,
                NodeKind::Button(ButtonNode {
                    label: Some("Join".into()),
                    icon: None,
                    action: JOIN.into(),
                }),
            );
        }
    }
    b.click_target(root, TILE);
    b.build()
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
    let events: Vec<&Occurrence> = days
        .iter()
        .find(|d| d.date == today)
        .map(|d| d.events.iter().copied().filter(|o| !o.all_day).collect())
        .unwrap_or_default();
    if events.is_empty() {
        return message(NOTHING_LEFT);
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
        let start = o.start.with_timezone(&tz).format("%H:%M").to_string();
        b.text(content, &start, TextStyle::Caption, true, 1);
        let title = b.text(content, &o.title, TextStyle::Body, false, 1);
        b.node(title).grow = 1.;
        b.click_target(row, &format!("{ROW}{}", o.id));
    }
    b.build()
}
