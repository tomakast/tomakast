//! Renderers of module-owned views, one per view kind, and their UI state.

pub(crate) mod action_panel;
pub(crate) mod detail;
pub(crate) mod filter_bar;
pub(crate) mod form;
pub(crate) mod grid;
pub(crate) mod growth;
pub(crate) mod hotkey_recorder;
pub(crate) mod list;
pub(crate) mod preview;
pub(crate) mod rehome;
pub(crate) mod scratchpad;
pub(crate) mod tiles;
pub(crate) mod tiles_view;

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, Context, ElementId, FontWeight, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, TestSupportExt as _, Window, div, image_cache, img,
    prelude::FluentBuilder as _, px, retain_all, rgb, svg,
};
use tomakast_core::{Accessory, DetailField, Icon, View};

use crate::icons::{self, IconSpec};
use crate::launcher_view::LauncherView;
use crate::markdown::{self, LinkOpener};
use crate::theme::{self, Palette};

/// UI state of a pushed view: what the view model does not hold.
pub(crate) enum ViewState {
    /// Boxed: a list's state is far larger than the others'.
    List(Box<list::ListState>),
    Grid(grid::GridState),
    Detail(detail::DetailState),
    Form(form::FormState),
    Scratchpad(scratchpad::ScratchpadState),
}

impl ViewState {
    /// State of a newly pushed view; it takes the focus.
    pub(crate) fn new(
        instance: u64,
        view: &View,
        window: &mut Window,
        cx: &mut Context<LauncherView>,
    ) -> Self {
        match view {
            View::List(list) => {
                ViewState::List(Box::new(list::ListState::new(instance, list, window, cx)))
            }
            View::Grid(_) => ViewState::Grid(grid::GridState::new(window, cx)),
            View::Detail(_) => ViewState::Detail(detail::DetailState::new(window, cx)),
            View::Form(form) => ViewState::Form(form::FormState::new(instance, form, window, cx)),
            View::Scratchpad(pad) => {
                ViewState::Scratchpad(scratchpad::ScratchpadState::new(instance, pad, window, cx))
            }
        }
    }

    /// Makes the view's inputs again in `window`, the window a kept screen opens in (see
    /// [`rehome`]). Nothing takes the focus.
    pub(crate) fn rehome(
        &mut self,
        instance: u64,
        view: &View,
        window: &mut Window,
        cx: &mut Context<LauncherView>,
    ) {
        match (self, view) {
            (ViewState::List(state), View::List(view)) => state.rehome(instance, view, window, cx),
            (ViewState::Form(state), View::Form(view)) => state.rehome(instance, view, window, cx),
            (ViewState::Scratchpad(state), View::Scratchpad(view)) => {
                state.rehome(instance, view, window, cx)
            }
            // Their focus handles are the app's, not the window's.
            (ViewState::Grid(_) | ViewState::Detail(_), _) => {}
            _ => tracing::warn!("a kept view's state is not of its kind"),
        }
    }

    /// Gives the focus back to the view, when it is on top again.
    pub(crate) fn focus(&self, window: &mut Window, cx: &mut Context<LauncherView>) {
        match self {
            ViewState::List(state) => state.focus(window, cx),
            ViewState::Grid(state) => state.focus(window, cx),
            ViewState::Detail(state) => state.focus(window, cx),
            ViewState::Form(state) => state.focus(window, cx),
            ViewState::Scratchpad(state) => state.focus(window, cx),
        }
    }

    /// Id of the selected row or tile, to keep it selected across an update
    /// of `view`.
    pub(crate) fn selected_id(&self, view: &View) -> Option<String> {
        match (view, self) {
            (View::List(view), ViewState::List(state)) => {
                state.selected_row(view).map(|row| row.id.clone())
            }
            (View::Grid(view), ViewState::Grid(state)) => {
                state.selected_tile(view).map(|tile| tile.id.clone())
            }
            _ => None,
        }
    }
}

/// One list row, on one line: icon, title, the subtitle in the muted color
/// (it truncates before the title does), accessories at the right edge. The
/// row spans the list's width; its highlight is inset by the row gutter.
// One call per row kind; the parts are the row's own.
#[allow(clippy::too_many_arguments)]
pub(crate) fn row(
    id: ElementId,
    title: &str,
    subtitle: Option<&str>,
    icon: IconSpec<'_>,
    accessories: &[Accessory],
    trailing: Option<AnyElement>,
    selected: bool,
    palette: &Palette,
) -> AnyElement {
    let icon = icon_element(icon, theme::ICON_SIZE, palette);
    let text = div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(theme::ROW_SUBTITLE_GAP))
        .text_size(theme::text(theme::ROW_TEXT_SIZE))
        .child(
            div()
                .min_w_0()
                .flex_shrink(theme::TITLE_SHRINK)
                .truncate()
                .child(title.to_string()),
        )
        .children(subtitle.map(|subtitle| {
            div()
                .min_w_0()
                .flex_shrink(theme::SUBTITLE_SHRINK)
                .truncate()
                .text_color(palette.muted)
                .child(subtitle.to_string())
        }));
    let accessories_shown = !accessories.is_empty();
    let accessories = accessories_shown.then(|| {
        div()
            .ml_auto()
            .flex_none()
            .pl(px(theme::ROW_ACCESSORY_GAP))
            .flex()
            .items_center()
            .gap(px(theme::ROW_ACCESSORY_GAP))
            .text_size(theme::text(theme::ACCESSORY_TEXT_SIZE))
            .text_color(palette.muted)
            .children(accessories.iter().enumerate().map(|(ix, accessory)| {
                let (text, pill) = match accessory {
                    Accessory::Text(text) => (text, false),
                    Accessory::Tag(tag) => (tag, true),
                };
                div()
                    .id(("accessory", ix))
                    .aria_label(text.clone())
                    .test_support()
                    .when(pill, |tag| {
                        tag.px(px(theme::TAG_PADDING_X))
                            .rounded_full()
                            .bg(palette.chip)
                            .text_size(theme::text(theme::SMALL_TEXT_SIZE))
                    })
                    .child(text.clone())
            }))
    });
    div()
        .id(id)
        .role(Role::ListItem)
        .aria_label(title.to_string())
        .aria_selected(selected)
        .test_support()
        .w_full()
        .h(px(theme::ROW_HEIGHT))
        .px(px(theme::ROW_GUTTER))
        .child(
            div()
                .size_full()
                .px(px(theme::ROW_PADDING_X))
                .flex()
                .items_center()
                .gap(px(theme::ROW_ICON_GAP))
                .rounded(px(theme::ROW_RADIUS))
                .when(selected, |row| row.bg(palette.selected))
                .child(icon)
                .child(text)
                .children(accessories)
                .children(trailing.map(|trailing| {
                    div()
                        .when(accessories_shown, |el| el.pl(px(theme::ROW_ACCESSORY_GAP)))
                        .when(!accessories_shown, |el| el.ml_auto())
                        .flex_none()
                        .child(trailing)
                })),
        )
        .into_any_element()
}

/// The fields of a detail, at its top: a line each, a small icon in the muted colour and then
/// the text, which wraps under itself. A field with a link shows its text as a link that
/// opens through `links` on click, by [`markdown::open_link`] as a markdown link does. With
/// `divider`, a line under the fields parts them from what follows. Nothing without fields.
pub(crate) fn detail_fields(
    fields: &[DetailField],
    divider: bool,
    links: &Rc<dyn LinkOpener>,
    cx: &App,
) -> Option<AnyElement> {
    if fields.is_empty() {
        return None;
    }
    let palette = theme::palette(cx);
    let link_color = cx.theme().link;
    let rows = fields.iter().enumerate().map(|(ix, field)| {
        let icon = div()
            .flex_none()
            .h(px(theme::FIELD_LINE_HEIGHT))
            .flex()
            .items_center()
            .child(tinted_icon_element(
                IconSpec {
                    icon: Some(&field.icon),
                    monogram: &field.text,
                },
                theme::FIELD_ICON_SIZE,
                &palette,
                palette.muted,
            ));
        let text = match field.link.clone() {
            // Sized to its text, so only a click on the text opens it.
            Some(url) => {
                let opener = links.clone();
                div()
                    .id(("detail-field-link", ix))
                    .role(Role::Link)
                    .aria_label(field.text.clone())
                    .test_support()
                    .min_w_0()
                    .cursor_pointer()
                    .text_color(link_color)
                    .underline()
                    .on_click(move |_, _, cx| markdown::open_link(&url, opener.as_ref(), cx))
                    .child(field.text.clone())
                    .into_any_element()
            }
            None => div()
                .flex_1()
                .min_w_0()
                .child(field.text.clone())
                .into_any_element(),
        };
        div()
            .id(("detail-field", ix))
            .role(Role::Row)
            .aria_label(field.text.clone())
            .test_support()
            .flex()
            .items_start()
            .gap(px(theme::FIELD_ICON_GAP))
            .line_height(px(theme::FIELD_LINE_HEIGHT))
            .child(icon)
            .child(text)
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when(divider, |el| {
                el.pb(px(theme::VIEW_GAP))
                    .mb(px(theme::VIEW_GAP))
                    .border_b_1()
                    .border_color(palette.divider)
            })
            .children(rows)
            .into_any_element(),
    )
}

/// What the cloud mark of a file not downloaded reads as.
const IN_CLOUD_LABEL: &str = "Not downloaded";
/// The bundled (Lucide) glyph of the cloud mark.
const CLOUD_GLYPH: &str = "icons/cloud.svg";
/// What the pin mark of a pinned row reads as.
const PINNED_LABEL: &str = "Pinned";
/// The bundled (Lucide) glyph of the pin mark.
const PIN_GLYPH: &str = "icons/pin.svg";

/// The colour a bundled (monochrome) glyph is drawn in: the theme's text colour, so it is dark
/// on the light theme and light on the dark one.
fn bundled_glyph_color(palette: &Palette) -> gpui_kit::Hsla {
    palette.text
}

/// An icon or a tile image, `size` square: an image file, a bundled Lucide
/// glyph for a theme name, an emoji drawn as text, or a colour swatch. A theme
/// name outside the bundle is drawn as the file it resolves to in the desktop's
/// icon theme ([`crate::named_icon`], Linux only) once resolved. No icon, a
/// name in neither, an invalid emoji or colour and an image that does not load
/// show the spec's monogram instead.
pub(crate) fn icon_element(spec: IconSpec<'_>, size: f32, palette: &Palette) -> AnyElement {
    tinted_icon_element(spec, size, palette, bundled_glyph_color(palette))
}

/// [`icon_element`], drawing a bundled glyph in `glyph` instead of the text colour.
fn tinted_icon_element(
    spec: IconSpec<'_>,
    size: f32,
    palette: &Palette,
    glyph: Hsla,
) -> AnyElement {
    let IconSpec { icon, monogram } = spec;
    let fallback = {
        let letter = icons::monogram_letter(monogram);
        let (fill, border, text) = (palette.chip, palette.border, palette.muted);
        move || monogram_element(letter.clone(), fill, border, text, size)
    };
    let Some(icon) = icon.filter(|icon| icon.is_valid()) else {
        return fallback();
    };
    let image = |label: &str| {
        div()
            .id("icon")
            .role(Role::Image)
            .aria_label(label.to_string())
            .test_support()
            .flex_none()
            .size(px(size))
    };
    match icon {
        Icon::File(path) => img(path.clone())
            .flex_none()
            .size(px(size))
            .with_fallback(fallback)
            .into_any_element(),
        // Never `img(path)`: the bounded loader opens a plugin's file (I-7).
        Icon::PluginFile(path) => match crate::plugin_image::cached(path) {
            Some(image) => img(image)
                .flex_none()
                .size(px(size))
                .with_fallback(fallback)
                .into_any_element(),
            None => fallback(),
        },
        Icon::Named(name) => match icons::bundled_path(name) {
            Some(path) => image(name)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path(path)
                        .size(px(size * theme::GLYPH_FRACTION))
                        .text_color(glyph),
                )
                .into_any_element(),
            // Not a Lucide name: the desktop's icon theme, resolved off the UI
            // thread; the monogram until then, when the theme has no such icon,
            // and outside Linux.
            None => match crate::named_icon::cached(name) {
                Some(path) => img(path)
                    .flex_none()
                    .size(px(size))
                    .with_fallback(fallback)
                    .into_any_element(),
                None => fallback(),
            },
        },
        // Up to 32 bytes can be several glyphs: they are clipped to the
        // square. The glyph is smaller than the square, whose line it fills,
        // so it is not clipped itself.
        Icon::Emoji(emoji) => image(emoji)
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(emoji_glyph_size(size)))
            .line_height(px(size))
            .child(emoji.clone())
            .into_any_element(),
        Icon::Color(color) => match parse_color(color) {
            Some(fill) => image(color)
                .rounded(px(size * theme::SWATCH_RADIUS_FRACTION))
                .bg(rgb(fill))
                .border_1()
                .border_color(palette.border)
                .into_any_element(),
            None => fallback(),
        },
        // The icon it marks, and the cloud over its bottom-right corner.
        Icon::InCloud(inner) => {
            let mark = size * theme::CLOUD_MARK_FRACTION;
            let spec = IconSpec {
                icon: Some(inner),
                monogram,
            };
            // Flex, as the image's other parents are: in a block box an image keeps its own
            // aspect ratio and a portrait thumbnail grows past the square.
            div()
                .relative()
                .flex_none()
                .size(px(size))
                .flex()
                .items_center()
                .justify_center()
                .child(icon_element(spec, size, palette))
                .child(cloud_mark(mark))
                .into_any_element()
        }
    }
}

/// `body`, filling its parent's column, under its own image cache `id`: the images it draws
/// are decoded once and kept while it is drawn, and released when it no longer is (another
/// layout or screen). Without one, an image stays in the app's asset cache for the daemon's
/// life, which a screen of hundreds of thumbnails must not do.
pub(crate) fn with_image_cache(id: &'static str, body: impl gpui_kit::IntoElement) -> AnyElement {
    image_cache(retain_all(id))
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(body)
        .into_any_element()
}

/// The ring around selected picture `ix`, whose box (with corners of `radius`) is `at` in
/// the parent: [`theme::SELECTED_RING_WIDTH`] in the text colour,
/// [`theme::SELECTED_RING_GAP`] outside the box. Absolutely placed. Its inside is clear; give
/// it a background to make it a card under the picture, which then goes in it at
/// ([`theme::SELECTED_RING_GAP`], [`theme::SELECTED_RING_GAP`]): one shape, so nothing under
/// it shows between the ring and the picture, not even at the rounded corners.
pub(crate) fn selection_ring(
    ix: usize,
    at: tiles::Tile,
    radius: f32,
    palette: &Palette,
) -> impl gpui_kit::IntoElement + gpui_kit::Styled + gpui_kit::ParentElement {
    let (g, r) = (theme::SELECTED_RING_GAP, theme::SELECTED_RING_WIDTH);
    div()
        .id(("tile-ring", ix))
        .test_support()
        .absolute()
        .left(px(at.x - g - r))
        .top(px(at.y - g - r))
        .w(px(at.w + 2. * (g + r)))
        .h(px(at.h + 2. * (g + r)))
        .rounded(px(radius + g + r))
        .border(px(r))
        .border_color(palette.text)
}

/// The glyphs of the cloud mark, painted in order: how far right and down each is drawn,
/// and its colour. A white one over its halo (see [`theme::CLOUD_HALO_OFFSET`]), the same
/// over pictures and icons, light and dark, which it reads on alike.
fn cloud_layers() -> Vec<(f32, f32, Hsla)> {
    let (d, halo) = (
        theme::CLOUD_HALO_OFFSET,
        gpui_kit::black().alpha(theme::CLOUD_HALO_OPACITY),
    );
    let around = [-d, 0., d]
        .into_iter()
        .flat_map(|dy| [-d, 0., d].map(|dx| (dx, dy)))
        .filter(|&offset| offset != (0., 0.));
    around
        .chain([(0., theme::CLOUD_SHADOW_OFFSET)])
        .map(|(dx, dy)| (dx, dy, halo))
        .chain([(0., 0., gpui_kit::white())])
        .collect()
}

/// The cloud mark of a file not downloaded, `size` square, at its parent's bottom-right
/// corner (the parent is `relative`): [`cloud_layers`].
pub(crate) fn cloud_mark(size: f32) -> AnyElement {
    corner_mark(CLOUD_GLYPH, "in-cloud", IN_CLOUD_LABEL, size)
        .right_0()
        .bottom_0()
        .into_any_element()
}

/// The pin mark of a pinned tile, `size` square, at its parent's top-left corner (the parent
/// is `relative`), drawn as the cloud mark is: the cloud mark has the other corner.
pub(crate) fn pin_mark(size: f32) -> AnyElement {
    corner_mark(PIN_GLYPH, "pinned", PINNED_LABEL, size)
        .left_0()
        .top_0()
        .into_any_element()
}

/// The pin mark of a pinned row, at its end: the glyph in the muted colour, as large as the
/// accessory text.
pub(crate) fn pin_glyph(palette: &Palette) -> AnyElement {
    svg()
        .path(PIN_GLYPH)
        .id("pinned")
        .role(Role::Image)
        .aria_label(PINNED_LABEL)
        .test_support()
        .flex_none()
        .size(theme::text(theme::ACCESSORY_TEXT_SIZE))
        .text_color(palette.muted)
        .into_any_element()
}

/// `glyph` as a mark over a picture, `size` square and absolutely placed (the caller puts it
/// in a corner), labelled `label`: the white glyph over its halo, [`cloud_layers`].
fn corner_mark(
    glyph: &'static str,
    id: &'static str,
    label: &'static str,
    size: f32,
) -> impl gpui_kit::IntoElement + gpui_kit::Styled {
    let side = size * theme::GLYPH_FRACTION;
    let inset = (size - side) / 2.;
    let layers = cloud_layers()
        .into_iter()
        .enumerate()
        .map(|(ix, (dx, dy, color))| {
            svg()
                .path(glyph)
                .absolute()
                .left(px(inset + dx))
                .top(px(inset + dy))
                .size(px(side))
                .text_color(color)
                .id((id, ix))
                .test_support()
        });
    div()
        .id(id)
        .role(Role::Image)
        .aria_label(label)
        .test_support()
        .absolute()
        .size(px(size))
        .children(layers)
}

/// A monogram, `size` square: `letter` in the muted text colour on a neutral
/// fill with a hairline border, the same for every item; the square alone
/// when there is no letter.
fn monogram_element(
    letter: Option<String>,
    fill: Hsla,
    border: Hsla,
    text: Hsla,
    size: f32,
) -> AnyElement {
    div()
        .id("icon")
        .role(Role::Image)
        .aria_label(letter.clone().unwrap_or_default())
        .test_support()
        .flex_none()
        .size(px(size))
        .overflow_hidden()
        .rounded(px(size * theme::SWATCH_RADIUS_FRACTION))
        .bg(fill)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .text_color(text)
        .text_size(px(size * theme::MONOGRAM_LETTER_FRACTION))
        .line_height(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .children(letter)
        .into_any_element()
}

/// Font size of an emoji icon in a `size` square.
fn emoji_glyph_size(size: f32) -> f32 {
    size * theme::EMOJI_GLYPH_FRACTION
}

/// `#rrggbb` as `0xrrggbb`.
fn parse_color(color: &str) -> Option<u32> {
    let hex = color
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))?;
    u32::from_str_radix(hex, 16).ok()
}

/// A section label of a list: muted, semibold, lined up with the rows'
/// icons; never selectable. Lists are uniform (every line as tall as a row),
/// so the label sits at the bottom of a row-tall line.
pub(crate) fn section_label(id: ElementId, text: &str, palette: &Palette) -> AnyElement {
    div()
        .id(id)
        .role(Role::Heading)
        .aria_label(text.to_string())
        .test_support()
        .w_full()
        .h(px(theme::ROW_HEIGHT))
        .flex()
        .items_end()
        .child(
            div()
                .h(px(theme::SECTION_HEIGHT))
                .min_w_0()
                .px(px(theme::EDGE_PADDING))
                .flex()
                .items_center()
                .truncate()
                .text_size(theme::text(theme::SMALL_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.muted)
                .child(text.to_string()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::parse_color;

    #[test]
    fn colors_parse_only_as_six_hex_digits() {
        assert_eq!(parse_color("#ff8800"), Some(0xff8800));
        assert_eq!(parse_color("#FFFFFF"), Some(0xffffff));
        for bad in ["ff8800", "#ff880", "#ff88000", "#gg8800", "#+f8800", ""] {
            assert_eq!(parse_color(bad), None, "{bad:?}");
        }
    }
}
