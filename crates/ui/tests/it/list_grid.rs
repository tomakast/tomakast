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
use tomakast_core::testing::{FakeModule, wait_event};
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

fn labels_by_role(cx: &mut TestAppContext, role: Role) -> Vec<String> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(role)
            .iter()
            .filter_map(|e| e.label().map(str::to_string))
            .collect()
    })
    .unwrap()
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
fn grid_list_draws_tiles_without_sections_or_detail(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_grid).with_view_events(nothing),
    );
    assert!(exists(cx, "list-grid"), "the rows are drawn as a grid");
    let tiles = labels_by_role(cx, Role::ListItem);
    assert_eq!(tiles.len(), 7);
    assert_eq!(tiles[0], "Row 0");
    assert!(labels_by_role(cx, Role::Heading).is_empty(), "no sections");
    assert!(!exists(cx, "list-detail"), "no detail pane");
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

#[gpui_kit::test]
fn switching_layout_keeps_query_and_selection(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_rows).with_view_events(switch_on_action);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    type_text(cx, &core, "ab");
    press(cx, "down");
    press(cx, "down");

    // The module answers the chosen action with the same view as a grid.
    assert_eq!(enter(cx, &core, &events), "r2");
    assert!(exists(cx, "list-grid"), "the update switched the layout");
    assert_eq!(field(cx), "ab");
    assert!(!exists(cx, "list-detail"));

    // Still on r2 (the reply switches again, to the same grid).
    assert_eq!(enter(cx, &core, &events), "r2");
    // Right now moves the selection, not the caret.
    press(cx, "right");
    assert_eq!(enter(cx, &core, &events), "r3");
    assert_eq!(field(cx), "ab");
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

/// Rows with a layout toggle on Ctrl+G, the list naming it as its footer action.
fn push_with_footer_action() -> anyhow::Result<Vec<Effect>> {
    let mut rows = rows(3);
    for row in &mut rows {
        row.actions.push(Action {
            id: "toggle".into(),
            title: "Show as Grid".into(),
            shortcut: Some("ctrl+g".into()),
        });
    }
    let mut view = list(ListLayout::Rows, rows);
    view.footer_action = Some("toggle".into());
    Ok(vec![Effect::PushView(View::List(view))])
}

#[gpui_kit::test]
fn footer_shows_the_lists_footer_action_with_its_keys(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_with_footer_action).with_view_events(nothing),
    );
    assert_eq!(label(cx, "footer-primary").as_deref(), Some("⏎ Open"));
    // The module's Ctrl is Control on macOS too (Cmd is its Super).
    let keys = if cfg!(target_os = "macos") {
        "⌃+G"
    } else {
        "Ctrl+G"
    };
    assert_eq!(
        label(cx, "footer-extra").as_deref(),
        Some(format!("{keys} Show as Grid").as_str())
    );
    assert!(label(cx, "footer-actions").is_some());
}

#[gpui_kit::test]
fn a_list_without_a_footer_action_shows_none(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_rows).with_view_events(nothing),
    );
    assert!(label(cx, "footer-primary").is_some());
    assert_eq!(label(cx, "footer-extra"), None);
}

/// The bounds of the tiles, in order.
fn tile_bounds(cx: &mut TestAppContext) -> Vec<gpui_kit::Bounds<gpui_kit::Pixels>> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::ListItem)
            .iter()
            .map(|e| e.bounds())
            .collect()
    })
    .unwrap()
}

/// A short last row (7 tiles in rows of 3: the last has one) lays its tiles out as the
/// full rows do: same width, same columns, nothing shifted.
#[gpui_kit::test]
fn a_short_last_row_keeps_the_columns(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_grid).with_view_events(nothing),
    );
    let tiles = tile_bounds(cx);
    assert_eq!(tiles.len(), 7);
    assert_eq!(tiles[6].origin.x, tiles[0].origin.x);
    assert_eq!(tiles[6].size.width, tiles[0].size.width);
}

fn push_busy() -> anyhow::Result<Vec<Effect>> {
    let mut view = list(ListLayout::Rows, Vec::new());
    view.busy = true;
    Ok(vec![Effect::PushView(View::List(view))])
}

#[gpui_kit::test]
fn a_busy_list_shows_the_busy_line(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_busy).with_view_events(nothing),
    );
    assert!(exists(cx, "view-busy"), "the busy line under the header");
}

#[gpui_kit::test]
fn a_list_that_is_not_busy_shows_no_busy_line(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_rows).with_view_events(nothing),
    );
    assert!(!exists(cx, "view-busy"));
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

/// One wide picture of a file not downloaded.
fn push_in_cloud() -> anyhow::Result<Vec<Effect>> {
    let mut rows = pictures(&[Some(2.0)]);
    rows[0].icon = Some(Icon::InCloud(Box::new(Icon::File(
        "/nonexistent/tomakast-test.png".into(),
    ))));
    push(ListLayout::Justified, rows)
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
fn rows_view_fills_the_width(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_justified).with_view_events(nothing),
    );
    let area = tiles_area(cx);
    // The selected tile is drawn larger: select one in the second row, and let tile 0
    // shrink back.
    press(cx, "down");
    settle(cx);
    let tiles = tiles_in_order(cx);
    assert_eq!(tiles.len(), 8);
    let first: Vec<&Rect> = tiles
        .iter()
        .filter(|t| t.origin.y == tiles[0].origin.y)
        .collect();
    assert!(first.len() > 1 && first.len() < 8, "{tiles:?}");
    // The row spans the area within its padding, the same on both sides.
    let pad = first[0].left() - area.left();
    assert!(f32::from(pad) >= 0., "{first:?} in {area:?}");
    let last = first[first.len() - 1];
    assert!(
        near(area.right() - last.right(), pad),
        "{first:?} in {area:?}"
    );
    for (ix, t) in first.iter().enumerate() {
        assert!(near(t.size.height, first[0].size.height), "{first:?}");
        // Each picture keeps its aspect.
        let aspect = if ix % 2 == 0 { 1.5 } else { 0.75 };
        let h = f32::from(t.size.height);
        assert!((f32::from(t.size.width) / h - aspect).abs() < 0.02, "{t:?}");
    }
    // A full row is at least the target height.
    assert!(f32::from(first[0].size.height) >= 119., "{first:?}");
}

#[gpui_kit::test]
fn columns_view_puts_the_next_tile_in_the_shorter_column(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_masonry).with_view_events(nothing),
    );
    let tiles = tiles_in_order(cx);
    assert_eq!(tiles.len(), 3);
    assert!(near(tiles[1].left(), tiles[2].left()), "{tiles:?}");
    assert!(tiles[0].left() < tiles[1].left(), "{tiles:?}");
    assert!(tiles[2].top() > tiles[1].bottom(), "{tiles:?}");
    // The tall picture is twice as tall as a square of its column's width (that of the
    // square beside it), and, selected, grown by as much on every side.
    let column = tiles[1].size.width;
    assert!(
        near(
            tiles[0].size.height,
            column * 2. + (tiles[0].size.width - column)
        ),
        "{tiles:?}"
    );
    assert!(near(tiles[1].size.height, tiles[1].size.width), "{tiles:?}");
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

/// Ruling R8: with no picture to name, the footer names the screen, whose title may say why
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

#[gpui_kit::test]
fn switching_layout_keeps_the_selection(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_grid).with_view_events(masonry_on_action);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    press(cx, "right");
    press(cx, "right");
    // The module answers the chosen action with the same rows in Columns.
    assert_eq!(enter(cx, &core, &events), "r2");
    assert!(exists(cx, "list-tiles"), "the update switched to Columns");
    assert!(!exists(cx, "list-grid"));
    assert_eq!(enter(cx, &core, &events), "r2");
    assert_eq!(footer(cx), "Row 2");
}

#[gpui_kit::test]
fn cloud_mark_sits_inside_a_wide_tile(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_in_cloud).with_view_events(nothing),
    );
    let tile = tiles_in_order(cx)[0];
    assert!(
        near(tile.size.width, tile.size.height * 2.),
        "a wide tile: {tile:?}"
    );
    let mark = one_cloud(cx);
    assert!(
        mark.left() >= tile.left() && mark.top() >= tile.top(),
        "{mark:?} in {tile:?}"
    );
    assert!(near(mark.right(), tile.right()), "{mark:?} in {tile:?}");
    assert!(near(mark.bottom(), tile.bottom()), "{mark:?} in {tile:?}");
    assert!(mark.size.width < tile.size.height, "{mark:?}");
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

/// The same PNG twice: as a type icon (no aspect), and as a thumbnail (aspect 2).
fn push_icon_and_thumbnail() -> anyhow::Result<Vec<Effect>> {
    let mut rows = pictures(&[None, Some(2.0)]);
    for row in &mut rows {
        row.icon = Some(Icon::File(png()));
    }
    push(ListLayout::Justified, rows)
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

/// A type icon is drawn at its size, centred on its tile; only a thumbnail fills the tile.
#[gpui_kit::test]
fn only_a_thumbnail_fills_its_tile(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_icon_and_thumbnail).with_view_events(nothing),
    );
    let tiles = tiles_in_order(cx);
    assert_eq!(
        bounds_of(cx, ("tile-picture", 0)),
        None,
        "no picture for an icon"
    );
    let icon = bounds_of(cx, ("tile-icon", 0)).expect("the icon, centred");
    assert!(near(icon.size.width, gpui_kit::px(64.)), "{icon:?}");
    assert!(near(icon.size.height, gpui_kit::px(64.)), "{icon:?}");
    assert!(
        near(icon.center().x, tiles[0].center().x),
        "{icon:?} in {:?}",
        tiles[0]
    );
    assert!(
        near(icon.center().y, tiles[0].center().y),
        "{icon:?} in {:?}",
        tiles[0]
    );

    assert_eq!(
        bounds_of(cx, ("tile-icon", 1)),
        None,
        "no icon for a thumbnail"
    );
    let picture = bounds_of(cx, ("tile-picture", 1)).expect("the thumbnail");
    assert!(near(picture.size.width, tiles[1].size.width), "{picture:?}");
    assert!(
        near(picture.size.height, tiles[1].size.height),
        "{picture:?}"
    );
    assert!(near(picture.origin.x, tiles[1].origin.x), "{picture:?}");
    assert!(near(picture.origin.y, tiles[1].origin.y), "{picture:?}");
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

/// How much larger the selected tile (Rows, Columns) or picture (Grid) is drawn.
const GROWN: f32 = 1.08;

/// `placed` grown by [`GROWN`] around its centre, within a point.
fn grown_from(drawn: Rect, placed: Rect) -> bool {
    near(drawn.size.width, placed.size.width * GROWN)
        && near(drawn.size.height, placed.size.height * GROWN)
        && near(drawn.center().x, placed.center().x)
        && near(drawn.center().y, placed.center().y)
}

#[gpui_kit::test]
fn the_selected_tile_is_drawn_larger_in_rows(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_justified).with_view_events(nothing),
    );
    tiles_area(cx);
    let before = tiles_in_order(cx);
    press(cx, "right");
    // The sizes change over a moment, from where they were.
    let start = tiles_in_order(cx);
    assert_eq!(start[0], before[0], "tile 0 starts grown");
    assert_eq!(start[1], before[1], "tile 1 starts as placed");
    settle(cx);
    let after = tiles_in_order(cx);
    // Tile 0 was selected, then tile 1: each is drawn grown when selected, as placed when not.
    assert!(
        grown_from(before[0], after[0]),
        "{:?} from {:?}",
        before[0],
        after[0]
    );
    assert!(
        grown_from(after[1], before[1]),
        "{:?} from {:?}",
        after[1],
        before[1]
    );
    assert_eq!(before[2], after[2], "the others stay as placed");
}

#[gpui_kit::test]
fn the_selected_picture_is_drawn_larger_in_the_grid(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_grid).with_view_events(nothing),
    );
    let tiles = tile_bounds(cx);
    let image = bounds_of(cx, ("tile-image", 1)).expect("tile 1's picture");
    assert!(near(image.size.width, gpui_kit::px(64.)), "{image:?}");
    press(cx, "right");
    let start = bounds_of(cx, ("tile-image", 1)).expect("tile 1's picture");
    assert_eq!(start, image, "it starts at its size");
    settle(cx);
    let grown = bounds_of(cx, ("tile-image", 1)).expect("tile 1's picture");
    assert!(grown_from(grown, image), "{grown:?} from {image:?}");
    // Nothing else moves.
    assert_eq!(tile_bounds(cx), tiles);
    let unselected = bounds_of(cx, ("tile-image", 0)).expect("tile 0's picture");
    assert!(
        near(unselected.size.width, gpui_kit::px(64.)),
        "{unselected:?}"
    );
}

/// The width tile `ix` is drawn at now, after a frame.
fn width_of(cx: &mut TestAppContext, ix: usize) -> f32 {
    f32::from(tiles_in_order(cx)[ix].size.width)
}

fn advance(cx: &mut TestAppContext, ms: u64) {
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(ms));
    cx.run_until_parked();
}

/// The size changes over 100 ms, and a move half-way turns each tile back from the size it
/// shows: none jumps.
#[gpui_kit::test]
fn the_selection_grows_smoothly_and_turns_back_without_a_jump(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_justified).with_view_events(nothing),
    );
    tiles_area(cx);
    let grown = width_of(cx, 0);
    press(cx, "right");
    settle(cx);
    let placed = width_of(cx, 0);
    assert!(grown > placed + 10., "{grown} vs {placed}");

    // Back to tile 0, then 20 ms in: it is on its way up, between its two sizes.
    press(cx, "left");
    width_of(cx, 0);
    advance(cx, 20);
    let mid = width_of(cx, 0);
    assert!(
        placed + 2. < mid && mid < grown - 2.,
        "{placed} < {mid} < {grown}"
    );

    // Right again, there: tile 0 starts shrinking from where it is, not from either end.
    press(cx, "right");
    let turned = width_of(cx, 0);
    assert!((turned - mid).abs() <= 1., "{turned} from {mid}");
    advance(cx, 20);
    let lower = width_of(cx, 0);
    assert!(
        lower < turned - 1. && lower > placed,
        "{placed} < {lower} < {turned}"
    );
    settle(cx);
    assert!((width_of(cx, 0) - placed).abs() <= 1.);
}

/// The gap and the ring around the selected picture, together, in points.
const RING_OUTSET: f32 =
    tomakast_ui::test_metrics::SELECTED_RING_GAP + tomakast_ui::test_metrics::SELECTED_RING_WIDTH;

/// `inner` grown by [`RING_OUTSET`] on every side, within a point.
fn ringed(ring: Rect, inner: Rect) -> bool {
    let out = gpui_kit::px(RING_OUTSET);
    near(ring.left(), inner.left() - out)
        && near(ring.top(), inner.top() - out)
        && near(ring.right(), inner.right() + out)
        && near(ring.bottom(), inner.bottom() + out)
}

#[gpui_kit::test]
fn the_selected_tile_has_a_ring_outside_a_gap(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_justified).with_view_events(nothing),
    );
    tiles_area(cx);
    let tiles = tiles_in_order(cx);
    let ring = bounds_of(cx, ("tile-ring", 0)).expect("a ring around the selected tile");
    assert!(ringed(ring, tiles[0]), "{ring:?} around {:?}", tiles[0]);
    assert_eq!(
        bounds_of(cx, ("tile-ring", 1)),
        None,
        "none around the others"
    );
    // It moves with the selection.
    press(cx, "right");
    settle(cx);
    let tiles = tiles_in_order(cx);
    assert_eq!(bounds_of(cx, ("tile-ring", 0)), None);
    let ring = bounds_of(cx, ("tile-ring", 1)).expect("a ring around tile 1");
    assert!(ringed(ring, tiles[1]), "{ring:?} around {:?}", tiles[1]);
}

/// A thumbnail and a type icon, both selectable, in a grid.
fn push_grid_icon_and_thumbnail() -> anyhow::Result<Vec<Effect>> {
    let mut rows = pictures(&[Some(1.0), None]);
    for row in &mut rows {
        row.icon = Some(Icon::File(png()));
    }
    push(ListLayout::Grid { columns: 3 }, rows)
}

#[gpui_kit::test]
fn a_grid_rings_a_selected_thumbnail_not_an_icon(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_grid_icon_and_thumbnail).with_view_events(nothing),
    );
    let image = bounds_of(cx, ("tile-image", 0)).expect("the thumbnail");
    let ring = bounds_of(cx, ("tile-ring", 0)).expect("a ring around the thumbnail");
    // Around the square picture (aspect 1), which fills its grown square.
    assert!(ringed(ring, image), "{ring:?} around {image:?}");
    press(cx, "right");
    settle(cx);
    assert_eq!(bounds_of(cx, ("tile-ring", 0)), None);
    assert_eq!(bounds_of(cx, ("tile-ring", 1)), None, "an icon has no ring");
}

/// Three wide pictures: the first two fill a row (about 356 pt each), the third is alone.
fn push_two_wide() -> anyhow::Result<Vec<Effect>> {
    push(ListLayout::Justified, pictures(&[Some(2.5); 3]))
}

/// The selected tile at a full row's edge grows no further than its ring has room for.
#[gpui_kit::test]
fn the_ring_of_an_edge_tile_stays_in_the_area(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_two_wide).with_view_events(nothing),
    );
    let area = tiles_area(cx);
    let tiles = tiles_in_order(cx);
    assert!(
        near(tiles[0].center().y, tiles[1].center().y),
        "one row: {tiles:?}"
    );
    let ring = bounds_of(cx, ("tile-ring", 0)).expect("the left tile's ring");
    assert!(ring.left() >= area.left(), "{ring:?} in {area:?}");
    assert!(ringed(ring, tiles[0]), "{ring:?} around {:?}", tiles[0]);
    press(cx, "right");
    settle(cx);
    let ring = bounds_of(cx, ("tile-ring", 1)).expect("the right tile's ring");
    assert!(ring.right() <= area.right(), "{ring:?} in {area:?}");
}

/// Mid-way the ring is around the tile as large as it is then; the tile shrinking back has
/// none.
#[gpui_kit::test]
fn the_ring_follows_the_growth(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_justified).with_view_events(nothing),
    );
    tiles_area(cx);
    let placed = tiles_in_order(cx)[1];
    press(cx, "right");
    tiles_in_order(cx);
    advance(cx, 20);
    let tile = tiles_in_order(cx)[1];
    assert!(
        tile.size.width > placed.size.width + gpui_kit::px(1.),
        "growing: {tile:?} from {placed:?}"
    );
    let ring = bounds_of(cx, ("tile-ring", 1)).expect("the ring");
    assert!(ringed(ring, tile), "{ring:?} around {tile:?}");
    assert_eq!(
        bounds_of(cx, ("tile-ring", 0)),
        None,
        "none on the shrinking tile"
    );
}

#[gpui_kit::test]
fn columns_ring_the_selected_tile(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_masonry).with_view_events(nothing),
    );
    let tiles = tiles_in_order(cx);
    let ring = bounds_of(cx, ("tile-ring", 0)).expect("the ring");
    assert!(ringed(ring, tiles[0]), "{ring:?} around {:?}", tiles[0]);
}

/// A wide (2:1) and a tall (1:2) thumbnail in a grid.
fn push_grid_wide_and_tall() -> anyhow::Result<Vec<Effect>> {
    let mut rows = pictures(&[Some(2.0), Some(0.5)]);
    for row in &mut rows {
        row.icon = Some(Icon::File(png()));
    }
    push(ListLayout::Grid { columns: 3 }, rows)
}

/// The ring of a grid thumbnail is around the picture as drawn, and clear of the caption.
#[gpui_kit::test]
fn a_grid_ring_fits_the_picture_and_clears_the_caption(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_grid_wide_and_tall).with_view_events(nothing),
    );
    let out = gpui_kit::px(RING_OUTSET);
    // 2:1: as wide as its square, half as tall, centred.
    let square = bounds_of(cx, ("tile-image", 0)).expect("the image");
    let ring = bounds_of(cx, ("tile-ring", 0)).expect("the ring");
    assert!(
        near(ring.size.width, square.size.width + out * 2.),
        "{ring:?} on {square:?}"
    );
    assert!(
        near(ring.size.height, square.size.height / 2. + out * 2.),
        "{ring:?} on {square:?}"
    );
    assert!(
        near(ring.center().y, square.center().y),
        "{ring:?} on {square:?}"
    );

    // 1:2: as tall as its square; the ring ends above the caption.
    press(cx, "right");
    settle(cx);
    let ring = bounds_of(cx, ("tile-ring", 1)).expect("the ring");
    let caption = bounds_of(cx, ("tile-caption", 1)).expect("the caption");
    assert!(ring.bottom() <= caption.top(), "{ring:?} over {caption:?}");
    let tile = tile_bounds(cx)[1];
    assert!(caption.bottom() <= tile.bottom(), "{caption:?} in {tile:?}");
}

/// Twelve type-icon tiles (no thumbnail) in Rows: several rows of squares.
fn push_icons() -> anyhow::Result<Vec<Effect>> {
    push(ListLayout::Justified, pictures(&[None; 12]))
}

/// The selected tile, grown over the tile above it, lies on its card: the opaque gap under
/// all of it (the tile is the card's child, so the card is painted first) and the ring.
#[gpui_kit::test]
fn the_selected_tile_lies_on_an_opaque_card(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_icons).with_view_events(nothing),
    );
    tiles_area(cx);
    press(cx, "down");
    settle(cx);
    let tiles = tiles_in_order(cx);
    let ix = (0..tiles.len())
        .find(|&ix| bounds_of(cx, ("tile-ring", ix)).is_some())
        .expect("a card");
    let above = (0..ix)
        .rev()
        .find(|&j| tiles[j].left() < tiles[ix].right() && tiles[ix].left() < tiles[j].right())
        .expect("a tile above");
    assert!(
        tiles[ix].top() < tiles[above].bottom(),
        "grown over the tile above: {:?} over {:?}",
        tiles[ix],
        tiles[above]
    );
    let card = bounds_of(cx, ("tile-ring", ix)).unwrap();
    assert!(ringed(card, tiles[ix]), "{card:?} around {:?}", tiles[ix]);
    let w = window(cx);
    let path = cx
        .update_window(w, |_, window, cx| {
            window.render_frame(cx);
            window
                .find(gpui_kit::ElementId::from(("tile", ix)))
                .path()
                .to_vec()
        })
        .unwrap();
    let on_card = gpui_kit::ElementId::from(("tile-ring", ix));
    assert!(path.contains(&on_card), "the tile on its card: {path:?}");
    // The others are not on a card.
    let path = cx
        .update_window(w, |_, window, _| {
            window
                .find(gpui_kit::ElementId::from(("tile", above)))
                .path()
                .to_vec()
        })
        .unwrap();
    assert!(
        !path
            .iter()
            .any(|id| format!("{id:?}").contains("tile-ring")),
        "{path:?}"
    );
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

/// The one cloud mark in the window, in its one style: the white cloud over its halo, eight
/// copies around it and one below, ten glyphs under one labelled element.
fn one_cloud(cx: &mut TestAppContext) -> Rect {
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
    assert_eq!(marks.len(), 1, "one mark: {marks:?}");
    for ix in 0..10 {
        assert!(
            bounds_of(cx, ("in-cloud-glyph", ix)).is_some(),
            "glyph {ix}"
        );
    }
    assert!(bounds_of(cx, ("in-cloud-glyph", 10)).is_none());
    marks[0]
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

fn push_grid_icon_in_cloud() -> anyhow::Result<Vec<Effect>> {
    push_icon_in_cloud(ListLayout::Grid { columns: 3 })
}

#[gpui_kit::test]
fn a_list_row_has_the_one_cloud_style_in_the_light_theme(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_list_icon_in_cloud).with_view_events(nothing),
    );
    let dark = cx.update(|cx| gpui_kit::component::ActiveTheme::theme(cx).mode.is_dark());
    assert!(!dark, "the light theme");
    let mark = one_cloud(cx);
    let w = window(cx);
    let icon = cx
        .update_window(w, |_, window, _| window.find_by_label("file-text").bounds())
        .unwrap();
    // A badge on the icon's corner.
    assert!(near(mark.right(), icon.right()), "{mark:?} on {icon:?}");
    assert!(near(mark.bottom(), icon.bottom()), "{mark:?} on {icon:?}");
}

#[gpui_kit::test]
fn a_grid_icon_has_the_one_cloud_style_on_its_squares_corner(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_grid_icon_in_cloud).with_view_events(nothing),
    );
    settle(cx);
    let mark = one_cloud(cx);
    let square = bounds_of(cx, ("tile-image", 0)).expect("the image");
    assert!(near(mark.right(), square.right()), "{mark:?} on {square:?}");
    assert!(
        near(mark.bottom(), square.bottom()),
        "{mark:?} on {square:?}"
    );
}
