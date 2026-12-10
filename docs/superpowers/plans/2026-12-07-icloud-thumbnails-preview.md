# iCloud files, macOS thumbnails, preview and the Files settings page: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Files in iCloud Drive are found (without downloading anything), the macOS grid shows
real thumbnails, any file row can be previewed (Quick Look on macOS, an own overlay on Linux),
and every `[files]` key has a control on a new Files settings page.

**Architecture:**
- The files module grows the iCloud roots, the package and dataless rules, and Finder-like
  shown paths. Its thumbnailer gets a macOS backend on QuickLook Thumbnailing.
- Preview is an ordinary row action, `preview`, answered with a new internal effect
  `Effect::Preview`. The launcher owns the key (`mod+y`, Space on an empty field), the
  follow-the-selection logic, and the two presenters: `QLPreviewPanel` on macOS, a GPUI
  overlay on Linux.
- The settings window gets a Files page.

**Tech Stack:** Rust; GPUI through `gpui-kit` 0.10; `objc2` 0.6 / `objc2-foundation` 0.3 /
`objc2-app-kit` 0.3 (already used); `objc2-quick-look-thumbnailing` and
`objc2-quick-look-ui` (new, the 0.3 line matching `objc2-foundation` 0.3.2, pinned exactly
like every other dependency); `ignore` walker; `toml_edit` writer.

**Spec:** `docs/superpowers/specs/2026-12-07-icloud-thumbnails-preview-design.md` (context:
`docs/superpowers/specs/2026-12-07-file-search-round2-decisions.md`).

## Global Constraints

- Work only in this worktree (`.claude/worktrees/file-search`, branch `file-search-round2`); never commit on `main`.
- Plans, specs and experiment notes are written in English.
- **No file contents downloaded** by indexing, watching, thumbnailing or ranking. Only an
  explicit open, Open With…, or an explicit preview of that file may download it.
- Built-in modules only: the WIT interface is unchanged. Everything new in core (`Effect::Preview`,
  `Icon::InCloud`, `PREVIEW_ACTION`) is internal, with no WIT case, like `SetRootQuery`.
- Nothing slow on the UI thread: file reads, image decoding and thumbnail generation run on
  module or helper threads.
- Dependencies pinned with `=` as in the workspace `Cargo.toml`.
- `just check` passes after every task.

## Review Focus

1. **A dataless file is touched by a code path the tests do not run on a real iCloud file**
   (MIME sniffing, `.gitignore` reading, `symlink_metadata` in actions, the Linux-only image
   thumbnailer).
   - Expect: the `dataless` flag stays set.
   - Covered by the acceptance check in Task 13, plus a unit test in Task 6: the thumbnail
     queue refuses a dataless entry.
2. **`Ctrl+Y` on Linux still runs Redo in the field** because the kit's input binding wins.
   - Expect: the preview opens and the text is unchanged.
   - Task 8 has a test that types, presses `ctrl-y` and asserts the field text and that the
     preview opened.
3. **Space typed into a non-empty query opens the preview**, or Space on an empty field inserts
   a space.
   - Expect: a space is typed when the field has text; on an empty field the preview opens and
     the field stays empty.
   - Both are tested in Task 8.
4. **A package (`Foo.app`, `Notes.rtfd`) is shown as a folder** and its contents fill the
   results.
   - Expect: one File row per package, nothing inside it.
   - Tested in Task 3.
5. **The same iCloud file appears twice** because a user root (e.g. `~/Library/Mobile
   Documents/com~apple~CloudDocs/Work` added by hand) overlaps an iCloud root, **or the iCloud
   roots vanish** because they lie inside `~`.
   - Expect: every iCloud file indexed exactly once, and nothing else from `~/Library`.
   - Tested end to end in Task 3 (`default_roots_index_icloud_once_and_no_other_library`).
6. **Fast arrowing with the preview open floods the module worker** (on Linux each request may
   render an image), delaying searches.
   - Expect: at most one preview request in flight, and the latest selection wins.
   - Tested in Task 8 (`rapid_arrows_keep_one_request_in_flight`).

---

### Task 0: Spike (throwaway, branch `spike/icloud-quicklook`)

Answers the spec's "Step 0". Nothing from this branch is merged. The note is committed to
`file-search-round2`.

**Files:**
- Create (spike branch only): whatever the experiments need, e.g. `modules/files/examples/spike_walk.rs`,
  `crates/platform/examples/spike_thumb.rs`, a temporary key in the launcher for the panel.
- Create (real branch): `docs/experiments/2026-12-icloud-quicklook-spike.md`

- [ ] **Step 0: Ask the user once** before the first `just install` from this branch. It
  replaces their everyday launcher; Tasks 9, 12 and 13 do the same. After the spike, reinstall
  a good build (`main`'s or this branch's latest passing one).
- [ ] **Step 1: Quick Look panel in the running launcher.** A temporary binding shows
  `QLPreviewPanel` for the selected root file (the data source returns that file's URL).
  Record pass or fail for each criterion:
  - (a) the launcher does not hide when the panel shows;
  - (b) ↑/↓ still reach the launcher's list, and the panel follows when told
    (`reloadData`);
  - (c) Space, Esc and Cmd+Y close it, and the launcher is as before;
  - (d) all of this in the app started by the launchd agent (`just install`).

  Also record:
  - which object must answer `acceptsPreviewPanelControl:` (a method added to GPUI's window
    class at runtime, or a responder inserted in the chain);
  - whether the panel can be shown without becoming key (`orderFront:`);
  - what a data-source item whose `previewItemURL` is nil shows (that is the placeholder for
    a dataless file reached by arrowing).
- [ ] **Step 2: Thumbnails of a dataless file.** Ask `QLThumbnailGenerator` for a thumbnail
  of 3 dataless files in `~/Library/Mobile Documents/com~apple~CloudDocs` (a PDF, a zip, an
  image if one exists). Run `ls -lO` before and after: does the `dataless` flag stay, and was
  a thumbnail returned?
- [ ] **Step 3: Walking iCloud.** Walk `com~apple~CloudDocs` with
  `setiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES = 3, IOPOL_SCOPE_THREAD = 1,
  IOPOL_MATERIALIZE_DATALESS_FILES_OFF = 1)` on the walking thread. Record:
  - the entry count;
  - the time taken;
  - the number of dataless folders and of `EDEADLK` errors.

  Then, for one dataless folder, switch the thread to `IOPOL_MATERIALIZE_DATALESS_FILES_ON = 2`
  around `fs::read_dir` alone. Record: are names returned, and do the files inside stay
  dataless?
- [ ] **Step 4: Privacy prompts and signing.** Ask the user to create the `tomakast local`
  identity (steps in Task 12), then:
  - `just install` with signing;
  - open the launcher **started by the launchd agent**, not from a terminal (a terminal run
    may be credited to the terminal), and trigger the iCloud walk and a Desktop listing;
  - note any prompt and the program named in it;
  - `just install` again and note whether it asks again.

  Repeat once without the identity (ad-hoc) for comparison. Also check whether `security
  find-identity -v -p codesigning` lists the self-signed identity (it may not, because it is
  untrusted). Task 12 does not rely on that listing.
- [ ] **Step 5: Write the note** with one section per step and a "Consequences" list. Tell
  the user the results. **If Step 1 fails, stop and ask the user** before using the
  `qlmanage -p` fallback (spec). If Step 2 fails, Task 6 gives dataless files their type icon,
  never a request. If Step 3 shows the listing fetch downloads files, Task 3 does not fetch
  listings, and the user is told what stays unfindable.
- [ ] **Step 6: Commit** the note on `file-search-round2`:
  `git add docs/experiments/2026-12-icloud-quicklook-spike.md && git commit -m "docs(experiments): iCloud and Quick Look spike"`

---

### Task 1: Dataless files and materialisation control (macOS)

**Files:**
- Create: `modules/files/src/cloud.rs`
- Modify: `modules/files/src/lib.rs` (add `mod cloud;`), `modules/files/Cargo.toml` (add
  `libc.workspace = true` under `[target.'cfg(target_os = "macos")'.dependencies]`)

**Interfaces:**
- Produces:
  - `pub(crate) fn is_dataless(meta: &std::fs::Metadata) -> bool`: on macOS,
    `st_flags & SF_DATALESS (0x4000_0000) != 0` through `std::os::macos::fs::MetadataExt`;
    `false` elsewhere.
  - `pub(crate) fn forbid_downloads_on_this_thread()`: macOS
    `setiopolicy_np(3, 1, 1)`, declared with `extern "C"` (libc 0.2.191 lacks it); a no-op
    elsewhere. Logs once at `warn` if it fails.
  - `pub(crate) fn fetch_listing(dir: &Path)`: on macOS, sets the thread to `ON (2)`, reads
    and drops `fs::read_dir(dir)`, sets it back to `OFF (1)` (also on error); a no-op
    elsewhere.

- [ ] **Step 1: Tests in `cloud.rs`**
  - `ordinary_file_is_not_dataless`: a tempfile's metadata gives `false`.
  - `policy_calls_do_not_fail` (macOS): `forbid_downloads_on_this_thread()` then
    `fetch_listing(tempdir)` leaves the tempdir's listing readable afterwards.
- [ ] **Step 2: Run** `cargo test -p tomakast-module-files cloud`. Expect FAIL (no module).
- [ ] **Step 3: Implement** the three functions.
- [ ] **Step 4: Run** the same tests. Expect PASS.
- [ ] **Step 5: Commit** `feat(files): dataless detection and per-thread download control`.

---

### Task 2: iCloud roots by Finder's rule

**Files:**
- Create: `modules/files/src/icloud.rs`
- Modify: `crates/platform/src/file_icons.rs` (or a new `crates/platform/src/bundle_info.rs`,
  builder's call), `crates/platform/Cargo.toml` (add the `NSURL` feature if needed),
  `modules/files/Cargo.toml` (make `tomakast-module-apps` a dependency on macOS too, for
  `bundles::{application_dirs, find_bundles, EXTRA_BUNDLES}`)

**Interfaces:**
- Produces:
  - `tomakast_platform::bundle_info::ubiquitous_containers(bundle: &Path) -> Vec<Container>`,
    with `pub struct Container { pub id: String, pub name: Option<String>, pub public: bool }`.
    It reads `Contents/Info.plist` → `NSUbiquitousContainers`: for each key `id`,
    `NSUbiquitousContainerName` and `NSUbiquitousContainerIsDocumentScopePublic`. On macOS
    through `NSDictionary dictionaryWithContentsOfURL:`, so binary plists work too. Empty
    elsewhere.
  - `pub struct CloudRoot { pub path: PathBuf, pub shown: String }` in `icloud.rs`.
  - `pub fn cloud_roots(home: &Path, bundles: &[PathBuf]) -> Vec<CloudRoot>`:
    - first `<home>/Library/Mobile Documents/com~apple~CloudDocs` shown as `"iCloud Drive"`,
      when that folder exists;
    - then, for each public container of a bundle whose `<home>/Library/Mobile Documents/<id
      with '.' replaced by '~'>/Documents` exists, that folder shown as
      `"iCloud Drive › <name>"`.
    - `<name>` is `NSUbiquitousContainerName`, else the bundle's display name
      (`file_icons::display_name`), else the id's last `~`/`.` part.
    - A container id listed by two bundles is taken once.
  - `pub fn cloud_roots_on_this_mac(home: &Path) -> Vec<CloudRoot>`: `cloud_roots(home,
    &find_bundles(&application_dirs(Some(home)), EXTRA_BUNDLES))` on macOS; empty elsewhere.

- [ ] **Step 1: Tests in `icloud.rs`.** Use a temp home and fake bundles whose
  `Contents/Info.plist` is written as XML.
  - `cloud_drive_comes_first_as_icloud_drive`
  - `public_container_of_installed_app_is_a_root_named_by_container_name`: id
    `iCloud.md.obsidian`, name `Obsidian`, folder `iCloud~md~obsidian/Documents`. Expect
    shown `"iCloud Drive › Obsidian"`.
  - `private_container_and_container_without_app_are_skipped`
  - `missing_documents_folder_is_skipped`
  - `name_falls_back_to_bundle_name_then_id`

  The plist-reading tests are `#[cfg(target_os = "macos")]`. On other systems, test
  `cloud_roots` with bundles that have no plist: only `iCloud Drive` is found.
- [ ] **Step 2: Run** `cargo test -p tomakast-module-files icloud` and
  `cargo test -p tomakast-platform bundle_info`. Expect FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same tests. Expect PASS.
- [ ] **Step 5: Commit** `feat(files): iCloud roots by Finder's rule`.

---

### Task 3: Rules and walker: iCloud inside `~/Library`, packages as files, no downloads

**Files:**
- Modify: `modules/files/src/rules.rs`, `modules/files/src/index.rs`
  (`walker`, `Batch::push`, `kind_of`, `found_of`), `modules/files/src/live.rs` (`coverage`)

**Interfaces:**
- Consumes: `CloudRoot`, `cloud_roots_on_this_mac` (Task 2); `is_dataless`,
  `forbid_downloads_on_this_thread`, `fetch_listing` (Task 1).
- Produces:
  - `Coverage` gains `pub cloud: Vec<CloudRoot>` (empty when `icloud = false` or off macOS).
    `Rules::new` appends their paths to `roots`.
  - `Rules::root_title(&self, root: &Path) -> Option<&str>`: a cloud root's `shown` text's last
    part (`"iCloud Drive"`, `"Obsidian"`).
    - `FileIndex` stores a root entry under that title instead of its last path component.
      Its match keys are computed from it, and `EntryView.name` / `shown()` return it.
    - Its full path is kept apart for `path()`. Builder's call how: a small
      `HashMap<EntryId, PathBuf>` for roots, since there are only a handful.
    - So `obsidian` finds the Obsidian folder titled "Obsidian", not "Documents".
  - `Rules::excludes` no longer excludes a path under a `cloud` root because of the built-in
    `~/Library` prefix. User `exclude` entries still apply there.
  - `Rules::excludes` excludes any path whose parent is a package (macOS only):
    `pub(crate) fn is_package(path: &Path) -> bool`, true for a folder name whose extension,
    case-insensitively, is one of `app, bundle, framework, plugin, kext, appex, xpc, rtfd,
    pages, numbers, key, photoslibrary, musiclibrary, tvlibrary, logicx, band, xcodeproj,
    xcworkspace, playground, scptd, imovielibrary, fcpbundle` (builder may add more). The
    package itself stays indexed.
  - A package stays `is_dir = true` in the index, so `file_icons::icon_source` still asks for
    its own icon by path. It is shown as a file: `ItemKind::File` and the "File" label in
    rows and items, through `is_package(path)` where `path_item` and `screen_rows` choose the
    kind.
  - Overlapping roots: **no root is dropped.** The cloud roots lie inside `~`, but the walk
    from `~` never enters `~/Library`, so nothing meets twice there. Roots are resolved with
    `fs::canonicalize` in `Rules::new` (kept as written when that fails), and `walk`'s
    existing sort and dedup by path bytes keeps any path reached from two roots once.
  - The walking thread calls `forbid_downloads_on_this_thread()` before iterating. The
    `filter_entry` closure calls `fetch_listing(path)` for a folder whose metadata
    `is_dataless`, unless Task 0 Step 3 ruled that out.
  - `live.rs` `coverage()` takes the cloud roots: `fn coverage(files: &FilesSettings,
    global_ignore: bool, cloud: Vec<PathBuf>) -> Coverage`. The caller computes them with
    `cloud_roots_on_this_mac` at each full walk (start, a `[files]` change, the periodic
    re-walk), when `files.icloud` is set.
  - Watcher threads also call `forbid_downloads_on_this_thread()`.

- [ ] **Step 1: Tests**
  - In `rules.rs`:
    - `cloud_root_under_library_is_walked`: with `home=/Users/u`, cloud
      `/Users/u/Library/Mobile Documents/com~apple~CloudDocs`, a path below it is not
      excluded, and `/Users/u/Library/Caches/x` still is. These are macOS-gated, since the
      `Library` prefix is macOS-only.
    - `user_exclude_applies_inside_cloud`.
    - `package_children_are_excluded_package_is_not`: `Foo.app` not excluded,
      `Foo.app/Contents` excluded, `Foo.APP/x` excluded; on Linux nothing is excluded.
  - In `index.rs`:
    - `package_is_indexed_without_contents` (macOS): walk a temp tree with
      `a/Foo.app/Contents/x`; expect `a/Foo.app` and no `Contents`.
    - `package_created_after_walk_has_no_children` (macOS): through `upsert`, the live path.
    - `root_inside_another_root_is_indexed_once`: roots `~` and `~/docs`; each path in
      `docs` appears once.
    - `default_roots_index_icloud_once_and_no_other_library` (macOS, end to end): a temp home
      with `Library/Mobile Documents/com~apple~CloudDocs/a.txt` and `Library/Caches/b`,
      default roots plus that cloud root. Expect `a.txt` once and no `b`.
    - `cloud_root_is_titled_and_matched_by_its_shown_name`: the root entry's name is
      `"iCloud Drive"`, and a search for `icloud` finds it.
  - In `lib.rs`:
    - `package_is_shown_as_a_file` (macOS): its item kind is `File`, and its icon is asked by
      path.
- [ ] **Step 2: Run** `cargo test -p tomakast-module-files rules index`. Expect the new tests
  to FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p tomakast-module-files`. Expect PASS.
- [ ] **Step 5: Commit** `feat(files): index iCloud Drive and app folders; packages are files`.

---

### Task 4: `[files] icloud` setting

**Files:**
- Modify: `crates/core/src/settings.rs` (`FilesSettings`, the `[files]` parser),
  `crates/core/src/settings_schema.rs` (`FILES_KEYS`)

**Interfaces:**
- Produces: `FilesSettings { pub icloud: bool, .. }`, default `true`. Parsed from
  `("icloud", Boolean)`; the wrong-type arm lists `"icloud"` too. `FILES_KEYS` gains
  `&["files", "icloud"]`.

- [ ] **Step 1: Tests** in `settings.rs`:
  - `files_icloud_defaults_on_and_parses_off`: `[files]\nicloud = false` gives `false`; no
    table gives `true`.
  - `files_icloud_wrong_type_is_ignored`.
- [ ] **Step 2: Run** `cargo test -p tomakast-core files_icloud`. Expect FAIL.
- [ ] **Step 3: Implement.** Pass `files.icloud` through `live.rs` (Task 3's `coverage`
  caller). A change of `icloud` triggers a re-walk, like `hidden`.
- [ ] **Step 4: Run** `cargo test -p tomakast-core && cargo test -p tomakast-module-files`.
  Expect PASS.
- [ ] **Step 5: Commit** `feat(settings): [files] icloud`.

---

### Task 5: Shown paths, `/` matching, the cloud mark

**Files:**
- Modify: `modules/files/src/names.rs`, `modules/files/src/search.rs` (`Signals`,
  `parent_score`), `modules/files/src/lib.rs` (`path_item`, `screen_rows`, `path_action`'s
  messages), `modules/files/src/index.rs` (`Entry`, `EntryView`, snapshot)
- Modify (core): `crates/core/src/index.rs` (`Icon::InCloud`)
- Modify (UI): `crates/ui/src/views/mod.rs` (`icon_element`), plus the other exhaustive
  `match icon` sites (`crates/ui/src/strip/components.rs`,
  `crates/ui/src/settings/layout/page.rs`)

**Interfaces:**
- Consumes: `CloudRoot` (Task 2), `is_dataless` (Task 1).
- Produces:
  - `pub struct Places { pub home: PathBuf, pub cloud: Vec<CloudRoot> }` in `names.rs`, with:
    - `pub fn shown_parent(&self, path: &Path) -> String`
    - `pub fn shown_path(&self, path: &Path) -> String`

    A path under a cloud root (the longest matching root wins) reads `<root.shown> › a › b`
    for its folders. The root itself reads `root.shown`. Otherwise it reads as
    `display_parent` / `display_path` today.
  - `Signals.home: &Path` becomes `Signals.places: &Places`. `parent_score` matches against
    `places.shown_parent(..)`. Matching ` › ` against a `/` query: the shown text is matched
    with ` › ` replaced by `/`.
  - `Entry` gains `pub(crate) cloud: bool` (dataless at the last walk or upsert); `EntryView`
    gains `pub cloud: bool`. `SNAPSHOT_VERSION` becomes `2`, so an old snapshot is ignored and
    the index re-walked.
  - `Icon::InCloud(Box<Icon>)`: the icon with a small cloud mark at its bottom-right. It is
    internal: WIT never produces it, and `is_valid` checks the inner icon. The UI draws the
    inner icon and overlays the bundled `cloud` glyph (add one to the bundled icons if
    missing) at about 40% of the icon's size.
  - Rows and root items of a dataless entry wrap their icon (type icon or thumbnail) in
    `Icon::InCloud`.

- [ ] **Step 1: Tests**
  - In `names.rs`:
    - `cloud_drive_path_reads_as_finder`:
      `/U/Library/Mobile Documents/com~apple~CloudDocs/Work/a.pdf` → parent
      `"iCloud Drive › Work"`.
    - `container_path_reads_with_app_name`: `…/iCloud~md~obsidian/Documents/Notes/x.md` →
      `"iCloud Drive › Obsidian › Notes"`.
    - `home_paths_unchanged`.
  - In `search.rs`:
    - `slash_query_matches_shown_icloud_path`: `icloud/work` finds `a.pdf` under
      `CloudDocs/Work`.
    - `obsidian_slash_notes_finds_container_file`.
  - In `lib.rs`:
    - `dataless_entry_has_cloud_icon` (macOS-gated; create a dataless-like entry through a
      test hook on `FileIndex` that sets `cloud`).
  - In `index.rs`:
    - `old_snapshot_version_is_refused`.
  - In the UI:
    - `in_cloud_icon_draws_inner_icon_and_mark`, in the style of the existing `icon_element`
      tests.
- [ ] **Step 2: Run** `cargo test -p tomakast-module-files && cargo test -p tomakast-ui icon`.
  Expect the new tests to FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expect PASS.
- [ ] **Step 5: Commit** `feat(files): Finder-like iCloud paths and a cloud mark`.

---

### Task 6: macOS thumbnails through QuickLook

**Files:**
- Create: `crates/platform/src/thumbnails.rs` (macOS backend; a stub elsewhere)
- Modify: `crates/platform/Cargo.toml` (`objc2-quick-look-thumbnailing`, macOS only),
  `modules/files/src/thumbs.rs` (`supported`, `make`, `cached_in`), `modules/files/src/lib.rs`
  (`FilesConfig::from_env`: on macOS `thumbnail_root = <data_dir>/cache/files/thumbnails`)

**Interfaces:**
- Produces:
  - `tomakast_platform::thumbnails::make(path: &Path, pixels: u32, out: &Path) -> Result<(),
    String>`: blocking, at most 5 s (`JOB_LIMIT`). Asks `QLThumbnailGenerator` for a
    `.thumbnail` representation at `pixels` (the grid's `SIZE` 256) and writes a PNG to
    `out` atomically. On other systems it returns `Err("unsupported")`.
  - In `thumbs.rs` on macOS:
    - the cache file is `<root>/<md5 of path bytes>-<mtime>.png`;
    - `cached_in` checks that it exists;
    - `supported(path)` is any regular file;
    - `make` calls `tomakast_platform::thumbnails::make`.
    - A request for a dataless entry is refused before queuing, unless Task 0 Step 2 showed
      that the generator keeps the flag. `Thumbs::request` gains `cloud: bool`.
    - On start, the cache folder is pruned to at most 300 MB, oldest modification first.
    - The existing `tried` set remembers failures by path and mtime.

- [ ] **Step 1: Tests**
  - `macos_cache_name_keys_path_and_mtime` (macOS).
  - `dataless_request_is_refused` (all systems, through the `cloud` flag).
  - `prune_keeps_newest_under_cap`: a temp folder with fake PNGs.
  - `#[ignore]`d `quicklook_makes_png_for_a_pdf` (macOS, run by hand).
- [ ] **Step 2: Run** `cargo test -p tomakast-module-files thumbs`. Expect FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p tomakast-module-files thumbs` and `cargo test -p
  tomakast-platform thumbnails -- --ignored`. Expect PASS, and a real PNG from the ignored
  test.
- [ ] **Step 5: Commit** `feat(files): thumbnails on macOS through QuickLook`.

---

### Task 7: The preview action and effect (core + files module)

**Files:**
- Modify: `crates/core/src/effect.rs`, `crates/core/src/lib.rs`, `crates/core/src/core.rs`
  (`ActionFinished` handling), `modules/files/src/lib.rs` (`path_actions`, `path_action`)
- Create: `modules/files/src/preview.rs`

**Interfaces:**
- Produces:
  - In core: `pub const PREVIEW_ACTION: &str = "preview";`. A successful `ActionFinished`
    whose action is `PREVIEW_ACTION` records neither usage nor query history. To know the
    action there, `CoreEvent::ActionFinished` gains `action: String`; fill it where the event
    is built.
  - `Effect::Preview(Box<Preview>)`, internal (no WIT case, plugin-host drops it like
    `SetRootQuery` if ever seen), honoured only in a reply to the open window:

    ```rust
    pub struct Preview {
        pub path: PathBuf,
        pub title: String,
        pub size: Option<u64>,   // None for folders
        pub modified: i64,       // Unix seconds, 0 unknown
        pub created: Option<i64>,
        pub dataless: bool,
        pub body: PreviewBody,
    }
    pub enum PreviewBody {
        /// macOS: the system panel draws the file.
        System,
        Image(PathBuf),          // a PNG the module made, at most 1600 px
        Text(String),            // at most 200 KiB, valid UTF-8
        Entries(Vec<String>),    // folder: folders first, then files, by name, at most 500
        Info(Icon),              // the large type icon; the presenter shows size and dates
    }
    ```
  - Files module: `path_actions()` gains `Action { id: PREVIEW_ACTION, title: "Quick Look"
    (macOS) / "Preview" (elsewhere), shortcut: None }`, right after `open`.
  - `path_action(.., "preview", ..)` returns `vec![Effect::Preview(..)]` and never closes the
    window. `preview::body(path, meta, mime, thumbs) -> PreviewBody` builds the body:
    - on macOS always `System`;
    - on Linux, the rules of the spec's "Linux: an own preview": the image rendition through
      the raster helper into `<data_dir>/cache/files/previews/`; text by MIME `text/*` or a
      parent of it; the freedesktop large thumbnail for PDF and video if cached; else `Info`.
    - Reads open files without following links and refuse FIFOs and devices, as
      `thumbs::read_image_file` does.

- [ ] **Step 1: Tests**
  - In core:
    - `preview_action_records_no_usage_or_history`, using the testing `FakeModule` that
      answers `preview` with `Effect::Preview`.
    - `other_actions_still_record_usage`.
  - In files:
    - `file_rows_have_preview_after_open`.
    - `preview_never_closes_the_window`.
    - `preview_of_text_is_capped_at_200_kib` (Linux).
    - `preview_of_folder_lists_folders_first_capped_at_500` (Linux).
    - `preview_of_non_utf8_text_is_info` (Linux).
    - `preview_on_macos_is_system` (macOS).
    - `preview_reports_dataless`, through the test hook of Task 5.
- [ ] **Step 2: Run** `cargo test -p tomakast-core preview && cargo test -p
  tomakast-module-files preview`. Expect FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expect PASS.
- [ ] **Step 5: Commit** `feat(files): a preview action answered with Effect::Preview`.

---

### Task 8: Launcher preview state and keys

**Files:**
- Create: `crates/ui/src/preview.rs` (the state machine; presenter-agnostic)
- Modify: `crates/ui/src/lib.rs` (`LAUNCHER_KEYS`: a `PREVIEW_KEY`, `"cmd-y"` on macOS,
  `"ctrl-y"` elsewhere, bound to a new `TogglePreview` action in `KEY_CONTEXT`),
  `crates/ui/src/launcher_view.rs` (key handlers, `shortcut_key`, selection moves, hide,
  typing), `crates/ui/src/stack.rs` (apply `Effect::Preview`), `crates/ui/src/shortcut.rs`
  (the preview key is the launcher's own, so no module shortcut may take it)

**Interfaces:**
- Consumes: `Effect::Preview`, `PREVIEW_ACTION` (Task 7).
- Produces:
  - `pub(crate) struct PreviewState { target: PanelTarget, shown: Box<Preview>, placeholder:
    bool }` held as `LauncherView.preview: Option<PreviewState>`.
  - `pub(crate) trait Presenter { fn show(&mut self, p: &Preview, placeholder: bool); fn
    hide(&mut self); }`. The macOS and Linux implementations come in Tasks 9 and 10; tests
    use a recording fake.

  Rules (from the spec):
  - **Opening:**
    - `TogglePreview` (`mod+y`) on a selection that has a `PREVIEW_ACTION` action runs it,
      marked *explicit*.
    - Space in `shortcut_key` does the same only when the focused field is the root or list
      search field and its text is empty. Then propagation stops, so no space is typed.
  - **While open:**
    - `TogglePreview`, Esc (`Dismiss`) and Space on an empty field close it. Esc does nothing
      else.
    - Moving the selection (↑ ↓ ← →, a click) re-runs `PREVIEW_ACTION` on the new selection,
      marked *follow*. A selection without the action hides the presenter but keeps the
      state open.
    - Enter (`Confirm`) on a placeholder re-runs it *explicit*. Otherwise Enter runs the
      primary action as usual.
    - Typing a character closes the preview and goes to the field.
    - Hiding the launcher closes it.
  - **Placeholder:** an answer to a *follow* request with `dataless == true` is shown with
    `placeholder = true`. An answer to an *explicit* request is never a placeholder.
  - **Stale replies:** an answer for a target that is no longer selected is dropped.
  - **One request in flight:** while a preview request is pending, further selection moves
    only update `next_target`. When the reply arrives, the latest target is requested, so a
    fast arrow run does not queue work on the module's worker, which also answers searches.
  - **Key hints:** the action panel shows the launcher's preview key on the `preview`
    action's line. The footer shows "Quick Look ⌘Y" / "Preview Ctrl+Y" after the primary
    action whenever the selection has it.

- [ ] **Step 1: Tests** in `crates/ui/tests/preview.rs`, in the style of `tests/stack.rs`,
  driving a `LauncherView` with a fake core and a recording presenter:
  - `mod_y_opens_preview_of_selected_file`.
  - `space_on_empty_field_opens_and_types_nothing`.
  - `space_with_text_types_a_space_and_opens_nothing`.
  - `ctrl_y_does_not_redo_in_the_field` (Linux keymap) and `cmd_y_does_not_redo_in_the_field`
    (macOS keymap; the kit lists `cmd-y` among its editing keys too): type `ab`, undo, press
    the preview key. Expect the field `"a"` and the preview requested.
  - `rapid_arrows_keep_one_request_in_flight`: five moves before the first reply send one
    request, then one for the last target.
  - `arrow_while_open_follows_selection`.
  - `follow_onto_dataless_shows_placeholder_and_enter_fetches`.
  - `explicit_open_of_dataless_is_not_placeholder`.
  - `esc_space_and_mod_y_close`.
  - `typing_closes_and_types`.
  - `hide_closes_preview`.
  - `stale_reply_is_dropped`.
  - `row_without_preview_action_hides_presenter`.
  - `preview_runs_record_no_usage` (asserts on the fake core's usage log).
- [ ] **Step 2: Run** `cargo test -p tomakast-ui --test preview`. Expect FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p tomakast-ui`. Expect PASS.
- [ ] **Step 5: Commit** `feat(ui): preview key, follow-the-selection and placeholder logic`.

---

### Task 9: macOS presenter: `QLPreviewPanel`

**Files:**
- Create: `crates/ui/src/quicklook.rs` (`#[cfg(target_os = "macos")]`)
- Modify: `crates/ui/Cargo.toml` (`objc2-quick-look-ui`, `objc2-foundation`, `objc2-app-kit`,
  macOS only), `crates/ui/src/launcher_view.rs` (choose the presenter)

**Interfaces:**
- Consumes: `Presenter` (Task 8); the wiring found in Task 0 Step 1.
- Produces: `pub(crate) struct QuickLook` implementing `Presenter`:
  - `show(p, false)`: the shared panel's data source and delegate are set to one Objective-C
    object owned by `QuickLook`. It returns one item, `previewItemURL = p.path`. The panel is
    ordered front without taking key status (per the spike), and `reloadData` is called when
    it is already shown.
  - `show(p, true)`: the item's `previewItemURL = nil` and `previewItemTitle = "<title> — In
    iCloud, not downloaded · <size>"`.
  - `hide()`: `orderOut:`.
  - The delegate's key handler routes the panel's own ↑/↓/Space/Esc to the launcher's
    actions, in case the panel ever becomes key.

- [ ] **Step 1: Manual check list** in the task's commit message (no unit test can drive the
  panel): with `just install`, from Search Files and from the root list:
  - Cmd+Y opens;
  - arrows follow;
  - a dataless file reached by arrow shows the placeholder, and Enter downloads and shows it;
  - Space, Esc and Cmd+Y close;
  - hiding the launcher closes the panel;
  - the launcher keeps the keyboard throughout.
- [ ] **Step 2: Implement.**
- [ ] **Step 3: Run** `cargo build -p tomakast-ui` and `just check`. Expect success. Run the
  manual list on the installed app and record the results.
- [ ] **Step 4: Commit** `feat(ui): Quick Look on macOS`.

---

### Task 10: Linux presenter: the overlay

**Files:**
- Create: `crates/ui/src/views/preview.rs`
- Modify: `crates/ui/src/launcher_view.rs` (render the overlay over the list when the preview
  is open), `crates/ui/src/views/mod.rs`

**Interfaces:**
- Consumes: `Presenter`, `Preview`, `PreviewBody` (Tasks 7–8).
- Produces: `pub(crate) struct Overlay` implementing `Presenter`, and `pub(crate) fn
  render_preview(p: &Preview, placeholder: bool, palette: &Palette) -> AnyElement`. It fills
  the launcher window below the header:
  - `Image`: fitted, keeping its aspect ratio.
  - `Text`: in the monospace font, scrollable.
  - `Entries`: a plain list.
  - `Info` and placeholder: the large icon, name, size (human-readable), modified and
    created dates, using `files::screen::modified_label`'s format (move it to core if the UI
    cannot reach it; builder's call).

- [ ] **Step 1: Tests** in `crates/ui/tests/preview.rs`:
  - `overlay_text_body_renders_in_mono`.
  - `overlay_entries_render_each_name`.
  - `overlay_info_shows_size_and_dates`.
  - `overlay_placeholder_says_not_downloaded`.

  Use the accessibility labels and `test_support()` as other view tests do.
- [ ] **Step 2: Run** `cargo test -p tomakast-ui --test preview overlay`. Expect FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p tomakast-ui`. Expect PASS.
- [ ] **Step 5: Commit** `feat(ui): preview overlay on Linux`.

---

### Task 11: The Files settings page

**Files:**
- Create: `crates/ui/src/settings/pages/files.rs`
- Modify: `crates/ui/src/settings/mod.rs` (`SettingsPage::Files`, `"files"` in `parse`),
  `crates/ui/src/settings/pages/mod.rs` (`page_keys`: `Files` after `Home`, before `About`;
  `build`), `crates/ui/src/settings/window.rs` (keys and state for the page),
  `crates/core/src/settings_schema.rs` (the `[files]` keys get schema entries with titles:
  "Files in search results", "iCloud Drive", "Hidden files", "Respect .gitignore",
  "Folders", "Excluded"; `FILES_KEYS`' "no control" note goes away),
  `crates/core/src/settings_edit.rs` (if `set_key` cannot yet write an array value, add it)

**Interfaces:**
- Produces: the page per the spec's "The Files settings page".
  - The four switches use the existing bool row; the iCloud row is
    `#[cfg(target_os = "macos")]` only.
  - The two lists are custom rows. Builder's call: a `ValueKind::Strings` in the schema, or
    rows like the Hotkeys page.
  - Each list row has a remove button; "Add Folder…" uses `cx.prompt_for_paths` with
    directories only.
  - Excluded has a pattern field. A pattern is validated with
    `globset::Glob::new(&s)` (add `globset` to `tomakast-core` if the check lives there) and,
    when invalid, refused with the error text under the field.
  - Paths under home are written as `~/…`.
  - An empty Folders list shows the note "Nothing is indexed but iCloud Drive" (macOS with
    `icloud` on) or "Nothing is indexed" (otherwise).

- [ ] **Step 1: Tests** in `crates/ui/tests/settings.rs`, in its existing style:
  - `files_page_is_after_widgets_before_about`.
  - `files_page_shows_switches_and_lists_from_the_file`.
  - `files_add_folder_writes_tilde_path_keeping_comments`.
  - `files_remove_root_writes_list`.
  - `files_bad_pattern_is_refused_and_not_written`.
  - `files_outside_edit_updates_page`.
  - `icloud_switch_only_on_macos`.
  - `empty_roots_note`.
  - `settings_search_finds_icloud_row`.
- [ ] **Step 2: Run** `cargo test -p tomakast-ui --test settings files_`. Expect FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p tomakast-ui && cargo test -p tomakast-core`. Expect PASS.
- [ ] **Step 5: Commit** `feat(settings): a Files page for every [files] key`.

---

### Task 12: Stable signing in `just install` (macOS)

**Files:**
- Modify: `justfile` (the `[macos] install` recipe and its comment)

**Interfaces:**
- Produces:
  - **Identity:** `identity="${TOMAKAST_SIGN_IDENTITY:-tomakast local}"`.
  - **Signing:** after the bundle and `Info.plist` are written, try
    `codesign --force --deep --sign "$identity" "$app"`. Do not test for the identity first:
    `security find-identity -v` may not list an untrusted self-signed one.
  - **No identity (that `codesign` failed):** `codesign --force --deep --sign - "$app"`, then
    print:
    ```
    tomakast.app is signed ad hoc: macOS may ask for permissions again after each install.
    For a stable signature, create a code-signing certificate once: Keychain Access →
    Certificate Assistant → Create a Certificate…, Name "tomakast local", Identity Type
    "Self Signed Root", Certificate Type "Code Signing". Then run just install again.
    ```
  - **Recipe comment:** says the same in one sentence.
  - **`Info.plist` keys:** none are added in this part. `NSPhotoLibraryUsageDescription` and
    `NSAppleEventsUsageDescription` come with part 4.

- [ ] **Step 1: Run** `just install` without the identity. Expect the message and a working
  app (`codesign -dv ~/Applications/tomakast.app` shows `Signature=adhoc`).
- [ ] **Step 2: Implement.**
- [ ] **Step 3: Run** `just install` with the identity (the user created it in Task 0). Expect
  `codesign -dv` to show `Authority=tomakast local`; a second `just install` asks for no
  permission again.
- [ ] **Step 4: Commit** `build(macos): sign tomakast.app with a stable local identity`.

---

### Task 13: Acceptance note

**Files:**
- Create: `docs/experiments/2026-12-icloud-thumbnails-preview-acceptance.md`

- [ ] **Step 1: Measure** on this machine, with the installed app:
  - the iCloud entry count and walk time;
  - resident memory before and after (`ps -o rss`);
  - the top results of `шенген`, `icloud/12 factor`, `obsidian/` and `voucher`;
  - the thumbnail cache size after scrolling a large iCloud folder in the grid.
- [ ] **Step 2: Prove no downloads.** Before and after a walk, a grid scroll over iCloud
  folders and arrowing through them with Quick Look open, run
  `find ~/Library/Mobile\ Documents/com~apple~CloudDocs -flags +dataless | wc -l`.
  Expect the same count.
- [ ] **Step 3: Write** the note with the spike's results linked.
- [ ] **Step 4: Run** `just check`. Expect PASS.
- [ ] **Step 5: Commit** `docs(experiments): iCloud, thumbnails and preview acceptance`.
