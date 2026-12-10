//! The preview of a file or folder (Quick Look on macOS, the launcher's own overlay
//! elsewhere), as the launcher keeps it: what it is of, what is shown, and the one request
//! on its way. What draws it is a [`Presenter`]; this module knows none.
//!
//! The rules:
//!
//! - The user opens it on the selection (`mod+y`, Space in an empty search field): an
//!   *explicit* request.
//! - While it is open, a move of the selection asks for the new one: a *follow* request.
//!   A selection without a preview hides the presenter; the preview stays open, but takes
//!   no key while it shows nothing (Esc and Space do their own work, and it ends).
//! - A follow answer for a file not downloaded (in iCloud only) is shown as a placeholder,
//!   so moving over it downloads nothing. Asking for it explicitly (`mod+y`, Enter) shows
//!   the file; an explicit answer is never a placeholder.
//! - One request is on its way at most: the module's worker also answers the searches, and
//!   a run of arrows must not queue work on it. Moves meanwhile only change what is asked
//!   for next; when the answer comes, an answer for a selection left since is dropped, and
//!   the latest selection is asked for.

use gpui_kit::{App, BorrowAppContext as _, Global, Keystroke};
use tomakast_core::{Hotkey, Preview, RequestId};

use crate::views::action_panel::PanelTarget;

/// Draws the preview. The launcher calls it as the preview opens, follows the selection and
/// closes; it decides nothing.
pub trait Presenter {
    /// Shows `preview`, in place of what is shown. `placeholder`: the file is not downloaded
    /// and must not be read; show its type icon, name, "In iCloud, not downloaded" and size.
    fn show(&mut self, preview: &Preview, placeholder: bool);
    /// Hides what is shown.
    fn hide(&mut self);
}

/// The presenter the launcher draws its preview with. Its observers hear every call to it.
pub(crate) struct PreviewPresenter(Box<dyn Presenter>);

impl Global for PreviewPresenter {}

/// Makes `presenter` draw the launcher's previews from now on. Without one, a preview is
/// kept as if shown, and nothing is drawn.
pub fn set_preview_presenter(cx: &mut App, presenter: Box<dyn Presenter>) {
    cx.set_global(PreviewPresenter(presenter));
}

/// Runs `f` on the presenter, if there is one.
fn present(cx: &mut App, f: impl FnOnce(&mut dyn Presenter)) {
    if cx.has_global::<PreviewPresenter>() {
        cx.update_global::<PreviewPresenter, _>(|presenter, _| f(&mut *presenter.0));
    } else {
        tracing::debug!("no preview presenter; nothing drawn");
    }
}

/// The module whose files and folders have a preview: the built-in files module. A
/// plugin's action of the preview's id is refused by the plugin host, and would be no
/// preview here either.
pub(crate) const PROVIDER: &str = "files";

/// The preview key in GPUI keystroke syntax: Cmd+Y on macOS, Ctrl+Y elsewhere (the text
/// fields' Redo there; Ctrl+Shift+Z still redoes).
pub(crate) const PREVIEW_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-y"
} else {
    "ctrl-y"
};

/// Whether `keystroke` is [`PREVIEW_KEY`]: the same key with the same modifiers.
pub(crate) fn is_preview_key(keystroke: &Keystroke) -> bool {
    Keystroke::parse(PREVIEW_KEY).is_ok_and(|key| {
        key.modifiers == keystroke.modifiers && key.key.eq_ignore_ascii_case(&keystroke.key)
    })
}

/// The key chips of [`PREVIEW_KEY`]: `⌘ Y`, `Ctrl Y`.
pub(crate) fn key_chips() -> Vec<String> {
    let key = if cfg!(target_os = "macos") {
        "super+y"
    } else {
        "ctrl+y"
    };
    Hotkey::parse(key)
        .map(|hotkey| crate::shortcut::chips(&hotkey))
        .unwrap_or_default()
}

/// Why a preview is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// The user asked: the file is shown even when it is not downloaded.
    Explicit,
    /// The selection moved while the preview was open.
    Follow,
}

/// The latest answer applied: for `target`, what the presenter shows. The presenter has
/// the preview itself.
struct Answer {
    target: PanelTarget,
    /// `Some(placeholder)`: the preview, as a placeholder or not. `None`: the module had no
    /// preview for it (the request failed), and the presenter is hidden.
    shown: Option<bool>,
}

impl Answer {
    fn is_shown(&self) -> bool {
        self.shown.is_some()
    }
}

/// The request on its way.
struct Pending {
    request: RequestId,
    target: PanelTarget,
    ask: Ask,
}

/// An open preview.
pub(crate) struct PreviewState {
    /// The selection the preview is of, the latest: what is asked for next while a request
    /// is on its way. `None`: the selection has no preview, and the presenter is hidden.
    target: Option<PanelTarget>,
    /// How `target` is to be asked for.
    ask: Ask,
    answer: Option<Answer>,
    pending: Option<Pending>,
}

impl PreviewState {
    /// Opened by the user on `target`: it is to be asked for explicitly.
    pub(crate) fn open(target: PanelTarget) -> PreviewState {
        PreviewState {
            target: Some(target),
            ask: Ask::Explicit,
            answer: None,
            pending: None,
        }
    }

    /// The selection is `target` now (`None`: it has no preview). A new one is to be
    /// followed; with none, the presenter is hidden.
    pub(crate) fn select(&mut self, target: Option<PanelTarget>, cx: &mut App) {
        if target == self.target {
            return;
        }
        if target.is_none() && self.answer.take().is_some_and(|a| a.is_shown()) {
            present(cx, |p| p.hide());
        }
        self.target = target;
        self.ask = Ask::Follow;
    }

    /// Whether the preview shows something, or will once its answer comes: not while its
    /// selection has none to show (it has no preview, or its module answered none).
    pub(crate) fn is_visible(&self) -> bool {
        let Some(target) = &self.target else {
            return false;
        };
        let answered_none = self
            .answer
            .as_ref()
            .is_some_and(|answer| &answer.target == target && answer.shown.is_none());
        self.pending.is_some() || !answered_none
    }

    /// Whether `selection`, the one the preview is of, is shown as a placeholder.
    pub(crate) fn on_placeholder(&self, selection: Option<&PanelTarget>) -> bool {
        self.answer.as_ref().is_some_and(|answer| {
            answer.shown == Some(true)
                && Some(&answer.target) == self.target.as_ref()
                && Some(&answer.target) == selection
        })
    }

    /// The user asks for the placeholder's file: it is to be asked for explicitly.
    pub(crate) fn fetch(&mut self) {
        self.ask = Ask::Explicit;
    }

    /// What to ask for now, if anything: nothing while a request is on its way, nor when
    /// the selection was answered as it was asked (a placeholder answers a follow only).
    pub(crate) fn to_ask(&self) -> Option<(PanelTarget, Ask)> {
        if self.pending.is_some() {
            return None;
        }
        let target = self.target.clone()?;
        let answered = self.answer.as_ref().is_some_and(|answer| {
            answer.target == target && (self.ask == Ask::Follow || answer.shown != Some(true))
        });
        (!answered).then_some((target, self.ask))
    }

    /// `request` asks for `target`, as `ask`.
    pub(crate) fn asked(&mut self, request: RequestId, target: PanelTarget, ask: Ask) {
        self.pending = Some(Pending {
            request,
            target,
            ask,
        });
    }

    /// Request `request` is answered, with `preview` if the answer holds one. An answer for
    /// the selection as it was asked is shown; one for a selection left since, or a follow
    /// answer when the user asked since, is dropped. Returns `false` when the preview
    /// closes: an explicit request was answered with nothing to show.
    pub(crate) fn answered(
        &mut self,
        request: RequestId,
        preview: Option<Box<Preview>>,
        cx: &mut App,
    ) -> bool {
        let Some(pending) = self.pending.take_if(|p| p.request == request) else {
            return true;
        };
        let current = self.target.as_ref() == Some(&pending.target)
            && (pending.ask == Ask::Explicit || self.ask == Ask::Follow);
        if !current {
            tracing::debug!("preview answer for a selection left since dropped");
            return true;
        }
        let Some(preview) = preview else {
            tracing::debug!(ask = ?pending.ask, "preview request answered without a preview");
            if self.answer.take().is_some_and(|a| a.is_shown()) {
                present(cx, |p| p.hide());
            }
            // Not asked again until the selection moves.
            self.answer = Some(Answer {
                target: pending.target,
                shown: None,
            });
            return pending.ask == Ask::Follow;
        };
        // An info card of a file not downloaded is all the module shows of it, asked for or
        // not (the files module's built-in preview never reads one): not a placeholder that
        // Enter would ask for again, but the file, which Enter opens.
        let placeholder = pending.ask == Ask::Follow
            && preview.dataless
            && !matches!(preview.body, tomakast_core::PreviewBody::Info(_));
        present(cx, |p| p.show(&preview, placeholder));
        self.answer = Some(Answer {
            target: pending.target,
            shown: Some(placeholder),
        });
        true
    }

    /// The preview closes: the presenter hides what it shows. Returns the request still on
    /// its way, if any: its answer finds no preview, and a preview opened again must wait
    /// for it.
    pub(crate) fn close(self, cx: &mut App) -> Option<RequestId> {
        if self.answer.is_some_and(|a| a.is_shown()) {
            present(cx, |p| p.hide());
        }
        self.pending.map(|pending| pending.request)
    }
}

/// What a placeholder says of its file: Quick Look's title, the overlay's status line.
pub(crate) const NOT_DOWNLOADED: &str = "In iCloud, not downloaded";

/// `bytes` as Finder writes a size: in decimal units, one decimal below 10.
pub(crate) fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return if bytes == 1 {
            "1 byte".to_string()
        } else {
            format!("{bytes} bytes")
        };
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value < 9.95 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;
    use tomakast_core::{ItemId, PreviewBody};

    use super::*;

    #[derive(Debug, PartialEq)]
    enum Drawn {
        Show(String, bool),
        Hide,
    }

    struct Recorder(Rc<RefCell<Vec<Drawn>>>);

    impl Presenter for Recorder {
        fn show(&mut self, preview: &Preview, placeholder: bool) {
            self.0
                .borrow_mut()
                .push(Drawn::Show(preview.title.clone(), placeholder));
        }

        fn hide(&mut self) {
            self.0.borrow_mut().push(Drawn::Hide);
        }
    }

    fn recorder(cx: &mut TestAppContext) -> Rc<RefCell<Vec<Drawn>>> {
        let log = Rc::new(RefCell::new(Vec::new()));
        let presenter = Box::new(Recorder(log.clone()));
        cx.update(|cx| set_preview_presenter(cx, presenter));
        log
    }

    fn target(name: &str) -> PanelTarget {
        PanelTarget::Root(ItemId::new("files", name))
    }

    fn preview(name: &str, dataless: bool) -> Option<Box<Preview>> {
        Some(Box::new(Preview {
            path: PathBuf::from(name),
            title: name.to_string(),
            size: Some(1),
            modified: 0,
            created: None,
            dataless,
            body: PreviewBody::System,
        }))
    }

    /// Asks for what `state` wants, as request `n`.
    fn ask(state: &mut PreviewState, n: u64) -> Option<(PanelTarget, Ask)> {
        let (target, ask) = state.to_ask()?;
        state.asked(RequestId(n), target.clone(), ask);
        Some((target, ask))
    }

    #[gpui_kit::test]
    fn moves_while_asking_ask_once_for_the_latest(cx: &mut TestAppContext) {
        let log = recorder(cx);
        let mut state = PreviewState::open(target("a"));
        assert_eq!(ask(&mut state, 1), Some((target("a"), Ask::Explicit)));
        for name in ["b", "c", "d"] {
            cx.update(|cx| state.select(Some(target(name)), cx));
            assert_eq!(state.to_ask(), None, "one request at a time");
        }
        assert!(cx.update(|cx| state.answered(RequestId(1), preview("a", false), cx)));
        assert!(log.borrow().is_empty(), "the answer for a is dropped");
        assert_eq!(ask(&mut state, 2), Some((target("d"), Ask::Follow)));
        assert!(cx.update(|cx| state.answered(RequestId(2), preview("d", false), cx)));
        assert_eq!(*log.borrow(), [Drawn::Show("d".into(), false)]);
        assert_eq!(state.to_ask(), None);
    }

    #[gpui_kit::test]
    fn a_follow_of_a_dataless_file_is_a_placeholder_until_asked(cx: &mut TestAppContext) {
        let log = recorder(cx);
        let mut state = PreviewState::open(target("a"));
        ask(&mut state, 1);
        cx.update(|cx| state.answered(RequestId(1), preview("a", false), cx));
        cx.update(|cx| state.select(Some(target("cloud")), cx));
        assert_eq!(ask(&mut state, 2), Some((target("cloud"), Ask::Follow)));
        cx.update(|cx| state.answered(RequestId(2), preview("cloud", true), cx));
        assert!(state.on_placeholder(Some(&target("cloud"))));
        assert!(!state.on_placeholder(Some(&target("a"))));
        assert_eq!(state.to_ask(), None);
        state.fetch();
        assert_eq!(ask(&mut state, 3), Some((target("cloud"), Ask::Explicit)));
        cx.update(|cx| state.answered(RequestId(3), preview("cloud", true), cx));
        assert!(!state.on_placeholder(Some(&target("cloud"))));
        assert_eq!(
            *log.borrow(),
            [
                Drawn::Show("a".into(), false),
                Drawn::Show("cloud".into(), true),
                Drawn::Show("cloud".into(), false),
            ]
        );
    }

    #[gpui_kit::test]
    fn a_follow_answer_after_a_fetch_is_asked_again(cx: &mut TestAppContext) {
        let log = recorder(cx);
        let mut state = PreviewState::open(target("a"));
        ask(&mut state, 1);
        cx.update(|cx| state.answered(RequestId(1), preview("a", false), cx));
        cx.update(|cx| state.select(Some(target("cloud")), cx));
        ask(&mut state, 2);
        state.fetch();
        cx.update(|cx| state.answered(RequestId(2), preview("cloud", true), cx));
        assert_eq!(*log.borrow(), [Drawn::Show("a".into(), false)]);
        assert_eq!(state.to_ask(), Some((target("cloud"), Ask::Explicit)));
    }

    #[gpui_kit::test]
    fn a_selection_without_a_preview_hides_and_stays_open(cx: &mut TestAppContext) {
        let log = recorder(cx);
        let mut state = PreviewState::open(target("a"));
        ask(&mut state, 1);
        cx.update(|cx| state.answered(RequestId(1), preview("a", false), cx));
        cx.update(|cx| state.select(None, cx));
        assert_eq!(state.to_ask(), None);
        cx.update(|cx| state.select(Some(target("a")), cx));
        assert_eq!(state.to_ask(), Some((target("a"), Ask::Follow)));
        assert_eq!(*log.borrow(), [Drawn::Show("a".into(), false), Drawn::Hide]);
    }

    #[gpui_kit::test]
    fn an_explicit_request_without_a_preview_closes(cx: &mut TestAppContext) {
        let log = recorder(cx);
        let mut state = PreviewState::open(target("a"));
        ask(&mut state, 1);
        assert!(cx.update(|cx| state.answered(RequestId(7), preview("x", false), cx)));
        assert!(!cx.update(|cx| state.answered(RequestId(1), None, cx)));
        assert!(log.borrow().is_empty());
    }

    #[gpui_kit::test]
    fn a_follow_request_without_a_preview_hides(cx: &mut TestAppContext) {
        let log = recorder(cx);
        let mut state = PreviewState::open(target("a"));
        ask(&mut state, 1);
        cx.update(|cx| state.answered(RequestId(1), preview("a", false), cx));
        cx.update(|cx| state.select(Some(target("b")), cx));
        ask(&mut state, 2);
        assert!(cx.update(|cx| state.answered(RequestId(2), None, cx)));
        assert_eq!(state.to_ask(), None, "not asked again until a move");
        cx.update(|cx| state.select(Some(target("c")), cx));
        ask(&mut state, 3);
        assert_eq!(cx.update(|cx| state.close(cx)), Some(RequestId(3)));
        assert_eq!(*log.borrow(), [Drawn::Show("a".into(), false), Drawn::Hide]);
    }

    #[test]
    fn the_key_chips_name_this_platforms_key() {
        let expected = if cfg!(target_os = "macos") {
            ["⌘", "Y"]
        } else {
            ["Ctrl", "Y"]
        };
        assert_eq!(key_chips(), expected);
    }

    #[test]
    fn sizes_read_as_finder_writes_them() {
        let cases = [
            (0, "0 bytes"),
            (1, "1 byte"),
            (999, "999 bytes"),
            (1000, "1.0 KB"),
            (9_949, "9.9 KB"),
            (12_345, "12 KB"),
            (999_499, "999 KB"),
            (999_500, "1.0 MB"),
            (12_000_000_000, "12 GB"),
            (u64::MAX, "18447 PB"),
        ];
        for (bytes, text) in cases {
            assert_eq!(size_text(bytes), text, "{bytes} bytes");
        }
    }
}
