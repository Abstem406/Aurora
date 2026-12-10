//! Native window background blur, requested from the compositor.
//!
//! Adapted from Serein (https://github.com/ViceVerse-cz/Serein), MIT/Apache-2.0;
//! see THIRD_PARTY_NOTICES.md.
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

pub struct Blur {
    #[cfg(target_os = "linux")]
    wayland: Option<wayland::Blur>,
    #[cfg(target_os = "linux")]
    x11: Option<x11::Blur>,
    initialized: bool,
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
