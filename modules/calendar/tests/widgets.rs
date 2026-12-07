//! The Home widgets and their search tiles, over injected events and a fixed clock.

use std::sync::Mutex;

use chrono::{DateTime, Duration, TimeZone, Utc};
use chrono_tz::Europe::Berlin;
use tomakast_core::{
    Color, ColorToken, Effect, Frame, Module, NodeKind, Params, TextSizes, ThemeColors,
    WidgetContext, WidgetEvent, WidgetTheme, check_frame, params,
};
use tomakast_module_calendar::widgets::{NO_EVENTS, NOTHING_LEFT, ROW_HEIGHT, rows_that_fit};
use tomakast_module_calendar::{
    CalendarConfig, CalendarModule, CalendarRef, Env, FetchError, LinkStatus, Occurrence, OpenWith,
    link_key, modules_with,
};

const LINK: &str = "https://calendar.example.com/private-secret/basic.ics";
const MEET: &str = "https://meet.google.com/abc-defg-hij";

static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Monday 2026-12-07, 09:48 in Berlin.
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 7, 8, 48, 0).unwrap()
}

fn record_open(url: &str) -> anyhow::Result<()> {
    OPENED.lock().unwrap().push(url.to_owned());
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
    ] {
        let answer = search(&mut s.cal, query);
        let widgets: Vec<_> = answer.widgets.iter().map(|w| w.widget.as_str()).collect();
        assert_eq!(widgets, ["next", "today"], "{query}");
        assert!(answer.items.is_empty(), "{query}");
        assert!(answer.widgets.iter().all(|w| w.params.is_empty()));
    }
    for query in ["calc", "ca", "", "weather"] {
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

    let wide = draw(&mut s.cal, "next", &single());
    assert!(texts(&wide).contains(&"Work".to_string()));
    let join = wide
        .nodes
        .iter()
        .find_map(|n| match &n.kind {
            NodeKind::Button(b) => Some(b.action.clone()),
            _ => None,
        })
        .expect("a Join button");
    assert_eq!(join, "join");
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

#[test]
fn tile_click_joins() {
    let mut s = setup(vec![
        standup(Some(MEET)),
        occ("later", "Later", now() + Duration::hours(2), None),
    ]);
    OPENED.lock().unwrap().clear();
    let no_params: Params = params([]);
    let effects = s
        .cal
        .on_widget_event(
            "next",
            &no_params,
            WidgetEvent::Action {
                node: Some("join".into()),
                action: "join".into(),
            },
        )
        .unwrap();
    assert!(matches!(effects.as_slice(), [Effect::CloseWindow]));
    assert_eq!(*OPENED.lock().unwrap(), [MEET]);

    // A click on the tile is a pointer up: Join, as the event has a link.
    OPENED.lock().unwrap().clear();
    let up = WidgetEvent::Pointer(tomakast_core::PointerEvent {
        node: "tile".into(),
        kind: tomakast_core::PointerKind::Up,
        at: tomakast_core::Point { x: 1., y: 1. },
    });
    let effects = s.cal.on_widget_event("next", &no_params, up).unwrap();
    assert!(matches!(effects.as_slice(), [Effect::CloseWindow]));
    assert_eq!(*OPENED.lock().unwrap(), [MEET]);

    // Shown, hidden and a pointer move do nothing.
    for event in [WidgetEvent::Shown, WidgetEvent::Hidden] {
        assert!(
            s.cal
                .on_widget_event("next", &no_params, event)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn row_click_without_link_opens_the_detail() {
    let event = standup(None);
    let id = event.id.clone();
    let mut s = setup(vec![event]);
    let up = WidgetEvent::Pointer(tomakast_core::PointerEvent {
        node: format!("row:{id}"),
        kind: tomakast_core::PointerKind::Up,
        at: tomakast_core::Point { x: 1., y: 1. },
    });
    let effects = s.cal.on_widget_event("today", &params([]), up).unwrap();
    assert!(matches!(effects.as_slice(), [Effect::PushView(_)]));
    // The row's target is in the frame.
    let frame = draw(&mut s.cal, "today", &single());
    assert!(frame.nodes.iter().any(|n| n.id == format!("row:{id}")));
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
