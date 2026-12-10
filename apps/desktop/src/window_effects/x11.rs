//! KDE's X11 blur property. Adapted from Serein (MIT/Apache-2.0); see THIRD_PARTY_NOTICES.md.
#![allow(unsafe_code)]

use raw_window_handle::{XlibDisplayHandle, XlibWindowHandle};
use x11_dl::xlib;
use std::ffi::c_ulong;

pub(super) struct Blur {
    display: *mut std::ffi::c_void,
    window: c_ulong,
    applied: bool,
}

impl Blur {
    pub(super) fn new(display: XlibDisplayHandle, window: XlibWindowHandle) -> Option<Self> {
        let display = display.display?.as_ptr().cast();
        Some(Self { display, window: window.window, applied: false })
    }

    pub(super) fn set_enabled(&mut self, enabled: bool) {
        if enabled == self.applied {
            return;
        }
        let Ok(xlib) = xlib::Xlib::open() else { return };
        // SAFETY: both handles belong to the live winit window. Xlib manages
        // its connection locking; the property contains no pointers.
        unsafe {
            let atom = (xlib.XInternAtom)(self.display.cast(), c"_KDE_NET_WM_BLUR_BEHIND_REGION".as_ptr(), 0);
            if atom == 0 {
                return;
            }
            if enabled {
                // An empty CARDINAL region requests blur behind the whole window.
                (xlib.XChangeProperty)(
                    self.display.cast(),
                    self.window,
                    atom,
                    xlib::XA_CARDINAL,
                    32,
                    xlib::PropModeReplace,
                    std::ptr::null(),
                    0,
                );
            } else {
                (xlib.XDeleteProperty)(self.display.cast(), self.window, atom);
            }
            (xlib.XFlush)(self.display.cast());
        }
        self.applied = enabled;
    }
}
