use std::path::{Path, PathBuf};

use tomakast_core::index::Action;
use tomakast_core::store::Store;
use tomakast_core::testing::{FakeModule, wait_event};
use tomakast_core::{
    Core, CoreUpdate, Effect, Item, ItemId, ItemKind, LocalNow, PinEdit, PinEntry, PinScope,
    PinWriteError, PinsLayout, RankWeights, Settings, ToastKind, file_item_id,
};

const HOME: &str = "/home/u";

fn home() -> &'static Path {
    Path::new(HOME)
}

#[test]
fn parse_forms() {
    assert_eq!(
        PinEntry::parse("apps/firefox.desktop", home()),
        Some(PinEntry::Item(ItemId::new("apps", "firefox.desktop")))
    );
    assert_eq!(
        PinEntry::parse("file:~/Docs/a b.pdf", home()),
        Some(PinEntry::File(PathBuf::from("/home/u/Docs/a b.pdf")))
    );
    assert_eq!(
        PinEntry::parse("file:/abs/x", home()),
        Some(PinEntry::File(PathBuf::from("/abs/x")))
    );
    for bad in ["file:rel/x", "nope", "file:", ""] {
        assert_eq!(PinEntry::parse(bad, home()), None, "{bad:?}");
    }
}

#[test]
fn to_config_round_trip() {
    for name in ["Docs/a b.pdf", "q\"uo.txt", "back\\slash", "файл", "📌 pin"] {
        for path in [home().join(name), PathBuf::from("/outside").join(name)] {
            let entry = PinEntry::File(path.clone());
            let text = entry.to_config(home());
            let prefix = if path.starts_with(home()) {
                "file:~/"
            } else {
                "file:/"
            };
            assert!(text.starts_with(prefix), "{text}");
            assert_eq!(PinEntry::parse(&text, home()), Some(entry), "{text}");
        }
    }
    let item = PinEntry::Item(ItemId::new("apps", "x.desktop"));
    assert_eq!(PinEntry::parse(&item.to_config(home()), home()), Some(item));
}

// A home reached through a link is resolved on macOS only (see `resolve_path`).
#[cfg(target_os = "macos")]
#[test]
fn to_config_writes_a_path_under_a_linked_home_from_home() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    let real = dir.join("real");
    std::fs::create_dir(&real).unwrap();
    let linked = dir.join("linked");
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    let entry = PinEntry::File(real.join("a.pdf"));
    assert_eq!(entry.to_config(&linked), "file:~/a.pdf");
}

// Folders are resolved on macOS only (see `resolve_path`).
#[cfg(target_os = "macos")]
#[test]
fn file_id_resolves_the_folder_and_keeps_the_link() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    let real = dir.join("real");
    std::fs::create_dir(&real).unwrap();
    let real_a = real.join("a.txt");
    std::fs::write(&real_a, "x").unwrap();
    // A link to `a.txt`, reached through a linked folder.
    std::os::unix::fs::symlink(&real_a, real.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(&real, dir.join("linked")).unwrap();
    let pinned = PinEntry::File(dir.join("linked/link.txt"));
    // The index lists links as they are: the link is pinned, not its target.
    assert_eq!(pinned.item_id(), file_item_id(&real.join("link.txt")));
    assert_ne!(pinned.item_id(), file_item_id(&real_a));
}

#[test]
fn file_item_id_is_stable_and_valid() {
    let a = file_item_id(Path::new("/home/u/a.txt"));
    assert_eq!(a, file_item_id(Path::new("/home/u/a.txt")));
    assert_ne!(a, file_item_id(Path::new("/home/u/b.txt")));
    assert!(a.is_valid());
    assert_eq!(a.as_str().len(), 38);
    assert!(a.as_str().starts_with("files/"));
}

#[test]
fn settings_pins() {
    let (settings, unrecognized) = {
        let text = "pins = [\"apps/x\", 3, \"file:~/a\"]\n";
        (
            Settings::parse(text).unwrap(),
            tomakast_core::settings_schema::unrecognized(&text.parse().unwrap()),
        )
    };
    assert_eq!(settings.pins, ["apps/x", "file:~/a"]);
    assert!(unrecognized.iter().all(|u| u.path != ["pins"]));
}

#[test]
fn launcher_pin_keys() {
    let defaults = Settings::parse("").unwrap().launcher;
    assert!(defaults.pins_on_home);
    assert_eq!(defaults.pins_layout, PinsLayout::List);
    let grid = Settings::parse("[launcher]\npins_layout = \"grid\"\n").unwrap();
    assert_eq!(grid.launcher.pins_layout, PinsLayout::Grid);
}

/// A core writing `config`, and the config file's path.
fn core_over(config: &str) -> (Core, std::path::PathBuf, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = std::fs::canonicalize(dir.path())
        .unwrap()
        .join("config.toml");
    std::fs::write(&path, config).unwrap();
    let mut core = Core::new(
        Store::open_in_memory().unwrap(),
        RankWeights::default(),
        LocalNow::from_unix_with_offset(1_700_000_000, 0),
    )
    .unwrap();
    core.set_config_file(path.clone());
    (core, path, dir)
}

fn pins_of(path: &Path) -> Vec<String> {
    Settings::parse(&std::fs::read_to_string(path).unwrap())
        .unwrap()
        .pins
}

#[test]
fn pin_appends_and_dedupes() {
    let (mut core, path, dir) = core_over("");
    let file = format!("file:{}/x", dir.path().canonicalize().unwrap().display());
    for entry in ["apps/a", &file, &file] {
        core.edit_pins(PinEdit::Pin(entry.into())).unwrap();
    }
    assert_eq!(pins_of(&path), ["apps/a", file.as_str()]);
    assert_eq!(core.pins().len(), 2);
    assert_eq!(core.pin_position(&ItemId::new("apps", "a")), Some(0));
}

/// A path with a space, a quote, a backslash, Cyrillic and an emoji is written so the file
/// reads it back as the same item.
#[test]
fn pin_writes_any_path_the_file_reads_back() {
    let (mut core, path, dir) = core_over("");
    let file = dir
        .path()
        .canonicalize()
        .unwrap()
        .join("a \"q\\ файл 📌.pdf");
    let entry = PinEntry::File(file);
    let home = std::env::home_dir().unwrap_or_default();
    core.edit_pins(PinEdit::Pin(entry.to_config(&home)))
        .unwrap();
    let written = pins_of(&path);
    assert_eq!(written.len(), 1);
    let read = PinEntry::parse(&written[0], &home).expect("a pin");
    assert_eq!(read.item_id(), entry.item_id());
}

#[test]
fn pinned_lists_one_pin_per_item() {
    let home = std::env::home_dir().expect("a home folder");
    let (mut core, _path, _dir) = core_over("");
    core.set_pins(vec![
        format!("file:{}/a.pdf", home.canonicalize().unwrap().display()),
        "file:~/a.pdf".into(),
        "apps/x".into(),
    ]);
    let ids: Vec<ItemId> = core.pinned().map(|(_, id)| id.clone()).collect();
    assert_eq!(
        ids,
        [file_item_id(&home.join("a.pdf")), ItemId::new("apps", "x")]
    );
}

#[test]
fn unpin_removes_every_spelling_and_hotkey() {
    let home = std::env::home_dir().expect("a home folder");
    let id = file_item_id(&home.join("a.pdf"));
    for spelling in [
        format!("file:{}/a.pdf", home.display()),
        "file:~/a.pdf".into(),
    ] {
        let (mut core, path, _dir) = core_over(&format!(
            "pins = [\"file:{}/a.pdf\", \"apps/keep\", \"file:~/a.pdf\"]\n\n[hotkeys]\n\"alt+1\" = \"{}\"\n\"alt+2\" = \"apps/keep\"\n",
            home.display(),
            id.as_str(),
        ));
        core.edit_pins(PinEdit::Unpin(spelling.clone())).unwrap();
        assert_eq!(pins_of(&path), ["apps/keep"], "{spelling}");
        let settings = Settings::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let bound: Vec<&str> = settings.hotkeys.iter().map(|(_, i)| i.as_str()).collect();
        assert_eq!(bound, ["apps/keep"], "{spelling}");
    }
}

#[test]
fn move_files_scope_skips_items() {
    let start = "pins = [\"file:/a\", \"apps/x\", \"file:/b\"]\n";
    for (entry, scope, up, want) in [
        (
            "file:/b",
            PinScope::Files,
            true,
            ["file:/b", "apps/x", "file:/a"],
        ),
        (
            "file:/a",
            PinScope::Files,
            false,
            ["file:/b", "apps/x", "file:/a"],
        ),
        (
            "file:/b",
            PinScope::All,
            true,
            ["file:/a", "file:/b", "apps/x"],
        ),
        (
            "file:/b",
            PinScope::Files,
            false,
            ["file:/a", "apps/x", "file:/b"],
        ),
    ] {
        let (mut core, path, _dir) = core_over(start);
        let edit = PinEdit::Move {
            entry: entry.into(),
            up,
            scope,
        };
        core.edit_pins(edit).unwrap();
        assert_eq!(pins_of(&path), want, "{entry} {scope:?} up={up}");
    }
}

/// Another spelling of the moved item is not a neighbour: the item moves past the next one.
#[test]
fn move_steps_over_another_spelling_of_the_item() {
    let home = std::env::home_dir().expect("a home folder");
    let full = format!("file:{}/a.pdf", home.canonicalize().unwrap().display());
    let a = file_item_id(&home.join("a.pdf"));
    for (scope, list, want) in [
        (
            PinScope::All,
            vec![full.clone(), "file:~/a.pdf".into(), "apps/x".into()],
            vec![ItemId::new("apps", "x"), a.clone()],
        ),
        (
            PinScope::Files,
            vec![
                full.clone(),
                "file:~/a.pdf".into(),
                "apps/x".into(),
                "file:/b".into(),
            ],
            vec![
                file_item_id(Path::new("/b")),
                ItemId::new("apps", "x"),
                a.clone(),
            ],
        ),
    ] {
        let quoted: Vec<String> = list.iter().map(|e| format!("{e:?}")).collect();
        let (mut core, _path, _dir) = core_over(&format!("pins = [{}]\n", quoted.join(", ")));
        core.edit_pins(PinEdit::Move {
            entry: "file:~/a.pdf".into(),
            up: false,
            scope,
        })
        .unwrap();
        let ids: Vec<ItemId> = core.pinned().map(|(_, id)| id.clone()).collect();
        assert_eq!(ids, want, "{scope:?}");
    }
}

#[test]
fn broken_config_writes_nothing() {
    let broken = "pins = [\n[oops";
    let (mut core, path, _dir) = core_over(broken);
    let err = core.edit_pins(PinEdit::Pin("apps/a".into())).unwrap_err();
    assert!(matches!(err, PinWriteError::Broken(_)));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
}

fn pins_a() -> anyhow::Result<Vec<Effect>> {
    Ok(vec![Effect::Pin(PinEdit::Pin("apps/a".into()))])
}

/// Runs the action of a module that replies `Effect::Pin`, and returns the effects the UI gets
/// and whether the items changed.
fn run_pin_reply(core: &mut Core) -> (Vec<Effect>, bool) {
    core.register(Box::new(FakeModule::new(
        vec![Item {
            id: ItemId::new("fake", "a"),
            title: "A".into(),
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
        }],
        pins_a,
    )));
    core.start_modules();
    let now = LocalNow::from_unix_with_offset(1_700_000_000, 0);
    let ev = wait_event(&core.events());
    core.apply(ev, now);
    core.request_action(&ItemId::new("fake", "a"), "run", "")
        .unwrap();
    let ev = wait_event(&core.events());
    match core.apply(ev, now) {
        CoreUpdate::ActionDone {
            effects,
            items_changed,
            ..
        } => (effects, items_changed),
        _ => panic!("not an action reply"),
    }
}

#[test]
fn pin_effect_writes_or_toasts_the_error() {
    let (mut core, path, _dir) = core_over("");
    let (effects, items_changed) = run_pin_reply(&mut core);
    assert!(!effects.iter().any(|e| matches!(e, Effect::Pin(_))));
    assert_eq!(pins_of(&path), ["apps/a"]);
    // The pins rank the root list: it is searched again.
    assert!(items_changed);

    let mut bare = Core::new(
        Store::open_in_memory().unwrap(),
        RankWeights::default(),
        LocalNow::from_unix_with_offset(1_700_000_000, 0),
    )
    .unwrap();
    let (effects, items_changed) = run_pin_reply(&mut bare);
    assert!(!items_changed);
    assert!(matches!(
        &effects[..],
        [Effect::Toast(t)] if t.kind == ToastKind::Error
    ));
}
