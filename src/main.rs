use rune::{App, AppSpec, ColorScheme, Cx, El, el, text};

#[derive(Default)]
struct SpotApp;

fn view(_state: &SpotApp, _cx: &mut Cx<SpotApp>) -> El {
    el().child(text("Spot"))
}

fn main() {
    // Velopack hook must run first on Windows packaged builds.
    velopack::VelopackApp::build().run();

    let mut spec = AppSpec::new("Spot", (1280.0, 800.0), SpotApp::default, view);
    spec.min_size = Some((960.0, 640.0));

    App::new(spec)
        .color_scheme(ColorScheme::Dark)
        .run();
}
