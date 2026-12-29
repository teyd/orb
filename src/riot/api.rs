use std::collections::{HashMap, HashSet};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;
use thiserror::Error;

use crate::models::{MatchOutcome, MatchSummary, RankInfo, normalize_tier};

const EP5_ACT1_SEASON_ID: &str = "2de5423b-4aad-02ad-8d9b-c0a931958861";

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

#[derive(Debug, Clone)]
pub struct RiotSessionAuth {
    pub access_token: String,
    pub entitlements_jwt: String,
    pub client_version: String,
    pub client_platform: String,
    pub region: String,
    pub shard: String,
    pub self_puuid: String,
}

impl RiotSessionAuth {
    pub fn default_client_platform_b64() -> String {
        const PLATFORM_JSON: &str = r#"{"platformType":"PC","platformOS":"Windows","platformOSVersion":"10.0.26200.1.256.64bit","platformChipset":"Unknown"}"#;
        BASE64.encode(PLATFORM_JSON)
    }

    pub fn glz_base(&self) -> String {
        format!("https://glz-{}-1.{}.a.pvp.net", self.region, self.shard)
    }

    pub fn pd_base(&self) -> String {
        format!("https://pd.{}.a.pvp.net", self.shard)
    }

    pub fn shared_base(&self) -> String {
        format!("https://shared.{}.a.pvp.net", self.shard)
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
    #[serde(default)]
    pub loop_state_metadata: String,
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
    pub subject: String,
    #[serde(rename = "PlayerCardID", default)]
    pub player_card_id: String,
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
    #[serde(default)]
    pub competitive_tier: u32,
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
    #[serde(rename = "QueueID", default)]
    pub queue_id: String,
    #[serde(rename = "GamePodID", default)]
    pub game_pod_id: String,
    #[serde(default)]
    pub enemy_team_size: u32,
    #[serde(default)]
    pub enemy_team_lock_count: u32,
    pub ally_team: Option<PregameTeam>,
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
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CoreGameMatchResponse {
    #[serde(rename = "MatchID")]
    pub match_id: String,
    #[serde(rename = "MapID", default)]
    pub map_id: String,
    #[serde(rename = "GamePodID", default)]
    pub game_pod_id: String,
    #[serde(default)]
    pub players: Vec<CoreGamePlayer>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct NameServiceEntry {
    pub subject: String,
    #[serde(default)]
    pub game_name: String,
    #[serde(default)]
    pub tag_line: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MatchHistoryResponse {
    #[serde(default)]
    pub history: Vec<MatchHistoryItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MatchHistoryItem {
    #[serde(rename = "MatchID")]
    pub match_id: String,
    #[serde(default)]
    pub game_start_time: i64,
    #[serde(rename = "QueueID", default)]
    pub queue_id: String,
}

#[derive(Debug, Clone, Default)]
pub struct ExtractedRanks {
    pub current: Option<RankInfo>,
    pub peak: Option<RankInfo>,
}

/// Remote Riot API client with strict TLS validation and `429` Retry-After handling.
pub struct RemoteRiotClient {
    http: Client,
}

impl RemoteRiotClient {
    pub fn new() -> Result<Self, RiotApiError> {
        let http = Client::builder()
            .timeout(Duration::from_secs(12))
            .build()?;
        Ok(Self { http })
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
            req = req
                .header("Content-Type", "application/json")
                .body(json);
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

    pub async fn get_seasons(&self, auth: &RiotSessionAuth) -> Result<SeasonMetadata, RiotApiError> {
        let url = format!("{}/content-service/v3/content", auth.shared_base());
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        let parsed: ContentResponse = serde_json::from_slice(&bytes)?;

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
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn get_pregame_match_id(
        &self,
        auth: &RiotSessionAuth,
    ) -> Result<String, RiotApiError> {
        let url = format!(
            "{}/pregame/v1/players/{}",
            auth.glz_base(),
            auth.self_puuid
        );
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        let parsed: MatchIdResponse = serde_json::from_slice(&bytes)?;
        Ok(parsed.match_id)
    }

    pub async fn get_pregame_match(
        &self,
        auth: &RiotSessionAuth,
        match_id: &str,
    ) -> Result<PregameMatchResponse, RiotApiError> {
        let url = format!("{}/pregame/v1/matches/{}", auth.glz_base(), match_id);
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        Ok(serde_json::from_slice(&bytes)?)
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
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        let parsed: MatchIdResponse = serde_json::from_slice(&bytes)?;
        Ok(parsed.match_id)
    }

    pub async fn get_coregame_match(
        &self,
        auth: &RiotSessionAuth,
        match_id: &str,
    ) -> Result<CoreGameMatchResponse, RiotApiError> {
        let url = format!("{}/core-game/v1/matches/{}", auth.glz_base(), match_id);
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn batch_name_service(
        &self,
        auth: &RiotSessionAuth,
        puuids: &[String],
    ) -> Result<Vec<NameServiceEntry>, RiotApiError> {
        if puuids.is_empty() {
            return Ok(Vec::new());
        }
        let url = format!("{}/name-service/v2/players", auth.pd_base());
        let body = serde_json::to_string(puuids)?;
        let bytes = self.send_bytes(Method::PUT, &url, auth, Some(body)).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn get_player_ranks(
        &self,
        auth: &RiotSessionAuth,
        puuid: &str,
        seasons: &SeasonMetadata,
    ) -> Result<ExtractedRanks, RiotApiError> {
        let url = format!("{}/mmr/v1/players/{}", auth.pd_base(), puuid);
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        let val: serde_json::Value = serde_json::from_slice(&bytes)?;
        Ok(extract_ranks_from_mmr(&val, seasons))
    }

    pub async fn get_match_history(
        &self,
        auth: &RiotSessionAuth,
        puuid: &str,
        depth: usize,
    ) -> Result<Vec<MatchHistoryItem>, RiotApiError> {
        let end = depth.clamp(1, 20);
        let url = format!(
            "{}/match-history/v1/history/{}?startIndex=0&endIndex={end}&queue=competitive",
            auth.pd_base(),
            puuid
        );
        let bytes = self.send_bytes(Method::GET, &url, auth, None).await?;
        let parsed: MatchHistoryResponse = serde_json::from_slice(&bytes)?;
        Ok(parsed.history)
    }

    pub async fn get_match_details_raw(
        &self,
        auth: &RiotSessionAuth,
        match_id: &str,
    ) -> Result<Vec<u8>, RiotApiError> {
        let url = format!("{}/match-details/v1/matches/{}", auth.pd_base(), match_id);
        self.send_bytes(Method::GET, &url, auth, None).await
    }
}

/// Extract current competitive rank and normalized all-time peak rank from `/mmr/v1/players/{puuid}`.
pub fn extract_ranks_from_mmr(
    mmr: &serde_json::Value,
    seasons: &SeasonMetadata,
) -> ExtractedRanks {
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
            current = Some(RankInfo {
                tier: norm_comp,
                rr: if norm_comp > 2 { rr } else { None },
                leaderboard_rank: if norm_comp >= 24 { lb } else { None },
                season_id: Some(season_id.clone()),
                season_name: season_name.clone(),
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

/// Extract a player's per-match summary from a raw `/match-details/v1/matches/{matchID}` JSON payload.
pub fn parse_match_summary(raw_json: &[u8], target_puuid: &str) -> Option<MatchSummary> {
    let v: serde_json::Value = serde_json::from_slice(raw_json).ok()?;
    let match_info = v.get("matchInfo")?;
    let match_id = match_info.get("matchId")?.as_str()?.to_string();
    let map_id = match_info
        .get("mapId")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string();
    let queue_id = match_info
        .get("queueID")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string();
    let started_at = match_info
        .get("gameStartMillis")
        .and_then(|x| x.as_i64())
        .unwrap_or(0)
        / 1000;
    let completion = match_info
        .get("completionState")
        .and_then(|x| x.as_str())
        .unwrap_or_default();

    let player = v
        .get("players")?
        .as_array()?
        .iter()
        .find(|p| {
            p.get("subject")
                .and_then(|s| s.as_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(target_puuid))
        })?;

    let team_id = player
        .get("teamId")
        .and_then(|x| x.as_str())
        .unwrap_or_default();
    let agent_id = player
        .get("characterId")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_string();

    let stats = player.get("stats")?;
    let kills = stats.get("kills").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let deaths = stats.get("deaths").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let assists = stats.get("assists").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let score = stats.get("score").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let rounds_played = stats
        .get("roundsPlayed")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as u32;

    // Aggregate HS% and ADR from roundResults[].playerStats[].damage[].
    let mut total_dmg: u32 = 0;
    let mut hs: u32 = 0;
    let mut bs: u32 = 0;
    let mut ls: u32 = 0;
    let mut has_round_damage = false;

    if let Some(rounds) = v.get("roundResults").and_then(|x| x.as_array()) {
        for round in rounds {
            if let Some(pstats) = round.get("playerStats").and_then(|x| x.as_array()) {
                for ps in pstats {
                    let is_subject = ps
                        .get("subject")
                        .and_then(|s| s.as_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case(target_puuid));
                    if !is_subject {
                        continue;
                    }
                    if let Some(damages) = ps.get("damage").and_then(|x| x.as_array()) {
                        has_round_damage = true;
                        for d in damages {
                            total_dmg = total_dmg.saturating_add(
                                d.get("damage").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                            );
                            hs = hs.saturating_add(
                                d.get("headshots").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                            );
                            bs = bs.saturating_add(
                                d.get("bodyshots").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                            );
                            ls = ls.saturating_add(
                                d.get("legshots").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                            );
                        }
                    }
                }
            }
        }
    }

    // Outcome & score from teams[].
    let mut outcome = MatchOutcome::Unknown;
    let mut ally_rounds = None;
    let mut enemy_rounds = None;
    if let Some(teams) = v.get("teams").and_then(|x| x.as_array()) {
        let mut ally_won = None;
        let mut enemy_won = None;
        for t in teams {
            let tid = t.get("teamId").and_then(|x| x.as_str()).unwrap_or_default();
            let won = t.get("won").and_then(|x| x.as_bool()).unwrap_or(false);
            let rw = t
                .get("roundsWon")
                .and_then(|x| x.as_u64())
                .map(|x| x as u32);
            if tid == team_id {
                ally_won = Some(won);
                ally_rounds = rw;
            } else {
                enemy_won = Some(won);
                enemy_rounds = rw;
            }
        }
        if completion == "VoteDraw" || (ally_won == Some(false) && enemy_won == Some(false)) {
            outcome = MatchOutcome::Draw;
        } else if ally_won == Some(true) {
            outcome = MatchOutcome::Win;
        } else if enemy_won == Some(true) {
            outcome = MatchOutcome::Loss;
        }
    }

    Some(MatchSummary {
        match_id,
        map_id,
        queue_id,
        agent_id,
        started_at,
        outcome,
        surrendered: completion == "Surrendered",
        ally_rounds,
        enemy_rounds,
        kills,
        deaths,
        assists,
        score,
        rounds_played,
        damage: has_round_damage.then_some(total_dmg),
        headshots: has_round_damage.then_some(hs),
        bodyshots: has_round_damage.then_some(bs),
        legshots: has_round_damage.then_some(ls),
        rr_delta: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_normalized_peak_rank_ignoring_placement_zero() {
        let mut seasons = SeasonMetadata::default();
        seasons.active_act_id = Some("act_now".into());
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
}
