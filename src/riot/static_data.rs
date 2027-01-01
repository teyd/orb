use std::collections::HashMap;
use std::path::PathBuf;

use chrono::Utc;
use futures_util::stream::{self, StreamExt};
use reqwest::Client;
use serde::de::DeserializeOwned;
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
    #[serde(default)]
    pub list_view_icon_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TierAsset {
    pub tier: u32,
    pub tier_name: String,
    #[serde(default)]
    pub small_icon_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinOfferAsset {
    pub level_uuid: String,
    pub display_name: String,
    pub content_tier_uuid: Option<String>,
    pub display_icon_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContentTierAsset {
    pub uuid: String,
    pub dev_name: String,
    pub highlight_rgb: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleAsset {
    pub uuid: String,
    pub display_name: String,
    pub display_icon_url: Option<String>,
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
    /// Keyed by lowercase skin level UUID (matches Storefront `OfferID` / `ItemID`).
    #[serde(default)]
    pub skin_levels: HashMap<String, SkinOfferAsset>,
    /// Keyed by lowercase content tier UUID (Select..Ultra).
    #[serde(default)]
    pub content_tiers: HashMap<String, ContentTierAsset>,
    /// Keyed by lowercase bundle UUID.
    #[serde(default)]
    pub bundles: HashMap<String, BundleAsset>,
    /// Keyed by lowercase `queueId` (e.g. `competitive`, `hurm`, `skirmish2v2`).
    #[serde(default)]
    pub queues: HashMap<String, String>,
    /// Keyed by lowercase Riot season/act UUID (e.g. `V25 Act 3`).
    #[serde(default)]
    pub seasons: HashMap<String, String>,
    pub updated_at: i64,
}

impl StaticCatalog {
    pub fn assets_root_dir() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join(crate::runtime::data_dir_name()).join("assets")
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

    pub fn season_name(&self, season_id: &str) -> Option<&str> {
        if season_id.is_empty() {
            return None;
        }
        self.seasons
            .get(&season_id.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn queue_display_name(&self, queue_id: &str, mode_id: &str, is_custom: bool) -> String {
        if !queue_id.is_empty() {
            let key = queue_id.to_ascii_lowercase();
            if let Some(name) = self.queues.get(&key) {
                return name.clone();
            }
            if let Some(known) = match key.as_str() {
                "competitive" => Some("Competitive"),
                "unrated" => Some("Unrated"),
                "swiftplay" => Some("Swiftplay"),
                "spikerush" => Some("Spike Rush"),
                "deathmatch" => Some("Deathmatch"),
                "hurm" => Some("Team Deathmatch"),
                "ggteam" => Some("Escalation"),
                "premier" => Some("Premier"),
                "custom" => Some("Custom Game"),
                "skirmish2v2" => Some("Skirmish 2v2"),
                _ => None,
            } {
                return known.to_string();
            }
            if key.starts_with('/') {
                if let Some(mode_name) = mode_path_display_name(&key) {
                    return if is_custom {
                        format!("Custom · {mode_name}")
                    } else {
                        mode_name.to_string()
                    };
                }
                return if is_custom {
                    "Custom Game".to_string()
                } else {
                    String::new()
                };
            }
            return queue_id.to_string();
        }
        if is_custom {
            let m = mode_id.to_ascii_lowercase();
            if let Some(mode_name) = mode_path_display_name(&m) {
                return format!("Custom · {mode_name}");
            }
            return "Custom Game".to_string();
        }
        if !mode_id.is_empty() {
            let m = mode_id.to_ascii_lowercase();
            if let Some(mode_name) = mode_path_display_name(&m) {
                return mode_name.to_string();
            }
        }
        String::new()
    }

    /// Load previously cached catalog from SQLite if present.
    pub fn load_from_storage(storage: &Storage) -> Option<Self> {
        let (_manifest, json, _updated) = storage.get_static_cache("catalog_v3").ok()??;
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
    list_view_icon: Option<String>,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSkin {
    content_tier_uuid: Option<String>,
    display_icon: Option<String>,
    #[serde(default)]
    levels: Vec<RawSkinLevel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSkinLevel {
    uuid: String,
    display_name: String,
    display_icon: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawContentTier {
    uuid: String,
    dev_name: String,
    #[serde(default)]
    highlight_color: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBundle {
    uuid: String,
    display_name: String,
    display_icon: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawQueue {
    #[serde(default)]
    queue_id: String,
    #[serde(default)]
    display_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSeason {
    uuid: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    parent_uuid: Option<String>,
}

fn parse_highlight_rgb(rgba_hex: &str) -> u32 {
    let trimmed = rgba_hex.trim().trim_start_matches('#');
    if trimmed.len() >= 6 {
        u32::from_str_radix(&trimmed[..6], 16).unwrap_or(0x94B5FF)
    } else {
        0x94B5FF
    }
}

async fn fetch_api_envelope<T: DeserializeOwned>(
    http: &Client,
    url: &str,
) -> Result<ApiEnvelope<T>, reqwest::Error> {
    http.get(url).send().await?.error_for_status()?.json().await
}

/// Check `https://valorant-api.com/v1/version` (~300 bytes) and refresh agents, maps,
/// competitive tiers, skins, content tiers, bundles, queues, and PNG icons ONLY when `manifestId` changes.
pub async fn sync_static_catalog(
    http: &Client,
    existing: Option<&StaticCatalog>,
) -> Result<(StaticCatalog, bool), StaticDataError> {
    let ver: ApiEnvelope<VersionData> =
        fetch_api_envelope(http, "https://valorant-api.com/v1/version").await?;

    if let Some(prev) = existing
        && prev.manifest_id == ver.data.manifest_id
        && !prev.agents.is_empty()
        && !prev.tiers.is_empty()
        && !prev.skin_levels.is_empty()
    {
        download_missing_icons(http, prev).await;
        return Ok((prev.clone(), false));
    }

    let (
        agents_resp,
        maps_resp,
        tiers_resp,
        skins_resp,
        ctiers_resp,
        bundles_resp,
        queues_resp,
        seasons_resp,
    ) = tokio::try_join!(
        fetch_api_envelope::<Vec<RawAgent>>(
            http,
            "https://valorant-api.com/v1/agents?isPlayableCharacter=true"
        ),
        fetch_api_envelope::<Vec<RawMap>>(http, "https://valorant-api.com/v1/maps"),
        fetch_api_envelope::<Vec<RawTierTable>>(
            http,
            "https://valorant-api.com/v1/competitivetiers"
        ),
        fetch_api_envelope::<Vec<RawSkin>>(http, "https://valorant-api.com/v1/weapons/skins"),
        fetch_api_envelope::<Vec<RawContentTier>>(http, "https://valorant-api.com/v1/contenttiers"),
        fetch_api_envelope::<Vec<RawBundle>>(http, "https://valorant-api.com/v1/bundles"),
        fetch_api_envelope::<Vec<RawQueue>>(http, "https://valorant-api.com/v1/gamemodes/queues"),
        fetch_api_envelope::<Vec<RawSeason>>(http, "https://valorant-api.com/v1/seasons")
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
                list_view_icon_url: m.list_view_icon,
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

    let mut skin_levels = HashMap::with_capacity(skins_resp.data.len() * 2);
    for skin in skins_resp.data {
        let ct = skin.content_tier_uuid.map(|s| s.to_ascii_lowercase());
        for lvl in skin.levels {
            let key = lvl.uuid.to_ascii_lowercase();
            skin_levels.insert(
                key,
                SkinOfferAsset {
                    level_uuid: lvl.uuid,
                    display_name: lvl.display_name,
                    content_tier_uuid: ct.clone(),
                    display_icon_url: lvl.display_icon.or_else(|| skin.display_icon.clone()),
                },
            );
        }
    }

    let mut content_tiers = HashMap::with_capacity(ctiers_resp.data.len());
    for ct in ctiers_resp.data {
        let key = ct.uuid.to_ascii_lowercase();
        content_tiers.insert(
            key,
            ContentTierAsset {
                uuid: ct.uuid,
                dev_name: ct.dev_name,
                highlight_rgb: parse_highlight_rgb(&ct.highlight_color),
            },
        );
    }

    let mut bundles = HashMap::with_capacity(bundles_resp.data.len());
    for b in bundles_resp.data {
        let key = b.uuid.to_ascii_lowercase();
        bundles.insert(
            key,
            BundleAsset {
                uuid: b.uuid,
                display_name: b.display_name,
                display_icon_url: b.display_icon,
            },
        );
    }

    let mut queues = HashMap::with_capacity(queues_resp.data.len());
    for q in queues_resp.data {
        if !q.queue_id.is_empty() && !q.display_name.is_empty() {
            queues.insert(q.queue_id.to_ascii_lowercase(), q.display_name);
        }
    }

    let parent_titles: HashMap<String, String> = seasons_resp
        .data
        .iter()
        .map(|s| {
            let title = s
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(&s.display_name)
                .trim()
                .to_string();
            (s.uuid.to_ascii_lowercase(), title)
        })
        .collect();
    let mut seasons = HashMap::with_capacity(seasons_resp.data.len());
    for s in seasons_resp.data {
        let name = s
            .title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(&s.display_name)
            .trim();
        if name.is_empty() {
            continue;
        }
        let full = match s
            .parent_uuid
            .as_deref()
            .and_then(|p| parent_titles.get(&p.to_ascii_lowercase()))
            .filter(|pt| {
                !pt.is_empty() && !name.to_ascii_lowercase().contains(&pt.to_ascii_lowercase())
            }) {
            Some(parent) => format!("{parent} · {name}"),
            None => name.to_string(),
        };
        seasons.insert(s.uuid.to_ascii_lowercase(), full);
    }

    let catalog = StaticCatalog {
        manifest_id: ver.data.manifest_id,
        riot_client_version: ver.data.riot_client_version,
        agents,
        maps_by_url,
        tiers,
        skin_levels,
        content_tiers,
        bundles,
        queues,
        seasons,
        updated_at: Utc::now().timestamp(),
    };

    download_missing_icons(http, &catalog).await;
    Ok((catalog, true))
}

/// Download missing Agent & Competitive Tier PNGs concurrently (`buffer_unordered(8)`)
/// using atomic `.tmp` writes so interrupted downloads never leave corrupt PNGs.
pub async fn download_missing_icons(http: &Client, catalog: &StaticCatalog) {
    let manifest = if catalog.manifest_id.is_empty() {
        "default"
    } else {
        &catalog.manifest_id
    };
    let agents_dir = StaticCatalog::assets_root_dir()
        .join(manifest)
        .join("agents");
    let tiers_dir = StaticCatalog::assets_root_dir()
        .join(manifest)
        .join("tiers");
    let maps_dir = StaticCatalog::assets_root_dir().join(manifest).join("maps");
    let _ = tokio::fs::create_dir_all(&agents_dir).await;
    let _ = tokio::fs::create_dir_all(&tiers_dir).await;
    let _ = tokio::fs::create_dir_all(&maps_dir).await;

    let mut tasks: Vec<(String, PathBuf)> = Vec::new();
    for (key, agent) in &catalog.agents {
        if let Some(url) = &agent.display_icon_url {
            let path = agents_dir.join(format!("{key}.png"));
            if !path.exists() {
                tasks.push((url.clone(), path));
            }
        }
    }
    for (tier_num, tier) in &catalog.tiers {
        if let Some(url) = &tier.small_icon_url {
            let path = tiers_dir.join(format!("{tier_num}.png"));
            if !path.exists() {
                tasks.push((url.clone(), path));
            }
        }
    }
    for map in catalog.maps_by_url.values() {
        if let Some(url) = &map.list_view_icon_url {
            let key = map.display_name.to_ascii_lowercase();
            let path = maps_dir.join(format!("{key}.png"));
            if !path.exists() {
                tasks.push((url.clone(), path));
            }
        }
    }

    download_pngs(http, tasks, 8).await;
}

/// Download a few on-demand shop skin/bundle PNGs into `%LOCALAPPDATA%\Orb\assets\{manifest}\shop\`.
pub async fn download_shop_icons(http: &Client, manifest_id: &str, items: Vec<(String, String)>) {
    let manifest = if manifest_id.is_empty() {
        "default"
    } else {
        manifest_id
    };
    let shop_dir = StaticCatalog::assets_root_dir().join(manifest).join("shop");
    let _ = tokio::fs::create_dir_all(&shop_dir).await;

    let tasks: Vec<(String, PathBuf)> = items
        .into_iter()
        .map(|(id, url)| {
            (
                url,
                shop_dir.join(format!("{}.png", id.to_ascii_lowercase())),
            )
        })
        .filter(|(_, p)| !p.exists())
        .collect();

    download_pngs(http, tasks, 6).await;
}

async fn download_pngs(http: &Client, tasks: Vec<(String, PathBuf)>, concurrency: usize) {
    stream::iter(tasks)
        .map(|(url, path)| async move {
            if let Ok(resp) = http.get(&url).send().await
                && resp.status().is_success()
                && let Ok(bytes) = resp.bytes().await
            {
                let tmp = path.with_extension("png.tmp");
                if tokio::fs::write(&tmp, &bytes).await.is_ok() {
                    let _ = tokio::fs::rename(&tmp, &path).await;
                }
            }
        })
        .buffer_unordered(concurrency)
        .collect::<Vec<()>>()
        .await;
}

fn mode_path_display_name(lower_path: &str) -> Option<&'static str> {
    if lower_path.contains("swiftplay") {
        Some("Swiftplay")
    } else if lower_path.contains("hurm") {
        Some("Team Deathmatch")
    } else if lower_path.contains("deathmatch") {
        Some("Deathmatch")
    } else if lower_path.contains("quickbomb") || lower_path.contains("spikerush") {
        Some("Spike Rush")
    } else if lower_path.contains("gungame")
        || lower_path.contains("ggteam")
        || lower_path.contains("escalation")
    {
        Some("Escalation")
    } else if lower_path.contains("skirmish") {
        Some("Skirmish")
    } else if lower_path.contains("snowball") {
        Some("Snowball Fight")
    } else if lower_path.contains("onefa") || lower_path.contains("replication") {
        Some("Replication")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_swiftplay_and_other_unreal_mode_paths() {
        let catalog = StaticCatalog::default();
        let raw_swiftplay = "/Game/GameModes/_Development/Swiftplay_EndOfRoundCredits/Swiftplay_EoRCredits_GameMode.Swiftplay_EoRCredits_GameMode_C";
        assert_eq!(
            catalog.queue_display_name(raw_swiftplay, "", false),
            "Swiftplay"
        );
        assert_eq!(
            catalog.queue_display_name("", raw_swiftplay, false),
            "Swiftplay"
        );
        assert_eq!(
            catalog.queue_display_name("", raw_swiftplay, true),
            "Custom · Swiftplay"
        );
        assert_eq!(
            catalog.queue_display_name("/Game/GameModes/Unknown/Foo.Foo_C", "", false),
            ""
        );
    }
}
