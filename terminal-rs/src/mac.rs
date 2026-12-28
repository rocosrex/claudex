//! What GPUI does not offer for windows on the Mac.

use gpui::Window;
use objc2_app_kit::{NSFloatingWindowLevel, NSNormalWindowLevel, NSView, NSWindow};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// None in tests, where windows are not real.
fn native(window: &Window) -> Option<objc2::rc::Retained<NSWindow>> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
    // SAFETY: GPUI hands out its own view, which lives as long as `window`, and
    // a `Window` is only ever used on the main thread
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

/// Above the windows of other apps.
pub fn set_on_top(window: &Window, on_top: bool) {
    if let Some(window) = native(window) {
        window.setLevel(if on_top { NSFloatingWindowLevel } else { NSNormalWindowLevel });
    }
}

/// Moves the window so that it does not reach past the right edge of its
/// screen. The window tells GPUI at once, so the result must be called while
/// GPUI is not busy: from a task, outside of any update.
pub fn keep_on_screen(window: &Window) -> impl FnOnce() + 'static {
    let window = native(window);
    move || {
        let Some(window) = window else { return };
        let Some(screen) = window.screen().map(|s| s.visibleFrame()) else { return };
        let mut frame = window.frame();
        frame.size.width = frame.size.width.min(screen.size.width);
        let last = screen.origin.x + screen.size.width - frame.size.width;
        if frame.origin.x > last {
            frame.origin.x = last;
            window.setFrame_display(frame, true);
        }
    }
}
