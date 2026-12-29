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
            Self::Idle => format!("Version {} · click Check for Updates", env!("CARGO_PKG_VERSION")),
            Self::UpToDate => {
                format!("Up to date ({})", env!("CARGO_PKG_VERSION"))
            }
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
                format!("v{version} downloaded — restart Orb to finish updating")
            }
            Self::Error(msg) => msg.clone(),
        }
    }
}

#[derive(Deserialize)]
struct ReleaseFeed {
    #[serde(rename = "Assets", default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    #[serde(rename = "Type", default)]
    kind: String,
    #[serde(rename = "Version", default)]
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
    let url = format!("{UPDATE_FEED_URL}/releases.win-x64.json");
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
    let feed: ReleaseFeed = match resp.json().await {
        Ok(f) => f,
        Err(e) => return UpdateState::Error(format!("Invalid release feed: {e}")),
    };
    let best = feed
        .assets
        .iter()
        .filter(|a| a.kind.eq_ignore_ascii_case("Full") || a.kind.is_empty())
        .filter_map(|a| parse_semver_tuple(&a.version).map(|t| (t, a.version.as_str())))
        .max_by_key(|(t, _)| *t);

    if let Some((_, version)) = best
        && is_newer_version(version, env!("CARGO_PKG_VERSION"))
    {
        UpdateState::Available {
            version: version.to_string(),
            installed: false,
        }
    } else {
        UpdateState::UpToDate
    }
}

/// Check for updates using Velopack when installed, or fall back to checking the GitHub
/// `releases.win-x64.json` feed for portable / dev builds.
pub async fn check_for_updates(http: &reqwest::Client) -> (UpdateState, Option<velopack::UpdateInfo>) {
    let velopack_res = tokio::task::spawn_blocking(|| {
        let source = velopack::sources::HttpSource::new(UPDATE_FEED_URL);
        let um = velopack::UpdateManager::new(source, None, None).ok()?;
        if let Some(pending) = um.get_update_pending_restart() {
            return Some((
                UpdateState::ReadyToRestart {
                    version: pending.Version,
                },
                None,
            ));
        }
        match um.check_for_updates() {
            Ok(velopack::UpdateCheck::UpdateAvailable(info)) => {
                let version = info.TargetFullRelease.Version.clone();
                Some((
                    UpdateState::Available {
                        version,
                        installed: true,
                    },
                    Some(*info),
                ))
            }
            Ok(velopack::UpdateCheck::NoUpdateAvailable | velopack::UpdateCheck::RemoteIsEmpty) => {
                Some((UpdateState::UpToDate, None))
            }
            Err(e) => Some((UpdateState::Error(format!("Update check failed: {e}")), None)),
        }
    })
    .await
    .ok()
    .flatten();

    if let Some(res) = velopack_res {
        res
    } else {
        (check_portable_feed(http).await, None)
    }
}

/// Download a Velopack update in the background and report percentage progress.
pub fn download_update_blocking(
    info: &velopack::UpdateInfo,
    on_progress: impl Fn(u8) + Send + 'static,
) -> Result<String, String> {
    let source = velopack::sources::HttpSource::new(UPDATE_FEED_URL);
    let um = velopack::UpdateManager::new(source, None, None)
        .map_err(|e| format!("Updater unavailable: {e}"))?;

    let (tx, rx) = std::sync::mpsc::channel::<i16>();
    let progress_thread = std::thread::spawn(move || {
        let mut last = u8::MAX;
        while let Ok(p) = rx.recv() {
            let clamped = p.clamp(0, 100) as u8;
            if clamped != last {
                last = clamped;
                on_progress(clamped);
            }
        }
    });

    let res = um
        .download_updates(info, Some(tx))
        .map_err(|e| format!("Update download failed: {e}"));
    let _ = progress_thread.join();
    res?;
    Ok(info.TargetFullRelease.Version.clone())
}

/// Apply a downloaded Velopack update and restart Orb.
pub fn apply_update_and_restart_blocking(info: Option<&velopack::UpdateInfo>) -> Result<(), String> {
    let source = velopack::sources::HttpSource::new(UPDATE_FEED_URL);
    let um = velopack::UpdateManager::new(source, None, None)
        .map_err(|e| format!("Updater unavailable: {e}"))?;

    if let Some(info) = info {
        um.apply_updates_and_restart(&info.TargetFullRelease)
            .map_err(|e| format!("Failed to apply update: {e}"))?;
        Ok(())
    } else if let Some(pending) = um.get_update_pending_restart() {
        um.apply_updates_and_restart(&pending)
            .map_err(|e| format!("Failed to apply update: {e}"))?;
        Ok(())
    } else {
        Err("No downloaded update is ready to install.".to_string())
    }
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
