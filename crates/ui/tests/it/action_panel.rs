//! Headless tests of the action panel (Ctrl+K) and of the root selection
//! after a new query.
//!
//! As in `launcher_view.rs`, module calls run on real worker threads and the
//! test thread hands each reply to the controller, as the daemon does.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, BorrowAppContext as _, QuitMode, Role, TestAppContext,
};
use tomakast_core::index::Action;
use tomakast_core::store::Store;
use tomakast_core::testing::{FakeModule, wait_event};
use tomakast_core::{
    Align, Core, Edges, Effect, Frame, Item, ItemId, ItemKind, Justify, Layout, ListRow, ListView,
    LocalNow, Node, NodeKind, Params, RankWeights, SearchMode, View, ViewEvent, ViewId,
    WidgetAnswer, WidgetContext, WidgetDecl, WidgetEvent, WidgetSize,
};
use tomakast_ui::LauncherController;

/// Ctrl+K, or Cmd+K on macOS.
const TOGGLE: &str = if cfg!(target_os = "macos") {
    "cmd-k"
} else {
    "ctrl-k"
};

fn action(id: &str, title: &str) -> Action {
    Action {
        id: id.into(),
        title: title.into(),
        shortcut: None,
    }
}

fn item(local: &str, title: &str) -> Item {
    Item {
        id: ItemId::new("fake", local),
        title: title.to_string(),
        subtitle: None,
        keywords: Vec::new(),
        icon: None,
        kind: ItemKind::Application,
        source: None,
        actions: vec![
            action("open", "Open"),
            action("reveal", "Reveal in Files"),
            action("copy", "Copy Path"),
        ],
    }
}

/// With an empty query: Files, Firefox, Terminal.
fn items() -> Vec<Item> {
    vec![
        item("firefox", "Firefox"),
        item("files", "Files"),
        item("terminal", "Terminal"),
    ]
}

fn hide() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::CloseWindow])
}

fn row(id: &str, title: &str) -> ListRow {
    ListRow {
        id: id.to_string(),
        section: None,
        title: title.to_string(),
        subtitle: None,
        icon: None,
        accessories: Vec::new(),
        detail_markdown: None,
        detail_fields: Vec::new(),
        aspect: None,
        actions: vec![action("pick", "Pick"), action("drop", "Drop")],
        pinned: false,
        missing: false,
    }
}

fn push_sub() -> anyhow::Result<Vec<Effect>> {
    sub(vec![row("alpha", "Alpha"), row("beta", "Beta")])
}

/// The sub list, its first row a pin whose file is gone.
fn push_sub_missing_first() -> anyhow::Result<Vec<Effect>> {
    let gone = ListRow {
        pinned: true,
        missing: true,
        ..row("alpha", "Alpha")
    };
    sub(vec![gone, row("beta", "Beta")])
}

fn sub(rows: Vec<ListRow>) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(ListView {
        filters: Vec::new(),
        id: ViewId("fake/sub".into()),
        title: "Sub".into(),
        placeholder: "Filter…".into(),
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

fn nothing(_: &ViewId, _: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![])
}

fn new_core() -> Core {
    Core::new(
        Store::open_in_memory().unwrap(),
        RankWeights::default(),
        LocalNow::now(),
    )
    .unwrap()
}

fn setup(cx: &mut TestAppContext, module: FakeModule) -> Rc<RefCell<Core>> {
    let mut core = new_core();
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

/// Waits for the next reply from a module worker and hands it to the UI.
fn deliver(cx: &mut TestAppContext, core: &Rc<RefCell<Core>>) {
    let ev = wait_event(&core.borrow().events());
    let update = core.borrow_mut().apply(ev, LocalNow::now());
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, cx| c.core_update(update, cx)));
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

fn row_titles(cx: &mut TestAppContext) -> Vec<String> {
    labels_by_role(cx, Role::ListItem)
}

/// Titles of the actions in the open panel; empty when there is none.
fn panel_titles(cx: &mut TestAppContext) -> Vec<String> {
    labels_by_role(cx, Role::MenuItem)
}

fn label_of(cx: &mut TestAppContext, id: &'static str) -> Option<String> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window
            .try_find(id)
            .map(|e| e.label().unwrap_or_default().to_string())
    })
    .unwrap()
}

fn panel_open(cx: &mut TestAppContext) -> bool {
    label_of(cx, "action-panel").is_some()
}

#[gpui_kit::test]
fn enter_runs_the_selected_action(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), hide);
    let calls: Arc<Mutex<Vec<(ItemId, String)>>> = module.calls.clone();
    let core = setup(cx, module);

    press(cx, TOGGLE);
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);

    assert_eq!(
        *calls.lock().unwrap(),
        [(ItemId::new("fake", "files"), "reveal".to_string())]
    );
    assert!(
        !is_visible(cx),
        "the module's CloseWindow hides the launcher"
    );
}

/// A click on an action's row runs it, as Enter on the selected row does.
#[gpui_kit::test]
fn a_click_on_an_action_runs_it(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), hide);
    let calls: Arc<Mutex<Vec<(ItemId, String)>>> = module.calls.clone();
    let core = setup(cx, module);
    press(cx, TOGGLE);

    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.click(("action", 2usize), cx)
    })
    .unwrap();
    cx.run_until_parked();
    deliver(cx, &core);

    assert_eq!(
        *calls.lock().unwrap(),
        [(ItemId::new("fake", "files"), "copy".to_string())]
    );
    assert!(
        !is_visible(cx),
        "the module's CloseWindow hides the launcher"
    );
}

#[gpui_kit::test]
fn typing_filters_the_actions_on_any_layout(cx: &mut TestAppContext) {
    setup(cx, FakeModule::new(items(), hide));

    press(cx, TOGGLE);
    type_text(cx, "cop");

    assert_eq!(panel_titles(cx), ["Copy Path"]);
    // The text went to the panel's filter, not to the root search.
    assert_eq!(row_titles(cx), ["Files", "Firefox", "Terminal"]);

    for _ in 0..3 {
        press(cx, "backspace");
    }
    assert_eq!(panel_titles(cx).len(), 4);
    // "copy" typed on the Russian layout.
    type_text(cx, "сщзн");
    assert_eq!(panel_titles(cx), ["Copy Path"]);
}

#[gpui_kit::test]
fn escape_closes_panel_not_view(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub).with_view_events(nothing);
    let core = setup(cx, module);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(label_of(cx, "view-header").as_deref(), Some("Sub"));

    press(cx, TOGGLE);
    assert!(panel_open(cx));
    press(cx, "escape");

    assert!(!panel_open(cx));
    assert!(is_visible(cx));
    assert_eq!(
        label_of(cx, "view-header").as_deref(),
        Some("Sub"),
        "the view is still on top"
    );
    assert_eq!(row_titles(cx), ["Alpha", "Beta"]);

    // The focus is back on the view's filter field: typing filters it.
    type_text(cx, "be");
    assert_eq!(row_titles(cx), ["Beta"]);
}

#[gpui_kit::test]
fn escape_closes_panel_on_root_then_hides(cx: &mut TestAppContext) {
    setup(cx, FakeModule::new(items(), hide));

    press(cx, TOGGLE);
    press(cx, "escape");
    assert!(!panel_open(cx));
    assert!(is_visible(cx));

    // Focus is back on the search field.
    type_text(cx, "fir");
    assert_eq!(row_titles(cx), ["Firefox"]);
    press(cx, "escape");
    assert!(!is_visible(cx));
}

#[gpui_kit::test]
fn toggle_without_a_selection_opens_nothing(cx: &mut TestAppContext) {
    setup(cx, FakeModule::new(items(), hide));
    type_text(cx, "zzzz");
    assert!(row_titles(cx).is_empty());

    press(cx, TOGGLE);

    assert!(!panel_open(cx));
    // Typing still goes to the search field.
    type_text(cx, "x");
    assert!(row_titles(cx).is_empty());
}

#[gpui_kit::test]
fn toggle_closes_the_panel(cx: &mut TestAppContext) {
    setup(cx, FakeModule::new(items(), hide));

    press(cx, TOGGLE);
    assert!(panel_open(cx));
    press(cx, TOGGLE);

    assert!(!panel_open(cx));
}

/// Enter runs nothing on a missing pin: its first action is Unpin, which is not Enter's.
#[gpui_kit::test]
fn enter_on_a_missing_pin_does_nothing(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub_missing_first).with_view_events(nothing);
    let events = module.view_events.clone();
    let core = setup(cx, module);
    press(cx, "enter");
    deliver(cx, &core);

    press(cx, "enter");
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);

    assert_eq!(
        *events.lock().unwrap(),
        [(
            ViewId("fake/sub".into()),
            ViewEvent::ActionChosen {
                row_id: "beta".into(),
                action_id: "pick".into()
            }
        )]
    );
}

#[gpui_kit::test]
fn pushed_view_panel_sends_action_chosen(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub).with_view_events(nothing);
    let events = module.view_events.clone();
    let core = setup(cx, module);
    press(cx, "enter");
    deliver(cx, &core);

    press(cx, "down");
    press(cx, TOGGLE);
    assert_eq!(panel_titles(cx), ["Pick", "Drop"]);
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);

    assert_eq!(
        *events.lock().unwrap(),
        [(
            ViewId("fake/sub".into()),
            ViewEvent::ActionChosen {
                row_id: "beta".into(),
                action_id: "drop".into()
            }
        )]
    );
    assert!(!panel_open(cx), "running an action closes the panel");
}

/// Enter while an action of the same provider is pending is ignored, in the
/// panel too: the action runs once.
#[gpui_kit::test]
fn panel_enter_respects_the_pending_action_gate(cx: &mut TestAppContext) {
    fn nothing_happens() -> anyhow::Result<Vec<Effect>> {
        Ok(vec![])
    }
    let module = FakeModule::new(items(), nothing_happens);
    let calls: Arc<Mutex<Vec<(ItemId, String)>>> = module.calls.clone();
    let core = setup(cx, module);

    press(cx, "enter"); // "open" is pending: its reply is not delivered yet
    press(cx, TOGGLE);
    press(cx, "down");
    press(cx, "enter");

    assert!(panel_open(cx), "a gated Enter leaves the panel open");
    deliver(cx, &core);
    assert_eq!(
        *calls.lock().unwrap(),
        [(ItemId::new("fake", "files"), "open".to_string())]
    );
}

/// After a new root query the selection goes to the first row that is not a
/// held answer to the previous query, so a quick Enter runs the first real
/// match.
#[gpui_kit::test]
fn new_query_selects_the_first_non_held_row(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), hide).with_search(vec![item("answer", "= 42")]);
    let calls: Arc<Mutex<Vec<(ItemId, String)>>> = module.calls.clone();
    let core = setup(cx, module);
    type_text(cx, "f");
    // Replies to the searches for "" and "f" may come first.
    while row_titles(cx).len() < 3 {
        deliver(cx, &core);
    }
    assert_eq!(row_titles(cx), ["= 42", "Files", "Firefox"]);

    // The answer is held while "fi" is searched, still above the real matches.
    type_text(cx, "i");
    assert_eq!(row_titles(cx), ["= 42", "Files", "Firefox"]);
    press(cx, "enter");

    while calls.lock().unwrap().is_empty() {
        deliver(cx, &core);
    }
    assert_eq!(
        *calls.lock().unwrap(),
        [(ItemId::new("fake", "files"), "open".to_string())]
    );
}

/// An empty column.
fn blank(_: &str, _: &WidgetContext) -> anyhow::Result<Frame> {
    let layout = Layout {
        padding: Edges {
            top: 0.,
            right: 0.,
            bottom: 0.,
            left: 0.,
        },
        gap: 0.,
        align: Align::Start,
        justify: Justify::Start,
    };
    Ok(Frame {
        nodes: vec![Node {
            id: String::new(),
            parent: None,
            grow: 0.,
            width: None,
            height: None,
            kind: NodeKind::Column(layout),
        }],
        animate: false,
        actions: vec![],
        images: vec![],
    })
}

/// Delivers core events until no source owes the latest search its tiles.
fn deliver_answers(cx: &mut TestAppContext, core: &Rc<RefCell<Core>>) {
    while core.borrow().widget_answers_pending() {
        deliver(cx, core);
    }
}

/// The launcher's "Add to Home" is the launcher's own entry, not an action id: a plugin
/// action titled the same, with the id `add-to-home`, is the plugin's action and touches
/// no Home.
#[gpui_kit::test]
fn a_plugin_action_named_like_the_launcher_action_does_not_add_to_home(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), hide)
        .with_search(vec![])
        .with_widgets(vec![WidgetDecl {
            id: "tile".into(),
            title: "Tile".into(),
            sizes: vec![WidgetSize::Single],
            params: vec![],
        }])
        .with_widget_answers(vec![WidgetAnswer {
            widget: "tile".into(),
            params: Params::from([]),
            size: None,
            actions: vec![action("add-to-home", "Add to Home")],
        }])
        .with_render(blank);
    let events = module.widget_events.clone();
    let core = setup(cx, module);
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "# mine\n").unwrap();
    core.borrow_mut().set_config_file(config.clone());
    type_text(cx, "tile");
    deliver_answers(cx, &core);

    press(cx, TOGGLE);
    assert_eq!(panel_titles(cx), ["Add to Home", "Add to Home"]);
    press(cx, "enter");

    while events
        .lock()
        .unwrap()
        .iter()
        .all(|(_, _, e)| !matches!(e, WidgetEvent::Action { .. }))
    {
        deliver(cx, &core);
    }
    let actions: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|(_, _, event)| match event {
            WidgetEvent::Action { action, .. } => Some(action.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(actions, ["add-to-home"], "the plugin's own action");
    assert!(core.borrow().home().is_empty());
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "# mine\n");
    assert_eq!(label_of(cx, "launcher-toast"), None);
}

/// The settings controller with `catalog`, and the pages `open_settings` was asked for.
fn settings_with(
    cx: &mut TestAppContext,
    core: &Rc<RefCell<Core>>,
    catalog: tomakast_core::PluginCatalog,
) -> Rc<RefCell<Vec<Option<String>>>> {
    let opened: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    let record = opened.clone();
    cx.update(|cx| {
        let mut controller = tomakast_ui::SettingsController::new(
            std::path::PathBuf::from("config.toml"),
            core.clone(),
        );
        controller.set_catalog(catalog, cx);
        cx.set_global(controller);
        cx.set_global(tomakast_ui::OpenSettingsHook(Rc::new(move |page, _| {
            record.borrow_mut().push(page)
        })));
    });
    opened
}

fn fake_plugin(commands: Vec<tomakast_core::CatalogCommand>) -> tomakast_core::PluginCatalog {
    tomakast_core::PluginCatalog {
        plugins: vec![tomakast_core::CatalogPlugin {
            id: "fake".into(),
            name: "Fake".into(),
            version: "1.0.0".into(),
            author: None,
            state: tomakast_core::PluginState::Running,
            preferences: vec![],
            commands,
            widgets: vec![],
            param_titles: vec![],
        }],
        unavailable: None,
    }
}

/// A root row's panel offers "Plugin Settings" only for a plugin the catalog lists with
/// commands or preferences; there it hides the launcher and opens the settings window on the
/// plugin's page.
#[gpui_kit::test]
fn plugin_settings_is_offered_for_a_listed_plugin_with_something_to_set(cx: &mut TestAppContext) {
    let command = tomakast_core::CatalogCommand {
        id: "files".into(),
        title: "Files".into(),
        icon: None,
    };
    // The offering case last: it hides the launcher.
    let cases = [
        (
            "a provider the catalog does not list",
            tomakast_core::PluginCatalog::default(),
            false,
        ),
        ("a plugin with nothing to set", fake_plugin(vec![]), false),
        ("a plugin with a command", fake_plugin(vec![command]), true),
    ];
    let core = setup(cx, FakeModule::new(items(), hide));
    let opened = settings_with(cx, &core, Default::default());
    for (case, catalog, offered) in cases {
        cx.update(|cx| {
            cx.update_global::<tomakast_ui::SettingsController, _>(|c, cx| {
                c.set_catalog(catalog, cx)
            })
        });
        press(cx, TOGGLE);
        let mut expected = vec!["Open", "Reveal in Files", "Copy Path", "Pin"];
        if offered {
            expected.push("Plugin Settings");
        }
        assert_eq!(panel_titles(cx), expected, "{case}");
        if !offered {
            press(cx, TOGGLE);
            continue;
        }
        type_text(cx, "plugin settings");
        press(cx, "enter");
        assert_eq!(
            *opened.borrow(),
            [Some("plugin:fake".to_string())],
            "{case}"
        );
        assert!(!is_visible(cx), "{case}");
    }
}
