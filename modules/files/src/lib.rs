//! File search: the walked index of the covered folders, its root answers and the actions on
//! a file or folder.
//!
//! The module answers root searches of at least three characters with up to three files and
//! folders (the engine ranks them with usage, like every item), and publishes the "Search
//! Files" command. The index lives on its own thread (`live`); a search reads it under a
//! short lock and never waits for a walk.

mod cloud;
mod filter;
pub mod icloud;
pub mod index;
pub mod kinds;
pub mod live;
pub mod mime;
pub mod names;
#[cfg(target_os = "linux")]
pub mod open_with;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod preview;
pub mod recent;
#[cfg(target_os = "linux")]
mod render;
pub mod rules;
pub mod screen;
pub mod search;
pub mod state;
pub mod thumbs;

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tomakast_core::{
    Action, Effect, FieldValue, Icon, Item, ItemId, ItemKind, ListRow, Module, ModuleContext,
    PIN_ACTION, PIN_DOWN_ACTION, PIN_UP_ACTION, PREVIEW_ACTION, PinEdit, PinEntry, PinScope,
    QueryReading, SearchAnswer, Toast, ToastKind, UNPIN_ACTION, View, ViewEvent, ViewId,
    modified_label, resolve_pin_path, retain_possible_moves,
};

use crate::filter::{Admit, Clock, DateField, Filters, SortKey, Where};
use crate::index::{EntryView, FileIndex, Meta};
use crate::kinds::{FileKind, kind_of_name};
use crate::live::{Live, Options};
use crate::mime::MimeDb;
pub use crate::names::PROVIDER;
use crate::names::{Places, display_name, item_id, slashed};
use crate::recent::Recent;
use crate::screen::{Choice, Shown, WhereChoices};
use crate::search::{Scope, Signals, is_blank, search, strict_keeps};
use crate::state::{Layout, State};

/// Root answers only for queries of at least this many characters.
const ROOT_MIN_CHARS: usize = 3;
/// At most this many files and folders in the root list.
const ROOT_LIMIT: usize = 3;
/// The last this many items handed out keep their path, for their actions.
const REMEMBERED: usize = 2000;
/// The local part of the "Search Files" command's id.
const COMMAND: &str = "search";
/// The local part of the root list's "Search Files for …" fallback: shown above the files
/// when nothing else matches, it opens the screen with the query typed.
const MORE: &str = "more";
/// The saved index, in the data folder: read back at start, so files are found at once.
const INDEX_FILE: &str = "index.bin";
/// The folder of `data_dir` the system's file icons are rendered into (macOS).
const ICONS_DIR: &str = "icons";
/// The folder of `data_dir` the preview's image renditions are kept in (Linux, and macOS with
/// the built-in preview).
const PREVIEWS_DIR: &str = "previews";
/// The wake-up token of a screen refresh (the first walk ended, thumbnails were made).
const REFRESH: u64 = 1;
/// The wake-up token of a republish of the pins: the config file was read, a watcher batch
/// touched a pinned path or its folder, or a walk is in.
const PINS: u64 = 2;
/// Toggles Pin and Unpin on the selected file or folder.
const PIN_KEY: &str = "mod+shift+p";
/// A folder walk asks for a screen refresh at most this often while it goes on.
const WALK_REFRESH_EVERY: Duration = Duration::from_millis(150);
/// The screen's title when the folder chosen cannot be read (the footer shows it).
const UNREADABLE: &str = "Can't read this folder";

/// Asks the module's worker for a screen refresh: one wake-up until it is served, however
/// many ask meanwhile.
struct Refresh {
    wake: Box<dyn Fn() + Send + Sync>,
    asked: AtomicBool,
}

impl Refresh {
    fn new(wake: Box<dyn Fn() + Send + Sync>) -> Refresh {
        Refresh {
            wake,
            asked: AtomicBool::new(false),
        }
    }

    /// From any thread.
    fn ask(&self) {
        if !self.asked.swap(true, Ordering::SeqCst) {
            (self.wake)();
        }
    }

    /// On the worker, before the refresh is built: what happens from now on asks again.
    fn served(&self) {
        self.asked.store(false, Ordering::SeqCst);
    }
}

/// Where the module reads and keeps its files.
pub struct FilesConfig {
    pub config_file: PathBuf,
    /// `state.json` lives here.
    pub data_dir: PathBuf,
    /// `~` of roots and subtitles.
    pub home: PathBuf,
    /// `$XDG_CACHE_HOME/thumbnails`; on macOS the module's own, `<data_dir>/thumbnails`.
    pub thumbnail_root: PathBuf,
    /// KDE's `recently-used.xbel` (Linux).
    pub recent_file: Option<PathBuf>,
}

impl FilesConfig {
    /// The user's home folder, `$XDG_CACHE_HOME` (`~/.cache`; not on macOS, where the
    /// thumbnails are under `data_dir`) and, on Linux, `$XDG_DATA_HOME` (`~/.local/share`);
    /// relative XDG paths are ignored, as the XDG spec asks. With no
    /// absolute home folder `home` is empty, and the module starts nothing (see
    /// [`FilesModule`]).
    pub fn from_env(config_file: PathBuf, data_dir: PathBuf) -> FilesConfig {
        let home = std::env::home_dir()
            .filter(|h| h.is_absolute())
            .unwrap_or_default();
        let env_dir = |key: &str| {
            std::env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let thumbnail_root = if cfg!(target_os = "macos") {
            data_dir.join("thumbnails")
        } else {
            env_dir("XDG_CACHE_HOME")
                .unwrap_or_else(|| home.join(".cache"))
                .join("thumbnails")
        };
        let recent_file = cfg!(target_os = "linux").then(|| {
            env_dir("XDG_DATA_HOME")
                .unwrap_or_else(|| home.join(".local/share"))
                .join("recently-used.xbel")
        });
        FilesConfig {
            config_file,
            data_dir,
            home,
            thumbnail_root,
            recent_file,
        }
    }
}

/// Opens and reveals paths; tests record the calls instead.
pub(crate) trait Opener: Send {
    /// Opens `path` with its default application (a folder in the file manager).
    fn open(&self, path: &Path) -> anyhow::Result<()>;
    /// Shows `path` selected in the file manager.
    fn reveal(&self, path: &Path) -> anyhow::Result<()>;
}

/// The desktop's own opener and file manager.
struct SystemOpener;

impl Opener for SystemOpener {
    fn open(&self, path: &Path) -> anyhow::Result<()> {
        tomakast_platform::open::open_path(path)
    }

    fn reveal(&self, path: &Path) -> anyhow::Result<()> {
        reveal::reveal(path)
    }
}

/// Showing a file selected in the file manager, per OS.
mod reveal {
    use std::path::Path;

    /// The `org.freedesktop.FileManager1` service (Dolphin, Nautilus…), else the parent
    /// folder opened.
    #[cfg(target_os = "linux")]
    pub(crate) fn reveal(path: &Path) -> anyhow::Result<()> {
        reveal_with(path, &tomakast_module_apps::DbusFileManager, &mut |dir| {
            tomakast_platform::open::open_path(dir)
        })
    }

    /// `reveal` with the service and the opener of the fallback given.
    #[cfg(target_os = "linux")]
    pub(crate) fn reveal_with(
        path: &Path,
        file_manager: &dyn tomakast_module_apps::FileManager,
        open: &mut dyn FnMut(&Path) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        match file_manager.show_items(&[crate::names::file_uri(path)]) {
            Ok(()) => Ok(()),
            Err(err) => {
                tracing::debug!(%err, "files: FileManager1.ShowItems failed, opening the folder");
                open(path.parent().unwrap_or(Path::new("/")))
            }
        }
    }

    /// `open -R <path>`.
    #[cfg(target_os = "macos")]
    pub(crate) fn reveal(path: &Path) -> anyhow::Result<()> {
        let mut cmd = std::process::Command::new("open");
        cmd.arg("-R").arg(path);
        spawn(cmd, "open")
    }

    /// `explorer /select,"<path>"`: explorer reads the quotes itself, so the argument is
    /// passed as written (Windows paths cannot hold a quote).
    #[cfg(windows)]
    pub(crate) fn reveal(path: &Path) -> anyhow::Result<()> {
        use std::os::windows::process::CommandExt;
        let mut arg = std::ffi::OsString::from("/select,\"");
        arg.push(path.as_os_str());
        arg.push("\"");
        let mut cmd = std::process::Command::new("explorer");
        cmd.raw_arg(arg);
        spawn(cmd, "explorer")
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    pub(crate) fn reveal(path: &Path) -> anyhow::Result<()> {
        let _ = path;
        anyhow::bail!("showing a file in the file manager is not supported on this system")
    }

    /// Runs `cmd` with no stdio, not through a shell, and reaps it on a throwaway thread.
    #[cfg(any(target_os = "macos", windows))]
    fn spawn(mut cmd: std::process::Command, program: &str) -> anyhow::Result<()> {
        use anyhow::Context;
        use std::process::Stdio;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to run {program}"))?;
        let reaper = std::thread::Builder::new()
            .name("files-reap".into())
            .spawn(move || {
                let _ = child.wait();
            });
        if let Err(err) = reaper {
            tracing::warn!(%err, "files: could not start the reaper thread for {program}");
        }
        Ok(())
    }
}

/// The paths of the last `REMEMBERED` items handed out, by id: an action names only the
/// item, and an id cannot be turned back into its path.
#[derive(Default)]
struct Handed {
    /// Id to its path and the stamp of its latest hand-out.
    paths: HashMap<ItemId, (PathBuf, u64)>,
    /// Hand-outs, oldest first; an entry whose stamp is not the id's latest is stale.
    order: VecDeque<(ItemId, u64)>,
    stamp: u64,
}

impl Handed {
    fn remember(&mut self, id: ItemId, path: PathBuf) {
        self.stamp += 1;
        self.paths.insert(id.clone(), (path, self.stamp));
        self.order.push_back((id, self.stamp));
        while self.paths.len() > REMEMBERED {
            let Some((old, stamp)) = self.order.pop_front() else {
                break;
            };
            if self.paths.get(&old).is_some_and(|(_, s)| *s == stamp) {
                self.paths.remove(&old);
            }
        }
        // Ids handed out again and again leave stale entries behind.
        if self.order.len() > 2 * REMEMBERED {
            let paths = &self.paths;
            self.order
                .retain(|(id, stamp)| paths.get(id).is_some_and(|(_, s)| s == stamp));
        }
    }

    fn get(&self, id: &ItemId) -> Option<&Path> {
        self.paths.get(id).map(|(path, _)| path.as_path())
    }
}

/// The `files` module. Without an absolute home folder it indexes nothing, reads and writes
/// no file, answers no root search, and its command says why.
pub struct FilesModule {
    config: FilesConfig,
    opener: Box<dyn Opener>,
    /// Read on the worker when the module starts (`None` until then, unless a test gave one).
    mime: Option<MimeDb>,
    /// The system's file icons (macOS), made on the first icon asked for.
    file_icons: Option<tomakast_platform::file_icons::FileIcons>,
    live: Option<Live>,
    /// `[files] in_root`, as the index thread last read it.
    in_root: Arc<AtomicBool>,
    /// `[files] roots`, as the index thread last read it: the Where menu lists them.
    roots: Arc<Mutex<Vec<String>>>,
    /// `[files] hidden`, as the index thread last read it: the preview lists a folder's dot
    /// entries only when it is on (Linux, and macOS with the built-in preview).
    hidden: Arc<AtomicBool>,
    /// `[files] builtin_preview`, as the index thread last read it: on macOS, the launcher's
    /// own preview rather than Quick Look.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    builtin_preview: Arc<AtomicBool>,
    /// `pins` of the config file, as the index thread last read it.
    pins_read: Arc<Mutex<Vec<String>>>,
    /// The file pins as last published, resolved, in the file's order, one per item.
    pinned: Vec<(ItemId, PathBuf)>,
    /// The pinned paths and their folders: a watcher batch with one of them republishes.
    pin_watch: Arc<Mutex<HashSet<PathBuf>>>,
    /// Asks the worker to publish the pins again.
    pins_changed: Arc<Refresh>,
    /// The module's items as last published: the command, and the file pins that exist.
    published: Vec<Item>,
    /// Replaces the module's items: through the context, once started.
    publish: Box<dyn Fn(Vec<Item>) + Send>,
    handed: Handed,
    /// The screen's layout and the paths opened through the launcher, kept in
    /// `<data_dir>/state.json`.
    state: State,
    recent: Recent,
    /// The "Search Files" screen's field while it is open.
    screen: Option<Screen>,
    /// The query of the latest root answer: the fallback opens the screen with it.
    root_query: String,
    /// A root answer said busy (no index yet): once the index is in, the root list is
    /// asked again.
    answered_busy: bool,
    /// The thumbnail cache, once started.
    thumbs: Option<thumbs::Thumbs>,
    refresh: Arc<Refresh>,
    /// The generation of the folder walk the screen holds now; 0 for none. A walk goes on
    /// only while it is its own.
    walk_generation: Arc<AtomicU64>,
    /// The generation of the last folder walk started.
    walks_started: u64,
    /// Every folder walk takes this lock before each entry (tests hold it to pause them).
    #[cfg(test)]
    walk_gate: Option<Arc<Mutex<()>>>,
    /// Unix seconds now (a test fixes it).
    clock: Box<dyn Fn() -> i64 + Send>,
    /// Local time's offset from UTC at a Unix second, in seconds (a test fixes it).
    utc_offset: fn(i64) -> i32,
    /// Whether the file at a path is not downloaded now, `None` when the disk cannot say
    /// (a test fakes it).
    dataless_at: fn(&Path) -> Option<bool>,
    /// The applications, default and launcher behind Open With….
    #[cfg(target_os = "linux")]
    open_with_backend: Box<dyn open_with::Backend>,
    /// The open "Open With" list: its file, where it came from and its applications.
    #[cfg(target_os = "linux")]
    open_with: Option<open_with::Pending>,
    /// Shrinks images for the preview, made on the first one (a raster helper of its own:
    /// the thumbnails' is busy on their thread).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    preview_decoder: Option<Box<dyn thumbs::Decode>>,
    /// Draws PDFs, videos and pictures the decoder does not read, for the preview.
    #[cfg(target_os = "linux")]
    preview_renderer: render::System,
}

/// What the open "Search Files" screen holds: the typed text, its revision, the filter
/// bar's choices (back to the defaults each time the screen opens) and the walk of the
/// folder chosen under Where when the index does not hold it.
#[derive(Default)]
struct Screen {
    query: String,
    revision: u64,
    filters: Filters,
    walk: Option<FolderWalk>,
}

/// A walk of a folder chosen under Where that the index does not hold: what it finds goes
/// into an index of its own, on a `files-folder` thread, and the screen lists it as it comes.
/// It is never watched. Dropped with the screen or when the scope changes; the thread then
/// stops at its next entry, and the index goes when the thread lets it go.
struct FolderWalk {
    folder: PathBuf,
    /// This walk's number: its thread goes on, and asks for refreshes, only while the
    /// module's current generation is this one.
    generation: u64,
    current: Arc<AtomicU64>,
    shared: Arc<Walking>,
}

impl Drop for FolderWalk {
    fn drop(&mut self) {
        // Only when it is still this walk's: a newer one may be current already.
        let _ =
            self.current
                .compare_exchange(self.generation, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// What a folder walk shares with its thread.
#[derive(Default)]
struct Walking {
    index: Mutex<FileIndex>,
    /// The walk has ended, or could not begin.
    done: AtomicBool,
    /// The folder could not be listed.
    unreadable: AtomicBool,
}

impl FilesModule {
    pub fn new(config: FilesConfig) -> FilesModule {
        FilesModule::with_parts(config, Box::new(SystemOpener), None)
    }

    /// `new` with the opener and the MIME database given.
    pub(crate) fn with_parts(
        mut config: FilesConfig,
        opener: Box<dyn Opener>,
        mime: Option<MimeDb>,
    ) -> FilesModule {
        // The index's paths have their links resolved on macOS (see `rules`), so these are
        // too: `~` in subtitles, and the thumbnail cache left out of the thumbnails.
        for dir in [&mut config.home, &mut config.thumbnail_root] {
            if dir.is_absolute() {
                *dir = rules::resolve(std::mem::take(dir));
            }
        }
        let recent = Recent::new(config.recent_file.clone());
        FilesModule {
            config,
            opener,
            mime,
            file_icons: None,
            live: None,
            in_root: Arc::new(AtomicBool::new(true)),
            roots: Arc::new(Mutex::new(vec!["~".to_string()])),
            hidden: Arc::new(AtomicBool::new(false)),
            builtin_preview: Arc::new(AtomicBool::new(false)),
            pins_read: Arc::new(Mutex::new(Vec::new())),
            pinned: Vec::new(),
            pin_watch: Arc::new(Mutex::new(HashSet::new())),
            pins_changed: Arc::new(Refresh::new(Box::new(|| {}))),
            published: Vec::new(),
            publish: Box::new(|_| {}),
            handed: Handed::default(),
            state: State::default(),
            recent,
            screen: None,
            root_query: String::new(),
            answered_busy: false,
            thumbs: None,
            refresh: Arc::new(Refresh::new(Box::new(|| {}))),
            walk_generation: Arc::new(AtomicU64::new(0)),
            walks_started: 0,
            #[cfg(test)]
            walk_gate: None,
            clock: Box::new(unix_now),
            utc_offset: local_offset,
            dataless_at: cloud::is_dataless_at,
            #[cfg(target_os = "linux")]
            open_with_backend: Box::new(open_with::SystemBackend),
            #[cfg(target_os = "linux")]
            open_with: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            preview_decoder: None,
            #[cfg(target_os = "linux")]
            preview_renderer: render::System::new(),
        }
    }

    /// `Module::start` with the index thread's options given: publishes the command (the
    /// pins follow once the config file is read), wires the refreshes to the worker and
    /// begins.
    pub(crate) fn start_with(&mut self, ctx: ModuleContext, opts: Options) {
        self.published = vec![command_item()];
        ctx.replace_items(self.published.clone());
        let publish = ctx.clone();
        self.publish = Box::new(move |items| publish.replace_items(items));
        let pins = ctx.clone();
        self.pins_changed = Arc::new(Refresh::new(Box::new(move || pins.wake(PINS))));
        self.refresh = Arc::new(Refresh::new(Box::new(move || ctx.wake(REFRESH))));
        self.begin(opts);
    }

    /// Reads the MIME database and the recent list, and starts the index thread.
    pub(crate) fn begin(&mut self, opts: Options) {
        if !self.has_home() {
            tracing::warn!(
                home = %self.config.home.display(),
                "files: no absolute home folder; file search is off"
            );
            return;
        }
        if self.mime.is_none() {
            self.mime = Some(MimeDb::system());
        }
        self.state = State::load(&self.config.data_dir);
        self.recent.refresh();
        self.thumbs = Some(thumbs::Thumbs::new(self.config.thumbnail_root.clone()));
        let previews = self.config.data_dir.join(PREVIEWS_DIR);
        let (in_root, hidden, builtin_preview, roots) = (
            self.in_root.clone(),
            self.hidden.clone(),
            self.builtin_preview.clone(),
            self.roots.clone(),
        );
        let refresh = self.refresh.clone();
        let (pins_read, pin_watch) = (self.pins_read.clone(), self.pin_watch.clone());
        let (pins_changed, pin_touched) = (self.pins_changed.clone(), self.pins_changed.clone());
        // A screen opened before the first walk ended is empty until then.
        let opts = Options {
            on_first_walk: Some(Box::new(move || refresh.ask())),
            // Pins outside the watched folders are looked at again with every walk.
            on_change: Some(Box::new(move |paths| {
                let watch = pin_watch.lock().unwrap_or_else(PoisonError::into_inner);
                let touched = !watch.is_empty()
                    && paths.is_none_or(|paths| paths.iter().any(|(p, _)| watch.contains(p)));
                drop(watch);
                if touched {
                    pin_touched.ask();
                }
            })),
            snapshot: Some(self.config.data_dir.join(INDEX_FILE)),
            ..opts
        };
        self.live = Some(Live::start_with(
            self.config.config_file.clone(),
            self.config.home.clone(),
            opts,
            move |files, pins| {
                pins.clone_into(&mut pins_read.lock().unwrap_or_else(PoisonError::into_inner));
                pins_changed.ask();
                in_root.store(files.in_root, Ordering::Relaxed);
                hidden.store(files.hidden, Ordering::Relaxed);
                builtin_preview.store(files.builtin_preview, Ordering::Relaxed);
                // Off on macOS: the built-in preview's images go (up to its cap of disk).
                if cfg!(target_os = "macos") && !files.builtin_preview {
                    let _ = std::fs::remove_dir_all(&previews);
                }
                files
                    .roots
                    .clone_into(&mut roots.lock().unwrap_or_else(PoisonError::into_inner));
            },
        ));
    }

    /// How paths read: `~`, and the iCloud roots the index holds.
    fn places(&self) -> Places {
        match &self.live {
            Some(live) => live.read(|index| places_in(&self.config.home, index)),
            None => Places {
                home: self.config.home.clone(),
                cloud: Vec::new(),
            },
        }
    }

    /// `~` is known: every folder the module uses is absolute.
    fn has_home(&self) -> bool {
        self.config.home.is_absolute()
    }

    /// The root list answers `typed` with files: three characters or more, a letter among
    /// them, and files in the root list on.
    fn answers_in_root(&self, typed: &str) -> bool {
        self.in_root.load(Ordering::Relaxed)
            && typed.chars().count() >= ROOT_MIN_CHARS
            && typed.chars().any(char::is_alphabetic)
    }

    /// The root list's files and folders for `query`: none below three characters, and none
    /// without a letter (`10/2`, `2+2` are for calc; the Search Files screen still finds
    /// such names).
    fn root_items(&mut self, query: &str) -> Vec<Item> {
        let typed = query.trim();
        if !self.answers_in_root(typed) {
            return Vec::new();
        }
        let Some(live) = &self.live else {
            return Vec::new();
        };
        self.recent.refresh();
        let (opened, recent, now) = (&self.state.opened, self.recent.paths(), (self.clock)());
        // Only the paths under the lock; the items are built after it.
        let (places, hits) = live.read(|index| {
            let places = places_in(&self.config.home, index);
            let signals = Signals {
                opened,
                recent,
                places: &places,
                now,
            };
            let hits: Vec<(PathBuf, OsString, bool, bool)> =
                search(index, query, ROOT_LIMIT, &signals)
                    .into_iter()
                    .map(|found| {
                        let entry = index.entry(found.id);
                        (
                            index.path(found.id),
                            entry.name.to_os_string(),
                            entry.is_dir,
                            entry.cloud,
                        )
                    })
                    .collect();
            (places, hits)
        });
        if hits.is_empty() {
            return Vec::new();
        }
        self.root_query = typed.to_string();
        let mut items = vec![more_item(typed)];
        items.extend(hits.into_iter().map(|(path, name, is_dir, cloud)| {
            self.path_item(path, &name, is_dir, cloud, &places)
        }));
        items
    }

    /// The item of a file or folder, `cloud` when the index found it not downloaded; its
    /// path is remembered for its actions.
    fn path_item(
        &mut self,
        path: PathBuf,
        name: &OsStr,
        is_dir: bool,
        cloud: bool,
        places: &Places,
    ) -> Item {
        let dataless = self.is_dataless(&path, cloud);
        let icon = in_cloud(self.icon_of(&path, name, is_dir, dataless), dataless);
        let item = Item {
            id: item_id(&path),
            title: display_name(name),
            subtitle: Some(places.shown_parent(&path)),
            // The engine matches the full path too (`proj/read`, `icloud/work`).
            keywords: vec![slashed(&places.shown_path(&path)).into_owned()],
            icon: Some(icon),
            kind: if shown_as_file(&path, is_dir, dataless) {
                ItemKind::File
            } else {
                ItemKind::Folder
            },
            actions: self.actions_of(&path),
            source: None,
        };
        self.handed.remember(item.id.clone(), path);
        item
    }

    /// The actions of the file or folder at `path`: with Unpin and the moves when it is
    /// pinned, with Pin when not, and with neither when `config.toml` cannot hold the path (it
    /// is not UTF-8).
    fn actions_of(&self, path: &Path) -> Vec<Action> {
        let id = item_id(path);
        let mut actions = path_actions(self.pinned.iter().any(|(p, _)| *p == id));
        if path.to_str().is_none() {
            actions.retain(|a| !is_pin_action(&a.id));
        }
        actions
    }

    /// The actions of the Search Files row of `path`, its own being `actions`: a move only
    /// where it moves the pin among the file pins, which alone the screen's moves step over.
    fn on_screen(&self, path: &Path, mut actions: Vec<Action>) -> Vec<Action> {
        let id = item_id(path);
        let position = self.pinned.iter().position(|(p, _)| *p == id);
        retain_possible_moves(&mut actions, position, self.pinned.len());
        actions
    }

    /// Reads the pins as the config file last had them, and publishes the command and an item
    /// per file pin that exists now, when that differs from what was published. The open
    /// screen is sent again when either changed: its rows offer Pin or Unpin, and show a pin
    /// whose file is gone.
    fn publish_pins(&mut self) -> Vec<Effect> {
        self.pins_changed.served();
        let read = self
            .pins_read
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let home = &self.config.home;
        let mut pinned: Vec<(ItemId, PathBuf)> = Vec::new();
        for entry in read.iter().filter_map(|r| PinEntry::parse(r, home)) {
            let PinEntry::File(path) = entry else {
                continue;
            };
            // As the index holds it, so the item is the one a search finds.
            let path = resolve_pin_path(path);
            let id = item_id(&path);
            if !pinned.iter().any(|(p, _)| *p == id) {
                pinned.push((id, path));
            }
        }
        let watch: HashSet<PathBuf> = pinned
            .iter()
            .flat_map(|(_, path)| [Some(path.as_path()), path.parent()])
            .flatten()
            .map(Path::to_path_buf)
            .collect();
        *self
            .pin_watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = watch;
        let changed = pinned != self.pinned;
        self.pinned = pinned;
        let places = self.places();
        let mut items = vec![command_item()];
        for (_, path) in self.pinned.clone() {
            // Not `exists`: that follows symbolic links, and the index holds the links.
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let name = path.file_name().unwrap_or(path.as_os_str()).to_os_string();
            let cloud = self.live.as_ref().is_some_and(|live| {
                live.read(|index| index.id_of(&path).is_some_and(|id| index.entry(id).cloud))
            });
            items.push(self.path_item(path, &name, meta.is_dir(), cloud, &places));
        }
        // A pin's file gone or back changes the items alone: its screen row is then shown
        // missing, or no longer.
        let republished = items != self.published;
        if republished {
            (self.publish)(items.clone());
            self.published = items;
        }
        if (changed || republished) && self.screen.is_some() {
            vec![Effect::UpdateView(self.screen_view())]
        } else {
            Vec::new()
        }
    }

    /// The reply to the pin action `action_id` on `path`: the edit of the `pins` list, the
    /// entry written `file:~/…` under the home folder. A move steps over every pin from the
    /// root list, over the file pins only from the Search Files screen (`on_screen`).
    fn pin_reply(
        &self,
        path: &Path,
        action_id: &str,
        on_screen: bool,
    ) -> anyhow::Result<Vec<Effect>> {
        if path.to_str().is_none() {
            anyhow::bail!("This path cannot be pinned: config.toml holds only UTF-8 paths");
        }
        let entry = PinEntry::File(path.to_path_buf()).to_config(&self.config.home);
        let edit = match action_id {
            PIN_ACTION => PinEdit::Pin(entry),
            UNPIN_ACTION => PinEdit::Unpin(entry),
            _ => PinEdit::Move {
                entry,
                up: action_id == PIN_UP_ACTION,
                scope: if on_screen {
                    PinScope::Files
                } else {
                    PinScope::All
                },
            },
        };
        Ok(vec![Effect::Pin(edit)])
    }

    /// The path of an item handed out, of a file pin, or of a file opened before.
    fn path_of(&self, id: &ItemId) -> Option<PathBuf> {
        if let Some(path) = self.handed.get(id) {
            return Some(path.to_path_buf());
        }
        if let Some((_, path)) = self.pinned.iter().find(|(p, _)| p == id) {
            return Some(path.clone());
        }
        self.state
            .opened
            .keys()
            .find(|p| item_id(p) == *id)
            .cloned()
    }

    /// Whether the entry at `path` is not downloaded: as its metadata reads now, else (it
    /// cannot be looked at) as the index last found it (`cloud`). The index's flag lags: a
    /// folder written to is not walked again, and a file downloaded since is no longer
    /// dataless. Asking the system for a dataless package's own icon would read it on this
    /// thread, which may download.
    fn is_dataless(&self, path: &Path, cloud: bool) -> bool {
        (self.dataless_at)(path).unwrap_or(cloud)
    }

    /// The icon of the file or folder at `path`, named `name`: on macOS the system's own (as
    /// Finder shows it; by its type when it is `dataless`, not downloaded), elsewhere its
    /// type's in the icon theme.
    fn icon_of(&mut self, path: &Path, name: &OsStr, is_dir: bool, dataless: bool) -> Icon {
        let icons = self.file_icons.get_or_insert_with(|| {
            tomakast_platform::file_icons::FileIcons::new(self.config.data_dir.join(ICONS_DIR))
        });
        if let Some(png) = icons.icon(path, is_dir, dataless, &self.config.home) {
            return Icon::File(png);
        }
        let mime = self.mime.get_or_insert_with(MimeDb::system);
        mime.icon_of((!is_dir).then(|| mime.mime_of(name)).flatten(), is_dir)
    }

    /// Counts an open of `path` and keeps it in the state file.
    fn record_open(&mut self, path: &Path) {
        self.state.record_open(path, (self.clock)());
        self.save_state();
    }

    /// Writes the state file; a failure is logged, never shown: the open or the toggle it
    /// follows has happened.
    fn save_state(&self) {
        if !self.has_home() {
            return;
        }
        if let Err(err) = self.state.save(&self.config.data_dir) {
            tracing::warn!(
                %err,
                dir = %self.config.data_dir.display(),
                "files: cannot write the state file"
            );
        }
    }

    /// The screen for its current field and filters, in the saved layout. Busy while there
    /// is no index yet or the folder chosen is being walked; titled so when that folder
    /// cannot be read.
    fn screen_view(&mut self) -> View {
        self.keep_walk();
        let (query, revision, filters) = match &self.screen {
            Some(screen) => (
                screen.query.clone(),
                screen.revision,
                screen.filters.clone(),
            ),
            None => (String::new(), 0, Filters::default()),
        };
        let rows = self.screen_rows(&query, &filters);
        let walk = self.screen.as_ref().and_then(|s| s.walk.as_ref());
        let walking = walk.is_some_and(|w| !w.shared.done.load(Ordering::SeqCst));
        let unreadable = walk.is_some_and(|w| w.shared.unreadable.load(Ordering::SeqCst));
        let busy = walking || self.live.as_ref().is_some_and(|live| !live.is_ready());
        let bar = screen::bar(&filters, &self.where_choices());
        let mut view = screen::view(&query, revision, rows, self.state.layout, busy, bar);
        if unreadable {
            view.title = UNREADABLE.to_string();
        }
        View::List(view)
    }

    /// Keeps the screen's folder walk in step with Where: one for a chosen folder the index
    /// does not hold, none otherwise. Another folder, another scope or no index for the folder
    /// drops it.
    fn keep_walk(&mut self) {
        let Some(screen) = &self.screen else {
            return;
        };
        let wanted = match (&screen.filters.where_, &self.live) {
            (Where::Folder(folder), Some(live)) if !live.read(|i| i.is_folder(folder)) => {
                Some(folder.clone())
            }
            _ => None,
        };
        if screen.walk.as_ref().map(|w| &w.folder) == wanted.as_ref() {
            return;
        }
        // The old walk goes first.
        if let Some(screen) = &mut self.screen {
            screen.walk = None;
        }
        let walk = wanted.and_then(|folder| self.start_walk(folder));
        if let Some(screen) = &mut self.screen {
            screen.walk = walk;
        }
    }

    /// Starts a walk of `folder` on a thread of its own, with the index's rules for it alone
    /// (see [`rules::Rules::for_folder`]). What it finds goes in as it comes, and the screen is
    /// refreshed at most every [`WALK_REFRESH_EVERY`] meanwhile, and once at its end.
    fn start_walk(&mut self, folder: PathBuf) -> Option<FolderWalk> {
        let rules = self.live.as_ref()?.rules().for_folder(&folder);
        self.walks_started += 1;
        let generation = self.walks_started;
        self.walk_generation.store(generation, Ordering::SeqCst);
        let walk = FolderWalk {
            folder: folder.clone(),
            generation,
            current: self.walk_generation.clone(),
            shared: Arc::new(Walking::default()),
        };
        let (shared, current, refresh) = (
            walk.shared.clone(),
            self.walk_generation.clone(),
            self.refresh.clone(),
        );
        #[cfg(test)]
        let gate = self.walk_gate.clone();
        let spawned = std::thread::Builder::new()
            .name("files-folder".into())
            .spawn(move || {
                let started = Instant::now();
                let keep_going = || {
                    #[cfg(test)]
                    if let Some(gate) = &gate {
                        drop(gate.lock());
                    }
                    current.load(Ordering::SeqCst) == generation
                };
                let mut asked: Option<Instant> = None;
                let listed = FileIndex::walk_one_into(
                    &folder,
                    &rules,
                    &shared.index,
                    &keep_going,
                    &mut || {
                        if asked.is_none_or(|at| at.elapsed() >= WALK_REFRESH_EVERY) {
                            asked = Some(Instant::now());
                            refresh.ask();
                        }
                    },
                );
                shared.unreadable.store(!listed, Ordering::SeqCst);
                shared.done.store(true, Ordering::SeqCst);
                if keep_going() {
                    refresh.ask();
                }
                tracing::debug!(
                    listed,
                    entries = shared.index.lock().map_or(0, |i| i.len()),
                    took = ?started.elapsed(),
                    "files: walked a folder outside the index"
                );
            });
        if let Err(err) = spawned {
            tracing::warn!(%err, "files: cannot start a folder walk");
            walk.shared.unreadable.store(true, Ordering::SeqCst);
            walk.shared.done.store(true, Ordering::SeqCst);
        }
        Some(walk)
    }

    /// What the Where menu lists: iCloud Drive when it is indexed, and the `[files] roots`
    /// besides `~` and the iCloud roots (the Home folder and iCloud Drive, listed already).
    fn where_choices(&self) -> WhereChoices {
        let places = self.places();
        let home = &self.config.home;
        // Left out also while iCloud is signed out, when it has no cloud roots.
        let drive = rules::resolve(rules::expand(
            tomakast_core::settings::ICLOUD_DRIVE_ROOT,
            home,
        ));
        let roots: Vec<PathBuf> = self
            .roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|root| rules::resolve(rules::expand(root, home)))
            .collect();
        WhereChoices {
            icloud: !places.cloud.is_empty(),
            roots: roots
                .into_iter()
                .enumerate()
                .filter(|(_, root)| {
                    root != home
                        && *root != drive
                        && !places.cloud.iter().any(|cloud| cloud.path == *root)
                })
                .map(|(n, root)| {
                    let title = places.shown_path(&root);
                    (n, root, title)
                })
                .collect(),
            places,
        }
    }

    /// The time the date filters are tested at: now, in local time.
    fn filter_clock(&self) -> Clock {
        let now = (self.clock)();
        Clock {
            now,
            utc_offset: (self.utc_offset)(now),
        }
    }

    /// The filter option `option` of the menu `button` was chosen: the screen is sent again
    /// for the new filters, or a custom range form opens.
    fn choose_filter(&mut self, button: &str, option: &str) -> anyhow::Result<Vec<Effect>> {
        let choices = self.where_choices();
        let Some(screen) = &mut self.screen else {
            return Ok(Vec::new());
        };
        let Some(choice) = screen::choose(&screen.filters, button, option, &choices) else {
            anyhow::bail!("files: unknown filter option {option:?} of {button:?}");
        };
        Ok(vec![match choice {
            Choice::Set(filters) => {
                // Any pick under Where drops the walk: the same folder picked again is walked
                // again (it is not watched).
                if button == screen::WHERE {
                    screen.walk = None;
                }
                screen.filters = filters;
                Effect::UpdateView(self.screen_view())
            }
            Choice::DateForm => {
                Effect::PushView(View::Form(screen::date_form(screen.filters.date.range)))
            }
            Choice::SizeForm => {
                Effect::PushView(View::Form(screen::size_form(screen.filters.size)))
            }
        }])
    }

    /// A custom range form was submitted: a valid range is set and the form goes, and the
    /// screen below is sent again by the refresh (a reply to the form cannot update the
    /// screen). An invalid one shows the form again with what is wrong.
    fn submit_range(
        &mut self,
        form: &str,
        values: &[(String, FieldValue)],
    ) -> anyhow::Result<Vec<Effect>> {
        let Some(screen) = &mut self.screen else {
            return Ok(vec![Effect::PopView]);
        };
        let read = if form == screen::DATE_FORM {
            screen::read_date_form(values).map(|range| screen.filters.date.range = range)
        } else {
            screen::read_size_form(values).map(|size| screen.filters.size = size)
        };
        Ok(vec![match read {
            Ok(()) => {
                self.refresh.ask();
                Effect::PopView
            }
            Err(form) => Effect::UpdateView(View::Form(form)),
        }])
    }

    /// The screen's rows for `query`: up to [`screen::LIMIT`], the recent files for a blank
    /// one. Their paths are remembered for their actions. In Grid, Rows and Columns, a file
    /// (a package too) shows its cached thumbnail, with its aspect, and one is asked for when
    /// it has none (Linux: an image).
    fn screen_rows(&mut self, query: &str, filters: &Filters) -> Vec<ListRow> {
        // The rows asked for before are gone (or asked for again below).
        if let Some(thumbs) = &self.thumbs {
            thumbs.cancel_pending();
        }
        let Some(live) = &self.live else {
            return Vec::new();
        };
        self.recent.refresh();
        let (opened, recent, now) = (&self.state.opened, self.recent.paths(), (self.clock)());
        let clock = self.filter_clock();
        let home = &self.config.home;
        // Only the paths under the lock; the rows are built after it.
        let hits_in = |index: &FileIndex, places: &Places, scope: &Scope, limit: usize| {
            let signals = Signals {
                opened,
                recent,
                places,
                now,
            };
            let found = search::search_with(index, query, filters, limit, &signals, scope, &clock);
            found
                .into_iter()
                .map(|found| {
                    let entry = index.entry(found.id);
                    let info = EntryInfo {
                        is_dir: entry.is_dir,
                        mtime: entry.mtime,
                        cloud: entry.cloud,
                        size: entry.size,
                        created: entry.created,
                    };
                    (index.path(found.id), entry.name.to_os_string(), info)
                })
                .collect::<Vec<(PathBuf, OsString, EntryInfo)>>()
        };
        // Where a pin must lie, tested by its path: it is not searched for.
        let pin_scope = live.read(|index| Scope::of(&filters.where_, index.cloud(), home));
        let walk = self.screen.as_ref().and_then(|s| s.walk.as_ref());
        let (places, hits) = match walk {
            // A folder the index does not hold: its own index, all of it (an empty scope builds
            // no path per entry) but the folder itself, left out of the hits.
            Some(walk) => {
                let places = live.read(|index| places_in(home, index));
                let index = walk
                    .shared
                    .index
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let mut hits = hits_in(&index, &places, &Scope::default(), screen::LIMIT + 1);
                drop(index);
                hits.retain(|(path, _, _)| *path != walk.folder);
                hits.truncate(screen::LIMIT);
                (places, hits)
            }
            None => live.read(|index| {
                let places = places_in(home, index);
                let scope = match &filters.where_ {
                    // No longer held since the walk was kept in step (the index was
                    // walked again meanwhile): nothing until the next refresh walks it.
                    Where::Folder(folder) if !index.is_folder(folder) => Scope::nothing(),
                    place => Scope::of(place, index.cloud(), home),
                };
                let hits = hits_in(index, &places, &scope, screen::LIMIT);
                (places, hits)
            }),
        };
        // The accessory shows what the rows are ordered by: the size, or the date the Date
        // switch reads (an empty field with a filter set lists the newest).
        let newest =
            filters.sort.key == SortKey::Relevance && is_blank(query) && filters.any_filter();
        let shows = match filters.sort.key {
            SortKey::Size => RowEnd::Size,
            SortKey::Date => RowEnd::Date(filters.date.field),
            _ if newest => RowEnd::Date(filters.date.field),
            _ => RowEnd::Date(DateField::Modified),
        };
        let layout = self.state.layout;
        // The pins first, in pin order, as the field and the filters keep them; then the rest.
        let pins = self.screen_pins(query, filters, &pin_scope, &clock, &places);
        let shown_pins = pins.len();
        let pin_ids: HashSet<ItemId> = pins.iter().map(|(path, _)| item_id(path)).collect();
        let rest = hits
            .into_iter()
            .filter(|(path, _, _)| !pin_ids.contains(&item_id(path)))
            .map(|(path, name, info)| (path, Some((name, info))));
        let mut rows: Vec<ListRow> = pins
            .into_iter()
            .chain(rest)
            .map(|(path, found)| {
                let id = item_id(&path);
                let pinned = self.pinned.iter().any(|(p, _)| *p == id);
                let row = match found {
                    Some((name, info)) => {
                        let shown = self.shown(&path, &name, info, shows, now, &places);
                        screen::row(shown, layout, pinned)
                    }
                    None => self.missing_row(&path, layout),
                };
                self.handed.remember(id, path);
                row
            })
            .collect();
        screen::sections(&mut rows, shown_pins, is_blank(query), layout);
        rows
    }

    /// The pins the screen shows for `query` and `filters`, in pin order: those the search's
    /// strict match keeps for the field (any, when it is blank; parents read as `places`
    /// shows them) and that pass the filters, `scope` for Where, as the disk says now; with
    /// the field blank and no filter set, the pins whose file is gone too (with no entry).
    fn screen_pins(
        &self,
        query: &str,
        filters: &Filters,
        scope: &Scope,
        clock: &Clock,
        places: &Places,
    ) -> Vec<(PathBuf, Option<(OsString, EntryInfo)>)> {
        let blank = is_blank(query);
        self.pinned
            .iter()
            .filter_map(|(_, path)| {
                // Not `metadata`: the pin of a link is the link.
                let Ok(meta) = std::fs::symlink_metadata(path) else {
                    return (blank && !filters.any_filter()).then(|| (path.clone(), None));
                };
                let name = path.file_name().unwrap_or(path.as_os_str()).to_os_string();
                if !strict_keeps(query, &name, path, places) {
                    return None;
                }
                if !scope.holds(path) {
                    return None;
                }
                let meta = Meta::of(&meta);
                let view = EntryView {
                    name: &name,
                    is_dir: meta.is_dir,
                    mtime: meta.mtime,
                    size: meta.size,
                    created: meta.created,
                    kind: if meta.is_dir {
                        FileKind::Folder
                    } else {
                        kind_of_name(&name)
                    },
                    depth: 0,
                    cloud: meta.cloud,
                };
                let admitted = match filter::admits(filters, &view, clock) {
                    Admit::No => false,
                    Admit::Yes => true,
                    Admit::IfPackage(want) => shown_as_file(path, true, meta.cloud) == want,
                };
                let info = EntryInfo {
                    is_dir: meta.is_dir,
                    mtime: meta.mtime,
                    cloud: meta.cloud,
                    size: meta.size,
                    created: meta.created,
                };
                admitted.then(|| (path.clone(), Some((name, info))))
            })
            .collect()
    }

    /// What the screen's row of the file or folder at `path`, named `name`, shows: its
    /// accessory as `shows` says, its dates read at `now`.
    fn shown(
        &mut self,
        path: &Path,
        name: &OsStr,
        info: EntryInfo,
        shows: RowEnd,
        now: i64,
        places: &Places,
    ) -> Shown {
        let EntryInfo {
            is_dir,
            mtime,
            cloud,
            size,
            created,
        } = info;
        let layout = self.state.layout;
        let dataless = self.is_dataless(path, cloud);
        // A package shows as a file, with its thumbnail; not one that is not downloaded,
        // which asking might download.
        let thumbed = layout != Layout::List
            && shown_as_file(path, is_dir, dataless)
            && !(is_dir && dataless);
        let thumb = thumbed.then(|| self.thumbnail(path, mtime)).flatten();
        let (icon, aspect) = match thumb {
            Some(thumb) => {
                let aspect = thumbs::png_aspect(&thumb);
                (Icon::File(thumb), aspect)
            }
            None => (self.icon_of(path, name, is_dir, dataless), None),
        };
        Shown {
            id: local_part(&item_id(path)).to_string(),
            actions: self.on_screen(path, self.actions_of(path)),
            title: display_name(name),
            subtitle: places.shown_parent(path),
            icon: in_cloud(icon, dataless),
            aspect,
            accessory: match shows {
                // A folder's or a package's size is unknown: a pinned one is listed under a
                // size sort all the same.
                RowEnd::Size if is_dir => String::new(),
                RowEnd::Size => screen::size_label(size),
                RowEnd::Date(DateField::Modified) => modified_label(mtime, now, &chrono::Local),
                RowEnd::Date(DateField::Created) => {
                    created.map_or(String::new(), |t| modified_label(t, now, &chrono::Local))
                }
            },
        }
    }

    /// The screen's row of a pin whose file at `path` is gone: dimmed, "Not found", its type's
    /// icon by its name (the disk is not asked), and of the path's actions only Unpin and the
    /// moves.
    fn missing_row(&mut self, path: &Path, layout: Layout) -> ListRow {
        let name = path.file_name().unwrap_or(path.as_os_str());
        let mut actions = path_actions(true);
        actions.retain(|a| is_pin_action(&a.id));
        let shown = Shown {
            id: local_part(&item_id(path)).to_string(),
            actions: self.on_screen(path, actions),
            title: display_name(name),
            subtitle: screen::NOT_FOUND.to_string(),
            icon: self.icon_of(path, name, false, true),
            aspect: None,
            accessory: String::new(),
        };
        ListRow {
            missing: true,
            ..screen::row(shown, layout, true)
        }
    }

    /// The cached thumbnail of the file at `path`. Without one, or with one smaller than
    /// [`thumbs::SIZE`] (another app's `large` or `normal`, Linux), ours is asked for (Linux: an
    /// image), and the screen is refreshed once it is made.
    fn thumbnail(&self, path: &Path, mtime: i64) -> Option<PathBuf> {
        let thumbs = self.thumbs.as_ref()?;
        let cached = thumbs.cached(path, mtime);
        if cached.as_ref().is_none_or(|c| !c.full) {
            let refresh = self.refresh.clone();
            thumbs.request(path, mtime, move || refresh.ask());
        }
        cached.map(|c| c.path)
    }

    /// The preview of the file or folder at `path`, whose own metadata (a link not followed)
    /// is `meta`, titled as its row (a root by its title). It is not downloaded (`dataless`)
    /// as the index found it or as the disk says now; such a file is never read.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn preview(&mut self, path: PathBuf, meta: &std::fs::Metadata) -> tomakast_core::Preview {
        let indexed = self.live.as_ref().and_then(|live| {
            live.read(|index| {
                let entry = index.entry(index.id_of(&path)?);
                Some((display_name(entry.name), entry.cloud))
            })
        });
        let (title, cloud) = indexed.unwrap_or_else(|| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            (display_name(name), false)
        });
        let dataless = self.is_dataless(&path, cloud);
        let unix = |time: std::io::Result<SystemTime>| {
            let since = time.ok()?.duration_since(UNIX_EPOCH).ok()?;
            i64::try_from(since.as_secs()).ok()
        };
        tomakast_core::Preview {
            title,
            size: (!meta.is_dir()).then_some(meta.len()),
            modified: index::mtime_secs(meta),
            created: unix(meta.created()),
            dataless,
            body: self.preview_body(&path, meta, dataless),
            path,
        }
    }

    /// Quick Look draws the file, and nothing of it is read here; with `[files]
    /// builtin_preview` on, the launcher's own preview, as on Linux, with the system's icon
    /// of the file on its info card.
    #[cfg(target_os = "macos")]
    fn preview_body(
        &mut self,
        path: &Path,
        meta: &std::fs::Metadata,
        dataless: bool,
    ) -> tomakast_core::PreviewBody {
        if !self.builtin_preview.load(Ordering::Relaxed) {
            return tomakast_core::PreviewBody::System;
        }
        // The bytes read here never download a file the check below missed (one taken off
        // the Mac since): the read fails instead.
        cloud::forbid_downloads_on_this_thread();
        // A package (an app, an `.rtfd`) is one file, as in the rows: not its insides.
        let package = meta.is_dir() && rules::is_package(path);
        let body = if package {
            tomakast_core::PreviewBody::Info(Icon::Named(String::new()))
        } else {
            self.own_preview_body(path, meta, dataless)
        };
        match body {
            tomakast_core::PreviewBody::Info(_) => {
                let name = path.file_name().unwrap_or(path.as_os_str());
                tomakast_core::PreviewBody::Info(self.icon_of(path, name, meta.is_dir(), dataless))
            }
            body => body,
        }
    }

    /// The launcher's own preview: see [`preview::body`].
    #[cfg(target_os = "linux")]
    fn preview_body(
        &mut self,
        path: &Path,
        meta: &std::fs::Metadata,
        dataless: bool,
    ) -> tomakast_core::PreviewBody {
        self.own_preview_body(path, meta, dataless)
    }

    /// The launcher's own preview: see [`preview::body`].
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn own_preview_body(
        &mut self,
        path: &Path,
        meta: &std::fs::Metadata,
        dataless: bool,
    ) -> tomakast_core::PreviewBody {
        let mime = self.mime.get_or_insert_with(MimeDb::system);
        let decoder = self
            .preview_decoder
            .get_or_insert_with(thumbs::default_decoder);
        preview::body(
            path,
            meta,
            dataless,
            &mut preview::Sources {
                mime,
                thumbs: self.thumbs.as_ref(),
                renditions: &self.config.data_dir.join(PREVIEWS_DIR),
                decoder: decoder.as_mut(),
                #[cfg(target_os = "linux")]
                renderer: &mut self.preview_renderer,
                hidden: self.hidden.load(Ordering::Relaxed),
            },
        )
    }

    /// Runs `action_id` on the file or folder `id`, from the root list or the screen.
    /// `screen_query` is the Search Files screen's field when the action comes from it.
    fn path_action(
        &mut self,
        id: &ItemId,
        action_id: &str,
        screen_query: Option<&str>,
    ) -> anyhow::Result<Vec<Effect>> {
        match action_id {
            "open" | "reveal" | "copy-path" => {}
            id if is_pin_action(id) => {}
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            PREVIEW_ACTION => {}
            #[cfg(target_os = "linux")]
            "open-with" => {}
            _ => anyhow::bail!("files: unknown action {action_id:?}"),
        }
        let path = self
            .path_of(id)
            .ok_or_else(|| anyhow::anyhow!("files: unknown item {}", id.as_str()))?;
        // A pin of a file gone since is unpinned and moved all the same.
        if matches!(action_id, UNPIN_ACTION | PIN_UP_ACTION | PIN_DOWN_ACTION) {
            return self.pin_reply(&path, action_id, screen_query.is_some());
        }
        // Not `exists`: that follows symbolic links, and the index holds the links themselves.
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            if let Some(live) = &self.live {
                live.recheck(&path);
            }
            anyhow::bail!("File not found: {}", self.places().shown_path(&path));
        };
        let _ = &meta;
        match action_id {
            "open" => {
                self.opener.open(&path)?;
                self.record_open(&path);
                Ok(vec![Effect::CloseWindow])
            }
            "reveal" => {
                self.opener.reveal(&path)?;
                Ok(vec![Effect::CloseWindow])
            }
            PIN_ACTION => self.pin_reply(&path, action_id, screen_query.is_some()),
            // The window stays: the preview is shown over the results.
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            PREVIEW_ACTION => Ok(vec![Effect::Preview(Box::new(self.preview(path, &meta)))]),
            #[cfg(target_os = "linux")]
            "open-with" => Ok(self.open_with_list(path, screen_query)),
            _ => Ok(vec![
                Effect::CopyText(path.display().to_string()),
                Effect::Toast(Toast {
                    kind: ToastKind::Success,
                    title: "Path copied".to_string(),
                    message: None,
                }),
            ]),
        }
    }
}

#[cfg(target_os = "linux")]
impl FilesModule {
    /// The Open With list for `file`: the applications declaring its type (and the types
    /// it is a subclass of), the default one first; a toast when there is none.
    fn open_with_list(&mut self, file: PathBuf, screen_query: Option<&str>) -> Vec<Effect> {
        let no_app = || {
            vec![Effect::Toast(Toast {
                kind: ToastKind::Error,
                title: "No application opens this type".to_string(),
                message: None,
            })]
        };
        let mime = self.mime.get_or_insert_with(MimeDb::system);
        let kind = if std::fs::metadata(&file).is_ok_and(|m| m.is_dir()) {
            Some("inode/directory")
        } else {
            file.file_name().and_then(|name| mime.mime_of(name))
        };
        let Some(kind) = kind.map(str::to_string) else {
            return no_app();
        };
        let mut accepted = vec![kind.clone()];
        accepted.extend(mime.parents_of(&kind));
        let apps = self.open_with_backend.apps();
        let mut found = open_with::candidates_among(&apps, &accepted, None);
        if found.is_empty() {
            return no_app();
        }
        // The default is asked for only when there is a choice to order.
        if found.len() > 1 {
            let default = self.open_with_backend.default_for(&kind);
            found = open_with::candidates_among(&apps, &accepted, default.as_deref());
        }
        let view = open_with::view(&file, open_with::rows(&found));
        self.open_with = Some(open_with::Pending {
            file,
            origin: match screen_query {
                Some(query) => open_with::Origin::Screen {
                    query: query.to_string(),
                },
                None => open_with::Origin::Root,
            },
            apps: found,
        });
        vec![Effect::PushView(View::List(view))]
    }

    /// Opens the Open With list's file with the application of row `row_id`, and counts the
    /// open. A root row's action already counted the use for the launcher's ranking; one from
    /// the screen has not.
    fn open_with_choose(&mut self, row_id: &str) -> anyhow::Result<Vec<Effect>> {
        let Some(pending) = &self.open_with else {
            return Ok(Vec::new());
        };
        let entry = pending
            .apps
            .iter()
            .find(|(item, _)| open_with::desktop_id(&item.id) == row_id)
            .map(|(_, entry)| entry.clone())
            .ok_or_else(|| anyhow::anyhow!("files: unknown application {row_id:?}"))?;
        let file = pending.file.clone();
        let usage = match &pending.origin {
            open_with::Origin::Root => None,
            open_with::Origin::Screen { query } => Some(Effect::RecordUsage {
                item: item_id(&file),
                query: query.clone(),
            }),
        };
        if std::fs::symlink_metadata(&file).is_err() {
            if let Some(live) = &self.live {
                live.recheck(&file);
            }
            anyhow::bail!("File not found: {}", self.places().shown_path(&file));
        }
        self.open_with_backend.launch(&entry, &file)?;
        self.record_open(&file);
        let mut effects: Vec<Effect> = usage.into_iter().collect();
        effects.push(Effect::CloseWindow);
        Ok(effects)
    }
}

/// The part of an item id after `files/`: a screen row's id.
fn local_part(id: &ItemId) -> &str {
    id.as_str().split_once('/').map_or("", |(_, local)| local)
}

/// The actions of every file and folder row, in this order; last Pin, or when `pinned` Unpin,
/// Move Up and Move Down.
pub(crate) fn path_actions(pinned: bool) -> Vec<Action> {
    let action = |id: &str, title: &str, shortcut: Option<&str>| Action {
        id: id.to_string(),
        title: title.to_string(),
        shortcut: shortcut.map(str::to_string),
    };
    let mut actions = vec![action("open", "Open", None)];
    // No key of its own: the launcher binds the preview key itself (`mod+y`, Space).
    if cfg!(target_os = "macos") {
        actions.push(action(PREVIEW_ACTION, "Quick Look", None));
    } else if cfg!(target_os = "linux") {
        actions.push(action(PREVIEW_ACTION, "Preview", None));
    }
    actions.extend([
        action("reveal", "Show in File Manager", Some("ctrl+shift+f")),
        action("copy-path", "Copy Path", Some("ctrl+shift+c")),
    ]);
    if cfg!(target_os = "linux") {
        actions.push(action("open-with", "Open With…", Some("ctrl+o")));
    }
    if pinned {
        actions.extend([
            action(UNPIN_ACTION, "Unpin", Some(PIN_KEY)),
            action(PIN_UP_ACTION, "Move Up", None),
            action(PIN_DOWN_ACTION, "Move Down", None),
        ]);
    } else {
        actions.push(action(PIN_ACTION, "Pin", Some(PIN_KEY)));
    }
    actions
}

/// Pin, Unpin, Move Up or Move Down.
fn is_pin_action(id: &str) -> bool {
    matches!(
        id,
        PIN_ACTION | UNPIN_ACTION | PIN_UP_ACTION | PIN_DOWN_ACTION
    )
}

/// The root list's fallback for `query`: the core keeps it only when every other hit is a
/// file or folder, and then it leads, unless a pinned file is lifted above it.
fn more_item(query: &str) -> Item {
    Item {
        id: ItemId::new(PROVIDER, MORE),
        title: format!("Search Files for \u{201c}{query}\u{201d}"),
        subtitle: None,
        keywords: Vec::new(),
        icon: Some(Icon::Named("search".to_string())),
        kind: ItemKind::Fallback,
        actions: vec![Action {
            id: "open".to_string(),
            title: "Open".to_string(),
            shortcut: None,
        }],
        source: None,
    }
}

/// The "Search Files" command.
fn command_item() -> Item {
    Item {
        id: ItemId::new(PROVIDER, COMMAND),
        title: "Search Files".to_string(),
        subtitle: Some("Search files by name".to_string()),
        keywords: Vec::new(),
        icon: Some(Icon::Named("search".to_string())),
        kind: ItemKind::Command,
        actions: vec![Action {
            id: "open".to_string(),
            title: "Open".to_string(),
            shortcut: None,
        }],
        source: None,
    }
}

/// Local time's offset from UTC at `at` (Unix seconds), in seconds.
fn local_offset(at: i64) -> i32 {
    use chrono::{Offset, TimeZone};
    chrono::Local
        .timestamp_opt(at, 0)
        .earliest()
        .map_or(0, |t| t.offset().fix().local_minus_utc())
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Module for FilesModule {
    fn id(&self) -> &str {
        PROVIDER
    }

    /// Runs on the module worker: the MIME database is read here, the index on its own
    /// thread.
    fn start(&mut self, ctx: ModuleContext) {
        self.start_with(ctx, Options::default());
    }

    fn is_dynamic_source(&self) -> bool {
        true
    }

    /// The module matches other layouts and scripts itself, so the readings are not used.
    fn search_with(
        &mut self,
        query: &str,
        _readings: &[QueryReading],
    ) -> anyhow::Result<SearchAnswer> {
        let items = self.root_items(query);
        // No index yet: the root list shows the busy line, and is asked again once the
        // index is in (see `on_wake`).
        let busy = self.answers_in_root(query.trim())
            && self.live.as_ref().is_some_and(|live| !live.is_ready());
        self.answered_busy |= busy;
        Ok(SearchAnswer {
            busy,
            ..SearchAnswer::from(items)
        })
    }

    fn run_action(&mut self, item: &Item, action_id: &str) -> anyhow::Result<Vec<Effect>> {
        if item.id == ItemId::new(PROVIDER, COMMAND) {
            if !self.has_home() {
                return Ok(vec![Effect::Toast(Toast {
                    kind: ToastKind::Error,
                    title: "File search needs a home folder".to_string(),
                    message: None,
                })]);
            }
            self.screen = Some(Screen::default());
            return Ok(vec![Effect::PushView(self.screen_view())]);
        }
        if item.id == ItemId::new(PROVIDER, MORE) {
            self.screen = Some(Screen {
                query: self.root_query.clone(),
                ..Screen::default()
            });
            return Ok(vec![Effect::PushView(self.screen_view())]);
        }
        self.path_action(&item.id, action_id, None)
    }

    fn on_view_event(&mut self, view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
        #[cfg(target_os = "linux")]
        if view.0 == open_with::VIEW_ID {
            return match event {
                ViewEvent::ActionChosen { row_id, action_id } if action_id == "open" => {
                    self.open_with_choose(&row_id)
                }
                ViewEvent::ActionChosen { action_id, .. } => {
                    anyhow::bail!("files: unknown action {action_id:?}")
                }
                ViewEvent::Closed => {
                    self.open_with = None;
                    Ok(Vec::new())
                }
                _ => Ok(Vec::new()),
            };
        }
        if view.0 == screen::DATE_FORM || view.0 == screen::SIZE_FORM {
            return match event {
                ViewEvent::FormSubmitted { values } => self.submit_range(&view.0, &values),
                _ => Ok(Vec::new()),
            };
        }
        if view.0 != screen::VIEW_ID {
            return Ok(Vec::new());
        }
        match event {
            ViewEvent::QueryChanged { revision, text, .. } => {
                // The filters stay as they are.
                let screen = self.screen.get_or_insert_with(Screen::default);
                screen.query = text;
                screen.revision = revision;
                Ok(vec![Effect::UpdateView(self.screen_view())])
            }
            ViewEvent::ActionChosen { action_id, .. }
                if action_id == screen::TOGGLE || screen::shown_by(&action_id).is_some() =>
            {
                self.state.layout =
                    screen::shown_by(&action_id).unwrap_or_else(|| self.state.layout.next());
                self.save_state();
                Ok(vec![Effect::UpdateView(self.screen_view())])
            }
            ViewEvent::ActionChosen { row_id, action_id }
                if screen::FILTER_BUTTONS.contains(&action_id.as_str()) =>
            {
                self.choose_filter(&action_id, &row_id)
            }
            ViewEvent::ActionChosen { row_id, action_id } => {
                let id = ItemId::new(PROVIDER, &row_id);
                let query = self
                    .screen
                    .as_ref()
                    .map(|s| s.query.clone())
                    .unwrap_or_default();
                let mut effects = self.path_action(&id, &action_id, Some(&query))?;
                if action_id == "open" {
                    // Opened here, the file ranks by habit for what was typed here.
                    effects.insert(0, Effect::RecordUsage { item: id, query });
                }
                Ok(effects)
            }
            ViewEvent::Closed => {
                self.screen = None;
                if let Some(thumbs) = &self.thumbs {
                    thumbs.cancel_pending();
                }
                Ok(Vec::new())
            }
            _ => Ok(Vec::new()),
        }
    }

    /// The index is in (the saved one was read or the first walk ended), or thumbnails were
    /// made. A root answer that said busy is answered again; the open screen is refreshed
    /// for its current field and layout (the core applies it to the screen's stack entry
    /// and drops it once the screen is gone, or the field has moved on to a newer revision).
    fn on_wake(&mut self, token: u64) -> anyhow::Result<Vec<Effect>> {
        if token == PINS {
            return Ok(self.publish_pins());
        }
        if token != REFRESH {
            return Ok(Vec::new());
        }
        self.refresh.served();
        let mut effects = Vec::new();
        if self.answered_busy && self.live.as_ref().is_some_and(Live::is_ready) {
            self.answered_busy = false;
            effects.push(Effect::SearchAgain);
        }
        if self.screen.is_some() {
            effects.push(Effect::UpdateView(self.screen_view()));
        }
        Ok(effects)
    }
}

/// Whether an entry is shown as a file: a file, or a package (an app, a `.pages` document),
/// as in Finder. A folder not downloaded from iCloud is a package when its name has an
/// extension: the system's test is not asked here, on a thread that may download (every such
/// folder iCloud had in the spike was a package).
fn shown_as_file(path: &Path, is_dir: bool, dataless: bool) -> bool {
    !is_dir
        || if dataless {
            path.extension().is_some()
        } else {
            rules::is_package(path)
        }
}

/// What the screen's rows need of an entry, besides its path and name.
struct EntryInfo {
    is_dir: bool,
    mtime: i64,
    /// Not downloaded at the index's last look.
    cloud: bool,
    size: u64,
    created: Option<i64>,
}

/// What a screen row shows at its end.
#[derive(Clone, Copy)]
enum RowEnd {
    Size,
    Date(DateField),
}

/// How paths read: `~`, and the iCloud roots `index` holds.
fn places_in(home: &Path, index: &FileIndex) -> Places {
    Places {
        home: home.to_path_buf(),
        cloud: index.cloud().to_vec(),
    }
}

/// `icon` with the cloud mark when the file is `dataless` (not downloaded).
fn in_cloud(icon: Icon, dataless: bool) -> Icon {
    if dataless {
        Icon::InCloud(Box::new(icon))
    } else {
        icon
    }
}

/// A temporary folder at its resolved path: on macOS the rules resolve symbolic links in roots
/// (macOS's `/var` is one, to `/private/var`), so the tests' paths must be resolved too.
#[cfg(test)]
pub(crate) fn tempdir() -> tempfile::TempDir {
    let base = std::env::temp_dir()
        .canonicalize()
        .expect("the temp folder resolves");
    tempfile::TempDir::new_in(base).expect("a temp folder")
}

/// Root reads any folder; the tests of unreadable folders mean nothing then.
#[cfg(all(test, unix))]
pub(crate) fn running_as_root() -> bool {
    let probe = tempdir();
    let dir = probe.path().join("locked");
    let _locked = Locked::new(&dir);
    std::fs::read_dir(&dir).is_ok()
}

/// A folder made with mode 000; readable again when dropped, so its temp dir can go.
#[cfg(all(test, unix))]
pub(crate) struct Locked(PathBuf);

#[cfg(all(test, unix))]
impl Locked {
    pub(crate) fn new(dir: &Path) -> Locked {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        Locked(dir.to_path_buf())
    }
}

#[cfg(all(test, unix))]
impl Drop for Locked {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tempfile::TempDir;
    use tomakast_core::{Icon, ItemKind, Toast, ToastKind};

    use crate::names::item_id;

    /// Generous: the machine running the tests may be busy.
    const PATIENCE: Duration = Duration::from_secs(10);

    fn wait_for(what: &str, cond: impl Fn() -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !cond() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// What the module asked to open and reveal.
    #[derive(Clone, Default)]
    struct Recorder {
        opened: Arc<Mutex<Vec<PathBuf>>>,
        revealed: Arc<Mutex<Vec<PathBuf>>>,
    }

    impl Opener for Recorder {
        fn open(&self, path: &Path) -> anyhow::Result<()> {
            self.opened.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }

        fn reveal(&self, path: &Path) -> anyhow::Result<()> {
            self.revealed.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }
    }

    /// A home folder, a config file and the module's folders, all in a temp folder.
    struct Env {
        tmp: TempDir,
        home: PathBuf,
        recorder: Recorder,
        /// Wake-ups the module asked for.
        wakes: Arc<AtomicUsize>,
        /// Republishes of the pins the module asked for.
        pin_wakes: Arc<AtomicUsize>,
        /// The items the module published last.
        published: Arc<Mutex<Vec<Item>>>,
    }

    impl Env {
        fn new() -> Env {
            let tmp = crate::tempdir();
            let home = tmp.path().join("home");
            fs::create_dir_all(&home).unwrap();
            fs::create_dir_all(tmp.path().join("cfg")).unwrap();
            Env {
                tmp,
                home,
                recorder: Recorder::default(),
                wakes: Arc::new(AtomicUsize::new(0)),
                pin_wakes: Arc::new(AtomicUsize::new(0)),
                published: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn published(&self) -> Vec<Item> {
            self.published.lock().unwrap().clone()
        }

        fn config_file(&self) -> PathBuf {
            self.tmp.path().join("cfg/config.toml")
        }

        fn touch(&self, rel: &str) -> PathBuf {
            let p = self.home.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"x").unwrap();
            p
        }

        fn mime(&self) -> MimeDb {
            let dir = self.tmp.path().join("mime");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("globs2"),
                "50:image/png:*.png\n50:text/plain:*.txt\n",
            )
            .unwrap();
            // Every icon name is in the theme: no dependence on the machine's themes.
            MimeDb::from_mime_dirs(&[dir])
                .with_icon_lookup(|name| Some(PathBuf::from(format!("/icons/{name}.svg"))))
        }

        /// The module, started on this home with the machine's git config left out and no
        /// watch (the folders and the config file are not changed once it runs); returns once
        /// `ready` is indexed.
        fn start(&self, ready: &Path) -> FilesModule {
            self.start_with(ready, Options::default())
        }

        fn start_with(&self, ready: &Path, opts: Options) -> FilesModule {
            self.start_watching(ready, unwatched(opts))
        }

        /// `start_with`, following the folders and the config file as the launcher does,
        /// with a short debounce.
        fn start_watching(&self, ready: &Path, opts: Options) -> FilesModule {
            let mut module = self.module();
            module.begin(Options {
                global_ignore: false,
                debounce: Duration::from_millis(20),
                ..opts
            });
            wait_for("the index", || module.indexed(ready));
            module
        }

        /// The module on this home, not started; its wake-ups are counted in `wakes`.
        fn module(&self) -> FilesModule {
            let config = FilesConfig {
                config_file: self.config_file(),
                data_dir: self.tmp.path().join("data"),
                home: self.home.clone(),
                thumbnail_root: self.thumbnail_root(),
                recent_file: None,
            };
            let mut module =
                FilesModule::with_parts(config, Box::new(self.recorder.clone()), Some(self.mime()));
            let wakes = self.wakes.clone();
            module.refresh = Arc::new(Refresh::new(Box::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            })));
            let pin_wakes = self.pin_wakes.clone();
            module.pins_changed = Arc::new(Refresh::new(Box::new(move || {
                pin_wakes.fetch_add(1, Ordering::SeqCst);
            })));
            let published = self.published.clone();
            module.publish = Box::new(move |items| *published.lock().unwrap() = items);
            module
        }

        fn thumbnail_root(&self) -> PathBuf {
            self.tmp.path().join("thumbnails")
        }
    }

    /// No folder and no config file watched: what a test does not change needs no watch, and
    /// on macOS no watch spares the queue for fseventsd (see `live::fsevents_gate`).
    fn unwatched(opts: Options) -> Options {
        Options {
            watch_cap: 0,
            watch_config: false,
            ..opts
        }
    }

    impl FilesModule {
        fn indexed(&self, path: &Path) -> bool {
            self.live
                .as_ref()
                .is_some_and(|live| live.read(|i| i.id_of(path).is_some()))
        }

        /// The files and folders of the root answer for `query`, without its fallback.
        fn root(&mut self, query: &str) -> Vec<Item> {
            let items = self.root_answer(query);
            items.into_iter().filter(|i| i.kind.is_path()).collect()
        }

        /// The whole root answer for `query`, the fallback first when there are files.
        fn root_answer(&mut self, query: &str) -> Vec<Item> {
            self.search_with(query, &[]).unwrap().items
        }
    }

    fn ids(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.id.as_str()).collect()
    }

    fn action_ids(item: &Item) -> Vec<&str> {
        item.actions.iter().map(|a| a.id.as_str()).collect()
    }

    #[test]
    fn root_answers_need_three_characters() {
        let env = Env::new();
        let fire = env.touch("fire.txt");
        let mut module = env.start(&fire);
        assert_eq!(ids(&module.root("fir")), [item_id(&fire).as_str()]);
        assert!(module.root("fi").is_empty());
        assert!(module.root("  fi  ").is_empty());
        assert!(module.root("").is_empty());
    }

    #[test]
    fn root_answers_are_capped_at_three() {
        let env = Env::new();
        for n in 0..5 {
            env.touch(&format!("fire{n}.txt"));
        }
        let last = env.home.join("fire4.txt");
        let mut module = env.start(&last);
        wait_for("all five", || {
            (0..5).all(|n| module.indexed(&env.home.join(format!("fire{n}.txt"))))
        });
        assert_eq!(module.root("fire").len(), 3);
    }

    #[test]
    fn root_answer_leads_with_the_fallback_that_opens_the_screen_with_the_query() {
        let env = Env::new();
        let fire = env.touch("fire.txt");
        let mut module = env.start(&fire);
        let answer = module.root_answer(" fire ");
        assert_eq!(
            ids(&answer),
            ["files/more", item_id(&fire).as_str()],
            "the fallback, then the file"
        );
        let more = &answer[0];
        assert_eq!(more.kind, ItemKind::Fallback);
        let effects = module.run_action(more, "open").unwrap();
        let [Effect::PushView(View::List(view))] = &effects[..] else {
            panic!("{effects:?}");
        };
        assert_eq!(view.query, "fire");
        assert_eq!(
            view.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            [local_part(&item_id(&fire))]
        );
        // No files, no fallback.
        assert!(module.root_answer("zzzq").is_empty());
    }

    #[test]
    fn in_root_false_answers_nothing() {
        let env = Env::new();
        fs::write(env.config_file(), "[files]\nin_root = false\n").unwrap();
        let fire = env.touch("fire.txt");
        let mut module = env.start(&fire);
        assert!(module.root("fire").is_empty());
    }

    #[test]
    fn file_item_shape() {
        let env = Env::new();
        let fire = env.touch("docs/fire.txt");
        let mut module = env.start(&fire);
        let items = module.root("fire");
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.id, item_id(&fire));
        assert_eq!(item.kind, ItemKind::File);
        assert_eq!(item.keywords, ["~/docs/fire.txt"]);
        let mut expected = vec!["open"];
        let mut keys = vec![None];
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            expected.push(PREVIEW_ACTION);
            keys.push(None);
        }
        expected.extend(["reveal", "copy-path"]);
        if cfg!(target_os = "linux") {
            expected.push("open-with");
        }
        expected.push(PIN_ACTION);
        assert_eq!(action_ids(item), expected);
        let shortcuts: Vec<Option<&str>> =
            item.actions.iter().map(|a| a.shortcut.as_deref()).collect();
        keys.extend([Some("ctrl+shift+f"), Some("ctrl+shift+c")]);
        if cfg!(target_os = "linux") {
            keys.push(Some("ctrl+o"));
        }
        keys.push(Some("mod+shift+p"));
        assert_eq!(shortcuts, keys);
        assert!(
            item.actions
                .iter()
                .all(|a| a.hotkey().is_none_or(|k| k.is_ok()))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn package_is_shown_as_a_file() {
        let env = Env::new();
        let inner = env.touch("apps/Fireworks.app/Contents/Info.plist");
        let app = env.home.join("apps/Fireworks.app");
        let mut module = env.start(&app);
        assert!(!module.indexed(&inner));
        let items = module.root("fireworks");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, item_id(&app));
        assert_eq!(items[0].kind, ItemKind::File);
    }

    #[test]
    fn a_folder_not_downloaded_is_a_file_when_it_has_an_extension() {
        // No such paths exist: the system's test is not asked for them.
        assert!(shown_as_file(Path::new("/nowhere/Game.app"), true, true));
        assert!(!shown_as_file(Path::new("/nowhere/Photos"), true, true));
        assert!(shown_as_file(Path::new("/nowhere/notes"), false, true));
        assert!(!shown_as_file(Path::new("/nowhere/Game.app"), true, false));
    }

    #[test]
    fn folder_item_has_kind_folder() {
        let env = Env::new();
        let inner = env.touch("projects/firebird/readme.txt");
        let mut module = env.start(&inner);
        let items = module.root("firebird");
        let folder = items
            .iter()
            .find(|i| i.id == item_id(&env.home.join("projects/firebird")))
            .expect("the folder is found");
        assert_eq!(folder.kind, ItemKind::Folder);
    }

    /// The preview of `item`, from the root list.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn preview_of(module: &mut FilesModule, item: &Item) -> tomakast_core::Preview {
        let effects = module.run_action(item, PREVIEW_ACTION).unwrap();
        let [Effect::Preview(preview)] = &effects[..] else {
            panic!("not a lone preview: {effects:?}");
        };
        (**preview).clone()
    }

    /// Not downloaded, as the index found it or as the disk says now: the preview says so,
    /// and on Linux shows the type icon without reading the file.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn preview_reports_dataless() {
        let env = Env::new();
        let walked = env.touch("docs/fire-walked.txt");
        let now = env.touch("docs/fire-now.txt");
        let plain = env.touch("docs/fire-plain.txt");
        let fetched = env.touch("docs/fire-fetched.txt");
        let mut module = env.start(&walked);
        wait_for("all four", || {
            module.indexed(&now) && module.indexed(&plain) && module.indexed(&fetched)
        });
        module.live.as_ref().unwrap().write_index(|i| {
            i.set_cloud(&walked);
            i.set_cloud(&fetched);
        });
        // The disk cannot say of `walked`: the index's flag holds. `fetched` was downloaded
        // since the index looked: the disk's answer wins.
        module.dataless_at =
            |path| (!path.ends_with("fire-walked.txt")).then(|| path.ends_with("fire-now.txt"));
        for (path, dataless) in [
            (&walked, true),
            (&now, true),
            (&plain, false),
            (&fetched, false),
        ] {
            // The root list shows three files: each is looked for by its own name.
            let name = path.file_stem().unwrap().to_str().unwrap();
            let items = module.root(name);
            let item = items.iter().find(|i| i.id == item_id(path)).unwrap();
            let preview = preview_of(&mut module, item);
            assert_eq!(preview.dataless, dataless, "{}", path.display());
            if cfg!(target_os = "macos") {
                assert_eq!(preview.body, tomakast_core::PreviewBody::System);
            } else if dataless {
                assert!(
                    matches!(preview.body, tomakast_core::PreviewBody::Info(_)),
                    "{:?}",
                    preview.body
                );
            } else {
                assert_eq!(preview.body, tomakast_core::PreviewBody::Text("x".into()));
            }
        }
    }

    /// On macOS Quick Look draws the file: the module reads only its metadata.
    #[cfg(target_os = "macos")]
    #[test]
    fn preview_on_macos_is_system() {
        use std::os::unix::fs::PermissionsExt;
        let env = Env::new();
        let fire = env.touch("docs/fire.txt");
        let dir = env.home.join("docs/firebird");
        fs::create_dir_all(&dir).unwrap();
        let mut module = env.start(&fire);
        wait_for("the folder", || module.indexed(&dir));
        // Unreadable: a preview that opened it would fail.
        fs::set_permissions(&fire, fs::Permissions::from_mode(0o000)).unwrap();
        let items = module.root("fire");
        let item = |path: &Path| items.iter().find(|i| i.id == item_id(path)).unwrap();
        let file = preview_of(&mut module, item(&fire));
        let meta = fs::symlink_metadata(&fire).unwrap();
        assert_eq!(
            file,
            tomakast_core::Preview {
                path: fire.clone(),
                title: "fire.txt".into(),
                size: Some(1),
                modified: index::mtime_secs(&meta),
                created: Some(
                    meta.created()
                        .unwrap()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_secs() as i64
                ),
                dataless: false,
                body: tomakast_core::PreviewBody::System,
            }
        );
        let folder = preview_of(&mut module, item(&dir));
        assert_eq!(folder.size, None);
        assert_eq!(folder.title, "firebird");
        assert_eq!(folder.body, tomakast_core::PreviewBody::System);
    }

    /// With `[files] builtin_preview` on, macOS previews as Linux does: text, a folder's
    /// entries, and an info card with the system's icon of the file for the rest; a change of
    /// the switch applies to the next preview.
    #[cfg(target_os = "macos")]
    #[test]
    fn builtin_preview_on_macos_reads_like_linux() {
        use tomakast_core::PreviewBody;
        let env = Env::new();
        fs::write(env.config_file(), "[files]\nbuiltin_preview = true\n").unwrap();
        let fire = env.touch("docs/fire.txt");
        fs::write(&fire, "hello fire\n").unwrap();
        let other = env.touch("docs/fireplace.bin");
        let dir = env.home.join("docs/firebird");
        fs::create_dir_all(dir.join("nest")).unwrap();
        fs::write(dir.join("a.txt"), b"x").unwrap();
        let app = env.home.join("docs/firetruck.app");
        fs::create_dir_all(app.join("Contents")).unwrap();
        // The config file changes below.
        let mut module = env.start_watching(&fire, Options::default());
        wait_for("all four", || {
            module.indexed(&dir) && module.indexed(&other) && module.indexed(&app)
        });
        wait_for("the switch read", || {
            module.builtin_preview.load(Ordering::Relaxed)
        });
        let items = module.root("fire");
        let item = |path: &Path| {
            items
                .iter()
                .find(|i| i.id == item_id(path))
                .unwrap()
                .clone()
        };
        assert_eq!(
            preview_of(&mut module, &item(&fire)).body,
            PreviewBody::Text("hello fire\n".into())
        );
        assert_eq!(
            preview_of(&mut module, &item(&dir)).body,
            PreviewBody::Entries(vec!["nest".into(), "a.txt".into()])
        );
        assert!(
            matches!(
                preview_of(&mut module, &item(&other)).body,
                PreviewBody::Info(_)
            ),
            "an unknown file is an info card"
        );
        // A package is one file, not its insides.
        let trucks = module.root("firetruck");
        let truck = trucks
            .iter()
            .find(|i| i.id == item_id(&app))
            .expect("the app is found");
        assert!(
            matches!(preview_of(&mut module, truck).body, PreviewBody::Info(_)),
            "a package is an info card"
        );
        // Off again: Quick Look draws the next one.
        fs::write(env.config_file(), "[files]\nbuiltin_preview = false\n").unwrap();
        wait_for("the switch read again", || {
            !module.builtin_preview.load(Ordering::Relaxed)
        });
        assert_eq!(
            preview_of(&mut module, &item(&fire)).body,
            PreviewBody::System
        );
    }

    #[test]
    fn copy_path_copies_and_toasts() {
        let env = Env::new();
        let fire = env.touch("fire.txt");
        let mut module = env.start(&fire);
        let item = module.root("fire").remove(0);
        let effects = module.run_action(&item, "copy-path").unwrap();
        assert_eq!(effects.len(), 2, "{effects:?}");
        assert_eq!(effects[0], Effect::CopyText(fire.display().to_string()));
        assert!(
            matches!(
                &effects[1],
                Effect::Toast(Toast {
                    kind: ToastKind::Success,
                    ..
                })
            ),
            "{effects:?}"
        );
    }

    #[test]
    fn open_and_reveal_hand_the_path_over_and_close() {
        let env = Env::new();
        let fire = env.touch("fire.txt");
        let mut module = env.start(&fire);
        let item = module.root("fire").remove(0);
        assert_eq!(
            module.run_action(&item, "open").unwrap(),
            [Effect::CloseWindow]
        );
        assert_eq!(
            *env.recorder.opened.lock().unwrap(),
            std::slice::from_ref(&fire)
        );
        assert_eq!(module.state.opened[&fire].count, 1);
        assert_eq!(
            module.run_action(&item, "reveal").unwrap(),
            [Effect::CloseWindow]
        );
        assert_eq!(*env.recorder.revealed.lock().unwrap(), [fire]);
    }

    #[test]
    fn open_of_a_vanished_file_fails_with_a_toast() {
        let env = Env::new();
        let fire = env.touch("docs/fire.txt");
        // No folder is watched: only the module's own report takes the entry out.
        let no_watcher = Options {
            watch_cap: 0,
            ..Options::default()
        };
        let mut module = env.start_with(&fire, no_watcher);
        let item = module.root("fire").remove(0);
        fs::remove_file(&fire).unwrap();
        for action in item.actions.iter().map(|a| a.id.as_str()) {
            let err = module.run_action(&item, action).unwrap_err().to_string();
            assert_eq!(err, "File not found: ~/docs/fire.txt", "{action}");
        }
        assert!(env.recorder.opened.lock().unwrap().is_empty());
        assert!(env.recorder.revealed.lock().unwrap().is_empty());
        wait_for("the entry to leave the index", || !module.indexed(&fire));
    }

    #[cfg(unix)]
    #[test]
    fn opens_a_file_with_a_newline_in_its_name() {
        use std::os::unix::ffi::OsStrExt;
        let env = Env::new();
        let odd = env.touch("odd\nfire.txt");
        let mut module = env.start(&odd);
        let item = module.root("fire").remove(0);
        assert_eq!(item.id, item_id(&odd));
        module.run_action(&item, "open").unwrap();
        let opened = env.recorder.opened.lock().unwrap();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].as_os_str().as_bytes(), odd.as_os_str().as_bytes());
    }

    /// The module with `pins` written in the config file, started on `ready`, and the pins
    /// it read published.
    fn start_pinned(env: &Env, pins: &[&str], ready: &Path) -> FilesModule {
        let list: Vec<String> = pins.iter().map(|p| format!("{p:?}")).collect();
        fs::write(env.config_file(), format!("pins = [{}]\n", list.join(", "))).unwrap();
        let mut module = env.start(ready);
        module.on_wake(PINS).unwrap();
        module
    }

    #[test]
    fn publishes_existing_file_pins() {
        let env = Env::new();
        let a = env.touch("a.txt");
        let mut module = start_pinned(&env, &["file:~/a.txt", "file:~/gone.txt"], &a);
        let published = env.published();
        assert_eq!(ids(&published), ["files/search", item_id(&a).as_str()]);
        // The pin is the item a search finds, pinned.
        assert_eq!(published[1], module.root("a.txt")[0]);
        assert!(action_ids(&published[1]).contains(&UNPIN_ACTION));
    }

    #[test]
    fn deleted_pin_unpublished() {
        let env = Env::new();
        let a = env.touch("a.txt");
        let mut module = start_pinned(&env, &["file:~/a.txt"], &a);
        assert_eq!(
            ids(&env.published()),
            ["files/search", item_id(&a).as_str()]
        );
        let asked = env.pin_wakes.load(Ordering::SeqCst);
        fs::remove_file(&a).unwrap();
        // No folder is watched: the batch the watcher would report.
        module.live.as_ref().unwrap().recheck(&a);
        wait_for("a republish", || {
            env.pin_wakes.load(Ordering::SeqCst) > asked
        });
        module.on_wake(PINS).unwrap();
        assert_eq!(ids(&env.published()), ["files/search"]);
    }

    #[test]
    fn pin_action_replies_effect() {
        let env = Env::new();
        let a = env.touch("a.txt");
        let mut module = env.start(&a);
        let item = module.root("a.txt").remove(0);
        assert_eq!(
            module.run_action(&item, PIN_ACTION).unwrap(),
            [Effect::Pin(PinEdit::Pin("file:~/a.txt".to_string()))]
        );
    }

    #[test]
    fn a_move_steps_over_every_pin_in_the_root_list_and_files_on_the_screen() {
        let env = Env::new();
        let a = env.touch("a.txt");
        let mut module = start_pinned(&env, &["file:~/a.txt"], &a);
        let entry = "file:~/a.txt".to_string();
        let item = module.root("a.txt").remove(0);
        assert_eq!(
            module.run_action(&item, PIN_UP_ACTION).unwrap(),
            [Effect::Pin(PinEdit::Move {
                entry: entry.clone(),
                up: true,
                scope: PinScope::All
            })]
        );
        module.run_action(&command_item(), "open").unwrap();
        let effects = module
            .on_view_event(
                &ViewId(screen::VIEW_ID.to_string()),
                ViewEvent::ActionChosen {
                    row_id: local_part(&item.id).to_string(),
                    action_id: PIN_DOWN_ACTION.to_string(),
                },
            )
            .unwrap();
        assert_eq!(
            effects,
            [Effect::Pin(PinEdit::Move {
                entry,
                up: false,
                scope: PinScope::Files
            })]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_pinned_link_is_the_link() {
        let env = Env::new();
        let real = env.touch("real.txt");
        let link = env.home.join("link.txt");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut module = start_pinned(&env, &["file:~/link.txt"], &link);
        let published = env.published();
        assert_eq!(ids(&published), ["files/search", item_id(&link).as_str()]);
        assert_eq!(published[1].title, "link.txt");
        let row = module.root("link").remove(0);
        assert_eq!(row.id, item_id(&link));
        assert!(action_ids(&row).contains(&UNPIN_ACTION));
    }

    /// Waits for the module to ask for a republish after `asked` asks, then republishes until
    /// it publishes `want` (a walk may ask first).
    fn republished(module: &mut FilesModule, env: &Env, asked: usize, want: &[&str]) {
        wait_for("a republish", || {
            env.pin_wakes.load(Ordering::SeqCst) > asked
        });
        let deadline = Instant::now() + PATIENCE;
        loop {
            module.on_wake(PINS).unwrap();
            if ids(&env.published()) == want {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "published {:?}",
                ids(&env.published())
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_config_reload_republishes_the_pins() {
        let env = Env::new();
        let a = env.touch("a.txt");
        fs::write(env.config_file(), "").unwrap();
        // The config file followed; no folder watched.
        let mut module = env.start_watching(
            &a,
            Options {
                watch_cap: 0,
                ..Options::default()
            },
        );
        module.on_wake(PINS).unwrap();
        assert_eq!(ids(&env.published()), ["files/search"]);

        let asked = env.pin_wakes.load(Ordering::SeqCst);
        fs::write(env.config_file(), "pins = [\"file:~/a.txt\"]\n").unwrap();
        republished(
            &mut module,
            &env,
            asked,
            &["files/search", item_id(&a).as_str()],
        );

        let asked = env.pin_wakes.load(Ordering::SeqCst);
        fs::write(env.config_file(), "pins = []\n").unwrap();
        republished(&mut module, &env, asked, &["files/search"]);
    }

    #[test]
    fn a_pin_whose_file_is_gone_is_unpinned_and_moved() {
        let env = Env::new();
        let a = env.touch("a.txt");
        let mut module = start_pinned(&env, &["file:~/a.txt"], &a);
        let item = module.root("a.txt").remove(0);
        fs::remove_file(&a).unwrap();
        let entry = "file:~/a.txt".to_string();
        assert_eq!(
            module.run_action(&item, UNPIN_ACTION).unwrap(),
            [Effect::Pin(PinEdit::Unpin(entry.clone()))]
        );
        assert_eq!(
            module.run_action(&item, PIN_DOWN_ACTION).unwrap(),
            [Effect::Pin(PinEdit::Move {
                entry,
                up: false,
                scope: PinScope::All
            })]
        );
    }

    /// `config.toml` cannot hold such a path.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_path_that_is_not_utf8_offers_no_pin() {
        use std::os::unix::ffi::OsStrExt;
        let env = Env::new();
        let odd = env.home.join(OsStr::from_bytes(b"fire\xff.txt"));
        fs::write(&odd, b"x").unwrap();
        let mut module = env.start(&odd);
        let item = module.root("fire").remove(0);
        assert_eq!(item.id, item_id(&odd));
        assert!(!action_ids(&item).iter().any(|id| id.starts_with('\u{1}')));
        assert!(module.run_action(&item, PIN_ACTION).is_err());
    }

    #[test]
    fn remembers_the_last_items_handed_out() {
        let mut handed = Handed::default();
        let path = |n: usize| PathBuf::from(format!("/h/{n}"));
        let id = |n: usize| item_id(&path(n));
        for n in 0..REMEMBERED {
            handed.remember(id(n), path(n));
        }
        // Handed out again: now the newest, so not the next to go.
        for _ in 0..3 * REMEMBERED {
            handed.remember(id(0), path(0));
        }
        handed.remember(id(REMEMBERED), path(REMEMBERED));
        assert_eq!(handed.get(&id(0)), Some(path(0).as_path()));
        assert_eq!(handed.get(&id(1)), None);
        assert_eq!(handed.get(&id(2)), Some(path(2).as_path()));
        assert_eq!(handed.paths.len(), REMEMBERED);
        assert!(handed.order.len() <= 2 * REMEMBERED + 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reveal_asks_the_file_manager_then_opens_the_folder() {
        use tomakast_module_apps::{FileManager, FileManagerError};

        struct Fm(bool, Mutex<Vec<String>>);
        impl FileManager for Fm {
            fn show_items(&self, uris: &[String]) -> Result<(), FileManagerError> {
                self.1.lock().unwrap().extend_from_slice(uris);
                if self.0 {
                    Ok(())
                } else {
                    Err(FileManagerError::Unavailable("no service".into()))
                }
            }
        }

        let file = Path::new("/home/u/My Docs/a b.txt");
        for works in [true, false] {
            let fm = Fm(works, Mutex::new(Vec::new()));
            let mut opened = Vec::new();
            reveal::reveal_with(file, &fm, &mut |dir| {
                opened.push(dir.to_path_buf());
                Ok(())
            })
            .unwrap();
            assert_eq!(
                *fm.1.lock().unwrap(),
                ["file:///home/u/My%20Docs/a%20b.txt"]
            );
            let expected: &[PathBuf] = if works {
                &[]
            } else {
                &[PathBuf::from("/home/u/My Docs")]
            };
            assert_eq!(opened, expected, "service works: {works}");
        }
    }

    /// A file in iCloud Drive reads as Finder shows it, in its subtitle, the path the engine
    /// matches and the message when it is gone.
    #[cfg(target_os = "macos")]
    #[test]
    fn icloud_file_reads_as_finder() {
        let env = Env::new();
        let report = env.touch("Library/Mobile Documents/com~apple~CloudDocs/Work/report.pdf");
        let no_watcher = Options {
            watch_cap: 0,
            ..Options::default()
        };
        let mut module = env.start_with(&report, no_watcher);
        let items = module.root("report");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].keywords, ["iCloud Drive/Work/report.pdf"]);
        fs::remove_file(&report).unwrap();
        let err = module
            .run_action(&items[0], "open")
            .unwrap_err()
            .to_string();
        assert_eq!(err, "File not found: iCloud Drive › Work › report.pdf");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_home_reached_through_a_link_is_still_shown_as_tilde() {
        let env = Env::new();
        let fire = env.touch("docs/fire.txt");
        let link = env.tmp.path().join("home-link");
        std::os::unix::fs::symlink(&env.home, &link).unwrap();
        let config = FilesConfig {
            config_file: env.config_file(),
            data_dir: env.tmp.path().join("data"),
            home: link,
            thumbnail_root: env.thumbnail_root(),
            recent_file: None,
        };
        let mut module =
            FilesModule::with_parts(config, Box::new(env.recorder.clone()), Some(env.mime()));
        module.begin(unwatched(Options {
            global_ignore: false,
            ..Options::default()
        }));
        wait_for("the index", || module.indexed(&fire));
        let items = module.root("fire");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].keywords, ["~/docs/fire.txt"]);
    }

    #[test]
    fn without_a_home_folder_nothing_starts() {
        let env = Env::new();
        env.touch("fire.txt");
        for home in ["", "relative/home"] {
            let config = FilesConfig {
                config_file: env.config_file(),
                data_dir: env.tmp.path().join("data"),
                home: PathBuf::from(home),
                thumbnail_root: PathBuf::from(".cache/thumbnails"),
                recent_file: Some(PathBuf::from(".local/share/recently-used.xbel")),
            };
            let mut module =
                FilesModule::with_parts(config, Box::new(env.recorder.clone()), Some(env.mime()));
            module.begin(Options {
                global_ignore: false,
                ..Options::default()
            });
            assert!(module.live.is_none(), "{home:?}");
            assert!(module.root("fire").is_empty());
            assert_eq!(
                module.run_action(&command_item(), "open").unwrap(),
                [Effect::Toast(Toast {
                    kind: ToastKind::Error,
                    title: "File search needs a home folder".into(),
                    message: None,
                })]
            );
        }
    }

    #[test]
    fn search_command_item() {
        let item = command_item();
        assert_eq!(item.id.as_str(), "files/search");
        assert_eq!(item.kind, ItemKind::Command);
        assert_eq!(action_ids(&item), ["open"]);
    }

    /// The "Search Files" screen, driven as the UI drives it.
    mod screen_events {
        use super::*;
        use crate::screen::{TOGGLE, VIEW_ID};
        use crate::state::{Layout, State};
        use tomakast_core::{
            FieldKind, FieldValue, FormView, ListLayout, ListView, View, ViewEvent, ViewId,
        };

        fn view_id() -> ViewId {
            ViewId(VIEW_ID.to_string())
        }

        fn data_dir(env: &Env) -> PathBuf {
            env.tmp.path().join("data")
        }

        fn local(path: &Path) -> String {
            item_id(path).as_str()["files/".len()..].to_string()
        }

        fn list(effect: &Effect) -> &ListView {
            match effect {
                Effect::PushView(View::List(v)) | Effect::UpdateView(View::List(v)) => v,
                other => panic!("not a list view: {other:?}"),
            }
        }

        fn row_ids(view: &ListView) -> Vec<&str> {
            view.rows.iter().map(|r| r.id.as_str()).collect()
        }

        impl FilesModule {
            fn push_screen(&mut self) -> ListView {
                let effects = self.run_action(&command_item(), "open").unwrap();
                assert_eq!(effects.len(), 1, "{effects:?}");
                assert!(matches!(effects[0], Effect::PushView(_)), "{effects:?}");
                list(&effects[0]).clone()
            }

            fn send(&mut self, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
                self.on_view_event(&view_id(), event)
            }

            fn type_in(&mut self, revision: u64, text: &str) -> ListView {
                let effects = self
                    .send(ViewEvent::QueryChanged {
                        revision,
                        text: text.to_string(),
                        readings: Vec::new(),
                    })
                    .unwrap();
                assert_eq!(effects.len(), 1, "{effects:?}");
                assert!(matches!(effects[0], Effect::UpdateView(_)), "{effects:?}");
                list(&effects[0]).clone()
            }

            fn choose(&mut self, row_id: &str, action_id: &str) -> anyhow::Result<Vec<Effect>> {
                self.send(ViewEvent::ActionChosen {
                    row_id: row_id.to_string(),
                    action_id: action_id.to_string(),
                })
            }
        }

        #[test]
        fn empty_query_lists_recent() {
            let env = Env::new();
            let old = env.touch("docs/old.txt");
            let new = env.touch("new.txt");
            let mut module = env.start(&old);
            wait_for("both files", || module.indexed(&new));
            // Opened through the launcher: listed first.
            let item = module.root("old.txt").remove(0);
            module.run_action(&item, "open").unwrap();

            let pushed = module.push_screen();
            let ids = row_ids(&pushed);
            assert_eq!(ids[0], local(&old), "{ids:?}");
            assert!(ids.contains(&local(&new).as_str()), "{ids:?}");
            // Typing and clearing the field lists them again.
            module.type_in(1, "new");
            assert_eq!(row_ids(&module.type_in(2, "")), ids);
        }

        /// `10/2` or `2+2` in the launcher is arithmetic for calc, not a file name: the root
        /// list gets no files for a query without a letter, the screen still searches it.
        #[test]
        fn queries_without_a_letter_get_no_root_files() {
            let env = Env::new();
            let half = env.touch("10/2.txt");
            let sum = env.touch("2+2.txt");
            let mut module = env.start(&half);
            wait_for("both files", || module.indexed(&sum));
            for query in ["10/2", "2+2", " 1/3 ", "2026"] {
                assert!(module.root(query).is_empty(), "{query:?}");
            }
            assert_eq!(ids(&module.root("10/2.t")), [item_id(&half).as_str()]);
            module.push_screen();
            assert_eq!(row_ids(&module.type_in(1, "10/2")), [local(&half)]);
            assert_eq!(row_ids(&module.type_in(2, "2+2")), [local(&sum)]);
        }

        #[test]
        fn query_changed_answers_with_the_same_revision() {
            let env = Env::new();
            let fire = env.touch("fire.txt");
            env.touch("water.txt");
            let mut module = env.start(&fire);
            module.push_screen();
            let answer = module.type_in(7, "fire");
            assert_eq!(answer.revision, 7);
            assert_eq!(answer.query, "fire");
            // The module searches; the core does not filter its rows again.
            assert_eq!(answer.search, tomakast_core::SearchMode::Module);
            assert_eq!(row_ids(&answer), [local(&fire)]);
            assert_eq!(answer.layout, ListLayout::Rows);
            // The layout is part of every answer, so typing never flips the grid back.
            module.choose(&local(&fire), TOGGLE).unwrap();
            let answer = module.type_in(8, "fir");
            assert_eq!(answer.revision, 8);
            assert_eq!(answer.layout, ListLayout::Grid { columns: 5 });
        }

        #[test]
        fn toggle_cycles_all_four_and_persists() {
            let env = Env::new();
            let fire = env.touch("fire.txt");
            let mut module = env.start(&fire);
            module.push_screen();
            module.type_in(3, "fire");

            let effects = module.choose(&local(&fire), TOGGLE).unwrap();
            assert_eq!(effects.len(), 1, "{effects:?}");
            assert!(matches!(effects[0], Effect::UpdateView(_)), "{effects:?}");
            let grid = list(&effects[0]);
            assert_eq!(grid.revision, 3);
            assert_eq!(grid.query, "fire");
            assert_eq!(grid.layout, ListLayout::Grid { columns: 5 });
            assert_eq!(row_ids(grid), [local(&fire)]);
            assert_eq!(State::load(&data_dir(&env)).layout, Layout::Grid);
            assert!(env.recorder.opened.lock().unwrap().is_empty());

            // A new run starts in the grid.
            let mut again = env.start(&fire);
            assert_eq!(again.push_screen().layout, ListLayout::Grid { columns: 5 });

            let effects = module.choose(&local(&fire), TOGGLE).unwrap();
            assert_eq!(list(&effects[0]).layout, ListLayout::Justified);
            assert_eq!(State::load(&data_dir(&env)).layout, Layout::Rows);

            let effects = module.choose(&local(&fire), TOGGLE).unwrap();
            assert_eq!(list(&effects[0]).layout, ListLayout::Masonry { columns: 5 });
            assert_eq!(State::load(&data_dir(&env)).layout, Layout::Columns);

            let effects = module.choose(&local(&fire), TOGGLE).unwrap();
            assert_eq!(list(&effects[0]).layout, ListLayout::Rows);
            assert_eq!(State::load(&data_dir(&env)).layout, Layout::List);
        }

        #[test]
        fn show_as_columns_jumps_there() {
            let env = Env::new();
            let fire = env.touch("fire.txt");
            let mut module = env.start(&fire);
            module.push_screen();
            module.type_in(3, "fire");

            let effects = module
                .choose(&local(&fire), crate::screen::SHOW_COLUMNS)
                .unwrap();
            assert_eq!(effects.len(), 1, "{effects:?}");
            assert_eq!(list(&effects[0]).layout, ListLayout::Masonry { columns: 5 });
            assert_eq!(State::load(&data_dir(&env)).layout, Layout::Columns);
            assert!(env.recorder.opened.lock().unwrap().is_empty());
        }

        #[test]
        fn open_from_screen_records_usage_with_the_screen_query() {
            let env = Env::new();
            let fire = env.touch("fire.txt");
            let mut module = env.start(&fire);
            module.push_screen();
            module.type_in(1, "fi");
            module.type_in(2, "Fir");
            let effects = module.choose(&local(&fire), "open").unwrap();
            assert_eq!(
                effects,
                [
                    Effect::RecordUsage {
                        item: item_id(&fire),
                        query: "Fir".into(),
                    },
                    Effect::CloseWindow,
                ]
            );
            assert_eq!(
                *env.recorder.opened.lock().unwrap(),
                std::slice::from_ref(&fire)
            );
            assert_eq!(module.state.opened[&fire].count, 1);
            // Kept for the next run.
            assert_eq!(State::load(&data_dir(&env)).opened[&fire].count, 1);
        }

        #[test]
        fn screen_has_no_minimum_and_caps_at_100() {
            let env = Env::new();
            for n in 0..105 {
                env.touch(&format!("f{n}.txt"));
            }
            let mut module = env.start(&env.home.join("f104.txt"));
            wait_for("all files", || {
                (0..105).all(|n| module.indexed(&env.home.join(format!("f{n}.txt"))))
            });
            module.push_screen();
            assert_eq!(module.type_in(1, "f").rows.len(), 100);
            // One character is enough here (the root list wants three).
            assert!(module.root("f").is_empty());
            assert_eq!(module.type_in(3, "").rows.len(), 100);
        }

        #[test]
        fn screen_actions_on_a_file() {
            let env = Env::new();
            let fire = env.touch("docs/fire.txt");
            let no_watcher = Options {
                watch_cap: 0,
                ..Options::default()
            };
            let mut module = env.start_with(&fire, no_watcher);
            module.push_screen();
            let row = local(&fire);
            assert_eq!(row_ids(&module.type_in(1, "fire")), [row.as_str()]);
            assert_eq!(
                module.choose(&row, "reveal").unwrap(),
                [Effect::CloseWindow]
            );
            assert_eq!(
                *env.recorder.revealed.lock().unwrap(),
                std::slice::from_ref(&fire)
            );
            assert!(matches!(
                &module.choose(&row, "copy-path").unwrap()[0],
                Effect::CopyText(text) if *text == fire.display().to_string()
            ));
            assert!(module.choose("0123", "open").is_err());
            fs::remove_file(&fire).unwrap();
            let err = module.choose(&row, "open").unwrap_err().to_string();
            assert_eq!(err, "File not found: ~/docs/fire.txt");
            assert!(env.recorder.opened.lock().unwrap().is_empty());
        }

        /// A preview, from the root list or the screen, keeps the window open and is not an
        /// open: nothing is launched, counted or ranked.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        #[test]
        fn preview_never_closes_the_window() {
            let env = Env::new();
            let fire = env.touch("docs/fire.txt");
            let mut module = env.start(&fire);
            let item = module.root("fire").remove(0);
            let preview = preview_of(&mut module, &item);
            assert_eq!(preview.path, fire);
            assert_eq!(preview.title, "fire.txt");
            assert_eq!(preview.size, Some(1));
            assert!(!preview.dataless);
            let body = if cfg!(target_os = "macos") {
                tomakast_core::PreviewBody::System
            } else {
                tomakast_core::PreviewBody::Text("x".into())
            };
            assert_eq!(preview.body, body);

            module.push_screen();
            let listed = module.type_in(1, "fire");
            if cfg!(any(target_os = "linux", target_os = "macos")) {
                // The screen's rows offer it right after Open, as the root list's do.
                assert_eq!(listed.rows[0].actions[1].id, PREVIEW_ACTION);
            }
            let effects = module.choose(&local(&fire), PREVIEW_ACTION).unwrap();
            assert!(
                matches!(&effects[..], [Effect::Preview(p)] if **p == preview),
                "{effects:?}"
            );
            assert!(env.recorder.opened.lock().unwrap().is_empty());
            assert!(module.state.opened.is_empty());
        }

        #[test]
        fn screen_fills_in_when_the_first_walk_ends() {
            let env = Env::new();
            let fire = env.touch("fire.txt");
            // The first walk waits for the test.
            let (release, gate) = std::sync::mpsc::channel::<()>();
            let gate = Mutex::new(gate);
            let mut module = env.module();
            module.begin(unwatched(Options {
                global_ignore: false,
                walk: Box::new(move |rules| {
                    let _ = gate.lock().unwrap().recv_timeout(PATIENCE);
                    crate::index::FileIndex::walk(rules)
                }),
                ..Options::default()
            }));
            let pushed = module.push_screen();
            assert!(pushed.rows.is_empty());
            assert!(pushed.busy, "no index yet: the busy line shows");
            let typed = module.type_in(3, "fir");
            assert!(typed.rows.is_empty());
            assert!(typed.busy);
            assert_eq!(env.wakes.load(Ordering::SeqCst), 0);

            release.send(()).unwrap();
            wait_for("the wake-up", || env.wakes.load(Ordering::SeqCst) > 0);
            let effects = module.on_wake(REFRESH).unwrap();
            assert_eq!(effects.len(), 1, "{effects:?}");
            assert!(matches!(effects[0], Effect::UpdateView(_)), "{effects:?}");
            let view = list(&effects[0]);
            assert_eq!((view.query.as_str(), view.revision), ("fir", 3));
            assert!(!view.busy, "the index is in: no busy line");
            assert_eq!(view.layout, ListLayout::Rows);
            assert_eq!(row_ids(view), [local(&fire)]);

            // Closed: a wake-up shows nothing.
            module.send(ViewEvent::Closed).unwrap();
            assert!(module.on_wake(REFRESH).unwrap().is_empty());
        }

        #[test]
        fn root_list_is_busy_until_the_first_walk_ends_then_asked_again() {
            let env = Env::new();
            let fire = env.touch("fire.txt");
            let (release, gate) = std::sync::mpsc::channel::<()>();
            let gate = Mutex::new(gate);
            let mut module = env.module();
            module.begin(unwatched(Options {
                global_ignore: false,
                walk: Box::new(move |rules| {
                    let _ = gate.lock().unwrap().recv_timeout(PATIENCE);
                    crate::index::FileIndex::walk(rules)
                }),
                ..Options::default()
            }));
            // A query files are not asked about is not busy.
            assert!(!module.search_with("fi", &[]).unwrap().busy);
            assert!(!module.search_with("10/2", &[]).unwrap().busy);
            let waiting = module.search_with("fir", &[]).unwrap();
            assert!(waiting.busy, "no index yet: the busy line shows");
            assert!(waiting.items.is_empty());

            release.send(()).unwrap();
            wait_for("the wake-up", || env.wakes.load(Ordering::SeqCst) > 0);
            // No screen open: only the root list is asked again.
            let effects = module.on_wake(REFRESH).unwrap();
            assert_eq!(effects, [Effect::SearchAgain]);
            let answer = module.search_with("fir", &[]).unwrap();
            assert!(!answer.busy);
            assert!(answer.items.iter().any(|item| item.id == item_id(&fire)));
            // Asked again once only.
            assert!(module.on_wake(REFRESH).unwrap().is_empty());
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn grid_shows_thumbnails_and_makes_missing_ones() {
            let env = Env::new();
            let pic = env.home.join("pic.png");
            image::RgbImage::from_pixel(600, 300, image::Rgb([9, 9, 9]))
                .save(&pic)
                .unwrap();
            let doc = env.touch("pic notes.txt");
            let mut module = env.start(&pic);
            wait_for("both files", || module.indexed(&doc));
            // The first walk's wake-up, served while no screen is open: nothing to show.
            wait_for("the first walk's wake-up", || {
                env.wakes.load(Ordering::SeqCst) == 1
            });
            assert!(module.on_wake(REFRESH).unwrap().is_empty());
            module.push_screen();

            // The list asks for no thumbnail.
            let listed = module.type_in(1, "pic");
            assert_eq!(listed.rows.len(), 2);
            assert_eq!(module.thumbs.as_ref().unwrap().requested(), 0);
            let theme_icon = |name: &str| Some(Icon::File(format!("/icons/{name}.svg").into()));
            assert!(
                listed.rows.iter().all(
                    |r| r.icon == theme_icon("image-png") || r.icon == theme_icon("text-plain")
                ),
                "{:?}",
                listed.rows
            );

            // The grid asks for the picture's, and shows its type icon meanwhile.
            let effects = module.choose(&local(&pic), TOGGLE).unwrap();
            let grid = list(&effects[0]);
            assert_eq!(grid.layout, ListLayout::Grid { columns: 5 });
            let icon_of = |view: &ListView, path: &Path| {
                view.rows
                    .iter()
                    .find(|r| r.id == local(path))
                    .unwrap()
                    .icon
                    .clone()
            };
            assert_eq!(icon_of(grid, &pic), theme_icon("image-png"));
            assert_eq!(module.thumbs.as_ref().unwrap().requested(), 1);

            wait_for("the wake-up", || env.wakes.load(Ordering::SeqCst) == 2);
            let effects = module.on_wake(REFRESH).unwrap();
            assert_eq!(effects.len(), 1, "{effects:?}");
            let updated = list(&effects[0]);
            assert_eq!((updated.query.as_str(), updated.revision), ("pic", 1));
            assert_eq!(updated.layout, ListLayout::Grid { columns: 5 });
            let thumb = env
                .thumbnail_root()
                .join("x-large")
                .join(crate::thumbs::thumbnail_name(&pic));
            assert_eq!(icon_of(updated, &pic), Some(Icon::File(thumb.clone())));
            assert_eq!(icon_of(updated, &doc), theme_icon("text-plain"));
            assert_eq!(image::image_dimensions(&thumb).unwrap(), (512, 256));
            // One thumbnail, one wake-up; the refresh asks for nothing new.
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(env.wakes.load(Ordering::SeqCst), 2);
            assert_eq!(module.thumbs.as_ref().unwrap().queued(), 0);
        }

        /// The grid shows a package (an `.rtfd`) as a file, with its thumbnail: one is asked
        /// for, but not for a package not downloaded (it might be), nor for a folder.
        #[cfg(target_os = "macos")]
        #[test]
        fn grid_asks_for_a_packages_thumbnail_unless_dataless() {
            let env = Env::new();
            let notes = env.home.join("docs/Notes.rtfd");
            let old = env.home.join("docs/Old.rtfd");
            let folder = env.home.join("docs/rtfd things");
            for dir in [&notes, &old, &folder] {
                fs::create_dir_all(dir).unwrap();
            }
            let mut module = env.start(&notes);
            wait_for("all three", || {
                module.indexed(&old) && module.indexed(&folder)
            });
            module.dataless_at = |path| Some(path.ends_with("Old.rtfd"));
            module.thumbs = Some(crate::thumbs::Thumbs::held(env.thumbnail_root()));
            module.push_screen();
            let listed = module.type_in(1, "rtfd");
            assert_eq!(listed.rows.len(), 3);
            module.choose(&local(&notes), TOGGLE).unwrap();
            assert_eq!(module.thumbs.as_ref().unwrap().queued_paths(), [notes]);
        }

        /// The icon and kind follow the disk, not only the index: a folder that went dataless
        /// since the index looked (a package iCloud evicted) is a file asked by its type, which
        /// reads nothing of it, and wears the cloud mark.
        #[cfg(target_os = "macos")]
        #[test]
        fn a_folder_found_dataless_now_is_asked_by_type() {
            let env = Env::new();
            let draft = env.home.join("Draft.zzz");
            fs::create_dir_all(&draft).unwrap();
            let plain = env.touch("draft notes.txt");
            let mut module = env.start(&plain);
            wait_for("the folder", || module.indexed(&draft));
            module.dataless_at = |path| Some(path.ends_with("Draft.zzz"));
            let by_type =
                tomakast_platform::file_icons::FileIcons::new(env.tmp.path().join("probe"))
                    .icon(&draft, true, true, &env.home)
                    .and_then(|png| png.file_name().map(|n| n.to_owned()));
            let check = |kind: Option<ItemKind>, icon: &Option<Icon>| {
                if let Some(kind) = kind {
                    assert_eq!(kind, ItemKind::File);
                }
                let Some(Icon::InCloud(inner)) = icon else {
                    panic!("no cloud mark: {icon:?}");
                };
                let Icon::File(png) = &**inner else {
                    panic!("{inner:?}");
                };
                assert_eq!(png.file_name().map(|n| n.to_owned()), by_type);
            };
            // A file on this Mac has no mark.
            let unmarked = |icon: &Option<Icon>| {
                assert!(!matches!(icon, Some(Icon::InCloud(_))), "{icon:?}");
            };
            let items = module.root("draft");
            assert_eq!(items.len(), 2);
            let item = |path: &Path| items.iter().find(|i| i.id == item_id(path)).unwrap();
            check(Some(item(&draft).kind), &item(&draft).icon);
            unmarked(&item(&plain).icon);

            module.push_screen();
            let listed = module.type_in(1, "draft");
            let row = |path: &Path| listed.rows.iter().find(|r| r.id == local(path)).unwrap();
            check(None, &row(&draft).icon);
            unmarked(&row(&plain).icon);
        }

        #[test]
        fn closed_forgets_the_query() {
            let env = Env::new();
            let fire = env.touch("fire.txt");
            env.touch("water.txt");
            let mut module = env.start(&fire);
            module.push_screen();
            module.type_in(4, "fire");
            assert!(module.send(ViewEvent::Closed).unwrap().is_empty());
            // A later toggle answers for an empty field at the pushed revision.
            let effects = module.choose(&local(&fire), TOGGLE).unwrap();
            let view = list(&effects[0]);
            assert_eq!((view.query.as_str(), view.revision), ("", 0));
            assert_eq!(view.rows.len(), 2);
            // Events of another view are not the screen's.
            let other = ViewId("files/other".into());
            assert!(
                module
                    .on_view_event(&other, ViewEvent::Closed)
                    .unwrap()
                    .is_empty()
            );
        }

        // The filter bar.

        fn button<'a>(view: &'a ListView, id: &str) -> &'a tomakast_core::ToolbarButton {
            view.filters.iter().find(|b| b.id == id).unwrap()
        }

        fn labels(view: &ListView) -> Vec<&str> {
            view.filters.iter().map(|b| b.label.as_str()).collect()
        }

        /// The file's modification time set to `secs`.
        fn modified_at(path: &Path, secs: i64) {
            fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(UNIX_EPOCH + Duration::from_secs(secs as u64))
                .unwrap();
        }

        /// 2023-11-14 22:13:20 UTC.
        const THEN: i64 = 1_700_000_000;

        impl FilesModule {
            /// Chooses `option` in the menu of `button`: the screen comes back.
            fn pick(&mut self, button: &str, option: &str) -> ListView {
                let effects = self.choose(option, button).unwrap();
                assert_eq!(effects.len(), 1, "{effects:?}");
                assert!(matches!(effects[0], Effect::UpdateView(_)), "{effects:?}");
                list(&effects[0]).clone()
            }

            fn submit(&mut self, form: &str, values: &[(&str, FieldValue)]) -> Vec<Effect> {
                let values = values
                    .iter()
                    .map(|(id, v)| (id.to_string(), v.clone()))
                    .collect();
                self.on_view_event(&ViewId(form.into()), ViewEvent::FormSubmitted { values })
                    .unwrap()
            }

            /// The screen as the refresh after a form sends it.
            fn refreshed(&mut self) -> ListView {
                let effects = self.on_wake(REFRESH).unwrap();
                assert_eq!(effects.len(), 1, "{effects:?}");
                assert!(matches!(effects[0], Effect::UpdateView(_)), "{effects:?}");
                list(&effects[0]).clone()
            }
        }

        fn pushed_form(effects: &[Effect]) -> &FormView {
            match effects {
                [Effect::PushView(View::Form(form))] => form,
                other => panic!("not a pushed form: {other:?}"),
            }
        }

        fn updated_form(effects: &[Effect]) -> &FormView {
            match effects {
                [Effect::UpdateView(View::Form(form))] => form,
                other => panic!("not a form update: {other:?}"),
            }
        }

        fn text(s: &str) -> FieldValue {
            FieldValue::Text(s.into())
        }

        fn date(s: Option<&str>) -> FieldValue {
            FieldValue::Date(s.map(str::to_string))
        }

        #[test]
        fn choosing_kind_pdf_resends_rows_of_pdfs_only() {
            let env = Env::new();
            let a = env.touch("a.pdf");
            let b = env.touch("notes/b.pdf");
            let txt = env.touch("a.txt");
            let mut module = env.start(&a);
            wait_for("every file", || module.indexed(&b) && module.indexed(&txt));
            let pushed = module.push_screen();
            assert_eq!(pushed.filters.len(), 5);

            let shown = module.pick(screen::KIND, "kind:pdf");
            let mut ids = row_ids(&shown);
            ids.sort_unstable();
            let mut pdfs = [local(&a), local(&b)];
            pdfs.sort_unstable();
            assert_eq!(ids, pdfs);
            let kind = button(&shown, screen::KIND);
            assert_eq!(kind.selected.as_deref(), Some("kind:pdf"));
            // Typing keeps the filter.
            assert_eq!(row_ids(&module.type_in(1, "a")), [local(&a)]);
            let again = module.type_in(2, "a");
            assert_eq!(
                button(&again, screen::KIND).selected.as_deref(),
                Some("kind:pdf")
            );
        }

        #[test]
        fn choosing_sort_date_twice_reverses_it_and_the_label() {
            let env = Env::new();
            let old = env.touch("old.txt");
            let new = env.touch("new.txt");
            modified_at(&old, THEN);
            let mut module = env.start(&old);
            wait_for("both files", || module.indexed(&new));
            module.push_screen();
            module.type_in(1, "txt");
            let at = |view: &ListView, path: &Path| {
                row_ids(view)
                    .iter()
                    .position(|id| *id == local(path))
                    .unwrap()
            };

            let newest = module.pick(screen::SORT, "sort:newest");
            assert!(at(&newest, &new) < at(&newest, &old));
            let oldest = module.pick(screen::SORT, "sort:newest");
            assert!(at(&oldest, &old) < at(&oldest, &new));
            assert_eq!(oldest.revision, 1);
            // Another key starts unreversed.
            let name = module.pick(screen::SORT, "sort:name");
            assert_eq!(row_ids(&name), [local(&new), local(&old)]);
        }

        // Pins on the screen.

        #[test]
        fn pins_lead_screen() {
            let env = Env::new();
            let a = env.touch("a.txt");
            let b = env.touch("b.txt");
            let c = env.touch("c.txt");
            let d = env.touch("d.txt");
            let mut module = start_pinned(&env, &["file:~/b.txt", "file:~/a.txt"], &a);
            wait_for("every file", || {
                [&b, &c, &d].iter().all(|p| module.indexed(p))
            });
            module.push_screen();
            let shown = module.pick(screen::SORT, "sort:name");
            let ids = row_ids(&shown);
            assert_eq!(ids[..2], [local(&b), local(&a)], "{ids:?}");
            let pinned: Vec<bool> = shown.rows.iter().map(|r| r.pinned).collect();
            assert!(pinned[..2].iter().all(|p| *p) && !pinned[2..].iter().any(|p| *p));
            // The sort orders the rows below the pins, which are not among them.
            let rest = &shown.rows[2..];
            assert!(rest.iter().any(|r| r.id == local(&c)), "{ids:?}");
            let titles: Vec<&str> = rest.iter().map(|r| r.title.as_str()).collect();
            assert!(titles.is_sorted(), "{titles:?}");
            assert!(!rest.iter().any(|r| r.id == local(&a) || r.id == local(&b)));
        }

        #[test]
        fn query_filters_pins() {
            let env = Env::new();
            let a = env.touch("a.txt");
            let b = env.touch("b.txt");
            let first = env.touch("0a.txt");
            let mut module = start_pinned(&env, &["file:~/b.txt", "file:~/a.txt"], &a);
            wait_for("every file", || {
                module.indexed(&b) && module.indexed(&first)
            });
            module.push_screen();
            module.pick(screen::SORT, "sort:name");
            // `0a.txt` sorts first, but the pin that matches leads; the one that does not goes.
            assert_eq!(row_ids(&module.type_in(1, "a")), [local(&a), local(&first)]);
        }

        #[test]
        fn kind_filter_applies_to_pins() {
            let env = Env::new();
            let a = env.touch("a.txt");
            let pinned = env.home.join("zdir");
            let other = env.home.join("adir");
            fs::create_dir_all(&pinned).unwrap();
            fs::create_dir_all(&other).unwrap();
            let mut module = start_pinned(&env, &["file:~/a.txt", "file:~/zdir"], &a);
            wait_for("both folders", || {
                module.indexed(&pinned) && module.indexed(&other)
            });
            module.push_screen();
            module.pick(screen::SORT, "sort:name");
            let folders = module.pick(screen::KIND, "kind:folder");
            let ids = row_ids(&folders);
            assert_eq!(ids[0], local(&pinned), "{ids:?}");
            assert!(ids.contains(&local(&other).as_str()), "{ids:?}");
            assert!(!ids.contains(&local(&a).as_str()), "{ids:?}");
        }

        #[test]
        fn sections_only_with_pins() {
            let env = Env::new();
            let a = env.touch("a.txt");
            let mut module = env.start(&a);
            let pushed = module.push_screen();
            assert!(!pushed.rows.is_empty());
            assert!(pushed.rows.iter().all(|r| r.section.is_none()));
            assert!(
                module
                    .type_in(1, "a")
                    .rows
                    .iter()
                    .all(|r| r.section.is_none())
            );

            let env = Env::new();
            let a = env.touch("a.txt");
            let b = env.touch("b.txt");
            let mut module = start_pinned(&env, &["file:~/a.txt"], &a);
            wait_for("both files", || module.indexed(&b));
            let pushed = module.push_screen();
            assert!(pushed.rows.len() > 1);
            assert!(pushed.rows.iter().all(|r| r.section.is_some()));
            // The pin under one, the rest under another.
            assert_ne!(pushed.rows[0].section, pushed.rows[1].section);
            // The other layouts have none.
            let effects = module.choose(&local(&a), TOGGLE).unwrap();
            assert!(list(&effects[0]).rows.iter().all(|r| r.section.is_none()));
        }

        /// A row's moves step over the file pins only: the first file pin has no Move Up, the
        /// last no Move Down, whatever other pins lie around them.
        #[test]
        fn screen_moves_only_where_they_move() {
            let env = Env::new();
            let a = env.touch("a.txt");
            let b = env.touch("b.txt");
            let mut module = start_pinned(
                &env,
                &["apps/x", "file:~/a.txt", "file:~/b.txt", "apps/y"],
                &a,
            );
            wait_for("both files", || module.indexed(&b));
            let shown = module.push_screen();
            let moves = |path: &Path| {
                let row = shown.rows.iter().find(|r| r.id == local(path)).unwrap();
                let has = |id: &str| row.actions.iter().any(|a| a.id == id);
                (has(PIN_UP_ACTION), has(PIN_DOWN_ACTION))
            };
            assert_eq!(moves(&a), (false, true));
            assert_eq!(moves(&b), (true, false));
        }

        /// One file pinned under two spellings is one row.
        #[test]
        fn a_pin_under_two_spellings_is_one_row() {
            let env = Env::new();
            let a = env.touch("a.txt");
            let full = format!("file:{}", a.display());
            let mut module = start_pinned(&env, &["file:~/a.txt", &full], &a);
            let shown = module.push_screen();
            let rows = row_ids(&shown);
            assert_eq!(
                rows.iter().filter(|id| **id == local(&a)).count(),
                1,
                "{rows:?}"
            );
        }

        /// A pin is kept by the screen's own match: a query typed on another keyboard layout,
        /// a parent part, and `/` alone as a blank field.
        #[test]
        fn pins_kept_by_the_screens_own_match() {
            let env = Env::new();
            let notes = env.touch("docs/notes.txt");
            let first = env.touch("docs/no0.txt");
            let other = env.touch("a.txt");
            let mut module =
                start_pinned(&env, &["file:~/docs/notes.txt", "file:~/gone.txt"], &notes);
            wait_for("every file", || {
                module.indexed(&first) && module.indexed(&other)
            });
            module.push_screen();
            // `no0.txt` sorts first, unless the pin leads.
            module.pick(screen::SORT, "sort:name");
            let lifted = [local(&notes), local(&first)];
            // "no" on the Russian layout.
            assert_eq!(row_ids(&module.type_in(1, "тщ")), lifted);
            assert_eq!(row_ids(&module.type_in(2, "docs/no")), lifted);
            // Blank: every pin, the missing one too.
            let blank = module.type_in(3, "/");
            let gone = local(&env.home.join("gone.txt"));
            assert_eq!(row_ids(&blank)[..2], [local(&notes), gone]);
            assert!(blank.rows[1].missing);
        }

        #[test]
        fn where_filter_applies_to_pins() {
            let env = Env::new();
            let inside = env.touch("docs/a.txt");
            let outside = env.touch("b.txt");
            let mut module = start_pinned(&env, &["file:~/b.txt", "file:~/docs/a.txt"], &inside);
            wait_for("both files", || module.indexed(&outside));
            module.push_screen();
            let docs = env.home.join("docs");
            let shown = module.pick(screen::WHERE, docs.to_str().unwrap());
            assert_eq!(row_ids(&shown), [local(&inside)]);
        }

        /// A folder's size is unknown: a pinned one under a size sort shows none.
        #[test]
        fn a_pinned_folder_shows_no_size() {
            let env = Env::new();
            let a = env.touch("dir/a.txt");
            let mut module = start_pinned(&env, &["file:~/dir"], &a);
            module.push_screen();
            let largest = module.pick(screen::SORT, "sort:largest");
            let dir = local(&env.home.join("dir"));
            assert_eq!(largest.rows[0].id, dir);
            assert!(largest.rows[0].accessories.is_empty());
            // A file shows its size.
            assert!(largest.rows.iter().any(|r| !r.accessories.is_empty()));
        }

        #[test]
        fn missing_pin_only_on_the_empty_field() {
            let env = Env::new();
            let a = env.touch("a.txt");
            let gone = env.home.join("gone.txt");
            let mut module = start_pinned(&env, &["file:~/gone.txt"], &a);
            let pushed = module.push_screen();
            let row = &pushed.rows[0];
            assert_eq!(row.id, local(&gone));
            assert!(row.missing);
            // Nothing to open: Enter does nothing, and it can still be unpinned.
            let actions: Vec<&str> = row.actions.iter().map(|a| a.id.as_str()).collect();
            assert!(!actions.contains(&"open"), "{actions:?}");
            assert_eq!(
                module.choose(&row.id, UNPIN_ACTION).unwrap(),
                [Effect::Pin(PinEdit::Unpin("file:~/gone.txt".to_string()))]
            );
            // A query or a filter hides it.
            let typed = module.type_in(1, "g");
            assert!(!row_ids(&typed).contains(&local(&gone).as_str()));
            module.type_in(2, "");
            let filtered = module.pick(screen::KIND, "kind:text");
            assert!(!row_ids(&filtered).contains(&local(&gone).as_str()));
        }

        #[test]
        fn a_pin_deleted_under_the_open_screen_shows_missing() {
            let env = Env::new();
            let a = env.touch("a.txt");
            let mut module = start_pinned(&env, &["file:~/a.txt"], &a);
            assert!(!module.push_screen().rows[0].missing);
            fs::remove_file(&a).unwrap();
            // The republish a watcher batch with the file asks for.
            let effects = module.on_wake(PINS).unwrap();
            let row = &list(&effects[0]).rows[0];
            assert_eq!(row.id, local(&a));
            assert!(row.missing);
        }

        #[test]
        fn custom_date_range_form_sets_the_filter() {
            let env = Env::new();
            let old = env.touch("old.txt");
            let new = env.touch("new.txt");
            modified_at(&old, THEN);
            let mut module = env.start(&old);
            wait_for("both files", || module.indexed(&new));
            module.utc_offset = |_| 0;
            module.push_screen();
            // The refresh the first walk asked for is served.
            module.on_wake(REFRESH).unwrap();

            let effects = module.choose("date:custom", screen::DATE).unwrap();
            let form = pushed_form(&effects);
            assert_eq!(form.id, ViewId(screen::DATE_FORM.into()));
            let fields: Vec<(&str, &FieldKind)> = form
                .fields
                .iter()
                .map(|f| (f.id.as_str(), &f.kind))
                .collect();
            assert_eq!(
                fields,
                [
                    ("from", &FieldKind::Date { value: None }),
                    ("to", &FieldKind::Date { value: None })
                ]
            );

            // An empty `from`: up to the end of that day.
            let wakes = env.wakes.load(Ordering::SeqCst);
            let effects = module.submit(
                screen::DATE_FORM,
                &[("from", date(None)), ("to", date(Some("2023-11-14")))],
            );
            assert_eq!(effects, [Effect::PopView]);
            assert_eq!(env.wakes.load(Ordering::SeqCst), wakes + 1);
            let until = module.refreshed();
            assert_eq!(
                button(&until, screen::DATE).selected.as_deref(),
                Some("date:custom")
            );
            assert_eq!(row_ids(&until), [local(&old)]);

            // The form opens on the range set.
            let effects = module.choose("date:custom", screen::DATE).unwrap();
            assert_eq!(
                pushed_form(&effects).fields[1].kind,
                FieldKind::Date {
                    value: Some("2023-11-14".into())
                }
            );
            module.submit(
                screen::DATE_FORM,
                &[("from", date(Some("2023-11-15"))), ("to", date(None))],
            );
            let from = module.refreshed();
            assert!(row_ids(&from).contains(&local(&new).as_str()));
            assert!(!row_ids(&from).contains(&local(&old).as_str()));

            // `to` before `from` is refused.
            let effects = module.submit(
                screen::DATE_FORM,
                &[
                    ("from", date(Some("2023-11-15"))),
                    ("to", date(Some("2023-11-14"))),
                ],
            );
            let form = updated_form(&effects);
            assert!(form.fields[1].error.is_some(), "{form:?}");
            assert_eq!(
                form.fields[0].kind,
                FieldKind::Date {
                    value: Some("2023-11-15".into())
                }
            );
        }

        #[test]
        fn custom_size_range_rejects_min_above_max_with_a_form_error() {
            let env = Env::new();
            let big = env.home.join("big.bin");
            fs::write(&big, vec![0u8; 2_000_000]).unwrap();
            let small = env.touch("small.txt");
            let mut module = env.start(&big);
            wait_for("both files", || module.indexed(&small));
            module.push_screen();

            let effects = module.choose("size:custom", screen::SIZE).unwrap();
            let form = pushed_form(&effects);
            assert_eq!(form.id, ViewId(screen::SIZE_FORM.into()));
            let ids: Vec<&str> = form.fields.iter().map(|f| f.id.as_str()).collect();
            assert_eq!(ids, ["min", "max"]);
            assert!(
                form.fields
                    .iter()
                    .all(|f| matches!(&f.kind, FieldKind::Text { value, .. } if value.is_empty()))
            );

            let effects =
                module.submit(screen::SIZE_FORM, &[("min", text("5")), ("max", text("2"))]);
            let form = updated_form(&effects);
            assert_eq!(form.id, ViewId(screen::SIZE_FORM.into()));
            assert_eq!(form.fields[0].error, None);
            assert!(form.fields[1].error.is_some(), "{form:?}");
            assert!(matches!(&form.fields[0].kind, FieldKind::Text { value, .. } if value == "5"));
            // Nothing changed.
            let toggled = module.choose(&local(&big), TOGGLE).unwrap();
            assert_eq!(button(list(&toggled[0]), screen::SIZE).label, "Any size");

            let effects =
                module.submit(screen::SIZE_FORM, &[("min", text("-1")), ("max", text(""))]);
            assert!(updated_form(&effects).fields[0].error.is_some());

            let effects = module.submit(
                screen::SIZE_FORM,
                &[("min", text(" 1,5 ")), ("max", text(""))],
            );
            assert_eq!(effects, [Effect::PopView]);
            let over = module.refreshed();
            assert_eq!(button(&over, screen::SIZE).label, "Over 1.5 MB");
            assert!(button(&over, screen::SIZE).active);
            assert_eq!(row_ids(&over), [local(&big)]);
        }

        #[test]
        fn choose_folder_with_an_indexed_path_scopes_results() {
            let env = Env::new();
            let inside = env.touch("docs/a.txt");
            let outside = env.touch("b.txt");
            let elsewhere = env.tmp.path().join("elsewhere");
            fs::create_dir_all(&elsewhere).unwrap();
            fs::write(elsewhere.join("c.txt"), b"x").unwrap();
            let mut module = env.start(&inside);
            wait_for("both files", || module.indexed(&outside));
            module.push_screen();

            // The UI sends the folder picked as the row id.
            let docs = env.home.join("docs");
            let shown = module.pick(screen::WHERE, docs.to_str().unwrap());
            assert_eq!(row_ids(&shown), [local(&inside)]);
            let place = button(&shown, screen::WHERE);
            assert_eq!(place.selected.as_deref(), Some("where:choose"));
            assert!(place.active);
            let typed = module.type_in(1, "txt");
            assert_eq!(row_ids(&typed), [local(&inside)]);

            // A folder the index does not hold is walked on the fly.
            module.pick(screen::WHERE, elsewhere.to_str().unwrap());
            let walked = module.walked();
            assert_eq!(row_ids(&walked), [local(&elsewhere.join("c.txt"))]);

            let all = module.pick(screen::WHERE, "where:everywhere");
            assert_eq!(all.rows.len(), 2, "{:?}", row_ids(&all));
            assert!(!button(&all, screen::WHERE).active);
        }

        /// A folder outside the home folder, the module's only root, holding `sub/a.pdf`,
        /// `b.txt`, and what the rules leave out: a dot file and a `node_modules` folder.
        fn outside_folder(env: &Env) -> PathBuf {
            let dir = env.tmp.path().join("elsewhere");
            for rel in ["sub/a.pdf", "b.txt", ".hidden.pdf", "node_modules/c.pdf"] {
                let p = dir.join(rel);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(&p, b"x").unwrap();
            }
            dir
        }

        fn sorted(mut ids: Vec<&str>) -> Vec<&str> {
            ids.sort_unstable();
            ids
        }

        impl FilesModule {
            /// Holds every folder walk before it adds what it found, until the guard of the
            /// mutex returned is dropped.
            fn hold_folder_walks(&mut self) -> Arc<Mutex<()>> {
                let gate = Arc::new(Mutex::new(()));
                self.walk_gate = Some(gate.clone());
                gate
            }

            /// The open screen's folder walk, without keeping it.
            fn folder_walk(&self) -> Option<std::sync::Weak<Walking>> {
                let walk = self.screen.as_ref()?.walk.as_ref()?;
                Some(Arc::downgrade(&walk.shared))
            }

            /// The screen as refreshed once the folder's walk has ended.
            fn walked(&mut self) -> ListView {
                let deadline = Instant::now() + PATIENCE;
                loop {
                    let view = self.refreshed();
                    if !view.busy {
                        return view;
                    }
                    assert!(Instant::now() < deadline, "timed out waiting for the walk");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }

        #[test]
        fn folder_outside_index_is_walked_and_found() {
            let env = Env::new();
            let seed = env.touch("seed.txt");
            let elsewhere = outside_folder(&env);
            let mut module = env.start(&seed);
            let gate = module.hold_folder_walks();
            module.push_screen();

            let held = gate.lock().unwrap();
            let shown = module.pick(screen::WHERE, elsewhere.to_str().unwrap());
            assert!(shown.busy, "the walk is going on");
            assert!(shown.rows.is_empty(), "{:?}", row_ids(&shown));
            // Served, so the walk's own ask wakes the module again.
            assert!(module.refreshed().busy);
            let wakes = env.wakes.load(Ordering::SeqCst);
            drop(held);
            wait_for("a refresh", || env.wakes.load(Ordering::SeqCst) > wakes);

            let walked = module.walked();
            assert!(!walked.busy);
            // The folder itself is not among its results; dot files and built-in names are
            // left out as in the index.
            let (pdf, txt) = (elsewhere.join("sub/a.pdf"), elsewhere.join("b.txt"));
            assert_eq!(
                sorted(row_ids(&walked)),
                sorted(vec![
                    local(&pdf).as_str(),
                    local(&txt).as_str(),
                    local(&elsewhere.join("sub")).as_str()
                ])
            );

            // The other filters, the sort and the text apply to it.
            let pdfs = module.pick(screen::KIND, "kind:pdf");
            assert_eq!(row_ids(&pdfs), [local(&pdf)]);
            module.pick(screen::KIND, "kind:any");
            let typed = module.type_in(1, "b.t");
            assert_eq!(row_ids(&typed), [local(&txt)]);
            module.type_in(2, "");
            let named = module.pick(screen::SORT, "sort:name");
            assert_eq!(
                row_ids(&named),
                [
                    local(&pdf).as_str(),
                    local(&txt).as_str(),
                    local(&elsewhere.join("sub")).as_str()
                ]
            );
        }

        #[test]
        fn excluded_folder_under_a_root_is_walked() {
            let env = Env::new();
            fs::write(
                env.config_file(),
                "[files]\nexclude = [\"~/archive\", \"*.log\"]\n",
            )
            .unwrap();
            let seed = env.touch("seed.txt");
            let old = env.touch("archive/2020/old.pdf");
            env.touch("archive/2020/run.log");
            let mut module = env.start(&seed);
            assert!(!module.indexed(&old));
            module.push_screen();

            let archive = env.home.join("archive");
            module.pick(screen::WHERE, archive.to_str().unwrap());
            let walked = module.walked();
            // The exclusion of the folder chosen does not apply; the others still do.
            assert_eq!(
                sorted(row_ids(&walked)),
                sorted(vec![
                    local(&old).as_str(),
                    local(&archive.join("2020")).as_str()
                ])
            );
        }

        #[test]
        fn changing_scope_cancels_the_walk_and_drops_it() {
            let env = Env::new();
            let seed = env.touch("seed.txt");
            let elsewhere = outside_folder(&env);
            let mut module = env.start(&seed);
            let gate = module.hold_folder_walks();
            module.push_screen();

            let held = gate.lock().unwrap();
            module.pick(screen::WHERE, elsewhere.to_str().unwrap());
            let walk = module.folder_walk().expect("a walk");
            let all = module.pick(screen::WHERE, "where:everywhere");
            assert!(module.folder_walk().is_none(), "the screen let it go");
            assert_eq!(row_ids(&all), [local(&seed)]);
            drop(held);
            wait_for("the walk to end", || walk.upgrade().is_none());

            // Nothing of the old walk comes in later.
            let later = module.refreshed();
            assert_eq!(row_ids(&later), [local(&seed)]);
            assert!(!later.busy);

            // The same folder picked again is walked again.
            module.pick(screen::WHERE, elsewhere.to_str().unwrap());
            let again = module.folder_walk().expect("a walk");
            module.pick(screen::WHERE, elsewhere.to_str().unwrap());
            wait_for("the walk picked over to end", || again.upgrade().is_none());
            let walked = module.walked();
            assert_eq!(walked.rows.len(), 3, "{:?}", row_ids(&walked));

            // A new pick of another folder starts a walk of its own.
            let other = env.tmp.path().join("other");
            fs::create_dir_all(&other).unwrap();
            fs::write(other.join("d.txt"), b"x").unwrap();
            module.pick(screen::WHERE, elsewhere.to_str().unwrap());
            let first = module.folder_walk().expect("a walk");
            module.pick(screen::WHERE, other.to_str().unwrap());
            wait_for("the first walk to end", || first.upgrade().is_none());
            let walked = module.walked();
            assert_eq!(row_ids(&walked), [local(&other.join("d.txt"))]);
        }

        #[cfg(unix)]
        #[test]
        fn unreadable_folder_shows_an_empty_view_saying_so() {
            if crate::running_as_root() {
                return;
            }
            let env = Env::new();
            let seed = env.touch("seed.txt");
            let mut module = env.start(&seed);
            module.push_screen();

            let locked = env.tmp.path().join("locked");
            let _locked = crate::Locked::new(&locked);
            module.pick(screen::WHERE, locked.to_str().unwrap());
            let walked = module.walked();
            assert!(walked.rows.is_empty(), "{:?}", row_ids(&walked));
            assert_eq!(walked.title, "Can't read this folder");

            let all = module.pick(screen::WHERE, "where:everywhere");
            assert_eq!(all.title, "Search Files");
            assert_eq!(row_ids(&all), [local(&seed)]);
        }

        #[test]
        fn closing_the_screen_drops_the_temporary_index() {
            let env = Env::new();
            let seed = env.touch("seed.txt");
            let elsewhere = outside_folder(&env);
            let mut module = env.start(&seed);

            // Closed once the walk has ended.
            module.push_screen();
            module.pick(screen::WHERE, elsewhere.to_str().unwrap());
            module.walked();
            let walk = module.folder_walk().expect("a walk");
            module.send(ViewEvent::Closed).unwrap();
            wait_for("the index to go", || walk.upgrade().is_none());

            // Closed while it is going on.
            let gate = module.hold_folder_walks();
            module.push_screen();
            let held = gate.lock().unwrap();
            module.pick(screen::WHERE, elsewhere.to_str().unwrap());
            let walk = module.folder_walk().expect("a walk");
            module.send(ViewEvent::Closed).unwrap();
            drop(held);
            wait_for("the walk to end", || walk.upgrade().is_none());

            // Opened again: back to Everywhere, with no walk.
            let pushed = module.push_screen();
            assert!(module.folder_walk().is_none());
            assert!(!pushed.busy);
        }

        #[test]
        fn filters_reset_when_the_screen_opens_again() {
            let env = Env::new();
            let fire = env.touch("fire.pdf");
            let mut module = env.start(&fire);
            let defaults = labels(&module.push_screen()).join("|");

            module.pick(screen::KIND, "kind:pdf");
            module.pick(screen::SORT, "sort:name");
            module.send(ViewEvent::Closed).unwrap();
            let pushed = module.push_screen();
            assert_eq!(labels(&pushed).join("|"), defaults);
            assert!(pushed.filters.iter().all(|b| !b.active));

            // Opened again without closing (from the root list's fallback): reset too.
            module.pick(screen::KIND, "kind:pdf");
            let effects = module.run_action(&more_item("fire"), "open").unwrap();
            assert_eq!(labels(list(&effects[0])).join("|"), defaults);
        }

        #[test]
        fn where_lists_roots_only_when_more_than_home() {
            let root_ids = |view: &ListView| -> Vec<String> {
                button(view, screen::WHERE)
                    .options
                    .iter()
                    .filter(|o| o.id.starts_with("where:root:"))
                    .map(|o| format!("{} {}", o.id, o.title))
                    .collect()
            };
            let env = Env::new();
            let fire = env.touch("fire.txt");
            let mut module = env.start(&fire);
            assert!(root_ids(&module.push_screen()).is_empty());

            let env = Env::new();
            let fire = env.touch("fire.txt");
            let work = env.tmp.path().join("work");
            fs::create_dir_all(&work).unwrap();
            let plan = work.join("plan.txt");
            fs::write(&plan, b"x").unwrap();
            fs::write(
                env.config_file(),
                format!("[files]\nroots = [\"~\", {:?}]\n", work.to_str().unwrap()),
            )
            .unwrap();
            let mut module = env.start(&plan);
            wait_for("home", || module.indexed(&fire));
            let pushed = module.push_screen();
            // `~` is the Home folder, listed already.
            assert_eq!(
                root_ids(&pushed),
                [format!("where:root:1 {}", work.display())]
            );
            let shown = module.pick(screen::WHERE, "where:root:1");
            assert_eq!(row_ids(&shown), [local(&plan)]);
            let place = button(&shown, screen::WHERE);
            assert_eq!(place.selected.as_deref(), Some("where:root:1"));
            let home = module.pick(screen::WHERE, "where:home");
            assert_eq!(row_ids(&home), [local(&fire)]);
        }
    }
    #[cfg(target_os = "linux")]
    mod open_with_events {
        use super::*;
        use crate::open_with::{Backend, VIEW_ID};
        use tomakast_core::{View, ViewEvent, ViewId};
        use tomakast_module_apps::AppEntry;

        /// Installed applications given by the test; what is launched is recorded.
        #[derive(Clone, Default)]
        struct Fake {
            apps: Vec<(Item, AppEntry)>,
            default: Option<String>,
            launched: Arc<Mutex<Vec<(PathBuf, PathBuf)>>>,
        }

        impl Backend for Fake {
            fn apps(&self) -> Vec<(Item, AppEntry)> {
                self.apps.clone()
            }

            fn default_for(&self, _mime: &str) -> Option<String> {
                self.default.clone()
            }

            fn launch(&self, entry: &AppEntry, file: &Path) -> anyhow::Result<()> {
                self.launched
                    .lock()
                    .unwrap()
                    .push((entry.desktop_file.clone(), file.to_path_buf()));
                Ok(())
            }
        }

        fn app(desktop_id: &str, title: &str, mimes: &[&str]) -> (Item, AppEntry) {
            (
                Item {
                    id: ItemId::new("apps", desktop_id),
                    title: title.to_string(),
                    subtitle: None,
                    keywords: Vec::new(),
                    icon: None,
                    kind: ItemKind::Application,
                    source: None,
                    actions: Vec::new(),
                },
                AppEntry {
                    desktop_file: format!("/apps/{desktop_id}").into(),
                    exec: vec![title.to_lowercase()],
                    terminal: false,
                    working_dir: None,
                    mime_types: mimes.iter().map(|m| m.to_string()).collect(),
                },
            )
        }

        fn fake() -> Fake {
            Fake {
                apps: vec![
                    app("gwenview.desktop", "Gwenview", &["image/png"]),
                    app("kate.desktop", "Kate", &["text/plain"]),
                    app("okular.desktop", "Okular", &["image/png"]),
                ],
                ..Fake::default()
            }
        }

        fn view_id() -> ViewId {
            ViewId(VIEW_ID.to_string())
        }

        fn pushed(effects: &[Effect]) -> &tomakast_core::ListView {
            match effects {
                [Effect::PushView(View::List(v))] => v,
                other => panic!("not one pushed list: {other:?}"),
            }
        }

        fn choose(module: &mut FilesModule, row: &str) -> anyhow::Result<Vec<Effect>> {
            module.on_view_event(
                &view_id(),
                ViewEvent::ActionChosen {
                    row_id: row.to_string(),
                    action_id: "open".to_string(),
                },
            )
        }

        #[test]
        fn root_row_lists_the_apps_and_launches_without_recording_usage() {
            let env = Env::new();
            let pic = env.touch("pic.png");
            let backend = fake();
            let mut module = env.start(&pic);
            module.open_with_backend = Box::new(backend.clone());
            let item = module.root("pic").remove(0);
            let effects = module.run_action(&item, "open-with").unwrap();
            let view = pushed(&effects);
            assert_eq!(view.id.0, VIEW_ID);
            assert_eq!(view.title, "Open pic.png With");
            // The core filters the apps as one types.
            assert_eq!(view.search, tomakast_core::SearchMode::CoreFilter);
            let rows: Vec<&str> = view.rows.iter().map(|r| r.id.as_str()).collect();
            assert_eq!(rows, ["gwenview.desktop", "okular.desktop"]);
            // The root action already counted the use: only the module's own count follows.
            assert_eq!(
                choose(&mut module, "okular.desktop").unwrap(),
                [Effect::CloseWindow]
            );
            assert_eq!(
                *backend.launched.lock().unwrap(),
                [(PathBuf::from("/apps/okular.desktop"), pic.clone())]
            );
            assert!(env.recorder.opened.lock().unwrap().is_empty());
            assert_eq!(module.state.opened[&pic].count, 1);
            assert_eq!(
                State::load(&env.tmp.path().join("data")).opened[&pic].count,
                1
            );
        }

        #[test]
        fn screen_row_records_usage_for_the_screen_query() {
            let env = Env::new();
            let pic = env.touch("pic.png");
            let mut module = env.start(&pic);
            module.open_with_backend = Box::new(fake());
            module.run_action(&command_item(), "open").unwrap();
            module
                .on_view_event(
                    &ViewId(screen::VIEW_ID.to_string()),
                    ViewEvent::QueryChanged {
                        revision: 1,
                        text: "pi".into(),
                        readings: Vec::new(),
                    },
                )
                .unwrap();
            let row = item_id(&pic).as_str()["files/".len()..].to_string();
            let effects = module
                .on_view_event(
                    &ViewId(screen::VIEW_ID.to_string()),
                    ViewEvent::ActionChosen {
                        row_id: row,
                        action_id: "open-with".into(),
                    },
                )
                .unwrap();
            pushed(&effects);
            assert_eq!(
                choose(&mut module, "gwenview.desktop").unwrap(),
                [
                    Effect::RecordUsage {
                        item: item_id(&pic),
                        query: "pi".into(),
                    },
                    Effect::CloseWindow,
                ]
            );
        }

        #[test]
        fn the_default_application_leads() {
            let env = Env::new();
            let pic = env.touch("pic.png");
            let mut module = env.start(&pic);
            module.open_with_backend = Box::new(Fake {
                default: Some("okular.desktop".into()),
                ..fake()
            });
            let item = module.root("pic").remove(0);
            let effects = module.run_action(&item, "open-with").unwrap();
            let rows: Vec<&str> = pushed(&effects)
                .rows
                .iter()
                .map(|r| r.id.as_str())
                .collect();
            assert_eq!(rows, ["okular.desktop", "gwenview.desktop"]);
        }

        #[test]
        fn a_type_without_applications_toasts() {
            let env = Env::new();
            let doc = env.touch("doc.xyz");
            let mut module = env.start(&doc);
            module.open_with_backend = Box::new(fake());
            let item = module.root("doc").remove(0);
            assert_eq!(
                module.run_action(&item, "open-with").unwrap(),
                [Effect::Toast(Toast {
                    kind: ToastKind::Error,
                    title: "No application opens this type".into(),
                    message: None,
                })]
            );
            assert!(module.open_with.is_none());
        }

        #[test]
        fn a_vanished_file_fails_and_closing_forgets_the_file() {
            let env = Env::new();
            let pic = env.touch("pic.png");
            let backend = fake();
            let mut module = env.start_with(
                &pic,
                Options {
                    watch_cap: 0,
                    ..Options::default()
                },
            );
            module.open_with_backend = Box::new(backend.clone());
            let item = module.root("pic").remove(0);
            module.run_action(&item, "open-with").unwrap();
            fs::remove_file(&pic).unwrap();
            let err = choose(&mut module, "gwenview.desktop").unwrap_err();
            assert_eq!(err.to_string(), "File not found: ~/pic.png");
            assert!(backend.launched.lock().unwrap().is_empty());
            assert!(module.open_with.is_some());
            assert!(
                module
                    .on_view_event(&view_id(), ViewEvent::Closed)
                    .unwrap()
                    .is_empty()
            );
            assert!(module.open_with.is_none());
            // Nothing to launch for after the list is gone.
            assert!(choose(&mut module, "gwenview.desktop").unwrap().is_empty());
            let err = module.run_action(&item, "open-with").unwrap_err();
            assert_eq!(err.to_string(), "File not found: ~/pic.png");
        }

        #[test]
        fn an_unknown_row_is_an_error() {
            let env = Env::new();
            let pic = env.touch("pic.png");
            let mut module = env.start(&pic);
            module.open_with_backend = Box::new(fake());
            let item = module.root("pic").remove(0);
            module.run_action(&item, "open-with").unwrap();
            assert!(choose(&mut module, "kate.desktop").is_err());
        }
    }

    /// The module in the core, as the launcher runs it: root answers ranked by the engine
    /// against apps, opens recorded by the core.
    mod root_list {
        use super::*;
        use tomakast_core::Core;
        use tomakast_core::store::Store;
        use tomakast_core::testing::FakeModule;
        use tomakast_core::{CoreEvent, CoreUpdate, Hit, LocalNow, RankWeights};

        /// `FilesModule` as `Module::start` starts it, with the machine's git config left out.
        struct Isolated(FilesModule);

        impl Module for Isolated {
            fn id(&self) -> &str {
                self.0.id()
            }

            fn start(&mut self, ctx: ModuleContext) {
                self.0.start_with(
                    ctx,
                    unwatched(Options {
                        global_ignore: false,
                        ..Options::default()
                    }),
                );
            }

            fn is_dynamic_source(&self) -> bool {
                true
            }

            fn search_with(
                &mut self,
                query: &str,
                readings: &[QueryReading],
            ) -> anyhow::Result<SearchAnswer> {
                self.0.search_with(query, readings)
            }

            fn run_action(&mut self, item: &Item, action_id: &str) -> anyhow::Result<Vec<Effect>> {
                self.0.run_action(item, action_id)
            }

            fn on_wake(&mut self, token: u64) -> anyhow::Result<Vec<Effect>> {
                self.0.on_wake(token)
            }
        }

        fn now() -> LocalNow {
            LocalNow::from_unix_with_offset(unix_now(), 0)
        }

        fn app(local: &str, title: &str) -> Item {
            Item {
                id: ItemId::new("apps", local),
                title: title.to_string(),
                subtitle: None,
                keywords: Vec::new(),
                icon: None,
                kind: ItemKind::Application,
                source: None,
                actions: vec![Action {
                    id: "launch".to_string(),
                    title: "Open".to_string(),
                    shortcut: None,
                }],
            }
        }

        /// A core with `apps` from a fake `apps` module and, with `files`, the files module
        /// on `env`'s home; returns once every module published its items.
        fn core(env: &Env, apps: Vec<Item>, files: bool) -> Core {
            let mut core = Core::new(
                Store::open_in_memory().unwrap(),
                RankWeights::default(),
                now(),
            )
            .unwrap();
            core.register(Box::new(
                FakeModule::new(apps, || Ok(vec![Effect::CloseWindow])).with_id("apps"),
            ));
            if files {
                core.register(Box::new(Isolated(env.module())));
            }
            core.start_modules();
            let mut published = 0;
            let want = if files { 2 } else { 1 };
            while published < want {
                if let CoreUpdate::ItemsChanged = core.apply(next_event(&core), now()) {
                    published += 1;
                }
            }
            core
        }

        fn next_event(core: &Core) -> CoreEvent {
            let rx = core.events();
            let deadline = Instant::now() + PATIENCE;
            loop {
                if let Ok(ev) = rx.try_recv() {
                    return ev;
                }
                assert!(
                    Instant::now() < deadline,
                    "no core event within {PATIENCE:?}"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// A search result of generation `generation`, as the worker sends it.
        fn is_answer(ev: &CoreEvent, generation: u64) -> bool {
            match ev {
                CoreEvent::Instance { event, .. } => is_answer(event, generation),
                CoreEvent::SearchResults { generation: g, .. } => *g == generation,
                _ => false,
            }
        }

        /// Searches `query` and applies events until the files module's answer is ranked in.
        fn settle(core: &mut Core, query: &str) -> Vec<Hit> {
            let generation = core.search(query, now()).generation;
            loop {
                let ev = next_event(core);
                let answer = is_answer(&ev, generation);
                let update = core.apply(ev, now());
                if answer {
                    let CoreUpdate::Results(snapshot) = update else {
                        panic!("the answer was not ranked: {update:?}");
                    };
                    return snapshot.hits;
                }
            }
        }

        fn titles(hits: &[Hit]) -> Vec<&str> {
            hits.iter().map(|h| h.item.title.as_str()).collect()
        }

        /// Runs `action_id` on `item` for `query` and applies the reply.
        fn act(core: &mut Core, item: &ItemId, action_id: &str, query: &str) {
            let request = core.request_action(item, action_id, query).unwrap();
            loop {
                match core.apply(next_event(core), now()) {
                    CoreUpdate::ActionDone {
                        request: r,
                        effects,
                        ..
                    } if r == request => {
                        assert_eq!(effects, [Effect::CloseWindow]);
                        return;
                    }
                    CoreUpdate::ActionFailed {
                        request: r,
                        message,
                    } if r == request => {
                        panic!("{action_id} failed: {message}");
                    }
                    _ => {}
                }
            }
        }

        #[test]
        fn firefox_leads_until_the_file_is_opened_by_habit() {
            let env = Env::new();
            let fire = env.touch("fire.txt");
            let mut core = core(&env, vec![app("firefox", "Firefox")], true);
            // The first walk is in when the file is answered.
            let deadline = Instant::now() + PATIENCE;
            let hits = loop {
                let hits = settle(&mut core, "fire");
                if hits.iter().any(|h| h.item.kind == ItemKind::File) {
                    break hits;
                }
                assert!(Instant::now() < deadline, "fire.txt was never answered");
                std::thread::sleep(Duration::from_millis(20));
            };
            assert_eq!(titles(&hits), ["Firefox", "fire.txt"]);

            let file = hits[1].item.id.clone();
            assert_eq!(file, item_id(&fire));
            for _ in 0..3 {
                act(&mut core, &file, "open", "fire");
                // The root list is searched again before each open, as the user types again.
                settle(&mut core, "fire");
            }
            assert_eq!(
                env.recorder.opened.lock().unwrap().as_slice(),
                [fire.clone(), fire.clone(), fire.clone()]
            );
            assert_eq!(titles(&settle(&mut core, "fire")), ["fire.txt", "Firefox"]);
        }

        #[test]
        fn pinned_file_answers_once() {
            let env = Env::new();
            let a = env.touch("a.txt");
            let other = env.touch("b/a.txt");
            // `~` of the core is the user's own: it reads the pin by its full path.
            fs::write(env.config_file(), "pins = [\"file:~/a.txt\"]\n").unwrap();
            let mut core = core(&env, Vec::new(), true);
            core.set_pins(vec![format!("file:{}", a.display())]);
            let id = item_id(&a);
            let deadline = Instant::now() + PATIENCE;
            while !core.is_indexed(&id) {
                assert!(Instant::now() < deadline, "the pin was never published");
                core.apply(next_event(&core), now());
            }
            // The module's own answer holds the file too once the walk is in, with the other.
            let hits = loop {
                let hits = settle(&mut core, "a.txt");
                if hits.iter().any(|h| h.item.id == item_id(&other)) {
                    break hits;
                }
                assert!(Instant::now() < deadline, "a.txt was never answered");
                std::thread::sleep(Duration::from_millis(20));
            };
            assert_eq!(hits.iter().filter(|h| h.item.id == id).count(), 1);
        }

        /// The UI thread's time per keystroke, measured with the thread clock (Linux).
        #[cfg(target_os = "linux")]
        mod ui_thread {
            use super::*;

            /// Names of the synthetic apps, Latin and Cyrillic (as the core's
            /// `search_across_10k_under_5ms`).
            const APP_NAMES: &[&str] = &[
                "Firefox Web Browser",
                "Fire Application",
                "Files",
                "Calculator",
                "Flatpak Updater",
                "Office Suite",
                "Файлы",
                "Калькулятор",
                "Параметры системы",
                "Почта",
                "Яндекс Музыка",
            ];

            /// `n` synthetic apps, each with a title and a keyword.
            fn corpus(n: usize) -> Vec<Item> {
                (0..n)
                    .map(|i| Item {
                        keywords: vec![format!("{} {i}", APP_NAMES[(i * 7) % APP_NAMES.len()])],
                        ..app(
                            &format!("app-{i}"),
                            &format!("{} {i}", APP_NAMES[i % APP_NAMES.len()]),
                        )
                    })
                    .collect()
            }

            /// CPU time the calling thread used so far.
            fn thread_cpu() -> Duration {
                let mut now = libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                };
                // SAFETY: `clock_gettime` writes one `timespec` through a valid pointer to ours.
                let read = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
                assert_eq!(read, 0, "no thread clock");
                Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
            }

            const RUNS: usize = 50;

            /// Median and 95th percentile, in ms.
            fn spread(mut times: Vec<Duration>) -> (f64, f64) {
                times.sort_unstable();
                let ms = |d: Duration| d.as_secs_f64() * 1000.0;
                (
                    ms(times[times.len() / 2]),
                    ms(times[(times.len() * 95).div_ceil(100) - 1]),
                )
            }

            /// The UI thread's CPU time of `RUNS` searches for `query` and, with `answered`, of
            /// applying the files module's answer to each (the wait for it is not counted).
            fn keystrokes(
                core: &mut Core,
                query: &str,
                answered: bool,
            ) -> (Vec<Duration>, Vec<Duration>) {
                let mut searches = Vec::with_capacity(RUNS);
                let mut applies = Vec::with_capacity(RUNS);
                for _ in 0..RUNS {
                    let started = thread_cpu();
                    let generation = core.search(query, now()).generation;
                    searches.push(thread_cpu() - started);
                    if !answered {
                        continue;
                    }
                    loop {
                        let ev = next_event(core);
                        if !is_answer(&ev, generation) {
                            core.apply(ev, now());
                            continue;
                        }
                        let started = thread_cpu();
                        let update = core.apply(ev, now());
                        applies.push(thread_cpu() - started);
                        assert!(matches!(update, CoreUpdate::Results(_)));
                        break;
                    }
                }
                (searches, applies)
            }

            /// The UI thread's time per keystroke with and without the module, over the same apps:
            /// `Core::search`, and the re-rank each of the module's answers triggers (it answers
            /// every query, an empty answer below three characters). A measurement, not a gate of
            /// `just check` (a debug build on a busy machine). In a release build it asserts the
            /// 5 ms budget at the 95th percentile with 1,000 apps (three times this machine's), for
            /// the search and the re-rank together; 10,000 apps are a stress figure only, past the
            /// budget without the module too. Run: `cargo test --release -p tomakast-module-files
            /// -- --ignored --nocapture ui_thread_time`.
            #[test]
            #[ignore]
            fn ui_thread_time_per_keystroke() {
                let env = Env::new();
                for i in 0..2_000 {
                    env.touch(&format!("dir{}/file{i}.txt", i % 50));
                }
                env.touch("fire.txt");
                env.touch("firefox-notes.md");
                env.touch("Отчёт.pdf");
                for size in [1_000, 10_000] {
                    let apps = corpus(size);
                    let mut without = core(&env, apps.clone(), false);
                    let mut with = core(&env, apps, true);
                    let deadline = Instant::now() + PATIENCE;
                    while !settle(&mut with, "fire")
                        .iter()
                        .any(|h| h.item.kind == ItemKind::File)
                    {
                        assert!(Instant::now() < deadline, "the walk never ended");
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    println!(
                        "{size} apps; ms of UI-thread CPU, median / p95\n{:<10} {:>15} {:>15} {:>15} \
                         {:>15}",
                        "query", "search without", "search with", "apply answer", "with, total"
                    );
                    for query in [
                        "", "f", "fi", "fir", "fire", "firefox", "ашку", "otchet", "file4",
                    ] {
                        let (plain, _) = keystrokes(&mut without, query, false);
                        let (searches, applies) = keystrokes(&mut with, query, true);
                        let total: Vec<Duration> = searches
                            .iter()
                            .zip(&applies)
                            .map(|(s, a)| *s + *a)
                            .collect();
                        let [plain, searches, applies, total] =
                            [plain, searches, applies, total].map(spread);
                        let cell = |(median, p95): (f64, f64)| format!("{median:.2} / {p95:.2}");
                        println!(
                            "{:<10} {:>15} {:>15} {:>15} {:>15}",
                            format!("{query:?}"),
                            cell(plain),
                            cell(searches),
                            cell(applies),
                            cell(total)
                        );
                        if size <= 1_000 && !cfg!(debug_assertions) {
                            assert!(total.1 < 5.0, "{query:?}: p95 {:.2} ms", total.1);
                        }
                    }
                }
            }
        }
    }
}
