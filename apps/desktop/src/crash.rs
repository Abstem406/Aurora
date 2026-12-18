//! Fatal error reporting: show a native dialog with the error and where the
//! event log lives, so an unexpected exit never leaves the player guessing.
//!
//! Uncaught panics go through [`install_panic_hook`]; errors returned by the
//! event loop go through [`report_fatal`]. A small marker file detects runs
//! that ended without reaching the end of `main` (killed, compositor
//! connection lost…), and the next start shows the previous log's location.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static DIALOG_SHOWN: AtomicBool = AtomicBool::new(false);

/// The event log written by `init_logging` (`aurora.log` in the settings
/// folder; the previous run is kept as `aurora.old.log`).
pub fn log_file() -> PathBuf {
    client::store::config_dir().join("aurora.log")
}

fn old_log_file() -> PathBuf {
    client::store::config_dir().join("aurora.old.log")
}

fn running_marker() -> PathBuf {
    client::store::config_dir().join("aurora.running")
}

fn append_log(text: &str) {
    let path = log_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{text}");
        let _ = file.flush();
    }
}

/// Remember that this process is running; removed on a clean exit.
pub fn mark_running() {
    let path = running_marker();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, format!("{}\n", std::process::id()));
}

/// Clean exit (normal quit, tray menu Exit, …): forget the running marker.
pub fn mark_clean_exit() {
    let _ = std::fs::remove_file(running_marker());
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        false
    }
}

/// If the previous run left its marker behind (it crashed, was killed or lost
/// its compositor connection), tell the user and point at its log.
pub fn report_previous_crash() {
    let marker = running_marker();
    let Ok(meta) = std::fs::symlink_metadata(&marker) else { return };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        let _ = std::fs::remove_file(&marker);
        return;
    }
    let pid = std::fs::read_to_string(&marker).ok().and_then(|s| s.trim().parse::<u32>().ok());
    if pid.is_some_and(|pid| pid != std::process::id() && pid_alive(pid)) {
        // Another copy is still running; nothing to report.
        return;
    }
    let _ = std::fs::remove_file(&marker);
    let old = old_log_file();
    let previous = if old.is_file() { old.display().to_string() } else { "(no previous log)".into() };
    let current = log_file();
    append_log("previous run did not exit cleanly");
    let title = i18n::tr("Aurora — error");
    let text = format!(
        "{}\n\n{}\n{}\n\n{}\n{}\n\n{}",
        i18n::tr("The previous session ended unexpectedly."),
        i18n::tr("Previous event log:"),
        previous,
        i18n::tr("Current event log:"),
        current.display(),
        i18n::tr("Attach the previous log file if you ask for help."),
    );
    eprintln!("{title}: {text}");
    if !DIALOG_SHOWN.swap(true, Ordering::SeqCst) {
        show_dialog(title, &text);
    }
}

/// Report a fatal error from the event loop and show it to the user.
pub fn report_fatal(summary: &str) {
    let log = log_file();
    append_log(&format!("\n=== FATAL ERROR ===\n{summary}\n"));
    eprintln!("Aurora failed: {summary}\nLog: {}", log.display());
    if DIALOG_SHOWN.swap(true, Ordering::SeqCst) {
        return;
    }
    let title = i18n::tr("Aurora — error");
    let text = format!(
        "{}\n\n{}\n\n{}\n{}\n\n{}",
        i18n::tr("Aurora closed because of an unexpected error."),
        summary,
        i18n::tr("Event log:"),
        log.display(),
        i18n::tr("Attach this log file if you ask for help."),
    );
    show_dialog(title, &text);
}

/// Catch panics anywhere in the app: write the message, location and a
/// backtrace to the log, then show the error dialog with the log's path.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic".to_string()
        };
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let log = log_file();
        append_log(&format!("\n=== PANIC ===\n{payload}\n{location}\n{backtrace}"));
        eprintln!("Aurora panicked: {payload} ({location})\nLog: {}", log.display());
        if !DIALOG_SHOWN.swap(true, Ordering::SeqCst) {
            let title = i18n::tr("Aurora — error");
            let text = format!(
                "{}\n\n{payload}\n{location}\n\n{}\n{}\n\n{}",
                i18n::tr("Aurora closed because of an unexpected error."),
                i18n::tr("Event log:"),
                log.display(),
                i18n::tr("Attach this log file if you ask for help."),
            );
            show_dialog(title, &text);
        }
        previous(info);
    }));
}

/// Show a blocking native error dialog, without needing Aurora's own window.
fn show_dialog(title: &str, text: &str) {
    // Linux: desktop helpers first (they work even when our GL/Wayland window
    // is gone); then the cross-platform dialog.
    #[cfg(target_os = "linux")]
    {
        let attempts: [(&str, Vec<&str>); 3] = [
            ("zenity", vec!["--error", "--no-markup", "--title", title, "--text", text]),
            ("kdialog", vec!["--title", title, "--error", text]),
            ("xmessage", vec!["-center", "-title", title, text]),
        ];
        for (program, args) in attempts {
            match std::process::Command::new(program).args(&args).status() {
                Ok(status) if status.success() => return,
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => continue,
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (title_w, text_w) = (wide(title), wide(text));
        // SAFETY: both buffers are NUL-terminated and live for the call.
        unsafe {
            MessageBoxW(std::ptr::null_mut(), text_w.as_ptr(), title_w.as_ptr(), MB_OK | MB_ICONERROR);
        }
        return;
    }
    #[allow(unreachable_code)]
    let _ = std::panic::catch_unwind(|| {
        let _ = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_buttons(rfd::MessageButtons::Ok)
            .set_title(title)
            .set_description(text)
            .show();
    });
}

/// Ask a yes/no question with a native dialog (same helpers as the error
/// dialog), for choices that must not depend on Aurora's own window — like
/// confirming "Exit Aurora" from the tray while it is hidden.
pub fn confirm(title: &str, text: &str, yes: &str, no: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        let attempts: Vec<(&str, Vec<String>)> = vec![
            ("zenity", vec!["--question", "--no-markup", "--title", title, "--text", text, "--ok-label", yes, "--cancel-label", no].into_iter().map(String::from).collect()),
            ("kdialog", vec!["--title", title, "--yesno", text, "--yes-label", yes, "--no-label", no].into_iter().map(String::from).collect()),
            ("xmessage", vec!["-center".to_string(), "-title".to_string(), title.to_string(), "-buttons".to_string(), format!("{yes}:0,{no}:1"), text.to_string()]),
        ];
        for (program, args) in attempts {
            match std::process::Command::new(program).args(&args).status() {
                Ok(status) => return status.success(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => continue,
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONQUESTION, MB_YESNO, MessageBoxW, IDYES};
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (title_w, text_w) = (wide(title), wide(text));
        // SAFETY: both buffers are NUL-terminated and live for the call.
        let answer = unsafe { MessageBoxW(std::ptr::null_mut(), text_w.as_ptr(), title_w.as_ptr(), MB_YESNO | MB_ICONQUESTION) };
        return answer == IDYES;
    }
    #[allow(unreachable_code)]
    std::panic::catch_unwind(|| {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Info)
            .set_buttons(rfd::MessageButtons::YesNo)
            .set_title(title)
            .set_description(text)
            .show()
            == rfd::MessageDialogResult::Yes
    })
    .unwrap_or(false)
}
