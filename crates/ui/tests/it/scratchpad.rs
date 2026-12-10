//! Headless tests of the scratchpad view.
//!
//! As in `stack.rs`, module calls run on real worker threads and the test
//! thread hands each reply to the controller, as the daemon does. The
//! debounce timer runs on GPUI's simulated clock (`advance_clock`).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, BorrowAppContext as _, Bounds, Pixels, QuitMode, ScrollDelta,
    TestAppContext, point,
};
use tomakast_core::index::Action;
use tomakast_core::store::Store;
use tomakast_core::testing::{FakeModule, ViewHandler, wait_event};
use tomakast_core::{
    Core, CoreUpdate, Effect, Item, ItemId, ItemKind, LineAnnotation, LocalNow, MenuOption,
    RankWeights, ScratchpadView, ToolbarButton, View, ViewEvent, ViewId,
};
use tomakast_ui::{LauncherController, LauncherView};

const DEBOUNCE: Duration = Duration::from_millis(30);

/// The action panel's key: Ctrl+K, Cmd+K on macOS.
const MENU_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-k"
} else {
    "ctrl-k"
};

/// The key that runs a pad's first action: Ctrl+Enter, Cmd+Enter on macOS.
const SUBMIT_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

/// A module's answer to an action: the view it pushes.
type Push = fn() -> anyhow::Result<Vec<Effect>>;

fn items() -> Vec<Item> {
    vec![Item {
        id: ItemId::new("fake", "pad"),
        title: "Pad".into(),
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

fn note(line: u32, text: &str) -> LineAnnotation {
    LineAnnotation {
        line,
        text: text.into(),
        is_error: false,
        swatch: None,
    }
}

fn pad(text: String, revision: u64, annotations: Vec<LineAnnotation>) -> ScratchpadView {
    ScratchpadView {
        id: ViewId("fake/pad".into()),
        title: "Pad".into(),
        text,
        revision,
        annotations,
        actions: Vec::new(),
        output: None,
        toolbar: Vec::new(),
        busy: false,
        placeholder: String::new(),
        detail: None,
    }
}

/// A short line, an empty one, a line far wider than the
/// view, and one after it.
fn push_mixed_lines() -> anyhow::Result<Vec<Effect>> {
    let text = format!("1+1\n\n{}\n2*3", "9".repeat(300));
    Ok(vec![Effect::PushView(View::Scratchpad(pad(
        text,
        0,
        vec![note(0, "2"), note(3, "6")],
    )))])
}

/// Far more lines than the view shows, each annotated.
fn push_tall() -> anyhow::Result<Vec<Effect>> {
    let text = (0..80)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let annotations = (0..80).map(|i| note(i, &format!("= {i}"))).collect();
    Ok(vec![Effect::PushView(View::Scratchpad(pad(
        text,
        0,
        annotations,
    )))])
}

/// Module text with line breaks and other control characters in it.
fn push_multiline_note() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::Scratchpad(pad(
        "1/0\n1+1\n3".into(),
        0,
        vec![
            LineAnnotation {
                line: 0,
                text: "parse error:\nexpected )\r\tat 3".into(),
                is_error: true,
                swatch: None,
            },
            note(1, "2"),
        ],
    )))])
}

fn push_empty() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::Scratchpad(pad(
        String::new(),
        0,
        Vec::new(),
    )))])
}

/// Answers "abc" with an update one revision behind it, anything else with
/// an update at the event's revision. Both try to replace the text.
fn annotate(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::TextChanged { revision, text } = event else {
        return Ok(vec![]);
    };
    let (revision, label) = if text == "abc" {
        (revision - 1, "stale")
    } else {
        (revision, "fresh")
    };
    Ok(vec![Effect::UpdateView(View::Scratchpad(pad(
        "from the module".into(),
        revision,
        vec![note(0, label)],
    )))])
}

fn nothing(_: &ViewId, _: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    Ok(vec![])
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
    let update: CoreUpdate = core.borrow_mut().apply(ev, LocalNow::now());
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

fn type_text(cx: &mut TestAppContext, text: &str) {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| window.input(text, cx))
        .unwrap();
    cx.run_until_parked();
}

fn wait(cx: &mut TestAppContext, duration: Duration) {
    cx.executor().advance_clock(duration);
    cx.run_until_parked();
}

fn render(cx: &mut TestAppContext) {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| window.render_frame(cx))
        .unwrap();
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

/// Accessible label and bounds of the annotation of `line`, as last painted.
fn annotation(cx: &mut TestAppContext, line: usize) -> Option<(String, Bounds<Pixels>)> {
    let w = window(cx);
    cx.update_window(w, |_, window, _| {
        window
            .try_find(("scratchpad-annotation", line))
            .map(|e| (e.label().unwrap_or_default().to_string(), e.bounds()))
    })
    .unwrap()
}

/// Where the editor laid out the start of `line`, as last painted.
fn line_bounds(cx: &mut TestAppContext, line: usize) -> Option<Bounds<Pixels>> {
    let w = window(cx);
    cx.update_window(w, |root, _, cx| {
        let view = root.downcast::<LauncherView>().unwrap();
        view.read(cx).scratchpad_line_bounds(line, cx)
    })
    .unwrap()
}

fn bounds_of(cx: &mut TestAppContext, id: &'static str) -> Bounds<Pixels> {
    let w = window(cx);
    cx.update_window(w, |_, window, _| window.find(id).bounds())
        .unwrap()
}

fn assert_aligned(cx: &mut TestAppContext, line: usize) {
    let editor = line_bounds(cx, line).unwrap_or_else(|| panic!("line {line} is laid out"));
    let (_, note) = annotation(cx, line).unwrap_or_else(|| panic!("line {line} has its note"));
    assert!(
        (note.origin.y - editor.origin.y).abs() < Pixels::from(0.5),
        "line {line}: note at {:?}, text at {:?}",
        note.origin.y,
        editor.origin.y
    );
    assert_eq!(note.size.height, editor.size.height, "line {line} height");
}

type Events = Arc<Mutex<Vec<(ViewId, ViewEvent)>>>;

fn pushed(cx: &mut TestAppContext, module: FakeModule) -> (Rc<RefCell<Core>>, Events) {
    let events = module.view_events.clone();
    let core = setup(cx, module);
    press(cx, "enter");
    deliver(cx, &core);
    // The editor lays out in the first frame; the column reads it.
    render(cx);
    (core, events)
}

fn text_events(events: &Events) -> Vec<ViewEvent> {
    events
        .lock()
        .unwrap()
        .iter()
        .map(|(_, e)| e.clone())
        .filter(|e| matches!(e, ViewEvent::TextChanged { .. }))
        .collect()
}

#[gpui_kit::test]
fn annotations_align_with_lines(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_mixed_lines).with_view_events(nothing),
    );

    assert_aligned(cx, 0);
    assert_aligned(cx, 3);
    assert_eq!(annotation(cx, 0).unwrap().0, "2");
    assert_eq!(annotation(cx, 3).unwrap().0, "6");
    assert!(annotation(cx, 1).is_none(), "line 1 has no annotation");
    assert!(annotation(cx, 2).is_none(), "line 2 has no annotation");

    // No wrap: the 300-character line takes one row, so line 3 is three
    // rows below line 0.
    let first = line_bounds(cx, 0).unwrap();
    let fourth = line_bounds(cx, 3).unwrap();
    assert_eq!(fourth.origin.y - first.origin.y, first.size.height * 3.);
}

#[gpui_kit::test]
fn annotations_follow_the_editor_scroll(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_tall).with_view_events(nothing),
    );
    assert!(line_bounds(cx, 79).is_none(), "the last line is off screen");

    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.scroll("scratchpad-editor", ScrollDelta::Lines(point(0., -20.)), cx)
    })
    .unwrap();
    assert!(line_bounds(cx, 0).is_none(), "the editor scrolled down");

    // Every line the editor laid out has its note beside it; no other does.
    let mut shown = 0;
    for line in 0..80 {
        match line_bounds(cx, line) {
            Some(_) => {
                assert_aligned(cx, line);
                shown += 1;
            }
            None => assert!(annotation(cx, line).is_none(), "line {line} is not shown"),
        }
    }
    assert!(shown > 0);

    // The wheel over the annotation column scrolls the editor too.
    let top = (0..80).find(|&l| line_bounds(cx, l).is_some()).unwrap();
    cx.update_window(w, |_, window, cx| {
        window.scroll(
            "scratchpad-annotations",
            ScrollDelta::Lines(point(0., -10.)),
            cx,
        )
    })
    .unwrap();
    let new_top = (0..80).find(|&l| line_bounds(cx, l).is_some()).unwrap();
    assert!(new_top > top, "top line {top} -> {new_top}");
    assert_aligned(cx, new_top + 2);
}

/// The text of a compose pad's output.
fn output_of(cx: &mut TestAppContext) -> String {
    label_of(cx, "scratchpad-output").unwrap()
}

/// A pad's `UpdateView` for an older revision of the text is ignored; at the current revision
/// it applies, and leaves the text alone. Its annotations and a compose pad's output alike.
#[test]
fn a_stale_pad_update_is_ignored() {
    type Shows = fn(&mut TestAppContext) -> bool;
    let no_annotation: Shows = |cx| annotation(cx, 0).is_none();
    let fresh_annotation: Shows = |cx| annotation(cx, 0).is_some_and(|a| a.0 == "fresh");
    let no_output: Shows = |cx| output_of(cx).contains("Type to translate");
    let fresh_output: Shows = |cx| output_of(cx).contains("fresh abcd");
    // (case, the pad, the module's answer, shows nothing new, shows the fresh update)
    type Case = (&'static str, Push, ViewHandler, Shows, Shows);
    let cases: [Case; 2] = [
        (
            "annotations",
            push_empty,
            annotate,
            no_annotation,
            fresh_annotation,
        ),
        (
            "a compose pad's output",
            push_empty_compose,
            translate,
            no_output,
            fresh_output,
        ),
    ];
    for (case, push, answer, unchanged, fresh) in cases {
        let cx = &mut TestAppContext::single();
        let (core, events) = pushed(cx, FakeModule::new(items(), push).with_view_events(answer));

        // Revision 3; the module answers for revision 2.
        type_text(cx, "abc");
        wait(cx, DEBOUNCE);
        deliver(cx, &core);
        render(cx);
        assert_eq!(
            text_events(&events),
            [ViewEvent::TextChanged {
                revision: 3,
                text: "abc".into()
            }],
            "{case}"
        );
        assert!(unchanged(cx), "{case}: the stale update is ignored");

        // At the current revision it applies, and leaves the text alone.
        type_text(cx, "d");
        wait(cx, DEBOUNCE);
        deliver(cx, &core);
        render(cx);
        assert!(fresh(cx), "{case}: the fresh update applies");
        type_text(cx, "e");
        wait(cx, DEBOUNCE);
        deliver(cx, &core);
        assert_eq!(
            text_events(&events).last(),
            Some(&ViewEvent::TextChanged {
                revision: 5,
                text: "abcde".into()
            }),
            "{case}"
        );
    }
}

#[gpui_kit::test]
fn text_changed_debounced(cx: &mut TestAppContext) {
    let (core, events) = pushed(
        cx,
        FakeModule::new(items(), push_empty).with_view_events(nothing),
    );

    // Five keys within 20 ms.
    for ch in ["h", "e", "l", "l", "o"] {
        type_text(cx, ch);
        wait(cx, Duration::from_millis(4));
    }
    // 30 ms after the last key, not before.
    wait(cx, Duration::from_millis(25));
    std::thread::sleep(Duration::from_millis(50));
    assert!(text_events(&events).is_empty(), "nothing before 30 ms");

    wait(cx, Duration::from_millis(1));
    deliver(cx, &core);
    wait(cx, Duration::from_millis(100));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        text_events(&events),
        [ViewEvent::TextChanged {
            revision: 5,
            text: "hello".into()
        }]
    );
}

#[gpui_kit::test]
fn enter_inserts_a_newline(cx: &mut TestAppContext) {
    let (core, events) = pushed(
        cx,
        FakeModule::new(items(), push_empty).with_view_events(nothing),
    );
    type_text(cx, "1");
    press(cx, "enter");
    type_text(cx, "2");
    wait(cx, DEBOUNCE);
    deliver(cx, &core);
    assert_eq!(
        text_events(&events).last(),
        Some(&ViewEvent::TextChanged {
            revision: 3,
            text: "1\n2".into()
        })
    );
}

#[gpui_kit::test]
fn a_multiline_annotation_stays_on_its_line(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_multiline_note).with_view_events(nothing),
    );
    assert_aligned(cx, 0);
    assert_aligned(cx, 1);
    // The text itself stays inside its row.
    let w = window(cx);
    let text = cx
        .update_window(w, |_, window, _| {
            window.find(("scratchpad-annotation-text", 0usize)).bounds()
        })
        .unwrap();
    let (_, row) = annotation(cx, 0).unwrap();
    assert!(
        text.top() >= row.top() && text.bottom() <= row.bottom(),
        "text {text:?} outside its row {row:?}"
    );
    let (_, error) = annotation(cx, 0).unwrap();
    let (_, next) = annotation(cx, 1).unwrap();
    assert!(error.bottom() <= next.top(), "{error:?} overlaps {next:?}");
    // One row: the breaks are shown as spaces.
    assert_eq!(
        annotation(cx, 0).unwrap().0,
        "parse error: expected )  at 3"
    );
}

/// A pad with actions. Enter still types a newline; the action
/// panel (Ctrl+K) and the actions' shortcuts run them, with the view's id as
/// the row id, as for a detail view.
fn push_pad_with_actions() -> anyhow::Result<Vec<Effect>> {
    let mut view = pad("1+1".into(), 0, vec![note(0, "2")]);
    view.actions = vec![
        Action {
            id: "copy-result".into(),
            title: "Copy result".into(),
            shortcut: None,
        },
        Action {
            id: "history".into(),
            title: "History".into(),
            shortcut: Some("ctrl+shift+h".into()),
        },
    ];
    Ok(vec![Effect::PushView(View::Scratchpad(view))])
}

fn chosen(events: &Events) -> Vec<ViewEvent> {
    events
        .lock()
        .unwrap()
        .iter()
        .map(|(_, e)| e.clone())
        .filter(|e| matches!(e, ViewEvent::ActionChosen { .. }))
        .collect()
}

#[gpui_kit::test]
fn pad_actions_run_from_the_panel_not_from_enter(cx: &mut TestAppContext) {
    let (core, events) = pushed(
        cx,
        FakeModule::new(items(), push_pad_with_actions).with_view_events(nothing),
    );
    // Enter types a newline.
    press(cx, "enter");
    wait(cx, DEBOUNCE);
    deliver(cx, &core);
    assert!(chosen(&events).is_empty(), "Enter ran a pad action");

    press(cx, MENU_KEY);
    assert!(label_of(cx, "action-panel").is_some(), "the panel opens");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(
        chosen(&events),
        [ViewEvent::ActionChosen {
            row_id: "fake/pad".into(),
            action_id: "copy-result".into(),
        }]
    );

    press(cx, "ctrl-shift-h");
    deliver(cx, &core);
    assert_eq!(
        chosen(&events).last(),
        Some(&ViewEvent::ActionChosen {
            row_id: "fake/pad".into(),
            action_id: "history".into(),
        })
    );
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

/// A daemon run (a hotkey or `tomakast run`) that pushes the pad while it is
/// open leaves one pad. The old one's waiting edit reaches the module first; it is not
/// closed, and the new content starts fresh, at its own revision.
#[gpui_kit::test]
fn daemon_run_of_an_open_pad_leaves_one_pad(cx: &mut TestAppContext) {
    let (core, events) = pushed(
        cx,
        FakeModule::new(items(), push_empty).with_view_events(nothing),
    );
    type_text(cx, "abc");
    core.borrow_mut()
        .request_action(&ItemId::new("fake", "pad"), "run", "")
        .unwrap();
    deliver(cx, &core);
    // The pending edit, sent before the old content went.
    deliver(cx, &core);
    assert_eq!(pushed_ids(cx), ["fake/pad"]);
    assert_eq!(
        text_events(&events),
        [ViewEvent::TextChanged {
            revision: 3,
            text: "abc".into()
        }]
    );
    assert!(
        !events
            .lock()
            .unwrap()
            .iter()
            .any(|(_, e)| *e == ViewEvent::Closed),
        "the pad is replaced, not closed"
    );

    // The new pad counts its own revisions from its push.
    type_text(cx, "z");
    wait(cx, DEBOUNCE);
    deliver(cx, &core);
    assert_eq!(
        text_events(&events).last(),
        Some(&ViewEvent::TextChanged {
            revision: 1,
            text: "z".into()
        })
    );
    press(cx, "escape");
    assert_eq!(label_of(cx, "view-header"), None, "back on the root list");
}

/// A compose pad: `output` set, so the editor wraps and the output shows below it.
fn compose(text: String, revision: u64, output: &str) -> ScratchpadView {
    let mut view = pad(text, revision, Vec::new());
    view.output = Some(output.into());
    view
}

fn push_empty_compose() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::Scratchpad(compose(
        String::new(),
        0,
        "Type to translate",
    )))])
}

/// Answers "abc" with an output one revision behind, anything else with an output at the
/// event's revision that names the text.
fn translate(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::TextChanged { revision, text } = event else {
        return Ok(vec![]);
    };
    let (revision, label) = if text == "abc" {
        (revision - 1, "stale".to_string())
    } else {
        (revision, format!("fresh {text}"))
    };
    Ok(vec![Effect::UpdateView(View::Scratchpad(compose(
        "from the module".into(),
        revision,
        &label,
    )))])
}

fn view_events(events: &Events) -> Vec<ViewEvent> {
    events
        .lock()
        .unwrap()
        .iter()
        .map(|(_, e)| e.clone())
        .collect()
}

#[gpui_kit::test]
fn ctrl_enter_runs_the_pads_first_action(cx: &mut TestAppContext) {
    let (core, events) = pushed(
        cx,
        FakeModule::new(items(), push_pad_with_actions).with_view_events(nothing),
    );
    press(cx, "end");
    press(cx, SUBMIT_KEY);
    wait(cx, DEBOUNCE);
    deliver(cx, &core);
    assert_eq!(
        chosen(&events),
        [ViewEvent::ActionChosen {
            row_id: "fake/pad".into(),
            action_id: "copy-result".into(),
        }]
    );
    assert!(
        text_events(&events).is_empty(),
        "Ctrl+Enter typed nothing: {:?}",
        view_events(&events)
    );
}

/// A pad's action sends the waiting edit first, then `ActionChosen`: run by its key or from
/// the panel, and a toolbar button's by a click. With no edit waiting (a button's shortcut),
/// the action alone.
#[test]
fn pad_action_sends_the_waiting_edit_first() {
    type Run = fn(&mut TestAppContext);
    let submit: Run = |cx| press(cx, SUBMIT_KEY);
    let panel: Run = |cx| {
        press(cx, MENU_KEY);
        press(cx, "enter");
    };
    let button: Run = |cx| click(cx, ("toolbar-button", 0));
    let shortcut: Run = |cx| press(cx, "ctrl-s");
    // (typed, how the action runs, the text sent before it, the action)
    type Step = (&'static str, Run, Option<&'static str>, &'static str);
    let cases: [(&str, Push, &[Step]); 2] = [
        (
            "a pad action",
            push_pad_with_actions,
            &[
                ("x", submit, Some("1+1x"), "copy-result"),
                ("y", panel, Some("1+1xy"), "copy-result"),
            ],
        ),
        (
            "a toolbar button",
            push_toolbar,
            &[
                ("x", button, Some("hellox"), "swap"),
                ("", shortcut, None, "swap"),
            ],
        ),
    ];
    for (case, push, steps) in cases {
        let cx = &mut TestAppContext::single();
        let (core, events) = pushed(cx, FakeModule::new(items(), push).with_view_events(nothing));
        press(cx, "end");
        for &(typed, run, sent, action) in steps {
            let before = view_events(&events).len();
            if !typed.is_empty() {
                type_text(cx, typed);
            }
            // Within the debounce: the edit is still waiting when the action runs.
            run(cx);
            // An answer to the edit, if one was sent, and to the action.
            for _ in 0..1 + usize::from(sent.is_some()) {
                deliver(cx, &core);
            }
            let seen = view_events(&events);
            let chosen = |e: &ViewEvent| {
                matches!(e, ViewEvent::ActionChosen { row_id, action_id }
                    if row_id == "fake/pad" && action_id == action)
            };
            let ok = match (sent, &seen[before..]) {
                (Some(sent), [ViewEvent::TextChanged { text, .. }, last]) => {
                    text == sent && chosen(last)
                }
                (None, [last]) => chosen(last),
                _ => false,
            };
            assert!(ok, "{case}, {typed:?}: {:?}", &seen[before..]);
        }
    }
}

fn option(id: &str, title: &str, native: &str, russian: &str) -> MenuOption {
    MenuOption {
        picks_folder: false,
        keeps_open: false,
        checked: false,
        id: id.into(),
        title: title.into(),
        subtitle: Some(native.into()),
        icon: None,
        keywords: vec![russian.into()],
    }
}

/// A compose pad with a toolbar: `swap`, a plain button on Ctrl+S, and `lang`, a menu of
/// three languages on Ctrl+P with English current.
fn toolbar_pad(revision: u64, output: &str) -> ScratchpadView {
    let mut view = compose("hello".into(), revision, output);
    view.toolbar = vec![
        ToolbarButton {
            id: "swap".into(),
            label: "⇄".into(),
            icon: None,
            shortcut: Some("ctrl+s".into()),
            options: vec![],
            selected: None,
            active: false,
        },
        ToolbarButton {
            id: "lang".into(),
            label: "English".into(),
            icon: None,
            shortcut: Some("ctrl+p".into()),
            options: vec![
                option("de", "German", "Deutsch", "немецкий"),
                option("en", "English", "English", "английский"),
                option("fr", "French", "Français", "французский"),
            ],
            selected: Some("en".into()),
            active: false,
        },
    ];
    view
}

fn push_toolbar() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::PushView(View::Scratchpad(toolbar_pad(
        0, "out",
    )))])
}

/// A sheet (no output) with a toolbar: the toolbar is not shown.
fn push_sheet_with_toolbar() -> anyhow::Result<Vec<Effect>> {
    let mut view = toolbar_pad(0, "out");
    view.output = None;
    Ok(vec![Effect::PushView(View::Scratchpad(view))])
}

/// Answers every edit with the toolbar pad at the edit's revision, its output naming the text.
fn retoolbar(_: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
    let ViewEvent::TextChanged { revision, text } = event else {
        return Ok(vec![]);
    };
    Ok(vec![Effect::UpdateView(View::Scratchpad(toolbar_pad(
        revision,
        &format!("updated {text}"),
    )))])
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

/// The titles of the menu's rows, as shown.
fn menu_rows(cx: &mut TestAppContext) -> Vec<String> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        (0..)
            .map_while(|i| window.try_find(("action", i as usize)))
            .map(|e| e.label().unwrap_or_default().to_string())
            .collect()
    })
    .unwrap()
}

/// The toolbar shows in a compose pad (one with an output) only, not in a sheet.
#[test]
fn toolbar_shows_in_a_compose_pad_only() {
    let cases: [(&str, Push, bool); 2] = [
        ("a compose pad", push_toolbar, true),
        ("a sheet", push_sheet_with_toolbar, false),
    ];
    for (case, push, shown) in cases {
        let cx = &mut TestAppContext::single();
        pushed(cx, FakeModule::new(items(), push).with_view_events(nothing));
        assert_eq!(
            label_of(cx, "scratchpad-toolbar").is_some(),
            shown,
            "{case}"
        );
    }
}

/// Other names and the wrong layout find the language.
#[gpui_kit::test]
fn menu_filters_by_keyword_and_layout(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_toolbar).with_view_events(nothing),
    );
    for query in ["deut", "немец", "ytvtw"] {
        press(cx, "ctrl-p");
        type_text(cx, query);
        assert_eq!(menu_rows(cx), ["German"], "{query}");
        press(cx, "escape");
    }
}

#[gpui_kit::test]
fn choosing_sends_the_option_and_the_button(cx: &mut TestAppContext) {
    let (core, events) = pushed(
        cx,
        FakeModule::new(items(), push_toolbar).with_view_events(nothing),
    );
    press(cx, "ctrl-p");
    type_text(cx, "fren");
    press(cx, "enter");
    deliver(cx, &core);
    assert_eq!(
        chosen(&events),
        [ViewEvent::ActionChosen {
            row_id: "fr".into(),
            action_id: "lang".into(),
        }]
    );
    assert!(label_of(cx, "action-panel").is_none(), "choosing closes it");
    click(cx, ("toolbar-button", 1));
    click(cx, ("action", 0));
    deliver(cx, &core);
    assert_eq!(
        chosen(&events).last(),
        Some(&ViewEvent::ActionChosen {
            row_id: "de".into(),
            action_id: "lang".into(),
        })
    );
}

/// Esc closes the menu, and the pad stays.
#[gpui_kit::test]
fn esc_closes_the_menu_only(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_toolbar).with_view_events(nothing),
    );
    press(cx, "ctrl-p");
    press(cx, "escape");
    assert!(label_of(cx, "action-panel").is_none());
    assert!(
        label_of(cx, "scratchpad-output").is_some(),
        "the pad is still there"
    );
}

/// An update of the pad keeps the menu open with its filter.
#[gpui_kit::test]
fn menu_survives_an_update(cx: &mut TestAppContext) {
    let (core, _) = pushed(
        cx,
        FakeModule::new(items(), push_toolbar).with_view_events(retoolbar),
    );
    press(cx, "end");
    type_text(cx, "x");
    press(cx, "ctrl-p");
    type_text(cx, "ger");
    wait(cx, DEBOUNCE);
    deliver(cx, &core);
    render(cx);
    assert!(
        label_of(cx, "scratchpad-output")
            .unwrap()
            .contains("updated hellox")
    );
    assert_eq!(menu_rows(cx), ["German"], "the menu and its filter stay");
}

/// The toolbar pad with a full-length menu: 135 options, the 36th current.
fn push_long_menu() -> anyhow::Result<Vec<Effect>> {
    let mut view = toolbar_pad(0, "out");
    view.toolbar[1].options = (0..135)
        .map(|i| {
            option(
                &format!("l{i}"),
                &format!("Language {i:03}"),
                "Native",
                "русский",
            )
        })
        .collect();
    view.toolbar[1].selected = Some("l35".into());
    Ok(vec![Effect::PushView(View::Scratchpad(view))])
}

fn row_bounds(cx: &mut TestAppContext, title: &str) -> Bounds<Pixels> {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.find_by_label(title).bounds()
    })
    .unwrap()
}

fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.top() >= outer.top() && inner.bottom() <= outer.bottom()
}

/// Review finding 2: the current choice is in view when the menu opens, and the first row
/// after filtering.
#[gpui_kit::test]
fn the_selected_row_stays_in_view(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_long_menu).with_view_events(nothing),
    );
    press(cx, "ctrl-p");
    render(cx);
    render(cx);
    let list = bounds_of(cx, "action-list");
    assert!(
        inside(row_bounds(cx, "Language 035"), list),
        "the current row shows"
    );
    for _ in 0..40 {
        press(cx, "down");
    }
    render(cx);
    assert!(
        inside(row_bounds(cx, "Language 075"), list),
        "the selection scrolls along"
    );
    type_text(cx, "1");
    render(cx);
    render(cx);
    assert!(
        inside(row_bounds(cx, "Language 001"), list),
        "after filtering, the first row"
    );
}

/// Review finding 4: a click outside closes the menu; its button toggles it, and so does
/// its shortcut.
#[gpui_kit::test]
fn the_menu_closes_like_a_popup(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_toolbar).with_view_events(nothing),
    );
    click(cx, ("toolbar-button", 1));
    assert!(label_of(cx, "action-panel").is_some());
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        window.click("scratchpad-editor", cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        label_of(cx, "action-panel").is_none(),
        "a click outside closes it"
    );
    click(cx, ("toolbar-button", 1));
    click(cx, ("toolbar-button", 1));
    assert!(
        label_of(cx, "action-panel").is_none(),
        "its button toggles it"
    );
    press(cx, "ctrl-p");
    press(cx, "ctrl-p");
    assert!(
        label_of(cx, "action-panel").is_none(),
        "its shortcut toggles it"
    );
}

/// The toolbar pad with actions, as the translator has them: Copy first, and
/// "Change Language…" named as the `lang` button, on its shortcut.
fn push_toolbar_with_actions() -> anyhow::Result<Vec<Effect>> {
    let mut view = toolbar_pad(0, "out");
    view.actions = vec![
        Action {
            id: "copy".into(),
            title: "Copy Translation".into(),
            shortcut: None,
        },
        Action {
            id: "lang".into(),
            title: "Change Language…".into(),
            shortcut: Some("ctrl+p".into()),
        },
    ];
    Ok(vec![Effect::PushView(View::Scratchpad(view))])
}

/// A pad action named as a toolbar button opens that button's menu: from Ctrl+K, and by
/// its shortcut while Ctrl+K is open.
#[gpui_kit::test]
fn an_action_named_as_a_button_opens_its_menu(cx: &mut TestAppContext) {
    let (_, events) = pushed(
        cx,
        FakeModule::new(items(), push_toolbar_with_actions).with_view_events(nothing),
    );
    press(cx, MENU_KEY);
    press(cx, "down");
    press(cx, "enter");
    assert_eq!(menu_rows(cx), ["German", "English", "French"]);
    press(cx, "escape");
    press(cx, MENU_KEY);
    press(cx, "ctrl-p");
    assert_eq!(menu_rows(cx), ["German", "English", "French"]);
    assert!(chosen(&events).is_empty(), "nothing went to the module");
}

fn push_busy() -> anyhow::Result<Vec<Effect>> {
    let mut view = toolbar_pad(0, "out");
    view.busy = true;
    Ok(vec![Effect::PushView(View::Scratchpad(view))])
}

#[gpui_kit::test]
fn an_idle_pad_shows_no_busy_line(cx: &mut TestAppContext) {
    pushed(
        cx,
        FakeModule::new(items(), push_toolbar).with_view_events(nothing),
    );
    assert!(label_of(cx, "view-busy").is_none());
}

/// The busy line of a busy pad stays past the idle answer, to finish its sweep, then goes: it
/// never stays on an idle pad.
#[gpui_kit::test]
fn the_busy_line_finishes_its_sweep(cx: &mut TestAppContext) {
    let (core, _) = pushed(
        cx,
        FakeModule::new(items(), push_busy).with_view_events(retoolbar),
    );
    render(cx);
    wait(cx, Duration::from_millis(500));
    render(cx);
    // The answer: idle, a third of the way through the sweep. The sweep hurries to the edge,
    // the whole line lights up and fades: a full stop, quickly.
    type_text(cx, "x");
    wait(cx, DEBOUNCE);
    deliver(cx, &core);
    render(cx);
    assert!(
        label_of(cx, "view-busy").is_some(),
        "still sweeping to the edge"
    );
    wait(cx, Duration::from_millis(400));
    render(cx);
    wait(cx, Duration::from_millis(400));
    render(cx);
    render(cx);
    assert!(
        label_of(cx, "view-busy").is_none(),
        "gone, well before a sweep's time"
    );
}
