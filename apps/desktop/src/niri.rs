//! Minimal niri IPC helper: the focused window's process, for the fallback
//! in-game overlay.
//!
//! niri doesn't implement X11's `_NET_ACTIVE_WINDOW`, so the X11 probe can't
//! tell when the game is in front and the fallback Shift+Tab grab would never
//! be registered. niri's own IPC knows the focused window.

/// True in a niri session with its IPC socket available.
#[cfg(target_os = "linux")]
pub fn is_available() -> bool {
    std::env::var_os("NIRI_SOCKET").is_some_and(|s| !s.is_empty())
}

/// The process id of the focused window, as niri reports it.
#[cfg(target_os = "linux")]
pub fn focused_pid() -> Option<u32> {
    // The overlay polls this every 400 ms; niri's CLI is cheap but spawning it
    // that often is wasteful, and a one-second lag only delays the fallback
    // hotkey a little.
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Option<u32>)>> = std::sync::Mutex::new(None);
    if let Ok(cache) = CACHE.lock()
        && let Some((at, pid)) = *cache
        && at.elapsed() < std::time::Duration::from_secs(1)
    {
        return pid;
    }
    // The compositor ships this CLI; asking it avoids reimplementing the IPC
    // framing. Runs on a blocking worker (see `overlay::foreground_probe`).
    let pid = (|| {
        let out = std::process::Command::new("niri").args(["msg", "--json", "focused-window"]).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let value: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        value.get("pid").and_then(|pid| pid.as_u64()).and_then(|pid| u32::try_from(pid).ok())
    })();
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((std::time::Instant::now(), pid));
    }
    pid
}
