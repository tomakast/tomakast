//! What calc shows: the search answer and its tile, the scratchpad of a sheet and the
//! history list. Pure functions of their inputs, so they run in native tests, but for the
//! last search answer, which its tile's captions are drawn from, and the travel times
//! fetched so far ([`travel`]), which a route's tile shows. Every string the
//! host caps (ids, one-line titles and tile texts of at most 1 KiB, annotation lines below
//! 10 000) is made to fit here: the host rejects a whole effect that breaks a cap.

use std::cell::RefCell;

use tomakast_plugin::{
    Align, Color, ColorToken, Draw, InvalidId, Justify, Layout, LineAnnotation, ListRow, ListView,
    Node, Paint, ScratchpadView, SearchMode, TextAlign, TextStyle, View, WidgetAnswer,
    WidgetContext, WidgetFrame, WidgetParam, param,
};

use crate::engine::{
    self, Context, Dim, Form, LineResult, Route, Sheet, Value, color, places, zones,
};
use crate::{rates, travel};

/// The view id of the history list.
pub const HISTORY: &str = "history";
/// The view id of sheet `<id>` is this prefix and the id.
pub const SHEET_PREFIX: &str = "sheet:";

/// Titles, subtitles, tile texts and annotation texts are at most this many bytes.
const MAX_LABEL_BYTES: usize = 1024;
/// Annotations name lines below this.
const MAX_ANNOTATION_LINES: usize = 10_000;
/// The most text a pushed pad may hold.
const MAX_PAD_BYTES: usize = 256 * 1024;
/// The most of a sheet that is evaluated: what a pad the launcher accepts can hold.
const MAX_EVAL_BYTES: usize = MAX_PAD_BYTES;

/// Rates older than this (a day, in seconds) are said to be old in the answer.
pub const STALE_AFTER: i64 = 86_400;

/// The widget calc answers math with (`[[widgets]]` of `plugin.toml`).
pub const ANSWER: &str = "answer";
/// The tile's params: the result and the input, as search computed them.
pub const RESULT: &str = "result";
pub const INPUT: &str = "input";
/// The search tile's actions, by id and title; the first is Enter. They copy what search
/// computed.
const ACTIONS: [(&str, &str); 3] = [
    ("copy", "Copy Result"),
    ("copy-both", "Copy Input + Result"),
    ("copy-raw", "Copy Raw Result"),
];
/// A Home tile's actions (its frame's): the same, of what the tile shows now.
pub const HOME_ACTIONS: [(&str, &str); 3] = [
    ("copy-live", "Copy Result"),
    ("copy-both-live", "Copy Input + Result"),
    ("copy-raw-live", "Copy Raw Result"),
];
/// The last action of a tile whose answer used exchange rates, on the search tile and on
/// Home: fetches both feeds now.
pub const REFRESH_ACTION: (&str, &str) = ("refresh-rates", "Refresh Currencies");
/// A colour answer's further actions, on the search tile and on Home: the colour copied in
/// each form, evaluated afresh from the input.
pub const COLOR_ACTIONS: [(&str, &str, Form); 4] = [
    ("copy-hex", "Copy as HEX", Form::Hex),
    ("copy-rgb", "Copy as RGB", Form::Rgb),
    ("copy-hsl", "Copy as HSL", Form::Hsl),
    ("copy-oklch", "Copy as OKLCH", Form::Oklch),
];

/// The swatch of a colour answer: its side and corner radius, and the cell of the
/// checkerboard under a translucent colour, in logical pixels.
const SWATCH: f32 = 72.;
const SWATCH_RADIUS: f32 = 10.;
const CHECKER: f32 = 8.;

thread_local! {
    /// The parts of the last search answer, by its result and input: the tile's captions say
    /// what that search read (old rates, the zone), even when it is drawn again later.
    static LAST: RefCell<Option<((String, String), Answer)>> = const { RefCell::new(None) };
}

/// What the answer tile shows: the input as calc read it and the result, each with a
/// caption, as Raycast's answer card does.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The query as one line.
    pub input: String,
    pub result: String,
    /// The note of what the answer read that does not show (its zone, old rates), or what
    /// was computed: "Conversion" or "Expression".
    pub input_caption: String,
    /// The kind of the result in words: its unit's dimension, "Date and time", "Number",
    /// "Percentage", "Fraction" or "Color" (with the CSS name of a named colour:
    /// "Color · orange").
    pub result_caption: String,
    /// A colour result's channels and alpha, drawn as a swatch.
    pub swatch: Option<[u8; 4]>,
    /// The answer used exchange rates (or needed them): it gets the Refresh Currencies action.
    pub rates: bool,
    /// A travel time's route: its result is what [`travel`] holds for it now, not what the
    /// search put in the tile's params.
    pub route: Option<Route>,
    /// The answer is a distance from or to the user's location: read again on every draw,
    /// since the location may come after the search.
    pub here: bool,
}

/// Whether what `ctx` has evaluated so far needed exchange rates.
fn used_rates(ctx: &Context) -> bool {
    let used = ctx.used();
    used.fiat || used.crypto
}

/// The parts of the search answer for `query`, if it is math.
pub fn answer_parts(query: &str, ctx: &Context) -> Option<Answer> {
    parts(query, ctx, true)
}

/// The parts of the answer for `query`, if it is math. A route shows its travel time in
/// search (`search`); elsewhere (Home) only its straight-line distance, since only search
/// fetches.
fn parts(query: &str, ctx: &Context, search: bool) -> Option<Answer> {
    let Some(value) = engine::eval_query(query, ctx) else {
        return awaiting_here(query, ctx, search);
    };
    let input = one_line(query.trim());
    if let Value::Route(route) = value {
        return Some(route_parts(route, input, search));
    }
    let input_caption = note(&value, ctx).unwrap_or_else(|| computed(&input, &value).into());
    let (result_caption, swatch) = match &value {
        Value::Color(c) => {
            let caption = match color::name_of(c) {
                Some(name) => format!("Color · {name}"),
                None => "Color".into(),
            };
            (caption, Some(color::rgba8(c)))
        }
        _ => (result_caption(&value).into(), None),
    };
    Some(Answer {
        input,
        result: engine::format(&value),
        input_caption,
        result_caption,
        swatch,
        rates: used_rates(ctx),
        route: None,
        here: ctx.used().here,
    })
}

/// The tile of `query` when it is a distance from or to the user's location, which `ctx`
/// does not know: what it would be with a location (else `None`, it is no math), its result
/// what [`travel`] says while it waits in search ([`WAITING`](travel::WAITING), or
/// `Location unknown` once the launcher said it cannot tell) and `Location unknown` on Home,
/// which never asks.
fn awaiting_here(query: &str, ctx: &Context, search: bool) -> Option<Answer> {
    if ctx.here.is_some() || !ctx.used().here {
        return None;
    }
    // Anywhere does: only whether the line works with a location matters.
    let somewhere = Context::new(ctx.now, ctx.zone, ctx.rates)
        .with_rem(ctx.rem)
        .with_here(Some((0., 0.)));
    let value = engine::eval_query(query, &somewhere)?;
    let input = one_line(query.trim());
    let result = if search {
        travel::with(|t| t.awaited())
    } else {
        "Location unknown"
    };
    Some(Answer {
        input_caption: computed(&input, &value).into(),
        input,
        result: result.into(),
        result_caption: result_caption(&value).into(),
        swatch: None,
        rates: used_rates(&somewhere),
        route: None,
        here: true,
    })
}

/// A route's tile. In search: the travel time once fetched (`…` until then, or why there
/// is none) under the mode, and the straight-line distance under the input. On Home: the
/// straight-line distance, and that travel time works in search.
fn route_parts(route: Route, input: String, search: bool) -> Answer {
    let (origin, shown) = travel::with(|t| (t.origin(&route), t.shown(&route)));
    let straight = origin.map(|from| travel::km_text(places::km(from, route.to)));
    let (result, input_caption, result_caption) = if search {
        let caption = match straight {
            Some(km) => format!("{km} in a straight line"),
            None => "From your location".into(),
        };
        (shown, caption, travel::mode_words(route.mode).into())
    } else {
        (
            straight.unwrap_or_else(|| "Location unknown".into()),
            "Travel time works in search".into(),
            "Straight line".into(),
        )
    };
    Answer {
        input,
        result,
        input_caption,
        result_caption,
        swatch: None,
        rates: false,
        route: Some(route),
        here: false,
    }
}

/// The route of the last search answer, if it was one.
pub fn last_route() -> Option<Route> {
    LAST.with_borrow(|last| last.as_ref().and_then(|(_, parts)| parts.route))
}

/// Whether the last search answer was a distance from or to the user's location.
pub fn last_needs_here() -> bool {
    LAST.with_borrow(|last| last.as_ref().is_some_and(|(_, parts)| parts.here))
}

/// What the search tile's Copy Result copies when its params may be stale: a route's travel
/// time once fetched (else the straight-line distance), a currency answer at the rates held
/// now, a distance from or to the user's location once it is known (else what the tile
/// shows while it waits); `None` for any other input.
pub fn live_copy(input: &str, ctx: &Context) -> Option<String> {
    let Some(value) = engine::eval_query(input, ctx) else {
        return awaiting_here(input, ctx, true).map(|parts| parts.result);
    };
    match value {
        Value::Route(route) => Some(travel::with(|t| t.copied(&route))),
        value if used_rates(ctx) || ctx.used().here => Some(engine::format(&value)),
        _ => None,
    }
}

/// `input` as `Copy Raw Result` copies it ([`engine::raw`]); `None` when it is not
/// math, or a route (its text is not the engine's).
pub fn raw_for(input: &str, ctx: &Context) -> Option<String> {
    engine::eval_query(input, ctx)
        .filter(|value| !matches!(value, Value::Route(_)))
        .map(|value| engine::raw(&value))
}

/// The colour `input` evaluates to, written in `form`; `None` when it is no colour.
pub fn color_copy(input: &str, form: Form, ctx: &Context) -> Option<String> {
    match engine::eval_query(input, ctx)? {
        Value::Color(c) => Some(color::format(&c, form)),
        _ => None,
    }
}

/// What `input`, which gave `value`, computes: "Distance" for a city distance, "Conversion"
/// when it holds ` to `, ` in ` or ` as ` (in any case), else "Expression".
fn computed(input: &str, value: &Value) -> &'static str {
    if let Value::Distance { .. } = value {
        return "Distance";
    }
    let lower = input.to_ascii_lowercase();
    if [" to ", " in ", " as "]
        .iter()
        .any(|word| lower.contains(word))
    {
        "Conversion"
    } else {
        "Expression"
    }
}

/// The zone and the rates' age an answer should name, joined with " · ": a date names its
/// own zone (`today in Tokyo`: Asia/Tokyo), a time shown in another zone than the user's
/// names the user's when it read it (`5pm in Tokyo`: UTC, as 5pm there), and any other
/// value that used the user's zone (a duration counted from today) names that one. A week
/// is dates, and names their zone.
fn note(value: &Value, ctx: &Context) -> Option<String> {
    let home = ctx.used().zone.then_some(ctx.zone);
    let zone = match value {
        Value::Moment(m) if m.date_only => Some(m.zone),
        Value::Span(m, _) => Some(m.zone),
        Value::Moment(m) if m.zone != ctx.zone => home,
        Value::Moment(_) => None,
        _ => home,
    };
    joined([
        zone.map(|zone| zones::name(zone).to_owned()),
        stale_rates(ctx),
    ])
}

/// The notes there are, joined with " · ", or `None` when there is none.
fn joined(notes: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    let notes: Vec<String> = notes.into_iter().flatten().collect();
    (!notes.is_empty()).then(|| notes.join(" · "))
}

fn result_caption(value: &Value) -> &'static str {
    match value {
        Value::Num {
            unit: Some(unit), ..
        }
        | Value::Mixed { unit, .. }
        | Value::Distance { unit, .. } => dim_words(unit.dim),
        Value::Moment(_) => "Date and time",
        Value::Span(..) => "Week",
        Value::Color(_) => "Color",
        Value::Percent(_) => "Percentage",
        Value::Fraction { .. } => "Fraction",
        Value::Contrast(_) => "Contrast",
        Value::Route(route) => travel::mode_words(route.mode),
        Value::Num { unit: None, .. } | Value::Based { .. } | Value::Sci(_) => "Number",
    }
}

/// A dimension in words, as the result's caption.
pub fn dim_words(dim: Dim) -> &'static str {
    match dim {
        Dim::Length => "Length",
        Dim::Mass => "Mass",
        Dim::Time => "Duration",
        Dim::Temperature => "Temperature",
        Dim::Area => "Area",
        Dim::Volume => "Volume",
        Dim::Speed => "Speed",
        Dim::Data => "Data",
        Dim::Energy => "Energy",
        Dim::Power => "Power",
        Dim::Pressure => "Pressure",
        Dim::Frequency => "Frequency",
        Dim::DataRate => "Data rate",
        Dim::Fuel => "Fuel economy",
        Dim::Pace => "Pace",
        Dim::Screen => "Screen size",
        Dim::Angle => "Angle",
        Dim::Currency => "Currency",
    }
}

/// The search answer for `query`, if it is math: the `answer` tile, whose params `result`
/// and `input` are what the tile shows and what its actions copy.
pub fn answer(query: &str, ctx: &Context) -> Result<Option<WidgetAnswer>, InvalidId> {
    let Some(parts) = answer_parts(query, ctx) else {
        return Ok(None);
    };
    let mut answer = WidgetAnswer::new(ANSWER)?
        .param(RESULT, parts.result.clone())
        .param(INPUT, parts.input.clone());
    for (id, title) in ACTIONS {
        answer = answer.action(id, title)?;
    }
    if parts.swatch.is_some() {
        for (id, title, _) in COLOR_ACTIONS {
            answer = answer.action(id, title)?;
        }
    }
    if parts.rates {
        answer = answer.action(REFRESH_ACTION.0, REFRESH_ACTION.1)?;
    }
    let key = (parts.result.clone(), parts.input.clone());
    LAST.with(|last| *last.borrow_mut() = Some((key, parts)));
    Ok(Some(answer))
}

/// The result and the input of a tile's params.
pub fn tile_params(params: &[WidgetParam]) -> Option<(&str, &str)> {
    Some((param(params, RESULT)?, param(params, INPUT)?))
}

/// What a Home tile with these params shows now: its input evaluated afresh (currencies and
/// times move on), or, when that fails (no rates yet), the stored result with no captions.
pub fn home_parts(result: &str, input: &str, ctx: &Context) -> Answer {
    parts(input, ctx, false).unwrap_or_else(|| Answer {
        input: input.to_owned(),
        result: result.to_owned(),
        input_caption: String::new(),
        result_caption: String::new(),
        swatch: None,
        // No rates yet is when refreshing helps most.
        rates: used_rates(ctx),
        route: None,
        here: false,
    })
}

/// The answer tile: the input and its caption on the left, the result and its caption on
/// the right.
///
/// A search tile (with a query) shows the params, what search computed and Enter copies
/// (`now` moves on); its captions are those of the last search answer when the params are
/// its, else the query is read again. A route's tile, one that used exchange rates and one
/// whose distance starts or ends at the user's location are read again on every draw: they
/// show the travel time as fetched by now, the answer at the rates held now (Refresh
/// Currencies redraws it), or the distance once the location came. A Home tile (no query) shows
/// [`home_parts`], and its frame's actions ([`HOME_ACTIONS`]) copy that.
pub fn answer_tile(wctx: &WidgetContext, ctx: &Context) -> Result<WidgetFrame, String> {
    let no_answer = || "no answer".to_owned();
    let (result, input) = tile_params(&wctx.params).ok_or_else(no_answer)?;
    let Some(query) = wctx.query.as_deref() else {
        let parts = home_parts(result, input, ctx);
        let (result, input) = (parts.result.clone(), parts.input.clone());
        return draw_answer(&result, &input, parts);
    };
    let searched = LAST.with(|last| {
        last.borrow()
            .as_ref()
            .filter(|((r, i), _)| (r.as_str(), i.as_str()) == (result, input))
            .map(|(_, parts)| parts.clone())
    });
    let live = |parts: &Answer| parts.route.is_some() || parts.rates || parts.here;
    let parts = match searched {
        Some(parts) if !live(&parts) => parts,
        // Its travel time may have come since, new rates, or the location.
        Some(parts) => answer_parts(input, ctx).unwrap_or(parts),
        None => answer_parts(query, ctx).ok_or_else(no_answer)?,
    };
    if live(&parts) {
        let result = parts.result.clone();
        return draw_answer(&result, input, parts);
    }
    draw_answer(result, input, parts)
}

/// The frame of the answer tile showing `result` and `input`, with the captions of `parts`.
/// The input gives way to the result: its half has no width of its own and takes the room
/// the result's half leaves, which is as wide as its texts (and the swatch). So a long input
/// is cut before the result, and only a result wider than the whole tile is cut.
fn draw_answer(result: &str, input: &str, parts: Answer) -> Result<WidgetFrame, String> {
    let half = |align| {
        Node::column(
            Layout::default()
                .justify(Justify::SpaceBetween)
                .align(align),
        )
    };
    let caption =
        |text: String| Node::text(text, TextStyle::Caption).color(Color::token(ColorToken::Muted));
    let frame = WidgetFrame::new(Node::row(Layout::default().padding(16.).gap(16.)));
    let root = frame.root();
    let (frame, left) = frame.child(root, half(Align::Start).grow(1.).width(0.));
    // A colour: the result half is the texts and, at its right edge, the swatch.
    let (frame, right) = match parts.swatch {
        None => frame.child(root, half(Align::End)),
        Some(rgba) => {
            let (frame, side) = frame.child(
                root,
                Node::row(Layout::default().gap(14.).align(Align::Center)),
            );
            let (frame, texts) = frame.child(side, half(Align::End));
            let (frame, _) = frame.child(
                side,
                Node::canvas("swatch", swatch(rgba)).size(SWATCH, SWATCH),
            );
            (frame, texts)
        }
    };
    let (frame, _) = frame.child(
        left,
        Node::text(one_line(input), TextStyle::Value)
            .mono()
            .max_lines(1)
            .color(Color::token(ColorToken::Text)),
    );
    let (frame, _) = frame.child(left, caption(parts.input_caption));
    let (frame, _) = frame.child(
        right,
        Node::text(one_line(result), TextStyle::Value)
            .max_lines(1)
            .align(TextAlign::End),
    );
    let (frame, _) = frame.child(right, caption(parts.result_caption).align(TextAlign::End));
    let mut frame = frame;
    for (id, title) in HOME_ACTIONS {
        frame = frame.action(id, title)?;
    }
    if parts.swatch.is_some() {
        for (id, title, _) in COLOR_ACTIONS {
            frame = frame.action(id, title)?;
        }
    }
    if parts.rates {
        frame = frame.action(REFRESH_ACTION.0, REFRESH_ACTION.1)?;
    }
    Ok(frame.build())
}

/// The swatch of a colour: a rounded square of the colour with a hairline border in the
/// theme's border colour, so a colour close to the tile's own stays visible. A translucent
/// colour lies over a light and grey checkerboard, every square of it inside the rounded
/// corners (the canvas clips only to its rectangle).
fn swatch([r, g, b, a]: [u8; 4]) -> Vec<Draw> {
    let rgba = u32::from_be_bytes([r, g, b, a]);
    let rounded = |x: f32, y: f32, side: f32| Draw::rect(x, y, side, side).radius(SWATCH_RADIUS);
    let mut commands = Vec::new();
    if a < 255 {
        commands.push(rounded(0., 0., SWATCH).fill(Paint::solid(Color::rgba(0xffff_ffff))));
        let inside = |x: f32, y: f32| {
            let (cx, cy) = (
                x.clamp(SWATCH_RADIUS, SWATCH - SWATCH_RADIUS),
                y.clamp(SWATCH_RADIUS, SWATCH - SWATCH_RADIUS),
            );
            (x - cx).hypot(y - cy) <= SWATCH_RADIUS
        };
        let cells = (SWATCH / CHECKER) as u8;
        for row in 0..cells {
            for col in (row % 2..cells).step_by(2) {
                let (x, y) = (f32::from(col) * CHECKER, f32::from(row) * CHECKER);
                let corners = [(x, y), (x + CHECKER, y), (x, y + CHECKER)];
                if corners
                    .iter()
                    .chain([&(x + CHECKER, y + CHECKER)])
                    .all(|&(x, y)| inside(x, y))
                {
                    commands.push(
                        Draw::rect(x, y, CHECKER, CHECKER)
                            .fill(Paint::solid(Color::rgba(0xcccc_ccff))),
                    );
                }
            }
        }
    }
    commands.push(rounded(0., 0., SWATCH).fill(Paint::solid(Color::rgba(rgba))));
    commands.push(
        rounded(0.5, 0.5, SWATCH - 1.).stroke(1., Paint::solid(Color::token(ColorToken::Border))),
    );
    commands
}

/// The age of the rates the evaluation used, when it is worth saying: the oldest feed's, if
/// it is older than [`STALE_AFTER`], or unknown when a feed is dated after now.
fn stale_rates(ctx: &Context) -> Option<String> {
    let used = ctx.used();
    let tables: Vec<_> = [
        (used.fiat, &ctx.rates.fiat),
        (used.crypto, &ctx.rates.crypto),
    ]
    .into_iter()
    .filter_map(|(used, table)| table.as_ref().filter(|_| used))
    .collect();
    if tables.iter().any(|t| rates::from_the_future(t, ctx.now)) {
        return Some("rates of unknown age".into());
    }
    tables
        .iter()
        .map(|table| table.fetched)
        .min()
        .filter(|fetched| ctx.now - fetched > STALE_AFTER)
        .map(|fetched| format!("rates from {}", relative(ctx.now - fetched)))
}

/// The scratchpad of sheet `id` showing `text`, evaluated: the view to push. It shows at
/// most the first 256 KiB of `text` (the host rejects a longer pad), which is also as far
/// as `text` is evaluated.
pub fn pad(id: &str, text: &str, ctx: &Context) -> Result<ScratchpadView, InvalidId> {
    pad_view(id, truncate(text, MAX_PAD_BYTES), text, 0, ctx)
}

/// The update of sheet `id`'s scratchpad for `text`, the edit of `revision`. The launcher
/// ignores an update's text (which could also be over its cap), so it carries none: only the
/// annotations, the title and the actions change, and the actions are sent again because an
/// update replaces them.
pub fn pad_update(
    id: &str,
    text: &str,
    revision: u64,
    ctx: &Context,
) -> Result<ScratchpadView, InvalidId> {
    pad_view(id, "", text, revision, ctx)
}

fn pad_view(
    id: &str,
    shown: &str,
    text: &str,
    revision: u64,
    ctx: &Context,
) -> Result<ScratchpadView, InvalidId> {
    let pad = View::scratchpad(format!("{SHEET_PREFIX}{id}"), "Sheet", shown)?
        .revision(revision)
        .annotations(annotations(text, ctx))
        .action("copy-last", "Copy Last Result")?
        .action("copy-last-raw", "Copy Last Raw Result")?
        .action("new", "New Sheet")?
        .action("history", "History")?;
    Ok(pad)
}

/// The part of `text` that is evaluated: its first 10 000 lines (the lines an annotation
/// can name), and at most 256 KiB of whole lines. Later lines cannot change an earlier
/// line's value, and evaluating them would only spend the call's deadline (a pasted file).
fn evaluated(text: &str) -> &str {
    let mut text = text;
    if text.len() > MAX_EVAL_BYTES {
        let cut = truncate(text, MAX_EVAL_BYTES);
        // Whole lines only (the cut may fall right before a newline: then its last line is
        // whole); a single line this long is an error anyway.
        text = if text.as_bytes()[cut.len()] == b'\n' {
            cut
        } else {
            cut.rfind('\n').map_or(cut, |end| &cut[..end])
        };
    }
    match text.match_indices('\n').nth(MAX_ANNOTATION_LINES - 1) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// One annotation per non-empty line: its value, or its error marked as one. Lines from
/// 10 000 on get none (the contract's limit), and are not evaluated.
pub fn annotations(text: &str, ctx: &Context) -> Vec<LineAnnotation> {
    Sheet::eval(evaluated(text), ctx)
        .into_iter()
        .take(MAX_ANNOTATION_LINES)
        .enumerate()
        .filter_map(|(line, result)| {
            let line = line as u32;
            match result {
                LineResult::Empty => None,
                LineResult::Value(v) | LineResult::Assign(_, v) => {
                    let note = LineAnnotation::note(line, one_line(&engine::format(&v)));
                    Some(match v {
                        Value::Color(c) => note.swatch(color::swatch_hex(&c)),
                        _ => note,
                    })
                }
                LineResult::Error(e) => Some(LineAnnotation::error(line, one_line(&e))),
            }
        })
        .collect()
}

/// The value of the last line of `text` that has one, formatted; only the lines that get
/// annotations count.
pub fn last_result(text: &str, ctx: &Context) -> Option<String> {
    last_value(text, ctx).map(|v| engine::format(&v))
}

/// [`last_result`] as `Copy Last Raw Result` copies it ([`engine::raw`]).
pub fn last_raw_result(text: &str, ctx: &Context) -> Option<String> {
    last_value(text, ctx).map(|v| engine::raw(&v))
}

fn last_value(text: &str, ctx: &Context) -> Option<Value> {
    Sheet::eval(evaluated(text), ctx)
        .into_iter()
        .rev()
        .find_map(|r| match r {
            LineResult::Value(v) | LineResult::Assign(_, v) => Some(v),
            LineResult::Empty | LineResult::Error(_) => None,
        })
}

/// A sheet as the history lists it.
pub struct Entry {
    pub id: String,
    pub text: String,
    /// When it was last edited, in unix seconds.
    pub edited: Option<i64>,
}

/// The history list: one row per sheet, in the order given (newest first).
pub fn history(entries: &[Entry], now: i64) -> Result<ListView, InvalidId> {
    let rows = entries
        .iter()
        .map(|entry| {
            let mut row = ListRow::new(&entry.id, title(&entry.text))?
                .action("open", "Open Sheet")?
                .action("delete", "Delete Sheet")?;
            if let Some(edited) = entry.edited {
                row = row.subtitle(format!("Edited {}", relative(now - edited)));
            }
            Ok(row)
        })
        .collect::<Result<Vec<_>, InvalidId>>()?;
    Ok(View::list(HISTORY, "History")?
        .placeholder("Filter sheets")
        .search(SearchMode::CoreFilter)
        .rows(rows))
}

/// The first non-empty line of `text`, or "Empty sheet".
fn title(text: &str) -> String {
    match text.lines().map(str::trim).find(|line| !line.is_empty()) {
        Some(line) => one_line(line),
        None => "Empty sheet".into(),
    }
}

/// Sheet `text` as a toast names it: its first non-empty line in quotes, cut to `max`
/// characters, or "an empty sheet".
pub fn sheet_name(text: &str, max: usize) -> String {
    if text.trim().is_empty() {
        return "an empty sheet".into();
    }
    let line = title(text);
    match line.char_indices().nth(max) {
        Some((end, _)) => format!("“{}…”", line[..end].trim_end()),
        None => format!("“{line}”"),
    }
}

/// `seconds` ago, in words.
fn relative(seconds: i64) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    if seconds < MINUTE {
        "just now".into()
    } else if seconds < HOUR {
        format!("{} min ago", seconds / MINUTE)
    } else if seconds < DAY {
        format!("{} h ago", seconds / HOUR)
    } else if seconds < 2 * DAY {
        "yesterday".into()
    } else {
        format!("{} days ago", seconds / DAY)
    }
}

/// `text` as one display line: control characters become spaces, and it is cut to 1 KiB on
/// a character boundary.
pub fn one_line(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    truncate(&line, MAX_LABEL_BYTES).to_owned()
}

/// The longest prefix of `text` of at most `max` bytes that ends on a character boundary.
pub fn truncate(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Whether `id` is one calc made: a base-36 counter.
pub fn is_sheet_id(id: &str) -> bool {
    (1..=13).contains(&id.len()) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'z'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Rates, Table, ZoneId};
    use tomakast_plugin::{NodeKind, TextNode, TextSizes, ThemeColors, WidgetTheme};

    /// 2026-11-19T14:42:00Z, in Moscow, with no rates.
    fn ctx() -> Context<'static> {
        static NONE: std::sync::OnceLock<Rates> = std::sync::OnceLock::new();
        Context::new(
            1_795_099_320,
            zones::find("Europe/Moscow").unwrap(),
            NONE.get_or_init(Rates::default),
        )
    }

    /// The context of the `answer` tile for `query`, with the result and the input search
    /// gave it.
    fn tile_ctx(query: Option<&str>, shown: Option<(&str, &str)>) -> WidgetContext {
        WidgetContext {
            width: 718.,
            height: 120.,
            scale: 2.,
            theme: WidgetTheme {
                dark: true,
                colors: ThemeColors {
                    text: 0xffffffff,
                    muted: 0x999999ff,
                    panel: 0x202020ff,
                    border: 0x404040ff,
                    selected: 0x303060ff,
                    error: 0xff4040ff,
                    success: 0x40ff40ff,
                },
                ui_font: "Inter".into(),
                mono_font: "Mono".into(),
                sizes: TextSizes {
                    title: 16.,
                    value: 28.,
                    body: 14.,
                    caption: 12.,
                },
            },
            millis_shown: 0,
            focused: None,
            pointer: None,
            query: query.map(Into::into),
            params: shown
                .map(|(result, input)| {
                    vec![
                        WidgetParam {
                            key: RESULT.into(),
                            value: result.into(),
                        },
                        WidgetParam {
                            key: INPUT.into(),
                            value: input.into(),
                        },
                    ]
                })
                .unwrap_or_default(),
        }
    }

    /// The tile `answer` gives for `query`, rendered with that answer's params.
    fn tile(query: &str, ctx: &Context) -> WidgetFrame {
        let answer = answer(query, ctx).unwrap().expect("an answer");
        let ctx_of = WidgetContext {
            params: answer.params.clone(),
            ..tile_ctx(Some(query), None)
        };
        answer_tile(&ctx_of, ctx).unwrap()
    }

    fn texts(frame: &WidgetFrame) -> Vec<&TextNode> {
        frame
            .nodes
            .iter()
            .filter_map(|node| match &node.kind {
                NodeKind::Text(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    fn parts(query: &str, ctx: &Context) -> (String, String, String, String) {
        let a = answer_parts(query, ctx).expect("an answer");
        (a.input, a.result, a.input_caption, a.result_caption)
    }

    #[test]
    fn answer_parts_names_what_was_computed() {
        assert_eq!(
            parts("2+2", &ctx()),
            (
                "2+2".into(),
                "4".into(),
                "Expression".into(),
                "Number".into()
            )
        );
        let km = answer_parts("5 km to m", &ctx()).unwrap();
        assert_eq!(
            (km.result.as_str(), km.result_caption.as_str()),
            ("5000 m", "Length")
        );
        assert_eq!(km.input_caption, "Conversion");
        // Either word, in any case, makes a conversion; a date or time has its own caption.
        assert_eq!(parts("255 in hex", &ctx()).2, "Conversion");
        assert_eq!(parts("255 in hex", &ctx()).3, "Number");
        let any = Value::plain(1.0);
        assert_eq!(computed("5 km TO m", &any), "Conversion");
        assert_eq!(computed("now In Tokyo", &any), "Conversion");
        assert_eq!(computed("tokyo", &any), "Expression");
        assert_eq!(parts("0.35 as %", &ctx()).2, "Conversion");
        assert_eq!(parts("0.35 as %", &ctx()).3, "Percentage");
        assert_eq!(parts("50 is what % of 200", &ctx()).3, "Percentage");
        assert_eq!(parts("1.75 as fraction", &ctx()).3, "Fraction");
        assert_eq!(parts("1500000 as sci", &ctx()).3, "Number");
        assert_eq!(parts("contrast black on white", &ctx()).3, "Contrast");
        assert_eq!(parts("contrast black on white", &ctx()).1, "21:1 AAA");
        assert_eq!(parts("20% off 80", &ctx()).2, "Expression");
        assert_eq!(parts("now", &ctx()).3, "Date and time");
        assert_eq!(parts("1 h to min", &ctx()).3, "Duration");
        // A week names its dates' zone.
        let week = parts("week 47", &ctx());
        assert_eq!(
            (week.2.as_str(), week.3.as_str()),
            ("Europe/Moscow", "Week")
        );
        // The input is the query as one trimmed line.
        assert_eq!(parts("  2\t+ 2 ", &ctx()).0, "2 + 2");
    }

    #[test]
    fn every_dimension_has_words() {
        for (dim, words) in [
            (Dim::Length, "Length"),
            (Dim::Mass, "Mass"),
            (Dim::Time, "Duration"),
            (Dim::Temperature, "Temperature"),
            (Dim::Area, "Area"),
            (Dim::Volume, "Volume"),
            (Dim::Speed, "Speed"),
            (Dim::Data, "Data"),
            (Dim::Angle, "Angle"),
            (Dim::Currency, "Currency"),
            (Dim::Energy, "Energy"),
            (Dim::Power, "Power"),
            (Dim::Pressure, "Pressure"),
            (Dim::Frequency, "Frequency"),
            (Dim::DataRate, "Data rate"),
            (Dim::Fuel, "Fuel economy"),
            (Dim::Pace, "Pace"),
            (Dim::Screen, "Screen size"),
        ] {
            assert_eq!(dim_words(dim), words);
        }
    }

    #[test]
    fn the_answer_carries_result_and_input_in_its_params() {
        let answer = answer("2+2", &ctx()).unwrap().expect("math");
        assert_eq!(answer.id, "answer");
        assert_eq!(tile_params(&answer.params), Some(("4", "2+2")));
        assert_eq!(answer.params.len(), 2);
        let actions: Vec<_> = answer
            .actions
            .iter()
            .map(|a| (a.id.as_str(), a.title.as_str()))
            .collect();
        assert_eq!(
            actions,
            [
                ("copy", "Copy Result"),
                ("copy-both", "Copy Input + Result"),
                ("copy-raw", "Copy Raw Result")
            ]
        );
    }

    #[test]
    fn no_math_no_answer() {
        assert!(answer("firefox", &ctx()).unwrap().is_none());
        assert!(answer_parts("firefox", &ctx()).is_none());
        // A tile with no params, or a search tile whose query is no math, draws nothing.
        for (query, shown) in [
            (Some("2+2"), None),
            (None, None),
            (Some("firefox"), Some(("4", "2+2"))),
        ] {
            assert_eq!(
                answer_tile(&tile_ctx(query, shown), &ctx()).unwrap_err(),
                "no answer"
            );
        }
    }

    /// On Home a tile has no query: its input is evaluated afresh on each render, and its
    /// frame's actions copy what it shows.
    #[test]
    fn a_home_tile_evaluates_its_input_afresh() {
        // The stored result is old: the tile shows what the input gives now.
        let frame = answer_tile(&tile_ctx(None, Some(("5", "2+2"))), &ctx()).unwrap();
        let shown: Vec<_> = texts(&frame).iter().map(|t| t.text.clone()).collect();
        assert_eq!(shown, ["2+2", "Expression", "4", "Number"]);
        let actions: Vec<_> = frame.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(actions, ["copy-live", "copy-both-live", "copy-raw-live"]);
    }

    /// A Home tile whose input does not evaluate now (no rates yet) shows the stored result,
    /// with no captions.
    #[test]
    fn a_home_tile_falls_back_to_its_stored_result() {
        let frame =
            answer_tile(&tile_ctx(None, Some(("1.08 USD", "1 eur in usd"))), &ctx()).unwrap();
        let shown: Vec<_> = texts(&frame).iter().map(|t| t.text.clone()).collect();
        assert_eq!(shown, ["1 eur in usd", "", "1.08 USD", ""]);
    }

    #[test]
    fn the_tile_is_two_halves() {
        let frame = tile("2+2", &ctx());
        let n = &frame.nodes;
        let NodeKind::Row(row) = &n[0].kind else {
            panic!("the root is a row: {:?}", n[0]);
        };
        assert_eq!(
            (row.padding.left, row.padding.top, row.gap),
            (16., 16., 16.)
        );
        for half in [&n[1], &n[2]] {
            let NodeKind::Column(column) = &half.kind else {
                panic!("a half is a column: {half:?}");
            };
            assert_eq!(half.parent, Some(0));
            assert_eq!(column.justify, Justify::SpaceBetween);
        }
        // The input gives way first: its half has no width of its own and takes what the
        // result's half, as wide as its texts, leaves.
        assert_eq!((n[1].grow, n[1].width), (1., Some(0.)));
        assert_eq!((n[2].grow, n[2].width), (0., None));
        let NodeKind::Column(right) = &n[2].kind else {
            unreachable!()
        };
        assert_eq!(right.align, Align::End);
        let texts = texts(&frame);
        let shown: Vec<_> = texts.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(shown, ["2+2", "Expression", "4", "Number"]);
        let [input, input_caption, result, result_caption] = texts[..] else {
            unreachable!()
        };
        assert!(input.mono && !result.mono);
        assert_eq!((input.style, input.max_lines), (TextStyle::Value, 1));
        assert_eq!((result.style, result.max_lines), (TextStyle::Value, 1));
        assert!(matches!(input.color, Color::Token(ColorToken::Text)));
        assert_eq!(result.align, TextAlign::End);
        for caption in [input_caption, result_caption] {
            assert_eq!(caption.style, TextStyle::Caption);
            assert!(matches!(caption.color, Color::Token(ColorToken::Muted)));
        }
        assert_eq!(result_caption.align, TextAlign::End);
        // Input on the left, result on the right.
        let parents: Vec<_> = n[3..].iter().map(|node| node.parent).collect();
        assert_eq!(parents, [Some(1), Some(1), Some(2), Some(2)]);
    }

    #[test]
    fn the_tile_draws_what_search_computed() {
        // The params are what Enter copies: the tile shows them, even if the query would
        // evaluate to something else by now (`now`; a currency answer is read again).
        let frame = answer_tile(&tile_ctx(Some("2+2"), Some(("5", "2+2"))), &ctx()).unwrap();
        let shown: Vec<_> = texts(&frame).iter().map(|t| t.text.clone()).collect();
        assert_eq!(shown, ["2+2", "Expression", "5", "Number"]);
    }

    /// A currency answer's tile is read again on every draw: rendered later, with newer
    /// rates (Refresh Currencies), it shows the result and the caption of those rates, and
    /// Copy Result copies that result.
    #[test]
    fn the_tile_reads_a_currency_answer_again() {
        let now = 1_795_099_320;
        let rates = |fetched, eur| Rates {
            fiat: Some(Table {
                fetched,
                values: [("EUR", eur)].into_iter().collect(),
            }),
            crypto: None,
        };
        let (old, fresh) = (rates(now - 3 * 86_400, 2.0), rates(now - 60, 4.0));
        let at_search = Context::new(now, zones::utc(), &old);
        let later = Context::new(now, zones::utc(), &fresh);
        let query = "1 eur in usd";
        let answer = answer(query, &at_search).unwrap().expect("an answer");
        let shown = tile_params(&answer.params).unwrap();
        assert_eq!(shown.0, "0.50 USD");
        let frame = answer_tile(&tile_ctx(Some(query), Some(shown)), &at_search).unwrap();
        assert_eq!(texts(&frame)[1].text, "rates from 3 days ago");

        let frame = answer_tile(&tile_ctx(Some(query), Some(shown)), &later).unwrap();

        let drawn: Vec<_> = texts(&frame).iter().map(|t| t.text.clone()).collect();
        assert_eq!(drawn, [query, "Conversion", "0.25 USD", "Currency"]);
        assert_eq!(live_copy(query, &later).as_deref(), Some("0.25 USD"));
        let plain = Context::new(now, zones::utc(), &fresh);
        assert_eq!(live_copy("2+2", &plain), None);
    }

    #[test]
    fn the_tile_stays_small() {
        // Spaces inside, so that trimming keeps the query at 1 KiB.
        let query = format!("2{}+2", " ".repeat(1021));
        assert_eq!(query.len(), 1024);
        let frame = tile(&query, &ctx());
        assert!(frame.nodes.len() <= 16, "{}", frame.nodes.len());
        let texts = texts(&frame);
        assert_eq!(texts[0].text.len(), 1024);
        assert_eq!(texts[2].text, "4");
        for text in texts {
            assert!(text.text.len() <= MAX_LABEL_BYTES, "{}", text.text.len());
        }
    }

    #[test]
    fn answers_name_the_zone_they_used() {
        let shown = |q: &str| {
            let a = answer_parts(q, &ctx()).expect("an answer");
            (a.result, a.input_caption)
        };
        assert_eq!(shown("today + 1 day").1, "Europe/Moscow");
        assert_eq!(shown("days until 31 dec").1, "Europe/Moscow");
        assert_eq!(shown("now in Tokyo").1, "Conversion");
        assert_eq!(
            shown("now"),
            ("Thu, 19 Nov 2026, 17:42 MSK".into(), "Expression".into())
        );
        assert_eq!(
            shown("today"),
            ("Thu, 19 Nov 2026".into(), "Europe/Moscow".into())
        );
        assert_eq!(shown("2+2").1, "Expression");
        // A date in another zone names that zone.
        assert_eq!(
            shown("today in Tokyo"),
            ("Thu, 19 Nov 2026".into(), "Asia/Tokyo".into())
        );
        assert_eq!(shown("31 dec in Tokyo").1, "Asia/Tokyo");
        // A clock time read in the home zone and shown in another names the home zone.
        assert_eq!(
            shown("3pm in London"),
            ("Thu, 19 Nov 2026, 12:00 GMT".into(), "Europe/Moscow".into())
        );
        let utc = Context::new(1_795_099_320, zones::utc(), ctx().rates);
        assert_eq!(
            answer_parts("5pm in Tokyo", &utc).map(|a| (a.result, a.input_caption)),
            Some(("Fri, 20 Nov 2026, 02:00 JST".into(), "UTC".into()))
        );
        // `now` is the same instant in every zone, and nothing else is read from home.
        assert_eq!(
            shown("now to unix"),
            ("1795099320".into(), "Conversion".into())
        );
        assert_eq!(shown("5pm London in Moscow").1, "Conversion");
        // A 1 KiB query keeps the zone, and its input stays within the cap.
        let long = format!("today{}+ 1 day", " ".repeat(1010));
        assert_eq!(long.len(), 1022);
        let a = answer_parts(&long, &ctx()).unwrap();
        assert!(a.input.len() <= MAX_LABEL_BYTES, "{}", a.input.len());
        assert_eq!(a.input_caption, "Europe/Moscow");
    }

    #[test]
    fn old_and_future_rates_say_so() {
        let now = 1_795_099_320;
        let caption = |fiat: i64, crypto: i64, query: &str, zone: ZoneId| {
            let table = |fetched, code| Table {
                fetched,
                values: [(code, 2.0)].into_iter().collect(),
            };
            let rates = Rates {
                fiat: Some(table(fiat, "EUR")),
                crypto: Some(table(crypto, "BTC")),
            };
            let ctx = Context::new(now, zone, &rates);
            answer_parts(query, &ctx).unwrap().input_caption
        };
        let utc = zones::utc();
        assert_eq!(
            caption(now - 60, now - 60, "1 eur in usd", utc),
            "Conversion"
        );
        assert_eq!(
            caption(now - 3 * 86_400, now - 60, "1 eur in usd", utc),
            "rates from 3 days ago"
        );
        // A table dated after now (the clock was ahead when it came) has no age to show.
        assert_eq!(
            caption(now + 3600, now - 60, "1 eur in usd", utc),
            "rates of unknown age"
        );
        assert_eq!(
            caption(now - 3 * 86_400, now + 3600, "1 eur in btc", utc),
            "rates of unknown age"
        );
        // Within the refresh slack it is fresh; an unused table says nothing.
        assert_eq!(
            caption(now + 60, now - 60, "1 eur in usd", utc),
            "Conversion"
        );
        assert_eq!(
            caption(now - 60, now + 3600, "1 eur in usd", utc),
            "Conversion"
        );
        assert_eq!(caption(now - 60, now - 60, "days until 31 dec", utc), "UTC");
        // A query that reads both the zone and old rates says both.
        assert_eq!(
            caption(
                now - 3 * 86_400,
                now - 60,
                "(days until 31 dec) / (1 day) * 1 eur in usd",
                utc
            ),
            "UTC · rates from 3 days ago"
        );
        assert_eq!(
            joined([Some("UTC".into()), Some("rates from 3 days ago".into())]).as_deref(),
            Some("UTC · rates from 3 days ago")
        );
        assert_eq!(
            joined([None, Some("rates of unknown age".into())]).as_deref(),
            Some("rates of unknown age")
        );
        assert_eq!(joined([None, None]), None);
    }

    #[test]
    fn annotations_skip_empty_lines_and_mark_errors() {
        let notes = annotations("1+1\n\nx = 3\n2 *\n", &ctx());
        let got: Vec<_> = notes
            .iter()
            .map(|a| (a.line, a.text.as_str(), a.is_error))
            .collect();
        assert_eq!(got[..2], [(0, "2", false), (2, "3", false)]);
        assert_eq!((got[2].0, got[2].2), (3, true));
        assert_eq!(got.len(), 3);
    }

    #[test]
    fn annotations_stop_below_ten_thousand_lines() {
        let text = "1\n".repeat(12_000);
        let notes = annotations(&text, &ctx());
        assert_eq!(notes.len(), 10_000);
        assert_eq!(notes.last().unwrap().line, 9_999);
    }

    #[test]
    fn evaluation_stops_at_what_can_be_shown() {
        let lines = "1\n".repeat(12_000);
        assert_eq!(evaluated(&lines).lines().count(), 10_000);
        assert_eq!(evaluated("1\n2"), "1\n2");
        // Over 256 KiB: whole lines only.
        let long = format!("{}\n{}", "1+1 ".repeat(40_000), "2+2\n".repeat(30_000));
        let cut = evaluated(&long);
        assert!(
            cut.len() <= MAX_EVAL_BYTES && cut.ends_with("2+2"),
            "{}",
            cut.len()
        );
        assert_eq!(last_result(&long, &ctx()).as_deref(), Some("4"));
        // The cut lands right before a newline: the last line is whole, and kept.
        let blank = format!("{}\n", " ".repeat(999));
        let head = blank.repeat(MAX_EVAL_BYTES / 1000);
        let last = format!("2+2{}", " ".repeat(MAX_EVAL_BYTES - head.len() - 3));
        let exact = format!("{head}{last}\n9");
        assert_eq!(exact.as_bytes()[MAX_EVAL_BYTES], b'\n');
        assert!(evaluated(&exact).ends_with(&last));
        assert_eq!(last_result(&exact, &ctx()).as_deref(), Some("4"));
    }

    #[test]
    fn last_result_skips_errors_and_empty_lines() {
        assert_eq!(
            last_result("1+1\n3*3\nnope\n", &ctx()).as_deref(),
            Some("9")
        );
        assert_eq!(last_result("a = 4\n", &ctx()).as_deref(), Some("4"));
        assert_eq!(last_result("nope\n\n", &ctx()), None);
    }

    #[test]
    fn relative_times() {
        for (seconds, want) in [
            (-5, "just now"),
            (0, "just now"),
            (59, "just now"),
            (60, "1 min ago"),
            (3599, "59 min ago"),
            (3600, "1 h ago"),
            (86_399, "23 h ago"),
            (86_400, "yesterday"),
            (2 * 86_400 - 1, "yesterday"),
            (2 * 86_400, "2 days ago"),
            (400 * 86_400, "400 days ago"),
        ] {
            assert_eq!(relative(seconds), want, "{seconds}");
        }
    }

    #[test]
    fn titles_fit_one_line() {
        assert_eq!(title("\n \n  total = 5 \nx"), "total = 5");
        assert_eq!(title(" \n\t\n"), "Empty sheet");
        let long = format!("{}\t{}", "é".repeat(600), "x");
        let t = title(&long);
        assert!(t.len() <= MAX_LABEL_BYTES && !t.contains('\t'));
        assert!(t.chars().all(|c| c == 'é'));
    }

    #[test]
    fn sheet_names_are_short() {
        assert_eq!(sheet_name(" \n\t", 40), "an empty sheet");
        assert_eq!(sheet_name("\n rent = 1200 \nfood", 40), "“rent = 1200”");
        assert_eq!(
            sheet_name(&"é".repeat(41), 40),
            format!("“{}…”", "é".repeat(40))
        );
        assert_eq!(
            sheet_name(&"é".repeat(40), 40),
            format!("“{}”", "é".repeat(40))
        );
        assert_eq!(sheet_name("abc def", 4), "“abc…”");
    }

    #[test]
    fn pushed_pads_fit_the_cap() {
        let text = "1+1\n".repeat(MAX_PAD_BYTES / 4) + "é2+2";
        let pad = pad("0", &text, &ctx()).unwrap();
        assert_eq!(pad.text.len(), MAX_PAD_BYTES);
        assert!(text.starts_with(&pad.text));
        assert_eq!(pad.annotations.len(), MAX_ANNOTATION_LINES);
    }

    #[test]
    fn truncate_keeps_characters_whole() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("aé", 2), "a");
        assert_eq!(truncate("aé", 3), "aé");
    }

    #[test]
    fn sheet_ids() {
        assert!(is_sheet_id("0") && is_sheet_id("2s"));
        assert!(!is_sheet_id("") && !is_sheet_id("A") && !is_sheet_id("a,b"));
        assert!(!is_sheet_id("../x") && !is_sheet_id(&"1".repeat(14)));
    }

    fn canvas(frame: &WidgetFrame) -> Option<(&tomakast_plugin::Node, &Vec<Draw>)> {
        frame.nodes.iter().find_map(|node| match &node.kind {
            NodeKind::Canvas(c) => Some((node, &c.commands)),
            _ => None,
        })
    }

    fn rects(commands: &[Draw]) -> Vec<&tomakast_plugin::RectCmd> {
        commands
            .iter()
            .filter_map(|d| match d {
                Draw::Rect(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn colour_answer_parts() {
        let a = answer_parts("#ff8800 in hsl", &ctx()).unwrap();
        assert_eq!(a.result, "hsl(32, 100%, 50%)");
        assert_eq!(a.result_caption, "Color");
        assert_eq!(a.swatch, Some([255, 136, 0, 255]));
        let a = answer_parts("orange in hex", &ctx()).unwrap();
        assert_eq!(a.result_caption, "Color · orange");
        assert_eq!(answer_parts("2+2", &ctx()).unwrap().swatch, None);
    }

    #[test]
    fn colour_tile_has_a_swatch() {
        let frame = tile("#ff8800 in hsl", &ctx());
        let (node, commands) = canvas(&frame).expect("a swatch");
        assert_eq!((node.width, node.height), (Some(72.), Some(72.)));
        let rects = rects(commands);
        let fill = rects[0];
        assert_eq!(
            (fill.x, fill.y, fill.width, fill.height),
            (0., 0., 72., 72.)
        );
        assert_eq!(fill.radius, 10.);
        assert!(matches!(
            fill.style.paint,
            Paint::Solid(Color::Rgba(0xff88_00ff))
        ));
        assert_eq!(fill.style.stroke, None);
        // The texts are the same four, in the same order.
        let shown: Vec<_> = texts(&frame).iter().map(|t| t.text.clone()).collect();
        assert_eq!(
            shown,
            [
                "#ff8800 in hsl",
                "Conversion",
                "hsl(32, 100%, 50%)",
                "Color"
            ]
        );
        assert!(
            canvas(&tile("2+2", &ctx())).is_none(),
            "a number has no swatch"
        );
    }

    /// A city distance shows rounded, named a distance, in km or once converted; Copy Raw
    /// Result copies every digit. Its input, longer than the tile has room for beside the
    /// result, is the half that gives way.
    #[test]
    fn a_distance_is_rounded_and_its_input_gives_way() {
        let query = "distance from Berlin to Barcelona";
        let frame = tile(query, &ctx());
        let shown: Vec<_> = texts(&frame).iter().map(|t| t.text.clone()).collect();
        assert_eq!(shown, [query, "Distance", "1 500 km", "Length"]);
        assert_eq!(
            raw_for(query, &ctx()).as_deref(),
            Some("1500.31871321263 km")
        );
        let answer = answer(query, &ctx()).unwrap().unwrap();
        assert_eq!(tile_params(&answer.params), Some(("1 500 km", query)));
        let long = "distance from St. Petersburg, US to Tampa in mi";
        let frame = tile(long, &ctx());
        let shown: Vec<_> = texts(&frame).iter().map(|t| t.text.clone()).collect();
        assert_eq!(shown, [long, "Distance", "18 mi", "Length"]);
        let n = &frame.nodes;
        assert_eq!((n[1].grow, n[1].width), (1., Some(0.)));
        assert_eq!((n[2].grow, n[2].width), (0., None));
    }

    /// A distance from the user's location: while it is not known the search tile shows
    /// `…` (Copy has nothing yet) and Home `Location unknown`; once known, the distance,
    /// the search tile read again on its next draw. A line that would not work with a
    /// location is no answer.
    #[test]
    fn a_distance_from_here_waits_for_the_location() {
        let query = "distance to Tampa";
        let waiting = answer_parts(query, &ctx()).expect("an answer");
        assert_eq!(
            (
                waiting.result.as_str(),
                waiting.input_caption.as_str(),
                waiting.result_caption.as_str(),
                waiting.here
            ),
            ("…", "Distance", "Length", true)
        );
        assert_eq!(live_copy(query, &ctx()).as_deref(), Some("…"));
        assert_eq!(raw_for(query, &ctx()), None);
        assert!(answer_parts("distance to Tampa in usd", &ctx()).is_none());
        assert!(answer_parts("distance learning", &ctx()).is_none());
        let home = answer_tile(&tile_ctx(None, Some(("…", query))), &ctx()).unwrap();
        let shown: Vec<_> = texts(&home).iter().map(|t| t.text.clone()).collect();
        assert_eq!(shown, [query, "Distance", "Location unknown", "Length"]);

        let answer = answer(query, &ctx()).unwrap().expect("an answer");
        assert_eq!(tile_params(&answer.params), Some(("…", query)));
        let here = ctx().with_here(Some((27.77, -82.68)));
        let frame = answer_tile(&tile_ctx(Some(query), Some(("…", query))), &here).unwrap();
        let shown: Vec<_> = texts(&frame).iter().map(|t| t.text.clone()).collect();
        assert_eq!(shown, [query, "Distance", "29 km", "Length"]);
        assert_eq!(live_copy(query, &here).as_deref(), Some("29 km"));
        // Home reads the last location told, and never asks.
        let home = answer_tile(&tile_ctx(None, Some(("…", query))), &here).unwrap();
        assert_eq!(texts(&home)[2].text, "29 km");
        assert_eq!(
            raw_for(query, &here).as_deref(),
            Some("29.3955269633683 km")
        );
        // Two cities need no location: nothing is read again.
        assert!(
            !answer_parts("distance from Paris to Berlin", &ctx())
                .unwrap()
                .here
        );

        travel::with(|t| t.located(Err("no fix".into())));
        assert_eq!(
            answer_parts(query, &ctx()).unwrap().result,
            "Location unknown"
        );
    }

    /// A colour's result half (its texts and the swatch) is as wide as it needs, as a
    /// number's is: the input half takes the rest.
    #[test]
    fn a_colour_result_keeps_its_width() {
        let frame = tile("#ff8800 in hsl", &ctx());
        let n = &frame.nodes;
        assert_eq!((n[1].grow, n[1].width), (1., Some(0.)));
        let NodeKind::Row(_) = &n[2].kind else {
            panic!("the result side is a row: {:?}", n[2]);
        };
        assert_eq!((n[2].grow, n[2].width), (0., None));
    }

    #[test]
    fn swatch_has_a_border() {
        let frame = tile("#2a2a2e in hex", &ctx());
        let rects = rects(canvas(&frame).unwrap().1);
        let border = rects.last().unwrap();
        assert!(border.style.stroke.is_some());
        assert!(matches!(
            border.style.paint,
            Paint::Solid(Color::Token(ColorToken::Border))
        ));
        assert_eq!(border.radius, 10.);
    }

    #[test]
    fn a_translucent_swatch_shows_a_checkerboard() {
        let frame = tile("#ff880080 in hex", &ctx());
        let drawn = rects(canvas(&frame).unwrap().1);
        let colour = drawn
            .iter()
            .position(|r| matches!(r.style.paint, Paint::Solid(Color::Rgba(0xff88_0080))))
            .expect("the colour");
        assert!(colour >= 2, "the checkerboard comes first: {colour}");
        // Every square of the board lies inside the rounded swatch.
        let inside = |x: f32, y: f32| {
            let (cx, cy) = (x.clamp(10., 62.), y.clamp(10., 62.));
            (x - cx).hypot(y - cy) <= 10.001
        };
        for r in &drawn[1..colour] {
            for (x, y) in [
                (r.x, r.y),
                (r.x + r.width, r.y),
                (r.x, r.y + r.height),
                (r.x + r.width, r.y + r.height),
            ] {
                assert!(inside(x, y), "{r:?} leaves the swatch");
            }
        }
        let opaque = rects(canvas(&tile("#ff8800 in hex", &ctx())).unwrap().1).len();
        assert_eq!(opaque, 2, "an opaque colour: the colour and its border");
    }

    #[test]
    fn colour_actions() {
        let ids = |a: &tomakast_plugin::WidgetAnswer| -> Vec<String> {
            a.actions.iter().map(|a| a.id.clone()).collect()
        };
        let colour = answer("#ff8800", &ctx()).unwrap().unwrap();
        assert_eq!(
            ids(&colour),
            [
                "copy",
                "copy-both",
                "copy-raw",
                "copy-hex",
                "copy-rgb",
                "copy-hsl",
                "copy-oklch"
            ]
        );
        let titles: Vec<_> = colour.actions[3..]
            .iter()
            .map(|a| a.title.as_str())
            .collect();
        assert_eq!(
            titles,
            ["Copy as HEX", "Copy as RGB", "Copy as HSL", "Copy as OKLCH"]
        );
        assert_eq!(
            ids(&answer("2+2", &ctx()).unwrap().unwrap()),
            ["copy", "copy-both", "copy-raw"]
        );
        let home = answer_tile(
            &tile_ctx(None, Some(("rgb(255, 136, 0)", "#ff8800"))),
            &ctx(),
        )
        .unwrap();
        let home: Vec<_> = home.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            home,
            [
                "copy-live",
                "copy-both-live",
                "copy-raw-live",
                "copy-hex",
                "copy-rgb",
                "copy-hsl",
                "copy-oklch"
            ]
        );
    }

    /// A rates answer also gets Refresh Currencies, on both tiles; a raw copy is the
    /// unrounded result, a pad's last raw result likewise.
    #[test]
    fn raw_and_refresh_actions() {
        use crate::engine::Table;
        let table = |pairs: &[(&'static str, f64)]| Table {
            fetched: 1_795_099_320,
            values: pairs.iter().copied().collect(),
        };
        let rates = Rates {
            fiat: Some(table(&[("USD", 1.0), ("RUB", 93.125)])),
            crypto: None,
        };
        let rated = || Context::new(1_795_099_320, zones::find("Europe/Moscow").unwrap(), &rates);
        let ids = |a: &tomakast_plugin::WidgetAnswer| -> Vec<String> {
            a.actions.iter().map(|a| a.id.clone()).collect()
        };
        assert_eq!(
            ids(&answer("100 usd in rub", &rated()).unwrap().unwrap()),
            ["copy", "copy-both", "copy-raw", "refresh-rates"]
        );
        assert_eq!(
            ids(&answer("2+2", &rated()).unwrap().unwrap()),
            ["copy", "copy-both", "copy-raw"]
        );
        let home = answer_tile(
            &tile_ctx(None, Some(("9 312.50 RUB", "100 usd in rub"))),
            &rated(),
        )
        .unwrap();
        let home: Vec<_> = home.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            home,
            [
                "copy-live",
                "copy-both-live",
                "copy-raw-live",
                "refresh-rates"
            ]
        );
        // With no rates at all the Home tile still offers the refresh.
        let bare = answer_tile(
            &tile_ctx(None, Some(("9 312.50 RUB", "100 usd in rub"))),
            &ctx(),
        )
        .unwrap();
        assert!(bare.actions.iter().any(|a| a.id == "refresh-rates"));
        assert_eq!(
            raw_for("100 usd in rub", &rated()).as_deref(),
            Some("9312.5 RUB")
        );
        assert_eq!(raw_for("firefox", &rated()), None);
        assert_eq!(
            last_raw_result("1\n1/3\n# note\noops +", &rated()).as_deref(),
            Some("0.333333333333333")
        );
        assert_eq!(
            last_result("1\n1/3", &rated()).as_deref(),
            Some("0.3333333333")
        );
    }

    #[test]
    fn colours_copy_in_every_form() {
        assert_eq!(
            color_copy("#ff8800", Form::Oklch, &ctx()).as_deref(),
            Some("oklch(0.744 0.181 56.5)")
        );
        assert_eq!(
            color_copy("orange in hsl", Form::Hex, &ctx()).as_deref(),
            Some("#ffa500")
        );
        assert_eq!(color_copy("2 + 2", Form::Hex, &ctx()), None);
    }

    #[test]
    fn colour_lines_carry_a_swatch() {
        let notes = annotations("#ff8800\n2 + 2\n#ff880080 in hex", &ctx());
        let swatches: Vec<_> = notes.iter().map(|n| n.swatch.as_deref()).collect();
        assert_eq!(swatches, [Some("#ff8800"), None, Some("#ff880080")]);
    }

    #[test]
    fn a_route_shows_its_travel_time_in_search_and_its_distance_on_home() {
        let q = "time from Paris to Berlin by car";
        let a = answer_parts(q, &ctx()).unwrap();
        assert_eq!(
            (a.result.as_str(), a.result_caption.as_str()),
            ("…", "Driving")
        );
        assert!(
            a.input_caption.ends_with(" km in a straight line"),
            "{}",
            a.input_caption
        );
        let shown = answer(q, &ctx()).unwrap().unwrap();
        assert_eq!(param(&shown.params, RESULT), Some("…"));
        let route = last_route().expect("the search's route");
        // Before the answer, Copy Result copies the straight-line distance.
        let straight = live_copy(q, &ctx()).unwrap();
        assert!(a.input_caption.starts_with(&straight), "{straight}");
        travel::with(|t| {
            t.searched(Some(route));
            let travel::Next::Fetch(key) = t.rested() else {
                panic!("a fetch");
            };
            t.started(1, key, 0);
            let ok = br#"{"code":"Ok","routes":[{"duration":38824.3,"distance":1050893.2}]}"#;
            assert_eq!(t.answered(1, travel::parse(200, ok)), Some(true));
        });
        // Drawn again with the params search gave, the tile shows the answer.
        let wctx = WidgetContext {
            params: shown.params.clone(),
            ..tile_ctx(Some(q), None)
        };
        let frame = answer_tile(&wctx, &ctx()).unwrap();
        let shown: Vec<&str> = texts(&frame).iter().map(|t| t.text.as_str()).collect();
        assert_eq!(shown[2..], ["10 h 47 min · 1 051 km", "Driving"]);
        assert_eq!(
            live_copy(q, &ctx()).as_deref(),
            Some("10 h 47 min · 1 051 km")
        );
        assert_eq!(raw_for(q, &ctx()), None);
        assert_eq!(live_copy("2+2", &ctx()), None);
        // On Home: the straight-line distance, and why there is no time.
        let home = home_parts("…", q, &ctx());
        assert_eq!(home.result, straight);
        assert_eq!(home.input_caption, "Travel time works in search");
        assert_eq!(home.result_caption, "Straight line");
        // From the location, which Home never asks for.
        let here = home_parts("…", "time to Berlin by car", &ctx());
        assert_eq!(here.result, "Location unknown");
        let searched = answer_parts("time to Berlin by car", &ctx()).unwrap();
        assert_eq!(
            (searched.result.as_str(), searched.input_caption.as_str()),
            ("…", "From your location")
        );
    }
}
