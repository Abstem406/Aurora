//! Native window background blur, requested from the compositor.
//!
//! Adapted from Serein (https://github.com/ViceVerse-cz/Serein), MIT/Apache-2.0.
//! The app does not blur its own framebuffer: on Wayland it asks the compositor
//! for `ext_background_effect_v1` on the window surface, on KDE/X11 it sets
//! `_KDE_NET_WM_BLUR_BEHIND_REGION`. This is the same compositor-side effect
//! that niri/KWin/Hyprland apply to translucent windows, so it does not need a
//! per-application window rule.

use eframe::Frame;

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
