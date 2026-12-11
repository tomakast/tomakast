//! Editing `[hotkeys]` in `config.toml` without losing the user's comments and layout.

use tomakast_core::settings_edit::{
    ListEdit, edit_list, ensure_config_file, remove_plugin_table, set_item_hotkey, set_key,
    set_plugin_enabled, set_plugin_preference, write_config,
};
use tomakast_core::{Hotkey, ItemId, Settings};

fn hk(s: &str) -> Hotkey {
    Hotkey::parse(s).unwrap()
}

fn kitty() -> ItemId {
    ItemId::parse("apps/kitty").unwrap()
}

#[test]
fn adding_keeps_comments_and_other_tables() {
    let text = "# my launcher settings\n[launcher]\nhotkey = \"Alt+Space\" # the usual\n";
    let out = set_item_hotkey(text, &kitty(), Some(&hk("ctrl+alt+t"))).unwrap();
    for line in text.lines() {
        assert!(out.contains(line), "lost {line:?} in:\n{out}");
    }
    assert!(
        out.trim_end()
            .ends_with("[hotkeys]\n\"Ctrl+Alt+T\" = \"apps/kitty\""),
        "{out}"
    );
}

#[test]
fn changing_removes_every_spelling_of_the_items_entries() {
    let text = "[hotkeys]\n\"alt+ctrl+T\" = \"apps/kitty\"\n# keep me\n\"Ctrl+Alt+X\" = \"apps/other\"\n\"Ctrl+Alt+K\" = \"apps/kitty\"\n";
    let out = set_item_hotkey(text, &kitty(), Some(&hk("ctrl+alt+y"))).unwrap();
    assert!(out.contains("# keep me"), "{out}");
    assert!(out.contains("\"Ctrl+Alt+X\" = \"apps/other\""), "{out}");
    assert_eq!(out.matches("apps/kitty").count(), 1, "{out}");
    assert!(out.contains("\"Ctrl+Alt+Y\" = \"apps/kitty\""), "{out}");
}

#[test]
fn a_broken_file_is_refused() {
    assert!(set_item_hotkey("[hotkeys\n", &kitty(), Some(&hk("ctrl+alt+t"))).is_err());
    assert!(
        set_item_hotkey(
            "[hotkeys]\n\"Ctrl+\" = \"a/b\"\n",
            &kitty(),
            Some(&hk("ctrl+alt+t"))
        )
        .is_err()
    );
}

/// The temp file is private from its creation (it may hold calendar links), even over a
/// leftover one; a missing file ends up private, an existing one keeps its mode.
#[cfg(unix)]
#[test]
fn write_config_writes_through_a_private_temp_file() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let leftover = dir
        .path()
        .join(format!(".config.toml.tmp-{}", std::process::id()));
    std::fs::write(&leftover, "junk").unwrap();
    std::fs::set_permissions(&leftover, std::fs::Permissions::from_mode(0o644)).unwrap();

    write_config(&path, "[hotkeys]\n").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[hotkeys]\n");
    assert_eq!(mode(&path) & 0o777, 0o600);
    assert!(!leftover.exists());

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    write_config(&path, "[launcher]\n").unwrap();
    assert_eq!(mode(&path) & 0o777, 0o640);
}

#[cfg(unix)]
#[test]
fn write_config_replaces_the_symlink_target() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("real.toml");
    std::fs::write(&target, "old").unwrap();
    let link = dir.path().join("config.toml");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    write_config(&link, "new").unwrap();
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
}

#[test]
fn the_result_parses_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let out = set_item_hotkey("", &kitty(), Some(&hk("ctrl+alt+y"))).unwrap();
    write_config(&path, &out).unwrap();
    let settings = Settings::load(&path).unwrap();
    assert_eq!(settings.hotkeys, [(hk("ctrl+alt+y"), kitty())]);
}

#[test]
fn a_comment_above_a_changed_entry_stays() {
    let text = "[hotkeys]\n# terminals\n\"Ctrl+Alt+T\" = \"apps/kitty\"\n\"Ctrl+Alt+X\" = \"apps/other\"\n";
    let out = set_item_hotkey(text, &kitty(), Some(&hk("ctrl+alt+y"))).unwrap();
    assert!(out.contains("# terminals"), "{out}");
    let out = set_item_hotkey(text, &kitty(), None).unwrap();
    assert!(out.contains("# terminals"), "{out}");
}

/// Clearing an item's only hotkey removes its entry and keeps the `[hotkeys]` table, with the
/// comment above the entry if there was one; the result takes a hotkey again.
#[test]
fn a_kept_comment_still_parses() {
    let cases = [
        (
            "[hotkeys]\n# mine\n\"Ctrl+Alt+T\" = \"apps/kitty\"\n\n[launcher]\nautostart = true\n",
            "[hotkeys]\n# mine\n\n[launcher]\nautostart = true\n",
        ),
        (
            "[hotkeys]\n\"Ctrl+Alt+T\" = \"apps/kitty\"\n",
            "[hotkeys]\n",
        ),
    ];
    for (text, cleared) in cases {
        let out = set_item_hotkey(text, &kitty(), None).unwrap();
        assert_eq!(out, cleared, "{text:?}");
        assert!(
            set_item_hotkey(&out, &kitty(), Some(&hk("ctrl+alt+t"))).is_ok(),
            "{text:?}"
        );
    }
}

// --- set_key and the plugin tables ---

const FILE: &str =
    "# my launcher\n[launcher]\n# fast\nhotkey = \"Alt+Space\"\n\n[location]\ncity = \"Berlin\"\n";

#[test]
fn set_key_changes_one_value_and_keeps_comments() {
    let out = set_key(FILE, &["launcher", "hotkey"], Some("Ctrl+Space".into())).unwrap();
    assert_eq!(out, FILE.replace("\"Alt+Space\"", "\"Ctrl+Space\""));
}

#[test]
fn removing_the_last_key_removes_a_plain_table() {
    let out = set_key(FILE, &["location", "city"], None).unwrap();
    assert!(!out.contains("[location]"), "{out}");
    assert!(out.starts_with("# my launcher\n[launcher]\n# fast\n"));
}

#[test]
fn removing_the_last_key_keeps_a_commented_table() {
    let text = "[location]\n# where I live\ncity = \"Berlin\"\n";
    let out = set_key(text, &["location", "city"], None).unwrap();
    assert!(
        out.contains("[location]") && out.contains("# where I live"),
        "{out}"
    );
}

#[test]
fn set_key_creates_a_plain_table() {
    let out = set_key("", &["location", "wifi_lookup"], Some(true.into())).unwrap();
    assert_eq!(out, "[location]\nwifi_lookup = true\n");
}

#[test]
fn set_key_refuses_a_broken_file_and_a_broken_result() {
    assert!(set_key("[launcher\n", &["launcher", "autostart"], Some(true.into())).is_err());
    assert!(set_key("", &["launcher", "hotkey"], Some("Ctrl+".into())).is_err());
}

#[test]
fn plugin_preference_round_trip() {
    let out = set_plugin_preference("", "weather", "wind", Some("ms".into())).unwrap();
    assert_eq!(out, "[plugins.weather]\nwind = \"ms\"\n");
    let out = set_plugin_preference(&out, "weather", "wind", None).unwrap();
    assert_eq!(out, "");
    let out = remove_plugin_table("[plugins.x]\na = \"1\"\n[plugins.y]\nb = 2\n", "x").unwrap();
    assert_eq!(out, "[plugins.y]\nb = 2\n");
}

#[test]
fn a_plugin_switch_writes_only_off() {
    let text = "# mine\n[plugins.weather]\nwind = \"ms\"\n";
    let off = set_plugin_enabled(text, "weather", false).unwrap();
    assert_eq!(off, format!("{text}\n[enabled_plugins]\nweather = false\n"));
    assert_eq!(
        Settings::parse(&off)
            .unwrap()
            .disabled_plugins
            .into_iter()
            .collect::<Vec<_>>(),
        ["weather"]
    );
    // On again: the entry and the emptied table go, the plugin's preferences stay.
    assert_eq!(set_plugin_enabled(&off, "weather", true).unwrap(), text);
    // Turning on a plugin that is on changes nothing.
    assert_eq!(set_plugin_enabled(text, "weather", true).unwrap(), text);
}

#[test]
fn set_key_edits_dotted_and_inline_forms_in_place() {
    let dotted = "launcher.hotkey = \"Alt+Space\" # mine\n";
    let out = set_key(dotted, &["launcher", "hotkey"], Some("Ctrl+Space".into())).unwrap();
    assert_eq!(out, "launcher.hotkey = \"Ctrl+Space\" # mine\n");
    let inline = "location = { city = \"Berlin\" }\n";
    let out = set_key(inline, &["location", "city"], Some("Rome".into())).unwrap();
    assert_eq!(out, "location = { city = \"Rome\" }\n");
}

#[test]
fn removing_a_key_hands_its_comments_to_the_next_key() {
    let text = "[location]\n# the city\ncity = \"Berlin\"\nwifi_lookup = true\n";
    let out = set_key(text, &["location", "city"], None).unwrap();
    assert_eq!(out, "[location]\n# the city\nwifi_lookup = true\n");
}

#[test]
fn removing_a_missing_key_changes_nothing() {
    let cases = [
        (FILE, ["launcher", "autostart"]),
        // An empty table stays.
        (
            "[launcher]\n[location]\ncity=\"B\"\n",
            ["launcher", "autostart"],
        ),
        ("", ["location", "city"]),
    ];
    for (text, path) in cases {
        assert_eq!(
            set_key(text, &path, None).unwrap(),
            text,
            "{path:?} in {text:?}"
        );
    }
}

#[test]
fn removing_a_plugin_table_keeps_a_commented_plugins_parent() {
    let text = "# plugin settings\n[plugins]\n[plugins.x]\na = \"1\"\n";
    let out = remove_plugin_table(text, "x").unwrap();
    assert!(
        out.contains("# plugin settings") && out.contains("[plugins]"),
        "{out}"
    );
    assert!(!out.contains("plugins.x"), "{out}");
}

#[test]
fn ensure_creates_a_missing_file_and_folders() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a/b/config.toml");
    assert!(ensure_config_file(&path).unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), b"");
}

#[test]
fn ensure_leaves_an_existing_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "# mine\n[launcher]\n").unwrap();
    assert!(!ensure_config_file(&path).unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), b"# mine\n[launcher]\n");
}

/// The calculator's old time zone moves to `[location]` once: kept when the general one is not
/// set, dropped when it is; an emptied `[plugins.calc]` goes; other files are left alone.
#[test]
fn the_calculators_time_zone_moves_to_location() {
    use tomakast_core::settings_edit::migrate;
    let moved = migrate("[plugins.calc]\ntimezone = \"Asia/Tokyo\"\n").unwrap();
    let s = Settings::parse(&moved).unwrap();
    assert_eq!(s.location.timezone, "Asia/Tokyo");
    assert!(!moved.contains("plugins"), "{moved}");
    let kept = migrate(
        "[location]\ntimezone = \"Europe/Berlin\"\n\n[plugins.calc]\ntimezone = \"Asia/Tokyo\"\nx = 1\n",
    )
    .unwrap();
    let s = Settings::parse(&kept).unwrap();
    assert_eq!(s.location.timezone, "Europe/Berlin");
    assert_eq!(s.plugin_preferences["calc"].get("timezone"), None);
    assert_eq!(s.plugin_preferences["calc"]["x"], "1");
    // An empty one is just dropped.
    let s = Settings::parse(&migrate("[plugins.calc]\ntimezone = \"\"\n").unwrap()).unwrap();
    assert_eq!(s.location.timezone, "");
    for untouched in [
        "",
        "[location]\ntimezone = \"UTC\"\n",
        "[plugins.calc]\nx = 1\n",
        "a = [",
    ] {
        assert_eq!(migrate(untouched), None, "{untouched}");
    }
}

const ROOTS: &[&str] = &["files", "roots"];

fn home_only() -> Vec<String> {
    vec!["~".to_string()]
}

/// A list is edited in the form it is written, its comments kept. In a list of lines an added
/// entry gets a line of its own at the end (after the comments), a removed one takes its line
/// and leaves the comment lines above; removing the only entry leaves an empty list. A list
/// on one line stays on one line, and entries sharing a line go without stray spaces.
#[test]
fn a_list_is_edited_in_the_form_it_is_written() {
    let home = home_only();
    let none: Vec<String> = Vec::new();
    let exclude: &[&str] = &["files", "exclude"];
    let one_line = "[files]\nexclude = [\"*.iso\",  \"target\"] # big ones\n";
    let disk = "[files]\nroots = [\n  \"~\", # home\n  # an external disk\n  \"/Volumes/x\", # disk\n  \"~/P\",\n]\n";
    let two = "[files]\nroots = [\n  \"a\", \"b\",\n]\n";
    let four = "[files]\nroots = [\n  \"a\", \"b\", \"c\", # abc\n  \"d\",\n]\n";
    /// The text, the list's path, the edit, the list in effect when the file has none, the
    /// text after.
    type Case<'a> = (&'a str, &'a [&'a str], ListEdit<'a>, &'a [String], &'a str);
    let cases: [Case; 16] = [
        (
            "# where to look\n[files]\nroots = [\n  \"~\", # home\n  # \"/Volumes/old\",\n]\nhidden = true\n",
            ROOTS,
            ListEdit::Add("~/Projects"),
            &home,
            "# where to look\n[files]\nroots = [\n  \"~\", # home\n  # \"/Volumes/old\",\n  \"~/Projects\",\n]\nhidden = true\n",
        ),
        (
            "[files]\nroots = [\n  \"~\" # home\n]\n",
            ROOTS,
            ListEdit::Add("/srv"),
            &home,
            "[files]\nroots = [\n  \"~\", # home\n  \"/srv\",\n]\n",
        ),
        (
            "[files]\nroots = [\n  # note\n]\n",
            ROOTS,
            ListEdit::Add("~/P"),
            &home,
            "[files]\nroots = [\n  # note\n  \"~/P\",\n]\n",
        ),
        (
            "files.roots = [\"~\"]\n",
            ROOTS,
            ListEdit::Add("/srv"),
            &home,
            "files.roots = [\"~\", \"/srv\"]\n",
        ),
        (
            "files = { roots = [\"~\"], hidden = true }\n",
            ROOTS,
            ListEdit::Add("/srv"),
            &home,
            "files = { roots = [\"~\", \"/srv\"], hidden = true }\n",
        ),
        (
            one_line,
            exclude,
            ListEdit::Add("node_modules"),
            &none,
            "[files]\nexclude = [\"*.iso\", \"target\", \"node_modules\"] # big ones\n",
        ),
        (
            one_line,
            exclude,
            ListEdit::Remove("*.iso"),
            &none,
            "[files]\nexclude = [\"target\"] # big ones\n",
        ),
        (
            disk,
            ROOTS,
            ListEdit::Remove("/Volumes/x"),
            &home,
            "[files]\nroots = [\n  \"~\", # home\n  # an external disk\n  \"~/P\",\n]\n",
        ),
        (
            disk,
            ROOTS,
            ListEdit::Remove("~/P"),
            &home,
            "[files]\nroots = [\n  \"~\", # home\n  # an external disk\n  \"/Volumes/x\", # disk\n]\n",
        ),
        (
            "[files]\nroots = [\n  \"~\", # home\n]\n",
            ROOTS,
            ListEdit::Remove("~"),
            &home,
            "[files]\nroots = []\n",
        ),
        (
            "[files]\nroots = [\n  # mine\n  \"~\",\n]\n",
            ROOTS,
            ListEdit::Remove("~"),
            &home,
            "[files]\nroots = [\n  # mine\n]\n",
        ),
        (
            two,
            ROOTS,
            ListEdit::Remove("b"),
            &home,
            "[files]\nroots = [\n  \"a\",\n]\n",
        ),
        (
            two,
            ROOTS,
            ListEdit::Remove("a"),
            &home,
            "[files]\nroots = [\n  \"b\",\n]\n",
        ),
        (
            four,
            ROOTS,
            ListEdit::Remove("b"),
            &home,
            "[files]\nroots = [\n  \"a\", \"c\", # abc\n  \"d\",\n]\n",
        ),
        (
            four,
            ROOTS,
            ListEdit::Remove("c"),
            &home,
            "[files]\nroots = [\n  \"a\", \"b\", # abc\n  \"d\",\n]\n",
        ),
        (
            "[files]\nroots = [\"a\", # a\n  \"b\",\n]\n",
            ROOTS,
            ListEdit::Remove("a"),
            &home,
            "[files]\nroots = [ # a\n  \"b\",\n]\n",
        ),
    ];
    for (text, path, edit, default, expected) in cases {
        let out = edit_list(text, path, edit, default).unwrap();
        assert_eq!(out, expected, "{edit:?} in {text:?}");
    }
}

#[test]
fn a_list_the_file_lacks_starts_from_the_default() {
    let text = "# mine\n[launcher]\nhistory = false\n";
    let out = edit_list(text, ROOTS, ListEdit::Add("~/Projects"), &home_only()).unwrap();
    assert_eq!(
        out,
        "# mine\n[launcher]\nhistory = false\n\n[files]\nroots = [\"~\", \"~/Projects\"]\n"
    );
    // A value of another type is replaced the same way.
    let out = edit_list(
        "[files]\nroots = 5\n",
        ROOTS,
        ListEdit::Add("/srv"),
        &home_only(),
    )
    .unwrap();
    assert_eq!(out, "[files]\nroots = [\"~\", \"/srv\"]\n");
}

#[test]
fn removing_the_last_entry_writes_an_empty_list() {
    let out = edit_list(
        "[files]\nroots = [\"~\"]\n",
        ROOTS,
        ListEdit::Remove("~"),
        &home_only(),
    )
    .unwrap();
    assert_eq!(out, "[files]\nroots = []\n");
    // Not removing the key, which would mean the default again.
    let out = edit_list("", ROOTS, ListEdit::Remove("~"), &home_only()).unwrap();
    assert_eq!(out, "[files]\nroots = []\n");
}

#[test]
fn list_entries_are_found_by_their_text() {
    let text = "[files]\nroots = [\"~\", \"/srv\", \"~\"]\n";
    let out = edit_list(text, ROOTS, ListEdit::Remove("~"), &home_only()).unwrap();
    assert_eq!(out, "[files]\nroots = [\"/srv\"]\n");
    // Adding what is there, or removing what is not, changes nothing.
    assert_eq!(
        edit_list(text, ROOTS, ListEdit::Add("/srv"), &home_only()).unwrap(),
        text
    );
    assert_eq!(
        edit_list(text, ROOTS, ListEdit::Remove("/mnt"), &home_only()).unwrap(),
        text
    );
    assert_eq!(
        edit_list("", ROOTS, ListEdit::Add("~"), &home_only()).unwrap(),
        ""
    );
}

#[test]
fn a_list_in_a_broken_file_is_not_edited() {
    let text = "[launcher]\nautostart = \"yes\"\n";
    assert!(edit_list(text, ROOTS, ListEdit::Add("/srv"), &home_only()).is_err());
}

#[test]
fn list_entries_with_quotes_backslashes_and_non_ascii_are_written_as_toml() {
    let path = &["files", "exclude"];
    let windows = r"C:\Users\Zoë\Games";
    let quoted = r#"say "hi""#;
    let out = edit_list("", path, ListEdit::Add(windows), &[]).unwrap();
    assert_eq!(out, "[files]\nexclude = ['C:\\Users\\Zoë\\Games']\n");
    let out = edit_list(&out, path, ListEdit::Add(quoted), &[]).unwrap();
    assert_eq!(
        out,
        "[files]\nexclude = ['C:\\Users\\Zoë\\Games', 'say \"hi\"']\n"
    );
    assert_eq!(
        Settings::parse(&out).unwrap().files.exclude,
        [windows, quoted]
    );
    let multi = "[files]\nexclude = [\n  \"ünïcödé\",\n]\n";
    let out = edit_list(multi, path, ListEdit::Add(windows), &[]).unwrap();
    assert_eq!(
        out,
        "[files]\nexclude = [\n  \"ünïcödé\",\n  'C:\\Users\\Zoë\\Games',\n]\n"
    );
    let out = edit_list(&out, path, ListEdit::Remove("ünïcödé"), &[]).unwrap();
    assert_eq!(out, "[files]\nexclude = [\n  'C:\\Users\\Zoë\\Games',\n]\n");
}

fn pins_of(text: &str) -> Vec<String> {
    Settings::parse(text).unwrap().pins
}

#[test]
fn move_keeps_comments() {
    let text =
        "pins = [\n  \"apps/a\", # about a\n  \"apps/b\", # about b\n  \"apps/c\" # about c\n]\n";
    let out = edit_list(
        text,
        &["pins"],
        ListEdit::MoveBefore {
            entry: "apps/c",
            anchor: "apps/a",
        },
        &[],
    )
    .unwrap();
    assert_eq!(pins_of(&out), ["apps/c", "apps/a", "apps/b"], "{out}");
    for (entry, comment) in [
        ("apps/a", "about a"),
        ("apps/b", "about b"),
        ("apps/c", "about c"),
    ] {
        let line = out.lines().find(|l| l.contains(comment)).unwrap();
        assert!(line.contains(&format!("\"{entry}\"")), "{out}");
    }
    let out = edit_list(
        &out,
        &["pins"],
        ListEdit::MoveAfter {
            entry: "apps/c",
            anchor: "apps/b",
        },
        &[],
    )
    .unwrap();
    assert_eq!(pins_of(&out), ["apps/a", "apps/b", "apps/c"], "{out}");
    let line = out.lines().find(|l| l.contains("about c")).unwrap();
    assert!(line.contains("\"apps/c\""), "{out}");
}

#[test]
fn move_on_one_line_and_missing_is_noop() {
    let text = "pins = [\"apps/a\", \"apps/b\", \"apps/c\"]\n";
    let out = edit_list(
        text,
        &["pins"],
        ListEdit::MoveAfter {
            entry: "apps/a",
            anchor: "apps/c",
        },
        &[],
    )
    .unwrap();
    assert_eq!(pins_of(&out), ["apps/b", "apps/c", "apps/a"]);
    let multi = "# top\npins = [\n  \"apps/a\", # x\n  \"apps/b\",\n]\n";
    for edit in [
        ListEdit::MoveBefore {
            entry: "apps/zz",
            anchor: "apps/a",
        },
        ListEdit::MoveAfter {
            entry: "apps/a",
            anchor: "apps/zz",
        },
        ListEdit::MoveBefore {
            entry: "apps/a",
            anchor: "apps/a",
        },
        ListEdit::MoveBefore {
            entry: "apps/a",
            anchor: "apps/b",
        },
    ] {
        assert_eq!(edit_list(multi, &["pins"], edit, &[]).unwrap(), multi);
        assert_eq!(edit_list(text, &["pins"], edit, &[]).unwrap(), text);
    }
}

#[test]
fn pins_added_above_tables() {
    let text = "[launcher]\nhotkey = \"Alt+Space\"\n\n[hotkeys]\n\"Ctrl+Alt+T\" = \"apps/kitty\"\n";
    let out = edit_list(text, &["pins"], ListEdit::Add("apps/x"), &[]).unwrap();
    let (before, after) = (
        Settings::parse(text).unwrap(),
        Settings::parse(&out).unwrap(),
    );
    assert_eq!(after.pins, ["apps/x"]);
    assert_eq!(after.hotkeys, before.hotkeys);
}

#[test]
fn comments_above_an_entry_move_with_it() {
    let text = "pins = [\n  # about a\n  \"apps/a\",\n  # about b\n  \"apps/b\", # b too\n  # about c\n  \"apps/c\",\n]\n";
    let out = edit_list(
        text,
        &["pins"],
        ListEdit::MoveBefore {
            entry: "apps/c",
            anchor: "apps/a",
        },
        &[],
    )
    .unwrap();
    assert_eq!(pins_of(&out), ["apps/c", "apps/a", "apps/b"], "{out}");
    let out = edit_list(
        &out,
        &["pins"],
        ListEdit::MoveAfter {
            entry: "apps/a",
            anchor: "apps/b",
        },
        &[],
    )
    .unwrap();
    assert_eq!(pins_of(&out), ["apps/c", "apps/b", "apps/a"], "{out}");
    let lines: Vec<&str> = out.lines().map(str::trim).collect();
    for x in ["a", "b", "c"] {
        let at = lines
            .iter()
            .position(|l| l.starts_with(&format!("\"apps/{x}\"")))
            .unwrap();
        assert_eq!(lines[at - 1], format!("# about {x}"), "{out}");
    }
    assert!(out.contains("\"apps/b\", # b too"), "{out}");
}
