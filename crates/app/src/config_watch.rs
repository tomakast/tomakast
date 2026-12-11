//! Watching `config.toml` for the daemon's hotkeys, independent of the plugin manager (whose
//! watcher does not run when plugins cannot load).

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Context as _;
use notify::{EventKind, RecursiveMode, Watcher as _};

/// How long the file must be quiet before `on_change` runs: editors write in bursts.
const QUIET: Duration = Duration::from_millis(300);

/// Watches `path`; dropping it stops.
pub(crate) struct ConfigWatch {
    _watcher: notify::RecommendedWatcher,
}

/// Calls `on_change` (on a thread of its own) once a change of `path` has been quiet for
/// [`QUIET`]. Watches the file's directory, not the file: editors replace the file.
pub(crate) fn watch_config(
    path: &Path,
    on_change: impl Fn() + Send + 'static,
) -> anyhow::Result<ConfigWatch> {
    watch_config_quiet(path, QUIET, on_change)
}

/// [`watch_config`] with `quiet` in place of [`QUIET`].
fn watch_config_quiet(
    path: &Path,
    quiet: Duration,
    on_change: impl Fn() + Send + 'static,
) -> anyhow::Result<ConfigWatch> {
    // The file itself, and the file a symlink points to (dotfiles managers link it): edits
    // and our own writes land on the target, in its directory.
    let mut watched: Vec<PathBuf> = vec![path.to_path_buf()];
    if let Ok(target) = std::fs::canonicalize(path)
        && target != path
    {
        watched.push(target);
    }
    let names: Vec<(PathBuf, std::ffi::OsString)> = watched
        .iter()
        .filter_map(|p| {
            let dir = p
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Some((dir.to_path_buf(), p.file_name()?.to_os_string()))
        })
        .collect();
    let wanted: Vec<std::ffi::OsString> = names.iter().map(|(_, name)| name.clone()).collect();
    let (tx, rx) = mpsc::channel::<()>();
    let mut watcher = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
        if ev.is_ok_and(|ev| concerns(&ev, &wanted)) {
            let _ = tx.send(());
        }
    })
    .context("starting the config watcher")?;
    let mut dirs: Vec<&PathBuf> = names.iter().map(|(dir, _)| dir).collect();
    dirs.dedup();
    for dir in dirs {
        watcher
            .watch(dir, RecursiveMode::NonRecursive)
            .with_context(|| format!("watching {}", dir.display()))?;
    }
    std::thread::Builder::new()
        .name("tomakast-config-watch".into())
        .spawn(move || debounce(&rx, quiet, on_change))
        .context("starting the config watch thread")?;
    Ok(ConfigWatch { _watcher: watcher })
}

/// Whether `ev` changes a file named one of `names` (reads do not).
fn concerns(ev: &notify::Event, names: &[std::ffi::OsString]) -> bool {
    !matches!(ev.kind, EventKind::Access(_))
        && ev.paths.iter().any(|p: &PathBuf| {
            names
                .iter()
                .any(|name| p.file_name() == Some(name.as_os_str()))
        })
}

/// Calls `on_change` once for each burst of changes on `rx`, after `quiet` with none, until
/// `rx` closes.
fn debounce(rx: &mpsc::Receiver<()>, quiet: Duration, on_change: impl Fn()) {
    while rx.recv().is_ok() {
        // Wait out the burst.
        while rx.recv_timeout(quiet).is_ok() {}
        on_change();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    #[test]
    fn config_watch_fires_once_per_burst() {
        let (tx, rx) = mpsc::channel();
        for _ in 0..3 {
            tx.send(()).unwrap();
        }
        drop(tx);
        let calls = Cell::new(0);
        debounce(&rx, QUIET, || calls.set(calls.get() + 1));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn config_watch_ignores_other_files() {
        use notify::event::{AccessKind, CreateKind, ModifyKind};
        let names = ["config.toml".into()];
        let event =
            |kind, file: &str| notify::Event::new(kind).add_path(PathBuf::from("/d").join(file));
        let write = EventKind::Modify(ModifyKind::Any);
        assert!(concerns(&event(write, "config.toml"), &names));
        assert!(concerns(
            &event(EventKind::Create(CreateKind::File), "config.toml"),
            &names
        ));
        assert!(!concerns(&event(write, "tomakast.db"), &names));
        assert!(!concerns(
            &event(EventKind::Access(AccessKind::Any), "config.toml"),
            &names
        ));
    }

    #[cfg(unix)]
    #[test]
    fn config_watch_follows_a_symlink_to_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let dotfiles = tempfile::tempdir().unwrap();
        let target = dotfiles.path().join("tomakast.toml");
        std::fs::write(&target, "# 0\n").unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let (tx, rx) = mpsc::channel();
        let _watch = watch_config_quiet(&link, Duration::from_millis(10), move || {
            let _ = tx.send(());
        })
        .unwrap();
        std::fs::write(&target, "# 1\n").unwrap();
        rx.recv_timeout(Duration::from_secs(10))
            .expect("a write to the link's target is seen");
    }
}
