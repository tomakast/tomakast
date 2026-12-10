//! The catalog built from the plugins folder alone.

use std::path::PathBuf;

use tomakast_core::PluginState;
use tomakast_plugin_host::list_catalog;

const WEATHER: &str = include_str!("../../../../plugins/weather/plugin.toml");

#[test]
fn lists_plugins_as_not_running() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("weather");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("plugin.toml"), WEATHER).unwrap();
    std::fs::write(dir.join("plugin.wasm"), b"\0asm").unwrap();
    let catalog = list_catalog(root.path(), "no database");
    assert_eq!(catalog.unavailable, None);
    let [plugin] = catalog.plugins.as_slice() else {
        panic!("one plugin expected: {:?}", catalog.plugins);
    };
    assert_eq!(plugin.id, "weather");
    assert_eq!(plugin.state, PluginState::NotRunning("no database".into()));
}

/// A plugins folder that is not there lists nothing and is not unavailable; one that cannot
/// be listed lists nothing and says why.
#[test]
fn a_missing_or_unlistable_folder_lists_nothing() {
    let root = tempfile::tempdir().unwrap();
    // (case, folder, the start of the reason it is unavailable)
    let mut cases: Vec<(&str, PathBuf, Option<&str>)> =
        vec![("missing", root.path().join("nope"), None)];
    #[cfg(unix)]
    cases.push((
        "unlistable",
        root.path().join("plugins"),
        Some("cannot list "),
    ));
    for (case, dir, unavailable) in cases {
        let catalog = match unavailable {
            None => list_catalog(&dir, "x"),
            Some(_) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::create_dir(&dir).unwrap();
                    let mode = |m| std::fs::Permissions::from_mode(m);
                    std::fs::set_permissions(&dir, mode(0o000)).unwrap();
                    let catalog = list_catalog(&dir, "x");
                    let root_reads_it = std::fs::read_dir(&dir).is_ok();
                    std::fs::set_permissions(&dir, mode(0o755)).unwrap();
                    if root_reads_it && catalog.unavailable.is_none() {
                        continue; // running as root: permissions do not apply
                    }
                    catalog
                }
                #[cfg(not(unix))]
                unreachable!()
            }
        };
        assert!(catalog.plugins.is_empty(), "{case}");
        match unavailable {
            None => assert_eq!(catalog.unavailable, None, "{case}"),
            Some(start) => {
                let reason = catalog.unavailable.expect(case);
                assert!(reason.starts_with(start), "{case}: {reason}");
            }
        }
    }
}
