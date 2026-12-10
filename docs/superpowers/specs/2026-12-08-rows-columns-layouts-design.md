# Rows and Columns layouts for Search Files

Date: 2026-12-08. Status: agreed with the user in chat; this document awaits their approval.
The first half of part 4 of the file search round (`2026-12-07-file-search-round2-decisions.md`);
Photos, the second half, comes last, after filters (part 2) and pins (part 3). Built on part 1
(`2026-12-07-icloud-thumbnails-preview-design.md`): macOS thumbnails, the cloud mark, preview.
Work happens on branch `file-search-round2`.

## Intent

The Search Files grid draws every result as the same small square with the name under it, so
photos and scans lose their shape and most of the window is captions. The user wants pictures
shown well: tiles that keep each picture's proportions, as photo apps do. Two such layouts
were agreed for the round: **Rows** (justified rows, as in Google Photos and Flickr) and
**Columns** (masonry, as in Pinterest).

## Goals

- Search Files has four layouts: List, Grid (as today), Rows and Columns.
- **Rows:** every tile in a row has the same height; widths follow each picture's aspect
  ratio; the rows fill the width of the view.
- **Columns:** every column has the same width; heights follow each picture's aspect ratio;
  each next result goes into the shortest column.
- **No captions** in Rows and Columns (user's choice, option A): the tiles are only pictures.
  The selected tile's name shows in the footer, on the left, in place of the screen's title.
- A result with no thumbnail (a folder, a file of a type with none, any file on Windows) is a
  square tile with its icon centred.
- Keyboard: arrows move over the tiles as they are laid out (rules below); Enter, Cmd+K, the
  preview key and the rest work as in the grid.
- The cloud mark of a file not downloaded sits on the tile's bottom-right corner.
- Every OS. Where thumbnails exist (macOS: most types; Linux: images), tiles take their shape.

## Non-goals

- Photos.app search (the second half of part 4).
- Filters, sorting (part 2) and pins (part 3).
- These layouts for plugins: the WIT does not change; a plugin's list stays List or Grid.
- These layouts outside Search Files (root list, Home).
- Captions, hover effects, zoom or a changeable tile size.
- Downloading anything to learn its size.

## Anti-goals

- Tiles that jump around every time the view refreshes. A tile changes shape at most once:
  from square to its picture's shape, when its first thumbnail arrives. Its neighbours move
  then (a row is re-broken, later tiles shift): accepted, it is the price of not knowing the
  shape in advance. Refreshes are already coalesced (`Refresh::ask`), so thumbnails that
  arrive together re-lay out once. The selected tile is kept in view, not pinned to its
  on-screen position (spec author's call).
- A layout that makes the user lose the selection: a refresh keeps the selected tile selected.
- Blurry tiles: a tile is never drawn much larger than its thumbnail.

## How the parts work today

- `modules/files` builds the screen's rows (`screen_rows`, at most `screen::LIMIT` = 100) with
  a layout from its saved state (`state.rs` `Layout { List, Grid }`, in `state.json`). In
  the grid it puts the cached thumbnail in the row's icon (`Icon::File(thumb)`), and asks for
  the missing ones; when one is made, the screen is refreshed and the rows are sent again.
- Thumbnails are PNGs of at most 256 px on the longer side (`thumbs.rs` `SIZE`), aspect kept,
  in `<files data_dir>/thumbnails` on macOS and the freedesktop cache on Linux (`large`, then
  `normal`).
- The screen searches in the module (`SearchMode::Module`): every query sends new rows; the
  UI does not filter them.
- The layout toggle is a row action, "Show as Grid" / "Show as List", `ctrl+g`, also the
  screen's footer action.
- Core: `ListLayout { Rows, Grid { columns } }` (`Rows` there means the plain list). The UI
  draws `ListLayout::Grid` in `crates/ui/src/views/list.rs` with `grid::tile`, at
  `theme::IMAGE_SIZE` = 64, five per row; arrows move by index.

## Approaches

1. **The UI lays out from aspect ratios the module sends** (chosen). The module puts each
   result's aspect ratio in its row, read from the cached thumbnail's PNG header (24 bytes, no
   decoding); none without a thumbnail. Two pure UI functions place the tiles, given the
   ratios and the view's width; the arrows move over the placed tiles. The layout is easy to
   test as plain functions, and the module already refreshes the rows when a thumbnail
   arrives.
2. **The module lays out.** Rejected: it knows neither the view's width nor the display's
   scale.
3. **The UI learns each ratio from the image it loaded.** Rejected: the layout would follow
   GPUI's asynchronous image loading, re-laying out as each image decodes, which is harder to
   reason about and to test; the module refreshes the rows anyway.

Where the ratio comes from before any thumbnail exists was an open question of the round.
Spotlight has no pixel size for files not downloaded (checked on the user's Mac: `mdls`
answers null for dataless TIF and JPEG), and reading a file to learn it would download it.
So the thumbnail is the only source: a new picture is a square until its thumbnail arrives,
then takes its shape once. The thumbnail cache is the memory of the ratios: no separate store.

## Design

### Core

- `ListLayout` gains two variants: `Justified` (Rows) and `Masonry { columns: u8 }`
  (Columns). Names differ from the UI's because `Rows` already means the plain list.
  Plugins cannot produce them (WIT unchanged; the plugin host keeps mapping its two layouts).
- `ListRow` gains `aspect: Option<f32>`: the width-to-height ratio of the row's picture, when
  known. Every existing constructor sets `None`; plugins always give `None`. Only the new
  layouts read it.

### Files module

- `state.rs` `Layout` gains `Rows` and `Columns`, persisted in `state.json` like the others.
  A value the module does not know reads as `List`, as today.
- Thumbnails are asked for and shown in Grid, Rows and Columns alike.
- **Thumbnails grow to 512 px** on the longer side (spec author's call, from the builder
  check). At 256 px a phone screenshot (about 1:2.2) is 118×256 px, drawn about 280×600 px in
  a Columns tile on a 2× display: visibly blurry, which breaks the "never blurry" anti-goal.
  - macOS: the generator is asked for 512 px; the cache name gains the size, so the old
    256 px files are not reused and age out through the 300 MB prune.
  - Linux: made into and read from the freedesktop `x-large` folder (512 px) first, then
    `large`, then `normal` (a smaller one from another app is still shown until ours is
    made; it is not re-made when one of ours exists).
  - Cost: about four times the bytes per thumbnail (the 300 MB cap stays) and slower first
    generation. The Linux preview's larger decode is unchanged.
- Each row whose icon is a thumbnail carries the thumbnail's aspect ratio, read from its PNG
  header (width and height in IHDR). A header that cannot be read gives `None`.
- Layout actions: the row actions and the footer action change from one toggle to:
  - `ctrl+g` cycles List → Grid → Rows → Columns → List. Its action is titled by the layout
    it switches to ("Show as Grid", "Show as Rows", "Show as Columns", "Show as List"); it
    is the footer action, as today.
  - Cmd+K also lists the other two layouts as actions without a key ("Show as …"), so any
    layout is one step away.
  - The order of the four in Cmd+K is List, Grid, Rows, Columns, skipping the current one.
- `Masonry { columns: 5 }`. The view's width and five columns give about 140 pt per column in
  the launcher (builder may tune; see Sizes).

### UI

**Placement** (pure functions in a new `crates/ui/src/views/tiles.rs`, unit-tested):

- `justified(aspects: &[f32], width: f32, target: f32, gap: f32) -> Vec<Row>`: greedy rows.
  Tiles are added to a row while the row, scaled to fill `width`, would stay at least
  `target` tall; the row is then scaled to fill `width` exactly. A row with one tile wider
  than `width` at `target` height is that tile alone, scaled down. The **last row** keeps
  `target` height and is not stretched (left-aligned); so does a view whose tiles do not
  fill one row.
- `masonry(aspects: &[f32], columns: usize, width: f32, gap: f32) -> Vec<Column>`: each tile
  in order goes into the shortest column (ties: the leftmost); column width is
  `(width - gap * (columns - 1)) / columns`; a tile's height is that width divided by its
  ratio.
- A row with no ratio is a square (ratio 1). Ratios are clamped to 1:3 … 3:1 for placement,
  so a panorama or a screenshot of a long page does not make a sliver; the picture fills its
  tile and is cropped to it (object-fit cover). Unclamped pictures fit exactly.

**Sizes** (theme constants; starting values, builder may tune on the real window):

- Rows: target height 120 pt. Columns: 5. Gap between tiles: 4 pt. Tile corner radius: 6 pt.
- With 512 px thumbnails, a 120 pt row on a 2× display is about 240 px tall and a Columns
  tile about 280 px wide: sharp, also for a 1:3 picture (a 171×512 px thumbnail drawn about
  280×840 px is 1.6× in Columns, the worst case after clamping). Rows and Columns are the
  module's split: the module says Columns' count, the UI owns the Rows target height and
  every size (intended; the module never needs the Rows height).

**Drawing:**

- A tile with a thumbnail: the picture fills the tile, cover, rounded corners.
- A tile without: the square tile with the item's icon centred at `theme::IMAGE_SIZE` on the
  panel's tile fill.
- The cloud mark: on the tile's bottom-right corner, at the size it has in the grid. The
  existing `Icon::InCloud` drawing assumes a square of one size; the tile draws the inner
  icon at the tile's size and the mark itself.
- The selected tile: a ring in the selection colour around it (no caption to highlight).
- The view scrolls vertically by pixel offset (tiles are not uniform, so the grid's
  `scroll_to_item` on uniform rows does not apply); the selected tile is kept in view. A
  scroll container of its own is fine.
- The placement is computed at render from the view's width and kept in the list's state;
  the arrows use the kept placement. An arrow before the first render does nothing (there is
  nothing on screen); after a resize the next render recomputes it.
- Footer: in Rows and Columns, the left side shows the selected tile's title instead of the
  screen's title; nothing when there are no results.

**Keyboard** (over the placed tiles, also from the Quick Look panel and the Linux overlay,
which route arrows to the launcher today):

- Rows: ←/→ previous/next tile in result order (crossing row ends). ↑/↓ the tile in the row
  above/below whose horizontal centre is nearest the selected tile's centre.
- Columns: ↑/↓ previous/next tile in the same column. ←/→ the tile in the next column to the
  left/right whose vertical centre is nearest the selected tile's centre. No wrapping at the
  edges.
- At an edge with nowhere to go, nothing moves.
- When the rows are refreshed (a thumbnail arrived, a new query), the selected tile stays
  selected by its id, as in the grid; a new query selects the first tile.

**Order:** Rows read in result order, left to right, top to bottom. Columns place by
shortest column, so reading order is only roughly top to bottom (accepted: the agreed
masonry rule).

## What is left to the builder

- The exact theme values after seeing the real window.
- How the tiles are put on screen (absolute positions in a scroll container, or a flex row
  per Rows row and a flex column per Columns column), as long as placement comes from the two
  functions.
- Whether `justified`/`masonry` share a `Tile { x, y, w, h }` output type.

## Testing

- Unit: `justified` fills the width exactly on full rows; the last row keeps target height;
  one very wide tile is alone; clamping; empty input. `masonry` places into the shortest
  column, ties leftmost. Keyboard moves on fixed geometries (nearest centre, edges).
- Files module: the aspect ratio comes from a cached thumbnail's header, `None` without one
  or with a broken header; `ctrl+g` cycles all four and persists; Cmd+K lists the other three.
- UI (GPUI tests): a Rows view's full row spans the width; a Columns view puts a tall picture
  in one column and the next result in the shorter one; the footer shows the selected title;
  the cloud mark sits on a non-square tile's corner within its bounds.
- Manual, on the installed app: an iCloud photo folder in Rows and Columns; tiles take their
  shape as thumbnails arrive and keep it on the next open; Quick Look arrows follow the
  layout.
