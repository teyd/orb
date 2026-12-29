use std::collections::HashMap;
use std::path::PathBuf;

use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::storage::Storage;

const LATEST_TIER_TABLE_UUID: &str = "03621f52-342b-cf4e-4f86-9350a49c6d04";

#[derive(Debug, Error)]
pub enum StaticDataError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("storage error: {0}")]
    Storage(#[from] crate::storage::StorageError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentAsset {
    pub uuid: String,
    pub display_name: String,
    pub role_name: Option<String>,
    #[serde(default)]
    pub display_icon_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapAsset {
    pub uuid: String,
    pub display_name: String,
    pub map_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierAsset {
    pub tier: u32,
    pub tier_name: String,
    #[serde(default)]
    pub small_icon_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StaticCatalog {
    pub manifest_id: String,
    pub riot_client_version: String,
    pub agents: HashMap<String, AgentAsset>,
    /// Keyed by lowercase `map_url` (e.g., `/game/maps/ascent/ascent`).
    pub maps_by_url: HashMap<String, MapAsset>,
    /// Keyed by Episode 5+ competitive tier number (`0..=27`).
    #[serde(default)]
    pub tiers: HashMap<u32, TierAsset>,
    pub updated_at: i64,
}

impl StaticCatalog {
    pub fn assets_root_dir() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Spot").join("assets")
    }

    pub fn agent_icon_path(&self, character_id: &str) -> Option<PathBuf> {
        if character_id.is_empty() {
            return None;
        }
        let key = character_id.to_ascii_lowercase();
        let manifest = if self.manifest_id.is_empty() {
            "default"
        } else {
            &self.manifest_id
        };
        let path = Self::assets_root_dir()
            .join(manifest)
            .join("agents")
            .join(format!("{key}.png"));
        path.exists().then_some(path)
    }

    pub fn tier_icon_path(&self, tier: u32) -> Option<PathBuf> {
        let manifest = if self.manifest_id.is_empty() {
            "default"
        } else {
            &self.manifest_id
        };
        let path = Self::assets_root_dir()
            .join(manifest)
            .join("tiers")
            .join(format!("{tier}.png"));
        path.exists().then_some(path)
    }

    pub fn agent_name(&self, character_id: &str) -> Option<&str> {
        if character_id.is_empty() {
            return None;
        }
        self.agents
            .get(&character_id.to_ascii_lowercase())
            .map(|a| a.display_name.as_str())
    }

    pub fn map_name(&self, map_url: &str) -> Option<&str> {
        if map_url.is_empty() {
            return None;
        }
        self.maps_by_url
            .get(&map_url.to_ascii_lowercase())
            .map(|m| m.display_name.as_str())
    }

    /// Load previously cached catalog from SQLite if present.
    pub fn load_from_storage(storage: &Storage) -> Option<Self> {
        let (_manifest, json, _updated) = storage.get_static_cache("catalog_v2").ok()??;
        serde_json::from_str(&json).ok()
    }
}

#[derive(Deserialize)]
struct ApiEnvelope<T> {
    data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionData {
    manifest_id: String,
    riot_client_version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAgent {
    uuid: String,
    display_name: String,
    role: Option<RawAgentRole>,
    display_icon: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAgentRole {
    display_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMap {
    uuid: String,
    display_name: String,
    map_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTierTable {
    uuid: String,
    tiers: Vec<RawTier>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTier {
    tier: u32,
    tier_name: String,
    small_icon: Option<String>,
}

/// Check `https://valorant-api.com/v1/version` (~300 bytes) and refresh agents, maps,
/// competitive tiers, and local PNG icons ONLY when `manifestId` changes (or on cold cache).
pub async fn sync_static_catalog(
    http: &Client,
    existing: Option<&StaticCatalog>,
) -> Result<(StaticCatalog, bool), StaticDataError> {
    let ver: ApiEnvelope<VersionData> = http
        .get("https://valorant-api.com/v1/version")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    if let Some(prev) = existing
        && prev.manifest_id == ver.data.manifest_id
        && !prev.agents.is_empty()
        && !prev.maps_by_url.is_empty()
        && !prev.tiers.is_empty()
    {
        // Ensure disk icon cache exists for this manifest.
        download_missing_icons(http, prev).await;
        return Ok((prev.clone(), false));
    }

    let (agents_resp, maps_resp, tiers_resp) = tokio::try_join!(
        async {
            http.get("https://valorant-api.com/v1/agents?isPlayableCharacter=true")
                .send()
                .await?
                .error_for_status()?
                .json::<ApiEnvelope<Vec<RawAgent>>>()
                .await
        },
        async {
            http.get("https://valorant-api.com/v1/maps")
                .send()
                .await?
                .error_for_status()?
                .json::<ApiEnvelope<Vec<RawMap>>>()
                .await
        },
        async {
            http.get("https://valorant-api.com/v1/competitivetiers")
                .send()
                .await?
                .error_for_status()?
                .json::<ApiEnvelope<Vec<RawTierTable>>>()
                .await
        }
    )?;

    let mut agents = HashMap::with_capacity(agents_resp.data.len());
    for a in agents_resp.data {
        let key = a.uuid.to_ascii_lowercase();
        agents.insert(
            key,
            AgentAsset {
                uuid: a.uuid,
                display_name: a.display_name,
                role_name: a.role.map(|r| r.display_name),
                display_icon_url: a.display_icon,
            },
        );
    }

    let mut maps_by_url = HashMap::with_capacity(maps_resp.data.len());
    for m in maps_resp.data {
        let key = m.map_url.to_ascii_lowercase();
        maps_by_url.insert(
            key,
            MapAsset {
                uuid: m.uuid,
                display_name: m.display_name,
                map_url: m.map_url,
            },
        );
    }

    let mut tiers = HashMap::new();
    let table = tiers_resp
        .data
        .iter()
        .find(|t| t.uuid.eq_ignore_ascii_case(LATEST_TIER_TABLE_UUID))
        .or_else(|| tiers_resp.data.last());
    if let Some(tbl) = table {
        for t in &tbl.tiers {
            tiers.insert(
                t.tier,
                TierAsset {
                    tier: t.tier,
                    tier_name: t.tier_name.clone(),
                    small_icon_url: t.small_icon.clone(),
                },
            );
        }
    }

    let catalog = StaticCatalog {
        manifest_id: ver.data.manifest_id,
        riot_client_version: ver.data.riot_client_version,
        agents,
        maps_by_url,
        tiers,
        updated_at: Utc::now().timestamp(),
    };

    download_missing_icons(http, &catalog).await;
    Ok((catalog, true))
}

/// Download missing Agent & Competitive Tier PNGs into `%LOCALAPPDATA%\Spot\assets\{manifest_id}`.
pub async fn download_missing_icons(http: &Client, catalog: &StaticCatalog) {
    let manifest = if catalog.manifest_id.is_empty() {
        "default"
    } else {
        &catalog.manifest_id
    };
    let agents_dir = StaticCatalog::assets_root_dir().join(manifest).join("agents");
    let tiers_dir = StaticCatalog::assets_root_dir().join(manifest).join("tiers");
    let _ = tokio::fs::create_dir_all(&agents_dir).await;
    let _ = tokio::fs::create_dir_all(&tiers_dir).await;

    for (key, agent) in &catalog.agents {
        let Some(url) = &agent.display_icon_url else {
            continue;
        };
        let path = agents_dir.join(format!("{key}.png"));
        if path.exists() {
            continue;
        }
        if let Ok(resp) = http.get(url).send().await
            && resp.status().is_success()
            && let Ok(bytes) = resp.bytes().await
        {
            let _ = tokio::fs::write(&path, &bytes).await;
        }
    }

    for (tier_num, tier) in &catalog.tiers {
        let Some(url) = &tier.small_icon_url else {
            continue;
        };
        let path = tiers_dir.join(format!("{tier_num}.png"));
        if path.exists() {
            continue;
        }
        if let Ok(resp) = http.get(url).send().await
            && resp.status().is_success()
            && let Ok(bytes) = resp.bytes().await
        {
            let _ = tokio::fs::write(&path, &bytes).await;
        }
    }
}
