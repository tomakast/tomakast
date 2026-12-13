//! Launcher UI on GPUI: the launcher window, its root search list and the
//! stack of module-owned views above it.
//!
//! The daemon calls [`init`] once, sets `cx.set_quit_mode(QuitMode::Explicit)`
//! (the launcher window is closed on every hide, and on Linux GPUI otherwise
//! quits when the last window closes), stores a [`LauncherController`] as a
//! global and calls [`LauncherController::prewarm`] at startup.
//!
//! # Dev-only environment
//!
//! For development runs and screenshots, not user settings; they may change
//! or go without notice:
//!
//! - `TOMAKAST_DEV_QUERY=<text>`: the root search box starts with `<text>`
//!   each time the launcher opens, so a typed query can be shown without
//!   the keyboard.
//! - `TOMAKAST_DEV_ACTIONS=1`: the action panel (Ctrl+K) opens by itself as
//!   soon as there is a selected row with actions, and reopens after it is
//!   closed or a view is pushed, so it can be screenshotted without the
//!   keyboard.
//! - `TOMAKAST_DEV_LIGHT=1`: the launcher uses its light colors whatever the
//!   system appearance, so the light look can be checked on a dark desktop.
//!
//! A flag counts as set when its value is neither empty nor `0`.

mod chrome;
mod fonts;
mod hotkeys;
mod icons;
mod launcher_view;
mod leader_window;
pub mod markdown;
mod named_icon;
mod open_settings;
mod pins;
pub mod plugin_image;
mod preview;
#[cfg(target_os = "macos")]
mod quicklook;
mod root_sections;
mod settings;
mod shortcut;
mod stack;
mod strip;
mod theme;
mod toast;
mod views;
mod window;

use gpui_kit::{App, KeyBinding, NoAction};

pub use fonts::set_text_preference;
pub use hotkeys::HotkeyRequests;
pub use icons::assets;
pub use launcher_view::{
    Confirm, Dismiss, LauncherView, OpenSettings, SelectLeft, SelectNext, SelectPrev, SelectRight,
    StripNext, StripPrev, SubmitForm, ToggleActions,
};
pub use leader_window::{CaptureEvent, CaptureSink, LeaderWindow};
pub use markdown::LinkPolicy;
pub(crate) use open_settings::open_settings_from_launcher;
pub use open_settings::{OpenSettingsHook, open_settings};
pub use preview::{Presenter, set_preview_presenter};
pub use settings::{
    ConfigOpener, PlatformOpener, SettingsController, SettingsPage, SettingsWindow, TimeZoneSource,
};
pub use strip::images::{raster_helper, set_raster_helper};
pub use strip::{CanvasPaintBudget, ReducedMotionSource, tile_name};
pub use theme::set_theme_preference;
pub use views::preview::{set_preview_overlay, set_preview_overlay_beside};
pub use window::LauncherController;

use launcher_view::{BAR_KEY_CONTEXT, KEY_CONTEXT, ROOT_KEY_CONTEXT};

/// Sizes of the theme the integration tests measure the windows against.
#[doc(hidden)]
pub mod test_metrics {
    /// Where the text of a text field (and the keys of a hotkey field) starts, from its edge.
    pub const CONTROL_TEXT_INSET: f32 = crate::theme::CONTROL_TEXT_INSET;
    /// The widest General's config file path is drawn.
    pub const SETTINGS_CONFIG_PATH_WIDTH: f32 = crate::theme::SETTINGS_CONFIG_PATH_WIDTH;
    /// The width of every one-line control of a settings row: fields, dropdowns, hotkey fields.
    pub const SETTINGS_CONTROL_WIDTH: f32 = crate::theme::SETTINGS_CONTROL_WIDTH;
    /// The selected picture's ring, and the gap between it and the picture.
    pub const SELECTED_RING_WIDTH: f32 = crate::theme::SELECTED_RING_WIDTH;
    pub const SELECTED_RING_GAP: f32 = crate::theme::SELECTED_RING_GAP;
}

/// Whether the dev-only flag `name` is set (see the crate docs).
pub(crate) fn dev_flag(name: &str) -> bool {
    dev_flag_value(std::env::var(name).ok().as_deref())
}

fn dev_flag_value(value: Option<&str>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0")
}

/// The "secondary" modifier plus K: Cmd+K on macOS, Ctrl+K elsewhere. The
/// pinned GPUI does not parse the `secondary-` alias, so it is spelled out.
const TOGGLE_ACTIONS_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-k"
} else {
    "ctrl-k"
};

/// Cmd+Enter on macOS, Ctrl+Enter elsewhere: submits the form on top. The
/// pinned GPUI does not parse the `secondary-` alias either.
const SUBMIT_FORM_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

/// Cmd+, on macOS, Ctrl+, elsewhere: opens the settings window.
const OPEN_SETTINGS_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-,"
} else {
    "ctrl-,"
};

/// Key context of the kit's select (a form dropdown), as gpui-base names it.
const SELECT_KEY_CONTEXT: &str = "Select";

/// Key context of a text field of the launcher ([`KEY_CONTEXT`]), as gpui-base names the
/// field's. A binding here matches as deep as the kit's own in the field, and wins over it
/// by coming later.
const FIELD_KEY_CONTEXT: &str = "Launcher > Input";

/// The keys [`init`] binds, in its order: up, down, left, right, enter,
/// escape, the action panel, form submit, settings. Action shortcuts may not
/// take them.
const LAUNCHER_KEYS: [&str; 9] = [
    "up",
    "down",
    "left",
    "right",
    "enter",
    "escape",
    TOGGLE_ACTIONS_KEY,
    SUBMIT_FORM_KEY,
    OPEN_SETTINGS_KEY,
];

/// The preview key where there is a preview (macOS and Linux): [`init`] keeps it from the
/// launcher's text fields, and action shortcuts may not take it. Elsewhere none: Ctrl+Y
/// stays the fields' Redo.
const PREVIEW_KEYS: &[&str] = if cfg!(any(target_os = "macos", target_os = "linux")) {
    &[preview::PREVIEW_KEY]
} else {
    &[]
};

/// The keys that move between form fields; the form view handles them
/// itself, and action shortcuts may not take them either. On the root list
/// they move through the widget strip, bound in [`ROOT_KEY_CONTEXT`], and on a
/// list with filters onto its filter bar, in [`BAR_KEY_CONTEXT`]; only there,
/// so a form keeps its own.
const FORM_FOCUS_KEYS: [&str; 2] = ["tab", "shift-tab"];

/// Initializes GPUI Kit and binds the launcher keys. Call it once, instead of
/// `gpui_kit::init`: the bindings below must come after the Kit's own.
///
/// The theme follows the system appearance: every launcher window syncs it
/// from `window.appearance()` when it opens and tracks its changes. Its text
/// is in the desktop's fonts, else the bundled Inter and JetBrains Mono.
pub fn init(cx: &mut App) {
    fonts::register(cx);
    gpui_kit::init(cx);
    fonts::name_on_theme(cx);
    let [
        up,
        down,
        left,
        right,
        enter,
        escape,
        toggle,
        submit,
        settings,
    ] = LAUNCHER_KEYS;
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new(up, SelectPrev, context),
        KeyBinding::new(down, SelectNext, context),
        KeyBinding::new(left, SelectLeft, context),
        KeyBinding::new(right, SelectRight, context),
        KeyBinding::new(enter, Confirm, context),
        KeyBinding::new(escape, Dismiss, context),
        KeyBinding::new(toggle, ToggleActions, context),
        KeyBinding::new(submit, SubmitForm, context),
        KeyBinding::new(settings, OpenSettings, context),
        // The kit's select takes the submit key to open itself; on a form
        // dropdown it submits the form, as on every other field. Its open
        // list's own binding is deeper and still chooses the option.
        KeyBinding::new(submit, SubmitForm, Some(SELECT_KEY_CONTEXT)),
    ]);
    // The preview key is the launcher's key listener's, which tells a key repeat from a
    // press (a binding cannot): in its text fields no binding takes it, not even the kit's
    // Redo on Linux (Ctrl+Shift+Z still redoes).
    cx.bind_keys(
        PREVIEW_KEYS
            .iter()
            .map(|&key| KeyBinding::new(key, NoAction, Some(FIELD_KEY_CONTEXT))),
    );
    theme::paint_kit_popups(cx);
    // The preview in the system Quick Look panel, or the launcher's own with the files
    // module's built-in preview on.
    #[cfg(target_os = "macos")]
    set_preview_overlay_beside(cx, Box::new(quicklook::QuickLook::default()));
    // The launcher's own, over the results.
    #[cfg(target_os = "linux")]
    set_preview_overlay(cx);
    let [tab, shift_tab] = FORM_FOCUS_KEYS;
    let root = Some(ROOT_KEY_CONTEXT);
    let bar = Some(BAR_KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new(tab, StripNext, root),
        KeyBinding::new(shift_tab, StripPrev, root),
        KeyBinding::new(tab, StripNext, bar),
        KeyBinding::new(shift_tab, StripPrev, bar),
    ]);
}

/// Draws theme-named icons (`Icon::Named`) that are not bundled Lucide names as the files
/// they resolve to in the desktop's icon theme, from now on: the app calls it once, after
/// [`init`]. Without it such icons are monograms, as in the headless tests, which must not
/// depend on the machine's icon theme.
pub fn resolve_named_icons(cx: &mut App) {
    named_icon::start(cx);
}

#[cfg(test)]
mod tests {
    use super::dev_flag_value;

    #[test]
    fn dev_flag_reads_the_env_value() {
        assert!(dev_flag_value(Some("1")));
        assert!(dev_flag_value(Some("true")));
        assert!(!dev_flag_value(Some("")));
        assert!(!dev_flag_value(Some("0")));
        assert!(!dev_flag_value(None));
    }
}
