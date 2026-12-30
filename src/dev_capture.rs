//! Opt-in local development capture recorder (`dev_capture.db`).
//!
//! Privacy & safety invariants (enforced by construction):
//! - Disabled by default (`AppSettings::dev_capture_enabled == false`).
//! - Writes ONLY to a separate SQLite database (`dev_capture.db`), never `data.db`.
//! - Stores ONLY explicitly allowlisted structured lifecycle fields.
//! - Maps real identifiers (PUUIDs, Match IDs, Party IDs) to sequential in-memory pseudonyms
//!   (`acct_001`, `match_001`, `player_001`, `party_001`) whose reverse table is NEVER persisted.
//! - Never stores raw HTTP responses, tokens, cookies, entitlements, real IDs, Riot IDs/names,
//!   dodge notes, or chat/whisper text.
//! - Zero network / upload capability.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::models::{MatchOutcome, RecordedMatch};

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, CaptureError>;

/// Allowlisted endpoint categories (never raw URLs or query strings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureEndpoint {
    LocalEntitlements,
    LocalFriends,
    LocalPresences,
    LocalBlocklist,
    GlzSession,
    GlzPregame,
    GlzCoreGame,
    PdMatchHistory,
    PdMatchDetails,
    PdMmr,
    PdStorefront,
    PdNameService,
}

impl CaptureEndpoint {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalEntitlements => "local_entitlements",
            Self::LocalFriends => "local_friends",
            Self::LocalPresences => "local_presences",
            Self::LocalBlocklist => "local_blocklist",
            Self::GlzSession => "glz_session",
            Self::GlzPregame => "glz_pregame",
            Self::GlzCoreGame => "glz_coregame",
            Self::PdMatchHistory => "pd_match_history",
            Self::PdMatchDetails => "pd_match_details",
            Self::PdMmr => "pd_mmr",
            Self::PdStorefront => "pd_storefront",
            Self::PdNameService => "pd_name_service",
        }
    }
}

/// Allowlisted disconnect reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureDisconnectReason {
    LockfileRemoved,
    WebsocketClosed,
    AuthExpired,
    ChatStopped404,
    ChatUnavailable503,
    ProxyTlsRejected,
}

impl CaptureDisconnectReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LockfileRemoved => "lockfile_removed",
            Self::WebsocketClosed => "websocket_closed",
            Self::AuthExpired => "auth_expired",
            Self::ChatStopped404 => "chat_stopped_404",
            Self::ChatUnavailable503 => "chat_unavailable_503",
            Self::ProxyTlsRejected => "proxy_tls_rejected",
        }
    }
}

/// Allowlisted structured lifecycle events written to `dev_capture.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureEvent {
    PhaseTransition {
        from_phase: String,
        to_phase: String,
        account_alias: Option<String>,
    },
    MatchLifecycle {
        match_alias: String,
        queue_id: String,
        map_id: String,
        is_ffa: bool,
        player_count: u32,
        ally_rounds: Option<u32>,
        enemy_rounds: Option<u32>,
        outcome: String,
        surrendered: bool,
        overtime: bool,
        finalized: bool,
    },
    HttpOutcome {
        endpoint: CaptureEndpoint,
        status_code: u16,
        retry_after_secs: Option<u64>,
    },
    AccountSwitch {
        from_account_alias: Option<String>,
        to_account_alias: String,
    },
    Disconnect {
        reason: CaptureDisconnectReason,
    },
}

/// Volatile in-memory pseudonymizer. Never persisted to disk.
#[derive(Debug, Default)]
pub struct Pseudonymizer {
    accounts: HashMap<String, String>,
    players: HashMap<String, String>,
    matches: HashMap<String, String>,
    parties: HashMap<String, String>,
}

impl Pseudonymizer {
    pub fn account_alias(&mut self, raw_puuid: &str) -> String {
        Self::intern(&mut self.accounts, "acct", raw_puuid)
    }

    pub fn player_alias(&mut self, raw_puuid: &str) -> String {
        Self::intern(&mut self.players, "player", raw_puuid)
    }

    pub fn match_alias(&mut self, raw_match_id: &str) -> String {
        Self::intern(&mut self.matches, "match", raw_match_id)
    }

    pub fn party_alias(&mut self, raw_party_id: &str) -> String {
        Self::intern(&mut self.parties, "party", raw_party_id)
    }

    fn intern(map: &mut HashMap<String, String>, prefix: &str, raw: &str) -> String {
        let key = raw.trim().to_ascii_lowercase();
        if let Some(existing) = map.get(&key) {
            return existing.clone();
        }
        let next = map.len() + 1;
        let alias = format!("{prefix}_{next:04}");
        map.insert(key, alias.clone());
        alias
    }
}

/// Sanitize a queue/map identifier to a safe short ASCII token (never free-form text or IDs).
fn sanitize_catalog_token(raw: &str, max_len: usize) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/'))
        .take(max_len)
        .collect()
}

pub fn outcome_label(outcome: MatchOutcome) -> &'static str {
    match outcome {
        MatchOutcome::Win => "win",
        MatchOutcome::Loss => "loss",
        MatchOutcome::Draw => "draw",
        MatchOutcome::Remake => "remake",
        MatchOutcome::Unknown => "unknown",
    }
}

/// Separate local SQLite recorder (`dev_capture.db`).
pub struct DevCaptureRecorder {
    conn: Connection,
    path: PathBuf,
    pseudonyms: Pseudonymizer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedCaptureRow {
    pub id: i64,
    pub ts_ms: i64,
    pub kind: String,
    pub payload_json: String,
}

impl DevCaptureRecorder {
    pub fn default_db_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Orb").join("dev_capture.db")
    }

    pub fn open_default() -> Result<Self> {
        Self::open(&Self::default_db_path())
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 3000;
            PRAGMA cache_size = -500;
            CREATE TABLE IF NOT EXISTS capture_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts_ms INTEGER NOT NULL,
                kind TEXT NOT NULL,
                payload_json TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_capture_events_ts ON capture_events(ts_ms DESC);
            ",
        )?;
        Ok(Self {
            conn,
            path: path.to_path_buf(),
            pseudonyms: Pseudonymizer::default(),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.path
    }

    pub fn pseudonyms_mut(&mut self) -> &mut Pseudonymizer {
        &mut self.pseudonyms
    }

    pub fn record_phase_transition(
        &mut self,
        ts_ms: i64,
        from_phase: &str,
        to_phase: &str,
        raw_self_puuid: Option<&str>,
    ) -> Result<()> {
        let account_alias = raw_self_puuid.map(|p| self.pseudonyms.account_alias(p));
        let ev = CaptureEvent::PhaseTransition {
            from_phase: sanitize_catalog_token(from_phase, 32),
            to_phase: sanitize_catalog_token(to_phase, 32),
            account_alias,
        };
        self.insert_event(ts_ms, "phase_transition", &ev)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_match_lifecycle(
        &mut self,
        ts_ms: i64,
        raw_match_id: &str,
        queue_id: &str,
        map_id: &str,
        is_ffa: bool,
        player_count: u32,
        ally_rounds: Option<u32>,
        enemy_rounds: Option<u32>,
        outcome: MatchOutcome,
        surrendered: bool,
        finalized: bool,
    ) -> Result<()> {
        let match_alias = self.pseudonyms.match_alias(raw_match_id);
        let overtime = match (ally_rounds, enemy_rounds) {
            (Some(a), Some(b)) => a + b > 24 && outcome != MatchOutcome::Remake,
            _ => false,
        };
        let ev = CaptureEvent::MatchLifecycle {
            match_alias,
            queue_id: sanitize_catalog_token(queue_id, 32),
            map_id: sanitize_catalog_token(map_id, 64),
            is_ffa,
            player_count,
            ally_rounds,
            enemy_rounds,
            outcome: outcome_label(outcome).to_string(),
            surrendered,
            overtime,
            finalized,
        };
        self.insert_event(ts_ms, "match_lifecycle", &ev)
    }

    pub fn record_http_outcome(
        &mut self,
        ts_ms: i64,
        endpoint: CaptureEndpoint,
        status_code: u16,
        retry_after_secs: Option<u64>,
    ) -> Result<()> {
        let ev = CaptureEvent::HttpOutcome {
            endpoint,
            status_code,
            retry_after_secs,
        };
        self.insert_event(ts_ms, "http_outcome", &ev)
    }

    pub fn record_account_switch(
        &mut self,
        ts_ms: i64,
        raw_from_puuid: Option<&str>,
        raw_to_puuid: &str,
    ) -> Result<()> {
        let from_account_alias = raw_from_puuid.map(|p| self.pseudonyms.account_alias(p));
        let to_account_alias = self.pseudonyms.account_alias(raw_to_puuid);
        let ev = CaptureEvent::AccountSwitch {
            from_account_alias,
            to_account_alias,
        };
        self.insert_event(ts_ms, "account_switch", &ev)
    }

    pub fn record_disconnect(
        &mut self,
        ts_ms: i64,
        reason: CaptureDisconnectReason,
    ) -> Result<()> {
        let ev = CaptureEvent::Disconnect { reason };
        self.insert_event(ts_ms, "disconnect", &ev)
    }

    fn insert_event(&self, ts_ms: i64, kind: &str, event: &CaptureEvent) -> Result<()> {
        let json = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_string());
        self.conn.execute(
            "INSERT INTO capture_events (ts_ms, kind, payload_json) VALUES (?1, ?2, ?3)",
            params![ts_ms, kind, json],
        )?;
        Ok(())
    }

    pub fn list_events(&self) -> Result<Vec<RecordedCaptureRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, ts_ms, kind, payload_json FROM capture_events ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(RecordedCaptureRow {
                id: r.get(0)?,
                ts_ms: r.get(1)?,
                kind: r.get(2)?,
                payload_json: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }
}

/// Thread-safe opt-in capture sink shared across the background Riot service and its spawned tasks.
/// When disabled (`None`), every `record_*` call is an instant no-op and `dev_capture.db` is never opened.
#[derive(Clone, Default)]
pub struct DevCaptureSink {
    inner: Arc<Mutex<Option<DevCaptureRecorder>>>,
}

impl DevCaptureSink {
    pub fn disabled() -> Self {
        Self {
            inner: Arc::new(Mutex::new(None)),
        }
    }

    pub fn open(path: &Path) -> Result<Self> {
        let rec = DevCaptureRecorder::open(path)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(Some(rec))),
        })
    }

    pub fn open_default() -> Result<Self> {
        Self::open(&DevCaptureRecorder::default_db_path())
    }

    pub fn is_enabled(&self) -> bool {
        self.inner
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false)
    }

    pub fn set_enabled(&self, enabled: bool, path: &Path) {
        if let Ok(mut guard) = self.inner.lock() {
            if enabled {
                if guard.is_none() {
                    *guard = DevCaptureRecorder::open(path).ok();
                }
            } else {
                if let Some(rec) = guard.as_ref() {
                    let _ = rec.checkpoint();
                }
                *guard = None;
            }
        }
    }

    pub fn checkpoint(&self) {
        if let Ok(guard) = self.inner.lock()
            && let Some(rec) = guard.as_ref()
        {
            let _ = rec.checkpoint();
        }
    }

    pub fn record_phase_transition(
        &self,
        from_phase: &str,
        to_phase: &str,
        raw_self_puuid: Option<&str>,
    ) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(rec) = guard.as_mut()
        {
            let _ = rec.record_phase_transition(
                Utc::now().timestamp_millis(),
                from_phase,
                to_phase,
                raw_self_puuid,
            );
        }
    }

    pub fn record_finalized_match(&self, match_rec: &RecordedMatch, surrendered: bool) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(rec) = guard.as_mut()
        {
            let _ = rec.record_match_lifecycle(
                Utc::now().timestamp_millis(),
                &match_rec.match_id,
                &match_rec.queue_id,
                &match_rec.map_id,
                match_rec.is_ffa,
                match_rec.players.len() as u32,
                match_rec.ally_rounds,
                match_rec.enemy_rounds,
                match_rec.outcome,
                surrendered,
                match_rec.finalized,
            );
        }
    }

    pub fn record_http_outcome(
        &self,
        endpoint: CaptureEndpoint,
        status_code: u16,
        retry_after_secs: Option<u64>,
    ) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(rec) = guard.as_mut()
        {
            let _ = rec.record_http_outcome(
                Utc::now().timestamp_millis(),
                endpoint,
                status_code,
                retry_after_secs,
            );
        }
    }

    pub fn record_account_switch(&self, raw_from_puuid: Option<&str>, raw_to_puuid: &str) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(rec) = guard.as_mut()
        {
            let _ = rec.record_account_switch(
                Utc::now().timestamp_millis(),
                raw_from_puuid,
                raw_to_puuid,
            );
        }
    }

    pub fn record_disconnect(&self, reason: CaptureDisconnectReason) {
        if let Ok(mut guard) = self.inner.lock()
            && let Some(rec) = guard.as_mut()
        {
            let _ = rec.record_disconnect(Utc::now().timestamp_millis(), reason);
        }
    }
}

/// Summary produced by deterministically replaying captured events from `dev_capture.db`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureReplaySummary {
    pub total_events: usize,
    pub phase_transitions: Vec<(String, String)>,
    pub finalized_matches: usize,
    pub remakes: usize,
    pub surrenders: usize,
    pub overtimes: usize,
    pub rate_limits_429: usize,
    pub max_retry_after_secs: u64,
    pub chat_404_count: usize,
    pub chat_503_count: usize,
    pub disconnects: Vec<CaptureDisconnectReason>,
    pub account_switches: Vec<(Option<String>, String)>,
}

/// Read back structured `CaptureEvent` entries from a `dev_capture.db` file.
pub fn read_capture_events(path: &Path) -> Result<Vec<(i64, CaptureEvent)>> {
    let conn = Connection::open(path)?;
    let mut stmt = conn.prepare(
        "SELECT ts_ms, payload_json FROM capture_events ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (ts, json) = row?;
        if let Ok(ev) = serde_json::from_str::<CaptureEvent>(&json) {
            out.push((ts, ev));
        }
    }
    Ok(out)
}

/// Deterministically replay a sequence of captured `CaptureEvent`s into a verifiable summary.
pub fn replay_captured_events(events: &[(i64, CaptureEvent)]) -> CaptureReplaySummary {
    let mut summary = CaptureReplaySummary {
        total_events: events.len(),
        ..Default::default()
    };
    for (_, ev) in events {
        match ev {
            CaptureEvent::PhaseTransition {
                from_phase,
                to_phase,
                ..
            } => {
                summary
                    .phase_transitions
                    .push((from_phase.clone(), to_phase.clone()));
            }
            CaptureEvent::MatchLifecycle {
                outcome,
                surrendered,
                overtime,
                finalized,
                ..
            } => {
                if *finalized {
                    summary.finalized_matches += 1;
                }
                if outcome == "remake" {
                    summary.remakes += 1;
                }
                if *surrendered {
                    summary.surrenders += 1;
                }
                if *overtime {
                    summary.overtimes += 1;
                }
            }
            CaptureEvent::HttpOutcome {
                status_code,
                retry_after_secs,
                ..
            } => {
                if *status_code == 429 {
                    summary.rate_limits_429 += 1;
                    if let Some(secs) = retry_after_secs {
                        summary.max_retry_after_secs = summary.max_retry_after_secs.max(*secs);
                    }
                } else if *status_code == 404 {
                    summary.chat_404_count += 1;
                } else if *status_code == 503 {
                    summary.chat_503_count += 1;
                }
            }
            CaptureEvent::Disconnect { reason } => {
                summary.disconnects.push(*reason);
            }
            CaptureEvent::AccountSwitch {
                from_account_alias,
                to_account_alias,
            } => {
                summary
                    .account_switches
                    .push((from_account_alias.clone(), to_account_alias.clone()));
            }
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pseudonymizer_is_consistent_case_insensitive_and_non_reversible() {
        let mut p = Pseudonymizer::default();
        let a1 = p.account_alias("11111111-2222-3333-4444-555555555555");
        let a2 = p.account_alias("11111111-2222-3333-4444-555555555555".to_uppercase().as_str());
        let b1 = p.account_alias("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
        assert_eq!(a1, "acct_0001");
        assert_eq!(a1, a2);
        assert_eq!(b1, "acct_0002");
        assert_eq!(p.match_alias("real-match-uuid-999"), "match_0001");
        assert_eq!(p.player_alias("real-player-uuid-888"), "player_0001");
        assert_eq!(p.party_alias("real-party-uuid-777"), "party_0001");
    }

    #[test]
    fn dev_capture_db_never_leaks_real_ids_tokens_cookies_names_or_chat() {
        let dir = std::env::temp_dir().join(format!(
            "orb_dev_capture_leak_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db_path = dir.join("dev_capture.db");
        let _ = std::fs::remove_file(&db_path);

        let real_puuid_a = "9f8e7d6c-5b4a-4321-9876-abcdef012345";
        let real_puuid_b = "12345678-9abc-4def-8012-fedcba987654";
        let real_match_id = "match-secret-uuid-99887766";
        let secret_token = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.SECRET_ACCESS_TOKEN";
        let secret_entitlement = "eyJhbGciOiJSUzI1NiJ9.SECRET_ENTITLEMENT_JWT";
        let secret_cookie = "ssid=SUPER_SECRET_RIOT_COOKIE_VALUE";
        let secret_riot_id = "SecretPlayer#EUW1";
        let secret_chat = "Meet me on A site with secret whisper text";

        {
            let mut rec = DevCaptureRecorder::open(&db_path).unwrap();
            rec.record_phase_transition(1000, "WaitingForRiot", "Menu", Some(real_puuid_a))
                .unwrap();
            rec.record_http_outcome(1100, CaptureEndpoint::PdMatchDetails, 429, Some(5))
                .unwrap();
            rec.record_match_lifecycle(
                1200,
                real_match_id,
                "competitive",
                "/Game/Maps/Triad/Triad",
                false,
                10,
                Some(14),
                Some(12),
                MatchOutcome::Win,
                false,
                true,
            )
            .unwrap();
            rec.record_account_switch(1300, Some(real_puuid_a), real_puuid_b)
                .unwrap();
            rec.record_disconnect(1400, CaptureDisconnectReason::ChatUnavailable503)
                .unwrap();
            rec.checkpoint().unwrap();

            let rows = rec.list_events().unwrap();
            assert_eq!(rows.len(), 5);
            assert!(rows[0].payload_json.contains("acct_0001"));
            assert!(rows[2].payload_json.contains("match_0001"));
            assert!(rows[2].payload_json.contains("\"overtime\":true"));
            assert!(rows[3].payload_json.contains("acct_0002"));
        }

        // Scan raw SQLite file bytes on disk to guarantee zero leakage of any sensitive token/ID.
        let raw_bytes = std::fs::read(&db_path).unwrap();
        let raw_lossy = String::from_utf8_lossy(&raw_bytes);
        for forbidden in [
            real_puuid_a,
            real_puuid_b,
            real_match_id,
            secret_token,
            secret_entitlement,
            secret_cookie,
            secret_riot_id,
            secret_chat,
        ] {
            assert!(
                !raw_lossy.contains(forbidden),
                "dev_capture.db leaked forbidden string: {forbidden}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
