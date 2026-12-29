use std::path::Path;
use std::process::Command;

/// Open an HTTPS URL in the user's default Windows browser.
pub fn open_external_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Only https:// URLs can be opened".to_string());
    }
    #[cfg(windows)]
    {
        // Use cmd /c start with empty title so & and % characters are handled safely by rundll32/ShellExecute.
        Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| format!("Failed to launch browser: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err("Unsupported platform".to_string())
    }
}

/// Open a local folder in Windows Explorer.
pub fn open_folder_in_explorer(path: &Path) -> Result<(), String> {
    let target = if path.is_file() {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    #[cfg(windows)]
    {
        Command::new("explorer.exe")
            .arg(target)
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = target;
        Err("Unsupported platform".to_string())
    }
}

/// Send an optional count-only Windows desktop toast via `rune-notify` (never includes names/notes).
pub fn send_dodge_match_toast(flagged_count: usize) {
    if flagged_count == 0 {
        return;
    }
    let body = if flagged_count == 1 {
        "1 flagged player in this match".to_string()
    } else {
        format!("{flagged_count} flagged players in this match")
    };
    let notif = rune_notify::Notification::new("spot-dodge-match", "Spot").body(&body);
    let _ = rune_notify::post(&notif);
}

/// Acquire a Windows single-instance named mutex. Returns `false` if another instance is active.
pub fn acquire_single_instance_guard() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let name: Vec<u16> = "Local\\SpotValorantCompanionSingleInstance\0"
            .encode_utf16()
            .collect();
        // SAFETY: Null-terminated UTF-16 string passed to Win32 CreateMutexW; handle is intentionally
        // kept open for the process lifetime so the OS releases it cleanly on exit.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return true;
        }
        let err = unsafe { GetLastError() };
        err != ERROR_ALREADY_EXISTS
    }
    #[cfg(not(windows))]
    {
        true
    }
}
