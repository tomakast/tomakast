//! Headless tests of item hotkeys in the launcher: the panel entry, the row chips and the
//! recorder. Set up like `action_panel.rs`.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, BorrowAppContext as _, QuitMode, Role, TestAppContext,
};
use tomakast_core::hotkeys::{HotkeyOrigin, HotkeyState, HotkeyTable, HotkeyTarget, ItemHotkey};
use tomakast_core::index::Action;
use tomakast_core::store::Store;
use tomakast_core::testing::{FakeModule, wait_event};
use tomakast_core::{
    Core, Effect, Hotkey, Item, ItemId, ItemKind, ListRow, ListView, LocalNow, RankWeights,
    SearchMode, View, ViewId,
};
use tomakast_ui::{HotkeyRequests, LauncherController};

const TOGGLE: &str = if cfg!(target_os = "macos") {
    "cmd-k"
} else {
    "ctrl-k"
};

type Requests = Rc<RefCell<Vec<(ItemId, Option<Hotkey>)>>>;

struct FakeRequests(Requests);

impl HotkeyRequests for FakeRequests {
    fn assign(&self, target: HotkeyTarget, hotkey: Option<Hotkey>, origin: HotkeyOrigin) {
        let HotkeyTarget::Item(item) = target else {
            panic!("the launcher's recorder sets item hotkeys");
        };
        assert_eq!(origin, HotkeyOrigin::Launcher);
        self.0.borrow_mut().push((item, hotkey));
    }
}

fn hk(s: &str) -> Hotkey {
    Hotkey::parse(s).unwrap()
}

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
        actions: vec![action("open", "Open"), action("reveal", "Reveal in Files")],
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

fn push_sub() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(ListView {
        filters: Vec::new(),
        id: ViewId("fake/sub".into()),
        title: "Sub".into(),
        placeholder: "Filter…".into(),
        search: SearchMode::CoreFilter,
        query: String::new(),
        revision: 0,
        rows: vec![ListRow {
            id: "alpha".into(),
            section: None,
            title: "Alpha".into(),
            subtitle: None,
            icon: None,
            accessories: Vec::new(),
            detail_markdown: None,
            detail_fields: Vec::new(),
            aspect: None,
            actions: vec![action("pick", "Pick")],
            pinned: false,
            missing: false,
        }],
        show_detail: false,
        layout: tomakast_core::ListLayout::Rows,
        footer_action: None,
        busy: false,
    }))])
}

fn new_core() -> Core {
    Core::new(
        Store::open_in_memory().unwrap(),
        RankWeights::default(),
        LocalNow::now(),
    )
    .unwrap()
}

/// The launcher open over `module`'s items; `requests` (when given) are hotkey support.
fn setup(
    cx: &mut TestAppContext,
    module: FakeModule,
    requests: Option<Requests>,
) -> Rc<RefCell<Core>> {
    let mut core = new_core();
    core.register(Box::new(module));
    core.start_modules();
    let ev = wait_event(&core.events());
    core.apply(ev, LocalNow::now());
    let core = Rc::new(RefCell::new(core));
    cx.update(|cx| {
        cx.set_quit_mode(QuitMode::Explicit);
        tomakast_ui::init(cx);
        let mut controller = LauncherController::new(core.clone());
        if let Some(requests) = requests {
            controller.set_hotkey_requests(Rc::new(FakeRequests(requests)));
        }
        cx.set_global(controller);
    });
    show(cx);
    core
}

fn show(cx: &mut TestAppContext) {
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, cx| c.show(cx)));
    cx.run_until_parked();
}

fn hide(cx: &mut TestAppContext) {
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, cx| c.hide(cx)));
    cx.run_until_parked();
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

fn panel_titles(cx: &mut TestAppContext) -> Vec<String> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window
            .find_all_by_role(Role::MenuItem)
            .iter()
            .filter_map(|e| e.label().map(str::to_string))
            .collect()
    })
    .unwrap()
}

fn has_label(cx: &mut TestAppContext, label: &str) -> bool {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn set_table(cx: &mut TestAppContext, table: HotkeyTable) {
    cx.update(|cx| {
        cx.update_global::<LauncherController, _>(|c, cx| c.set_hotkey_table(table, cx))
    });
    cx.run_until_parked();
}

fn table_with(local: &str, hotkey: &str, state: HotkeyState) -> HotkeyTable {
    HotkeyTable {
        launcher: Some(hk("alt+space")),
        items: vec![ItemHotkey {
            item: ItemId::new("fake", local),
            hotkey: hk(hotkey),
            state,
        }],
        ..HotkeyTable::default()
    }
}

fn nothing(_: &ViewId, _: tomakast_core::ViewEvent) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![])
}

fn closes() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::CloseWindow])
}

/// The panel of an indexed root item ends with its hotkey entry: "Assign Hotkey…", or
/// "Change Hotkey…" once the item has one. No entry without hotkey support, nor for the rows
/// of a pushed view.
#[test]
fn hotkey_entry_is_last_for_an_indexed_root_item_only() {
    // (case, hotkey support, a pushed view's rows, the panel, the panel once Files has a hotkey)
    type Panel = &'static [&'static str];
    let cases: [(&str, bool, bool, Panel, Option<Panel>); 3] = [
        (
            "an indexed root item",
            true,
            false,
            &["Open", "Reveal in Files", "Pin", "Assign Hotkey…"],
            Some(&["Open", "Reveal in Files", "Pin", "Change Hotkey…"]),
        ),
        (
            "no hotkey support",
            false,
            false,
            &["Open", "Reveal in Files", "Pin"],
            None,
        ),
        ("a row of a pushed view", true, true, &["Pick"], None),
    ];
    for (case, support, pushed, panel, with_hotkey) in cases {
        let cx = &mut TestAppContext::single();
        let module = match pushed {
            true => FakeModule::new(items(), push_sub).with_view_events(nothing),
            false => FakeModule::new(items(), closes),
        };
        let core = setup(cx, module, support.then(Requests::default));
        if pushed {
            press(cx, "enter");
            deliver(cx, &core);
        }
        press(cx, TOGGLE);
        assert_eq!(panel_titles(cx), panel, "{case}");
        let Some(with_hotkey) = with_hotkey else {
            continue;
        };
        press(cx, TOGGLE);
        // Files is the first row of the empty query.
        set_table(
            cx,
            table_with("files", "ctrl+alt+f", HotkeyState::Active { trigger: None }),
        );
        press(cx, TOGGLE);
        assert_eq!(panel_titles(cx), with_hotkey, "{case}");
    }
}

/// A row shows its hotkey, and how it stands when it is not active; a leader hotkey shows
/// as `Leader+…`, off while no leader key is set.
#[gpui_kit::test]
fn row_shows_its_hotkey_and_its_state(cx: &mut TestAppContext) {
    setup(
        cx,
        FakeModule::new(items(), closes),
        Some(Requests::default()),
    );
    let mut with_leader = table_with("files", "leader+f", HotkeyState::Active { trigger: None });
    with_leader.leader = Some(hk("f12"));
    let state = |state| table_with("files", "ctrl+alt+f", state);
    let cases = [
        (
            state(HotkeyState::Active { trigger: None }),
            "Hotkey Ctrl+Alt+F",
        ),
        (
            state(HotkeyState::AfterRestart),
            "Hotkey Ctrl+Alt+F (after restart)",
        ),
        (state(HotkeyState::Off), "Hotkey Ctrl+Alt+F (off)"),
        (
            state(HotkeyState::Refused {
                reason: "used by kitty: Launch".into(),
            }),
            "Hotkey Ctrl+Alt+F (not set: used by kitty: Launch)",
        ),
        (with_leader, "Hotkey Leader+F"),
        (
            table_with("files", "leader+f", HotkeyState::NoLeader),
            "Hotkey Leader+F (off: no leader key set)",
        ),
    ];
    for (table, label) in cases {
        set_table(cx, table);
        assert!(has_label(cx, label), "{label}");
    }
}

#[gpui_kit::test]
fn notice_while_hidden_shows_at_next_open(cx: &mut TestAppContext) {
    setup(
        cx,
        FakeModule::new(items(), closes),
        Some(Requests::default()),
    );
    hide(cx);
    cx.update(|cx| {
        cx.update_global::<LauncherController, _>(|c, cx| {
            c.hotkey_notice(
                "Ctrl+Alt+T for Kitty: used by kitty: Launch; nothing changed".into(),
                cx,
            )
        })
    });
    show(cx);
    assert!(has_label(
        cx,
        "Ctrl+Alt+T for Kitty: used by kitty: Launch; nothing changed"
    ));
}

/// Ctrl+K on the first row (Files), then the hotkey entry, which is last.
fn open_recorder(cx: &mut TestAppContext) {
    press(cx, TOGGLE);
    let entries = panel_titles(cx).len();
    for _ in 1..entries {
        press(cx, "down");
    }
    press(cx, "enter");
}

fn recording(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| cx.global::<LauncherController>().is_recording(cx))
}

/// Each press shows the combination it makes, or why it cannot be one; the launcher's own
/// keys are recorded too.
#[gpui_kit::test]
fn recorder_shows_each_pressed_combination_or_why_not(cx: &mut TestAppContext) {
    setup(
        cx,
        FakeModule::new(items(), closes),
        Some(Requests::default()),
    );
    open_recorder(cx);
    assert!(recording(cx));
    assert!(has_label(cx, "Press a combination…"));
    let panel_key = if cfg!(target_os = "macos") {
        "Super+K"
    } else {
        "Ctrl+K"
    };
    let cases = [
        ("ctrl-alt-t", "Ctrl+Alt+T"),
        // The panel key is recorded, not acted on.
        (TOGGLE, panel_key),
        ("t", "Add Ctrl, Alt or Super."),
        // How GPUI reports Ctrl+Shift+1 on a US layout.
        ("ctrl-!", "Ctrl+Shift+1"),
        // Named as its chip names it.
        ("ctrl-е", "Е cannot be a hotkey."),
    ];
    for (key, shown) in cases {
        press(cx, key);
        assert!(recording(cx), "{key}");
        assert!(has_label(cx, shown), "{key}: {shown}");
    }
}

#[gpui_kit::test]
fn recorder_saves_on_enter(cx: &mut TestAppContext) {
    let requests = Requests::default();
    setup(cx, FakeModule::new(items(), closes), Some(requests.clone()));
    open_recorder(cx);
    press(cx, "ctrl-alt-t");
    press(cx, "enter");
    assert_eq!(
        *requests.borrow(),
        [(ItemId::new("fake", "files"), Some(hk("ctrl+alt+t")))]
    );
    assert!(!recording(cx));
}

#[gpui_kit::test]
fn recorder_refuses_a_taken_combination(cx: &mut TestAppContext) {
    let requests = Requests::default();
    setup(cx, FakeModule::new(items(), closes), Some(requests.clone()));
    set_table(
        cx,
        table_with(
            "firefox",
            "ctrl+alt+t",
            HotkeyState::Active { trigger: None },
        ),
    );
    open_recorder(cx);
    press(cx, "ctrl-alt-t");
    press(cx, "enter");
    assert!(requests.borrow().is_empty());
    assert!(recording(cx));
    assert!(has_label(
        cx,
        "Already set on \"Firefox\". Clear it there first."
    ));
}

#[gpui_kit::test]
fn backspace_clears(cx: &mut TestAppContext) {
    let requests = Requests::default();
    setup(cx, FakeModule::new(items(), closes), Some(requests.clone()));
    set_table(
        cx,
        table_with("files", "ctrl+alt+f", HotkeyState::Active { trigger: None }),
    );
    open_recorder(cx);
    press(cx, "backspace");
    assert_eq!(*requests.borrow(), [(ItemId::new("fake", "files"), None)]);
    assert!(!recording(cx));
}

#[gpui_kit::test]
fn escape_returns_to_the_panel(cx: &mut TestAppContext) {
    setup(
        cx,
        FakeModule::new(items(), closes),
        Some(Requests::default()),
    );
    open_recorder(cx);
    press(cx, "escape");
    assert!(!recording(cx));
    assert_eq!(
        panel_titles(cx),
        ["Open", "Reveal in Files", "Pin", "Assign Hotkey…"]
    );
}

#[gpui_kit::test]
fn a_fired_hotkey_is_recorded(cx: &mut TestAppContext) {
    setup(
        cx,
        FakeModule::new(items(), closes),
        Some(Requests::default()),
    );
    set_table(
        cx,
        table_with(
            "firefox",
            "ctrl+alt+t",
            HotkeyState::Active { trigger: None },
        ),
    );
    open_recorder(cx);
    cx.update(|cx| {
        cx.update_global::<LauncherController, _>(|c, cx| c.recorded_press(hk("ctrl+alt+t"), cx))
    });
    cx.run_until_parked();
    assert!(has_label(cx, "Ctrl+Alt+T"));
    assert!(has_label(
        cx,
        "Already set on \"Firefox\". Clear it there first."
    ));
}

#[gpui_kit::test]
fn recorder_explains_unavailable_hotkeys(cx: &mut TestAppContext) {
    setup(
        cx,
        FakeModule::new(items(), closes),
        Some(Requests::default()),
    );
    set_table(
        cx,
        HotkeyTable {
            unavailable: Some("TOMAKAST_NO_KEYBOARD=1".into()),
            ..HotkeyTable::default()
        },
    );
    open_recorder(cx);
    assert!(has_label(
        cx,
        "Hotkeys are not available here: bind \"tomakast run fake/files\" in your system settings."
    ));
    assert!(has_label(cx, "Copy"));
}

fn leader_table(leader: &str) -> HotkeyTable {
    HotkeyTable {
        launcher: Some(hk("alt+space")),
        leader: Some(Hotkey::parse_leader(leader).unwrap()),
        ..HotkeyTable::default()
    }
}

#[gpui_kit::test]
fn leader_down_records_leader_plus_key(cx: &mut TestAppContext) {
    let requests = Requests::default();
    setup(cx, FakeModule::new(items(), closes), Some(requests.clone()));
    set_table(cx, leader_table("F12"));
    open_recorder(cx);
    let taken =
        cx.update(|cx| cx.update_global::<LauncherController, _>(|c, cx| c.leader_pressed(cx)));
    cx.run_until_parked();
    assert!(taken, "the open recorder takes the leader");
    assert!(has_label(cx, "Leader + …"));
    press(cx, "f");
    assert!(has_label(cx, "Leader+F"));
    press(cx, "enter");
    assert_eq!(
        *requests.borrow(),
        [(ItemId::new("fake", "files"), Some(hk("leader+f")))]
    );
}

#[gpui_kit::test]
fn the_leader_is_not_taken_without_a_recorder(cx: &mut TestAppContext) {
    setup(
        cx,
        FakeModule::new(items(), closes),
        Some(Requests::default()),
    );
    set_table(cx, leader_table("F12"));
    let taken = cx.update(|cx| {
        cx.update_global::<LauncherController, _>(|c, cx| {
            c.leader_pressed(cx) || c.leader_released(cx)
        })
    });
    assert!(!taken);
}

#[gpui_kit::test]
fn a_ctrl_leader_records_ctrl_f_as_leader_f(cx: &mut TestAppContext) {
    let requests = Requests::default();
    setup(cx, FakeModule::new(items(), closes), Some(requests.clone()));
    set_table(cx, leader_table("Ctrl"));
    open_recorder(cx);
    press(cx, "ctrl-f");
    assert!(has_label(cx, "Leader+F"));
    press(cx, "enter");
    assert_eq!(
        *requests.borrow(),
        [(ItemId::new("fake", "files"), Some(hk("leader+f")))]
    );
}

#[gpui_kit::test]
fn a_released_leader_ends_leader_plus_key(cx: &mut TestAppContext) {
    setup(
        cx,
        FakeModule::new(items(), closes),
        Some(Requests::default()),
    );
    set_table(cx, leader_table("F12"));
    open_recorder(cx);
    cx.update(|cx| {
        cx.update_global::<LauncherController, _>(|c, cx| {
            c.leader_pressed(cx);
            c.leader_released(cx);
        })
    });
    cx.run_until_parked();
    assert!(has_label(cx, "Press a combination…"));
    press(cx, "ctrl-alt-t");
    assert!(has_label(cx, "Ctrl+Alt+T"));
}
