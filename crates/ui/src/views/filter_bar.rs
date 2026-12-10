//! Rows of buttons that open menus: a compose pad's toolbar, in its header
//! ([`super::scratchpad::header_toolbar`]), and a list's filter bar, between the header and
//! the rows ([`render`]). A click runs a button ([`LauncherView::toolbar_clicked`]); where
//! each button was painted is kept, for its menu to hang under it.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, Bounds, Context, Div, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, div, prelude::FluentBuilder as _, px,
};
use tomakast_core::{Action, Hotkey, ToolbarButton};

use crate::launcher_view::LauncherView;
use crate::shortcut;
use crate::theme::{self, Palette};

/// Where each button of a bar was painted last, by index; kept across frames, so that a menu
/// open now hangs under its button as last painted.
pub(crate) type ButtonBounds = Rc<RefCell<Vec<Option<Bounds<Pixels>>>>>;

/// A button's own horizontal padding: its icon starts this far in.
pub(crate) const BUTTON_PADDING: f32 = 8.;
/// The height of a button, and of its icon.
pub(crate) const BUTTON_HEIGHT: f32 = 30.;
const ICON_SIZE: f32 = 18.;
/// The widest a filter button grows: a long folder name is cut short rather than taking the
/// other buttons' room. Five such buttons are wider than the bar, so they may shrink too.
const MAX_BUTTON_WIDTH: f32 = 240.;
/// The room between the buttons of a group.
const BUTTON_GAP: f32 = 4.;

/// Button `ix` of the bar of pushed view `instance`: its icon, its label and, with a menu, a
/// chevron. Tinted, and marked selected for assistive technology, while `active`. `name` is
/// what assistive technology reads, with the button's shortcut. A button that `shrinks` is
/// no wider than [`MAX_BUTTON_WIDTH`], and narrower still when the row is too narrow; its
/// label is cut short. A `focused` button, the keyboard's in a filter bar, has a focus ring.
#[allow(clippy::too_many_arguments)]
pub(crate) fn button(
    instance: u64,
    ix: usize,
    button: &ToolbarButton,
    name: SharedString,
    shrinks: bool,
    focused: bool,
    palette: &Palette,
    cx: &mut Context<LauncherView>,
) -> AnyElement {
    let icon = button.icon.as_ref().map(|icon| {
        crate::views::icon_element(
            crate::icons::IconSpec {
                icon: Some(icon),
                monogram: &button.label,
            },
            ICON_SIZE,
            palette,
        )
    });
    let chevron = (!button.options.is_empty()).then(|| {
        div()
            .flex_none()
            .text_color(palette.muted)
            .child("\u{25be}")
    });
    // Drawn over the button, as the widget strip rings its focused part.
    let ring = focused.then(|| {
        div()
            .id(("toolbar-button-focus", ix))
            .test_support()
            .absolute()
            .inset_0()
            .rounded(px(theme::ACTION_RADIUS))
            .border(px(theme::FOCUS_RING_WIDTH))
            .border_color(palette.text.alpha(0.5))
    });
    div()
        .id(("toolbar-button", ix))
        .role(Role::Button)
        .aria_label(name)
        .aria_selected(button.active)
        .when_some(hotkey(button), |el, hotkey| {
            el.aria_keyshortcuts(shortcut::aria_keys(&hotkey))
        })
        .test_support()
        .relative()
        .flex_none()
        .when(shrinks, |el| el.flex_shrink(1.).max_w(px(MAX_BUTTON_WIDTH)))
        .min_w_0()
        .h(px(BUTTON_HEIGHT))
        .px(px(BUTTON_PADDING))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(theme::ACTION_RADIUS))
        .text_size(theme::text(theme::BODY_TEXT_SIZE))
        .cursor_pointer()
        .when(button.active, |el| el.bg(palette.selected))
        .hover(|el| el.bg(palette.selected))
        .on_click(cx.listener(move |host, _, window, cx| {
            host.toolbar_clicked(instance, ix, window, cx);
        }))
        .children(icon)
        .child(div().min_w_0().truncate().child(button.label.clone()))
        .children(chevron)
        .children(ring)
        .into_any_element()
}

/// The usable shortcut of `button`, if it has one.
fn hotkey(button: &ToolbarButton) -> Option<Hotkey> {
    shortcut::usable(&Action {
        id: button.id.clone(),
        title: button.label.clone(),
        shortcut: button.shortcut.clone(),
    })
}

/// The key chips of `button`'s usable shortcut, `⌘` `1`; `None` without one.
pub(crate) fn key_chips(button: &ToolbarButton) -> Option<Vec<String>> {
    Some(shortcut::chips(&hotkey(button)?))
}

/// A row of `buttons`, the first of them button `first` of its bar; where each is painted is
/// kept in `bounds`.
pub(crate) fn group(bounds: &ButtonBounds, first: usize, buttons: Vec<AnyElement>) -> Div {
    let bounds = bounds.clone();
    div()
        .on_children_prepainted(move |children, _, _| {
            let mut kept = bounds.borrow_mut();
            for (i, b) in children.into_iter().enumerate() {
                if let Some(slot) = kept.get_mut(first + i) {
                    *slot = Some(b);
                }
            }
        })
        .flex()
        .items_center()
        .gap(px(BUTTON_GAP))
        .children(buttons)
}

/// The filter bar of list `instance`: a button per filter, in a row over the list's width; a
/// long label is cut short rather than pushing the last buttons out. Button `focus` has the
/// keyboard. `None` with no filters.
pub(crate) fn render(
    instance: u64,
    filters: &[ToolbarButton],
    bounds: &ButtonBounds,
    focus: Option<usize>,
    cx: &mut Context<LauncherView>,
) -> Option<AnyElement> {
    if filters.is_empty() {
        return None;
    }
    let palette = theme::palette(cx);
    bounds.borrow_mut().resize(filters.len(), None);
    let buttons = filters
        .iter()
        .enumerate()
        .map(|(ix, filter)| {
            let name = accessible_name(filter).into();
            // Every button may shrink, so a long one truncates its label.
            button(
                instance,
                ix,
                filter,
                name,
                true,
                focus == Some(ix),
                &palette,
                cx,
            )
        })
        .collect();
    Some(
        div()
            .id("filter-bar")
            .role(Role::Toolbar)
            .aria_label("Filters")
            .test_support()
            .flex_none()
            .w_full()
            .px(px(theme::VIEW_PADDING - BUTTON_PADDING))
            .py(px(BAR_PADDING_Y))
            .child(group(bounds, 0, buttons).w_full().min_w_0())
            .into_any_element(),
    )
}

/// A key the filter bar acts on while it has, or may take, the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarKey {
    Tab,
    ShiftTab,
    Left,
    Right,
    Up,
    Down,
    Enter,
    Space,
    Escape,
}

/// What a [`BarKey`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarMove {
    /// Not the bar's: the key goes on as before.
    Unhandled,
    /// The focus moved (or stayed at an edge); `None` is back in the search field.
    Moved,
    /// Open the menu of this button.
    Open(usize),
}

/// Where `key` takes the bar's focus `focus` (a button index; `None` in the field) in a
/// bar of `len` buttons. Tab from the field enters at the first button; Tab, Shift+Tab,
/// Left and Right move along it, stopping at the last button, Shift+Tab off the first
/// leaves for the field, as Up and Escape do; Down, Enter and Space open the menu.
pub(crate) fn step(focus: Option<usize>, key: BarKey, len: usize) -> (Option<usize>, BarMove) {
    let Some(i) = focus.filter(|&i| i < len) else {
        return match key {
            BarKey::Tab if len > 0 => (Some(0), BarMove::Moved),
            _ => (None, BarMove::Unhandled),
        };
    };
    let last = len - 1;
    match key {
        BarKey::Tab | BarKey::Right => (Some((i + 1).min(last)), BarMove::Moved),
        BarKey::Left => (Some(i.saturating_sub(1)), BarMove::Moved),
        BarKey::ShiftTab => (i.checked_sub(1), BarMove::Moved),
        BarKey::Up | BarKey::Escape => (None, BarMove::Moved),
        BarKey::Down | BarKey::Enter | BarKey::Space => (Some(i), BarMove::Open(i)),
    }
}

/// The room above and below a filter bar's buttons.
const BAR_PADDING_Y: f32 = 6.;

/// What assistive technology reads for filter button `button`: the menu's name and its
/// choice, "Where: Everywhere". The name is the button's id without its `filter-` prefix,
/// capitalised, as the files screen names them (`filter-where`, …, `sort`); the core has no
/// field for it.
fn accessible_name(button: &ToolbarButton) -> String {
    let id = button.id.strip_prefix("filter-").unwrap_or(&button.id);
    let mut chars = id.chars();
    let name: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => return button.label.clone(),
    };
    format!("{name}: {}", button.label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(id: &str, label: &str) -> String {
        accessible_name(&ToolbarButton {
            id: id.into(),
            label: label.into(),
            icon: None,
            shortcut: None,
            options: Vec::new(),
            selected: None,
            active: false,
        })
    }

    #[test]
    fn bar_keys_move_and_open() {
        use BarKey::*;
        use BarMove::*;
        // From the field only Tab enters, and only a bar with buttons.
        assert_eq!(step(None, Tab, 5), (Some(0), Moved));
        assert_eq!(step(None, Tab, 0), (None, Unhandled));
        for key in [ShiftTab, Left, Right, Up, Down, Enter, Space, Escape] {
            assert_eq!(step(None, key, 5), (None, Unhandled), "{key:?}");
        }
        // Along the bar, stopping at its ends.
        assert_eq!(step(Some(1), Tab, 5), (Some(2), Moved));
        assert_eq!(step(Some(4), Tab, 5), (Some(4), Moved));
        assert_eq!(step(Some(1), Right, 5), (Some(2), Moved));
        assert_eq!(step(Some(4), Right, 5), (Some(4), Moved));
        assert_eq!(step(Some(2), Left, 5), (Some(1), Moved));
        assert_eq!(step(Some(0), Left, 5), (Some(0), Moved));
        assert_eq!(step(Some(2), ShiftTab, 5), (Some(1), Moved));
        // Back to the field.
        assert_eq!(step(Some(0), ShiftTab, 5), (None, Moved));
        assert_eq!(step(Some(3), Up, 5), (None, Moved));
        assert_eq!(step(Some(3), Escape, 5), (None, Moved));
        // The menu.
        for key in [Down, Enter, Space] {
            assert_eq!(step(Some(3), key, 5), (Some(3), Open(3)), "{key:?}");
        }
        // A focus past a bar that shrank counts as none.
        assert_eq!(step(Some(7), Enter, 5), (None, Unhandled));
        assert_eq!(step(Some(7), Tab, 5), (Some(0), Moved));
    }

    #[test]
    fn a_filter_is_read_as_its_menu_and_its_choice() {
        assert_eq!(named("filter-where", "Everywhere"), "Where: Everywhere");
        assert_eq!(named("sort", "Newest ↓"), "Sort: Newest ↓");
        assert_eq!(named("", "Any"), "Any");
    }
}
