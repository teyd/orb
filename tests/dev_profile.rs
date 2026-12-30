//! Exercise the real path resolvers without starting a GUI or the Riot service.
use std::{fs, path::PathBuf, process::Command};

use orb::config::ConfigFile;
use orb::dev_capture::DevCaptureRecorder;
use orb::riot::{local::LockfileData, static_data::StaticCatalog};
use orb::storage::Storage;
use orb::{runtime, updater};

#[test]
fn isolated_profile() {
    // Each child has its own environment and runtime singleton. Never change a threaded
    // test runner's APPDATA or access the signed-in user's credentials.
    if let Some(root) = std::env::var_os("ORB_TEST_PROFILE_ROOT") {
        let root = PathBuf::from(root);
        assert_eq!(std::env::var_os("APPDATA").unwrap(), root.join("roaming"));
        assert_eq!(
            std::env::var_os("LOCALAPPDATA").unwrap(),
            root.join("local")
        );
        runtime::initialize().unwrap();
        assert!(runtime::read_only());
        let live = std::env::var("ORB_DEV").unwrap() == "live";
        assert_eq!(runtime::force_live_diagnostics(), live);
        let local = root.join("local/OrbDev");
        assert_eq!(
            ConfigFile::default_path(),
            root.join("roaming/OrbDev/config.toml")
        );
        assert_eq!(Storage::default_db_path(), local.join("data.db"));
        assert_eq!(
            DevCaptureRecorder::default_db_path(),
            local.join("dev_capture.db")
        );
        assert_eq!(StaticCatalog::assets_root_dir(), local.join("assets"));
        assert_eq!(updater::updater_data_dir(), local.join("updates"));
        assert!(LockfileData::default_path().starts_with(root.join("local/Riot Games")));
        assert_ne!(
            runtime::single_instance_mutex_name(),
            r"Local\OrbValorantCompanionSingleInstance"
        );
        let settings = ConfigFile::default_file().load_or_create().unwrap();
        assert!(!settings.autostart && !settings.auto_updates);
        assert_eq!(settings.dev_capture_enabled, live);
        if live {
            assert!(settings.logging_enabled());
            let _capture = DevCaptureRecorder::open_default().unwrap();
            let _guard = orb::diagnostics::install();
            assert!(orb::diagnostics::configure(true));
            assert!(local.join("logs").exists());
        }
        let _storage = Storage::open_default().unwrap();
        assert!(local.join("data.db").is_file());
        return;
    }

    let root = std::env::temp_dir().join(format!("orb-profile-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(root.join("roaming/Spot")).unwrap();
    fs::write(root.join("roaming/Spot/config.toml"), "invalid legacy data").unwrap();
    let profile = if cfg!(feature = "tooling") {
        "live"
    } else {
        "bench"
    };
    let status = Command::new(std::env::current_exe().unwrap())
        .env("ORB_TEST_PROFILE_ROOT", &root)
        .env("ORB_DEV", profile)
        .env("APPDATA", root.join("roaming"))
        .env("LOCALAPPDATA", root.join("local"))
        .status()
        .unwrap();
    assert!(status.success());
    assert!(!root.join("roaming/Orb").exists());
    assert!(!root.join("local/Orb").exists());
    fs::remove_dir_all(&root).unwrap();
}
