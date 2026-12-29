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

/// Copy UTF-8 text into the Windows clipboard (`CF_UNICODETEXT`).
pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows_sys::Win32::System::Memory::{
            GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
        };

        const CF_UNICODETEXT: u32 = 13;
        let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes_len = utf16.len() * std::mem::size_of::<u16>();

        // SAFETY: Standard Win32 clipboard sequence with null-terminated UTF-16 buffer in GMEM_MOVEABLE memory.
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return Err("Failed to open Windows clipboard".to_string());
            }
            EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes_len);
            if hmem.is_null() {
                CloseClipboard();
                return Err("Failed to allocate clipboard memory".to_string());
            }
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("Failed to lock clipboard memory".to_string());
            }
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("Failed to set clipboard data".to_string());
            }
            CloseClipboard();
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err("Unsupported platform".to_string())
    }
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
