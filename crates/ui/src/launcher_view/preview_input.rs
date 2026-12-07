//! The preview by keyboard: the preview key, Space in an empty search field, Enter on a
//! placeholder, and the selection it follows. The rules are [`crate::preview`]'s; this asks
//! the modules for the previews.

use gpui_kit::{App, Context, Focusable as _, KeyDownEvent, KeyUpEvent, Keystroke, Window};
use tomakast_core::{PREVIEW_ACTION, Preview, RequestId, View, ViewEvent};

use super::{LauncherView, TogglePreview};
use crate::preview::{Ask, PreviewState};
use crate::stack::{Issuer, RequestKind, StackEntry};
use crate::views::ViewState;
use crate::views::action_panel::PanelTarget;

impl LauncherView {
    /// The selection, if it has a preview: a root item or a row (only those can be asked)
    /// with the preview action among its actions.
    fn preview_target(&self) -> Option<PanelTarget> {
        let (target, actions) = self.selection()?;
        let askable = matches!(target, PanelTarget::Root(_) | PanelTarget::Row { .. });
        (askable && actions.iter().any(|action| action.id == PREVIEW_ACTION)).then_some(target)
    }

    /// The preview key (`mod+y`): opens the preview on the selection, closes it, or on a
    /// placeholder asks for the file itself. With the panel open, it opens the preview of
    /// the panel's target, as a shortcut runs its action. A key repeat where the key would
    /// act does nothing: holding the key does not toggle the preview over and over.
    pub(super) fn toggle_preview(
        &mut self,
        _: &TogglePreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A binding does not tell a repeat from a press: no key-up since the last press is.
        let repeat = std::mem::replace(&mut self.preview_key_down, true);
        if repeat && (self.preview.is_some() || self.preview_target().is_some()) {
            return;
        }
        if let Some(panel) = &self.panel {
            if panel.actions().any(|action| action.id == PREVIEW_ACTION) {
                let target = panel.target.clone();
                self.close_panel(window, cx);
                self.open_preview(target, cx);
            } else {
                // The panel's filter field has its own key.
                cx.propagate();
            }
            return;
        }
        if self.fetch_preview(cx) {
            return;
        }
        if self.preview.is_some() {
            self.close_preview(cx);
            return;
        }
        match self.preview_target() {
            Some(target) => self.open_preview(target, cx),
            // A form's or a pad's text field has its own key (Redo, off macOS).
            None if self.edits_text() => cx.propagate(),
            None => {}
        }
    }

    /// A key-up: the preview key's ends its press, and its next key-down is a press again.
    pub(super) fn preview_key_up(
        &mut self,
        event: &KeyUpEvent,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        let key = Keystroke::parse(crate::preview::PREVIEW_KEY).map(|k| k.key);
        if key.is_ok_and(|key| key == event.keystroke.key) {
            self.preview_key_down = false;
        }
    }

    /// Whether the view on top is one the user writes in: a form or a pad.
    fn edits_text(&self) -> bool {
        matches!(
            self.stack.top(),
            Some(StackEntry {
                view: View::Form(_) | View::Scratchpad(_),
                ..
            })
        )
    }

    /// Space in the root or list search field while it is empty: opens the preview on
    /// the selection or closes it, and types nothing. Returns whether it did.
    /// A held Space where a press would do so is taken too, and does nothing: it neither
    /// toggles the preview nor types.
    pub(super) fn preview_space(
        &mut self,
        event: &KeyDownEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let keystroke = &event.keystroke;
        if keystroke.key != "space" || keystroke.modifiers.modified() || self.panel.is_some() {
            return false;
        }
        if !self.search_field_empty(window, cx) {
            return false;
        }
        if event.is_held {
            return self.preview.is_some() || self.preview_target().is_some();
        }
        if self.preview.is_some() {
            self.close_preview(cx);
            return true;
        }
        match self.preview_target() {
            Some(target) => {
                self.open_preview(target, cx);
                true
            }
            None => false,
        }
    }

    /// Whether the root or list search field has the focus and no text.
    fn search_field_empty(&self, window: &Window, cx: &App) -> bool {
        let input = match self.stack.top() {
            None => &self.input,
            Some(StackEntry {
                state: ViewState::List(state),
                ..
            }) => state.input(),
            Some(_) => return false,
        };
        let input = input.read(cx);
        input.focus_handle(cx).is_focused(window) && input.value().is_empty()
    }

    /// On a placeholder, asks for the file itself (Enter, the preview key). Returns
    /// whether the selection was one.
    pub(super) fn fetch_preview(&mut self, cx: &mut Context<Self>) -> bool {
        // The selection as it is now: a move that did not follow (none should) never makes
        // Enter download another file.
        let selection = self.preview_target();
        let Some(state) = self
            .preview
            .as_mut()
            .filter(|state| state.on_placeholder(selection.as_ref()))
        else {
            return false;
        };
        state.fetch();
        self.ask_preview(cx);
        true
    }

    /// Opens the preview on `target`, asked for explicitly.
    pub(super) fn open_preview(&mut self, target: PanelTarget, cx: &mut Context<Self>) {
        self.close_preview(cx);
        self.preview = Some(PreviewState::open(target));
        self.ask_preview(cx);
    }

    /// The selection moved: an open preview follows it.
    pub(super) fn follow_preview(&mut self, cx: &mut Context<Self>) {
        if self.preview.is_none() {
            return;
        }
        let target = self.preview_target();
        if let Some(state) = &mut self.preview {
            state.select(target, cx);
        }
        self.ask_preview(cx);
    }

    /// Closes the preview, if it is open; an answer still on its way shows nothing, and
    /// the next preview waits for it.
    pub(super) fn close_preview(&mut self, cx: &mut App) {
        if let Some(request) = self.preview.take().and_then(|state| state.close(cx)) {
            self.preview_orphan = Some(request);
        }
    }

    /// The window goes: the preview closes, and the answers it waits for will find no
    /// window (the next showing asks anew).
    pub(super) fn end_preview(&mut self, cx: &mut App) {
        self.close_preview(cx);
        self.preview_orphan = None;
        // Its key-up may never come.
        self.preview_key_down = false;
    }

    /// Asks for what the open preview wants shown, if anything. A request that cannot be
    /// sent shows an error toast; an explicit one closes the preview.
    fn ask_preview(&mut self, cx: &mut Context<Self>) {
        // One request on the module's worker at most, even across a close and an open.
        if self.preview_orphan.is_some() {
            return;
        }
        let Some((target, ask)) = self.preview.as_ref().and_then(PreviewState::to_ask) else {
            return;
        };
        match self.request_preview(&target, cx) {
            Ok(Some(request)) => {
                if let Some(state) = &mut self.preview {
                    state.asked(request, target, ask);
                }
            }
            // The view is gone.
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(error = %e, "preview request failed");
                self.show_error_toast(e, cx);
                if ask == Ask::Explicit {
                    self.close_preview(cx);
                }
            }
        }
    }

    /// Asks the module of `target` for its preview. Not an action: it records no usage and
    /// is not held back by an action on its way, nor does it hold back Enter.
    fn request_preview(
        &mut self,
        target: &PanelTarget,
        cx: &mut Context<Self>,
    ) -> Result<Option<RequestId>, String> {
        match target {
            PanelTarget::Root(id) => {
                let query = self.input.read(cx).value();
                let request = self
                    .core
                    .try_borrow_mut()
                    .map_err(|_| "the core is busy".to_string())?
                    .request_action(id, PREVIEW_ACTION, &query)
                    .map_err(|e| e.to_string())?;
                let issuer = Issuer {
                    window: self.window_number,
                    provider: id.provider(),
                    view: None,
                };
                let now = cx.background_executor().now();
                let kind = RequestKind::Query;
                self.ledger.borrow_mut().issue(request, issuer, kind, now);
                Ok(Some(request))
            }
            PanelTarget::Row { instance, row_id } => {
                let event = ViewEvent::ActionChosen {
                    row_id: row_id.clone(),
                    action_id: PREVIEW_ACTION.to_string(),
                };
                self.issue_view_event(*instance, event, RequestKind::Query, cx)
            }
            PanelTarget::Tile(_) | PanelTarget::HomeEdit(_) | PanelTarget::Toolbar { .. } => {
                Ok(None)
            }
        }
    }

    /// A reply of this window's `request` was applied, holding `preview` if it had one. The
    /// open preview shows it if it is the answer it waits for, and asks for the latest
    /// selection if that moved meanwhile.
    pub(crate) fn preview_answered(
        &mut self,
        request: RequestId,
        preview: Option<Box<Preview>>,
        cx: &mut Context<Self>,
    ) {
        if self.preview_orphan == Some(request) {
            self.preview_orphan = None;
            self.ask_preview(cx);
            return;
        }
        let Some(state) = &mut self.preview else {
            return;
        };
        if state.answered(request, preview, cx) {
            self.ask_preview(cx);
        } else {
            self.preview = None;
        }
    }
}
