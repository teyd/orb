//! Lightweight native Windows 11 installer stub for Orb (~1 MB PE stub + `.tar.zst` overlay).
//!
//! - CLI flags (`--quiet`, `--install-windows`, `--uninstall`, `--uninstall-cleanup`) delegate
//!   directly to `rune_update::win_install::run_if_asked_with_product`.
//! - Interactive double-click runs the exact `rune-update` owned-install contract with a sleek
//!   dark-mode Windows 11 DWM progress window that stays hidden for the first 250 ms so fast
//!   installs never flash a dialog.

use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rune_update::win_install::{
    InstallLocation, OverlayInfo, ProductSpec, WIN_INSTALL_MARKER, extract_overlay_payload,
    read_overlay_from_path, register, run_if_asked_with_product, verify_overlay_payload_at_path,
    write_receipt,
};

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

fn product_spec() -> ProductSpec {
    ProductSpec::new("Orb", "teyd.Orb", "orb.exe", env!("CARGO_PKG_VERSION"))
        .with_scheme("teyd-orb")
        .with_publisher("teyd")
        .with_homepage("https://github.com/teyd/orb")
}

fn orb_data_dir() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("Orb"))
}

fn main() {
    // Keep the Rune win-install capability marker in the final PE image.
    let _ = std::hint::black_box(&WIN_INSTALL_MARKER);

    let spec = product_spec();

    // Any explicit CLI flags (--quiet, --install-windows, --uninstall, etc.) use Rune's CLI path.
    if env::args_os().len() > 1 {
        let cli_spec = spec.clone();
        run_if_asked_with_product(move || Some(cli_spec), orb_data_dir);
        return;
    }

    let exe_path = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            ui::show_error(&format!("Could not locate Orb Setup executable: {e}"));
            std::process::exit(1);
        }
    };

    let overlay = match read_overlay_from_path(&exe_path) {
        Ok(Some(info)) => info,
        Ok(None) => {
            ui::show_error(
                "This Orb Setup binary has no attached installer payload.\nDownload the full OrbSetup.exe from GitHub Releases.",
            );
            std::process::exit(1);
        }
        Err(e) => {
            ui::show_error(&format!("Corrupted Orb installer package: {e}"));
            std::process::exit(1);
        }
    };

    let version = if overlay.meta.version.is_empty() {
        spec.version.clone()
    } else {
        overlay.meta.version.clone()
    };

    let progress = ui::DarkProgressWindow::spawn(format!("Installing Orb {version}"));

    let result = install_interactive(&spec, &exe_path, &overlay, &progress);
    progress.close();

    if let Err(err) = result {
        ui::show_error(&err);
        std::process::exit(1);
    }
}

fn install_interactive(
    spec: &ProductSpec,
    exe_path: &Path,
    overlay: &OverlayInfo,
    progress: &ui::DarkProgressWindow,
) -> Result<(), String> {
    progress.update("Verifying installer integrity…", 20);
    verify_overlay_payload_at_path(exe_path, overlay)
        .map_err(|e| format!("Installer integrity check failed: {e}"))?;

    let location = InstallLocation::resolve(spec, None)?;
    let root = location.root().to_path_buf();

    progress.update("Closing running Orb instances…", 40);
    if location.running() && !location.close_running(Duration::from_secs(5), true) {
        return Err(
            "Orb is still running and could not be closed automatically. Please close Orb and try again."
                .to_string(),
        );
    }

    progress.update("Extracting Orb…", 68);
    fs::create_dir_all(&root)
        .map_err(|e| format!("Failed to create install folder {}: {e}", root.display()))?;

    let staging = root.join(format!(".orb-staging-{}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("Failed to create staging directory: {e}"))?;

    let mut file =
        File::open(exe_path).map_err(|e| format!("Failed to open installer package: {e}"))?;
    if let Err(e) = extract_overlay_payload(&mut file, overlay, &staging) {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("Failed to extract Orb payload: {e}"));
    }

    let staged_exe = staging.join(&spec.exe);
    if !staged_exe.is_file() {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("Installer payload did not contain {}", spec.exe));
    }

    let target_exe = root.join(&spec.exe);
    replace_file(&staged_exe, &target_exe)?;
    let _ = fs::remove_dir_all(&staging);

    progress.update("Registering shortcuts and app identity…", 90);
    register(spec, &root, false)?;
    write_receipt(spec, &root)?;

    progress.update("Launching Orb…", 100);
    launch_detached(&target_exe, &root)?;

    Ok(())
}

fn replace_file(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() {
        let backup = dst.with_extension("exe.old");
        let _ = fs::remove_file(&backup);
        if fs::rename(dst, &backup).is_ok() {
            if let Err(e) = fs::rename(src, dst) {
                let _ = fs::rename(&backup, dst);
                return Err(format!("Failed to place {}: {e}", dst.display()));
            }
            let _ = fs::remove_file(&backup);
            return Ok(());
        }
    }
    fs::rename(src, dst).or_else(|_| {
        fs::copy(src, dst)
            .map(|_| ())
            .map_err(|e| format!("Failed to write {}: {e}", dst.display()))
    })
}

fn launch_detached(exe: &Path, work_dir: &Path) -> Result<(), String> {
    Command::new(exe)
        .current_dir(work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Orb was installed, but could not be launched: {e}"))
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

mod ui {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        DwmSetWindowAttribute,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject,
        DrawTextW, EndPaint, FillRect, GetStockObject, HFONT, InvalidateRect, NULL_BRUSH,
        PAINTSTRUCT, PS_SOLID, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DI_NORMAL, DefWindowProcW, DestroyIcon, DispatchMessageW, DrawIconEx,
        GetClientRect, GetMessageW, GetSystemMetrics, HICON, IMAGE_ICON, LR_DEFAULTSIZE, LoadIconW,
        LoadImageW, MB_ICONERROR, MB_OK, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
        RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SetTimer, ShowWindow,
        TranslateMessage, WM_CLOSE, WM_DESTROY, WM_PAINT, WM_TIMER, WM_USER, WNDCLASSEXW,
        WS_EX_APPWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    const WM_APP_UPDATE: u32 = WM_USER + 1;
    const TIMER_REVEAL: usize = 1;
    const REVEAL_DELAY_MS: u32 = 250;

    const LOGICAL_W: i32 = 408;
    const LOGICAL_H: i32 = 136;

    fn scale_px(logical: i32, dpi: u32) -> i32 {
        ((logical as i64 * dpi.max(96) as i64) + 48) as i32 / 96
    }

    const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    const BG_SURFACE: COLORREF = rgb(13, 15, 20); // #0D0F14
    const BORDER_SUBTLE: COLORREF = rgb(36, 41, 54); // #242936
    const TEXT_PRIMARY: COLORREF = rgb(243, 244, 246); // #F3F4F6
    const TEXT_MUTED: COLORREF = rgb(156, 163, 175); // #9CA3AF
    const TRACK_BG: COLORREF = rgb(27, 31, 42); // #1B1F2A
    const ACCENT_FILL: COLORREF = rgb(255, 70, 85); // #FF4655

    struct UiState {
        title: String,
        status: String,
        percent: u8,
        visible: bool,
        icon: isize,
    }

    pub struct DarkProgressWindow {
        state: Arc<Mutex<UiState>>,
        hwnd: Arc<AtomicIsize>,
        closed: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl DarkProgressWindow {
        pub fn spawn(title: String) -> Self {
            let state = Arc::new(Mutex::new(UiState {
                title,
                status: "Preparing installation…".to_string(),
                percent: 8,
                visible: false,
                icon: 0,
            }));
            let hwnd = Arc::new(AtomicIsize::new(0));
            let closed = Arc::new(AtomicBool::new(false));

            let t_state = Arc::clone(&state);
            let t_hwnd = Arc::clone(&hwnd);
            let t_closed = Arc::clone(&closed);

            let handle = thread::spawn(move || unsafe {
                run_window_loop(t_state, t_hwnd, t_closed);
            });

            // Brief spin so HWND is ready for updates without delaying fast installs.
            let deadline = Instant::now() + Duration::from_millis(80);
            while hwnd.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }

            Self {
                state,
                hwnd,
                closed,
                thread: Some(handle),
            }
        }

        pub fn update(&self, status: &str, percent: u8) {
            if let Ok(mut guard) = self.state.lock() {
                guard.status = status.to_string();
                guard.percent = percent.min(100);
            }
            let raw = self.hwnd.load(Ordering::Acquire);
            if raw != 0 {
                unsafe {
                    PostMessageW(raw as HWND, WM_APP_UPDATE, 0, 0);
                }
            }
        }

        pub fn close(mut self) {
            self.closed.store(true, Ordering::Release);
            let raw = self.hwnd.load(Ordering::Acquire);
            if raw != 0 {
                unsafe {
                    PostMessageW(raw as HWND, WM_CLOSE, 0, 0);
                }
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    pub fn show_error(message: &str) {
        let title = wide("Orb Setup");
        let text = wide(message);
        unsafe {
            MessageBoxW(
                null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    unsafe fn run_window_loop(
        state: Arc<Mutex<UiState>>,
        hwnd_slot: Arc<AtomicIsize>,
        closed: Arc<AtomicBool>,
    ) {
        unsafe {
            let hinst = GetModuleHandleW(null());
            let class_name = wide("OrbSetupDarkProgress");
            let title_w = wide("Orb Setup");

            let sys_dpi = GetDpiForSystem().max(96);
            let icon_px = scale_px(32, sys_dpi);
            const ICON_RES_ID: *const u16 = std::ptr::without_provenance(1);
            let icon = LoadImageW(
                hinst,
                ICON_RES_ID,
                IMAGE_ICON,
                icon_px,
                icon_px,
                LR_DEFAULTSIZE,
            ) as HICON;
            if let Ok(mut guard) = state.lock() {
                guard.icon = icon as isize;
            }

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: std::mem::size_of::<isize>() as i32,
                hInstance: hinst,
                hIcon: LoadIconW(hinst, ICON_RES_ID),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: null_mut(),
            };
            RegisterClassExW(&wc);

            let win_w = scale_px(LOGICAL_W, sys_dpi);
            let win_h = scale_px(LOGICAL_H, sys_dpi);
            let screen_w = GetSystemMetrics(SM_CXSCREEN);
            let screen_h = GetSystemMetrics(SM_CYSCREEN);
            let x = (screen_w - win_w) / 2;
            let y = (screen_h - win_h) / 2;

            let state_ptr = Arc::into_raw(state);
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW | WS_EX_TOPMOST,
                class_name.as_ptr(),
                title_w.as_ptr(),
                WS_POPUP,
                x,
                y,
                win_w,
                win_h,
                null_mut(),
                null_mut(),
                hinst,
                state_ptr as *const c_void,
            );
            if hwnd.is_null() {
                let _ = Arc::from_raw(state_ptr);
                if !icon.is_null() {
                    DestroyIcon(icon);
                }
                return;
            }

            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark as *const i32).cast::<c_void>(),
                std::mem::size_of::<i32>() as u32,
            );
            let corner: i32 = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&corner as *const i32).cast::<c_void>(),
                std::mem::size_of::<i32>() as u32,
            );

            hwnd_slot.store(hwnd as isize, Ordering::Release);
            if closed.load(Ordering::Acquire) {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            } else {
                SetTimer(hwnd, TIMER_REVEAL, REVEAL_DELAY_MS, None);
            }

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if !icon.is_null() {
                DestroyIcon(icon);
            }
            let _ = Arc::from_raw(state_ptr);
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CREATESTRUCTW, GWLP_USERDATA, GetWindowLongPtrW, KillTimer, SetWindowLongPtrW,
            WM_CREATE,
        };

        unsafe {
            match msg {
                WM_CREATE => {
                    let cs = lparam as *const CREATESTRUCTW;
                    if !cs.is_null() {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                    }
                    0
                }
                WM_TIMER if wparam == TIMER_REVEAL => {
                    KillTimer(hwnd, TIMER_REVEAL);
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Mutex<UiState>;
                    if !ptr.is_null()
                        && let Ok(mut guard) = (*ptr).lock()
                    {
                        guard.visible = true;
                    }
                    ShowWindow(hwnd, SW_SHOW);
                    InvalidateRect(hwnd, null(), 0);
                    0
                }
                WM_APP_UPDATE => {
                    InvalidateRect(hwnd, null(), 0);
                    0
                }
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Mutex<UiState>;
                    if !ptr.is_null()
                        && let Ok(guard) = (*ptr).lock()
                    {
                        paint_window(hwnd, hdc, &guard);
                    }
                    EndPaint(hwnd, &ps);
                    0
                }
                WM_CLOSE => {
                    windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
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

    unsafe fn paint_window(
        hwnd: HWND,
        hdc: windows_sys::Win32::Graphics::Gdi::HDC,
        state: &UiState,
    ) {
        unsafe {
            let dpi = GetDpiForWindow(hwnd).max(96);
            let s = |v: i32| scale_px(v, dpi);
            let mut full = RECT {
                left: 0,
                top: 0,
                right: s(LOGICAL_W),
                bottom: s(LOGICAL_H),
            };
            let _ = GetClientRect(hwnd, &mut full);
            let win_w = full.right - full.left;
            let win_h = full.bottom - full.top;

            let bg_brush = CreateSolidBrush(BG_SURFACE);
            FillRect(hdc, &full, bg_brush);
            DeleteObject(bg_brush);

            // Subtle 1px dark border
            let border_pen = CreatePen(PS_SOLID, 1, BORDER_SUBTLE);
            let old_pen = SelectObject(hdc, border_pen);
            let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
            RoundRect(hdc, 0, 0, win_w - 1, win_h - 1, s(14), s(14));
            SelectObject(hdc, old_brush);
            SelectObject(hdc, old_pen);
            DeleteObject(border_pen);

            // App icon
            if state.icon != 0 {
                let icon_sz = s(32);
                DrawIconEx(
                    hdc,
                    s(24),
                    s(24),
                    state.icon as HICON,
                    icon_sz,
                    icon_sz,
                    0,
                    null_mut(),
                    DI_NORMAL,
                );
            }

            SetBkMode(hdc, TRANSPARENT as i32);

            // Title
            let title_font = make_font(s(17), 600);
            let old_font = SelectObject(hdc, title_font);
            SetTextColor(hdc, TEXT_PRIMARY);
            let mut title_rect = RECT {
                left: s(68),
                top: s(22),
                right: win_w - s(24),
                bottom: s(46),
            };
            let title_w = wide(&state.title);
            DrawTextW(hdc, title_w.as_ptr(), -1, &mut title_rect, 0);

            // Status subtitle + percent
            let sub_font = make_font(s(13), 400);
            SelectObject(hdc, sub_font);
            SetTextColor(hdc, TEXT_MUTED);
            let mut sub_rect = RECT {
                left: s(68),
                top: s(45),
                right: win_w - s(64),
                bottom: s(66),
            };
            let status_w = wide(&state.status);
            DrawTextW(hdc, status_w.as_ptr(), -1, &mut sub_rect, 0);

            let pct_str = format!("{}%", state.percent);
            let pct_w = wide(&pct_str);
            let mut pct_rect = RECT {
                left: win_w - s(64),
                top: s(45),
                right: win_w - s(24),
                bottom: s(66),
            };
            DrawTextW(
                hdc,
                pct_w.as_ptr(),
                -1,
                &mut pct_rect,
                2, /* DT_RIGHT */
            );

            SelectObject(hdc, old_font);
            DeleteObject(title_font);
            DeleteObject(sub_font);

            // Progress bar track
            let bar_left = s(24);
            let bar_right = win_w - s(24);
            let bar_top = s(88);
            let bar_bottom = s(96);
            let bar_radius = s(8);

            let track_pen = CreatePen(PS_SOLID, 1, TRACK_BG);
            let track_brush = CreateSolidBrush(TRACK_BG);
            let old_p = SelectObject(hdc, track_pen);
            let old_b = SelectObject(hdc, track_brush);
            RoundRect(
                hdc, bar_left, bar_top, bar_right, bar_bottom, bar_radius, bar_radius,
            );
            SelectObject(hdc, old_b);
            SelectObject(hdc, old_p);
            DeleteObject(track_brush);
            DeleteObject(track_pen);

            // Progress bar fill
            let bar_w = bar_right - bar_left;
            let fill_w = ((bar_w as u32 * state.percent as u32) / 100).max(s(8) as u32) as i32;
            let fill_pen = CreatePen(PS_SOLID, 1, ACCENT_FILL);
            let fill_brush = CreateSolidBrush(ACCENT_FILL);
            let old_p2 = SelectObject(hdc, fill_pen);
            let old_b2 = SelectObject(hdc, fill_brush);
            RoundRect(
                hdc,
                bar_left,
                bar_top,
                (bar_left + fill_w).min(bar_right),
                bar_bottom,
                bar_radius,
                bar_radius,
            );
            SelectObject(hdc, old_b2);
            SelectObject(hdc, old_p2);
            DeleteObject(fill_brush);
            DeleteObject(fill_pen);
        }
    }

    unsafe fn make_font(height: i32, weight: i32) -> HFONT {
        let face = wide("Segoe UI Variable Text");
        unsafe {
            CreateFontW(
                -height,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                1, // DEFAULT_CHARSET
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                face.as_ptr(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_spec_matches_orb_identity_and_marker() {
        let spec = product_spec();
        assert_eq!(spec.name, "Orb");
        assert_eq!(spec.app_id, "teyd.Orb");
        assert_eq!(spec.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(WIN_INSTALL_MARKER, *b"RNWININSTALL_V1\0");
        if let Some(dir) = orb_data_dir() {
            assert_eq!(dir.file_name().and_then(|n| n.to_str()), Some("Orb"));
        }
    }
}
