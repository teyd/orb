use std::path::PathBuf;
use std::sync::Arc;

use rune_update::config::UpdaterConfig;
use rune_update::feed::GitHubReleasesFeed;
use rune_update::platform::{Platform, PlatformBuilder};
use rune_update::trust::{SignatureMode, TrustPolicy};
use serde::Deserialize;

pub const UPDATE_FEED_URL: &str = "https://github.com/teyd/orb/releases/latest/download";
pub const RELEASES_PAGE_URL: &str = "https://github.com/teyd/orb/releases/latest";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
        installed: bool,
    },
    Downloading {
        version: String,
        percent: u8,
    },
    ReadyToRestart {
        version: String,
    },
    Error(String),
}

impl UpdateState {
    pub fn summary_text(&self) -> String {
        match self {
            Self::Idle => format!(
                "Version {} · Click Check for Updates",
                env!("CARGO_PKG_VERSION")
            ),
            Self::UpToDate => format!("Up to date ({})", env!("CARGO_PKG_VERSION")),
            Self::Checking => "Checking for updates…".to_string(),
            Self::Available {
                version,
                installed: true,
            } => format!("Update v{version} available"),
            Self::Available {
                version,
                installed: false,
            } => format!("Update v{version} available (portable build — download from GitHub)"),
            Self::Downloading { version, percent } => {
                format!("Downloading v{version}… {percent}%")
            }
            Self::ReadyToRestart { version } => {
                format!("Update v{version} downloaded — restart Orb to finish updating")
            }
            Self::Error(msg) => msg.clone(),
        }
    }
}

/// Handle to a checked `rune-update` candidate ready to stage and install.
#[derive(Clone)]
pub struct PendingUpdate {
    pub version: String,
    platform: Arc<dyn Platform>,
}

/// Local data directory for `rune-update` state, staging, and apply handoff.
pub fn updater_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(crate::runtime::data_dir_name()).join("updates")
}

fn build_platform() -> Option<Arc<dyn Platform>> {
    let exe = std::env::current_exe().ok()?;
    let trust = TrustPolicy {
        signature_mode: SignatureMode::WhenPresent,
        ..Default::default()
    };
    let config = UpdaterConfig::new("Orb", env!("CARGO_PKG_VERSION"))
        .with_updates_dir(updater_data_dir())
        .with_user_agent(format!("Orb/{}", env!("CARGO_PKG_VERSION")))
        .with_trust(trust);
    let feed = Arc::new(GitHubReleasesFeed::latest_download("teyd", "orb"));
    PlatformBuilder::new(exe, config).feed(feed).build()
}

#[derive(Deserialize)]
struct LatestManifest {
    #[serde(default)]
    version: String,
}

pub fn parse_semver_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().trim_start_matches('v');
    let core = clean.split('-').next().unwrap_or(clean);
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(remote: &str, local: &str) -> bool {
    match (parse_semver_tuple(remote), parse_semver_tuple(local)) {
        (Some(r), Some(l)) => r > l,
        _ => false,
    }
}

async fn check_portable_feed(http: &reqwest::Client) -> UpdateState {
    let url = format!("{UPDATE_FEED_URL}/latest.json");
    let resp = match http
        .get(&url)
        .header(
            reqwest::header::USER_AGENT,
            format!("Orb/{}", env!("CARGO_PKG_VERSION")),
        )
        .timeout(std::time::Duration::from_secs(12))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return UpdateState::Error(format!("Could not reach GitHub Releases: {e}")),
    };
    if !resp.status().is_success() {
        return UpdateState::Error(format!(
            "Update feed returned HTTP {}",
            resp.status().as_u16()
        ));
    }
    let manifest: LatestManifest = match resp.json().await {
        Ok(f) => f,
        Err(e) => return UpdateState::Error(format!("Invalid release manifest: {e}")),
    };

    if is_newer_version(&manifest.version, env!("CARGO_PKG_VERSION")) {
        UpdateState::Available {
            version: manifest.version,
            installed: false,
        }
    } else {
        UpdateState::UpToDate
    }
}

/// Check for updates using `rune-update` (`GitHubReleasesFeed`), falling back to a read-only
/// `latest.json` check on portable / dev builds.
pub async fn check_for_updates(http: &reqwest::Client) -> (UpdateState, Option<PendingUpdate>) {
    if crate::runtime::is_dev() || crate::runtime::is_tooling() {
        return (
            UpdateState::Error("Updates are disabled in Orb Dev.".to_string()),
            None,
        );
    }
    let native_res = tokio::task::spawn_blocking(|| {
        let platform = build_platform()?;
        match platform.check() {
            Ok(Some(rune_update::machine::Target::Installed(version))) => Some((
                UpdateState::ReadyToRestart {
                    version: version.clone(),
                },
                Some(PendingUpdate { version, platform }),
            )),
            Ok(Some(rune_update::machine::Target::Restart(version))) => {
                if platform.has_staged() {
                    Some((
                        UpdateState::ReadyToRestart {
                            version: version.clone(),
                        },
                        Some(PendingUpdate { version, platform }),
                    ))
                } else {
                    Some((
                        UpdateState::Available {
                            version: version.clone(),
                            installed: true,
                        },
                        Some(PendingUpdate { version, platform }),
                    ))
                }
            }
            Ok(Some(rune_update::machine::Target::External { version, .. })) => Some((
                UpdateState::Available {
                    version,
                    installed: false,
                },
                None,
            )),
            Ok(None) => Some((UpdateState::UpToDate, None)),
            Err(e) => Some((UpdateState::Error(format!("Update check failed: {e}")), None)),
        }
    })
    .await
    .ok()
    .flatten();

    if let Some(res) = native_res {
        res
    } else {
        (check_portable_feed(http).await, None)
    }
}

/// Download and stage a `rune-update` payload in the background, reporting percentage progress.
pub fn download_update_blocking(
    info: &PendingUpdate,
    on_progress: impl Fn(u8) + Send + Sync + 'static,
) -> Result<String, String> {
    if crate::runtime::is_dev() || crate::runtime::is_tooling() {
        return Err("Updates are disabled in Orb Dev.".to_string());
    }
    let last = std::sync::atomic::AtomicU8::new(u8::MAX);
    let report = move |_step: rune_update::platform::StageStep, done: u64, total: u64| {
        if let Some(raw_pct) = done.saturating_mul(100).checked_div(total) {
            let pct = raw_pct.min(100) as u8;
            if last.swap(pct, std::sync::atomic::Ordering::Relaxed) != pct {
                on_progress(pct);
            }
        }
    };
    info.platform
        .stage(&report)
        .map_err(|e| format!("Update download failed: {e}"))?;
    Ok(info.version.clone())
}

/// Apply a staged `rune-update` bundle and restart Orb.
pub fn apply_update_and_restart_blocking(info: Option<&PendingUpdate>) -> Result<(), String> {
    if crate::runtime::is_dev() || crate::runtime::is_tooling() {
        return Err("Updates are disabled in Orb Dev.".to_string());
    }
    let Some(info) = info else {
        return Err("No downloaded update is ready to install.".to_string());
    };
    info.platform
        .install()
        .map_err(|e| format!("Failed to apply update: {e}"))?;
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer_version("0.5.3", "0.5.2"));
        assert!(is_newer_version("v0.6.0", "0.5.9"));
        assert!(!is_newer_version("0.5.2", "0.5.2"));
        assert!(!is_newer_version("0.5.1", "0.5.2"));
    }
}
