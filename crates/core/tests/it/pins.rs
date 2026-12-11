use std::path::{Path, PathBuf};

use tomakast_core::{ItemId, PinEntry, PinsLayout, Settings, file_item_id};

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

// Links are followed on macOS only (see `resolve_path`).
#[cfg(target_os = "macos")]
#[test]
fn file_id_follows_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    let real = dir.join("real");
    std::fs::create_dir(&real).unwrap();
    let real_a = real.join("a.txt");
    std::fs::write(&real_a, "x").unwrap();
    let link = dir.join("link");
    std::os::unix::fs::symlink(&real_a, &link).unwrap();
    assert_eq!(PinEntry::File(link).item_id(), file_item_id(&real_a));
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
