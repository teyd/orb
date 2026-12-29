use std::collections::HashMap;

use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::storage::Storage;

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapAsset {
    pub uuid: String,
    pub display_name: String,
    pub map_url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StaticCatalog {
    pub manifest_id: String,
    pub riot_client_version: String,
    pub agents: HashMap<String, AgentAsset>,
    /// Keyed by lowercase `map_url` (e.g., `/game/maps/ascent/ascent`).
    pub maps_by_url: HashMap<String, MapAsset>,
    pub updated_at: i64,
}

impl StaticCatalog {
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
        let (_manifest, json, _updated) = storage.get_static_cache("catalog_v1").ok()??;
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

/// Check `https://valorant-api.com/v1/version` (~300 bytes) and refresh agents/maps
/// ONLY when `manifestId` changes (or on cold cache).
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
    {
        return Ok((prev.clone(), false));
    }

    let (agents_resp, maps_resp) = tokio::try_join!(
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

    let catalog = StaticCatalog {
        manifest_id: ver.data.manifest_id,
        riot_client_version: ver.data.riot_client_version,
        agents,
        maps_by_url,
        updated_at: Utc::now().timestamp(),
    };
    Ok((catalog, true))
}
