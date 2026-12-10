# Filters and Sorting Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A bar of five menus (Where, Kind, Date, Size, Sort) on the Search Files screen. It filters and orders the results, also with an empty field. Under a non-Relevance sort the text matches strictly.

**Architecture:**
- The index gains size, creation time and a file kind per entry.
- A pure `filter` module holds the filter model, the entry tests, the strict matcher and the sort keys.
- `search` applies them in its parallel scan.
- `ListView` gains an optional bar of `ToolbarButton`s, drawn by the UI with the compose pad's anchored menus.
- The files module builds the bar, handles its choices, pushes forms for custom ranges, and walks a chosen folder outside the index into a temporary index.

**Tech Stack:** Rust; `gpui-kit` 0.10 / `gpui-pre` 0.3.12 for the UI; `ignore` for walks; `rayon` for the scan.

**Spec:** `docs/superpowers/specs/2026-12-08-filters-sorting-design.md`. The decisions doc `docs/superpowers/specs/2026-12-07-file-search-round2-decisions.md` ("Part 2") is the user's list of options.

## Global Constraints

- **Bar and keys:** five menus in this order: Where, Kind, Date, Size, Sort. `mod+1` … `mod+5` open them in that order. Menus take arrows, Enter, Esc, type-to-filter and the mouse.
- **Where:**
  - Everywhere;
  - Home folder;
  - iCloud Drive (macOS, when iCloud is indexed);
  - one per `[files] roots` entry when there is more than the default `~`;
  - Choose Folder….

  No Photos option, which belongs to part 4b.
- **Kind:** Any, Folder, Document, PDF, Image, Video, Audio, Archive, Spreadsheet, Presentation, Text & Code. Folder shows folders only; every other kind shows files only. Packages are files, by extension, and never Folder.
- **Date:** Any time, Today, Last 7 days, Last 30 days, This year, Custom range….
  - A Modified/Created switch chooses which date is tested. With Created, entries with no creation time are not shown.
  - Today and This year are in local time. "Last N days" means the last N × 24 h.
  - A custom range shows in the button as "12 Mar – 4 Apr".
- **Size:** Any size, Under 1 MB, 1–100 MB, 100 MB – 1 GB, Over 1 GB, Custom range… (Min and Max in MB). With any size filter on, folders and packages are not shown.
- **Sort:** Relevance, Newest, Oldest, Name, Largest.
  - Choosing the current sort again reverses it, and the button shows the direction with an arrow.
  - Newest and Oldest are one key, reversed, and the date follows the Modified/Created switch.
  - Name is natural and case-insensitive (`file2` before `file10`).
  - A size sort leaves out folders and packages; empty files stay.
- **Text under Relevance:** exactly as today.
- **Text under any other sort (option A):**
  - Every space-separated word must be found in the name, case- and diacritic-insensitively, either as a substring or used up in order by prefixes of the name's parts, where parts may be skipped.
  - A part starts at the name's start, after `_ - .` or a space, at a lower-to-upper change, and at a letter–digit change. In the parent path `/` and `›` also start a part.
  - Every reading Relevance uses counts: typed, other layouts, transliteration skeleton.
  - Rows are ordered by the sort, with ties broken by relevance.
- **Empty field:**
  - Under Relevance with no filter set: recents, as today.
  - With a filter set under Relevance: newest by the Date switch's date.
  - Under any other sort: that sort.
  - The top 100 are kept.
- **Resets:** filters and sort reset to defaults each time the screen opens, and are not saved.
- **Choose Folder…:**
  - The system folder dialog opens, and the launcher does not hide while it is up.
  - A folder with no entry in the index is walked on the fly into a temporary in-memory index, using the same walker and rules. The screen is `busy` until the walk ends.
  - The temporary index is dropped when the scope changes or the screen closes.
  - An unreadable folder shows an empty view saying so.
- **Index:** `SNAPSHOT_VERSION` 3. An old snapshot is not read, so a full walk follows. Nothing new is read beyond the metadata the walk already holds, and nothing is downloaded from iCloud.
- **Accessory:** under a date sort, the sorted date; under a size sort, the size; otherwise as today.
- **Scope:** Search Files only. The WIT does not change. Nothing is filtered in the root list or in plugins.
- **Test baselines on this Mac:**
  - UI: the 91 test-platform "not implemented" failures (list in the workspace's `ui-baseline.txt`).
  - Files: `search::tests::finds_a_name_that_is_not_utf8` and `prefilter_never_drops_a_match` fail. `live::` tests time out under load; run with `--test-threads=4`.
  - Clippy: pre-existing warnings in autostart.rs, locale.rs and plugin-host/tests/open.rs.

## Review Focus

1. **A typed query with filters on 540k entries stays as fast as today.** Filters run before the name test, and the scope test runs last. Task 3 measures both on a synthetic 500k-entry index and asserts a bound.
2. **The empty field with Sort = Largest, or Oldest, over iCloud placeholders.** Sizes and dates come from the placeholder's metadata, with no read of the file. Task 1 has a dataless test on macOS.
3. **Choose Folder… on a big external drive.** Results stream in, busy shows, and changing the scope mid-walk cancels it without stale rows arriving afterwards. Task 6 tests the cancel with a generation counter.
4. **Wrong keyboard layout or Latin-for-Cyrillic under Newest finds what Relevance finds.** Task 2 tests a Cyrillic name typed on a Latin layout and transliterated.
5. **Date edges around midnight and the new year, in local time.** Task 2 tests them with a fixed `now` and offset.

---

### Task 1: Index — size, creation time, file kind

**Files:**
- Create: `modules/files/src/kinds.rs` (the extension table)
- Modify: `modules/files/src/index.rs` (`Entry`, `EntryView`, `Kind`, `kind_of`, `Kind::of`, snapshot), `modules/files/src/lib.rs` (`mod kinds;`)
- Test: in `index.rs` and `kinds.rs`

**Interfaces:**
- Produces:
  - `pub enum FileKind { Folder, Document, Pdf, Image, Video, Audio, Archive, Spreadsheet, Presentation, TextCode, Other }` (`#[repr(u8)]`, `Copy`, `Eq`), in `kinds.rs`.
  - `pub fn kind_of_name(name: &OsStr) -> FileKind`: from the extension, lowercased; unknown or none → `Other`.
  - On `Entry`: `pub(crate) size: u64`, `pub(crate) created: Option<i64>`, `pub(crate) kind: FileKind`.
  - On `EntryView`: `size: u64`, `created: Option<i64>`, `kind: FileKind`.
  - The metadata struct `Kind` is renamed `Meta` and gains `size` and `created`. A folder's `size` is 0, and its stored `kind` is `Folder`.
- Packages stay `is_dir` with kind `Folder` in the index. Task 2 resolves them lazily.

- [ ] **Step 1: Write the failing tests:**
  - `kind_table`: `report.PDF` → `Pdf`, `a.tar.gz` → `Archive`, `x.heic` → `Image`, `main.rs` → `TextCode`, `deck.key` → `Presentation`, `sheet.numbers` → `Spreadsheet`, `notes.pages` → `Document`, `noext` → `Other`.
  - `walk_records_size_created_and_kind`: a 5-byte `a.txt` → size 5, `TextCode`, `created.is_some()` on macOS; a folder → size 0, `Folder`.
  - `snapshot_v3_round_trips_size_created_kind`.
  - `old_snapshot_version_is_refused`: extend it to a version-2 snapshot built by hand → `None`.
- [ ] **Step 2: Run, expect failures:** `cargo test -p tomakast-module-files --lib index:: kinds:: -- --test-threads=4` fails to compile.
- [ ] **Step 3: Implement.**
  - Read `meta.len()` and `meta.created()` where `mtime` is read today: `kind_of` and `Meta::of`. `created()` errors become `None`.
  - Set `kind` at `insert_keyed` from `is_dir` and the name.
  - Snapshot: write per entry, after the flags and `mtime`, `u64 size`, `i64 created` (`i64::MIN` for none) and `u8 kind`. Raise the minimum entry length from 17 to 34. Set `SNAPSHOT_VERSION = 3`.
  - A dataless file's size and dates are its placeholder's `lstat`, as today. No reads.
- [ ] **Step 4: Run** the same command: the new tests pass, and only the two known `search::` failures remain.
- [ ] **Step 5: Run** `cargo clippy -p tomakast-module-files --all-targets` and `cargo fmt --check`, then commit: `feat(files): the index keeps size, creation time and file kind`.

### Task 2: Filter model, strict matching, sort keys

**Files:**
- Create: `modules/files/src/filter.rs`
- Test: in `filter.rs`

**Interfaces:**
- Consumes: `FileKind`, and `EntryView`'s `size` / `created` / `mtime` / `is_dir` (Task 1).
- Produces (all `pub(crate)`):
  - `struct Filters { pub where_: Where, pub kind: KindFilter, pub date: DateFilter, pub size: SizeFilter, pub sort: Sort }` with `Default` = all "any", Relevance.
  - `fn Filters::is_default(&self) -> bool`.
  - `fn Filters::any_filter(&self) -> bool`, which ignores the sort.
  - `enum Where { Everywhere, Home, ICloud, Root(PathBuf), Folder(PathBuf) }`.
  - `enum KindFilter { Any, Is(FileKind) }`.
  - `struct DateFilter { pub field: DateField, pub range: DateRange }`, with `enum DateField { Modified, Created }` and `enum DateRange { Any, Today, Last7, Last30, ThisYear, Custom { from: Option<NaiveDate>, to: Option<NaiveDate> } }`. Use `chrono` if it is already a workspace dependency; otherwise the date type the module's form handling already uses.
  - `enum SizeFilter { Any, Under1M, M1To100, M100To1G, Over1G, Custom { min_mb: Option<u64>, max_mb: Option<u64> } }`.
  - `struct Sort { pub key: SortKey, pub reversed: bool }`, with `enum SortKey { Relevance, Date, Name, Size }`. Newest is `Date` not reversed, Oldest is `Date` reversed, Largest is `Size` not reversed.
  - `struct Clock { pub now: i64, pub utc_offset: i32 }`: seconds, and the offset in seconds. It is passed in so tests fix it.
  - `fn passes(f: &Filters, e: &EntryView, package: impl FnOnce() -> bool, clock: &Clock) -> bool`. Every test except `where_`, which needs the path and is Task 3's. `package` is asked only for a dir with an extension that a kind or size test touches. A package counts as a file of `kind_of_name(name)` with unknown size.
  - `fn strict_words(query: &str) -> Vec<String>`: split at spaces, folded.
  - `fn strict_match(words: &[String], name: &str) -> bool`, with name readings handled by the caller.
  - `fn part_starts(name: &str) -> Vec<usize>`.
  - `fn natural_cmp(a: &str, b: &str) -> Ordering`.
  - `fn label(button: Button, f: &Filters) -> String` for button labels, with `enum Button { Where, Kind, Date, Size, Sort }`. Labels: "Everywhere", "Home", "iCloud Drive", the root's or folder's name, "Any kind" or the kind's name, "Any time" / "Today" / "Last 7 days" / "Last 30 days" / "This year" / "12 Mar – 4 Apr", prefixed "Created: " when `field` is Created; "Any size" / "Under 1 MB" / …; "Relevance" / "Newest ↓" / "Oldest ↑" / "Name A–Z" / "Name Z–A" / "Largest ↓" / "Smallest ↑".

- [ ] **Step 1: Write the failing tests:**
  - `date_edges`: with `utc_offset` +3 h and `now` = 2026-12-08 00:30 local:
    - Today includes 00:05 local and excludes 23:59 local of the day before;
    - This year includes 2026-01-01 00:00 local and excludes 2025-12-31 23:59;
    - Last 7 days includes `now − 7×86400 + 1` and excludes `now − 7×86400 − 1`.
  - `created_none_fails_created_filter_passes_modified`.
  - `size_filters`: buckets and boundaries 1 MB = 1 000 000 bytes, so 1–100 MB is `[1e6, 1e8)`; custom min only, max only; a folder fails any size filter.
  - `kind_folder_vs_files`: Folder passes a plain dir; Pdf fails a dir; a package dir named `x.pages` passes `Document` and fails `Folder`.
  - `strict_substring_and_parts`:
    - `vouch` matches `54386920_voucher.pdf` and `VoucherOld.txt`;
    - `ivp` and `vacpar` match `IMG_vacation_party.jpg`;
    - `vpz` and `vchr` do not;
    - `old` matches `VoucherOld` (case change);
    - `2` matches `file2` (letter–digit);
    - `cafe` matches `Café.txt`;
    - `report q3` (two words) matches `Q3 Report.pdf`.
  - `natural_order`: `file2` < `file10` < `File11`, case-insensitive.
  - `labels`: Newest ↓, Oldest ↑, "Created: Last 7 days", "12 Mar – 4 Apr".
- [ ] **Step 2: Run, expect failures:** `cargo test -p tomakast-module-files --lib filter::` fails to compile.
- [ ] **Step 3: Implement.**
  - Fold with the same case and diacritic folding the module uses for `match_text` and the core uses. Find it in `search.rs` / `crates/core`; do not add a crate.
  - `strict_match` per word: substring of the folded name, or a greedy-with-backtracking walk using a prefix at each chosen part start, in order.
- [ ] **Step 4: Run** the same command: it passes.
- [ ] **Step 5: Run** clippy and fmt, then commit: `feat(files): filter model, strict matching and sort keys`.

### Task 3: Search with filters and sort

**Files:**
- Modify: `modules/files/src/search.rs`
- Test: in `search.rs`

**Interfaces:**
- Consumes: Task 2's `Filters`, `passes`, `strict_words`, `strict_match`, `natural_cmp`, `Clock`; Task 1's fields.
- Produces:
  - `pub fn search_with(index: &FileIndex, query: &str, filters: &Filters, limit: usize, signals: &Signals, scope: &Scope, clock: &Clock) -> Vec<Found>`.
  - `pub(crate) struct Scope { prefixes: Vec<PathBuf>, exclude: Vec<PathBuf> }`, built by `Scope::of(where_: &Where, roots: &[PathBuf], cloud: &[CloudRoot], home: &Path)`. Everywhere is empty, meaning no test. Home is `[home]` minus the iCloud roots. ICloud is the iCloud roots.
  - `search()` and `recent()` keep their signatures and behaviour. With default filters, `search_with` returns exactly what `search` returns.

- [ ] **Step 1: Write the failing tests:**
  - `default_filters_equal_search`: same `Found` list for 5 queries.
  - `kind_pdf_empty_field_lists_newest_pdfs`.
  - `newest_strict_drops_weak_fuzzy`: files `voucher.pdf` (old) and `v_o_u_c_h_e_r.go` (new). `vouch` under Newest gives only `voucher.pdf`; under Relevance it gives both, `voucher.pdf` first.
  - `newest_finds_wrong_layout_and_translit`: a file `отчёт.pdf`. `jnxtn` (ЙЦУКЕН keys typed on QWERTY) and `otchet` both find it under Newest.
  - `largest_skips_folders_and_packages_keeps_empty_files`.
  - `scope_home_excludes_icloud`, `scope_folder_prefix`.
  - `parent_part_strict`: `proj/read` under Name.
  - `relevance_with_filter_empty_field_is_newest_by_date_switch`: with Created, files without a created date are not shown.
  - `filtered_search_is_fast` (`#[ignore]`d by default, run in Step 4): a synthetic 500 000-entry index; `vouch` with Kind=Pdf and Newest must finish in at most 1.5× the time of `search` for `vouch`. Print both times.
- [ ] **Step 2: Run, expect failures:** `cargo test -p tomakast-module-files --lib search:: -- --test-threads=4`.
- [ ] **Step 3: Implement.**
  - In the chunk loop, test `alive`, then `passes`, then:
    - Relevance: the existing prefilter and score.
    - Otherwise: the prefilter over every reading, then `strict_match` over the typed text, each layout reading's text and, for a name in another script, the skeletons.
  - Then the scope prefix on the survivor's path; build the path only for survivors.
  - Pick the top-k by the sort key: `(key, relevance)` with the existing `best`. Name needs the name, so collect `(id, folded name)` for survivors and select with `natural_cmp`.
  - Empty field rules as in Global Constraints.
- [ ] **Step 4: Run** the tests, then `cargo test -p tomakast-module-files --release --lib filtered_search_is_fast -- --ignored --nocapture`. Record the times in the report.
- [ ] **Step 5: Run** clippy and fmt, then commit: `feat(files): search with filters and sort`.

### Task 4: Core — a filter bar on list views

**Files:**
- Modify: `crates/core/src/view.rs` (`ListView`, `MenuOption`), and every `ListView { … }` literal (about 40, in crates and modules) and every `MenuOption { … }` literal
- Test: `crates/plugin-host` convert test (plugins give an empty bar)

**Interfaces:**
- Produces:
  - `ListView.filters: Vec<ToolbarButton>`, doc: "Menus drawn between the search field and the rows; internal, like `layout`: a plugin's list has none."
  - `MenuOption.picks_folder: bool`, doc: "Choosing it opens the system folder dialog; the chosen folder's path is sent as the row id instead of the option's id. Cancel sends nothing."
- [ ] **Step 1:** Add the test `list_view_from_plugin_has_no_filters` in the convert tests.
- [ ] **Step 2: Run** `cargo test -p tomakast-plugin-host convert`: it fails to compile.
- [ ] **Step 3:** Add the fields, then `filters: Vec::new()` and `picks_folder: false` in every literal.
- [ ] **Step 4: Run** `cargo build --workspace --all-targets` and the convert test: both pass.
- [ ] **Step 5:** Commit: `feat(core): list views can carry a filter bar`.

### Task 5: Files module — the bar, choices, forms, reset

**Files:**
- Modify: `modules/files/src/screen.rs` (`view` takes the bar and the accessory), `modules/files/src/lib.rs` (`Screen` gains `filters: Filters`; event handling; `screen_rows` uses `search_with`)
- Test: in `lib.rs` and `screen.rs` tests

**Interfaces:**
- Consumes: Tasks 2–4.
- Produces:
  - Button ids `"filter-where"`, `"filter-kind"`, `"filter-date"`, `"filter-size"`, `"sort"`, in that order, with shortcuts `"mod-1"` … `"mod-5"`. Use the action-shortcut spelling the codebase already uses for `mod+…`; check `toggle-layout`'s.
  - Option ids:
    - `where:everywhere|home|icloud|root:<n>|choose`, where `choose` has `picks_folder: true`;
    - `kind:any|folder|document|pdf|image|video|audio|archive|spreadsheet|presentation|text`;
    - `date:any|today|7|30|year|custom|switch`, where `switch` is titled "Use Created date" or "Use Modified date" and flips `field`;
    - `size:any|lt1m|1m-100m|100m-1g|gt1g|custom`;
    - `sort:relevance|date|name|size`, where choosing the current key flips `reversed`. The titles are "Relevance", "Date", "Name", "Size".
  - `selected` marks each button's current option.
  - Form view ids `"files/date-range"`, with Date fields `from` and `to`, and `"files/size-range"`, with text fields `min` and `max` in MB. Submitting sets the filter and pops back to the list.
  - Footer and labels: `Filters::label` (Task 2). A button not at its default is shown active; add `ToolbarButton.active: bool` if there is no other way to say it, and tell the reviewer.
- [ ] **Step 1: Write the failing tests:**
  - `screen_has_five_filter_buttons_with_labels_and_shortcuts`.
  - `choosing_kind_pdf_resends_rows_of_pdfs_only`.
  - `choosing_sort_date_twice_reverses_it_and_the_label`.
  - `date_switch_flips_field_and_label`.
  - `custom_date_range_form_sets_the_filter`, including an empty `from`.
  - `custom_size_range_rejects_min_above_max_with_a_form_error`. Use the existing form-error mechanism if there is one; otherwise swap the two values. Say which.
  - `choose_folder_with_an_indexed_path_scopes_results`.
  - `filters_reset_when_the_screen_opens_again`.
  - `accessory_follows_the_sort`: size under Size, the created date under Date+Created.
  - `where_lists_roots_only_when_more_than_home`.
- [ ] **Step 2: Run, expect failures:** `cargo test -p tomakast-module-files --lib -- --test-threads=4`.
- [ ] **Step 3: Implement.**
  - The selection goes back to the first row on any filter change.
  - The size accessory format is decimal: "512 KB", "3.4 MB", "1.2 GB".
  - A folder chosen under Choose Folder… that has no index entry goes to Task 6's path. Until then it scopes to nothing, with a `// Task 6` marker.
- [ ] **Step 4: Run** the tests: they pass, apart from the known two.
- [ ] **Step 5: Run** clippy and fmt, then commit: `feat(files): filter bar on Search Files`.

### Task 6: A chosen folder outside the index is walked on the fly

**Files:**
- Modify: `modules/files/src/lib.rs`, plus `modules/files/src/live.rs` if the walk runs on its worker; `modules/files/src/index.rs` if `FileIndex::walk` needs a variant for one root
- Test: in `lib.rs` tests

**Interfaces:**
- Consumes: Task 5's `Where::Folder(path)` and `FileIndex::walk`.
- Produces:
  - `FileIndex::walk_one(root: &Path, rules: &Rules) -> FileIndex`: the same walker and rules, with one root.
  - A temporary index held in `Screen` with a `generation: u64`.
  - Results stream: re-send the screen as the walk grows, coalesced as today, and with `busy` until it ends.
- [ ] **Step 1: Write the failing tests:**
  - `folder_outside_index_is_walked_and_found`: a tempdir outside the roots holding `a.pdf`. Choose it; the rows contain `a.pdf`, `busy` was true and ends false.
  - `changing_scope_cancels_the_walk_and_drops_it`: start a walk, switch Where to Everywhere; no row from the old walk arrives later (generation check), and the temporary index is gone.
  - `unreadable_folder_shows_an_empty_view_saying_so`, on Unix with mode 000.
  - `closing_the_screen_drops_the_temporary_index`.
- [ ] **Step 2: Run, expect failures.**
- [ ] **Step 3: Implement.**
  - The walk runs off the module thread, in the same way the main walk is run.
  - Partial results go to the module through the existing refresh path. A stale generation is dropped.
  - Filters, sort and text apply to the temporary index with `search_with` and an empty scope.
- [ ] **Step 4: Run** the tests with `-- --test-threads=4`: they pass.
- [ ] **Step 5: Run** clippy and fmt, then commit: `feat(files): a folder outside the index is walked on the fly`.

### Task 7: UI — draw the bar, open its menus, pick a folder

**Files:**
- Create: `crates/ui/src/views/filter_bar.rs`
- Modify:
  - `crates/ui/src/launcher_view/toolbar.rs`: generalise `toolbar_clicked`, `toolbar_button_named`, `toolbar_shortcut`, `menu_place` and `menu_button` from "the compose pad on top" to "the top view's buttons", which are a pad's `toolbar` or a list's `filters`.
  - `crates/ui/src/views/list.rs` or `crates/ui/src/launcher_view.rs`, wherever the list body is laid out, to place the bar between the header and the list.
  - The menu choice path, for `picks_folder`.
- Test: `crates/ui/tests/list_grid.rs` (or a new `crates/ui/tests/filter_bar.rs`)

**Interfaces:**
- Consumes: Task 4's `ListView.filters` and `MenuOption.picks_folder`.
- [ ] **Step 1: Write the failing tests:**
  - `bar_drawn_only_when_filters_present`.
  - `mod_digit_opens_the_nth_menu`: `cmd-2` on macOS opens the Kind menu.
  - `choosing_an_option_sends_action_chosen_with_option_and_button_ids`.
  - `active_button_is_tinted`: the element carries the selection tint, or its test id or flag, if colour is not observable.
  - `picks_folder_option_prompts_for_paths`: `cx.did_prompt_for_paths()`. When the prompt answers a path, `ActionChosen { row_id: <path>, action_id: "filter-where" }` is sent. On cancel, nothing is sent.
  - `bar_buttons_are_labelled_for_accessibility`: "Where: Everywhere".
  - `bar_stays_above_tiles_in_rows_layout`.
- [ ] **Step 2: Run, expect failures:** `cargo test -p tomakast-ui --test list_grid`.
- [ ] **Step 3: Implement.**
  - Reuse the compose pad's button and menu drawing. Do not duplicate it: extract it from `views/scratchpad.rs::header_toolbar` into `filter_bar.rs`, so both pads and lists use it.
  - Folder picking uses `prompt_for_paths` with directories only, as `settings/window.rs` does.
  - The launcher must not hide while the dialog is up. Find what hides it on deactivation (window.rs / the app delegate) and hold it open for the dialog's lifetime. Report what you found.
  - Esc with a menu open closes the menu only.
- [ ] **Step 4: Run** list_grid and `--lib`, then the full `cargo test --no-fail-fast -p tomakast-ui` once, comparing failing names with the baseline. Then clippy and fmt.
- [ ] **Step 5:** Commit: `feat(ui): the filter bar on list views`.

### Task 8: Acceptance

- [ ] **Step 1:** `just install`. Check `codesign -dvv ~/Applications/tomakast.app` shows `Authority=Developer ID Application: … (D2D4W5G4B8)`. Note the time of the first full walk after the update, from `~/Library/Logs/tomakast.log`.
- [ ] **Step 2:** Count `find ~/Library/Mobile\ Documents/com~apple~CloudDocs -flags +dataless | wc -l` before and after the user tries:
  - Where = iCloud Drive with Sort = Largest;
  - Kind = PDF, Date = Last 7 days, empty field.

  Expect the same count.
- [ ] **Step 3:** The user checks:
  - the five menus with `mod+1…5`;
  - Newest with a typed word;
  - Choose Folder… on an indexed folder and on `/Applications` or a USB drive, with busy showing and the launcher staying open;
  - custom ranges;
  - the reset on reopening;
  - typing speed with filters on.
- [ ] **Step 4:** Append the results under "Filters and sorting" in `docs/experiments/2026-12-icloud-thumbnails-preview-acceptance.md`, then commit: `docs(experiments): filters and sorting acceptance`.
