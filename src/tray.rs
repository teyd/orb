use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::models::PresenceMode;

/// Actions triggered by the user interacting with the Windows System Tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    OpenWindow,
    SetPresenceMode(PresenceMode),
    Quit,
}

/// Handle to Orb's native Windows System Tray icon (`Shell_NotifyIconW`).
#[derive(Clone)]
pub struct TrayHandle {
    mode: Arc<AtomicU8>,
    #[cfg(windows)]
    tray_hwnd: Arc<std::sync::atomic::AtomicIsize>,
}

fn mode_to_u8(m: PresenceMode) -> u8 {
    match m {
        PresenceMode::Online => 0,
        PresenceMode::Offline => 1,
        PresenceMode::Mobile => 2,
    }
}

fn u8_to_mode(v: u8) -> PresenceMode {
    match v {
        1 => PresenceMode::Offline,
        2 => PresenceMode::Mobile,
        _ => PresenceMode::Online,
    }
}

impl TrayHandle {
    pub fn set_mode(&self, mode: PresenceMode) {
        self.mode.store(mode_to_u8(mode), Ordering::Relaxed);
    }

    pub fn show_main_window(&self) {
        #[cfg(windows)]
        show_orb_window(true);
    }

    pub fn hide_main_window(&self) {
        #[cfg(windows)]
        show_orb_window(false);
    }

    pub fn shutdown(&self) {
        #[cfg(windows)]
        {
            let hwnd = self.tray_hwnd.load(Ordering::Relaxed);
            if hwnd != 0 {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                        hwnd as _,
                        windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                        0,
                        0,
                    );
                }
            }
        }
    }
}

#[cfg(windows)]
pub(crate) fn show_orb_window(show: bool) {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, SW_HIDE,
        SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    };

    struct FindCtx {
        pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(lparam as *mut FindCtx);
            let mut win_pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut win_pid);
            if win_pid == ctx.pid {
                let len = GetWindowTextLengthW(hwnd);
                if len == 3 {
                    let mut buf = [0u16; 4];
                    GetWindowTextW(hwnd, buf.as_mut_ptr(), 4);
                    if &buf[..3] == [b'O' as u16, b'r' as u16, b'b' as u16] {
                        ctx.found = hwnd;
                        return 0;
                    }
                }
            }
            1
        }
    }

    let mut ctx = FindCtx {
        pid: std::process::id(),
        found: std::ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_proc), &mut ctx as *mut FindCtx as LPARAM);
        if !ctx.found.is_null() {
            if show {
                ShowWindow(ctx.found, SW_SHOW);
                ShowWindow(ctx.found, SW_RESTORE);
                SetForegroundWindow(ctx.found);
            } else {
                ShowWindow(ctx.found, SW_HIDE);
            }
        }
    }
}

/// Spawn the native Windows System Tray icon on a dedicated message-loop thread.
/// Uses zero CPU at rest (`GetMessageW` blocks until a tray event arrives).
pub fn spawn_system_tray(
    initial_mode: PresenceMode,
    on_action: impl Fn(TrayAction) + Send + Sync + 'static,
) -> TrayHandle {
    let mode_atomic = Arc::new(AtomicU8::new(mode_to_u8(initial_mode)));
    #[cfg(windows)]
    let tray_hwnd_atomic = Arc::new(std::sync::atomic::AtomicIsize::new(0));

    #[cfg(windows)]
    {
        let mode_clone = Arc::clone(&mode_atomic);
        let hwnd_clone = Arc::clone(&tray_hwnd_atomic);
        let cb: Arc<dyn Fn(TrayAction) + Send + Sync> = Arc::new(on_action);
        let _ = std::thread::Builder::new()
            .name("orb-tray".to_string())
            .spawn(move || {
                run_win32_tray_loop(mode_clone, hwnd_clone, cb);
            });
    }

    #[cfg(not(windows))]
    {
        let _ = on_action;
    }

    TrayHandle {
        mode: mode_atomic,
        #[cfg(windows)]
        tray_hwnd: tray_hwnd_atomic,
    }
}

#[cfg(windows)]
mod win32_impl {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW,
        IDI_APPLICATION, LoadIconW, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
        PostQuitMessage, RegisterClassW, SetForegroundWindow, SetMenuDefaultItem,
        SetWindowLongPtrW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        TrackPopupMenu, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
        WM_RBUTTONUP, WM_USER, WNDCLASSW,
    };

    use super::{TrayAction, u8_to_mode};
    use crate::models::PresenceMode;

    const WM_TRAY_CALLBACK: u32 = WM_USER + 101;
    const TRAY_UID: u32 = 1;
    const CMD_OPEN: u32 = 1001;
    const CMD_ONLINE: u32 = 1002;
    const CMD_OFFLINE: u32 = 1003;
    const CMD_MOBILE: u32 = 1004;
    const CMD_QUIT: u32 = 1005;

    struct TrayContext {
        mode: Arc<AtomicU8>,
        on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    }

    pub fn run_win32_tray_loop(
        mode: Arc<AtomicU8>,
        hwnd_out: Arc<AtomicIsize>,
        on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    ) {
        unsafe {
            let hinstance = GetModuleHandleW(std::ptr::null());
            let class_name: Vec<u16> = "OrbTrayMessageWindow\0".encode_utf16().collect();

            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(tray_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }
            hwnd_out.store(hwnd as isize, Ordering::Relaxed);

            let ctx = Box::new(TrayContext { mode, on_action });
            let ctx_ptr = Box::into_raw(ctx);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);

            // Load embedded Orb icon resource #1, fallback to standard application icon.
            let mut hicon = LoadIconW(hinstance, 1usize as *const u16);
            if hicon.is_null() {
                hicon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
            }

            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_UID;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAY_CALLBACK;
            nid.hIcon = hicon;
            let tip: Vec<u16> = "Orb — VALORANT Companion".encode_utf16().collect();
            let copy_len = tip.len().min(nid.szTip.len().saturating_sub(1));
            nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);

            Shell_NotifyIconW(NIM_ADD, &nid);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            Shell_NotifyIconW(NIM_DELETE, &nid);
            hwnd_out.store(0, Ordering::Relaxed);
            // Reclaim TrayContext box.
            let _ = Box::from_raw(ctx_ptr);
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe {
            match msg {
                WM_TRAY_CALLBACK => {
                    let event = (lparam & 0xFFFF) as u32;
                    let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayContext;
                    if ctx_ptr.is_null() {
                        return 0;
                    }
                    let ctx = &*ctx_ptr;
                    if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
                        (ctx.on_action)(TrayAction::OpenWindow);
                    } else if event == WM_RBUTTONUP {
                        show_context_menu(hwnd, ctx);
                    }
                    0
                }
                WM_CLOSE => {
                    DestroyWindow(hwnd);
                    0
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }

    unsafe fn show_context_menu(hwnd: HWND, ctx: &TrayContext) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let cur_mode = u8_to_mode(ctx.mode.load(Ordering::Relaxed));

            let add_item = |id: u32, label: &str, checked: bool| {
                let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
                let flags = MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED };
                AppendMenuW(menu, flags, id as usize, wide.as_ptr());
            };

            add_item(CMD_OPEN, "Open Orb", false);
            SetMenuDefaultItem(menu, CMD_OPEN, 0);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            add_item(CMD_ONLINE, "Online", cur_mode == PresenceMode::Online);
            add_item(CMD_OFFLINE, "Invisible (Offline)", cur_mode == PresenceMode::Offline);
            add_item(CMD_MOBILE, "Mobile", cur_mode == PresenceMode::Mobile);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            add_item(CMD_QUIT, "Quit Orb", false);

            let mut pt: POINT = std::mem::zeroed();
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                hwnd,
                std::ptr::null(),
            ) as u32;
            DestroyMenu(menu);

            match cmd {
                CMD_OPEN => (ctx.on_action)(TrayAction::OpenWindow),
                CMD_ONLINE => (ctx.on_action)(TrayAction::SetPresenceMode(PresenceMode::Online)),
                CMD_OFFLINE => (ctx.on_action)(TrayAction::SetPresenceMode(PresenceMode::Offline)),
                CMD_MOBILE => (ctx.on_action)(TrayAction::SetPresenceMode(PresenceMode::Mobile)),
                CMD_QUIT => {
                    // Remove the tray icon cleanly BEFORE invoking Quit so Windows Explorer
                    // never keeps a ghost notification icon.
                    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                    nid.hWnd = hwnd;
                    nid.uID = TRAY_UID;
                    Shell_NotifyIconW(NIM_DELETE, &nid);
                    (ctx.on_action)(TrayAction::Quit);
                }
                _ => {}
            }
        }
    }
}

#[cfg(windows)]
use win32_impl::run_win32_tray_loop;
