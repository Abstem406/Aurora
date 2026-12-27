//! Native window background blur, requested from the compositor.
//!
//! The app does not blur its own framebuffer: on Wayland it asks the compositor
//! for `ext_background_effect_v1` on the window surface, on KDE/X11 it sets
//! `_KDE_NET_WM_BLUR_BEHIND_REGION`. This is the same compositor-side effect
//! that niri/KWin/Hyprland apply to translucent windows, so it does not need a
//! per-application window rule.

use eframe::Frame;

#[cfg(target_os = "linux")]
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
#[cfg(target_os = "linux")]
use std::cell::RefCell;
#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
fn raw_window_ptr(handle: raw_window_handle::RawWindowHandle) -> usize {
    use raw_window_handle::RawWindowHandle as R;
    match handle {
        R::Wayland(w) => w.surface.as_ptr() as usize,
        R::Xlib(w) => w.window as usize,
        R::Xcb(w) => w.window.get() as usize,
        _ => 0,
    }
}

#[cfg(target_os = "windows")]
fn raw_window_ptr(handle: raw_window_handle::RawWindowHandle) -> usize {
    use raw_window_handle::RawWindowHandle as R;
    match handle {
        R::Win32(w) => w.hwnd.get() as usize,
        _ => 0,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn raw_window_ptr(_handle: raw_window_handle::RawWindowHandle) -> usize {
    0
}

fn frame_window_ptr(frame: &Frame) -> usize {
    use raw_window_handle::HasWindowHandle;
    frame.window_handle().map(|h| raw_window_ptr(h.as_raw())).unwrap_or(0)
}

pub struct Blur {
    #[cfg(target_os = "linux")]
    wayland: Option<wayland::Blur>,
    #[cfg(target_os = "linux")]
    x11: Option<x11::Blur>,
    initialized: bool,
    /// The window/surface this instance is attached to; a new pointer means
    /// the window was recreated (eframe detaches the Wayland root window when
    /// hiding to the tray).
    window_ptr: usize,
}

impl Blur {
    /// Create on the UI thread, before the first rendered frame.
    ///
    /// Only Linux implements this: Windows stays fully opaque and unblurred,
    /// so the untested DWM backdrop is not shipped there.
    pub fn new(frame: &Frame) -> Self {
        #[cfg(not(target_os = "linux"))]
        let _ = frame;
        let mut blur = Self {
            #[cfg(target_os = "linux")]
            wayland: None,
            #[cfg(target_os = "linux")]
            x11: None,
            initialized: false,
            window_ptr: frame_window_ptr(frame),
        };
        #[cfg(target_os = "linux")]
        {
            use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
            if let (Ok(display), Ok(window)) = (frame.display_handle(), frame.window_handle()) {
                match (display.as_raw(), window.as_raw()) {
                    (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(window)) => {
                        blur.wayland = wayland::Blur::new(display, window);
                    }
                    (RawDisplayHandle::Xlib(display), RawWindowHandle::Xlib(window)) => {
                        blur.x11 = x11::Blur::new(display, window);
                    }
                    _ => {}
                }
            }
        }
        blur.initialized = true;
        blur
    }

    /// Whether this blur still belongs to the frame's current window/surface.
    /// False when the window was hidden (Wayland root detached) or recreated.
    pub fn matches(&self, frame: &Frame) -> bool {
        if self.window_ptr == 0 {
            return true;
        }
        frame_window_ptr(frame) == self.window_ptr
    }

    /// Forget the compositor objects without sending destroy requests. Use
    /// when the window/surface they belong to is already gone (Wayland root
    /// window detached when hiding to the tray).
    pub fn release(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(wayland) = &mut self.wayland {
            wayland.release();
        }
        self.initialized = false;
    }

    /// Build a blur for a raw native window (child viewport windows).
    #[cfg(target_os = "linux")]
    fn from_raw(display: RawDisplayHandle, window: RawWindowHandle) -> Option<Self> {
        use raw_window_handle::RawWindowHandle as R;
        let mut blur = Self { wayland: None, x11: None, initialized: false, window_ptr: 0 };
        match (display, window) {
            (RawDisplayHandle::Wayland(display), R::Wayland(window)) => {
                blur.wayland = wayland::Blur::new(display, window);
            }
            (RawDisplayHandle::Xlib(display), R::Xlib(window)) => {
                blur.x11 = x11::Blur::new(display, window);
            }
            _ => return None,
        }
        blur.initialized = true;
        Some(blur)
    }

    /// Enable or disable the compositor blur for the window. Cheap to call
    /// every frame; no-op when the compositor has no background-effect support
    /// or on platforms without a backend.
    pub fn set_enabled(&mut self, enabled: bool) {
        if !self.initialized {
            return;
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(wayland) = &mut self.wayland {
                wayland.set_enabled(enabled);
            } else if let Some(x11) = &mut self.x11 {
                x11.set_enabled(enabled);
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = enabled;
    }
}


// ---------------------------------------------------------------------------
// Child windows (game Properties, Friends & Chat, overlay): eframe creates
// each egui viewport as its own native window, so the compositor blur must be
// requested on that window's surface too. The hook reports raw window handles
// as those windows come and go.
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
thread_local! {
    static VIEWPORT_BLURS: RefCell<HashMap<egui::ViewportId, Blur>> = RefCell::new(HashMap::new());
}

#[cfg(target_os = "linux")]
static VIEWPORT_BLUR_ENABLED: AtomicBool = AtomicBool::new(false);

/// Install the eframe hook that attaches compositor blur to child windows.
/// Call once on the UI thread before starting the event loop.
#[cfg(target_os = "linux")]
pub fn install_viewport_blur_hook() {
    eframe::set_viewport_window_hook(|id, handles| {
        VIEWPORT_BLURS.with(|blurs| {
            let mut blurs = blurs.borrow_mut();
            if let Some(mut old) = blurs.remove(&id) {
                old.release();
            }
            if let Some((display, window)) = handles
                && let Some(mut blur) = Blur::from_raw(display, window)
            {
                blur.set_enabled(VIEWPORT_BLUR_ENABLED.load(Ordering::Relaxed));
                blurs.insert(id, blur);
            }
        });
    });
}

/// Update the blur state of every open child window (same setting as the main
/// window: "Window background blur" and not hidden/maximized rules).
pub fn set_viewports_enabled(enabled: bool) {
    #[cfg(target_os = "linux")]
    {
        VIEWPORT_BLUR_ENABLED.store(enabled, Ordering::Relaxed);
        VIEWPORT_BLURS.with(|blurs| {
            for blur in blurs.borrow_mut().values_mut() {
                blur.set_enabled(enabled);
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = enabled;
}
