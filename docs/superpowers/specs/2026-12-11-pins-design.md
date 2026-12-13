# Pins

Part 3 of file search round 2. The round's decisions, including the first outline of pins, are
in `2026-12-07-file-search-round2-decisions.md` ("Part 3: pins"). This document settles what
that outline left open and replaces it where they differ.

## Why

Some things matter more than their usage history shows: a report you open twice a month, a
project folder, a rarely used command you never want to hunt for. Pins let the user say so.
A pinned thing is found from the first letter, sits above everything else when the query
names it properly, and is one look away on Home and in Search Files.

## Goals

- Pin and unpin from Ctrl+K, and with `mod+shift+p`, on anything that has a lasting identity:
  indexed items (apps, commands, static plugin items) and files and folders.
- Order pins by hand (Move Up / Move Down in Ctrl+K) and by editing `config.toml`.
- Pinned items lead the root search on a proper match, show in a Pinned section on Home and
  on top of Search Files.
- A pinned file or folder behaves like an indexed item: found from one character, takes a
  hotkey, survives restarts.

## Non-goals

- Photo pins. They come with the Photos stage, which adds the `photo:` entry form.
- Pinning a query, a calculator or translation answer, weather, or a row inside a plugin's
  own screen. None of these has a lasting identity.
- Following a file across a rename (bookmarks, inodes). A pin names a path.
- Section headers in the Grid, Rows and Columns layouts.

## Anti-goals

- A pin that silently disappears. A pin to something missing stays visible until the user
  unpins it.
- A scattered fuzzy match lifting a pin over a good unpinned match.
- Pin/Unpin damaging the user's `config.toml`: comments, layout and other keys stay as written.

## Storage (user, 2026-12-11)

A top-level `pins` list in `config.toml`, next to `[hotkeys]`, in pin order:

```toml
pins = ["apps/firefox.desktop", "file:~/Documents/Report.pdf", "file:~/Projects/tomakast"]
```

- An entry is either an item id (`provider/local`) or `file:` and a path. The path is
  absolute or starts with `~/`; written with `~/` when it is under the home folder.
- Files carry their path, not their item id: the id is an md5 of the path and cannot be turned
  back into one, and `path_of` only knows the 2000 items handed out last.
- A malformed entry (neither form, an invalid id, a relative path) is skipped with a warning,
  like other settings the launcher cannot use. `pins` joins the schema's collections, so it is
  no longer reported as "not a setting".
- **A file pin names its resolved path** (builder's question, my call): the path is resolved
  as the files module resolves its roots (`rules::resolve`, symlinks followed) before its id is
  computed, so a pin through a symlink gets the same id as the dynamic result and the Search
  Files row. A path that does not exist is taken as written. Pin writes the resolved path.
- Pin appends at the end. Unpin removes every entry that means the same item (same id after
  resolving), so a hand-written `file:/Users/me/a.pdf` next to `file:~/a.pdf` both go. Move Up
  / Move Down move the entry past a given other entry (below). All three go through
  `settings_edit::edit_list`, which gains a move edit next to `Add` and `Remove`, keeping
  comments as the other edits do.
- The config watcher picks up hand edits as it does for hotkeys.

Shared configs: a `config.toml` used on two machines carries both machines' file pins; the
ones whose path does not exist on this machine show as missing (below). Accepted.

## How it is built

One sensible way, taken without a choice offered:

- **The core owns the list.** `Settings` parses `pins`; the daemon hands the list to the core
  with the other preferences (`apply_preferences`) on start and on every config change. The
  engine, Home and the Ctrl+K panel read it from the core.
- **The files module publishes file pins as indexed items.** It already re-reads
  `config.toml` on its own. For each `file:` entry it publishes a static item, id
  `item_id(path)`, title the file's name, subtitle its folder, kind File or Folder, with the
  usual path actions. These sit in the index next to the "Search Files" command.
- To match a `file:` entry to the item id the core sees, the core computes the same id from
  the path: `item_id` (md5 of the path's bytes) moves from the files module into the core, and
  the module calls it there.

Rejected: each module keeping its own pins (two sources of truth, and the order across
modules would have no home); pins in `tomakast.db` (not editable by hand, the user picked
`config.toml`).

## Behaviour

### Pin / Unpin in Ctrl+K

- A launcher-owned panel entry, like Assign Hotkey: "Pin" or "Unpin", shortcut
  `mod+shift+p`, which also works without opening the panel. "Move Up" and "Move Down" follow
  it on a pinned item, each shown only where the move is possible.
- Offered on: an indexed item (its entry is the item id), and a File or Folder item from the
  files module, in the root list or on the Search Files screen (its entry is `file:` and the
  path). For the launcher to know the path, an item can carry its pin entry: a new optional
  field on `Item` / `ListRow`, set by the files module on path items. The launcher pins
  whatever entry the item carries; an indexed item without one is pinned by id.
- `mod+shift+p` is bound only where Pin is offered, through the selected item's actions as
  module shortcuts are matched (`shortcut::find`), not as a launcher-wide reserved key: the
  translator pad already uses it for "Change Source Language…" and keeps it.
- Move Up / Move Down move past the nearest pin shown in the same place: on Home, the
  neighbour in the Pinned section; on Search Files, the nearest file or folder pin (app and
  command pins in between keep their places). My call.
- Not offered on Fallback items, other dynamic answers, rows of plugin screens, and files
  whose path is not valid UTF-8 (TOML cannot hold it).

### A pin to something missing

- A `file:` entry whose path does not exist: the files module still publishes it, dimmed,
  subtitle "Not found". Enter does nothing; Ctrl+K offers Unpin, Move Up and Move Down only.
  Existence is checked when the pins are (re)published and when the module's watcher reports
  a change under the pinned path's folder. It is never removed from the config by the app: the
  file may be on an unmounted disk or in iCloud without a local copy.
- A missing pin of either kind does not match a root search and gets no lift (my call): it
  shows only in the Home Pinned section and on the Search Files screen's empty field, so another
  machine's pins in a shared config never lead the results.
- An id entry whose item is not in the index (an uninstalled plugin, a removed app): shown on
  Home the same way, titled with `ItemId::fallback_title()`. It cannot match a search.

### Root search

- A pinned file or folder is an indexed item, so the 3-character minimum and the file tie
  penalty (`PATH_TIE_PENALTY`) do not apply to it, and the core's "indexed item wins" rule
  drops the same file when it also comes back as a dynamic answer. No other dedupe is needed.
- **Lift:** a pinned item whose match is proper ranks above every unpinned item; pinned
  items among themselves keep pin order. Proper means every word of the query is a prefix
  of a word of the item's title or of one of its keywords, except a path item's path
  keyword: a pinned file is tested on its name only, so "pro" does not lift every pin under
  `~/Projects` (my call). Case and accents ignored; words
  split at spaces, punctuation and lower-to-upper case changes), with the same keyboard-layout
  and transliteration variants the matcher already tries. Any other match scores as it does
  today. The engine needs this test as a new function; nucleo's score has no word-start flag.
- **Empty query:** with "Show pinned on Home" on, pinned items form a "Pinned" section under
  the widget strip, before Suggestions, in pin order, and are left out of Suggestions and the
  kind sections below. With it off, pinned files and folders are left out of the empty query
  altogether (they would otherwise fill the Files section, which is empty today); pinned apps
  and commands stay in their sections as today. My call.

### Home settings

On the Launcher settings page:

- `launcher.pins_on_home`, "Show pinned on Home", bool, default on.
- `launcher.pins_layout`, "Pinned on Home as", choice List / Grid, default List. List draws
  root rows; Grid draws icon tiles with the title under the icon, as many per line as fit.

### Search Files

- Pinned files and folders come first, in pin order, then the usual results.
- Empty field: every pinned file and folder, then the recent files.
- With a query, or with filters set (Where, kind, dates, size): only the pins the screen's
  own match and filters keep. Sorting applies to the results below the pins, not to them.
- List layout: a "Pinned" section header, and the rest under "Recent" (empty field) or
  "Files" (with a query). No headers when nothing pinned is shown.
- Grid, Rows and Columns (user, 2026-12-11): no headers; pinned tiles go first and carry a
  pin badge. The row component gains no section support.
- A pinned row in any layout shows the pin mark, so it reads as pinned in List too.

### Hotkeys on pins

A pinned file can take a hotkey, like any indexed item. Its hotkey is stored as
`files/<md5>`, which cannot be read back into a path, so once the file is no longer pinned the
hotkey would show as a hash and do nothing. Unpinning a file from the launcher therefore also
removes its hotkey (my call); the Unpin entry says so ("Unpin (removes ⌘⇧R)") when there is
one. A pin removed by hand leaves the hotkey, shown as the hash, until the user removes it.

## Tests

Invariants only, per the project's test rules:

- Parsing: both entry forms, `~/` expansion, malformed entries skipped with a warning.
- `edit_list` move: swaps neighbours, keeps comments, no-op at the ends.
- Ranking: a pinned item with a proper match outranks a better-scored unpinned one; a
  scattered match does not lift it; pin order among pinned matches.
- A pinned file matches from one character, and appears once when it is also a dynamic
  answer.
- A pin to a missing path is published as not found and stays in the config.
- Search Files: pins first, filtered by query and filters, untouched by sort.

## Left to the builder

- Where the pin badge sits on a tile and in a row (`ListRow.accessories` looks like the place
  for rows).
- The Grid drawing of the Home Pinned section, within the existing tile styles.
- How the files module watches pinned paths outside the indexed roots, if its watcher does
  not already cover them.
