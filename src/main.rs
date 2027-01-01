use std::time::Duration;

use orb::config::ConfigFile;
use orb::models::WindowMaterial;
use orb::platform::acquire_single_instance_guard;
use orb::ui::state::{AppState, SCENES};
use orb::ui::{on_key, poll, setup, view};
use rune::{App, AppSpec, CloseResponse, ColorScheme, CpuFirst, WindowBackdrop, WindowOptions};

fn main() {
    // Fast-path `--version` used by `rune-update` to verify replacement binaries on Windows.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{} {}", orb::APP_NAME, env!("CARGO_PKG_VERSION"));
        return;
    }

    // Recognize all Rune tooling CLI flags before any updater handoff, mutex, logging, or config I/O.
    if let Err(message) = orb::runtime::initialize() {
        eprintln!("{message}");
        std::process::exit(2);
    }

    let tooling_run = orb::runtime::is_offline();

    // Handle out-of-process `rune-update --apply-update` handoff before GUI startup (stable only).
    if !orb::runtime::isolated() {
        rune_update::apply::run_if_asked(|| Some(orb::updater::updater_data_dir()));
    }

    // A Rune scene can open a native window, so always register the embedded icon.
    rune::set_app_icon_resource(1);

    if !tooling_run && !acquire_single_instance_guard() {
        return;
    }

    let _logs = (!tooling_run).then(orb::diagnostics::install);

    // Load only the lightweight TOML settings before Frame 1 so typography, density, and
    // window material land on Frame 1 while SQLite/migration/Riot services start in `on_ready`.
    let cfg_file = ConfigFile::default_file();
    let config_path_display = cfg_file.path().display().to_string();
    let settings = if tooling_run {
        orb::models::AppSettings::default()
    } else {
        cfg_file.load_or_create().unwrap_or_default()
    };
    let use_mica = settings.window_material == WindowMaterial::Mica;
    let initial_backdrop = if use_mica {
        WindowBackdrop::Mica
    } else {
        WindowBackdrop::None
    };

    let mut spec = AppSpec::new(
        orb::runtime::window_title(),
        (1280.0, 800.0),
        AppState::default,
        view,
    );
    spec.min_size = Some((1200.0, 680.0));
    spec.scenes = SCENES;
    spec.setup = Some(setup);
    spec.poll = Some(poll);
    spec.on_key = Some(on_key);
    spec.fonts = rune_theme_opencode::FONTS;
    spec.families = rune_theme_opencode::FAMILIES;

    // Keep opaque Solid Dark windows on Rune's native SIMD CpuPainter (zero DX12 driver load,
    // zero VRAM contention with VALORANT, ~8x lower RAM), while transparent Mica windows open
    // directly on native DX12 DirectComposition.
    let app = App::new(spec)
        .init(move || AppState::from_settings(settings, config_path_display))
        .cpu_first(CpuFirst::Only)
        .color_scheme(ColorScheme::Dark)
        .window_options(WindowOptions::default().transparent(use_mica))
        .window_backdrop(initial_backdrop)
        .task_pool_keep_threads(0)
        .release_gpu_when_minimized(Duration::from_secs(5))
        .on_close_request(|s: &mut AppState, _| {
            if s.settings.close_to_tray
                && let Some(tray) = &s.tray_handle
            {
                tray.hide_main_window();
                return CloseResponse::Defer;
            }
            CloseResponse::Close
        })
        .on_rest(|s: &mut AppState, _| {
            s.on_rest_cleanup();
            false
        });

    #[cfg(feature = "perf-monitor")]
    let app = orb::ui::monitor_frames(app);
    let handle = app.handle();
    let focus_handle = app.handle();
    app.on_window_focus(move |event| {
        let focused = event.focused();
        focus_handle.update(move |s: &mut AppState, _| s.set_sync_focus(focused));
    })
    .on_ready(move |_| {
        if !orb::runtime::is_offline() {
            handle.update(|s: &mut AppState, _| {
                s.start_background_services();
            });
        }
    })
    .run();
}
