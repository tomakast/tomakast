//! Headless tests of a list view's filter bar: its buttons between the header and the rows,
//! their menus, and the folder dialog of a `picks_folder` option.
//!
//! As in `list_grid.rs`, module calls run on real worker threads and the test thread hands
//! each reply to the controller, as the daemon does.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, BorrowAppContext as _, Bounds, Pixels, QuitMode, Role,
    TestAppContext, VisualTestContext,
};
use tomakast_core::index::Action;
use tomakast_core::store::Store;
use tomakast_core::testing::{FakeModule, wait_event};
use tomakast_core::{
    Core, Effect, FieldKind, FormField, FormView, Item, ItemId, ItemKind, ListLayout, ListRow,
    ListView, LocalNow, MenuOption, RankWeights, SearchMode, ToolbarButton, View, ViewEvent,
    ViewId,
};
use tomakast_ui::LauncherController;

/// The keys that submit a form.
const SUBMIT: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

/// The platform key `mod` stands for.
const MOD: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

fn items() -> Vec<Item> {
    vec![Item {
        id: ItemId::new("fake", "files"),
        title: "Files".into(),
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
    }]
}

/// Rows `r0`.. titled "Row 0".., each a square picture.
fn rows(count: usize) -> Vec<ListRow> {
    (0..count)
        .map(|ix| ListRow {
            id: format!("r{ix}"),
            section: None,
            title: format!("Row {ix}"),
            subtitle: None,
            icon: None,
            accessories: Vec::new(),
            detail_markdown: None,
            detail_fields: Vec::new(),
            aspect: Some(1.0),
            actions: vec![Action {
                id: "open".into(),
                title: "Open".into(),
                shortcut: None,
            }],
        })
        .collect()
}

fn option(id: &str, title: &str) -> MenuOption {
    MenuOption {
        id: id.into(),
        title: title.into(),
        subtitle: None,
        icon: None,
        keywords: Vec::new(),
        picks_folder: false,
        keeps_open: false,
        checked: false,
    }
}

/// A bar as the files screen sends it: Where, Kind (set to PDF), Date, Size and Sort on
/// `mod+1` … `mod+5`.
fn bar() -> Vec<ToolbarButton> {
    let button = |id: &str, label: &str, key: u8, options: Vec<MenuOption>, active| ToolbarButton {
        id: id.into(),
        label: label.into(),
        icon: None,
        shortcut: Some(format!("mod+{key}")),
        selected: options.first().map(|o| o.id.clone()),
        options,
        active,
    };
    vec![
        button(
            "filter-where",
            "Everywhere",
            1,
            vec![
                option("where:everywhere", "Everywhere"),
                option("where:home", "Home folder"),
                MenuOption {
                    picks_folder: true,
                    ..option("where:choose", "Choose Folder…")
                },
            ],
            false,
        ),
        button(
            "filter-kind",
            "PDF",
            2,
            vec![
                option("kind:any", "Any"),
                option("kind:folder", "Folder"),
                option("kind:pdf", "PDF"),
            ],
            true,
        ),
        button(
            "filter-date",
            "Any time",
            3,
            vec![
                option("date:any", "Any time"),
                option("date:today", "Today"),
                option("date:custom", "Custom range…"),
            ],
            false,
        ),
        button(
            "filter-size",
            "Any size",
            4,
            vec![option("size:any", "Any size")],
            false,
        ),
        button(
            "sort",
            "Relevance",
            5,
            vec![
                option("sort:relevance", "Relevance"),
                option("sort:name", "Name"),
            ],
            false,
        ),
    ]
}

fn list(layout: ListLayout, filters: Vec<ToolbarButton>) -> ListView {
    ListView {
        id: ViewId("fake/files".into()),
        title: "Search Files".into(),
        placeholder: "Search…".into(),
        search: SearchMode::Module,
        query: String::new(),
        revision: 0,
        rows: rows(6),
        show_detail: false,
        layout,
        footer_action: None,
        busy: false,
        filters,
    }
}

fn push_filtered() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(
        ListLayout::Rows,
        bar(),
    )))])
}

fn push_plain() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(
        ListLayout::Rows,
        Vec::new(),
    )))])
}

fn push_filtered_pictures() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(
        ListLayout::Justified,
        bar(),
    )))])
}

/// The bar with a folder name far longer than the row as the Where button's label.
fn push_long_where() -> anyhow::Result<Vec<Effect>> {
    let mut view = list(ListLayout::Rows, bar());
    view.filters[0].label = "A folder with a name far longer than the bar ".repeat(4);
    Ok(vec![Effect::PushView(View::List(view))])
}

fn nothing(_: &ViewId, _: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![])
}

/// Answers every chosen action with the same rows at the current revision: a refresh after
/// a row action, and the list after a filter choice.
fn refresh_on_action(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    static REVISION: AtomicU64 = AtomicU64::new(0);
    match event {
        ViewEvent::QueryChanged { revision, .. } => {
            REVISION.store(revision, Ordering::SeqCst);
            Ok(vec![])
        }
        // Custom range… pushes its form, as the files screen does.
        ViewEvent::ActionChosen { row_id, .. } if row_id == "date:custom" => {
            Ok(vec![Effect::PushView(View::Form(FormView {
                id: ViewId("fake/date-range".into()),
                title: "Date range".into(),
                fields: vec![FormField {
                    id: "from".into(),
                    label: "From".into(),
                    kind: FieldKind::Date { value: None },
                    error: None,
                }],
                submit_title: "Apply".into(),
            }))])
        }
        ViewEvent::ActionChosen { .. } => {
            let mut update = list(ListLayout::Rows, bar());
            update.id = view.clone();
            update.revision = REVISION.load(Ordering::SeqCst);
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

/// Presses `mod` with `key`.
fn press_mod(cx: &mut TestAppContext, key: &str) {
    press(cx, &format!("{MOD}-{key}"));
}

/// Types `text` into the focused field (the menu's filter), one character at a time.
fn type_text(cx: &mut TestAppContext, text: &str) {
    let w = window(cx);
    for ch in text.chars() {
        cx.update_window(w, |_, window, cx| window.input(&ch.to_string(), cx))
            .unwrap();
        cx.run_until_parked();
    }
}

fn click(cx: &mut TestAppContext, id: (&'static str, usize)) {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx)
    })
    .unwrap();
    cx.run_until_parked();
}

fn exists(cx: &mut TestAppContext, id: &'static str) -> bool {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

fn bounds(cx: &mut TestAppContext, id: &'static str) -> Bounds<Pixels> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).bounds()
    })
    .unwrap()
}

fn bounds_at(cx: &mut TestAppContext, id: (&'static str, usize)) -> Bounds<Pixels> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).bounds()
    })
    .unwrap()
}

fn button(cx: &mut TestAppContext, ix: usize) -> gpui_kit::test::ElementSnapshot {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.find(("toolbar-button", ix))
    })
    .unwrap()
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

/// The titles of the open menu's rows, as shown.
fn menu_rows(cx: &mut TestAppContext) -> Vec<String> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        (0..)
            .map_while(|i| window.try_find(("action", i as usize)))
            .map(|e| e.label().unwrap_or_default().to_string())
            .collect()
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

type Events = std::sync::Arc<Mutex<Vec<(ViewId, ViewEvent)>>>;

/// The `ActionChosen` events the module saw, in order.
fn chosen(events: &Events) -> Vec<ViewEvent> {
    events
        .lock()
        .unwrap()
        .iter()
        .map(|(_, e)| e.clone())
        .filter(|e| matches!(e, ViewEvent::ActionChosen { .. }))
        .collect()
}

fn action_chosen(row_id: &str, action_id: &str) -> ViewEvent {
    ViewEvent::ActionChosen {
        row_id: row_id.into(),
        action_id: action_id.into(),
    }
}

/// Presses Enter on the list and returns the row id of the `ActionChosen` it sent.
fn enter(cx: &mut TestAppContext, core: &Rc<RefCell<Core>>, events: &Events) -> String {
    press(cx, "enter");
    deliver(cx, core);
    let Some(ViewEvent::ActionChosen { row_id, .. }) = chosen(events).pop() else {
        panic!("no ActionChosen");
    };
    row_id
}

#[gpui_kit::test]
fn bar_drawn_only_when_filters_present(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_filtered).with_view_events(nothing),
    );
    assert!(exists(cx, "filter-bar"));
    let header = bounds(cx, "view-header");
    let bar = bounds(cx, "filter-bar");
    let first = bounds_at(cx, ("row", 0));
    assert!(bar.top() >= header.bottom(), "{bar:?} under {header:?}");
    assert!(bar.bottom() <= first.top(), "{bar:?} over {first:?}");
}

#[gpui_kit::test]
fn a_list_without_filters_has_no_bar(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_plain).with_view_events(nothing),
    );
    assert!(!exists(cx, "filter-bar"));
}

#[gpui_kit::test]
fn mod_digit_opens_the_nth_menu(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_filtered).with_view_events(nothing),
    );
    let kind = button(cx, 1).bounds();
    press_mod(cx, "2");
    assert_eq!(menu_rows(cx), ["Any", "Folder", "PDF"]);
    let menu = bounds(cx, "action-panel");
    assert!(
        menu.top() >= kind.bottom() && menu.top() - kind.bottom() < Pixels::from(16.),
        "menu {menu:?} under {kind:?}"
    );
    // Another digit opens its own menu in place of this one.
    press_mod(cx, "5");
    assert_eq!(menu_rows(cx), ["Relevance", "Name"]);
    // Esc closes the menu only.
    press(cx, "escape");
    assert!(!exists(cx, "action-panel"));
    assert!(exists(cx, "filter-bar"), "the list is still there");
}

#[gpui_kit::test]
fn choosing_an_option_sends_action_chosen_with_option_and_button_ids(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_filtered).with_view_events(nothing);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    press_mod(cx, "2");
    type_text(cx, "fold");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(
        chosen(&events),
        [action_chosen("kind:folder", "filter-kind")]
    );
    assert!(!exists(cx, "action-panel"), "choosing closes the menu");
    // By the mouse.
    click(cx, ("toolbar-button", 0));
    click(cx, ("action", 1));
    deliver(cx, &core);
    assert_eq!(
        chosen(&events).last(),
        Some(&action_chosen("where:home", "filter-where"))
    );
}

#[gpui_kit::test]
fn active_button_is_tinted(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_filtered).with_view_events(nothing),
    );
    assert_eq!(button(cx, 1).selected(), Some(true), "Kind is set");
    for ix in [0, 2, 3, 4] {
        assert_ne!(button(cx, ix).selected(), Some(true), "button {ix}");
    }
}

#[gpui_kit::test]
fn picks_folder_option_prompts_for_paths(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_filtered).with_view_events(nothing);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    press_mod(cx, "1");
    type_text(cx, "choose");
    press(cx, "enter");
    assert!(cx.did_prompt_for_paths());
    assert!(chosen(&events).is_empty(), "nothing sent before a folder");
    let folder = PathBuf::from("/srv/photos");
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        Some(vec![folder.clone()])
    });
    cx.run_until_parked();
    deliver(cx, &core);
    assert_eq!(
        chosen(&events),
        [action_chosen("/srv/photos", "filter-where")]
    );

    // While a dialog is up, Choose Folder… opens no second one.
    click(cx, ("toolbar-button", 0));
    click(cx, ("action", 2));
    click(cx, ("toolbar-button", 0));
    click(cx, ("action", 2));
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_paths(), "one dialog at a time");

    // Cancel sends nothing.
    click(cx, ("toolbar-button", 0));
    click(cx, ("action", 2));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert_eq!(chosen(&events).len(), 1);
    assert!(exists(cx, "filter-bar"), "the list is still there");
}

/// The launcher hides when it loses the keyboard, but not to its own folder dialog.
#[gpui_kit::test]
fn the_launcher_stays_up_while_the_folder_dialog_is_open(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_filtered).with_view_events(nothing),
    );
    let w = window(cx);
    // The test platform does not activate new windows; do what the compositor does.
    cx.update_window(w, |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    press_mod(cx, "1");
    type_text(cx, "choose");
    press(cx, "enter");
    assert!(cx.did_prompt_for_paths());
    // The dialog takes the keyboard. Hiding would reach the test platform's `hide`, which
    // panics.
    VisualTestContext::from_window(w, cx).deactivate_window();
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.windows()).len(), 1);
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert!(exists(cx, "filter-bar"), "the list is still there");
}

#[gpui_kit::test]
fn bar_buttons_are_labelled_for_accessibility(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_filtered).with_view_events(nothing),
    );
    assert!(labels_by_role(cx, Role::Toolbar).contains(&"Filters".to_string()));
    let buttons = labels_by_role(cx, Role::Button);
    for label in [
        "Where: Everywhere",
        "Kind: PDF",
        "Date: Any time",
        "Size: Any size",
        "Sort: Relevance",
    ] {
        assert!(buttons.iter().any(|b| b == label), "{label} in {buttons:?}");
    }
}

#[gpui_kit::test]
fn bar_stays_above_tiles_in_rows_layout(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_filtered_pictures).with_view_events(nothing),
    );
    let header = bounds(cx, "view-header");
    let bar = bounds(cx, "filter-bar");
    let tiles = bounds(cx, "list-tiles");
    assert!(bar.top() >= header.bottom(), "{bar:?} under {header:?}");
    assert!(bar.bottom() <= tiles.top(), "{bar:?} over {tiles:?}");
}

/// Answers every chosen action with the same rows, the Where button labelled with the last
/// filter chosen: a filter choice changes the bar, a row action does not.
fn label_last_choice(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let ViewEvent::ActionChosen { row_id, action_id } = event else {
        return Ok(vec![]);
    };
    let mut last = LAST.lock().unwrap();
    if action_id.starts_with("filter-") {
        *last = row_id;
    }
    let mut update = list(ListLayout::Rows, bar());
    if !last.is_empty() {
        update.filters[0].label = last.clone();
    }
    update.id = view.clone();
    Ok(vec![Effect::UpdateView(View::List(update))])
}

/// Ruling R7: a filter choice shows the new list from its first row; an ordinary refresh
/// keeps the selected row.
#[gpui_kit::test]
fn choosing_a_filter_resets_the_selection_to_the_first_row(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_filtered).with_view_events(label_last_choice);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    press(cx, "down");
    press(cx, "down");
    // The module answers the row action with a refresh: the selection stays.
    assert_eq!(enter(cx, &core, &events), "r2");
    assert_eq!(enter(cx, &core, &events), "r2");

    press_mod(cx, "2");
    type_text(cx, "fold");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(enter(cx, &core, &events), "r0", "after a menu choice");

    press(cx, "down");
    press_mod(cx, "1");
    type_text(cx, "choose");
    press(cx, "enter");
    cx.simulate_path_prompt_response(|_| Some(vec![PathBuf::from("/srv/photos")]));
    cx.run_until_parked();
    deliver(cx, &core);
    assert_eq!(enter(cx, &core, &events), "r0", "after a folder");
}

/// The widths of the Kind, Date, Size and Sort buttons of a list pushed by `push`, whether
/// Sort is in the bar, and the width of Where.
fn other_widths(push: fn() -> anyhow::Result<Vec<Effect>>) -> (Vec<Pixels>, bool, Pixels) {
    let cx = &mut TestAppContext::single();
    pushed(cx, FakeModule::new(items(), push).with_view_events(nothing));
    let bar = bounds(cx, "filter-bar");
    let sort = button(cx, 4).bounds();
    let widths = (1..5)
        .map(|ix| button(cx, ix).bounds().size.width)
        .collect();
    let place = button(cx, 0).bounds().size.width;
    (widths, sort.right() <= bar.right(), place)
}

/// A long folder name is cut short: the other buttons keep their size, and Sort stays in the
/// bar.
#[test]
fn a_long_label_is_cut_short_and_the_others_keep_their_size() {
    let (short, _, _) = other_widths(push_filtered);
    let (long, sort_inside, place) = other_widths(push_long_where);
    assert!(sort_inside, "Sort stays in the bar");
    assert!(place <= Pixels::from(240.), "Where is cut short: {place:?}");
    assert_eq!(long, short);
}

/// Backing out of a custom range's form changes no filter: the selection stays at the next
/// refresh.
#[gpui_kit::test]
fn backing_out_of_a_range_form_keeps_the_selection(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_filtered).with_view_events(refresh_on_action);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    press(cx, "down");
    press(cx, "down");
    press_mod(cx, "3");
    type_text(cx, "custom");
    press(cx, "enter");
    deliver(cx, &core);
    assert!(!exists(cx, "filter-bar"), "the form is on top");
    press(cx, "escape");
    // The module's answer to the form's `Closed`.
    deliver(cx, &core);
    assert!(exists(cx, "filter-bar"), "back on the list");
    // The row action's reply is an ordinary refresh.
    assert_eq!(enter(cx, &core, &events), "r2");
    assert_eq!(enter(cx, &core, &events), "r2");
}

/// The list a module with a Kind filter sends: before the filter is set, the rows in order
/// and Kind at Any; after, Kind at Folder and the rows the other way round, as a new result
/// would be.
fn kind_list(filtered: bool) -> ListView {
    let mut view = list(ListLayout::Rows, bar());
    if filtered {
        view.filters[1].label = "Folder".into();
        view.filters[1].selected = Some("kind:folder".into());
        view.rows.reverse();
    }
    view
}

/// The module state of [`a_stale_update_does_not_use_up_the_reset`].
static KIND_SET: AtomicBool = AtomicBool::new(false);

fn kind_on_event(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::ActionChosen { action_id, .. } = event else {
        return Ok(vec![]);
    };
    if action_id == "filter-kind" {
        KIND_SET.store(true, Ordering::SeqCst);
    }
    let mut update = kind_list(KIND_SET.load(Ordering::SeqCst));
    update.id = view.clone();
    Ok(vec![Effect::UpdateView(View::List(update))])
}

/// A refresh of its own (a walk's progress, a thumbnail), with the filters as they are.
fn kind_on_wake(_: u64) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::UpdateView(View::List(kind_list(
        KIND_SET.load(Ordering::SeqCst),
    )))])
}

fn wake(ctx: &std::sync::Arc<Mutex<Option<tomakast_core::ModuleContext>>>, token: u64) {
    ctx.lock()
        .unwrap()
        .as_ref()
        .expect("the module started")
        .wake(token);
}

/// A refresh built before a filter choice, landing after it, keeps the selection; the
/// list of the new filter then shows from its first row.
#[gpui_kit::test]
fn a_stale_update_does_not_use_up_the_reset(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_filtered)
        .with_view_events(kind_on_event)
        .with_on_wake(kind_on_wake);
    let (events, ctx) = (module.view_events.clone(), module.ctx.clone());
    let core = pushed(cx, module);
    press(cx, "down");
    press(cx, "down");
    // The module's refresh is under way when the user chooses: it lands first.
    wake(&ctx, 1);
    press_mod(cx, "2");
    type_text(cx, "fold");
    press(cx, "enter");
    deliver(cx, &core);
    deliver(cx, &core);
    assert_eq!(enter(cx, &core, &events), "r5", "the new list's first row");
}

/// The module state of [`a_refresh_under_a_range_form_does_not_use_up_the_reset`].
static RANGE_SET: AtomicBool = AtomicBool::new(false);

fn range_list(set: bool) -> ListView {
    let mut view = list(ListLayout::Rows, bar());
    if set {
        view.filters[2].label = "From 1 Mar".into();
        view.filters[2].selected = Some("date:custom".into());
        view.rows.reverse();
    }
    view
}

/// Custom range… pushes a form; its submit pops it and sets the range, whose list comes
/// with the next wake, as the files screen does.
fn range_on_event(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    match event {
        ViewEvent::ActionChosen { row_id, .. } if row_id == "date:custom" => {
            Ok(vec![Effect::PushView(View::Form(FormView {
                id: ViewId("fake/date-range".into()),
                title: "Date range".into(),
                fields: vec![FormField {
                    id: "from".into(),
                    label: "From".into(),
                    kind: FieldKind::Date { value: None },
                    error: None,
                }],
                submit_title: "Apply".into(),
            }))])
        }
        ViewEvent::FormSubmitted { .. } => {
            RANGE_SET.store(true, Ordering::SeqCst);
            Ok(vec![Effect::PopView])
        }
        ViewEvent::ActionChosen { .. } => {
            let mut update = range_list(RANGE_SET.load(Ordering::SeqCst));
            update.id = view.clone();
            Ok(vec![Effect::UpdateView(View::List(update))])
        }
        _ => Ok(vec![]),
    }
}

fn range_on_wake(_: u64) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::UpdateView(View::List(range_list(
        RANGE_SET.load(Ordering::SeqCst),
    )))])
}

/// While a range form is up, the list under it may be refreshed (a walk's progress): that
/// keeps the selection, and the list of the range then shows from its first row.
#[gpui_kit::test]
fn a_refresh_under_a_range_form_does_not_use_up_the_reset(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_filtered)
        .with_view_events(range_on_event)
        .with_on_wake(range_on_wake);
    let (events, ctx) = (module.view_events.clone(), module.ctx.clone());
    let core = pushed(cx, module);
    press(cx, "down");
    press(cx, "down");
    press_mod(cx, "3");
    type_text(cx, "custom");
    press(cx, "enter");
    deliver(cx, &core);
    assert!(!exists(cx, "filter-bar"), "the form is on top");
    wake(&ctx, 1);
    deliver(cx, &core);
    press(cx, SUBMIT);
    deliver(cx, &core);
    // The module's answer to the form's `Closed`.
    deliver(cx, &core);
    assert!(exists(cx, "filter-bar"), "the form went");
    wake(&ctx, 2);
    deliver(cx, &core);
    assert_eq!(enter(cx, &core, &events), "r5", "the range's first row");
}

/// The module state of [`choosing_the_date_switch_keeps_the_menu_open`]: Created chosen, and
/// the range chosen.
static CREATED: AtomicBool = AtomicBool::new(false);
static RANGE: Mutex<String> = Mutex::new(String::new());

/// The bar with a Modified/Created switch at the top of the Date menu: the range is the
/// option selected, the switch's current side checked.
fn switch_list() -> ListView {
    let mut view = list(ListLayout::Rows, bar());
    let created = CREATED.load(Ordering::SeqCst);
    let switch = |id: &str, title: &str, on: bool| MenuOption {
        keeps_open: true,
        checked: on,
        ..option(id, title)
    };
    let date = &mut view.filters[2];
    date.options.splice(
        0..0,
        [
            switch("date:modified", "Modified", !created),
            switch("date:created", "Created", created),
        ],
    );
    date.options.insert(3, option("date:7", "Last 7 days"));
    let range = RANGE.lock().unwrap().clone();
    let (id, title) = match range.as_str() {
        "date:7" => ("date:7", "Last 7 days"),
        _ => ("date:any", "Any time"),
    };
    date.selected = Some(id.into());
    date.label = if created {
        format!("Created: {title}")
    } else {
        title.to_string()
    };
    view
}

fn push_switch() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(switch_list()))])
}

fn switch_on_event(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::ActionChosen { row_id, .. } = event else {
        return Ok(vec![]);
    };
    match row_id.as_str() {
        "date:created" => CREATED.store(true, Ordering::SeqCst),
        "date:modified" => CREATED.store(false, Ordering::SeqCst),
        range => *RANGE.lock().unwrap() = range.to_string(),
    }
    let mut update = switch_list();
    update.id = view.clone();
    Ok(vec![Effect::UpdateView(View::List(update))])
}

/// The titles of the open menu's rows that show the check mark.
fn marked(cx: &mut TestAppContext) -> Vec<String> {
    let rows = menu_rows(cx);
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        (0..rows.len())
            .filter(|&ix| window.try_find(("action-current", ix)).is_some())
            .map(|ix| rows[ix].clone())
            .collect()
    })
    .unwrap()
}

/// The Modified/Created switch flips with Enter on it and leaves the Date menu open. The menu
/// marks both the range and the switch's current side, and opens on the range.
#[gpui_kit::test]
fn choosing_the_date_switch_keeps_the_menu_open(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_switch).with_view_events(switch_on_event);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    press_mod(cx, "3");
    assert_eq!(
        menu_rows(cx),
        [
            "Modified",
            "Created",
            "Any time",
            "Last 7 days",
            "Today",
            "Custom range…"
        ]
    );
    assert_eq!(marked(cx), ["Modified", "Any time"]);
    // Last 7 days: an ordinary option, which closes the menu.
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);
    assert!(!exists(cx, "action-panel"));
    // The menu opens on the range, marked with the switch's side.
    press_mod(cx, "3");
    assert_eq!(marked(cx), ["Modified", "Last 7 days"]);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(
        chosen(&events).last(),
        Some(&action_chosen("date:7", "filter-date"))
    );
    press_mod(cx, "3");
    // Down from the top to Created: Enter flips the switch, and the menu stays open.
    for _ in 0..4 {
        press(cx, "up");
    }
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(
        chosen(&events).last(),
        Some(&action_chosen("date:created", "filter-date"))
    );
    assert!(exists(cx, "action-panel"), "the menu stays open");
    assert_eq!(marked(cx), ["Created", "Last 7 days"]);
    assert_eq!(button(cx, 2).label(), Some("Date: Created: Last 7 days"));
    // Up and Enter flip it back.
    press(cx, "up");
    press(cx, "enter");
    deliver(cx, &core);
    assert!(exists(cx, "action-panel"));
    assert_eq!(marked(cx), ["Modified", "Last 7 days"]);
}

/// The module state of [`a_choice_that_changes_nothing_resets_nothing_later`]: the module
/// changed its bar on its own.
static WOKEN: AtomicBool = AtomicBool::new(false);

/// The list, its Where label changed once the module woke.
fn woken_list() -> ListView {
    let mut view = list(ListLayout::Rows, bar());
    if WOKEN.load(Ordering::SeqCst) {
        view.filters[0].label = "Elsewhere".into();
    }
    view
}

fn woken_on_event(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    if !matches!(event, ViewEvent::ActionChosen { .. }) {
        return Ok(vec![]);
    }
    let mut update = woken_list();
    update.id = view.clone();
    Ok(vec![Effect::UpdateView(View::List(update))])
}

fn woken_on_wake(_: u64) -> anyhow::Result<Vec<Effect>> {
    WOKEN.store(true, Ordering::SeqCst);
    Ok(vec![Effect::UpdateView(View::List(woken_list()))])
}

/// A choice whose reply leaves the bar as it was chose nothing: a later change of the bar
/// from outside any choice keeps the selected row.
#[gpui_kit::test]
fn a_choice_that_changes_nothing_resets_nothing_later(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_filtered)
        .with_view_events(woken_on_event)
        .with_on_wake(woken_on_wake);
    let (events, ctx) = (module.view_events.clone(), module.ctx.clone());
    let core = pushed(cx, module);
    press(cx, "down");
    press(cx, "down");
    // Kind is already at its first option: choosing it changes nothing.
    press_mod(cx, "2");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(chosen(&events), [action_chosen("kind:any", "filter-kind")]);
    wake(&ctx, 1);
    deliver(cx, &core);
    assert_eq!(button(cx, 0).label(), Some("Where: Elsewhere"));
    assert_eq!(enter(cx, &core, &events), "r2", "the selection stays");
}

/// The filter button that shows the keyboard's focus ring, if any.
fn ring(cx: &mut TestAppContext) -> Option<usize> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        (0..5).find(|&ix| window.try_find(("toolbar-button-focus", ix)).is_some())
    })
    .unwrap()
}

#[gpui_kit::test]
fn tab_walks_the_bar_and_its_keys_open_the_menus(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_filtered).with_view_events(nothing);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    assert_eq!(ring(cx), None, "the keys start in the field");
    press(cx, "tab");
    assert_eq!(ring(cx), Some(0));
    press(cx, "right");
    assert_eq!(ring(cx), Some(1));
    // Enter opens the focused button's menu; Esc closes it and the focus stays.
    press(cx, "enter");
    assert_eq!(menu_rows(cx), ["Any", "Folder", "PDF"]);
    press(cx, "escape");
    assert!(!exists(cx, "action-panel"));
    assert_eq!(ring(cx), Some(1));
    // Space opens it too, even with the field empty (no preview), and so does Down.
    press(cx, "space");
    assert_eq!(menu_rows(cx), ["Any", "Folder", "PDF"]);
    press(cx, "escape");
    press(cx, "down");
    assert_eq!(menu_rows(cx), ["Any", "Folder", "PDF"]);
    // A choice keeps the focus on its button.
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(
        chosen(&events),
        [action_chosen("kind:folder", "filter-kind")]
    );
    assert_eq!(ring(cx), Some(1));
    // The ends of the bar hold, and a shortcut moves the focus to its button.
    for _ in 0..6 {
        press(cx, "tab");
    }
    assert_eq!(ring(cx), Some(4));
    press_mod(cx, "3");
    press(cx, "escape");
    assert_eq!(ring(cx), Some(2));
    press(cx, "left");
    press(cx, "left");
    press(cx, "left");
    assert_eq!(ring(cx), Some(0));
    // Off the first button, Shift+Tab is back in the field, where Enter opens the row.
    press(cx, "shift-tab");
    assert_eq!(ring(cx), None);
    enter(cx, &core, &events);
    assert!(!exists(cx, "action-panel"));
}

#[gpui_kit::test]
fn escape_up_typing_and_the_mouse_leave_the_bar(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_filtered).with_view_events(nothing),
    );
    press(cx, "tab");
    press(cx, "escape");
    assert_eq!(ring(cx), None);
    assert!(exists(cx, "filter-bar"), "Esc leaves the bar, not the list");
    press(cx, "tab");
    press(cx, "up");
    assert_eq!(ring(cx), None);
    press(cx, "tab");
    type_text(cx, "a");
    assert_eq!(ring(cx), None);
    assert!(!exists(cx, "action-panel"), "typing goes to the field");
    press(cx, "tab");
    click(cx, ("toolbar-button", 3));
    assert_eq!(ring(cx), None);
}

#[gpui_kit::test]
fn a_menu_shows_the_shortcut_of_its_button(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_filtered).with_view_events(nothing),
    );
    press_mod(cx, "2");
    let w = window(cx);
    let label = cx
        .update_window(w, |_, window, cx| {
            window.render_frame(cx);
            window
                .find(("action-keys", usize::MAX))
                .label()
                .map(str::to_string)
        })
        .unwrap();
    let expected = if cfg!(target_os = "macos") {
        "⌘+2"
    } else {
        "Ctrl+2"
    };
    assert_eq!(label.as_deref(), Some(expected));
}

#[gpui_kit::test]
fn tab_leaves_a_list_without_filters_alone(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_plain).with_view_events(nothing),
    );
    press(cx, "tab");
    assert_eq!(ring(cx), None);
}

/// Answers a choice with the list's first two filters only.
fn shrink_the_bar(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::ActionChosen { .. } = event else {
        return Ok(vec![]);
    };
    let mut update = list(ListLayout::Rows, bar());
    update.filters.truncate(2);
    update.id = view.clone();
    Ok(vec![Effect::UpdateView(View::List(update))])
}

#[gpui_kit::test]
fn a_bar_that_shrinks_keeps_the_focus_on_its_last_button(cx: &mut TestAppContext) {
    let core = pushed(
        cx,
        FakeModule::new(items(), push_filtered).with_view_events(shrink_the_bar),
    );
    for _ in 0..5 {
        press(cx, "tab");
    }
    assert_eq!(ring(cx), Some(4));
    press(cx, "enter");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(ring(cx), Some(1));
    press(cx, "enter");
    assert_eq!(menu_rows(cx), ["Any", "Folder", "PDF"]);
}
