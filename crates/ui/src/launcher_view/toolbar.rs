//! The buttons of the top view: a compose pad's toolbar or a list's filter bar. A plain
//! button runs as a pad action; a button with options opens its menu under it (the action
//! panel, anchored), by a click or by its shortcut.

use gpui_kit::{Bounds, Context, KeyDownEvent, Pixels, Point, Window, point, px};
use tomakast_core::{Action, ToolbarButton, View};

use super::LauncherView;
use crate::shortcut;
use crate::stack::StackEntry;
use crate::theme;
use crate::views::ViewState;
use crate::views::action_panel::{ActionPanel, MenuPlace, PanelEntry, PanelTarget, is_current};
use crate::views::filter_bar::{self, BarKey, BarMove};

/// The gap between a button and the menu under it.
const MENU_GAP: f32 = 4.;
/// A menu is never shorter than this: with less room it moves up instead.
const MENU_MIN_HEIGHT: f32 = 160.;

/// The buttons of pushed view `entry`: a compose pad's toolbar (a sheet shows none), or a
/// list's filter bar; `None` for the other views.
fn buttons(entry: &StackEntry) -> Option<&[ToolbarButton]> {
    match &entry.view {
        View::Scratchpad(pad) if pad.output.is_some() => Some(&pad.toolbar),
        View::List(list) => Some(&list.filters),
        _ => None,
    }
}

/// Where button `ix` of pushed view `entry` was painted last.
fn painted(entry: &StackEntry, ix: usize) -> Option<Bounds<Pixels>> {
    match &entry.state {
        ViewState::Scratchpad(state) => state.toolbar_bounds(ix),
        ViewState::List(state) => state.bar_bounds(ix),
        _ => None,
    }
}

impl LauncherView {
    /// Button `ix` of the toolbar or filter bar of pushed view `instance` was clicked (or
    /// its shortcut pressed).
    pub(crate) fn toolbar_clicked(
        &mut self,
        instance: u64,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.stack.get(instance) else {
            return;
        };
        let Some(button) = buttons(entry).and_then(|b| b.get(ix)) else {
            return;
        };
        // The click that ends the press which closed this button's menu.
        let this_button = Some((instance, button.id.clone()));
        if self.menu_closed_by.take() == this_button {
            return;
        }
        // The button of the open menu (its shortcut, or a click) closes it.
        if let Some(panel) = &self.panel
            && let PanelTarget::Toolbar {
                instance: open,
                button: open_button,
            } = &panel.target
            && (*open, open_button) == (instance, &button.id)
        {
            self.close_panel(window, cx);
            return;
        }
        if button.options.is_empty() {
            // A pad's plain button runs as a pad action; a list's filters all have menus.
            if let View::Scratchpad(pad) = &entry.view {
                let (row_id, action_id) = (pad.id.0.clone(), button.id.clone());
                self.run_row_action(instance, row_id, action_id, cx);
            }
            return;
        }
        let entries = button
            .options
            .iter()
            .map(|option| PanelEntry::Choice {
                option: option.clone(),
                current: is_current(button, option),
            })
            .collect();
        let target = PanelTarget::Toolbar {
            instance,
            button: button.id.clone(),
        };
        let selected = button.selected.clone();
        let keys = filter_bar::key_chips(button);
        self.panel = Some(
            ActionPanel::menu(target, entries, selected.as_deref(), window, cx)
                .with_menu_keys(keys),
        );
        cx.notify();
    }

    /// Where the open toolbar menu hangs this frame: under its button as last painted, no
    /// taller than the room down to the footer. `None` for the Ctrl+K panel, and while the
    /// button has not been painted.
    pub(crate) fn menu_place(&self, window: &Window) -> Option<MenuPlace> {
        let (instance, ix) = self.menu_button()?;
        let button = painted(self.stack.get(instance)?, ix)?;
        let anchor = point(button.left(), button.bottom() + px(MENU_GAP));
        let floor = window.viewport_size().height
            - px(theme::shadow_margin() + theme::FOOTER_HEIGHT + theme::POPOVER_MARGIN);
        let room = (floor - anchor.y).max(px(MENU_MIN_HEIGHT));
        Some(MenuPlace {
            anchor,
            max_height: room.min(px(theme::POPOVER_MAX_HEIGHT)),
        })
    }

    /// The pushed view and the button index of the open toolbar menu.
    fn menu_button(&self) -> Option<(u64, usize)> {
        let PanelTarget::Toolbar { instance, button } = &self.panel.as_ref()?.target else {
            return None;
        };
        let ix = buttons(self.stack.get(*instance)?)?
            .iter()
            .position(|b| &b.id == button)?;
        Some((*instance, ix))
    }

    /// A mouse press outside the open toolbar menu closes it. A press on the menu's own
    /// button is remembered, so that its click does not open the menu again.
    pub(crate) fn menu_pressed_outside(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((instance, ix)) = self.menu_button() else {
            return;
        };
        let on_button = self
            .stack
            .get(instance)
            .and_then(|entry| painted(entry, ix))
            .is_some_and(|b| b.contains(&position));
        self.menu_closed_by = match (&self.panel, on_button) {
            (Some(panel), true) => match &panel.target {
                PanelTarget::Toolbar { instance, button } => Some((*instance, button.clone())),
                _ => None,
            },
            _ => None,
        };
        self.close_panel(window, cx);
    }

    /// The toolbar button a pad action `action_id` on `target` stands for: the button of
    /// the same id in that compose pad's toolbar. Not a list's: a row's action is the row's,
    /// whatever its id.
    pub(crate) fn toolbar_button_named(
        &self,
        target: &PanelTarget,
        action_id: &str,
    ) -> Option<(u64, usize)> {
        let PanelTarget::Row { instance, .. } = target else {
            return None;
        };
        let StackEntry {
            view: View::Scratchpad(pad),
            ..
        } = self.stack.get(*instance)?
        else {
            return None;
        };
        pad.output.as_ref()?;
        let ix = pad.toolbar.iter().position(|b| b.id == action_id)?;
        Some((*instance, ix))
    }

    /// `key` as the top list's filter bar takes it (see [`filter_bar::step`]): the keyboard
    /// moves onto, along or off the bar, or opens the focused button's menu. `false`, and
    /// nothing done, for a key the bar leaves alone, with a panel open, and on any other
    /// view.
    pub(crate) fn bar_key(
        &mut self,
        key: BarKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.panel.is_some() {
            return false;
        }
        let Some(StackEntry {
            instance,
            view: View::List(list),
            state: ViewState::List(state),
            ..
        }) = self.stack.top_mut()
        else {
            return false;
        };
        let (focus, moved) = filter_bar::step(state.bar_focus(), key, list.filters.len());
        if moved == BarMove::Unhandled {
            return false;
        }
        state.set_bar_focus(focus);
        let instance = *instance;
        if let BarMove::Open(ix) = moved {
            // The menu goes over the results: the preview closes, as for the Ctrl+K panel.
            self.close_preview(cx);
            self.toolbar_clicked(instance, ix, window, cx);
        }
        cx.notify();
        true
    }

    /// Button `ix`'s shortcut was pressed: if the keyboard is on the top list's filter bar,
    /// it moves to that button.
    pub(crate) fn bar_follows_shortcut(&mut self, ix: usize) {
        if let Some(StackEntry {
            state: ViewState::List(state),
            ..
        }) = self.stack.top_mut()
            && state.bar_focus().is_some()
        {
            state.set_bar_focus(Some(ix));
        }
    }

    /// Whether the keyboard is on the top list's filter bar.
    pub(crate) fn bar_focused(&self) -> bool {
        matches!(
            self.stack.top(),
            Some(StackEntry { state: ViewState::List(state), .. }) if state.bar_focus().is_some()
        )
    }

    /// Any mouse press: the keyboard leaves the top list's filter bar.
    pub(crate) fn leave_bar(&mut self, cx: &mut Context<Self>) {
        if let Some(StackEntry {
            state: ViewState::List(state),
            ..
        }) = self.stack.top_mut()
            && state.bar_focus().is_some()
        {
            state.set_bar_focus(None);
            cx.notify();
        }
    }

    /// The button of the top view (a compose pad's toolbar, a list's filter bar) whose
    /// shortcut `event` is.
    pub(crate) fn toolbar_shortcut(&self, event: &KeyDownEvent) -> Option<(u64, usize)> {
        let entry = self.stack.top()?;
        let buttons = buttons(entry)?;
        let as_actions: Vec<Action> = buttons
            .iter()
            .map(|b| Action {
                id: b.id.clone(),
                title: b.label.clone(),
                shortcut: b.shortcut.clone(),
            })
            .collect();
        let found = shortcut::find(&as_actions, &event.keystroke)?;
        let ix = buttons.iter().position(|b| b.id == found.id)?;
        Some((entry.instance, ix))
    }
}

impl LauncherView {
    /// Sends the choice of option `option_id` (or a picked folder's path) in the menu of
    /// button `button` of pushed view `instance`. A list shows its next rows from the first
    /// one. `false`, and nothing sent, while an action of the view is pending.
    pub(crate) fn choose(
        &mut self,
        instance: u64,
        option_id: String,
        button: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(request) = self.row_action(instance, option_id, button, cx) else {
            return false;
        };
        if let Some(StackEntry {
            view: View::List(list),
            state: ViewState::List(state),
            ..
        }) = self.stack.get_mut(instance)
        {
            state.reset_selection(list.filters.clone(), request);
        }
        true
    }

    /// Opens the system folder dialog for button `button` of pushed view `instance`: the
    /// folder picked is chosen as the button's option; cancel chooses nothing. The launcher
    /// stays up while the dialog has the keyboard. Nothing opens while a dialog is up (the
    /// launcher still takes keys and clicks), nor while an action of the view is pending,
    /// as a row's Enter does nothing then: the folder could not be sent.
    pub(crate) fn pick_folder(
        &mut self,
        instance: u64,
        button: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.picking_folder {
            return;
        }
        let Some(entry) = self.stack.get(instance) else {
            return;
        };
        if self.gated(&entry.provider, Some(instance), cx) {
            return;
        }
        let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        self.picking_folder = true;
        #[cfg(target_os = "macos")]
        let level = below_dialogs(window);
        cx.spawn_in(window, async move |this, cx| {
            let folder = match picked.await {
                Ok(Ok(Some(mut folders))) => folders.pop(),
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, "the folder dialog failed");
                    None
                }
                _ => None,
            };
            // Also when the window has gone: a flag left set would keep the launcher up
            // for good.
            let _ = this.update(cx, |this, _| this.picking_folder = false);
            // The window went while the dialog was up (the launcher was hidden, by its
            // hotkey say): the folder is dropped with it.
            let _ = this.update_in(cx, |this, window, cx| {
                #[cfg(target_os = "macos")]
                restore_level(window, level);
                this.folder_picked(instance, button, folder, window, cx);
            });
        })
        .detach();
    }

    /// The folder dialog closed, with `folder` picked or none: the launcher takes the
    /// keyboard back, and the folder's path is chosen.
    fn folder_picked(
        &mut self,
        instance: u64,
        button: String,
        folder: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.activate_window();
        if let Some(entry) = self.stack.top() {
            entry.state.focus(window, cx);
        }
        let Some(folder) = folder else {
            return;
        };
        let Some(path) = folder.to_str() else {
            self.show_error_toast(format!("Can't search in {}", folder.display()), cx);
            return;
        };
        self.choose(instance, path.to_string(), button, cx);
    }
}

/// macOS: the launcher is a pop-up window, above the folder dialog, which would open behind
/// it. It goes down to the normal level while the dialog is up; its level before.
#[cfg(target_os = "macos")]
fn below_dialogs(window: &Window) -> Option<isize> {
    let (ns_window, _) = crate::quicklook::native(window)?;
    // SAFETY: a live NSWindow, on the main thread.
    unsafe {
        let level: isize = objc2::msg_send![&*ns_window, level];
        let _: () = objc2::msg_send![&*ns_window, setLevel: 0isize];
        Some(level)
    }
}

/// macOS: the launcher goes back to `level`, its level before the dialog.
#[cfg(target_os = "macos")]
fn restore_level(window: &Window, level: Option<isize>) {
    let (Some(level), Some((ns_window, _))) = (level, crate::quicklook::native(window)) else {
        return;
    };
    // SAFETY: a live NSWindow, on the main thread.
    unsafe {
        let _: () = objc2::msg_send![&*ns_window, setLevel: level];
    }
}
