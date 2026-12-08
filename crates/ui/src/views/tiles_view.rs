//! The Rows and Columns layouts of a list ([`ListLayout::Justified`] and
//! [`ListLayout::Masonry`]): the rows as pictures without captions, placed by [`super::tiles`]
//! at each render, scrolled by pixel offset, and moved over by that placement.

use std::cell::{Cell, RefCell};

use gpui_kit::{
    AnyElement, InteractiveElement as _, IntoElement as _, ObjectFit, ParentElement as _, Role,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    TestSupportExt as _, Window, div, img, point, prelude::FluentBuilder as _, px,
};
use tomakast_core::{Icon, ListLayout, ListRow, ListView};

use super::tiles::{self, Arrangement, Move, Tile};
use crate::icons::IconSpec;
use crate::theme::{self, Palette};
use crate::views::{
    self, Backdrop,
    growth::{Frame, grown_by},
};

/// What the Rows and Columns layouts keep between renders. Render takes the list's state
/// shared, so the placement it makes is kept in a cell.
pub(crate) struct TilesState {
    /// Where the last render placed the tiles; `None` before the first and after a switch
    /// from another layout. A refresh of the rows keeps it until the next render places
    /// them again, so the arrows keep moving meanwhile (over as many tiles as are placed).
    placed: RefCell<Option<Vec<Tile>>>,
    scroll: ScrollHandle,
    /// The selected tile is brought into view at the next render, once it is placed.
    reveal: Cell<bool>,
}

impl TilesState {
    pub(crate) fn new() -> Self {
        TilesState {
            placed: RefCell::new(None),
            scroll: ScrollHandle::new(),
            reveal: Cell::new(false),
        }
    }

    /// The list switched to this layout: nothing is placed until the next render, which
    /// also brings the selected tile into view.
    pub(crate) fn forget(&self) {
        self.placed.replace(None);
        self.reveal.set(true);
    }

    /// Brings the selected tile into view at the next render.
    pub(crate) fn reveal(&self) {
        self.reveal.set(true);
    }

    /// The tile an arrow moves to from tile `from` of `count`; `None` when nothing is placed
    /// for those `count` tiles yet (nothing is on screen to move over).
    pub(crate) fn step(
        &self,
        arrangement: Arrangement,
        from: usize,
        to: Move,
        count: usize,
    ) -> Option<usize> {
        let placed = self.placed.borrow();
        let placed = placed.as_ref().filter(|tiles| tiles.len() == count)?;
        Some(tiles::step(placed, arrangement, from, to))
    }

    /// Whether tile `ix`, as last placed, shows at least in part at the current scroll; also
    /// when nothing is placed or laid out yet (it is about to be shown).
    pub(crate) fn shows(&self, ix: usize) -> bool {
        let placed = self.placed.borrow();
        let Some(&tile) = placed.as_ref().and_then(|tiles| tiles.get(ix)) else {
            return true;
        };
        let viewport = f32::from(self.scroll.bounds().size.height);
        viewport <= 0.
            || in_view(
                f32::from(self.scroll.offset().y),
                tile,
                viewport,
                theme::VIEW_PADDING,
            )
    }
}

/// Whether any of `tile`, below the area's `padding`, is within the `viewport` scrolled to
/// `offset` (negative, going down).
fn in_view(offset: f32, tile: Tile, viewport: f32, padding: f32) -> bool {
    let top = padding + tile.y;
    top + tile.h > -offset && top < -offset + viewport
}

/// The scroll offset (negative, going down) that shows `tile` whole with the area's
/// `padding` around it, moving as little as possible from `offset`; a tile taller than the
/// `viewport` shows its top.
fn reveal_offset(offset: f32, tile: Tile, viewport: f32, padding: f32) -> f32 {
    // In the scrolled content the tile with its padding is `tile.y .. bottom`, and the
    // viewport shows `-offset .. -offset + viewport`.
    let bottom = tile.y + tile.h + 2. * padding;
    if -offset > tile.y || bottom - tile.y > viewport {
        -tile.y
    } else if bottom > -offset + viewport {
        viewport - bottom
    } else {
        offset
    }
}

/// `tile` grown `progress` (0 .. 1) of the way to [`theme::SELECTED_TILE_SCALE`] times its
/// size, about its centre, as the selected one is; by no more than
/// [`theme::SELECTED_TILE_MAX_GROWTH`] past each side, so that a large tile at the area's
/// edge keeps its ring inside the area.
fn grown(tile: Tile, progress: f32) -> Tile {
    let side = |size: f32| {
        ((grown_by(size, 1.) - size) / 2.).min(theme::SELECTED_TILE_MAX_GROWTH) * progress
    };
    let (dx, dy) = (side(tile.w), side(tile.h));
    Tile {
        x: tile.x - dx,
        y: tile.y - dy,
        w: tile.w + 2. * dx,
        h: tile.h + 2. * dy,
    }
}

/// Tile `ix` of the view at `at`: its thumbnail filling it (a row with an aspect: the files
/// module gives one only with a thumbnail), else its icon (a type icon too) centred on the
/// panel's tile fill; the cloud mark on its corner for a file not downloaded. `progress`
/// (0 .. 1) of the way grown, as the selected one is. The selected one goes in its [`card`];
/// one shrinking back has a shadow as strong as it is grown.
fn tile(
    ix: usize,
    row: &ListRow,
    at: Tile,
    selected: bool,
    progress: f32,
    palette: &Palette,
) -> AnyElement {
    let (icon, in_cloud) = match &row.icon {
        Some(Icon::InCloud(inner)) => (Some(&**inner), true),
        icon => (icon.as_ref(), false),
    };
    let symbol = move |icon: Option<&Icon>, title: &str, palette: &Palette| {
        let spec = IconSpec {
            icon,
            monogram: title,
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id(("tile-icon", ix))
                    .test_support()
                    .flex_none()
                    .size(px(theme::IMAGE_SIZE))
                    .child(views::icon_element(spec, theme::IMAGE_SIZE, palette)),
            )
            .into_any_element()
    };
    let picture = matches!(icon, Some(Icon::File(_))) && row.aspect.is_some();
    let backdrop = match picture {
        true => Backdrop::Picture,
        false => Backdrop::Icon,
    };
    let face = match icon {
        // Sized and fitted here: left to itself an image takes its own aspect ratio.
        Some(Icon::File(path)) if picture => {
            let (title, palette) = (row.title.clone(), palette.clone());
            img(path.clone())
                .flex_none()
                .w(px(at.w))
                .h(px(at.h))
                .object_fit(ObjectFit::Cover)
                .rounded(px(theme::TILE_IMAGE_RADIUS))
                .with_fallback(move || symbol(None, &title, &palette))
                .id(("tile-picture", ix))
                .test_support()
                .into_any_element()
        }
        icon => symbol(icon, &row.title, palette),
    };
    div()
        .id(("tile", ix))
        .role(Role::ListItem)
        .aria_label(row.title.clone())
        .aria_selected(selected)
        .test_support()
        .absolute()
        .left(px(at.x))
        .top(px(at.y))
        .w(px(at.w))
        .h(px(at.h))
        .overflow_hidden()
        .rounded(px(theme::TILE_IMAGE_RADIUS))
        .bg(palette.chip)
        .when(progress > 0. && !selected, |tile| {
            tile.shadow(theme::selected_tile_shadow(progress))
        })
        .flex()
        .items_center()
        .justify_center()
        .child(face)
        .when(in_cloud, |tile| {
            tile.child(views::cloud_mark(
                theme::IMAGE_SIZE * theme::CLOUD_MARK_FRACTION,
                backdrop,
                palette,
            ))
        })
        .into_any_element()
}

/// The selected tile `ix`, grown to `at`, on an opaque card: its gap in the panel's colour
/// made opaque (see [`theme::SELECTED_RING_GAP`]) under all of it, its ring and its shadow.
/// The grown tile lies over its neighbours, and its fill (or a thumbnail with transparency)
/// would let them through; on the card nothing of them shows.
fn card(ix: usize, at: Tile, progress: f32, tile: AnyElement, palette: &Palette) -> AnyElement {
    views::selection_ring(ix, at, theme::TILE_IMAGE_RADIUS, palette)
        .bg(palette.panel.alpha(1.))
        .when(progress > 0., |card| {
            card.shadow(theme::selected_tile_shadow(progress))
        })
        .child(tile)
        .into_any_element()
}

/// The tiles of a list and its selection, as one frame draws them.
pub(crate) struct Selection<'a> {
    /// Indices into the view's rows, in order.
    pub visible: &'a [usize],
    /// Index into `visible`.
    pub selected: usize,
    /// How far each tile is grown.
    pub growth: &'a Frame,
}

/// The body of a list in Rows or Columns (`layout`): the `selection`'s tiles placed for the
/// width of the area as of the last frame (the window's on the first), the selected one kept
/// in view, each drawn as far grown as the selection says.
pub(crate) fn render(
    view: &ListView,
    layout: ListLayout,
    selection: Selection<'_>,
    state: &TilesState,
    window: &mut Window,
    palette: &Palette,
) -> AnyElement {
    let Selection {
        visible,
        selected,
        growth,
    } = selection;
    let padding = theme::VIEW_PADDING;
    let bounds = state.scroll.bounds();
    let measured = f32::from(bounds.size.width);
    let area = if measured > 0. {
        measured
    } else {
        // Not laid out yet: the window's width, and another frame to place by the area's.
        window.request_animation_frame();
        f32::from(window.viewport_size().width)
    };
    let width = (area - 2. * padding).max(1.);
    let aspects: Vec<f32> = visible
        .iter()
        .map(|&ix| view.rows.get(ix).and_then(|row| row.aspect).unwrap_or(1.))
        .collect();
    let placed = match layout {
        ListLayout::Masonry { columns } => {
            tiles::masonry(&aspects, usize::from(columns), width, theme::TILES_GAP)
        }
        _ => tiles::justified(&aspects, width, theme::ROWS_TARGET_HEIGHT, theme::TILES_GAP),
    };
    let viewport = f32::from(bounds.size.height);
    if state.reveal.get()
        && viewport > 0.
        && let Some(&at) = placed.get(selected)
    {
        let offset = state.scroll.offset();
        let y = reveal_offset(f32::from(offset.y), at, viewport, padding);
        state.scroll.set_offset(point(offset.x, px(y)));
        state.reveal.set(false);
    }
    let mut children: Vec<(u8, AnyElement)> = visible
        .iter()
        .zip(&placed)
        .enumerate()
        .filter_map(|(ix, (&row_ix, &at))| {
            let row = view.rows.get(row_ix)?;
            let progress = growth.progress(ix);
            let at = grown(at, progress);
            let element = match ix == selected {
                // In its card, the gap's width inside the card's ring.
                true => {
                    let g = theme::SELECTED_RING_GAP;
                    let inside = Tile { x: g, y: g, ..at };
                    let tile = tile(ix, row, inside, true, progress, palette);
                    card(ix, at, progress, tile, palette)
                }
                false => tile(ix, row, at, false, progress, palette),
            };
            Some((growth.layer(ix), element))
        })
        .collect();
    // The larger tiles last, painted over their neighbours (a stable sort keeps the order).
    children.sort_by_key(|(layer, _)| *layer);
    let height = tiles::height(&placed);
    state.placed.replace(Some(placed));
    let area = div()
        .id("list-tiles")
        .test_support()
        .track_scroll(&state.scroll)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .p(px(padding))
        .overflow_y_scroll()
        .child(
            div()
                .relative()
                .flex_none()
                .w_full()
                .h(px(height))
                .children(children.into_iter().map(|(_, tile)| tile)),
        );
    views::with_image_cache("list-tiles-images", area)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(y: f32, h: f32) -> Tile {
        Tile {
            x: 0.,
            y,
            w: 10.,
            h,
        }
    }

    #[test]
    fn a_tile_is_in_view_while_any_of_it_shows() {
        // The viewport shows 100 .. 400 of the content; the tile is 16 below its `y`.
        assert!(in_view(-100., at(100., 50.), 300., 16.));
        assert!(in_view(-100., at(40., 50.), 300., 16.), "its bottom part");
        assert!(in_view(-100., at(380., 50.), 300., 16.), "its top part");
        assert!(!in_view(-100., at(30., 50.), 300., 16.), "above");
        assert!(!in_view(-100., at(384., 50.), 300., 16.), "below");
    }

    #[test]
    fn the_selected_tile_grows_about_its_centre() {
        let tile = Tile {
            x: 10.,
            y: 20.,
            w: 100.,
            h: 50.,
        };
        assert_eq!(grown(tile, 0.), tile);
        let s = theme::SELECTED_TILE_SCALE;
        for (progress, scale) in [(1., s), (0.5, 1. + (s - 1.) / 2.)] {
            let big = grown(tile, progress);
            assert!((big.w - 100. * scale).abs() < 1e-3 && (big.h - 50. * scale).abs() < 1e-3);
            assert!((big.x + big.w / 2. - 60.).abs() < 1e-3);
            assert!((big.y + big.h / 2. - 45.).abs() < 1e-3);
        }
        // A wide tile grows no further than the cap past each side.
        let wide = Tile {
            x: 0.,
            y: 0.,
            w: 700.,
            h: 100.,
        };
        let big = grown(wide, 1.);
        assert_eq!(big.x, -theme::SELECTED_TILE_MAX_GROWTH);
        assert_eq!(big.w, 700. + 2. * theme::SELECTED_TILE_MAX_GROWTH);
        assert!((big.h - 100. * s).abs() < 1e-3);
        let half = grown(wide, 0.5);
        assert_eq!(half.x, -theme::SELECTED_TILE_MAX_GROWTH / 2.);
    }

    #[test]
    fn a_tile_in_view_does_not_scroll() {
        assert_eq!(reveal_offset(-50., at(100., 50.), 300., 16.), -50.);
    }

    #[test]
    fn a_tile_below_scrolls_up_to_the_bottom_edge() {
        // Its bottom with the padding below it, 632, at the viewport's bottom.
        assert_eq!(reveal_offset(0., at(500., 100.), 300., 16.), -332.);
    }

    #[test]
    fn a_tile_above_scrolls_down_to_the_top_edge() {
        assert_eq!(reveal_offset(-400., at(200., 50.), 300., 16.), -200.);
        assert_eq!(reveal_offset(-400., at(0., 50.), 300., 16.), 0.);
    }

    #[test]
    fn a_tile_taller_than_the_viewport_shows_its_top() {
        assert_eq!(reveal_offset(0., at(100., 400.), 300., 16.), -100.);
        assert_eq!(reveal_offset(-900., at(100., 400.), 300., 16.), -100.);
    }
}
