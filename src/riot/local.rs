use std::fs::OpenOptions;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::Client;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use serde::Deserialize;
use thiserror::Error;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
};
use tracing::{info, warn};

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;

#[derive(Debug, Error)]
pub enum LocalError {
    #[error("lockfile not found")]
    LockfileMissing,
    #[error("invalid lockfile format")]
    InvalidLockfile,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("websocket error: {0}")]
    Ws(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("local endpoint returned status {0}")]
    Status(u16),
}

// These errors are shown to the user and logged. Never include a query URL or response body.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum BlockPlayerError {
    #[error("Riot ID lookup failed (HTTP {0})")]
    LookupStatus(u16),
    #[error("Couldn’t reach Riot Client to look up this Riot ID")]
    LookupTransport,
    #[error("Riot ID lookup returned an unexpected response")]
    LookupDecode,
    #[error("Riot ID not found. Check the name and tag.")]
    LookupNotFound,
    #[error("Multiple accounts matched this Riot ID. No one was blocked.")]
    LookupAmbiguous,
    #[error("Riot ID lookup returned no account ID")]
    LookupMissingPuuid,
    #[error("Couldn’t block player (HTTP {0})")]
    BlockStatus(u16),
    #[error("Riot Client didn’t confirm the block. Refresh the blocklist to check.")]
    BlockTransport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockfileData {
    pub name: String,
    pub pid: u32,
    pub port: u16,
    pub password: String,
    pub protocol: String,
}

impl LockfileData {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Riot Games")
            .join("Riot Client")
            .join("Config")
            .join("lockfile")
    }

    pub fn read_default() -> Result<Self, LocalError> {
        Self::read_from(&Self::default_path())
    }

    pub fn read_from(path: &Path) -> Result<Self, LocalError> {
        if !path.exists() {
            return Err(LocalError::LockfileMissing);
        }
        let raw = read_file_shared(path)?;
        Self::parse(&raw)
    }

    pub fn parse(raw: &str) -> Result<Self, LocalError> {
        let line = raw.trim();
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() != 5 {
            return Err(LocalError::InvalidLockfile);
        }
        let pid = parts[1]
            .parse::<u32>()
            .map_err(|_| LocalError::InvalidLockfile)?;
        let port = parts[2]
            .parse::<u16>()
            .map_err(|_| LocalError::InvalidLockfile)?;
        Ok(Self {
            name: parts[0].to_string(),
            pid,
            port,
            password: parts[3].to_string(),
            protocol: parts[4].to_string(),
        })
    }

    pub fn basic_auth_header(&self) -> String {
        let encoded = BASE64.encode(format!("riot:{}", self.password));
        format!("Basic {encoded}")
    }

    pub fn http_base_url(&self) -> String {
        format!("{}://127.0.0.1:{}", self.protocol, self.port)
    }

    pub fn ws_url(&self) -> String {
        format!("wss://127.0.0.1:{}/", self.port)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShooterLogInfo {
    pub region: Option<String>,
    pub shard: Option<String>,
    pub client_version: Option<String>,
}

impl ShooterLogInfo {
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("VALORANT")
            .join("Saved")
            .join("Logs")
            .join("ShooterGame.log")
    }

    pub fn read_default() -> Result<Self, LocalError> {
        Self::read_from(&Self::default_path())
    }

    pub fn read_from(path: &Path) -> Result<Self, LocalError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = read_file_shared(path)?;
        Ok(Self::parse(&content))
    }

    /// Parse `CI server version:` and `glz-{region}-1.{shard}.a.pvp.net` from ShooterGame.log.
    pub fn parse(content: &str) -> Self {
        let mut info = Self::default();

        for line in content.lines() {
            if info.client_version.is_none()
                && let Some(idx) = line.find("CI server version:")
            {
                let rest = line[idx + "CI server version:".len()..].trim();
                let ver = rest.split_whitespace().next().unwrap_or_default();
                if !ver.is_empty() {
                    info.client_version = Some(ver.to_string());
                }
            }

            if (info.region.is_none() || info.shard.is_none())
                && let Some(idx) = line.find("https://glz-")
            {
                let after = &line[idx + "https://glz-".len()..];
                if let Some(dash_one) = after.find("-1.") {
                    let region = &after[..dash_one];
                    let after_dot = &after[dash_one + 3..];
                    if let Some(pvp_idx) = after_dot.find(".a.pvp.net") {
                        let shard = &after_dot[..pvp_idx];
                        if !region.is_empty() && !shard.is_empty() {
                            info.region = Some(region.to_string());
                            info.shard = Some(shard.to_string());
                        }
                    }
                }
            }

            if info.shard.is_none()
                && let Some(idx) = line.find("https://pd.")
            {
                let after = &line[idx + "https://pd.".len()..];
                if let Some(pvp_idx) = after.find(".a.pvp.net") {
                    let shard = &after[..pvp_idx];
                    if !shard.is_empty() {
                        info.shard = Some(shard.to_string());
                    }
                }
            }

            if info.client_version.is_some() && info.region.is_some() && info.shard.is_some() {
                break;
            }
        }

        if info.region.is_none() {
            info.region = info.shard.clone();
        }
        info
    }
}

/// Open a file with Windows FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE (0x7)
/// so we never block Riot Client or VALORANT from writing or rotating lockfile/logs.
pub fn read_file_shared(path: &Path) -> Result<String, LocalError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        opts.share_mode(0x7);
    }
    let mut file = opts.open(path)?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalEntitlements {
    pub access_token: String,
    pub token: String,
    pub subject: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LocalAlias {
    #[serde(default)]
    pub game_name: String,
    #[serde(default)]
    pub tag_line: String,
}

#[derive(Debug, Clone, Deserialize)]
struct AliasLookupEntry {
    #[serde(default)]
    alias: LocalAlias,
    #[serde(default)]
    puuid: String,
}

fn resolve_unique_alias_puuid(
    entries: &[AliasLookupEntry],
    game_name: &str,
    tag_line: &str,
) -> Result<String, BlockPlayerError> {
    let target_name = game_name.trim().to_lowercase();
    let target_tag = tag_line.trim().to_lowercase();
    if target_name.is_empty() || target_tag.is_empty() {
        return Err(BlockPlayerError::LookupNotFound);
    }

    let mut matches = entries.iter().filter(|e| {
        e.alias.game_name.to_lowercase() == target_name
            && e.alias.tag_line.to_lowercase() == target_tag
    });
    let Some(first) = matches.next() else {
        return Err(BlockPlayerError::LookupNotFound);
    };
    if matches.next().is_some() {
        return Err(BlockPlayerError::LookupAmbiguous);
    }
    let puuid = first.puuid.trim();
    if puuid.is_empty() {
        return Err(BlockPlayerError::LookupMissingPuuid);
    }
    Ok(puuid.to_string())
}

#[derive(Debug, Clone, Deserialize)]
pub struct FriendsResponse {
    pub friends: Vec<LocalFriend>,
}

#[test]
fn friends_response_requires_an_explicit_list() {
    assert!(
        serde_json::from_str::<FriendsResponse>(r#"{"errorCode":"CHAT_DISCONNECTED"}"#).is_err()
    );
    assert!(
        serde_json::from_str::<FriendsResponse>(r#"{"friends":[]}"#)
            .unwrap()
            .friends
            .is_empty()
    );
}

#[derive(Debug, Clone, Deserialize)]
pub struct LocalFriend {
    #[serde(default)]
    pub puuid: String,
    #[serde(default)]
    pub pid: String,
    #[serde(default)]
    pub game_name: String,
    #[serde(default)]
    pub game_tag: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MessagesResponse {
    pub messages: Vec<LocalChatMessage>,
}

#[test]
fn messages_response_requires_an_explicit_list() {
    assert!(
        serde_json::from_str::<MessagesResponse>(r#"{"errorCode":"CHAT_DISCONNECTED"}"#).is_err()
    );
    assert!(
        serde_json::from_str::<MessagesResponse>(r#"{"messages":[]}"#)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConversationsResponse {
    #[serde(default)]
    pub conversations: Vec<LocalConversation>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LocalConversation {
    #[serde(default)]
    pub cid: String,
    #[serde(default)]
    pub mid: String,
    #[serde(rename = "type", default)]
    pub conv_type: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LocalChatMessage {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub cid: String,
    #[serde(default)]
    pub puuid: String,
    #[serde(default)]
    pub pid: String,
    #[serde(default)]
    pub game_name: String,
    #[serde(default)]
    pub game_tag: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub time: serde_json::Value,
    #[serde(rename = "type", default)]
    pub msg_type: String,
}

impl LocalChatMessage {
    pub fn resolved_name_tag(&self) -> (String, String) {
        let gn = self.game_name.trim();
        let gt = self.game_tag.trim();
        if !gn.is_empty() {
            return (gn.to_string(), gt.to_string());
        }
        let legacy = self.name.trim();
        if let Some((n, t)) = legacy.split_once('#') {
            (n.trim().to_string(), t.trim().to_string())
        } else {
            (legacy.to_string(), String::new())
        }
    }

    pub fn timestamp_ms(&self) -> i64 {
        if let Some(n) = self.time.as_i64() {
            return n;
        }
        if let Some(s) = self.time.as_str() {
            if let Ok(n) = s.parse::<i64>() {
                return n;
            }
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
                return dt.timestamp_millis();
            }
        }
        0
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct BlockedResponse {
    #[serde(default, alias = "blocked_players", alias = "players")]
    pub blocked: Vec<LocalBlockedPlayer>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LocalBlockedPlayer {
    #[serde(default)]
    pub puuid: String,
    #[serde(default)]
    pub pid: String,
    // Riot can send both fields in one row. A serde alias rejects that as a duplicate.
    #[serde(default)]
    pub game_name: String,
    #[serde(rename = "name")]
    legacy_name: Option<String>,
    #[serde(default)]
    pub game_tag: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PresencesResponse {
    #[serde(default)]
    pub presences: Vec<LocalPresence>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LocalPresence {
    #[serde(default)]
    pub puuid: String,
    #[serde(default)]
    pub product: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub private: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedPresence {
    pub session_loop_state: Option<String>,
    pub party_state: Option<String>,
    pub queue_id: Option<String>,
    pub party_id: Option<String>,
    pub map_id: Option<String>,
    pub ally_score: Option<u32>,
    pub enemy_score: Option<u32>,
    pub party_size: Option<u32>,
    pub max_party_size: Option<u32>,
    pub is_idle: bool,
}

/// Defensively parse Riot's Base64 `private` presence JSON (supports both flat and nested formats).
pub fn parse_valorant_private_presence(b64: &str) -> Option<ParsedPresence> {
    if b64.is_empty() {
        return None;
    }
    let bytes = BASE64.decode(b64).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;

    let session_loop_state = v
        .pointer("/matchPresenceData/sessionLoopState")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("sessionLoopState").and_then(|x| x.as_str()))
        .or_else(|| v.get("partyOwnerSessionLoopState").and_then(|x| x.as_str()))
        .or_else(|| {
            v.pointer("/partyPresenceData/partyOwnerSessionLoopState")
                .and_then(|x| x.as_str())
        })
        .map(str::to_owned);

    let party_state = v
        .pointer("/partyPresenceData/partyState")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("partyState").and_then(|x| x.as_str()))
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let queue_id = v
        .pointer("/matchPresenceData/queueId")
        .and_then(|x| x.as_str())
        .or_else(|| {
            v.pointer("/partyPresenceData/queueId")
                .and_then(|x| x.as_str())
        })
        .or_else(|| v.get("queueId").and_then(|x| x.as_str()))
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let party_id = v
        .pointer("/partyPresenceData/partyId")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("partyId").and_then(|x| x.as_str()))
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let map_id = v
        .pointer("/matchPresenceData/mapId")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("partyOwnerMatchMap").and_then(|x| x.as_str()))
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let ally_score = v
        .get("partyOwnerMatchScoreAllyTeam")
        .and_then(|x| x.as_u64())
        .map(|x| x as u32);
    let enemy_score = v
        .get("partyOwnerMatchScoreEnemyTeam")
        .and_then(|x| x.as_u64())
        .map(|x| x as u32);

    let party_size = v
        .pointer("/partyPresenceData/partySize")
        .and_then(|x| x.as_u64())
        .or_else(|| v.get("partySize").and_then(|x| x.as_u64()))
        .map(|x| x as u32);
    let max_party_size = v
        .pointer("/partyPresenceData/maxPartySize")
        .and_then(|x| x.as_u64())
        .or_else(|| v.get("maxPartySize").and_then(|x| x.as_u64()))
        .map(|x| x as u32);
    let is_idle = v.get("isIdle").and_then(|x| x.as_bool()).unwrap_or(false);

    Some(ParsedPresence {
        session_loop_state,
        party_state,
        queue_id,
        party_id,
        map_id,
        ally_score,
        enemy_score,
        party_size,
        max_party_size,
        is_idle,
    })
}

/// Dedicated HTTP client strictly for `https://127.0.0.1:{port}` (self-signed Riot Client TLS).
pub struct LocalRiotClient {
    http: Client,
    lockfile: LockfileData,
}

impl LocalRiotClient {
    pub fn new(lockfile: LockfileData) -> Result<Self, LocalError> {
        let http = Client::builder()
            .danger_accept_invalid_certs(true)
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()?;
        Ok(Self { http, lockfile })
    }

    pub fn lockfile(&self) -> &LockfileData {
        &self.lockfile
    }

    pub async fn fetch_entitlements(&self) -> Result<LocalEntitlements, LocalError> {
        let url = format!("{}/entitlements/v1/token", self.lockfile.http_base_url());
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        Ok(resp.json().await?)
    }

    pub async fn fetch_active_alias(&self) -> Result<LocalAlias, LocalError> {
        let url = format!(
            "{}/player-account/aliases/v1/active",
            self.lockfile.http_base_url()
        );
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        Ok(resp.json().await?)
    }

    pub async fn fetch_presences(&self) -> Result<PresencesResponse, LocalError> {
        let url = format!("{}/chat/v4/presences", self.lockfile.http_base_url());
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        Ok(resp.json().await?)
    }

    pub async fn fetch_friends(&self) -> Result<FriendsResponse, LocalError> {
        let url = format!("{}/chat/v4/friends", self.lockfile.http_base_url());
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        Ok(resp.json().await?)
    }

    pub async fn fetch_conversations(
        &self,
        scope: Option<&str>,
    ) -> Result<Vec<LocalConversation>, LocalError> {
        let url = match scope {
            Some(s) => format!(
                "{}/chat/v6/conversations/{s}",
                self.lockfile.http_base_url()
            ),
            None => format!("{}/chat/v6/conversations", self.lockfile.http_base_url()),
        };
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        let parsed: ConversationsResponse = resp.json().await?;
        Ok(parsed.conversations)
    }

    pub async fn fetch_whisper_messages(
        &self,
        cid: &str,
    ) -> Result<Vec<LocalChatMessage>, LocalError> {
        let url = format!("{}/chat/v6/messages", self.lockfile.http_base_url());
        let resp = self
            .http
            .get(url)
            .query(&[("cid", cid)])
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        let parsed: MessagesResponse = resp.json().await?;
        Ok(parsed.messages)
    }

    pub async fn send_whisper_message(&self, cid: &str, body: &str) -> Result<(), LocalError> {
        let url = format!("{}/chat/v6/messages", self.lockfile.http_base_url());
        let payload = serde_json::json!({
            "cid": cid,
            "message": body,
            "type": "chat",
        });
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .json(&payload)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        Ok(())
    }

    pub async fn fetch_blocked_players(&self) -> Result<Vec<LocalBlockedPlayer>, LocalError> {
        let url = format!("{}/chat/v4/blocked", self.lockfile.http_base_url());
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        let mut parsed: BlockedResponse = resp.json().await.inspect_err(|_| {
            warn!(
                stage = "blocklist",
                "Could not decode Riot Client blocklist response"
            );
        })?;
        for player in &mut parsed.blocked {
            if player.game_name.trim().is_empty() {
                player.game_name = player.legacy_name.take().unwrap_or_default();
            }
        }
        Ok(parsed.blocked)
    }

    pub async fn lookup_puuid_by_riot_id(
        &self,
        game_name: &str,
        tag_line: &str,
    ) -> Result<String, BlockPlayerError> {
        let game_name = game_name.trim();
        let tag_line = tag_line.trim();
        if game_name.is_empty() || tag_line.is_empty() {
            return Err(BlockPlayerError::LookupNotFound);
        }

        let url = format!(
            "{}/player-account/aliases/v1/lookup",
            self.lockfile.http_base_url()
        );
        let resp = self
            .http
            .get(url)
            .query(&[("gameName", game_name), ("tagLine", tag_line)])
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await
            .map_err(|_| BlockPlayerError::LookupTransport)?;

        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            return Err(BlockPlayerError::LookupStatus(status));
        }

        let entries: Vec<AliasLookupEntry> = resp
            .json()
            .await
            .map_err(|_| BlockPlayerError::LookupDecode)?;
        resolve_unique_alias_puuid(&entries, game_name, tag_line)
    }

    pub async fn block_player_by_puuid(&self, puuid: &str) -> Result<(), BlockPlayerError> {
        let puuid = puuid.trim();
        if puuid.is_empty() {
            return Err(BlockPlayerError::LookupMissingPuuid);
        }
        let url = format!("{}/chat/v4/blocked", self.lockfile.http_base_url());
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .json(&serde_json::json!({ "puuid": puuid }))
            .send()
            .await
            .map_err(|_| {
                warn!(stage = "block", "Block request failed");
                BlockPlayerError::BlockTransport
            })?;
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            warn!(stage = "block", status, "Riot Client rejected block");
            return Err(BlockPlayerError::BlockStatus(status));
        }
        info!(stage = "block", status, "Riot Client accepted block");
        Ok(())
    }

    pub async fn block_player_by_riot_id(
        &self,
        game_name: &str,
        tag_line: &str,
    ) -> Result<(), BlockPlayerError> {
        let puuid = self
            .lookup_puuid_by_riot_id(game_name, tag_line)
            .await
            .inspect_err(|err| warn!(stage = "lookup", error = %err, "Block failed"))?;
        self.block_player_by_puuid(&puuid).await
    }

    pub async fn unblock_player(&self, puuid: &str, pid: &str) -> Result<(), LocalError> {
        let url = format!("{}/chat/v4/blocked", self.lockfile.http_base_url());
        let payload = serde_json::json!({
            "puuid": puuid,
            "pid": pid,
        });
        let resp = self
            .http
            .delete(&url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .json(&payload)
            .send()
            .await?;
        if resp.status().is_success() {
            return Ok(());
        }
        if puuid.trim().is_empty() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        // Fallback path variant used on some Riot Client builds.
        let fallback_url = format!(
            "{}/chat/v4/blocked/{}",
            self.lockfile.http_base_url(),
            puuid
        );
        let resp2 = self
            .http
            .delete(fallback_url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await?;
        if !resp2.status().is_success() {
            return Err(LocalError::Status(resp2.status().as_u16()));
        }
        Ok(())
    }

    /// Fetch incoming and outgoing Riot Client friend requests (`GET /chat/v4/friendrequests`).
    pub async fn fetch_friend_requests(
        &self,
    ) -> Result<Vec<crate::models::FriendRequest>, LocalError> {
        #[derive(Deserialize)]
        struct RawFriendRequest {
            #[serde(default)]
            pid: String,
            #[serde(default)]
            puuid: String,
            #[serde(default)]
            game_name: String,
            #[serde(default)]
            game_tag: String,
            #[serde(default)]
            subscription: String,
        }
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            requests: Vec<RawFriendRequest>,
        }
        let url = format!("{}/chat/v4/friendrequests", self.lockfile.http_base_url());
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        let parsed: Resp = resp.json().await?;
        Ok(parsed
            .requests
            .into_iter()
            .map(|r| {
                let direction = if r.subscription.eq_ignore_ascii_case("pending_in") {
                    crate::models::FriendRequestDirection::Incoming
                } else {
                    crate::models::FriendRequestDirection::Outgoing
                };
                crate::models::FriendRequest {
                    pid: r.pid,
                    puuid: r.puuid,
                    game_name: r.game_name,
                    tag_line: r.game_tag,
                    direction,
                }
            })
            .collect())
    }

    /// Send or accept a friend request via `POST /chat/v4/friendrequests`.
    /// (Riot Client accepts an incoming request when posting the sender's `game_name` + `game_tag`.)
    pub async fn send_friend_request(
        &self,
        game_name: &str,
        tag_line: &str,
    ) -> Result<(), LocalError> {
        let url = format!("{}/chat/v4/friendrequests", self.lockfile.http_base_url());
        let payload = serde_json::json!({
            "game_name": game_name,
            "game_tag": tag_line,
        });
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .json(&payload)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        Ok(())
    }

    /// Decline an incoming or cancel an outgoing friend request (`DELETE /chat/v4/friendrequests`).
    pub async fn delete_friend_request(&self, pid: &str) -> Result<(), LocalError> {
        let url = format!("{}/chat/v4/friendrequests", self.lockfile.http_base_url());
        let payload = serde_json::json!({ "pid": pid });
        let resp = self
            .http
            .delete(url)
            .header("Authorization", self.lockfile.basic_auth_header())
            .json(&payload)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(LocalError::Status(resp.status().as_u16()));
        }
        Ok(())
    }
}

/// Self-signed cert verifier used EXCLUSIVELY for `wss://127.0.0.1:{port}/`.
#[derive(Debug)]
struct LocalhostCertVerifier;

impl ServerCertVerifier for LocalhostCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
        ]
    }
}

pub type LocalWsStream = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// Connect to the Riot Client local WAMP v1 WebSocket (`wss://127.0.0.1:{port}/`).
pub async fn connect_local_ws(lockfile: &LockfileData) -> Result<LocalWsStream, LocalError> {
    let mut req = lockfile.ws_url().into_client_request()?;
    req.headers_mut().insert(
        "Authorization",
        http::HeaderValue::from_str(&lockfile.basic_auth_header())
            .map_err(|_| LocalError::InvalidLockfile)?,
    );

    // Localhost loopback WAMP WebSocket: reuse reqwest's `ring` provider instead of compiling
    // and linking a duplicate `aws-lc-sys` crypto stack.
    #[allow(deprecated)]
    let tls_config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("valid TLS versions")
    .dangerous()
    .with_custom_certificate_verifier(Arc::new(LocalhostCertVerifier))
    .with_no_client_auth();

    let connector = Connector::Rustls(Arc::new(tls_config));
    let (stream, _resp) = connect_async_tls_with_config(req, None, false, Some(connector)).await?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lockfile_and_shooter_log() {
        let lf = LockfileData::parse("Riot Client:12345:54321:secretPass:https\r\n").unwrap();
        assert_eq!(lf.pid, 12345);
        assert_eq!(lf.port, 54321);
        assert_eq!(lf.password, "secretPass");
        assert_eq!(lf.http_base_url(), "https://127.0.0.1:54321");

        let log = "
LogShooter: Display: CI server version: release-13.11-shipping-8-6022148
LogHttp: https://glz-eu-1.eu.a.pvp.net/session/v1/sessions/abc
";
        let info = ShooterLogInfo::parse(log);
        assert_eq!(
            info.client_version.as_deref(),
            Some("release-13.11-shipping-8-6022148")
        );
        assert_eq!(info.region.as_deref(), Some("eu"));
        assert_eq!(info.shard.as_deref(), Some("eu"));
    }

    #[test]
    fn parses_both_flat_and_nested_presence_private() {
        let flat = BASE64.encode(r#"{"sessionLoopState":"PREGAME","queueId":"competitive"}"#);
        let p1 = parse_valorant_private_presence(&flat).unwrap();
        assert_eq!(p1.session_loop_state.as_deref(), Some("PREGAME"));
        assert_eq!(p1.queue_id.as_deref(), Some("competitive"));

        let nested = BASE64
            .encode(r#"{"matchPresenceData":{"sessionLoopState":"INGAME","queueId":"unrated"}}"#);
        let p2 = parse_valorant_private_presence(&nested).unwrap();
        assert_eq!(p2.session_loop_state.as_deref(), Some("INGAME"));
        assert_eq!(p2.queue_id.as_deref(), Some("unrated"));
    }

    #[test]
    fn block_target_requires_a_unique_full_riot_id_and_nonempty_puuid() {
        let resolve = |data: &str| {
            let entries: Vec<AliasLookupEntry> = serde_json::from_str(data).unwrap();
            resolve_unique_alias_puuid(&entries, "Nova", "EUW")
        };
        let other_tag = r#"[{"alias":{"game_name":"Nova","tag_line":"NA1"},"puuid":"other"}]"#;
        assert_eq!(resolve(other_tag), Err(BlockPlayerError::LookupNotFound));
        let ambiguous = r#"[
            {"alias":{"game_name":"Nova","tag_line":"EUW"},"puuid":"first"},
            {"alias":{"game_name":"nova","tag_line":"euw"},"puuid":"second"}
        ]"#;
        assert_eq!(resolve(ambiguous), Err(BlockPlayerError::LookupAmbiguous));
        let missing = r#"[{"alias":{"game_name":"Nova","tag_line":"EUW"},"puuid":" "}]"#;
        assert_eq!(resolve(missing), Err(BlockPlayerError::LookupMissingPuuid));
    }
}
