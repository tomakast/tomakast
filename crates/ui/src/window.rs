//! The launcher window, following the Task 9 findings
//! (`docs/experiments/2026-11-window-probe.md`):
//! - the window is recreated on every show, because GPUI cannot hide a
//!   window on Linux;
//! - it is opened with bare `cx.open_window`, not `gpui_kit::open_window`,
//!   whose Root paints an opaque backdrop and a client-side frame around
//!   layer surfaces; the view draws the rounded panel itself;
//! - on Wayland it is a layer-shell `Overlay` surface, elsewhere a pop-up;
//! - the renderer is prewarmed once at startup;
//! - the background is blurred, with the blur region rounded to the panel;
//!   on Wayland a transparent client inset around the panel holds its shadow
//!   and is left out of the blur.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::{
    App, AppContext as _, BorrowAppContext as _, Bounds, Corners, DisplayId, Empty, Entity, Global,
    Pixels, Size, Subscription, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle,
    WindowId, WindowKind, WindowOptions, point, px, size,
};
use tomakast_core::hotkeys::HotkeyTable;
use tomakast_core::{
    Core, CoreUpdate, Effect, Hotkey, LocalNow, PinsLayout, PopToRoot, ScreenChoice, Toast,
};

use crate::hotkeys::{HotkeyRequests, SharedHotkeys};
use crate::launcher_view::{LauncherView, error_toast};
use crate::markdown::{AllowLinks, LinkPolicy};
use crate::stack::{self, Launcher, OpenTarget, SharedLedger};
use crate::theme;

/// Wayland app id and X11 class of the launcher window.
const APP_ID: &str = "dev.tomakast.Tomakast";
/// Layer-shell namespace of the launcher surface; see [`kind`].
#[cfg(target_os = "linux")]
const LAYER_NAMESPACE: &str = "utility";

/// `TOMAKAST_NO_KEYBOARD=1` opens the window without taking the keyboard
/// (layer-shell `KeyboardInteractivity::None`, no focus), so it can be shown
/// on a live session during development without grabbing input.
pub(crate) fn keyboard_allowed() -> bool {
    std::env::var_os("TOMAKAST_NO_KEYBOARD").is_none_or(|v| v != "1")
}

/// Whether the launcher runs as a Wayland layer surface: a Linux build in a
/// Wayland session. Elsewhere it is a pop-up.
pub(crate) fn is_wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn options(
    size: Size<Pixels>,
    keyboard: bool,
    display: Option<DisplayId>,
    cx: &App,
) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(display, size, cx))),
        display_id: display,
        focus: keyboard,
        show: true,
        kind: kind(keyboard),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        app_id: Some(APP_ID.into()),
        ..Default::default()
    }
}

/// The options of the invisible leader window: the launcher's surface kind and
/// placement at 1x1, transparent and without blur. Its opener sets no client inset.
pub(crate) fn leader_options(keyboard: bool, cx: &App) -> WindowOptions {
    WindowOptions {
        window_background: WindowBackgroundAppearance::Transparent,
        ..options(size(px(1.), px(1.)), keyboard, None, cx)
    }
}

#[cfg(target_os = "linux")]
fn kind(keyboard: bool) -> WindowKind {
    use gpui_kit::layer_shell::{KeyboardInteractivity, Layer, LayerShellOptions};
    if !is_wayland() {
        return WindowKind::PopUp;
    }
    WindowKind::LayerShell(LayerShellOptions {
        // KWin derives the surface's window type from the namespace; an
        // unknown one is a normal window, which its `scale` effect animates on
        // map and unmap. `utility` is the type neither `scale` nor
        // `fadingpopups` animates (checked on KWin 6.8).
        namespace: LAYER_NAMESPACE.into(),
        layer: Layer::Overlay,
        keyboard_interactivity: if keyboard {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        },
        ..Default::default()
    })
}

/// On macOS GPUI makes a pop-up a non-activating panel; on Windows a
/// topmost tool window without a taskbar entry.
#[cfg(not(target_os = "linux"))]
fn kind(_keyboard: bool) -> WindowKind {
    WindowKind::PopUp
}

/// Opens and immediately closes a 1x1 window that never takes the keyboard,
/// so the first real show does not pay for renderer start-up (~200 ms).
/// Blocks the main thread for about that long.
pub(crate) fn prewarm(cx: &mut App) {
    let started = Instant::now();
    let opts = options(size(px(1.), px(1.)), false, None, cx);
    match cx.open_window(opts, |_, cx| cx.new(|_| Empty)) {
        Ok(handle) => {
            if let Err(e) = handle.update(cx, |_, window, _| window.remove_window()) {
                tracing::warn!(error = %e, "prewarm window could not be closed");
            }
            tracing::debug!(
                ms = started.elapsed().as_secs_f64() * 1000.0,
                "renderer prewarmed"
            );
        }
        Err(e) => tracing::warn!(error = %e, "prewarm window could not be opened"),
    }
}

/// Opens the launcher window with `build` as its root view.
pub(crate) fn open(
    display: Option<DisplayId>,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<LauncherView>,
) -> gpui_kit::Result<WindowHandle<LauncherView>> {
    let keyboard = keyboard_allowed();
    let opts = options(surface_size(theme::shadow_margin()), keyboard, display, cx);
    cx.open_window(opts, |window, cx| {
        window.set_client_inset(px(theme::shadow_margin()));
        // Clicks on the transparent shadow margin reach the window below.
        if let Some(panel) = input_region(theme::shadow_margin()) {
            window.set_input_region(Some(&[panel]));
        }
        window.set_client_corner_radii(Corners::all(px(theme::PANEL_RADIUS)));
        build(window, cx)
    })
}

/// The screen the desktop names for `choice` now, among gpui's: gpui names a Wayland screen
/// by the uuid of its output name. `None`: the desktop decides.
fn display_for(choice: ScreenChoice, cx: &App) -> Option<DisplayId> {
    let name = tomakast_platform::screens::screen_for(choice)?;
    let wanted = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_DNS, name.as_bytes());
    let display = cx
        .displays()
        .into_iter()
        .find(|display| display.uuid().is_ok_and(|uuid| uuid == wanted))
        .map(|display| display.id());
    if display.is_none() {
        tracing::debug!(%name, "no such screen; the desktop decides");
    }
    display
}

/// Owns the launcher window: opens it on show, closes it on hide.
/// The size of the launcher surface: the panel and the shadow margin on each
/// side. The patched gpui-pre-linux (`third_party/gpui-pre-linux`) gives a
/// layer surface this whole size, so the compositor centres the panel.
fn surface_size(margin: f32) -> Size<Pixels> {
    let (width, height) = theme::PANEL_SIZE;
    size(px(width + 2. * margin), px(height + 2. * margin))
}

/// The part of the surface that takes pointer input: the panel, without the
/// shadow margin around it, in surface coordinates. `None` (the whole
/// surface) where there is no margin.
fn input_region(margin: f32) -> Option<Bounds<Pixels>> {
    let (width, height) = theme::PANEL_SIZE;
    (margin > 0.).then(|| Bounds::new(point(px(margin), px(margin)), size(px(width), px(height))))
}

/// Stored in a [`gpui_kit::Global`]; call it through `cx.update_global`.
pub struct LauncherController {
    core: Rc<RefCell<Core>>,
    /// Requests issued by launcher windows, to route their replies.
    ledger: SharedLedger,
    /// Decides whether a module's links open; see [`set_link_policy`](Self::set_link_policy).
    links: Rc<dyn LinkPolicy>,
    /// Item hotkeys, shared with the open window.
    hotkeys: SharedHotkeys,
    open: Option<OpenWindow>,
    /// How soon a show opens on an empty search again (`[launcher] pop_to_root`).
    pop_to_root: PopToRoot,
    /// The screen of the last window, while hidden and not yet expired.
    kept: Option<Kept>,
    /// Which screen a show opens on (`[launcher] screen`).
    screen: ScreenChoice,
    /// `[launcher] pins_on_home`; the windows read it when they list.
    pins_on_home: Rc<Cell<bool>>,
    /// `[launcher] pins_layout`; the windows read it when they list.
    pins_layout: Rc<Cell<PinsLayout>>,
}

/// The most replies a kept screen holds while hidden; past it the screen goes (the next show
/// opens on an empty search), as a screen that had that much happen to it is not worth
/// replaying.
const KEPT_QUEUE_LIMIT: usize = 256;

/// The screen of a hidden launcher window, kept for the next show (pop to root): its view,
/// its number in the ledger (replies to it still find it), the replies to it that arrived
/// while hidden, in order, and the timer that drops it.
struct Kept {
    view: Entity<LauncherView>,
    number: u64,
    queue: Vec<CoreUpdate>,
    _expiry: Option<gpui_kit::Task<()>>,
}

/// The launcher window while it is open.
struct OpenWindow {
    handle: WindowHandle<LauncherView>,
    /// Its view, held here too: the screen outlives the window when it is kept.
    view: Entity<LauncherView>,
    /// The window's number in the ledger.
    number: u64,
    /// Forgets this window when it closes without `hide`: the compositor
    /// closing the layer surface (e.g. its output went away), Alt+F4 on a
    /// pop-up, and the like.
    _on_closed: Subscription,
}

impl Global for LauncherController {}

impl LauncherController {
    pub fn new(core: Rc<RefCell<Core>>) -> LauncherController {
        LauncherController {
            core,
            ledger: SharedLedger::default(),
            links: Rc::new(AllowLinks),
            hotkeys: SharedHotkeys::default(),
            open: None,
            // The daemon sets the user's; until then every show is a fresh one.
            pop_to_root: PopToRoot::Immediately,
            kept: None,
            screen: ScreenChoice::default(),
            pins_on_home: Rc::new(Cell::new(true)),
            pins_layout: Rc::new(Cell::new(PinsLayout::default())),
        }
    }

    /// Whether Home shows the pinned items; read at the next search.
    pub fn set_pins_on_home(&mut self, on: bool) {
        self.pins_on_home.set(on);
    }

    /// How Home lays out the pinned items; read at the next search.
    pub fn set_pins_layout(&mut self, layout: PinsLayout) {
        self.pins_layout.set(layout);
    }

    /// Which screen the next show opens on.
    pub fn set_screen(&mut self, screen: ScreenChoice) {
        self.screen = screen;
    }

    /// How soon a show opens on an empty search again. `Immediately` drops a kept screen
    /// now; a new duration counts again from now.
    pub fn set_pop_to_root(&mut self, pop_to_root: PopToRoot, cx: &mut App) {
        if self.pop_to_root == pop_to_root {
            return;
        }
        self.pop_to_root = pop_to_root;
        if self.kept.is_some() {
            match pop_to_root {
                PopToRoot::Immediately => self.drop_kept(cx),
                _ => {
                    let expiry = self.expiry(cx);
                    if let Some(kept) = &mut self.kept {
                        kept._expiry = expiry;
                    }
                }
            }
        }
    }

    /// The timer that drops the kept screen, for the current setting.
    fn expiry(&self, cx: &mut App) -> Option<gpui_kit::Task<()>> {
        let PopToRoot::After(after) = self.pop_to_root else {
            return None;
        };
        Some(cx.spawn(async move |cx| {
            cx.background_executor().timer(after).await;
            cx.update(|cx| {
                if cx.has_global::<LauncherController>() {
                    cx.update_global::<LauncherController, _>(|c, cx| {
                        if c.open.is_none() {
                            tracing::debug!("kept launcher screen expired");
                            c.drop_kept(cx);
                        }
                    });
                }
            });
        }))
    }

    /// Lets the kept screen go: its pushed views are told they close.
    fn drop_kept(&mut self, cx: &mut App) {
        if let Some(kept) = self.kept.take() {
            kept.view.update(cx, |view, cx| view.close_all(cx));
        }
    }

    /// Keeps the screen of the window that just went, or lets it go, by the setting.
    fn keep(&mut self, view: Entity<LauncherView>, number: u64, cx: &mut App) {
        if self.pop_to_root == PopToRoot::Immediately {
            view.update(cx, |view, cx| view.close_all(cx));
            return;
        }
        view.update(cx, |view, cx| view.detach(cx));
        let expiry = self.expiry(cx);
        self.kept = Some(Kept {
            view,
            number,
            queue: Vec::new(),
            _expiry: expiry,
        });
    }

    /// Turns on hotkey assignment: root rows get "Assign Hotkey…", whose recorder sends its
    /// changes to `requests`.
    pub fn set_hotkey_requests(&mut self, requests: Rc<dyn HotkeyRequests>) {
        self.hotkeys.borrow_mut().requests = Some(requests);
    }

    /// The item hotkeys as the daemon applied them; the open window shows them at once.
    pub fn set_hotkey_table(&mut self, table: HotkeyTable, cx: &mut App) {
        self.hotkeys.borrow_mut().table = table;
        if let Some(open) = &self.open {
            let _ = open.handle.update(cx, |_, _, cx| cx.notify());
        }
    }

    /// A message about a hotkey change: a toast in the open window, or at the next open.
    pub fn hotkey_notice(&mut self, text: String, cx: &mut App) {
        match &self.open {
            Some(open) => {
                let shown = open
                    .handle
                    .update(cx, |view, _, cx| view.show_error_toast(text.clone(), cx));
                if shown.is_err() {
                    self.hotkeys.borrow_mut().notices.push(text);
                }
            }
            None => self.hotkeys.borrow_mut().notices.push(text),
        }
    }

    /// Whether the open window is recording a hotkey: presses of tomakast's own hotkeys
    /// then go to [`recorded_press`](Self::recorded_press) instead of running.
    pub fn is_recording(&self, cx: &App) -> bool {
        self.open
            .as_ref()
            .and_then(|open| open.handle.read(cx).ok())
            .is_some_and(|view| view.is_recording())
    }

    /// The leader key went down; `true` when a recorder took it (then nothing else sees it).
    pub fn leader_pressed(&mut self, cx: &mut App) -> bool {
        self.recorded_leader(true, cx)
    }

    /// The leader key went up; `true` when a recorder took it (then nothing else sees it).
    pub fn leader_released(&mut self, cx: &mut App) -> bool {
        self.recorded_leader(false, cx)
    }

    fn recorded_leader(&mut self, pressed: bool, cx: &mut App) -> bool {
        self.open.as_ref().is_some_and(|open| {
            open.handle
                .update(cx, |view, _, cx| view.recorded_leader(pressed, cx))
                .unwrap_or(false)
        })
    }

    /// A tomakast hotkey the system fired while the recorder was open: recorded as if
    /// pressed in it.
    pub fn recorded_press(&mut self, hotkey: Hotkey, cx: &mut App) {
        if let Some(open) = &self.open {
            let _ = open
                .handle
                .update(cx, |view, _, cx| view.recorded_press(hotkey, cx));
        }
    }

    /// Replaces the policy that decides whether the links in a module's
    /// views open (by default every module's do). It is asked on every click;
    /// windows opened from now on use it.
    pub fn set_link_policy(&mut self, policy: Rc<dyn LinkPolicy>) {
        self.links = policy;
    }

    /// Warms up the renderer; the daemon calls it once at startup.
    pub fn prewarm(&mut self, cx: &mut App) {
        prewarm(cx);
    }

    /// Opens the launcher window with an empty, focused query. No-op when it is open.
    pub fn show(&mut self, cx: &mut App) {
        self.show_at(Instant::now(), cx);
    }

    /// Like [`show`](Self::show), with the moment the request was received
    /// (hotkey activation or IPC) as the start of the logged open latency.
    pub fn show_at(&mut self, requested_at: Instant, cx: &mut App) {
        if self.open.is_some() {
            return;
        }
        activate_app(cx);
        if let Some(kept) = self.kept.take() {
            self.show_kept(kept, requested_at, cx);
            return;
        }
        let core = self.core.clone();
        let ledger = self.ledger.clone();
        let links = self.links.clone();
        let hotkeys = self.hotkeys.clone();
        let pins_on_home = self.pins_on_home.clone();
        let pins_layout = self.pins_layout.clone();
        let number = self.ledger.borrow_mut().open_window();
        let display = display_for(self.screen, cx);
        let opened = open(display, cx, |window, cx| {
            cx.new(|cx| {
                LauncherView::new(
                    core,
                    pins_on_home,
                    pins_layout,
                    ledger,
                    number,
                    links,
                    hotkeys,
                    requested_at,
                    window,
                    cx,
                )
            })
        });
        self.opened(opened, number, cx);
    }

    /// Opens the kept screen in a new window: the replies it missed are applied, then the
    /// root search runs again.
    fn show_kept(&mut self, kept: Kept, requested_at: Instant, cx: &mut App) {
        let Kept {
            view,
            number,
            queue,
            ..
        } = kept;
        tracing::debug!(replies = queue.len(), "launcher shows its kept screen");
        let root = view.clone();
        let display = display_for(self.screen, cx);
        let opened = open(display, cx, move |window, cx| {
            root.update(cx, |view, cx| view.attach(requested_at, window, cx));
            root
        });
        if !self.opened(opened, number, cx) {
            view.update(cx, |view, cx| view.close_all(cx));
            return;
        }
        for update in queue {
            stack::apply_update(self, update, cx);
        }
        if let Some(open) = &self.open {
            let _ = open.handle.update(cx, |view, _, cx| view.search_again(cx));
        }
    }

    /// Takes the window `open` gave as the open one, numbered `number`; false if it could not
    /// be opened.
    fn opened(
        &mut self,
        opened: gpui_kit::Result<WindowHandle<LauncherView>>,
        number: u64,
        cx: &mut App,
    ) -> bool {
        match opened {
            Ok(handle) => {
                let id = handle.window_id();
                let Ok(view) = handle.entity(cx) else {
                    return false;
                };
                // Close observers run inside the closing window's update, where
                // the global may be leased (a `hide`), so the forget is deferred.
                let on_closed = cx.on_window_closed(move |cx, closed| {
                    if closed == id {
                        cx.defer(move |cx| forget_closed_window(id, cx));
                    }
                });
                self.open = Some(OpenWindow {
                    handle,
                    view,
                    number,
                    _on_closed: on_closed,
                });
                true
            }
            Err(e) => {
                tracing::error!(error = %e, "launcher window could not be opened");
                false
            }
        }
    }

    /// Closes the launcher window, after its pushed views were told they go
    /// (`ViewEvent::Closed`). Must not be called from inside an update of
    /// that window; the view defers its own hides.
    pub fn hide(&mut self, cx: &mut App) {
        let Some(OpenWindow {
            handle,
            view,
            number,
            ..
        }) = self.open.take()
        else {
            return;
        };
        let query = view.read(cx).root_query(cx);
        // An error means the window is already gone (e.g. closed by the compositor).
        if let Err(e) = handle.update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!(error = %e, "launcher window already closed");
        }
        self.keep(view, number, cx);
        // Recorded after the window is gone, so it never delays the close.
        match self.core.try_borrow_mut() {
            Ok(mut core) => {
                core.record_hidden_query(&query, LocalNow::now());
            }
            Err(_) => tracing::warn!("core busy; query not recorded"),
        }
        // Their window is gone: nothing draws the images until it opens again, and then at
        // once, from the cache.
        crate::strip::images::stop_polls();
        give_back_focus(cx);
    }

    pub fn toggle(&mut self, cx: &mut App) {
        self.toggle_at(Instant::now(), cx);
    }

    /// Like [`toggle`](Self::toggle); `requested_at` is passed to [`show_at`](Self::show_at).
    pub fn toggle_at(&mut self, requested_at: Instant, cx: &mut App) {
        if self.is_visible() {
            self.hide(cx);
        } else {
            self.show_at(requested_at, cx);
        }
    }

    pub fn is_visible(&self) -> bool {
        self.open.is_some()
    }

    /// Applies a [`Core::apply`] result: new results to the open window,
    /// replies to the window that requested them. Replies to requests of a
    /// window closed since never touch the current one. Replies to requests
    /// of no window (hotkeys, `tomakast run`) may close the window, open it on
    /// a pushed view, or toast in it. Effects a module sends on its own
    /// (`ModuleEffects`) never open, hide or pop: they update the module's
    /// views, push over the module's own top view, toast while the window is
    /// open (or on the screen kept while it is hidden), and copy text. While
    /// hidden, the toasts of replies to the kept screen go to it at once.
    pub fn core_update(&mut self, update: CoreUpdate, cx: &mut App) {
        let update = match (&self.open, &mut self.kept) {
            (None, Some(kept)) => {
                let mut toasts = Vec::new();
                let sorted = hidden_update(
                    update,
                    &kept.view,
                    kept.number,
                    &self.ledger,
                    &mut toasts,
                    cx,
                );
                // On the kept screen now: each replaces the toast there (a progress toast it
                // ends) and runs its time out while hidden.
                for (source, toast) in toasts {
                    kept.view.update(cx, |view, cx| {
                        view.show_toast_from(source.as_deref(), toast, cx)
                    });
                }
                match sorted {
                    Hidden::Keep(update) => {
                        kept.queue.push(update);
                        if kept.queue.len() > KEPT_QUEUE_LIMIT {
                            tracing::debug!("too much for a kept launcher screen; it goes");
                            self.drop_kept(cx);
                        }
                        return;
                    }
                    Hidden::Now(update) => update,
                }
            }
            _ => update,
        };
        stack::apply_update(self, update, cx);
    }
}

impl Launcher for LauncherController {
    fn ledger(&self) -> SharedLedger {
        self.ledger.clone()
    }

    fn window(&self) -> Option<OpenTarget> {
        self.open.as_ref().map(|o| OpenTarget {
            number: o.number,
            handle: o.handle,
        })
    }

    /// A daemon run pushing a view opens on it over an empty search, not over a kept screen.
    fn show_window(&mut self, cx: &mut App) -> Option<OpenTarget> {
        if self.open.is_none() {
            self.drop_kept(cx);
        }
        self.show(cx);
        self.window()
    }

    fn hide_window(&mut self, cx: &mut App) {
        self.hide(cx);
    }
}

/// Drops the controller's state for window `id` if it is still the open one,
/// so a window closed without `hide` reads as hidden and `show` reopens it; its screen is
/// kept as a hide's is.
fn forget_closed_window(id: WindowId, cx: &mut App) {
    if cx.has_global::<LauncherController>() {
        cx.update_global::<LauncherController, _>(|c, cx| {
            if c.open.as_ref().is_some_and(|o| o.handle.window_id() == id)
                && let Some(open) = c.open.take()
            {
                tracing::debug!("launcher window closed outside hide");
                c.keep(open.view, open.number, cx);
                crate::strip::images::stop_polls();
            }
        });
    }
}

/// What to do with an update that arrives while the launcher is hidden with a kept screen.
enum Hidden {
    /// Applied now, as with no screen kept.
    Now(CoreUpdate),
    /// Held for the screen, applied when it shows.
    Keep(CoreUpdate),
}

/// Sorts an update that arrives while `kept`, the screen numbered `number`, is kept: the
/// replies to its requests and the views modules update on their own wait for it, with what
/// is only about now taken out (a copy is made now, a toast goes to `toasts` with its source
/// for the kept screen as the open window would show it, a close has nothing to close); the
/// rest is applied now. The root list and the tiles are searched again at the show.
fn hidden_update(
    update: CoreUpdate,
    kept: &Entity<LauncherView>,
    number: u64,
    ledger: &SharedLedger,
    toasts: &mut Vec<Sourced>,
    cx: &mut App,
) -> Hidden {
    let ours = |request| ledger.borrow().window_of(request) == Some(number);
    // The open window drops a reply for a popped view whole (`stack::apply_effects`): its
    // toast is not shown either. The reply still waits for the show, which claims it.
    let on_stack = |request, cx: &mut App| {
        let view = ledger.borrow().view_of(request);
        view.is_some_and(|instance| kept.read(cx).has_view(instance))
    };
    let error = |source: Option<String>, message: &str| (source, error_toast(message.into()));
    match update {
        CoreUpdate::ActionDone {
            request,
            provider,
            module_instance,
            effects,
            items_changed,
        } if ours(request) => {
            let effects = held(effects, Some(toasts), &provider, Reply, cx);
            Hidden::Keep(CoreUpdate::ActionDone {
                request,
                provider,
                module_instance,
                effects,
                items_changed,
            })
        }
        CoreUpdate::ViewEffects {
            request,
            provider,
            module_instance,
            view,
            effects,
            items_changed,
        } if ours(request) => {
            let toasts = on_stack(request, cx).then_some(toasts);
            let effects = held(effects, toasts, &provider, Reply, cx);
            Hidden::Keep(CoreUpdate::ViewEffects {
                request,
                provider,
                module_instance,
                view,
                effects,
                items_changed,
            })
        }
        CoreUpdate::WidgetEffects {
            request: Some(request),
            provider,
            module_instance,
            effects,
            items_changed,
        } if ours(request) => {
            let effects = held(effects, Some(toasts), &provider, Reply, cx);
            Hidden::Keep(CoreUpdate::WidgetEffects {
                request: Some(request),
                provider,
                module_instance,
                effects,
                items_changed,
            })
        }
        // Failures are an error toast in the open window (the view's, while it is on the
        // stack); applied now they claim the request and log.
        CoreUpdate::ActionFailed { request, message } if ours(request) => {
            toasts.push(error(ledger.borrow().provider_of(request), &message));
            Hidden::Now(CoreUpdate::ActionFailed { request, message })
        }
        CoreUpdate::ViewFailed {
            request,
            provider,
            view,
            message,
        } if ours(request) => {
            if on_stack(request, cx) {
                toasts.push(error(Some(provider.clone()), &message));
            }
            Hidden::Now(CoreUpdate::ViewFailed {
                request,
                provider,
                view,
                message,
            })
        }
        // A tile's own toasts land on the kept screen, as a module's own do.
        CoreUpdate::WidgetEffects {
            request: None,
            provider,
            module_instance,
            effects,
            items_changed,
        } => {
            let effects = effects
                .into_iter()
                .filter_map(|effect| match effect {
                    Effect::Toast(toast) => {
                        toasts.push((Some(provider.clone()), toast));
                        None
                    }
                    other => Some(other),
                })
                .collect();
            Hidden::Now(CoreUpdate::WidgetEffects {
                request: None,
                provider,
                module_instance,
                effects,
                items_changed,
            })
        }
        // A module's own updates of its views; the rest of them needs a window.
        CoreUpdate::ModuleEffects {
            provider,
            module_instance,
            effects,
            items_changed,
        } => {
            let effects: Vec<Effect> = held(effects, Some(toasts), &provider, Unsolicited, cx)
                .into_iter()
                .filter(|e| matches!(e, Effect::UpdateView(_) | Effect::PushView(_)))
                .collect();
            if effects.is_empty() {
                Hidden::Now(CoreUpdate::ModuleEffects {
                    provider,
                    module_instance,
                    effects,
                    items_changed,
                })
            } else {
                Hidden::Keep(CoreUpdate::ModuleEffects {
                    provider,
                    module_instance,
                    effects,
                    items_changed,
                })
            }
        }
        other => Hidden::Now(other),
    }
}

/// A toast with its source (`None`: the launcher's own).
type Sourced = (Option<String>, Toast);

/// What [`held`] effects came in: as in the open window, a reply's copy says "Copied to
/// clipboard", a module's own does not.
#[derive(Clone, Copy, PartialEq)]
enum Came {
    Reply,
    Unsolicited,
}
use Came::{Reply, Unsolicited};

/// The effects that wait for the kept screen: a copy is made now (and said, for a reply), a
/// toast goes to `toasts` as `source`'s (dropped when `None`), a close has nothing to close.
fn held(
    effects: Vec<Effect>,
    mut toasts: Option<&mut Vec<Sourced>>,
    source: &str,
    came: Came,
    cx: &mut App,
) -> Vec<Effect> {
    effects
        .into_iter()
        .filter_map(|effect| match effect {
            Effect::CopyText(text) => {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
                if let Some(toasts) = toasts.as_deref_mut()
                    && came == Reply
                {
                    toasts.push((Some(source.to_owned()), crate::stack::copied_toast()));
                }
                None
            }
            Effect::Toast(toast) => {
                if let Some(toasts) = toasts.as_deref_mut() {
                    toasts.push((Some(source.to_owned()), toast));
                }
                None
            }
            Effect::CloseWindow => None,
            other => Some(other),
        })
        .collect()
}

/// Hides the launcher through the global controller; used by the view, deferred
/// out of its own window update.
/// macOS: makes the app active before the launcher opens. Typing in a window of an app that
/// is not active follows the keyboard layout the app last saw while active: a layout switched
/// since would not apply.
fn activate_app(cx: &mut App) {
    if cfg!(target_os = "macos") && keyboard_allowed() {
        tracing::info!(layout = cx.keyboard_layout().id(), "launcher shows");
        cx.activate(true);
    }
}

/// macOS: once the launcher is gone, the app that was active before it is again, unless the
/// settings window is open (hiding the app would hide it too).
fn give_back_focus(cx: &mut App) {
    if !cfg!(target_os = "macos") || !keyboard_allowed() {
        return;
    }
    let settings_open = cx
        .try_global::<crate::settings::SettingsController>()
        .is_some_and(|c| c.is_open());
    // gpui's test platform has no `hide` (it panics `not implemented`), and there is no other
    // app to give the focus back to.
    if !settings_open && !cx.is_test() {
        cx.hide();
    }
}

pub(crate) fn hide_launcher(cx: &mut App) {
    if cx.has_global::<LauncherController>() {
        cx.update_global::<LauncherController, _>(|c, cx| c.hide(cx));
    }
}

#[cfg(test)]
mod tests {
    use super::input_region;
    use crate::theme;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn only_the_panel_takes_pointer_input() {
        let (width, height) = theme::PANEL_SIZE;
        assert_eq!(input_region(0.), None);
        assert_eq!(
            input_region(44.),
            Some(Bounds::new(
                point(px(44.), px(44.)),
                size(px(width), px(height))
            ))
        );
    }
}
