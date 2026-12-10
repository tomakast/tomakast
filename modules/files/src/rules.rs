//! What the index covers: the roots and what is skipped by name or by path. Gitignore files
//! are the walker's business (see `index`), not this module's.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use globset::{Glob, GlobSet, GlobSetBuilder};
use tomakast_core::FilesSettings;

use crate::icloud::CloudRoot;

/// Folders skipped wherever they are.
const BUILTIN_DIR_NAMES: &[&str] = &["node_modules", "target", "__pycache__", ".venv", "venv"];

/// The `[files]` settings the rules are built from. A module-local mirror of the settings
/// table; the settings layer maps onto it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage {
    pub roots: Vec<String>,
    pub exclude: Vec<String>,
    pub hidden: bool,
    /// Inside repositories, honour `.gitignore`, `.git/info/exclude` and (with
    /// `global_ignore`) the global gitignore.
    pub gitignore: bool,
    /// Honour the user's global gitignore (on in production; tests turn it off so they do
    /// not depend on the machine's git config).
    pub global_ignore: bool,
    /// The iCloud folders walked as roots of their own, though under `~/Library`; none off
    /// macOS.
    pub cloud: Vec<CloudRoot>,
}

impl Default for Coverage {
    fn default() -> Self {
        Coverage {
            roots: vec!["~".to_string()],
            exclude: Vec::new(),
            hidden: false,
            gitignore: true,
            global_ignore: true,
            cloud: Vec::new(),
        }
    }
}

/// Expanded roots, absolute excluded prefixes, the name globs and the hidden switch. On macOS
/// every path is resolved (symbolic links followed), as FSEvents reports them.
#[derive(Clone, Debug)]
pub struct Rules {
    roots: Vec<PathBuf>,
    /// The iCloud roots, their paths resolved.
    cloud: Vec<CloudRoot>,
    /// The system folders skipped (`~/Library`), except for what lies in a root inside one
    /// ([`open_system`](Self::open_system)).
    system: Vec<PathBuf>,
    /// The roots inside a system folder, walked all the same: the iCloud ones, and any the
    /// user gave (`~/Library/Mobile Documents/com~apple~CloudDocs/Work`).
    open_system: Vec<PathBuf>,
    /// The `exclude` paths, skipped everywhere.
    prefixes: Vec<PathBuf>,
    names: GlobSet,
    hidden: bool,
    gitignore: bool,
    global_ignore: bool,
    /// The last folder asked whether it is a package, and the answer: its entries come one
    /// after another, and the system's test is slow next to a name check. A "no" is kept only
    /// for a folder that exists (one gone may come back as a package).
    last_package: Arc<Mutex<Option<(PathBuf, bool)>>>,
}

impl Rules {
    pub fn new(c: &Coverage, home: &Path) -> Rules {
        let mut roots: Vec<PathBuf> = c.roots.iter().map(|r| resolve(expand(r, home))).collect();
        let cloud: Vec<CloudRoot> = c
            .cloud
            .iter()
            .map(|root| CloudRoot {
                path: resolve(root.path.clone()),
                shown: root.shown.clone(),
            })
            .collect();
        // iCloud Drive is a root as written too: walked once.
        for root in &cloud {
            if !roots.contains(&root.path) {
                roots.push(root.path.clone());
            }
        }
        let mut system = Vec::new();
        if cfg!(target_os = "macos") {
            system.push(resolve(home.join("Library")));
        }
        if cfg!(windows) {
            system.push(resolve(home.join("AppData")));
        }
        let open_system = roots
            .iter()
            .filter(|root| system.iter().any(|folder| root.starts_with(folder)))
            .cloned()
            .collect();
        let mut prefixes = Vec::new();
        let mut globs = GlobSetBuilder::new();
        for entry in &c.exclude {
            if FilesSettings::is_path_entry(entry) {
                prefixes.push(resolve(expand(entry, home)));
            } else {
                match Glob::new(entry) {
                    Ok(g) => {
                        globs.add(g);
                    }
                    Err(e) => tracing::warn!("files: bad exclude pattern {entry:?}: {e}"),
                }
            }
        }
        let names = globs.build().unwrap_or_else(|_| GlobSet::empty());
        Rules {
            roots,
            cloud,
            system,
            open_system,
            prefixes,
            names,
            hidden: c.hidden,
            gitignore: c.gitignore,
            global_ignore: c.global_ignore,
            last_package: Arc::default(),
        }
    }

    /// The rules of a walk of `folder` alone (a folder chosen to search in): it is the one
    /// root, and what leaves the folder itself out (an `exclude` path or a system folder
    /// above it) does not apply. Everything else applies below it as in the index.
    pub fn for_folder(&self, folder: &Path) -> Rules {
        let mut open_system: Vec<PathBuf> = self
            .open_system
            .iter()
            .filter(|root| root.starts_with(folder))
            .cloned()
            .collect();
        if self.system.iter().any(|s| folder.starts_with(s)) {
            open_system.push(folder.to_path_buf());
        }
        Rules {
            roots: vec![folder.to_path_buf()],
            cloud: Vec::new(),
            open_system,
            prefixes: self
                .prefixes
                .iter()
                .filter(|p| !folder.starts_with(p))
                .cloned()
                .collect(),
            last_package: Arc::default(),
            ..self.clone()
        }
    }

    /// The roots, the iCloud ones last.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// What an iCloud root is shown and matched as (`iCloud Drive`, `Obsidian`) instead of
    /// its folder's name; `None` for any other path.
    pub fn root_title(&self, root: &Path) -> Option<&str> {
        let cloud = self.cloud.iter().find(|c| c.path == root)?;
        cloud.shown.rsplit(" › ").next()
    }

    /// The iCloud roots, their paths resolved as the index holds them.
    pub fn cloud(&self) -> &[CloudRoot] {
        &self.cloud
    }

    /// Whether dot entries are indexed.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// Whether `.gitignore` files and `.git/info/exclude` apply inside repositories.
    pub fn gitignore(&self) -> bool {
        self.gitignore
    }

    /// Whether the user's global gitignore applies (only with [`gitignore`](Self::gitignore)).
    pub fn global_ignore(&self) -> bool {
        self.gitignore && self.global_ignore
    }

    /// Name-level and prefix-level exclusion (built-in names, `exclude` globs and paths,
    /// hidden when !hidden, `~/Library` outside the roots inside it), and the contents of a
    /// package (macOS). Gitignore is applied by the walker, not here.
    pub fn excludes(&self, path: &Path, is_dir: bool) -> bool {
        if self.prefixes.iter().any(|p| path.starts_with(p)) {
            return true;
        }
        if self.system.iter().any(|p| path.starts_with(p))
            && !self.open_system.iter().any(|root| path.starts_with(root))
        {
            return true;
        }
        let Some(name) = path.file_name() else {
            return false;
        };
        if !self.hidden && is_dot(name) {
            return true;
        }
        if is_dir && BUILTIN_DIR_NAMES.iter().any(|b| name == OsStr::new(b)) {
            return true;
        }
        if self.names.is_match(Path::new(name)) {
            return true;
        }
        path.parent().is_some_and(|folder| self.in_package(folder))
    }

    /// [`is_package`], the last answer remembered.
    fn in_package(&self, folder: &Path) -> bool {
        // Packages are a macOS notion: no lock, no stat elsewhere.
        if !cfg!(target_os = "macos") {
            return false;
        }
        // Most folders are let through here, before any lock.
        if folder.extension().is_none() {
            return false;
        }
        let mut last = self
            .last_package
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((known, answer)) = last.as_ref()
            && known == folder
        {
            return *answer;
        }
        let answer = is_package(folder);
        if answer || folder.is_dir() {
            *last = Some((folder.to_path_buf(), answer));
        }
        answer
    }
}

/// Whether `path` is a folder macOS shows as one file (an app, an `.rtfd` or `.pages`
/// document): the system's own test, for a name with an extension only (a folder marked as a
/// package by its Finder flag alone is not one here). Never on other systems.
pub(crate) fn is_package(path: &Path) -> bool {
    path.extension().is_some() && tomakast_platform::package::is_package(path)
}

fn is_dot(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

/// On macOS, the path with its symbolic links followed, as given when that fails (it does not
/// exist). Elsewhere as given: on Linux a home reached through a link (`/home` →
/// `/var/home`) must keep the paths other programs use (recent files, shared thumbnails).
pub(crate) fn resolve(path: PathBuf) -> PathBuf {
    if !cfg!(target_os = "macos") {
        return path;
    }
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// A `[files]` entry with `~` read as `home`.
pub(crate) fn expand(entry: &str, home: &Path) -> PathBuf {
    if entry == "~" {
        return home.to_path_buf();
    }
    match entry.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(entry),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(exclude: &[&str], hidden: bool) -> Rules {
        let c = Coverage {
            roots: vec!["~".into(), "~/docs".into(), "/data".into()],
            exclude: exclude.iter().map(|s| s.to_string()).collect(),
            hidden,
            gitignore: true,
            global_ignore: false,
            cloud: Vec::new(),
        };
        Rules::new(&c, Path::new("/home/u"))
    }

    #[test]
    fn for_folder_lets_the_chosen_folder_in() {
        let r = rules(&["*.log", "~/archive", "~/docs/old"], false);
        let chosen = r.for_folder(Path::new("/home/u/archive/2020"));
        assert_eq!(chosen.roots(), [PathBuf::from("/home/u/archive/2020")]);
        assert!(!chosen.excludes(Path::new("/home/u/archive/2020/a.pdf"), false));
        // The rest of the rules still apply below it.
        assert!(chosen.excludes(Path::new("/home/u/archive/2020/run.log"), false));
        assert!(chosen.excludes(Path::new("/home/u/archive/2020/.git"), true));
        assert!(chosen.excludes(Path::new("/home/u/archive/2020/target"), true));
        // An exclusion inside the folder chosen still applies.
        let docs = r.for_folder(Path::new("/home/u/docs"));
        assert!(docs.excludes(Path::new("/home/u/docs/old/x"), false));
        assert!(!docs.excludes(Path::new("/home/u/docs/new/x"), false));
        if cfg!(target_os = "macos") {
            let lib = r.for_folder(Path::new("/home/u/Library/Fonts"));
            assert!(!lib.excludes(Path::new("/home/u/Library/Fonts/a.ttf"), false));
        }
    }

    #[test]
    fn roots_are_expanded() {
        let r = rules(&[], false);
        let roots: Vec<_> = r.roots().iter().map(|p| p.to_str().unwrap()).collect();
        assert_eq!(roots, ["/home/u", "/home/u/docs", "/data"]);
    }

    #[test]
    fn builtin_names_hidden_globs_and_prefixes() {
        let r = rules(&["*.iso", "~/games", "/mnt/x"], false);
        assert!(r.excludes(Path::new("/home/u/node_modules"), true));
        assert!(!r.excludes(Path::new("/home/u/node_modules"), false));
        assert!(r.excludes(Path::new("/home/u/p/target"), true));
        assert!(r.excludes(Path::new("/home/u/.cache"), true));
        assert!(r.excludes(Path::new("/home/u/disk.iso"), false));
        assert!(r.excludes(Path::new("/home/u/games"), true));
        assert!(r.excludes(Path::new("/home/u/games/doom/x.wad"), false));
        assert!(r.excludes(Path::new("/mnt/x/a"), false));
        assert!(!r.excludes(Path::new("/home/u/gamesx"), true));
        assert!(!r.excludes(Path::new("/home/u/a.txt"), false));
        assert!(!rules(&[], true).excludes(Path::new("/home/u/.cache"), true));
    }

    fn icloud_drive() -> CloudRoot {
        CloudRoot {
            path: PathBuf::from("/Users/u/Library/Mobile Documents/com~apple~CloudDocs"),
            shown: "iCloud Drive".into(),
        }
    }

    fn with_cloud(exclude: &[&str], cloud: Vec<CloudRoot>) -> Rules {
        let c = Coverage {
            exclude: exclude.iter().map(|s| s.to_string()).collect(),
            global_ignore: false,
            cloud,
            ..Coverage::default()
        };
        Rules::new(&c, Path::new("/Users/u"))
    }

    #[test]
    fn icloud_drive_written_as_a_root_is_walked_once() {
        let c = Coverage {
            roots: vec![
                "~".into(),
                "~/Library/Mobile Documents/com~apple~CloudDocs".into(),
            ],
            global_ignore: false,
            cloud: vec![icloud_drive()],
            ..Coverage::default()
        };
        let r = Rules::new(&c, Path::new("/Users/u"));
        assert_eq!(r.roots(), [PathBuf::from("/Users/u"), icloud_drive().path]);
        assert_eq!(r.root_title(&icloud_drive().path), Some("iCloud Drive"));
    }

    #[test]
    fn cloud_roots_follow_the_roots() {
        let r = with_cloud(&[], vec![icloud_drive()]);
        assert_eq!(r.roots(), [PathBuf::from("/Users/u"), icloud_drive().path]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cloud_root_under_library_is_walked() {
        let r = with_cloud(&[], vec![icloud_drive()]);
        let drive = icloud_drive().path;
        assert!(!r.excludes(&drive.join("Notes"), true));
        assert!(!r.excludes(&drive.join("Notes/a.txt"), false));
        assert!(r.excludes(Path::new("/Users/u/Library/Caches/x"), false));
        assert!(r.excludes(Path::new("/Users/u/Library/Mobile Documents/other"), true));
        // Without the cloud root, iCloud is part of Library like the rest.
        assert!(with_cloud(&[], Vec::new()).excludes(&drive.join("Notes"), true));
    }

    /// A root of the user's under `~/Library` is walked, as an iCloud root is, even with
    /// the iCloud switch off; the rest of Library is not.
    #[cfg(target_os = "macos")]
    #[test]
    fn user_root_under_library_is_walked() {
        let work = icloud_drive().path.join("Work");
        let c = Coverage {
            roots: vec!["~".into(), work.to_str().unwrap().into()],
            global_ignore: false,
            ..Coverage::default()
        };
        let r = Rules::new(&c, Path::new("/Users/u"));
        assert!(!r.excludes(&work.join("Notes"), true));
        assert!(!r.excludes(&work.join("Notes/a.txt"), false));
        assert!(r.excludes(&icloud_drive().path.join("Other"), true));
        assert!(r.excludes(Path::new("/Users/u/Library/Caches/x"), false));
        // Its exclusions still apply.
        assert!(r.excludes(&work.join("p/node_modules"), true));
    }

    #[test]
    fn user_exclude_applies_inside_cloud() {
        let drive = icloud_drive().path;
        let skip = drive.join("Archive");
        let r = with_cloud(&[skip.to_str().unwrap(), "*.iso"], vec![icloud_drive()]);
        assert!(r.excludes(&skip.join("old.txt"), false));
        assert!(r.excludes(&drive.join("disk.iso"), false));
        assert!(r.excludes(&drive.join(".hidden"), false));
        assert!(r.excludes(&drive.join("p/node_modules"), true));
        assert!(!r.excludes(&drive.join("a.txt"), false));
    }

    #[test]
    fn cloud_root_titles_are_the_last_part_of_their_shown_name() {
        let obsidian = CloudRoot {
            path: PathBuf::from("/Users/u/Library/Mobile Documents/iCloud~md~obsidian/Documents"),
            shown: "iCloud Drive › Obsidian".into(),
        };
        let r = with_cloud(&[], vec![icloud_drive(), obsidian.clone()]);
        assert_eq!(r.root_title(&icloud_drive().path), Some("iCloud Drive"));
        assert_eq!(r.root_title(&obsidian.path), Some("Obsidian"));
        assert_eq!(r.root_title(Path::new("/Users/u")), None);
    }

    #[test]
    fn roots_are_resolved() {
        let tmp = crate::tempdir();
        let real = tmp.path().join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = tmp.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        #[cfg(not(unix))]
        std::fs::create_dir_all(&link).unwrap();
        let c = Coverage {
            roots: vec![link.to_str().unwrap().into(), "/no/such/root".into()],
            ..Coverage::default()
        };
        let r = Rules::new(&c, tmp.path());
        // Resolved on macOS only; elsewhere kept as written.
        let resolved = if cfg!(target_os = "macos") {
            real
        } else {
            link
        };
        assert_eq!(r.roots(), [resolved, PathBuf::from("/no/such/root")]);
    }

    #[test]
    fn package_children_are_excluded_package_is_not() {
        let tmp = crate::tempdir();
        for dir in [
            "Foo.app/Contents",
            "Bar.APP/x",
            "Notes.rtfd",
            "v1.2/sub",
            "plain/sub",
        ] {
            std::fs::create_dir_all(tmp.path().join(dir)).unwrap();
        }
        let c = Coverage {
            roots: vec![tmp.path().to_str().unwrap().into()],
            ..Coverage::default()
        };
        let r = Rules::new(&c, Path::new("/nonexistent-home"));
        let at = |rel: &str| tmp.path().join(rel);
        let macos = cfg!(target_os = "macos");
        assert!(!r.excludes(&at("Foo.app"), true));
        assert_eq!(r.excludes(&at("Foo.app/Contents"), true), macos);
        assert_eq!(r.excludes(&at("Bar.APP/x"), true), macos);
        assert_eq!(r.excludes(&at("Notes.rtfd/TXT.rtf"), false), macos);
        assert!(!r.excludes(&at("v1.2/sub"), true));
        assert!(!r.excludes(&at("plain/sub"), true));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_package_that_comes_back_is_one_again() {
        let tmp = crate::tempdir();
        let c = Coverage {
            roots: vec![tmp.path().to_str().unwrap().into()],
            ..Coverage::default()
        };
        let r = Rules::new(&c, Path::new("/nonexistent-home"));
        let contents = tmp.path().join("Foo.app/Contents");
        // Asked while it is gone (a watcher event after the trash), then put back.
        assert!(!r.excludes(&contents, true));
        std::fs::create_dir_all(&contents).unwrap();
        assert!(r.excludes(&contents, true));
    }
}
