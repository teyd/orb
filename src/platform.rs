use std::path::Path;
use std::process::Command;

/// Open an HTTPS URL in the user's default Windows browser using native `ShellExecuteExW`
/// (zero intermediate `rundll32.exe` processes, zero console flashes).
pub fn open_external_url(url: &str) -> Result<(), String> {
    if crate::runtime::is_offline() {
        return Err("External links are disabled in offline scenes.".into());
    }
    if !url.starts_with("https://") {
        return Err("Only https:// URLs can be opened".to_string());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::{SHELLEXECUTEINFOW, ShellExecuteExW};
        const SW_SHOWNORMAL: i32 = 1;
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let target: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.lpVerb = op.as_ptr();
        info.lpFile = target.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        // SAFETY: Valid zero-initialized SHELLEXECUTEINFOW with null-terminated UTF-16 verb and URL.
        let ok = unsafe { ShellExecuteExW(&mut info) };
        if ok == 0 {
            return Err("Failed to launch default browser".to_string());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err("Unsupported platform".to_string())
    }
}

/// Open a batch of validated `https://` URLs on a background thread with staggered pacing
/// (450 ms after the first tab so a cold browser initializes cleanly, then 160 ms between tabs).
pub fn open_external_urls_batch(urls: Vec<String>) -> Result<usize, String> {
    if crate::runtime::is_offline() {
        return Err("External links are disabled in offline scenes.".into());
    }
    let valid: Vec<String> = urls
        .into_iter()
        .filter(|u| u.starts_with("https://"))
        .collect();
    if valid.is_empty() {
        return Err("No eligible profile URLs to open".to_string());
    }
    let count = valid.len();
    std::thread::Builder::new()
        .name("orb-open-urls".to_string())
        .spawn(move || {
            for (idx, url) in valid.into_iter().enumerate() {
                let _ = open_external_url(&url);
                let delay_ms = if idx == 0 { 450 } else { 160 };
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
        })
        .map_err(|e| format!("Failed to start browser batch opener: {e}"))?;
    Ok(count)
}

/// Open a local folder in Windows Explorer.
pub fn open_folder_in_explorer(path: &Path) -> Result<(), String> {
    if crate::runtime::is_offline() {
        return Err("Explorer is disabled in offline scenes.".into());
    }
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

fn ensure_notifications_registered() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        let _ = rune_notify::register(&rune_notify::Identity::new("Orb.App", "Orb"));
    });
}

/// Send an optional count-only Windows desktop toast via `rune-notify` (never includes names/notes).
/// Lazily registers Windows notification identity on first toast to avoid loading WinRT/Shell COM DLLs on launch.
pub fn send_dodge_match_toast(flagged_count: usize) {
    if flagged_count == 0 || crate::runtime::isolated() {
        return;
    }
    ensure_notifications_registered();
    let body = if flagged_count == 1 {
        "1 flagged player in this match".to_string()
    } else {
        format!("{flagged_count} flagged players in this match")
    };
    let notif = rune_notify::Notification::new("orb-dodge-match", "Orb").body(&body);
    let _ = rune_notify::post(&notif);
}

/// Send a Windows desktop toast when Agent Select begins.
pub fn send_match_found_toast() {
    if crate::runtime::isolated() {
        return;
    }
    ensure_notifications_registered();
    let notif = rune_notify::Notification::new("orb-match-found", "Match found")
        .body("Agent Select has started.");
    let _ = rune_notify::post(&notif);
}

/// Copy UTF-8 text into the Windows clipboard (`CF_UNICODETEXT`).
pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    if crate::runtime::is_offline() {
        // Simulate feedback during scripted clicks without changing the user's clipboard.
        return Ok(());
    }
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
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes_len);
            if hmem.is_null() {
                return Err("Failed to allocate clipboard memory".to_string());
            }
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                GlobalFree(hmem);
                return Err("Failed to lock clipboard memory".to_string());
            }
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
            GlobalUnlock(hmem);
            // The UI thread owns the active window. Prepare data before clearing the clipboard.
            let owner = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow();
            if owner.is_null() || OpenClipboard(owner) == 0 {
                GlobalFree(hmem);
                return Err("Couldn't open the clipboard. Try again.".to_string());
            }
            if EmptyClipboard() == 0 || SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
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

/// Resolve `RiotClientServices.exe` from `%PROGRAMDATA%\Riot Games\RiotClientInstalls.json`.
pub fn resolve_riot_client_exe() -> std::path::PathBuf {
    let prog_data = std::env::var_os("PROGRAMDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
    let installs_path = prog_data.join("Riot Games").join("RiotClientInstalls.json");
    if let Ok(raw) = std::fs::read_to_string(&installs_path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
    {
        for key in ["rc_live", "rc_default"] {
            if let Some(p) = val.get(key).and_then(|v| v.as_str()) {
                let pb = std::path::PathBuf::from(p);
                if pb.exists() {
                    return pb;
                }
            }
        }
    }
    std::path::PathBuf::from(r"C:\Riot Games\Riot Client\RiotClientServices.exe")
}

/// Launch `RiotClientServices.exe` visibly as a normal Windows GUI app (matching `Riot Client.lnk`).
pub fn launch_riot_client() -> Result<(), String> {
    if crate::runtime::isolated() {
        return Err("Launching Riot Client is disabled in Orb Dev read-only mode.".to_string());
    }
    let exe = resolve_riot_client_exe();
    let mut cmd = Command::new(&exe);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
        // Never pass CREATE_NO_WINDOW to RiotClientServices.exe — it is a GUI app and
        // suppressing window creation causes it to fall back to headless AppBackground mode.
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn()
        .map_err(|e| format!("Failed to launch Riot Client ({}): {e}", exe.display()))?;
    Ok(())
}

/// Configure Windows sign-in autostart via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    if crate::runtime::isolated() {
        return Err("Windows autostart is disabled in Orb Dev.".to_string());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
            RegOpenKeyExW, RegSetValueExW,
        };

        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
            .encode_utf16()
            .collect();
        let value_name: Vec<u16> = "Orb\0".encode_utf16().collect();
        let mut hkey: HKEY = std::ptr::null_mut();

        // SAFETY: Null-terminated UTF-16 registry key and value names; hkey closed before return.
        unsafe {
            let status = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            );
            if status != ERROR_SUCCESS {
                return Err(format!("Failed to open Run registry key (code {status})"));
            }
            let res = if enabled {
                let exe = std::env::current_exe()
                    .map_err(|e| format!("Failed to resolve executable path: {e}"))?;
                let cmd = format!("\"{}\"", exe.display());
                let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes_len = (wide.len() * std::mem::size_of::<u16>()) as u32;
                let st = RegSetValueExW(
                    hkey,
                    value_name.as_ptr(),
                    0,
                    REG_SZ,
                    wide.as_ptr() as *const u8,
                    bytes_len,
                );
                if st == ERROR_SUCCESS {
                    Ok(())
                } else {
                    Err(format!("Failed to write autostart value (code {st})"))
                }
            } else {
                let _ = RegDeleteValueW(hkey, value_name.as_ptr());
                Ok(())
            };
            RegCloseKey(hkey);
            res
        }
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Ok(())
    }
}

/// Zero-polling native directory change watcher backed by `rune-fs-watch`
/// (overlapped Win32 `ReadDirectoryChangesW` with immediate clean shutdown on Drop).
pub struct DirWatcher {
    _watcher: rune_fs_watch::Watcher,
}

impl DirWatcher {
    pub fn watch_dir(dir: &Path, on_change: impl Fn() + Send + 'static) -> Option<Self> {
        if !dir.exists() {
            return None;
        }
        let mut watcher = rune_fs_watch::Watcher::new(move |ev| {
            if ev.is_ok() {
                on_change();
            }
        })
        .ok()?;
        watcher
            .watch(dir, rune_fs_watch::RecursiveMode::NonRecursive)
            .ok()?;
        Some(Self { _watcher: watcher })
    }
}

/// Acquire a Windows single-instance named mutex. Returns `false` if another instance is active.
pub fn acquire_single_instance_guard() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let name: Vec<u16> = format!("{}\0", crate::runtime::single_instance_mutex_name())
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
