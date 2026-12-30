use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Actions triggered by the user interacting with the Windows System Tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    OpenWindow,
    Quit,
}

/// Handle to Orb's native Windows System Tray icon (`Shell_NotifyIconW`).
#[derive(Clone)]
pub struct TrayHandle {
    #[cfg(windows)]
    tray_hwnd: Arc<std::sync::atomic::AtomicIsize>,
}

impl TrayHandle {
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
        target_title: Vec<u16>,
        found: HWND,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(lparam as *mut FindCtx);
            let mut win_pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut win_pid);
            if win_pid == ctx.pid {
                let len = GetWindowTextLengthW(hwnd);
                if len > 0 && len as usize == ctx.target_title.len() {
                    let mut buf = vec![0u16; len as usize + 1];
                    let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                    if copied as usize == ctx.target_title.len()
                        && buf[..ctx.target_title.len()] == ctx.target_title[..]
                    {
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
        target_title: crate::runtime::window_title().encode_utf16().collect(),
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
    on_action: impl Fn(TrayAction) + Send + Sync + 'static,
) -> TrayHandle {
    #[cfg(windows)]
    let tray_hwnd_atomic = Arc::new(std::sync::atomic::AtomicIsize::new(0));

    #[cfg(windows)]
    {
        let hwnd_clone = Arc::clone(&tray_hwnd_atomic);
        let cb: Arc<dyn Fn(TrayAction) + Send + Sync> = Arc::new(on_action);
        let _ = std::thread::Builder::new()
            .name("orb-tray".to_string())
            .spawn(move || {
                run_win32_tray_loop(hwnd_clone, cb);
            });
    }

    #[cfg(not(windows))]
    {
        let _ = on_action;
    }

    TrayHandle {
        #[cfg(windows)]
        tray_hwnd: tray_hwnd_atomic,
    }
}

#[cfg(windows)]
mod win32_impl {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicIsize, Ordering};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW,
        IDI_APPLICATION, LoadIconW, MF_SEPARATOR, MF_STRING, MSG,
        PostQuitMessage, RegisterClassW, SetForegroundWindow, SetMenuDefaultItem,
        SetWindowLongPtrW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        TrackPopupMenu, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
        WM_RBUTTONUP, WM_USER, WNDCLASSW,
    };

    use super::TrayAction;

    const WM_TRAY_CALLBACK: u32 = WM_USER + 101;
    const TRAY_UID: u32 = 1;
    const CMD_OPEN: u32 = 1001;
    const CMD_QUIT: u32 = 1005;

    struct TrayContext {
        on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    }

    pub fn run_win32_tray_loop(
        hwnd_out: Arc<AtomicIsize>,
        on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
    ) {
        unsafe {
            let hinstance = GetModuleHandleW(std::ptr::null());
            let class_name: Vec<u16> = format!("{}\0", crate::runtime::tray_class_name())
                .encode_utf16()
                .collect();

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

            let ctx = Box::new(TrayContext { on_action });
            let ctx_ptr = Box::into_raw(ctx);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);

            // Load embedded Orb icon resource #1, fallback to standard application icon.
            let mut hicon = LoadIconW(hinstance, std::ptr::dangling::<u16>());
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
            let tip: Vec<u16> = crate::runtime::tray_tooltip().encode_utf16().collect();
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
            let add_item = |id: u32, label: &str| {
                let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
                AppendMenuW(menu, MF_STRING, id as usize, wide.as_ptr());
            };

            let app_label = crate::runtime::app_display_name();
            add_item(CMD_OPEN, &format!("Open {app_label}"));
            SetMenuDefaultItem(menu, CMD_OPEN, 0);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            add_item(CMD_QUIT, &format!("Quit {app_label}"));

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
