use rune::{App, AppSpec, ColorScheme};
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
        orb::migration::import_legacy_data().expect("Failed to import existing user data");
        rune::set_app_icon_resource(1);
    }

    let _logs = (!is_headless).then(orb::diagnostics::install);

    let mut spec = AppSpec::new(orb::APP_NAME, (1280.0, 800.0), AppState::default, view);
    spec.min_size = Some((1200.0, 680.0));
    spec.scenes = SCENES;
    spec.setup = Some(setup);
    spec.poll = Some(poll);
    spec.on_key = Some(on_key);
    spec.fonts = rune_theme_opencode::FONTS;
    spec.families = rune_theme_opencode::FAMILIES;

    App::new(spec)
        .color_scheme(ColorScheme::Dark)
        .run();
}
