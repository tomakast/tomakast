//! The settings window's frame: its title area (the search field over the sidebar, the page
//! title over the page), which window controls it draws, in which shape and on which side,
//! and how its empty parts move the window.
//!
//! On Linux the window asks for client-side decorations; the kit's Root draws the border,
//! shadow and resize edges when it gets them, and the title area moves the window. When the
//! compositor keeps server-side decorations, the title area is just the top of the window.
//! On Windows the system's title bar is hidden: the controls are marked as its caption
//! buttons and the empty parts as its caption, so the system moves the window and offers
//! snap layouts. On macOS the system draws the traffic lights at the top of the sidebar, in
//! a strip of their own level with the page title, the search field in the row below (as in
//! the system's own settings); the title area moves the window itself, as on Linux (AppKit's
//! own title-bar drag is off).

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::label::Label;
use gpui_kit::{
    AnyElement, App, Decorations, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    MouseButton, ParentElement as _, Role, Stateful, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, WindowButton, WindowButtonLayout, WindowControlArea,
    WindowControls, div, prelude::FluentBuilder as _, px, rgb, svg, white,
};
use tomakast_platform::FrameButton;

use crate::settings::layout::page_column;
use crate::theme::{self, Palette};

/// The OS the window runs on, as far as the frame cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Linux,
    MacOs,
    Windows,
}

impl Platform {
    fn current() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::MacOs
        } else if cfg!(target_os = "windows") {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

/// Buttons on the left and on the right of the title area.
type ButtonLayout = (Vec<FrameButton>, Vec<FrameButton>);

/// What the window learns of the desktop once, when it opens, and the title area's state.
pub(crate) struct Frame {
    platform: Platform,
    layout: ButtonLayout,
    style: ControlStyle,
    /// A left press on an empty part of the title area: the next drag moves the window.
    armed: Rc<Cell<bool>>,
}

impl Frame {
    pub(crate) fn new(cx: &App) -> Frame {
        let platform = Platform::current();
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        Frame {
            platform,
            layout: button_layout(platform, cx),
            style: control_style(platform, &desktop),
            armed: Rc::default(),
        }
    }

    /// Whether the window draws its own frame now: on Linux when the compositor gave it
    /// client-side decorations, elsewhere always (the system's title bar is hidden).
    fn client_decorated(&self, window: &Window) -> bool {
        match self.platform {
            Platform::Linux => matches!(window.window_decorations(), Decorations::Client { .. }),
            Platform::MacOs | Platform::Windows => true,
        }
    }

    /// The controls to draw now. A window of fixed size has no maximize.
    pub(crate) fn controls(&self, window: &Window) -> FrameControls {
        let mut supported = window.window_controls();
        supported.maximize &= window.is_resizable();
        frame_controls(
            self.client_decorated(window),
            self.layout.clone(),
            supported,
            self.style,
        )
    }

    /// The title area over the sidebar: the left controls, then `search`. On macOS the traffic
    /// lights' strip, as tall as the page title area, and `search` in the row below it.
    pub(crate) fn sidebar_title(
        &self,
        search: AnyElement,
        controls: &FrameControls,
        window: &Window,
        palette: &Palette,
    ) -> AnyElement {
        // In front of the title area: a press here never moves the window, and on Windows it
        // is not the caption.
        let search = div()
            .id("settings-search-area")
            .test_support()
            .occlude()
            .flex_1()
            .min_w_0()
            .child(search);
        if self.platform == Platform::MacOs {
            let strip = div()
                .id("settings-sidebar-title")
                .flex_none()
                .h(px(theme::SETTINGS_TITLE_HEIGHT));
            return div()
                .flex_none()
                .flex()
                .flex_col()
                .child(self.drag_area(strip, window).test_support())
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .px(px(theme::SETTINGS_EDGE))
                        .child(search),
                )
                .into_any_element();
        }
        let left = control_group(
            "frame-left",
            &controls.left,
            controls.style,
            palette.sidebar.alpha(1.),
            window,
            palette,
        );
        let inset = match &left {
            Some(_) if controls.style == ControlStyle::Breeze => theme::BREEZE_EDGE_MARGIN,
            Some(_) => theme::EDGE_PADDING,
            None => theme::SETTINGS_EDGE,
        };
        let band = div()
            .id("settings-sidebar-title")
            .flex_none()
            .h(px(theme::SETTINGS_TITLE_HEIGHT))
            .pl(px(inset))
            .pr(px(theme::SETTINGS_EDGE))
            .flex()
            .items_center()
            .gap(px(theme::ROW_GUTTER))
            .children(left)
            .child(search);
        self.drag_area(band, window)
            .test_support()
            .into_any_element()
    }

    /// The title area over the page: the page's `title` (none when no page is shown), then
    /// the right controls at the window's edge.
    pub(crate) fn page_title(
        &self,
        title: Option<&str>,
        controls: &FrameControls,
        window: &Window,
        palette: &Palette,
    ) -> AnyElement {
        let right = control_group(
            "frame-right",
            &controls.right,
            controls.style,
            palette.panel.alpha(1.),
            window,
            palette,
        );
        // Windows' controls sit flush with the window's edge; Breeze's keep their margin.
        let flush = controls.style == ControlStyle::Windows && right.is_some();
        let edge = if controls.style == ControlStyle::Breeze && right.is_some() {
            theme::BREEZE_EDGE_MARGIN
        } else {
            theme::EDGE_PADDING
        };
        // The title starts where the page's text does (its groups' headings, its rows'
        // titles), in the page's column, clear of the controls at the right.
        let title = title.map(|title| {
            div().absolute().inset_0().child(
                page_column(
                    div()
                        .h_full()
                        .pl(px(theme::SETTINGS_TEXT_INSET))
                        .pr(px(theme::SETTINGS_TITLE_CONTROLS_ROOM))
                        .flex()
                        .items_center()
                        .child(
                            div().id("page-title").test_support().min_w_0().child(
                                Label::new(title.to_string())
                                    .text_size(theme::text(theme::SETTINGS_PAGE_TITLE_SIZE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text)
                                    .truncate(),
                            ),
                        ),
                )
                .h_full(),
            )
        });
        let band = div()
            .id("settings-title")
            .relative()
            .flex_none()
            .h(px(theme::SETTINGS_TITLE_HEIGHT))
            .pl(px(theme::EDGE_PADDING))
            .pr(px(if flush { 0. } else { edge }))
            .flex()
            .items_center()
            .gap(px(theme::LABEL_GAP))
            .border_b_1()
            .border_color(palette.divider)
            .children(title)
            .child(div().flex_1())
            .children(right);
        self.drag_area(band, window).into_any_element()
    }

    /// Makes `band`'s empty parts move the window: the caption on Windows; on macOS, and on
    /// Linux when the window draws its frame, a drag moves it and a double click does what the
    /// system does for a title bar (macOS: its double-click setting; Linux: maximize or
    /// restore, unless the window has a fixed size); on Linux a right click opens the window
    /// menu. Its controls and the search
    /// field are in front of it, so presses on them never reach it.
    fn drag_area(&self, band: Stateful<Div>, window: &Window) -> Stateful<Div> {
        let band = band.window_control_area(WindowControlArea::Drag);
        let platform = self.platform;
        let moves = match platform {
            Platform::Linux => self.client_decorated(window),
            Platform::MacOs => true,
            Platform::Windows => false,
        };
        if !moves {
            return band;
        }
        let window_menu = platform == Platform::Linux && window.window_controls().window_menu;
        let (press, release, outside, drag) = (
            self.armed.clone(),
            self.armed.clone(),
            self.armed.clone(),
            self.armed.clone(),
        );
        // As the kit's title bar: the move starts on the first drag, not on the press, so a
        // double click still arrives; a press a control took is never armed. Both bands share
        // the flag: the other band's press-outside runs in the capture phase, before this
        // band's press arms it.
        band.on_mouse_down(MouseButton::Left, move |_, window, _| {
            press.set(!window.default_prevented());
        })
        .on_mouse_up(MouseButton::Left, move |_, _, _| release.set(false))
        .on_mouse_down_out(move |_, _, _| outside.set(false))
        .on_mouse_move(move |event, window, _| {
            if event.pressed_button != Some(MouseButton::Left) {
                drag.set(false);
            } else if drag.replace(false) {
                window.start_window_move();
            }
        })
        .on_click(move |event, window, _| {
            if event.click_count() == 2 {
                match platform {
                    Platform::MacOs => window.titlebar_double_click(),
                    _ if window.is_resizable() => window.zoom_window(),
                    _ => {}
                }
            }
        })
        .when(window_menu, |band| {
            band.on_mouse_down(MouseButton::Right, |event, window, _| {
                window.show_window_menu(event.position);
            })
        })
    }
}

/// Where the desktop puts the title bar buttons: on KDE KWin's setting, elsewhere on Linux
/// the system's button layout as GPUI reports it, else minimize, maximize and close on the
/// right (also on Windows; macOS draws none).
fn button_layout(platform: Platform, cx: &App) -> ButtonLayout {
    if platform == Platform::Linux {
        if let Some(layout) = tomakast_platform::kwin_button_layout() {
            return layout;
        }
        if let Some(layout) = cx.button_layout() {
            return from_gpui(layout);
        }
    }
    (
        Vec::new(),
        vec![
            FrameButton::Minimize,
            FrameButton::Maximize,
            FrameButton::Close,
        ],
    )
}

fn from_gpui(layout: WindowButtonLayout) -> ButtonLayout {
    let side = |buttons: [Option<WindowButton>; 3]| {
        buttons
            .into_iter()
            .flatten()
            .map(|button| match button {
                WindowButton::Minimize => FrameButton::Minimize,
                WindowButton::Maximize => FrameButton::Maximize,
                WindowButton::Close => FrameButton::Close,
            })
            .collect()
    };
    (side(layout.left), side(layout.right))
}

/// The controls `buttons` in `style`, in front of the title area whose fill is `backdrop`;
/// `None` when there are none.
fn control_group(
    id: &'static str,
    buttons: &[FrameButton],
    style: ControlStyle,
    backdrop: Hsla,
    window: &Window,
    palette: &Palette,
) -> Option<AnyElement> {
    if buttons.is_empty() {
        return None;
    }
    let maximized = window.is_maximized();
    let gap = match style {
        ControlStyle::Windows => 0.,
        ControlStyle::Breeze => theme::BREEZE_BUTTON_GAP,
        _ => theme::FRAME_BUTTON_GAP,
    };
    let group = div()
        .id(id)
        .occlude()
        .flex_none()
        .h_full()
        .flex()
        .items_center()
        .gap(px(gap))
        .children(
            buttons
                .iter()
                .map(|&button| control(button, style, maximized, backdrop, palette)),
        );
    Some(group.into_any_element())
}

/// The label of a window control, as the window's controls are named for assistive tools.
fn control_label(button: FrameButton, maximized: bool) -> &'static str {
    match button {
        FrameButton::Minimize => "Minimize",
        FrameButton::Maximize if maximized => "Restore",
        FrameButton::Maximize => "Maximize",
        FrameButton::Close => "Close",
    }
}

/// The glyph of a window control in `style`: as Breeze draws them on KDE (minimize a down
/// chevron, maximize an up chevron, restore a diamond, close a cross), Lucide's elsewhere.
fn control_glyph(button: FrameButton, style: ControlStyle, maximized: bool) -> &'static str {
    match (style, button) {
        (ControlStyle::Breeze, FrameButton::Minimize) => "breeze-minimize",
        (ControlStyle::Breeze, FrameButton::Maximize) if maximized => "breeze-restore",
        (ControlStyle::Breeze, FrameButton::Maximize) => "breeze-maximize",
        (ControlStyle::Breeze, FrameButton::Close) => "breeze-close",
        (_, FrameButton::Minimize) => "minus",
        (_, FrameButton::Maximize) if maximized => "chevrons-down-up",
        (_, FrameButton::Maximize) => "chevron-up",
        (_, FrameButton::Close) => "x",
    }
}

/// A window control: its label, glyph and shape; on Windows the system's caption button, on
/// Linux a button that minimizes, maximizes or restores, or closes the window. `backdrop` is
/// the fill of the title area behind it: a hovered Breeze button is filled and its glyph takes
/// this colour.
fn control(
    button: FrameButton,
    style: ControlStyle,
    maximized: bool,
    backdrop: Hsla,
    palette: &Palette,
) -> AnyElement {
    let label = control_label(button, maximized);
    let icon = control_glyph(button, style, maximized);
    let close = button == FrameButton::Close;
    // The hovered close button is red with a white glyph, except on GNOME and on KDE.
    let red_close = close && !matches!(style, ControlStyle::Adwaita | ControlStyle::Breeze);
    let group = format!("frame-{icon}");
    let breeze = style == ControlStyle::Breeze;
    let glyph = svg()
        .path(format!("icons/{icon}.svg"))
        .id(format!("{label}-glyph"))
        .test_support()
        .size(px(if breeze {
            theme::BREEZE_BUTTON_SIZE * theme::BREEZE_GLYPH_SHARE
        } else {
            theme::FRAME_GLYPH_SIZE
        }))
        .text_color(palette.text)
        .when(red_close, |glyph| {
            glyph.group_hover(group.clone(), |style| style.text_color(white()))
        })
        .when(breeze, |glyph| {
            glyph.group_hover(group.clone(), |style| style.text_color(backdrop))
        });
    let element = div()
        .id(label)
        .role(Role::Button)
        .aria_label(label)
        .test_support()
        .group(group.clone())
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .relative();
    let (selected, error) = (palette.selected, palette.error);
    let element = match style {
        // The hover is a circle behind the glyph, as large as the glyph's box: no fill at rest.
        ControlStyle::Breeze => {
            let (size, fill) = (
                theme::BREEZE_BUTTON_SIZE,
                if close { error } else { palette.text },
            );
            let inset = size * (1. - theme::BREEZE_GLYPH_SHARE) / 2.;
            element
                .size(px(size))
                .child(
                    div()
                        .id(format!("{label}-hover"))
                        .absolute()
                        .top(px(inset))
                        .left(px(inset))
                        .size(px(size * theme::BREEZE_GLYPH_SHARE))
                        .rounded_full()
                        .group_hover(group.clone(), move |style| style.bg(fill)),
                )
                .child(glyph)
        }
        ControlStyle::Adwaita => element
            .size(px(theme::ADWAITA_BUTTON_SIZE))
            .rounded_full()
            .bg(palette.chip)
            .hover(|style| style.bg(palette.border))
            .child(glyph),
        ControlStyle::Windows => element
            .child(glyph)
            .w(px(theme::WINDOWS_BUTTON_WIDTH))
            .h_full()
            .hover(move |style| {
                style.bg(if close {
                    rgb(theme::WINDOWS_CLOSE_HOVER).into()
                } else {
                    selected
                })
            }),
        ControlStyle::None => element.child(glyph),
    };
    if style == ControlStyle::Windows {
        let area = match button {
            FrameButton::Minimize => WindowControlArea::Min,
            FrameButton::Maximize => WindowControlArea::Max,
            FrameButton::Close => WindowControlArea::Close,
        };
        return element.window_control_area(area).into_any_element();
    }
    element
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            match button {
                FrameButton::Minimize => window.minimize_window(),
                FrameButton::Maximize => window.zoom_window(),
                // Through the window's own close, so the controller forgets it.
                FrameButton::Close => window.remove_window(),
            }
        })
        .into_any_element()
}

/// The shape of the drawn window controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlStyle {
    /// Round icon buttons; close turns red on hover (KDE, and unknown desktops).
    Breeze,
    /// Small round filled buttons (GNOME and GTK desktops).
    Adwaita,
    /// Wide rectangles as tall as the title area; close turns red on hover.
    Windows,
    /// None drawn: macOS draws its traffic lights.
    None,
}

/// The window controls to draw at the left and right edges of the title area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrameControls {
    pub(crate) left: Vec<FrameButton>,
    pub(crate) right: Vec<FrameButton>,
    pub(crate) style: ControlStyle,
}

/// The controls' shape on `platform`, on Linux by the desktops of `current_desktop` (the
/// colon-separated `XDG_CURRENT_DESKTOP`).
fn control_style(platform: Platform, current_desktop: &str) -> ControlStyle {
    match platform {
        Platform::MacOs => ControlStyle::None,
        Platform::Windows => ControlStyle::Windows,
        Platform::Linux => {
            let desktops: Vec<&str> = current_desktop.split(':').collect();
            if desktops.contains(&"KDE") {
                ControlStyle::Breeze
            } else if desktops
                .iter()
                .any(|desktop| GTK_DESKTOPS.contains(desktop))
            {
                ControlStyle::Adwaita
            } else {
                ControlStyle::Breeze
            }
        }
    }
}

/// Desktops whose windows have GTK's title bar buttons.
const GTK_DESKTOPS: [&str; 7] = [
    "GNOME",
    "Unity",
    "Pantheon",
    "Budgie",
    "X-Cinnamon",
    "MATE",
    "XFCE",
];

/// The controls to draw: none when the window manager draws the frame (`client_decorated`
/// false) or the OS draws its own (`style` [`ControlStyle::None`]); otherwise the buttons of
/// `layout` (left, right), less a minimize or maximize the window manager does not
/// `supported`. Close always stays.
fn frame_controls(
    client_decorated: bool,
    layout: (Vec<FrameButton>, Vec<FrameButton>),
    supported: WindowControls,
    style: ControlStyle,
) -> FrameControls {
    if !client_decorated || style == ControlStyle::None {
        return FrameControls {
            left: Vec::new(),
            right: Vec::new(),
            style,
        };
    }
    let kept = |button: &FrameButton| match button {
        FrameButton::Minimize => supported.minimize,
        FrameButton::Maximize => supported.maximize,
        FrameButton::Close => true,
    };
    let (mut left, mut right) = layout;
    left.retain(kept);
    right.retain(kept);
    FrameControls { left, right, style }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FrameButton::{Close, Maximize as Max, Minimize as Min};

    /// The controls drawn: none when the window manager draws the frame or the OS its own
    /// (macOS); else the layout's, without the buttons the window does not support, Close
    /// always kept.
    #[test]
    fn frame_controls_follow_the_layout_and_what_the_window_supports() {
        let all = WindowControls::default();
        let no_minimize = WindowControls {
            minimize: false,
            ..all
        };
        let close_only = WindowControls {
            fullscreen: false,
            maximize: false,
            minimize: false,
            window_menu: false,
        };
        let right = || (vec![], vec![Min, Max, Close]);
        let none = (vec![], vec![]);
        // (name, client decorated, layout, supported, style, left and right drawn)
        let cases = [
            (
                "server decorations",
                false,
                right(),
                all,
                ControlStyle::Breeze,
                none.clone(),
            ),
            (
                "the OS's own",
                true,
                right(),
                all,
                ControlStyle::None,
                none.clone(),
            ),
            (
                "the layout",
                true,
                (vec![Close], vec![Min, Max]),
                all,
                ControlStyle::Adwaita,
                (vec![Close], vec![Min, Max]),
            ),
            (
                "no minimize",
                true,
                right(),
                no_minimize,
                ControlStyle::Breeze,
                (vec![], vec![Max, Close]),
            ),
            (
                "close only, right",
                true,
                right(),
                close_only,
                ControlStyle::Breeze,
                (vec![], vec![Close]),
            ),
            (
                "close only, left",
                true,
                (vec![Close], vec![]),
                close_only,
                ControlStyle::Breeze,
                (vec![Close], vec![]),
            ),
        ];
        for (name, client_decorated, layout, supported, style, want) in cases {
            let controls = frame_controls(client_decorated, layout, supported, style);
            assert_eq!((controls.left, controls.right), want, "{name}");
            assert_eq!(controls.style, style, "{name}");
        }
    }

    /// Which controls a platform's windows get; on Linux, by `XDG_CURRENT_DESKTOP`, a list
    /// split on colons whose names are matched whole.
    #[test]
    fn control_style_follows_the_platform_and_the_desktop() {
        use ControlStyle::{Adwaita, Breeze, Windows};
        let mut cases = vec![
            (Platform::MacOs, "", ControlStyle::None),
            (Platform::Windows, "KDE", Windows),
            (Platform::Linux, "KDE", Breeze),
            // KDE wins over a GTK desktop in the same list.
            (Platform::Linux, "GNOME:KDE", Breeze),
            (Platform::Linux, "Hyprland", Breeze),
            (Platform::Linux, "", Breeze),
            (Platform::Linux, "ubuntu:GNOME", Adwaita),
            (Platform::Linux, "GNOME-Flashback", Breeze),
        ];
        for gtk in [
            "GNOME",
            "Unity",
            "Pantheon",
            "Budgie",
            "X-Cinnamon",
            "MATE",
            "XFCE",
        ] {
            cases.push((Platform::Linux, gtk, Adwaita));
        }
        for (platform, desktop, want) in cases {
            assert_eq!(
                control_style(platform, desktop),
                want,
                "{platform:?} {desktop:?}"
            );
        }
    }
}
