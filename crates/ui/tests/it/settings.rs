//! Headless tests of the settings window: opened through the controller as the daemon does
//! (a kit window with its Root), over a temporary `config.toml`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, BorrowAppContext as _, MouseButton, QuitMode,
    TestAppContext, Window,
};
use tempfile::TempDir;
use tomakast_core::hotkeys::{HotkeyOrigin, HotkeyTarget};
use tomakast_core::store::Store;
use tomakast_core::{
    CatalogPlugin, Core, FontChoice, Hotkey, LocalNow, PluginCatalog, PluginState, RankWeights,
    TextSettings, TextSize, ThemeChoice,
};
use tomakast_ui::{ConfigOpener, HotkeyRequests, SettingsController, SettingsPage};

type Requests = Rc<RefCell<Vec<(HotkeyTarget, Option<Hotkey>, HotkeyOrigin)>>>;

struct FakeRequests(Requests);

impl HotkeyRequests for FakeRequests {
    fn assign(&self, target: HotkeyTarget, hotkey: Option<Hotkey>, origin: HotkeyOrigin) {
        self.0.borrow_mut().push((target, hotkey, origin));
    }
}

struct Setup {
    _dir: TempDir,
    config: PathBuf,
    requests: Requests,
    core: Rc<RefCell<Core>>,
}

fn hk(s: &str) -> Hotkey {
    Hotkey::parse(s).unwrap()
}

/// The controller over a `config.toml` holding `text`, with hotkey requests recorded.
fn setup(cx: &mut TestAppContext, text: &str) -> Setup {
    setup_with(cx, text, new_core())
}

fn new_core() -> Core {
    Core::new(
        Store::open_in_memory().unwrap(),
        RankWeights::default(),
        LocalNow::now(),
    )
    .unwrap()
}

fn setup_with(cx: &mut TestAppContext, text: &str, core: Core) -> Setup {
    setup_in(cx, text, core, "")
}

/// [`setup_with`], with `config.toml` in the folder `folder` of the temporary one.
fn setup_in(cx: &mut TestAppContext, text: &str, core: Core, folder: &str) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join(folder).join("config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, text).unwrap();
    let core = Rc::new(RefCell::new(core));
    let requests = Requests::default();
    cx.update(|cx| {
        cx.set_quit_mode(QuitMode::Explicit);
        tomakast_ui::init(cx);
        let mut controller = SettingsController::new(config.clone(), core.clone());
        controller.set_hotkey_requests(Rc::new(FakeRequests(requests.clone())));
        cx.set_global(controller);
    });
    Setup {
        _dir: dir,
        config,
        requests,
        core,
    }
}

/// Opens the window as the user would see it: active, so focus moves report blurs.
fn open(cx: &mut TestAppContext, page: Option<SettingsPage>) {
    cx.update(|cx| cx.update_global::<SettingsController, _>(|c, cx| c.open(page, cx)));
    cx.run_until_parked();
    on_window(cx, |window, _| window.activate_window());
    cx.run_until_parked();
}

fn window(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(|cx| cx.global::<SettingsController>().window())
        .expect("the settings window is open")
}

/// Runs `f` on a fresh frame of the settings window.
fn on_window<R>(cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    let w = window(cx);
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        f(window, cx)
    })
    .unwrap()
}

fn has_label(cx: &mut TestAppContext, label: &str) -> bool {
    on_window(cx, |window, _| window.try_find_by_label(label).is_some())
}

/// Clicks the element labelled `label`.
fn click(cx: &mut TestAppContext, label: &str) {
    on_window(cx, |window, cx| {
        let at = window.find_by_label(label).bounds().center();
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

fn press(cx: &mut TestAppContext, key: &str) {
    on_window(cx, |window, cx| window.press(key, cx));
    cx.run_until_parked();
}

fn type_text(cx: &mut TestAppContext, text: &str) {
    on_window(cx, |window, cx| window.input(text, cx));
    cx.run_until_parked();
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn config_changed(cx: &mut TestAppContext) {
    cx.update(|cx| cx.update_global::<SettingsController, _>(|c, cx| c.config_changed(cx)));
    cx.run_until_parked();
}

fn value_of(cx: &mut TestAppContext, label: &str) -> Option<String> {
    on_window(cx, |window, _| {
        window.find_by_label(label).value().map(str::to_string)
    })
}

/// The accessible description of the element labelled `label`: how a hotkey stands.
fn description_of(cx: &mut TestAppContext, label: &str) -> Option<String> {
    on_window(cx, |window, _| {
        window
            .find_by_label(label)
            .description()
            .map(str::to_string)
    })
}

/// Clicks the element whose label starts with `prefix`: a line of a list whose title names
/// what the computer has.
fn click_starting(cx: &mut TestAppContext, prefix: &str) {
    let label = labels(cx)
        .into_iter()
        .find(|label| label.starts_with(prefix))
        .unwrap_or_else(|| panic!("no label starts with {prefix:?}"));
    click(cx, &label);
}

/// The list field labelled `field` shows `value`.
fn shows(cx: &mut TestAppContext, field: &str, value: &str) -> bool {
    on_window(cx, |window, _| {
        window
            .try_find_by_label(field)
            .is_some_and(|e| e.value() == Some(value))
    })
}

fn checked(cx: &mut TestAppContext, label: &str) -> Option<bool> {
    on_window(cx, |window, _| window.find_by_label(label).checked())
}

#[gpui_kit::test]
fn window_opens_once_and_switches_page(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    open(cx, None);
    assert!(has_label(cx, "Start at login"));
    assert!(!has_label(cx, "City"));
    open(cx, Some(SettingsPage::Location));
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert!(has_label(cx, "City"));
    assert!(!has_label(cx, "Start at login"));
}

#[gpui_kit::test]
fn a_closed_window_opens_again_on_the_last_page(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    open(cx, Some(SettingsPage::Location));
    let w = window(cx);
    cx.update_window(w, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| cx.global::<SettingsController>().window()),
        None
    );
    open(cx, None);
    assert!(has_label(cx, "City"));
}

#[gpui_kit::test]
fn switch_writes_at_once(cx: &mut TestAppContext) {
    let s = setup(cx, "# mine\n[launcher]\n# login\nautostart = true # yes\n");
    open(cx, None);
    assert_eq!(checked(cx, "Start at login"), Some(true));
    click(cx, "Start at login");
    assert_eq!(
        read(&s.config),
        "# mine\n[launcher]\n# login\nautostart = false # yes\n"
    );
    assert_eq!(checked(cx, "Start at login"), Some(false));
}

#[gpui_kit::test]
fn a_switch_on_a_file_without_the_key_adds_it(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Location));
    assert_eq!(checked(cx, "Look up location by Wi-Fi"), Some(false));
    assert!(!has_label(cx, "Reset Look up location by Wi-Fi"));
    click(cx, "Look up location by Wi-Fi");
    assert_eq!(read(&s.config), "[location]\nwifi_lookup = true\n");
    assert!(has_label(cx, "Reset Look up location by Wi-Fi"));
}

/// Reset removes the key from the file, leaving the rest as it is, and the control shows the
/// default; the reset button goes.
#[gpui_kit::test]
fn reset_removes_the_key(cx: &mut TestAppContext) {
    // What a control shows: a switch "on" or "off", a list its value.
    let shown = |cx: &mut TestAppContext, control: &str| match checked(cx, control) {
        Some(on) => if on { "on" } else { "off" }.to_string(),
        None => value_of(cx, control).unwrap_or_default(),
    };
    // (file, page, control, key, shown before, the file after when known, shown after)
    let cases = [
        (
            "# mine\nzz = 1\n\n[launcher]\nautostart = false\n",
            SettingsPage::General,
            "Start at login",
            "autostart",
            "off",
            Some("# mine\nzz = 1\n"),
            "on",
        ),
        (
            "[appearance]\ntheme = \"light\"\n",
            SettingsPage::Appearance,
            "Theme",
            "theme",
            "Light",
            None,
            "System",
        ),
    ];
    for (text, page, control, key, before, written, after) in cases {
        let s = setup(cx, text);
        open(cx, Some(page));
        assert_eq!(shown(cx, control), before, "{control}");
        let reset = format!("Reset {control}");
        click(cx, &reset);
        let file = read(&s.config);
        assert!(!file.contains(key), "{control}: {file:?}");
        if let Some(written) = written {
            assert_eq!(file, written, "{control}");
        }
        assert_eq!(shown(cx, control), after, "{control}");
        assert!(!has_label(cx, &reset), "{control}");
    }
}

#[gpui_kit::test]
fn city_pick_writes_the_name(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Location));
    click(cx, "City");
    type_text(cx, "Berlin");
    press(cx, "enter");
    assert_eq!(read(&s.config), "[location]\ncity = \"Berlin\"\n");
}

#[gpui_kit::test]
fn city_automatic_removes_the_key(cx: &mut TestAppContext) {
    let s = setup(cx, "[location]\ncity = \"Berlin\"\nwifi_lookup = true\n");
    open(cx, Some(SettingsPage::Location));
    click(cx, "City");
    type_text(cx, "Automatic");
    press(cx, "enter");
    assert_eq!(read(&s.config), "[location]\nwifi_lookup = true\n");
}

/// Location's time zone: unset, "Automatic" names the computer's zone; a zone picked is
/// written to `[location]`, and "Automatic" removes it again.
#[gpui_kit::test]
fn the_time_zone_is_picked_on_location(cx: &mut TestAppContext) {
    let s = setup(cx, "[location]\nwifi_lookup = true\n");
    open(cx, Some(SettingsPage::Location));
    let automatic = value_of(cx, "Time zone").expect("a time zone row");
    assert!(automatic.starts_with("Automatic ("), "{automatic}");
    click(cx, "Time zone");
    type_text(cx, "Asia/Tokyo");
    press(cx, "enter");
    assert_eq!(
        read(&s.config),
        "[location]\nwifi_lookup = true\ntimezone = \"Asia/Tokyo\"\n"
    );
    assert_eq!(value_of(cx, "Time zone").as_deref(), Some("Asia/Tokyo"));
    click(cx, "Time zone");
    type_text(cx, "Automatic");
    press(cx, "enter");
    assert_eq!(read(&s.config), "[location]\nwifi_lookup = true\n");
    assert_eq!(value_of(cx, "Time zone"), Some(automatic));
}

/// The launcher hotkey goes to the daemon, which writes the file once the system took it.
#[gpui_kit::test]
fn hotkey_is_requested_only_on_enter_or_blur(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Launcher));
    assert_eq!(
        value_of(cx, "Launcher hotkey").as_deref(),
        Some("Alt+Space")
    );

    click(cx, "Launcher hotkey");
    press(cx, "ctrl-alt-k");
    assert_eq!(
        value_of(cx, "Launcher hotkey").as_deref(),
        Some("Ctrl+Alt+K")
    );
    assert!(s.requests.borrow().is_empty());
    press(cx, "enter");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Launcher,
            Some(hk("ctrl+alt+k")),
            HotkeyOrigin::Settings
        )]
    );
    assert_eq!(read(&s.config), "");
    // Shown as asked for; the release of Enter does not start another recording.
    assert_eq!(
        value_of(cx, "Launcher hotkey").as_deref(),
        Some("Ctrl+Alt+K")
    );

    click(cx, "Launcher hotkey");
    press(cx, "super-l");
    assert_eq!(value_of(cx, "Launcher hotkey").as_deref(), Some("Super+L"));
    assert_eq!(s.requests.borrow().len(), 1);
    // Clicking elsewhere keeps it: here, the sidebar's search box.
    click(cx, "Search...");
    assert_eq!(s.requests.borrow().last().unwrap().1, Some(hk("super+l")));
}

#[gpui_kit::test]
fn esc_restores_the_file_value(cx: &mut TestAppContext) {
    let s = setup(cx, "[launcher]\nhotkey = \"Super+Space\"\n");
    open(cx, Some(SettingsPage::Launcher));
    click(cx, "Launcher hotkey");
    press(cx, "ctrl-alt-k");
    press(cx, "escape");
    assert_eq!(
        value_of(cx, "Launcher hotkey").as_deref(),
        Some("Super+Space")
    );
    assert!(s.requests.borrow().is_empty());
}

#[gpui_kit::test]
fn hotkey_notices_show_in_the_field_while_open(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    let notice = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            cx.update_global::<SettingsController, _>(|c, cx| {
                c.hotkey_notice(HotkeyTarget::Launcher, "Applies after a restart".into(), cx)
            })
        })
    };
    assert!(!notice(cx), "no window: the caller shows it");
    open(cx, Some(SettingsPage::Launcher));
    assert!(notice(cx));
    assert_eq!(
        description_of(cx, "Launcher hotkey").as_deref(),
        Some("Applies after a restart")
    );
}

#[gpui_kit::test]
fn broken_file_disables_controls_and_shows_the_banner(cx: &mut TestAppContext) {
    let s = setup(cx, "[launcher]\nautostart = false\nhotkey = 5\n");
    open(cx, None);
    let banner = on_window(cx, |window, _| {
        window.find("settings-banner").label().map(str::to_string)
    })
    .unwrap();
    assert!(banner.starts_with("config.toml has an error:"), "{banner}");
    click(cx, "Start at login");
    open(cx, Some(SettingsPage::Launcher));
    click(cx, "Launcher hotkey");
    press(cx, "ctrl-alt-k");
    press(cx, "enter");
    assert_eq!(
        read(&s.config),
        "[launcher]\nautostart = false\nhotkey = 5\n"
    );
    assert!(s.requests.borrow().is_empty());

    // Fixed by hand: the window recovers by itself.
    std::fs::write(&s.config, "[launcher]\nautostart = false\n").unwrap();
    config_changed(cx);
    assert!(on_window(cx, |window, _| window
        .try_find("settings-banner")
        .is_none()));
    open(cx, Some(SettingsPage::General));
    click(cx, "Start at login");
    assert_eq!(read(&s.config), "[launcher]\nautostart = true\n");
}

/// A key the launcher does not know is listed on the page of its table, General for the top
/// level, and only there; a `location`, `home` or `files` that is not a table is on its own
/// page. Each can be removed.
#[gpui_kit::test]
fn unknown_keys_are_listed_on_their_page_and_can_be_removed(cx: &mut TestAppContext) {
    // (file, page, its remove button, text shown, the file after the removal if removed)
    let cases = [
        (
            "zz = 1\n[launcher]\nautostart = false\n",
            SettingsPage::General,
            "Remove zz",
            None,
            Some("[launcher]\nautostart = false\n"),
        ),
        (
            "[location]\nzone = \"x\"\n",
            SettingsPage::Location,
            "Remove location.zone",
            None,
            None,
        ),
        (
            "location = 5\n[launcher]\nautostart = false\n",
            SettingsPage::Location,
            "Remove location",
            Some("location = 5"),
            Some("[launcher]\nautostart = false\n"),
        ),
        (
            "home = 5\n",
            SettingsPage::Home,
            "Remove home",
            None,
            Some(""),
        ),
        (
            "files = 5\n",
            SettingsPage::Files,
            "Remove files",
            None,
            Some(""),
        ),
        (
            "[files]\nzz = 1\n",
            SettingsPage::Files,
            "Remove files.zz",
            Some("files.zz = 1"),
            None,
        ),
    ];
    for (text, page, remove, shown, removed) in cases {
        let s = setup(cx, text);
        if page != SettingsPage::General {
            open(cx, None);
            assert!(!has_label(cx, remove), "{remove}");
        }
        let files = page == SettingsPage::Files;
        open(cx, Some(page));
        if files {
            // The group is at the end of the page, below the window's edge.
            scroll_page(cx, -400.);
        }
        assert!(has_label(cx, remove), "{remove}");
        if let Some(shown) = shown {
            assert!(has_text(cx, shown), "{remove}");
        }
        if let Some(removed) = removed {
            click(cx, remove);
            assert_eq!(read(&s.config), removed, "{remove}");
            assert!(!has_label(cx, remove), "{remove}");
        }
    }
}

/// A built-in key with a value of the wrong kind says so and that the default is used, shows
/// the default and can be reset; the file is left as it is.
#[gpui_kit::test]
fn an_invalid_builtin_value_says_the_default_is_used(cx: &mut TestAppContext) {
    // (file, page, what is said, the field shown with the default, or its reset button)
    let cases = [
        (
            "[appearance]\ntheme = \"blue\"\n",
            SettingsPage::Appearance,
            "Not valid here: \"blue\"; the default is used",
            Some(("Theme", "System")),
            None,
        ),
        (
            "[location]\ncity = 5\n",
            SettingsPage::Location,
            "Not valid here: 5; the default is used",
            None,
            Some("Reset City"),
        ),
    ];
    for (text, page, said, default, reset) in cases {
        let s = setup(cx, text);
        open(cx, Some(page));
        assert!(has_label(cx, said), "{said}");
        if let Some((field, value)) = default {
            assert!(shows(cx, field, value), "{said}");
        }
        if let Some(reset) = reset {
            assert!(has_label(cx, reset), "{said}");
        }
        assert_eq!(read(&s.config), text, "{said}");
    }
}

#[gpui_kit::test]
fn an_outside_edit_updates_the_controls(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, None);
    std::fs::write(
        &s.config,
        "[launcher]\nautostart = false\nhotkey = \"Super+K\"\n",
    )
    .unwrap();
    config_changed(cx);
    open(cx, Some(SettingsPage::Launcher));
    assert_eq!(value_of(cx, "Launcher hotkey").as_deref(), Some("Super+K"));
}

fn set_catalog(cx: &mut TestAppContext, catalog: PluginCatalog) {
    cx.update(|cx| cx.update_global::<SettingsController, _>(|c, cx| c.set_catalog(catalog, cx)));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_plugin_page_opens_by_id_and_shows_its_state(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    set_catalog(
        cx,
        PluginCatalog {
            plugins: vec![CatalogPlugin {
                id: "weather".into(),
                name: "Weather".into(),
                version: "1.0.0".into(),
                author: Some("tomakast".into()),
                state: PluginState::Review,
                preferences: vec![],
                commands: vec![],
                widgets: vec![],
                param_titles: vec![],
            }],
            unavailable: None,
        },
    );
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    assert!(has_label(cx, "Waiting for your approval in the launcher"));
    // A plugin that is not installed has no page: the page on display stays.
    open(cx, Some(SettingsPage::Plugin("calc".into())));
    assert!(has_label(cx, "Waiting for your approval in the launcher"));
}

const WEATHER_OFF: &str = "[enabled_plugins]\nweather = false\n";

#[gpui_kit::test]
fn a_plugin_without_preferences_has_a_page_with_its_switch(cx: &mut TestAppContext) {
    let s = setup(cx, "[plugins.bare]\nkept = 1\n");
    set_catalog(cx, catalog(vec![plugin("bare", "Bare")]));
    open(cx, Some(SettingsPage::Plugin("bare".into())));
    assert!(in_sidebar(cx, "Bare").is_some());
    assert_eq!(checked(cx, "Enabled"), Some(true));
    click(cx, "Enabled");
    // Off is written in its own table: the plugin's own keys stay as they are.
    assert_eq!(
        read(&s.config),
        "[plugins.bare]\nkept = 1\n\n[enabled_plugins]\nbare = false\n"
    );
    assert_eq!(checked(cx, "Enabled"), Some(false));
    assert!(has_label(cx, "Off"));
    // On again: the switch's entry goes, nothing else changes.
    click(cx, "Enabled");
    assert_eq!(read(&s.config), "[plugins.bare]\nkept = 1\n");
    assert_eq!(checked(cx, "Enabled"), Some(true));
    assert!(!has_label(cx, "Off"));
}

#[gpui_kit::test]
fn the_switch_follows_outside_edits(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    assert_eq!(checked(cx, "Enabled"), Some(true));
    std::fs::write(&s.config, WEATHER_OFF).unwrap();
    config_changed(cx);
    assert_eq!(checked(cx, "Enabled"), Some(false));
    assert!(has_label(cx, "Off"));
    // `true` is on, as is a value that is not a boolean.
    for text in [
        "[enabled_plugins]\nweather = true\n",
        "[enabled_plugins]\nweather = \"no\"\n",
    ] {
        std::fs::write(&s.config, text).unwrap();
        config_changed(cx);
        assert_eq!(checked(cx, "Enabled"), Some(true), "{text}");
    }
}

#[gpui_kit::test]
fn plugins_in_review_denied_or_broken_show_their_switch(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(
        cx,
        catalog(vec![
            CatalogPlugin {
                state: PluginState::ManifestError("bad toml".into()),
                ..plugin("broken", "Broken")
            },
            CatalogPlugin {
                state: PluginState::Denied,
                ..plugin("denied", "Denied")
            },
            CatalogPlugin {
                state: PluginState::Review,
                ..plugin("review", "Review")
            },
        ]),
    );
    open(cx, Some(SettingsPage::Plugin("review".into())));
    assert_eq!(checked(cx, "Enabled"), Some(true));
    assert!(has_label(cx, "Waiting for your approval in the launcher"));
    // On does not mean running: the switch says what it waits for.
    open(cx, Some(SettingsPage::Plugin("denied".into())));
    assert_eq!(checked(cx, "Enabled"), Some(true));
    open(cx, Some(SettingsPage::Plugin("broken".into())));
    assert!(has_label(cx, "Manifest error: bad toml"));
    click(cx, "Enabled");
    assert_eq!(read(&s.config), "[enabled_plugins]\nbroken = false\n");
    // Off, whatever the launcher made of it: the switch decides what the page says.
    assert!(has_label(cx, "Off"));
    assert!(!has_label(cx, "Manifest error: bad toml"));
}

/// The top of the element labelled `label`.
#[gpui_kit::test]
fn the_plugins_page_lists_plugins_with_their_switches(cx: &mut TestAppContext) {
    let s = setup(cx, WEATHER_OFF);
    set_catalog(
        cx,
        catalog(vec![
            plugin("calc", "Calculator"),
            CatalogPlugin {
                state: PluginState::Review,
                ..plugin("translator", "Translator")
            },
            weather(),
        ]),
    );
    open(cx, Some(SettingsPage::Plugins));
    // In the sidebar's order, each with its version, what is wrong with it if anything, and its
    // switch.
    assert!(top(cx, "Open Calculator") < top(cx, "Open Translator"));
    assert!(top(cx, "Open Translator") < top(cx, "Open Weather"));
    assert!(has_label(cx, "Calculator: Version 1.0.0"));
    assert!(has_label(
        cx,
        "Translator: Version 1.0.0 · Waiting for your approval"
    ));
    assert!(has_label(cx, "Weather: Version 1.0.0"));
    assert_eq!(checked(cx, "Enable Calculator"), Some(true));
    assert_eq!(checked(cx, "Enable Weather"), Some(false));
    // The switch writes and leaves the page on display.
    click(cx, "Enable Weather");
    assert_eq!(read(&s.config), "");
    assert_eq!(checked(cx, "Enable Weather"), Some(true));
    click(cx, "Enable Calculator");
    assert_eq!(read(&s.config), "[enabled_plugins]\ncalc = false\n");
    assert!(has_label(cx, "Open Calculator"));
    // An outside edit moves the switches.
    std::fs::write(&s.config, WEATHER_OFF).unwrap();
    config_changed(cx);
    assert_eq!(checked(cx, "Enable Calculator"), Some(true));
    assert_eq!(checked(cx, "Enable Weather"), Some(false));
    // A row opens the plugin's page.
    click(cx, "Open Weather");
    assert!(!has_label(cx, "Open Weather"));
    assert_eq!(checked(cx, "Enabled"), Some(false));
    assert!(has_label(cx, "Version 1.0.0 by tomakast"));
}

#[gpui_kit::test]
fn the_plugins_page_searches_the_plugins_fuzzily(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    set_catalog(
        cx,
        catalog(vec![
            plugin("calc", "Calculator"),
            plugin("translator", "Translator"),
            weather(),
        ]),
    );
    open(cx, Some(SettingsPage::Plugins));
    click(cx, "Search plugins");
    // Letters in order, not a substring.
    type_text(cx, "wthr");
    assert!(has_label(cx, "Open Weather"));
    assert!(!has_label(cx, "Open Calculator"));
    assert!(!has_label(cx, "Open Translator"));
    // The switch still works on what is shown.
    assert_eq!(checked(cx, "Enable Weather"), Some(true));
    for _ in 0..4 {
        press(cx, "backspace");
    }
    assert!(has_label(cx, "Open Calculator"));
    assert!(has_label(cx, "Open Translator"));
    type_text(cx, "zzz");
    assert!(has_label(cx, "No plugins match."));
    assert!(!has_label(cx, "Open Weather"));
    // Esc clears the query and keeps the window open.
    press(cx, "escape");
    assert_eq!(value_of(cx, "Search plugins").as_deref(), Some(""));
    assert!(has_label(cx, "Open Weather"));
    assert!(has_label(cx, "Open Calculator"));
}

/// The weather plugin as the folder listing gives it when the plugin runtime is down.
fn weather_not_running() -> CatalogPlugin {
    let wind = ValueKind::Choice(vec![
        ChoiceOption {
            value: "kmh".into(),
            title: "km/h".into(),
        },
        ChoiceOption {
            value: "ms".into(),
            title: "m/s".into(),
        },
    ]);
    CatalogPlugin {
        state: PluginState::NotRunning("no database".into()),
        preferences: vec![PluginPreference {
            default: Some("kmh".into()),
            ..pref("wind", "Wind", None, wind)
        }],
        ..plugin("weather", "Weather")
    }
}

#[gpui_kit::test]
fn plugin_pages_are_editable_when_plugins_do_not_run(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather_not_running()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    assert!(has_label(cx, "Not running: no database"));
    click(cx, "Wind");
    click(cx, "m/s");
    assert_eq!(read(&s.config), "[plugins.weather]\nwind = \"ms\"\n");
}

/// The titles of the sidebar's entries, top to bottom.
fn pages(cx: &mut TestAppContext) -> Vec<String> {
    on_window(cx, |window, _| {
        window
            .within("settings-sidebar")
            .find_all_by_role(gpui_kit::Role::ListItem)
            .iter()
            .filter_map(|entry| entry.label().map(str::to_string))
            .collect()
    })
}

const TABLES: &str = "[plugins.weather]\nunits = \"metric\"\n\n[plugins.gone]\nx = 1\n";

#[gpui_kit::test]
fn no_plugin_pages_until_the_plugins_are_listed(cx: &mut TestAppContext) {
    let _s = setup(cx, TABLES);
    open(cx, None);
    assert_eq!(
        pages(cx),
        [
            "General",
            "Launcher",
            "Appearance",
            "Location",
            "Calendar",
            "Hotkeys",
            "Widgets",
            "Files",
            "About"
        ]
    );
    assert!(!has_label(cx, "Plugins"));
    set_catalog(cx, catalog(vec![weather()]));
    // The listed plugin, and the table of the one that is not installed.
    assert_eq!(
        pages(cx),
        [
            "General",
            "Launcher",
            "Appearance",
            "Location",
            "Calendar",
            "Hotkeys",
            "Widgets",
            "Files",
            "About",
            "Plugins",
            "Weather",
            "gone (not installed)"
        ]
    );
}

#[gpui_kit::test]
fn no_plugin_pages_when_the_folder_cannot_be_listed(cx: &mut TestAppContext) {
    let _s = setup(cx, TABLES);
    open(cx, None);
    set_catalog(
        cx,
        PluginCatalog {
            plugins: vec![],
            unavailable: Some("cannot list /plugins: denied".into()),
        },
    );
    // The Plugins page alone, which says why.
    assert_eq!(
        pages(cx),
        [
            "General",
            "Launcher",
            "Appearance",
            "Location",
            "Calendar",
            "Hotkeys",
            "Widgets",
            "Files",
            "About",
            "Plugins"
        ]
    );
    open(cx, Some(SettingsPage::Plugins));
    assert!(has_label(
        cx,
        "Plugins cannot be listed: cannot list /plugins: denied"
    ));
    assert!(
        !texts(cx)
            .iter()
            .any(|t| t.contains("Plugins are not running"))
    );
}

#[gpui_kit::test]
fn an_outside_edit_back_to_the_window_s_own_text_is_shown(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, None);
    click(cx, "Start at login");
    let own = read(&s.config);
    assert_eq!(own, "[launcher]\nautostart = false\n");
    config_changed(cx);
    std::fs::write(&s.config, "[launcher]\nautostart = true\n").unwrap();
    config_changed(cx);
    assert_eq!(checked(cx, "Start at login"), Some(true));
    // Undone in the editor: the file holds the window's own text again.
    std::fs::write(&s.config, &own).unwrap();
    config_changed(cx);
    assert_eq!(checked(cx, "Start at login"), Some(false));
}

/// Whether a line starting with "Not saved:" is shown.
fn not_saved(cx: &mut TestAppContext) -> bool {
    on_window(cx, |window, _| {
        window
            .elements()
            .iter()
            .any(|e| e.label().is_some_and(|l| l.starts_with("Not saved:")))
    })
}

/// Valid TOML the launcher refuses: no edit of it is written.
const REFUSED: &str = "zz = 1\n[launcher]\nhotkey = 5\n";

/// An edit of a file the launcher refuses (valid TOML, broken on disk before the window heard
/// of it) writes nothing and says "Not saved" under what was edited, which shows the file's
/// value again.
#[gpui_kit::test]
fn an_edit_of_a_refused_file_writes_nothing_and_says_so(cx: &mut TestAppContext) {
    /// What was edited: still there with this value, if any.
    type Shown = Option<(&'static str, Option<&'static str>)>;
    type Edit = fn(&mut TestAppContext);
    let paris = "[location]\ncity = \"Paris\"\n";
    let home = format!("{NOW}\n{NOW}");
    // (name, file, page, widgets installed, refused file, edit, shown after)
    let cases: [(_, _, _, _, _, Edit, Shown); 4] = [
        (
            "a switch",
            "zz = 1\n",
            None,
            false,
            REFUSED.to_string(),
            |cx| click(cx, "Start at login"),
            None,
        ),
        (
            "a removal",
            "zz = 1\n",
            None,
            false,
            REFUSED.to_string(),
            |cx| click(cx, "Remove zz"),
            Some(("Remove zz", None)),
        ),
        (
            "a city pick",
            paris,
            Some(SettingsPage::Location),
            false,
            format!("{paris}[launcher]\nhotkey = 5\n"),
            |cx| {
                click(cx, "City");
                type_text(cx, "Berlin");
                press(cx, "enter");
            },
            Some(("City", Some("Paris"))),
        ),
        (
            "a Home edit",
            &home,
            Some(SettingsPage::Home),
            true,
            format!("[launcher]\nhotkey = 5\n\n{home}"),
            |cx| click(cx, &format!("Remove {}", widget("Current weather", 2))),
            None,
        ),
    ];
    for (name, text, page, widgets, refused, edit, shown) in cases {
        let s = setup(cx, text);
        if widgets {
            set_catalog(cx, catalog(vec![weather_widget()]));
        }
        open(cx, page);
        assert!(!not_saved(cx), "{name}");
        std::fs::write(&s.config, &refused).unwrap();
        edit(cx);
        assert_eq!(read(&s.config), refused, "{name}");
        assert!(not_saved(cx), "{name}");
        match shown {
            Some((label, None)) => assert!(has_label(cx, label), "{name}"),
            Some((label, value)) => assert_eq!(value_of(cx, label).as_deref(), value, "{name}"),
            None => {}
        }
    }
}

#[gpui_kit::test]
fn automatic_removes_a_city_of_the_wrong_type(cx: &mut TestAppContext) {
    let s = setup(cx, "[location]\ncity = 5\nwifi_lookup = true\n");
    open(cx, Some(SettingsPage::Location));
    click(cx, "City");
    type_text(cx, "Automatic");
    press(cx, "enter");
    assert_eq!(read(&s.config), "[location]\nwifi_lookup = true\n");
}

// Plugin pages.

use tomakast_core::settings_schema::{ChoiceOption, NumberRange, ValueKind};
use tomakast_core::{CatalogCommand, ItemId, PluginPreference};

fn pref(key: &str, title: &str, description: Option<&str>, kind: ValueKind) -> PluginPreference {
    PluginPreference {
        key: key.into(),
        title: title.into(),
        description: description.map(str::to_string),
        kind,
        default: None,
        reported_default: None,
    }
}

fn plugin(id: &str, name: &str) -> CatalogPlugin {
    CatalogPlugin {
        id: id.into(),
        name: name.into(),
        version: "1.0.0".into(),
        author: Some("tomakast".into()),
        state: PluginState::Running,
        preferences: vec![],
        commands: vec![],
        widgets: vec![],
        param_titles: vec![],
    }
}

/// Weather: one preference of each kind and one command.
fn weather() -> CatalogPlugin {
    let units = ValueKind::Choice(vec![
        ChoiceOption {
            value: "metric".into(),
            title: "Metric".into(),
        },
        ChoiceOption {
            value: "imperial".into(),
            title: "Imperial".into(),
        },
    ]);
    let precision = ValueKind::Number(NumberRange {
        min: Some(0.),
        max: Some(20.),
        step: Some(1.),
        integer: true,
    });
    CatalogPlugin {
        preferences: vec![
            PluginPreference {
                default: Some("Ann".into()),
                ..pref(
                    "greeting",
                    "Greeting",
                    Some("Who the forecast greets."),
                    ValueKind::Text,
                )
            },
            PluginPreference {
                default: Some("true".into()),
                ..pref(
                    "alerts",
                    "Alerts",
                    Some("Warn about storms."),
                    ValueKind::Bool,
                )
            },
            PluginPreference {
                default: Some("metric".into()),
                ..pref("units", "Units", Some("How values are shown."), units)
            },
            PluginPreference {
                default: Some("10".into()),
                ..pref("precision", "Precision", Some("Digits shown."), precision)
            },
        ],
        commands: vec![CatalogCommand {
            id: "forecast".into(),
            title: "Forecast".into(),
            icon: Some("cloud".into()),
        }],
        ..plugin("weather", "Weather")
    }
}

fn catalog(plugins: Vec<CatalogPlugin>) -> PluginCatalog {
    PluginCatalog {
        plugins,
        unavailable: None,
    }
}

/// The text of every label shown: titles, descriptions, group titles.
fn texts(cx: &mut TestAppContext) -> Vec<String> {
    on_window(cx, |window, _| {
        window
            .find_all_by_role(gpui_kit::Role::Label)
            .iter()
            .filter_map(|e| e.value().map(str::to_string))
            .collect()
    })
}

fn has_text(cx: &mut TestAppContext, text: &str) -> bool {
    texts(cx).iter().any(|t| t == text)
}

/// Clicks the sidebar entry titled `title`.
fn click_page(cx: &mut TestAppContext, title: &str) {
    on_window(cx, |window, cx| {
        let at = window
            .within("settings-sidebar")
            .find_by_label(title)
            .bounds()
            .center();
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn plugin_page_shows_each_kind(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    for text in ["Greeting", "Alerts", "Units", "Precision"] {
        assert!(has_text(cx, text), "{text}: {:?}", texts(cx));
    }
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Ann"));
    assert_eq!(checked(cx, "Alerts"), Some(true));
    assert!(shows(cx, "Units", "Metric"));
    let precision = on_window(cx, |window, _| window.find_by_label("Precision").role());
    assert_eq!(precision, Some(gpui_kit::Role::SpinButton));
    assert_eq!(value_of(cx, "Forecast").as_deref(), Some("Add hotkey"));
}

#[gpui_kit::test]
fn a_switch_preference_writes_a_boolean(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Alerts");
    assert_eq!(read(&s.config), "[plugins.weather]\nalerts = false\n");
    assert!(has_label(cx, "Reset Alerts"));
    click(cx, "Reset Alerts");
    assert_eq!(read(&s.config), "");
}

#[gpui_kit::test]
fn choice_writes_the_option_value(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Units");
    click(cx, "Imperial");
    assert_eq!(read(&s.config), "[plugins.weather]\nunits = \"imperial\"\n");
    assert!(shows(cx, "Units", "Imperial"));
}

/// A plugin's text or number field reaches the file on Enter only, a number as a TOML number;
/// typing alone leaves the file alone.
#[gpui_kit::test]
fn a_plugin_field_is_written_on_enter_only(cx: &mut TestAppContext) {
    // (field, backspaces at its end, then typed, the file after Enter; no Enter when none)
    let cases = [
        (
            "Greeting",
            0,
            "a",
            Some("[plugins.weather]\ngreeting = \"Anna\"\n"),
        ),
        (
            "Precision",
            2,
            "12",
            Some("[plugins.weather]\nprecision = 12\n"),
        ),
        ("Precision", 1, "", None),
    ];
    for (field, backspaces, typed, written) in cases {
        let s = setup(cx, "");
        set_catalog(cx, catalog(vec![weather()]));
        open(cx, Some(SettingsPage::Plugin("weather".into())));
        click(cx, field);
        press(cx, "end");
        for _ in 0..backspaces {
            press(cx, "backspace");
        }
        if !typed.is_empty() {
            type_text(cx, typed);
        }
        assert_eq!(read(&s.config), "", "{field} {typed:?}");
        if let Some(written) = written {
            press(cx, "enter");
            assert_eq!(read(&s.config), written, "{field} {typed:?}");
        }
    }
}

#[gpui_kit::test]
fn invalid_plugin_value_shows_error_state(cx: &mut TestAppContext) {
    let s = setup(
        cx,
        "[plugins.weather]\nunits = \"kelvin\"\nprecision = \"high\"\n",
    );
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    assert!(has_label(cx, "Not valid here: \"kelvin\""));
    assert!(has_label(cx, "Not valid here: \"high\""));
    // The controls show the default in effect; nothing is rewritten, not even when the
    // number field is entered and left.
    assert!(shows(cx, "Units", "Metric"));
    click(cx, "Precision");
    press(cx, "enter");
    click(cx, "Search...");
    assert_eq!(
        read(&s.config),
        "[plugins.weather]\nunits = \"kelvin\"\nprecision = \"high\"\n"
    );
    click(cx, "Reset Units");
    assert_eq!(read(&s.config), "[plugins.weather]\nprecision = \"high\"\n");
}

#[gpui_kit::test]
fn undeclared_keys_are_read_only_with_remove(cx: &mut TestAppContext) {
    let s = setup(cx, "[plugins.weather]\nold = 5\nunits = \"metric\"\n");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    assert!(has_label(cx, "old = 5"));
    scroll_page(cx, -400.);
    click(cx, "Remove old");
    assert_eq!(read(&s.config), "[plugins.weather]\nunits = \"metric\"\n");
    assert!(!has_label(cx, "old = 5"));
}

/// The `[plugins.x]` of no installed plugin, empty or not, has its page: its keys read-only,
/// each with Remove, and Remove all, after which the page is gone.
#[gpui_kit::test]
fn the_table_of_no_installed_plugin_can_be_removed(cx: &mut TestAppContext) {
    // (name, file, plugins installed, keys shown, one removed and the file after, the file
    // after Remove all)
    let cases = [
        ("empty", "[plugins.gone]\n", vec![], vec![], None, ""),
        (
            "with keys",
            "[launcher]\nautostart = false\n\n[plugins.gone]\na = 1\nb = \"x\"\n",
            vec![weather()],
            vec!["a = 1", "b = \"x\""],
            Some((
                "Remove b",
                "[launcher]\nautostart = false\n\n[plugins.gone]\na = 1\n",
            )),
            "[launcher]\nautostart = false\n",
        ),
    ];
    for (name, text, plugins, keys, removed, after) in cases {
        let s = setup(cx, text);
        set_catalog(cx, catalog(plugins));
        open(cx, Some(SettingsPage::Plugin("gone".into())));
        for key in &keys {
            assert!(has_label(cx, key), "{name}: {key}");
        }
        if let Some((remove, file)) = removed {
            click(cx, remove);
            assert_eq!(read(&s.config), file, "{name}");
        }
        click(cx, "Remove all settings of gone");
        assert_eq!(read(&s.config), after, "{name}");
        // Its page is gone; the window shows another.
        for key in &keys {
            assert!(!has_label(cx, key), "{name}: {key}");
        }
    }
}

#[gpui_kit::test]
fn manifest_error_page_has_no_remove_all(cx: &mut TestAppContext) {
    let _s = setup(cx, "[plugins.broken]\na = 1\n");
    let broken = CatalogPlugin {
        version: String::new(),
        author: None,
        state: PluginState::ManifestError("bad toml".into()),
        ..plugin("broken", "broken")
    };
    set_catalog(cx, catalog(vec![broken]));
    open(cx, Some(SettingsPage::Plugin("broken".into())));
    assert!(has_label(cx, "Manifest error: bad toml"));
    assert!(has_label(cx, "a = 1"));
    assert!(!has_label(cx, "Remove a"));
    assert!(!has_label(cx, "Remove all settings of broken"));
}

#[gpui_kit::test]
fn command_hotkey_field_sends_a_request(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Forecast");
    press(cx, "ctrl-alt-w");
    press(cx, "enter");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Item(ItemId::new("weather", "forecast")),
            Some(hk("ctrl+alt+w")),
            HotkeyOrigin::Settings
        )]
    );
}

#[gpui_kit::test]
fn a_catalog_change_keeps_the_page_on_display(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    assert!(shows(cx, "Units", "Metric"));
    // A plugin sorted before Weather arrives: Weather's page moves down one.
    set_catalog(cx, catalog(vec![plugin("alarm", "Alarm"), weather()]));
    assert!(shows(cx, "Units", "Metric"));
    // And leaves again.
    set_catalog(cx, catalog(vec![weather()]));
    assert!(shows(cx, "Units", "Metric"));
}

#[gpui_kit::test]
fn a_plugin_page_asked_for_before_the_catalog_lists_it_opens_once_listed(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    assert!(has_label(cx, "Start at login"));
    set_catalog(cx, catalog(vec![weather()]));
    assert!(shows(cx, "Units", "Metric"));
}

#[gpui_kit::test]
fn plugin_pages_come_by_name_then_tables_without_a_plugin(cx: &mut TestAppContext) {
    let _s = setup(cx, "[plugins.zed]\na = 1\n[plugins.beta]\nb = 2\n");
    set_catalog(cx, catalog(vec![plugin("alarm", "Alarm"), weather()]));
    open(cx, None);
    click_page(cx, "Weather");
    assert!(shows(cx, "Units", "Metric"));
    click_page(cx, "beta (not installed)");
    assert!(has_label(cx, "b = 2"));
    click_page(cx, "zed (not installed)");
    assert!(has_label(cx, "a = 1"));
}

/// A command's notice shows in the command's field, not in the launcher hotkey's.
#[gpui_kit::test]
fn a_command_s_notice_shows_in_its_field(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Forecast");
    press(cx, "ctrl-alt-w");
    press(cx, "enter");
    // Enter kept the combination: the field is not recording again.
    assert_eq!(value_of(cx, "Forecast").as_deref(), Some("Ctrl+Alt+W"));
    cx.update(|cx| {
        cx.update_global::<SettingsController, _>(|c, cx| {
            c.hotkey_notice(
                HotkeyTarget::Item(ItemId::new("weather", "forecast")),
                "Refused by the desktop".into(),
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert_eq!(
        description_of(cx, "Forecast").as_deref(),
        Some("Refused by the desktop")
    );
    assert_eq!(value_of(cx, "Forecast").as_deref(), Some("Add hotkey"));
    open(cx, Some(SettingsPage::Launcher));
    assert_eq!(description_of(cx, "Launcher hotkey"), None);
}

/// Emptying a text preference removes the key; the field then shows the default in effect.
#[gpui_kit::test]
fn an_emptied_text_preference_falls_back_to_the_default(cx: &mut TestAppContext) {
    let s = setup(cx, "[plugins.weather]\ngreeting = \"Bob\"\n");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Greeting");
    press(cx, "end");
    for _ in 0..3 {
        press(cx, "backspace");
    }
    press(cx, "enter");
    assert_eq!(read(&s.config), "");
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Ann"));
}

/// Out of range: refused with a hint on Enter and on blur alike; the typed text stays and
/// the file is not touched.
#[gpui_kit::test]
fn an_out_of_range_number_is_refused_on_enter_and_on_blur(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Precision");
    press(cx, "end");
    type_text(cx, "0");
    press(cx, "enter");
    assert_eq!(read(&s.config), "");
    assert!(has_label(cx, "Enter a whole number from 0 to 20."));
    click(cx, "Search...");
    assert_eq!(read(&s.config), "");
    assert!(has_label(cx, "Enter a whole number from 0 to 20."));
    // Still typed: fixed and confirmed, it is written.
    click(cx, "Precision");
    press(cx, "end");
    press(cx, "backspace");
    press(cx, "backspace");
    type_text(cx, "2");
    press(cx, "enter");
    assert_eq!(read(&s.config), "[plugins.weather]\nprecision = 12\n");
}

/// A plugin page asked for early does not pull the user away from a page they went to.
#[gpui_kit::test]
fn a_pending_plugin_page_is_dropped_once_the_user_changes_page(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click_page(cx, "Location");
    assert!(has_label(cx, "City"));
    set_catalog(cx, catalog(vec![weather()]));
    assert!(has_label(cx, "City"));
    assert!(!shows(cx, "Units", "Metric"));
}

/// A renamed preference or command: the reused field takes the new name.
#[gpui_kit::test]
fn a_renamed_preference_renames_its_field(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    let mut renamed = weather();
    renamed.preferences[0].title = "Salutation".into();
    renamed.commands[0].title = "Outlook".into();
    set_catalog(cx, catalog(vec![renamed]));
    assert!(has_label(cx, "Salutation"));
    assert!(has_label(cx, "Outlook"));
    assert!(!has_label(cx, "Greeting"));
}

/// A choice without a value shows "Not set" when it has no default, and "Automatic" when the
/// plugin works one out as it runs: once it tells a default of any of its choices (even one
/// the list does not have), or after it withdraws the one it told; a told default is shown
/// as its option. Picking an option writes it.
#[gpui_kit::test]
fn a_choice_without_a_value_shows_automatic_or_not_set(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    cx.update(|cx| {
        cx.update_global::<SettingsController, _>(|c, _| {
            c.set_time_zone_source(Arc::new(|| Some("Asia/Tokyo".into())))
        })
    });
    let weather = |told: Option<&str>| {
        let mut plugin = weather();
        plugin.preferences[2].default = None;
        plugin.preferences[0].reported_default = told.map(Into::into);
        plugin
    };
    let pickers = |first: Option<&str>, second: Option<&str>| {
        let mut plugin = pickers();
        plugin.preferences[1].reported_default = first.map(Into::into);
        plugin.preferences[2].reported_default = second.map(Into::into);
        plugin
    };
    // (name, plugin, field, shown)
    let cases = [
        ("no default", weather(None), "Units", "Not set"),
        ("another told", weather(Some("Bea")), "Units", "Automatic"),
        (
            "none told",
            pickers(None, None),
            "Secondary language",
            "Not set",
        ),
        (
            "told",
            pickers(Some("de"), Some("en")),
            "Secondary language",
            "English",
        ),
        (
            "withdrawn",
            pickers(Some("en"), None),
            "Secondary language",
            "Automatic",
        ),
        // Russian is told for the other choice, one the list has: it is that choice's
        // default, and this one's is not known.
        (
            "the other told",
            pickers(Some("ru"), None),
            "Secondary language",
            "Automatic",
        ),
    ];
    for (name, plugin, field, shown) in cases {
        let page = SettingsPage::Plugin(plugin.id.clone());
        set_catalog(cx, catalog(vec![plugin]));
        open(cx, Some(page));
        assert_eq!(
            value_of(cx, field).as_deref(),
            Some(shown),
            "{field}: {name}"
        );
    }
    click(cx, "Secondary language");
    type_text(cx, "English");
    press(cx, "enter");
    assert_eq!(read(&s.config), "[plugins.pickers]\nsecond = \"en\"\n");
}

// The Hotkeys page.

use tomakast_core::hotkeys::{HotkeyState, HotkeyTable, ItemHotkey};
use tomakast_core::index::Action;
use tomakast_core::testing::{FakeModule, wait_event};
use tomakast_core::{Item, ItemKind};

fn fake_item(local: &str, title: &str) -> Item {
    Item {
        id: ItemId::new("demo", local),
        title: title.into(),
        subtitle: None,
        keywords: Vec::new(),
        icon: None,
        kind: ItemKind::Application,
        source: None,
        actions: vec![Action {
            id: "open".into(),
            title: "Open".into(),
            shortcut: None,
        }],
    }
}

/// As [`setup`], over a core that indexed Firefox, Files and Terminal (`demo/<name>`).
fn setup_items(cx: &mut TestAppContext, text: &str) -> Setup {
    let mut core = new_core();
    let items = vec![
        fake_item("firefox", "Firefox"),
        fake_item("files", "Files"),
        fake_item("terminal", "Terminal"),
    ];
    // The built-in demo module's provider: its group is "Demo".
    core.register(Box::new(
        FakeModule::new(items, || Ok(Vec::new())).with_id("demo"),
    ));
    core.start_modules();
    let ev = wait_event(&core.events());
    core.apply(ev, LocalNow::now());
    setup_with(cx, text, core)
}

fn fake(local: &str) -> ItemId {
    ItemId::new("demo", local)
}

/// The launcher on Alt+Space and these item hotkeys, as the daemon applied them.
fn table(items: &[(&str, &str, HotkeyState)]) -> HotkeyTable {
    HotkeyTable {
        launcher: Some(hk("alt+space")),
        launcher_state: Some(HotkeyState::Active { trigger: None }),
        items: items
            .iter()
            .map(|(local, hotkey, state)| ItemHotkey {
                item: fake(local),
                hotkey: hk(hotkey),
                state: state.clone(),
            })
            .collect(),
        ..HotkeyTable::default()
    }
}

fn set_table(cx: &mut TestAppContext, table: HotkeyTable) {
    cx.update(|cx| {
        cx.update_global::<SettingsController, _>(|c, cx| c.set_hotkey_table(table, cx))
    });
    cx.run_until_parked();
}

/// The daemon's answer to the change of `target` asked for in the window.
fn notice(cx: &mut TestAppContext, target: HotkeyTarget, text: &str) {
    cx.update(|cx| {
        cx.update_global::<SettingsController, _>(|c, cx| c.hotkey_notice(target, text.into(), cx))
    });
    cx.run_until_parked();
}

fn top(cx: &mut TestAppContext, label: &str) -> gpui_kit::Pixels {
    on_window(cx, |window, _| window.find_by_label(label).bounds().top())
}

const ACTIVE: HotkeyState = HotkeyState::Active { trigger: None };

/// Every `[hotkeys]` entry by its item's title, or, when the item is not indexed, by its id
/// without its source (and an application's without `.desktop`); the launcher hotkey is on
/// General, not here.
#[gpui_kit::test]
fn hotkeys_page_lists_the_items(cx: &mut TestAppContext) {
    let _s = setup_items(
        cx,
        "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n\"Ctrl+Alt+G\" = \"apps/gone.desktop\"\n",
    );
    open(cx, Some(SettingsPage::Hotkeys));
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Ctrl+Alt+F"));
    assert_eq!(value_of(cx, "gone").as_deref(), Some("Ctrl+Alt+G"));
    assert!(!has_label(cx, "apps/gone.desktop"));
    // Applications come first.
    assert!(top(cx, "gone") < top(cx, "Firefox"));
    assert!(!has_label(cx, "Add hotkey…"));
}

/// Applications, as the launcher's apps module indexes them.
fn app_item(local: &str, title: &str) -> Item {
    Item {
        id: ItemId::new("apps", local),
        ..fake_item(local, title)
    }
}

/// As [`setup`], over a core whose applications are Firefox and Terminal.
fn setup_apps(cx: &mut TestAppContext, text: &str) -> Setup {
    let mut core = new_core();
    let apps = vec![
        app_item("firefox.desktop", "Firefox"),
        app_item("terminal.desktop", "Terminal"),
    ];
    core.register(Box::new(
        FakeModule::new(apps, || Ok(Vec::new())).with_id("apps"),
    ));
    core.start_modules();
    let ev = wait_event(&core.events());
    core.apply(ev, LocalNow::now());
    setup_with(cx, text, core)
}

fn expanded(cx: &mut TestAppContext, label: &str) -> Option<bool> {
    on_window(cx, |window, _| window.find_by_label(label).expanded())
}

const APPLICATIONS: &str = "Applications, 2 items";
const WEATHER: &str = "Weather, 1 item";

/// Items in groups by where they come from, Applications first; no "Add hotkey…".
#[gpui_kit::test]
fn hotkeys_lists_items_by_source(cx: &mut TestAppContext) {
    let _s = setup_apps(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Hotkeys));
    assert!(has_label(cx, APPLICATIONS));
    assert!(has_label(cx, WEATHER));
    assert!(top(cx, APPLICATIONS) < top(cx, WEATHER));
    assert!(!has_label(cx, "Add hotkey…"));
    assert!(top(cx, "Firefox") < top(cx, "Terminal"));
}

/// The rows of an open group under a long one are drawn where they are when it scrolls into
/// view: none in view is missing, none is out of place.
#[gpui_kit::test]
fn rows_of_a_later_group_are_drawn_where_they_are(cx: &mut TestAppContext) {
    use gpui_kit::px;
    let mut core = new_core();
    let apps = (0..130)
        .map(|ix| app_item(&format!("app{ix:03}.desktop"), &app(ix)))
        .collect();
    let demo = (0..60)
        .map(|ix| fake_item(&format!("d{ix:02}"), &format!("Demo item {ix:02}")))
        .collect();
    for (id, items) in [("apps", apps), ("demo", demo)] {
        core.register(Box::new(
            FakeModule::new(items, || Ok(Vec::new())).with_id(id),
        ));
    }
    core.start_modules();
    for _ in 0..2 {
        let ev = wait_event(&core.events());
        core.apply(ev, LocalNow::now());
    }
    let _s = setup_with(cx, "[hotkeys]\n\"Ctrl+Alt+D\" = \"demo/d00\"\n", core);
    open(cx, Some(SettingsPage::Hotkeys));
    const DEMO: &str = "Demo, 60 items";
    const APPS: &str = "Applications, 130 items";
    assert_eq!(expanded(cx, DEMO), Some(true));
    // Under a group row, its first item, then one item every `pitch`.
    let first = top(cx, &app(0)) - top(cx, APPS);
    let pitch = top(cx, &app(1)) - top(cx, &app(0));
    let demo = |ix: usize| format!("Demo item {ix:02}");
    let mut seen = 0;
    // Each row in view is drawn and in place; at the top edge, a row is drawn exactly when its
    // line ends below the page area's top less the room drawn beyond it, so a group row
    // counted a few pixels off draws the wrong row on some of the scroll positions.
    let mut check = |cx: &mut TestAppContext| {
        // One frame for the whole check: the top of each demo row drawn, if it is.
        let (area, header, tops) = on_window(cx, |window, _| {
            let tops: Vec<_> = (0..60)
                .map(|ix| {
                    window
                        .try_find_by_label(&demo(ix))
                        .map(|row| row.bounds().top())
                })
                .collect();
            (
                window.find("settings-page").bounds(),
                window.find_by_label(DEMO).bounds(),
                tops,
            )
        });
        let edge = area.top() - px(OVERSCAN);
        for (ix, drawn_at) in tops.into_iter().enumerate() {
            let at = header.top() + first + pitch * ix as f32;
            let line_bottom = header.bottom() + pitch * (ix + 1) as f32;
            let drawn = drawn_at.is_some();
            if let Some(drawn_at) = drawn_at {
                assert_eq!(drawn_at, at, "{}", demo(ix));
                seen += 1;
            }
            if at + pitch > area.top() && at < area.bottom() {
                assert!(drawn, "{} in view not drawn", demo(ix));
            }
            if line_bottom <= edge - px(0.5) {
                assert!(!drawn, "{} drawn above the edge", demo(ix));
            } else if line_bottom > edge + px(0.5) && line_bottom - pitch < area.top() {
                assert!(drawn, "{} just inside the edge not drawn", demo(ix));
            }
        }
        // Whether Demo's row is well above the page area.
        header.top() < area.top() - px(300.)
    };
    // Down to Demo, then on in steps prime to the row pitch, so the edge falls at every pixel
    // of a row.
    for _ in 0..60 {
        scroll_page(cx, -200.);
        if check(cx) {
            break;
        }
    }
    for _ in 0..60 {
        scroll_page(cx, -13.);
        check(cx);
    }
    assert!(seen > 60, "the group never scrolled into view");
}

/// The rows drawn beyond each edge of the page area: two item rows.
const OVERSCAN: f32 = 96.;

/// A group holding an item with a hotkey starts open, the item's field showing it.
#[gpui_kit::test]
fn a_group_with_a_hotkey_starts_open(cx: &mut TestAppContext) {
    let _s = setup_apps(cx, "[hotkeys]\n\"Ctrl+Alt+W\" = \"weather/forecast\"\n");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Hotkeys));
    assert_eq!(expanded(cx, WEATHER), Some(true));
    assert_eq!(value_of(cx, "Forecast").as_deref(), Some("Ctrl+Alt+W"));
    assert_eq!(expanded(cx, APPLICATIONS), Some(true));
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Add hotkey"));
}

/// Enter and Space on a group's header open and close it.
#[gpui_kit::test]
fn enter_and_space_open_and_close_a_group(cx: &mut TestAppContext) {
    let _s = setup_apps(cx, "");
    open(cx, Some(SettingsPage::Hotkeys));
    // A click on the header focuses it (and closes the open group).
    click(cx, APPLICATIONS);
    let focused = on_window(cx, |window, _| window.find_by_label(APPLICATIONS).focused());
    assert_eq!(focused, Some(true));
    assert_eq!(expanded(cx, APPLICATIONS), Some(false));
    for (key, open) in [
        ("enter", true),
        ("enter", false),
        ("space", true),
        ("space", false),
    ] {
        press(cx, key);
        assert_eq!(expanded(cx, APPLICATIONS), Some(open), "{key}");
        assert_eq!(has_label(cx, "Firefox"), open, "{key}");
    }
}

/// Applications is open the first time Hotkeys is shown, whatever it holds; another group with
/// no hotkey starts closed.
#[gpui_kit::test]
fn applications_are_open_when_hotkeys_is_first_shown(cx: &mut TestAppContext) {
    let _s = setup_apps(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Hotkeys));
    assert_eq!(expanded(cx, APPLICATIONS), Some(true));
    assert!(has_label(cx, "Firefox"));
    assert!(has_label(cx, "Terminal"));
    assert_eq!(expanded(cx, WEATHER), Some(false));
    click(cx, WEATHER);
    assert_eq!(expanded(cx, WEATHER), Some(true));
}

/// An item given a hotkey moves up once its field is left, not while the user is in it.
#[gpui_kit::test]
fn a_row_moves_up_once_its_field_is_left(cx: &mut TestAppContext) {
    let s = setup_apps(cx, "");
    open(cx, Some(SettingsPage::Hotkeys));
    assert!(top(cx, "Firefox") < top(cx, "Terminal"));
    click(cx, "Terminal");
    press(cx, "ctrl-alt-t");
    press(cx, "enter");
    assert_eq!(s.requests.borrow().len(), 1);
    daemon_wrote(
        cx,
        &s,
        "[hotkeys]\n\"Ctrl+Alt+T\" = \"apps/terminal.desktop\"\n",
    );
    assert_eq!(value_of(cx, "Terminal").as_deref(), Some("Ctrl+Alt+T"));
    assert!(top(cx, "Firefox") < top(cx, "Terminal"));
    click(cx, "Search...");
    assert!(top(cx, "Terminal") < top(cx, "Firefox"));
}

/// A plugin's commands with a hotkey come first, the others in the order declared.
#[gpui_kit::test]
fn commands_with_a_hotkey_come_first(cx: &mut TestAppContext) {
    let mut weather = weather();
    weather.commands.push(CatalogCommand {
        id: "radar".into(),
        title: "Radar".into(),
        icon: None,
    });
    let _s = setup(cx, "[hotkeys]\n\"Ctrl+Alt+R\" = \"weather/radar\"\n");
    set_catalog(cx, catalog(vec![weather]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    assert!(top(cx, "Radar") < top(cx, FORECAST));
}

/// Clearing the last hotkey of an open group leaves it open.
#[gpui_kit::test]
fn a_group_stays_open_when_its_last_hotkey_goes(cx: &mut TestAppContext) {
    let s = setup_apps(cx, "[hotkeys]\n\"Ctrl+Alt+F\" = \"apps/firefox.desktop\"\n");
    open(cx, Some(SettingsPage::Hotkeys));
    assert_eq!(expanded(cx, APPLICATIONS), Some(true));
    std::fs::write(&s.config, "").unwrap();
    config_changed(cx);
    assert_eq!(expanded(cx, APPLICATIONS), Some(true));
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Add hotkey"));
}

/// The daemon took a hotkey asked for in the window and wrote it to the file.
fn daemon_wrote(cx: &mut TestAppContext, s: &Setup, text: &str) {
    std::fs::write(&s.config, text).unwrap();
    config_changed(cx);
}

const FORECAST_ON_W: &str = "[hotkeys]\n\"Ctrl+Alt+W\" = \"weather/forecast\"\n";

/// A group seen closed opens once one of its items gets a hotkey elsewhere; one the user
/// closed with a click stays closed.
#[gpui_kit::test]
fn a_group_opens_when_one_of_its_items_gets_a_hotkey(cx: &mut TestAppContext) {
    let s = setup_apps(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Hotkeys));
    assert_eq!(expanded(cx, WEATHER), Some(false));
    click_page(cx, "Weather");
    daemon_wrote(cx, &s, FORECAST_ON_W);
    click_page(cx, "Hotkeys");
    assert_eq!(expanded(cx, WEATHER), Some(true));

    // Closed with a click: a new hotkey there does not open it again.
    click(cx, WEATHER);
    assert_eq!(expanded(cx, WEATHER), Some(false));
    daemon_wrote(cx, &s, "");
    daemon_wrote(cx, &s, FORECAST_ON_W);
    assert_eq!(expanded(cx, WEATHER), Some(false));
}

/// A source with no name to show is listed under "Other"; a plugin the catalog does not list
/// goes by the name its items carry.
#[gpui_kit::test]
fn sources_without_a_name_are_under_other(cx: &mut TestAppContext) {
    let mut core = new_core();
    let unnamed = Item {
        id: ItemId::new("mystery", "thing"),
        ..fake_item("thing", "Thing")
    };
    let named = Item {
        id: ItemId::new("clock", "alarm"),
        source: Some("Clock".into()),
        ..fake_item("alarm", "Alarm")
    };
    for (id, item) in [("mystery", unnamed), ("clock", named)] {
        core.register(Box::new(
            FakeModule::new(vec![item], || Ok(Vec::new())).with_id(id),
        ));
    }
    core.start_modules();
    for _ in 0..2 {
        let ev = wait_event(&core.events());
        core.apply(ev, LocalNow::now());
    }
    let _s = setup_with(cx, "", core);
    open(cx, Some(SettingsPage::Hotkeys));
    assert!(has_label(cx, "Other, 1 item"));
    assert!(has_label(cx, "Clock, 1 item"));
    assert!(!has_label(cx, "mystery, 1 item"));
}

/// As [`setup`], over a core with `n` applications, "Application 000" (`apps/app000.desktop`)
/// on.
fn setup_many_apps(cx: &mut TestAppContext, n: usize, text: &str) -> Setup {
    let mut core = new_core();
    let apps = (0..n)
        .map(|ix| {
            app_item(
                &format!("app{ix:03}.desktop"),
                &format!("Application {ix:03}"),
            )
        })
        .collect();
    core.register(Box::new(
        FakeModule::new(apps, || Ok(Vec::new())).with_id("apps"),
    ));
    core.start_modules();
    let ev = wait_event(&core.events());
    core.apply(ev, LocalNow::now());
    setup_with(cx, text, core)
}

/// How many times the open window has built its pages.
fn page_builds(cx: &mut TestAppContext) -> usize {
    cx.update(|cx| cx.global::<SettingsController>().page_builds(cx))
}

/// How many times the open window has read which rows a query opens its groups on.
fn search_reads(cx: &mut TestAppContext) -> usize {
    cx.update(|cx| cx.global::<SettingsController>().search_reads(cx))
}

/// Under a query, which rows it opens the groups on is read once for the pages as built: a
/// frame in which nothing changed (a scroll, a redraw) reads it no more; another query does.
#[gpui_kit::test]
fn a_frame_under_a_query_reads_its_groups_once(cx: &mut TestAppContext) {
    let _s = setup_many_apps(cx, 130, "");
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Search...");
    type_text(cx, "app");
    let read = search_reads(cx);
    assert!(read > 0);
    for _ in 0..3 {
        scroll_page(cx, -200.);
    }
    on_window(cx, |_, _| {});
    assert_eq!(search_reads(cx), read);
    type_text(cx, "l");
    assert!(search_reads(cx) > read);
}

/// Scrolls the page area by `dy` pixels (negative: down the page).
fn scroll_page(cx: &mut TestAppContext, dy: f32) {
    use gpui_kit::{ScrollDelta, point, px};
    on_window(cx, |window, cx| {
        window.scroll(
            "settings-page",
            ScrollDelta::Pixels(point(px(0.), px(dy))),
            cx,
        )
    });
    cx.run_until_parked();
}

/// A frame in which nothing the pages show changed (a scroll, a redraw) builds no page; a
/// change of the file, or of what is indexed, builds them again.
#[gpui_kit::test]
fn a_frame_with_nothing_changed_builds_no_page(cx: &mut TestAppContext) {
    let s = setup_many_apps(cx, 130, "");
    open(cx, Some(SettingsPage::Hotkeys));
    let built = page_builds(cx);
    for _ in 0..3 {
        scroll_page(cx, -200.);
    }
    on_window(cx, |_, _| {});
    assert_eq!(page_builds(cx), built);

    daemon_wrote(
        cx,
        &s,
        "[hotkeys]\n\"Ctrl+Alt+A\" = \"apps/app000.desktop\"\n",
    );
    assert!(page_builds(cx) > built);
    scroll_page(cx, 600.);
    assert_eq!(
        value_of(cx, "Application 000").as_deref(),
        Some("Ctrl+Alt+A")
    );
    let built = page_builds(cx);
    scroll_page(cx, -200.);
    on_window(cx, |_, _| {});
    assert_eq!(page_builds(cx), built);

    // A source indexed after the page was built shows on the next frame.
    let alarm = Item {
        id: ItemId::new("clock", "alarm"),
        source: Some("Clock".into()),
        ..fake_item("alarm", "Alarm")
    };
    {
        let mut core = s.core.borrow_mut();
        core.register(Box::new(
            FakeModule::new(vec![alarm], || Ok(Vec::new())).with_id("clock"),
        ));
        core.start_modules();
        let ev = wait_event(&core.events());
        core.apply(ev, LocalNow::now());
    }
    assert!(has_label(cx, "Clock, 1 item"));
    assert!(page_builds(cx) > built);
}

fn app(ix: usize) -> String {
    format!("Application {ix:03}")
}

/// How many item rows the page area draws.
fn drawn_items(cx: &mut TestAppContext) -> usize {
    on_window(cx, |window, _| window.find_all("item").len())
}

/// A long table draws only the rows in view: scrolled, the rows that come into view are where
/// they would be with every row drawn, what follows the table does not move, and their fields
/// work. Every row's field is made as before.
#[gpui_kit::test]
fn a_long_table_draws_only_the_rows_in_view(cx: &mut TestAppContext) {
    const APPS: &str = "Applications, 130 items";
    let s = setup_many_apps(cx, 130, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Hotkeys));
    assert!(drawn_items(cx) < 40, "{} rows drawn", drawn_items(cx));
    let fields = cx.update(|cx| cx.global::<SettingsController>().hotkey_field_items(cx));
    assert_eq!(fields.len(), 131);
    let pitch = top(cx, &app(1)) - top(cx, &app(0));
    let first = top(cx, &app(0)) - top(cx, APPS);
    let weather = top(cx, WEATHER) - top(cx, APPS);

    scroll_page(cx, -8000.);
    assert!(has_label(cx, &app(129)));
    assert!(!has_label(cx, &app(0)));
    assert!(drawn_items(cx) < 40, "{} rows drawn", drawn_items(cx));
    // One frame for every row drawn, and Weather, against the group row.
    let (header, drawn, weather_at) = on_window(cx, |window, _| {
        let drawn: Vec<_> = (0..130)
            .filter_map(|ix| {
                let row = window.try_find_by_label(&app(ix))?;
                Some((ix, row.bounds().top()))
            })
            .collect();
        (
            window.find_by_label(APPS).bounds().top(),
            drawn,
            window.find_by_label(WEATHER).bounds().top(),
        )
    });
    for (ix, at) in drawn {
        assert_eq!(at - header, first + pitch * ix as f32, "{}", app(ix));
    }
    assert_eq!(weather_at - header, weather);

    click(cx, &app(129));
    press(cx, "ctrl-alt-z");
    press(cx, "enter");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Item(ItemId::new("apps", "app129.desktop")),
            Some(hk("ctrl+alt+z")),
            HotkeyOrigin::Settings
        )]
    );
}

/// A long table below one that closes is drawn where it now is on the very next frame.
#[gpui_kit::test]
fn a_long_table_moved_up_is_drawn_at_once(cx: &mut TestAppContext) {
    let mut core = new_core();
    let apps = (0..130)
        .map(|ix| app_item(&format!("app{ix:03}.desktop"), &app(ix)))
        .collect();
    let demo = (0..60)
        .map(|ix| fake_item(&format!("d{ix:02}"), &format!("Demo item {ix:02}")))
        .collect();
    for (id, items) in [("apps", apps), ("demo", demo)] {
        core.register(Box::new(
            FakeModule::new(items, || Ok(Vec::new())).with_id(id),
        ));
    }
    core.start_modules();
    for _ in 0..2 {
        let ev = wait_event(&core.events());
        core.apply(ev, LocalNow::now());
    }
    // A hotkey in Demo opens it under Applications.
    let _s = setup_with(cx, "[hotkeys]\n\"Ctrl+Alt+D\" = \"demo/d30\"\n", core);
    open(cx, Some(SettingsPage::Hotkeys));
    assert_eq!(expanded(cx, "Demo, 60 items"), Some(true));
    assert!(!has_label(cx, "Demo item 05"));
    // The frame the click calls for, with nothing run between.
    let drawn = on_window(cx, |window, cx| {
        let at = window
            .find_by_label("Applications, 130 items")
            .bounds()
            .center();
        use gpui_kit::{InputEvent as _, MouseDownEvent, MouseUpEvent};
        window.pointer_move(at, None, cx);
        let down = MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(down.to_platform_input(), cx);
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        };
        window.dispatch_event(up.to_platform_input(), cx);
        window.render_frame(cx);
        window.try_find_by_label("Demo item 05").is_some()
    });
    assert!(drawn);
    cx.run_until_parked();
    assert!(drawn_items(cx) < 40, "{} rows drawn", drawn_items(cx));
}

/// A field in use stays drawn when its row scrolls out of view, so a recording goes on; Tab
/// from it goes row by row, also past the rows in view.
#[gpui_kit::test]
fn a_field_in_use_stays_drawn_out_of_view(cx: &mut TestAppContext) {
    let _s = setup_many_apps(cx, 130, "");
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, &app(1));
    assert!(recording(cx));
    scroll_page(cx, -2000.);
    assert!(recording(cx));
    assert!(has_label(cx, &app(1)));
    press(cx, "escape");
    assert!(!recording(cx));
    scroll_page(cx, 2000.);
    for ix in 2..40 {
        press(cx, "tab");
        let focused = on_window(cx, |window, _| window.find_by_label(&app(ix)).focused());
        assert_eq!(focused, Some(true), "{}", app(ix));
    }
}

fn focused(cx: &mut TestAppContext, label: &str) -> Option<bool> {
    on_window(cx, |window, _| window.find_by_label(label).focused())
}

/// Tab from a table's header goes to its first row, also when that row is out of view.
#[gpui_kit::test]
fn tab_from_a_header_reaches_its_first_row_out_of_view(cx: &mut TestAppContext) {
    const APPS: &str = "Applications, 130 items";
    let _s = setup_many_apps(cx, 130, "");
    open(cx, Some(SettingsPage::Hotkeys));
    // Closed and opened again: the header keeps the focus.
    click(cx, APPS);
    click(cx, APPS);
    assert_eq!(expanded(cx, APPS), Some(true));
    assert_eq!(focused(cx, APPS), Some(true));
    scroll_page(cx, -2000.);
    assert!(has_label(cx, &app(40)));
    press(cx, "tab");
    assert_eq!(focused(cx, &app(0)), Some(true));
}

/// Shift+Tab from the header of the group under a table goes to the table's last row, also
/// when that row is out of view.
#[gpui_kit::test]
fn shift_tab_from_the_next_header_reaches_the_last_row_out_of_view(cx: &mut TestAppContext) {
    let _s = setup_many_apps(cx, 130, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Hotkeys));
    scroll_page(cx, -8000.);
    click(cx, WEATHER);
    click(cx, WEATHER);
    assert_eq!(focused(cx, WEATHER), Some(true));
    scroll_page(cx, 8000.);
    assert!(has_label(cx, &app(0)));
    press(cx, "shift-tab");
    assert_eq!(focused(cx, &app(129)), Some(true));
}

/// A window that grows taller while a long table is scrolled to its end draws every row that
/// comes into view.
#[gpui_kit::test]
fn a_window_grown_taller_at_the_end_draws_the_rows_in_view(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    let _s = setup_many_apps(cx, 130, "");
    open(cx, Some(SettingsPage::Hotkeys));
    let pitch = top(cx, &app(1)) - top(cx, &app(0));
    scroll_page(cx, -12000.);
    assert!(has_label(cx, &app(129)));
    let w = window(cx);
    cx.simulate_window_resize(w, size(px(900.), px(1600.)));
    // The frame the resize calls for, with nothing run between.
    let missing: Vec<usize> = cx
        .update_window(w, |_, window, _| {
            let area = window.find("settings-page").bounds();
            assert!(area.size.height > px(1000.), "not drawn at the new size");
            let last = window.find_by_label(&app(129)).bounds().top();
            (0..130)
                .filter(|&ix| {
                    let at = last - pitch * (129 - ix) as f32;
                    at + pitch > area.top()
                        && at < area.bottom()
                        && window.try_find_by_label(&app(ix)).is_none()
                })
                .collect()
        })
        .unwrap();
    assert!(missing.is_empty(), "rows in view not drawn: {missing:?}");
}

/// The window's search opens a closed group on the rows that match, and their fields work.
#[gpui_kit::test]
fn search_opens_a_closed_group(cx: &mut TestAppContext) {
    let s = setup_apps(cx, "");
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, APPLICATIONS);
    assert!(!has_label(cx, "Firefox"));
    click(cx, "Search...");
    type_text(cx, "firef");
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Add hotkey"));
    assert!(!has_label(cx, "Terminal"));
    assert_eq!(expanded(cx, APPLICATIONS), Some(true));
    click(cx, "Firefox");
    press(cx, "ctrl-alt-f");
    press(cx, "enter");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Item(ItemId::new("apps", "firefox.desktop")),
            Some(hk("ctrl+alt+f")),
            HotkeyOrigin::Settings
        )]
    );
    // A click closes what the search opened; once the query is cleared the group is as it
    // was before.
    click(cx, APPLICATIONS);
    assert_eq!(expanded(cx, APPLICATIONS), Some(false));
    assert!(!has_label(cx, "Firefox"));
    click(cx, "Search...");
    press(cx, "escape");
    assert_eq!(value_of(cx, "Search...").as_deref(), Some(""));
    assert_eq!(expanded(cx, APPLICATIONS), Some(false));
}

/// An item with a hotkey that is not indexed now is listed, in its source's group or under
/// "Not available"; the × in its field asks for the hotkey to go.
#[gpui_kit::test]
fn an_unindexed_item_with_a_hotkey_is_greyed_and_removable(cx: &mut TestAppContext) {
    let s = setup_apps(
        cx,
        "[hotkeys]\n\"Ctrl+Alt+G\" = \"gone/thing\"\n\"Ctrl+Alt+H\" = \"apps/gone.desktop\"\n",
    );
    open(cx, Some(SettingsPage::Hotkeys));
    assert_eq!(expanded(cx, "Applications, 3 items"), Some(true));
    assert_eq!(expanded(cx, "Not available, 1 item"), Some(true));
    assert_eq!(value_of(cx, "thing").as_deref(), Some("Ctrl+Alt+G"));
    assert_eq!(value_of(cx, "gone").as_deref(), Some("Ctrl+Alt+H"));
    assert!(!has_label(cx, "gone/thing"));
    assert!(!has_label(cx, "Remove hotkey of thing"));
    click(cx, "Clear hotkey of thing");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Item(ItemId::new("gone", "thing")),
            None,
            HotkeyOrigin::Settings
        )]
    );
}

/// Closing a group ends a recording in it.
#[gpui_kit::test]
fn closing_a_group_ends_its_recording(cx: &mut TestAppContext) {
    let _s = setup_items(cx, "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n");
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Firefox");
    assert!(recording(cx));
    click(cx, "Demo, 3 items");
    assert!(!has_label(cx, "Firefox"));
    assert!(!recording(cx));
}

/// An outside edit read while the core is busy keeps the hotkey fields made for the rows
/// drawn: nothing can be told about their items then.
#[gpui_kit::test]
fn a_busy_core_keeps_the_fields_of_drawn_rows(cx: &mut TestAppContext) {
    let s = setup_apps(cx, "");
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, APPLICATIONS);
    let fields = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.global::<SettingsController>().hotkey_field_items(cx))
            .iter()
            .map(|item| item.as_str().to_string())
            .collect::<Vec<_>>()
    };
    let drawn = ["apps/firefox.desktop", "apps/terminal.desktop"];
    assert_eq!(fields(cx), drawn);
    {
        let _busy = s.core.borrow_mut();
        daemon_wrote(cx, &s, "[launcher]\nautostart = false\n");
        assert_eq!(fields(cx), drawn);
    }
    daemon_wrote(cx, &s, "");
    assert_eq!(fields(cx), drawn);
}

/// A second hotkey of an item is a greyed row whose remove takes out exactly that entry, as
/// the file spells it.
#[gpui_kit::test]
fn dropped_entry_is_greyed_with_remove(cx: &mut TestAppContext) {
    let s = setup_items(
        cx,
        "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n\"ctrl+alt+g\" = \"demo/firefox\"\n",
    );
    open(cx, Some(SettingsPage::Hotkeys));
    assert!(has_label(cx, "Not used: Firefox already has Ctrl+Alt+F"));
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Ctrl+Alt+F"));
    click(cx, "Remove Ctrl+Alt+G of Firefox");
    assert_eq!(
        read(&s.config),
        "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n"
    );
    assert!(!has_label(cx, "Not used: Firefox already has Ctrl+Alt+F"));
    assert!(s.requests.borrow().is_empty());
}

/// An entry dropped from `[hotkeys]` says why, the whole sentence as its name: taken by the
/// launcher or another item (named by its title, or by its readable id when it is not
/// there, never by its raw id), without a modifier, a key that cannot be one, the leader key
/// or the leader's own, or (with leader Ctrl, Leader+F is Ctrl+F) the same keys as another.
#[gpui_kit::test]
fn a_dropped_hotkey_entry_says_why(cx: &mut TestAppContext) {
    // (file, the reasons shown)
    let cases = [
        (
            "[hotkeys]\n\"Alt+Space\" = \"demo/files\"\n\"Ctrl+Alt+T\" = \"demo/terminal\"\n\"F1\" = \"demo/firefox\"\n\"ctrl+alt+t\" = \"demo/files\"\n\"Ctrl+Alt+Escape\" = \"demo/terminal\"\n\"Ctrl+Alt+Y\" = \"apps/org.gone.App.desktop\"\n\"ctrl+alt+y\" = \"demo/firefox\"\n",
            &[
                "Not used: the launcher already has Alt+Space",
                "Not used: Terminal already has Ctrl+Alt+T",
                "Not used: Add Ctrl, Alt or Super.",
                "Not used: Esc cannot be a hotkey.",
                "Not used: org.gone.App already has Ctrl+Alt+Y",
            ][..],
        ),
        (
            "[launcher]\nleader = \"Ctrl+Alt+L\"\n\n[hotkeys]\n\"Ctrl+Alt+L\" = \"demo/firefox\"\n\"Leader+L\" = \"demo/terminal\"\n",
            &[
                "Not used: That is the leader key.",
                "Not used: That key is the leader's own.",
            ][..],
        ),
        (
            "[launcher]\nleader = \"Ctrl\"\n\n[hotkeys]\n\"Ctrl+F\" = \"demo/terminal\"\n\"Leader+F\" = \"demo/firefox\"\n",
            &["Not used: Leader+F is the same keys as Terminal's Ctrl+F"][..],
        ),
    ];
    for (text, reasons) in cases {
        let _s = setup_items(cx, text);
        open(cx, Some(SettingsPage::Hotkeys));
        for reason in reasons {
            assert!(has_label(cx, reason), "{reason}");
        }
    }
}

/// A hotkey that is not active says how it stands in its field's description: an item's on
/// its page, the launcher's on its page.
#[gpui_kit::test]
fn a_hotkey_that_is_not_active_says_how_it_stands(cx: &mut TestAppContext) {
    let krunner = || HotkeyState::Refused {
        reason: "used by krunner: Run".into(),
    };
    let forecast_after_restart = HotkeyTable {
        items: vec![ItemHotkey {
            item: ItemId::new("weather", "forecast"),
            hotkey: hk("ctrl+alt+w"),
            state: HotkeyState::AfterRestart,
        }],
        ..HotkeyTable::default()
    };
    let mut off = table(&[("firefox", "ctrl+alt+f", HotkeyState::Off)]);
    off.launcher_state = Some(krunner());
    let mut refused = table(&[("firefox", "ctrl+alt+f", krunner())]);
    refused.launcher_state = Some(HotkeyState::AfterRestart);
    let weather_page = || SettingsPage::Plugin("weather".into());
    // (name, file, over the demo items or Weather, hotkey table, page, field, description)
    let cases = [
        (
            "a command's after a restart",
            "[hotkeys]\n\"Ctrl+Alt+W\" = \"weather/forecast\"\n",
            false,
            forecast_after_restart,
            vec![(weather_page(), "Forecast", "Applies after a restart")],
        ),
        (
            "a leader row without a leader",
            "[hotkeys]\n\"Leader+F\" = \"demo/firefox\"\n",
            true,
            table(&[("firefox", "leader+f", HotkeyState::NoLeader)]),
            vec![(SettingsPage::Hotkeys, "Firefox", "Off: no leader key set")],
        ),
        (
            "off in this run, the launcher's refused",
            "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n",
            true,
            off,
            vec![
                (SettingsPage::Hotkeys, "Firefox", "Off"),
                (
                    SettingsPage::Launcher,
                    "Launcher hotkey",
                    "Refused: used by krunner: Run",
                ),
            ],
        ),
        (
            "refused, the launcher's after a restart",
            "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n",
            true,
            refused,
            vec![
                (
                    SettingsPage::Hotkeys,
                    "Firefox",
                    "Refused: used by krunner: Run",
                ),
                (
                    SettingsPage::Launcher,
                    "Launcher hotkey",
                    "Applies after a restart",
                ),
            ],
        ),
    ];
    for (name, text, items, hotkeys, fields) in cases {
        let _s = if items {
            setup_items(cx, text)
        } else {
            let s = setup(cx, text);
            set_catalog(cx, catalog(vec![weather()]));
            s
        };
        set_table(cx, hotkeys);
        for (page, field, description) in fields {
            open(cx, Some(page));
            assert_eq!(
                description_of(cx, field).as_deref(),
                Some(description),
                "{name}: {field}"
            );
        }
    }
}

/// The settings recorder refuses as the launcher's does.
#[gpui_kit::test]
fn taken_hotkey_is_refused_in_the_field(cx: &mut TestAppContext) {
    let s = setup_items(
        cx,
        "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n\"Ctrl+Alt+T\" = \"demo/terminal\"\n",
    );
    set_table(
        cx,
        table(&[
            ("firefox", "ctrl+alt+f", ACTIVE),
            ("terminal", "ctrl+alt+t", ACTIVE),
        ]),
    );
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Firefox");
    press(cx, "ctrl-alt-t");
    assert!(has_label(
        cx,
        "Already set on \"Terminal\". Clear it there first."
    ));
    press(cx, "enter");
    assert!(s.requests.borrow().is_empty());
    press(cx, "alt-space");
    assert!(has_label(cx, "That is the launcher hotkey."));
}

/// A tomakast hotkey pressed while a field records is recorded there, not run.
#[gpui_kit::test]
fn global_press_reaches_the_settings_recorder(cx: &mut TestAppContext) {
    let s = setup_items(cx, "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n");
    open(cx, Some(SettingsPage::Hotkeys));
    let recording = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.global::<SettingsController>().is_recording(cx))
    };
    assert!(!recording(cx));
    click(cx, "Firefox");
    assert!(recording(cx));
    cx.update(|cx| {
        cx.update_global::<SettingsController, _>(|c, cx| c.recorded_press(hk("ctrl+alt+g"), cx))
    });
    cx.run_until_parked();
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Ctrl+Alt+G"));
    press(cx, "enter");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Item(fake("firefox")),
            Some(hk("ctrl+alt+g")),
            HotkeyOrigin::Settings
        )]
    );
}

/// A notice goes to the field whose change it answers, even when a change was asked on
/// another field since.
#[gpui_kit::test]
fn a_notice_goes_to_the_field_it_answers(cx: &mut TestAppContext) {
    let _s = setup_items(
        cx,
        "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n\"Ctrl+Alt+T\" = \"demo/terminal\"\n",
    );
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Firefox");
    press(cx, "ctrl-alt-g");
    press(cx, "enter");
    click(cx, "Terminal");
    press(cx, "ctrl-alt-y");
    press(cx, "enter");
    let text = "Ctrl+Alt+G for Firefox: refused; nothing changed";
    notice(cx, HotkeyTarget::Item(fake("firefox")), text);
    assert_eq!(description_of(cx, "Firefox").as_deref(), Some(text));
    assert_eq!(description_of(cx, "Terminal"), None);
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Ctrl+Alt+F"));
    assert_eq!(value_of(cx, "Terminal").as_deref(), Some("Ctrl+Alt+Y"));
}

// The hotkey field.

/// The command field of the weather plugin's page, as `field`'s tests use it.
const FORECAST: &str = "Forecast";

fn bounds_of(cx: &mut TestAppContext, label: &str) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    on_window(cx, |window, _| window.find_by_label(label).bounds())
}

/// The clear button sits in a field with a hotkey and asks for it to go, as the reset button
/// did; it is not there while the field records or has none.
#[gpui_kit::test]
fn clear_removes_the_hotkey(cx: &mut TestAppContext) {
    let s = setup(cx, "[hotkeys]\n\"Ctrl+Alt+W\" = \"weather/forecast\"\n");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    const CLEAR: &str = "Clear hotkey of Forecast";
    assert!(has_label(cx, CLEAR));
    click(cx, FORECAST);
    assert!(recording(cx));
    assert!(!has_label(cx, CLEAR));
    press(cx, "escape");
    assert!(has_label(cx, CLEAR));
    click(cx, CLEAR);
    assert!(!recording(cx), "the click is not one on the field");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Item(ItemId::new("weather", "forecast")),
            None,
            HotkeyOrigin::Settings
        )]
    );
    assert_eq!(value_of(cx, FORECAST).as_deref(), Some("Add hotkey"));
    assert!(!has_label(cx, CLEAR));
}

/// Tab reaches the clear button; Enter there clears without starting a recording.
#[gpui_kit::test]
fn clear_works_from_the_keyboard(cx: &mut TestAppContext) {
    let s = setup(cx, "[hotkeys]\n\"Ctrl+Alt+W\" = \"weather/forecast\"\n");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, FORECAST);
    press(cx, "escape");
    press(cx, "tab");
    let focused = on_window(cx, |window, _| {
        window.find_by_label("Clear hotkey of Forecast").focused()
    });
    assert_eq!(focused, Some(true));
    press(cx, "enter");
    assert!(!recording(cx));
    assert_eq!(s.requests.borrow().len(), 1);
    assert_eq!(s.requests.borrow()[0].1, None);
    // The clear button went with the hotkey: the focus is on the field.
    let focused = on_window(cx, |window, _| window.find_by_label(FORECAST).focused());
    assert_eq!(focused, Some(true));
    assert!(!recording(cx));
}

/// The launcher hotkey's button goes back to the default, and is there only while the file
/// holds a hotkey of its own.
#[gpui_kit::test]
fn the_launcher_hotkey_resets_to_the_default(cx: &mut TestAppContext) {
    let s = setup(cx, "[launcher]\nhotkey = \"Ctrl+Alt+K\"\n");
    open(cx, Some(SettingsPage::Launcher));
    click(cx, "Reset Launcher hotkey");
    assert!(!recording(cx));
    assert_eq!(
        *s.requests.borrow(),
        [(HotkeyTarget::Launcher, None, HotkeyOrigin::Settings)]
    );
    assert_eq!(
        value_of(cx, "Launcher hotkey"),
        Some(
            tomakast_core::settings_schema::builtin_keys()
                .iter()
                .find(|k| k.path == ["launcher", "hotkey"])
                .map(|k| hk(k.default).to_string())
                .unwrap()
        )
    );
    assert!(!has_label(cx, "Reset Launcher hotkey"));
}

/// A file that spells out the default (however written) has no Reset: removing the key would
/// change nothing.
#[gpui_kit::test]
fn the_launcher_hotkey_has_no_reset_on_its_default(cx: &mut TestAppContext) {
    let _s = setup(cx, "[launcher]\nhotkey = \"alt+space\"\n");
    open(cx, Some(SettingsPage::Launcher));
    assert_eq!(
        value_of(cx, "Launcher hotkey").as_deref(),
        Some("Alt+Space")
    );
    assert!(!has_label(cx, "Reset Launcher hotkey"));
}

/// Any last part is a key to the launcher, so `"banana"` is a hotkey of its own: Reset asks for
/// the default, and recording the default asks for it too.
#[gpui_kit::test]
fn a_hand_written_launcher_hotkey_resets_and_records_the_default(cx: &mut TestAppContext) {
    let s = setup(cx, "[launcher]\nhotkey = \"banana\"\n");
    open(cx, Some(SettingsPage::Launcher));
    assert_eq!(value_of(cx, "Launcher hotkey").as_deref(), Some("Banana"));
    click(cx, "Reset Launcher hotkey");
    assert_eq!(
        *s.requests.borrow(),
        [(HotkeyTarget::Launcher, None, HotkeyOrigin::Settings)]
    );

    let s = setup(cx, "[launcher]\nhotkey = \"banana\"\n");
    open(cx, Some(SettingsPage::Launcher));
    click(cx, "Launcher hotkey");
    press(cx, "alt-space");
    press(cx, "enter");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Launcher,
            Some(hk("alt+space")),
            HotkeyOrigin::Settings
        )]
    );
}

/// A launcher hotkey that is not one makes the launcher refuse the file: the window writes
/// nothing until it is fixed, so the field has no Reset and records nothing.
#[gpui_kit::test]
fn an_unreadable_launcher_hotkey_leaves_the_field_read_only(cx: &mut TestAppContext) {
    let s = setup(cx, "[launcher]\nhotkey = \"Ctrl+\"\n");
    open(cx, Some(SettingsPage::Launcher));
    assert!(on_window(cx, |window, _| window
        .try_find("settings-banner")
        .is_some()));
    assert!(!has_label(cx, "Reset Launcher hotkey"));
    click(cx, "Launcher hotkey");
    assert!(!recording(cx));
    assert!(s.requests.borrow().is_empty());
}

// The Home page.

use tomakast_core::{ParamTitle, WidgetDecl, WidgetSize};

/// Weather with one widget: "Current weather", single or double, taking a city.
fn weather_widget() -> CatalogPlugin {
    CatalogPlugin {
        widgets: vec![WidgetDecl {
            id: "now".into(),
            title: "Current weather".into(),
            sizes: vec![WidgetSize::Single, WidgetSize::Double],
            params: vec!["city".into()],
        }],
        param_titles: vec![ParamTitle {
            widget: "now".into(),
            key: "city".into(),
            title: "City".into(),
        }],
        ..plugin("weather", "Weather")
    }
}

/// The controller over `text`, with Weather's widget installed, on the Home page.
fn setup_home(cx: &mut TestAppContext, text: &str) -> Setup {
    let s = setup(cx, text);
    set_catalog(cx, catalog(vec![weather_widget()]));
    open(cx, Some(SettingsPage::Home));
    s
}

fn disabled(cx: &mut TestAppContext, label: &str) -> Option<bool> {
    on_window(cx, |window, _| window.find_by_label(label).disabled())
}

const NOW: &str = "[[home.widgets]]\nwidget = \"weather/now\"\n";

/// How widget `n` (counted from 1) titled `title` is named to assistive technology.
fn widget(title: &str, n: usize) -> String {
    format!("{title} (widget {n})")
}

/// The handle widget `n` titled `title` is dragged by.
fn handle(title: &str, n: usize) -> String {
    format!("Drag {} to reorder", widget(title, n))
}

/// Drags the element labelled `from` onto the element labelled `to` with the mouse: press,
/// moves with the button held, release.
fn drag(cx: &mut TestAppContext, from: &str, to: &str) {
    on_window(cx, |window, cx| {
        let from = window.find_by_label(from).bounds().center();
        let to = window.find_by_label(to).bounds().center();
        window.drag(from, to, cx);
    });
    cx.run_until_parked();
}

/// Every accessible name on display.
fn labels(cx: &mut TestAppContext) -> Vec<String> {
    on_window(cx, |window, _| {
        window
            .elements()
            .iter()
            .filter_map(|e| e.label().map(str::to_string))
            .collect()
    })
}

/// Three widgets of Weather, told apart by their cities.
const THREE: &str = "[[home.widgets]]\nwidget = \"weather/now\"\ncity = \"Oslo\"\n\n\
                     [[home.widgets]]\nwidget = \"weather/now\"\ncity = \"Rome\"\n\n\
                     [[home.widgets]]\nwidget = \"weather/now\"\ncity = \"Kazan\"\n";

#[gpui_kit::test]
fn home_rows_in_file_order_with_unreadable_greyed(cx: &mut TestAppContext) {
    let s = setup_home(
        cx,
        "[[home.widgets]]\nwidget = \"weather/now\"\n\n[[home.widgets]]\nwidget = 5\n\n\
         [[home.widgets]]\nwidget = \"clock/analog\"\n",
    );
    let first = top(cx, &handle("Current weather", 1));
    let unreadable = top(cx, "An entry the launcher cannot read");
    // The unreadable entry is not counted.
    let last = top(cx, &handle("analog", 2));
    assert!(first < unreadable && unreadable < last);
    // A widget dragged past it moves; it stays where it is.
    drag(cx, &handle("Current weather", 1), &handle("analog", 2));
    assert_eq!(
        read(&s.config),
        "[[home.widgets]]\nwidget = \"clock/analog\"\n\n[[home.widgets]]\nwidget = 5\n\n\
         [[home.widgets]]\nwidget = \"weather/now\"\n"
    );
    assert!(has_label(cx, "An entry the launcher cannot read"));
}

/// A widget dropped on another takes its place: one write, as the launcher's move.
#[gpui_kit::test]
fn dragging_a_widget_moves_it(cx: &mut TestAppContext) {
    let s = setup_home(cx, THREE);
    drag(
        cx,
        &handle("Current weather", 1),
        &handle("Current weather", 3),
    );
    assert_eq!(
        read(&s.config),
        "[[home.widgets]]\nwidget = \"weather/now\"\ncity = \"Rome\"\n\n\
         [[home.widgets]]\nwidget = \"weather/now\"\ncity = \"Kazan\"\n\n\
         [[home.widgets]]\nwidget = \"weather/now\"\ncity = \"Oslo\"\n"
    );
    assert!(has_text(cx, "Weather · Rome"));
    // And back up: the last onto the first.
    drag(
        cx,
        &handle("Current weather", 3),
        &handle("Current weather", 1),
    );
    assert_eq!(read(&s.config), THREE);
}

/// While a widget is dragged nothing is written; the drop writes the move.
#[gpui_kit::test]
fn a_drag_moves_nothing_until_the_drop(cx: &mut TestAppContext) {
    let s = setup_home(cx, THREE);
    let handles = [1, 2, 3].map(|n| handle("Current weather", n));
    let from = bounds_of(cx, &handles[2]).center();
    let to = bounds_of(cx, &handles[0]).center();
    on_window(cx, |window, cx| {
        window.pointer_down(from, MouseButton::Left, cx);
        for step in 1..=4 {
            let y = from.y + (to.y - from.y) * (step as f32 / 4.);
            window.pointer_move(gpui_kit::point(from.x, y), Some(MouseButton::Left), cx);
        }
    });
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.has_active_drag()), "the drag started");
    assert_eq!(read(&s.config), THREE);
    on_window(cx, |window, cx| {
        window.pointer_up(to, MouseButton::Left, cx)
    });
    cx.run_until_parked();
    assert!(read(&s.config).starts_with(&format!("{NOW}city = \"Kazan\"\n")));
}

/// A drop that moves nothing writes nothing: one where no widget is, and one where the drag
/// began (the file is changed outside first, so any write would be refused with "try
/// again").
#[gpui_kit::test]
fn a_drop_that_moves_nothing_writes_nothing(cx: &mut TestAppContext) {
    // (name, file changed outside first, dropped on the element labelled this, else 40 px
    // right of where the drag began)
    let cases = [
        (
            "outside the lines",
            false,
            Some("Add widgets from the launcher: choose Add to Home on a result."),
        ),
        ("on itself", true, None),
    ];
    for (name, changed_outside, onto) in cases {
        let s = setup_home(cx, THREE);
        let file = if changed_outside {
            THREE.replace("Kazan", "Paris")
        } else {
            THREE.to_string()
        };
        std::fs::write(&s.config, &file).unwrap();
        let grab = handle("Current weather", 2);
        match onto {
            Some(onto) => drag(cx, &grab, onto),
            None => {
                on_window(cx, |window, cx| {
                    let from = window.find_by_label(&grab).bounds().center();
                    let to = gpui_kit::point(from.x + gpui_kit::px(40.), from.y);
                    window.drag(from, to, cx);
                });
                cx.run_until_parked();
            }
        }
        assert!(!dragging(cx), "{name}");
        assert_eq!(read(&s.config), file, "{name}");
        assert!(!not_saved(cx), "{name}");
        assert!(!has_label(cx, "config.toml changed: try again"), "{name}");
    }
}

type Point = gpui_kit::Point<gpui_kit::Pixels>;

/// The point `step` quarters of the way from `from` to `to`.
fn quarter(from: Point, to: Point, step: usize) -> Point {
    let part = step as f32 / 4.;
    gpui_kit::point(
        from.x + (to.x - from.x) * part,
        from.y + (to.y - from.y) * part,
    )
}

/// Presses at `from` and moves to `to` with the button held, a quarter of the way at a time;
/// does not release.
fn drag_to(cx: &mut TestAppContext, from: Point, to: Point) {
    on_window(cx, |window, cx| {
        window.pointer_down(from, MouseButton::Left, cx);
        for step in 1..=4 {
            window.pointer_move(quarter(from, to, step), Some(MouseButton::Left), cx);
        }
    });
    cx.run_until_parked();
}

fn release(cx: &mut TestAppContext, at: Point) {
    on_window(cx, |window, cx| {
        window.pointer_up(at, MouseButton::Left, cx)
    });
    cx.run_until_parked();
}

fn dragging(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| cx.has_active_drag())
}

/// A row's controls (its size dropdown, Remove) are clicked, never dragged: pressed on one of
/// widget 1 and moved onto widget 3, nothing is dragged and nothing written.
#[gpui_kit::test]
fn a_control_does_not_start_a_drag(cx: &mut TestAppContext) {
    for control in ["Size of", "Remove"] {
        let s = setup_home(cx, THREE);
        let control = format!("{control} {}", widget("Current weather", 1));
        let from = bounds_of(cx, &control).center();
        let to = bounds_of(cx, &handle("Current weather", 3)).center();
        drag_to(cx, from, to);
        assert!(!dragging(cx), "{control} started a drag");
        release(cx, to);
        assert_eq!(read(&s.config), THREE, "{control}");
    }
}

/// The launcher's index of a widget skips the entries it cannot read; such an entry is
/// neither dragged nor dropped on.
#[gpui_kit::test]
fn an_unreadable_entry_is_not_draggable(cx: &mut TestAppContext) {
    let unreadable = "[[home.widgets]]\nwidget = 5\n\n";
    let s = setup_home(
        cx,
        &format!("{unreadable}{NOW}city = \"Oslo\"\n\n{NOW}city = \"Rome\"\n"),
    );
    drag(
        cx,
        &handle("Current weather", 1),
        &handle("Current weather", 2),
    );
    let moved = format!("{unreadable}{NOW}city = \"Rome\"\n\n{NOW}city = \"Oslo\"\n");
    assert_eq!(read(&s.config), moved);
    let outside = moved.replace("Oslo", "Paris");
    std::fs::write(&s.config, &outside).unwrap();
    let entry = "An entry the launcher cannot read";
    drag(cx, entry, &handle("Current weather", 2));
    drag(cx, &handle("Current weather", 2), entry);
    assert_eq!(read(&s.config), outside);
    assert!(!has_label(cx, "config.toml changed: try again"));
}

#[gpui_kit::test]
fn size_default_removes_the_size_key(cx: &mut TestAppContext) {
    let s = setup_home(
        cx,
        &format!("{NOW}size = \"double\" # wide\ncity = \"Oslo\"\n"),
    );
    let name = widget("Current weather", 1);
    click(cx, &format!("Size of {name}"));
    // Only the sizes the widget declares.
    assert!(!has_label(cx, "Quarter"));
    click(cx, "Single");
    assert_eq!(
        read(&s.config),
        format!("{NOW}size = \"single\" # wide\ncity = \"Oslo\"\n")
    );
    click(cx, &format!("Size of {name}"));
    click(cx, "Default");
    assert_eq!(read(&s.config), format!("{NOW}city = \"Oslo\"\n"));
    assert!(shows(cx, &format!("Size of {name}"), "Default"));
}

/// A widget no installed plugin offers is greyed: it has no size dropdown, and is dragged
/// and removed as any other.
#[gpui_kit::test]
fn an_uninstalled_widget_is_movable_not_editable(cx: &mut TestAppContext) {
    let clock = "[[home.widgets]]\nwidget = \"clock/analog\"\nsize = \"double\"\ncity = \"Oslo\"\n";
    let s = setup_home(cx, &format!("{clock}\n{NOW}"));
    // Never titled by its raw id.
    assert!(!has_text(cx, "clock/analog"), "{:?}", texts(cx));
    assert!(!labels(cx).iter().any(|l| l.starts_with("Size of analog")));
    drag(cx, &handle("analog", 1), &handle("Current weather", 2));
    assert_eq!(read(&s.config), format!("{NOW}\n{clock}"));
    click(cx, &format!("Remove {}", widget("analog", 2)));
    assert_eq!(read(&s.config), NOW);
}

/// A Home edit against a list the file no longer holds writes nothing, shows the file and
/// says why on the row.
#[gpui_kit::test]
fn a_home_edit_of_a_changed_file_says_try_again(cx: &mut TestAppContext) {
    let s = setup_home(cx, &format!("{NOW}\n{NOW}city = \"Rome\"\n"));
    let outside = format!("{NOW}city = \"Oslo\"\n\n{NOW}city = \"Rome\"\n");
    std::fs::write(&s.config, &outside).unwrap();
    drag(
        cx,
        &handle("Current weather", 1),
        &handle("Current weather", 2),
    );
    assert_eq!(read(&s.config), outside);
    assert!(has_label(cx, "config.toml changed: try again"));
    assert!(has_text(cx, "Weather · Oslo"));
}

/// While the file has an error the rows are disabled: remove does nothing and a widget is
/// not dragged.
#[gpui_kit::test]
fn a_broken_file_disables_the_home_rows(cx: &mut TestAppContext) {
    let broken = format!("[launcher]\nhotkey = 5\n\n{NOW}city = \"Oslo\"\n\n{NOW}");
    let s = setup_home(cx, &broken);
    let remove = format!("Remove {}", widget("Current weather", 1));
    assert_eq!(disabled(cx, &remove), Some(true));
    click(cx, &remove);
    drag(
        cx,
        &handle("Current weather", 1),
        &handle("Current weather", 2),
    );
    assert_eq!(read(&s.config), broken);
    // A drop that went through would say why it wrote nothing.
    assert!(!not_saved(cx));
}

/// Edits name the widget among the entries the launcher reads: one it cannot read before
/// them is not counted.
#[gpui_kit::test]
fn edits_of_a_later_widget_change_that_widget(cx: &mut TestAppContext) {
    let unreadable = "[[home.widgets]]\nwidget = 5\n\n";
    let s = setup_home(
        cx,
        &format!("{unreadable}{NOW}city = \"Oslo\"\n\n{NOW}city = \"Rome\"\n"),
    );
    let second = widget("Current weather", 2);
    click(cx, &format!("Size of {second}"));
    click(cx, "Double");
    assert_eq!(
        read(&s.config),
        format!("{unreadable}{NOW}city = \"Oslo\"\n\n{NOW}city = \"Rome\"\nsize = \"double\"\n")
    );
    click(cx, &format!("Remove {second}"));
    assert_eq!(
        read(&s.config),
        format!("{unreadable}{NOW}city = \"Oslo\"\n")
    );
}

/// A size the widget cannot have is shown as an error, and Default removes it.
#[gpui_kit::test]
fn an_invalid_size_is_shown_and_default_removes_it(cx: &mut TestAppContext) {
    let s = setup_home(
        cx,
        &format!("{NOW}size = \"huge\"\n\n{NOW}size = \"quarter\"\n"),
    );
    assert!(has_label(
        cx,
        "Not valid here: \"huge\"; the default is used"
    ));
    assert!(has_label(
        cx,
        "Not valid here: \"quarter\"; the default is used"
    ));
    click(cx, &format!("Size of {}", widget("Current weather", 1)));
    click(cx, "Default");
    assert_eq!(
        read(&s.config),
        format!(
            "{NOW}
{NOW}size = \"quarter\"\n"
        )
    );
    assert!(!has_label(
        cx,
        "Not valid here: \"huge\"; the default is used"
    ));
}

// Outside edits and the conflict question.

use gpui_kit::component::WindowExt as _;

fn dialog_open(cx: &mut TestAppContext) -> bool {
    on_window(cx, |window, cx| window.has_active_dialog(cx))
}

fn recording(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| cx.global::<SettingsController>().is_recording(cx))
}

/// The refusal under Weather's precision field.
const PRECISION_HINT: &str = "Enter a whole number from 0 to 20.";

const ASKED_GREETING: &str = "config.toml changed while you were editing Greeting.";

/// Weather's page over `text`, "x" typed after the greeting ("Annx" over the default) and
/// not confirmed.
fn typing_greeting(cx: &mut TestAppContext, text: &str) -> Setup {
    let s = setup(cx, text);
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Greeting");
    press(cx, "end");
    type_text(cx, "x");
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Annx"));
    s
}

/// The greeting and the launcher's autostart, changed by hand.
const GREETING_BOB: &str =
    "[launcher]\nautostart = false\n\n[plugins.weather]\ngreeting = \"Bob\"\n";

#[gpui_kit::test]
fn outside_edit_updates_controls_without_a_question(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    std::fs::write(
        &s.config,
        "[launcher]\nautostart = false\n\n[plugins.weather]\ngreeting = \"Bob\"\nalerts = false\n",
    )
    .unwrap();
    config_changed(cx);
    assert!(!dialog_open(cx));
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Bob"));
    assert_eq!(checked(cx, "Alerts"), Some(false));
    open(cx, Some(SettingsPage::General));
    assert_eq!(checked(cx, "Start at login"), Some(false));
}

#[gpui_kit::test]
fn own_write_raises_nothing(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    // Out of range: refused, so it stays typed when the switch takes the focus.
    click(cx, "Precision");
    press(cx, "end");
    type_text(cx, "0");
    press(cx, "enter");
    click(cx, "Alerts");
    assert_eq!(read(&s.config), "[plugins.weather]\nalerts = false\n");
    config_changed(cx);
    assert!(!dialog_open(cx));
    // Still typed: the refusal of the typed text is still shown.
    assert!(has_label(cx, PRECISION_HINT));
    assert_eq!(checked(cx, "Alerts"), Some(false));
}

#[gpui_kit::test]
fn outside_edit_of_the_typed_key_asks(cx: &mut TestAppContext) {
    let s = typing_greeting(cx, "");
    std::fs::write(&s.config, GREETING_BOB).unwrap();
    config_changed(cx);
    assert!(dialog_open(cx));
    assert!(has_label(cx, ASKED_GREETING));
    assert!(has_label(cx, "Yours: Annx"));
    assert!(has_label(cx, "In the file: Bob"));
    // The question took the focus: the typed text is not written by that.
    assert_eq!(read(&s.config), GREETING_BOB);
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Annx"));
}

#[gpui_kit::test]
fn keep_mine_writes_on_top_of_the_new_file(cx: &mut TestAppContext) {
    let s = typing_greeting(cx, "");
    std::fs::write(&s.config, GREETING_BOB).unwrap();
    config_changed(cx);
    click(cx, "Keep mine");
    assert!(!dialog_open(cx));
    assert_eq!(
        read(&s.config),
        "[launcher]\nautostart = false\n\n[plugins.weather]\ngreeting = \"Annx\"\n"
    );
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Annx"));
    // Its own write: nothing more is asked.
    config_changed(cx);
    assert!(!dialog_open(cx));
}

#[gpui_kit::test]
fn use_the_files_drops_the_typed_text(cx: &mut TestAppContext) {
    let s = typing_greeting(cx, "");
    std::fs::write(&s.config, GREETING_BOB).unwrap();
    config_changed(cx);
    click(cx, "Use the file's");
    assert!(!dialog_open(cx));
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Bob"));
    assert_eq!(read(&s.config), GREETING_BOB);
}

/// Esc closes the question without an answer: the typed text stays, unwritten, until the
/// user confirms or restores it.
#[gpui_kit::test]
fn esc_on_the_question_keeps_the_typed_text_unwritten(cx: &mut TestAppContext) {
    let s = typing_greeting(cx, "");
    std::fs::write(&s.config, GREETING_BOB).unwrap();
    config_changed(cx);
    press(cx, "escape");
    assert!(!dialog_open(cx));
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Annx"));
    assert_eq!(read(&s.config), GREETING_BOB);
    // The field has the focus again; Enter writes the typed text on top of the file.
    press(cx, "enter");
    assert_eq!(
        read(&s.config),
        "[launcher]\nautostart = false\n\n[plugins.weather]\ngreeting = \"Annx\"\n"
    );
}

#[gpui_kit::test]
fn outside_edit_of_another_key_leaves_the_typed_field(cx: &mut TestAppContext) {
    let s = typing_greeting(cx, "");
    std::fs::write(&s.config, "[plugins.weather]\nalerts = false\n").unwrap();
    config_changed(cx);
    assert!(!dialog_open(cx));
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Annx"));
    assert_eq!(checked(cx, "Alerts"), Some(false));
    press(cx, "enter");
    assert_eq!(
        read(&s.config),
        "[plugins.weather]\nalerts = false\ngreeting = \"Annx\"\n"
    );
}

#[gpui_kit::test]
fn broken_file_while_typing_keeps_text_and_writes_nothing(cx: &mut TestAppContext) {
    let s = typing_greeting(cx, "[plugins.weather]\ngreeting = \"Ann\"\n");
    let broken = "[plugins.weather\ngreeting = \"Bob\"\n";
    std::fs::write(&s.config, broken).unwrap();
    config_changed(cx);
    assert!(!dialog_open(cx));
    assert!(on_window(cx, |window, _| window
        .try_find("settings-banner")
        .is_some()));
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Annx"));
    press(cx, "enter");
    click(cx, "Search...");
    assert_eq!(read(&s.config), broken);
    // Fixed with another greeting than the one last read: that is asked about.
    std::fs::write(&s.config, "[plugins.weather]\ngreeting = \"Bob\"\n").unwrap();
    config_changed(cx);
    assert!(dialog_open(cx));
    assert!(has_label(cx, "Yours: Annx"));
    assert!(has_label(cx, "In the file: Bob"));
}

/// A second conflicting field waits until the first is answered.
#[gpui_kit::test]
fn a_second_conflict_waits_for_the_first(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    // Out of range: refused, so it stays typed.
    click(cx, "Precision");
    press(cx, "end");
    type_text(cx, "0");
    press(cx, "enter");
    click(cx, "Greeting");
    press(cx, "end");
    type_text(cx, "x");
    assert_eq!(read(&s.config), "");
    let outside = "[plugins.weather]\ngreeting = \"Bob\"\nprecision = 5\n";
    std::fs::write(&s.config, outside).unwrap();
    config_changed(cx);
    assert!(has_label(cx, ASKED_GREETING));
    click(cx, "Keep mine");
    assert_eq!(
        read(&s.config),
        "[plugins.weather]\ngreeting = \"Annx\"\nprecision = 5\n"
    );
    assert!(dialog_open(cx));
    assert!(has_label(
        cx,
        "config.toml changed while you were editing Precision."
    ));
    assert!(has_label(cx, "Yours: 100"));
    assert!(has_label(cx, "In the file: 5"));
    click(cx, "Use the file's");
    assert!(!dialog_open(cx));
    assert!(!has_label(cx, PRECISION_HINT));
    assert_eq!(
        read(&s.config),
        "[plugins.weather]\ngreeting = \"Annx\"\nprecision = 5\n"
    );
}

/// A recording goes on through an outside edit of its hotkey, without a question, still
/// showing the keys pressed: Enter then asks for them, Esc shows the hotkey the file has now.
#[gpui_kit::test]
fn an_outside_edit_does_not_interrupt_a_recording(cx: &mut TestAppContext) {
    let pressed = [(
        HotkeyTarget::Launcher,
        Some(hk("ctrl+alt+k")),
        HotkeyOrigin::Settings,
    )];
    // (key that ends the recording, the requests made, the field's value after)
    let cases = [
        ("enter", &pressed[..], "Ctrl+Alt+K"),
        ("escape", &[][..], "Super+K"),
    ];
    for (key, requests, shown) in cases {
        let s = setup(cx, "");
        open(cx, Some(SettingsPage::Launcher));
        click(cx, "Launcher hotkey");
        press(cx, "ctrl-alt-k");
        std::fs::write(&s.config, "[launcher]\nhotkey = \"Super+K\"\n").unwrap();
        config_changed(cx);
        assert!(!dialog_open(cx), "{key}");
        assert!(recording(cx), "{key}");
        assert_eq!(
            value_of(cx, "Launcher hotkey").as_deref(),
            Some("Ctrl+Alt+K"),
            "{key}"
        );
        press(cx, key);
        assert_eq!(*s.requests.borrow(), requests, "{key}");
        assert_eq!(
            value_of(cx, "Launcher hotkey").as_deref(),
            Some(shown),
            "{key}"
        );
    }
}

#[gpui_kit::test]
fn recording_ends_when_the_page_changes(cx: &mut TestAppContext) {
    let _s = setup_items(cx, "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n");
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Firefox");
    assert!(recording(cx));
    click_page(cx, "General");
    assert!(!recording(cx));

    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Firefox");
    assert!(recording(cx));
    open(cx, Some(SettingsPage::Location));
    assert!(!recording(cx));
}

/// Enter on the question (the key the user was likely pressing) answers nothing.
#[gpui_kit::test]
fn enter_on_the_question_answers_nothing(cx: &mut TestAppContext) {
    let s = typing_greeting(cx, "");
    std::fs::write(&s.config, GREETING_BOB).unwrap();
    config_changed(cx);
    press(cx, "enter");
    assert!(dialog_open(cx));
    assert_eq!(read(&s.config), GREETING_BOB);
    click(cx, "Use the file's");
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Bob"));
}

/// Esc on the first of two questions: its typed text stays unwritten while the second asks.
#[gpui_kit::test]
fn esc_on_the_first_question_keeps_its_text_while_the_second_asks(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Precision");
    press(cx, "end");
    type_text(cx, "0");
    press(cx, "enter");
    click(cx, "Greeting");
    press(cx, "end");
    type_text(cx, "x");
    let outside = "[plugins.weather]\ngreeting = \"Bob\"\nprecision = 5\n";
    std::fs::write(&s.config, outside).unwrap();
    config_changed(cx);
    assert!(has_label(cx, ASKED_GREETING));
    press(cx, "escape");
    assert!(has_label(
        cx,
        "config.toml changed while you were editing Precision."
    ));
    assert_eq!(read(&s.config), outside);
    click(cx, "Use the file's");
    assert!(!dialog_open(cx));
    assert_eq!(read(&s.config), outside);
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Annx"));
}

/// A number written in another spelling ("05" as 5) is shown as written: nothing stays
/// typed, so a later outside edit of it is shown without a question.
#[gpui_kit::test]
fn a_confirmed_number_is_shown_as_written(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Precision");
    press(cx, "end");
    press(cx, "backspace");
    press(cx, "backspace");
    type_text(cx, "05");
    press(cx, "enter");
    assert_eq!(read(&s.config), "[plugins.weather]\nprecision = 5\n");
    std::fs::write(&s.config, "[plugins.weather]\nprecision = 7\n").unwrap();
    config_changed(cx);
    assert!(!dialog_open(cx));
    // The field shows 7: Enter in it has nothing to write.
    press(cx, "enter");
    assert_eq!(read(&s.config), "[plugins.weather]\nprecision = 7\n");
}

// The leader.

fn leader(s: &str) -> Hotkey {
    Hotkey::parse_leader(s).unwrap()
}

#[gpui_kit::test]
fn the_leader_field_records_a_lone_modifier(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Hotkeys));
    assert_eq!(value_of(cx, "Leader key").as_deref(), Some("Add hotkey"));
    click(cx, "Leader key");
    on_window(cx, |window, cx| {
        window.change_modifiers(gpui_kit::Modifiers::control(), cx);
        window.change_modifiers(gpui_kit::Modifiers::default(), cx);
    });
    cx.run_until_parked();
    assert_eq!(value_of(cx, "Leader key").as_deref(), Some("Ctrl"));
    press(cx, "enter");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Leader,
            Some(leader("Ctrl")),
            HotkeyOrigin::Settings
        )]
    );
}

#[gpui_kit::test]
fn a_key_between_keeps_the_combination(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Leader key");
    on_window(cx, |window, cx| {
        window.change_modifiers(gpui_kit::Modifiers::control(), cx);
        window.press("ctrl-space", cx);
        window.change_modifiers(gpui_kit::Modifiers::default(), cx);
    });
    cx.run_until_parked();
    assert_eq!(value_of(cx, "Leader key").as_deref(), Some("Ctrl+Space"));
    // A key alone is a leader too.
    press(cx, "f12");
    assert_eq!(value_of(cx, "Leader key").as_deref(), Some("F12"));
}

#[gpui_kit::test]
fn the_leader_field_refuses_the_launcher_hotkey(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_table(cx, table(&[]));
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Leader key");
    press(cx, "alt-space");
    assert!(has_label(cx, "That is the launcher hotkey."));
    press(cx, "enter");
    assert!(s.requests.borrow().is_empty());
}

#[gpui_kit::test]
fn the_leader_field_shows_the_file_s_leader_and_clears(cx: &mut TestAppContext) {
    let s = setup(cx, "[launcher]\nleader = \"F12\"\n");
    open(cx, Some(SettingsPage::Launcher));
    assert_eq!(value_of(cx, "Leader key").as_deref(), Some("F12"));
    click(cx, "Clear Leader key");
    assert_eq!(
        *s.requests.borrow(),
        [(HotkeyTarget::Leader, None, HotkeyOrigin::Settings)]
    );
}

#[gpui_kit::test]
fn the_leader_mode_is_a_choice(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Launcher));
    assert!(shows(cx, "Leader mode", "Hold the leader"));
    click(cx, "Leader mode");
    click(cx, "Press, then press a key");
    assert_eq!(read(&s.config), "[launcher]\nleader_mode = \"tap\"\n");
    assert!(shows(cx, "Leader mode", "Press, then press a key"));
}

#[gpui_kit::test]
fn an_item_field_records_leader_plus_key(cx: &mut TestAppContext) {
    let s = setup_items(cx, "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n");
    let mut t = table(&[("firefox", "ctrl+alt+f", ACTIVE)]);
    t.leader = Some(leader("F12"));
    set_table(cx, t);
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Firefox");
    let taken =
        cx.update(|cx| cx.update_global::<SettingsController, _>(|c, cx| c.leader_pressed(cx)));
    cx.run_until_parked();
    assert!(taken);
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Leader + …"));
    press(cx, "g");
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Leader+G"));
    press(cx, "enter");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Item(fake("firefox")),
            Some(hk("leader+g")),
            HotkeyOrigin::Settings
        )]
    );
}

/// Backspace in the leader field asks to remove the leader, and asks nothing when there is
/// none.
#[gpui_kit::test]
fn backspace_in_the_leader_field_removes_the_leader(cx: &mut TestAppContext) {
    let removed = [(HotkeyTarget::Leader, None, HotkeyOrigin::Settings)];
    // (file, the requests made, the field's value after)
    let cases = [
        ("[launcher]\nleader = \"F12\"\n", &removed[..], None),
        ("", &[][..], Some("Add hotkey")),
    ];
    for (text, requests, shown) in cases {
        let s = setup(cx, text);
        open(cx, Some(SettingsPage::Hotkeys));
        click(cx, "Leader key");
        press(cx, "backspace");
        assert_eq!(*s.requests.borrow(), requests, "{text:?}");
        if let Some(shown) = shown {
            assert_eq!(
                value_of(cx, "Leader key").as_deref(),
                Some(shown),
                "{text:?}"
            );
        }
    }
}

#[gpui_kit::test]
fn a_released_leader_ends_leader_plus_key_in_an_item_field(cx: &mut TestAppContext) {
    let _s = setup_items(cx, "[hotkeys]\n\"Ctrl+Alt+F\" = \"demo/firefox\"\n");
    let mut t = table(&[("firefox", "ctrl+alt+f", ACTIVE)]);
    t.leader = Some(leader("F12"));
    set_table(cx, t);
    open(cx, Some(SettingsPage::Hotkeys));
    click(cx, "Firefox");
    cx.update(|cx| {
        cx.update_global::<SettingsController, _>(|c, cx| {
            c.leader_pressed(cx);
            c.leader_released(cx);
        })
    });
    cx.run_until_parked();
    press(cx, "ctrl-alt-g");
    assert_eq!(value_of(cx, "Firefox").as_deref(), Some("Ctrl+Alt+G"));
}

/// With leader Alt, Alt+K is not `Leader+K` for the launcher: it cannot use the leader, and
/// Alt+K is no item's.
#[gpui_kit::test]
fn the_launcher_field_records_the_leader_s_modifiers_as_themselves(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    let mut t = table(&[]);
    t.leader = Some(leader("Alt"));
    set_table(cx, t);
    open(cx, Some(SettingsPage::Launcher));
    click(cx, "Launcher hotkey");
    press(cx, "alt-k");
    assert_eq!(value_of(cx, "Launcher hotkey").as_deref(), Some("Alt+K"));
    press(cx, "enter");
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Launcher,
            Some(hk("alt+k")),
            HotkeyOrigin::Settings
        )]
    );
}

/// With leader Ctrl in hold mode, the system fires an item's `Leader+…` hotkey as Ctrl+…: the
/// launcher's field and the leader's show the keys pressed. On the launcher's they are that
/// item's: it says so and asks for nothing.
#[gpui_kit::test]
fn a_fired_leader_hotkey_is_shown_as_its_keys(cx: &mut TestAppContext) {
    // (page, field, the press the system reports, shown, what is said)
    let cases = [
        (
            SettingsPage::Launcher,
            "Launcher hotkey",
            "leader+f",
            "Ctrl+F",
            Some("Already set on \"Firefox\". Clear it there first."),
        ),
        (
            SettingsPage::Hotkeys,
            "Leader key",
            "leader+shift+f",
            "Ctrl+Shift+F",
            None,
        ),
    ];
    for (page, field, fired, shown, said) in cases {
        let s = setup_items(
            cx,
            "[launcher]\nleader = \"Ctrl\"\n\n[hotkeys]\n\"Leader+F\" = \"demo/firefox\"\n",
        );
        let mut t = table(&[("firefox", "leader+f", ACTIVE)]);
        t.leader = Some(leader("Ctrl"));
        set_table(cx, t);
        open(cx, Some(page));
        click(cx, field);
        cx.update(|cx| {
            cx.update_global::<SettingsController, _>(|c, cx| c.recorded_press(hk(fired), cx))
        });
        cx.run_until_parked();
        assert_eq!(value_of(cx, field).as_deref(), Some(shown), "{field}");
        if let Some(said) = said {
            assert!(has_label(cx, said), "{field}");
            assert!(!has_label(cx, "The launcher hotkey cannot use the leader."));
            press(cx, "enter");
            assert!(s.requests.borrow().is_empty(), "{field}");
        }
    }
}

#[gpui_kit::test]
fn choosing_dark_switches_the_theme(cx: &mut TestAppContext) {
    setup(cx, "[appearance]\ntheme = \"light\"\n");
    open(cx, None);
    cx.update(|cx| tomakast_ui::set_theme_preference(ThemeChoice::Light, cx));
    cx.run_until_parked();
    assert!(!cx.update(|cx| cx.theme().mode.is_dark()));
    cx.update(|cx| tomakast_ui::set_theme_preference(ThemeChoice::Dark, cx));
    cx.run_until_parked();
    assert!(cx.update(|cx| cx.theme().mode.is_dark()));
}

// The layout: sidebar sections and icons, search.

/// The sidebar element labelled `label`.
fn in_sidebar(cx: &mut TestAppContext, label: &str) -> Option<gpui_kit::test::ElementSnapshot> {
    on_window(cx, |window, _| {
        window.within("settings-sidebar").try_find_by_label(label)
    })
}

/// Presses the mouse on the page's bottom right corner, where no control is, and lets go.
fn click_empty_space(cx: &mut TestAppContext) {
    on_window(cx, |window, cx| {
        let page = window
            .elements()
            .into_iter()
            .find(|e| e.path().last() == Some(&"settings-page".into()))
            .expect("the page area")
            .bounds();
        let at = gpui_kit::point(
            page.right() - gpui_kit::px(8.),
            page.bottom() - gpui_kit::px(8.),
        );
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

/// A click on empty space ends the edit in a field, as leaving it does: the typed text is
/// written.
#[gpui_kit::test]
fn clicking_empty_space_blurs_a_text_field(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click(cx, "Greeting");
    press(cx, "end");
    type_text(cx, "e");
    assert_eq!(read(&s.config), "");
    click_empty_space(cx);
    assert_eq!(read(&s.config), "[plugins.weather]\ngreeting = \"Anne\"\n");
    // The field no longer has the keys: more typing changes nothing.
    type_text(cx, "x");
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Anne"));
}

/// The window's background taking the focus does not stop a field taking it; leaving a text
/// preference writes it.
#[gpui_kit::test]
fn clicking_a_field_still_focuses_it(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    set_catalog(cx, catalog(vec![weather()]));
    open(cx, Some(SettingsPage::Plugin("weather".into())));
    click_empty_space(cx);
    click(cx, "Greeting");
    press(cx, "end");
    type_text(cx, "e");
    assert_eq!(value_of(cx, "Greeting").as_deref(), Some("Anne"));
    assert_eq!(read(&s.config), "", "not written while typing");
    click(cx, "Search...");
    assert_eq!(read(&s.config), "[plugins.weather]\ngreeting = \"Anne\"\n");
}

/// A click on empty space ends a recording: what was pressed is asked for, and with nothing
/// pressed nothing is.
#[gpui_kit::test]
fn a_recording_hotkey_field_ends_on_a_click_elsewhere(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Launcher));
    click(cx, "Launcher hotkey");
    press(cx, "ctrl-alt-k");
    assert!(recording(cx));
    click_empty_space(cx);
    assert!(!recording(cx));
    assert_eq!(
        *s.requests.borrow(),
        [(
            HotkeyTarget::Launcher,
            Some(hk("ctrl+alt+k")),
            HotkeyOrigin::Settings
        )]
    );

    click(cx, "Launcher hotkey");
    assert!(recording(cx));
    click_empty_space(cx);
    assert!(!recording(cx));
    assert_eq!(s.requests.borrow().len(), 1);
    assert_eq!(read(&s.config), "");
}

#[gpui_kit::test]
fn search_filters_and_shows_the_empty_state(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    open(cx, None);
    click(cx, "Search...");
    type_text(cx, "wifi");
    assert_eq!(pages(cx), ["Location"]);
    assert!(has_label(cx, "Look up location by Wi-Fi"));
    assert!(!has_label(cx, "Start at login"));

    // Esc clears the query; the page the search put on display stays.
    press(cx, "escape");
    assert_eq!(value_of(cx, "Search...").as_deref(), Some(""));
    assert!(has_label(cx, "Look up location by Wi-Fi"));

    type_text(cx, "zzz");
    assert!(pages(cx).is_empty());
    assert!(has_label(cx, "No settings match"));

    press(cx, "escape");
    assert_eq!(value_of(cx, "Search...").as_deref(), Some(""));
    assert_eq!(
        pages(cx),
        [
            "General",
            "Launcher",
            "Appearance",
            "Location",
            "Calendar",
            "Hotkeys",
            "Widgets",
            "Files",
            "About"
        ]
    );
    assert!(!has_label(cx, "No settings match"));
    assert!(has_label(cx, "Look up location by Wi-Fi"));
    assert!(!has_label(cx, "Start at login"));
}

#[gpui_kit::test]
fn a_catalog_change_keeps_the_query(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    open(cx, None);
    click(cx, "Search...");
    type_text(cx, "wind");
    assert!(has_label(cx, "No settings match"));
    set_catalog(cx, catalog(vec![weather_not_running()]));
    assert_eq!(value_of(cx, "Search...").as_deref(), Some("wind"));
    assert_eq!(pages(cx), ["Weather"]);
    assert!(shows(cx, "Wind", "km/h"));
}

/// A page asked for from outside (the launcher's "open settings on …") shows even while a
/// search would keep nothing of it: the query is cleared.
#[gpui_kit::test]
fn opening_a_page_clears_the_query(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    open(cx, None);
    click(cx, "Search...");
    type_text(cx, "wifi");
    assert_eq!(pages(cx), ["Location"]);
    open(cx, Some(SettingsPage::Home));
    assert_eq!(value_of(cx, "Search...").as_deref(), Some(""));
    assert!(has_label(
        cx,
        "Add widgets from the launcher: choose Add to Home on a result."
    ));
}

/// Esc in an empty search field changes nothing there and goes on to the window, as Esc does
/// without the field.
#[gpui_kit::test]
fn esc_on_an_empty_query_goes_on_to_the_window(cx: &mut TestAppContext) {
    use gpui_kit::component::input::Escape;
    let _s = setup(cx, "");
    open(cx, Some(SettingsPage::Location));
    let reached = Rc::new(std::cell::Cell::new(0));
    cx.update(|cx| {
        let reached = reached.clone();
        cx.on_action(move |_: &Escape, _| reached.set(reached.get() + 1));
    });
    click(cx, "Search...");
    press(cx, "escape");
    assert_eq!(reached.get(), 1, "Esc did not go on past the search field");
    assert_eq!(value_of(cx, "Search...").as_deref(), Some(""));
    assert_eq!(
        pages(cx),
        [
            "General",
            "Launcher",
            "Appearance",
            "Location",
            "Calendar",
            "Hotkeys",
            "Widgets",
            "Files",
            "About"
        ]
    );
    assert!(has_label(cx, "City"));

    // With a query, Esc clears it and stops there.
    type_text(cx, "wifi");
    press(cx, "escape");
    assert_eq!(reached.get(), 1);
    assert_eq!(value_of(cx, "Search...").as_deref(), Some(""));
}

// Appearance, About and the Config file row.

#[gpui_kit::test]
fn theme_select_writes_the_file(cx: &mut TestAppContext) {
    let s = setup(cx, "# mine\n[launcher]\nautostart = true\n");
    open(cx, Some(SettingsPage::Appearance));
    assert!(shows(cx, "Theme", "System"));
    click(cx, "Theme");
    click(cx, "Dark");
    assert_eq!(
        read(&s.config),
        "# mine\n[launcher]\nautostart = true\n\n[appearance]\ntheme = \"dark\"\n"
    );
    assert!(shows(cx, "Theme", "Dark"));
    assert!(has_label(cx, "Reset Theme"));
}

// The Launcher page.

/// A core whose history holds `queries`.
fn core_with_history(queries: &[&str]) -> Core {
    let mut core = new_core();
    for query in queries {
        assert!(core.record_hidden_query(query, LocalNow::now()));
    }
    core
}

#[gpui_kit::test]
fn pop_to_root_and_history_are_written(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Launcher));
    click(cx, "Return back home");
    click(cx, "After 3 minutes");
    assert_eq!(read(&s.config), "[launcher]\npop_to_root = \"3m\"\n");
    assert!(shows(cx, "Return back home", "After 3 minutes"));
    assert_eq!(checked(cx, "Remember search history"), Some(true));
    click(cx, "Remember search history");
    assert_eq!(
        read(&s.config),
        "[launcher]\npop_to_root = \"3m\"\nhistory = false\n"
    );
}

/// Clearing the history asks first; Cancel keeps it, Delete empties it, and the button is
/// then disabled.
#[gpui_kit::test]
fn clearing_the_history_asks_first(cx: &mut TestAppContext) {
    let s = setup_with(cx, "", core_with_history(&["firefox", "2+2", "weather"]));
    open(cx, Some(SettingsPage::Launcher));
    click(cx, "Clear search history");
    assert!(dialog_open(cx));
    click(cx, "Cancel");
    assert!(!dialog_open(cx));
    assert_eq!(s.core.borrow().history().len(), 3);

    click(cx, "Clear search history");
    // Enter deletes nothing.
    press(cx, "enter");
    assert_eq!(s.core.borrow().history().len(), 3);
    click(cx, "Delete");
    cx.run_until_parked();
    assert!(!dialog_open(cx));
    assert!(s.core.borrow().history().is_empty());
    assert_eq!(disabled(cx, "Clear search history"), Some(true));
    assert_eq!(read(&s.config), "");
}

/// The history row works with a broken file: it is not the file's.
#[gpui_kit::test]
fn the_history_clears_while_the_file_is_broken(cx: &mut TestAppContext) {
    let s = setup_with(cx, "[launcher\n", core_with_history(&["firefox"]));
    open(cx, Some(SettingsPage::Launcher));
    assert!(has_label(cx, "1 saved search"));
    click(cx, "Clear search history");
    assert!(has_label(cx, "Delete the saved search?"));
    click(cx, "Delete");
    assert!(s.core.borrow().history().is_empty());
}

/// A font is picked from a list: unset, it is the desktop's font; picking a bundled family
/// writes its name, and the desktop's entry removes the key again. The UI font and the
/// monospace font are settings of their own.
#[gpui_kit::test]
fn a_font_is_picked_from_a_list(cx: &mut TestAppContext) {
    // (field, the desktop's entry, a bundled family, the file once it is picked)
    let cases = [
        (
            "Font",
            "System UI font",
            "Inter",
            "[appearance]\nfont = \"Inter\"\n",
        ),
        (
            "Monospace font",
            "System monospace font",
            "JetBrains Mono",
            "[appearance]\nmono_font = \"JetBrains Mono\"\n",
        ),
    ];
    for (field, system, family, written) in cases {
        let s = setup(cx, "");
        open(cx, Some(SettingsPage::Appearance));
        assert!(value_of(cx, field).unwrap().starts_with(system), "{field}");
        click(cx, field);
        click(cx, family);
        assert_eq!(read(&s.config), written, "{field}");
        assert_eq!(value_of(cx, field).as_deref(), Some(family), "{field}");
        click(cx, field);
        click_starting(cx, system);
        assert_eq!(read(&s.config), "", "{field}");
        assert!(value_of(cx, field).unwrap().starts_with(system), "{field}");
    }
}

/// A file naming the default (`system`) stands on the default's entry.
#[gpui_kit::test]
fn the_default_font_by_name_is_the_default(cx: &mut TestAppContext) {
    let s = setup(
        cx,
        "[appearance]\nfont = \"system\"\nmono_font = \"system\"\n",
    );
    open(cx, Some(SettingsPage::Appearance));
    let on_default = |cx: &mut TestAppContext| {
        assert!(value_of(cx, "Font").unwrap().starts_with("System UI font"));
        assert!(
            value_of(cx, "Monospace font")
                .unwrap()
                .starts_with("System monospace font")
        );
    };
    on_default(cx);
    // And so after the file changes outside the window.
    std::fs::write(
        &s.config,
        "[appearance]\nfont = \"system\"\nmono_font = \"system\"\ntext_size = \"large\"\n",
    )
    .unwrap();
    config_changed(cx);
    on_default(cx);
}

/// Text size is a choice of three; the monospace size a whole number in its range.
#[gpui_kit::test]
fn text_and_monospace_sizes_are_written(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Appearance));
    click(cx, "Text size");
    click(cx, "Large");
    assert_eq!(read(&s.config), "[appearance]\ntext_size = \"large\"\n");
    assert!(shows(cx, "Text size", "Large"));
    click(cx, "Monospace size");
    press(cx, "end");
    press(cx, "backspace");
    press(cx, "backspace");
    type_text(cx, "40");
    press(cx, "enter");
    assert!(has_label(cx, "Enter a whole number from 8 to 32."));
    press(cx, "backspace");
    press(cx, "backspace");
    type_text(cx, "18");
    press(cx, "enter");
    assert_eq!(
        read(&s.config),
        "[appearance]\ntext_size = \"large\"\nmono_size = 18\n"
    );
}

/// The text preference reaches the kit's theme: the families, and the sizes scaled.
#[gpui_kit::test]
fn the_text_preference_sets_the_theme(cx: &mut TestAppContext) {
    setup(cx, "");
    open(cx, Some(SettingsPage::Appearance));
    let text = TextSettings {
        size: TextSize::Large,
        mono_size: 18,
        font: FontChoice::Family("Not An Installed Font".into()),
        mono_font: FontChoice::Family("Not An Installed Mono".into()),
    };
    cx.update(|cx| tomakast_ui::set_text_preference(&text, cx));
    cx.run_until_parked();
    let (family, mono, size, mono_size) = cx.update(|cx| {
        let theme = cx.theme();
        (
            theme.font_family.to_string(),
            theme.mono_font_family.to_string(),
            theme.font_size,
            theme.mono_font_size,
        )
    });
    // A family that is not installed falls back to the bundled one.
    assert_eq!(family, "Inter");
    assert_eq!(mono, "JetBrains Mono");
    assert_eq!(size, gpui_kit::px(16. * 16. / 14.));
    assert_eq!(mono_size, gpui_kit::px(18.));
    // Back to Default.
    cx.update(|cx| tomakast_ui::set_text_preference(&TextSettings::default(), cx));
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.theme().font_size), gpui_kit::px(16.));
}

type Opened = Arc<Mutex<Vec<String>>>;

struct FakeOpener {
    calls: Opened,
    fail: bool,
}

impl ConfigOpener for FakeOpener {
    fn open(&self, path: &Path) -> anyhow::Result<()> {
        self.record("open", path)
    }
    fn reveal(&self, path: &Path) -> anyhow::Result<()> {
        self.record("reveal", path)
    }
}

impl FakeOpener {
    fn record(&self, what: &str, path: &Path) -> anyhow::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{what} {}", path.display()));
        if self.fail {
            anyhow::bail!("nope");
        }
        Ok(())
    }
}

fn install_opener(cx: &mut TestAppContext, fail: bool) -> Opened {
    let calls = Opened::default();
    let opener = Arc::new(FakeOpener {
        calls: calls.clone(),
        fail,
    });
    cx.update(|cx| cx.update_global::<SettingsController, _>(|c, _| c.set_config_opener(opener)));
    calls
}

#[gpui_kit::test]
fn open_and_show_go_to_the_opener(cx: &mut TestAppContext) {
    let s = setup(cx, "x = 1\n");
    let calls = install_opener(cx, false);
    open(cx, Some(SettingsPage::General));
    click(cx, "Open config file");
    click(cx, "Show config file in folder");
    let path = s.config.display();
    assert_eq!(
        *calls.lock().unwrap(),
        [format!("open {path}"), format!("reveal {path}")]
    );
    assert_eq!(read(&s.config), "x = 1\n");
}

#[gpui_kit::test]
fn open_recreates_a_deleted_config_file(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    let calls = install_opener(cx, false);
    open(cx, Some(SettingsPage::General));
    std::fs::remove_file(&s.config).unwrap();
    click(cx, "Open config file");
    assert_eq!(read(&s.config), "");
    assert_eq!(calls.lock().unwrap().len(), 1);
    assert!(!dialog_open(cx));
    // The new file is the window's own: a change event for it asks nothing.
    config_changed(cx);
    assert!(!dialog_open(cx));
}

#[gpui_kit::test]
fn a_failed_open_is_said_under_the_row(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    install_opener(cx, true);
    open(cx, Some(SettingsPage::General));
    click(cx, "Open config file");
    assert!(has_label(cx, "Could not open: nope"));
}

// Pick fields: time zones and choices of many options.

/// A plugin with a time zone and two languages of twelve options each, as calc and the
/// translator declare them.
fn pickers() -> CatalogPlugin {
    let languages: Vec<ChoiceOption> = [
        ("de", "German"),
        ("en", "English"),
        ("es", "Spanish"),
        ("fr", "French"),
        ("it", "Italian"),
        ("ja", "Japanese"),
        ("ko", "Korean"),
        ("nl", "Dutch"),
        ("pl", "Polish"),
        ("pt", "Portuguese"),
        ("ru", "Russian"),
        ("zh-CN", "Chinese (Simplified)"),
    ]
    .into_iter()
    .map(|(value, title)| ChoiceOption {
        value: value.into(),
        title: title.into(),
    })
    .collect();
    CatalogPlugin {
        preferences: vec![
            pref("timezone", "Time zone", None, ValueKind::TimeZone),
            pref(
                "first",
                "Primary language",
                None,
                ValueKind::Choice(languages.clone()),
            ),
            pref(
                "second",
                "Secondary language",
                None,
                ValueKind::Choice(languages),
            ),
        ],
        ..plugin("pickers", "Pickers")
    }
}

/// The settings over `text`, the computer in `zone`, on the page of [`pickers`] as `plugin`
/// gives it.
fn setup_pickers(cx: &mut TestAppContext, text: &str, plugin: CatalogPlugin) -> Setup {
    let s = setup(cx, text);
    cx.update(|cx| {
        cx.update_global::<SettingsController, _>(|c, _| {
            c.set_time_zone_source(Arc::new(|| Some("Asia/Tokyo".into())))
        })
    });
    set_catalog(cx, catalog(vec![plugin]));
    open(cx, Some(SettingsPage::Plugin("pickers".into())));
    s
}

#[gpui_kit::test]
fn a_long_choice_is_searchable(cx: &mut TestAppContext) {
    let s = setup_pickers(cx, "", pickers());
    click(cx, "Primary language");
    // Typing keeps the options whose title matches: Enter takes the first of them.
    type_text(cx, "Pol");
    press(cx, "enter");
    assert_eq!(read(&s.config), "[plugins.pickers]\nfirst = \"pl\"\n");
    assert_eq!(value_of(cx, "Primary language").as_deref(), Some("Polish"));
}

#[gpui_kit::test]
fn an_unset_timezone_shows_the_computers_zone(cx: &mut TestAppContext) {
    let s = setup_pickers(cx, "", pickers());
    assert_eq!(value_of(cx, "Time zone").as_deref(), Some("Asia/Tokyo"));
    // Picking the zone shown writes nothing: it is in effect already.
    click(cx, "Time zone");
    type_text(cx, "Asia/Tokyo");
    press(cx, "enter");
    assert_eq!(read(&s.config), "");
    assert!(!has_label(cx, "Reset Time zone"));
    // Another zone is written, and Reset goes back to the computer's.
    click(cx, "Time zone");
    type_text(cx, "Europe/Moscow");
    press(cx, "enter");
    assert_eq!(
        read(&s.config),
        "[plugins.pickers]\ntimezone = \"Europe/Moscow\"\n"
    );
    assert_eq!(value_of(cx, "Time zone").as_deref(), Some("Europe/Moscow"));
    click(cx, "Reset Time zone");
    assert_eq!(read(&s.config), "");
    assert_eq!(value_of(cx, "Time zone").as_deref(), Some("Asia/Tokyo"));
}

#[gpui_kit::test]
fn a_zone_is_picked_with_the_mouse(cx: &mut TestAppContext) {
    let s = setup_pickers(cx, "", pickers());
    click(cx, "Time zone");
    type_text(cx, "Berlin");
    // The list's rows carry no accessible name, so the first one is found from the search
    // field above it: the rows start under the field's padded strip (and its 1px border).
    let search = bounds_of(cx, "Search time zones…");
    let strip = on_window(cx, |window, _| {
        window
            .elements()
            .into_iter()
            .map(|e| e.bounds())
            .filter(|b| b.contains(&search.center()) && b.size.width > search.size.width)
            .min_by(|a, b| a.size.width.partial_cmp(&b.size.width).unwrap())
            .expect("the search field sits in a strip of its own")
    });
    let first_row = gpui_kit::point(
        strip.center().x,
        strip.bottom() + gpui_kit::px(1.) + gpui_kit::px(12.),
    );
    on_window(cx, |window, cx| {
        window.pointer_down(first_row, MouseButton::Left, cx);
        window.pointer_up(first_row, MouseButton::Left, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        read(&s.config),
        "[plugins.pickers]\ntimezone = \"Europe/Berlin\"\n"
    );
    assert_eq!(value_of(cx, "Time zone").as_deref(), Some("Europe/Berlin"));
    assert!(!has_label(cx, "Search time zones…"));
}

#[gpui_kit::test]
fn a_hand_written_zone_shows_as_written(cx: &mut TestAppContext) {
    let _s = setup_pickers(cx, "[plugins.pickers]\ntimezone = \"Moscow\"\n", pickers());
    assert_eq!(value_of(cx, "Time zone").as_deref(), Some("Moscow"));
    assert!(has_label(cx, "Reset Time zone"));
}

#[gpui_kit::test]
fn an_unset_language_shows_the_plugins_default(cx: &mut TestAppContext) {
    let mut plugin = pickers();
    plugin.preferences[1].reported_default = Some("ru".into());
    plugin.preferences[2].reported_default = Some("en".into());
    let s = setup_pickers(cx, "", plugin.clone());
    assert_eq!(value_of(cx, "Primary language").as_deref(), Some("Russian"));
    assert_eq!(
        value_of(cx, "Secondary language").as_deref(),
        Some("English")
    );
    // Picking the default shown writes nothing.
    click(cx, "Primary language");
    type_text(cx, "Russian");
    press(cx, "enter");
    assert_eq!(read(&s.config), "");
    // A default the plugin reports later (a new catalog) shows at once.
    plugin.preferences[1].reported_default = Some("de".into());
    set_catalog(cx, catalog(vec![plugin]));
    assert_eq!(value_of(cx, "Primary language").as_deref(), Some("German"));
}

/// A widget a built-in module declares, not a plugin, is listed as installed, with a size
/// dropdown of its sizes.
#[gpui_kit::test]
fn a_builtin_widget_is_listed_with_its_sizes(cx: &mut TestAppContext) {
    let mut core = new_core();
    core.register(Box::new(
        FakeModule::new(Vec::new(), || Ok(Vec::new()))
            .with_id("calendar")
            .with_widgets(vec![WidgetDecl {
                id: "next".into(),
                title: "Next event".into(),
                sizes: vec![WidgetSize::Quarter, WidgetSize::Single],
                params: Vec::new(),
            }]),
    ));
    let _s = setup_with(cx, "[[home.widgets]]\nwidget = \"calendar/next\"\n", core);
    open(cx, Some(SettingsPage::Home));
    assert!(!has_text(cx, "Not installed"), "{:?}", texts(cx));
    click(cx, &format!("Size of {}", widget("Next event", 1)));
    assert!(has_label(cx, "Quarter"));
    assert!(!has_label(cx, "Double"));
}

#[gpui_kit::test]
fn files_page_shows_switches_and_lists_from_the_file(cx: &mut TestAppContext) {
    let _s = setup(
        cx,
        "[files]\nin_root = false\nhidden = true\nroots = [\"~/Projects\", \"/srv/data\"]\nexclude = [\"*.iso\", \"~/Games\"]\n",
    );
    open(cx, Some(SettingsPage::Files));
    assert_eq!(checked(cx, "Files in search results"), Some(false));
    assert_eq!(checked(cx, "Hidden files"), Some(true));
    assert_eq!(checked(cx, "Respect .gitignore"), Some(true));
    assert!(has_text(cx, "~/Projects"));
    assert!(has_text(cx, "/srv/data"));
    assert!(has_label(cx, "Remove ~/Projects from Folders"));
    assert!(has_label(cx, "Remove /srv/data from Folders"));
    assert!(!has_label(cx, "Remove ~ from Folders"));
    assert!(has_label(cx, "Remove *.iso from Excluded"));
    assert!(has_label(cx, "Remove ~/Games from Excluded"));
    assert!(has_label(cx, "Reset Folders"));
    assert!(has_label(cx, "Reset Excluded"));
    assert!(has_label(cx, "Reset Hidden files"));
    assert!(!has_label(cx, "Reset Respect .gitignore"));
}

/// A folder picked under the home folder is written with `~`, after the list's entries; the
/// file's comments stay.
#[gpui_kit::test]
fn files_add_folder_writes_tilde_path_keeping_comments(cx: &mut TestAppContext) {
    let s = setup(cx, "# my files\n[files]\nroots = [\"~\"] # home\n");
    open(cx, Some(SettingsPage::Files));
    click(cx, "Add folder to Folders");
    assert!(cx.did_prompt_for_paths());
    let home = std::env::home_dir().expect("a home folder");
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        Some(vec![home.join("Projects")])
    });
    cx.run_until_parked();
    assert_eq!(
        read(&s.config),
        "# my files\n[files]\nroots = [\"~\", \"~/Projects\"] # home\n"
    );
    assert!(has_label(cx, "Remove ~/Projects from Folders"));

    // The Excluded list's own picker, under the box; a cancelled one writes nothing.
    scroll_page(cx, -2000.);
    click(cx, "Add folder to Excluded");
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert_eq!(
        read(&s.config),
        "# my files\n[files]\nroots = [\"~\", \"~/Projects\"] # home\n"
    );
    click(cx, "Add folder to Excluded");
    cx.simulate_path_prompt_response(|_| Some(vec![PathBuf::from("/srv/cache")]));
    cx.run_until_parked();
    assert_eq!(
        read(&s.config),
        "# my files\n[files]\nroots = [\"~\", \"~/Projects\"] # home\nexclude = [\"/srv/cache\"]\n"
    );
}

/// Removing writes the list without the entry; removing the last one writes an empty list,
/// not the default.
#[gpui_kit::test]
fn files_remove_root_writes_list(cx: &mut TestAppContext) {
    let s = setup(cx, "[files]\n# where to look\nroots = [\"~\", \"/srv\"]\n");
    open(cx, Some(SettingsPage::Files));
    click(cx, "Remove ~ from Folders");
    assert_eq!(
        read(&s.config),
        "[files]\n# where to look\nroots = [\"/srv\"]\n"
    );
    assert!(!has_label(cx, "Remove ~ from Folders"));
    click(cx, "Remove /srv from Folders");
    assert_eq!(read(&s.config), "[files]\n# where to look\nroots = []\n");

    // Reset removes the key (its comment stays): the default list is back.
    click(cx, "Reset Folders");
    assert_eq!(read(&s.config), "[files]\n# where to look\n");
    assert!(has_label(cx, "Remove ~ from Folders"));
}

/// A name pattern that does not parse is refused under the field and not written; a good one
/// is added with Enter or the Add button.
#[gpui_kit::test]
fn files_bad_pattern_is_refused_and_not_written(cx: &mut TestAppContext) {
    let s = setup(cx, "[files]\nhidden = true\n");
    open(cx, Some(SettingsPage::Files));
    // The field is under the fold of the test window.
    scroll_page(cx, -2000.);
    click(cx, "Name pattern");
    type_text(cx, "[a");
    click(cx, "Add pattern to Excluded");
    assert_eq!(read(&s.config), "[files]\nhidden = true\n");
    assert!(
        labels(cx)
            .iter()
            .any(|label| label.starts_with("Not a valid pattern: ")),
        "{:?}",
        labels(cx)
    );
    assert_eq!(value_of(cx, "Name pattern").as_deref(), Some("[a"));

    // Changing the text takes the refusal away.
    press(cx, "backspace");
    press(cx, "backspace");
    assert!(
        !labels(cx)
            .iter()
            .any(|label| label.starts_with("Not a valid pattern: "))
    );
    type_text(cx, "*.iso");
    press(cx, "enter");
    assert_eq!(
        read(&s.config),
        "[files]\nhidden = true\nexclude = [\"*.iso\"]\n"
    );
    assert_eq!(value_of(cx, "Name pattern").as_deref(), Some(""));
    assert!(
        !labels(cx)
            .iter()
            .any(|label| label.starts_with("Not a valid pattern: "))
    );
    assert!(has_label(cx, "Remove *.iso from Excluded"));
}

#[gpui_kit::test]
fn files_outside_edit_updates_page(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Files));
    assert_eq!(checked(cx, "Hidden files"), Some(false));
    assert!(has_label(cx, "Remove ~ from Folders"));
    std::fs::write(
        &s.config,
        "[files]\nhidden = true\nroots = [\"/srv\"]\nexclude = [\"*.iso\"]\n",
    )
    .unwrap();
    config_changed(cx);
    assert_eq!(checked(cx, "Hidden files"), Some(true));
    assert!(has_label(cx, "Remove /srv from Folders"));
    assert!(!has_label(cx, "Remove ~ from Folders"));
    assert!(has_label(cx, "Remove *.iso from Excluded"));
}

/// The built-in preview has a switch on macOS only, where Quick Look is the other one.
#[gpui_kit::test]
fn builtin_preview_switch_only_on_macos(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Files));
    let macos = cfg!(target_os = "macos");
    assert_eq!(has_label(cx, "Built-in preview"), macos);
    if macos {
        assert_eq!(checked(cx, "Built-in preview"), Some(false));
        click(cx, "Built-in preview");
        assert_eq!(read(&s.config), "[files]\nbuiltin_preview = true\n");
    }
}

/// iCloud Drive is a Folders entry by default on macOS, removed like any other; it has no
/// switch of its own.
#[gpui_kit::test]
fn icloud_drive_is_a_default_folder_on_macos(cx: &mut TestAppContext) {
    let s = setup(cx, "");
    open(cx, Some(SettingsPage::Files));
    assert!(has_label(cx, "Remove ~ from Folders"));
    assert!(!has_label(cx, "iCloud Drive"), "no switch");
    let macos = cfg!(target_os = "macos");
    assert_eq!(has_label(cx, "Remove iCloud Drive from Folders"), macos);
    if macos {
        click(cx, "Remove iCloud Drive from Folders");
        assert_eq!(read(&s.config), "[files]\nroots = [\"~\"]\n");
        assert!(!has_label(cx, "Remove iCloud Drive from Folders"));
    }
}

#[gpui_kit::test]
fn settings_search_finds_icloud_drive_and_the_preview_switch(cx: &mut TestAppContext) {
    let _s = setup(cx, "");
    open(cx, None);
    click(cx, "Search...");
    type_text(cx, "icloud");
    if cfg!(target_os = "macos") {
        assert_eq!(pages(cx), ["Files"]);
        assert!(has_label(cx, "Remove iCloud Drive from Folders"));
        press(cx, "cmd-a");
        type_text(cx, "quick look");
        assert_eq!(pages(cx), ["Files"]);
        assert!(has_label(cx, "Built-in preview"));
    } else {
        assert!(pages(cx).is_empty());
    }
}

/// A pattern the list has already is not added again: the field keeps it and says so.
#[gpui_kit::test]
fn files_a_pattern_already_excluded_is_kept_and_said(cx: &mut TestAppContext) {
    let text = "[files]\nexclude = [\"*.iso\"]\n";
    let s = setup(cx, text);
    open(cx, Some(SettingsPage::Files));
    // The field is under the fold of the test window.
    scroll_page(cx, -2000.);
    click(cx, "Name pattern");
    type_text(cx, "*.iso");
    press(cx, "enter");
    assert_eq!(read(&s.config), text);
    assert!(has_label(cx, "Already excluded"));
    assert_eq!(value_of(cx, "Name pattern").as_deref(), Some("*.iso"));
    press(cx, "backspace");
    assert!(!has_label(cx, "Already excluded"));
}
