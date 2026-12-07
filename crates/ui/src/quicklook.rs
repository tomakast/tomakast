//! Quick Look on macOS: the system preview panel (`QLPreviewPanel`) draws the launcher's
//! preview, as its [`Presenter`].
//!
//! - The panel asks for what it shows. The launcher's window answers it: it is given the
//!   panel's control (`acceptsPreviewPanelControl:`, added at run time to the class of the
//!   launcher's NSWindow), and makes a [`Controller`] the panel's data source and delegate.
//!   The controller holds the one item shown.
//! - The panel is ordered front without becoming key, one level above the launcher; the
//!   launcher keeps the keyboard and handles the preview's keys.
//! - If the panel becomes key all the same (a click on it), its ↑/↓/←/→, Space, Esc, Enter
//!   and the preview key that it does not handle itself are sent to the launcher's view as
//!   if typed there, and the launcher stays up. When the panel lets the keyboard go, the
//!   launcher hides if another app or window has it, and takes it back otherwise. When the
//!   panel closes itself (its close button, its own Esc or Space), the launcher's preview
//!   closes too.
//! - A file not downloaded, reached by moving the selection, is a placeholder: an item with
//!   no URL and a title, so Quick Look reads (and downloads) nothing.
//!
//! All of it runs on the main thread; elsewhere nothing is shown. The panel calls the
//! controller back from inside `reloadData`, `orderFront:` and `orderOut:`, so its methods
//! never touch GPUI there: what the launcher must do is spawned on the app's executor.

use std::cell::RefCell;
use std::ffi::CString;
use std::path::PathBuf;

use gpui_kit::{App, AsyncApp, Window};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{
    AllocAnyThread as _, DefinedClass as _, Encode as _, MainThreadMarker, MainThreadOnly, class,
    define_class, msg_send, sel,
};
use objc2_app_kit::NSWindowDelegate;
use objc2_foundation::{NSInteger, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_quick_look_ui::{
    QLPreviewItem, QLPreviewPanel, QLPreviewPanelDataSource, QLPreviewPanelDelegate,
};
use tomakast_core::Preview;

use crate::preview::Presenter;

/// What the panel is given for a preview.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Item {
    /// The file: Quick Look reads it, and downloads it when it is not downloaded.
    File(PathBuf),
    /// No file, only this title: the file is not downloaded and must not be read.
    Placeholder(String),
}

/// The panel's item for `preview`. A placeholder never holds the file's path.
fn item(preview: &Preview, placeholder: bool) -> Item {
    if !placeholder {
        return Item::File(preview.path.clone());
    }
    let mut title = format!("{} — In iCloud, not downloaded", preview.title);
    if let Some(size) = preview.size {
        title.push_str(" · ");
        title.push_str(&size_text(size));
    }
    Item::Placeholder(title)
}

/// `bytes` as Finder writes a size: in decimal units, one decimal below 10.
fn size_text(bytes: u64) -> String {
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

/// `NSEventTypeKeyDown`.
const KEY_DOWN: usize = 10;
/// The device-independent modifiers of `NSEventModifierFlags`: Shift, Control, Option,
/// Command.
const MODIFIERS: usize = (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20);
const COMMAND: usize = 1 << 20;
/// Virtual key codes: Return, Space, Escape, keypad Enter, ←, →, ↓, ↑.
const KEY_RETURN: u16 = 36;
const KEY_SPACE: u16 = 49;
const KEY_ESCAPE: u16 = 53;
const KEY_ENTER: u16 = 76;
const KEY_ARROWS: std::ops::RangeInclusive<u16> = 123..=126;

/// Whether a key pressed in the panel is the launcher's: an arrow, Space, Esc or Enter
/// without modifiers (by key `code`), or the preview key, Cmd+Y (by the character
/// `chars` the key types without modifiers, as the keyboard layout has it).
fn is_launcher_key(code: u16, chars: &str, modifier_flags: usize) -> bool {
    match modifier_flags & MODIFIERS {
        0 => {
            KEY_ARROWS.contains(&code)
                || matches!(code, KEY_SPACE | KEY_ESCAPE | KEY_RETURN | KEY_ENTER)
        }
        COMMAND => chars.eq_ignore_ascii_case("y"),
        _ => false,
    }
}

/// The launcher's window while it is open.
struct Launcher {
    /// The window's number in the ledger: one per launcher view.
    number: u64,
    window: Retained<AnyObject>,
    /// GPUI's view in it, which takes its keys.
    view: Retained<AnyObject>,
    app: AsyncApp,
    /// Closes the launcher's preview: the panel was closed by its own button.
    closed: std::rc::Rc<dyn Fn(&mut App)>,
}

thread_local! {
    static LAUNCHER: RefCell<Option<Launcher>> = const { RefCell::new(None) };
    /// The controller the launcher's window makes the panel's data source.
    static CONTROLLER: RefCell<Option<Weak<Controller>>> = const { RefCell::new(None) };
    /// The window classes given the panel's control methods.
    static PATCHED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// The launcher's window numbered `number` opened: the panel's control is its from now
/// on. `closed` closes the launcher's preview when the panel closes by itself (its own
/// button). A window with no NSWindow (the test platform's) has none.
pub(crate) fn attach(window: &Window, number: u64, cx: &App, closed: impl Fn(&mut App) + 'static) {
    let launcher = native(window).map(|(window, view)| Launcher {
        number,
        window,
        view,
        app: cx.to_async(),
        closed: std::rc::Rc::new(closed),
    });
    LAUNCHER.with(|l| *l.borrow_mut() = launcher);
}

/// The launcher's window numbered `number` goes: nothing of it is used again. The window
/// of another launcher view, opened since, stays.
pub(crate) fn detach(number: u64) {
    let launcher = LAUNCHER.with(|l| l.borrow_mut().take_if(|launcher| launcher.number == number));
    // Released outside the borrow: releasing may run AppKit code.
    drop(launcher);
}

/// Whether the panel is the key window: it was clicked, and the launcher stays up.
pub(crate) fn is_key() -> bool {
    shared_panel().is_some_and(|panel| unsafe { msg_send![&*panel, isKeyWindow] })
}

/// The launcher's NSWindow and view.
fn launcher_window() -> Option<Retained<AnyObject>> {
    LAUNCHER.with(|l| Some(l.try_borrow().ok()?.as_ref()?.window.clone()))
}

fn launcher_view() -> Option<Retained<AnyObject>> {
    LAUNCHER.with(|l| Some(l.try_borrow().ok()?.as_ref()?.view.clone()))
}

/// The NSWindow and NSView of a GPUI window.
fn native(window: &Window) -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    let view = handle.ns_view.as_ptr().cast::<AnyObject>();
    // SAFETY: the handle's view is a live NSView while the GPUI window is.
    let view = unsafe { Retained::retain(view) }?;
    let ns_window: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, window] };
    Some((ns_window?, view))
}

/// The controller's state: the item shown.
#[derive(Default)]
struct Shown {
    item: RefCell<Option<Item>>,
}

define_class!(
    /// The panel's data source and delegate: one item, the preview's.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TomakastQuickLookController"]
    #[ivars = Shown]
    struct Controller;

    unsafe impl NSObjectProtocol for Controller {}

    unsafe impl QLPreviewPanelDataSource for Controller {
        #[unsafe(method(numberOfPreviewItemsInPreviewPanel:))]
        fn number_of_preview_items(&self, _panel: *mut AnyObject) -> NSInteger {
            self.ivars()
                .item
                .try_borrow()
                .is_ok_and(|item| item.is_some())
                .into()
        }

        #[unsafe(method_id(previewPanel:previewItemAtIndex:))]
        fn preview_item_at(
            &self,
            _panel: *mut AnyObject,
            _index: NSInteger,
        ) -> Option<Retained<AnyObject>> {
            let item = self
                .ivars()
                .item
                .try_borrow()
                .ok()
                .and_then(|item| item.clone());
            item.and_then(preview_item)
        }
    }

    unsafe impl NSWindowDelegate for Controller {
        /// The panel lost the keyboard. If it went to another app or window, the launcher
        /// hides, as when the launcher itself loses it; if nothing in the app took it (the
        /// panel closed on its own Esc or Space), it goes back to the launcher. Heard as
        /// the delegate and from the notification center ([`QuickLook::observe`]).
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notification: *mut AnyObject) {
            let Some(app) = LAUNCHER.with(|l| Some(l.try_borrow().ok()?.as_ref()?.app.clone()))
            else {
                return;
            };
            app.spawn(async move |cx: &mut AsyncApp| {
                let Some(window) = launcher_window() else {
                    return;
                };
                if unsafe { msg_send![&*window, isKeyWindow] } || is_key() {
                    return;
                }
                if keyboard_left() {
                    tracing::debug!("Quick Look lost the keyboard elsewhere; launcher hides");
                    cx.update(crate::window::hide_launcher);
                } else {
                    give_back_keyboard();
                }
            })
            .detach();
        }

        /// Heard as the delegate and from the notification center.
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: *mut AnyObject) {
            panel_left();
        }
    }

    unsafe impl QLPreviewPanelDelegate for Controller {
        /// The panel's own keys that it does not handle itself, when it is key: the
        /// launcher's are typed in its view.
        #[unsafe(method(previewPanel:handleEvent:))]
        fn preview_panel_handle_event(
            &self,
            _panel: *mut AnyObject,
            event: *mut AnyObject,
        ) -> Bool {
            if event.is_null() {
                return Bool::NO;
            }
            let kind: usize = unsafe { msg_send![event, type] };
            if kind != KEY_DOWN {
                return Bool::NO;
            }
            let code: u16 = unsafe { msg_send![event, keyCode] };
            let flags: usize = unsafe { msg_send![event, modifierFlags] };
            let chars: Option<Retained<NSString>> =
                unsafe { msg_send![event, charactersIgnoringModifiers] };
            let chars = chars.map(|c| c.to_string()).unwrap_or_default();
            if !is_launcher_key(code, &chars, flags) {
                return Bool::NO;
            }
            let Some(view) = launcher_view() else {
                return Bool::NO;
            };
            unsafe {
                let _: () = msg_send![&*view, keyDown: event];
            }
            Bool::YES
        }
    }
);

define_class!(
    /// An item with no URL, only a title: a file not downloaded, never read.
    #[unsafe(super(NSObject))]
    #[name = "TomakastQuickLookPlaceholder"]
    #[ivars = Retained<NSString>]
    struct PlaceholderItem;

    unsafe impl NSObjectProtocol for PlaceholderItem {}

    unsafe impl QLPreviewItem for PlaceholderItem {
        #[unsafe(method_id(previewItemURL))]
        fn preview_item_url(&self) -> Option<Retained<NSURL>> {
            None
        }

        #[unsafe(method_id(previewItemTitle))]
        fn preview_item_title(&self) -> Option<Retained<NSString>> {
            Some(self.ivars().clone())
        }
    }
);

/// The Objective-C item of `item`: a file URL, or a placeholder with no URL.
fn preview_item(item: Item) -> Option<Retained<AnyObject>> {
    match item {
        Item::File(path) => {
            let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
            Some(Retained::into_super(Retained::into_super(url)))
        }
        Item::Placeholder(title) => {
            let item = PlaceholderItem::alloc().set_ivars(NSString::from_str(&title));
            let item: Retained<PlaceholderItem> = unsafe { msg_send![super(item), init] };
            Some(Retained::into_super(Retained::into_super(item)))
        }
    }
}

/// The panel control methods added to the launcher's window class. Only the launcher's
/// window accepts the control; another window of the class does not.
extern "C-unwind" fn window_accepts(this: &AnyObject, _: Sel, _panel: *mut AnyObject) -> Bool {
    let ours = launcher_window().is_some_and(|window| std::ptr::eq(this, &*window));
    Bool::new(ours)
}

extern "C-unwind" fn window_begin(_this: &AnyObject, _: Sel, panel: *mut AnyObject) {
    let Some(controller) = CONTROLLER.with(|c| c.try_borrow().ok()?.as_ref()?.load()) else {
        return;
    };
    if panel.is_null() {
        return;
    }
    unsafe {
        let _: () = msg_send![panel, setDataSource: &*controller];
        let _: () = msg_send![panel, setDelegate: &*controller];
    }
}

extern "C-unwind" fn window_end(_this: &AnyObject, _: Sel, _panel: *mut AnyObject) {
    // The data source stays: the panel is closed or another window took it.
    panel_left();
}

/// The panel closed or let the launcher's window go (its close button, or AppKit's own
/// doing): if it is off screen with an item still to show, the launcher's preview closes
/// too. Not when the launcher hid it ([`QuickLook::hide`] takes the item): its preview may
/// stay open, with nothing shown.
fn panel_left() {
    let Some((app, closed)) = LAUNCHER.with(|l| {
        let l = l.try_borrow().ok()?;
        let l = l.as_ref()?;
        Some((l.app.clone(), l.closed.clone()))
    }) else {
        return;
    };
    app.spawn(async move |cx: &mut AsyncApp| {
        if showing() && !is_visible() {
            tracing::debug!("Quick Look closed by itself; the preview closes");
            give_back_keyboard();
            cx.update(|cx| closed(cx));
        }
    })
    .detach();
}

/// Whether the keyboard, which the panel let go and the launcher did not get, is with
/// another app or another window of this one (not with nothing).
fn keyboard_left() -> bool {
    let app: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSApplication), sharedApplication] };
    let Some(app) = app else {
        return true;
    };
    let active: bool = unsafe { msg_send![&*app, isActive] };
    let key: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, keyWindow] };
    !active || key.is_some()
}

/// Makes the launcher's window key again, while it is open and this app is active.
fn give_back_keyboard() {
    let Some(window) = launcher_window() else {
        return;
    };
    let app: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSApplication), sharedApplication] };
    let active = app.is_some_and(|app| unsafe { msg_send![&*app, isActive] });
    let key: bool = unsafe { msg_send![&*window, isKeyWindow] };
    if active && !key {
        unsafe {
            let _: () = msg_send![&*window, makeKeyWindow];
        }
    }
}

/// Whether the controller has an item: the launcher shows a preview.
fn showing() -> bool {
    CONTROLLER
        .with(|c| c.try_borrow().ok()?.as_ref()?.load())
        .is_some_and(|c| c.ivars().item.try_borrow().is_ok_and(|item| item.is_some()))
}

/// Whether the panel is on screen.
fn is_visible() -> bool {
    shared_panel().is_some_and(|panel| unsafe { msg_send![&*panel, isVisible] })
}

/// The shared panel, if it was made.
fn shared_panel() -> Option<Retained<QLPreviewPanel>> {
    let mtm = MainThreadMarker::new()?;
    if !unsafe { QLPreviewPanel::sharedPreviewPanelExists(mtm) } {
        return None;
    }
    unsafe { QLPreviewPanel::sharedPreviewPanel(mtm) }
}

/// Adds the panel control methods to `class`, once.
fn patch_class(class: &AnyClass) {
    let key = class as *const AnyClass as usize;
    let new = PATCHED.with(|p| {
        let mut patched = p.borrow_mut();
        let new = !patched.contains(&key);
        if new {
            patched.push(key);
        }
        new
    });
    if !new {
        return;
    }
    let obj = <*mut AnyObject>::ENCODING.to_string();
    let (Ok(types_bool), Ok(types_void)) = (
        CString::new(format!("{}{obj}:{obj}", Bool::ENCODING)),
        CString::new(format!("v{obj}:{obj}")),
    ) else {
        return;
    };
    let add = |sel: Sel, imp: Imp, types: &CString| {
        let cls = class as *const AnyClass as *mut AnyClass;
        // SAFETY: `imp` takes the receiver, the selector and one object, as `types` says.
        let added = unsafe { objc2::ffi::class_addMethod(cls, sel, imp, types.as_ptr()) };
        if !added.as_bool() {
            tracing::warn!(sel = %sel.name().to_string_lossy(), "Quick Look control method not added");
        }
    };
    type Accepts = extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> Bool;
    type Control = extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject);
    unsafe {
        add(
            sel!(acceptsPreviewPanelControl:),
            std::mem::transmute::<Accepts, Imp>(window_accepts),
            &types_bool,
        );
        add(
            sel!(beginPreviewPanelControl:),
            std::mem::transmute::<Control, Imp>(window_begin),
            &types_void,
        );
        add(
            sel!(endPreviewPanelControl:),
            std::mem::transmute::<Control, Imp>(window_end),
            &types_void,
        );
    }
}

/// The system Quick Look panel as the launcher's presenter.
#[derive(Default)]
pub(crate) struct QuickLook {
    /// The panel's data source and delegate, made on the first preview.
    controller: Option<Retained<Controller>>,
    /// Whether the controller hears the panel's window notifications.
    observing: bool,
}

impl QuickLook {
    fn controller(&mut self, mtm: MainThreadMarker) -> Retained<Controller> {
        let controller = self.controller.get_or_insert_with(|| {
            let controller = Controller::alloc(mtm).set_ivars(Shown::default());
            let controller: Retained<Controller> = unsafe { msg_send![super(controller), init] };
            CONTROLLER.with(|c| *c.borrow_mut() = Some(Weak::from_retained(&controller)));
            controller
        });
        controller.clone()
    }

    /// Makes the controller hear `panel` lose the keyboard and close, from the notification
    /// center: whether Quick Look passes its window's delegate calls on to its own
    /// delegate is not documented. Heard twice, they act once.
    fn observe(&mut self, controller: &Controller, panel: &QLPreviewPanel) {
        if std::mem::replace(&mut self.observing, true) {
            return;
        }
        let center: Option<Retained<AnyObject>> =
            unsafe { msg_send![class!(NSNotificationCenter), defaultCenter] };
        let Some(center) = center else {
            return;
        };
        let notifications = [
            (
                sel!(windowDidResignKey:),
                "NSWindowDidResignKeyNotification",
            ),
            (sel!(windowWillClose:), "NSWindowWillCloseNotification"),
        ];
        for (selector, name) in notifications {
            let name = NSString::from_str(name);
            unsafe {
                let _: () = msg_send![
                    &*center,
                    addObserver: controller,
                    selector: selector,
                    name: &*name,
                    object: panel
                ];
            }
        }
    }
}

impl Drop for QuickLook {
    /// The panel keeps its data source and delegate unretained: they are taken from it.
    fn drop(&mut self) {
        let Some(controller) = self.controller.take() else {
            return;
        };
        if self.observing {
            let center: Option<Retained<AnyObject>> =
                unsafe { msg_send![class!(NSNotificationCenter), defaultCenter] };
            if let Some(center) = center {
                unsafe {
                    let _: () = msg_send![&*center, removeObserver: &*controller];
                }
            }
        }
        let Some(panel) = shared_panel() else {
            return;
        };
        let ours = |object: Option<Retained<AnyObject>>| {
            object.is_some_and(|o| {
                std::ptr::eq(Retained::as_ptr(&o), Retained::as_ptr(&controller).cast())
            })
        };
        unsafe {
            if ours(msg_send![&*panel, dataSource]) {
                let _: () = msg_send![&*panel, setDataSource: std::ptr::null_mut::<AnyObject>()];
            }
            if ours(msg_send![&*panel, delegate]) {
                let _: () = msg_send![&*panel, setDelegate: std::ptr::null_mut::<AnyObject>()];
            }
        }
    }
}

impl Presenter for QuickLook {
    fn show(&mut self, preview: &Preview, placeholder: bool) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some(window) = launcher_window() else {
            tracing::debug!("no launcher window; Quick Look not shown");
            return;
        };
        let controller = self.controller(mtm);
        *controller.ivars().item.borrow_mut() = Some(item(preview, placeholder));
        patch_class(window.class());
        let Some(panel) = (unsafe { QLPreviewPanel::sharedPreviewPanel(mtm) }) else {
            tracing::warn!("no Quick Look panel");
            return;
        };
        self.observe(&controller, &panel);
        let visible: bool = unsafe { msg_send![&*panel, isVisible] };
        unsafe {
            if visible {
                panel.reloadData();
                return;
            }
            // Above the launcher (a pop-up window), or it would open behind it.
            let level: NSInteger = msg_send![&*window, level];
            let _: () = msg_send![&*panel, setLevel: level + 1];
            panel.updateController();
            panel.reloadData();
            let _: () = msg_send![&*panel, orderFront: std::ptr::null_mut::<AnyObject>()];
        }
    }

    fn hide(&mut self) {
        if let Some(controller) = &self.controller
            && let Ok(mut item) = controller.ivars().item.try_borrow_mut()
        {
            *item = None;
        }
        let Some(panel) = shared_panel() else {
            return;
        };
        let key: bool = unsafe { msg_send![&*panel, isKeyWindow] };
        // Also when it is not visible: AppKit hides the panel as the app deactivates
        // (`hidesOnDeactivate`), and would show it again at the next activation.
        unsafe {
            let _: () = msg_send![&*panel, orderOut: std::ptr::null_mut::<AnyObject>()];
        }
        // The panel had the keyboard: it goes back to the launcher, while it is open.
        if key {
            give_back_keyboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use objc2::ClassType as _;
    use tomakast_core::PreviewBody;

    use super::*;

    fn preview(size: Option<u64>) -> Preview {
        Preview {
            path: PathBuf::from("/Users/me/Library/Mobile Documents/com~apple~CloudDocs/a.pdf"),
            title: "a.pdf".to_string(),
            size,
            modified: 0,
            created: None,
            dataless: true,
            body: PreviewBody::System,
        }
    }

    #[test]
    fn a_preview_shows_its_file() {
        let preview = preview(Some(1));
        assert_eq!(item(&preview, false), Item::File(preview.path.clone()));
    }

    #[test]
    fn a_placeholder_holds_no_path_only_its_title() {
        assert_eq!(
            item(&preview(Some(1_234_567)), true),
            Item::Placeholder("a.pdf — In iCloud, not downloaded · 1.2 MB".to_string())
        );
        assert_eq!(
            item(&preview(None), true),
            Item::Placeholder("a.pdf — In iCloud, not downloaded".to_string())
        );
    }

    #[test]
    fn the_panels_items_are_a_file_url_or_no_url() {
        let placeholder = preview_item(Item::Placeholder("a.pdf — In iCloud".to_string()))
            .expect("a placeholder item");
        let url: Option<Retained<NSURL>> = unsafe { msg_send![&*placeholder, previewItemURL] };
        assert!(url.is_none(), "a placeholder has no URL");
        let title: Option<Retained<NSString>> =
            unsafe { msg_send![&*placeholder, previewItemTitle] };
        assert_eq!(
            title.map(|t| t.to_string()).as_deref(),
            Some("a.pdf — In iCloud")
        );

        let file = preview_item(Item::File(PathBuf::from("/tmp/a b.pdf"))).expect("a file item");
        let path: Option<Retained<NSString>> = unsafe { msg_send![&*file, path] };
        assert_eq!(path.map(|p| p.to_string()).as_deref(), Some("/tmp/a b.pdf"));
        let is_file: bool = unsafe { msg_send![&*file, isFileURL] };
        assert!(is_file);
        // Quick Look's own NSURL category: a file URL is a preview item.
        let item: bool = unsafe { msg_send![&*file, respondsToSelector: sel!(previewItemURL)] };
        assert!(item, "QuickLookUI is linked");
    }

    #[test]
    fn the_controller_answers_the_panel() {
        let class = Controller::class();
        for selector in [
            sel!(numberOfPreviewItemsInPreviewPanel:),
            sel!(previewPanel:previewItemAtIndex:),
            sel!(previewPanel:handleEvent:),
            sel!(windowDidResignKey:),
            sel!(windowWillClose:),
        ] {
            assert!(
                class.instance_method(selector).is_some(),
                "{}",
                selector.name().to_string_lossy()
            );
        }
    }

    define_class!(
        /// A class to give the panel control methods to, in place of GPUI's window class.
        #[unsafe(super(NSObject))]
        #[name = "TomakastQuickLookTestWindow"]
        struct TestWindow;
    );

    #[test]
    fn a_patched_class_answers_the_panel_and_only_its_launcher_window_accepts() {
        let class = TestWindow::class();
        patch_class(class);
        patch_class(class);
        let window: Retained<TestWindow> = unsafe { msg_send![TestWindow::alloc(), init] };
        for selector in [
            sel!(acceptsPreviewPanelControl:),
            sel!(beginPreviewPanelControl:),
            sel!(endPreviewPanelControl:),
        ] {
            let answers: bool = unsafe { msg_send![&*window, respondsToSelector: selector] };
            assert!(answers, "{}", selector.name().to_string_lossy());
        }
        // No launcher window is registered: this window is not it.
        let accepts: Bool = unsafe {
            msg_send![&*window, acceptsPreviewPanelControl: std::ptr::null_mut::<AnyObject>()]
        };
        assert!(!accepts.as_bool());
        // A nil panel is left alone.
        unsafe {
            let _: () =
                msg_send![&*window, beginPreviewPanelControl: std::ptr::null_mut::<AnyObject>()];
        }
    }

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

    #[test]
    fn the_panels_keys_that_are_the_launchers() {
        const SHIFT: usize = 1 << 17;
        const OPTION: usize = 1 << 19;
        // Arrows carry the function and numeric pad flags.
        const ARROW_FLAGS: usize = (1 << 23) | (1 << 21);
        for code in [123, 124, 125, 126] {
            assert!(
                is_launcher_key(code, "\u{f700}", ARROW_FLAGS),
                "arrow {code}"
            );
            assert!(
                !is_launcher_key(code, "\u{f700}", ARROW_FLAGS | SHIFT),
                "shift-arrow {code}"
            );
        }
        for code in [KEY_SPACE, KEY_ESCAPE, KEY_RETURN, KEY_ENTER] {
            assert!(is_launcher_key(code, "", 0), "{code}");
            assert!(!is_launcher_key(code, "", COMMAND), "cmd {code}");
        }
        // Y on QWERTY (key 16), and on Dvorak, where the key typing y is T's (key 17).
        assert!(is_launcher_key(16, "y", COMMAND));
        assert!(is_launcher_key(17, "y", COMMAND));
        assert!(
            !is_launcher_key(16, "f", COMMAND),
            "Dvorak's key 16 types f"
        );
        assert!(!is_launcher_key(16, "y", 0), "a typed y");
        assert!(!is_launcher_key(16, "y", COMMAND | OPTION));
        // Cmd+C copies in the panel.
        assert!(!is_launcher_key(8, "c", COMMAND));
    }
}
