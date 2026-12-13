//! Headless tests of the view stack: pushed list views, effects and toasts.
//!
//! As in `launcher_view.rs`, module calls run on real worker threads and the
//! test thread hands each reply to the controller, as the daemon does.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, BorrowAppContext as _, QuitMode, Role, ScrollDelta,
    TestAppContext, point, px,
};
use tomakast_core::index::Action;
use tomakast_core::store::Store;
use tomakast_core::testing::{FakeModule, Gate, wait_event};
use tomakast_core::{
    Core, CoreUpdate, DetailField, DetailView, Effect, Icon, Item, ItemId, ItemKind, ListRow,
    ListView, LocalNow, RankWeights, ReadingKind, ScratchpadView, SearchMode, Toast, ToastKind,
    View, ViewEvent, ViewId,
};
use tomakast_ui::{LauncherController, LauncherView};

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

/// Sorted by title with an empty query: Files, Firefox, Terminal.
/// A module's answer to an action: the view it pushes.
type Push = fn() -> anyhow::Result<Vec<Effect>>;

fn items() -> Vec<Item> {
    vec![
        item("firefox", "Firefox"),
        item("files", "Files"),
        item("terminal", "Terminal"),
    ]
}

fn row(id: &str, title: &str, section: Option<&str>) -> ListRow {
    ListRow {
        id: id.to_string(),
        section: section.map(str::to_string),
        title: title.to_string(),
        subtitle: None,
        icon: None,
        accessories: Vec::new(),
        detail_markdown: Some(format!("About {title}")),
        detail_fields: Vec::new(),
        aspect: None,
        actions: vec![Action {
            id: "pick".into(),
            title: "Pick".into(),
            shortcut: None,
        }],
        pinned: false,
        missing: false,
    }
}

fn list(title: &str, search: SearchMode, rows: Vec<ListRow>) -> ListView {
    ListView {
        filters: Vec::new(),
        id: ViewId("fake/sub".into()),
        title: title.to_string(),
        placeholder: "Filter…".into(),
        search,
        query: String::new(),
        revision: 0,
        rows,
        show_detail: false,
        layout: tomakast_core::ListLayout::Rows,
        footer_action: None,
        busy: false,
    }
}

fn sub_rows() -> Vec<ListRow> {
    vec![
        row("alpha", "Alpha", None),
        row("beta", "Beta", None),
        row("gamma", "Gamma", None),
    ]
}

fn push_sub() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(
        "Sub",
        SearchMode::CoreFilter,
        sub_rows(),
    )))])
}

fn push_module_list() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(
        "Search",
        SearchMode::Module,
        sub_rows(),
    )))])
}

fn push_sections() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(
        "Sections",
        SearchMode::CoreFilter,
        vec![
            row("a1", "One", Some("A")),
            row("a2", "Two", Some("A")),
            row("b1", "Three", Some("B")),
        ],
    )))])
}

fn push_detail_list_without_detail() -> anyhow::Result<Vec<Effect>> {
    let mut rows = sub_rows();
    rows[0].detail_markdown = None;
    rows[1].detail_markdown = Some(String::new());
    rows[2].detail_markdown = Some("[a]: http://x".into());
    let mut view = list("Details", SearchMode::CoreFilter, rows);
    view.show_detail = true;
    Ok(vec![Effect::PushView(View::List(view))])
}

fn hide() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::CloseWindow])
}

fn nothing() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![])
}

fn success_toast() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::Toast(Toast {
        kind: ToastKind::Success,
        title: "Saved".into(),
        message: None,
    })])
}

fn replace_with_gamma() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::ReplaceItems(vec![item("gamma", "Gamma")])])
}

fn pop() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PopView])
}

fn copy_x() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::CopyText("x".into())])
}

/// Answers each query of a `Module` list with one row named after the text,
/// tagged with the query's revision.
fn echo_query(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::QueryChanged { revision, text, .. } = event else {
        return Ok(vec![]);
    };
    let mut reply = list(
        "Search",
        SearchMode::Module,
        vec![row("r", &format!("{text} result"), None)],
    );
    reply.id = view.clone();
    reply.revision = revision;
    reply.query = text;
    Ok(vec![Effect::UpdateView(View::List(reply))])
}

/// Like [`echo_query`], with a toast naming the text.
fn echo_with_toast(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let text = match &event {
        ViewEvent::QueryChanged { text, .. } => text.clone(),
        _ => String::new(),
    };
    let mut effects = echo_query(view, event)?;
    effects.push(Effect::Toast(Toast {
        kind: ToastKind::Success,
        title: format!("{text} done"),
        message: None,
    }));
    Ok(effects)
}

/// `ActionChosen` pops the view.
fn pop_on_action(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    match event {
        ViewEvent::ActionChosen { .. } => Ok(vec![Effect::PopView]),
        _ => Ok(vec![]),
    }
}

/// Answers every query with a toast and a pushed view.
fn noisy_reply(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::QueryChanged { .. } = event else {
        return Ok(vec![]);
    };
    let mut next = list("Next", SearchMode::CoreFilter, sub_rows());
    next.id = ViewId("fake/next".into());
    Ok(vec![
        Effect::Toast(Toast {
            kind: ToastKind::Success,
            title: "late".into(),
            message: None,
        }),
        Effect::PushView(View::List(next)),
    ])
}

/// Inserts a row above the others on every query.
fn insert_on_query(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::QueryChanged { revision, .. } = event else {
        return Ok(vec![]);
    };
    let mut rows = vec![row("new", "New", None)];
    rows.extend(sub_rows());
    let mut reply = list("Search", SearchMode::Module, rows);
    reply.id = view.clone();
    reply.revision = revision;
    Ok(vec![Effect::UpdateView(View::List(reply))])
}

/// Answers every query with the sub rows minus the one the query names ("b" drops Beta,
/// "g" drops Gamma).
fn drop_named_row_on_query(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::QueryChanged { revision, text, .. } = event else {
        return Ok(vec![]);
    };
    let rows = sub_rows()
        .into_iter()
        .filter(|r| !r.id.starts_with(text.as_str()))
        .collect();
    let mut reply = list("Search", SearchMode::Module, rows);
    reply.id = view.clone();
    reply.revision = revision;
    Ok(vec![Effect::UpdateView(View::List(reply))])
}

fn fail_on_action(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    match event {
        ViewEvent::ActionChosen { .. } => Err(anyhow::anyhow!("broken")),
        _ => Ok(vec![]),
    }
}

fn new_core() -> Core {
    Core::new(
        Store::open_in_memory().unwrap(),
        RankWeights::default(),
        LocalNow::now(),
    )
    .unwrap()
}

/// Initializes the UI over a core with `module` once it has published its
/// items, and shows the launcher.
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
    show(cx);
    core
}

/// Like [`setup`], over several modules.
fn setup_modules(cx: &mut TestAppContext, modules: Vec<FakeModule>) -> Rc<RefCell<Core>> {
    let mut core = new_core();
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
        tomakast_ui::init(cx);
        cx.set_global(LauncherController::new(core.clone()));
    });
    show(cx);
    core
}

/// The next reply of a module worker, applied to the core.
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

fn show(cx: &mut TestAppContext) {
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

/// Accessible labels of the rendered rows of the visible view, top to bottom.
fn row_titles(cx: &mut TestAppContext) -> Vec<String> {
    labels_by_role(cx, Role::ListItem)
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

fn value_of(cx: &mut TestAppContext, id: &'static str) -> String {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).value().unwrap_or_default().to_string()
    })
    .unwrap()
}

fn header(cx: &mut TestAppContext) -> Option<String> {
    label_of(cx, "view-header")
}

fn toast(cx: &mut TestAppContext) -> Option<String> {
    label_of(cx, "launcher-toast")
}

/// Shows the launcher over `module` and opens its sub-view with Enter on Files.
fn pushed(cx: &mut TestAppContext, module: FakeModule) -> Rc<RefCell<Core>> {
    let core = setup(cx, module);
    press(cx, "enter");
    deliver(cx, &core);
    core
}

/// Escape pops a pushed view (its filter text with it), then hides; the next show is the
/// root with an empty query.
#[gpui_kit::test]
fn escape_pops_then_hides(cx: &mut TestAppContext) {
    pushed(cx, FakeModule::new(items(), push_sub));
    assert_eq!(header(cx).as_deref(), Some("Sub"));
    assert_eq!(row_titles(cx), ["Alpha", "Beta", "Gamma"]);
    type_text(cx, "be");
    assert_eq!(row_titles(cx), ["Beta"]);

    press(cx, "escape");
    assert!(is_visible(cx));
    assert_eq!(header(cx), None);
    assert_eq!(value_of(cx, "launcher-input"), "");
    assert_eq!(row_titles(cx), ["Files", "Firefox", "Terminal"]);

    press(cx, "escape");
    assert!(!is_visible(cx));

    show(cx);
    assert!(is_visible(cx));
    assert_eq!(header(cx), None);
    assert_eq!(value_of(cx, "launcher-input"), "");
    assert_eq!(row_titles(cx), ["Files", "Firefox", "Terminal"]);
}

/// Replies to older revisions of the query, in any order, are dropped: they change neither
/// the rows nor the query typed since.
#[gpui_kit::test]
fn late_reply_does_not_clobber_query(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_module_list).with_view_events(echo_query);
    let core = pushed(cx, module);
    type_text(cx, "a");
    type_text(cx, "b");
    type_text(cx, "c");
    let r1 = next_update(&core);
    let r2 = next_update(&core);
    let r3 = next_update(&core);

    // The newest reply first, then the older ones.
    hand(cx, r3);
    hand(cx, r1);
    hand(cx, r2);

    assert_eq!(value_of(cx, "list-input"), "abc");
    assert_eq!(row_titles(cx), ["abc result"]);
}

#[gpui_kit::test]
fn module_list_query_carries_readings(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_module_list).with_view_events(echo_query);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    type_text(cx, "ашкуащч");
    deliver(cx, &core);

    let events = events.lock().unwrap();
    let Some((_, ViewEvent::QueryChanged { readings, .. })) = events.last() else {
        panic!("no QueryChanged: {events:?}");
    };
    assert!(
        readings
            .iter()
            .any(|r| r.kind == ReadingKind::Layout && r.text == "firefox"),
        "{readings:?}"
    );
}

#[gpui_kit::test]
fn module_list_sends_query_changed_with_revisions(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_module_list).with_view_events(echo_query);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    type_text(cx, "a");
    type_text(cx, "b");
    deliver(cx, &core);
    deliver(cx, &core);

    let view = ViewId("fake/sub".into());
    assert_eq!(
        *events.lock().unwrap(),
        [
            (
                view.clone(),
                ViewEvent::QueryChanged {
                    revision: 1,
                    text: "a".into(),
                    readings: vec![],
                }
            ),
            (
                view,
                ViewEvent::QueryChanged {
                    revision: 2,
                    text: "ab".into(),
                    readings: vec![],
                }
            ),
        ]
    );
}

/// A `CoreFilter` list filters locally, with no event to the module, and matches a query
/// typed on the wrong layout.
#[test]
fn core_filter_list_filters_locally() {
    let cases: [(&str, Push, &str, &str); 2] = [
        ("a query", push_sub, "ga", "Gamma"),
        // "Firefox" typed on the Russian layout.
        ("the wrong layout", push_browsers, "ашкуащч", "Firefox"),
    ];
    for (case, push, query, found) in cases {
        let cx = &mut TestAppContext::single();
        let module = FakeModule::new(items(), push);
        let events = module.view_events.clone();
        pushed(cx, module);

        type_text(cx, query);

        assert_eq!(row_titles(cx), [found], "{case}");
        assert!(
            events.lock().unwrap().is_empty(),
            "{case}: no event to the module"
        );
    }
}

fn push_browsers() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::List(list(
        "Browsers",
        SearchMode::CoreFilter,
        vec![row("ff", "Firefox", None), row("fi", "Files", None)],
    )))])
}

#[gpui_kit::test]
fn enter_in_list_sends_action_chosen(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub).with_view_events(pop_on_action);
    let events = module.view_events.clone();
    let core = pushed(cx, module);

    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);
    // The reply to the `Closed` of the popped view.
    deliver(cx, &core);

    assert_eq!(
        *events.lock().unwrap(),
        [
            (
                ViewId("fake/sub".into()),
                ViewEvent::ActionChosen {
                    row_id: "beta".into(),
                    action_id: "pick".into()
                }
            ),
            (ViewId("fake/sub".into()), ViewEvent::Closed)
        ]
    );
    // The module answered with PopView.
    assert_eq!(header(cx), None);
    assert_eq!(row_titles(cx), ["Files", "Firefox", "Terminal"]);
}

/// After an `UpdateView` the selection keeps its row; if the row went, the one now at its
/// index, or the last row when the selected one was last.
#[test]
fn update_view_keeps_the_selection() {
    // (case, the module's update, the query that brings it, Downs, rows after it, Enter's row)
    type Case = (
        &'static str,
        tomakast_core::testing::ViewHandler,
        &'static str,
        usize,
        &'static [&'static str],
        &'static str,
    );
    let cases: [Case; 3] = [
        (
            "a row inserted above",
            insert_on_query,
            "x",
            1,
            &["New", "Alpha", "Beta", "Gamma"],
            "beta",
        ),
        (
            "the selected row goes",
            drop_named_row_on_query,
            "b",
            1,
            &["Alpha", "Gamma"],
            "gamma",
        ),
        (
            "the selected last row goes",
            drop_named_row_on_query,
            "g",
            2,
            &["Alpha", "Beta"],
            "beta",
        ),
    ];
    for (case, update, query, downs, rows, chosen) in cases {
        let cx = &mut TestAppContext::single();
        let module = FakeModule::new(items(), push_module_list).with_view_events(update);
        let events = module.view_events.clone();
        let core = pushed(cx, module);
        type_text(cx, query);
        for _ in 0..downs {
            press(cx, "down");
        }
        deliver(cx, &core);
        assert_eq!(row_titles(cx), rows, "{case}");

        press(cx, "enter");
        deliver(cx, &core);

        assert_eq!(
            events.lock().unwrap().last().cloned(),
            Some((
                ViewId("fake/sub".into()),
                ViewEvent::ActionChosen {
                    row_id: chosen.into(),
                    action_id: "pick".into()
                }
            )),
            "{case}"
        );
    }
}

/// A late reply (a toast and a push) for a view popped before it came is dropped whole, in
/// the open window and for a screen kept on hide alike.
#[test]
fn reply_for_a_popped_view_is_ignored() {
    for hidden in [false, true] {
        let cx = &mut TestAppContext::single();
        let module = FakeModule::new(items(), push_module_list).with_view_events(noisy_reply);
        let core = pushed(cx, module);
        if hidden {
            set_pop_to_root(cx, KEEP);
        }
        type_text(cx, "a");

        press(cx, "escape");
        if hidden {
            hide_launcher(cx);
        }
        deliver(cx, &core);
        if hidden {
            show(cx);
        }

        assert_eq!(header(cx), None, "hidden: {hidden}");
        assert_eq!(toast(cx), None, "hidden: {hidden}");
        assert_eq!(
            row_titles(cx),
            ["Files", "Firefox", "Terminal"],
            "hidden: {hidden}"
        );
    }
}

#[gpui_kit::test]
fn view_failure_shows_error_toast(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub).with_view_events(fail_on_action);
    let core = pushed(cx, module);

    press(cx, "enter");
    deliver(cx, &core);

    let message = toast(cx).expect("an error toast");
    assert!(message.contains("broken"), "toast: {message:?}");
    assert_eq!(header(cx).as_deref(), Some("Sub"));
}

fn toast_of(kind: ToastKind, title: &str) -> Effect {
    Effect::Toast(Toast {
        kind,
        title: title.into(),
        message: None,
    })
}

/// A module's progress toast on a screen kept on hide; returns the module's instance.
fn progress_then_hide(cx: &mut TestAppContext) -> u64 {
    let (_core, module_instance) = progress_shown(cx);
    hide_launcher(cx);
    module_instance
}

/// A module's progress toast, on a screen to be kept on hide; returns the core and the
/// module's instance.
fn progress_shown(cx: &mut TestAppContext) -> (Rc<RefCell<Core>>, u64) {
    let core = setup(cx, FakeModule::new(items(), nothing));
    set_pop_to_root(cx, KEEP);
    press(cx, "enter");
    let CoreUpdate::ActionDone { request, .. } = next_update(&core) else {
        panic!("expected ActionDone");
    };
    let module_instance = core.borrow().module_instance("fake").unwrap();
    hand(
        cx,
        CoreUpdate::ActionDone {
            request,
            provider: "fake".into(),
            module_instance,
            items_changed: false,
            effects: vec![toast_of(ToastKind::Progress, "Refreshing calendars")],
        },
    );
    assert_eq!(toast(cx).as_deref(), Some("Refreshing calendars"));
    (core, module_instance)
}

fn work_ends(cx: &mut TestAppContext, module_instance: u64) {
    hand(
        cx,
        CoreUpdate::ModuleEffects {
            provider: "fake".into(),
            module_instance,
            items_changed: false,
            effects: vec![toast_of(ToastKind::Success, "Calendars refreshed")],
        },
    );
}

/// Hidden and shown again while the work runs: the progress toast is still there, and the
/// end replaces it.
#[gpui_kit::test]
fn a_progress_toast_outlives_a_hide(cx: &mut TestAppContext) {
    let module_instance = progress_then_hide(cx);
    show(cx);
    assert_eq!(toast(cx).as_deref(), Some("Refreshing calendars"));
    work_ends(cx, module_instance);
    assert_eq!(toast(cx).as_deref(), Some("Calendars refreshed"));
}

/// The work ends while the launcher is hidden: the toast that ends it replaces the progress
/// toast on the kept screen, and shows at the show while it lasts. A module's toast, a
/// tile's own and the error of a failed action of the kept screen alike.
#[test]
fn a_toast_while_hidden_replaces_the_progress_toast() {
    type EndHidden = fn(&mut TestAppContext, &Rc<RefCell<Core>>, u64);
    let module_toast: EndHidden = |cx, _, module_instance| {
        hide_launcher(cx);
        work_ends(cx, module_instance);
        cx.executor().advance_clock(Duration::from_secs(1));
    };
    let tile_toast: EndHidden = |cx, _, module_instance| {
        hide_launcher(cx);
        hand(
            cx,
            CoreUpdate::WidgetEffects {
                request: None,
                provider: "fake".into(),
                module_instance,
                items_changed: false,
                effects: vec![toast_of(ToastKind::Success, "Calendars refreshed")],
            },
        );
    };
    let failure: EndHidden = |cx, core, _| {
        press(cx, "enter");
        let CoreUpdate::ActionDone { request, .. } = next_update(core) else {
            panic!("expected ActionDone");
        };
        hide_launcher(cx);
        hand(
            cx,
            CoreUpdate::ActionFailed {
                request,
                message: "Cannot refresh".into(),
            },
        );
    };
    let cases = [
        ("a module's toast", module_toast, "Calendars refreshed"),
        ("a tile's toast", tile_toast, "Calendars refreshed"),
        ("a failed action", failure, "Cannot refresh"),
    ];
    for (case, end_hidden, shown) in cases {
        let cx = &mut TestAppContext::single();
        let (core, module_instance) = progress_shown(cx);
        end_hidden(cx, &core, module_instance);
        show(cx);
        assert_eq!(toast(cx).as_deref(), Some(shown), "{case}");
    }
}

/// A toast that came while hidden runs its time out hidden, too.
#[gpui_kit::test]
fn a_toast_while_hidden_expires_hidden(cx: &mut TestAppContext) {
    let module_instance = progress_then_hide(cx);
    work_ends(cx, module_instance);
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.run_until_parked();
    show(cx);
    assert_eq!(toast(cx), None);
}

/// Nothing ends the work (the module failed on the way): the progress toast goes after 60 s.
#[gpui_kit::test]
fn a_progress_toast_that_nothing_ends_goes_after_a_minute(cx: &mut TestAppContext) {
    progress_shown(cx);
    cx.executor().advance_clock(Duration::from_secs(59));
    cx.run_until_parked();
    assert_eq!(toast(cx).as_deref(), Some("Refreshing calendars"));
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(toast(cx), None);
}

/// `provider`'s own toast, sent with no request.
fn module_toast(cx: &mut TestAppContext, provider: &str, module_instance: u64, toast: Effect) {
    hand(
        cx,
        CoreUpdate::ModuleEffects {
            provider: provider.into(),
            module_instance,
            items_changed: false,
            effects: vec![toast],
        },
    );
}

fn after(cx: &mut TestAppContext, secs: u64) {
    cx.executor().advance_clock(Duration::from_secs(secs));
    cx.run_until_parked();
}

/// Another source's toast shows over a progress toast, which shows again once it expires.
#[gpui_kit::test]
fn another_sources_toast_shows_over_the_progress(cx: &mut TestAppContext) {
    let (_core, module_instance) = progress_shown(cx);
    module_toast(
        cx,
        "other",
        module_instance,
        toast_of(ToastKind::Success, "Saved"),
    );
    assert_eq!(toast(cx).as_deref(), Some("Saved"));
    after(cx, 4);
    assert_eq!(toast(cx).as_deref(), Some("Refreshing calendars"));
}

/// A progress toast renewed while another toast shows stays under it.
#[gpui_kit::test]
fn a_progress_renewal_stays_under_the_toast_over_it(cx: &mut TestAppContext) {
    let (_core, module_instance) = progress_shown(cx);
    module_toast(
        cx,
        "other",
        module_instance,
        toast_of(ToastKind::Success, "Saved"),
    );
    module_toast(
        cx,
        "fake",
        module_instance,
        toast_of(ToastKind::Progress, "Refreshing calendars (1 of 3)"),
    );
    assert_eq!(toast(cx).as_deref(), Some("Saved"));
    after(cx, 4);
    assert_eq!(toast(cx).as_deref(), Some("Refreshing calendars (1 of 3)"));
}

/// A progress toast, then a copy in a reply of the same module: the launcher's "Copied to
/// clipboard" is that module's toast, so it ends the progress, open or hidden.
#[test]
fn a_copy_ends_its_modules_progress() {
    for hidden in [false, true] {
        let cx = &mut TestAppContext::single();
        let (core, module_instance) = progress_shown(cx);
        press(cx, "enter");
        let CoreUpdate::ActionDone { request, .. } = next_update(&core) else {
            panic!("expected ActionDone");
        };
        if hidden {
            hide_launcher(cx);
        }
        hand(
            cx,
            CoreUpdate::ActionDone {
                request,
                provider: "fake".into(),
                module_instance,
                items_changed: false,
                effects: vec![Effect::CopyText("x".into())],
            },
        );
        if hidden {
            show(cx);
        }
        assert_eq!(
            toast(cx).as_deref(),
            Some("Copied to clipboard"),
            "hidden: {hidden}"
        );
        after(cx, 4);
        assert_eq!(toast(cx), None, "hidden: {hidden}");
    }
}

/// A progress toast replaced within its minute by a toast of its own source: that toast
/// ends it, and keeps its own time.
#[gpui_kit::test]
fn a_progress_toast_replaced_in_time_gives_way(cx: &mut TestAppContext) {
    let (_core, module_instance) = progress_shown(cx);
    cx.executor().advance_clock(Duration::from_secs(58));
    cx.run_until_parked();
    work_ends(cx, module_instance);
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(toast(cx).as_deref(), Some("Calendars refreshed"));
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(toast(cx), None);
}

#[gpui_kit::test]
fn copy_text_writes_clipboard(cx: &mut TestAppContext) {
    let core = setup(cx, FakeModule::new(items(), copy_x));

    press(cx, "enter");
    deliver(cx, &core);

    let text = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(text.as_deref(), Some("x"));
}

#[gpui_kit::test]
fn sections_render_headers(cx: &mut TestAppContext) {
    pushed(cx, FakeModule::new(items(), push_sections));

    assert_eq!(labels_by_role(cx, Role::Heading), ["A", "B"]);
    assert_eq!(row_titles(cx), ["One", "Two", "Three"]);
}

/// A reply to a request of a window that was hidden does not close the window
/// shown since.
#[gpui_kit::test]
fn reply_for_an_earlier_window_does_not_close_the_new_one(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), hide).with_delay(Duration::from_millis(200));
    let core = setup(cx, module);

    press(cx, "enter");
    hide_launcher(cx);
    show(cx);
    deliver(cx, &core);

    assert!(is_visible(cx));
}

/// The Enter gate: a second Enter while the action of the root row, or of a pushed list's or
/// grid's selection, is pending sends nothing; once the reply is in, Enter works again.
#[test]
fn enter_is_ignored_while_an_action_is_pending() {
    // (case, the view the root action pushes: none, Enter runs the root row; the selected
    // row, the key to the next row, that row)
    let cases: [(&str, Option<Push>, &str, &str, &str); 3] = [
        ("the root", None, "fake/files", "down", "fake/firefox"),
        ("a pushed list", Some(push_sub), "alpha", "down", "beta"),
        (
            "a pushed grid",
            Some(crate::detail_grid::push_grid),
            "t0",
            "right",
            "t1",
        ),
    ];
    for (case, push, first, key, next) in cases {
        let cx = &mut TestAppContext::single();
        let module =
            FakeModule::new(items(), push.unwrap_or(nothing)).with_view_events(|_, _| Ok(vec![]));
        let (calls, events) = (module.calls.clone(), module.view_events.clone());
        let core = match push {
            Some(_) => pushed(cx, module),
            None => setup(cx, module),
        };
        // The rows Enter sent requests for: items of the root, or rows of the view.
        let sent = || -> Vec<String> {
            match push {
                Some(_) => events
                    .lock()
                    .unwrap()
                    .iter()
                    .filter_map(|(_, event)| match event {
                        ViewEvent::ActionChosen { row_id, .. } => Some(row_id.clone()),
                        _ => None,
                    })
                    .collect(),
                None => calls
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(id, _)| id.as_str().to_string())
                    .collect(),
            }
        };

        press(cx, "enter");
        press(cx, "enter");
        deliver(cx, &core);
        // Enter works again once the reply is in; on the next row, so that its request is
        // told from a second one of the first row. The module serves requests in order: a
        // second one, had it been sent, would be answered first.
        press(cx, key);
        press(cx, "enter");
        deliver(cx, &core);
        assert_eq!(sent(), [first, next], "{case}");
        assert!(core.borrow().events().is_empty(), "{case}");
    }
}

/// The previous query's dynamic rows stay until the new query's results
/// arrive...
#[gpui_kit::test]
fn dynamic_rows_stay_until_new_results_arrive(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), nothing).with_search(vec![item("answer", "= 42")]);
    let core = setup(cx, module);
    type_text(cx, "f");
    while row_titles(cx).len() < 3 {
        deliver(cx, &core);
    }
    assert_eq!(row_titles(cx), ["= 42", "Files", "Firefox"]);

    // "fi": the static rows are new, the answer to "f" is held.
    type_text(cx, "i");
    assert_eq!(row_titles(cx), ["= 42", "Files", "Firefox"]);

    // The answer to "fi" replaces it, and the deadline no longer matters.
    deliver(cx, &core);
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(row_titles(cx), ["= 42", "Files", "Firefox"]);
}

/// ... or until the 100 ms deadline passes.
#[gpui_kit::test]
fn dynamic_rows_go_after_the_deadline(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), nothing).with_search(vec![item("answer", "= 42")]);
    let core = setup(cx, module);
    type_text(cx, "f");
    while row_titles(cx).len() < 3 {
        deliver(cx, &core);
    }

    // "fz" matches no static item; the answer to "f" is held.
    type_text(cx, "z");
    assert_eq!(row_titles(cx), ["= 42"]);
    cx.executor().advance_clock(Duration::from_millis(90));
    cx.run_until_parked();
    assert_eq!(row_titles(cx), ["= 42"]);
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.run_until_parked();

    assert!(row_titles(cx).is_empty());
}

/// A daemon run (hotkey, `tomakast run`) that pushes a view opens
/// the launcher on that view.
#[gpui_kit::test]
fn daemon_run_push_view_opens_the_launcher(cx: &mut TestAppContext) {
    let core = setup(cx, FakeModule::new(items(), push_sub));
    hide_launcher(cx);

    core.borrow_mut()
        .request_action(&ItemId::new("fake", "files"), "run", "")
        .unwrap();
    deliver(cx, &core);

    assert!(is_visible(cx));
    assert_eq!(header(cx).as_deref(), Some("Sub"));
    assert_eq!(row_titles(cx), ["Alpha", "Beta", "Gamma"]);
    // Esc goes back to the root list, as for a view pushed from the window.
    press(cx, "escape");
    assert_eq!(row_titles(cx), ["Files", "Firefox", "Terminal"]);
}

fn pushed_ids(cx: &mut TestAppContext) -> Vec<String> {
    let w = window(cx);
    cx.update_window(w, |root, _, cx| {
        root.downcast::<LauncherView>()
            .unwrap()
            .read(cx)
            .pushed_view_ids()
    })
    .unwrap()
}

/// `fake/sub` (a history) opens `fake/sheet`, whose Enter opens `fake/sub` again.
fn history_and_sheet(view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::ActionChosen { .. } = event else {
        return Ok(vec![]);
    };
    let next = match view.0.as_str() {
        "fake/sub" => {
            let mut sheet = list("Sheet", SearchMode::CoreFilter, vec![row("x", "X", None)]);
            sheet.id = ViewId("fake/sheet".into());
            sheet
        }
        _ => list("Sub again", SearchMode::CoreFilter, sub_rows()),
    };
    Ok(vec![Effect::PushView(View::List(next))])
}

/// A push of a view id the module already has on the stack returns to that
/// entry (closing the views above it) and replaces it, instead of stacking a copy.
#[gpui_kit::test]
fn push_of_a_view_on_the_stack_returns_to_it(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub).with_view_events(history_and_sheet);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    type_text(cx, "be");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(pushed_ids(cx), ["fake/sub", "fake/sheet"]);

    press(cx, "enter");
    deliver(cx, &core);
    // The answer to the sheet's `Closed`.
    deliver(cx, &core);
    // One history: the sheet above it was closed, and the history is the new push.
    assert_eq!(pushed_ids(cx), ["fake/sub"]);
    assert_eq!(header(cx).as_deref(), Some("Sub again"));
    assert_eq!(row_titles(cx), ["Alpha", "Beta", "Gamma"], "a fresh filter");
    let closed: Vec<_> = events
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, e)| *e == ViewEvent::Closed)
        .map(|(v, _)| v.0.clone())
        .collect();
    assert_eq!(closed, ["fake/sheet"], "the history itself stays open");
    press(cx, "escape");
    deliver(cx, &core);
    assert_eq!(header(cx), None, "Esc goes back to the root list");

    // A daemon run (hotkey, `tomakast run`) of the same view while it is open.
    press(cx, "enter");
    deliver(cx, &core);
    core.borrow_mut()
        .request_action(&ItemId::new("fake", "files"), "run", "")
        .unwrap();
    deliver(cx, &core);
    assert_eq!(pushed_ids(cx), ["fake/sub"]);
}

static SUB_THEN_X: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The first run pushes `fake/sub`, every later one `fake/x`.
fn push_sub_then_x() -> anyhow::Result<Vec<Effect>> {
    if SUB_THEN_X.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
        return push_sub();
    }
    let mut x = list("X", SearchMode::CoreFilter, sub_rows());
    x.id = ViewId("fake/x".into());
    Ok(vec![Effect::PushView(View::List(x))])
}

fn push_other() -> anyhow::Result<Vec<Effect>> {
    let mut view = list("Other", SearchMode::CoreFilter, sub_rows());
    view.id = ViewId("other/o".into());
    Ok(vec![Effect::PushView(View::List(view))])
}

/// Hands replies to the UI until the answer of an action arrives (answers to `Closed`
/// events may come first).
fn deliver_action(cx: &mut TestAppContext, core: &Rc<RefCell<Core>>) {
    loop {
        let update = next_update(core);
        let done = matches!(update, CoreUpdate::ActionDone { .. });
        hand(cx, update);
        if done {
            return;
        }
    }
}

/// An unsolicited push returns to the module's view only over the module's own
/// views; over another module's view it is dropped.
#[gpui_kit::test]
fn unsolicited_push_returns_only_over_its_own_views(cx: &mut TestAppContext) {
    let other_item = Item {
        id: ItemId::new("other", "o"),
        ..item("o", "Other thing")
    };
    let core = setup_modules(
        cx,
        vec![
            FakeModule::new(items(), push_sub_then_x),
            FakeModule::new(vec![other_item], push_other).with_id("other"),
        ],
    );
    let run = |cx: &mut TestAppContext, provider: &str, local: &str| {
        core.borrow_mut()
            .request_action(&ItemId::new(provider, local), "run", "")
            .unwrap();
        deliver_action(cx, &core);
    };
    run(cx, "fake", "files");
    run(cx, "other", "o");
    run(cx, "fake", "files");
    assert_eq!(pushed_ids(cx), ["fake/sub", "other/o", "fake/x"]);
    let again = || {
        let mut view = list("Again", SearchMode::CoreFilter, sub_rows());
        view.id = ViewId("fake/sub".into());
        vec![Effect::PushView(View::List(view))]
    };

    unsolicited(cx, &core, "fake", again());
    assert_eq!(pushed_ids(cx), ["fake/sub", "other/o", "fake/x"], "dropped");
    assert_eq!(header(cx).as_deref(), Some("X"));

    // Only the module's own views above: it returns to the view.
    press(cx, "escape");
    press(cx, "escape");
    run(cx, "fake", "files");
    assert_eq!(pushed_ids(cx), ["fake/sub", "fake/x"]);
    unsolicited(cx, &core, "fake", again());
    assert_eq!(pushed_ids(cx), ["fake/sub"]);
    assert_eq!(header(cx).as_deref(), Some("Again"));
}

/// A daemon run's toast shows in the open window, and opens nothing
/// when the launcher is hidden.
#[gpui_kit::test]
fn daemon_run_toast_shows_only_in_an_open_window(cx: &mut TestAppContext) {
    let core = setup(cx, FakeModule::new(items(), success_toast));
    let files = ItemId::new("fake", "files");

    core.borrow_mut().request_action(&files, "run", "").unwrap();
    deliver(cx, &core);
    assert_eq!(toast(cx).as_deref(), Some("Saved"));

    hide_launcher(cx);
    core.borrow_mut().request_action(&files, "run", "").unwrap();
    deliver(cx, &core);
    assert!(!is_visible(cx));
}

/// The core applies `ReplaceItems`, and the root list re-ranks.
#[gpui_kit::test]
fn replace_items_effect_refreshes_the_root_list(cx: &mut TestAppContext) {
    let core = setup(cx, FakeModule::new(items(), replace_with_gamma));

    press(cx, "enter");
    deliver(cx, &core);

    assert!(is_visible(cx));
    assert_eq!(row_titles(cx), ["Gamma"]);
}

/// The Enter gate is per provider. Root rows with an empty query:
/// Files, Firefox (fake), Slow (slow), Terminal (fake).
#[gpui_kit::test]
fn a_hung_module_does_not_block_enter_on_other_providers(cx: &mut TestAppContext) {
    let slow_item = |local: &str, title: &str| Item {
        id: ItemId::new("slow", local),
        ..item(local, title)
    };
    let gate = Gate::shut();
    let slow = FakeModule::new(
        vec![slow_item("s", "Slow"), slow_item("t", "Slower")],
        nothing,
    )
    .with_id("slow")
    .with_gate(gate.clone());
    let fast = FakeModule::new(items(), nothing);
    let (slow_calls, fast_calls) = (slow.calls.clone(), fast.calls.clone());
    let slow_ran = || -> Vec<String> {
        slow_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(id, _)| id.as_str().to_string())
            .collect()
    };
    let core = setup_modules(cx, vec![slow, fast]);
    assert_eq!(
        row_titles(cx),
        ["Files", "Firefox", "Slow", "Slower", "Terminal"]
    );

    press(cx, "down");
    press(cx, "down");
    press(cx, "enter");
    // A second Enter on the same provider is ignored while it is pending...
    press(cx, "enter");
    // ...but another provider's item runs at once.
    press(cx, "up");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(fast_calls.lock().unwrap().len(), 1);
    assert!(slow_ran().is_empty(), "the slow module is still busy");

    gate.open();
    deliver(cx, &core);
    // Enter on the next slow row: the module serves requests in order, so a second request
    // of the first row, had it been sent, would be answered first.
    press(cx, "down");
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(slow_ran(), ["slow/s", "slow/t"]);
    assert!(core.borrow().events().is_empty());
}

/// A pending action stops gating Enter after 5 s.
#[gpui_kit::test]
fn the_enter_gate_expires_after_five_seconds(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), nothing);
    let calls = module.calls.clone();
    let core = setup(cx, module);

    // Each Enter on a row of its own (Files, Firefox, Terminal), so that the requests sent
    // tell which Enter sent them.
    press(cx, "enter");
    cx.executor().advance_clock(Duration::from_millis(4900));
    cx.run_until_parked();
    press(cx, "down");
    press(cx, "enter");
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    press(cx, "down");
    press(cx, "enter");
    deliver(cx, &core);
    deliver(cx, &core);

    let ran: Vec<String> = calls
        .lock()
        .unwrap()
        .iter()
        .map(|(id, _)| id.as_str().to_string())
        .collect();
    assert_eq!(
        ran,
        ["fake/files", "fake/terminal"],
        "the Enter at 4.9 s was ignored"
    );
    assert!(core.borrow().events().is_empty());
}

/// Review r1 #1: views are told apart by push, not by id. A reply for a
/// popped view must not reach a view pushed again with the same id.
#[gpui_kit::test]
fn reply_for_a_popped_view_skips_a_repushed_view_with_the_same_id(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_module_list).with_view_events(echo_with_toast);
    let core = pushed(cx, module);
    type_text(cx, "a");
    // The reply to "a" (revision 1) of the first instance, held back.
    let old = next_update(&core);

    press(cx, "escape");
    // The reply to the first instance's `Closed` (a toast) is dropped too.
    deliver(cx, &core);
    assert_eq!(toast(cx), None);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Search"));
    // The new instance is at revision 1 too.
    type_text(cx, "b");

    hand(cx, old);
    assert_eq!(row_titles(cx), ["Alpha", "Beta", "Gamma"]);
    assert_eq!(toast(cx), None, "no effect of the old reply lands");
    deliver(cx, &core);
    assert_eq!(row_titles(cx), ["b result"]);
    assert_eq!(toast(cx).as_deref(), Some("b done"));
}

/// Review r1 #2: a root action's `PopView` does not pop another provider's
/// view. Root rows: Files, Firefox (fake), Slow (slow), Terminal (fake).
#[gpui_kit::test]
fn pop_view_does_not_pop_another_providers_view(cx: &mut TestAppContext) {
    let slow_item = Item {
        id: ItemId::new("slow", "s"),
        ..item("s", "Slow")
    };
    let slow = FakeModule::new(vec![slow_item], pop)
        .with_id("slow")
        .with_delay(Duration::from_millis(300));
    let fast = FakeModule::new(items(), push_sub);
    let core = setup_modules(cx, vec![slow, fast]);

    press(cx, "down");
    press(cx, "down");
    press(cx, "enter");
    press(cx, "up");
    press(cx, "enter");
    // The fast module's view comes first...
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Sub"));
    // ...then the slow module's PopView, which is not its view to pop.
    deliver(cx, &core);

    assert_eq!(header(cx).as_deref(), Some("Sub"));
}

/// A row with no detail, an empty one, or one with no markdown block must
/// render an empty pane, not panic.
#[gpui_kit::test]
fn detail_pane_without_markdown_renders(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_detail_list_without_detail),
    );
    for _ in 0..3 {
        assert_eq!(
            labels_by_role(cx, Role::Document),
            [""],
            "an empty detail pane"
        );
        press(cx, "down");
    }
}

// Unsolicited effects (WIT `effect`, W11), the view lifecycle (`Closed`)
// and the link policy.

/// Hands `effects` to the UI as sent by the running instance of `provider`
/// (an unknown provider gets instance 0, which no module has).
fn unsolicited(
    cx: &mut TestAppContext,
    core: &Rc<RefCell<Core>>,
    provider: &str,
    effects: Vec<Effect>,
) {
    let module_instance = core.borrow().module_instance(provider).unwrap_or(0);
    hand(
        cx,
        CoreUpdate::ModuleEffects {
            provider: provider.into(),
            module_instance,
            effects,
            items_changed: false,
        },
    );
}

/// A `CoreFilter` list `id`, titled `title`, with one row `row_title`.
fn one_row_list(id: &str, title: &str, row_title: &str) -> View {
    let mut view = list(
        title,
        SearchMode::CoreFilter,
        vec![row("r", row_title, None)],
    );
    view.id = ViewId(id.into());
    View::List(view)
}

/// `ActionChosen` pushes a second view with the same id, "Sub 2".
fn push_same_id_on_action(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    match event {
        ViewEvent::ActionChosen { .. } => Ok(vec![Effect::PushView(one_row_list(
            "fake/sub", "Sub 2", "Second",
        ))]),
        _ => Ok(vec![]),
    }
}

#[gpui_kit::test]
fn unsolicited_update_targets_topmost_matching_view(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub).with_view_events(push_same_id_on_action);
    let core = pushed(cx, module);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Sub 2"));
    // The push of the same id replaced the view instead of stacking a copy.
    assert_eq!(pushed_ids(cx), ["fake/sub"]);

    // Another module's view of the same id is not this one's.
    unsolicited(
        cx,
        &core,
        "other",
        vec![Effect::UpdateView(one_row_list("fake/sub", "Hijack", "x"))],
    );
    assert_eq!(header(cx).as_deref(), Some("Sub 2"));
    assert_eq!(row_titles(cx), ["Second"]);

    unsolicited(
        cx,
        &core,
        "fake",
        vec![Effect::UpdateView(one_row_list(
            "fake/sub", "Updated", "Fresh",
        ))],
    );
    assert_eq!(header(cx).as_deref(), Some("Updated"));
    assert_eq!(row_titles(cx), ["Fresh"]);

    press(cx, "escape");
    assert_eq!(header(cx), None, "one view: Esc goes back to the root list");
}

#[gpui_kit::test]
fn unsolicited_update_without_target_is_dropped(cx: &mut TestAppContext) {
    let core = pushed(cx, FakeModule::new(items(), push_sub));
    unsolicited(
        cx,
        &core,
        "fake",
        vec![Effect::UpdateView(one_row_list("fake/other", "Other", "x"))],
    );
    assert_eq!(header(cx).as_deref(), Some("Sub"));
    assert_eq!(row_titles(cx), ["Alpha", "Beta", "Gamma"]);

    // On the root list there is no view to update.
    press(cx, "escape");
    unsolicited(
        cx,
        &core,
        "fake",
        vec![Effect::UpdateView(one_row_list("fake/sub", "Sub", "x"))],
    );
    assert_eq!(header(cx), None);
    assert_eq!(row_titles(cx), ["Files", "Firefox", "Terminal"]);

    // A hidden launcher has no views; nothing opens.
    hide_launcher(cx);
    unsolicited(
        cx,
        &core,
        "fake",
        vec![Effect::UpdateView(one_row_list("fake/sub", "Sub", "x"))],
    );
    assert!(!is_visible(cx));
}

#[gpui_kit::test]
fn unsolicited_push_needs_open_window_and_owner_on_top(cx: &mut TestAppContext) {
    let next = || vec![Effect::PushView(one_row_list("fake/next", "Next", "n"))];
    let core = setup(cx, FakeModule::new(items(), push_sub));

    // The root list belongs to no module.
    unsolicited(cx, &core, "fake", next());
    assert_eq!(header(cx), None);

    // A hidden launcher is not opened.
    hide_launcher(cx);
    unsolicited(cx, &core, "fake", next());
    assert!(!is_visible(cx));

    show(cx);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Sub"));

    // The top view is fake's, not other's.
    unsolicited(
        cx,
        &core,
        "other",
        vec![Effect::PushView(one_row_list("other/x", "Other", "o"))],
    );
    assert_eq!(header(cx).as_deref(), Some("Sub"));

    unsolicited(cx, &core, "fake", next());
    assert_eq!(header(cx).as_deref(), Some("Next"));
    press(cx, "escape");
    assert_eq!(header(cx).as_deref(), Some("Sub"));
}

/// A module replaced (a reloaded plugin) while one of its views
/// is open. The view stays; its events reach neither the stopped instance nor
/// the new one, and the user sees "plugin reloaded". The new instance cannot
/// push over or update the old instance's view either.
#[gpui_kit::test]
fn events_of_a_view_of_a_replaced_module_show_plugin_reloaded(cx: &mut TestAppContext) {
    let old = FakeModule::new(items(), push_sub);
    let old_events = old.view_events.clone();
    let core = pushed(cx, old);
    assert_eq!(header(cx).as_deref(), Some("Sub"));

    let new = FakeModule::new(items(), push_sub);
    let new_events = new.view_events.clone();
    core.borrow_mut().register(Box::new(new));
    deliver(cx, &core);

    // The new instance's unsolicited effects do not touch the old view.
    unsolicited(
        cx,
        &core,
        "fake",
        vec![
            Effect::UpdateView(one_row_list("fake/sub", "Sub", "Hijacked")),
            Effect::PushView(one_row_list("fake/next", "Next", "n")),
        ],
    );
    assert_eq!(header(cx).as_deref(), Some("Sub"));
    assert_eq!(row_titles(cx), ["Alpha", "Beta", "Gamma"]);

    // Enter on a row: `ActionChosen` for the old view.
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(toast(cx).as_deref(), Some(tomakast_core::RELOADED));
    assert_eq!(header(cx).as_deref(), Some("Sub"));
    assert!(old_events.lock().unwrap().is_empty());
    assert!(new_events.lock().unwrap().is_empty());
}

#[gpui_kit::test]
fn unsolicited_close_and_pop_are_ignored(cx: &mut TestAppContext) {
    let core = pushed(cx, FakeModule::new(items(), push_sub));

    unsolicited(
        cx,
        &core,
        "fake",
        vec![
            Effect::PopView,
            Effect::CloseWindow,
            Effect::Toast(Toast {
                kind: ToastKind::Success,
                title: "Tick".into(),
                message: None,
            }),
            Effect::CopyText("one".into()),
        ],
    );
    assert!(is_visible(cx));
    assert_eq!(header(cx).as_deref(), Some("Sub"));
    // Toasts show while the window is open; copying always works.
    assert_eq!(toast(cx).as_deref(), Some("Tick"));
    let text = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(text.as_deref(), Some("one"));

    hide_launcher(cx);
    unsolicited(
        cx,
        &core,
        "fake",
        vec![
            Effect::Toast(Toast {
                kind: ToastKind::Success,
                title: "Hidden".into(),
                message: None,
            }),
            Effect::CopyText("two".into()),
        ],
    );
    assert!(!is_visible(cx));
    let text = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(text.as_deref(), Some("two"));
}

fn pad(id: &str) -> View {
    View::Scratchpad(ScratchpadView {
        id: ViewId(id.into()),
        title: "Pad".into(),
        text: String::new(),
        revision: 0,
        annotations: Vec::new(),
        actions: Vec::new(),
        output: None,
        toolbar: Vec::new(),
        busy: false,
        placeholder: String::new(),
        detail: None,
    })
}

fn push_pad() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(pad("fake/pad"))])
}

/// `ActionChosen` pushes a scratchpad.
fn push_pad_on_action(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    match event {
        ViewEvent::ActionChosen { .. } => Ok(vec![Effect::PushView(pad("fake/pad"))]),
        _ => Ok(vec![]),
    }
}

type Events = std::sync::Arc<std::sync::Mutex<Vec<(ViewId, ViewEvent)>>>;

/// Delivers the replies to the `count` view events the module gets next,
/// and returns every event it received so far.
fn received(
    cx: &mut TestAppContext,
    core: &Rc<RefCell<Core>>,
    events: &Events,
    count: usize,
) -> Vec<(ViewId, ViewEvent)> {
    for _ in 0..count {
        deliver(cx, core);
    }
    events.lock().unwrap().clone()
}

fn text_changed(id: &str, revision: u64, text: &str) -> (ViewId, ViewEvent) {
    (
        ViewId(id.into()),
        ViewEvent::TextChanged {
            revision,
            text: text.into(),
        },
    )
}

fn closed(id: &str) -> (ViewId, ViewEvent) {
    (ViewId(id.into()), ViewEvent::Closed)
}

/// I3: the debounced text is not lost when the view goes.
#[gpui_kit::test]
fn pop_flushes_pending_scratchpad_text_then_sends_closed(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_pad);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    assert_eq!(header(cx).as_deref(), Some("Pad"));

    // Typed, and popped before the debounce fires.
    type_text(cx, "a");
    press(cx, "escape");
    assert_eq!(header(cx), None);
    assert_eq!(
        received(cx, &core, &events, 2),
        [text_changed("fake/pad", 1, "a"), closed("fake/pad")]
    );

    // Typed, sent, then popped: the text is not sent twice.
    press(cx, "enter");
    deliver(cx, &core);
    type_text(cx, "b");
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    press(cx, "escape");
    let events_now = received(cx, &core, &events, 2);
    assert_eq!(
        events_now[2..],
        [text_changed("fake/pad", 1, "b"), closed("fake/pad")]
    );

    // Never edited: only `Closed`.
    press(cx, "enter");
    deliver(cx, &core);
    press(cx, "escape");
    let events_now = received(cx, &core, &events, 1);
    assert_eq!(events_now[4..], [closed("fake/pad")]);
    std::thread::sleep(Duration::from_millis(50));
    assert!(core.borrow().events().is_empty(), "one event per pop");
}

/// A window that goes, by `hide` or closed by the compositor, sends a pad's waiting text and
/// closes every view of its stack, top to bottom, each once.
#[test]
fn the_window_going_flushes_and_closes_every_stack_entry() {
    let by_hide: fn(&mut TestAppContext) = hide_launcher;
    let by_compositor: fn(&mut TestAppContext) = |cx| {
        let w = window(cx);
        cx.update_window(w, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    };
    for (case, close) in [("hide", by_hide), ("the compositor", by_compositor)] {
        let cx = &mut TestAppContext::single();
        let module = FakeModule::new(items(), push_sub).with_view_events(push_pad_on_action);
        let events = module.view_events.clone();
        let core = pushed(cx, module);
        press(cx, "enter");
        deliver(cx, &core);
        assert_eq!(header(cx).as_deref(), Some("Pad"), "{case}");
        type_text(cx, "x");

        close(cx);
        assert!(!is_visible(cx), "{case}");
        let all = received(cx, &core, &events, 3);
        // After the `ActionChosen` that pushed the pad: top to bottom.
        assert_eq!(
            all[1..],
            [
                text_changed("fake/pad", 1, "x"),
                closed("fake/pad"),
                closed("fake/sub")
            ],
            "{case}"
        );

        // Each view is closed once: a new window has none of them. The module serves
        // requests in order: a `Closed` sent again would be answered before a root action.
        show(cx);
        hide_launcher(cx);
        show(cx);
        press(cx, "enter");
        let update = next_update(&core);
        assert!(
            matches!(update, CoreUpdate::ActionDone { .. }),
            "{case}: {update:?}"
        );
        assert!(core.borrow().events().is_empty(), "{case}");
        assert_eq!(events.lock().unwrap().len(), 4, "{case}");
    }
}

/// Records the providers it was asked about; allows while `allow` is set.
#[derive(Default)]
struct SwitchPolicy {
    allow: std::cell::Cell<bool>,
    asked: RefCell<Vec<String>>,
}

impl tomakast_ui::LinkPolicy for SwitchPolicy {
    fn may_open_links(&self, provider: &str) -> bool {
        self.asked.borrow_mut().push(provider.to_string());
        self.allow.get()
    }
}

fn push_link_detail() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::Detail(DetailView {
        id: ViewId("fake/detail".into()),
        title: "Links".into(),
        markdown: "[Open me](https://a.test/x)".into(),
        fields: Vec::new(),
        metadata: Vec::new(),
        actions: Vec::new(),
    }))])
}

fn click_link(cx: &mut TestAppContext) {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.click_at(
            "detail-markdown",
            gpui_kit::point(gpui_kit::px(8.), gpui_kit::px(8.)),
            cx,
        );
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn links_disabled_when_policy_denies(cx: &mut TestAppContext) {
    let policy = Rc::new(SwitchPolicy::default());
    let core = setup(cx, FakeModule::new(items(), push_link_detail));
    hide_launcher(cx);
    let installed = policy.clone();
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, _| c.set_link_policy(installed)));
    show(cx);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Links"));

    click_link(cx);
    assert_eq!(cx.opened_url(), None, "the policy denies fake's links");
    assert_eq!(*policy.asked.borrow(), ["fake"]);

    // The same click opens the link once the policy allows it.
    policy.allow.set(true);
    click_link(cx);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.test/x"));
}

/// Names `fake` as a plugin.
struct PluginNames;

impl tomakast_ui::LinkPolicy for PluginNames {
    fn may_open_links(&self, _provider: &str) -> bool {
        false
    }

    fn plugin_name(&self, provider: &str) -> Option<String> {
        (provider == "fake").then(|| "Fake Plugin".to_owned())
    }
}

/// A plugin's view shows the plugin's name before its title in the footer.
#[gpui_kit::test]
fn a_plugin_view_names_its_plugin_in_the_footer(cx: &mut TestAppContext) {
    let core = setup(cx, FakeModule::new(items(), push_link_detail));
    hide_launcher(cx);
    cx.update(|cx| {
        cx.update_global::<LauncherController, _>(|c, _| c.set_link_policy(Rc::new(PluginNames)))
    });
    show(cx);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Links"));
    assert_eq!(
        label_of(cx, "footer-context").as_deref(),
        Some("Fake Plugin"),
        "the plugin's name only: the header has the title"
    );
}

fn push_link_list() -> anyhow::Result<Vec<Effect>> {
    let mut rows = sub_rows();
    rows[0].detail_markdown = Some("[Open me](https://a.test/x)".into());
    let mut view = list("Details", SearchMode::CoreFilter, rows);
    view.show_detail = true;
    Ok(vec![Effect::PushView(View::List(view))])
}

/// The list's detail pane follows the policy too.
#[gpui_kit::test]
fn list_detail_links_follow_the_policy(cx: &mut TestAppContext) {
    let policy = Rc::new(SwitchPolicy::default());
    let core = setup(cx, FakeModule::new(items(), push_link_list));
    hide_launcher(cx);
    let installed = policy.clone();
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, _| c.set_link_policy(installed)));
    show(cx);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(label_of(cx, "list-detail").as_deref(), Some("Open me"));

    // Past the pane's padding, on the link.
    let click = |cx: &mut TestAppContext| {
        let w = window(cx);
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            window.click_at(
                "list-detail",
                gpui_kit::point(gpui_kit::px(24.), gpui_kit::px(24.)),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
    };
    click(cx);
    assert_eq!(cx.opened_url(), None, "the policy denies fake's links");
    assert_eq!(*policy.asked.borrow(), ["fake"]);

    policy.allow.set(true);
    click(cx);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.test/x"));
}

/// A plain field, a field linking to a web page and one whose link may not open.
fn fields() -> Vec<DetailField> {
    let field = |icon: &str, text: &str, link: Option<&str>| DetailField {
        icon: Icon::Named(icon.into()),
        text: text.into(),
        link: link.map(str::to_owned),
    };
    vec![
        field("clock", "Tuesday, 8 December", None),
        field("link", "a.test/x", Some("https://a.test/x")),
        field("map-pin", "Room 4", Some("javascript:alert(1)")),
    ]
}

fn push_fields_detail() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::Detail(DetailView {
        id: ViewId("fake/detail".into()),
        title: "Fields".into(),
        markdown: "Notes".into(),
        fields: fields(),
        metadata: Vec::new(),
        actions: Vec::new(),
    }))])
}

fn push_fields_list() -> anyhow::Result<Vec<Effect>> {
    let mut rows = sub_rows();
    rows[0].detail_fields = fields();
    let mut view = list("Details", SearchMode::CoreFilter, rows);
    view.show_detail = true;
    Ok(vec![Effect::PushView(View::List(view))])
}

fn click_field_link(cx: &mut TestAppContext, ix: usize) {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.click(("detail-field-link", ix), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Each field is a row labelled with its text; a field's link opens on click through the
/// view's opener, as a markdown link does: only while the policy allows, and only a URL that
/// may open at all.
fn fields_open_their_links(cx: &mut TestAppContext, push: fn() -> anyhow::Result<Vec<Effect>>) {
    let policy = Rc::new(SwitchPolicy::default());
    let core = setup(cx, FakeModule::new(items(), push));
    hide_launcher(cx);
    let installed = policy.clone();
    cx.update(|cx| cx.update_global::<LauncherController, _>(|c, _| c.set_link_policy(installed)));
    show(cx);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(
        labels_by_role(cx, Role::Row),
        ["Tuesday, 8 December", "a.test/x", "Room 4"]
    );

    click_field_link(cx, 1);
    assert_eq!(cx.opened_url(), None, "the policy denies fake's links");
    assert_eq!(*policy.asked.borrow(), ["fake"]);

    policy.allow.set(true);
    click_field_link(cx, 2);
    assert_eq!(cx.opened_url(), None, "not a URL that may open");
    assert_eq!(
        *policy.asked.borrow(),
        ["fake"],
        "refused before the opener"
    );

    click_field_link(cx, 1);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.test/x"));
}

#[gpui_kit::test]
fn detail_fields_are_rows_and_open_their_links(cx: &mut TestAppContext) {
    fields_open_their_links(cx, push_fields_detail);
}

#[gpui_kit::test]
fn list_detail_fields_are_rows_and_open_their_links(cx: &mut TestAppContext) {
    fields_open_their_links(cx, push_fields_list);
    // The next row has no fields.
    press(cx, "down");
    assert!(labels_by_role(cx, Role::Row).is_empty());
}

/// Each row's detail: a link to the row on the first line, then more lines than the pane
/// shows.
fn push_long_detail_list() -> anyhow::Result<Vec<Effect>> {
    let mut rows = sub_rows();
    for row in &mut rows {
        let lines: Vec<String> = (0..60).map(|n| format!("Line {n}")).collect();
        row.detail_markdown = Some(format!(
            "[{0}](https://a.test/{0})\n\n{1}",
            row.id,
            lines.join("\n\n")
        ));
    }
    let mut view = list("Details", SearchMode::CoreFilter, rows);
    view.show_detail = true;
    Ok(vec![Effect::PushView(View::List(view))])
}

/// Long notes in the list's detail pane scroll with the wheel, and the next row's detail
/// opens at its top.
#[gpui_kit::test]
fn the_list_detail_scrolls_and_starts_at_the_top_of_each_row(cx: &mut TestAppContext) {
    // The default policy opens every module's links.
    pushed(cx, FakeModule::new(items(), push_long_detail_list));
    // The pane's first line, past its padding: the selected row's link, when at the top.
    let click_top = |cx: &mut TestAppContext| {
        let w = window(cx);
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            window.click_at("list-detail", point(px(24.), px(24.)), cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let scroll_down = |cx: &mut TestAppContext| {
        let w = window(cx);
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            window.scroll(
                "list-detail",
                ScrollDelta::Pixels(point(px(0.), px(-400.))),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
    };

    scroll_down(cx);
    click_top(cx);
    assert_eq!(cx.opened_url(), None, "the pane scrolled past the link");

    press(cx, "down");
    click_top(cx);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.test/beta"));

    scroll_down(cx);
    press(cx, "up");
    click_top(cx);
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.test/alpha"));
}

/// Forty views with distinct ids (a push of an id on the stack would return to it).
fn push_forty() -> anyhow::Result<Vec<Effect>> {
    Ok((0..40)
        .map(|i| {
            let mut view = list(&format!("View {i}"), SearchMode::CoreFilter, sub_rows());
            view.id = ViewId(format!("fake/v{i}"));
            Effect::PushView(View::List(view))
        })
        .collect())
}

/// The stack holds at most 32 pushed views; pushes beyond are dropped.
#[gpui_kit::test]
fn view_stack_holds_at_most_32_pushed_views(cx: &mut TestAppContext) {
    pushed(cx, FakeModule::new(items(), push_forty));
    assert_eq!(header(cx).as_deref(), Some("View 31"));
    for _ in 0..31 {
        press(cx, "escape");
    }
    assert_eq!(header(cx).as_deref(), Some("View 0"));
    press(cx, "escape");
    assert_eq!(header(cx), None, "back at the root after 32 pops");
    assert!(is_visible(cx));
}

// The internal `SetRootQuery` effect: a built-in module puts a query in the root field.

/// `ActionChosen` in any view sets the root query to "fir".
fn set_root_query_on_action(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    match event {
        ViewEvent::ActionChosen { .. } => Ok(vec![Effect::SetRootQuery("fir".into())]),
        _ => Ok(vec![]),
    }
}

/// The value of the root search field.
fn query_value(cx: &mut TestAppContext) -> String {
    value_of(cx, "launcher-input")
}

fn query_selection(cx: &mut TestAppContext) -> std::ops::Range<usize> {
    let w = window(cx);
    cx.update_window(w, |root, _, cx| {
        root.downcast::<LauncherView>()
            .unwrap()
            .read(cx)
            .query_selection(cx)
    })
    .unwrap()
}

fn root_selection(cx: &mut TestAppContext) -> Option<String> {
    let w = window(cx);
    cx.update_window(w, |root, _, cx| {
        root.downcast::<LauncherView>()
            .unwrap()
            .read(cx)
            .root_selection()
    })
    .unwrap()
}

#[gpui_kit::test]
fn set_root_query_pops_views_and_searches(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub).with_view_events(set_root_query_on_action);
    let events = module.view_events.clone();
    let calls = module.calls.clone();
    let core = pushed(cx, module);
    assert_eq!(pushed_ids(cx), ["fake/sub"]);

    press(cx, "enter");
    deliver(cx, &core);

    assert!(pushed_ids(cx).is_empty());
    assert_eq!(query_value(cx), "fir");
    assert_eq!(row_titles(cx), ["Firefox"]);
    // The module hears of the close on its own thread.
    let closed = Some((ViewId("fake/sub".into()), ViewEvent::Closed));
    let asked = std::time::Instant::now();
    while events.lock().unwrap().last() != closed.as_ref() {
        assert!(
            asked.elapsed() < std::time::Duration::from_secs(5),
            "events: {:?}",
            events.lock().unwrap()
        );
        std::thread::yield_now();
    }
    assert_eq!(query_selection(cx), 3..3);
    assert_eq!(root_selection(cx).as_deref(), Some("Firefox"));

    press(cx, "enter");
    // The module runs the action on its own thread: wait for it.
    deliver_action(cx, &core);
    assert_eq!(
        calls.lock().unwrap().last().cloned(),
        Some((ItemId::new("fake", "firefox"), "run".to_string()))
    );
}

#[gpui_kit::test]
fn set_root_query_over_two_views_closes_both(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub).with_view_events(|view, event| {
        let ViewEvent::ActionChosen { .. } = event else {
            return Ok(vec![]);
        };
        match view.0.as_str() {
            "fake/sub" => history_and_sheet(view, event),
            _ => Ok(vec![Effect::SetRootQuery("fir".into())]),
        }
    });
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(pushed_ids(cx), ["fake/sub", "fake/sheet"]);

    press(cx, "enter");
    deliver(cx, &core);

    assert!(pushed_ids(cx).is_empty());
    assert_eq!(query_value(cx), "fir");
    let closed = || -> Vec<String> {
        events
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, e)| *e == ViewEvent::Closed)
            .map(|(v, _)| v.0.clone())
            .collect()
    };
    // The module takes view events on its own thread: wait for both.
    let asked = std::time::Instant::now();
    while closed().len() < 2 {
        assert!(
            asked.elapsed() < std::time::Duration::from_secs(5),
            "closed: {:?}",
            closed()
        );
        std::thread::yield_now();
    }
    assert_eq!(closed(), ["fake/sheet", "fake/sub"], "top first");
}

#[gpui_kit::test]
fn unsolicited_set_root_query_is_ignored(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub);
    let ctx = module.ctx.clone();
    let core = pushed(cx, module);

    ctx.lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .emit(vec![Effect::SetRootQuery("x".into())]);
    deliver(cx, &core);

    assert_eq!(pushed_ids(cx), ["fake/sub"]);
    press(cx, "escape");
    assert_eq!(query_value(cx), "");
}

// Pop to root: a screen shown again within the setting's time after a hide.

const KEEP: tomakast_core::PopToRoot = tomakast_core::PopToRoot::After(Duration::from_secs(90));

fn set_pop_to_root(cx: &mut TestAppContext, pop_to_root: tomakast_core::PopToRoot) {
    cx.update(|cx| {
        cx.update_global::<LauncherController, _>(|c, cx| c.set_pop_to_root(pop_to_root, cx))
    });
    cx.run_until_parked();
}

/// No event reaches the module within a moment.
fn no_more_events(core: &Rc<RefCell<Core>>) {
    std::thread::sleep(Duration::from_millis(50));
    assert!(core.borrow().events().is_empty());
}

/// Shown again in time, the root list has its query, its selection, and takes typing.
#[gpui_kit::test]
fn a_kept_root_list_opens_as_it_was(cx: &mut TestAppContext) {
    setup(cx, FakeModule::new(items(), nothing));
    set_pop_to_root(cx, KEEP);
    type_text(cx, "fi");
    assert_eq!(row_titles(cx), ["Files", "Firefox"]);
    press(cx, "down");
    assert_eq!(root_selection(cx).as_deref(), Some("Firefox"));

    hide_launcher(cx);
    show(cx);
    assert_eq!(query_value(cx), "fi");
    assert_eq!(query_selection(cx), 2..2);
    assert_eq!(root_selection(cx).as_deref(), Some("Firefox"));
    type_text(cx, "r");
    assert_eq!(query_value(cx), "fir");
    assert_eq!(row_titles(cx), ["Firefox"]);
}

/// A pushed view stays through the hide: its module hears nothing, its filter keeps its text
/// and takes typing, and Esc pops it.
#[gpui_kit::test]
fn a_kept_view_opens_as_it_was(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    set_pop_to_root(cx, KEEP);
    type_text(cx, "a");
    let rows = row_titles(cx);

    hide_launcher(cx);
    no_more_events(&core);
    assert!(events.lock().unwrap().is_empty(), "nothing closed");
    show(cx);
    assert_eq!(header(cx).as_deref(), Some("Sub"));
    assert_eq!(row_titles(cx), rows);
    type_text(cx, "l");
    assert_eq!(row_titles(cx), ["Alpha"]);
    press(cx, "escape");
    assert_eq!(header(cx), None);
    assert_eq!(received(cx, &core, &events, 1), [closed("fake/sub")]);
}

/// A scratchpad's unsent text goes to its module at the hide; the pad stays.
#[gpui_kit::test]
fn a_kept_pad_sends_its_text_at_the_hide(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_pad);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    set_pop_to_root(cx, KEEP);
    type_text(cx, "a");
    hide_launcher(cx);
    assert_eq!(
        received(cx, &core, &events, 1),
        [text_changed("fake/pad", 1, "a")]
    );
    show(cx);
    assert_eq!(header(cx).as_deref(), Some("Pad"));
    type_text(cx, "b");
    hide_launcher(cx);
    assert!(
        matches!(
            &received(cx, &core, &events, 1)[1..],
            [(_, ViewEvent::TextChanged { text, .. })] if text == "ab"
        ),
        "the text typed after the show"
    );
}

/// Past the time the screen goes: its views are closed once, and the show is a fresh one.
#[gpui_kit::test]
fn a_kept_screen_expires(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    set_pop_to_root(cx, KEEP);
    hide_launcher(cx);
    cx.executor().advance_clock(Duration::from_secs(89));
    cx.run_until_parked();
    no_more_events(&core);
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(received(cx, &core, &events, 1), [closed("fake/sub")]);

    show(cx);
    assert_eq!(header(cx), None);
    assert_eq!(query_value(cx), "");
    hide_launcher(cx);
    no_more_events(&core);
    assert_eq!(events.lock().unwrap().len(), 1, "closed once");
}

/// Showing again starts the time over: the screen goes the setting's time after the last
/// hide.
#[gpui_kit::test]
fn each_hide_counts_the_time_again(cx: &mut TestAppContext) {
    pushed(cx, FakeModule::new(items(), push_sub));
    set_pop_to_root(cx, KEEP);
    hide_launcher(cx);
    cx.executor().advance_clock(Duration::from_secs(60));
    show(cx);
    hide_launcher(cx);
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    show(cx);
    assert_eq!(header(cx).as_deref(), Some("Sub"));
}

/// A reply to the kept screen that comes while it is hidden is applied when it shows.
#[gpui_kit::test]
fn a_reply_while_hidden_is_applied_at_the_show(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub).with_view_events(push_pad_on_action);
    let core = pushed(cx, module);
    set_pop_to_root(cx, KEEP);
    press(cx, "enter");
    hide_launcher(cx);
    deliver(cx, &core);
    assert!(!is_visible(cx));
    show(cx);
    assert_eq!(header(cx).as_deref(), Some("Pad"));
    assert_eq!(pushed_ids(cx), ["fake/sub", "fake/pad"]);
}

/// A copy asked for before the hide is made when its reply comes, not at the show.
#[gpui_kit::test]
fn a_copy_while_hidden_is_made_at_once(cx: &mut TestAppContext) {
    let core = setup(cx, FakeModule::new(items(), copy_x));
    set_pop_to_root(cx, KEEP);
    press(cx, "enter");
    hide_launcher(cx);
    deliver(cx, &core);
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(copied.as_deref(), Some("x"));
}

/// Set to Immediately, a kept screen goes at once; a new time counts from the change.
#[gpui_kit::test]
fn the_setting_changes_a_kept_screen(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    set_pop_to_root(cx, KEEP);
    hide_launcher(cx);
    cx.executor().advance_clock(Duration::from_secs(80));
    set_pop_to_root(cx, tomakast_core::PopToRoot::After(Duration::from_secs(30)));
    cx.executor().advance_clock(Duration::from_secs(20));
    cx.run_until_parked();
    no_more_events(&core);
    set_pop_to_root(cx, tomakast_core::PopToRoot::Immediately);
    assert_eq!(received(cx, &core, &events, 1), [closed("fake/sub")]);
    show(cx);
    assert_eq!(header(cx), None);
}

/// Never: the screen stays however long the launcher is hidden.
#[gpui_kit::test]
fn never_keeps_the_screen(cx: &mut TestAppContext) {
    pushed(cx, FakeModule::new(items(), push_sub));
    set_pop_to_root(cx, tomakast_core::PopToRoot::Never);
    hide_launcher(cx);
    cx.executor().advance_clock(Duration::from_secs(24 * 3600));
    cx.run_until_parked();
    show(cx);
    assert_eq!(header(cx).as_deref(), Some("Sub"));
}

/// A window the compositor closes keeps its screen as a hide does.
#[gpui_kit::test]
fn a_screen_closed_by_the_compositor_is_kept(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub);
    let events = module.view_events.clone();
    let core = pushed(cx, module);
    set_pop_to_root(cx, KEEP);
    let w = window(cx);
    cx.update_window(w, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert!(!is_visible(cx));
    no_more_events(&core);
    assert!(events.lock().unwrap().is_empty());
    show(cx);
    assert_eq!(header(cx).as_deref(), Some("Sub"));
}

/// A daemon run that pushes a view opens on it over an empty search: the kept screen goes,
/// its views closed.
#[gpui_kit::test]
fn a_daemon_push_drops_the_kept_screen(cx: &mut TestAppContext) {
    let module = FakeModule::new(items(), push_sub);
    let events = module.view_events.clone();
    let core = setup(cx, module);
    set_pop_to_root(cx, KEEP);
    type_text(cx, "fi");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(header(cx).as_deref(), Some("Sub"));
    hide_launcher(cx);

    core.borrow_mut()
        .request_action(&ItemId::new("fake", "files"), "run", "")
        .unwrap();
    deliver(cx, &core);
    assert!(is_visible(cx));
    assert_eq!(pushed_ids(cx), ["fake/sub"]);
    press(cx, "escape");
    assert_eq!(query_value(cx), "");
    assert_eq!(
        received(cx, &core, &events, 2),
        [closed("fake/sub"), closed("fake/sub")]
    );
}
