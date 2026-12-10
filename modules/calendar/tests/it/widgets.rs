//! The Home widgets and their search tiles, over injected events and a fixed clock.

use chrono::{DateTime, Duration, TimeZone, Utc};
use chrono_tz::Europe::Berlin;
use tomakast_core::{
    Effect, Frame, Module, NodeKind, Point, PointerEvent, PointerKind, TextSizes, ThemeColors,
    WidgetContext, WidgetEvent, WidgetTheme, check_frame, params,
};
use tomakast_module_calendar::widgets::NO_EVENTS;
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

/// The Today tile lists the day as My Schedule does: all-day events first, nothing over.
#[test]
fn today_tile_has_all_day_first_and_leaves_out_what_is_over() {
    let mut all_day = occ("holiday", "Holiday", now(), None);
    all_day.all_day = true;
    all_day.start = Berlin
        .with_ymd_and_hms(2026, 12, 7, 0, 0, 0)
        .unwrap()
        .with_timezone(&Utc);
    all_day.end = all_day.start + Duration::days(1);
    let past = occ("past", "Earlier", now() - Duration::hours(3), None);
    let mut s = setup(vec![standup(None), past, all_day]);
    let t = texts(&draw(&mut s.cal, "today", &single()));
    assert_eq!(t, ["All day", "Holiday", "10:00", "Standup"]);
}

#[test]
fn declares_both_widgets() {
    let s = setup(vec![]);
    let decls = s.cal.widgets();
    let ids: Vec<_> = decls.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["next", "today"]);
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

/// The wide Next Event tile's Join button sends the action the module runs to join.
#[test]
fn next_tile_join_button_sends_join() {
    let mut s = setup(vec![standup(Some(MEET))]);
    let wide = draw(&mut s.cal, "next", &single());
    let join = wide
        .nodes
        .iter()
        .find_map(|n| match &n.kind {
            NodeKind::Button(b) => Some(b.clone()),
            _ => None,
        })
        .expect("a Join button");
    assert_eq!(join.action, "join");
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
