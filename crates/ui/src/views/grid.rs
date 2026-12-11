//! The grid view: tiles in rows of `columns`, moved over in two dimensions.

use gpui_kit::{
    AnyElement, Context, FocusHandle, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px,
};
use tomakast_core::{GridTile, GridView, Icon};

use crate::icons::IconSpec;
use crate::launcher_view::LauncherView;
use crate::theme::{self, Palette};
use crate::views::{
    self,
    growth::{Growth, grown_by},
    tiles::Tile,
};

pub(crate) struct GridState {
    focus: FocusHandle,
    /// Index of the selected tile.
    selected: usize,
    /// The sizes of the selected tile's image and of the one it left.
    growth: Growth,
    /// Scrolls the rows, which are its children.
    scroll: ScrollHandle,
}

/// Number of tiles per row; a view that says 0 has one column.
fn columns(view: &GridView) -> usize {
    usize::from(view.columns).max(1)
}

impl GridState {
    /// The first tile is selected; the grid takes the focus.
    pub(crate) fn new(window: &mut Window, cx: &mut Context<LauncherView>) -> Self {
        let state = GridState {
            focus: cx.focus_handle(),
            selected: 0,
            growth: Growth::default(),
            scroll: ScrollHandle::new(),
        };
        state.focus(window, cx);
        state
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut Context<LauncherView>) {
        self.focus.focus(window, cx);
    }

    pub(crate) fn selected_tile<'v>(&self, view: &'v GridView) -> Option<&'v GridTile> {
        view.tiles
            .get(self.selected.min(view.tiles.len().saturating_sub(1)))
    }

    /// Keeps tile `keep` selected after the view's tiles changed, if it is
    /// still there; otherwise keeps the position, clamped to the new tiles.
    pub(crate) fn reselect(&mut self, view: &GridView, keep: Option<&str>) {
        if let Some(ix) = keep.and_then(|id| view.tiles.iter().position(|t| t.id == id)) {
            self.selected = ix;
        }
        self.select(view, self.selected);
        self.growth.forget();
    }

    pub(crate) fn left(&mut self, view: &GridView) {
        if !self.selected.is_multiple_of(columns(view)) {
            self.select(view, self.selected - 1);
        }
    }

    pub(crate) fn right(&mut self, view: &GridView) {
        if self.selected % columns(view) < columns(view) - 1 {
            self.select(view, self.selected + 1);
        }
    }

    pub(crate) fn up(&mut self, view: &GridView) {
        let columns = columns(view);
        if self.selected >= columns {
            self.select(view, self.selected - columns);
        }
    }

    /// Down a row; into a short last row it lands on that row's last tile.
    pub(crate) fn down(&mut self, view: &GridView) {
        let columns = columns(view);
        let last = view.tiles.len().saturating_sub(1);
        if self.selected / columns < last / columns {
            self.select(view, (self.selected + columns).min(last));
        }
    }

    fn select(&mut self, view: &GridView, ix: usize) {
        let ix = ix.min(view.tiles.len().saturating_sub(1));
        self.growth.moved(self.selected, ix);
        self.selected = ix;
        self.scroll.scroll_to_item(self.selected / columns(view));
    }
}

/// Tile `ix`: `image` large, over `caption`. Also the tiles of a list drawn
/// as a grid, whose thumbnails have an `aspect`. The selected tile's image is drawn
/// [`theme::SELECTED_TILE_SCALE`] times larger about its centre, over the tile's padding, so
/// nothing else moves (`progress`: 0 at rest .. 1 grown); a thumbnail's has a shadow too.
/// A `pinned` tile has the pin mark on its picture's top-left corner.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tile(
    ix: usize,
    image: Option<&Icon>,
    caption: &str,
    aspect: Option<f32>,
    pinned: bool,
    selected: bool,
    progress: f32,
    palette: &Palette,
) -> AnyElement {
    let shown = Shown {
        aspect,
        pinned,
        selected,
        progress,
    };
    let picture = picture(ix, image, caption, shown, palette);
    let image = div()
        .relative()
        .flex_none()
        .size(px(theme::IMAGE_SIZE))
        .child(picture);
    div()
        .id(("tile", ix))
        .role(Role::ListItem)
        .aria_label(caption.to_string())
        .aria_selected(selected)
        .test_support()
        .flex_1()
        .min_w_0()
        .h(px(theme::TILE_HEIGHT))
        .p_2()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(theme::TILE_CAPTION_GAP))
        .rounded(px(theme::TILE_RADIUS))
        .when(selected, |tile| tile.bg(palette.selected))
        .child(image)
        .child(
            div()
                .id(("tile-caption", ix))
                .test_support()
                .max_w_full()
                .truncate()
                .text_size(theme::text(theme::TILE_TITLE_SIZE))
                .child(caption.to_string()),
        )
        .into_any_element()
}

/// How a tile's image is shown, besides the image itself.
struct Shown {
    /// Width over height of a thumbnail; `None` for an icon.
    aspect: Option<f32>,
    pinned: bool,
    selected: bool,
    /// 0 at rest .. 1 grown.
    progress: f32,
}

/// Tile `ix`'s image, `progress` (0 .. 1) of the way grown, centred on its place and over
/// the tile's padding. A thumbnail's (with an `aspect`) has the shadow, as strong as it is
/// grown, and when `selected` the ring, both around the picture as it is drawn (fitted into
/// its square), not around the square, which an icon does not fill; an icon has neither. A
/// `pinned` one has the pin mark on the top-left corner of the picture as drawn (of the
/// square, for an icon).
fn picture(
    ix: usize,
    image: Option<&Icon>,
    caption: &str,
    shown: Shown,
    palette: &Palette,
) -> AnyElement {
    let Shown {
        aspect,
        pinned,
        selected,
        progress,
    } = shown;
    let side = grown_by(theme::IMAGE_SIZE, progress);
    let inset = (side - theme::IMAGE_SIZE) / 2.;
    // The picture as drawn, in the square.
    let drawn = aspect
        .filter(|a| a.is_finite() && *a > 0.)
        .map(|a| match a >= 1. {
            true => (side, side / a),
            false => (side * a, side),
        })
        .map(|(w, h)| Tile {
            x: (side - w) / 2.,
            y: (side - h) / 2.,
            w,
            h,
        });
    let shadow = drawn.filter(|_| progress > 0.).map(|at| {
        div()
            .absolute()
            .left(px(at.x))
            .top(px(at.y))
            .w(px(at.w))
            .h(px(at.h))
            .shadow(theme::selected_tile_shadow(progress))
    });
    // A thumbnail's cloud mark on the picture's corner, not the square's; no larger than the
    // picture.
    let (image, mark) = match (image, drawn) {
        (Some(Icon::InCloud(inner)), Some(at)) => {
            let size = (side * theme::CLOUD_MARK_FRACTION).min(at.w).min(at.h);
            let mark = div()
                .absolute()
                .left(px(at.x))
                .top(px(at.y))
                .w(px(at.w))
                .h(px(at.h))
                .child(views::cloud_mark(size));
            (Some(&**inner), Some(mark))
        }
        _ => (image, None),
    };
    // The pin mark on the top-left corner of the picture (of the square, for an icon), as large
    // as the cloud mark and no larger than the picture.
    let pin = pinned.then(|| {
        let at = drawn.unwrap_or(Tile {
            x: 0.,
            y: 0.,
            w: side,
            h: side,
        });
        let size = (side * theme::CLOUD_MARK_FRACTION).min(at.w).min(at.h);
        div()
            .absolute()
            .left(px(at.x))
            .top(px(at.y))
            .w(px(at.w))
            .h(px(at.h))
            .child(views::pin_mark(size))
    });
    let spec = IconSpec {
        icon: image,
        monogram: caption,
    };
    // Its gap clear: nothing is next to the picture, and the tile's highlight shows through.
    let ring = drawn
        .filter(|_| selected)
        .map(|at| views::selection_ring(ix, at, 0., palette).into_any_element());
    div()
        .id(("tile-image", ix))
        .test_support()
        .absolute()
        .left(px(-inset))
        .top(px(-inset))
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .children(shadow)
        // Under the image, so that a cloud mark on it lies over the ring.
        .children(ring)
        .child(views::icon_element(spec, side, palette))
        .children(mark)
        .children(pin)
        .into_any_element()
}

/// The empty place of a short last row: sized as a [`tile`] is (its padding too), so the
/// row's tiles keep the width and columns of the full rows.
pub(crate) fn filler() -> AnyElement {
    div().flex_1().min_w_0().p_2().into_any_element()
}

/// The grid; `still` (the desktop asks for reduced motion): the selection does not animate.
pub(crate) fn render(
    view: &GridView,
    state: &GridState,
    still: bool,
    window: &mut Window,
    cx: &mut Context<LauncherView>,
) -> AnyElement {
    let palette = theme::palette(cx);
    let columns = columns(view);
    let selected = state.selected.min(view.tiles.len().saturating_sub(1));
    let growth = state
        .growth
        .frame(selected, cx.background_executor().now(), still);
    if growth.animating() {
        window.request_animation_frame();
    }
    let rows = view.tiles.chunks(columns).enumerate().map(|(row, tiles)| {
        div()
            .flex()
            .gap_2()
            .children(tiles.iter().enumerate().map(|(col, t)| {
                let ix = row * columns + col;
                tile(
                    ix,
                    t.image.as_ref(),
                    &t.caption,
                    None,
                    false,
                    ix == selected,
                    growth.progress(ix),
                    &palette,
                )
            }))
            // The last row is padded, so its tiles are as wide as the others.
            .children((tiles.len()..columns).map(|_| filler()))
    });
    div()
        .id("grid-view")
        .track_focus(&state.focus)
        .track_scroll(&state.scroll)
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .min_h_0()
        .p(px(theme::VIEW_PADDING))
        .text_size(theme::text(theme::BODY_TEXT_SIZE))
        .overflow_y_scroll()
        .children(rows)
        .into_any_element()
}
