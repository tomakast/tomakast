//! Toasts: one short message, shown in the footer's left slot in place of
//! the context. A new toast replaces the current one of its layer (see [`ToastBar`]).

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, Window, div, px,
};
use tomakast_core::{Toast, ToastKind};

use crate::chrome::key_chip;
use crate::theme;

/// A part of a toast drawn with key chips: text, or a key drawn as a chip.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ToastPart {
    Text(String),
    Key(String),
}

/// The toast on show: a module's or the launcher's message, or the
/// launcher's line with key chips in it.
enum Current {
    Plain(Toast),
    Keys(ToastKind, Vec<ToastPart>),
}

/// A toast on the bar, with the source that sent it and the timer that clears it.
struct Layer {
    current: Current,
    /// The module or plugin that sent it; `None`: the launcher's own.
    source: Option<String>,
    /// Clears the layer; dropped with it.
    _expiry: Task<()>,
}

/// Two layers: a progress toast under any other. The other toast shows while it lasts, then
/// the progress toast again, until a toast of its own source (its end) or its 60 s clear it.
#[derive(Default)]
pub(crate) struct ToastBar {
    /// The last progress toast, of any source.
    progress: Option<Layer>,
    /// The last toast of any other kind.
    overlay: Option<Layer>,
}

impl ToastBar {
    /// Whether a toast is showing.
    pub(crate) fn is_showing(&self) -> bool {
        self.overlay.is_some() || self.progress.is_some()
    }

    /// Shows `toast` from `source` (`None`: the launcher's own). A progress toast replaces
    /// the progress layer and leaves the toast over it; any other toast goes over it and ends
    /// a progress toast of its own source.
    pub(crate) fn show(&mut self, toast: Toast, source: Option<&str>, cx: &mut Context<Self>) {
        let ttl = match toast.kind {
            ToastKind::Success => theme::SUCCESS_TTL,
            ToastKind::Error => theme::ERROR_TTL,
            ToastKind::Progress => theme::PROGRESS_TTL,
        };
        self.put(Current::Plain(toast), source, ttl, cx);
    }

    /// Shows `parts` in a line, the keys as key chips: the launcher's own toast. It asks for
    /// a key, so a success stays as long as an error, to be read and acted on.
    pub(crate) fn show_keys(
        &mut self,
        kind: ToastKind,
        parts: Vec<ToastPart>,
        cx: &mut Context<Self>,
    ) {
        let ttl = match kind {
            ToastKind::Success => theme::UNDO_TOAST_TTL,
            ToastKind::Error => theme::ERROR_TTL,
            ToastKind::Progress => theme::PROGRESS_TTL,
        };
        self.put(Current::Keys(kind, parts), None, ttl, cx);
    }

    /// Clears the toast if it is a line with key chips: the keys it asks for
    /// no longer do what it says. Any other toast stays.
    pub(crate) fn clear_keys(&mut self, cx: &mut Context<Self>) {
        for layer in [&mut self.overlay, &mut self.progress] {
            if layer
                .as_ref()
                .is_some_and(|l| matches!(l.current, Current::Keys(..)))
            {
                *layer = None;
                cx.notify();
            }
        }
    }

    fn put(
        &mut self,
        current: Current,
        source: Option<&str>,
        ttl: std::time::Duration,
        cx: &mut Context<Self>,
    ) {
        let progress = match &current {
            Current::Plain(toast) => toast.kind == ToastKind::Progress,
            Current::Keys(kind, _) => *kind == ToastKind::Progress,
        };
        if !progress
            && self
                .progress
                .as_ref()
                .is_some_and(|l| l.source.as_deref() == source)
        {
            self.progress = None;
        }
        let expiry = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ttl).await;
            let _ = this.update(cx, |this: &mut ToastBar, cx| {
                match progress {
                    true => this.progress = None,
                    false => this.overlay = None,
                }
                cx.notify();
            });
        });
        let layer = Some(Layer {
            current,
            source: source.map(str::to_owned),
            _expiry: expiry,
        });
        match progress {
            true => self.progress = layer,
            false => self.overlay = layer,
        }
        cx.notify();
    }
}

impl Render for ToastBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme::palette(cx);
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .text_size(theme::text(theme::SMALL_TEXT_SIZE))
            .truncate();
        let (kind, label, content): (_, _, Vec<AnyElement>) = match self
            .overlay
            .as_ref()
            .or(self.progress.as_ref())
            .map(|l| &l.current)
        {
            None => return bar.into_any_element(),
            Some(Current::Plain(toast)) => {
                let label = match &toast.message {
                    Some(message) => format!("{}: {message}", toast.title),
                    None => toast.title.clone(),
                };
                let text = div().truncate().child(label.clone()).into_any_element();
                (toast.kind, label, vec![text])
            }
            // Each key is a chip; the label reads the line as words.
            Some(Current::Keys(kind, parts)) => {
                let words: Vec<&str> = parts
                    .iter()
                    .map(|part| match part {
                        ToastPart::Text(text) | ToastPart::Key(text) => text.as_str(),
                    })
                    .collect();
                let content = parts
                    .iter()
                    .enumerate()
                    .map(|(ix, part)| match part {
                        ToastPart::Text(text) => {
                            div().flex_none().child(text.clone()).into_any_element()
                        }
                        ToastPart::Key(key) => div()
                            .id(("toast-key", ix))
                            .aria_label(key.clone())
                            .test_support()
                            .flex_none()
                            .child(key_chip(key, &palette))
                            .into_any_element(),
                    })
                    .collect();
                (*kind, words.join(" "), content)
            }
        };
        let (role, dot) = match kind {
            ToastKind::Success => (Role::Status, palette.success),
            ToastKind::Error => (Role::Alert, palette.error),
            ToastKind::Progress => (Role::Status, palette.muted),
        };
        bar.id("launcher-toast")
            .role(role)
            .aria_label(label)
            .test_support()
            .child(
                div()
                    .flex_none()
                    .size(px(theme::TOAST_DOT_SIZE))
                    .rounded_full()
                    .bg(dot),
            )
            .children(content)
            .into_any_element()
    }
}
