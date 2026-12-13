# File search, round 2: decisions for all four parts

Date: 2026-12-07. Status: agreed with the user in chat. This file records what was decided
across the whole round so it survives between sessions. Each part gets its own full design
before it is planned; part 1 is `2026-12-07-icloud-thumbnails-preview-design.md`.

## Status (2026-12-10)

Parts 1 and 2 and the Rows/Columns half of part 4 are built, in PR #11 (branch
`file-search-round2`), with the filter bar's keyboard focus and the Files settings rework
(`2026-12-09-*-design.md`). Left, each to be done as its own stage on its own branch:

1. **Part 3, pins:** built on branch `file-pins` (2026-12-11), per
   `2026-12-11-pins-design.md`, which settles what the outline below left open. Photo pins
   come with part 4.
2. **Part 4, Photos** (below): PhotoKit, Where = Photos, "Search Photos", plus the `photo:`
   pin entry.
3. **Part 2 acceptance record:** filters and sorting checked by hand, written up in
   `docs/experiments/` like the iCloud, thumbnails and preview one.

Small leftovers from PR #11, both raised with the user:

- **A root inside iCloud Drive with iCloud Drive itself removed** (`…/CloudDocs/Work`): the
  Settings page names it `iCloud Drive › Work`, the Where menu and the rows give the full
  path, because the module's `Places` knows iCloud names only through the cloud roots.
  Proposed: the module names such a root `iCloud Drive › …` too. Not decided.
- **The settings scrollbar slides off the edge as it fades** (gpui-base's exit animation
  moves it whatever the entrance). Kept as is by the user. A fix would vendor `gpui-base`
  under `third_party/` with a small patch to `ScrollbarVisibility::set_visible`, as
  `gpui-pre-linux` is.

## Why

macOS integration is weak. The main gap: files in iCloud are not found at all, because
`~/Library` is excluded from the index (`modules/files/src/rules.rs`) and iCloud Drive lives in
`~/Library/Mobile Documents`. Beyond that, file search should work like a proper file search
(filters, sorting), important things should be pinnable, Photos should be searchable, tiles
should respect the proportions of thumbnails, and a file should be previewable from the
results, as in Finder. Some of this is macOS-only, some is for every system.

## Order of work

1. iCloud + macOS thumbnails + preview (Quick Look on macOS, own preview window on Linux).
   Foundation: the layouts need real thumbnails.
2. Filters and sorting (the index gains creation time, size and kind).
3. Pins (core, root list, Home, Search Files).
4. Rows/Columns layouts + Photos (Photos builds on filters, thumbnails and layouts).

Approach picks (user, 2026-12-07): **PhotoKit** for Photos (not reading `Photos.sqlite`), the
**system `QLPreviewPanel`** in process for Quick Look (not `qlmanage -p`). iCloud is an
extension of the module's own index, not Spotlight, so fuzzy matching, layouts and
transliteration keep working (as the original file-search design chose).

## Part 1: iCloud, thumbnails, preview

See its own design.

- Privacy prompts (user, 2026-12-07): `just install` signs `tomakast.app` with a stable local
  self-signed identity, `tomakast local`, created once by the user. Permissions then survive
  rebuilds; this also serves Photos and Automation in part 4.
- A Files page in the settings window for every `[files]` key (user, 2026-12-07); today those
  keys have no control there.

- Preview key: `mod+y` (Cmd+Y on macOS, Ctrl+Y elsewhere) always; Space only while the search
  field is empty. In the preview: arrows move through the results and the preview follows;
  Space, Esc or `mod+y` close it. Works in Search Files, on Home pins and on file rows in the
  root list.
- Linux preview (spec author's proposal, accepted): an own window — images whole, text and
  code (first ~200 KB, monospace), a folder's contents as a list, otherwise a large icon with
  name, size and dates. PDF and video show the cached thumbnail when there is one. No full PDF
  or video viewer.

## Part 2: filters and sorting

A bar on top of the Search Files screen with five pop-up menus, `mod+1…5` open them,
arrows and type-to-select inside, mouse too.

- **Where:** Everywhere (home + iCloud Drive) / Home folder / iCloud Drive / Photos › all,
  favourites, albums / the folders of `[files] roots` / Choose Folder… (system dialog).
  Photos never appear under Everywhere.
- **Kind:** Any, Folder, Document, PDF, Image, Video, Audio, Archive, Spreadsheet,
  Presentation, Text & Code. For Photos: photos, videos, screenshots.
- **Date:** a Modified / Created switch (for photos, Created is the capture date); Any time,
  Today, 7 days, 30 days, This year, Custom range….
- **Size:** Any / under 1 MB / 1–100 MB / 100 MB–1 GB / over 1 GB / Custom range…. With a size
  filter on, folders are not shown (no recursive folder sizes).
- **Sort:** Relevance / Newest / Oldest / Name / Largest; the direction switches in the menu.
- Filters apply to the Pinned section too. They reset when the screen opens, except that
  "Search Photos" opens it with Where = Photos.
- An empty field with a filter set is a search: "Kind: PDF, Modified: 7 days" with no text
  lists all recent PDFs.
- Cost accepted: creation time, size and kind per index entry.

## Part 3: pins

- **Pinnable:** what is indexed (apps, commands, static plugin items: the same set item
  hotkeys accept) plus files, folders and photos. Not pinnable: query-time answers (calculator,
  translations, weather from a search), rows inside plugin screens. For those there is no Pin
  in Ctrl+K. Pinning a query to re-run was offered and not taken.
- **Actions:** Pin / Unpin in Ctrl+K, `mod+shift+p`; order changed with Move Up / Move Down in
  the same panel.
- **Storage:** a `pins` list in `config.toml`, next to `[hotkeys]`, editable by hand.
  **To confirm with the user before the pins design:** a file's item id is a hash of its path,
  so a list of ids would be neither readable nor reversible (`path_of` only knows opened
  files, capped at 2000). File pins store the path and photo pins the PhotoKit local
  identifier, e.g. `pins = ["apps/firefox", "file:~/Documents/Report.pdf", "photo:<id>"]`.
  The pins design must say what a pin to a renamed or deleted file shows.
- **Files and photos as indexed items:** the files and Photos modules publish pinned entries
  as static items, so pins survive restarts and can take a hotkey. The pins design must give a
  dedupe rule (the same file also returned dynamically) and say how they behave in the
  empty-query root sections and Suggestions, the 3-character minimum and the file tie penalty.
- **Search Files:** a "Pinned" section on top; empty field: all pinned files and photos; with
  a query: only matching ones; drawn in the current layout.
- **Root search:** a pinned item that matches the query ranks above every unpinned one, but
  only for a proper match (word start or name start), so a scattered fuzzy match does not lift
  it.
- **Home:** a "Show pinned on Home" setting and a grid / list choice; the Pinned section sits
  under the widget strip, before Suggestions.

## Part 4: layouts and Photos

- **Four layouts:** List / Grid / Rows (justified rows: one height per row, widths follow the
  aspect ratio) / Columns (masonry: one width per column, heights follow the aspect ratio).
  Columns: each next result goes into the shortest column; ↑/↓ move within a column, ←/→ to
  the tile in the next column nearest in height. Files without a thumbnail get a square tile
  with the icon. Layout needs each tile's aspect ratio before the thumbnail loads
  (`Icon::File` carries none): the design must say where it comes from.
- **Photos:** through PhotoKit. The first use of Where = Photos asks the system for access.
  Works only from `tomakast.app` (`just install`); the bundle needs the usage description.
  **To verify:** whether PhotoKit called without that key kills the process instead of
  failing; either way the Photos scope is hidden or disabled when the key is absent (e.g.
  under `just try`).
- Search by file name (`IMG_4821`); filters do the rest.
- **Enter opens the photo in Photos.app** (Automation permission asked once). Also Copy
  Image, Export to… (Downloads or a chosen folder), and preview.
- **Preview of a photo:** an asset has no file URL and the Quick Look panel needs one, so
  preview exports to a temporary file first. Under "Optimise Mac Storage" that is a
  download; thumbnails are always local.
- Content search (objects, people, places) is a separate big topic, not in this round.
