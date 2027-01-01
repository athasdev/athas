//! Liquid Glass: the system's own material (`NSGlassEffectView`, macOS 26) under a part of a
//! window. GPUI draws the window in one layer, so the glass is a view behind that layer, and it
//! shows wherever the layer is left clear: a surface lays one down by measuring itself and
//! painting everything around it, not itself.
//!
//! As the guidelines have it, glass belongs to navigation and controls that float over content,
//! never to the content.

use gpui::{App, Bounds, Global, Pixels, Window};

#[derive(Default)]
struct Enabled;

impl Global for Enabled {}

/// Says this app opens real windows, which can hold a native view. The headless windows of
/// snapshots and tests cannot.
pub fn enable(cx: &mut App) {
    cx.set_global(Enabled);
}

/// Whether a surface can be made of Liquid Glass now: glass is on, and the system has it.
pub fn available(cx: &App) -> bool {
    cx.has_global::<Enabled>() && theme::glass(cx) && class_exists()
}

#[cfg(target_os = "macos")]
fn class_exists() -> bool {
    objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some()
}

#[cfg(not(target_os = "macos"))]
fn class_exists() -> bool {
    false
}

/// Where a piece of glass lies in its window, and how it looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pane {
    pub bounds: Bounds<Pixels>,
    pub radius: Pixels,
    pub dark: bool,
}

/// One piece of glass, kept by the view that shows it.
#[derive(Default)]
pub struct NativeGlass {
    pane: Option<Pane>,
    #[cfg(target_os = "macos")]
    view: Option<objc2::rc::Retained<objc2::runtime::AnyObject>>,
}

impl NativeGlass {
    /// Whether laying `pane` down would change anything.
    pub fn is_at(&self, pane: Option<Pane>) -> bool {
        self.pane == pane
    }

    /// Lays the glass at `pane`, or takes it up.
    pub fn lay(&mut self, pane: Option<Pane>, window: &Window) {
        if self.pane == pane {
            return;
        }
        self.pane = pane;
        #[cfg(target_os = "macos")]
        self.lay_view(window);
        #[cfg(not(target_os = "macos"))]
        let _ = window;
    }

    #[cfg(target_os = "macos")]
    fn lay_view(&mut self, window: &Window) {
        use objc2::{msg_send, rc::Retained, runtime::AnyObject};
        use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let Some(pane) = self.pane else {
            if let Some(view) = self.view.take() {
                // SAFETY: `view` is a live NSView and this is the main thread, where GPUI draws.
                unsafe { msg_send![&*view, removeFromSuperview] }
            }
            return;
        };
        let Ok(RawWindowHandle::AppKit(handle)) = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) else { return };
        let layer = handle.ns_view.as_ptr() as *mut AnyObject;
        // SAFETY: `layer` is the window's own GPUI view and outlives this call, every message is
        // one its receiver's class declares, and this is the main thread, where GPUI draws.
        unsafe {
            let parent: *mut AnyObject = msg_send![layer, superview];
            if parent.is_null() {
                return;
            }
            let size: NSRect = msg_send![parent, bounds];
            let flipped: bool = msg_send![parent, isFlipped];
            let (x, top) = (f64::from(pane.bounds.left()), f64::from(pane.bounds.top()));
            let (width, height) = (f64::from(pane.bounds.size.width), f64::from(pane.bounds.size.height));
            let y = if flipped { top } else { size.size.height - top - height };
            let frame = NSRect::new(NSPoint::new(x, y), NSSize::new(width, height));
            let view = match &self.view {
                Some(view) => view.clone(),
                None => {
                    let Some(class) = objc2::runtime::AnyClass::get(c"NSGlassEffectView") else { return };
                    let view: Option<Retained<AnyObject>> = msg_send![class, new];
                    let Some(view) = view else { return };
                    // Grows with the window between two frames: NSViewHeightSizable | NSViewMaxXMargin.
                    let _: () = msg_send![&*view, setAutoresizingMask: 20usize];
                    // NSWindowBelow
                    let _: () = msg_send![parent, addSubview: &*view, positioned: -1isize, relativeTo: layer];
                    self.view = Some(view.clone());
                    view
                }
            };
            let _: () = msg_send![&*view, setFrame: frame];
            let _: () = msg_send![&*view, setCornerRadius: f64::from(pane.radius)];
            // The glass follows the app's theme, which need not be the system's.
            let name = NSString::from_str(if pane.dark { "NSAppearanceNameDarkAqua" } else { "NSAppearanceNameAqua" });
            let appearance: *mut AnyObject = msg_send![objc2::class!(NSAppearance), appearanceNamed: &*name];
            let _: () = msg_send![&*view, setAppearance: appearance];
        }
    }
}
