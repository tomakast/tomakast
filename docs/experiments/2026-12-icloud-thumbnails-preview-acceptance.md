# iCloud, thumbnails and preview: acceptance

Part 1 of the file search round 2 (spec: `docs/superpowers/specs/2026-12-07-icloud-thumbnails-preview-design.md`),
checked on 2026-12-08 on the author's Mac with the installed optimized build (`just install`,
branch `file-search-round2` rebased on `main` 90c65b3). The spike it builds on:
[2026-12-icloud-quicklook-spike.md](2026-12-icloud-quicklook-spike.md).

## Index

| | Before (main, no iCloud) | After |
|---|---|---|
| Entries | 596,422 | 542,687 |
| Folders | 106,895 | 111,074 |
| Full walk | 16.5–18.3 s | 22.4 s (first), 24.1 s (after a restart) |
| Saved index read | 0.4 s | 1.0 s |

iCloud Drive holds 165,023 entries, all of them walked. There are fewer entries overall
because packages (`.app`, `.photoslibrary`, `.key`…) are files now and the walk no longer goes
into them.

Resident memory of the daemon: 273 MB right after the first walk with iCloud, 84 MB after a
restart that read the saved index. The old build's 25 MB is not comparable: it had been
running for two hours and was mostly paged out.

## No downloads

`find ~/Library/Mobile\ Documents/com~apple~CloudDocs -flags +dataless | wc -l`. The second
count covers all of `Mobile Documents`.

| When | iCloud Drive | Mobile Documents |
|---|---|---|
| Before install | 150,988 | 151,613 |
| After the first walk | 150,988 | 151,613 |
| After a grid scroll over iCloud photos and arrowing with Quick Look open | 150,988 | 151,613 |

Nothing was downloaded.

## Results

| Query | Top results |
|---|---|
| `шенген` | folders `шенген`, `шенген 2`, file `шенген.zip`, all `iCloud Drive`, the zip with the cloud mark |
| `icloud/12 factor` | `12 factor app` (iCloud Drive), `12 factor app voice Project`, `12 factor app voice.als` |
| `obsidian/` | fuzzy matches deep in an iCloud backup (`com`, `java`, `Sirius`) |
| `voucher` | `54386920_voucher.pdf` (iCloud Drive, cloud mark), then fuzzy `.go` files |

`obsidian/` finds no vault because Obsidian is not installed on this Mac: by the spec's
Finder rule, an app's iCloud folder is indexed only while the app is installed. The user
kept that rule.

## Thumbnails

After scrolling a grid of iCloud photos (`img_`): 120 thumbnails, 12 MB. Files not downloaded
(TIF, DNG, JPEG, PNG) got thumbnails with the cloud mark. A portrait thumbnail with the mark
grew past its tile over the title; fixed in 61af11b.

## Manual checks

- Quick Look with Cmd+Y and Space works (user).
- Signing: `Authority=Developer ID Application: … (D2D4W5G4B8)` on the app and on
  `tomakast-raster`, after both installs.

## Rows and Columns

Spec: `docs/superpowers/specs/2026-12-08-rows-columns-layouts-design.md`. Checked on 2026-12-08
on the author's Mac with installed optimized builds from `fabdd77` to `34e0461`. The changes
between those builds came from the check itself; they are listed below.

- Signing: `Authority=Developer ID Application: … (D2D4W5G4B8)` after every install.
- No downloads: iCloud Drive's dataless count stayed at 150,988 through every install and the
  user's `img_` scrolling in Grid, Rows and Columns with Quick Look open.
- Thumbnail cache after the session: 91 MB, of which 370 files are the new 512 px ones and
  120 are the old 256 px ones, which the prune removes in time.
- Daemon resident memory: 94 MB right after the install, 350 MB at the end of the session,
  after many photo searches with the window open. The decoded images are freed when the window
  hides (`retain_all` per view).
- The user checked:
  - tiles take their shape as thumbnails arrive;
  - arrows follow the layout, also from Quick Look;
  - the footer shows the selected name;
  - `ctrl+g` cycles all four layouts;
  - the cloud mark and the selection read on white pictures.

Changes made during the check, at the user's request:
- The selected tile grows about 8%, centred, with an animation of about 100 ms and a soft
  shadow. Growth is capped at 12 pt per side so the ring stays in the view.
- A 2 pt ring in the text colour sits outside a 2 pt gap. In Rows and Columns the tile, the
  gap and the ring form one opaque card, so a neighbour does not show through. Grid tiles are
  4 pt taller (caption gap 8 pt) so the ring clears the caption.
- The cloud mark has no disc. It is a white glyph with a dark halo, the same everywhere. In the
  Grid it sits on the drawn picture's corner, not the square's.
