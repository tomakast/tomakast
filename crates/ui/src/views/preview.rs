//! The launcher's own preview, drawn in its window over the results: Linux's presenter.
//! The window keeps the keyboard, so the search field still has it: the arrows move the
//! selection the preview follows, and Esc, Space and typing reach the launcher as always.
//!
//! What it draws: an image fitted, keeping its aspect ratio; text in the monospace font;
//! a folder's entries as a plain list; else the large type icon, the name, the size and
//! the dates. A file not downloaded (the placeholder) shows the latter, and nothing of the
//! file itself is read for it.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, Global, InteractiveElement as _, IntoElement as _,
    ObjectFit, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, TestSupportExt as _, div, image_cache, img, px, retain_all,
    uniform_list,
};
use tomakast_core::{Icon, LocalNow, Preview, PreviewBody, modified_label};

use crate::icons::IconSpec;
use crate::preview::{Presenter, set_preview_presenter};
use crate::theme::{self, Palette};

/// What a placeholder says of its file.
pub(crate) const NOT_DOWNLOADED: &str = "In iCloud, not downloaded";

/// The side of the large type icon.
const LARGE_ICON_SIZE: f32 = 96.;

/// The width of the labels of the size and the dates, right-aligned against their values.
const FACT_LABEL_WIDTH: f32 = 80.;

/// The most characters of a line of text drawn: far wider than the overlay.
const MAX_LINE_CHARS: usize = 1000;

/// A tab, in the text of a file: four spaces.
const TAB: &str = "    ";

/// The preview the overlay shows, if any: the presenter sets it, the launcher's window
/// draws it. A global holds it too, for the window to find.
#[derive(Clone, Default)]
pub(crate) struct Overlay(Rc<RefCell<Option<Shown>>>);

impl Global for Overlay {}

struct Shown {
    preview: Preview,
    placeholder: bool,
}

impl Presenter for Overlay {
    fn show(&mut self, preview: &Preview, placeholder: bool) {
        *self.0.borrow_mut() = Some(Shown {
            preview: preview.clone(),
            placeholder,
        });
    }

    fn hide(&mut self) {
        self.0.borrow_mut().take();
    }
}

/// Makes the launcher draw its previews itself, over the results, from now on: what
/// [`crate::init`] does on Linux. The launcher redraws as the preview changes.
pub fn set_preview_overlay(cx: &mut App) {
    let overlay = Overlay::default();
    cx.set_global(overlay.clone());
    set_preview_presenter(cx, Box::new(overlay));
}

/// The overlay, while it shows a preview: it fills the area it is put in (the results).
pub(crate) fn render(cx: &App) -> Option<AnyElement> {
    let shown = cx.try_global::<Overlay>()?.0.borrow();
    let shown = shown.as_ref()?;
    let palette = theme::palette(cx);
    Some(render_preview(
        &shown.preview,
        shown.placeholder,
        &palette,
        cx,
    ))
}

/// The preview `p`, as a placeholder when `placeholder` (its body is not looked at). It
/// takes the mouse, so the results under it neither scroll nor hover, and never the
/// keyboard.
pub(crate) fn render_preview(
    p: &Preview,
    placeholder: bool,
    palette: &Palette,
    cx: &App,
) -> AnyElement {
    let body = match &p.body {
        _ if placeholder => info(p, true, palette),
        PreviewBody::Image(path) => with_title(p, image(p, path, palette), palette),
        PreviewBody::Text(text) => with_title(p, text_body(p, text, cx), palette),
        PreviewBody::Entries(names) => with_title(p, entries(p, names, palette), palette),
        PreviewBody::Info(_) | PreviewBody::System => info(p, false, palette),
    };
    div()
        .id("preview-overlay")
        .role(Role::Dialog)
        .aria_label(p.title.clone())
        .test_support()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        // Opaque, so no row under it shows through.
        .bg(palette.popover)
        .flex()
        .flex_col()
        .child(body)
        .into_any_element()
}

/// `body` under the name of the file it shows.
fn with_title(p: &Preview, body: AnyElement, palette: &Palette) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .id("preview-name")
                .role(Role::Heading)
                .aria_label(p.title.clone())
                .test_support()
                .flex_none()
                .h(px(theme::ACTION_HEIGHT))
                .px(px(theme::EDGE_PADDING))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(palette.divider)
                .text_size(theme::text(theme::MUTED_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().min_w_0().truncate().child(p.title.clone())),
        )
        .child(body)
        .into_any_element()
}

/// An id of `p`'s own: a list of another file starts at its top, an image of another file
/// is cached anew.
fn file_id(p: &Preview) -> ElementId {
    ElementId::Path(Arc::from(p.path.as_path()))
}

/// The image at `path` (a PNG the module made), fitted, keeping its aspect ratio. It is
/// decoded off the UI thread and kept while it is shown only: a preview of another file
/// drops it.
fn image(p: &Preview, path: &Path, palette: &Palette) -> AnyElement {
    let muted = palette.muted;
    div()
        .id("preview-image")
        .role(Role::Image)
        .aria_label(p.title.clone())
        .test_support()
        .flex_1()
        .min_h_0()
        .p(px(theme::VIEW_PADDING))
        .child(
            image_cache(retain_all(file_id(p))).size_full().child(
                img(path.to_path_buf())
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(move || {
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(muted)
                            .child("Cannot show this image")
                            .into_any_element()
                    }),
            ),
        )
        .into_any_element()
}

/// The text of a file, in the monospace font, a line each (only those in view are laid
/// out), unwrapped: a line wider than the overlay is cut at its edge, and after
/// [`MAX_LINE_CHARS`] characters.
fn text_body(p: &Preview, text: &str, cx: &App) -> AnyElement {
    let lines: Rc<[SharedString]> = text
        .lines()
        // An empty line as tall as the others: the list is as tall as its first line, a line
        // each.
        .map(|line| match line {
            "" => SharedString::from(" "),
            line => {
                // Cut long before the edge: a minified file is one line, shaped whole.
                let line: String = line.chars().take(MAX_LINE_CHARS).collect();
                SharedString::from(line.replace('\t', TAB))
            }
        })
        .collect();
    let count = lines.len();
    div()
        .id("preview-text")
        .role(Role::Document)
        .aria_label(p.title.clone())
        .test_support()
        .flex_1()
        .min_h_0()
        .font_family(cx.theme().mono_font_family.clone())
        .font_features(theme::mono_features())
        .text_size(theme::mono_text())
        .child(
            uniform_list(file_id(p), count, move |range, _, _| {
                range
                    .map(|ix| {
                        div()
                            .px(px(theme::EDGE_PADDING))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(lines[ix].clone())
                    })
                    .collect()
            })
            .size_full()
            .py(px(theme::VIEW_GAP)),
        )
        .into_any_element()
}

/// A folder's entries, a line each.
fn entries(p: &Preview, names: &[String], palette: &Palette) -> AnyElement {
    if names.is_empty() {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_color(palette.muted)
            .child("Empty folder")
            .into_any_element();
    }
    let names: Rc<[SharedString]> = names.iter().cloned().map(SharedString::from).collect();
    let count = names.len();
    uniform_list(file_id(p), count, move |range, _, _| {
        range
            .map(|ix| {
                div()
                    .id(("preview-entry", ix))
                    .role(Role::ListItem)
                    .aria_label(names[ix].clone())
                    .test_support()
                    .h(px(theme::ACTION_HEIGHT))
                    .px(px(theme::EDGE_PADDING))
                    .flex()
                    .items_center()
                    .child(div().min_w_0().truncate().child(names[ix].clone()))
            })
            .collect()
    })
    .flex_1()
    .min_h_0()
    .py(px(theme::VIEW_GAP))
    .text_size(theme::text(theme::ROW_TEXT_SIZE))
    .into_any_element()
}

/// The large type icon, the name, the size and the dates; for a `placeholder`, that the
/// file is not downloaded.
fn info(p: &Preview, placeholder: bool, palette: &Palette) -> AnyElement {
    // A body without a type icon (the system's own): a generic one.
    let fallback = Icon::Named(if p.size.is_some() { "file" } else { "folder" }.into());
    let icon = match &p.body {
        PreviewBody::Info(icon) => icon,
        _ => &fallback,
    };
    let spec = IconSpec {
        icon: Some(icon),
        monogram: &p.title,
    };
    let now = LocalNow::now().unix;
    let date =
        |time: i64| Some(modified_label(time, now, &chrono::Local)).filter(|d| !d.is_empty());
    let facts = [
        ("preview-size", "Size", p.size.map(size_text)),
        ("preview-modified", "Modified", date(p.modified)),
        ("preview-created", "Created", p.created.and_then(date)),
    ];
    div()
        .flex_1()
        .min_h_0()
        .p(px(theme::VIEW_PADDING))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(theme::VIEW_GAP))
        .child(crate::views::icon_element(spec, LARGE_ICON_SIZE, palette))
        .child(
            div()
                .id("preview-name")
                .role(Role::Heading)
                .aria_label(p.title.clone())
                .test_support()
                .max_w_full()
                .truncate()
                .text_size(theme::text(theme::BODY_TEXT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(p.title.clone()),
        )
        .children(placeholder.then(|| {
            div()
                .id("preview-status")
                .role(Role::Status)
                .aria_label(NOT_DOWNLOADED)
                .test_support()
                .text_size(theme::text(theme::MUTED_TEXT_SIZE))
                .text_color(palette.muted)
                .child(NOT_DOWNLOADED)
        }))
        .child(
            div()
                .pt(px(theme::VIEW_GAP))
                .flex()
                .flex_col()
                .gap_1()
                .text_size(theme::text(theme::MUTED_TEXT_SIZE))
                .children(facts.into_iter().filter_map(|(id, key, value)| {
                    let value = value?;
                    Some(
                        div()
                            .id(id)
                            .role(Role::Row)
                            .aria_label(format!("{key}: {value}"))
                            .test_support()
                            .flex()
                            .gap(px(theme::LABEL_GAP))
                            .child(
                                div()
                                    .w(px(FACT_LABEL_WIDTH))
                                    .flex_none()
                                    .text_right()
                                    .text_color(palette.muted)
                                    .child(key),
                            )
                            .child(div().child(value)),
                    )
                })),
        )
        .into_any_element()
}

/// `bytes` as Finder writes a size: in decimal units, one decimal below 10.
pub(crate) fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return if bytes == 1 {
            "1 byte".to_string()
        } else {
            format!("{bytes} bytes")
        };
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value < 9.95 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::size_text;

    #[test]
    fn sizes_read_as_finder_writes_them() {
        let cases = [
            (0, "0 bytes"),
            (1, "1 byte"),
            (999, "999 bytes"),
            (1000, "1.0 KB"),
            (9_949, "9.9 KB"),
            (12_345, "12 KB"),
            (999_499, "999 KB"),
            (999_500, "1.0 MB"),
            (12_000_000_000, "12 GB"),
            (u64::MAX, "18447 PB"),
        ];
        for (bytes, text) in cases {
            assert_eq!(size_text(bytes), text, "{bytes} bytes");
        }
    }
}
