use rune::{App, AppSpec, ColorScheme};
use spot::platform::acquire_single_instance_guard;
use spot::ui::state::{SCENES, SpotApp};
use spot::ui::{on_key, poll, setup, view};

fn main() {
    // Velopack hook must run first on Windows packaged builds.
    velopack::VelopackApp::build().run();

    // Allow headless --snap / --scene runs alongside a running instance.
    let is_headless = std::env::args().any(|a| a == "--snap" || a == "--scene" || a == "--tree");
    if !is_headless && !acquire_single_instance_guard() {
        return;
    }

    let _logs = (!is_headless).then(spot::diagnostics::install);

    let mut spec = AppSpec::new("Spot", (1280.0, 800.0), SpotApp::default, view);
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
