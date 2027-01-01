use std::collections::{HashMap, HashSet};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::future::join_all;
use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::models::{
    MatchOutcome, MatchSummary, NightMarketOffer, RankInfo, ShopBundle, ShopOfferItem,
    ShopSnapshot, WalletBalances, normalize_tier,
};
use crate::riot::static_data::StaticCatalog;

const EP5_ACT1_SEASON_ID: &str = "2de5423b-4aad-02ad-8d9b-c0a931958861";
const VP_CURRENCY_ID: &str = "85ad13f7-3d1b-5128-9eb2-7cd8ee0b5741";
const RADIANITE_CURRENCY_ID: &str = "e59aa87c-4cbf-517a-5983-6e81511be9b7";
const KC_CURRENCY_ID: &str = "85ca954a-41f2-ce94-9b45-8ca3dd39a00d";

#[derive(Debug, Error)]
pub enum RiotApiError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("rate limited (retry after {0}s)")]
    RateLimited(u64),
    #[error("not found (404)")]
    NotFound,
    #[error("unauthorized (401/403)")]
    Unauthorized,
    #[error("unexpected status {0}")]
    Status(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SafeApiErrorInfo {
    pub category: &'static str,
    pub status_code: Option<u16>,
}

impl RiotApiError {
    /// Classify an API error into a safe static category and optional HTTP status code,
    /// never exposing URLs, IDs, player names, response bodies, or secrets.
    pub fn safe_diagnostic_info(&self) -> SafeApiErrorInfo {
        match self {
            Self::RateLimited(_) => SafeApiErrorInfo {
                category: "rate_limited",
                status_code: Some(429),
            },
            Self::NotFound => SafeApiErrorInfo {
                category: "not_found",
                status_code: Some(404),
            },
            Self::Unauthorized => SafeApiErrorInfo {
                category: "unauthorized",
                status_code: Some(401),
            },
            Self::Status(code) => SafeApiErrorInfo {
                category: if (500..600).contains(code) {
                    "server_error"
                } else if (400..500).contains(code) {
                    "client_error"
                } else {
                    "http_status"
                },
                status_code: Some(*code),
            },
            Self::Json(_) => SafeApiErrorInfo {
                category: "parse_error",
                status_code: None,
            },
            Self::Http(err) => SafeApiErrorInfo {
                category: if err.is_timeout() {
                    "timeout"
                } else if err.is_connect() {
                    "connect"
                } else if err.is_body() || err.is_decode() {
                    "body"
                } else {
                    "transport"
                },
                status_code: err.status().map(|s| s.as_u16()),
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct RiotSessionAuth {
    pub access_token: String,
    pub entitlements_jwt: String,
    pub client_version: String,
    pub client_platform: String,
    pub region: String,
    pub shard: String,
    pub self_puuid: String,
    /// Optional loopback base URL override used exclusively by offline mock replay tests.
    pub base_url_override: Option<String>,
}

impl RiotSessionAuth {
    pub fn default_client_platform_b64() -> String {
        const PLATFORM_JSON: &str = r#"{"platformType":"PC","platformOS":"Windows","platformOSVersion":"10.0.26200.1.256.64bit","platformChipset":"Unknown"}"#;
        BASE64.encode(PLATFORM_JSON)
    }

    fn resolve_base(&self, default: impl FnOnce() -> String) -> String {
        self.base_url_override
            .as_deref()
            .map(|ov| ov.trim_end_matches('/').to_string())
            .unwrap_or_else(default)
    }

    pub fn glz_base(&self) -> String {
        self.resolve_base(|| format!("https://glz-{}-1.{}.a.pvp.net", self.region, self.shard))
    }

    pub fn pd_base(&self) -> String {
        self.resolve_base(|| format!("https://pd.{}.a.pvp.net", self.shard))
    }

    pub fn shared_base(&self) -> String {
        self.resolve_base(|| format!("https://shared.{}.a.pvp.net", self.shard))
    }
}

#[derive(Debug, Clone, Default)]
pub struct SeasonMetadata {
    pub active_act_id: Option<String>,
    pub season_names: HashMap<String, String>,
    pub season_start_times: HashMap<String, String>,
    pub pre_episode_5_acts: HashSet<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ContentResponse {
    #[serde(default)]
    seasons: Vec<RawSeason>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawSeason {
    #[serde(rename = "ID")]
    id: String,
    name: String,
    #[serde(rename = "Type")]
    kind: String,
    #[serde(default)]
    start_time: String,
    #[serde(default)]
    is_active: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStateResponse {
    #[serde(default)]
    pub loop_state: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MatchIdResponse {
    #[serde(rename = "MatchID")]
    pub match_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct RawPlayerIdentity {
    #[serde(default)]
    pub account_level: u32,
    #[serde(default)]
    pub incognito: bool,
    #[serde(default)]
    pub hide_account_level: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PregamePlayer {
    pub subject: String,
    #[serde(rename = "CharacterID", default)]
    pub character_id: String,
    #[serde(default)]
    pub character_selection_state: String,
    pub player_identity: RawPlayerIdentity,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PregameTeam {
    #[serde(rename = "TeamID", default)]
    pub team_id: String,
    #[serde(default)]
    pub players: Vec<PregamePlayer>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PregameMatchResponse {
    #[serde(rename = "ID")]
    pub id: String,
    #[serde(rename = "MapID", default)]
    pub map_id: String,
    #[serde(rename = "Mode", default)]
    pub mode: String,
    #[serde(rename = "QueueID", default)]
    pub queue_id: String,
    #[serde(rename = "ProvisioningFlowID", default)]
    pub provisioning_flow_id: String,
    #[serde(rename = "GamePodID", default)]
    pub game_pod_id: String,
    #[serde(default)]
    pub enemy_team_size: u32,
    #[serde(default)]
    pub enemy_team_lock_count: u32,
    pub enemy_team: Option<PregameTeamSummary>,
    pub ally_team: Option<PregameTeam>,
}

/// Only keep aggregate counts, never opponent identities.
#[derive(Debug, Clone, Deserialize)]
pub struct PregameTeamSummary {
    #[serde(rename = "Players", default, deserialize_with = "count_slots")]
    slots: SlotCounts,
}

#[derive(Debug, Clone, Copy, Default)]
struct SlotCounts {
    total: usize,
    populated: usize,
    uuid_shaped: usize,
}

fn count_slots<'de, D: serde::Deserializer<'de>>(input: D) -> Result<SlotCounts, D::Error> {
    if !cfg!(test) && !super::dev_sync_logging_enabled() {
        serde::de::IgnoredAny::deserialize(input)?;
        return Ok(SlotCounts::default());
    }
    struct Slots;
    impl<'de> serde::de::Visitor<'de> for Slots {
        type Value = SlotCounts;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a list of player slots")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<SlotCounts, A::Error> {
            let mut counts = SlotCounts::default();
            while let Some(slot) = seq.next_element::<serde_json::Value>()? {
                counts.total += 1;
                let Some(id) = slot.get("Subject").and_then(|v| v.as_str()).map(str::trim) else {
                    continue;
                };
                counts.populated += usize::from(!id.is_empty());
                if id.len() == 36
                    && id != "00000000-0000-0000-0000-000000000000"
                    && id.bytes().enumerate().all(|(i, b)| match i {
                        8 | 13 | 18 | 23 => b == b'-',
                        _ => b.is_ascii_hexdigit(),
                    })
                {
                    counts.uuid_shaped += 1;
                }
            }
            Ok(counts)
        }
    }
    input.deserialize_seq(Slots)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CoreGamePlayer {
    pub subject: String,
    #[serde(rename = "TeamID", default)]
    pub team_id: String,
    #[serde(rename = "CharacterID", default)]
    pub character_id: String,
    pub player_identity: RawPlayerIdentity,
    #[serde(default)]
    pub is_coach: bool,
    #[serde(default = "default_true")]
    pub is_associated: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CoreGameMatchResponse {
    #[serde(rename = "MatchID")]
    pub match_id: String,
    #[serde(rename = "MapID", default)]
    pub map_id: String,
    #[serde(rename = "ModeID", default)]
    pub mode_id: String,
    #[serde(default)]
    pub provisioning_flow: String,
    #[serde(rename = "GamePodID", default)]
    pub game_pod_id: String,
    #[serde(default)]
    pub players: Vec<CoreGamePlayer>,
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct NameServiceEntry {
    #[serde(
        default,
        alias = "subject",
        deserialize_with = "deserialize_null_default"
    )]
    pub subject: String,
    #[serde(
        default,
        alias = "displayName",
        deserialize_with = "deserialize_null_default"
    )]
    pub display_name: String,
    #[serde(
        default,
        alias = "gameName",
        deserialize_with = "deserialize_null_default"
    )]
    pub game_name: String,
    #[serde(
        default,
        alias = "tagLine",
        deserialize_with = "deserialize_null_default"
    )]
    pub tag_line: String,
}

impl NameServiceEntry {
    /// Extract trimmed `(game_name, tag_line)` from `GameName`/`TagLine`, falling back to
    /// `DisplayName` when `GameName` is blank (or when `TagLine` is blank and `DisplayName`
    /// carries `#Tag`). Returns `None` when no non-empty game name is present.
    pub fn resolved_name_parts(&self) -> Option<(&str, &str)> {
        let game = self.game_name.trim();
        let tag = self.tag_line.trim();
        let display = self.display_name.trim();
        if !game.is_empty() {
            let resolved_tag = if !tag.is_empty() {
                tag
            } else if let Some((_, d_tag)) = display.split_once('#') {
                d_tag.trim()
            } else {
                ""
            };
            return Some((game, resolved_tag));
        }
        if !display.is_empty() {
            let (d_game, d_tag) = display.split_once('#').unwrap_or((display, ""));
            let d_game = d_game.trim();
            if !d_game.is_empty() {
                return Some((d_game, d_tag.trim()));
            }
        }
        None
    }
}

pub fn parse_name_service_entries(bytes: &[u8]) -> Result<Vec<NameServiceEntry>, RiotApiError> {
    Ok(serde_json::from_slice(bytes)?)
}

/// Combine concurrent name-service chunk results. Partial success is preserved: as long as at
/// least one chunk succeeds, resolved entries from it are returned even if other chunks fail.
/// Only when every chunk fails do we surface an error, preferring `RateLimited` if any chunk was
/// rate limited so the caller backs off correctly.
fn merge_name_service_chunk_results(
    chunk_results: Vec<Result<Vec<NameServiceEntry>, RiotApiError>>,
) -> Result<Vec<NameServiceEntry>, RiotApiError> {
    let mut all = Vec::with_capacity(chunk_results.len() * 10);
    let mut any_ok = false;
    let mut first_err: Option<RiotApiError> = None;
    let mut rate_limited_secs: Option<u64> = None;
    for result in chunk_results {
        match result {
            Ok(mut entries) => {
                any_ok = true;
                all.append(&mut entries);
            }
            Err(RiotApiError::RateLimited(secs)) => {
                rate_limited_secs = Some(rate_limited_secs.map_or(secs, |prev| prev.max(secs)));
                if first_err.is_none() {
                    first_err = Some(RiotApiError::RateLimited(secs));
                }
            }
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
    }
    if any_ok {
        Ok(all)
    } else if let Some(secs) = rate_limited_secs {
        Err(RiotApiError::RateLimited(secs))
    } else if let Some(err) = first_err {
        Err(err)
    } else {
        Ok(all)
    }
}

/// Anonymous aggregate outcome of a `PUT /name-service/v2/players` batch.
/// Contains only counts, a static failure category, and an optional HTTP status code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NameServiceBatchReport {
    pub requested: usize,
    pub returned: usize,
    pub resolved: usize,
    pub blank: usize,
    pub missing: usize,
    pub failed: usize,
    pub incognito_requested: usize,
    pub incognito_resolved: usize,
    pub incognito_blank: usize,
    pub incognito_missing: usize,
    pub failure_category: Option<&'static str>,
    pub status_code: Option<u16>,
}

/// Summarize a name-service batch outcome into anonymous aggregate counts without retaining
/// any PUUIDs, Riot IDs, response bodies, or secrets.
pub fn summarize_name_service_outcome(
    requested_puuids: &[String],
    privacy: &HashMap<String, Option<bool>>,
    result: &Result<Vec<NameServiceEntry>, RiotApiError>,
) -> NameServiceBatchReport {
    let mut unique_keys: Vec<String> = Vec::with_capacity(requested_puuids.len());
    let mut seen: HashSet<String> = HashSet::with_capacity(requested_puuids.len());
    for puuid in requested_puuids {
        let key = puuid.trim().to_ascii_lowercase();
        if !key.is_empty() && seen.insert(key.clone()) {
            unique_keys.push(key);
        }
    }

    let mut report = NameServiceBatchReport {
        requested: unique_keys.len(),
        ..Default::default()
    };

    match result {
        Ok(entries) => {
            report.returned = entries.len();
            report.status_code = Some(200);
            let mut returned_has_name: HashMap<String, bool> =
                HashMap::with_capacity(entries.len());
            for entry in entries {
                let key = entry.subject.trim().to_ascii_lowercase();
                if key.is_empty() {
                    continue;
                }
                let has_name = entry.resolved_name_parts().is_some();
                returned_has_name
                    .entry(key)
                    .and_modify(|existing| *existing |= has_name)
                    .or_insert(has_name);
            }
            for key in &unique_keys {
                let is_incognito = privacy.get(key).copied().flatten() == Some(true);
                if is_incognito {
                    report.incognito_requested += 1;
                }
                match returned_has_name.get(key).copied() {
                    Some(true) => {
                        report.resolved += 1;
                        if is_incognito {
                            report.incognito_resolved += 1;
                        }
                    }
                    Some(false) => {
                        report.blank += 1;
                        if is_incognito {
                            report.incognito_blank += 1;
                        }
                    }
                    None => {
                        report.missing += 1;
                        if is_incognito {
                            report.incognito_missing += 1;
                        }
                    }
                }
            }
        }
        Err(err) => {
            let info = err.safe_diagnostic_info();
            report.failed = unique_keys.len();
            report.failure_category = Some(info.category);
            report.status_code = info.status_code;
            for key in &unique_keys {
                if privacy.get(key).copied().flatten() == Some(true) {
                    report.incognito_requested += 1;
                }
            }
        }
    }

    report
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MatchHistoryResponse {
    #[serde(alias = "Matches")]
    pub history: Vec<MatchHistoryItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MatchHistoryItem {
    #[serde(rename = "MatchID")]
    pub match_id: String,
    #[serde(alias = "MatchStartTime", default)]
    pub game_start_time: i64,
    #[serde(rename = "RankedRatingEarned")]
    pub rr_delta: Option<i32>,
    #[serde(rename = "QueueID", default)]
    pub queue_id: String,
}

#[derive(Debug, Clone, Default)]
pub struct ExtractedRanks {
    pub current: Option<RankInfo>,
    pub peak: Option<RankInfo>,
}

type HistoryCacheMap =
    HashMap<(String, String, usize), (std::time::Instant, Vec<MatchHistoryItem>)>;

/// Remote Riot API client with strict TLS validation and `429` Retry-After handling.
pub struct RemoteRiotClient {
    http: Client,
    history: std::sync::Mutex<HistoryCacheMap>,
}

impl RemoteRiotClient {
    pub fn new() -> Result<Self, RiotApiError> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(12))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .tcp_keepalive(Some(Duration::from_secs(30)))
            .gzip(true)
            .http2_adaptive_window(true)
            .http2_keep_alive_interval(Some(Duration::from_secs(20)))
            .http2_keep_alive_timeout(Duration::from_secs(10))
            .http2_keep_alive_while_idle(true)
            .build()?;
        Ok(Self {
            http,
            history: Default::default(),
        })
    }

    pub fn http(&self) -> &Client {
        &self.http
    }

    async fn send_bytes(
        &self,
        method: Method,
        url: &str,
        auth: &RiotSessionAuth,
        body: Option<String>,
    ) -> Result<Vec<u8>, RiotApiError> {
        let mut req = self
            .http
            .request(method, url)
            .header("Authorization", format!("Bearer {}", auth.access_token))
            .header("X-Riot-Entitlements-JWT", &auth.entitlements_jwt)
            .header("X-Riot-ClientVersion", &auth.client_version)
            .header("X-Riot-ClientPlatform", &auth.client_platform);

        if let Some(json) = body {
            req = req.header("Content-Type", "application/json").body(json);
        }

        let resp = req.send().await?;
        let status = resp.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(10);
            return Err(RiotApiError::RateLimited(retry_after));
        }
        if status == StatusCode::NOT_FOUND {
            return Err(RiotApiError::NotFound);
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(RiotApiError::Unauthorized);
        }
        if !status.is_success() {
            return Err(RiotApiError::Status(status.as_u16()));
        }
        Ok(resp.bytes().await?.to_vec())
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        url: &str,
        auth: &RiotSessionAuth,
    ) -> Result<T, RiotApiError> {
        let bytes = self.send_bytes(Method::GET, url, auth, None).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn get_seasons(
        &self,
        auth: &RiotSessionAuth,
    ) -> Result<SeasonMetadata, RiotApiError> {
        let url = format!("{}/content-service/v3/content", auth.shared_base());
        let parsed: ContentResponse = self.get_json(&url, auth).await?;

        let mut meta = SeasonMetadata::default();
        let ep5_start = parsed
            .seasons
            .iter()
            .find(|s| s.id.eq_ignore_ascii_case(EP5_ACT1_SEASON_ID))
            .map(|s| s.start_time.clone())
            .unwrap_or_else(|| "2022-06-22T00:00:00Z".to_string());

        for s in parsed.seasons {
            let id_lower = s.id.to_ascii_lowercase();
            if s.kind.eq_ignore_ascii_case("act") {
                if s.is_active {
                    meta.active_act_id = Some(id_lower.clone());
                }
                if !s.start_time.is_empty() && s.start_time < ep5_start {
                    meta.pre_episode_5_acts.insert(id_lower.clone());
                }
            }
            meta.season_names.insert(id_lower.clone(), s.name);
            meta.season_start_times.insert(id_lower, s.start_time);
        }
        Ok(meta)
    }

    pub async fn get_session(
        &self,
        auth: &RiotSessionAuth,
    ) -> Result<SessionStateResponse, RiotApiError> {
        let url = format!(
            "{}/session/v1/sessions/{}",
            auth.glz_base(),
            auth.self_puuid
        );
        self.get_json(&url, auth).await
    }

    pub async fn get_pregame_match_id(
        &self,
        auth: &RiotSessionAuth,
    ) -> Result<String, RiotApiError> {
        let url = format!("{}/pregame/v1/players/{}", auth.glz_base(), auth.self_puuid);
        let parsed: MatchIdResponse = self.get_json(&url, auth).await?;
        Ok(parsed.match_id)
    }

    pub async fn get_pregame_match(
        &self,
        auth: &RiotSessionAuth,
        match_id: &str,
    ) -> Result<PregameMatchResponse, RiotApiError> {
        let url = format!("{}/pregame/v1/matches/{}", auth.glz_base(), match_id);
        let started = std::time::Instant::now();
        let result = self.get_json::<PregameMatchResponse>(&url, auth).await;
        if super::dev_sync_logging_enabled() {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            if let Ok(pg) = &result {
                let slots = pg.enemy_team.as_ref().map(|t| t.slots);
                tracing::debug!(
                    elapsed_ms, team_size = pg.enemy_team_size,
                    returned_slots = ?slots.map(|s| s.total),
                    populated_subjects = ?slots.map(|s| s.populated),
                    uuid_shaped_subjects = ?slots.map(|s| s.uuid_shaped),
                    "pregame opponent availability"
                );
            } else {
                tracing::debug!(elapsed_ms, "pregame match request failed");
            }
        }
        result
    }

    pub async fn get_coregame_match_id(
        &self,
        auth: &RiotSessionAuth,
    ) -> Result<String, RiotApiError> {
        let url = format!(
            "{}/core-game/v1/players/{}",
            auth.glz_base(),
            auth.self_puuid
        );
        let parsed: MatchIdResponse = self.get_json(&url, auth).await?;
        Ok(parsed.match_id)
    }

    pub async fn get_coregame_match(
        &self,
        auth: &RiotSessionAuth,
        match_id: &str,
    ) -> Result<CoreGameMatchResponse, RiotApiError> {
        let url = format!("{}/core-game/v1/matches/{}", auth.glz_base(), match_id);
        self.get_json(&url, auth).await
    }

    /// Resolve Riot IDs in safe chunks of 10 (Riot's name-service can drop entries above ~10).
    /// Multiple chunks (e.g., 12-player Deathmatch) execute concurrently over HTTP/2.
    pub async fn batch_name_service(
        &self,
        auth: &RiotSessionAuth,
        puuids: &[String],
    ) -> Result<Vec<NameServiceEntry>, RiotApiError> {
        if puuids.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!("{}/name-service/v2/players", auth.pd_base());
        if puuids.len() <= 10 {
            let body = serde_json::to_string(puuids)?;
            let bytes = self.send_bytes(Method::PUT, &url, auth, Some(body)).await?;
            return parse_name_service_entries(&bytes);
        }

        let chunk_futs = puuids.chunks(10).map(|chunk| {
            let url = url.as_str();
            async move {
                let body = serde_json::to_string(chunk)?;
                let bytes = self.send_bytes(Method::PUT, url, auth, Some(body)).await?;
                parse_name_service_entries(&bytes)
            }
        });
        let chunk_results = join_all(chunk_futs).await;
        merge_name_service_chunk_results(chunk_results)
    }

    /// Fetch the local player's account level (`GET /account-xp/v1/players/{puuid}`).
    pub async fn get_account_level(&self, auth: &RiotSessionAuth) -> Result<u32, RiotApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct AccountXpResp {
            progress: Option<XpProgress>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct XpProgress {
            #[serde(default)]
            level: u32,
        }
        let url = format!(
            "{}/account-xp/v1/players/{}",
            auth.pd_base(),
            auth.self_puuid
        );
        let parsed: AccountXpResp = self.get_json(&url, auth).await?;
        Ok(parsed.progress.map(|p| p.level).unwrap_or(0))
    }

    pub async fn get_player_ranks(
        &self,
        auth: &RiotSessionAuth,
        puuid: &str,
        seasons: &SeasonMetadata,
    ) -> Result<ExtractedRanks, RiotApiError> {
        let url = format!("{}/mmr/v1/players/{}", auth.pd_base(), puuid);
        let val: serde_json::Value = self.get_json(&url, auth).await?;
        Ok(extract_ranks_from_mmr(&val, seasons))
    }

    pub(super) async fn get_match_history(
        &self,
        auth: &RiotSessionAuth,
        puuid: &str,
        start: usize,
        limiter: &super::SharedRateLimiter,
    ) -> Result<Vec<MatchHistoryItem>, RiotApiError> {
        let key = (auth.self_puuid.clone(), puuid.to_owned(), start);
        let ttl = Duration::from_secs(90);
        if let Ok(cache) = self.history.lock()
            && let Some((at, items)) = cache.get(&key)
            && at.elapsed() < ttl
        {
            return Ok(items.clone());
        }

        // Competitive updates supply both the history index and the signed RR in one call.
        let end = start + 20;
        let query = format!("{puuid}?startIndex={start}&endIndex={end}&queue=competitive");
        let base = auth.pd_base();
        let url = format!(
            "{base}/mmr/v1/players/{puuid}/competitiveupdates?startIndex={start}&endIndex={end}&queue=competitive"
        );
        limiter.pace_request(super::PD_MIN_REQUEST_GAP_MS).await;
        let result = self
            .send_bytes(Method::GET, &url, auth, None)
            .await
            .and_then(|bytes| Ok(serde_json::from_slice::<MatchHistoryResponse>(&bytes)?.history));
        let mut items = match result {
            Err(err @ RiotApiError::RateLimited(_)) => return Err(err),
            Ok(items) if !items.is_empty() || start > 0 => items,
            _ => {
                limiter.pace_request(super::PD_MIN_REQUEST_GAP_MS).await;
                let url = format!("{base}/match-history/v1/history/{query}");
                let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
                serde_json::from_slice::<MatchHistoryResponse>(&bytes)?.history
            }
        };
        items.truncate(20);
        for item in &mut items {
            item.queue_id = "competitive".into();
        }
        if let Ok(mut cache) = self.history.lock() {
            cache.retain(|_, (at, _)| at.elapsed() < ttl);
            if cache.len() >= 64 {
                cache.clear();
            }
            cache.insert(key, (std::time::Instant::now(), items.clone()));
        }
        Ok(items)
    }

    pub async fn get_match_details_raw(
        &self,
        auth: &RiotSessionAuth,
        match_id: &str,
    ) -> Result<Vec<u8>, RiotApiError> {
        let url = format!("{}/match-details/v1/matches/{}", auth.pd_base(), match_id);
        self.send_bytes(Method::GET, &url, auth, None).await
    }

    /// Fetch player wallet balances (VP, Radianite, Kingdom Credits).
    pub async fn get_wallet(&self, auth: &RiotSessionAuth) -> Result<WalletBalances, RiotApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct WalletResp {
            #[serde(default)]
            balances: HashMap<String, i64>,
        }
        let url = format!("{}/store/v1/wallet/{}", auth.pd_base(), auth.self_puuid);
        let parsed: WalletResp = self.get_json(&url, auth).await?;
        Ok(WalletBalances {
            vp: *parsed.balances.get(VP_CURRENCY_ID).unwrap_or(&0),
            radianite: *parsed.balances.get(RADIANITE_CURRENCY_ID).unwrap_or(&0),
            kingdom_credits: *parsed.balances.get(KC_CURRENCY_ID).unwrap_or(&0),
        })
    }

    /// Fetch Daily Shop, Featured Bundle, and optional Night Market (`POST /store/v3/storefront/{puuid}`).
    pub(super) async fn post_storefront(
        &self,
        auth: &RiotSessionAuth,
        catalog: &StaticCatalog,
        limiter: &super::SharedRateLimiter,
    ) -> Result<ShopSnapshot, RiotApiError> {
        let url = format!("{}/store/v3/storefront/{}", auth.pd_base(), auth.self_puuid);
        limiter.pace_request(super::PD_MIN_REQUEST_GAP_MS).await;
        let bytes = self
            .send_bytes(Method::POST, &url, auth, Some("{}".to_string()))
            .await?;
        let mut shop = parse_storefront_v3(&bytes, catalog)?;
        limiter.pace_request(super::PD_MIN_REQUEST_GAP_MS).await;
        shop.wallet = self.get_wallet(auth).await?;
        Ok(shop)
    }

    /// Fetch active account restrictions / queue bans (`GET /restrictions/v3/penalties`).
    pub async fn get_penalties(
        &self,
        auth: &RiotSessionAuth,
    ) -> Result<Vec<crate::models::AccountPenalty>, RiotApiError> {
        let url = format!("{}/restrictions/v3/penalties", auth.pd_base());
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        parse_penalties_v3(&bytes)
    }

    /// Fetch the signed-in player's current party ID (`GET /parties/v1/players/{puuid}`).
    pub async fn get_player_party_id(
        &self,
        auth: &RiotSessionAuth,
    ) -> Result<Option<String>, RiotApiError> {
        let url = format!("{}/parties/v1/players/{}", auth.glz_base(), auth.self_puuid);
        let bytes = match self.send_bytes(Method::GET, &url, auth, None).await {
            Ok(b) => b,
            Err(RiotApiError::NotFound | RiotApiError::Status(404)) => return Ok(None),
            Err(e) => return Err(e),
        };
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Resp {
            #[serde(rename = "CurrentPartyID", default)]
            current_party_id: String,
        }
        let parsed: Resp = serde_json::from_slice(&bytes)?;
        if parsed.current_party_id.trim().is_empty() {
            Ok(None)
        } else {
            Ok(Some(parsed.current_party_id))
        }
    }

    /// Fetch live party details (`GET /parties/v1/parties/{party_id}`).
    pub async fn get_party(
        &self,
        auth: &RiotSessionAuth,
        party_id: &str,
    ) -> Result<crate::models::PartyState, RiotApiError> {
        let url = format!("{}/parties/v1/parties/{}", auth.glz_base(), party_id);
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        parse_party_state(&bytes, &auth.self_puuid)
    }

    /// Toggle party accessibility (`POST /parties/v1/parties/{party_id}/accessibility`).
    pub async fn set_party_accessibility(
        &self,
        auth: &RiotSessionAuth,
        party_id: &str,
        accessibility: crate::models::PartyAccessibility,
    ) -> Result<crate::models::PartyState, RiotApiError> {
        let url = format!(
            "{}/parties/v1/parties/{}/accessibility",
            auth.glz_base(),
            party_id
        );
        let val = match accessibility {
            crate::models::PartyAccessibility::Open => "OPEN",
            crate::models::PartyAccessibility::Closed => "CLOSED",
        };
        let body = serde_json::json!({ "accessibility": val }).to_string();
        let bytes = self
            .send_bytes(Method::POST, &url, auth, Some(body))
            .await?;
        parse_party_state(&bytes, &auth.self_puuid)
    }

    /// Generate a shareable party invite code (`POST /parties/v1/parties/{party_id}/invitecode`).
    pub async fn generate_party_code(
        &self,
        auth: &RiotSessionAuth,
        party_id: &str,
    ) -> Result<crate::models::PartyState, RiotApiError> {
        let url = format!(
            "{}/parties/v1/parties/{}/invitecode",
            auth.glz_base(),
            party_id
        );
        let bytes = self
            .send_bytes(Method::POST, &url, auth, Some("{}".into()))
            .await?;
        parse_party_state(&bytes, &auth.self_puuid)
    }

    /// Disable the active party invite code (`DELETE /parties/v1/parties/{party_id}/invitecode`).
    pub async fn disable_party_code(
        &self,
        auth: &RiotSessionAuth,
        party_id: &str,
    ) -> Result<crate::models::PartyState, RiotApiError> {
        let url = format!(
            "{}/parties/v1/parties/{}/invitecode",
            auth.glz_base(),
            party_id
        );
        let bytes = self.send_bytes(Method::DELETE, &url, auth, None).await?;
        parse_party_state(&bytes, &auth.self_puuid)
    }

    /// Join another player's party by invite code (`POST /parties/v1/players/joinbycode/{code}`).
    pub async fn join_party_by_code(
        &self,
        auth: &RiotSessionAuth,
        code: &str,
    ) -> Result<Option<String>, RiotApiError> {
        let encoded: String = url::form_urlencoded::byte_serialize(code.as_bytes()).collect();
        let url = format!(
            "{}/parties/v1/players/joinbycode/{}",
            auth.glz_base(),
            encoded
        );
        let bytes = self
            .send_bytes(Method::POST, &url, auth, Some("{}".into()))
            .await?;
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
        Ok(v.get("CurrentPartyID")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned))
    }

    /// Invite a player to the current party by Riot ID (`POST /parties/v1/parties/{party_id}/invites/name/{name}/tag/{tag}`).
    pub async fn invite_to_party_by_name(
        &self,
        auth: &RiotSessionAuth,
        party_id: &str,
        game_name: &str,
        tag_line: &str,
    ) -> Result<(), RiotApiError> {
        let enc_name: String = url::form_urlencoded::byte_serialize(game_name.as_bytes()).collect();
        let enc_tag: String = url::form_urlencoded::byte_serialize(tag_line.as_bytes()).collect();
        let url = format!(
            "{}/parties/v1/parties/{}/invites/name/{}/tag/{}",
            auth.glz_base(),
            party_id,
            enc_name,
            enc_tag
        );
        let _ = self
            .send_bytes(Method::POST, &url, auth, Some("{}".into()))
            .await?;
        Ok(())
    }
}

fn parse_penalties_v3(bytes: &[u8]) -> Result<Vec<crate::models::AccountPenalty>, RiotApiError> {
    let root: serde_json::Value = serde_json::from_slice(bytes)?;
    let now = chrono::Utc::now().timestamp();
    let Some(arr) = root.get("Penalties").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for p in arr {
        let id = p
            .get("ID")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let reason = p
            .get("Reason")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let expiry_str = p.get("Expiry").and_then(|v| v.as_str()).unwrap_or_default();
        let expires_at = chrono::DateTime::parse_from_rfc3339(expiry_str)
            .ok()
            .map(|dt| dt.timestamp());
        // Skip already-expired penalties.
        if let Some(exp) = expires_at
            && exp <= now
        {
            continue;
        }
        let is_indefinite = p
            .get("IsIndefinite")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || expires_at.is_some_and(|exp| exp - now > 10 * 365 * 86_400);

        let has_queue = p
            .get("QueueRestrictionEffect")
            .is_some_and(|v| !v.is_null());
        let has_chat = p.get("RiotRestrictionEffect").is_some_and(|v| !v.is_null())
            || reason.to_ascii_lowercase().contains("chat")
            || reason.to_ascii_lowercase().contains("comms");
        let label = if has_queue {
            let queues = p
                .pointer("/QueueRestrictionEffect/QueueIDs")
                .and_then(|v| v.as_array());
            let comp_only = queues.is_some_and(|qs| {
                !qs.is_empty()
                    && qs.iter().all(|q| {
                        q.as_str()
                            .is_some_and(|s| s.eq_ignore_ascii_case("competitive"))
                    })
            });
            if comp_only {
                "Competitive queue restricted".to_string()
            } else {
                "Queue restricted".to_string()
            }
        } else if has_chat {
            "Chat restricted".to_string()
        } else if reason.to_ascii_lowercase().contains("afk")
            || reason.to_ascii_lowercase().contains("dodge")
        {
            "Queue penalty active".to_string()
        } else {
            "Restriction active".to_string()
        };

        out.push(crate::models::AccountPenalty {
            id,
            reason,
            label,
            is_queue_restriction: has_queue,
            is_indefinite,
            expires_at: if is_indefinite { None } else { expires_at },
        });
    }
    // Queue restrictions first, then longest remaining duration.
    out.sort_by(|a, b| {
        b.is_queue_restriction
            .cmp(&a.is_queue_restriction)
            .then_with(|| b.is_indefinite.cmp(&a.is_indefinite))
            .then_with(|| b.expires_at.cmp(&a.expires_at))
    });
    Ok(out)
}

fn parse_party_state(
    bytes: &[u8],
    self_puuid: &str,
) -> Result<crate::models::PartyState, RiotApiError> {
    let root: serde_json::Value = serde_json::from_slice(bytes)?;
    let party_id = root
        .get("ID")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let accessibility = match root.get("Accessibility").and_then(|v| v.as_str()) {
        Some(s) if s.eq_ignore_ascii_case("OPEN") => Some(crate::models::PartyAccessibility::Open),
        Some(s) if s.eq_ignore_ascii_case("CLOSED") => {
            Some(crate::models::PartyAccessibility::Closed)
        }
        _ => None,
    };
    let queue_id = root
        .pointer("/MatchmakingData/QueueID")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let invite_code = root
        .get("InviteCode")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let max_size = root
        .get("MaxPartySize")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .or(Some(5));

    let mut members = Vec::new();
    let mut can_manage = false;
    if let Some(arr) = root.get("Members").and_then(|v| v.as_array()) {
        for m in arr {
            let puuid = m
                .get("Subject")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let is_self = puuid.eq_ignore_ascii_case(self_puuid);
            let is_leader = m.get("IsOwner").and_then(|v| v.as_bool()).unwrap_or(false);
            if is_self && is_leader {
                can_manage = true;
            }
            let is_ready = m.get("IsReady").and_then(|v| v.as_bool());
            let incognito = m
                .pointer("/PlayerIdentity/Incognito")
                .and_then(|v| v.as_bool());
            members.push(crate::models::PartyMember {
                puuid,
                riot_id: None,
                is_self,
                is_leader,
                is_ready,
                incognito,
            });
        }
    }
    // Leader first, then service order.
    members.sort_by_key(|m| !m.is_leader);

    Ok(crate::models::PartyState {
        party_id,
        accessibility,
        queue_id,
        max_size,
        invite_code,
        can_manage,
        members,
    })
}

/// Zero-copy typed parser for `POST /store/v3/storefront/{puuid}`.
fn parse_storefront_v3(
    bytes: &[u8],
    catalog: &StaticCatalog,
) -> Result<ShopSnapshot, RiotApiError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct StoreResp {
        featured_bundle: Option<FeaturedBundleBlock>,
        skins_panel_layout: Option<SkinsPanelBlock>,
        bonus_store: Option<BonusStoreBlock>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct FeaturedBundleBlock {
        #[serde(default)]
        bundles: Vec<RawBundleOffer>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct RawBundleOffer {
        #[serde(rename = "DataAssetID", default)]
        data_asset_id: String,
        #[serde(default)]
        duration_remaining_in_seconds: i64,
        #[serde(default)]
        total_discounted_cost: Option<HashMap<String, i64>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct SkinsPanelBlock {
        #[serde(default)]
        single_item_offers_remaining_duration_in_seconds: i64,
        #[serde(default)]
        single_item_store_offers: Vec<RawOffer>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct RawOffer {
        #[serde(rename = "OfferID", default)]
        offer_id: String,
        #[serde(default)]
        cost: HashMap<String, i64>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct BonusStoreBlock {
        #[serde(default)]
        bonus_store_remaining_duration_in_seconds: i64,
        #[serde(default)]
        bonus_store_offers: Vec<RawBonusOffer>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct RawBonusOffer {
        #[serde(default)]
        discount_percent: i64,
        #[serde(default)]
        discount_costs: HashMap<String, i64>,
        offer: RawOffer,
    }

    let parsed = serde_json::from_slice::<StoreResp>(bytes)?;

    let resolve_skin = |offer_id: &str| -> (String, String, u32, Option<String>) {
        let key = offer_id.to_ascii_lowercase();
        if let Some(asset) = catalog.skin_levels.get(&key) {
            let (tier_name, rgb) = asset
                .content_tier_uuid
                .as_deref()
                .and_then(|ct| catalog.content_tiers.get(ct))
                .map(|ct| (ct.dev_name.clone(), ct.highlight_rgb))
                .unwrap_or_else(|| ("Skin".to_string(), 0x94B5FF));
            (
                asset.display_name.clone(),
                tier_name,
                rgb,
                asset.display_icon_url.clone(),
            )
        } else {
            (offer_id.to_string(), "Skin".to_string(), 0x94B5FF, None)
        }
    };

    let featured_bundle = parsed
        .featured_bundle
        .and_then(|fb| fb.bundles.into_iter().next())
        .map(|b| {
            let key = b.data_asset_id.to_ascii_lowercase();
            let (name, icon) = catalog
                .bundles
                .get(&key)
                .map(|a| (a.display_name.clone(), a.display_icon_url.clone()))
                .unwrap_or_else(|| ("Featured Bundle".to_string(), None));
            let total_vp = b
                .total_discounted_cost
                .as_ref()
                .and_then(|c| c.get(VP_CURRENCY_ID).copied());
            ShopBundle {
                bundle_uuid: b.data_asset_id,
                display_name: name,
                remaining_secs: b.duration_remaining_in_seconds,
                total_vp,
                icon_url: icon,
            }
        });

    let (daily_remaining_secs, daily_offers) = match parsed.skins_panel_layout {
        Some(panel) => {
            let offers = panel
                .single_item_store_offers
                .into_iter()
                .map(|o| {
                    let (name, tier_name, rgb, icon) = resolve_skin(&o.offer_id);
                    let cost_vp = *o.cost.get(VP_CURRENCY_ID).unwrap_or(&0);
                    ShopOfferItem {
                        offer_id: o.offer_id,
                        display_name: name,
                        tier_name,
                        tier_color_rgb: rgb,
                        cost_vp,
                        icon_url: icon,
                    }
                })
                .collect();
            (
                panel.single_item_offers_remaining_duration_in_seconds,
                offers,
            )
        }
        None => (0, Vec::new()),
    };

    let (night_market_remaining_secs, night_market) = match parsed.bonus_store {
        Some(bonus) if !bonus.bonus_store_offers.is_empty() => {
            let offers = bonus
                .bonus_store_offers
                .into_iter()
                .map(|b| {
                    let (name, tier_name, rgb, icon) = resolve_skin(&b.offer.offer_id);
                    let base_vp = *b.offer.cost.get(VP_CURRENCY_ID).unwrap_or(&0);
                    let discount_vp = *b.discount_costs.get(VP_CURRENCY_ID).unwrap_or(&base_vp);
                    NightMarketOffer {
                        offer_id: b.offer.offer_id,
                        display_name: name,
                        tier_name,
                        tier_color_rgb: rgb,
                        base_vp,
                        discount_vp,
                        discount_percent: b.discount_percent,
                        icon_url: icon,
                    }
                })
                .collect();
            (
                Some(bonus.bonus_store_remaining_duration_in_seconds),
                offers,
            )
        }
        _ => (None, Vec::new()),
    };

    Ok(ShopSnapshot {
        wallet: WalletBalances::default(),
        daily_remaining_secs,
        daily_offers,
        featured_bundle,
        night_market_remaining_secs,
        night_market,
    })
}

/// Extract current competitive rank and normalized all-time peak rank from `/mmr/v1/players/{puuid}`.
pub fn extract_ranks_from_mmr(mmr: &serde_json::Value, seasons: &SeasonMetadata) -> ExtractedRanks {
    let Some(seasonal_map) = mmr
        .pointer("/QueueSkills/competitive/SeasonalInfoBySeasonID")
        .and_then(|v| v.as_object())
    else {
        return ExtractedRanks::default();
    };

    let mut current: Option<RankInfo> = None;
    let mut peak: Option<(u32, String, RankInfo)> = None;

    for (raw_season_id, entry) in seasonal_map {
        let season_id = raw_season_id.to_ascii_lowercase();
        let is_pre_ep5 = seasons.pre_episode_5_acts.contains(&season_id);
        let season_name = seasons.season_names.get(&season_id).cloned();
        let start_time = seasons
            .season_start_times
            .get(&season_id)
            .cloned()
            .unwrap_or_default();

        let comp_tier = entry
            .get("CompetitiveTier")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let rr = entry
            .get("RankedRating")
            .and_then(|v| v.as_i64())
            .map(|x| x as i32);
        let lb = entry
            .get("LeaderboardRank")
            .and_then(|v| v.as_u64())
            .filter(|&x| x > 0)
            .map(|x| x as u32);

        let norm_comp = normalize_tier(comp_tier, is_pre_ep5);

        if seasons.active_act_id.as_deref() == Some(season_id.as_str()) {
            let act_games = entry
                .get("NumberOfGames")
                .and_then(|v| v.as_u64())
                .map(|x| x as u32);
            let act_wins = entry
                .get("NumberOfWinsWithPlacements")
                .or_else(|| entry.get("NumberOfWins"))
                .and_then(|v| v.as_u64())
                .map(|x| x as u32);
            current = Some(RankInfo {
                tier: norm_comp,
                rr: if norm_comp > 2 { rr } else { None },
                leaderboard_rank: if norm_comp >= 24 { lb } else { None },
                season_id: Some(season_id.clone()),
                season_name: season_name.clone(),
                act_wins,
                act_games,
            });
        }

        // Peak candidate: max of CompetitiveTier and positive-win WinsByTier keys (> 2).
        let mut season_peak = if norm_comp > 2 { norm_comp } else { 0 };
        if let Some(wins_by_tier) = entry.get("WinsByTier").and_then(|v| v.as_object()) {
            for (tier_key, wins_val) in wins_by_tier {
                if wins_val.as_u64().unwrap_or(0) == 0 {
                    continue;
                }
                if let Ok(raw_t) = tier_key.parse::<u32>()
                    && raw_t > 2
                {
                    season_peak = season_peak.max(normalize_tier(raw_t, is_pre_ep5));
                }
            }
        }

        if season_peak > 2 {
            let replace = match &peak {
                None => true,
                Some((best_tier, best_start, _)) => {
                    season_peak > *best_tier
                        || (season_peak == *best_tier && start_time > *best_start)
                }
            };
            if replace {
                peak = Some((
                    season_peak,
                    start_time,
                    RankInfo {
                        tier: season_peak,
                        rr: None,
                        leaderboard_rank: None,
                        season_id: Some(season_id),
                        season_name,
                        act_wins: None,
                        act_games: None,
                    },
                ));
            }
        }
    }

    ExtractedRanks {
        current,
        peak: peak.map(|(_, _, info)| info),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMatch<'a> {
    #[serde(borrow)]
    match_info: RawMatchInfo<'a>,
    #[serde(borrow, default)]
    players: Vec<RawMatchPlayer<'a>>,
    #[serde(borrow, default)]
    teams: Option<Vec<RawMatchTeam<'a>>>,
    #[serde(borrow, default)]
    round_results: Option<Vec<RawRoundResult<'a>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMatchInfo<'a> {
    match_id: &'a str,
    #[serde(default)]
    map_id: &'a str,
    #[serde(rename = "queueID", default)]
    queue_id: &'a str,
    #[serde(default)]
    game_start_millis: i64,
    #[serde(default)]
    game_length_millis: i64,
    #[serde(default)]
    completion_state: &'a str,
    #[serde(default)]
    season_id: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMatchPlayer<'a> {
    subject: &'a str,
    #[serde(default)]
    team_id: &'a str,
    #[serde(default)]
    character_id: &'a str,
    #[serde(default)]
    party_id: &'a str,
    #[serde(default)]
    competitive_tier: u32,
    #[serde(default)]
    account_level: u32,
    stats: Option<RawPlayerStats>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPlayerStats {
    #[serde(default)]
    kills: u32,
    #[serde(default)]
    deaths: u32,
    #[serde(default)]
    assists: u32,
    #[serde(default)]
    score: u32,
    #[serde(default)]
    rounds_played: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMatchTeam<'a> {
    team_id: &'a str,
    #[serde(default)]
    won: bool,
    rounds_won: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRoundResult<'a> {
    #[serde(borrow, default)]
    player_stats: Vec<RawRoundPlayerStats<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRoundPlayerStats<'a> {
    subject: &'a str,
    #[serde(default, borrow)]
    damage: Option<Vec<RawDamageEntry<'a>>>,
    #[serde(borrow)]
    kills: Option<Vec<RawKill<'a>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawKill<'a> {
    #[serde(default)]
    round_time: u32,
    #[serde(default)]
    killer: &'a str,
    #[serde(default)]
    victim: &'a str,
    #[serde(default, borrow)]
    assistants: Vec<&'a str>,
}

#[derive(Deserialize)]
struct RawDamageEntry<'a> {
    #[serde(default)]
    receiver: &'a str,
    #[serde(default)]
    damage: u32,
    #[serde(default)]
    headshots: u32,
    #[serde(default)]
    bodyshots: u32,
    #[serde(default)]
    legshots: u32,
}

fn raw_match_is_ffa(parsed: &RawMatch<'_>) -> bool {
    parsed
        .match_info
        .queue_id
        .eq_ignore_ascii_case("deathmatch")
}

fn resolve_team_outcome(
    teams: &[RawMatchTeam<'_>],
    self_team_id: &str,
    completion_state: &str,
    is_ffa: bool,
) -> (MatchOutcome, Option<u32>, Option<u32>) {
    let self_team_id = self_team_id.trim();
    if is_ffa
        || self_team_id.is_empty()
        || self_team_id.eq_ignore_ascii_case("Neutral")
        || teams.len() != 2
        || !teams
            .iter()
            .any(|t| t.team_id.eq_ignore_ascii_case(self_team_id))
    {
        return (MatchOutcome::Unknown, None, None);
    }
    let mut ally_won = None;
    let mut enemy_won = None;
    let mut ally_rounds = None;
    let mut enemy_rounds = None;
    for t in teams {
        if t.team_id.eq_ignore_ascii_case(self_team_id) {
            ally_won = Some(t.won);
            ally_rounds = t.rounds_won;
        } else {
            enemy_won = Some(t.won);
            enemy_rounds = t.rounds_won;
        }
    }
    let total_rounds = ally_rounds.unwrap_or(0) + enemy_rounds.unwrap_or(0);
    let outcome = if completion_state.eq_ignore_ascii_case("All_Disconnected") {
        MatchOutcome::Unknown
    } else if completion_state.eq_ignore_ascii_case("Remake")
        || (completion_state.eq_ignore_ascii_case("Surrendered") && total_rounds <= 2)
        || (ally_won == Some(false) && enemy_won == Some(false) && total_rounds <= 2)
    {
        MatchOutcome::Remake
    } else if completion_state == "VoteDraw"
        || (ally_won == Some(false) && enemy_won == Some(false))
    {
        MatchOutcome::Draw
    } else if ally_won == Some(true) {
        MatchOutcome::Win
    } else if enemy_won == Some(true) {
        MatchOutcome::Loss
    } else {
        MatchOutcome::Unknown
    };
    (outcome, ally_rounds, enemy_rounds)
}

fn parse_match_summary_from_raw(parsed: &RawMatch<'_>, target_puuid: &str) -> Option<MatchSummary> {
    let player = parsed
        .players
        .iter()
        .find(|p| p.subject.eq_ignore_ascii_case(target_puuid))?;
    let stats = player.stats.as_ref()?;

    let mut total_dmg: u32 = 0;
    let mut hs: u32 = 0;
    let mut bs: u32 = 0;
    let mut ls: u32 = 0;
    let mut has_round_damage = false;
    let mut combat = crate::models::RoundStats::default();
    let team = |id: &str| {
        parsed
            .players
            .iter()
            .find(|p| p.subject == id && !p.team_id.is_empty())
            .map(|p| p.team_id)
    };
    let enemy = |id: &str| team(id).is_some_and(|t| t != player.team_id);
    let me = player.subject;

    if let Some(rounds) = &parsed.round_results {
        for round in rounds {
            let rows = &round.player_stats;
            let present = !player.team_id.is_empty()
                && rows.iter().any(|p| p.subject == me)
                && rows.iter().any(|p| enemy(p.subject));
            if present && rows.iter().all(|p| p.kills.is_some()) {
                let kills = rows.iter().flat_map(|p| p.kills.iter().flatten());
                let duels = kills.clone().filter(
                    |k| matches!((team(k.killer), team(k.victim)), (Some(a), Some(b)) if a != b),
                );
                if let Some(first) = duels.clone().min_by_key(|k| k.round_time) {
                    combat.first_bloods += u32::from(first.killer == me);
                    combat.first_deaths += u32::from(first.victim == me);
                }
                let mut deaths = kills.filter(|k| k.victim == me);
                let contributed = duels
                    .clone()
                    .any(|k| k.killer == me || k.assistants.contains(&me));
                let traded = deaths.clone().any(|death| {
                    enemy(death.killer)
                        && duels.clone().any(|k| {
                            k.victim == death.killer
                                && k.killer != me
                                && team(k.killer) == Some(player.team_id)
                                && matches!(
                                    k.round_time.checked_sub(death.round_time),
                                    Some(1..=5000)
                                )
                        })
                });
                combat.rounds += 1;
                combat.kast += u32::from(contributed || traded || deaths.next().is_none());
            }
            if present
                && rows.iter().all(|p| {
                    p.damage
                        .as_ref()
                        .is_some_and(|hits| hits.iter().all(|d| !d.receiver.is_empty()))
                })
            {
                combat.damage_rounds += 1;
                for p in rows {
                    for hit in p.damage.iter().flatten() {
                        if p.subject == me && enemy(hit.receiver) {
                            combat.damage_delta += i64::from(hit.damage);
                        } else if hit.receiver == me && enemy(p.subject) {
                            combat.damage_delta -= i64::from(hit.damage);
                        }
                    }
                }
            }
            for ps in &round.player_stats {
                if !ps.subject.eq_ignore_ascii_case(target_puuid) {
                    continue;
                }
                if let Some(hits) = &ps.damage
                    && !hits.is_empty()
                {
                    has_round_damage = true;
                    for d in hits {
                        total_dmg = total_dmg.saturating_add(d.damage);
                        hs = hs.saturating_add(d.headshots);
                        bs = bs.saturating_add(d.bodyshots);
                        ls = ls.saturating_add(d.legshots);
                    }
                }
            }
        }
    }

    let is_ffa = raw_match_is_ffa(parsed);
    let (outcome, ally_rounds, enemy_rounds) = parsed
        .teams
        .as_deref()
        .filter(|teams| {
            teams.len() == 2
                && !is_ffa
                && !player.team_id.trim().is_empty()
                && teams
                    .iter()
                    .any(|t| t.team_id.eq_ignore_ascii_case(player.team_id))
        })
        .map(|teams| {
            resolve_team_outcome(
                teams,
                player.team_id,
                parsed.match_info.completion_state,
                is_ffa,
            )
        })
        .unwrap_or((MatchOutcome::Unknown, None, None));

    Some(MatchSummary {
        match_id: parsed.match_info.match_id.to_string(),
        map_id: parsed.match_info.map_id.to_string(),
        queue_id: parsed.match_info.queue_id.to_string(),
        agent_id: player.character_id.to_string(),
        started_at: parsed.match_info.game_start_millis / 1000,
        outcome,
        surrendered: parsed.match_info.completion_state == "Surrendered",
        ally_rounds,
        enemy_rounds,
        kills: stats.kills,
        deaths: stats.deaths,
        assists: stats.assists,
        score: stats.score,
        rounds_played: stats.rounds_played,
        damage: has_round_damage.then_some(total_dmg),
        headshots: has_round_damage.then_some(hs),
        bodyshots: has_round_damage.then_some(bs),
        legshots: has_round_damage.then_some(ls),
        combat,
        rr_delta: None,
    })
}

/// Zero-copy typed parser for `/match-details/v1/matches/{matchID}` (avoids allocating a
/// `serde_json::Value` DOM over 150 KiB – 1.5 MiB payloads).
pub fn parse_match_summary(raw_json: &[u8], target_puuid: &str) -> Option<MatchSummary> {
    let parsed: RawMatch<'_> = serde_json::from_slice(raw_json).ok()?;
    parse_match_summary_from_raw(&parsed, target_puuid)
}

/// Per-player stats and party membership extracted from `/match-details/v1/matches/{matchID}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalizedPlayerDetail {
    pub subject: String,
    pub team_id: String,
    pub character_id: String,
    pub party_id: Option<String>,
    pub competitive_tier: Option<u32>,
    pub account_level: Option<u32>,
    pub kills: Option<u32>,
    pub deaths: Option<u32>,
    pub assists: Option<u32>,
}

/// Match-wide finalization data for updating a locally recorded match.
#[derive(Debug, Clone, PartialEq)]
pub struct FinalizedMatchDetails {
    pub match_id: String,
    pub map_id: String,
    pub outcome: MatchOutcome,
    pub ally_rounds: Option<u32>,
    pub enemy_rounds: Option<u32>,
    pub self_acs: Option<f64>,
    pub self_hs_pct: Option<f64>,
    pub self_adr: Option<f64>,
    pub self_first_bloods: Option<u32>,
    pub self_aces: Option<u32>,
    pub duration_secs: Option<u32>,
    pub surrendered: bool,
    pub season_id: String,
    pub queue_id: String,
    pub started_at: Option<i64>,
    pub players: Vec<FinalizedPlayerDetail>,
}

/// Zero-copy single-pass parser extracting outcome, round score, per-player K/D/A, and `partyId`
/// from `/match-details/v1/matches/{matchID}`.
pub fn parse_recorded_match_details(
    raw_json: &[u8],
    self_puuid: &str,
) -> Option<FinalizedMatchDetails> {
    let parsed: RawMatch<'_> = serde_json::from_slice(raw_json).ok()?;
    let self_team_id = parsed
        .players
        .iter()
        .find(|p| p.subject.eq_ignore_ascii_case(self_puuid))
        .map(|p| p.team_id)
        .unwrap_or("");

    let is_ffa = raw_match_is_ffa(&parsed);
    let (outcome, ally_rounds, enemy_rounds) = parsed
        .teams
        .as_deref()
        .filter(|teams| {
            teams.len() == 2
                && !is_ffa
                && !self_team_id.trim().is_empty()
                && teams
                    .iter()
                    .any(|t| t.team_id.eq_ignore_ascii_case(self_team_id))
        })
        .map(|teams| {
            resolve_team_outcome(
                teams,
                self_team_id,
                parsed.match_info.completion_state,
                is_ffa,
            )
        })
        .unwrap_or((MatchOutcome::Unknown, None, None));

    let rounds = parsed.round_results.as_deref().unwrap_or(&[]);
    let self_aces = rounds
        .iter()
        .filter(|rr| {
            rr.player_stats
                .iter()
                .find(|p| p.subject.eq_ignore_ascii_case(self_puuid))
                .and_then(|ps| ps.kills.as_ref())
                .is_some_and(|kills| kills.len() >= 5)
        })
        .count() as u32;

    let summary = parse_match_summary_from_raw(&parsed, self_puuid);
    let self_acs = summary
        .as_ref()
        .and_then(|s| (s.rounds_played > 0).then_some(s.score as f64 / s.rounds_played as f64));
    let self_adr = summary.as_ref().and_then(|s| {
        (s.rounds_played > 0)
            .then(|| s.damage.map(|d| d as f64 / s.rounds_played as f64))
            .flatten()
    });
    let self_hs_pct = summary.as_ref().and_then(|s| {
        let hs = s.headshots? as f64;
        let bs = s.bodyshots.unwrap_or(0) as f64;
        let ls = s.legshots.unwrap_or(0) as f64;
        let total = hs + bs + ls;
        (total > 0.0).then_some((hs / total) * 100.0)
    });
    let self_first_bloods = summary.as_ref().map(|s| s.combat.first_bloods);
    let duration_secs = (parsed.match_info.game_length_millis > 0)
        .then_some((parsed.match_info.game_length_millis / 1000) as u32);
    let surrendered = parsed
        .match_info
        .completion_state
        .eq_ignore_ascii_case("Surrendered");
    let season_id = parsed.match_info.season_id.to_string();
    let map_id = parsed.match_info.map_id.to_string();
    let queue_id = parsed.match_info.queue_id.to_string();
    let started_at = (parsed.match_info.game_start_millis > 0)
        .then_some(parsed.match_info.game_start_millis / 1000);

    let players = parsed
        .players
        .into_iter()
        .map(|p| FinalizedPlayerDetail {
            subject: p.subject.to_string(),
            team_id: p.team_id.to_string(),
            character_id: p.character_id.to_string(),
            party_id: (!p.party_id.trim().is_empty()).then(|| p.party_id.trim().to_string()),
            competitive_tier: (p.competitive_tier > 0).then_some(p.competitive_tier),
            account_level: (p.account_level > 0).then_some(p.account_level),
            kills: p.stats.as_ref().map(|s| s.kills),
            deaths: p.stats.as_ref().map(|s| s.deaths),
            assists: p.stats.as_ref().map(|s| s.assists),
        })
        .collect();

    Some(FinalizedMatchDetails {
        match_id: parsed.match_info.match_id.to_string(),
        map_id,
        outcome,
        ally_rounds,
        enemy_rounds,
        self_acs,
        self_hs_pct,
        self_adr,
        self_first_bloods,
        self_aces: (!rounds.is_empty()).then_some(self_aces),
        duration_secs,
        surrendered,
        season_id,
        queue_id,
        started_at,
        players,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn malformed_shop_is_not_a_zero_balance_snapshot() {
        assert!(parse_storefront_v3(b"invalid", &StaticCatalog::default()).is_err());
    }

    #[test]
    fn competitive_updates_keep_signed_rr_and_legacy_history_has_no_delta() {
        let data = br#"{"Matches":[{"MatchID":"m1","MatchStartTime":123,"RankedRatingEarned":-17},
            {"MatchID":"m2","RankedRatingEarned":0},{"MatchID":"m3","RankedRatingEarned":21}]}"#;
        let items = serde_json::from_slice::<MatchHistoryResponse>(data)
            .unwrap()
            .history;
        assert_eq!(items[0].game_start_time, 123);
        assert_eq!(
            items.iter().map(|m| m.rr_delta).collect::<Vec<_>>(),
            [Some(-17), Some(0), Some(21)]
        );
        let old = br#"{"History":[{"MatchID":"m","GameStartTime":456}]}"#;
        assert_eq!(
            serde_json::from_slice::<MatchHistoryResponse>(old)
                .unwrap()
                .history[0]
                .rr_delta,
            None
        );
    }

    #[test]
    fn trade_window_and_openings_use_round_time_and_opposing_teams() {
        let kill = |killer, victim, time| {
            serde_json::json!({
                "killer": killer, "victim": victim, "roundTime": time
            })
        };
        let round = |time| {
            serde_json::json!({"playerStats": [
                {"subject":"ally", "kills":[kill("ally","enemy",time)], "damage":[]},
                {"subject":"me", "kills":[kill("me","ally",1)], "damage":[
                    {"receiver":"enemy","damage":80},{"receiver":"ally","damage":10}]},
                {"subject":"enemy", "kills":[kill("enemy","me",100)], "damage":[{"receiver":"me","damage":150}]}
            ]})
        };
        let raw = serde_json::json!({
            "matchInfo":{"matchId":"test"},
            "players":[{"subject":"me","teamId":"A","stats":{}},
                {"subject":"ally","teamId":"A"},{"subject":"enemy","teamId":"B"}],
            "roundResults":[round(5100),round(5101),{"playerStats":[{"subject":"me"}]}]
        });
        let stats = parse_match_summary(raw.to_string().as_bytes(), "me")
            .unwrap()
            .combat;
        assert_eq!(stats.kast_pct(), Some(50.0));
        assert_eq!(stats.first_deaths, 2);
        assert_eq!(stats.opening_pct(), Some(0.0));
        assert_eq!(stats.dd_per_round(), Some(-70.0));
        assert_eq!(crate::models::RoundStats::default().opening_pct(), None);
    }

    use super::*;

    #[test]
    fn extracts_normalized_peak_rank_ignoring_placement_zero() {
        let mut seasons = SeasonMetadata {
            active_act_id: Some("act_now".into()),
            ..Default::default()
        };
        seasons.pre_episode_5_acts.insert("act_ep4".into());
        seasons
            .season_start_times
            .insert("act_ep4".into(), "2022-01-01T00:00:00Z".into());
        seasons
            .season_start_times
            .insert("act_now".into(), "2026-10-01T00:00:00Z".into());

        let mmr = serde_json::json!({
            "QueueSkills": {
                "competitive": {
                    "SeasonalInfoBySeasonID": {
                        "act_ep4": {
                            "CompetitiveTier": 21,
                            "RankedRating": 10,
                            "WinsByTier": { "0": 5, "21": 4 }
                        },
                        "act_now": {
                            "CompetitiveTier": 19,
                            "RankedRating": 54,
                            "LeaderboardRank": 0,
                            "WinsByTier": { "0": 3, "19": 8 }
                        }
                    }
                }
            }
        });

        let ranks = extract_ranks_from_mmr(&mmr, &seasons);
        assert_eq!(ranks.current.as_ref().unwrap().tier, 19); // Diamond 2
        assert_eq!(ranks.current.as_ref().unwrap().rr, Some(54));
        assert_eq!(ranks.peak.as_ref().unwrap().tier, 24); // Ep 4 Immortal 1 -> normalized 24
    }

    #[test]
    fn parses_match_details_hs_and_adr_from_round_results() {
        let raw = serde_json::json!({
            "matchInfo": {
                "matchId": "m-1",
                "mapId": "/Game/Maps/Ascent/Ascent",
                "queueID": "competitive",
                "gameStartMillis": 1700000000000_i64,
                "completionState": "Completed"
            },
            "players": [{
                "subject": "p-1",
                "teamId": "Blue",
                "characterId": "sova-id",
                "stats": { "kills": 16, "deaths": 12, "assists": 7, "score": 4400, "roundsPlayed": 22 }
            }],
            "teams": [
                { "teamId": "Blue", "won": true, "roundsWon": 13 },
                { "teamId": "Red", "won": false, "roundsWon": 9 }
            ],
            "roundResults": [{
                "playerStats": [{
                    "subject": "p-1",
                    "damage": [
                        { "damage": 160, "headshots": 1, "bodyshots": 3, "legshots": 0 }
                    ]
                }]
            }]
        });
        let summary = parse_match_summary(raw.to_string().as_bytes(), "p-1").unwrap();
        assert_eq!(summary.outcome, MatchOutcome::Win);
        assert_eq!(summary.ally_rounds, Some(13));
        assert_eq!(summary.enemy_rounds, Some(9));
        assert_eq!(summary.damage, Some(160));
        assert_eq!(summary.headshots, Some(1));
        assert_eq!(summary.bodyshots, Some(3));
    }

    #[test]
    fn parses_recorded_match_details_with_party_ids_and_kda() {
        let raw = serde_json::json!({
            "matchInfo": {
                "matchId": "m-party-1",
                "mapId": "/Game/Maps/Ascent/Ascent",
                "queueID": "competitive",
                "gameStartMillis": 1700000000000_i64,
                "completionState": "Completed"
            },
            "players": [
                {
                    "subject": "p-1",
                    "teamId": "Blue",
                    "characterId": "sova-id",
                    "partyId": "party-a",
                    "stats": { "kills": 20, "deaths": 11, "assists": 6 }
                },
                {
                    "subject": "p-2",
                    "teamId": "Blue",
                    "characterId": "omen-id",
                    "partyId": "party-a",
                    "stats": { "kills": 14, "deaths": 12, "assists": 9 }
                },
                {
                    "subject": "p-3",
                    "teamId": "Red",
                    "characterId": "jett-id",
                    "partyId": "party-solo",
                    "stats": { "kills": 16, "deaths": 15, "assists": 2 }
                }
            ],
            "teams": [
                { "teamId": "Blue", "won": true, "roundsWon": 13 },
                { "teamId": "Red", "won": false, "roundsWon": 10 }
            ]
        });
        let details = parse_recorded_match_details(raw.to_string().as_bytes(), "p-1").unwrap();
        assert_eq!(details.outcome, MatchOutcome::Win);
        assert_eq!(details.ally_rounds, Some(13));
        assert_eq!(details.enemy_rounds, Some(10));
        assert_eq!(details.map_id, "/Game/Maps/Ascent/Ascent");
        assert_eq!(details.queue_id, "competitive");
        assert_eq!(details.started_at, Some(1_700_000_000));
        assert_eq!(details.players[0].party_id.as_deref(), Some("party-a"));
        assert_eq!(details.players[0].kills, Some(20));

        let groups = crate::models::compute_party_groups(
            details
                .players
                .iter()
                .map(|p| (p.subject.as_str(), p.party_id.as_deref())),
        );
        assert_eq!(groups.get("p-1"), Some(&(1, 2)));
        assert_eq!(groups.get("p-2"), Some(&(1, 2)));
        assert_eq!(groups.get("p-3"), None);
    }

    #[test]
    fn disconnected_custom_is_not_a_remake() {
        let teams = ["Red", "Blue"].map(|team_id| RawMatchTeam {
            team_id,
            won: false,
            rounds_won: Some(0),
        });
        assert_eq!(
            resolve_team_outcome(&teams, "Red", "All_Disconnected", false).0,
            MatchOutcome::Unknown
        );
        assert_eq!(
            resolve_team_outcome(&teams, "Red", "Remake", false).0,
            MatchOutcome::Remake
        );
        // Observer / empty / unknown team IDs and FFA never resolve a team outcome.
        assert_eq!(
            resolve_team_outcome(&teams, "Neutral", "Completed", false).0,
            MatchOutcome::Unknown
        );
        assert_eq!(
            resolve_team_outcome(&teams, "", "Completed", false).0,
            MatchOutcome::Unknown
        );
        assert_eq!(
            resolve_team_outcome(&teams, "Red", "Completed", true).0,
            MatchOutcome::Unknown
        );
    }

    #[test]
    fn pregame_distinguishes_hidden_empty_and_populated_team() {
        for (team, count) in [
            (serde_json::Value::Null, None),
            (serde_json::json!({"Players":[]}), Some(0)),
            (
                serde_json::json!({"Players":[{"Subject":"sample"}]}),
                Some(1),
            ),
        ] {
            let pg: PregameMatchResponse = serde_json::from_value(serde_json::json!({
                "ID":"test", "EnemyTeamSize":5, "EnemyTeam":team
            }))
            .unwrap();
            assert_eq!(pg.enemy_team.map(|t| t.slots.total), count);
            assert_eq!(pg.enemy_team_size, 5);
        }
    }

    #[test]
    fn pregame_counts_subject_shapes_without_retaining_values() {
        let team: PregameTeamSummary = serde_json::from_value(serde_json::json!({"Players":[
            null, {}, {"Subject":null}, {"Subject":42}, {"Subject":" "},
            {"Subject":"redacted"}, {"Subject":"00000000-0000-0000-0000-000000000000"},
            {"Subject":"12345678-9abc-4def-8123-aBcDeF123456"}
        ]}))
        .unwrap();
        assert_eq!(team.slots.total, 8);
        assert_eq!(team.slots.populated, 3);
        assert_eq!(team.slots.uuid_shaped, 1);
        assert!(!format!("{team:?}").contains("12345678"));
    }

    #[test]
    fn name_service_parsing_handles_nulls_camel_case_and_display_fallbacks() {
        let raw = br#"[
            {"Subject": "p-1", "DisplayName": "Alpha#EUW", "GameName": "Alpha", "TagLine": "EUW"},
            {"subject": "p-2", "displayName": "Beta#NA1", "gameName": null, "tagLine": null},
            {"Subject": "p-3", "DisplayName": "Gamma#KR", "GameName": "   ", "TagLine": ""},
            {"Subject": "p-4", "DisplayName": "Delta#JP", "GameName": "Delta", "TagLine": ""},
            {"Subject": "p-5", "DisplayName": null, "GameName": "", "TagLine": ""}
        ]"#;
        let entries = parse_name_service_entries(raw).unwrap();
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].resolved_name_parts(), Some(("Alpha", "EUW")));
        assert_eq!(entries[1].resolved_name_parts(), Some(("Beta", "NA1")));
        assert_eq!(entries[2].resolved_name_parts(), Some(("Gamma", "KR")));
        assert_eq!(entries[3].resolved_name_parts(), Some(("Delta", "JP")));
        assert_eq!(entries[4].resolved_name_parts(), None);
    }

    #[test]
    fn name_service_diagnostics_counts_success_blank_missing_and_failures() {
        let requested = vec![
            "P-1".to_string(),
            "p-1".to_string(),
            "p-2".to_string(),
            "p-3".to_string(),
            "p-4".to_string(),
        ];
        let privacy = HashMap::from([
            ("p-1".to_string(), Some(false)),
            ("p-2".to_string(), Some(true)),
            ("p-3".to_string(), Some(true)),
            ("p-4".to_string(), Some(false)),
        ]);

        let entries = vec![
            NameServiceEntry {
                subject: "p-1".into(),
                display_name: "Alpha#EUW".into(),
                game_name: "Alpha".into(),
                tag_line: "EUW".into(),
            },
            NameServiceEntry {
                subject: "p-2".into(),
                display_name: String::new(),
                game_name: String::new(),
                tag_line: String::new(),
            },
            NameServiceEntry {
                subject: "p-4".into(),
                display_name: "   ".into(),
                game_name: String::new(),
                tag_line: String::new(),
            },
        ];
        let ok_report = summarize_name_service_outcome(&requested, &privacy, &Ok(entries));
        assert_eq!(ok_report.requested, 4);
        assert_eq!(ok_report.returned, 3);
        assert_eq!(ok_report.resolved, 1);
        assert_eq!(ok_report.blank, 2);
        assert_eq!(ok_report.missing, 1);
        assert_eq!(ok_report.failed, 0);
        assert_eq!(ok_report.incognito_requested, 2);
        assert_eq!(ok_report.incognito_resolved, 0);
        assert_eq!(ok_report.incognito_blank, 1);
        assert_eq!(ok_report.incognito_missing, 1);
        assert_eq!(ok_report.status_code, Some(200));
        assert_eq!(ok_report.failure_category, None);

        let err_report = summarize_name_service_outcome(
            &requested,
            &privacy,
            &Err(RiotApiError::RateLimited(15)),
        );
        assert_eq!(err_report.requested, 4);
        assert_eq!(err_report.failed, 4);
        assert_eq!(err_report.resolved, 0);
        assert_eq!(err_report.blank, 0);
        assert_eq!(err_report.missing, 0);
        assert_eq!(err_report.incognito_requested, 2);
        assert_eq!(err_report.status_code, Some(429));
        assert_eq!(err_report.failure_category, Some("rate_limited"));

        let parse_err = serde_json::from_slice::<Vec<NameServiceEntry>>(b"not-json").unwrap_err();
        let parse_info = RiotApiError::Json(parse_err).safe_diagnostic_info();
        assert_eq!(parse_info.category, "parse_error");
        assert_eq!(parse_info.status_code, None);

        let srv_info = RiotApiError::Status(503).safe_diagnostic_info();
        assert_eq!(srv_info.category, "server_error");
        assert_eq!(srv_info.status_code, Some(503));
    }

    #[test]
    fn recorded_match_details_leaves_missing_queue_and_start_time_empty() {
        let raw = serde_json::json!({
            "matchInfo": {
                "matchId": "m-empty",
                "gameStartMillis": 0_i64,
                "completionState": "Completed"
            },
            "players": []
        });
        let details = parse_recorded_match_details(raw.to_string().as_bytes(), "p-1").unwrap();
        assert!(details.queue_id.is_empty());
        assert_eq!(details.started_at, None);
    }

    #[test]
    fn custom_observer_outcome_is_unknown_not_loss() {
        for team_id in ["Neutral", ""] {
            let raw = serde_json::json!({
                "matchInfo": {
                    "matchId": "m-observer",
                    "queueID": "custom",
                    "completionState": "Completed"
                },
                "players": [{
                    "subject": "obs",
                    "teamId": team_id,
                    "characterId": "sova",
                    "stats": { "kills": 0, "deaths": 0, "assists": 0 }
                }],
                "teams": [
                    { "teamId": "Blue", "won": true, "roundsWon": 13 },
                    { "teamId": "Red", "won": false, "roundsWon": 7 }
                ]
            });
            let bytes = raw.to_string();
            let parsed: RawMatch<'_> = serde_json::from_slice(bytes.as_bytes()).unwrap();
            let summary = parse_match_summary_from_raw(&parsed, "obs").unwrap();
            assert_eq!(summary.outcome, MatchOutcome::Unknown);
            assert_eq!(summary.ally_rounds, None);
            assert_eq!(summary.enemy_rounds, None);

            let details = parse_recorded_match_details(bytes.as_bytes(), "obs").unwrap();
            assert_eq!(details.outcome, MatchOutcome::Unknown);
            assert_eq!(details.ally_rounds, None);
            assert_eq!(details.enemy_rounds, None);
        }
    }

    #[test]
    fn twelve_team_deathmatch_outcome_is_unknown() {
        let teams: Vec<_> = (0..12)
            .map(|i| {
                serde_json::json!({
                    "teamId": format!("Team{i}"),
                    "won": i == 0,
                    "roundsWon": 40 - i
                })
            })
            .collect();
        let raw = serde_json::json!({
            "matchInfo": {
                "matchId": "m-dm",
                "queueID": "deathmatch",
                "completionState": "Completed"
            },
            "players": [{
                "subject": "me",
                "teamId": "Team0",
                "stats": { "kills": 30, "deaths": 20, "assists": 0 }
            }],
            "teams": teams
        });
        let bytes = raw.to_string();
        let parsed: RawMatch<'_> = serde_json::from_slice(bytes.as_bytes()).unwrap();
        let summary = parse_match_summary_from_raw(&parsed, "me").unwrap();
        assert_eq!(summary.outcome, MatchOutcome::Unknown);
        assert_eq!(summary.ally_rounds, None);
        assert_eq!(summary.enemy_rounds, None);

        // Even a two-team payload must not produce a team outcome for an FFA queue.
        let two_team_dm = serde_json::json!({
            "matchInfo": {
                "matchId": "m-dm-2",
                "queueID": "deathmatch",
                "completionState": "Completed"
            },
            "players": [{
                "subject": "me",
                "teamId": "Blue",
                "stats": { "kills": 30, "deaths": 20, "assists": 0 }
            }],
            "teams": [
                { "teamId": "Blue", "won": true, "roundsWon": 40 },
                { "teamId": "Red", "won": false, "roundsWon": 20 }
            ]
        });
        let two_team_bytes = two_team_dm.to_string();
        let parsed: RawMatch<'_> = serde_json::from_slice(two_team_bytes.as_bytes()).unwrap();
        let summary = parse_match_summary_from_raw(&parsed, "me").unwrap();
        assert_eq!(summary.outcome, MatchOutcome::Unknown);
        assert_eq!(summary.ally_rounds, None);
        assert_eq!(summary.enemy_rounds, None);
    }

    async fn spawn_name_service_mock(responses: Vec<(u16, String)>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for (status, body) in responses {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let reason = match status {
                    200 => "OK",
                    429 => "Too Many Requests",
                    503 => "Service Unavailable",
                    _ => "Error",
                };
                let reply = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        format!("http://{addr}")
    }

    fn test_auth(base_url: String) -> RiotSessionAuth {
        RiotSessionAuth {
            access_token: "tok".into(),
            entitlements_jwt: "ent".into(),
            client_version: "release-09.04".into(),
            client_platform: RiotSessionAuth::default_client_platform_b64(),
            region: "eu".into(),
            shard: "eu".into(),
            self_puuid: "self".into(),
            base_url_override: Some(base_url),
        }
    }

    #[tokio::test]
    async fn batch_name_service_preserves_partial_chunk_success() {
        let body = serde_json::to_string(
            &(1..=10)
                .map(|i| {
                    serde_json::json!({
                        "Subject": format!("p-{i}"),
                        "GameName": format!("Player{i}"),
                        "TagLine": "EUW"
                    })
                })
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let base = spawn_name_service_mock(vec![
            (200, body),
            (503, r#"{"error":"unavailable"}"#.to_string()),
        ])
        .await;
        let api = RemoteRiotClient::new().unwrap();
        let puuids: Vec<String> = (1..=12).map(|i| format!("p-{i}")).collect();
        let entries = api
            .batch_name_service(&test_auth(base), &puuids)
            .await
            .unwrap();
        assert_eq!(entries.len(), 10);
        assert!(entries.iter().all(|e| e.resolved_name_parts().is_some()));
    }

    #[tokio::test]
    async fn batch_name_service_returns_rate_limited_when_all_chunks_fail() {
        let base =
            spawn_name_service_mock(vec![(503, "{}".to_string()), (429, "{}".to_string())]).await;
        let api = RemoteRiotClient::new().unwrap();
        let puuids: Vec<String> = (1..=12).map(|i| format!("p-{i}")).collect();
        let err = api
            .batch_name_service(&test_auth(base), &puuids)
            .await
            .unwrap_err();
        assert!(matches!(err, RiotApiError::RateLimited(_)));
    }
}
