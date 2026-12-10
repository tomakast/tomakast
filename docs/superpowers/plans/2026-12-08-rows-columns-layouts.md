# Rows and Columns Layouts Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Search Files gets two picture layouts, Rows (justified) and Columns (masonry), with tiles shaped by each thumbnail's aspect ratio, and thumbnails grow to 512 px.

**Architecture:** The files module sends each row's aspect ratio (read from its cached thumbnail's PNG header) and one of four layouts. The UI places tiles with two pure functions (`justified`, `masonry`) over the ratios and the view's width, draws them absolutely positioned in a pixel-scrolled container, and moves the selection over the placed geometry.

**Tech Stack:** Rust workspace; GPUI via gpui-kit 0.10; `crates/core`, `crates/ui`, `crates/platform`, `modules/files`.

**Spec:** `docs/superpowers/specs/2026-12-08-rows-columns-layouts-design.md`

## Global Constraints

- Work on branch `file-search-round2` in `.claude/worktrees/file-search`; never commit on `main`; never push.
- WIT is unchanged; plugins never produce the new layouts and always give `aspect: None`.
- Four layouts on the Search Files screen only: List, Grid, Rows, Columns. Root list and Home unchanged.
- Rows and Columns have **no captions**; the footer's left side shows the selected tile's title instead of the screen's title; nothing when there are no results.
- Sizes (theme constants): Rows target height `120.` pt; Columns `5`; gap `4.` pt; tile corner radius `6.` pt.
- Aspect ratio is width / height; `None` or not finite or ≤ 0 places as `1.0`; placement clamps to `1/3 ..= 3`; a picture fills its tile (object-fit cover).
- Rows: full rows fill the width exactly; the last row (and a view that does not fill one row) keeps the target height, left-aligned; one tile wider than the width at target height is alone, scaled down to the width.
- Columns: each tile in order into the shortest column, ties leftmost; column width `(width - gap * (columns - 1)) / columns`.
- `ctrl+g` cycles List → Grid → Rows → Columns → List; its action title names the layout it switches to: "Show as List", "Show as Grid", "Show as Rows", "Show as Columns". Cmd+K also lists the other two as actions without a key, in the order List, Grid, Rows, Columns, skipping the current one.
- Thumbnails: 512 px on the longer side. macOS cache name `<md5>-<mtime>-512.png`; the old `<md5>-<mtime>.png` is never used for display but stays recognised by the prune. Linux: made into freedesktop `x-large`, read `x-large`, then `large`, then `normal`; a thumbnail that is not `x-large` is shown and ours is still asked for.
- Keyboard: Rows ←/→ previous/next tile in result order; ↑/↓ the tile in the row above/below whose horizontal centre is nearest. Columns ↑/↓ previous/next tile in the same column; ←/→ the tile in the adjacent column whose vertical centre is nearest. No wrapping; at an edge nothing moves.
- A refresh keeps the selected tile by id; a new query selects the first tile.
- Specs and plans in English. Each task runs `cargo fmt --check` and `cargo clippy` on the crates it touches with no new warnings (pre-existing ones in `crates/platform/tests/autostart.rs`, `crates/plugin-host/src/imports/locale.rs`, `crates/plugin-host/tests/open.rs` stay).
- macOS test baseline: `cargo test -p tomakast-ui` has 91 known failures (the GPUI test platform's `not implemented`); the gate is no new failure names. `tomakast-module-files` live:: tests time out under load: rerun failures with `--test-threads=4` before calling them new.

## Review Focus

1. A Rows or Columns view with 0, 1 or 2 results: no panic, tiles at target height (Rows) not stretched; the footer is empty with 0 results. → Task 4 (`one_tile_is_not_stretched`, `empty_places_nothing`), Task 5 (`empty_rows_view_has_no_footer_title`).
2. A broken or truncated cached PNG, or a 0-pixel header: the row's aspect is `None`, the tile is square, nothing panics. → Task 2 (`png_aspect_of_a_broken_header_is_none`), Task 4 (`bad_aspects_place_as_squares`).
3. `state.json` holding a layout this build does not know (a downgrade, a typo) keeps the rest of the state (opened files) and reads the layout as List. → Task 3 (`unknown_layout_keeps_the_rest_of_the_state`).
4. Switching layout with a tile selected keeps that file selected. → Task 5 (`switching_layout_keeps_the_selection`).
5. Arrows that arrive from the Quick Look panel or the Linux overlay move over the placed tiles, not by index. → Task 5 (`arrows_move_over_columns_geometry`: they go through the same `ListState` methods the launcher's arrows use).

---

### Task 1: Core layouts and row aspect

**Files:**
- Modify: `crates/core/src/view.rs` (`ListLayout`, `ListRow`)
- Modify: every `ListRow { … }` literal (14 files: `grep -rl 'detail_fields:' --include='*.rs' crates modules`)
- Modify: `crates/ui/src/views/list.rs` (exhaustive matches on `ListLayout`)
- Test: `crates/core` unit test in `view.rs`

**Interfaces:**
- Produces: `ListLayout::Justified` and `ListLayout::Masonry { columns: u8 }` (doc: Rows and Columns of the spec; `Rows` stays the plain list). `ListRow.aspect: Option<f32>`, doc "width / height of the row's picture, when known; only the Justified and Masonry layouts read it".
- Until Task 5, the UI draws `Justified` and `Masonry` like `Grid { columns: 5 }` (one match arm), so the build stays green.

- [ ] **Step 1: Write the failing test** `list_row_aspect_defaults_to_none_in_plugin_rows` in `crates/plugin-host/src/convert.rs` tests: a converted WIT row has `aspect == None`, and a converted list's layout is never `Justified`/`Masonry` for either WIT layout.
- [ ] **Step 2: Run** `cargo test -p tomakast-plugin-host --lib convert` — fails to compile (no field `aspect`).
- [ ] **Step 3: Implement** the two variants and the field; set `aspect: None` in every literal; in `list.rs` map `Justified | Masonry { .. }` to the grid path (`columns()` returns `Some(5)` for them).
- [ ] **Step 4: Run** `cargo test -p tomakast-plugin-host --lib convert` and `cargo clippy --workspace --all-targets` — pass, no new warnings.
- [ ] **Step 5: Commit** `feat(core): Justified and Masonry list layouts and a row's aspect ratio`

### Task 2: 512 px thumbnails and the PNG aspect

**Files:**
- Modify: `modules/files/src/thumbs.rs`
- Modify: `modules/files/src/lib.rs` (`thumbnail()`)

**Interfaces:**
- Produces: `pub const SIZE: u32 = 512;` `pub struct Cached { pub path: PathBuf, pub full: bool }` (`full`: made at `SIZE` — macOS always, Linux `x-large`); `Thumbs::cached(&self, path: &Path, mtime: i64) -> Option<Cached>`; `pub fn png_aspect(path: &Path) -> Option<f32>` (reads the first 24 bytes: PNG signature, `IHDR`, big-endian width at 16..20, height at 20..24; `None` for anything else or a zero side).
- `lib.rs` `thumbnail()` asks for a thumbnail when `cached` is `None` **or** `!full`, and returns the cached path either way.

- [ ] **Step 1: Write the failing tests** in `thumbs.rs`:
  - `cache_name_carries_the_size`: `cache_name(p, 7)` ends with `-7-512.png`; `is_cache_name` accepts both `"{32 hex}-7.png"` and `"{32 hex}-7-512.png"`, refuses `"{32 hex}-x-512.png"`.
  - `old_macos_thumbnail_is_not_shown_but_is_pruned` (macOS cfg): a file named by the old form is not returned by `cached`, and `prune` counts it.
  - `linux_reads_x_large_first_and_marks_full` (Linux cfg): with valid `normal`, `large` and `x-large` thumbnails `cached` returns `x-large` with `full: true`; with only `large`, `full: false`.
  - `linux_makes_into_x_large` (Linux cfg): `make` writes `x-large/<md5>.png` with the longer side 512 for a 1024×512 source (existing test helper pattern at `thumbs.rs:911`).
  - `png_aspect_reads_the_header`: a 512×256 PNG gives `Some(2.0)`.
  - `png_aspect_of_a_broken_header_is_none`: 10 bytes, a JPEG header, and a PNG with height 0 all give `None`.
- [ ] **Step 2: Run** `cargo test -p tomakast-module-files --lib thumbs` — fail.
- [ ] **Step 3: Implement**; macOS `make` passes `SIZE` to `tomakast_platform::thumbnails::make`.
- [ ] **Step 4: Run** `cargo test -p tomakast-module-files --lib` (rerun failures with `--test-threads=4`) — the new tests pass; no new failure names.
- [ ] **Step 5: Commit** `feat(files): 512 px thumbnails, and a thumbnail's aspect from its header`

### Task 3: Files module layouts, cycle and aspect on rows

**Files:**
- Modify: `modules/files/src/state.rs` (`Layout`)
- Modify: `modules/files/src/screen.rs` (`view`, `row_actions`, `row`, `Shown`)
- Modify: `modules/files/src/lib.rs` (`screen_rows`, the action handling at the `TOGGLE` match)

**Interfaces:**
- Consumes: Task 1's variants and `aspect`; Task 2's `Cached`, `png_aspect`.
- Produces: `Layout { List, Grid, Rows, Columns }`; `Layout::next(self) -> Layout` (replaces `flipped`); action ids: `screen::TOGGLE` (the `ctrl+g` cycle, unchanged id) and `screen::SHOW_LIST`, `SHOW_GRID`, `SHOW_ROWS`, `SHOW_COLUMNS` (`"show-list"` … `"show-columns"`). `screen::view` maps Rows → `ListLayout::Justified`, Columns → `ListLayout::Masonry { columns: 5 }` (`const MASONRY_COLUMNS: u8 = 5`). `Shown` gains `aspect: Option<f32>`.

- [ ] **Step 1: Write the failing tests**:
  - `screen.rs` `row_actions_cycle_and_list_the_others`: for each layout, the toggle's title is "Show as <next>" with `ctrl+g`, followed by the other two "Show as …" actions with no shortcut, in the order List, Grid, Rows, Columns skipping current and next. E.g. for `Grid`: toggle "Show as Rows", then "Show as List", "Show as Columns".
  - `lib.rs` `toggle_cycles_all_four_and_persists` (extend the existing toggle test at `lib.rs:2008`): four presses visit Grid, Rows, Columns, List; `State::load` follows; the pushed view's layout is `Justified` for Rows and `Masonry { columns: 5 }` for Columns.
  - `lib.rs` `show_as_columns_jumps_there`: choosing `SHOW_COLUMNS` from List lands on Columns and persists.
  - `lib.rs` `rows_carry_their_thumbnail_aspect`: in Rows, a file with a cached 512×256 thumbnail has `aspect == Some(2.0)` and `Icon::File(thumb)`; a folder has `aspect == None`; in List every row has `None`.
  - `state.rs` `unknown_layout_keeps_the_rest_of_the_state`: `{"layout":"Spiral","opened":{…}}` loads with `Layout::List` and the opened entries kept.
- [ ] **Step 2: Run** `cargo test -p tomakast-module-files --lib` — the new tests fail.
- [ ] **Step 3: Implement.** Thumbnails are used in Grid, Rows and Columns (`thumbed` checks `layout != Layout::List`). Unknown layout: a custom `Deserialize` or `#[serde(other)]` on a unit fallback that maps to `List`.
- [ ] **Step 4: Run** the files tests — new ones pass, no new failure names.
- [ ] **Step 5: Commit** `feat(files): Rows and Columns on the Search Files screen`

### Task 4: Tile placement and movement

**Files:**
- Create: `crates/ui/src/views/tiles.rs` (register in `views/mod.rs`)
- Modify: `crates/ui/src/theme.rs` (constants)

**Interfaces:**
- Produces:
  - `pub(crate) const ROWS_TARGET_HEIGHT: f32 = 120.; TILES_GAP: f32 = 4.; TILE_IMAGE_RADIUS: f32 = 6.;` in `theme.rs`.
  - `#[derive(Clone, Copy, Debug, PartialEq)] pub(crate) struct Tile { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }`
  - `pub(crate) fn placed_aspect(aspect: Option<f32>) -> f32` (None / not finite / ≤ 0 → 1; clamp `1/3 ..= 3`).
  - `pub(crate) fn justified(aspects: &[f32], width: f32, target: f32, gap: f32) -> Vec<Tile>` — one `Tile` per input, in input order.
  - `pub(crate) fn masonry(aspects: &[f32], columns: usize, width: f32, gap: f32) -> Vec<Tile>` — likewise; `columns` 0 is 1.
  - `pub(crate) fn height(tiles: &[Tile]) -> f32` (max `y + h`, 0 for none).
  - `#[derive(Clone, Copy)] pub(crate) enum Arrangement { Rows, Columns }`, `#[derive(Clone, Copy)] pub(crate) enum Move { Up, Down, Left, Right }`.
  - `pub(crate) fn step(tiles: &[Tile], arrangement: Arrangement, from: usize, to: Move) -> usize` — rules in Global Constraints. Rows and columns are recognised from the geometry (same `y` = same row in Rows, same `x` = same column in Columns, within 0.5 pt).
- Rows algorithm (not determined by the signature): walk the tiles; a row holding tiles with aspects `a₁…aₙ` filled to `width` has height `(width - gap·(n-1)) / Σaᵢ`; add the next tile while that height stays ≥ `target`; close the row when adding would drop it below `target`, using the height without the tile — except a row of one tile whose height at full width is below `target` (a wide tile): it is alone at that height. The final row uses `target` (but never more than the height that fills the width).

- [ ] **Step 1: Write the failing tests** (unit, in `tiles.rs`):
  - `full_rows_fill_the_width`: aspects `[1.5, 1.0, 0.75, 1.5, 1.0, 0.75, 2.0]`, width 600, target 120, gap 4: every row but the last has `last.x + last.w` within 0.01 of 600, all tiles of a row share `y` and `h`, rows don't overlap (next `y` = previous `y + h + 4`).
  - `last_row_keeps_target_height`: the last row's `h == 120` and its right edge < 600.
  - `one_tile_is_not_stretched`: `[1.0]` → `Tile { x: 0, y: 0, w: 120, h: 120 }`.
  - `wide_tile_is_alone`: `[3.0, 1.0]` at width 300, target 120 → the first tile alone with `w == 300`, `h == 100`; the second on the next row.
  - `empty_places_nothing`: both functions return `[]`; `height(&[]) == 0.`
  - `masonry_goes_to_the_shortest_column`: `[0.5, 1.0, 1.0]`, 2 columns, width 204, gap 4 → column width 100; tile 0 at x 0 h 200, tile 1 at x 104 h 100, tile 2 at x 104 y 104.
  - `masonry_ties_go_left`: `[1.0, 1.0, 1.0]`, 3 columns → x of 0, then 1st and 2nd column; then a 4th `[1.0]` goes to column 0.
  - `bad_aspects_place_as_squares`: `placed_aspect` of `None`, `Some(f32::NAN)`, `Some(0.)`, `Some(-1.)`, `Some(f32::INFINITY)` is 1; of `Some(10.)` is 3, of `Some(0.1)` is 1/3.
  - `rows_moves`: on a fixed two-row geometry, Right from a row's last tile goes to the next row's first; Down picks the tile below with the nearest centre x; Up from the first row stays.
  - `columns_moves`: on a fixed 3-column geometry, Down stays in the column; Right goes to the adjacent column's tile with the nearest centre y; Left from column 0 stays; Down from a column's last tile stays.
- [ ] **Step 2: Run** `cargo test -p tomakast-ui --lib tiles` — fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — pass.
- [ ] **Step 5: Commit** `feat(ui): place tiles in justified rows and masonry columns`

### Task 5: Draw Rows and Columns

**Files:**
- Modify: `crates/ui/src/views/list.rs` (state, navigation, render)
- Modify: `crates/ui/src/views/grid.rs` or a new fn in `tiles.rs` for a picture tile
- Modify: `crates/ui/src/launcher_view.rs` (footer context; the arrow handlers at ~1123 and ~2286)
- Test: `crates/ui/tests/list_grid.rs`

**Interfaces:**
- Consumes: Task 1 variants and `aspect`; Task 4 functions and constants.
- `ListState` keeps the last placement (`Vec<Tile>`, and the width it was made for) computed at render; `select_prev/next/left/right` use `tiles::step` for `Justified`/`Masonry` (arrangement Rows/Columns) and do nothing when there is no placement yet. `is_grid()` stays true for them (the launcher's arrow routing at `launcher_view.rs:1123` sends ←/→ to the list).
- Width: the scroll container's bounds from the previous frame; on the first frame, the window's viewport width minus the list's horizontal padding (implementer reads the padding from the existing list render). After a width change the next render re-places.
- Scrolling: pixel offset on the container's `ScrollHandle`, so the selected tile's `y .. y+h` is within the visible range after every move.
- Drawing: tiles absolutely positioned in a relative child of height `tiles::height`; a tile with `Icon::File` (or `Icon::InCloud(File)`) draws the image at the tile's size, `ObjectFit::Cover`, radius `TILE_IMAGE_RADIUS`, clipped; any other icon draws the panel's tile fill with the icon centred at `theme::IMAGE_SIZE`. The cloud mark of `Icon::InCloud` sits on the tile's bottom-right corner at `IMAGE_SIZE * CLOUD_MARK_FRACTION`, inside the tile. The selected tile has a 2 pt ring in the selection colour. Each tile keeps `id(("tile", ix))`, `Role::ListItem`, `aria_label(title)` for tests and accessibility.
- Footer: for a list view in `Justified`/`Masonry`, the footer context is the selected row's title (empty string with no rows) instead of `footer_context(provider, title)`.

- [ ] **Step 1: Write the failing tests** in `crates/ui/tests/list_grid.rs` (helpers there: `list(layout, rows)`, push effects):
  - `rows_view_fills_the_width`: 8 rows with aspects `Some(1.5)`, `Some(0.75)`… in `Justified`: the tiles of the first row (same top) span from the container's left to its right within 1 px; all have the same height.
  - `columns_view_puts_the_next_tile_in_the_shorter_column`: aspects `[Some(0.5), Some(1.0), Some(1.0)]` in `Masonry { columns: 2 }`: tiles 1 and 2 share a left edge, tile 0 is in the other column.
  - `arrows_move_over_columns_geometry`: same view, Down from tile 1 selects tile 2; Left from tile 2 selects tile 0; Right from tile 0 selects tile 1 or 2 by nearest centre (assert the computed one).
  - `footer_shows_the_selected_title_in_rows`: footer context reads the selected tile's title; after Right it reads the next one.
  - `empty_rows_view_has_no_footer_title`: no rows → empty context, no panic.
  - `switching_layout_keeps_the_selection`: select the third tile in Grid, the module switches the view to `Masonry` with the same rows → the third row's id is still selected.
  - `cloud_mark_sits_inside_a_wide_tile`: a row with `Icon::InCloud(File(..))` and `aspect Some(2.0)`: the mark's bounds lie within the tile's bounds, at its bottom-right corner (within 1 px).
- [ ] **Step 2: Run** `cargo test -p tomakast-ui --test list_grid` — new tests fail (note any that fail with the known `not implemented` platform panic: those count as baseline class, and must then be covered by a `TOMAKAST_NO_KEYBOARD=1` run as in part 1).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p tomakast-ui` — the new tests pass; failure names ⊆ the 91 baseline.
- [ ] **Step 5: Commit** `feat(ui): draw Rows and Columns, move over their tiles`

### Task 6: Acceptance

- [ ] **Step 1:** With the user's OK, `just install`; check `codesign -dvv ~/Applications/tomakast.app` shows `Authority=Developer ID Application: … (D2D4W5G4B8)`.
- [ ] **Step 2:** Count `find ~/Library/Mobile\ Documents/com~apple~CloudDocs -flags +dataless | wc -l` before and after the user scrolls an iCloud photo search (`img_`) in Rows and Columns with Quick Look arrowing; expect the same count.
- [ ] **Step 3:** The user checks: tiles take their shape as thumbnails arrive and keep it on the next open; arrows follow the layout, also from Quick Look; the footer shows the selected name; `ctrl+g` cycles all four; thumbnails look sharp; the thumbnail cache size after the scroll (`du -sh ~/Library/Application\ Support/tomakast/files/thumbnails`).
- [ ] **Step 4:** Append the results to `docs/experiments/2026-12-icloud-thumbnails-preview-acceptance.md` under a "Rows and Columns" heading; commit `docs(experiments): Rows and Columns acceptance`.
