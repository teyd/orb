//! Resolve identity and side effects once, before the updater or the first window.
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Stable,
    Tooling,
    DevScene,
    DevLive,
    DevSocial,
    Bench,
}

static MODE: OnceLock<Mode> = OnceLock::new();

fn resolve(args: &[String], profile: Option<&str>, tooling: bool) -> Result<Mode, &'static str> {
    let args = args
        .iter()
        .map(String::as_str)
        .take_while(|arg| *arg != "--");
    // Let Rune handle setup, uninstall and update handoffs only outside isolated profiles.
    let command = args.clone().next();
    let sandbox = args
        .filter(|arg| arg.starts_with('-'))
        .any(|arg| !match command {
            Some("--apply-update") => matches!(
                arg,
                "--apply-update"
                    | "--wait"
                    | "--root"
                    | "--staged"
                    | "--exe"
                    | "--version"
                    | "--sha256"
                    | "--updates"
                    | "--cwd"
                    | "--quiet"
                    | "--relaunch"
            ),
            Some("--uninstall") => matches!(arg, "--uninstall" | "--quiet" | "--root"),
            Some("--uninstall-cleanup") => {
                matches!(arg, "--uninstall-cleanup" | "--quiet" | "--root" | "--wait")
            }
            Some(
                "--install-windows" | "--quiet" | "--no-launch" | "--root" | "--desktop-shortcut",
            ) => matches!(
                arg,
                "--install-windows" | "--quiet" | "--no-launch" | "--root" | "--desktop-shortcut"
            ),
            _ => false,
        });
    let mode = match (sandbox, profile) {
        (false, None) => Mode::Stable,
        (false, Some("bench")) => Mode::Bench,
        (_, Some("scene")) | (true, Some("live" | "live-social" | "bench")) => Mode::DevScene,
        (false, Some("live")) => Mode::DevLive,
        (false, Some("live-social")) => Mode::DevSocial,
        (true, None) => Mode::Tooling,
        _ => return Err("Unknown ORB_DEV profile. Use scripts/dev.ps1 to start Orb Dev."),
    };
    if !tooling && !matches!(mode, Mode::Stable | Mode::Bench) {
        return Err("Orb Dev and Rune tooling require --features tooling.");
    }
    Ok(mode)
}

/// Called by the desktop entry point only. Cargo test arguments are not app flags.
pub fn initialize() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mode = resolve(
        &args,
        std::env::var("ORB_DEV").ok().as_deref(),
        cfg!(feature = "tooling"),
    )?;
    MODE.set(mode)
        .map_err(|_| "Orb runtime already initialized.")
}

fn mode() -> Mode {
    MODE.get().copied().unwrap_or(Mode::Stable)
}

pub fn is_dev() -> bool {
    matches!(
        mode(),
        Mode::DevScene | Mode::DevLive | Mode::DevSocial | Mode::Bench
    )
}

pub fn isolated() -> bool {
    mode() != Mode::Stable
}

pub fn is_offline() -> bool {
    matches!(mode(), Mode::Tooling | Mode::DevScene)
}

pub fn force_live_diagnostics() -> bool {
    matches!(mode(), Mode::DevLive | Mode::DevSocial)
}

pub fn social_actions_enabled() -> bool {
    mode() == Mode::DevSocial
}

pub fn is_benchmark() -> bool {
    mode() == Mode::Bench
}

/// Returns true when Orb Dev was launched with `ORB_DEV_SEED=1` to merge 100 mock matches,
/// players, chat messages, and social entries alongside live Riot data.
pub fn dev_seed_enabled() -> bool {
    is_dev()
        && std::env::var("ORB_DEV_SEED")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

pub fn data_dir_name() -> &'static str {
    if isolated() { "OrbDev" } else { "Orb" }
}

pub fn app_display_name() -> &'static str {
    if is_dev() { "Orb Dev" } else { crate::APP_NAME }
}

pub fn window_title() -> &'static str {
    static TITLE: OnceLock<String> = OnceLock::new();
    if !is_dev() {
        return crate::APP_NAME;
    }
    TITLE.get_or_init(|| {
        let label = if social_actions_enabled() {
            "Orb Dev · Live social actions"
        } else if force_live_diagnostics() {
            "Orb Dev · Read-only"
        } else {
            "Orb Dev"
        };
        match std::env::var("ORB_DEV_REV") {
            Ok(rev)
                if (1..=40).contains(&rev.len()) && rev.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                format!("{label} · {rev}")
            }
            _ => label.to_owned(),
        }
    })
}

pub fn single_instance_mutex_name() -> &'static str {
    match mode() {
        Mode::Stable => r"Local\OrbValorantCompanionSingleInstance",
        Mode::Bench => r"Local\OrbBenchmarkSingleInstance",
        _ => r"Local\OrbDevValorantCompanionSingleInstance",
    }
}

pub fn tray_class_name() -> &'static str {
    if is_dev() {
        "OrbDevTrayMessageWindow"
    } else {
        "OrbTrayMessageWindow"
    }
}

pub fn tray_tooltip() -> String {
    format!("{} — VALORANT Companion", window_title())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_requires_an_explicit_supported_profile() {
        assert_eq!(resolve(&[], None, false), Ok(Mode::Stable));
        assert_eq!(resolve(&[], Some("bench"), false), Ok(Mode::Bench));
        assert_eq!(resolve(&[], Some("live"), true), Ok(Mode::DevLive));
        assert_eq!(resolve(&[], Some("live-social"), true), Ok(Mode::DevSocial));
        assert!(resolve(&[], Some("live-social"), false).is_err());
        assert_eq!(resolve(&[], Some("scene"), true), Ok(Mode::DevScene));
        assert!(resolve(&[], Some("live"), false).is_err());
        assert!(resolve(&[], Some("typo"), true).is_err());
    }

    #[test]
    fn tooling_overrides_live_and_never_falls_back_to_stable() {
        for flag in [
            "--script",
            "--rune-snap=out.png",
            "--list-scenes",
            "--tree",
            "-h",
            "--future-flag",
        ]
        .into_iter()
        .chain(rune::tooling::flags().iter().map(|spec| spec.name))
        {
            let args = [flag.to_owned()];
            assert_eq!(resolve(&args, None, true), Ok(Mode::Tooling));
            assert_eq!(resolve(&args, Some("live"), true), Ok(Mode::DevScene));
            assert_eq!(
                resolve(&args, Some("live-social"), true),
                Ok(Mode::DevScene)
            );
            assert!(resolve(&args, None, false).is_err());
        }
    }

    #[test]
    fn windows_setup_and_cleanup_are_available_only_to_stable() {
        for args in [
            vec!["--quiet", "--no-launch", "--root", "dir"],
            vec!["--uninstall", "--quiet"],
            vec![
                "--uninstall-cleanup",
                "--wait",
                "123",
                "--root",
                "dir",
                "--quiet",
            ],
        ] {
            let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(resolve(&args, None, false), Ok(Mode::Stable));
            assert_ne!(resolve(&args, Some("live"), true), Ok(Mode::Stable));
        }
        assert!(resolve(&["--uninstall".into(), "--snap".into()], None, false).is_err());
    }

    #[test]
    fn updater_arguments_and_separator_are_not_scene_flags() {
        let args = [
            "--apply-update",
            "--wait",
            "123",
            "--staged",
            "dir",
            "--relaunch",
            "--",
            "--scene",
        ]
        .map(str::to_owned);
        assert_eq!(resolve(&args, None, false), Ok(Mode::Stable));
        let mixed = ["--apply-update".to_owned(), "--script".to_owned()];
        assert_eq!(resolve(&mixed, None, true), Ok(Mode::Tooling));
    }
}
