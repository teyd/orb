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

    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("spot=info,warn")),
        )
        .try_init();

    let mut spec = AppSpec::new("Spot", (1280.0, 800.0), SpotApp::default, view);
    spec.min_size = Some((960.0, 640.0));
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
