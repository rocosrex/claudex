//! What GPUI does not offer for windows on the Mac.

use gpui::prelude::*;
use gpui::{Div, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, TitlebarOptions, Window, WindowOptions, point, px};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSFloatingWindowLevel, NSNormalWindowLevel, NSView, NSWindow};
use objc2_foundation::NSString;
use std::cell::Cell;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Of the top row, which takes the place of the title bar.
pub const TITLE_BAR: Pixels = px(38.);
/// Of the buttons that close, minimize and zoom the window; in the middle of
/// the row
const BUTTONS: Point<Pixels> = point(px(13.), px(12.));
/// What they need, with some room beside them
const BUTTONS_WIDTH: Pixels = px(78.);

/// A window without a title bar of its own: what is drawn reaches the top.
pub fn without_title_bar() -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions { title: Some("Claudex Terminal".into()), appears_transparent: true, traffic_light_position: Some(BUTTONS) }),
        app_owns_titlebar_drag: true,
        ..Default::default()
    }
}

/// To be left free at the left of the top row. In full screen the buttons are
/// hidden.
pub fn buttons_width(window: &Window) -> Pixels {
    if window.is_fullscreen() { px(0.) } else { BUTTONS_WIDTH }
}

thread_local! {
    /// The button was pressed on a `title_area`, and the mouse not moved yet
    static PRESSED: Cell<bool> = const { Cell::new(false) };
}

/// Can be used like a title bar: drag it to move the window, double-click it to
/// zoom. For places where nothing else can be clicked.
pub fn title_area(area: Div) -> Div {
    area.on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, _| {
        PRESSED.set(event.click_count == 1);
        if event.click_count == 2 {
            window.titlebar_double_click();
        }
    })
    .on_mouse_move(|event: &MouseMoveEvent, window, _| {
        // The system takes over the drag, with its end
        if PRESSED.take() && event.pressed_button == Some(MouseButton::Left) {
            window.start_window_move();
        }
    })
}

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

/// A number on the icon in the Dock; none for 0.
pub fn set_badge(count: usize) {
    // Tests run beside the main thread
    if let Some(main) = MainThreadMarker::new() {
        let text = (count > 0).then(|| NSString::from_str(&count.to_string()));
        NSApplication::sharedApplication(main).dockTile().setBadgeLabel(text.as_deref());
    }
}
