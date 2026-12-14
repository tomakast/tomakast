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
    ListAlignment, ListState, ObjectFit, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, TestSupportExt as _, div,
    image_cache, img, list, px, retain_all, uniform_list,
};
use tomakast_core::{Icon, LocalNow, Preview, PreviewBody, modified_label};

use crate::icons::IconSpec;
use crate::preview::{NOT_DOWNLOADED, Presenter, set_preview_presenter, size_text};
use crate::theme::{self, Palette};

/// The side of the large type icon.
const LARGE_ICON_SIZE: f32 = 96.;

/// The width of the labels of the size and the dates, right-aligned against their values.
const FACT_LABEL_WIDTH: f32 = 80.;

/// The most characters of one item of the text's list: a longer line is drawn as several
/// items, one after the other, each wrapped. A minified file is one line of up to 200 KiB:
/// in one item, it would be laid out and painted whole whenever any of it is in view.
const MAX_LINE_CHARS: usize = 1000;

/// How far past the view the text's list lays out lines, for a smooth scroll.
const TEXT_OVERDRAW: f32 = 200.;

/// A tab, in the text of a file: four spaces.
const TAB: &str = "    ";

/// The preview the overlay shows, if any: the presenter sets it, the launcher's window
/// draws it. A global holds it too, for the window to find.
#[derive(Clone, Default)]
pub(crate) struct Overlay(Rc<RefCell<Option<Shown>>>);

impl Global for Overlay {}

/// What the overlay shows.
pub(crate) struct Shown {
    preview: Preview,
    placeholder: bool,
    /// The text of a text body that is drawn (not a placeholder's).
    text: Option<Text>,
}

/// The lines of a text body, made once as it is shown (the launcher draws often: a caret
/// blinks), and the list that draws them, from its top.
struct Text {
    lines: Rc<[SharedString]>,
    list: ListState,
}

impl Text {
    fn of(text: &str) -> Text {
        let lines: Rc<[SharedString]> = text.lines().flat_map(items).collect();
        let list = ListState::new(lines.len(), ListAlignment::Top, px(TEXT_OVERDRAW));
        Text { lines, list }
    }
}

/// The items of the text's list a line is drawn as: tabs as four spaces, an empty line as
/// tall as a line of text, and a line of more than [`MAX_LINE_CHARS`] characters in pieces
/// of that many. Nothing of it is left out.
fn items(line: &str) -> Vec<SharedString> {
    if line.is_empty() {
        return vec![SharedString::from(" ")];
    }
    let chars: Vec<char> = line.replace('\t', TAB).chars().collect();
    chars
        .chunks(MAX_LINE_CHARS)
        .map(|piece| SharedString::from(piece.iter().collect::<String>()))
        .collect()
}

impl Presenter for Overlay {
    fn show(&mut self, preview: &Preview, placeholder: bool) {
        let text = match &preview.body {
            PreviewBody::Text(text) if !placeholder => Some(Text::of(text)),
            _ => None,
        };
        *self.0.borrow_mut() = Some(Shown {
            preview: preview.clone(),
            placeholder,
            text,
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

/// Makes the launcher draw its previews with `system` (macOS: Quick Look) when the module
/// leaves the drawing to it ([`PreviewBody::System`]), and itself, over the results, for every
/// other body (the files module's built-in preview): what [`crate::init`] does on macOS.
pub fn set_preview_overlay_beside(cx: &mut App, system: Box<dyn Presenter>) {
    let overlay = Overlay::default();
    cx.set_global(overlay.clone());
    set_preview_presenter(cx, Box::new(Beside { system, overlay }));
}

/// The system's presenter for a [`PreviewBody::System`], the overlay for the rest; the one not
/// drawing is hidden.
struct Beside {
    system: Box<dyn Presenter>,
    overlay: Overlay,
}

impl Presenter for Beside {
    fn show(&mut self, preview: &Preview, placeholder: bool) {
        if preview.body == PreviewBody::System {
            self.overlay.hide();
            self.system.show(preview, placeholder);
        } else {
            self.system.hide();
            self.overlay.show(preview, placeholder);
        }
    }

    fn hide(&mut self) {
        self.system.hide();
        self.overlay.hide();
    }
}

/// The overlay, while it shows a preview: it fills the area it is put in (the results).
pub(crate) fn render(cx: &App) -> Option<AnyElement> {
    let shown = cx.try_global::<Overlay>()?.0.borrow();
    let shown = shown.as_ref()?;
    let palette = theme::palette(cx);
    Some(render_preview(shown, &palette, cx))
}

/// The preview `shown`; a placeholder's body is not looked at. It takes the mouse, so the
/// results under it neither scroll nor hover, and never the keyboard.
pub(crate) fn render_preview(shown: &Shown, palette: &Palette, cx: &App) -> AnyElement {
    let p = &shown.preview;
    let body = match (&p.body, &shown.text) {
        _ if shown.placeholder => info(p, true, palette),
        (PreviewBody::Image(path), _) => with_title(p, image(p, path, palette), palette),
        (PreviewBody::Text(_), Some(text)) => with_title(p, text_body(p, text, cx), palette),
        (PreviewBody::Text(_), None) => info(p, false, palette),
        (PreviewBody::Entries(names), _) => with_title(p, entries(p, names, palette), palette),
        // A file not downloaded that the module did not read, asked for or not.
        (PreviewBody::Info(_) | PreviewBody::System, _) => info(p, p.dataless, palette),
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
        .flex()
        .flex_col()
        .child(
            // A flex item, so its height is the room left under the name; the picture is
            // laid over it absolutely. A picture in the flow would take the height its
            // width and aspect ratio give (a percentage height is not resolved through
            // it) and a tall one would run past the window's edge.
            image_cache(retain_all(file_id(p)))
                .flex_1()
                .min_h_0()
                .relative()
                .child(
                    img(path.to_path_buf())
                        .absolute()
                        .top_0()
                        .left_0()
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
                        })
                        .id("preview-picture")
                        .test_support(),
                ),
        )
        .into_any_element()
}

/// The text of a file, in the monospace font, a line each, wrapped at the overlay's edge;
/// only the lines in view are laid out.
fn text_body(p: &Preview, text: &Text, cx: &App) -> AnyElement {
    let lines = text.lines.clone();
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
            list(text.list.clone(), move |ix, _, _| {
                div()
                    .id(("preview-line", ix))
                    .aria_label(lines[ix].clone())
                    .test_support()
                    .px(px(theme::EDGE_PADDING))
                    .child(lines[ix].clone())
                    .into_any_element()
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What a presenter was asked: the title shown, or `None` once hidden.
    #[derive(Clone, Default)]
    struct Probe(Rc<RefCell<Option<String>>>);

    impl Presenter for Probe {
        fn show(&mut self, preview: &Preview, _: bool) {
            *self.0.borrow_mut() = Some(preview.title.clone());
        }
        fn hide(&mut self) {
            self.0.borrow_mut().take();
        }
    }

    #[test]
    fn the_system_draws_a_system_body_and_the_overlay_the_rest() {
        let system = Probe::default();
        let overlay = Overlay::default();
        let mut both = Beside {
            system: Box::new(system.clone()),
            overlay: overlay.clone(),
        };
        let preview = |title: &str, body| Preview {
            path: title.into(),
            title: title.into(),
            size: None,
            modified: 0,
            created: None,
            dataless: false,
            body,
        };
        let overlay_title = || overlay.0.borrow().as_ref().map(|s| s.preview.title.clone());
        both.show(&preview("ql", PreviewBody::System), false);
        assert_eq!(system.0.borrow().as_deref(), Some("ql"));
        assert_eq!(overlay_title(), None);
        both.show(&preview("own", PreviewBody::Text("hi".into())), false);
        assert_eq!(system.0.borrow().as_deref(), None);
        assert_eq!(overlay_title().as_deref(), Some("own"));
        both.show(&preview("ql again", PreviewBody::System), false);
        assert_eq!(overlay_title(), None);
        assert_eq!(system.0.borrow().as_deref(), Some("ql again"));
        both.hide();
        assert_eq!(system.0.borrow().as_deref(), None);
        assert_eq!(overlay_title(), None);
    }

    #[test]
    fn a_line_is_drawn_whole() {
        assert_eq!(items(""), [SharedString::from(" ")]);
        assert_eq!(items("\tfn"), [SharedString::from("    fn")]);
        let long = "x".repeat(MAX_LINE_CHARS * 2 + 5);
        let pieces = items(&long);
        assert_eq!(
            pieces.iter().map(|p| p.len()).collect::<Vec<_>>(),
            [MAX_LINE_CHARS, MAX_LINE_CHARS, 5]
        );
        let joined: String = pieces.iter().map(|p| p.as_ref()).collect();
        assert_eq!(joined, long);
    }
}
