//! Headless tests of the launcher's preview: its key and Space, following the selection,
//! the placeholder of a file not downloaded, one request on its way, and the key hints.
//!
//! As in `stack.rs`, module calls run on real worker threads and the test thread hands
//! each reply to the controller, as the daemon does. A recording presenter stands in for
//! Quick Look and the Linux overlay; the overlay's own tests, at the end, draw it.
//!
//! Only on macOS and Linux: elsewhere there is no preview, and Ctrl+Y is the fields' Redo.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, BorrowAppContext as _, ElementId, QuitMode, Role,
    TestAppContext,
};
use tomakast_core::index::Action;
use tomakast_core::store::Store;
use tomakast_core::testing::{FakeModule, wait_event};
use tomakast_core::{
    Core, CoreUpdate, Effect, Icon, Item, ItemId, ItemKind, ListRow, ListView, LocalNow,
    PREVIEW_ACTION, Preview, PreviewBody, RankWeights, SearchMode, View, ViewEvent, ViewId,
};
use tomakast_ui::{LauncherController, LauncherView, Presenter};

#[path = "support/font_recorder.rs"]
mod font_recorder;
use font_recorder::{FontRecorder, families_of};

/// The preview key of this platform.
const PREVIEW_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-y"
} else {
    "ctrl-y"
};

/// The title of the files module's preview action on this platform.
const PREVIEW_TITLE: &str = if cfg!(target_os = "macos") {
    "Quick Look"
} else {
    "Preview"
};

/// What the presenter was asked to do.
#[derive(Debug, PartialEq)]
enum Drawn {
    /// The preview's title, and whether as a placeholder.
    Show(String, bool),
    Hide,
}

fn show(title: &str) -> Drawn {
    Drawn::Show(title.into(), false)
}

fn placeholder(title: &str) -> Drawn {
    Drawn::Show(title.into(), true)
}

struct Recorder(Rc<RefCell<Vec<Drawn>>>);

impl Presenter for Recorder {
    fn show(&mut self, preview: &Preview, placeholder: bool) {
        let drawn = Drawn::Show(preview.title.clone(), placeholder);
        self.0.borrow_mut().push(drawn);
    }

    fn hide(&mut self) {
        self.0.borrow_mut().push(Drawn::Hide);
    }
}

type Log = Rc<RefCell<Vec<Drawn>>>;

fn action(id: &str, title: &str) -> Action {
    Action {
        id: id.into(),
        title: title.into(),
        shortcut: None,
    }
}

/// The actions of a file row: Open, then the preview.
fn file_actions() -> Vec<Action> {
    vec![
        action("open", "Open"),
        action(PREVIEW_ACTION, PREVIEW_TITLE),
    ]
}

/// The provider of the files module: only its items and rows have a preview.
const FILES: &str = "files";

/// A fake files module over `items`, answering every root action with `result`.
fn files_module(items: Vec<Item>, result: fn() -> anyhow::Result<Vec<Effect>>) -> FakeModule {
    FakeModule::new(items, result).with_id(FILES)
}

fn file(local: &str) -> Item {
    Item {
        id: ItemId::new(FILES, local),
        title: local.to_string(),
        subtitle: None,
        keywords: Vec::new(),
        icon: None,
        kind: ItemKind::File,
        source: None,
        actions: file_actions(),
    }
}

/// Sorted by title with an empty query: alpha.txt, beta.txt.
fn files() -> Vec<Item> {
    vec![file("beta.txt"), file("alpha.txt")]
}

/// The answer to every root action: the same preview, whatever the item.
fn root_preview() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::Preview(Box::new(preview(
        "root preview",
        false,
    )))])
}

fn preview(title: &str, dataless: bool) -> Preview {
    Preview {
        path: PathBuf::from("/files").join(title),
        title: title.to_string(),
        size: Some(10),
        modified: 0,
        created: None,
        dataless,
        body: PreviewBody::System,
    }
}

/// The rows of the pushed file list, in order: six files, one in iCloud only, and a row
/// without a preview.
const ROWS: [&str; 8] = ["a", "b", "c", "d", "e", "f", "cloud", "plain"];

fn rows() -> Vec<ListRow> {
    ROWS.iter()
        .map(|&id| ListRow {
            id: id.to_string(),
            section: None,
            title: id.to_string(),
            subtitle: None,
            icon: None,
            accessories: Vec::new(),
            detail_markdown: None,
            detail_fields: Vec::new(),
            aspect: None,
            actions: match id {
                "plain" => vec![action("open", "Open")],
                _ => file_actions(),
            },
        })
        .collect()
}

fn push_files() -> anyhow::Result<Vec<Effect>> {
    push_list(rows())
}

/// Pushes the file list with `rows`.
fn push_list(rows: Vec<ListRow>) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(ListView {
        filters: Vec::new(),
        id: ViewId("files/files".into()),
        title: "Files".into(),
        placeholder: "Search files…".into(),
        search: SearchMode::CoreFilter,
        query: String::new(),
        revision: 0,
        rows,
        show_detail: false,
        layout: tomakast_core::ListLayout::Rows,
        footer_action: None,
        busy: false,
    }))])
}

/// The preview of the chosen row: "cloud" is not downloaded, and "e" cannot be read.
/// Other actions answer nothing.
fn answer_rows(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    match event {
        ViewEvent::ActionChosen { row_id, action_id }
            if action_id == PREVIEW_ACTION && row_id == "e" =>
        {
            Err(anyhow::anyhow!("unreadable"))
        }
        ViewEvent::ActionChosen { row_id, action_id } if action_id == PREVIEW_ACTION => {
            let dataless = row_id == "cloud";
            Ok(vec![Effect::Preview(Box::new(preview(&row_id, dataless)))])
        }
        _ => Ok(vec![]),
    }
}

fn new_core(store: Store) -> Core {
    Core::new(store, RankWeights::default(), LocalNow::now()).unwrap()
}

/// Initializes the UI over a core with `modules` once they have published their items,
/// with a recording presenter, and shows the launcher. `before_init` binds keys before the
/// launcher's, as the kit's own are.
fn setup_with(
    cx: &mut TestAppContext,
    modules: Vec<FakeModule>,
    store: Store,
    before_init: impl FnOnce(&mut gpui_kit::App),
) -> (Rc<RefCell<Core>>, Log) {
    let log = Log::default();
    let presenter = Box::new(Recorder(log.clone()));
    let core = start(cx, modules, store, |cx| {
        before_init(cx);
        tomakast_ui::init(cx);
        tomakast_ui::set_preview_presenter(cx, presenter);
    });
    (core, log)
}

/// Initializes the UI over a core with `modules` once they have published their items
/// (`init` initializes it, and picks the presenter), and shows the launcher.
fn start(
    cx: &mut TestAppContext,
    modules: Vec<FakeModule>,
    store: Store,
    init: impl FnOnce(&mut gpui_kit::App),
) -> Rc<RefCell<Core>> {
    let mut core = new_core(store);
    let count = modules.len();
    for module in modules {
        core.register(Box::new(module));
    }
    core.start_modules();
    for _ in 0..count {
        let ev = wait_event(&core.events());
        core.apply(ev, LocalNow::now());
    }
    let core = Rc::new(RefCell::new(core));
    cx.update(|cx| {
        cx.set_quit_mode(QuitMode::Explicit);
        init(cx);
        cx.set_global(LauncherController::new(core.clone()));
    });
    show_launcher(cx);
    core
}

/// The launcher over the root files.
fn root(cx: &mut TestAppContext) -> (Rc<RefCell<Core>>, Log, Calls) {
    let module = files_module(files(), root_preview);
    let calls = module.calls.clone();
    let (core, log) = setup_with(cx, vec![module], Store::open_in_memory().unwrap(), |_| {});
    (core, log, calls)
}

type Calls = Arc<Mutex<Vec<(ItemId, String)>>>;
type Events = Arc<Mutex<Vec<(ViewId, ViewEvent)>>>;

/// The root item that pushes the file list.
fn search_files() -> Item {
    Item {
        kind: ItemKind::Command,
        actions: vec![action("run", "Run")],
        ..file("Search Files")
    }
}

/// The module whose one root item, Search Files, pushes the file list.
fn list_module() -> FakeModule {
    files_module(vec![search_files()], push_files).with_view_events(answer_rows)
}

/// The launcher on the pushed file list, its first row selected.
fn list(cx: &mut TestAppContext) -> (Rc<RefCell<Core>>, Log, Events) {
    let module = list_module();
    let events = module.view_events.clone();
    let (core, log) = setup_with(cx, vec![module], Store::open_in_memory().unwrap(), |_| {});
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Files"));
    (core, log, events)
}

/// The rows the list's preview was asked for, in order.
fn asked(events: &Events) -> Vec<String> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|(_, event)| match event {
            ViewEvent::ActionChosen { row_id, action_id } if action_id == PREVIEW_ACTION => {
                Some(row_id.clone())
            }
            _ => None,
        })
        .collect()
}

/// The actions run on root items, as `item action`.
fn ran(calls: &Calls) -> Vec<String> {
    calls
        .lock()
        .unwrap()
        .iter()
        .map(|(item, action)| format!("{} {action}", item.as_str()))
        .collect()
}

/// Gives the module worker time to answer what it was sent, then checks that nothing
/// came: no request is on its way.
fn assert_nothing_asked(core: &Rc<RefCell<Core>>) {
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        core.borrow().events().try_recv().is_err(),
        "a request was sent"
    );
}

fn next_update(core: &Rc<RefCell<Core>>) -> CoreUpdate {
    let ev = wait_event(&core.borrow().events());
    core.borrow_mut().apply(ev, LocalNow::now())
}

fn hand(cx: &mut TestAppContext, update: CoreUpdate) {
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, cx| c.core_update(update, cx)));
    cx.run_until_parked();
}

/// Waits for the next reply of a module worker and hands it to the UI.
fn deliver(cx: &mut TestAppContext, core: &Rc<RefCell<Core>>) {
    let update = next_update(core);
    hand(cx, update);
}

fn show_launcher(cx: &mut TestAppContext) {
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, cx| c.show(cx)));
    cx.run_until_parked();
}

fn hide_launcher(cx: &mut TestAppContext) {
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, cx| c.hide(cx)));
    cx.run_until_parked();
}

fn is_visible(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| cx.global::<LauncherController>().is_visible())
}

fn window(cx: &mut TestAppContext) -> AnyWindowHandle {
    let windows = cx.update(|cx| cx.windows());
    assert_eq!(windows.len(), 1, "expected exactly the launcher window");
    windows[0]
}

fn type_text(cx: &mut TestAppContext, text: &str) {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| window.input(text, cx))
        .unwrap();
    cx.run_until_parked();
}

fn press(cx: &mut TestAppContext, key: &str) {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| window.press(key, cx))
        .unwrap();
    cx.run_until_parked();
}

fn label_of(cx: &mut TestAppContext, id: impl Into<ElementId>) -> Option<String> {
    let id = id.into();
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window
            .try_find(id)
            .map(|e| e.label().unwrap_or_default().to_string())
    })
    .unwrap()
}

fn value_of(cx: &mut TestAppContext, id: &'static str) -> String {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).value().unwrap_or_default().to_string()
    })
    .unwrap()
}

/// The text of the form's first field.
fn form_text(cx: &mut TestAppContext) -> String {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        let field = window.find(("form-field", 0usize));
        field.value().unwrap_or_default().to_string()
    })
    .unwrap()
}

fn header(cx: &mut TestAppContext) -> Option<String> {
    label_of(cx, "view-header")
}

/// The text of the list's search field.
fn list_query(cx: &mut TestAppContext) -> String {
    value_of(cx, "list-input")
}

fn row_titles(cx: &mut TestAppContext) -> Vec<String> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::ListItem)
            .iter()
            .filter_map(|e| e.label().map(str::to_string))
            .collect()
    })
    .unwrap()
}

/// Presses Down `n` times.
fn down(cx: &mut TestAppContext, n: usize) {
    for _ in 0..n {
        press(cx, "down");
    }
}

/// Opens the preview on the selection with the preview key, and shows its answer.
fn open(cx: &mut TestAppContext, core: &Rc<RefCell<Core>>) {
    press(cx, PREVIEW_KEY);
    deliver(cx, core);
}

#[gpui_kit::test]
fn mod_y_opens_preview_of_selected_file(cx: &mut TestAppContext) {
    let (core, log, calls) = root(cx);
    open(cx, &core);
    assert_eq!(ran(&calls), ["files/alpha.txt preview"]);
    assert_eq!(*log.borrow(), [show("root preview")]);
    assert!(is_visible(cx), "a preview never closes the launcher");
}

#[gpui_kit::test]
fn space_on_empty_field_opens_and_types_nothing(cx: &mut TestAppContext) {
    let (core, log, calls) = root(cx);
    press(cx, "space");
    deliver(cx, &core);
    assert_eq!(ran(&calls), ["files/alpha.txt preview"]);
    assert_eq!(*log.borrow(), [show("root preview")]);
    assert_eq!(value_of(cx, "launcher-input"), "");
}

#[gpui_kit::test]
fn space_with_text_types_a_space_and_opens_nothing(cx: &mut TestAppContext) {
    let (core, log, calls) = root(cx);
    type_text(cx, "al");
    press(cx, "space");
    assert_eq!(value_of(cx, "launcher-input"), "al ");
    assert_nothing_asked(&core);
    assert!(ran(&calls).is_empty());
    assert!(log.borrow().is_empty());
}

/// Types "ab" in two edits (a caret move between them, or they undo as one), undoes, and
/// presses the preview key: the field keeps "a" and the preview is asked for.
fn preview_key_does_not_redo(
    cx: &mut TestAppContext,
    undo: &str,
    before_init: fn(&mut gpui_kit::App),
) {
    let module = files_module(files(), root_preview);
    let calls = module.calls.clone();
    let (core, log) = setup_with(
        cx,
        vec![module],
        Store::open_in_memory().unwrap(),
        before_init,
    );
    type_text(cx, "a");
    press(cx, "end");
    type_text(cx, "b");
    press(cx, undo);
    let undone = value_of(cx, "launcher-input");
    press(cx, PREVIEW_KEY);
    deliver(cx, &core);
    assert_eq!(value_of(cx, "launcher-input"), undone, "no redo");
    assert_eq!(undone, "a");
    assert_eq!(ran(&calls).len(), 1);
    assert!(ran(&calls)[0].ends_with(" preview"));
    assert_eq!(*log.borrow(), [show("root preview")]);
}

/// The kit binds Ctrl+Y to Redo in its text fields here; the preview key wins.
#[cfg(target_os = "linux")]
#[gpui_kit::test]
fn ctrl_y_does_not_redo_in_the_field(cx: &mut TestAppContext) {
    preview_key_does_not_redo(cx, "ctrl-z", |_| {});
}

/// The kit does not bind Cmd+Y here, but lists it among its editing keys: as on Linux, a
/// Redo bound to the key in the text fields, before the launcher's keys, must lose.
#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn cmd_y_does_not_redo_in_the_field(cx: &mut TestAppContext) {
    preview_key_does_not_redo(cx, "cmd-z", kit_redo_on_the_preview_key);
}

/// Off macOS the kit's Redo key; here one bound as on Linux, before the launcher's keys.
fn kit_redo_on_the_preview_key(cx: &mut gpui_kit::App) {
    if cfg!(target_os = "macos") {
        cx.bind_keys([gpui_kit::KeyBinding::new(
            PREVIEW_KEY,
            gpui_kit::component::input::Redo,
            Some("Input"),
        )]);
    }
}

fn push_form() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::Form(
        tomakast_core::FormView {
            id: ViewId("files/form".into()),
            title: "Form".into(),
            fields: vec![tomakast_core::FormField {
                id: "t".into(),
                label: "Text".into(),
                kind: tomakast_core::FieldKind::Text {
                    value: String::new(),
                    placeholder: String::new(),
                },
                error: None,
            }],
            submit_title: "Save".into(),
        },
    ))])
}

/// The preview key is the launcher's in every one of its text fields: in a form, where
/// nothing is previewed, it does nothing, and does not redo (the spec: Ctrl+Shift+Z does).
#[gpui_kit::test]
fn the_preview_key_does_not_redo_in_a_form_field(cx: &mut TestAppContext) {
    let module = files_module(files(), push_form);
    let store = Store::open_in_memory().unwrap();
    let (core, log) = setup_with(cx, vec![module], store, kit_redo_on_the_preview_key);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Form"));
    type_text(cx, "a");
    press(cx, "end");
    type_text(cx, "b");
    let undo = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    press(cx, undo);
    assert_eq!(form_text(cx), "a");
    press(cx, PREVIEW_KEY);
    assert_eq!(form_text(cx), "a");
    assert_nothing_asked(&core);
    assert!(log.borrow().is_empty());
}

#[gpui_kit::test]
fn rapid_arrows_keep_one_request_in_flight(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    open(cx, &core);
    down(cx, 5);
    assert_nothing_asked_but_one(&core, &events, &["a", "b"]);
    // The answer for b is for a row left since: dropped, and the latest is asked for.
    deliver(cx, &core);
    assert_eq!(*log.borrow(), [show("a")]);
    deliver(cx, &core);
    assert_eq!(asked(&events), ["a", "b", "f"]);
    assert_eq!(*log.borrow(), [show("a"), show("f")]);
    assert_nothing_asked(&core);
}

/// The module was asked for `expected` and nothing more: once a reply is waiting, no
/// other comes.
fn assert_nothing_asked_but_one(core: &Rc<RefCell<Core>>, events: &Events, expected: &[&str]) {
    let start = std::time::Instant::now();
    while core.borrow().events().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5), "no reply");
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(asked(events), expected);
    assert_eq!(core.borrow().events().len(), 1, "one reply on its way");
}

#[gpui_kit::test]
fn a_reopen_waits_for_the_request_on_its_way(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    press(cx, PREVIEW_KEY);
    press(cx, "escape");
    press(cx, PREVIEW_KEY);
    assert_nothing_asked_but_one(&core, &events, &["a"]);
    // The first answer is for the preview that closed; the open one is asked for then.
    deliver(cx, &core);
    assert!(log.borrow().is_empty());
    deliver(cx, &core);
    assert_eq!(asked(&events), ["a", "a"]);
    assert_eq!(*log.borrow(), [show("a")]);
}

/// The answer to a follow comes after its view was popped: it is dropped, and the next
/// preview is asked for all the same.
#[gpui_kit::test]
fn a_pop_while_asking_does_not_block_the_next_preview(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    open(cx, &core);
    press(cx, "down");
    press(cx, "escape");
    press(cx, "escape");
    assert_eq!(header(cx), None);
    // The answer for b, then the module's answer to the view's Closed.
    deliver(cx, &core);
    deliver(cx, &core);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Files"));
    open(cx, &core);
    assert_eq!(asked(&events), ["a", "b", "a"]);
    assert_eq!(*log.borrow(), [show("a"), Drawn::Hide, show("a")]);
}

/// Dispatches a key-down of the preview key, a repeat if `held`, and no key-up: AppKit
/// sends none for a key released while Command is down.
fn preview_key_down(cx: &mut TestAppContext, held: bool) {
    let w = window(cx);
    let down = gpui_kit::KeyDownEvent {
        keystroke: gpui_kit::Keystroke::parse(PREVIEW_KEY).unwrap(),
        is_held: held,
        prefer_character_input: false,
    };
    cx.update_window(w, |_, window, cx| {
        window.dispatch_event(gpui_kit::PlatformInput::KeyDown(down), cx)
    })
    .unwrap();
    cx.run_until_parked();
}

/// Holding the preview key opens the preview once: its repeats do nothing. A second press
/// closes it, with no key-up between, as macOS sends none under Command.
#[gpui_kit::test]
fn a_held_preview_key_does_not_toggle(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    preview_key_down(cx, false);
    preview_key_down(cx, true);
    preview_key_down(cx, true);
    deliver(cx, &core);
    assert_eq!(asked(&events), ["a"]);
    assert_eq!(*log.borrow(), [show("a")]);
    preview_key_down(cx, false);
    assert_eq!(*log.borrow(), [show("a"), Drawn::Hide]);
    // Closed, a repeat opens nothing either.
    preview_key_down(cx, true);
    assert_nothing_asked(&core);
    assert_eq!(*log.borrow(), [show("a"), Drawn::Hide]);
    // And a press opens it again.
    preview_key_down(cx, false);
    deliver(cx, &core);
    assert_eq!(asked(&events), ["a", "a"]);
}

#[gpui_kit::test]
fn opening_the_action_panel_closes_the_preview(cx: &mut TestAppContext) {
    let (core, log, _) = list(cx);
    open(cx, &core);
    let panel = if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    };
    press(cx, panel);
    assert_eq!(*log.borrow(), [show("a"), Drawn::Hide]);
    assert!(
        label_of(cx, ("action-keys", 1usize)).is_some(),
        "the panel is open"
    );
}

#[gpui_kit::test]
fn a_failed_follow_hides_and_the_next_move_asks(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    down(cx, 3);
    open(cx, &core);
    press(cx, "down");
    deliver(cx, &core);
    assert_eq!(*log.borrow(), [show("d"), Drawn::Hide]);
    press(cx, "down");
    deliver(cx, &core);
    assert_eq!(asked(&events), ["d", "e", "f"]);
    assert_eq!(*log.borrow(), [show("d"), Drawn::Hide, show("f")]);
}

/// A held Space neither closes the preview nor types.
#[gpui_kit::test]
fn a_held_space_does_nothing(cx: &mut TestAppContext) {
    let (core, log, _) = list(cx);
    press(cx, "space");
    deliver(cx, &core);
    let w = window(cx);
    let typed = cx
        .update_window(w, |_, window, cx| {
            let key = gpui_kit::Keystroke::parse("space").unwrap();
            let held = gpui_kit::KeyDownEvent {
                keystroke: key.with_simulated_ime(),
                is_held: true,
                prefer_character_input: false,
            };
            let result = window.dispatch_event(gpui_kit::PlatformInput::KeyDown(held), cx);
            // A key repeat no handler took types, as the platform does it.
            if result.propagate {
                window.input(" ", cx);
            }
            result.propagate
        })
        .unwrap();
    cx.run_until_parked();
    assert!(!typed);
    assert_eq!(list_query(cx), "");
    assert_eq!(*log.borrow(), [show("a")]);
}

#[gpui_kit::test]
fn arrow_while_open_follows_selection(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    open(cx, &core);
    press(cx, "down");
    deliver(cx, &core);
    press(cx, "up");
    deliver(cx, &core);
    assert_eq!(asked(&events), ["a", "b", "a"]);
    assert_eq!(*log.borrow(), [show("a"), show("b"), show("a")]);
}

#[gpui_kit::test]
fn follow_onto_dataless_shows_placeholder_and_enter_fetches(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    down(cx, 5);
    open(cx, &core);
    press(cx, "down");
    deliver(cx, &core);
    assert_eq!(*log.borrow(), [show("f"), placeholder("cloud")]);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(asked(&events), ["f", "cloud", "cloud"]);
    assert_eq!(
        *log.borrow(),
        [show("f"), placeholder("cloud"), show("cloud")]
    );
    let opened = events.lock().unwrap().iter().any(
        |(_, e)| matches!(e, ViewEvent::ActionChosen { action_id, .. } if action_id == "open"),
    );
    assert!(!opened, "Enter on the placeholder opens nothing");
    // Enter on a file that is shown opens it, as always.
    press(cx, "enter");
    deliver(cx, &core);
    let opened = events
        .lock()
        .unwrap()
        .iter()
        .any(|(_, e)| matches!(e, ViewEvent::ActionChosen { action_id, row_id } if action_id == "open" && row_id == "cloud"));
    assert!(opened);
}

#[gpui_kit::test]
fn mod_y_on_a_placeholder_fetches(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    down(cx, 5);
    open(cx, &core);
    press(cx, "down");
    deliver(cx, &core);
    press(cx, PREVIEW_KEY);
    deliver(cx, &core);
    assert_eq!(asked(&events), ["f", "cloud", "cloud"]);
    assert_eq!(
        *log.borrow(),
        [show("f"), placeholder("cloud"), show("cloud")]
    );
}

#[gpui_kit::test]
fn explicit_open_of_dataless_is_not_placeholder(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    down(cx, 6);
    open(cx, &core);
    assert_eq!(asked(&events), ["cloud"]);
    assert_eq!(*log.borrow(), [show("cloud")]);
}

#[gpui_kit::test]
fn esc_space_and_mod_y_close(cx: &mut TestAppContext) {
    let (core, log, _) = list(cx);
    for close in ["escape", "space", PREVIEW_KEY] {
        open(cx, &core);
        press(cx, close);
        assert_eq!(log.borrow().last(), Some(&Drawn::Hide), "{close}");
        assert_eq!(
            header(cx).as_deref(),
            Some("Files"),
            "{close} closes the preview only"
        );
        assert_eq!(list_query(cx), "", "{close} types nothing");
    }
    assert_eq!(log.borrow().len(), 6);
    // Closed, Esc is Esc again.
    press(cx, "escape");
    assert_eq!(header(cx), None);
}

/// While the preview is open, Space closes it even with text in the field, and types
/// nothing: only with no preview open does the field get the space.
#[gpui_kit::test]
fn space_closes_the_preview_over_a_typed_query(cx: &mut TestAppContext) {
    let (core, log, calls) = root(cx);
    type_text(cx, "al");
    open(cx, &core);
    assert_eq!(ran(&calls), ["files/alpha.txt preview"]);
    press(cx, "space");
    assert_eq!(*log.borrow(), [show("root preview"), Drawn::Hide]);
    assert_eq!(value_of(cx, "launcher-input"), "al");
    // Closed, Space types again.
    press(cx, "space");
    assert_eq!(value_of(cx, "launcher-input"), "al ");
    assert_eq!(log.borrow().len(), 2);
}

/// A preview that shows nothing (the selection has none, or none came) does not take Esc
/// or Space: they do their own work, and the preview ends.
#[gpui_kit::test]
fn a_preview_that_shows_nothing_takes_no_key(cx: &mut TestAppContext) {
    let (core, log, _) = list(cx);
    down(cx, 6);
    open(cx, &core);
    press(cx, "down");
    assert_eq!(*log.borrow(), [show("cloud"), Drawn::Hide]);
    // On "plain", with no preview: Space types.
    press(cx, "space");
    assert_eq!(list_query(cx), " ");
    // Erased, the first row is selected. The preview ended: moving asks for nothing.
    press(cx, "backspace");
    press(cx, "down");
    assert_nothing_asked(&core);
    // Followed onto "e", whose preview fails: Esc goes back to the root list.
    down(cx, 2);
    open(cx, &core);
    press(cx, "down");
    deliver(cx, &core);
    assert_eq!(
        *log.borrow(),
        [show("cloud"), Drawn::Hide, show("d"), Drawn::Hide]
    );
    press(cx, "escape");
    assert_eq!(header(cx), None);
    assert_eq!(log.borrow().len(), 4);
}

/// A push or a pop of a view closes the preview: the presenter hides it.
#[gpui_kit::test]
fn a_push_or_a_pop_closes_the_preview(cx: &mut TestAppContext) {
    let module = files_module(vec![search_files()], push_files).with_view_events(push_on_open);
    let (core, log) = setup_with(cx, vec![module], Store::open_in_memory().unwrap(), |_| {});
    press(cx, "enter");
    deliver(cx, &core);
    open(cx, &core);
    // Enter on "a" pushes another list.
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Pushed"));
    assert_eq!(*log.borrow(), [show("a"), Drawn::Hide]);
    open(cx, &core);
    // Enter on "a" there pops it.
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Files"));
    assert_eq!(
        *log.borrow(),
        [show("a"), Drawn::Hide, show("a"), Drawn::Hide]
    );
}

/// The preview of every row; opening a row of the first list pushes another, and one of
/// that list pops it.
fn push_on_open(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    match event {
        ViewEvent::ActionChosen { row_id, action_id } if action_id == PREVIEW_ACTION => {
            Ok(vec![Effect::Preview(Box::new(preview(&row_id, false)))])
        }
        ViewEvent::ActionChosen { action_id, .. } if action_id == "open" => {
            if view.0 == "files/pushed" {
                return Ok(vec![Effect::PopView]);
            }
            let Effect::PushView(View::List(list)) = push_files()?.remove(0) else {
                unreachable!()
            };
            Ok(vec![Effect::PushView(View::List(ListView {
                id: ViewId("files/pushed".into()),
                title: "Pushed".into(),
                ..list
            }))])
        }
        _ => Ok(vec![]),
    }
}

#[gpui_kit::test]
fn typing_closes_and_types(cx: &mut TestAppContext) {
    let (core, log, _) = list(cx);
    open(cx, &core);
    type_text(cx, "b");
    assert_eq!(*log.borrow(), [show("a"), Drawn::Hide]);
    assert_eq!(list_query(cx), "b");
    assert_eq!(row_titles(cx), ["b"]);
    // Closed: moving asks for nothing.
    press(cx, "down");
    assert_nothing_asked(&core);
}

#[gpui_kit::test]
fn hide_closes_preview(cx: &mut TestAppContext) {
    let (core, log, _) = root(cx);
    open(cx, &core);
    hide_launcher(cx);
    assert_eq!(*log.borrow(), [show("root preview"), Drawn::Hide]);
    show_launcher(cx);
    press(cx, "down");
    assert_nothing_asked(&core);
}

#[gpui_kit::test]
fn stale_reply_is_dropped(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    open(cx, &core);
    press(cx, "down");
    press(cx, "up");
    // The answer for b comes after the selection went back to a, which is shown.
    deliver(cx, &core);
    assert_eq!(asked(&events), ["a", "b"]);
    assert_eq!(*log.borrow(), [show("a")]);
    assert_nothing_asked(&core);
    // An answer that comes after the preview closed shows nothing.
    press(cx, "down");
    press(cx, "escape");
    deliver(cx, &core);
    assert_eq!(*log.borrow(), [show("a"), Drawn::Hide]);
}

#[gpui_kit::test]
fn row_without_preview_action_hides_presenter(cx: &mut TestAppContext) {
    let (core, log, events) = list(cx);
    down(cx, 6);
    open(cx, &core);
    press(cx, "down");
    assert_nothing_asked(&core);
    assert_eq!(*log.borrow(), [show("cloud"), Drawn::Hide]);
    // Still open: back on a file, it is shown again.
    press(cx, "up");
    deliver(cx, &core);
    assert_eq!(asked(&events), ["cloud", "cloud"]);
    assert_eq!(
        *log.borrow(),
        [show("cloud"), Drawn::Hide, placeholder("cloud")]
    );
}

#[gpui_kit::test]
fn preview_runs_record_no_usage(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage.db");
    let module = files_module(files(), root_preview);
    let (core, log) = setup_with(cx, vec![module], Store::open(&path).unwrap(), |_| {});
    type_text(cx, "beta");
    open(cx, &core);
    assert_eq!(*log.borrow(), [show("root preview")]);
    assert!(
        Store::open(&path)
            .unwrap()
            .load_usage(0)
            .unwrap()
            .is_empty()
    );
    assert_eq!(core.borrow().history().len(), 0);
    // An open is counted: the log is the one the core writes.
    press(cx, "escape");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(Store::open(&path).unwrap().load_usage(0).unwrap().len(), 1);
}

#[gpui_kit::test]
fn the_footer_shows_the_preview_key_after_the_primary_action(cx: &mut TestAppContext) {
    let (_, _, _) = list(cx);
    let chips = if cfg!(target_os = "macos") {
        "⌘+Y"
    } else {
        "Ctrl+Y"
    };
    assert_eq!(label_of(cx, "footer-primary").as_deref(), Some("⏎ Open"));
    assert_eq!(
        label_of(cx, "footer-preview"),
        Some(format!("{chips} {PREVIEW_TITLE}"))
    );
    down(cx, 7);
    assert_eq!(label_of(cx, "footer-preview"), None, "plain has no preview");
}

#[gpui_kit::test]
fn the_panel_shows_the_preview_key_on_the_preview_line(cx: &mut TestAppContext) {
    let (core, log, calls) = root(cx);
    let panel = if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    };
    press(cx, panel);
    let chips = if cfg!(target_os = "macos") {
        "⌘+Y"
    } else {
        "Ctrl+Y"
    };
    assert_eq!(
        label_of(cx, ("action-keys", 1usize)).as_deref(),
        Some(chips)
    );
    // Run from the panel, it opens the preview as the key does.
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(ran(&calls), ["files/alpha.txt preview"]);
    assert_eq!(*log.borrow(), [show("root preview")]);
}

/// Another module's action of the preview's id (a plugin's, were the plugin host to let it
/// through) is no preview: Space types, the preview key does nothing, no hint shows the
/// key, and the panel runs it as any other action.
#[gpui_kit::test]
fn another_modules_preview_action_is_no_preview(cx: &mut TestAppContext) {
    let other = |item: Item| Item {
        id: ItemId::new("fake", &item.title),
        ..item
    };
    let module = FakeModule::new(files().into_iter().map(other).collect(), || Ok(vec![]));
    let calls = module.calls.clone();
    let (core, log) = setup_with(cx, vec![module], Store::open_in_memory().unwrap(), |_| {});
    assert_eq!(label_of(cx, "footer-preview"), None);
    press(cx, PREVIEW_KEY);
    press(cx, "space");
    assert_eq!(value_of(cx, "launcher-input"), " ");
    press(cx, "backspace");
    assert_nothing_asked(&core);
    assert!(ran(&calls).is_empty());
    let panel = if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    };
    press(cx, panel);
    assert_eq!(label_of(cx, ("action-keys", 1usize)), None);
    press(cx, PREVIEW_KEY);
    assert_nothing_asked(&core);
    assert!(ran(&calls).is_empty());
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(ran(&calls), ["fake/alpha.txt preview"]);
    assert!(log.borrow().is_empty());
}

/// The same in a pushed list of another module.
#[gpui_kit::test]
fn another_modules_rows_have_no_preview(cx: &mut TestAppContext) {
    let search = Item {
        id: ItemId::new("fake", "Search Files"),
        ..search_files()
    };
    let module = FakeModule::new(vec![search], push_files).with_view_events(answer_rows);
    let events = module.view_events.clone();
    let (core, log) = setup_with(cx, vec![module], Store::open_in_memory().unwrap(), |_| {});
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Files"));
    assert_eq!(label_of(cx, "footer-preview"), None);
    press(cx, PREVIEW_KEY);
    press(cx, "space");
    assert_eq!(list_query(cx), " ");
    assert_nothing_asked(&core);
    assert!(asked(&events).is_empty());
    assert!(log.borrow().is_empty());
}

// The overlay: the launcher's own preview over the results (Linux's presenter), installed
// here on every system.

/// The rows of the overlay's file list: a text file, a folder, a song, a text file in
/// iCloud only, and a photo.
const OVERLAY_ROWS: [&str; 6] = [
    "notes.txt",
    "folder",
    "song.mp3",
    "cloud.txt",
    "photo.png",
    "cloud.bin",
];

/// A line of the text file, found nowhere else in the launcher.
const TEXT_LINE: &str = "let overlay_text = 42;";

/// A line of the text file far wider than the overlay: it wraps.
fn long_line() -> String {
    (0..60)
        .map(|n| format!("word{n}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 12 Nov 2024 and 5 Mar 2023, both at noon UTC: a day of a past year in every time zone.
const MODIFIED: i64 = 1_731_412_800;
const CREATED: i64 = 1_678_017_600;

/// The date `time` reads as here (`[files]`'s format, the local zone).
fn date_label(time: i64) -> String {
    tomakast_core::modified_label(time, LocalNow::now().unix, &chrono::Local)
}

fn push_overlay_files() -> anyhow::Result<Vec<Effect>> {
    let rows = OVERLAY_ROWS
        .iter()
        .map(|&id| ListRow {
            id: id.to_string(),
            section: None,
            title: id.to_string(),
            subtitle: None,
            icon: None,
            accessories: Vec::new(),
            detail_markdown: None,
            detail_fields: Vec::new(),
            aspect: None,
            actions: file_actions(),
        })
        .collect();
    push_list(rows)
}

/// The preview of the chosen row, as the files module makes them on Linux.
fn answer_overlay(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::ActionChosen { row_id, action_id } = event else {
        return Ok(vec![]);
    };
    if action_id != PREVIEW_ACTION {
        return Ok(vec![]);
    }
    let file = Preview {
        path: PathBuf::from("/files").join(&row_id),
        title: row_id.clone(),
        size: Some(1_234_567),
        modified: MODIFIED,
        created: Some(CREATED),
        dataless: false,
        body: PreviewBody::System,
    };
    let preview = match row_id.as_str() {
        "notes.txt" => Preview {
            body: PreviewBody::Text(format!("{TEXT_LINE}\n{}\nsecond line\n", long_line())),
            ..file
        },
        "folder" => Preview {
            size: None,
            body: PreviewBody::Entries(vec!["src".into(), "Cargo.toml".into(), "README.md".into()]),
            ..file
        },
        "song.mp3" => Preview {
            body: PreviewBody::Info(Icon::Named("music".into())),
            ..file
        },
        "photo.png" => Preview {
            body: PreviewBody::Image(PathBuf::from("/previews/photo.png")),
            ..file
        },
        // Not downloaded, and not read (the files module's built-in preview on macOS).
        "cloud.bin" => Preview {
            dataless: true,
            body: PreviewBody::Info(Icon::Named("file".into())),
            ..file
        },
        // A placeholder shows none of its body.
        _ => Preview {
            size: Some(12_000_000_000),
            dataless: true,
            body: PreviewBody::Text("in the cloud".into()),
            ..file
        },
    };
    Ok(vec![Effect::Preview(Box::new(preview))])
}

/// The launcher on the overlay's file list, its first row selected, drawing its previews
/// itself.
fn overlay(cx: &mut TestAppContext) -> Rc<RefCell<Core>> {
    let module =
        files_module(vec![search_files()], push_overlay_files).with_view_events(answer_overlay);
    let core = start(cx, vec![module], Store::open_in_memory().unwrap(), |cx| {
        tomakast_ui::init(cx);
        tomakast_ui::set_preview_overlay(cx);
    });
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Files"));
    core
}

/// The title the overlay shows a preview of, if it shows one.
fn overlay_title(cx: &mut TestAppContext) -> Option<String> {
    label_of(cx, "preview-overlay")
}

/// Counts the launcher view's redraw requests from now on.
fn redraws(cx: &mut TestAppContext) -> Rc<Cell<usize>> {
    let w = window(cx);
    let count = Rc::new(Cell::new(0));
    let counted = count.clone();
    cx.update(|cx| {
        let view = w.downcast::<LauncherView>().unwrap().root(cx).unwrap();
        cx.observe(&view, move |_, _| counted.set(counted.get() + 1))
            .detach();
    });
    count
}

/// Feedback: a text file reads like code, in the monospace font.
#[test]
fn overlay_text_body_renders_in_mono() {
    let recorder = Arc::new(FontRecorder::default());
    let mut cx = TestAppContext::build_with_text_system(
        gpui_kit::TestDispatcher::new(0),
        None,
        recorder.clone(),
    );
    let cx = &mut cx;
    let core = overlay(cx);
    open(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("notes.txt"));
    assert_eq!(families_of(&recorder, TEXT_LINE), ["JetBrains Mono"]);
    assert_eq!(families_of(&recorder, "second line"), ["JetBrains Mono"]);
}

/// The bounds of the element `id`.
fn bounds_of(
    cx: &mut TestAppContext,
    id: impl Into<ElementId>,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    let id = id.into();
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).bounds()
    })
    .unwrap()
}

/// A line wider than the overlay wraps, as Quick Look's plain text does: all of it is there,
/// on several lines inside the overlay's width.
#[gpui_kit::test]
fn overlay_text_wraps_a_long_line(cx: &mut TestAppContext) {
    let core = overlay(cx);
    open(cx, &core);
    assert_eq!(label_of(cx, ("preview-line", 1usize)), Some(long_line()));
    let short = bounds_of(cx, ("preview-line", 0usize));
    let long = bounds_of(cx, ("preview-line", 1usize));
    let overlay = bounds_of(cx, "preview-overlay");
    assert!(
        long.size.height > short.size.height * 2.,
        "{long:?} wraps, {short:?} does not"
    );
    assert!(
        long.size.width <= overlay.size.width,
        "{long:?} in {overlay:?}"
    );
    assert_eq!(
        label_of(cx, ("preview-line", 2usize)).as_deref(),
        Some("second line")
    );
}

#[gpui_kit::test]
fn overlay_entries_render_each_name(cx: &mut TestAppContext) {
    let core = overlay(cx);
    down(cx, 1);
    open(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("folder"));
    let entries: Vec<Option<String>> = (0..4usize)
        .map(|ix| label_of(cx, ("preview-entry", ix)))
        .collect();
    assert_eq!(
        entries,
        [
            Some("src".into()),
            Some("Cargo.toml".into()),
            Some("README.md".into()),
            None
        ]
    );
}

#[gpui_kit::test]
fn overlay_info_shows_size_and_dates(cx: &mut TestAppContext) {
    let core = overlay(cx);
    down(cx, 2);
    open(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("song.mp3"));
    assert_eq!(label_of(cx, "preview-name").as_deref(), Some("song.mp3"));
    assert_eq!(
        label_of(cx, "preview-size").as_deref(),
        Some("Size: 1.2 MB")
    );
    assert_eq!(
        label_of(cx, "preview-modified"),
        Some(format!("Modified: {}", date_label(MODIFIED)))
    );
    assert_eq!(
        label_of(cx, "preview-created"),
        Some(format!("Created: {}", date_label(CREATED)))
    );
    assert_eq!(label_of(cx, "preview-status"), None, "downloaded");
}

#[gpui_kit::test]
fn overlay_placeholder_says_not_downloaded(cx: &mut TestAppContext) {
    let core = overlay(cx);
    down(cx, 2);
    open(cx, &core);
    press(cx, "down");
    deliver(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("cloud.txt"));
    assert_eq!(
        label_of(cx, "preview-status").as_deref(),
        Some("In iCloud, not downloaded")
    );
    assert_eq!(label_of(cx, "preview-size").as_deref(), Some("Size: 12 GB"));
    assert_eq!(label_of(cx, "preview-text"), None, "its text is not shown");
    // Asked for, it is the file itself.
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("cloud.txt"));
    assert_eq!(label_of(cx, "preview-status"), None);
    assert_eq!(label_of(cx, "preview-text").as_deref(), Some("cloud.txt"));
}

/// The files module's built-in preview of a file not downloaded is its info card, read from
/// nothing, asked for or not: it says so, and Enter opens the file rather than asking again.
#[gpui_kit::test]
fn overlay_info_card_of_a_file_not_downloaded_says_so_and_enter_opens(cx: &mut TestAppContext) {
    let module =
        files_module(vec![search_files()], push_overlay_files).with_view_events(answer_overlay);
    let events = module.view_events.clone();
    let core = start(cx, vec![module], Store::open_in_memory().unwrap(), |cx| {
        tomakast_ui::init(cx);
        tomakast_ui::set_preview_overlay(cx);
    });
    press(cx, "enter");
    deliver(cx, &core);
    down(cx, 4);
    open(cx, &core);
    press(cx, "down");
    deliver(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("cloud.bin"));
    assert_eq!(
        label_of(cx, "preview-status").as_deref(),
        Some("In iCloud, not downloaded")
    );
    press(cx, "enter");
    deliver(cx, &core);
    let opened = events.lock().unwrap().iter().any(|(_, e)| {
        matches!(e, ViewEvent::ActionChosen { action_id, row_id } if action_id == "open" && row_id == "cloud.bin")
    });
    assert!(opened, "Enter opens the file");
}

#[gpui_kit::test]
fn overlay_image_fills_below_its_name(cx: &mut TestAppContext) {
    let core = overlay(cx);
    down(cx, 4);
    open(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("photo.png"));
    assert_eq!(label_of(cx, "preview-name").as_deref(), Some("photo.png"));
    assert_eq!(label_of(cx, "preview-image").as_deref(), Some("photo.png"));
}

/// The overlay keeps no keyboard, even clicked: arrows move the selection and it follows,
/// Esc closes it, typing goes to the field and closes it; and the launcher redraws as it
/// shows and hides.
#[gpui_kit::test]
fn overlay_leaves_the_keyboard_to_the_field(cx: &mut TestAppContext) {
    let core = overlay(cx);
    open(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("notes.txt"));
    press(cx, "down");
    deliver(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("folder"));
    // A click on it leaves the keyboard where it was.
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.click("preview-overlay", cx);
    })
    .unwrap();
    cx.run_until_parked();
    press(cx, "up");
    deliver(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("notes.txt"));
    press(cx, "down");
    deliver(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("folder"));
    let redrawn = redraws(cx);
    press(cx, "escape");
    assert!(
        redrawn.get() > 0,
        "the launcher redraws without the overlay"
    );
    assert_eq!(overlay_title(cx), None);
    assert_eq!(header(cx).as_deref(), Some("Files"));
    open(cx, &core);
    assert_eq!(overlay_title(cx).as_deref(), Some("folder"));
    type_text(cx, "s");
    assert_eq!(overlay_title(cx), None);
    assert_eq!(list_query(cx), "s");
}
