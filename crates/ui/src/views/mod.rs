//! Renderers of module-owned views, one per view kind, and their UI state.

pub(crate) mod action_panel;
pub(crate) mod detail;
pub(crate) mod form;
pub(crate) mod grid;
pub(crate) mod hotkey_recorder;
pub(crate) mod list;
pub(crate) mod preview;
pub(crate) mod rehome;
pub(crate) mod scratchpad;
pub(crate) mod tiles;
pub(crate) mod tiles_view;

use std::rc::Rc;

use gpui_kit::base::animation::ease_out_cubic;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Context, ElementId, FontWeight, Hsla,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, TestSupportExt as _, Window,
    div, image_cache, img, prelude::FluentBuilder as _, px, retain_all, rgb, svg,
};
use tomakast_core::{Accessory, DetailField, Icon, View};

use crate::icons::{self, IconSpec};
use crate::launcher_view::LauncherView;
use crate::markdown::{self, LinkOpener};
use crate::theme::{self, Palette};

/// UI state of a pushed view: what the view model does not hold.
pub(crate) enum ViewState {
    List(list::ListState),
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
            View::List(list) => ViewState::List(list::ListState::new(instance, list, window, cx)),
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
        // The icon it marks, and the cloud over its bottom-right corner on a disc of the
        // panel's opaque fill, so it reads over any image.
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

/// The cloud mark of a file not downloaded, `size` square, at its parent's bottom-right
/// corner (the parent is `relative`): a white cloud over the same cloud in a soft black a
/// little lower, its shadow, so it reads over pictures and over the panel, light or dark.
pub(crate) fn cloud_mark(size: f32) -> AnyElement {
    let glyph = size * theme::GLYPH_FRACTION;
    let inset = (size - glyph) / 2.;
    let cloud = |dy: f32, color: Hsla| {
        svg()
            .path(CLOUD_GLYPH)
            .absolute()
            .left(px(inset))
            .top(px(inset + dy))
            .size(px(glyph))
            .text_color(color)
    };
    div()
        .id("in-cloud")
        .role(Role::Image)
        .aria_label(IN_CLOUD_LABEL)
        .test_support()
        .absolute()
        .right_0()
        .bottom_0()
        .size(px(size))
        .child(cloud(
            theme::CLOUD_SHADOW_OFFSET,
            gpui_kit::black().alpha(theme::CLOUD_SHADOW_OPACITY),
        ))
        .child(cloud(0., gpui_kit::white()))
        .into_any_element()
}

/// How a tile shows that it is selected: drawn [`theme::SELECTED_TILE_SCALE`] times larger,
/// growing to it when the selection arrives and shrinking back when it leaves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Growth {
    /// Not selected, and not just left.
    Rest,
    /// Selected, already grown (the first selection, a refresh, reduced motion).
    Grown,
    /// Just selected: grows. The number is the selection's move, so that each move starts
    /// its own animation.
    Growing(u64),
    /// Just left by the selection: shrinks back.
    Shrinking(u64),
}

impl Growth {
    /// The growth of tile `ix` when `selected` is selected and the last move (number `moves`)
    /// came from `previous`; `still` (reduced motion) skips the animation.
    pub(crate) fn of(
        ix: usize,
        selected: usize,
        previous: Option<usize>,
        moves: u64,
        still: bool,
    ) -> Growth {
        match (ix == selected, previous) {
            (true, Some(_)) if !still => Growth::Growing(moves),
            (true, _) => Growth::Grown,
            (false, Some(p)) if p == ix && !still => Growth::Shrinking(moves),
            (false, _) => Growth::Rest,
        }
    }

    /// How far a tile that does not animate is grown: 0 or 1; `None` for one that animates.
    pub(crate) fn still(self) -> Option<f32> {
        match self {
            Growth::Rest => Some(0.),
            Growth::Grown => Some(1.),
            Growth::Growing(_) | Growth::Shrinking(_) => None,
        }
    }

    /// The order tiles are painted in, so that the larger ones lie over their neighbours:
    /// the rest first, then the one shrinking back, then the selected one.
    pub(crate) fn layer(self) -> u8 {
        match self {
            Growth::Rest => 0,
            Growth::Shrinking(_) => 1,
            Growth::Grown | Growth::Growing(_) => 2,
        }
    }
}

/// The element `draw` makes for a tile's `growth`, at its progress: `draw` takes how far the
/// tile has grown, 0 (its own size) to 1 (grown), and draws it that much larger. A growing
/// or shrinking one is animated once (`id` names it among its siblings), then stays still:
/// no frame is asked for after the end.
pub(crate) fn grow(
    id: &'static str,
    growth: Growth,
    draw: impl Fn(f32) -> AnyElement + 'static,
) -> AnyElement {
    let (moves, from, to, name) = match growth {
        Growth::Rest => return draw(0.),
        Growth::Grown => return draw(1.),
        Growth::Growing(moves) => (moves, 0., 1., "growing"),
        Growth::Shrinking(moves) => (moves, 1., 0., "shrinking"),
    };
    let id = ElementId::from((
        gpui_kit::SharedString::from(format!("{id}-{name}")),
        moves as usize,
    ));
    div()
        .into_any_element()
        .with_animation(
            id,
            Animation::new(theme::SELECTED_TILE_GROW_DURATION).with_easing(ease_out_cubic),
            move |_, delta| draw(from + (to - from) * delta),
        )
        .into_any_element()
}

/// `size` grown by `progress` (0 .. 1) of the way to [`theme::SELECTED_TILE_SCALE`].
pub(crate) fn grown_by(size: f32, progress: f32) -> f32 {
    size * (1. + (theme::SELECTED_TILE_SCALE - 1.) * progress)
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
    use super::{bundled_glyph_color, emoji_glyph_size, icon_element, parse_color};
    use crate::icons::IconSpec;
    use crate::theme;
    use gpui_kit::ParentElement as _;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};

    /// "Search Files" (`Named("search")`) is drawn through the bundled-glyph branch of the icon
    /// every list row, tile and settings row uses, in the theme's text colour: dark on light.
    /// (The headless harness observes bounds and labels, not a glyph's colour, so the colour is
    /// checked through the one function that picks it.)
    #[gpui_kit::test]
    fn the_search_icon_is_a_bundled_glyph_in_the_text_colour(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, QuitMode};
        struct Icons;
        impl gpui_kit::Render for Icons {
            fn render(
                &mut self,
                _: &mut gpui_kit::Window,
                _: &mut gpui_kit::Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                let palette = theme::palette_for(false);
                let icon = tomakast_core::Icon::Named("search".into());
                let spec = IconSpec {
                    icon: Some(&icon),
                    monogram: "Search Files",
                };
                gpui_kit::div().child(icon_element(spec, theme::ICON_SIZE, &palette))
            }
        }
        let (w, _) = cx.update(|cx| {
            cx.set_quit_mode(QuitMode::Explicit);
            crate::init(cx);
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Icons)).unwrap()
        });
        cx.run_until_parked();
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find_by_label("search").is_some());
        })
        .unwrap();
        let light = theme::palette_for(false);
        assert_eq!(bundled_glyph_color(&light), light.text);
        assert!(light.text.l < 0.4 && light.text.a == 1., "{:?}", light.text);
    }

    /// A file not downloaded: its own icon, and the cloud mark over the icon's bottom-right
    /// corner at 40% of its size.
    #[gpui_kit::test]
    fn in_cloud_icon_draws_inner_icon_and_mark(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, QuitMode};
        struct Icons;
        impl gpui_kit::Render for Icons {
            fn render(
                &mut self,
                _: &mut gpui_kit::Window,
                _: &mut gpui_kit::Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                let palette = theme::palette_for(false);
                let icon = tomakast_core::Icon::InCloud(Box::new(tomakast_core::Icon::Named(
                    "file-text".into(),
                )));
                let spec = IconSpec {
                    icon: Some(&icon),
                    monogram: "notes.md",
                };
                gpui_kit::div().child(icon_element(spec, theme::IMAGE_SIZE, &palette))
            }
        }
        let (w, _) = cx.update(|cx| {
            cx.set_quit_mode(QuitMode::Explicit);
            crate::init(cx);
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Icons)).unwrap()
        });
        cx.run_until_parked();
        cx.update_window(w, |_, window, cx| {
            window.render_frame(cx);
            let icon = window
                .try_find_by_label("file-text")
                .expect("the icon it marks")
                .bounds();
            let mark = window
                .try_find_by_label(super::IN_CLOUD_LABEL)
                .expect("the cloud mark")
                .bounds();
            // Layout snaps to whole device pixels: within one of what was asked.
            let near = |a: gpui_kit::Pixels, b: f32| (f32::from(a) - b).abs() <= 1.;
            assert!(near(icon.size.width, theme::IMAGE_SIZE), "{icon:?}");
            let side = theme::IMAGE_SIZE * theme::CLOUD_MARK_FRACTION;
            assert!(
                near(mark.size.width, side) && near(mark.size.height, side),
                "{mark:?}"
            );
            let (m, i) = (mark.bottom_right(), icon.bottom_right());
            assert!(
                near(m.x, f32::from(i.x)) && near(m.y, f32::from(i.y)),
                "{m:?} {i:?}"
            );
        })
        .unwrap();
        assert_eq!(
            crate::icons::bundled_path("cloud").as_deref(),
            Some(super::CLOUD_GLYPH)
        );
    }

    /// The test support observes an element's bounds, not its font size, so
    /// the glyph's size is checked here; the headless tests check the square.
    #[test]
    fn emoji_glyph_is_smaller_than_its_square() {
        for size in [theme::ICON_SIZE, theme::IMAGE_SIZE] {
            let glyph = emoji_glyph_size(size);
            assert!(glyph < size, "{glyph} in {size}");
            assert_eq!(glyph, size * theme::EMOJI_GLYPH_FRACTION);
        }
        assert_eq!(emoji_glyph_size(theme::ICON_SIZE), 16.);
    }

    #[test]
    fn colors_parse_only_as_six_hex_digits() {
        assert_eq!(parse_color("#ff8800"), Some(0xff8800));
        assert_eq!(parse_color("#FFFFFF"), Some(0xffffff));
        for bad in ["ff8800", "#ff880", "#ff88000", "#gg8800", "#+f8800", ""] {
            assert_eq!(parse_color(bad), None, "{bad:?}");
        }
    }
}
