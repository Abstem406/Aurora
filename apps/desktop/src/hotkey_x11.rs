//! Shift+Tab on X11 / XWayland, ignoring CapsLock, NumLock and ScrollLock.
//!
//! `global-hotkey` grabs Shift+Tab with the Shift modifier only. X11 matches
//! passive grabs against the *full* modifier state, so with NumLock on (very
//! common) the grab silently never fires. This grabs every lock combination
//! and watches its own connection, which is also what makes the window
//! fallback overlay work on Wayland compositors that run X11 games through
//! XWayland (niri does).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{ConnectionExt, GrabMode, ModMask, Window};

/// The X11 Tab keycode (0xff09), whatever the layout calls it.
fn tab_keycode(conn: &impl Connection) -> Option<u8> {
    let setup = conn.setup();
    let min = setup.min_keycode;
    let count = setup.max_keycode.saturating_sub(min).saturating_add(1);
    let reply = conn.get_keyboard_mapping(min, count).ok()?.reply().ok()?;
    let per = usize::from(reply.keysyms_per_keycode).max(1);
    reply
        .keysyms
        .chunks(per)
        .position(|keys| keys.iter().any(|&k| k == 0xff09))
        .and_then(|i| u8::try_from(i).ok())
        .map(|i| min.saturating_add(i))
}

pub struct Grabber {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Grabber {
    /// Grab Shift+Tab on `root` and report presses through `pressed`.
    pub fn start(pressed: Arc<AtomicBool>, ctx: egui::Context) -> Option<Self> {
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root: Window = conn.setup().roots.get(screen)?.root;
        let keycode = tab_keycode(&conn)?;
        let locks: [u16; 4] = [
            0,
            u16::from(ModMask::LOCK),
            u16::from(ModMask::M2),
            u16::from(ModMask::LOCK) | u16::from(ModMask::M2),
        ];
        for lock in locks {
            for extra in [0, u16::from(ModMask::M5)] {
                let mask = ModMask::from(u16::from(ModMask::SHIFT) | lock | extra);
                conn.grab_key(false, root, mask, keycode, GrabMode::ASYNC, GrabMode::ASYNC).ok()?;
            }
        }
        conn.flush().ok()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                match conn.poll_for_event() {
                    Ok(Some(Event::KeyPress(event))) if event.detail == keycode => {
                        pressed.store(true, Ordering::Relaxed);
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });
        Some(Self { stop, thread: Some(thread) })
    }
}

impl Drop for Grabber {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
