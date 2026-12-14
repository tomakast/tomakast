# iCloud files, macOS thumbnails and preview

Date: 2026-12-07. Status: agreed with the user in chat; this document awaiting their approval.
Part 1 of four; the decisions for the whole round are in
`2026-12-07-file-search-round2-decisions.md`. This design extends
`2026-11-22-file-search-design.md`; what it does not change stands.

## Intent

On macOS the launcher does not find files in iCloud: `~/Library` is excluded from the index
(`modules/files/src/rules.rs`), and iCloud Drive lives in
`~/Library/Mobile Documents/com~apple~CloudDocs`. That is the user's main complaint about macOS
integration. Two more gaps follow from "work like Finder": the grid on macOS shows only type
icons (no thumbnails), and there is no way to preview a file from the results.

This part is the foundation of the round: the later layouts (Rows, Columns) and Photos need
real thumbnails and the preview.

## Goals

- Files and folders in iCloud Drive, including the folders apps keep there (Obsidian, Pages…),
  are found like any other file, whether downloaded or not.
- They read as Finder shows them: `iCloud Drive › Obsidian › Notes`, not a container path.
- The grid on macOS shows real thumbnails for every type Finder can thumbnail (images, PDF,
  video, documents), iCloud files included.
- Preview from the results: `mod+y` (Cmd+Y on macOS, Ctrl+Y elsewhere) always, Space while the
  search field is empty. Quick Look on macOS, an own preview on Linux.

## Non-goals

- Spotlight as a source, content search.
- Downloading, evicting or "keep downloaded" actions for iCloud files.
- iCloud Photos (part 4), filters (part 2), pins (part 3), new layouts (part 4).
- A full PDF or video viewer on Linux.
- Windows preview and thumbnails (type icons stay; preview action absent there).

## Anti-goals (failure even if it works)

- **Indexing, thumbnailing or ranking downloads a file from iCloud.** The user has a 12 GB zip
  in iCloud Drive that is not on disk; a walk or a grid that pulls it down is a failure. Only
  an explicit open, preview or "Open With…" by the user may download.
- The index fills with app data nobody sees in Finder (game saves, `encryptedBackups`,
  messenger caches): there are 123 containers in `~/Library/Mobile Documents` here, most of
  them junk.
- A privacy prompt the user cannot place, or one that comes back after every rebuild.
- Preview that steals the launcher's keyboard, hides the launcher, or leaves the user unable to
  get back to the results with Esc.
- Typing in the field gets slower, or the window opens slower (as in the original design).

## Constraints

- What this machine shows (2026-12-07):
  - Files not downloaded carry the `dataless` flag (`ls -lO`: `compressed,dataless`;
    `SF_DATALESS` in `st_flags`).
  - Walking some folders in iCloud (`.app` bundles on the iCloud Desktop) fails with
    `EDEADLK` ("Resource deadlock avoided"): the system refuses to materialise a dataless
    folder for the walker.
  - `~/Desktop` and `~/Documents` here are local folders, separate from
    `com~apple~CloudDocs/Desktop` and `…/Documents` (different inodes).
  - About 11k entries under CloudDocs to depth 4.
- Built-in modules only; the WIT interface is unchanged. Core and UI changes stay small.
- The launcher's window does not become an ordinary active window (it makes the app active as
  it opens and hands focus back as it closes, per the macOS fixes). Quick Look must live with
  that.
- The installed app runs as `~/Applications/tomakast.app`, started by the launchd agent
  `app.tomakast` or by `tomakast`; `just try` runs an unbundled binary.

## Approaches

Decided with the user (2026-12-07):

1. **iCloud source.** Chosen: *extend the module's own index* to the iCloud folders. Fuzzy
   matching, layouts, transliteration and usage keep working. Rejected: Spotlight
   (`NSMetadataQuery`); its results do not go through the launcher's matcher, and the original
   design chose the own index for that reason.
2. **Quick Look.** Chosen: *the system `QLPreviewPanel` in the launcher's process*: the same
   panel as Finder; the launcher keeps the keyboard and drives it. Rejected: `qlmanage -p` as a
   child process. It is a debug tool, takes the focus, and the launcher's arrows cannot move
   it. It stays only as the named fallback if the spike below fails.
3. **macOS thumbnails.** Chosen (only sensible way): the system thumbnailer (QuickLook
   Thumbnailing, `QLThumbnailGenerator`), which covers every type Finder covers and knows
   iCloud. Rejected: decoding images ourselves as on Linux. It covers images only and would
   read (download) iCloud files.

## Design

### Step 0: a spike, before anything else

A throwaway build that answers these on this machine, written up in
`docs/experiments/2026-12-icloud-quicklook-spike.md`:

1. **Quick Look panel.** Pass when all of these hold:
   - the launcher does not hide when the panel shows;
   - arrow keys still reach the launcher's list and the panel follows the selection;
   - Space, Esc and `mod+y` close the panel, and the launcher is as before;
   - it works in the launchd-started app, not only from a terminal.

   If it fails, the fallback is `qlmanage -p` for one file at a time: no arrow-following, Esc
   returns to the launcher. Tell the user before taking the fallback.
2. **Thumbnails of files not downloaded.** Does `QLThumbnailGenerator` return a thumbnail for a
   dataless file without materialising it? Check by the flag staying set after the request.
   If it does not, dataless files get their type icon, never a request.
3. **Walking iCloud.**
   - Does walking `~/Library/Mobile Documents` raise a privacy prompt?
   - If so, which program is it attributed to (`tomakast.app` or the `~/.local/bin` command)?
   - Does an ad-hoc-signed rebuild bring it back?
   - With materialisation turned off for the walking threads
     (`setiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_THREAD, OFF)`), how
     many folders come back dataless (contents unknown)?
   - Allowing materialisation only around a folder's listing: does it fetch the names without
     downloading any file in it (the files' `dataless` flags stay set)?
   - **If a prompt appears and returns after a rebuild:** the user's choice (below, "Privacy
     prompts").

The iCloud indexing and the thumbnails do not depend on point 1: they ship even if the panel
fails.

### What is indexed in iCloud

- **Roots added on macOS:**
  - `~/Library/Mobile Documents/com~apple~CloudDocs`, all of it.
  - **App folders, by Finder's rule** (spec author's call): the `Documents` folder of a container
    `~/Library/Mobile Documents/<container>/` is indexed only when an installed app declares
    that container with a public document scope. That is the app's `Info.plist`
    `NSUbiquitousContainers` → `<container id>` → `NSUbiquitousContainerIsDocumentScopePublic` =
    true. Containers of apps not installed, or not public, are skipped. On this machine all
    123 containers have a `Documents` folder and 108 of them are empty app data, so "the folder
    exists" is not a filter.
  - The container's folder is shown and matched under the app's name
    (`NSUbiquitousContainerName`, else the app's display name), not as `Documents`.
  - The set is recomputed at each full walk (start, a `[files]` change, the periodic re-walk),
    so an app installed meanwhile gets its folder within the re-walk period (planning call).
  - Nothing else under `~/Library` is indexed; the `~/Library` exclusion stays for everything
    else.
- **Setting:** `[files] icloud = true` (default), also a switch on the new Files settings page
  (below). Off: none of the above is indexed. Applied live like the other `[files]` keys.
- The existing rules apply inside iCloud too: hidden files, `.gitignore`, the excluded names,
  `exclude` patterns.
- **No file contents downloaded while indexing.**
  - The walking and watching threads turn off materialisation for themselves (above), so no
    file read by the walker (`.gitignore`, `.ignore` included) is ever downloaded. A dataless
    file is listed from its metadata as any file.
  - **A dataless folder's listing may be fetched** (spec author's call): it is the names only, a
    few KB, and without it everything inside the folder stays unfindable.
  - The walker turns materialisation on only around reading a folder's listing, and back off
    before anything else.
  - A folder whose listing still fails is listed itself, without children, and re-tried on the
    next periodic re-walk.
  - The spike checks that fetching a listing does not download the folder's files.
- **Packages are files on macOS**, as in Finder: the walk does not descend into `.app`,
  `.bundle`, `.rtfd`, `.pages`, `.numbers`, `.key`, `.photoslibrary` and other packages.
  This applies to the whole index on macOS, not only iCloud. It removes the `EDEADLK` cases
  above and much junk. Builder's call how to detect a package: the system's own test, or a
  list of extensions plus the folder's package bit.
- **Watching:** the same FSEvents watch as the home folder; iCloud changes arrive as ordinary
  file events.
- **The same folder twice:** if a root resolves into another root (iCloud "Desktop &
  Documents" on another machine, a user root inside iCloud), entries are indexed once. Paths
  are compared after resolving symbolic links. Symbolic links themselves stay unfollowed, as
  today.

### How iCloud files read

- **Subtitle:** `iCloud Drive › …` instead of `~/Library/Mobile Documents/com~apple~CloudDocs/…`.
  A container shows the app's name: `iCloud Drive › Obsidian › Notes`.
  - The app's name is the display name of the installed app whose iCloud container it is.
  - If no app is found, the name comes from the container id's last part (`iCloud~md~obsidian`
    → `obsidian`).
  - Builder's call how to find the app: the apps module's scan of bundles, or Launch
    Services.
- **Matching with `/`:** the same rule as today, on the shown path: `icloud/notes` and
  `obsidian/notes` both find `iCloud Drive › Obsidian › Notes`.
- **Not downloaded:** a small cloud mark on the row (list) or the tile (grid), as Finder does.
  Opening, "Open With…", copying the path and Show in Finder work as for any file. Opening
  downloads it (macOS does that itself).
- "Copy Path" copies the real path.

### Thumbnails on macOS

- Requested when a tile in the grid becomes visible, as on Linux. The same queue rules apply:
  pending requests are cancelled when the results change, and nothing runs on the UI thread.
- Made by `QLThumbnailGenerator` at the grid's tile size × the screen scale. Stored as PNG in
  the module's own cache folder (`<cache>/files/thumbnails/`), keyed by the path and its
  modification time, as the freedesktop cache keys by URI and mtime. Builder's call: size cap
  and pruning of old thumbnails, as long as the folder stays bounded (a few hundred MB at most).
- **Dataless files:** per spike point 2. Either the system's thumbnail without a download, or
  the type icon. Never a request that downloads.
- A file the generator cannot thumbnail keeps its type icon, and the failure is remembered for
  that mtime so it is not asked again.
- Linux is unchanged.

### Preview

**One action for every system.** Every file and folder row, in Search Files and in the root
list, gets a "Quick Look" action (named "Preview" on Linux):

- **Key:** `mod+y` always, and Space while the search field is empty. The footer shows it next
  to the primary action, as the grid toggle is shown today.
- **While the preview is open:**
  - ↑/↓ (and ←/→ in the grid) move the selection in the results and the preview follows;
  - Space, Esc or `mod+y` close it and return to the results with the same selection;
  - Enter opens the selected file as usual;
  - typing goes to the search field and closes the preview.
- **Folders:** macOS shows what Quick Look shows for a folder; Linux shows the contents (below).
- **Other places:** Home pins get the same action in part 3. Rows of plugins and of other
  modules do not get it in this round.

**macOS: Quick Look.**

- The launcher's process shows the system `QLPreviewPanel` with the selected file. It acts as
  the panel's data source, so the panel shows the selected item and moves with the selection.
  - The keys above are handled by the launcher. When the panel itself has the keyboard, the
    panel's own arrow handling is routed to the launcher's selection.
  - Exact wiring is the builder's, within the spike's pass criteria.
- The launcher stays up while the panel is open. The panel closes when the launcher hides.
- **Dataless files** (spec author's call):
  - The file the preview was explicitly opened on is handed to Quick Look, which downloads and
    shows it. That is an explicit user action, so the anti-goal allows it.
  - A dataless file reached by moving the selection while the preview is open is **not**
    handed over. The panel shows a placeholder instead: the type icon, the name, "In iCloud,
    not downloaded", and the size. `mod+y` or Enter on it downloads and shows it.
  - Space on an empty field, as elsewhere, closes the panel.
  - This needs a per-item dataless check in the panel's data source, with tests.

**Linux: an own preview.**

- Drawn over the launcher's own window as an overlay, which keeps the keyboard in one place
  and avoids a second layer-shell surface. Spec author's call; a separate window is acceptable
  if the overlay does not fit.
- What it shows:
  - **Images:** the whole image, fitted into the overlay whatever its shape (a tall one is
    never cut at the window's edge). Decoded in the raster helper, never on the UI thread;
    the same size bounds as the thumbnailer. One the helper refuses (over 50 MB or 100 MP)
    goes to the system tools below.
  - **Text and code** (by MIME type): the first ~200 KB in the monospace font, no highlighting.
    Not valid UTF-8 → treated as other.
  - **Folders:** their entries as a list, folders first, names only, the first 500.
  - **PDF, video, and images the raster helper does not decode (HEIC, SVG, TIFF…):** drawn
    at the preview's size (1600 px on the longer side), not taken from a small thumbnail:
    a PDF's first page by poppler's `pdftoppm`, a video's frame by `ffmpegthumbnailer`
    (without the film strip its thumbnailer entry adds), anything else by the freedesktop
    thumbnailer installed for its type (`thumbnailers/*.thumbnailer`: glycin, evince…),
    asked for the large size. The tool reads the file from its standard input (opened by
    the thumbnailer's open rules) and runs in `bwrap` when that works (disk read-only, only
    its output folder writable, no network). The tools for one file get 5 s in all (the
    files module's searches wait meanwhile), and a file none drew is not tried again until
    it changes. The picture is decoded again by the raster helper into a kept rendition.
    Without a tool, or when it fails: the cached freedesktop thumbnail (`xx-large`,
    `x-large`, then `large`); otherwise as other. (Revised 2026-12-14: a 256 or 512 px
    thumbnail read as blurry in the preview.)
  - **Other:** the large type icon, name, size, modified and created dates.
- File reads are bounded and off the UI thread, and never follow a symbolic link into a FIFO
  or device (the thumbnailer's open rules).

- **`mod+y` on Linux is Ctrl+Y**, which the text field binds to Redo today; the preview takes it
  (spec author's call), redo stays on Ctrl+Shift+Z. The core refuses `mod+y` as an *action
  shortcut* (`RESERVED_CTRL_KEYS`): the preview key is wired by the launcher itself, outside
  that path. On macOS the kit lists `cmd-y` among its editing keys too, so the same applies
  there: the launcher's binding must win over the field's.

### Privacy prompts: a stable signature

The user's choice (2026-12-07): **`just install` signs `tomakast.app` with a stable local
identity**, so a privacy permission given once (iCloud folders, Desktop, Documents, Downloads,
later Photos and Automation) survives rebuilds.

- Today `just install` builds a fresh bundle with ad-hoc signing. macOS can treat each build as
  a new app and ask again.
- **The identity:** a self-signed code-signing certificate in the login keychain. The user
  creates it once: Keychain Access → Certificate Assistant → Create a Certificate…, name
  `tomakast local`, Identity Type "Self Signed Root", Certificate Type "Code Signing".
  - The exact steps go into the repo's install documentation, and `just install` prints them
    when the identity is missing.
  - The name can be overridden with `TOMAKAST_SIGN_IDENTITY`.
- **`just install` with the identity:** signs the bundle (`codesign --force --deep -s
  <identity>`, builder's call on the exact flags) after building it.
- **Without the identity:** ad-hoc as today, plus a one-line warning that permissions may be
  asked again after each install. The install never fails for lack of it.
- The spike (point 3) checks with the identity that a permission given once is not asked again
  after a second `just install`. That check is a pass criterion for this part.
- `just try` stays unsigned; its permissions are not promised.

### Settings, state

- `[files] icloud` (above) is the only new key.
- No new state; the preview's open/closed state is not remembered.

### The Files settings page

Today no `[files]` key has a control in the settings window
(`settings_schema::FILES_KEYS`: "no control in the settings window"); they are edited only in
`config.toml`. The user asked for a page (2026-12-07). It covers every `[files]` key, as the
other pages cover theirs:

- **Where it sits:** a "Files" page in the sidebar after Widgets, before About, with a
  file-search icon. The settings search finds it and its rows, as with any page.
- **Switches:**
  - **Files in search results** (`in_root`);
  - **iCloud Drive** (`icloud`, macOS only, absent elsewhere);
  - **Hidden files** (`hidden`);
  - **Respect .gitignore** (`gitignore`).
- **Folders** (`roots`): a list of the folders, shown as the launcher shows paths (`~/…`,
  `iCloud Drive › …`).
  - Each has a remove button.
  - "Add Folder…" opens the system folder picker. A path under the home folder is written
    with `~`.
  - Removing the last folder is allowed. The page then says that nothing is indexed but
    iCloud.
- **Excluded** (`exclude`): a list of the entries as written (paths and name patterns).
  - Each has a remove button.
  - "Add Folder…" uses the folder picker.
  - A text field with "Add" takes a name pattern (`*.iso`). A pattern that does not parse is
    refused under the field with the parser's reason, and is not written.
- **Behaviour like every other page:**
  - each change is written at once, keeping the file's comments and order;
  - the page follows outside edits of the file;
  - each key has the same reset-to-default and conflict handling as other keys;
  - the module applies the change live (a re-walk), as it does for a hand edit today.
- Lists of strings are a new kind of value for the settings window. Builder's call: a
  `ValueKind` of its own in the schema, or a custom page like Hotkeys and Widgets.
- Tests:
  - the page lists the keys' values;
  - add and remove write the right `config.toml`, comments kept;
  - a bad pattern is refused and not written;
  - the iCloud switch exists only on macOS;
  - an outside edit updates the page.

## Acceptance

- `just check` passes. New code has tests:
  - the iCloud roots and the container `Documents` rule;
  - the shown path and container naming;
  - `/` matching on the shown path;
  - packages not descended;
  - indexing a folder once when roots overlap;
  - the dataless mark;
  - the container rule (public-scope containers of installed apps only, titled by the app);
  - the preview not handing a dataless file reached by arrowing to Quick Look;
  - the thumbnail cache keying;
  - the preview keys: `mod+y` always, Space only on an empty field, Esc closing it.
- An acceptance note, `docs/experiments/2026-12-icloud-thumbnails-preview-acceptance.md`, with
  the spike's results and, on this machine:
  - the iCloud entry count and walk time;
  - resident memory before and after;
  - a few example iCloud queries and their top results;
  - proof that no dataless file lost its flag during a walk, a grid scroll over iCloud folders,
    and arrowing through them with the preview open;
  - the thumbnail cache size after scrolling a large folder.
- Manually, by the user, on the installed app: iCloud files found, thumbnails in the grid,
  Quick Look with arrows from Search Files and the root list.

## Left to the builder

The exact wiring of `QLPreviewPanel` into GPUI, package detection, how a container is mapped to
its app, thumbnail cache bounds, the cloud mark's look (within the theme), the Linux preview's
layout. Each is within the rules above.
