# iCloud and Quick Look spike (plan Task 0)

Date: 2026-12-07. Spec: `docs/superpowers/specs/2026-12-07-icloud-thumbnails-preview-design.md`
("Step 0"). Plan: `docs/superpowers/plans/2026-12-07-icloud-thumbnails-preview.md`, Task 0.

Machine: Apple M4 Pro, macOS 27.2.1 (26B131). iCloud Drive with "Optimise Mac Storage": almost
every file under `~/Library/Mobile Documents/com~apple~CloudDocs` is not downloaded
(`ls -lO`: `compressed,dataless`, `st_flags` `0x40000060`).

Spike code (throwaway, never merged): branch `spike/icloud-quicklook`, worktree
`.claude/worktrees/icloud-spike`:

- `crates/platform/examples/spike_thumb.rs`: `QLThumbnailGenerator` requests (Step 2), the
  system package test and `iconForFile:` under materialisation OFF (Step 3).
- `modules/files/examples/spike_walk.rs`: walks with `setiopolicy_np` (Step 3).
- `crates/ui/src/spike_ql.rs` + hooks in `crates/ui/src/launcher_view.rs`: the Quick Look panel in
  the launcher and a key that walks iCloud for the privacy-prompt test (Steps 1 and 4).
- `justfile` (`[macos] install`): optional signing through `SPIKE_SIGN_IDENTITY` (Step 4).

Status: Steps 2 and 3 are measured (below). Steps 1 and 4 need a person at the keyboard. Their
code is built (`just profile=release build` passes, 2026-12-07). Their checklists are below,
and their results are **pending (user)**.

Rule kept throughout: no test opened a file's contents under the default policy. Flags were
read with `lstat` / `stat -f %Xf` / `ls -lO` on the item itself, never by listing a dataless
folder. There are two exceptions, both recorded below:
- one tiny package was downloaded on purpose (Step 3, the listing fetch);
- one dataless `.gitignore` was `open(2)`ed under OFF (no read).

## Step 1: Quick Look panel in the running launcher — pending (user)

### What the code shows (gpui-pre-macos 0.3.12, launcher at the spike's base)

- **The launcher's window class.**
  - The launcher is a `WindowKind::PopUp` window (`crates/ui/src/window.rs`, `kind()`).
  - GPUI makes a PopUp window an instance of its own class `GPUIPanel`:
    - an `NSPanel` subclass, built at load time by `build_window_class`
      (`gpui-pre-macos-0.3.12/src/window.rs:105`, `:411`);
    - style mask `NonactivatingPanel` (`:1043`);
    - level `NSPopUpWindowLevel` = 101 (`:1258`);
    - its own delegate (`setDelegate: native_window`, `:1177`).
  - The first responder is GPUI's `GPUIView`. Neither class implements any `QLPreviewPanelController` method.
- **Who answers `acceptsPreviewPanelControl:`.** Quick Look looks for its controller along the
  key window's responder chain. The window itself is in that chain (`GPUIView` → superviews →
  the window, which is also its own delegate). The spike tries two answers:
  - **default:** `class_addMethod` adds `acceptsPreviewPanelControl:`,
    `beginPreviewPanelControl:` and `endPreviewPanelControl:` to the launcher window's class at
    run time.
    - The class is shared by the launcher, the leader window and the prewarm window, so the
      method answers YES only for the launcher's own `NSWindow` pointer.
    - `begin` sets the panel's data source and delegate to one object of ours
      (`TkSpikeQLController`).
  - **variant (`touch /tmp/tomakast-spike-ql-chain` before opening):** our `NSResponder` is set
    as the window's `nextResponder`. The class methods then answer NO.
  - Which one Quick Look actually consults is pending. The log line
    `spike-ql: acceptsPreviewPanelControl: asked of the window` (or `… of our nextResponder`)
    settles it.
- **Hiding on deactivation.**
  - `LauncherView::watch_window` hides the launcher when the window stops being active
    (`observe_window_activation`). GPUI's "active" is the native `isKeyWindow`
    (`window_did_change_key_status`, `gpui-pre-macos window.rs:3217`).
  - So any time the panel becomes key, the launcher hides, unless the presenter suppresses
    that. This covers `makeKeyAndOrderFront:`, and probably a click on the panel too.
  - Expected from code, pending: `orderFront:` shows the panel without making it key, so the
    launcher stays key and visible. Settled by the log line `spike-ql: shown`, fields
    `launcher_key_after` and `panel_key`.
- **Panel level.**
  - Unless it is raised, the panel may open below the launcher, which sits at level 101.
  - The spike sets the panel's level to the launcher's level + 1 before showing it.
  - `spike-ql: shown` logs the resulting `panel_level`, because Quick Look might reset it.
- **Keys reach the launcher before the text field.**
  - GPUI runs keystroke interceptors (`App::intercept_keystrokes`) before matching any binding
    (`gpui-pre-0.3.12/src/window.rs`, `dispatch_key_event`).
  - So `cmd-y` can be taken from the field (whose kit bindings include `cmd-y`) without
    touching the keymap.
  - The follow-the-selection step uses `observe_keystrokes`, which fires after the action, and
    calls `reloadData` when the selected path changed.
- **Unexecuted so far:** the Objective-C path (class patching, data source, panel) has only
  been compiled.
- **Tests:** `cargo test -p tomakast-ui --no-fail-fast` in the spike worktree registers the new
  subscriptions with every `LauncherView`.
  - Run as `just check` runs it (no `TOMAKAST_NO_KEYBOARD`), the result is identical to the
    base commit `716b87e`: 680 passed, 81 failed.
  - The 81 failures already fail on macOS at the base, for example:
    - GPUI's test platform panics on `cx.hide()` (`give_back_focus`);
    - labels read `⌘+K` where the tests expect `Cmd+K`.
  - With `TOMAKAST_NO_KEYBOARD=1`: 742 passed, 19 failed (spike worktree only).
  - The spike adds no failure. The pre-existing macOS failures are a separate issue.

### Spike keys (launcher window only)

| Key | What it does |
|---|---|
| `cmd-y` | Toggle the panel on the selected root row's file or folder, `orderFront:` (launcher stays key) |
| `cmd-shift-y` | The same with `makeKeyAndOrderFront:` (panel key); hide-on-deactivation is suppressed while the panel is visible |
| `cmd-alt-y` | Toggle the panel on a placeholder: an item with `previewItemURL` = nil and title `<name> (placeholder: in iCloud, not downloaded)`; arrowing keeps showing placeholders |
| Esc (panel open) | Closes the panel; the launcher stays |
| Space (panel open, field empty) | Closes the panel |
| ↑/↓ (panel open) | Move the launcher's selection; the panel follows (`reloadData`) |
| `cmd-shift-i` (or `cmd-alt-i`) | Step 4: walk iCloud Drive with materialisation OFF and list Desktop, Documents, Downloads |

- The selected path comes from the item's first keyword, the `display_path` form `~/…`.
- Only root-list rows work, not a pushed Search Files view.
- In the `cmd-shift-y` mode, `previewPanel:handleEvent:` forwards arrow keys and `cmd-y` from the
  panel to the launcher's view (`keyDown:`).
- Each step is logged at `info` with the prefix `spike-ql:`.
- **A key that seems to do nothing is not yet a Quick Look failure.** Look for
  `spike-ql: toggle key` in the log first: the keyboard layout or the system may have taken the
  key before the launcher saw it.
- The placeholder class declares `QLPreviewItem` (`previewItemURL` nil, `previewItemTitle` set),
  so an empty or odd panel there is Quick Look's own answer to a nil URL.

### Checklist (user)

**Before anything:** the launcher installed now is the build of the `worktree-calendar` branch,
signed with the user's Developer ID, with the calendar `Info.plist` keys
(`codesign -dvv ~/Applications/tomakast.app`).
- A `just install` from the spike worktree replaces it with an unsigned bundle without those
  keys.
- Restoring means `just install` from that branch's worktree
  (`.claude/worktrees/calendar`), not from `main`.
- macOS may ask for calendar, location and folder access again after the restore.

Write down the current state of System Settings → Privacy & Security → Files and Folders (and
Calendars, Location) for tomakast before starting. Do not reset it.

**Part A, without replacing the everyday launcher** (criteria (a)–(c) and the placeholder):

1. `~/.local/bin/tomakast quit`. The everyday launcher exits 0, and its launchd agent does not
   restart it.
2. `cd ~/dev/github.com/tomakast/tomakast/.claude/worktrees/icloud-spike && just profile=release try`.
   Show the launcher with its hotkey, or with `just toggle` from a second terminal in the same
   folder.
3. Type a few letters of a local file that is downloaded, e.g. a PDF in `~/Downloads`. Select
   its row.
4. **A: `cmd-y`.** Record:
   - (a) the launcher stays visible, and the panel shows the file in front of the launcher (not
     behind it);
   - (b) ↑/↓ move the launcher's selection, and the panel shows each newly selected file or
     folder (with no file row selected the panel goes empty);
   - typing a letter goes to the field;
   - (c) Esc closes the panel and leaves the launcher as before (a second Esc hides it). Open
     the panel again: `cmd-y` closes it. Open it again, delete the query, then press Space: the
     panel closes;
   - click once on the panel: does the launcher hide?
   - with the panel open, hide the launcher (hotkey): the panel closes too.
5. **B: `cmd-shift-y`** (the panel takes the keyboard). The same as 4. Also record: do ↑/↓ and
   `cmd-y` pressed while the panel is key reach the launcher, and do Esc and Space close the
   panel?
6. **Placeholder: `cmd-alt-y`.** Record what the panel shows for an item with no URL: title,
   icon, an error, or nothing. A screenshot helps. Record also what it shows when arrowing to
   another row.
7. **Responder-chain variant:** `touch /tmp/tomakast-spike-ql-chain`, then `cmd-y` again. Does
   it open? Then `rm /tmp/tomakast-spike-ql-chain`.
8. Save the log: `grep spike-ql ~/.local/state/tk-try/daemon.log > ~/Desktop/spike-ql-try.log`.
9. Ctrl+C in the `just try` terminal, then `launchctl kickstart gui/$(id -u)/app.tomakast`. The
   everyday launcher is back.

**Part B, criterion (d), the app started by the launchd agent** (needs consent: it replaces
the everyday launcher):

1. `cd …/icloud-spike && just install`. It builds the release, replaces
   `~/Applications/tomakast.app` and loads the agent, which starts the launcher.
2. Open the launcher with the hotkey, not from a terminal. Repeat A.4 (and A.6 if Part A
   differed).
3. `grep spike-ql ~/Library/Logs/tomakast.log | tail -200 > ~/Desktop/spike-ql-installed.log`.
4. Restore after Step 4 (below), not now, if Step 4 follows directly.

| Criterion | `just try` (A) | launchd app (B) |
|---|---|---|
| (a) launcher stays up when the panel shows (`cmd-y`) | pending (user) | pending (user) |
| (b) ↑/↓ reach the list, panel follows | pending (user) | pending (user) |
| (c) Space, Esc, `cmd-y` close it; launcher as before | pending (user) | pending (user) |
| (d) all of it in the launchd-started app | — | pending (user) |
| `orderFront:` keeps the launcher key (`launcher_key_after=true`, `panel_key=false`) | pending (user) | pending (user) |
| Object that answered `acceptsPreviewPanelControl:` | pending (log) | pending (log) |
| What a nil-URL item shows | pending (user) | — |

## Step 2: Thumbnails of dataless files — measured

`QLThumbnailGenerator.shared`, `generateRepresentations(for:)`:
- 128×128 pt at scale 2;
- one request per file, run from a terminal;
- flags checked right after each reply, after the 20 s wait, and again 30 s later.

| File (all dataless) | Types asked | Replies (time) | Dataless after (+30 s) |
|---|---|---|---|
| PDF, 35 KB | Thumbnail | Thumbnail 181×256 px, a real page image (385 ms) | yes |
| JPEG, 714 KB | Thumbnail | Thumbnail 172×256 px, the real photo (197 ms) | yes |
| zip, 5.6 MB | Thumbnail | none: `QLThumbnailErrorDomain` 3, `NoCloudThumbnail` (1.2 s) | yes |
| text, 18 KB | LowQualityThumbnail | none: error 3, `NoCloudThumbnail` (1 s) | yes |
| JPEG, 368 KB | LowQualityThumbnail | Thumbnail 192×256 px (the better type came instead) | yes |
| PDF, 270 KB | All | Icon 256×256 (the PDF type icon); LowQuality error 2 `NoCachedThumbnail`; Thumbnail 181×256 px, real page | yes |
| zip, 5.6 MB | All | Icon 256×256 (zip type icon); LowQuality error 2; Thumbnail error 3 | yes |

- **Answer: yes.** For a dataless PDF or JPEG, the generator returns a real thumbnail and the
  file stays dataless (`ls -lO`: `compressed,dataless` before and after, all six files).
- Error 3 names the source: these are **iCloud's own cloud thumbnails**, not a download.
- Where iCloud has none (zip, plain text), there is no thumbnail and no download. The Icon type
  gives the type icon.
- **Unknown:** whether they need the network, or come from a local cache when offline. Not
  tested offline.

## Step 3: Walking iCloud — measured

`spike_walk walk`:
- one thread, depth first;
- `std::fs::read_dir` and `lstat` only;
- `setiopolicy_np(3, 1, 1)` (materialise OFF, thread scope). It returns 0, and `getiopolicy_np`
  reads back 1. The process default is 0.

| Root | Entries | Dirs | Dataless files | Dataless dirs | `EDEADLK` | Time |
|---|---|---|---|---|---|---|
| `com~apple~CloudDocs` | 165,022 | 13,953 | 150,971 (of 151,069 files) | 16 | 16 | 3.94 s cold, 1.43–1.60 s warm |
| all of `Mobile Documents` | 166,355 | 14,567 | 151,522 | 70 | 70 | 1.51 s warm |

- **`EDEADLK` comes from reading entries, not from opening.**
  - `fs::read_dir` (opendir) on a dataless folder succeeds under OFF. The first
    `readdir`/`getdirentries` fails with `EDEADLK`.
  - Any policy switch must therefore wrap the iteration, not only the `read_dir` call.
  - `ignore`'s `.flatten()` drops that error silently.
- **Every dataless folder is a package.**
  - In CloudDocs: 11 `.app` on the iCloud Desktop, 2 `.xcodeproj`, 2 `.xcworkspace`, 1
    `.bundle`.
  - Elsewhere in `Mobile Documents`: `.epub`, `.pxm`, `.textbundle`, `.playgroundbook`,
    `.swiftpm`, `.workflow`, `.band`, `.logicx`.
  - Not one ordinary folder of the 13,937 non-package folders in CloudDocs is dataless.
- **The system package test is safe and complete.**
  - `NSWorkspace isFilePackageAtPath:` under OFF says yes for all 69 dataless folders tested
    (70 less the one fetched below).
  - Every flag stayed set, checked right after and 20 s later.
  - ~35 µs per call warm (debug build).
  - A fixed list of 30 extensions recognised only 18 of the 70.
- **The walk the module would do.** This is `ignore::WalkBuilder` with `index.rs` `walker()`
  settings: hidden skipped, `.gitignore` and `.ignore` on, `require_git`, the built-in
  folder names filtered, under OFF.
  - It gives 119,390 entries in CloudDocs in ~0.5–1.0 s warm, with 15 `EDEADLK` (the packages
    above).
  - That is ~10× the spec's "about 11k to depth 4".
  - Three folders hold 90%: a video project folder 60k, a laptop backup 25k, music projects
    23k.
- **Ignore files.**
  - CloudDocs holds 125 `.gitignore` / `.ignore` files, all dataless; 118 are inside git
    repositories.
  - After the module-like walk under OFF, all 125 were still dataless, both right after and
    30 s later.
  - `ignore` drops every I/O error on an ignore file (`dir.rs` `create_gitignore` →
    `maybe_push_ignore_io`), so the walk reported nothing.
  - `open(2)` of one under OFF succeeds and keeps the flag.
  - `read(2)` under OFF is **untested**: the agent's permission check refused that command, and
    it was not retried another way.
  - Either way, **`.gitignore` rules do not apply inside iCloud** while those files are
    dataless.
- **Listing a dataless folder with materialisation ON** (`spike_walk fetch`: ON around
  `read_dir` and its iteration only, then OFF):
  - Subject: the smallest dataless folder, a `.xcworkspace` package.
  - Under OFF: `read_dir` opened, iteration failed. Under ON: 3.25 s, 2 names returned.
  - Afterwards the folder was no longer dataless, and **everything inside was local**: the
    224 B file and a subfolder, 3 entries, none dataless, still so 30 s later.
  - This is consistent with iCloud syncing a package as one document, so that fetching the
    listing downloads the whole package.
    - It rests on one sample of 224 B, so inlining of tiny files is not ruled out.
    - The consequence for Task 3 is the same either way.
  - That package (a few KB of an old backup) is now downloaded on this Mac.
  - **Ordinary dataless folders: untested.** None exist on this machine, and no test folder was
    created in the user's iCloud Drive (it would sync to their other devices).
  - **Answers:**
    - names returned: **yes**;
    - the files inside stay dataless: **no**, for the one package tested;
    - ordinary folders: **untested**.
- **Nothing else was downloaded.** A walk of CloudDocs at the end of the session counted:
  - 165,025 entries, against 165,022 at the start: the 3 entries of the fetched package;
  - 150,972 dataless files, against 150,971: one more, newly synced from elsewhere, so no file
    lost its flag;
  - 15 dataless folders: 16 less the fetched one.
  - The 12 GB zip is still `0x40000060`.
- **Icons of dataless packages.**
  - `NSWorkspace iconForFile:` under OFF on a dataless `.app` and a dataless `.xcodeproj` keeps
    the flags, checked right after and 15 s later.
  - The `.app` gets the generic "prohibited" app icon, a white circle with a slash.
  - Under the default policy, which is what `file_icons` runs today, it is **untested**: it
    could pull a multi-GB game, so it was not tried.

## Step 4: Privacy prompts and signing — pending (user)

### What the code shows

- On `main` and this branch, `just install` does not sign the bundle. The binary carries only
  the linker's ad-hoc signature.
- The `worktree-calendar` branch (commit `aae0f2f`, `justfile` lines 257–266) already signs the
  bundle with the first `Developer ID Application` identity it finds, else ad-hoc. That is how
  the launcher installed now is signed.
- `security find-identity -v -p codesigning` lists that one Developer ID identity, and no
  `tomakast local` yet.
- The spike build adds `cmd-shift-i`:
  - On a thread with materialisation OFF, it walks CloudDocs (`readdir` + `lstat`) and lists
    `~/Desktop`, `~/Documents` and `~/Downloads`.
  - It logs `spike-walk:` lines with counts and errors. `EPERM` or `EACCES` means privacy
    refused.
- The files module itself also walks `~` at start (Desktop, Documents and Downloads included),
  so a prompt may appear as soon as the launcher starts.

### Checklist (user)

The spike's `just install` takes two environment variables:
- **`SPIKE_SIGN_IDENTITY=<name>`** signs the bundle (`codesign --force --deep`) after writing it
  and before the agent starts the launcher.
  - So no unsigned launch can raise, or be granted, a prompt first.
  - It prints the `Authority`, `Signature` and `CDHash` lines.
  - This departs from the brief's "sign by hand after `just install`, then `launchctl kickstart
    -k`". The by-hand way lets the unsigned build start and walk `~` before it is signed.
- **`SPIKE_BUILD_TAG=<n>`** goes into the binary and is logged by `spike-walk:` (`build=`).
  - A reinstall with a new tag is a real rebuild with a new `CDHash`.
  - A reinstall with the same source gives the same bytes. An ad-hoc signature would then not
    change either, and that would not test anything.

Steps:

1. **Identity:**
   - Keychain Access → Certificate Assistant → Create a Certificate…: Name `tomakast local`,
     Identity Type "Self Signed Root", Certificate Type "Code Signing".
   - Then record what `security find-identity -v -p codesigning` and
     `security find-identity -p codesigning` (without `-v`, lists invalid ones too) show for it.
2. **Ad-hoc round:**
   - `cd …/icloud-spike && SPIKE_BUILD_TAG=adhoc1 just install`.
   - `codesign -dvvv ~/Applications/tomakast.app 2>&1 | grep -E 'Signature|Authority|CDHash'`.
   - Open the launcher with the hotkey (the agent started it), then press `cmd-shift-i`.
   - Record every prompt, including any that appear right at start: its exact text, and the
     program it names (`tomakast`, `tomakast.app`, or another).
   - `grep spike-walk ~/Library/Logs/tomakast.log | tail -5`.
   - Then `SPIKE_BUILD_TAG=adhoc2 just install`; check that the CDHash differs; `cmd-shift-i`
     again: do the prompts come back?
3. **`tomakast local` round:**
   - `SPIKE_SIGN_IDENTITY="tomakast local" SPIKE_BUILD_TAG=local1 just install`. Allow keychain
     access if asked, and record any `codesign` error. The printed `Authority` should be
     `tomakast local`.
   - Hotkey, `cmd-shift-i`, record prompts.
   - Then `SPIKE_SIGN_IDENTITY="tomakast local" SPIKE_BUILD_TAG=local2 just install`; the
     CDHash differs; `cmd-shift-i`: do the prompts come back?
   - The by-hand form of the brief, for comparison if wanted:
     - `just install`, then `codesign --force --deep -s "tomakast local" ~/Applications/tomakast.app`
       and `launchctl kickstart -k gui/$(id -u)/app.tomakast`;
     - answer no prompt that appears before the kickstart.
4. **Optional, Developer ID round:** the same as 3 with
   `SPIKE_SIGN_IDENTITY="Developer ID Application: …"`, the identity already in the keychain.
5. **Restore** the everyday launcher: `just install` from `.claude/worktrees/calendar` (the
   build that was installed), or from the branch you choose.
6. Write down the Privacy & Security state again and compare it with the one noted before
   Step 1.

| Round | Prompt(s) and program named | Prompt again after reinstall? | `find-identity -v` lists it? |
|---|---|---|---|
| ad-hoc | pending (user) | pending (user) | — |
| `tomakast local` | pending (user) | pending (user) | pending (user) |
| Developer ID (optional) | pending (user) | pending (user) | yes (listed now) |

## Consequences

**Task 3 (rules and walker)**
- **Decide "package" before any listing, with the system's test.**
  - Use `NSWorkspace isFilePackageAtPath:` or `NSURLIsPackageKey` on the walking thread under
    OFF: safe and ~35 µs.
  - The plan's extension list misses `epub`, `pxm`, `textbundle`, `playgroundbook`, `swiftpm`,
    `workflow` (and more). With the planned `fetch_listing` in `filter_entry`, those would be
    **downloaded whole**.
  - If a list is kept, it is a fast path only. Every dataless folder still goes through the
    system test.
- **No `fetch_listing` for packages, ever. For ordinary dataless folders, do not fetch either**
  (the brief's rule, since a fetch was seen to download).
  - What stays unfindable: the contents of an ordinary folder that is not downloaded.
  - On this machine there is none (0 of 13,937), so today nothing is lost.
  - A folder created on another device and not yet synced would be listed by name only. Ask
    the user before shipping.
  - If a fetch is ever wanted, wrap the whole iteration in ON, not just `read_dir`, and test
    it first on a real ordinary dataless folder.
- **`EDEADLK` surfaces at iteration.** Count or log it instead of dropping it in `.flatten()`.
  Packages are not descended anyway.
- **OFF on every thread that touches iCloud paths.**
  - The walk in `index.rs` is single-threaded, so one call covers it.
  - The same goes for the threads of `walk_contents` / `drift` (`live.rs:840` `read_dir`) and
    the watcher, and for whatever thread calls `file_icons` for a path in iCloud.
- **`.gitignore` inside iCloud is not applied** (the files are dataless). Repositories kept in
  iCloud index everything except the built-in names. That is a user-visible outcome to tell
  the user, or to decide on.
- **Size.** CloudDocs alone adds ~119k entries (~10× the spec's estimate) and ~0.5–1 s warm
  (~4 s cold) to a full walk. Task 13's acceptance numbers should expect that.

**Task 5 (cloud mark) / file icons**
- A dataless `.app` asked by path under OFF gets the "prohibited" app icon. Under the default
  policy, the request is untested and could download.
- Ask a dataless package's icon by its type (extension) rather than its path, or show the
  prohibited icon as Finder does. Decide which with the user.

**Task 6 (thumbnails)**
- **Request thumbnails for dataless files too.** The generator returns iCloud's cloud thumbnail
  without downloading (PDF and JPEG measured).
  - Ask for `.thumbnail` only.
  - `NoCloudThumbnail` (error 3) or `NoCachedThumbnail` (error 2) means "keep the type icon",
    remembered per mtime as other failures are.
  - Keep a short per-request time limit, since a cloud thumbnail takes 0.2–1.2 s here.
  - The `cloud` refusal planned in `Thumbs::request` is not needed, within what was measured:
    PDF and JPEG up to 714 KB, and zip and text up to 5.6 MB.
    - Video, audio and other large files (the 135–275 MB ones here) were not requested.
    - A test that checks the flag after each request would guard a regression; run one on a
      dataless video before shipping.
- User-visible outcome: dataless zip and text files show their type icon, never a thumbnail.

**Task 9 (Quick Look presenter):** pending Step 1. From the code:
- Show with `orderFront:`, at the launcher's level + 1.
- Answer `acceptsPreviewPanelControl:` from the launcher's `NSWindow` (methods added at run
  time to GPUI's `GPUIPanel` class, YES only for the launcher's window), unless Step 1 shows
  the `nextResponder` variant is needed.
- Take `cmd-y`, Esc and Space through `intercept_keystrokes`, and follow the selection after
  each key.
- If the panel can become key (a click), `watch_window` must not hide the launcher while the
  panel is visible.
- The nil-URL placeholder's look is pending (Step 1, item 6).

**Task 12 (signing):**
- The calendar branch already signs `just install` with the Developer ID. Task 12's
  `tomakast local` self-signed identity edits the same recipe lines.
- Which identity `just install` uses, and the merge order of the two branches, is the user's
  call. Step 4's third round gives the data.
