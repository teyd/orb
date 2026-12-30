//! Runtime mode, identity, and path isolation for Orb Stable, Orb Dev (`scene`, `live`, `bench`),
//! and standalone Rune tooling runs.

use std::sync::OnceLock;

/// High-level runtime mode resolved once from process arguments, environment, and compile features.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeMode {
    /// Production Orb desktop session.
    Stable,
    /// Standalone Rune CLI tooling invocation (`--snap`, `--scene`, `--tree`, etc.) without `ORB_DEV`.
    Tooling,
    /// `ORB_DEV=scene` (requires `feature = "tooling"`), or `ORB_DEV` combined with Rune tooling flags.
    DevScene,
    /// `ORB_DEV=live` (requires `feature = "tooling"`): read-only real Riot session with diagnostics and dev capture on.
    DevLive,
    /// `ORB_DEV=bench` (allowed with or without `feature = "tooling"`): stable startup logic with OrbDev isolation and read-only Riot.
    DevBench,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub mode: RuntimeMode,
    pub has_tooling_flags: bool,
    pub dev_rev: Option<String>,
    pub window_title: String,
}

/// Complete list of Rune CLI tooling flags (including experimental and hot flags) so tooling
/// invocations are always recognized even when compiled without `--features tooling`.
const RUNE_TOOLING_FLAGS: &[&str] = &[
    "--hot",
    "--snap-on-patch",
    "--hot-control",
    "--snap",
    "--plan",
    "--scene",
    "--stage-only",
    "--seekable",
    "--video-fps",
    "--until-idle",
    "--max-duration",
    "--clip-out",
    "--json",
    "--list-stories",
    "--inspect-socket",
    "--inspect-background",
    "--list-scenes",
    "--playground",
    "--variant",
    "--whole-window",
    "--settle",
    "--at",
    "--size",
    "--stage",
    "--scale",
    "--theme",
    "--prefer",
    "--text-scale",
    "--scroll-bars",
    "--font-smoothing",
    "--script",
    "--frames",
    "--start",
    "--fps",
    "--shutter",
    "--out",
    "--video",
    "--codec",
    "--prores",
    "--crf",
    "--bitrate",
    "--duration",
    "--keys",
    "--keys-theme",
    "--pointer",
    "--desktop",
    "--strip",
    "--crop",
    "--every",
    "--cols",
    "--tree",
    "--tree-at",
    "--html",
    "--html-widths",
    "--html-template",
    "--trace",
    "--trace-all",
    "--native",
    "--realtime",
    "--window-script",
    "--first-pixels",
    "--window",
    "--list-windows",
    "--chrome",
    "--cpu-boot",
    "--cpu-boot-threads",
    "--help",
    "-h",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DevEnv {
    Scene,
    Live,
    Bench,
}

fn parse_dev_env(raw: Option<&str>, tooling_feature: bool) -> Option<DevEnv> {
    let val = raw?.trim();
    if val.eq_ignore_ascii_case("bench") {
        return Some(DevEnv::Bench);
    }
    if !tooling_feature {
        return None;
    }
    if val.eq_ignore_ascii_case("scene") {
        Some(DevEnv::Scene)
    } else if val.eq_ignore_ascii_case("live") {
        Some(DevEnv::Live)
    } else {
        None
    }
}

fn sanitize_dev_rev(raw: Option<&str>) -> Option<String> {
    let cleaned: String = raw?
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(32)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Returns true if a single CLI argument matches any Rune tooling flag (including `--rune-*`
/// prefixed forms, `-h`, and `--flag=value` syntax).
pub fn is_rune_tooling_arg(arg: &str) -> bool {
    let flag = arg.split_once('=').map_or(arg, |(k, _)| k);
    if flag.is_empty() {
        return false;
    }
    if rune::tooling::flags().iter().any(|spec| {
        spec.name == flag
            || spec.short == Some(flag)
            || flag
                .strip_prefix("--rune-")
                .is_some_and(|rest| spec.name.strip_prefix("--") == Some(rest))
    }) {
        return true;
    }
    if RUNE_TOOLING_FLAGS.contains(&flag) {
        return true;
    }
    if let Some(rest) = flag.strip_prefix("--rune-") {
        return RUNE_TOOLING_FLAGS
            .iter()
            .any(|known| known.strip_prefix("--") == Some(rest));
    }
    false
}

/// Returns true if any argument before `--` is a Rune tooling flag.
pub fn has_rune_tooling_flags<S: AsRef<str>>(args_after_exe: &[S]) -> bool {
    args_after_exe
        .iter()
        .map(AsRef::as_ref)
        .take_while(|arg| *arg != "--")
        .any(is_rune_tooling_arg)
}

/// Pure resolver for runtime configuration (used by `current()` and unit tests).
pub fn resolve_runtime<S: AsRef<str>>(
    args_after_exe: &[S],
    orb_dev: Option<&str>,
    orb_dev_rev: Option<&str>,
    tooling_feature: bool,
) -> RuntimeConfig {
    let has_tooling_flags = has_rune_tooling_flags(args_after_exe);
    let dev_env = parse_dev_env(orb_dev, tooling_feature);

    let mode = if has_tooling_flags {
        if dev_env.is_some() {
            RuntimeMode::DevScene
        } else {
            RuntimeMode::Tooling
        }
    } else {
        match dev_env {
            Some(DevEnv::Scene) => RuntimeMode::DevScene,
            Some(DevEnv::Live) => RuntimeMode::DevLive,
            Some(DevEnv::Bench) => RuntimeMode::DevBench,
            None => RuntimeMode::Stable,
        }
    };

    let is_dev_mode = matches!(
        mode,
        RuntimeMode::DevScene | RuntimeMode::DevLive | RuntimeMode::DevBench
    );
    let dev_rev = if is_dev_mode {
        sanitize_dev_rev(orb_dev_rev)
    } else {
        None
    };
    let window_title = if is_dev_mode {
        match &dev_rev {
            Some(rev) => format!("Orb Dev · {rev}"),
            None => "Orb Dev".to_string(),
        }
    } else {
        crate::APP_NAME.to_string()
    };

    RuntimeConfig {
        mode,
        has_tooling_flags,
        dev_rev,
        window_title,
    }
}

impl RuntimeConfig {
    pub fn is_dev(&self) -> bool {
        matches!(
            self.mode,
            RuntimeMode::DevScene | RuntimeMode::DevLive | RuntimeMode::DevBench
        )
    }

    pub fn is_tooling(&self) -> bool {
        matches!(self.mode, RuntimeMode::Tooling | RuntimeMode::DevScene)
    }

    pub fn read_only(&self) -> bool {
        !matches!(self.mode, RuntimeMode::Stable)
    }

    pub fn is_offline(&self) -> bool {
        matches!(self.mode, RuntimeMode::Tooling | RuntimeMode::DevScene)
    }

    pub fn force_live_diagnostics(&self) -> bool {
        matches!(self.mode, RuntimeMode::DevLive)
    }

    pub fn data_dir_name(&self) -> &'static str {
        if self.is_dev() { "OrbDev" } else { "Orb" }
    }

    pub fn app_display_name(&self) -> &'static str {
        if self.is_dev() { "Orb Dev" } else { crate::APP_NAME }
    }

    pub fn single_instance_mutex_name(&self) -> &'static str {
        if self.is_dev() {
            "Local\\OrbDevValorantCompanionSingleInstance"
        } else {
            "Local\\OrbValorantCompanionSingleInstance"
        }
    }

    pub fn tray_class_name(&self) -> &'static str {
        if self.is_dev() {
            "OrbDevTrayMessageWindow"
        } else {
            "OrbTrayMessageWindow"
        }
    }

    pub fn tray_tooltip(&self) -> String {
        format!("{} — VALORANT Companion", self.window_title)
    }
}

static RUNTIME: OnceLock<RuntimeConfig> = OnceLock::new();

pub fn current() -> &'static RuntimeConfig {
    RUNTIME.get_or_init(|| {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let orb_dev = std::env::var("ORB_DEV").ok();
        let orb_dev_rev = std::env::var("ORB_DEV_REV").ok();
        resolve_runtime(
            &args,
            orb_dev.as_deref(),
            orb_dev_rev.as_deref(),
            cfg!(feature = "tooling"),
        )
    })
}

/// True when running in any Orb Dev mode (`ORB_DEV=scene`, `live`, or `bench`).
pub fn is_dev() -> bool {
    current().is_dev()
}

/// True when running a Rune tooling or scene sandbox invocation (standalone or via `ORB_DEV=scene`).
pub fn is_tooling() -> bool {
    current().is_tooling()
}

/// True whenever Riot mutations, launches, account switches, updates, and OS side effects are blocked.
pub fn read_only() -> bool {
    current().read_only()
}

/// True when background services, networking, live config persistence, and Riot monitoring are disabled.
pub fn is_offline() -> bool {
    current().is_offline()
}

/// True when process CLI arguments contain any Rune tooling flag before `--`.
pub fn has_tooling_cli_flags() -> bool {
    current().has_tooling_flags
}

/// True only in `ORB_DEV=live`, where diagnostic logging and sanitized dev capture are forced on.
pub fn force_live_diagnostics() -> bool {
    current().force_live_diagnostics()
}

/// Directory name under `%APPDATA%` and `%LOCALAPPDATA%` (`"Orb"` in stable, `"OrbDev"` in dev).
pub fn data_dir_name() -> &'static str {
    current().data_dir_name()
}

/// Short product name (`"Orb"` in stable, `"Orb Dev"` in dev).
pub fn app_display_name() -> &'static str {
    current().app_display_name()
}

/// Main window title (`"Orb"`, `"Orb Dev"`, or `"Orb Dev · <rev>"`).
pub fn window_title() -> &'static str {
    current().window_title.as_str()
}

/// Win32 single-instance mutex name (isolated for Orb Dev).
pub fn single_instance_mutex_name() -> &'static str {
    current().single_instance_mutex_name()
}

/// Win32 tray message window class name (isolated for Orb Dev).
pub fn tray_class_name() -> &'static str {
    current().tray_class_name()
}

/// Win32 tray tooltip text.
pub fn tray_tooltip() -> String {
    current().tray_tooltip()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_is_default_when_no_flags_or_env() {
        let cfg = resolve_runtime::<&str>(&[], None, None, false);
        assert_eq!(cfg.mode, RuntimeMode::Stable);
        assert!(!cfg.is_dev());
        assert!(!cfg.is_tooling());
        assert!(!cfg.read_only());
        assert!(!cfg.is_offline());
        assert!(!cfg.force_live_diagnostics());
        assert_eq!(cfg.data_dir_name(), "Orb");
        assert_eq!(cfg.window_title, "Orb");
        assert_eq!(
            cfg.single_instance_mutex_name(),
            "Local\\OrbValorantCompanionSingleInstance"
        );
        assert_eq!(cfg.tray_class_name(), "OrbTrayMessageWindow");
    }

    #[test]
    fn dev_scene_and_live_require_tooling_feature_while_bench_always_works() {
        // Without tooling feature: scene and live are disabled (fall back to Stable).
        let scene_no_feat = resolve_runtime::<&str>(&[], Some("scene"), Some("abc123"), false);
        assert_eq!(scene_no_feat.mode, RuntimeMode::Stable);
        assert!(!scene_no_feat.is_dev());
        assert_eq!(scene_no_feat.window_title, "Orb");

        let live_no_feat = resolve_runtime::<&str>(&[], Some("live"), Some("abc123"), false);
        assert_eq!(live_no_feat.mode, RuntimeMode::Stable);
        assert!(!live_no_feat.is_dev());

        // Bench works even without tooling feature.
        let bench_no_feat = resolve_runtime::<&str>(&[], Some("bench"), Some("deadbeef"), false);
        assert_eq!(bench_no_feat.mode, RuntimeMode::DevBench);
        assert!(bench_no_feat.is_dev());
        assert!(!bench_no_feat.is_tooling());
        assert!(bench_no_feat.read_only());
        assert!(!bench_no_feat.is_offline());
        assert!(!bench_no_feat.force_live_diagnostics());
        assert_eq!(bench_no_feat.data_dir_name(), "OrbDev");
        assert_eq!(bench_no_feat.window_title, "Orb Dev · deadbeef");
        assert_eq!(
            bench_no_feat.single_instance_mutex_name(),
            "Local\\OrbDevValorantCompanionSingleInstance"
        );
        assert_eq!(bench_no_feat.tray_class_name(), "OrbDevTrayMessageWindow");
    }

    #[test]
    fn dev_live_and_scene_behave_per_contract_with_tooling_feature() {
        let live = resolve_runtime::<&str>(&[], Some("live"), None, true);
        assert_eq!(live.mode, RuntimeMode::DevLive);
        assert!(live.is_dev());
        assert!(!live.is_tooling());
        assert!(live.read_only());
        assert!(!live.is_offline());
        assert!(live.force_live_diagnostics());
        assert_eq!(live.window_title, "Orb Dev");
        assert_eq!(live.data_dir_name(), "OrbDev");

        let scene = resolve_runtime(&["--scene", "ingame"], Some("scene"), Some("a1b2c3d"), true);
        assert_eq!(scene.mode, RuntimeMode::DevScene);
        assert!(scene.is_dev());
        assert!(scene.is_tooling());
        assert!(scene.read_only());
        assert!(scene.is_offline());
        assert!(!scene.force_live_diagnostics());
        assert_eq!(scene.window_title, "Orb Dev · a1b2c3d");
        assert_eq!(scene.data_dir_name(), "OrbDev");
    }

    #[test]
    fn standalone_rune_tooling_flags_are_sandboxed_without_orb_dev() {
        for argv in [
            &["--snap", "out.png"][..],
            &["--scene", "menu"][..],
            &["--tree", "tree.json"][..],
            &["--script", "steps.json"][..],
            &["--list-scenes"][..],
            &["--html", "out.html"][..],
            &["--playground"][..],
            &["--video", "out.mp4"][..],
            &["--inspect-socket", "sock"][..],
            &["--list-windows"][..],
            &["--help"][..],
            &["-h"][..],
            &["--rune-snap=out.png"][..],
            &["--rune-tree", "t.json"][..],
        ] {
            let cfg = resolve_runtime(argv, None, None, true);
            assert_eq!(cfg.mode, RuntimeMode::Tooling, "failed for {argv:?}");
            assert!(cfg.has_tooling_flags, "failed for {argv:?}");
            assert!(cfg.is_tooling(), "failed for {argv:?}");
            assert!(cfg.read_only(), "failed for {argv:?}");
            assert!(cfg.is_offline(), "failed for {argv:?}");
            assert!(!cfg.is_dev(), "failed for {argv:?}");
        }

        // Flags after `--` are not Rune tooling flags.
        let after_sep = resolve_runtime(&["--", "--snap", "out.png"], None, None, true);
        assert_eq!(after_sep.mode, RuntimeMode::Stable);
        assert!(!after_sep.has_tooling_flags);

        // `--version` and `--apply-update` are not Rune tooling flags.
        let ver = resolve_runtime(&["--version"], None, None, true);
        assert_eq!(ver.mode, RuntimeMode::Stable);
        let apply = resolve_runtime(&["--apply-update"], None, None, true);
        assert_eq!(apply.mode, RuntimeMode::Stable);
    }

    #[test]
    fn tooling_flags_override_live_into_offline_dev_scene() {
        let cfg = resolve_runtime(&["--snap", "out.png"], Some("live"), Some("r1"), true);
        assert_eq!(cfg.mode, RuntimeMode::DevScene);
        assert!(cfg.is_dev());
        assert!(cfg.is_tooling());
        assert!(cfg.is_offline());
        assert!(cfg.read_only());
        assert!(!cfg.force_live_diagnostics());
    }

    #[test]
    fn dev_rev_is_sanitized_and_ignored_in_stable() {
        let rev_ctrl = resolve_runtime::<&str>(&[], Some("bench"), Some("  ab\ncd\t12  "), false);
        assert_eq!(rev_ctrl.window_title, "Orb Dev · abcd12");

        let rev_empty = resolve_runtime::<&str>(&[], Some("bench"), Some("   "), false);
        assert_eq!(rev_empty.window_title, "Orb Dev");

        let stable = resolve_runtime::<&str>(&[], None, Some("abc123"), true);
        assert_eq!(stable.window_title, "Orb");
        assert_eq!(stable.dev_rev, None);
    }
}
