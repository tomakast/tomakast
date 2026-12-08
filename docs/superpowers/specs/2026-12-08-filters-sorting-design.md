# Filters and sorting for Search Files

Date: 2026-12-08. Status: agreed with the user in chat; this document awaits their approval.
Part 2 of the file search round (`2026-12-07-file-search-round2-decisions.md`, "Part 2", which
this document builds on and does not repeat in full). Built on part 1 (iCloud, thumbnails,
preview) and part 4a (Rows and Columns). Work happens on branch `file-search-round2`.

## Intent

Search Files finds a file by its name and nothing else. The user wants to narrow and order
the results the way Finder and Spotlight can: where the file is, what kind it is, when it was
changed or made, how big it is, and to see the newest or the largest first. Filters with an
empty field are a search of their own ("PDFs from the last 7 days").

## Goals

- A bar under the search field of the Search Files screen with five menus:
  - **Where**
  - **Kind**
  - **Date**
  - **Size**
  - **Sort**
- `mod+1` … `mod+5` open them in that order. Each menu takes arrows, Enter, Esc and
  type-to-filter, and works with the mouse.
- The options are those of the decisions doc, except Photos (below).
- Filters and text combine: a row is shown only if it passes every filter and the text.
- An empty field with any filter or sort not at its default lists every entry that passes,
  in the chosen order (top 100).
- Filters and sort reset to their defaults each time the screen opens.

## Non-goals

- Photos under Where: it comes with part 4b (Photos search), which adds the option and its
  submenu (all, favourites, albums) and the photo kinds.
- Pins: the Pinned section, and "filters apply to the Pinned section too", come with part 3.
- Filters or sort anywhere but Search Files: not in the root list, not for plugins. The WIT
  does not change.
- Searching file contents.
- Typed filter syntax (`kind:pdf`, `size:>1mb`): the bar is the only way in.
- Remembering filters between openings.
- Recursive folder sizes.

## Anti-goals

- Weak fuzzy matches at the top of a sorted list. Under Newest, a file whose name merely
  contains the typed letters in order must not outrank real matches. See "Text matching".
- A slower Search Files. Filtering must not make a typed query noticeably slower than today
  over the about 540,000 entries of the author's index.
- Downloading iCloud files to learn their size or dates: only what the walk already reads.

## How the parts work today

- **The index** (`modules/files/src/index.rs`). It is one `Entry` per path, holding:
  - name keys, `mtime` in seconds, the name, parent, depth;
  - `is_dir`, `cloud`, `alive`.
  - It has no size, no creation time, no kind.
  - The walk reads each entry's metadata (`kind_of`, an lstat) and keeps `is_dir`, `mtime`
    and `cloud` from it.
  - The index is saved as `index.bin`, `SNAPSHOT_VERSION = 2`.
- **Search** (`search.rs`).
  - A blank query lists recents (`recent()`).
  - Otherwise the query is split at the last `/` into a parent part and a name part. A
    parallel scan prefilters by a character mask, then scores the name fuzzily (the core
    `Matcher`); the parent part is scored fuzzily against the shown parent path.
  - `ranked()` mixes the score with lifts for opens, recency and depth. The top
    `screen::LIMIT` = 100 are kept.
- **Kind.** It is known only when rows are drawn: icons come from `MimeDb`, which reads the XDG
  mime globs on Linux and is empty elsewhere.
- **Screen state** in memory is `Screen { query, revision }`. The saved state (`state.json`)
  holds the layout and the open counts.
- **View.**
  - A `ListView` has no controls above its rows.
  - A compose pad has a toolbar of `ToolbarButton`s whose `MenuOption`s open in an anchored
    menu with a filter field (`crates/ui/src/launcher_view/toolbar.rs`). Choosing one sends
    `ActionChosen { row_id: option id, action_id: button id }`.
  - `FormView` has `Date` and text fields.
  - The settings window already opens the system folder dialog (`cx.prompt_for_paths`).

## Approaches

1. **A filter bar in core, filters applied in the module's scan** (chosen).
   - The index gains size, creation time and a kind category per entry.
   - The search applies the filters before scoring and the sort after.
   - The bar is a new optional part of `ListView`, drawn with the compose pad's toolbar
     menus.
2. **Spotlight (`mdfind`) for filtered queries on macOS.** Rejected:
   - it is a second search engine with different results on one platform only;
   - it does not exist on Linux;
   - its index skips what ours covers.
3. **Typed tokens in the field** (`kind:pdf`, as Everything and Finder allow). Rejected:
   - the user chose menus in the decisions doc;
   - tokens are hard to discover.

The user asked how Raycast, Alfred, Spotlight and Finder, Everything and HoudahSpot do this.
What the research found:
- None of them pairs fuzzy matching with a date or size sort.
- Spotlight matches by word start ("contains" is a separate operator). Everything matches
  substrings. HoudahSpot makes fuzzy one explicit operator.
- Raycast sorts only when browsing a folder, never fuzzy results.

That is the ground for the matching rule below (user's choice, option A).

## Design

### Index

- **New fields** on each entry: `size: u64` (bytes; 0 for folders), `created: Option<i64>`
  (seconds) and `kind: Kind` (a one-byte category). They are read from the metadata the walk
  already holds:
  - `created` comes from `Metadata::created()` and is `None` where the platform or the
    filesystem does not give it (some Linux filesystems).
  - Size and dates of an iCloud file that is not downloaded are those the placeholder reports,
    with no read of the file.
- **Kind** is worked out from the extension when the entry is inserted, from one table in the
  module, the same on every OS:
  - Folder (from `is_dir`).
  - Document (doc, docx, odt, rtf, pages…).
  - PDF.
  - Image (jpg, jpeg, png, gif, heic, tif, tiff, webp, raw formats…).
  - Video.
  - Audio.
  - Archive.
  - Spreadsheet.
  - Presentation.
  - Text & Code (txt, md, source files, config files…).
  - Other.

  The exact lists are the builder's.

  Packages (`.app`, `.rtfd`, a package `.pages`…) are indexed as folders (`is_dir`) but shown
  as files (`shown_as_file()`). For the filters they are files (spec author's call):
  - Kind goes by the extension: a `.pages` package is a Document, a `.key` package is a
    Presentation, `.app` is Other. A package is never a Folder.
  - Its size is unknown (0, as for a folder: lstat of a directory says nothing useful).
  - When the package test is too slow for the walk, apply it only to entries that pass the
    other tests, as the display does today.
- **Snapshot.** `SNAPSHOT_VERSION` becomes 3. An old snapshot is not read, so the first start
  after the update walks everything once (about 20 s on the author's Mac, as part 1 measured).
- **Cost.** About 17 bytes more per entry, roughly 9 MB more for 540,000 entries in memory and
  on disk. Accepted in the decisions doc.

### Filters

The screen's in-memory state gains a `Filters` value. Each filter's first option is its
default.

- **Where:**
  - Everywhere (all indexed roots);
  - Home folder (under `~`, iCloud roots excluded);
  - iCloud Drive (under the iCloud roots; shown only on macOS when iCloud is indexed);
  - one option per `[files] roots` entry, when there is more than the default `~`;
  - Choose Folder….

  Choose Folder…:
  - opens the system folder dialog;
  - the chosen folder becomes the scope, shown by its name in the button;
  - while the dialog is open, the launcher must not hide.

  **A folder outside the index** is walked on the fly (user's choice, option B). Examples are
  `/Applications`, a drive under `/Volumes` and `/opt`. More precisely, it is any folder with
  no entry in the index: outside every root, or skipped by the rules.
  - The module walks it into a temporary index of its own, kept in memory only for this
    screen. It uses the same walker and rules (hidden files, excludes, same filesystem from
    the chosen folder), and the walk reads the same metadata.
  - Results appear as the walk goes. The screen shows `busy` until it ends, and the refreshes
    are coalesced as they are today.
  - Filters, sort and text work on it exactly as on the main index.
  - Nothing is added to the main index or saved. The walk is cancelled and the temporary
    index dropped when the scope changes or the screen closes. Choosing the same folder again
    walks it again.
  - A folder that cannot be read shows an empty view saying so.

  A scope is a path prefix test on the entry's path, done once per entry that passes the
  name, so it stays off the hot path for most of the index.
- **Kind:** Any, then the categories above except Other. Folder shows folders only; every
  other kind shows files only.
- **Date:**
  - Options: Any time, Today, Last 7 days, Last 30 days, This year, Custom range….
  - A "Modified / Created" switch at the top of the menu chooses which date is tested and is
    remembered with the date filter.
  - Today and This year are in local time. "Last N days" means the last N × 24 hours.
  - Custom range… pushes a small form with From and To dates (either may be empty) and comes
    back with the range set, shown as "12 Mar – 4 Apr" in the button.
  - With Created chosen, entries with no creation time are not shown.
- **Size:**
  - Options: Any size, Under 1 MB, 1–100 MB, 100 MB – 1 GB, Over 1 GB, Custom range….
  - Custom range… is a form with Min and Max in MB.
  - With any size filter on, folders and packages are not shown.
- **Sort:**
  - Options: Relevance, Newest, Oldest, Name, Largest.
  - Choosing the current sort again reverses it; the button shows the direction with an
    arrow.
  - "Newest" and "Oldest" are one key, reversed. "Date" follows the Date filter's
    Modified/Created switch.
  - Name is a natural, case-insensitive order (`file2` before `file10`).
  - Largest reversed is smallest first.
  - A size sort leaves out folders and packages, whose size is not known (spec author's
    call). Otherwise smallest first would list only them. Empty files stay.

Every filter except Choose Folder costs a comparison of fields already in the entry.

### Text matching

- **Relevance** (the default): matching and ranking exactly as today: fuzzy name, fuzzy
  parent, lifts.
- **Every other sort** (user's choice, option A, the Spotlight rule widened):
  - The name part is split into words at spaces.
  - Each word must be found in the name, case- and diacritic-insensitively:
    - as a substring; or
    - letter by letter across starts of the name's parts.
  - A part starts at:
    - the name's start;
    - after `_`, `-`, `.` and a space;
    - at a lower-to-upper case change (`fooBar`);
    - at a letter–digit change.
  - "Letter by letter across starts" means the word is used up, in order, by prefixes of the
    name's parts, and parts may be skipped (spec author's call). So `ivp` and `vacpar` both
    find `IMG_vacation_party`, and `vpz` does not.
  - The parent part, if any, must be found the same way in the shown parent path, word by
    word. There `/` and `›` also start a part.
  - Every reading of the query that Relevance uses counts here too (spec author's call):
    - the text as typed;
    - the text read in the other keyboard layouts;
    - the transliteration skeletons (`Query.layouts`, `Query.skeleton` in `search.rs`).

    A query typed in the wrong layout, or in Latin for a Cyrillic name, finds the same files
    under Newest as under Relevance. The character-mask prefilter stays in front, per
    reading.
  - Rows that match are ordered by the sort alone, ties by relevance.

  Example:
  - Under Newest, `vouch` finds `54386920_voucher.pdf` (substring) and `VoucherOld.txt`.
  - `ivp` finds `IMG_vacation_party.jpg` (part starts).
  - `vchr` finds nothing, though Relevance would find all three.
- **Empty field:**
  - Under Relevance with no filter set: recents, as today.
  - With a filter set and Relevance: newest by the Date switch's date.
  - Any other sort: that sort.

### Search

- The scan tests filters first; they are cheap and drop most entries. The name test comes
  next: the prefilter, then fuzzy or the option A test. The scope test comes last.
- Under a non-Relevance sort the top 100 are kept by the sort key instead of the score, with
  the same parallel top-k.
- A sort over an empty field scans the whole index. It must still answer within what a typed
  query takes today. The builder measures both on the author's index and reports them.
- The row's accessory today shows the modified date. Under a date sort it shows the sorted
  date (modified or created); under Largest, the size. Otherwise it is as today.

### The bar (core and UI)

- `ListView` gains `filters: Vec<ToolbarButton>`, empty for every view but Search Files. It is
  drawn as a row of buttons between the search field and the list.
  - Each button shows its current choice ("Everywhere", "PDF", "Last 7 days", "Any size",
    "Newest ↓").
  - A button not at its default is drawn as active (the selection tint).
  - The menus are the toolbar's anchored menus, with their filter field.
- `mod+1…5` open the bar's buttons in order. While a menu is open the search field keeps its
  text. Esc closes the menu, and a second Esc behaves as today.
- Choosing an option sends `ActionChosen { row_id: option id, action_id: button id }`, as
  toolbar menus do. The module updates `Filters`, resets the selection to the first row, and
  re-sends the screen.
- The Modified/Created switch in the Date menu is a pair of options marked by `selected`;
  choosing one switches and keeps the menu open, if the toolbar menu can. Otherwise it closes
  and reopens. Builder's call, as long as one keystroke flips it.
- Choose Folder…:
  - The option carries a flag the UI recognises; a new `MenuOption.picks_folder: bool` is the
    likely shape, the builder's call.
  - The UI opens `prompt_for_paths` with directories only and sends the chosen path back
    through the same `ActionChosen` event, with the path in place of the option id.
  - Cancel changes nothing.
- The custom range forms are ordinary `FormView`s pushed by the module. Submitting pops back
  to the list with the filter set.
- In Grid, Rows and Columns the bar sits above the tiles as it does above the list.
- Accessibility: the bar is a toolbar of buttons, each labelled "Where: Everywhere" and so
  on.

## Testing

**Unit, in the module:**
- the kind table;
- each filter's test on entries;
- Today, Last 7 days and This year at the edges, in local time;
- option A matching:
  - substring;
  - part starts, including `_ - .`, case change and letter–digit;
  - several words;
  - the parent part;
  - diacritics;
- natural name order;
- reversing a sort;
- empty field with filters vs without.

**Index:**
- size, created and kind survive a snapshot round trip;
- a version 2 snapshot is refused and walked again.

**Module screen:**
- the bar's five buttons and their labels;
- choosing options re-sends the screen with the filter applied;
- Choose Folder with an indexed path, and with a path outside the index: the temporary
  walk finds its files, shows busy until done, and is dropped when the scope changes;
- a custom range from its form;
- filters reset when the screen opens.

**UI (GPUI tests):**
- the bar is drawn only when `filters` is not empty;
- `mod+1…5` open the menus;
- an active button is tinted;
- a `picks_folder` option opens the path prompt (`did_prompt_for_paths`).

**Manual, on the installed app:**
- PDFs from the last 7 days with an empty field;
- the largest files in iCloud Drive, with no downloads (dataless count unchanged);
- Newest with a typed word;
- Choose Folder… with the launcher staying open, on an indexed folder and on a USB drive or
  `/Applications`;
- typing speed with filters on.

## What is left to the builder

- The kind table's exact extensions.
- How a switch inside a menu is drawn.
- The exact shape of `picks_folder`.
- The accessory format for sizes.
- Whether `Kind` in the index reuses the module's existing name for "is_dir / mtime / cloud".
  It is called `Kind` today, so a rename is likely.
- How the scope test is made cheap: by parent id, or by path prefix on the few survivors.
