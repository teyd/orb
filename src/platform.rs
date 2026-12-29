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
/// Lazily registers Windows notification identity on first toast to avoid loading WinRT/Shell COM DLLs on launch.
pub fn send_dodge_match_toast(flagged_count: usize) {
    if flagged_count == 0 {
        return;
    }
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        let _ = rune_notify::register(&rune_notify::Identity::new("Orb.App", "Orb"));
    });
    let body = if flagged_count == 1 {
        "1 flagged player in this match".to_string()
    } else {
        format!("{flagged_count} flagged players in this match")
    };
    let notif = rune_notify::Notification::new("orb-dodge-match", "Orb").body(&body);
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

/// Encrypt bytes using Windows DPAPI (`CryptProtectData`) bound to the current Windows user.
pub fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
        };

        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: plain.len() as u32,
            pbData: plain.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: Valid input slice; output buffer allocated by DPAPI is copied and freed with LocalFree.
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 || out_blob.pbData.is_null() {
            return Err("DPAPI CryptProtectData failed".to_string());
        }
        let encrypted = unsafe {
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let vec = slice.to_vec();
            LocalFree(out_blob.pbData as _);
            vec
        };
        Ok(encrypted)
    }
    #[cfg(not(windows))]
    {
        Ok(plain.to_vec())
    }
}

/// Decrypt bytes previously protected with `dpapi_protect`.
pub fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
        };

        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: cipher.len() as u32,
            pbData: cipher.as_ptr() as *mut u8,
        };
        let mut out_blob = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: Valid input slice; output buffer allocated by DPAPI is copied and freed with LocalFree.
        let ok = unsafe {
            CryptUnprotectData(
                &in_blob,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 || out_blob.pbData.is_null() {
            return Err("DPAPI CryptUnprotectData failed".to_string());
        }
        let decrypted = unsafe {
            let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
            let vec = slice.to_vec();
            LocalFree(out_blob.pbData as _);
            vec
        };
        Ok(decrypted)
    }
    #[cfg(not(windows))]
    {
        Ok(cipher.to_vec())
    }
}

/// Lightweight Win32 ToolHelp check for whether any process matching one of the given ASCII `.exe`
/// names is running, using a single snapshot and zero per-process heap allocations.
pub fn is_any_process_running(exe_names: &[&str]) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };

        #[inline]
        fn utf16_eq_ascii_ignore_case(wide: &[u16], ascii: &str) -> bool {
            let bytes = ascii.as_bytes();
            if wide.len() != bytes.len() {
                return false;
            }
            wide.iter().zip(bytes.iter()).all(|(&w, &b)| {
                w <= 0x7F && (w as u8).eq_ignore_ascii_case(&b)
            })
        }

        // SAFETY: Standard Win32 ToolHelp process enumeration; snapshot handle is always closed.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return false;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut found = false;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let wide = &entry.szExeFile[..len];
                    if exe_names.iter().any(|&name| utf16_eq_ascii_ignore_case(wide, name)) {
                        found = true;
                        break;
                    }
                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
            found
        }
    }
    #[cfg(not(windows))]
    {
        let _ = exe_names;
        false
    }
}

pub fn is_process_running(exe_name: &str) -> bool {
    is_any_process_running(&[exe_name])
}

pub fn is_valorant_running() -> bool {
    is_any_process_running(&["VALORANT-Win64-Shipping.exe", "VALORANT.exe"])
}

pub fn riot_private_settings_path() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("Riot Games")
        .join("Riot Client")
        .join("Data")
        .join("RiotGamesPrivateSettings.yaml")
}

/// Returns true if `RiotGamesPrivateSettings.yaml` contains either Riot Client's modern PSL
/// OAuth persisted session (`refresh_token` / `id_token`) or legacy `ssid` session cookies.
pub fn has_persisted_riot_session(yaml: &str) -> bool {
    if yaml.contains("ssid") {
        return true;
    }
    yaml.lines().any(|line| {
        let trimmed = line.trim();
        for key in ["refresh_token:", "id_token:"] {
            if let Some(rest) = trimmed.strip_prefix(key) {
                let val = rest.trim().trim_matches('"').trim_matches('\'');
                if !val.is_empty() && val != "null" && val != "~" {
                    return true;
                }
            }
        }
        false
    })
}

/// Read Riot Client's `RiotGamesPrivateSettings.yaml` and verify it contains a persisted session.
pub fn snapshot_riot_private_settings() -> Result<Vec<u8>, String> {
    let path = riot_private_settings_path();
    let bytes = std::fs::read(&path)
        .map_err(|e| format!("Failed to read RiotGamesPrivateSettings.yaml: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    if !has_persisted_riot_session(&text) {
        return Err(
            "No persisted session found. Sign in to Riot Client with \"Stay signed in\" checked first."
                .to_string(),
        );
    }
    Ok(bytes)
}

/// Resolve `RiotClientServices.exe` from `%PROGRAMDATA%\Riot Games\RiotClientInstalls.json`.
pub fn resolve_riot_client_exe() -> std::path::PathBuf {
    let prog_data = std::env::var_os("PROGRAMDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
    let installs_path = prog_data
        .join("Riot Games")
        .join("RiotClientInstalls.json");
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

fn launch_args(launch_valorant: bool) -> &'static [&'static str] {
    if launch_valorant {
        &["--launch-product=valorant", "--launch-patchline=live"]
    } else {
        &[]
    }
}

/// Switch accounts and start Riot Client with the selected launch target.
/// Refuses to run if VALORANT is currently active.
pub fn switch_riot_account_and_launch(decrypted_yaml: &[u8], launch_valorant: bool) -> Result<(), String> {
    if is_valorant_running() {
        return Err("Close VALORANT before switching accounts.".to_string());
    }

    // Close Riot Client processes cleanly before swapping session YAML.
    for proc_name in [
        "RiotClientServices.exe",
        "RiotClientUx.exe",
        "RiotClientUxRender.exe",
        "RiotClientCrashHandler.exe",
    ] {
        let _ = Command::new("taskkill")
            .args(["/F", "/IM", proc_name])
            .output();
    }

    // Wait up to 4s for RiotClientServices.exe to exit so it doesn't overwrite our YAML.
    for _ in 0..20 {
        if !is_process_running("RiotClientServices.exe") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    let target = riot_private_settings_path();
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to prepare Riot Client Data directory: {e}"))?;
    }
    let tmp = target.with_extension("yaml.orb.tmp");
    std::fs::write(&tmp, decrypted_yaml)
        .map_err(|e| format!("Failed to write temporary session file: {e}"))?;
    if std::fs::rename(&tmp, &target).is_err() {
        std::fs::copy(&tmp, &target)
            .map_err(|e| format!("Failed to swap RiotGamesPrivateSettings.yaml: {e}"))?;
        let _ = std::fs::remove_file(&tmp);
    }

    let exe = resolve_riot_client_exe();
    Command::new(&exe)
        .args(launch_args(launch_valorant))
        .spawn()
        .map_err(|e| format!("Failed to launch Riot Client ({}): {e}", exe.display()))?;
    Ok(())
}

/// Configure Windows sign-in autostart via `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn set_autostart(enabled: bool) -> Result<(), String> {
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

/// Zero-polling native Windows directory change watcher backed by `FindFirstChangeNotificationW`
/// and `WaitForMultipleObjects(..., INFINITE)` (zero idle wakeups, unlike `notify`'s 100ms loop).
pub struct DirWatcher {
    #[cfg(windows)]
    stop_event: usize,
    #[cfg(windows)]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl DirWatcher {
    pub fn watch_dir(
        dir: &Path,
        on_change: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{
                CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
            };
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
                FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification,
                FindFirstChangeNotificationW, FindNextChangeNotification,
            };
            use windows_sys::Win32::System::Threading::{
                CreateEventW, INFINITE, WaitForMultipleObjects,
            };

            if !dir.exists() {
                return None;
            }
            let wide: Vec<u16> = dir
                .as_os_str()
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();

            // SAFETY: Valid null-terminated directory path; handles are owned by the worker/Drop.
            let change_handle = unsafe {
                FindFirstChangeNotificationW(
                    wide.as_ptr(),
                    0,
                    FILE_NOTIFY_CHANGE_FILE_NAME
                        | FILE_NOTIFY_CHANGE_LAST_WRITE
                        | FILE_NOTIFY_CHANGE_SIZE,
                )
            };
            if change_handle.is_null() || change_handle == INVALID_HANDLE_VALUE {
                return None;
            }
            let stop_event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if stop_event.is_null() {
                unsafe {
                    FindCloseChangeNotification(change_handle);
                }
                return None;
            }

            let change_raw = change_handle as usize;
            let stop_raw = stop_event as usize;
            let thread = std::thread::Builder::new()
                .name("orb-dir-watch".to_string())
                .spawn(move || {
                    let handles: [HANDLE; 2] = [stop_raw as HANDLE, change_raw as HANDLE];
                    loop {
                        let wait = unsafe {
                            WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE)
                        };
                        if wait == WAIT_OBJECT_0 + 1 {
                            on_change();
                            if unsafe { FindNextChangeNotification(change_raw as HANDLE) } == 0 {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                    unsafe {
                        FindCloseChangeNotification(change_raw as HANDLE);
                        CloseHandle(stop_raw as HANDLE);
                    }
                })
                .ok()?;

            Some(Self {
                stop_event: stop_raw,
                thread: Some(thread),
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (dir, on_change);
            None
        }
    }
}

impl Drop for DirWatcher {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::HANDLE;
            use windows_sys::Win32::System::Threading::SetEvent;
            if self.stop_event != 0 {
                unsafe {
                    SetEvent(self.stop_event as HANDLE);
                }
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

/// Acquire a Windows single-instance named mutex. Returns `false` if another instance is active.
pub fn acquire_single_instance_guard() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let name: Vec<u16> = "Local\\OrbValorantCompanionSingleInstance\0"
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

#[cfg(test)]
mod tests {
    #[test]
    fn account_switch_defaults_to_valorant_and_remembers_client_only() {
        let mut settings: crate::models::AppSettings = toml::from_str("autostart = false").unwrap();
        assert_eq!(
            super::launch_args(settings.launch_valorant_on_switch),
            &["--launch-product=valorant", "--launch-patchline=live"]
        );
        settings.launch_valorant_on_switch = false;
        let saved = toml::to_string(&settings).unwrap();
        let restored: crate::models::AppSettings = toml::from_str(&saved).unwrap();
        assert!(super::launch_args(restored.launch_valorant_on_switch).is_empty());
    }

    use super::*;

    #[test]
    fn detects_modern_psl_and_legacy_ssid_persisted_sessions() {
        let modern = r#"
psl:
    authorization:
        riot-client:
            refresh_token: "eyJhbGciOiJSUzI1NiJ9.token"
riot-login:
    persist:
"#;
        assert!(has_persisted_riot_session(modern));

        let legacy = "riot-login:\n  persist:\n    session:\n      cookies:\n        - name: ssid\n";
        assert!(has_persisted_riot_session(legacy));

        let signed_out = "psl:\n  authorization:\n    riot-client:\n      refresh_token: \"\"\n";
        assert!(!has_persisted_riot_session(signed_out));
    }
}
