//! Headless tests of a list view drawn as a grid of tiles.
//!
//! As in `stack.rs`, module calls run on real worker threads and the test
//! thread hands each reply to the controller, as the daemon does.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, BorrowAppContext as _, QuitMode, Role, TestAppContext,
};
use tomakast_core::index::Action;
use tomakast_core::store::Store;
use tomakast_core::testing::{FakeModule, ViewHandler, wait_event};
use tomakast_core::{
    Core, Effect, Icon, Item, ItemId, ItemKind, ListLayout, ListRow, ListView, LocalNow,
    RankWeights, SearchMode, View, ViewEvent, ViewId,
};
use tomakast_ui::LauncherController;

fn item(local: &str, title: &str) -> Item {
    Item {
        id: ItemId::new("fake", local),
        title: title.to_string(),
        subtitle: None,
        keywords: Vec::new(),
        icon: None,
        kind: ItemKind::Command,
        source: None,
        actions: vec![Action {
            id: "run".into(),
            title: "Run".into(),
            shortcut: None,
        }],
    }
}

fn items() -> Vec<Item> {
    vec![item("files", "Files")]
}

/// Rows `r0`.. titled "Row 0".., in two sections, each with a detail.
fn rows(count: usize) -> Vec<ListRow> {
    (0..count)
        .map(|ix| ListRow {
            id: format!("r{ix}"),
            section: Some(if ix < 2 { "First" } else { "Second" }.into()),
            title: format!("Row {ix}"),
            subtitle: None,
            icon: None,
            accessories: Vec::new(),
            detail_markdown: Some(format!("About row {ix}")),
            detail_fields: Vec::new(),
            aspect: None,
            actions: vec![Action {
                id: "open".into(),
                title: "Open".into(),
                shortcut: None,
            }],
            pinned: false,
            missing: false,
        })
        .collect()
}

fn list(layout: ListLayout, rows: Vec<ListRow>) -> ListView {
    ListView {
        filters: Vec::new(),
        id: ViewId("fake/files".into()),
        title: "Search Files".into(),
        placeholder: "Search…".into(),
        search: SearchMode::Module,
        query: String::new(),
        revision: 0,
        rows,
        show_detail: true,
        layout,
        footer_action: None,
        busy: false,
    }
}

fn push_grid() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(
        ListLayout::Grid { columns: 3 },
        rows(7),
    )))])
}

fn push_rows() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(
        ListLayout::Rows,
        rows(4),
    )))])
}

fn nothing(_: &ViewId, _: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![])
}

/// The revision of the last `QueryChanged` [`switch_on_action`] saw.
static LAST_REVISION: AtomicU64 = AtomicU64::new(0);

/// Answers a chosen action as the files screen's toggle does: the same view at
/// its current revision, with an empty query and a grid of 4 columns.
fn switch_on_action(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    match event {
        ViewEvent::QueryChanged { revision, .. } => {
            LAST_REVISION.store(revision, Ordering::SeqCst);
            Ok(vec![])
        }
        ViewEvent::ActionChosen { .. } => {
            let mut update = list(ListLayout::Grid { columns: 4 }, rows(4));
            update.id = view.clone();
            update.revision = LAST_REVISION.load(Ordering::SeqCst);
            Ok(vec![Effect::UpdateView(View::List(update))])
        }
        _ => Ok(vec![]),
    }
}

fn setup(cx: &mut TestAppContext, module: FakeModule) -> Rc<RefCell<Core>> {
    let mut core = Core::new(
        Store::open_in_memory().unwrap(),
        RankWeights::default(),
        LocalNow::now(),
    )
    .unwrap();
    core.register(Box::new(module));
    core.start_modules();
    let ev = wait_event(&core.events());
    core.apply(ev, LocalNow::now());
    let core = Rc::new(RefCell::new(core));
    cx.update(|cx| {
        cx.set_quit_mode(QuitMode::Explicit);
        tomakast_ui::init(cx);
        cx.set_global(LauncherController::new(core.clone()));
    });
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, cx| c.show(cx)));
    cx.run_until_parked();
    core
}

fn deliver(cx: &mut TestAppContext, core: &Rc<RefCell<Core>>) {
    let ev = wait_event(&core.borrow().events());
    let update = core.borrow_mut().apply(ev, LocalNow::now());
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, cx| c.core_update(update, cx)));
    cx.run_until_parked();
}

fn window(cx: &mut TestAppContext) -> AnyWindowHandle {
    let windows = cx.update(|cx| cx.windows());
    assert_eq!(windows.len(), 1, "expected exactly the launcher window");
    windows[0]
}

fn press(cx: &mut TestAppContext, key: &str) {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| window.press(key, cx))
        .unwrap();
    cx.run_until_parked();
}

/// Types `text` into the list's field, one character at a time, and hands
/// the module's reply to each query to the UI.
fn type_text(cx: &mut TestAppContext, core: &Rc<RefCell<Core>>, text: &str) {
    let w = window(cx);
    for ch in text.chars() {
        cx.update_window(w, |_, window, cx| window.input(&ch.to_string(), cx))
            .unwrap();
        cx.run_until_parked();
        deliver(cx, core);
    }
}

fn exists(cx: &mut TestAppContext, id: &'static str) -> bool {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

fn field(cx: &mut TestAppContext) -> String {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window
            .find("list-input")
            .value()
            .unwrap_or_default()
            .to_string()
    })
    .unwrap()
}

/// Shows the launcher over `module` and opens its list with Enter on Files.
fn pushed(cx: &mut TestAppContext, module: FakeModule) -> Rc<RefCell<Core>> {
    let core = setup(cx, module);
    press(cx, "enter");
    deliver(cx, &core);
    core
}

/// Presses Enter and returns the row id of the `ActionChosen` it sent.
fn enter(
    cx: &mut TestAppContext,
    core: &Rc<RefCell<Core>>,
    events: &Mutex<Vec<(ViewId, ViewEvent)>>,
) -> String {
    press(cx, "enter");
    deliver(cx, core);
    let events = events.lock().unwrap();
    let Some((_, ViewEvent::ActionChosen { row_id, .. })) = events.last() else {
        panic!("no ActionChosen: {events:?}");
    };
    row_id.clone()
}

#[gpui_kit::test]
fn grid_list_moves_in_two_dimensions(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_grid).with_view_events(nothing);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    // Text in the field: Left and Right would move its caret in a list of rows.
    type_text(cx, &core, "ab");

    // 3 columns, 7 rows.
    press(cx, "right");
    press(cx, "right");
    press(cx, "down");
    assert_eq!(enter(cx, &core, &events), "r5");
    press(cx, "left");
    assert_eq!(enter(cx, &core, &events), "r4");
    // Down into the short last row lands on its last tile.
    press(cx, "down");
    assert_eq!(enter(cx, &core, &events), "r6");
    press(cx, "up");
    assert_eq!(enter(cx, &core, &events), "r3");
    // The edges hold, as in a grid view: Left at a row's first tile stays,
    // and the key is the grid's, not the caret's.
    press(cx, "left");
    assert_eq!(enter(cx, &core, &events), "r3");
    type_text(cx, &core, "c");
    assert_eq!(field(cx), "abc");

    // Typing selected r0 again. With the caret at the start, so that a Right
    // reaching the field would show: Right at a row's last tile stays, Up at
    // the top row stays.
    press(cx, "home");
    press(cx, "right");
    press(cx, "right");
    press(cx, "right");
    press(cx, "up");
    assert_eq!(enter(cx, &core, &events), "r2");
    // Right at the last tile of the short last row stays.
    press(cx, "down");
    press(cx, "down");
    assert_eq!(enter(cx, &core, &events), "r6");
    press(cx, "right");
    assert_eq!(enter(cx, &core, &events), "r6");
    type_text(cx, &core, "d");
    assert_eq!(field(cx), "dabc");
}

#[gpui_kit::test]
fn rows_list_left_and_right_still_move_the_caret(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_rows).with_view_events(nothing);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    assert!(!exists(cx, "list-grid"));
    type_text(cx, &core, "ab");
    press(cx, "left");
    type_text(cx, &core, "x");
    assert_eq!(field(cx), "axb");
    // The selection did not move.
    assert_eq!(enter(cx, &core, &events), "r0");
}

/// An `UpdateView` that switches the layout (Rows to Grid, Grid to Columns) keeps the query
/// and the selection; arrows then move the selection, not the caret.
#[test]
fn switching_layout_keeps_query_and_selection() {
    type Push = fn() -> anyhow::Result<Vec<Effect>>;
    type Events = Mutex<Vec<(ViewId, ViewEvent)>>;
    type Then = fn(&mut TestAppContext, &Rc<RefCell<Core>>, &Events);
    let rows_then: Then = |cx, core, events| {
        // Right now moves the selection, not the caret.
        press(cx, "right");
        assert_eq!(enter(cx, core, events), "r3");
        assert_eq!(field(cx), "ab");
    };
    let grid_then: Then = |cx, _, _| assert_eq!(footer(cx), "Row 2");
    // (case, the list, the module's answer to an action, query, keys to r2, drawn, not drawn, then)
    type Case = (
        &'static str,
        Push,
        ViewHandler,
        &'static str,
        &'static [&'static str],
        &'static str,
        &'static str,
        Then,
    );
    let cases: [Case; 2] = [
        (
            "Rows to Grid",
            push_rows,
            switch_on_action,
            "ab",
            &["down", "down"],
            "list-grid",
            "list-detail",
            rows_then,
        ),
        (
            "Grid to Columns",
            push_grid,
            masonry_on_action,
            "",
            &["right", "right"],
            "list-tiles",
            "list-grid",
            grid_then,
        ),
    ];
    for (case, push, on_action, query, keys, drawn, gone, then) in cases {
        let cx = &mut TestAppContext::single();
        let module = FakeModule::new(items(), push).with_view_events(on_action);
        let events = module.view_events.clone();
        let core = pushed(cx, module);
        type_text(cx, &core, query);
        for key in keys {
            press(cx, key);
        }

        // The module answers the chosen action with the same rows in the other layout.
        assert_eq!(enter(cx, &core, &events), "r2", "{case}");
        assert!(exists(cx, drawn), "{case}: the update switched the layout");
        assert!(!exists(cx, gone), "{case}");
        assert_eq!(field(cx), query, "{case}");
        // Still on r2 (the reply switches again, to the same layout).
        assert_eq!(enter(cx, &core, &events), "r2", "{case}");
        then(cx, &core, &events);
    }
}

fn label(cx: &mut TestAppContext, id: &'static str) -> Option<String> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window
            .try_find(id)
            .and_then(|e| e.label().map(str::to_string))
    })
    .unwrap()
}

/// A list shows the busy line while it is busy, and only then.
#[test]
fn a_list_shows_the_busy_line_while_busy() {
    type Push = fn() -> anyhow::Result<Vec<Effect>>;
    let cases: [(bool, Push); 2] = [(true, push_busy), (false, push_rows)];
    for (busy, push) in cases {
        let cx = &mut TestAppContext::single();
        pushed(cx, FakeModule::new(items(), push).with_view_events(nothing));
        assert_eq!(exists(cx, "view-busy"), busy, "busy: {busy}");
    }
}

fn push_busy() -> anyhow::Result<Vec<Effect>> {
    let mut view = list(ListLayout::Rows, Vec::new());
    view.busy = true;
    Ok(vec![Effect::PushView(View::List(view))])
}

// Rows (`Justified`) and Columns (`Masonry`): pictures placed by their aspect, no captions.

/// Rows `r0`.. titled "Row 0".., with `aspects` in order and no section.
fn pictures(aspects: &[Option<f32>]) -> Vec<ListRow> {
    let mut rows = rows(aspects.len());
    for (row, aspect) in rows.iter_mut().zip(aspects) {
        row.section = None;
        row.aspect = *aspect;
    }
    rows
}

fn push(layout: ListLayout, rows: Vec<ListRow>) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(layout, rows)))])
}

/// 8 rows, wide and tall in turn, in Rows.
fn push_justified() -> anyhow::Result<Vec<Effect>> {
    let aspects: Vec<Option<f32>> = (0..8)
        .map(|ix| Some(if ix % 2 == 0 { 1.5 } else { 0.75 }))
        .collect();
    push(ListLayout::Justified, pictures(&aspects))
}

/// A tall picture and two squares in 2 columns.
fn push_masonry() -> anyhow::Result<Vec<Effect>> {
    push(
        ListLayout::Masonry { columns: 2 },
        pictures(&[Some(0.5), Some(1.0), Some(1.0)]),
    )
}

fn push_empty_justified() -> anyhow::Result<Vec<Effect>> {
    push(ListLayout::Justified, Vec::new())
}

/// 60 squares in Rows: far more than the window shows.
fn push_many() -> anyhow::Result<Vec<Effect>> {
    push(ListLayout::Justified, pictures(&[Some(1.0); 60]))
}

/// Answers a chosen action with the same rows in Columns, at the current revision.
fn masonry_on_action(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    static REVISION: AtomicU64 = AtomicU64::new(0);
    match event {
        ViewEvent::QueryChanged { revision, .. } => {
            REVISION.store(revision, Ordering::SeqCst);
            Ok(vec![])
        }
        ViewEvent::ActionChosen { .. } => {
            let mut update = list(ListLayout::Masonry { columns: 2 }, rows(7));
            update.id = view.clone();
            update.revision = REVISION.load(Ordering::SeqCst);
            Ok(vec![Effect::UpdateView(View::List(update))])
        }
        _ => Ok(vec![]),
    }
}

type Rect = gpui_kit::Bounds<gpui_kit::Pixels>;

/// The bounds of the tiles in result order (the tile titled "Row N" is the N-th), after a
/// frame.
fn tiles_in_order(cx: &mut TestAppContext) -> Vec<Rect> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        let tiles = window.find_all_by_role(Role::ListItem);
        (0..tiles.len())
            .map(|ix| {
                let title = format!("Row {ix}");
                tiles
                    .iter()
                    .find(|t| t.label() == Some(title.as_str()))
                    .unwrap_or_else(|| panic!("no tile {title}"))
                    .bounds()
            })
            .collect()
    })
    .unwrap()
}

/// The bounds of the scrolled area the tiles are in.
fn tiles_area(cx: &mut TestAppContext) -> Rect {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.find("list-tiles").bounds()
    })
    .unwrap()
}

fn near(a: gpui_kit::Pixels, b: gpui_kit::Pixels) -> bool {
    (f32::from(a) - f32::from(b)).abs() <= 1.
}

fn footer(cx: &mut TestAppContext) -> String {
    label(cx, "footer-context").unwrap_or_default()
}

#[gpui_kit::test]
fn arrows_move_over_columns_geometry(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_masonry).with_view_events(nothing);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    tiles_in_order(cx);
    press(cx, "right");
    assert_eq!(enter(cx, &core, &events), "r1");
    press(cx, "down");
    assert_eq!(enter(cx, &core, &events), "r2");
    press(cx, "left");
    assert_eq!(enter(cx, &core, &events), "r0");
    // r1's centre is nearer the tall r0's than r2's is.
    press(cx, "right");
    assert_eq!(enter(cx, &core, &events), "r1");
    // No wrapping: Up at the top and Right at the last column stay.
    press(cx, "up");
    press(cx, "right");
    assert_eq!(enter(cx, &core, &events), "r1");
}

#[gpui_kit::test]
fn footer_shows_the_selected_title_in_rows(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_justified).with_view_events(nothing),
    );
    assert_eq!(footer(cx), "Row 0");
    press(cx, "right");
    assert_eq!(footer(cx), "Row 1");
}

/// With no picture to name, the footer names the screen, whose title may say why
/// it is empty ("Can't read this folder").
#[gpui_kit::test]
fn empty_rows_layout_footer_shows_the_view_title(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_empty_justified).with_view_events(nothing),
    );
    assert!(exists(cx, "list-tiles"));
    assert_eq!(footer(cx), "Search Files");
    for key in ["right", "left", "down", "up"] {
        press(cx, key);
    }
    assert_eq!(footer(cx), "Search Files");
}

/// Down past the window's bottom scrolls the selected tile into view.
#[gpui_kit::test]
fn moving_down_keeps_the_selected_tile_in_view(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_many).with_view_events(nothing);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    let area = tiles_area(cx);
    assert!(
        tiles_in_order(cx)[59].bottom() > area.bottom(),
        "the last tile starts out of view"
    );
    for _ in 0..12 {
        press(cx, "down");
        tiles_in_order(cx);
    }
    let selected = enter(cx, &core, &events);
    let ix: usize = selected[1..].parse().unwrap();
    assert!(ix > 20, "moved down: {selected}");
    let tile = tiles_in_order(cx)[ix];
    let area = tiles_area(cx);
    assert!(
        tile.top() >= area.top() && tile.bottom() <= area.bottom(),
        "{tile:?} in {area:?}"
    );
    // And back up to the first.
    for _ in 0..12 {
        press(cx, "up");
        tiles_in_order(cx);
    }
    let tile = tiles_in_order(cx)[0];
    assert!(tile.top() >= area.top(), "{tile:?} in {area:?}");
}

/// Answers a chosen action with the same pictures as [`push_masonry`], as a thumbnail
/// arriving does, at the current revision.
fn refresh_on_action(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    static REVISION: AtomicU64 = AtomicU64::new(0);
    match event {
        ViewEvent::QueryChanged { revision, .. } => {
            REVISION.store(revision, Ordering::SeqCst);
            Ok(vec![])
        }
        ViewEvent::ActionChosen { .. } => {
            let mut update = list(
                ListLayout::Masonry { columns: 2 },
                pictures(&[Some(0.5), Some(1.0), Some(1.0)]),
            );
            update.id = view.clone();
            update.revision = REVISION.load(Ordering::SeqCst);
            Ok(vec![Effect::UpdateView(View::List(update))])
        }
        _ => Ok(vec![]),
    }
}

/// A refresh of the rows does not make the arrows wait for the next frame.
#[gpui_kit::test]
fn arrows_move_right_after_a_refresh(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_masonry).with_view_events(refresh_on_action);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    tiles_in_order(cx);
    // The module answers with the same rows; no frame is drawn before the next key.
    assert_eq!(enter(cx, &core, &events), "r0");
    press(cx, "right");
    assert_eq!(enter(cx, &core, &events), "r1");
}

/// Answers a chosen action with the same 60 squares as [`push_many`], as a thumbnail arriving
/// does, at the current revision.
fn refresh_many_on_action(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    static REVISION: AtomicU64 = AtomicU64::new(0);
    match event {
        ViewEvent::QueryChanged { revision, .. } => {
            REVISION.store(revision, Ordering::SeqCst);
            Ok(vec![])
        }
        ViewEvent::ActionChosen { .. } => {
            let mut update = list(ListLayout::Justified, pictures(&[Some(1.0); 60]));
            update.id = view.clone();
            update.revision = REVISION.load(Ordering::SeqCst);
            Ok(vec![Effect::UpdateView(View::List(update))])
        }
        _ => Ok(vec![]),
    }
}

/// Scrolls the tiles by `dy` with the wheel (negative: down), then draws a frame.
fn wheel(cx: &mut TestAppContext, dy: f32) {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        use gpui_kit::InputEvent as _;
        let scroll = gpui_kit::ScrollEvent {
            position: window.find("list-tiles").bounds().center(),
            delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
                gpui_kit::px(0.),
                gpui_kit::px(dy),
            )),
            ..Default::default()
        };
        window.dispatch_event(scroll.to_platform_input(), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// A refresh with the same query stays where the user scrolled to; a new query shows the
/// first tile.
#[gpui_kit::test]
fn a_refresh_keeps_the_scroll_offset(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_many).with_view_events(refresh_many_on_action);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    let area = tiles_area(cx);
    wheel(cx, -600.);
    let scrolled = tiles_in_order(cx)[0].top();
    assert!(
        scrolled < area.top(),
        "the wheel scrolled down: {scrolled:?}"
    );

    // The selection (r0) is out of view; the refresh keeps the offset.
    assert_eq!(enter(cx, &core, &events), "r0");
    assert_eq!(tiles_in_order(cx)[0].top(), scrolled);

    // A new query selects the first tile, and shows it.
    type_text(cx, &core, "a");
    let first = tiles_in_order(cx)[0];
    assert!(first.top() >= area.top(), "{first:?} in {area:?}");
    assert_eq!(enter(cx, &core, &events), "r0");
}

/// A real 8x4 PNG, written once per test process.
fn png() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("tomakast-list-grid-{}.png", std::process::id()));
    if !path.exists() {
        image::RgbaImage::from_pixel(8, 4, image::Rgba([200, 80, 40, 255]))
            .save(&path)
            .unwrap();
    }
    path
}

fn bounds_of(cx: &mut TestAppContext, id: (&'static str, usize)) -> Option<Rect> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window
            .try_find(gpui_kit::ElementId::from(id))
            .map(|e| e.bounds())
    })
    .unwrap()
}

/// 30 squares in Rows.
fn push_thirty() -> anyhow::Result<Vec<Effect>> {
    push(ListLayout::Justified, pictures(&[Some(1.0); 30]))
}

/// Answers a chosen action with the same 30 rows, the first five now wide panoramas that
/// take a row each, as thumbnails arriving do.
fn widen_on_action(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    static REVISION: AtomicU64 = AtomicU64::new(0);
    match event {
        ViewEvent::QueryChanged { revision, .. } => {
            REVISION.store(revision, Ordering::SeqCst);
            Ok(vec![])
        }
        ViewEvent::ActionChosen { .. } => {
            let mut aspects = [Some(1.0); 30];
            aspects[..5].fill(Some(3.0));
            let mut update = list(ListLayout::Justified, pictures(&aspects));
            update.id = view.clone();
            update.revision = REVISION.load(Ordering::SeqCst);
            Ok(vec![Effect::UpdateView(View::List(update))])
        }
        _ => Ok(vec![]),
    }
}

/// A selected tile in view that a refresh moves out of view is followed.
#[gpui_kit::test]
fn a_refresh_follows_a_selected_tile_in_view(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_thirty).with_view_events(widen_on_action);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    let area = tiles_area(cx);
    tiles_in_order(cx);
    press(cx, "down");
    let selected = enter(cx, &core, &events);
    let ix: usize = selected[1..].parse().unwrap();
    let tiles = tiles_in_order(cx);
    let tile = tiles[ix];
    // The panoramas put it further below the first tile than the area is tall.
    assert!(
        tile.bottom() - tiles[0].top() > area.size.height,
        "{selected}: {tile:?} under {:?}",
        tiles[0]
    );
    assert!(
        tile.top() >= area.top() && tile.bottom() <= area.bottom(),
        "{tile:?} in {area:?}"
    );
}

/// Lets the selection's size change run to its end.
fn settle(cx: &mut TestAppContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
}

/// A wide (2:1) and a tall (1:2) thumbnail of files not downloaded, in a grid.
fn push_grid_in_cloud() -> anyhow::Result<Vec<Effect>> {
    let mut rows = pictures(&[Some(2.0), Some(0.5)]);
    for row in &mut rows {
        row.icon = Some(Icon::InCloud(Box::new(Icon::File(png()))));
    }
    push(ListLayout::Grid { columns: 3 }, rows)
}

/// In a grid the cloud mark is on the corner of the picture as drawn (fitted into its
/// square), not of the square, and inside the picture on every side.
#[gpui_kit::test]
fn a_grid_cloud_mark_sits_on_the_pictures_corner(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_grid_in_cloud).with_view_events(nothing),
    );
    settle(cx);
    let w = window(cx);
    let marks = cx
        .update_window(w, |_, window, cx| {
            window.render_frame(cx);
            window
                .find_all_by_label("Not downloaded")
                .iter()
                .map(|m| m.bounds())
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(marks.len(), 2, "one mark each: {marks:?}");
    for (ix, aspect) in [(0, 2.0f32), (1, 0.5)] {
        let square = bounds_of(cx, ("tile-image", ix)).expect("the image");
        let side = square.size.width;
        let (pw, ph) = match aspect >= 1. {
            true => (side, side / aspect),
            false => (side * aspect, side),
        };
        let drawn = gpui_kit::Bounds::centered_at(square.center(), gpui_kit::size(pw, ph));
        let mark = marks
            .iter()
            .copied()
            .find(|m| square.contains(&m.center()))
            .expect("the mark on this picture");
        assert!(
            mark.left() >= drawn.left() - gpui_kit::px(1.)
                && mark.top() >= drawn.top() - gpui_kit::px(1.),
            "{aspect}: {mark:?} in {drawn:?}"
        );
        assert!(
            near(mark.right(), drawn.right()),
            "{aspect}: {mark:?} in {drawn:?}"
        );
        assert!(
            near(mark.bottom(), drawn.bottom()),
            "{aspect}: {mark:?} in {drawn:?}"
        );
    }
}

/// A type icon (not a thumbnail) of a file not downloaded, as the only row of `layout`.
fn push_icon_in_cloud(layout: ListLayout) -> anyhow::Result<Vec<Effect>> {
    let mut rows = pictures(&[None]);
    rows[0].icon = Some(Icon::InCloud(Box::new(Icon::Named("file-text".into()))));
    push(layout, rows)
}

fn push_list_icon_in_cloud() -> anyhow::Result<Vec<Effect>> {
    push_icon_in_cloud(ListLayout::Rows)
}

/// The type icon of a list row's file not downloaded from iCloud carries the one "Not
/// downloaded" mark.
#[gpui_kit::test]
fn a_list_row_of_a_file_not_downloaded_has_the_cloud_mark(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_list_icon_in_cloud).with_view_events(nothing),
    );
    let w = window(cx);
    let marks = cx
        .update_window(w, |_, window, cx| {
            window.render_frame(cx);
            // The file's type icon, not a thumbnail.
            window.find_by_label("file-text");
            window.find_all_by_label("Not downloaded").len()
        })
        .unwrap();
    assert_eq!(marks, 1, "one mark");
}
