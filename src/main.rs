use std::time::Duration;

use rune::{App, AppSpec, ColorScheme, CpuFirst, WindowBackdrop, WindowOptions};
use orb::config::ConfigFile;
use orb::models::WindowMaterial;
use orb::platform::acquire_single_instance_guard;
use orb::ui::state::{SCENES, AppState};
use orb::ui::{on_key, poll, setup, view};

fn main() {
    // Velopack hook must run first on Windows packaged builds.
    velopack::VelopackApp::build().run();

    // Allow headless --snap / --scene runs alongside a running instance.
    let is_headless = std::env::args().any(|a| a == "--snap" || a == "--scene" || a == "--tree");
    if !is_headless && !acquire_single_instance_guard() {
        return;
    }

    if !is_headless {
        rune::set_app_icon_resource(1);
    }

    let _logs = (!is_headless).then(orb::diagnostics::install);

    // Load only the lightweight TOML settings before Frame 1 so typography, density, and
    // window material land on Frame 1 while SQLite/migration/Riot services start in `on_ready`.
    let cfg_file = ConfigFile::default_file();
    let config_path_display = cfg_file.path().display().to_string();
    let settings = if is_headless {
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

    let mut spec = AppSpec::new(orb::APP_NAME, (1280.0, 800.0), AppState::default, view);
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
        .on_rest(|s: &mut AppState, _| {
            s.on_rest_cleanup();
            false
        });

    let handle = app.handle();
    app.on_ready(move |_| {
        handle.update(|s: &mut AppState, _| {
            s.start_background_services();
        });
    })
    .run();
}
