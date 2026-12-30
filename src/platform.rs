use std::path::Path;
use std::process::Command;

/// Open an HTTPS URL in the user's default Windows browser using native `ShellExecuteExW`
/// (zero intermediate `rundll32.exe` processes, zero console flashes).
pub fn open_external_url(url: &str) -> Result<(), String> {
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

pub fn riot_lockfile_path() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("Riot Games")
        .join("Riot Client")
        .join("Config")
        .join("lockfile")
}

const RIOT_CLIENT_PROCS: &[&str] = &[
    "RiotClientServices.exe",
    "Riot Client.exe",
    "RiotClientUx.exe",
    "RiotClientUxRender.exe",
    "RiotClientCrashHandler.exe",
];

fn parse_yaml_scalar(raw: &str) -> Option<&str> {
    let val = raw.trim().trim_matches('"').trim_matches('\'');
    if val.is_empty() || val.eq_ignore_ascii_case("null") || val == "~" {
        None
    } else {
        Some(val)
    }
}

/// Returns true if `RiotGamesPrivateSettings.yaml` contains either Riot Client's modern PSL
/// OAuth `refresh_token` or a non-empty legacy `ssid` session cookie.
pub fn has_persisted_riot_session(yaml: &str) -> bool {
    let mut in_ssid_cookie = false;
    for line in yaml.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("refresh_token:") {
            if parse_yaml_scalar(rest).is_some() {
                return true;
            }
        }
        if let Some(rest) = trimmed.strip_prefix("- name:").or_else(|| trimmed.strip_prefix("name:")) {
            in_ssid_cookie = parse_yaml_scalar(rest).is_some_and(|v| v == "ssid");
            continue;
        }
        if in_ssid_cookie {
            if trimmed.starts_with('-') {
                in_ssid_cookie = false;
            } else if let Some(rest) = trimmed.strip_prefix("value:") {
                if parse_yaml_scalar(rest).is_some() {
                    return true;
                }
                in_ssid_cookie = false;
            }
        }
    }
    false
}

/// Extract the account PUUID (`sub`) from `RiotGamesPrivateSettings.yaml` when present.
pub fn extract_session_puuid(yaml: &str) -> Option<String> {
    let mut in_sub_cookie = false;
    for line in yaml.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("- name:").or_else(|| trimmed.strip_prefix("name:")) {
            in_sub_cookie = parse_yaml_scalar(rest).is_some_and(|v| v == "sub");
            continue;
        }
        if in_sub_cookie {
            if trimmed.starts_with('-') {
                in_sub_cookie = false;
            } else if let Some(rest) = trimmed.strip_prefix("value:") {
                return parse_yaml_scalar(rest).map(|s| s.to_string());
            }
        }
    }
    None
}

/// Check whether Riot Client currently has a persisted session written on disk.
pub fn has_persisted_riot_session_on_disk() -> bool {
    let Ok(bytes) = std::fs::read(riot_private_settings_path()) else {
        return false;
    };
    has_persisted_riot_session(&String::from_utf8_lossy(&bytes))
}

/// Read Riot Client's `RiotGamesPrivateSettings.yaml`, verify it contains a persisted session,
/// and verify its `sub` PUUID matches `expected_puuid` when present.
pub fn snapshot_riot_private_settings(expected_puuid: Option<&str>) -> Result<Vec<u8>, String> {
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
    if let (Some(expected), Some(actual)) = (expected_puuid, extract_session_puuid(&text))
        && !actual.eq_ignore_ascii_case(expected)
    {
        return Err("Riot Client disk session belongs to a different account.".to_string());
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

/// Terminate all running processes matching any of `exe_names` using native Win32 APIs
/// (`CreateToolhelp32Snapshot` + `OpenProcess` + `TerminateProcess` + `WaitForSingleObject`).
/// Never spawns `taskkill.exe` or any console window.
pub fn terminate_processes_native(exe_names: &[&str]) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            WaitForSingleObject,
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

        // SAFETY: Standard Win32 ToolHelp enumeration and process termination; all handles closed.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return;
            }
            let mut pids = Vec::new();
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let wide = &entry.szExeFile[..len];
                    if exe_names.iter().any(|&name| utf16_eq_ascii_ignore_case(wide, name)) {
                        pids.push(entry.th32ProcessID);
                    }
                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);

            let mut handles = Vec::with_capacity(pids.len());
            for pid in pids {
                let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
                if !h.is_null() {
                    let _ = TerminateProcess(h, 1);
                    handles.push(h);
                }
            }
            for h in handles {
                let _ = WaitForSingleObject(h, 4000);
                CloseHandle(h);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = exe_names;
    }
}

fn close_riot_client_completely() -> Result<(), String> {
    // Two passes catch Electron child helpers respawned during shutdown.
    for _ in 0..2 {
        terminate_processes_native(RIOT_CLIENT_PROCS);
        if !is_any_process_running(RIOT_CLIENT_PROCS) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    for _ in 0..25 {
        if !is_any_process_running(RIOT_CLIENT_PROCS) {
            let _ = std::fs::remove_file(riot_lockfile_path());
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    Err("Riot Client is still running. Close it and try again.".to_string())
}

/// Launch `RiotClientServices.exe` cleanly with optional extra arguments and zero console flash.
pub fn launch_riot_client_with_args(extra_args: &[&str]) -> Result<(), String> {
    let exe = resolve_riot_client_exe();
    let mut cmd = Command::new(&exe);
    if !extra_args.is_empty() {
        cmd.args(extra_args);
    }
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn()
        .map_err(|e| format!("Failed to launch Riot Client ({}): {e}", exe.display()))?;
    Ok(())
}

/// Launch `RiotClientServices.exe` cleanly with zero console window flash.
pub fn launch_riot_client() -> Result<(), String> {
    launch_riot_client_with_args(&[])
}

/// Close Riot Client cleanly and relaunch it with extra CLI arguments (e.g., `--client-config-url=...`).
/// Refuses to run while VALORANT is active.
pub fn relaunch_riot_client_with_args(extra_args: &[&str]) -> Result<(), String> {
    if is_valorant_running() {
        return Err("Close VALORANT before relaunching Riot Client.".to_string());
    }
    close_riot_client_completely()?;
    launch_riot_client_with_args(extra_args)
}

/// Switch accounts and open Riot Client. Refuses to run if VALORANT is currently active.
pub fn switch_riot_account_and_launch(decrypted_yaml: &[u8], extra_args: &[&str]) -> Result<(), String> {
    if is_valorant_running() {
        return Err("Close VALORANT before switching accounts.".to_string());
    }

    close_riot_client_completely()?;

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

    launch_riot_client_with_args(extra_args)
}

/// Close Riot Client natively, clear only the local `RiotGamesPrivateSettings.yaml` (never
/// clicking Sign Out so the previous account's server-side session stays valid), and open Riot
/// Client at the sign-in screen to add another account.
pub fn prepare_clean_riot_login(extra_args: &[&str]) -> Result<(), String> {
    if is_valorant_running() {
        return Err("Close VALORANT before adding another account.".to_string());
    }

    close_riot_client_completely()?;

    let target = riot_private_settings_path();
    if target.exists() {
        std::fs::remove_file(&target)
            .map_err(|e| format!("Failed to clear local Riot Client session: {e}"))?;
    }

    launch_riot_client_with_args(extra_args)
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

        let id_token_only = r#"
psl:
    authorization:
        riot-client:
            id_token: "eyJhbGciOiJSUzI1NiJ9.id"
            refresh_token: ""
"#;
        assert!(!has_persisted_riot_session(id_token_only));

        let legacy_valid = "riot-login:\n  persist:\n    session:\n      cookies:\n        - name: ssid\n          value: \"abc123\"\n        - name: sub\n          value: \"puuid-123\"\n";
        assert!(has_persisted_riot_session(legacy_valid));
        assert_eq!(extract_session_puuid(legacy_valid).as_deref(), Some("puuid-123"));

        let legacy_empty = "riot-login:\n  persist:\n    session:\n      cookies:\n        - name: ssid\n          value: \"\"\n";
        assert!(!has_persisted_riot_session(legacy_empty));

        let signed_out = "psl:\n  authorization:\n    riot-client:\n      refresh_token: \"\"\n";
        assert!(!has_persisted_riot_session(signed_out));
    }
}
