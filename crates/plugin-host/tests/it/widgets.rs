//! Widgets through the host: kitchen-sink's tiles rendered, answered and clicked through a
//! core, on Home and as search tiles, with the host's caps on frames, widget answers, images
//! and widget events.

use crate::support;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use support::harness::*;
use tomakast_core::widget::{
    Frame, KeyEvent, NodeKind, Point, PointerEvent, PointerKind, WidgetEvent, params,
};
use tomakast_core::{Effect, Icon, Modifiers, ToastKind, View};
use tomakast_plugin_host::Opener;

const SINK: &str = "kitchen-sink/indexed";

/// The kitchen-sink harness with `static`, `buttons`, `anim` and `probe` on Home.
fn sink() -> Harness {
    let mut h = harness();
    h.home_widgets(&["static", "buttons", "anim", "probe"]);
    h
}

/// Sets the mode the `probe` widget renders in (see the kitchen-sink crate doc).
fn probe_mode(h: &mut Harness, mode: &str) {
    h.run(SINK, &format!("render:{mode}"))
        .unwrap_or_else(|e| panic!("render:{mode} failed: {e}"));
}

/// The texts of `frame`'s text nodes, in order.
fn texts(frame: &Frame) -> Vec<&str> {
    frame
        .nodes
        .iter()
        .filter_map(|node| match &node.kind {
            NodeKind::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect()
}

/// Renders `widget` until the stored frame passes `drawn`, at most 3 times: a frame that
/// misses the 16 ms soft deadline on a loaded machine is dropped, and 3 stay below the 5 late
/// frames that stop a widget.
fn render_until(h: &mut Harness, widget: &str, drawn: impl Fn(&Frame) -> bool) -> Arc<Frame> {
    let mut last = None;
    for _ in 0..3 {
        last = h.render(widget);
        if let Some(frame) = &last
            && drawn(frame)
        {
            return Arc::clone(frame);
        }
    }
    panic!("{widget} was not drawn in 3 renders; the last frame: {last:?}");
}

/// `probe` rendered in `ok` mode: a column holding the text `ok`.
fn ok_frame(h: &mut Harness) -> Arc<Frame> {
    probe_mode(h, "ok");
    render_until(h, "probe", |frame| texts(frame) == ["ok"])
}

/// What reached the opener; nothing is opened.
#[derive(Default)]
struct FakeOpener(Mutex<Vec<String>>);

impl Opener for FakeOpener {
    fn open_url(&self, url: &str) -> anyhow::Result<()> {
        self.0.lock().unwrap().push(format!("url {url}"));
        Ok(())
    }

    fn open_path(&self, path: &Path) -> anyhow::Result<()> {
        self.0
            .lock()
            .unwrap()
            .push(format!("path {}", path.display()));
        Ok(())
    }
}

/// The plugin still answers: its command runs and `echo:x` is answered.
fn assert_alive(h: &mut Harness) {
    assert!(h.run("kitchen-sink/hello", "run").is_ok());
    assert_eq!(h.search("echo:x").expect("the plugin answers").len(), 1);
}

fn copies(effects: &[Effect]) -> Vec<&str> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::CopyText(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn pointer(node: &str, kind: PointerKind) -> WidgetEvent {
    WidgetEvent::Pointer(PointerEvent {
        node: node.into(),
        kind,
        at: Point { x: 4., y: 4. },
    })
}

/// A harness whose `echo` tile answered `tile:hi`.
fn echo_tile() -> Harness {
    let mut h = harness();
    let answer = h.search_answer("tile:hi");
    assert_eq!(answer.widgets.len(), 1, "{answer:?}");
    h
}

/// The next toast is the host's denial of a `copy-text` that is no user action's.
fn assert_copy_denied(h: &mut Harness) {
    let toast = h.toast();
    assert_eq!(toast.kind, ToastKind::Error, "{toast:?}");
    let message = toast.message.unwrap_or_default();
    assert!(
        message.contains("copy-text needs a user action"),
        "{message}"
    );
}

/// The Home tiles kitchen-sink last heard (its `home` action), once they are `want`; waits
/// up to 5 s for the `home` event.
fn heard_home(h: &mut Harness, want: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let heard = metadata(&h.run(SINK, "home").unwrap())["tiles"].clone();
        if heard == want {
            return;
        }
        assert!(Instant::now() < deadline, "kitchen-sink heard {heard:?}");
        h.settle(Duration::from_millis(10));
    }
}

/// The `home` event tells the plugin its own Home tiles, each widget and params once, in
/// Home order, and again when the list changes; it is no user action and answers nothing.
#[test]
fn the_plugin_hears_its_home_tiles() {
    let mut h = harness();
    h.set_home(vec![
        home_entry(ID, "echo", &[("text", "b")]),
        home_entry("calc", "answer", &[]),
        home_entry(ID, "static", &[]),
        home_entry(ID, "echo", &[("text", "b")]),
        home_entry(ID, "echo", &[("text", "a")]),
    ]);
    heard_home(&mut h, "echo text=b; static; echo text=a");
    h.set_home(vec![home_entry(ID, "static", &[])]);
    heard_home(&mut h, "static");
    h.set_home(Vec::new());
    heard_home(&mut h, "");
    h.settle(Duration::from_millis(50));
    assert!(h.unsolicited.is_empty(), "{:?}", h.unsolicited);
}

/// A Home tile is drawn with its params, and its events carry them.
#[test]
fn a_home_tile_draws_and_acts_with_its_params() {
    let mut h = harness();
    h.set_home(vec![home_entry(ID, "echo", &[("text", "on home")])]);
    let frame = render_until(&mut h, "echo", |_| true);
    assert_eq!(texts(&frame), ["on home"]);
    let copy = WidgetEvent::Action {
        node: None,
        action: "copy".into(),
    };
    let effects = h.widget_event("echo", copy).unwrap();
    assert_eq!(copies(&effects), ["on home"]);
}

#[test]
fn a_frame_round_trips_through_the_host() {
    let mut h = sink();
    let frame = render_until(&mut h, "static", |_| true);
    assert!(
        matches!(frame.nodes[0].kind, NodeKind::Column(_)),
        "{frame:?}"
    );
    assert_eq!(frame.nodes.len(), 3, "{frame:?}");
    for node in &frame.nodes[1..] {
        assert_eq!(node.parent, Some(0));
        assert!(matches!(node.kind, NodeKind::Text(_)), "{node:?}");
    }
    assert_eq!(
        texts(&frame),
        ["Static", "A column with a title and a body"]
    );
}

#[test]
fn a_spinning_render_breaks_the_plugin_at_100_ms() {
    let mut h = sink();
    probe_mode(&mut h, "spin");
    let started = Instant::now();
    assert_eq!(h.render("probe"), None);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert_broken(&mut h, "render-widget did not answer within 100 ms");
}

/// A render over the soft deadline and under the hard one (100 ms of wall time) is dropped,
/// and the plugin lives. The core holds frames to 2 ms of the worker's CPU time here, not
/// 16 ms (64 ms in a debug build): the probe's 30 ms busy-wait is late in either build however
/// loaded the machine is.
#[test]
fn a_slow_render_is_dropped_but_the_plugin_lives() {
    let mut h = sink();
    let ok = ok_frame(&mut h);
    h.core.set_soft_render_deadline(Duration::from_millis(2));
    probe_mode(&mut h, "slow:30");

    assert_eq!(h.render("probe"), Some(ok), "the late frame is dropped");
    assert_eq!(h.search("echo:x").expect("the plugin answers").len(), 1);
}

#[test]
fn a_frame_over_a_cap_is_dropped_not_fatal() {
    let mut h = sink();
    let ok = ok_frame(&mut h);
    for mode in ["big", "bad-tree", "err"] {
        probe_mode(&mut h, mode);
        assert_eq!(
            h.render("probe"),
            Some(ok.clone()),
            "{mode}: the last frame stays"
        );
    }
    assert!(
        h.plugin_events.try_recv().is_err(),
        "the plugin is not broken"
    );
    assert_alive(&mut h);
    // A good frame is stored again.
    assert_eq!(ok_frame(&mut h), ok);
}

#[test]
fn svg_with_external_references_is_refused_when_sent() {
    let mut h = sink();
    let ok = ok_frame(&mut h);
    for kind in ["href", "script", "huge"] {
        probe_mode(&mut h, &format!("bad-svg:{kind}"));
        assert_eq!(h.render("probe"), Some(ok.clone()), "bad-svg:{kind}");
        assert!(
            h.core.widget_image(ID, "bad-svg").is_none(),
            "bad-svg:{kind}"
        );
    }
    for format in ["svg", "png", "jpeg"] {
        probe_mode(&mut h, &format!("image:{format}"));
        let frame = h.render("probe").unwrap();
        assert_eq!(texts(&frame), [format!("image:{format}")]);
        let id = format!("probe-{format}");
        assert!(h.core.widget_image(ID, &id).is_some(), "{id} is stored");
    }
}

/// Ruling U holds in frames too: a `plugin-file` icon reaches the core as the canonical path
/// of a file in the plugin folder, and one that leaves the folder refuses the frame.
#[test]
fn plugin_file_icons_in_frames_resolve_inside_the_folder() {
    let mut h = sink();
    probe_mode(&mut h, "icon:icons/echo.png");
    let frame = h.render("probe").expect("the icon frame");
    let NodeKind::Icon(node) = &frame.nodes[1].kind else {
        panic!("an icon node: {frame:?}");
    };
    let Icon::PluginFile(path) = &node.icon else {
        panic!("a plugin file: {node:?}");
    };
    let folder = loaded().2.canonicalize().unwrap();
    assert_eq!(*path, folder.join("icons/echo.png"));
    for bad in ["missing.png", "icons"] {
        probe_mode(&mut h, &format!("icon:{bad}"));
        assert_eq!(
            h.render("probe"),
            Some(frame.clone()),
            "{bad}: the last frame stays"
        );
    }
}

#[test]
fn the_image_budget_holds() {
    // `init` already sent kitchen-sink's two `anim` images: 62 more fill the budget.
    let mut h = harness();
    let err = h.run(SINK, "image-flood:63").unwrap_err();
    assert!(err.contains("more than 64 images"), "{err}");
    assert!(
        h.core.widget_image(ID, "flood0").is_none(),
        "a rejected answer stores no image"
    );

    h.run(SINK, "image-flood:62").expect("64 images fit");
    assert!(h.core.widget_image(ID, "flood61").is_some());
    let (before, _) = h.core.widget_image(ID, "flood0").unwrap();
    // Replacing an id frees its old bytes first: twice, and the count stays at 64.
    // (other bytes each time: the same bytes would keep the version).
    for format in ["jpeg", "svg"] {
        h.run(SINK, &format!("set-image:flood0:{format}"))
            .expect("a replaced image fits");
    }
    let (after, _) = h.core.widget_image(ID, "flood0").unwrap();
    assert!(after > before, "flood0 was replaced");
    let err = h.run(SINK, "set-image:one-more:png").unwrap_err();
    assert!(err.contains("more than 64 images"), "{err}");
    assert!(h.core.widget_image(ID, "one-more").is_none());
}

#[test]
fn a_condition_tile_answers_with_its_params() {
    let mut h = harness();
    let answer = h.search_answer("tile:hi");
    let [tile] = &answer.widgets[..] else {
        panic!("one widget answer: {answer:?}");
    };
    assert_eq!(tile.widget, "echo");
    assert_eq!(tile.params, params([("text".into(), "hi".into())]));
    assert_eq!(tile.size, None);
    let actions: Vec<&str> = tile.actions.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(actions, ["copy", "copy-twice"]);
    let frame = h.frame("echo").expect("the tile's frame");
    assert_eq!(texts(&frame), ["hi"]);
}

#[test]
fn quarter_tiles_are_drawn_at_a_quarter_of_the_strip() {
    let mut h = harness();
    let answer = h.search_answer("quarters");
    let widgets: Vec<(&str, _)> = answer
        .widgets
        .iter()
        .map(|w| (w.widget.as_str(), w.params.clone()))
        .collect();
    let text = |t: &str| params([("text".to_string(), t.to_string())]);
    assert_eq!(
        widgets,
        [("quarter-a", text("A")), ("quarter-b", text("B"))]
    );
    for (widget, shown) in [("quarter-a", "A"), ("quarter-b", "B")] {
        let frame = h.frame(widget).expect("the tile's frame");
        assert_eq!(texts(&frame), ["Quarter", shown, "173.5 x 120"]);
    }
    let sizes: Vec<_> = h
        .core
        .strip()
        .into_iter()
        .map(|tile| (tile.key.widget.widget, tile.size))
        .collect();
    use tomakast_core::WidgetSize::Quarter;
    assert_eq!(
        sizes,
        [
            ("quarter-a".to_string(), Quarter),
            ("quarter-b".to_string(), Quarter),
        ]
    );
}

/// `query`'s answer is rejected whole, its item too, with one denial toast saying `why`.
fn assert_rejected(query: &str, why: &str) {
    let mut h = harness();
    let answer = h.search_answer(query);
    assert!(answer.items.is_empty(), "{query}: {answer:?}");
    assert!(answer.widgets.is_empty(), "{query}: {answer:?}");
    let toast = h.toast();
    assert_eq!(toast.kind, ToastKind::Error, "{query}: {toast:?}");
    let message = toast.message.unwrap_or_default();
    assert!(message.contains(why), "{query}: {message}");
    h.settle(Duration::from_millis(50));
    assert!(h.take_toast().is_none(), "{query}: one denial toast");
}

/// A search answer naming a widget the plugin does not declare, a param the widget does not
/// declare or one twice, or a size the widget does not offer, is rejected whole.
#[test]
fn a_tile_the_plugin_does_not_declare_rejects_the_search() {
    // (the query kitchen-sink answers with such a tile, what the denial says)
    let cases = [
        ("tile-undeclared", "\"nope\""),
        ("tile-undeclared-param", "declares no param \"nope\""),
        ("tile-repeated-param", "has param \"text\" twice"),
        ("tile-unoffered-size", "is not offered in size \"quarter\""),
    ];
    for (query, why) in cases {
        assert_rejected(query, why);
    }
}

/// A tile's action, a key and a completed click (down and up on the same node) are user
/// actions, so the `copy-text` the echo tile answers them with passes; hovering, a press
/// alone, an up without a down and an up on another node are not, and the host denies it.
/// Any up ends the press.
#[test]
fn copy_text_passes_only_in_answer_to_a_user_action() {
    let action = |action: &str| WidgetEvent::Action {
        node: None,
        action: action.into(),
    };
    let key = WidgetEvent::Key(KeyEvent {
        node: "tile".into(),
        key: "c".into(),
        modifiers: Modifiers::empty(),
    });
    use PointerKind::{Down, Move, Up};
    // (case, each event and what its answer copies, whether the host's denial toast follows)
    type Case = (
        &'static str,
        Vec<(WidgetEvent, &'static [&'static str])>,
        bool,
    );
    let cases: [Case; 7] = [
        (
            "a tile's action",
            vec![
                (action("copy"), &["hi"]),
                (action("copy-twice"), &["hi", "hi"]),
            ],
            false,
        ),
        ("a key", vec![(key, &["hi"])], false),
        ("hovering", vec![(pointer("tile", Move), &[])], true),
        ("a press alone", vec![(pointer("tile", Down), &[])], true),
        // The click is over: another up completes none.
        (
            "a completed click",
            vec![
                (pointer("tile", Down), &[]),
                (pointer("tile", Up), &["hi"]),
                (pointer("tile", Up), &[]),
            ],
            false,
        ),
        (
            "an up without a down",
            vec![(pointer("tile", Up), &[])],
            true,
        ),
        // A later up on the pressed node completes no click either.
        (
            "an up on another node",
            vec![
                (pointer("a", Down), &[]),
                (pointer("b", Up), &[]),
                (pointer("a", Up), &[]),
            ],
            false,
        ),
    ];
    for (case, events, denied) in cases {
        let mut h = echo_tile();
        for (i, (event, copied)) in events.into_iter().enumerate() {
            let effects = h.widget_event("echo", event).unwrap();
            assert_eq!(copies(&effects), copied, "{case}, event {i}: {effects:?}");
        }
        if denied {
            assert_copy_denied(&mut h);
        }
    }
}

#[test]
fn unsolicited_widget_effects_are_rate_limited() {
    let mut h = harness();
    // `init`'s two set-widget-images may still be in the 1 s window: of the 31, the first 28
    // pass at least and the 31st never does (the exact count is `caps::tests`').
    h.run(SINK, "timer-reply:10:image-flood:31").unwrap();
    let toast = h.toast();
    assert_eq!(toast.kind, ToastKind::Error, "{toast:?}");
    let message = toast.message.unwrap_or_default();
    assert!(
        message.contains("more than 30 unsolicited set-widget-image per s"),
        "{message}"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while h.core.widget_image(ID, "flood27").is_none() {
        assert!(Instant::now() < deadline, "the first 28 images arrive");
        h.update();
    }
    assert!(
        h.core.widget_image(ID, "flood30").is_none(),
        "the 31st is dropped"
    );
}

/// `redraw-widget` from `run` follows the declared ids: an undeclared one is an invalid answer.
#[test]
fn redraw_follows_the_declared_widgets() {
    let mut h = sink();
    h.run(SINK, "redraw:probe").unwrap();
    let err = h.run(SINK, "redraw:nope").unwrap_err();
    assert!(err.contains("invalid answer"), "{err}");
}

/// Hovering and pressing are no user actions: what an answer to them may do only in answer to
/// a user action (close the launcher, push or pop a view) is dropped. The click they complete
/// is one, and its answer passes.
#[test]
fn only_a_completed_click_closes_pushes_or_pops() {
    let mut h = sink();
    for node in ["close", "push", "pop"] {
        for kind in [PointerKind::Move, PointerKind::Down] {
            let effects = h.widget_event("probe", pointer(node, kind)).unwrap();
            assert!(effects.is_empty(), "{node} {kind:?}: {effects:?}");
        }
        let up = h
            .widget_event("probe", pointer(node, PointerKind::Up))
            .unwrap();
        let passed = match node {
            "close" => matches!(&up[..], [Effect::CloseWindow]),
            "push" => matches!(&up[..], [Effect::PushView(View::Detail(d))] if d.id.0 == "pushed"),
            _ => matches!(&up[..], [Effect::PopView]),
        };
        assert!(passed, "{node}: {up:?}");
    }
    let toast = h.toast();
    let message = toast.message.unwrap_or_default();
    assert!(
        message
            .contains("close-window needs a user action (an action, a key or a completed click)"),
        "{message}"
    );
}

/// `open` needs a user action: refused while a tile draws, allowed in answer to its action.
#[test]
fn open_needs_a_widget_user_action() {
    let opener = Arc::new(FakeOpener::default());
    let fake: Arc<dyn Opener> = opener.clone();
    let mut h = harness_built(
        |_| {},
        BTreeMap::new(),
        move |plugin| plugin.with_opener(fake),
    );
    h.home_widgets(&["probe"]);
    let url = "https://example.com/";
    probe_mode(&mut h, &format!("open-url:{url}"));
    let frame = render_until(&mut h, "probe", |frame| texts(frame) != ["ok"]);
    let [result] = texts(&frame)[..] else {
        panic!("one text: {frame:?}");
    };
    assert!(
        result.starts_with("Err(") && result.contains("needs a user action"),
        "{result}"
    );
    assert!(
        opener.0.lock().unwrap().is_empty(),
        "nothing opened while drawing"
    );

    let action = WidgetEvent::Action {
        node: None,
        action: format!("open-url:{url}"),
    };
    let effects = h.widget_event("probe", action).unwrap();
    assert_eq!(metadata(&effects)["result"], "Ok(())");
    assert_eq!(*opener.0.lock().unwrap(), [format!("url {url}")]);
}

#[test]
fn kitchen_sink_puts_no_tile_on_home() {
    let mut h = harness();
    h.settle(Duration::from_millis(50));
    assert!(h.core.strip().is_empty(), "{:?}", h.core.strip());
}
