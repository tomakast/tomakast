//! Where the tiles of the Rows and Columns layouts go, and how the arrow keys move between
//! them. Pure geometry: no drawing, no state.

/// A tile's rectangle, in points, from the top-left corner of the area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tile {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// How the tiles are laid out: justified rows, or masonry columns.
#[derive(Clone, Copy)]
pub(crate) enum Arrangement {
    Rows,
    Columns,
}

/// An arrow key.
#[derive(Clone, Copy)]
pub(crate) enum Move {
    Up,
    Down,
    Left,
    Right,
}

/// The aspect a tile is placed with: a missing, non-finite or non-positive one is a square, and
/// the rest is kept within `1/3 ..= 3` so that no tile is a sliver.
pub(crate) fn placed_aspect(aspect: Option<f32>) -> f32 {
    match aspect {
        Some(a) if a.is_finite() && a > 0. => a.clamp(1. / 3., 3.),
        _ => 1.,
    }
}

/// Justified rows: each full row is stretched to `width`, the last keeps `target` height.
/// One tile per aspect, in order.
pub(crate) fn justified(aspects: &[f32], width: f32, target: f32, gap: f32) -> Vec<Tile> {
    let aspects: Vec<f32> = aspects.iter().map(|a| placed_aspect(Some(*a))).collect();
    let mut tiles = Vec::with_capacity(aspects.len());
    let mut y = 0.;
    let mut start = 0;
    while start < aspects.len() {
        let fill = |from: usize, to: usize| {
            let sum: f32 = aspects[from..to].iter().sum();
            (width - gap * (to - from - 1) as f32) / sum
        };
        let mut end = start + 1;
        while end < aspects.len() && fill(start, end + 1) >= target {
            end += 1;
        }
        let h = if end == aspects.len() && fill(start, end) >= target {
            // The last row keeps the target height (never more than fills the width).
            target
        } else {
            fill(start, end)
        };
        let mut x = 0.;
        for a in &aspects[start..end] {
            let w = a * h;
            tiles.push(Tile { x, y, w, h });
            x += w + gap;
        }
        y += h + gap;
        start = end;
    }
    tiles
}

/// Masonry columns: each tile goes under the shortest column, the leftmost on a tie.
pub(crate) fn masonry(aspects: &[f32], columns: usize, width: f32, gap: f32) -> Vec<Tile> {
    let columns = columns.max(1);
    let col_w = (width - gap * (columns - 1) as f32) / columns as f32;
    let mut bottoms = vec![0.; columns];
    aspects
        .iter()
        .map(|a| {
            let h = col_w / placed_aspect(Some(*a));
            let mut col = 0;
            for (i, b) in bottoms.iter().enumerate() {
                if *b < bottoms[col] {
                    col = i;
                }
            }
            let tile = Tile {
                x: col as f32 * (col_w + gap),
                y: bottoms[col],
                w: col_w,
                h,
            };
            bottoms[col] += h + gap;
            tile
        })
        .collect()
}

/// The bottom of the lowest tile; 0 for none.
pub(crate) fn height(tiles: &[Tile]) -> f32 {
    tiles.iter().map(|t| t.y + t.h).fold(0., f32::max)
}

/// Tiles closer than this on an axis share a row or a column.
const SAME: f32 = 0.5;

/// The tile an arrow key moves the selection to; `from` itself at an edge. Rows are the tiles
/// sharing a `y`, columns the tiles sharing an `x`, as the geometry says.
pub(crate) fn step(tiles: &[Tile], arrangement: Arrangement, from: usize, to: Move) -> usize {
    let Some(cur) = tiles.get(from) else {
        return from;
    };
    match (arrangement, to) {
        (Arrangement::Rows, Move::Left) => from.saturating_sub(1),
        (Arrangement::Rows, Move::Right) => (from + 1).min(tiles.len() - 1),
        (Arrangement::Columns, Move::Up | Move::Down) => {
            let down = matches!(to, Move::Down);
            // The same column's tile just above or below: the nearest `y` on that side.
            tiles
                .iter()
                .enumerate()
                .filter(|(_, t)| (t.x - cur.x).abs() <= SAME)
                .filter(|(_, t)| {
                    if down {
                        t.y > cur.y + SAME
                    } else {
                        t.y < cur.y - SAME
                    }
                })
                .min_by(|(_, a), (_, b)| (a.y - cur.y).abs().total_cmp(&(b.y - cur.y).abs()))
                .map_or(from, |(i, _)| i)
        }
        (Arrangement::Rows, Move::Up | Move::Down) => {
            let down = matches!(to, Move::Down);
            let centre = cur.x + cur.w / 2.;
            // The adjacent row: the nearest `y` past this one.
            let adjacent = tiles
                .iter()
                .map(|t| t.y)
                .filter(|y| {
                    if down {
                        *y > cur.y + SAME
                    } else {
                        *y < cur.y - SAME
                    }
                })
                .reduce(|a, b| if down { a.min(b) } else { a.max(b) });
            nearest(tiles, from, adjacent, |t| t.y, |t| t.x + t.w / 2., centre)
        }
        (Arrangement::Columns, Move::Left | Move::Right) => {
            let right = matches!(to, Move::Right);
            let centre = cur.y + cur.h / 2.;
            let adjacent = tiles
                .iter()
                .map(|t| t.x)
                .filter(|x| {
                    if right {
                        *x > cur.x + SAME
                    } else {
                        *x < cur.x - SAME
                    }
                })
                .reduce(|a, b| if right { a.min(b) } else { a.max(b) });
            nearest(tiles, from, adjacent, |t| t.x, |t| t.y + t.h / 2., centre)
        }
    }
}

/// Among the tiles whose `line` is `adjacent`, the one whose `centre` is nearest to `target`;
/// `from` when there is no such line.
fn nearest(
    tiles: &[Tile],
    from: usize,
    adjacent: Option<f32>,
    line: impl Fn(&Tile) -> f32,
    centre: impl Fn(&Tile) -> f32,
    target: f32,
) -> usize {
    let Some(adjacent) = adjacent else {
        return from;
    };
    tiles
        .iter()
        .enumerate()
        .filter(|(_, t)| (line(t) - adjacent).abs() <= SAME)
        .min_by(|(_, a), (_, b)| {
            (centre(a) - target)
                .abs()
                .total_cmp(&(centre(b) - target).abs())
        })
        .map_or(from, |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masonry_zero_columns_is_one() {
        let tiles = masonry(&[1.0, 1.0], 0, 100., 4.);
        assert_eq!(
            tiles[1],
            Tile {
                x: 0.,
                y: 104.,
                w: 100.,
                h: 100.
            }
        );
    }

    #[test]
    fn empty_places_nothing() {
        assert!(justified(&[], 600., 120., 4.).is_empty());
        assert!(masonry(&[], 3, 600., 4.).is_empty());
        assert_eq!(height(&[]), 0.);
    }

    #[test]
    fn bad_aspects_place_as_squares() {
        for bad in [
            None,
            Some(f32::NAN),
            Some(0.),
            Some(-1.),
            Some(f32::INFINITY),
        ] {
            assert_eq!(placed_aspect(bad), 1.);
        }
        assert_eq!(placed_aspect(Some(10.)), 3.);
        assert_eq!(placed_aspect(Some(0.1)), 1. / 3.);
        assert_eq!(placed_aspect(Some(1.5)), 1.5);
    }

    fn t(x: f32, y: f32, w: f32, h: f32) -> Tile {
        Tile { x, y, w, h }
    }

    /// An arrow steps to the nearest tile that way, by rows or by columns, and stays at an
    /// edge or with no tiles.
    #[test]
    fn arrows_step_to_the_nearest_tile_that_way() {
        // Row 0: 0 (0..100), 1 (104..204), 2 (208..408). Row 1: 3 (0..300), 4 (304..404).
        let rows = [
            t(0., 0., 100., 50.),
            t(104., 0., 100., 50.),
            t(208., 0., 200., 50.),
            t(0., 54., 300., 50.),
            t(304., 54., 100., 50.),
        ];
        // Column 0: 0 (y 0..100), 3 (104..154). Column 1: 1 (0..40), 4 (44..144), 5 (148..188).
        // Column 2: 2 (0..200).
        let columns = [
            t(0., 0., 100., 100.),
            t(104., 0., 100., 40.),
            t(208., 0., 100., 200.),
            t(0., 104., 100., 50.),
            t(104., 44., 100., 100.),
            t(104., 148., 100., 40.),
        ];
        use Arrangement::{Columns, Rows};
        // (tiles, arrangement, its name, from, move, to)
        let cases: [(&[Tile], _, _, _, _, _); 26] = [
            (&rows, Rows, "rows", 2, Move::Right, 3),
            (&rows, Rows, "rows", 3, Move::Left, 2),
            (&rows, Rows, "rows", 0, Move::Right, 1),
            (&rows, Rows, "rows", 0, Move::Left, 0),
            (&rows, Rows, "rows", 4, Move::Right, 4),
            // Centre of 1 is 154: tile 3 (centre 150) is nearer than tile 4 (354).
            (&rows, Rows, "rows", 1, Move::Down, 3),
            // Centre of 2 is 308: tile 4 (354, off 46) beats tile 3 (150, off 158).
            (&rows, Rows, "rows", 2, Move::Down, 4),
            (&rows, Rows, "rows", 4, Move::Up, 2),
            (&rows, Rows, "rows", 3, Move::Up, 1),
            (&rows, Rows, "rows", 1, Move::Up, 1),
            (&rows, Rows, "rows", 3, Move::Down, 3),
            (&columns, Columns, "columns", 0, Move::Down, 3),
            (&columns, Columns, "columns", 3, Move::Down, 3),
            (&columns, Columns, "columns", 3, Move::Up, 0),
            (&columns, Columns, "columns", 0, Move::Up, 0),
            (&columns, Columns, "columns", 1, Move::Down, 4),
            (&columns, Columns, "columns", 4, Move::Down, 5),
            (&columns, Columns, "columns", 5, Move::Down, 5),
            // Tile 0 centre y 50: column 1 has 1 (20), 4 (94), 5 (168): tile 1 is nearest.
            (&columns, Columns, "columns", 0, Move::Right, 1),
            // Tile 3 centre y 129: nearest in column 1 is tile 4 (94).
            (&columns, Columns, "columns", 3, Move::Right, 4),
            // Tile 5 centre y 168 -> column 2 has only tile 2 (100).
            (&columns, Columns, "columns", 5, Move::Right, 2),
            (&columns, Columns, "columns", 2, Move::Right, 2),
            (&columns, Columns, "columns", 0, Move::Left, 0),
            (&columns, Columns, "columns", 4, Move::Left, 3),
            (&columns, Columns, "columns", 2, Move::Left, 4),
            (&[], Rows, "no tiles", 0, Move::Down, 0),
        ];
        for (i, (tiles, arrangement, name, from, to, want)) in cases.into_iter().enumerate() {
            assert_eq!(
                step(tiles, arrangement, from, to),
                want,
                "case {i}: {name}, from {from}"
            );
        }
    }
}
