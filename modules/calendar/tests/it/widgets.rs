//! The Home widgets and their search tiles, over injected events and a fixed clock.

use chrono::{DateTime, Duration, TimeZone, Utc};
use chrono_tz::Europe::Berlin;
use tomakast_core::{
    Color, ColorToken, Effect, Frame, Icon, Module, NodeKind, Point, PointerEvent, PointerKind,
    TextSizes, TextStyle, ThemeColors, WidgetContext, WidgetEvent, WidgetTheme, check_frame,
    params,
};
use tomakast_module_calendar::widgets::{
    NO_EVENTS, NOTHING_LEFT, PADDING, ROW_HEIGHT, rows_that_fit,
};
use tomakast_module_calendar::{
    CalendarConfig, CalendarModule, CalendarRef, Env, FetchError, LinkStatus, Occurrence, OpenWith,
    link_key, modules_with,
};

const LINK: &str = "https://calendar.example.com/private-secret/basic.ics";
const MEET: &str = "https://meet.google.com/abc-defg-hij";

thread_local! {
    /// What `Env.open` was asked to open, per test thread: the module opens on the caller's
    /// thread, so parallel tests can't see each other's opens.
    static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Monday 2026-12-07, 09:48 in Berlin.
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 7, 8, 48, 0).unwrap()
}

fn record_open(url: &str) -> anyhow::Result<()> {
    OPENED.with_borrow_mut(|o| o.push(url.to_owned()));
    Ok(())
}

fn no_fetch(_: &str) -> Result<String, FetchError> {
    Err(FetchError::NotACalendar)
}

struct Setup {
    _dir: tempfile::TempDir,
    cal: CalendarModule,
}

fn setup(events: Vec<Occurrence>) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join("config.toml");
    std::fs::write(&config_file, "").unwrap();
    let (cal, _next) = modules_with(
        CalendarConfig {
            config_file,
            data_dir: dir.path().join("data"),
        },
        Env {
            now,
            tz: Berlin,
            zone: || Some(Berlin),
            open: record_open,
            fetch: no_fetch,
        },
    );
    {
        let shared = cal.shared();
        let mut state = shared.lock().unwrap();
        state.settings.links = vec![LINK.to_string()];
        state.links = vec![LinkStatus::new(LINK)];
        state.feeds.insert(link_key(LINK), events);
    }
    Setup { _dir: dir, cal }
}

fn occ(id: &str, title: &str, start: DateTime<Utc>, meeting: Option<&str>) -> Occurrence {
    Occurrence {
        id: format!("{}:{id}:0", link_key(LINK)),
        uid: id.into(),
        calendar: CalendarRef {
            key: link_key(LINK),
            name: "Work".into(),
            color: Some("#3366ff".into()),
        },
        title: title.into(),
        start,
        end: start + Duration::minutes(30),
        all_day: false,
        location: None,
        notes: None,
        meeting: meeting.map(str::to_owned),
        cancelled: false,
        declined: false,
        open: OpenWith::Detail,
    }
}

/// 10:00 Berlin, 12 minutes ahead of [`now`].
fn standup(meeting: Option<&str>) -> Occurrence {
    occ("standup", "Standup", now() + Duration::minutes(12), meeting)
}

fn context(width: f32, height: f32) -> WidgetContext {
    WidgetContext {
        width,
        height,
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
        query: None,
        params: params([]),
    }
}

fn quarter() -> WidgetContext {
    context(173.5, 120.)
}

fn single() -> WidgetContext {
    context(355., 120.)
}

fn draw(cal: &mut CalendarModule, widget: &str, ctx: &WidgetContext) -> Frame {
    let frame = cal.render_widget(widget, ctx).unwrap();
    check_frame(&frame).unwrap();
    frame
}

fn texts(frame: &Frame) -> Vec<String> {
    frame
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect()
}

/// The bundled icon name of node `n`, if it is a named icon.
fn icon_name(n: &tomakast_core::Node) -> Option<&str> {
    match &n.kind {
        NodeKind::Icon(i) => match &i.icon {
            Icon::Named(name) => Some(name.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// The text beside each named icon of `frame` (its sibling in their row), by icon name.
fn captioned(frame: &Frame) -> Vec<(String, String)> {
    frame
        .nodes
        .iter()
        .filter_map(|n| Some((icon_name(n)?, n.parent?)))
        .filter_map(|(name, row)| {
            let text = frame.nodes.iter().find_map(|k| match &k.kind {
                NodeKind::Text(t) if k.parent == Some(row) => Some(t.text.clone()),
                _ => None,
            })?;
            Some((name.to_owned(), text))
        })
        .collect()
}

fn search(cal: &mut CalendarModule, query: &str) -> tomakast_core::SearchAnswer {
    cal.search_with(query, &[]).unwrap()
}

#[test]
fn declares_both_widgets() {
    let s = setup(vec![]);
    let decls = s.cal.widgets();
    let ids: Vec<_> = decls
        .iter()
        .map(|d| (d.id.as_str(), d.title.as_str()))
        .collect();
    assert_eq!(ids, [("next", "Next Event"), ("today", "Today")]);
    assert!(decls.iter().all(|d| d.params.is_empty()));
    assert!(s.cal.is_dynamic_source());
}

#[test]
fn search_offers_tiles() {
    let mut s = setup(vec![]);
    for query in [
        "calendar",
        "schedule",
        "agenda",
        "next meeting",
        "Cal",
        "next m",
        "today",
        "Today",
        "tod",
        "today's",
        "todays events",
        "next events",
        "next ev",
        "upcoming",
        "upcoming events",
        "my schedule",
        "events",
        "meeting",
    ] {
        let answer = search(&mut s.cal, query);
        let widgets: Vec<_> = answer.widgets.iter().map(|w| w.widget.as_str()).collect();
        assert_eq!(widgets, ["next", "today"], "{query}");
        assert!(answer.items.is_empty(), "{query}");
        assert!(answer.widgets.iter().all(|w| w.params.is_empty()));
    }
    // A word the phrase lacks, or words out of order, answer nothing.
    for query in [
        "calc",
        "ca",
        "",
        "   ",
        "weather",
        "today weather",
        "events next",
        "my",
    ] {
        assert!(search(&mut s.cal, query).widgets.is_empty(), "{query}");
    }
}

#[test]
fn search_reads_other_layouts() {
    use tomakast_core::{QueryReading, ReadingKind};
    let mut s = setup(vec![]);
    // A Russian-layout query whose Latin reading is the word.
    let reading = QueryReading {
        kind: ReadingKind::Layout,
        text: "calendar".into(),
        script: tomakast_core::Scripts::LATIN,
    };
    let answer = s.cal.search_with("кфдутвфк", &[reading]).unwrap();
    assert_eq!(answer.widgets.len(), 2);
    // A reading of two words.
    let reading = QueryReading {
        kind: ReadingKind::Layout,
        text: "next events".into(),
        script: tomakast_core::Scripts::LATIN,
    };
    let answer = s.cal.search_with("туче умутеы", &[reading]).unwrap();
    assert_eq!(answer.widgets.len(), 2);
}

#[test]
fn next_tile_texts() {
    let mut s = setup(vec![standup(Some(MEET))]);
    let quarter = draw(&mut s.cal, "next", &quarter());
    let t = texts(&quarter);
    assert!(t.contains(&"in 12 min".to_string()), "{t:?}");
    assert!(t.contains(&"Standup".to_string()));
    assert!(t.contains(&"10:00\u{2013}10:30".to_string()), "{t:?}");
    assert!(
        !quarter
            .nodes
            .iter()
            .any(|n| matches!(n.kind, NodeKind::Button(_)))
    );
    // The time range has a clock before it; the quarter tile has no calendar.
    assert_eq!(
        captioned(&quarter),
        [("clock".to_string(), "10:00\u{2013}10:30".to_string())]
    );

    let wide = draw(&mut s.cal, "next", &single());
    assert!(texts(&wide).contains(&"Work".to_string()));
    assert_eq!(
        captioned(&wide),
        [
            ("clock".to_string(), "10:00\u{2013}10:30".to_string()),
            ("calendar".to_string(), "Work".to_string()),
        ]
    );
    let join = wide
        .nodes
        .iter()
        .find_map(|n| match &n.kind {
            NodeKind::Button(b) => Some(b.clone()),
            _ => None,
        })
        .expect("a Join button");
    assert_eq!(join.action, "join");
    assert_eq!(join.label.as_deref(), Some("Join"));
    assert_eq!(join.icon, Some(Icon::Named("link".into())));
}

#[test]
fn next_tile_without_link_has_no_join_and_without_event_says_so() {
    let mut s = setup(vec![standup(None)]);
    let wide = draw(&mut s.cal, "next", &single());
    assert!(
        !wide
            .nodes
            .iter()
            .any(|n| matches!(n.kind, NodeKind::Button(_)))
    );

    let mut empty = setup(vec![]);
    assert_eq!(texts(&draw(&mut empty.cal, "next", &single())), [NO_EVENTS]);
}

#[test]
fn today_tile_lists_what_fits() {
    let events: Vec<_> = (0..6)
        .map(|i| {
            occ(
                &format!("e{i}"),
                &format!("Event {i}"),
                now() + Duration::minutes(12 + 40 * i),
                None,
            )
        })
        .collect();
    let mut s = setup(events);
    let frame = draw(&mut s.cal, "today", &context(355., 120.));
    let fit = rows_that_fit(120.);
    assert!((2..6).contains(&fit), "{fit}");
    let titles: Vec<_> = texts(&frame)
        .into_iter()
        .filter(|t| t.starts_with("Event"))
        .collect();
    let expected: Vec<_> = (0..fit).map(|i| format!("Event {i}")).collect();
    assert_eq!(titles, expected);
    // Every row fits the tile.
    assert!(fit as f32 * ROW_HEIGHT <= 120.);

    // A taller tile shows more.
    let tall = draw(&mut s.cal, "today", &context(355., 400.));
    assert_eq!(
        texts(&tall)
            .iter()
            .filter(|t| t.starts_with("Event"))
            .count(),
        6
    );

    let mut empty = setup(vec![]);
    assert_eq!(
        texts(&draw(&mut empty.cal, "today", &single())),
        [NOTHING_LEFT]
    );
}

#[test]
fn today_tile_leaves_out_what_is_over() {
    let past = occ("past", "Earlier", now() - Duration::hours(3), None);
    let mut s = setup(vec![past, standup(None)]);
    let t = texts(&draw(&mut s.cal, "today", &single()));
    assert!(t.contains(&"Standup".to_string()));
    assert!(!t.contains(&"Earlier".to_string()));
}

fn action(node: Option<&str>, action: &str) -> WidgetEvent {
    WidgetEvent::Action {
        node: node.map(str::to_owned),
        action: action.into(),
    }
}

fn pointer(node: &str, kind: PointerKind) -> WidgetEvent {
    WidgetEvent::Pointer(PointerEvent {
        node: node.into(),
        kind,
        at: Point { x: 1., y: 1. },
    })
}

fn send(cal: &mut CalendarModule, widget: &str, event: WidgetEvent) -> Vec<Effect> {
    cal.on_widget_event(widget, &params([]), event).unwrap()
}

fn opened() -> Vec<String> {
    OPENED.with_borrow(Clone::clone)
}

/// One test, as the recorder is shared: the strip's click, the Join button, the menu.
#[test]
fn tile_click_joins() {
    let mut s = setup(vec![
        standup(Some(MEET)),
        occ("later", "Later", now() + Duration::hours(2), None),
    ]);
    let frame = draw(&mut s.cal, "next", &single());
    // The strip runs the first action on a click, Enter and the tile's menu has the rest.
    let ids: Vec<_> = frame.actions.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids[..2], ["join", "open"]);
    assert_eq!(frame.actions[0].title, "Join Meeting");

    OPENED.with_borrow_mut(Vec::clear);
    let effects = send(&mut s.cal, "next", action(None, "join"));
    assert!(matches!(effects.as_slice(), [Effect::CloseWindow]));
    assert_eq!(opened(), [MEET]);

    // The Join button sends the same action with its node.
    OPENED.with_borrow_mut(Vec::clear);
    let effects = send(&mut s.cal, "next", action(Some("join"), "join"));
    assert!(matches!(effects.as_slice(), [Effect::CloseWindow]));
    assert_eq!(opened(), [MEET]);

    // Shown, hidden and pointer events do nothing on `next`.
    OPENED.with_borrow_mut(Vec::clear);
    for event in [
        WidgetEvent::Shown,
        WidgetEvent::Hidden,
        pointer("tile", PointerKind::Down),
        pointer("tile", PointerKind::Up),
    ] {
        assert!(send(&mut s.cal, "next", event).is_empty());
    }
    assert!(opened().is_empty());
}

#[test]
fn next_click_acts_on_the_event_that_was_drawn() {
    let mut s = setup(vec![standup(Some(MEET))]);
    draw(&mut s.cal, "next", &single());
    // The event is gone (the calendar changed) before the click lands.
    {
        let shared = s.cal.shared();
        shared.lock().unwrap().feeds.clear();
    }
    assert!(send(&mut s.cal, "next", action(None, "join")).is_empty());

    // Another event became next after the draw: the click still means the drawn one only.
    let mut s = setup(vec![standup(Some(MEET))]);
    draw(&mut s.cal, "next", &single());
    let sooner = occ(
        "sooner",
        "Sooner",
        now() + Duration::minutes(2),
        Some("https://zoom.us/j/1"),
    );
    {
        let shared = s.cal.shared();
        let mut state = shared.lock().unwrap();
        let key = link_key(LINK);
        state.feeds.get_mut(&key).unwrap().push(sooner);
    }
    OPENED.with_borrow_mut(Vec::clear);
    send(&mut s.cal, "next", action(None, "join"));
    assert_eq!(opened(), [MEET]);
}

#[test]
fn search_tiles_carry_the_actions() {
    let mut s = setup(vec![standup(Some(MEET))]);
    let answer = search(&mut s.cal, "calendar");
    let next: Vec<_> = answer.widgets[0]
        .actions
        .iter()
        .map(|a| a.id.as_str())
        .collect();
    assert_eq!(next[..2], ["join", "open"]);
    let today: Vec<_> = answer.widgets[1]
        .actions
        .iter()
        .map(|a| a.id.as_str())
        .collect();
    assert_eq!(today, ["schedule"]);
}

#[test]
fn today_action_opens_the_schedule() {
    let mut s = setup(vec![standup(None)]);
    let frame = draw(&mut s.cal, "today", &single());
    assert_eq!(frame.actions[0].id, "schedule");
    let effects = send(&mut s.cal, "today", action(None, "schedule"));
    assert!(matches!(effects.as_slice(), [Effect::PushView(_)]));
}

#[test]
fn row_click_needs_a_press_and_a_release_on_the_same_row() {
    let first = standup(Some(MEET));
    let mut second = occ("second", "Second", now() + Duration::minutes(50), None);
    second.meeting = None;
    let (a, b) = (format!("row:{}", first.id), format!("row:{}", second.id));
    let mut s = setup(vec![first, second]);
    let frame = draw(&mut s.cal, "today", &single());
    assert!(frame.nodes.iter().any(|n| n.id == a));
    OPENED.with_borrow_mut(Vec::clear);

    // Down alone, move, enter, leave, an up with no down, an up on another row: nothing.
    assert!(send(&mut s.cal, "today", pointer(&a, PointerKind::Down)).is_empty());
    for kind in [PointerKind::Move, PointerKind::Enter, PointerKind::Leave] {
        assert!(send(&mut s.cal, "today", pointer(&a, kind)).is_empty());
    }
    assert!(send(&mut s.cal, "today", pointer(&b, PointerKind::Up)).is_empty());
    // That up ended the press: an up on the first row now has no down.
    assert!(send(&mut s.cal, "today", pointer(&a, PointerKind::Up)).is_empty());
    assert!(opened().is_empty());

    // A press and a release on a row with a link joins.
    send(&mut s.cal, "today", pointer(&a, PointerKind::Down));
    let effects = send(&mut s.cal, "today", pointer(&a, PointerKind::Up));
    assert!(matches!(effects.as_slice(), [Effect::CloseWindow]));
    assert_eq!(opened(), [MEET]);

    // Without a link it opens the detail.
    send(&mut s.cal, "today", pointer(&b, PointerKind::Down));
    let effects = send(&mut s.cal, "today", pointer(&b, PointerKind::Up));
    assert!(matches!(effects.as_slice(), [Effect::PushView(_)]));
}

/// A row with a meeting link ends in a `link` icon, after its title; one without has none.
#[test]
fn today_rows_with_a_call_show_a_link() {
    let call = standup(Some(MEET));
    let plain = occ("plain", "Plain", now() + Duration::minutes(50), None);
    let mut s = setup(vec![call.clone(), plain.clone()]);
    let frame = draw(&mut s.cal, "today", &single());
    // The content row of a `today` row: the sibling of its click target.
    let content = |o: &Occurrence| {
        let target = frame
            .nodes
            .iter()
            .find(|n| n.id == format!("row:{}", o.id))
            .unwrap();
        frame
            .nodes
            .iter()
            .position(|n| n.parent == target.parent && matches!(n.kind, NodeKind::Row(_)))
            .unwrap() as u32
    };
    let kids = |row: u32| -> Vec<&tomakast_core::Node> {
        frame
            .nodes
            .iter()
            .filter(|n| n.parent == Some(row))
            .collect()
    };
    let with = kids(content(&call));
    let last = with.last().unwrap();
    assert_eq!(icon_name(last), Some("link"));
    assert_eq!(last.width, Some(12.));
    // The title before it still takes the rest of the row.
    let title = &with[with.len() - 2];
    assert!(matches!(&title.kind, NodeKind::Text(t) if t.text == "Standup"));
    assert_eq!(title.grow, 1.);

    let without = kids(content(&plain));
    assert!(!without.iter().any(|n| icon_name(n) == Some("link")));
    assert!(matches!(&without.last().unwrap().kind, NodeKind::Text(t) if t.text == "Plain"));
}

#[test]
fn today_tile_has_all_day_events_first() {
    let mut all_day = occ("holiday", "Holiday", now(), None);
    all_day.all_day = true;
    all_day.start = Berlin
        .with_ymd_and_hms(2026, 12, 7, 0, 0, 0)
        .unwrap()
        .with_timezone(&Utc);
    all_day.end = all_day.start + Duration::days(1);
    let mut s = setup(vec![standup(None), all_day]);
    let t = texts(&draw(&mut s.cal, "today", &single()));
    assert_eq!(t, ["All day", "Holiday", "10:00", "Standup"]);
}

/// Height of a text node of `lines` lines at the theme's size for its style.
fn text_height(node: &tomakast_core::Node, ctx: &WidgetContext) -> f32 {
    let NodeKind::Text(t) = &node.kind else {
        panic!("not a text");
    };
    let sizes = &ctx.theme.sizes;
    let size = match t.style {
        TextStyle::Title => sizes.title,
        TextStyle::Value => sizes.value,
        TextStyle::Body => sizes.body,
        TextStyle::Caption => sizes.caption,
    };
    size * 1.618 * f32::from(t.max_lines)
}

/// Height of `node`: a text at its line limit, a button 28 px, an icon its size, a row its
/// tallest child.
fn node_height(frame: &Frame, at: usize, ctx: &WidgetContext) -> f32 {
    let node = &frame.nodes[at];
    match &node.kind {
        NodeKind::Button(_) => 28.,
        NodeKind::Icon(i) => i.size,
        NodeKind::Row(_) => frame
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.parent == Some(at as u32))
            .map(|(i, _)| node_height(frame, i, ctx))
            .fold(0., f32::max),
        _ => text_height(node, ctx),
    }
}

/// The tallest content (every text at its line limit, a button 28 px, gaps) of the children of
/// each column under the root must fit the tile inside its padding.
#[test]
fn next_tile_columns_fit_the_height() {
    let mut s = setup(vec![standup(Some(MEET))]);
    for ctx in [quarter(), single()] {
        let frame = draw(&mut s.cal, "next", &ctx);
        let fits = ctx.height - 2. * PADDING;
        let columns: Vec<u32> = frame
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| matches!(n.kind, NodeKind::Column(_)))
            .map(|(i, _)| i as u32)
            .collect();
        assert!(!columns.is_empty());
        for column in columns {
            let kids: Vec<usize> = frame
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.parent == Some(column))
                .map(|(i, _)| i)
                .collect();
            let gap = match &frame.nodes[column as usize].kind {
                NodeKind::Column(l) => l.gap,
                _ => unreachable!(),
            };
            let heights: f32 = kids.iter().map(|&i| node_height(&frame, i, &ctx)).sum();
            let total = heights + gap * kids.len().saturating_sub(1) as f32;
            assert!(total <= fits, "{total} px of {fits} at width {}", ctx.width);
        }
    }
}

#[test]
fn rows_fit_pinned() {
    assert_eq!(rows_that_fit(120.), 4);
}

#[test]
fn text_colours_are_theme_tokens() {
    let mut s = setup(vec![standup(None)]);
    let frame = draw(&mut s.cal, "next", &quarter());
    for n in &frame.nodes {
        if let NodeKind::Text(t) = &n.kind {
            assert!(matches!(
                t.color,
                Color::Token(ColorToken::Text | ColorToken::Muted)
            ));
        }
    }
}
