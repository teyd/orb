use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, params_from_iter};
use thiserror::Error;

use crate::models::{
    AliasObservation, AppSettings, ChatChannel, ChatMessageRecord, DodgeEntry, MatchOutcome,
    PlayerRecord, RecordedMatch, RecordedMatchPlayer, SavedAccount, TeamSide,
};

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("compression error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported database schema version {found} (supported up to {supported})")]
    UnsupportedSchema { found: i32, supported: i32 },
    #[error("sqlite pragma {pragma} did not apply (expected {expected}, got {actual})")]
    PragmaNotApplied {
        pragma: &'static str,
        expected: i32,
        actual: i32,
    },
}

pub type Result<T> = std::result::Result<T, StorageError>;

/// Highest schema version this build can open and migrate to.
const SCHEMA_VERSION: i32 = 4;

const RECORDED_MATCH_SELECT_COLS: &str = "
    m.match_id, m.self_puuid, m.self_riot_id, m.map_id, m.queue_id, m.server_label,
    m.is_ffa, m.self_team, m.self_agent_id, m.outcome, m.ally_rounds, m.enemy_rounds,
    m.self_kills, m.self_deaths, m.self_assists, m.self_rr_delta, m.started_at,
    m.finalized, m.roster_json,
    m.self_acs, m.self_hs_pct, m.self_adr, m.self_first_bloods, m.self_aces,
    m.duration_secs, m.surrendered, m.season_id
";

fn map_recorded_match_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RecordedMatch> {
    let team_s: String = r.get(7)?;
    let outcome_s: String = r.get(9)?;
    let roster_raw: String = r.get(18)?;
    let players: Vec<RecordedMatchPlayer> = serde_json::from_str(&roster_raw).unwrap_or_default();
    Ok(RecordedMatch {
        match_id: r.get(0)?,
        self_puuid: r.get(1)?,
        self_riot_id: r.get(2)?,
        map_id: r.get(3)?,
        queue_id: r.get(4)?,
        server_label: r.get(5)?,
        is_ffa: r.get::<_, i32>(6)? != 0,
        self_team: match team_s.as_str() {
            "Blue" => TeamSide::Blue,
            "Red" => TeamSide::Red,
            _ => TeamSide::Unknown,
        },
        self_agent_id: r.get(8)?,
        outcome: match outcome_s.as_str() {
            "Win" => MatchOutcome::Win,
            "Loss" => MatchOutcome::Loss,
            "Draw" => MatchOutcome::Draw,
            "Remake" => MatchOutcome::Remake,
            _ => MatchOutcome::Unknown,
        },
        ally_rounds: r.get::<_, Option<i64>>(10)?.map(|v| v as u32),
        enemy_rounds: r.get::<_, Option<i64>>(11)?.map(|v| v as u32),
        self_kills: r.get::<_, Option<i64>>(12)?.map(|v| v as u32),
        self_deaths: r.get::<_, Option<i64>>(13)?.map(|v| v as u32),
        self_assists: r.get::<_, Option<i64>>(14)?.map(|v| v as u32),
        self_rr_delta: r.get::<_, Option<i64>>(15)?.map(|v| v as i32),
        started_at: r.get(16)?,
        finalized: r.get::<_, i32>(17)? != 0,
        players,
        self_acs: r.get(19)?,
        self_hs_pct: r.get(20)?,
        self_adr: r.get(21)?,
        self_first_bloods: r.get::<_, Option<i64>>(22)?.map(|v| v as u32),
        self_aces: r.get::<_, Option<i64>>(23)?.map(|v| v as u32),
        duration_secs: r.get::<_, Option<i64>>(24)?.map(|v| v as u32),
        surrendered: r.get::<_, i32>(25)? != 0,
        season_id: r.get(26)?,
    })
}

/// Sanitize a free-text query for SQLite FTS5 `MATCH` (strips operators, prefix-expands safe tokens).
pub fn sanitize_fts5_query(raw: &str) -> String {
    let mut terms = Vec::new();
    for part in raw.split_whitespace() {
        let cleaned: String = part
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '#' || *c == '\'')
            .collect();
        let trimmed = cleaned.trim_matches('\'');
        if trimmed.is_empty() {
            continue;
        }
        let upper = trimmed.to_ascii_uppercase();
        if matches!(upper.as_str(), "AND" | "OR" | "NOT" | "NEAR") {
            continue;
        }
        if trimmed.contains('#') {
            terms.push(format!("\"{}\"", trimmed.replace('"', "")));
        } else {
            terms.push(format!("\"{}\"*", trimmed.replace('"', "")));
        }
    }
    terms.join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChatSort {
    #[default]
    Newest,
    Oldest,
    Relevance,
}

impl ChatSort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
            Self::Relevance => "Best match",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChatSearchQuery {
    pub channels: Vec<ChatChannel>,
    pub excluded_channels: Vec<ChatChannel>,
    pub sender: Option<String>,
    pub match_id: Option<String>,
    pub after_ms: Option<i64>,
    pub before_ms: Option<i64>,
    pub only_self: bool,
    pub text: String,
    pub sort: ChatSort,
    pub limit: usize,
    pub offset: usize,
}

/// Shared cross-account SQLite database keyed by immutable Riot PUUID.
pub struct Storage {
    conn: Connection,
    path: Option<PathBuf>,
}

impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Storage")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Storage {
    /// Default Windows shared database path: `%LOCALAPPDATA%\Orb\data.db` (or `OrbDev` in dev mode).
    pub fn default_db_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join(crate::runtime::data_dir_name()).join("data.db")
    }

    pub fn open_default() -> Result<Self> {
        let path = Self::default_db_path();
        Self::open(&path)
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let mut storage = Self {
            conn,
            path: Some(path.to_path_buf()),
        };
        storage.configure_pragmas()?;
        storage.migrate()?;
        Ok(storage)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let mut storage = Self { conn, path: None };
        storage.configure_pragmas()?;
        storage.migrate()?;
        Ok(storage)
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn configure_pragmas(&self) -> Result<()> {
        // Connection-local settings only. WAL is persistent in the database header and is
        // enabled in `migrate` after confirming this build understands the schema version.
        self.conn.execute_batch(
            "
            PRAGMA busy_timeout = 5000;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -1000;
            PRAGMA mmap_size = 0;
            PRAGMA journal_size_limit = 8388608;
            PRAGMA wal_autocheckpoint = 1000;
            ",
        )?;
        // SQLite ignores unknown pragmas and silently skips `foreign_keys = ON` inside a
        // transaction, so verify enforcement is actually active on this connection.
        let foreign_keys: i32 = self
            .conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
        if foreign_keys != 1 {
            return Err(StorageError::PragmaNotApplied {
                pragma: "foreign_keys",
                expected: 1,
                actual: foreign_keys,
            });
        }
        Ok(())
    }

    /// Ask SQLite to free unused page-cache memory back to the OS allocator.
    pub fn shrink_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }

    fn migrate(&mut self) -> Result<()> {
        const SCHEMA_V1: &str = "
            CREATE TABLE IF NOT EXISTS players (
                puuid           TEXT PRIMARY KEY,
                game_name       TEXT NOT NULL,
                tag_line        TEXT NOT NULL,
                last_incognito  INTEGER NOT NULL DEFAULT 0,
                last_seen_at    INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS riot_id_history (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                puuid           TEXT NOT NULL REFERENCES players(puuid) ON DELETE CASCADE,
                game_name       TEXT NOT NULL,
                tag_line        TEXT NOT NULL,
                first_seen_at   INTEGER NOT NULL,
                last_seen_at    INTEGER NOT NULL,
                UNIQUE(puuid, game_name, tag_line)
            );
            CREATE INDEX IF NOT EXISTS idx_riot_id_history_puuid
                ON riot_id_history(puuid, last_seen_at DESC);

            CREATE TABLE IF NOT EXISTS dodge_list (
                puuid           TEXT PRIMARY KEY REFERENCES players(puuid) ON DELETE CASCADE,
                reason          TEXT NOT NULL DEFAULT 'None',
                note            TEXT NOT NULL DEFAULT '',
                created_at      INTEGER NOT NULL,
                updated_at      INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS match_cache (
                match_id        TEXT PRIMARY KEY,
                queue_id        TEXT NOT NULL DEFAULT '',
                started_at      INTEGER NOT NULL DEFAULT 0,
                payload_zstd    BLOB NOT NULL,
                cached_at       INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS static_cache (
                cache_key       TEXT PRIMARY KEY,
                manifest_id     TEXT NOT NULL,
                payload_json    TEXT NOT NULL,
                updated_at      INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key             TEXT PRIMARY KEY,
                value_json      TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS accounts (
                puuid               TEXT PRIMARY KEY,
                game_name           TEXT NOT NULL,
                tag_line            TEXT NOT NULL,
                region              TEXT NOT NULL DEFAULT '',
                shard               TEXT NOT NULL DEFAULT '',
                account_level       INTEGER,
                current_tier        INTEGER,
                current_rr          INTEGER,
                peak_tier           INTEGER,
                session_blob_dpapi  BLOB,
                session_saved_at    INTEGER,
                rank_updated_at     INTEGER,
                last_used_at        INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS recorded_matches (
                match_id        TEXT NOT NULL,
                self_puuid      TEXT NOT NULL,
                self_riot_id    TEXT NOT NULL DEFAULT '',
                map_id          TEXT NOT NULL DEFAULT '',
                queue_id        TEXT NOT NULL DEFAULT '',
                server_label    TEXT NOT NULL DEFAULT '',
                is_ffa          INTEGER NOT NULL DEFAULT 0,
                self_team       TEXT NOT NULL DEFAULT 'Unknown',
                self_agent_id   TEXT NOT NULL DEFAULT '',
                outcome         TEXT NOT NULL DEFAULT 'Unknown',
                ally_rounds     INTEGER,
                enemy_rounds    INTEGER,
                self_kills      INTEGER,
                self_deaths     INTEGER,
                self_assists    INTEGER,
                self_rr_delta   INTEGER,
                started_at      INTEGER NOT NULL,
                finalized       INTEGER NOT NULL DEFAULT 0,
                roster_json     TEXT NOT NULL DEFAULT '[]',
                PRIMARY KEY (match_id, self_puuid)
            );
            CREATE INDEX IF NOT EXISTS idx_recorded_matches_started
                ON recorded_matches(started_at DESC, match_id, self_puuid);
        ";
        // `players(last_seen_at DESC, puuid ASC)` serves `list_all_players` ordering without a
        // sort. `lower(puuid)` matches the exact expression in `get_player_record`; SQLite's
        // built-in `lower()` folds ASCII, the same domain as `to_ascii_lowercase()` for PUUIDs.
        const SCHEMA_V2: &str = "
            CREATE INDEX IF NOT EXISTS idx_players_last_seen
                ON players(last_seen_at DESC, puuid ASC);
            CREATE INDEX IF NOT EXISTS idx_players_lower_puuid
                ON players(lower(puuid)) WHERE puuid != lower(puuid);
        ";
        const SCHEMA_V3: &str = "
            ALTER TABLE recorded_matches ADD COLUMN self_party_size INTEGER;

            CREATE INDEX IF NOT EXISTS idx_rm_started_outcome
                ON recorded_matches(started_at DESC, outcome, queue_id, map_id);
            CREATE INDEX IF NOT EXISTS idx_rm_account_started
                ON recorded_matches(self_puuid, started_at DESC);
            CREATE INDEX IF NOT EXISTS idx_rm_queue_map_started
                ON recorded_matches(queue_id, map_id, started_at DESC);

            CREATE TABLE IF NOT EXISTS recorded_match_players (
                match_id           TEXT NOT NULL,
                self_puuid         TEXT NOT NULL,
                player_puuid       TEXT NOT NULL,
                riot_id            TEXT NOT NULL DEFAULT '',
                incognito          INTEGER,
                hide_account_level INTEGER,
                account_level      INTEGER,
                team               TEXT NOT NULL DEFAULT 'Unknown',
                is_ally            INTEGER NOT NULL DEFAULT 0,
                role               TEXT NOT NULL DEFAULT 'Player',
                is_self            INTEGER NOT NULL DEFAULT 0,
                character_id       TEXT NOT NULL DEFAULT '',
                party_id           TEXT NOT NULL DEFAULT '',
                recorded_tier      INTEGER,
                recorded_rr        INTEGER,
                kills              INTEGER,
                deaths             INTEGER,
                assists            INTEGER,
                PRIMARY KEY (match_id, self_puuid, player_puuid),
                FOREIGN KEY (match_id, self_puuid)
                    REFERENCES recorded_matches(match_id, self_puuid) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_rmp_player_match
                ON recorded_match_players(player_puuid, is_ally, match_id, self_puuid);
            CREATE INDEX IF NOT EXISTS idx_rmp_agent_match
                ON recorded_match_players(character_id, is_ally, is_self, match_id, self_puuid);
            CREATE INDEX IF NOT EXISTS idx_rmp_match_party
                ON recorded_match_players(match_id, self_puuid, party_id) WHERE party_id != '';
        ";

        const SCHEMA_V4: &str = "
            ALTER TABLE recorded_matches ADD COLUMN self_acs REAL;
            ALTER TABLE recorded_matches ADD COLUMN self_hs_pct REAL;
            ALTER TABLE recorded_matches ADD COLUMN self_adr REAL;
            ALTER TABLE recorded_matches ADD COLUMN self_first_bloods INTEGER;
            ALTER TABLE recorded_matches ADD COLUMN self_aces INTEGER;
            ALTER TABLE recorded_matches ADD COLUMN duration_secs INTEGER;
            ALTER TABLE recorded_matches ADD COLUMN surrendered INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE recorded_matches ADD COLUMN season_id TEXT NOT NULL DEFAULT '';

            CREATE TABLE IF NOT EXISTS chat_messages (
                id               TEXT NOT NULL,
                cid              TEXT NOT NULL,
                channel          TEXT NOT NULL,
                self_puuid       TEXT NOT NULL,
                match_id         TEXT,
                sender_puuid     TEXT NOT NULL DEFAULT '',
                sender_game_name TEXT NOT NULL DEFAULT '',
                sender_game_tag  TEXT NOT NULL DEFAULT '',
                sender_riot_id   TEXT NOT NULL DEFAULT '',
                body             TEXT NOT NULL,
                sent_at_ms       INTEGER NOT NULL,
                is_self          INTEGER NOT NULL DEFAULT 0,
                sender_incognito INTEGER,
                PRIMARY KEY (id, cid)
            );

            CREATE INDEX IF NOT EXISTS idx_chat_sent_at
                ON chat_messages(sent_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_chat_channel_sent_at
                ON chat_messages(channel, sent_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_chat_match_sent_at
                ON chat_messages(match_id, sent_at_ms ASC) WHERE match_id IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_chat_sender_sent_at
                ON chat_messages(sender_puuid, sent_at_ms DESC) WHERE sender_puuid != '';

            CREATE VIRTUAL TABLE IF NOT EXISTS chat_messages_fts USING fts5(
                body,
                sender_riot_id,
                content='chat_messages',
                content_rowid='rowid',
                tokenize='unicode61 remove_diacritics 1'
            );

            CREATE TRIGGER IF NOT EXISTS trg_chat_messages_ai AFTER INSERT ON chat_messages BEGIN
                INSERT INTO chat_messages_fts(rowid, body, sender_riot_id)
                VALUES (new.rowid, new.body, new.sender_riot_id);
            END;
            CREATE TRIGGER IF NOT EXISTS trg_chat_messages_ad AFTER DELETE ON chat_messages BEGIN
                INSERT INTO chat_messages_fts(chat_messages_fts, rowid, body, sender_riot_id)
                VALUES ('delete', old.rowid, old.body, old.sender_riot_id);
            END;
            CREATE TRIGGER IF NOT EXISTS trg_chat_messages_au AFTER UPDATE ON chat_messages BEGIN
                INSERT INTO chat_messages_fts(chat_messages_fts, rowid, body, sender_riot_id)
                VALUES ('delete', old.rowid, old.body, old.sender_riot_id);
                INSERT INTO chat_messages_fts(rowid, body, sender_riot_id)
                VALUES (new.rowid, new.body, new.sender_riot_id);
            END;

            CREATE VIRTUAL TABLE IF NOT EXISTS dodge_fts USING fts5(
                note,
                reason,
                content='dodge_list',
                content_rowid='rowid',
                tokenize='unicode61 remove_diacritics 1'
            );
            INSERT INTO dodge_fts(rowid, note, reason)
                SELECT rowid, note, reason FROM dodge_list;

            CREATE TRIGGER IF NOT EXISTS trg_dodge_list_ai AFTER INSERT ON dodge_list BEGIN
                INSERT INTO dodge_fts(rowid, note, reason) VALUES (new.rowid, new.note, new.reason);
            END;
            CREATE TRIGGER IF NOT EXISTS trg_dodge_list_ad AFTER DELETE ON dodge_list BEGIN
                INSERT INTO dodge_fts(dodge_fts, rowid, note, reason)
                VALUES ('delete', old.rowid, old.note, old.reason);
            END;
            CREATE TRIGGER IF NOT EXISTS trg_dodge_list_au AFTER UPDATE ON dodge_list BEGIN
                INSERT INTO dodge_fts(dodge_fts, rowid, note, reason)
                VALUES ('delete', old.rowid, old.note, old.reason);
                INSERT INTO dodge_fts(rowid, note, reason) VALUES (new.rowid, new.note, new.reason);
            END;

            CREATE INDEX IF NOT EXISTS idx_rm_stats_cover
                ON recorded_matches(
                    started_at DESC, match_id, self_puuid,
                    finalized, outcome, is_ffa, self_team,
                    self_agent_id, self_kills, self_deaths, self_assists,
                    self_party_size, ally_rounds, enemy_rounds, map_id, queue_id
                );
            CREATE INDEX IF NOT EXISTS idx_rmp_non_player_self
                ON recorded_match_players(match_id, self_puuid)
                WHERE is_self = 1 AND role != 'Player';
            CREATE INDEX IF NOT EXISTS idx_rmp_teammate_cover
                ON recorded_match_players(
                    match_id, self_puuid, is_self, is_ally, team,
                    player_puuid, riot_id, incognito, party_id
                )
                WHERE role = 'Player';
        ";

        let observed: i32 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Self::ensure_supported_schema_version(observed)?;
        if observed == SCHEMA_VERSION {
            self.ensure_rr_delta_column()?;
            self.ensure_perf_indexes()?;
            self.conn.execute_batch("PRAGMA journal_mode = WAL;")?;
            return Ok(());
        }

        // All pending DDL and the user_version bump commit atomically. BEGIN IMMEDIATE takes the
        // write lock up front so two processes opening an old database cannot both migrate.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: i32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Self::ensure_supported_schema_version(current)?;
        if current == SCHEMA_VERSION {
            drop(tx);
            self.conn.execute_batch("PRAGMA journal_mode = WAL;")?;
            return Ok(());
        }
        if current < 1 {
            tx.execute_batch(SCHEMA_V1)?;
        }
        if current < 2 {
            tx.execute_batch(SCHEMA_V2)?;
        }
        if current < 3 {
            tx.execute_batch(SCHEMA_V3)?;
            Self::backfill_v3_recorded_match_players(&tx)?;
        }
        if current < 4 {
            tx.execute_batch(SCHEMA_V4)?;
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        // WAL is persistent in the database header and cannot be changed inside a transaction.
        // Enabling it only after commit means a failed upgrade leaves journal mode untouched;
        // rejecting a newer schema above also happens before any write.
        self.conn.execute_batch("PRAGMA journal_mode = WAL;")?;
        self.ensure_rr_delta_column()?;
        self.ensure_perf_indexes()?;
        Ok(())
    }

    /// Idempotently add performance covering/partial indexes to existing Schema v4 databases
    /// without bumping `user_version` (100% backwards-compatible with v4 readers).
    fn ensure_perf_indexes(&self) -> Result<()> {
        self.conn.execute_batch(
            "
            CREATE INDEX IF NOT EXISTS idx_rm_stats_cover
                ON recorded_matches(
                    started_at DESC, match_id, self_puuid,
                    finalized, outcome, is_ffa, self_team,
                    self_agent_id, self_kills, self_deaths, self_assists,
                    self_party_size, ally_rounds, enemy_rounds, map_id, queue_id
                );
            CREATE INDEX IF NOT EXISTS idx_rmp_non_player_self
                ON recorded_match_players(match_id, self_puuid)
                WHERE is_self = 1 AND role != 'Player';
            CREATE INDEX IF NOT EXISTS idx_rmp_teammate_cover
                ON recorded_match_players(
                    match_id, self_puuid, is_self, is_ally, team,
                    player_puuid, riot_id, incognito, party_id
                )
                WHERE role = 'Player';
            ",
        )?;
        Ok(())
    }

    /// Idempotently add the nullable `self_rr_delta` column to existing Schema v3 databases
    /// without bumping `user_version`.
    fn ensure_rr_delta_column(&self) -> Result<()> {
        let mut stmt = self.conn.prepare("PRAGMA table_info(recorded_matches)")?;
        let has_col = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .any(|name| name.eq_ignore_ascii_case("self_rr_delta"));
        if !has_col {
            self.conn.execute(
                "ALTER TABLE recorded_matches ADD COLUMN self_rr_delta INTEGER",
                [],
            )?;
        }
        Ok(())
    }

    fn backfill_v3_recorded_match_players(tx: &rusqlite::Transaction<'_>) -> Result<()> {
        let rows: Vec<(String, String, bool, String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT match_id, self_puuid, is_ffa, self_team, roster_json FROM recorded_matches",
            )?;
            let mapped = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i32>(2)? != 0,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?;
            let mut v = Vec::new();
            for row in mapped {
                v.push(row?);
            }
            v
        };

        let mut ins = tx.prepare(
            "INSERT OR REPLACE INTO recorded_match_players (
                match_id, self_puuid, player_puuid, riot_id, incognito, hide_account_level,
                account_level, team, is_ally, role, is_self, character_id, party_id,
                recorded_tier, recorded_rr, kills, deaths, assists
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        )?;
        let mut upd_party = tx.prepare(
            "UPDATE recorded_matches SET self_party_size = ?1 WHERE match_id = ?2 AND self_puuid = ?3",
        )?;

        for (match_id, self_puuid, is_ffa, self_team_s, roster_json) in rows {
            let players: Vec<RecordedMatchPlayer> =
                serde_json::from_str(&roster_json).unwrap_or_default();
            if players.is_empty() {
                continue;
            }
            let self_team = match self_team_s.as_str() {
                "Blue" => TeamSide::Blue,
                "Red" => TeamSide::Red,
                _ => TeamSide::Unknown,
            };
            let self_pid = players
                .iter()
                .find(|p| p.is_self || p.puuid.eq_ignore_ascii_case(&self_puuid))
                .and_then(|p| p.party_id.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let party_size: Option<i64> = self_pid.map(|pid| {
                players
                    .iter()
                    .filter(|p| {
                        p.party_id
                            .as_deref()
                            .is_some_and(|x| x.trim().eq_ignore_ascii_case(pid))
                    })
                    .count() as i64
            });
            if let Some(sz) = party_size.filter(|&n| n > 0) {
                upd_party.execute(params![sz, match_id, self_puuid])?;
            }
            for p in &players {
                let is_ally = crate::filter::team_is_ally(p.team, self_team, is_ffa);
                let team_str = match p.team {
                    TeamSide::Blue => "Blue",
                    TeamSide::Red => "Red",
                    TeamSide::Unknown => "Unknown",
                };
                let role_str = match p.role {
                    crate::models::ParticipantRole::Player => "Player",
                    crate::models::ParticipantRole::Coach => "Coach",
                    crate::models::ParticipantRole::Observer => "Observer",
                };
                ins.execute(params![
                    match_id,
                    self_puuid,
                    p.puuid.to_ascii_lowercase(),
                    p.riot_id.as_deref().unwrap_or(""),
                    p.incognito.map(i32::from),
                    p.hide_account_level.map(i32::from),
                    p.account_level.map(|v| v as i64),
                    team_str,
                    i32::from(is_ally),
                    role_str,
                    i32::from(p.is_self),
                    p.character_id.to_ascii_lowercase(),
                    p.party_id
                        .as_deref()
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase(),
                    p.recorded_tier.map(|v| v as i64),
                    p.recorded_rr.map(|v| v as i64),
                    p.kills.map(|v| v as i64),
                    p.deaths.map(|v| v as i64),
                    p.assists.map(|v| v as i64),
                ])?;
            }
        }
        Ok(())
    }

    fn ensure_supported_schema_version(version: i32) -> Result<()> {
        if (0..=SCHEMA_VERSION).contains(&version) {
            Ok(())
        } else {
            Err(StorageError::UnsupportedSchema {
                found: version,
                supported: SCHEMA_VERSION,
            })
        }
    }

    // New keys are lowercase. Reuse an existing legacy spelling to preserve foreign keys.
    fn player_key(conn: &Connection, puuid: &str) -> Result<String> {
        let key = puuid.to_ascii_lowercase();
        let legacy = conn
            .prepare_cached(
                "SELECT puuid FROM players WHERE puuid != lower(puuid) AND lower(puuid) = ?1
             ORDER BY puuid LIMIT 1",
            )?
            .query_row([&key], |r| r.get(0))
            .optional()?;
        Ok(legacy.unwrap_or(key))
    }

    /// Upsert a player observation and optionally record rename history.
    pub fn observe_player(
        &mut self,
        puuid: &str,
        game_name: &str,
        tag_line: &str,
        incognito: bool,
        seen_at: i64,
        track_renames: bool,
    ) -> Result<()> {
        self.observe_players(
            &[PlayerObservation {
                puuid,
                game_name,
                tag_line,
                incognito: Some(incognito),
                seen_at,
            }],
            track_renames,
        )
    }

    /// Upsert a batch of player observations in a single transaction.
    ///
    /// Use this instead of calling [`Self::observe_player`] in a loop when resolving a lobby
    /// or name batch; duplicate PUUIDs are folded in order exactly like sequential calls.
    pub fn observe_players(
        &mut self,
        observations: &[PlayerObservation<'_>],
        track_renames: bool,
    ) -> Result<()> {
        if observations.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut player_stmt = tx.prepare_cached(UPSERT_PLAYER_SQL)?;
            let mut alias_stmt = if track_renames {
                Some(tx.prepare_cached(UPSERT_ALIAS_SQL)?)
            } else {
                None
            };
            for obs in observations {
                let puuid = Self::player_key(&tx, obs.puuid)?;
                player_stmt.execute(params![
                    &puuid,
                    obs.game_name,
                    obs.tag_line,
                    obs.incognito.map(i32::from),
                    obs.seen_at,
                ])?;
                if let Some(alias_stmt) = alias_stmt.as_mut()
                    && !obs.game_name.is_empty()
                {
                    alias_stmt.execute(params![
                        &puuid,
                        obs.game_name,
                        obs.tag_line,
                        obs.seen_at
                    ])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Flag or update a player on the local Dodge List (Yes/No + optional note).
    pub fn set_dodge(&mut self, puuid: &str, note: &str, now: i64) -> Result<DodgeEntry> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let puuid = Self::player_key(&tx, puuid)?;
        {
            // Ensure parent player row exists even if flagged before full name resolution.
            let mut ensure_player = tx.prepare_cached(
                "
                INSERT OR IGNORE INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
                VALUES (?1, '', '', 0, ?2)
                ",
            )?;
            ensure_player.execute(params![puuid, now])?;
        }
        let created_at: i64 = {
            let mut upsert = tx.prepare_cached(
                "
                INSERT INTO dodge_list (puuid, reason, note, created_at, updated_at)
                VALUES (?1, '', ?2, ?3, ?3)
                ON CONFLICT(puuid) DO UPDATE SET
                    note = excluded.note,
                    updated_at = excluded.updated_at
                RETURNING created_at
                ",
            )?;
            upsert.query_row(params![puuid, note, now], |row| row.get(0))?
        };
        tx.commit()?;

        Ok(DodgeEntry {
            puuid: puuid.to_string(),
            note: note.to_string(),
            created_at,
            updated_at: now,
        })
    }

    /// Remove a player from the local Dodge List, returning the removed entry for Undo support.
    pub fn remove_dodge(&mut self, puuid: &str) -> Result<Option<DodgeEntry>> {
        let puuid = Self::player_key(&self.conn, puuid)?;
        let mut stmt = self.conn.prepare_cached(
            "
            DELETE FROM dodge_list
            WHERE puuid = ?1
            RETURNING puuid, note, created_at, updated_at
            ",
        )?;
        stmt.query_row(params![puuid], |row| {
            Ok(DodgeEntry {
                puuid: row.get(0)?,
                note: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
            })
        })
        .optional()
        .map_err(StorageError::from)
    }

    pub fn get_dodge(&self, puuid: &str) -> Result<Option<DodgeEntry>> {
        let puuid = Self::player_key(&self.conn, puuid)?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT puuid, note, created_at, updated_at FROM dodge_list WHERE puuid = ?1",
        )?;
        stmt.query_row(params![puuid], |row| {
            Ok(DodgeEntry {
                puuid: row.get(0)?,
                note: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
            })
        })
        .optional()
        .map_err(StorageError::from)
    }

    /// Fetch a full player record including previous aliases (excluding the current Riot ID) and Dodge List status.
    pub fn get_player_record(&self, puuid: &str) -> Result<Option<PlayerRecord>> {
        let puuid_norm = puuid.to_ascii_lowercase();
        let mut stmt = self.conn.prepare_cached(
            "
            SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at,
                   h.game_name, h.tag_line, h.first_seen_at, h.last_seen_at,
                   d.note, d.created_at, d.updated_at
            FROM players p
            LEFT JOIN riot_id_history h
              ON h.puuid = p.puuid
             AND NOT (h.game_name = p.game_name AND h.tag_line = p.tag_line)
            LEFT JOIN dodge_list d ON d.puuid = p.puuid
            WHERE p.puuid = COALESCE((
                SELECT puuid FROM players WHERE puuid != lower(puuid) AND lower(puuid) = ?1
                ORDER BY puuid LIMIT 1
            ), ?1)
            ",
        )?;
        let mut rows = stmt.query(params![puuid_norm])?;
        let mut record: Option<PlayerRecord> = None;
        while let Some(row) = rows.next()? {
            if record.is_none() {
                let puuid: String = row.get(0)?;
                let dodge = match row.get::<_, Option<String>>(9)? {
                    Some(note) => Some(DodgeEntry {
                        puuid: puuid.clone(),
                        note,
                        created_at: row.get(10)?,
                        updated_at: row.get(11)?,
                    }),
                    None => None,
                };
                record = Some(PlayerRecord {
                    puuid,
                    game_name: row.get(1)?,
                    tag_line: row.get(2)?,
                    last_incognito: row.get::<_, i32>(3)? != 0,
                    last_seen_at: row.get(4)?,
                    previous_aliases: Vec::new(),
                    dodge,
                });
            }
            if let Some(game_name) = row.get::<_, Option<String>>(5)? {
                record
                    .as_mut()
                    .expect("record initialized on first row")
                    .previous_aliases
                    .push(AliasObservation {
                        game_name,
                        tag_line: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                        first_seen_at: row.get(7)?,
                        last_seen_at: row.get(8)?,
                    });
            }
        }
        if let Some(record) = &mut record {
            record
                .previous_aliases
                .sort_by_key(|a| std::cmp::Reverse(a.last_seen_at));
        }
        Ok(record)
    }

    /// List all flagged players in a single batched query (no N+1).
    pub fn list_dodged_players(&self) -> Result<Vec<PlayerRecord>> {
        let mut stmt = self.conn.prepare_cached(
            "
            SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at,
                   d.note, d.created_at, d.updated_at
            FROM dodge_list d
            CROSS JOIN players p ON p.puuid = d.puuid
            ORDER BY d.updated_at DESC, p.puuid ASC
            ",
        )?;
        let rows = stmt.query_map([], |row| {
            let puuid: String = row.get(0)?;
            Ok(PlayerRecord {
                puuid: puuid.clone(),
                game_name: row.get(1)?,
                tag_line: row.get(2)?,
                last_incognito: row.get::<_, i32>(3)? != 0,
                last_seen_at: row.get(4)?,
                previous_aliases: Vec::new(),
                dodge: Some(DodgeEntry {
                    puuid,
                    note: row.get(5)?,
                    created_at: row.get(6)?,
                    updated_at: row.get(7)?,
                }),
            })
        })?;
        let mut records = Vec::new();
        for item in rows {
            records.push(item?);
        }
        Ok(records)
    }

    /// List all encountered players in a single batched query (no N+1).
    pub fn list_all_players(&self, limit: usize) -> Result<Vec<PlayerRecord>> {
        let mut stmt = self.conn.prepare_cached(
            "
            SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at,
                   d.note, d.created_at, d.updated_at
            FROM players p
            LEFT JOIN dodge_list d ON d.puuid = p.puuid
            ORDER BY p.last_seen_at DESC, p.puuid ASC
            LIMIT ?1
            ",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            let puuid: String = row.get(0)?;
            let dodge_note: Option<String> = row.get(5)?;
            let dodge = dodge_note.map(|note| DodgeEntry {
                puuid: puuid.clone(),
                note,
                created_at: row.get(6).unwrap_or(0),
                updated_at: row.get(7).unwrap_or(0),
            });
            Ok(PlayerRecord {
                puuid,
                game_name: row.get(1)?,
                tag_line: row.get(2)?,
                last_incognito: row.get::<_, i32>(3)? != 0,
                last_seen_at: row.get(4)?,
                previous_aliases: Vec::new(),
                dodge,
            })
        })?;
        let mut records = Vec::new();
        for item in rows {
            records.push(item?);
        }
        if !records.is_empty() {
            // Single batched alias query (eliminates N+1 per-player queries on startup/reload).
            let puuids: Vec<&str> = records.iter().map(|rec| rec.puuid.as_str()).collect();
            let keys_json = serde_json::to_string(&puuids)?;
            let mut alias_stmt = self.conn.prepare_cached(
                "
                SELECT puuid, game_name, tag_line, first_seen_at, last_seen_at
                FROM riot_id_history
                WHERE puuid IN (SELECT value FROM json_each(?1))
                ",
            )?;
            let mut aliases_by_puuid: HashMap<String, Vec<AliasObservation>> = HashMap::new();
            let mut alias_rows = alias_stmt.query([keys_json])?;
            while let Some(row) = alias_rows.next()? {
                let puuid: String = row.get(0)?;
                aliases_by_puuid
                    .entry(puuid)
                    .or_default()
                    .push(AliasObservation {
                        game_name: row.get(1)?,
                        tag_line: row.get(2)?,
                        first_seen_at: row.get(3)?,
                        last_seen_at: row.get(4)?,
                    });
            }
            for rec in &mut records {
                if let Some(mut aliases) = aliases_by_puuid.remove(&rec.puuid) {
                    aliases.retain(|a| a.game_name != rec.game_name || a.tag_line != rec.tag_line);
                    aliases.sort_by_key(|a| std::cmp::Reverse(a.last_seen_at));
                    rec.previous_aliases = aliases;
                }
            }
        }
        Ok(records)
    }

    /// Upsert a saved local account with its latest rank/level snapshot and optional DPAPI session blob.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_account(
        &self,
        puuid: &str,
        game_name: &str,
        tag_line: &str,
        region: &str,
        shard: &str,
        account_level: Option<u32>,
        current_tier: Option<u32>,
        current_rr: Option<i32>,
        peak_tier: Option<u32>,
        session_blob_dpapi: Option<&[u8]>,
        now: i64,
    ) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "
            INSERT INTO accounts (
                puuid, game_name, tag_line, region, shard,
                account_level, current_tier, current_rr, peak_tier,
                session_blob_dpapi, session_saved_at, rank_updated_at, last_used_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                    CASE WHEN ?10 IS NOT NULL THEN ?11 ELSE NULL END,
                    CASE WHEN ?7 IS NOT NULL THEN ?11 ELSE NULL END,
                    ?11)
            ON CONFLICT(puuid) DO UPDATE SET
                game_name = CASE WHEN excluded.game_name != '' THEN excluded.game_name ELSE accounts.game_name END,
                tag_line  = CASE WHEN excluded.tag_line  != '' THEN excluded.tag_line  ELSE accounts.tag_line  END,
                region    = CASE WHEN excluded.region    != '' THEN excluded.region    ELSE accounts.region    END,
                shard     = CASE WHEN excluded.shard     != '' THEN excluded.shard     ELSE accounts.shard     END,
                account_level = COALESCE(excluded.account_level, accounts.account_level),
                current_tier  = COALESCE(excluded.current_tier, accounts.current_tier),
                current_rr    = COALESCE(excluded.current_rr, accounts.current_rr),
                peak_tier     = COALESCE(excluded.peak_tier, accounts.peak_tier),
                session_blob_dpapi = COALESCE(excluded.session_blob_dpapi, accounts.session_blob_dpapi),
                session_saved_at   = CASE WHEN excluded.session_blob_dpapi IS NOT NULL THEN excluded.last_used_at ELSE accounts.session_saved_at END,
                rank_updated_at    = CASE WHEN excluded.current_tier IS NOT NULL THEN excluded.last_used_at ELSE accounts.rank_updated_at END,
                last_used_at       = MAX(accounts.last_used_at, excluded.last_used_at)
            WHERE (excluded.game_name != '' AND excluded.game_name != accounts.game_name)
               OR (excluded.tag_line != '' AND excluded.tag_line != accounts.tag_line)
               OR (excluded.region != '' AND excluded.region != accounts.region)
               OR (excluded.shard != '' AND excluded.shard != accounts.shard)
               OR (excluded.account_level IS NOT NULL AND excluded.account_level IS NOT accounts.account_level)
               OR (excluded.current_tier IS NOT NULL AND excluded.current_tier IS NOT accounts.current_tier)
               OR (excluded.current_rr IS NOT NULL AND excluded.current_rr IS NOT accounts.current_rr)
               OR (excluded.peak_tier IS NOT NULL AND excluded.peak_tier IS NOT accounts.peak_tier)
               OR (excluded.session_blob_dpapi IS NOT NULL AND excluded.session_blob_dpapi IS NOT accounts.session_blob_dpapi)
               OR (excluded.session_blob_dpapi IS NOT NULL AND accounts.session_saved_at IS NOT excluded.last_used_at)
               OR (excluded.current_tier IS NOT NULL AND accounts.rank_updated_at IS NOT excluded.last_used_at)
               OR excluded.last_used_at > accounts.last_used_at
            ",
        )?;
        stmt.execute(params![
            puuid,
            game_name,
            tag_line,
            region,
            shard,
            account_level.map(|v| v as i64),
            current_tier.map(|v| v as i64),
            current_rr,
            peak_tier.map(|v| v as i64),
            session_blob_dpapi,
            now
        ])?;
        Ok(())
    }

    pub fn list_saved_accounts(&self) -> Result<Vec<SavedAccount>> {
        let mut stmt = self.conn.prepare_cached(
            "
            SELECT puuid, game_name, tag_line, region, shard,
                   account_level, current_tier, current_rr, peak_tier,
                   session_blob_dpapi IS NOT NULL, session_saved_at, rank_updated_at, last_used_at
            FROM accounts
            ORDER BY last_used_at DESC, puuid ASC
            ",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(SavedAccount {
                puuid: row.get(0)?,
                game_name: row.get(1)?,
                tag_line: row.get(2)?,
                region: row.get(3)?,
                shard: row.get(4)?,
                account_level: row.get::<_, Option<i64>>(5)?.map(|v| v as u32),
                current_tier: row.get::<_, Option<i64>>(6)?.map(|v| v as u32),
                current_rr: row.get(7)?,
                peak_tier: row.get::<_, Option<i64>>(8)?.map(|v| v as u32),
                has_session: row.get::<_, i32>(9)? != 0,
                session_saved_at: row.get(10)?,
                rank_updated_at: row.get(11)?,
                last_used_at: row.get(12)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn get_account_session_blob(&self, puuid: &str) -> Result<Option<Vec<u8>>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT session_blob_dpapi FROM accounts WHERE LOWER(puuid) = LOWER(?1)",
        )?;
        stmt.query_row(params![puuid], |row| row.get(0))
            .optional()
            .map(|opt| opt.flatten())
            .map_err(StorageError::from)
    }

    pub fn delete_saved_account(&self, puuid: &str) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare_cached("DELETE FROM accounts WHERE LOWER(puuid) = LOWER(?1)")?;
        stmt.execute(params![puuid])?;
        Ok(())
    }

    pub fn clear_account_session(&self, puuid: &str) -> Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE accounts SET session_blob_dpapi = NULL, session_saved_at = NULL WHERE LOWER(puuid) = LOWER(?1) AND session_blob_dpapi IS NOT NULL",
        )?;
        let changed = stmt.execute(params![puuid])?;
        Ok(changed > 0)
    }

    pub fn update_account_session_if_saved(
        &self,
        puuid: &str,
        session_blob_dpapi: &[u8],
        now: i64,
    ) -> Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE accounts SET session_blob_dpapi = ?2, session_saved_at = ?3, last_used_at = MAX(last_used_at, ?3) WHERE LOWER(puuid) = LOWER(?1)",
        )?;
        let changed = stmt.execute(params![puuid, session_blob_dpapi, now])?;
        Ok(changed > 0)
    }

    /// Store an immutable Riot match-details JSON payload compressed with zstd.
    pub fn put_match_payload(
        &self,
        match_id: &str,
        queue_id: &str,
        started_at: i64,
        raw_json: &[u8],
        cached_at: i64,
    ) -> Result<()> {
        let exists: Option<i64> = self
            .conn
            .prepare_cached("SELECT 1 FROM match_cache WHERE match_id = ?1")?
            .query_row(params![match_id], |row| row.get(0))
            .optional()?;
        if exists.is_some() {
            return Ok(());
        }
        let compressed = rune_zstd::compress(raw_json, 3);
        self.conn
            .prepare_cached(
                "
                INSERT INTO match_cache (match_id, queue_id, started_at, payload_zstd, cached_at)
                VALUES (?1, ?2, ?3, ?4, ?5)
                ON CONFLICT(match_id) DO NOTHING
                ",
            )?
            .execute(params![
                match_id, queue_id, started_at, compressed, cached_at
            ])?;
        Ok(())
    }

    /// Read a cached match-details JSON payload by MatchID.
    pub fn get_match_payload(&self, match_id: &str) -> Result<Option<Vec<u8>>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .prepare_cached("SELECT payload_zstd FROM match_cache WHERE match_id = ?1")?
            .query_row(params![match_id], |row| row.get(0))
            .optional()?;
        match blob {
            Some(bytes) => {
                // Riot match-details JSON is typically 150 KiB - 1.5 MiB uncompressed.
                let decoded = rune_zstd::decompress(bytes.as_slice())
                    .map_err(|e| std::io::Error::other(e.to_string()))?;
                Ok(Some(decoded))
            }
            None => Ok(None),
        }
    }

    /// Batch-fetch zstd-compressed match payloads in a single cached `json_each` query so callers
    /// can drop the `Storage` lock before running CPU-bound zstd decompression and JSON parsing.
    pub fn get_match_payloads_compressed_batch(
        &self,
        match_ids: &[&str],
    ) -> Result<HashMap<String, Vec<u8>>> {
        if match_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let keys_json = serde_json::to_string(match_ids)?;
        let mut stmt = self.conn.prepare_cached(
            "
            SELECT match_id, payload_zstd
            FROM match_cache
            WHERE match_id IN (SELECT value FROM json_each(?1))
            ",
        )?;
        let mut rows = stmt.query(params_from_iter([keys_json]))?;
        let mut out = HashMap::with_capacity(match_ids.len());
        while let Some(row) = rows.next()? {
            out.insert(row.get(0)?, row.get(1)?);
        }
        Ok(out)
    }

    /// Batch-fetch and decompress cached match-details JSON payloads in a single SQLite query.
    pub fn get_match_payloads_batch(&self, match_ids: &[&str]) -> Result<HashMap<String, Vec<u8>>> {
        let compressed = self.get_match_payloads_compressed_batch(match_ids)?;
        let mut out = HashMap::with_capacity(compressed.len());
        for (id, blob) in compressed {
            let decoded = rune_zstd::decompress(blob.as_slice())
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            out.insert(id, decoded);
        }
        Ok(out)
    }

    /// Cache static `valorant-api.com` JSON keyed by dataset name and `manifestId`.
    pub fn put_static_cache(
        &self,
        cache_key: &str,
        manifest_id: &str,
        payload_json: &str,
        updated_at: i64,
    ) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "
            INSERT INTO static_cache (cache_key, manifest_id, payload_json, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(cache_key) DO UPDATE SET
                manifest_id = excluded.manifest_id,
                payload_json = excluded.payload_json,
                updated_at = excluded.updated_at
            WHERE static_cache.manifest_id != excluded.manifest_id
               OR static_cache.payload_json != excluded.payload_json
               OR static_cache.updated_at != excluded.updated_at
            ",
        )?;
        stmt.execute(params![cache_key, manifest_id, payload_json, updated_at])?;
        Ok(())
    }

    pub fn get_static_cache(&self, cache_key: &str) -> Result<Option<(String, String, i64)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT manifest_id, payload_json, updated_at FROM static_cache WHERE cache_key = ?1",
        )?;
        stmt.query_row(params![cache_key], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()
        .map_err(StorageError::from)
    }

    pub fn load_settings(&self) -> Result<AppSettings> {
        let json: Option<String> = self
            .conn
            .prepare_cached("SELECT value_json FROM settings WHERE key = 'app_settings'")?
            .query_row([], |row| row.get(0))
            .optional()?;
        match json {
            Some(raw) => Ok(serde_json::from_str(&raw)?),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        let raw = serde_json::to_string(settings)?;
        let mut stmt = self.conn.prepare_cached(
            "
            INSERT INTO settings (key, value_json)
            VALUES ('app_settings', ?1)
            ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json
            WHERE settings.value_json != excluded.value_json
            ",
        )?;
        stmt.execute(params![raw])?;
        Ok(())
    }

    pub fn upsert_recorded_match(&mut self, rec: &RecordedMatch) -> Result<()> {
        let self_puuid = rec.self_puuid.to_ascii_lowercase();
        let roster_json = serde_json::to_string(&rec.players)?;
        let team_str = match rec.self_team {
            TeamSide::Blue => "Blue",
            TeamSide::Red => "Red",
            TeamSide::Unknown => "Unknown",
        };
        let outcome_str = match rec.outcome {
            MatchOutcome::Win => "Win",
            MatchOutcome::Loss => "Loss",
            MatchOutcome::Draw => "Draw",
            MatchOutcome::Remake => "Remake",
            MatchOutcome::Unknown => "Unknown",
        };
        let self_party_size = crate::filter::compute_self_party_size(rec).map(|v| v as i64);
        let tx = self.conn.transaction()?;
        let changed = {
            let mut stmt = tx.prepare_cached(
                "
                INSERT INTO recorded_matches (
                    match_id, self_puuid, self_riot_id, map_id, queue_id, server_label,
                    is_ffa, self_team, self_agent_id, outcome, ally_rounds, enemy_rounds,
                    self_kills, self_deaths, self_assists, self_rr_delta, started_at, finalized,
                    roster_json, self_party_size,
                    self_acs, self_hs_pct, self_adr, self_first_bloods, self_aces,
                    duration_secs, surrendered, season_id
                )
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)
                ON CONFLICT(match_id, self_puuid) DO UPDATE SET
                    self_riot_id      = CASE WHEN excluded.self_riot_id != '' THEN excluded.self_riot_id ELSE recorded_matches.self_riot_id END,
                    map_id            = CASE WHEN excluded.map_id != '' THEN excluded.map_id ELSE recorded_matches.map_id END,
                    queue_id          = CASE WHEN excluded.queue_id != '' THEN excluded.queue_id ELSE recorded_matches.queue_id END,
                    server_label      = CASE WHEN excluded.server_label != '' THEN excluded.server_label ELSE recorded_matches.server_label END,
                    is_ffa            = excluded.is_ffa,
                    self_team         = CASE WHEN excluded.self_team != 'Unknown' THEN excluded.self_team ELSE recorded_matches.self_team END,
                    self_agent_id     = CASE WHEN excluded.self_agent_id != '' THEN excluded.self_agent_id ELSE recorded_matches.self_agent_id END,
                    outcome           = CASE WHEN excluded.outcome != 'Unknown' THEN excluded.outcome ELSE recorded_matches.outcome END,
                    ally_rounds       = COALESCE(excluded.ally_rounds, recorded_matches.ally_rounds),
                    enemy_rounds      = COALESCE(excluded.enemy_rounds, recorded_matches.enemy_rounds),
                    self_kills        = COALESCE(excluded.self_kills, recorded_matches.self_kills),
                    self_deaths       = COALESCE(excluded.self_deaths, recorded_matches.self_deaths),
                    self_assists      = COALESCE(excluded.self_assists, recorded_matches.self_assists),
                    self_rr_delta     = COALESCE(excluded.self_rr_delta, recorded_matches.self_rr_delta),
                    finalized         = MAX(recorded_matches.finalized, excluded.finalized),
                    roster_json       = CASE WHEN excluded.roster_json != '[]' THEN excluded.roster_json ELSE recorded_matches.roster_json END,
                    self_party_size   = COALESCE(excluded.self_party_size, recorded_matches.self_party_size),
                    self_acs          = COALESCE(excluded.self_acs, recorded_matches.self_acs),
                    self_hs_pct       = COALESCE(excluded.self_hs_pct, recorded_matches.self_hs_pct),
                    self_adr          = COALESCE(excluded.self_adr, recorded_matches.self_adr),
                    self_first_bloods = COALESCE(excluded.self_first_bloods, recorded_matches.self_first_bloods),
                    self_aces         = COALESCE(excluded.self_aces, recorded_matches.self_aces),
                    duration_secs     = COALESCE(excluded.duration_secs, recorded_matches.duration_secs),
                    surrendered       = MAX(recorded_matches.surrendered, excluded.surrendered),
                    season_id         = CASE WHEN excluded.season_id != '' THEN excluded.season_id ELSE recorded_matches.season_id END
                WHERE (recorded_matches.finalized = 0 OR excluded.finalized = 1)
                  AND ((excluded.self_riot_id != '' AND excluded.self_riot_id != recorded_matches.self_riot_id)
                   OR (excluded.map_id != '' AND excluded.map_id != recorded_matches.map_id)
                   OR (excluded.queue_id != '' AND excluded.queue_id != recorded_matches.queue_id)
                   OR (excluded.server_label != '' AND excluded.server_label != recorded_matches.server_label)
                   OR excluded.is_ffa != recorded_matches.is_ffa
                   OR (excluded.self_team != 'Unknown' AND excluded.self_team != recorded_matches.self_team)
                   OR (excluded.self_agent_id != '' AND excluded.self_agent_id != recorded_matches.self_agent_id)
                   OR (excluded.outcome != 'Unknown' AND excluded.outcome != recorded_matches.outcome)
                   OR (excluded.ally_rounds IS NOT NULL AND excluded.ally_rounds IS NOT recorded_matches.ally_rounds)
                   OR (excluded.enemy_rounds IS NOT NULL AND excluded.enemy_rounds IS NOT recorded_matches.enemy_rounds)
                   OR (excluded.self_kills IS NOT NULL AND excluded.self_kills IS NOT recorded_matches.self_kills)
                   OR (excluded.self_deaths IS NOT NULL AND excluded.self_deaths IS NOT recorded_matches.self_deaths)
                   OR (excluded.self_assists IS NOT NULL AND excluded.self_assists IS NOT recorded_matches.self_assists)
                   OR (excluded.self_rr_delta IS NOT NULL AND excluded.self_rr_delta IS NOT recorded_matches.self_rr_delta)
                   OR excluded.finalized > recorded_matches.finalized
                   OR (excluded.roster_json != '[]' AND excluded.roster_json != recorded_matches.roster_json)
                   OR (excluded.self_party_size IS NOT NULL AND excluded.self_party_size IS NOT recorded_matches.self_party_size)
                   OR (excluded.self_acs IS NOT NULL AND excluded.self_acs IS NOT recorded_matches.self_acs)
                   OR (excluded.self_hs_pct IS NOT NULL AND excluded.self_hs_pct IS NOT recorded_matches.self_hs_pct)
                   OR (excluded.self_adr IS NOT NULL AND excluded.self_adr IS NOT recorded_matches.self_adr)
                   OR (excluded.self_first_bloods IS NOT NULL AND excluded.self_first_bloods IS NOT recorded_matches.self_first_bloods)
                   OR (excluded.self_aces IS NOT NULL AND excluded.self_aces IS NOT recorded_matches.self_aces)
                   OR (excluded.duration_secs IS NOT NULL AND excluded.duration_secs IS NOT recorded_matches.duration_secs)
                   OR excluded.surrendered > recorded_matches.surrendered
                   OR (excluded.season_id != '' AND excluded.season_id != recorded_matches.season_id))
                ",
            )?;
            stmt.execute(params![
                rec.match_id,
                self_puuid,
                rec.self_riot_id,
                rec.map_id,
                rec.queue_id,
                rec.server_label,
                i32::from(rec.is_ffa),
                team_str,
                rec.self_agent_id,
                outcome_str,
                rec.ally_rounds.map(|v| v as i64),
                rec.enemy_rounds.map(|v| v as i64),
                rec.self_kills.map(|v| v as i64),
                rec.self_deaths.map(|v| v as i64),
                rec.self_assists.map(|v| v as i64),
                rec.self_rr_delta.map(|v| v as i64),
                rec.started_at,
                i32::from(rec.finalized),
                roster_json,
                self_party_size,
                rec.self_acs,
                rec.self_hs_pct,
                rec.self_adr,
                rec.self_first_bloods.map(|v| v as i64),
                rec.self_aces.map(|v| v as i64),
                rec.duration_secs.map(|v| v as i64),
                i32::from(rec.surrendered),
                rec.season_id,
            ])?
        };
        if changed > 0 && !rec.players.is_empty() {
            let mut ins = tx.prepare_cached(
                "INSERT INTO recorded_match_players (
                    match_id, self_puuid, player_puuid, riot_id, incognito, hide_account_level,
                    account_level, team, is_ally, role, is_self, character_id, party_id,
                    recorded_tier, recorded_rr, kills, deaths, assists
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
                 ON CONFLICT(match_id, self_puuid, player_puuid) DO UPDATE SET
                    riot_id            = excluded.riot_id,
                    incognito          = excluded.incognito,
                    hide_account_level = excluded.hide_account_level,
                    account_level      = excluded.account_level,
                    team               = excluded.team,
                    is_ally            = excluded.is_ally,
                    role               = excluded.role,
                    is_self            = excluded.is_self,
                    character_id       = excluded.character_id,
                    party_id           = excluded.party_id,
                    recorded_tier      = excluded.recorded_tier,
                    recorded_rr        = excluded.recorded_rr,
                    kills              = excluded.kills,
                    deaths             = excluded.deaths,
                    assists            = excluded.assists
                 WHERE recorded_match_players.riot_id != excluded.riot_id
                    OR recorded_match_players.incognito IS NOT excluded.incognito
                    OR recorded_match_players.hide_account_level IS NOT excluded.hide_account_level
                    OR recorded_match_players.account_level IS NOT excluded.account_level
                    OR recorded_match_players.team != excluded.team
                    OR recorded_match_players.is_ally != excluded.is_ally
                    OR recorded_match_players.role != excluded.role
                    OR recorded_match_players.is_self != excluded.is_self
                    OR recorded_match_players.character_id != excluded.character_id
                    OR recorded_match_players.party_id != excluded.party_id
                    OR recorded_match_players.recorded_tier IS NOT excluded.recorded_tier
                    OR recorded_match_players.recorded_rr IS NOT excluded.recorded_rr
                    OR recorded_match_players.kills IS NOT excluded.kills
                    OR recorded_match_players.deaths IS NOT excluded.deaths
                    OR recorded_match_players.assists IS NOT excluded.assists",
            )?;
            for p in &rec.players {
                let is_ally = crate::filter::team_is_ally(p.team, rec.self_team, rec.is_ffa);
                let p_team = match p.team {
                    TeamSide::Blue => "Blue",
                    TeamSide::Red => "Red",
                    TeamSide::Unknown => "Unknown",
                };
                let role_str = match p.role {
                    crate::models::ParticipantRole::Player => "Player",
                    crate::models::ParticipantRole::Coach => "Coach",
                    crate::models::ParticipantRole::Observer => "Observer",
                };
                ins.execute(params![
                    rec.match_id,
                    self_puuid,
                    p.puuid.to_ascii_lowercase(),
                    p.riot_id.as_deref().unwrap_or(""),
                    p.incognito.map(i32::from),
                    p.hide_account_level.map(i32::from),
                    p.account_level.map(|v| v as i64),
                    p_team,
                    i32::from(is_ally),
                    role_str,
                    i32::from(p.is_self),
                    p.character_id.to_ascii_lowercase(),
                    p.party_id
                        .as_deref()
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase(),
                    p.recorded_tier.map(|v| v as i64),
                    p.recorded_rr.map(|v| v as i64),
                    p.kills.map(|v| v as i64),
                    p.deaths.map(|v| v as i64),
                    p.assists.map(|v| v as i64),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn has_history_match(
        &self,
        query: &crate::filter::MatchFilterQuery,
        streamer_mode: bool,
        now: i64,
    ) -> Result<bool> {
        let filter = crate::filter::compile_match_filter(query, streamer_mode, now);
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM recorded_matches m WHERE {})",
            filter.where_sql
        );
        Ok(self
            .conn
            .query_row(&sql, params_from_iter(filter.params.iter()), |row| {
                row.get(0)
            })?)
    }

    /// Execute a structured complex filter query over 100% of `recorded_matches` in SQLite,
    /// returning exact aggregate stats across all matching rows plus the paginated match slice.
    pub fn query_match_history(
        &self,
        query: &crate::filter::MatchFilterQuery,
        streamer_mode: bool,
        now_ts: i64,
    ) -> Result<(crate::filter::HistoryAggregateStats, Vec<RecordedMatch>)> {
        let compiled = crate::filter::compile_match_filter(query, streamer_mode, now_ts);

        let agg_sql = format!(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN m.finalized = 1 AND m.outcome = 'Win'  THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN m.finalized = 1 AND m.outcome = 'Loss' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN m.finalized = 1 AND m.outcome = 'Draw' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(COALESCE(m.self_kills, 0)), 0),
                COALESCE(SUM(COALESCE(m.self_deaths, 0)), 0)
             FROM recorded_matches m
             WHERE {}",
            compiled.where_sql
        );
        let stats =
            self.conn
                .query_row(&agg_sql, params_from_iter(compiled.params.iter()), |r| {
                    Ok(crate::filter::HistoryAggregateStats {
                        total_matches: r.get::<_, i64>(0)?.max(0) as usize,
                        wins: r.get::<_, i64>(1)?.max(0) as usize,
                        losses: r.get::<_, i64>(2)?.max(0) as usize,
                        draws: r.get::<_, i64>(3)?.max(0) as usize,
                        total_kills: r.get::<_, i64>(4)?.max(0) as u64,
                        total_deaths: r.get::<_, i64>(5)?.max(0) as u64,
                    })
                })?;

        if stats.total_matches == 0 {
            return Ok((stats, Vec::new()));
        }

        let limit_idx = compiled.params.len() + 1;
        let offset_idx = compiled.params.len() + 2;
        let order_by = crate::filter::compile_history_order_by(query.sort);
        let rows_sql = format!(
            "SELECT {RECORDED_MATCH_SELECT_COLS}
             FROM recorded_matches m
             WHERE {}
             ORDER BY {order_by}
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}",
            compiled.where_sql
        );
        let mut page_params = compiled.params;
        page_params.push(rusqlite::types::Value::Integer(query.limit.max(1) as i64));
        page_params.push(rusqlite::types::Value::Integer(query.offset as i64));

        let mut stmt = self.conn.prepare(&rows_sql)?;
        let rows = stmt.query_map(params_from_iter(page_params.iter()), map_recorded_match_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        self.fill_missing_roster_names(&mut out)?;
        Ok((stats, out))
    }

    /// Execute a local SQLite aggregation over the active History filter predicate (before page
    /// limits) to power the Maps, Agents, and Played Together Insights view.
    pub fn query_history_insights(
        &self,
        query: &crate::filter::MatchFilterQuery,
        streamer_mode: bool,
        now_ts: i64,
    ) -> Result<crate::models::HistoryInsights> {
        use crate::models::{AgentInsight, HistoryInsights, MapInsight, TeammateInsight};
        let compiled = crate::filter::compile_match_filter(query, streamer_mode, now_ts);
        let eligible_where = format!(
            "({}) AND m.finalized = 1 AND m.is_ffa = 0 AND m.outcome IN ('Win', 'Loss') \
             AND m.self_team IN ('Blue', 'Red') \
             AND (m.match_id,m.self_puuid) NOT IN (
                SELECT rs.match_id,rs.self_puuid FROM recorded_match_players rs
                WHERE rs.is_self = 1 AND rs.role != 'Player'
             )",
            compiled.where_sql
        );

        // 1 & 2. Single-pass scan for decided_games, Maps, and Agents (replaces 3 separate scans).
        #[derive(Default)]
        struct MapAcc {
            games: usize,
            wins: usize,
            losses: usize,
            kd_sum: f64,
            kd_count: usize,
        }
        #[derive(Default)]
        struct AgentAcc {
            games: usize,
            wins: usize,
            losses: usize,
            kills_sum: f64,
            kills_count: usize,
            deaths_sum: f64,
            deaths_count: usize,
            assists_sum: f64,
            assists_count: usize,
            kd_sum: f64,
            kd_count: usize,
        }

        let mut summary_stmt = self.conn.prepare(&format!(
            "SELECT m.map_id, m.self_agent_id, m.outcome, m.self_kills, m.self_deaths, m.self_assists
             FROM recorded_matches m
             WHERE {eligible_where}"
        ))?;
        let mut decided_games = 0usize;
        let mut map_acc: HashMap<String, MapAcc> = HashMap::new();
        let mut agent_acc: HashMap<String, AgentAcc> = HashMap::new();
        {
            let mut rows = summary_stmt.query(params_from_iter(compiled.params.iter()))?;
            while let Some(r) = rows.next()? {
                decided_games += 1;
                let map_id = r.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
                let agent_id = r.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
                let outcome = r.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?;
                let sk: Option<i64> = r.get(3)?;
                let sd: Option<i64> = r.get(4)?;
                let sa: Option<i64> = r.get(5)?;
                let is_win = outcome == "Win";
                let kd = match (sk, sd) {
                    (Some(k), Some(d)) => Some(k as f64 / d.max(1) as f64),
                    _ => None,
                };
                if !map_id.is_empty() {
                    let e = if let Some(existing) = map_acc.get_mut(map_id) {
                        existing
                    } else {
                        map_acc.entry(map_id.to_owned()).or_default()
                    };
                    e.games += 1;
                    if is_win {
                        e.wins += 1;
                    } else {
                        e.losses += 1;
                    }
                    if let Some(v) = kd {
                        e.kd_sum += v;
                        e.kd_count += 1;
                    }
                }
                if !agent_id.is_empty() {
                    let e = if let Some(existing) = agent_acc.get_mut(agent_id) {
                        existing
                    } else {
                        agent_acc.entry(agent_id.to_owned()).or_default()
                    };
                    e.games += 1;
                    if is_win {
                        e.wins += 1;
                    } else {
                        e.losses += 1;
                    }
                    if let Some(k) = sk {
                        e.kills_sum += k as f64;
                        e.kills_count += 1;
                    }
                    if let Some(d) = sd {
                        e.deaths_sum += d as f64;
                        e.deaths_count += 1;
                    }
                    if let Some(a) = sa {
                        e.assists_sum += a as f64;
                        e.assists_count += 1;
                    }
                    if let Some(v) = kd {
                        e.kd_sum += v;
                        e.kd_count += 1;
                    }
                }
            }
        }

        if decided_games == 0 {
            return Ok(HistoryInsights::default());
        }

        let mut maps: Vec<MapInsight> = map_acc
            .into_iter()
            .map(|(map_id, acc)| MapInsight {
                map_id,
                games: acc.games,
                wins: acc.wins,
                losses: acc.losses,
                avg_kd: (acc.kd_count > 0).then_some(acc.kd_sum / acc.kd_count as f64),
            })
            .collect();
        maps.sort_by(|a, b| {
            (b.games >= 3)
                .cmp(&(a.games >= 3))
                .then_with(|| {
                    let awr = a.wins as f64 / a.games.max(1) as f64;
                    let bwr = b.wins as f64 / b.games.max(1) as f64;
                    bwr.total_cmp(&awr)
                })
                .then_with(|| b.games.cmp(&a.games))
                .then_with(|| a.map_id.cmp(&b.map_id))
        });

        let mut agents: Vec<AgentInsight> = agent_acc
            .into_iter()
            .map(|(agent_id, acc)| AgentInsight {
                agent_id,
                games: acc.games,
                wins: acc.wins,
                losses: acc.losses,
                avg_kills: (acc.kills_count > 0).then_some(acc.kills_sum / acc.kills_count as f64),
                avg_deaths: (acc.deaths_count > 0)
                    .then_some(acc.deaths_sum / acc.deaths_count as f64),
                avg_assists: (acc.assists_count > 0)
                    .then_some(acc.assists_sum / acc.assists_count as f64),
                avg_kd: (acc.kd_count > 0).then_some(acc.kd_sum / acc.kd_count as f64),
            })
            .collect();
        agents.sort_by(|a, b| {
            (b.games >= 3)
                .cmp(&(a.games >= 3))
                .then_with(|| b.games.cmp(&a.games))
                .then_with(|| {
                    let awr = a.wins as f64 / a.games.max(1) as f64;
                    let bwr = b.wins as f64 / b.games.max(1) as f64;
                    bwr.total_cmp(&awr)
                })
                .then_with(|| a.agent_id.cmp(&b.agent_id))
        });

        // 3. Teammates ("Played together") — privacy projected BEFORE grouping.
        // Keep the self lookup outside the teammate loop. SQLite preserves CROSS JOIN order.
        let mut mate_stmt = self.conn.prepare(&format!(
            "SELECT
                rmp.player_puuid,
                rmp.riot_id,
                rmp.incognito,
                m.outcome,
                m.started_at,
                m.self_kills,
                m.self_deaths,
                (rmp.party_id != '' AND rmp.party_id = coalesce(rs.party_id,'')),
                m.self_party_size
             FROM recorded_matches m
             LEFT JOIN recorded_match_players rs
               ON rs.match_id = m.match_id AND rs.self_puuid = m.self_puuid AND rs.is_self = 1
             CROSS JOIN recorded_match_players rmp
               ON rmp.match_id = m.match_id AND rmp.self_puuid = m.self_puuid
             WHERE {eligible_where}
               AND rmp.is_ally = 1 AND rmp.is_self = 0 AND rmp.role = 'Player'
               AND rmp.player_puuid != '' AND rmp.team = m.self_team"
        ))?;

        struct MateAcc {
            latest_ts: i64,
            display_name: String,
            any_masked_or_unknown: bool,
            games: usize,
            wins: usize,
            losses: usize,
            duo_games: usize,
            party_games: usize,
            kd_sum: f64,
            kd_count: usize,
        }
        let mut by_puuid: HashMap<String, MateAcc> = HashMap::new();
        {
            let mut rows = mate_stmt.query(params_from_iter(compiled.params.iter()))?;
            while let Some(r) = rows.next()? {
                let puuid = r.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
                let riot_id = r.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
                let incognito: Option<i32> = r.get(2)?;
                let outcome = r.get_ref(3)?.as_str().map_err(rusqlite::Error::from)?;
                let started_at: i64 = r.get(4)?;
                let sk: Option<i64> = r.get(5)?;
                let sd: Option<i64> = r.get(6)?;
                let same_party: bool = r.get(7)?;
                let party_sz: Option<i64> = r.get(8)?;

                let masked_now = riot_id.trim().is_empty() || incognito != Some(0);
                let entry = if let Some(existing) = by_puuid.get_mut(puuid) {
                    existing
                } else {
                    by_puuid.entry(puuid.to_owned()).or_insert_with(|| MateAcc {
                        latest_ts: i64::MIN,
                        display_name: String::new(),
                        any_masked_or_unknown: false,
                        games: 0,
                        wins: 0,
                        losses: 0,
                        duo_games: 0,
                        party_games: 0,
                        kd_sum: 0.0,
                        kd_count: 0,
                    })
                };
                if masked_now {
                    entry.any_masked_or_unknown = true;
                }
                if !riot_id.trim().is_empty() && started_at >= entry.latest_ts {
                    entry.latest_ts = started_at;
                    entry.display_name.clear();
                    entry.display_name.push_str(riot_id);
                }
                entry.games += 1;
                if outcome == "Win" {
                    entry.wins += 1;
                } else if outcome == "Loss" {
                    entry.losses += 1;
                }
                if let (Some(k), Some(d)) = (sk, sd) {
                    entry.kd_sum += k as f64 / d.max(1) as f64;
                    entry.kd_count += 1;
                }
                if same_party {
                    if party_sz == Some(2) {
                        entry.duo_games += 1;
                    } else if party_sz.is_some_and(|sz| sz > 2) {
                        entry.party_games += 1;
                    }
                }
            }
        }

        let mut teammates: Vec<TeammateInsight> = by_puuid
            .into_iter()
            .filter_map(|(puuid, acc)| {
                if acc.display_name.is_empty() {
                    return None;
                }
                if streamer_mode && acc.any_masked_or_unknown {
                    return None;
                }
                Some(TeammateInsight {
                    puuid,
                    display_name: acc.display_name,
                    games: acc.games,
                    wins: acc.wins,
                    losses: acc.losses,
                    duo_games: acc.duo_games,
                    party_games: acc.party_games,
                    avg_kd: (acc.kd_count > 0).then_some(acc.kd_sum / acc.kd_count as f64),
                })
            })
            .collect();
        teammates.sort_by(|a, b| {
            let a_big = a.games >= 3;
            let b_big = b.games >= 3;
            b_big
                .cmp(&a_big)
                .then_with(|| b.games.cmp(&a.games))
                .then_with(|| {
                    let awr = a.wins as f64 / a.games.max(1) as f64;
                    let bwr = b.wins as f64 / b.games.max(1) as f64;
                    bwr.total_cmp(&awr)
                })
                .then_with(|| a.display_name.cmp(&b.display_name))
                .then_with(|| a.puuid.cmp(&b.puuid))
        });

        Ok(HistoryInsights {
            decided_games,
            maps,
            agents,
            teammates,
        })
    }

    /// Facets use the entire database, including matches outside the recent roster cache.
    pub fn history_domains(&self) -> Result<crate::filter::HistoryDomains> {
        let mut domains = crate::filter::HistoryDomains::default();
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT trim(server_label), self_riot_id, map_id, queue_id FROM recorded_matches"
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            domains.servers.insert(row.get(0)?);
            domains.accounts.insert(row.get(1)?);
            domains.maps.insert(row.get(2)?);
            domains.queues.insert(row.get(3)?);
        }
        domains.servers.remove("");
        Ok(domains)
    }

    pub fn list_recorded_matches(&self, limit: usize) -> Result<Vec<RecordedMatch>> {
        let sql = format!(
            "SELECT {RECORDED_MATCH_SELECT_COLS}
             FROM recorded_matches m
             ORDER BY m.started_at DESC, m.match_id ASC, m.self_puuid ASC
             LIMIT ?1"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![limit as i64], map_recorded_match_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        self.fill_missing_roster_names(&mut out)?;
        Ok(out)
    }

    /// Return all recorded matches (up to `limit`) in which `puuid` appeared as another player.
    pub fn list_player_encounters(&self, puuid: &str, limit: usize) -> Result<Vec<RecordedMatch>> {
        let key = puuid.trim().to_ascii_lowercase();
        if key.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT {RECORDED_MATCH_SELECT_COLS}
             FROM recorded_matches m
             WHERE EXISTS (
                 SELECT 1 FROM recorded_match_players rmp
                 WHERE rmp.match_id = m.match_id
                   AND rmp.self_puuid = m.self_puuid
                   AND rmp.is_self = 0
                   AND rmp.player_puuid = ?1
             )
             ORDER BY m.started_at DESC, m.match_id ASC, m.self_puuid ASC
             LIMIT ?2"
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![key, limit as i64], map_recorded_match_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        self.fill_missing_roster_names(&mut out)?;
        Ok(out)
    }

    /// Persist a batch of chat messages (Team, All, Pre-Game, Party, Whisper) idempotently.
    pub fn upsert_chat_messages(&mut self, msgs: &[ChatMessageRecord]) -> Result<usize> {
        if msgs.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let mut inserted = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO chat_messages (
                    id, cid, channel, self_puuid, match_id, sender_puuid,
                    sender_game_name, sender_game_tag, sender_riot_id, body,
                    sent_at_ms, is_self, sender_incognito
                )
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                ON CONFLICT(id, cid) DO UPDATE SET
                    match_id         = COALESCE(excluded.match_id, chat_messages.match_id),
                    sender_game_name = CASE WHEN excluded.sender_game_name != '' THEN excluded.sender_game_name ELSE chat_messages.sender_game_name END,
                    sender_game_tag  = CASE WHEN excluded.sender_game_tag != '' THEN excluded.sender_game_tag ELSE chat_messages.sender_game_tag END,
                    sender_riot_id   = CASE WHEN excluded.sender_riot_id != '' THEN excluded.sender_riot_id ELSE chat_messages.sender_riot_id END,
                    sender_incognito = COALESCE(excluded.sender_incognito, chat_messages.sender_incognito)
                WHERE (excluded.match_id IS NOT NULL AND chat_messages.match_id IS NULL)
                   OR (excluded.sender_riot_id != '' AND chat_messages.sender_riot_id = '')
                   OR (excluded.sender_incognito IS NOT NULL AND chat_messages.sender_incognito IS NULL)",
            )?;
            for m in msgs {
                if m.body.trim().is_empty() || m.cid.trim().is_empty() {
                    continue;
                }
                let id = if m.id.trim().is_empty() {
                    format!(
                        "gen-{}-{}-{}",
                        m.sent_at_ms,
                        m.sender_puuid.to_ascii_lowercase(),
                        m.body.len()
                    )
                } else {
                    m.id.clone()
                };
                let riot_id = m.sender_riot_id();
                let changed = stmt.execute(params![
                    id,
                    m.cid,
                    m.channel.as_str(),
                    m.self_puuid.to_ascii_lowercase(),
                    m.match_id.as_deref(),
                    m.sender_puuid.to_ascii_lowercase(),
                    m.sender_game_name,
                    m.sender_game_tag,
                    riot_id,
                    m.body,
                    m.sent_at_ms,
                    i32::from(m.is_self),
                    m.sender_incognito.map(i32::from),
                ])?;
                inserted += changed;
            }
        }
        tx.commit()?;
        Ok(inserted)
    }

    /// Total number of archived chat messages in SQLite.
    pub fn chat_message_count(&self) -> Result<usize> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM chat_messages", [], |r| r.get(0))?;
        Ok(count.max(0) as usize)
    }

    /// Delete all synthetic dev-mock rows matching `prefix` while leaving real Riot data intact.
    pub fn clear_dev_mock_rows(&mut self, prefix: &str) -> Result<usize> {
        let like = format!("{prefix}%");
        let tx = self.conn.transaction()?;
        let mut removed = 0usize;
        removed += tx.execute("DELETE FROM chat_messages WHERE id LIKE ?1", params![like])?;
        removed += tx.execute(
            "DELETE FROM recorded_matches WHERE match_id LIKE ?1",
            params![like],
        )?;
        removed += tx.execute("DELETE FROM dodge_list WHERE puuid LIKE ?1", params![like])?;
        removed += tx.execute("DELETE FROM players WHERE puuid LIKE ?1", params![like])?;
        tx.commit()?;
        Ok(removed)
    }

    /// Query archived chat messages with FTS5 full-text search, channel/sender/date/match filters,
    /// and strict Streamer Mode privacy enforcement.
    pub fn query_chat_messages(
        &self,
        query: &ChatSearchQuery,
        streamer_mode: bool,
    ) -> Result<(usize, Vec<ChatMessageRecord>)> {
        let mut clauses: Vec<String> = Vec::new();
        let mut params: Vec<rusqlite::types::Value> = Vec::new();

        let bind =
            |params: &mut Vec<rusqlite::types::Value>, v: rusqlite::types::Value| -> String {
                params.push(v);
                format!("?{}", params.len())
            };

        let fts_q = sanitize_fts5_query(&query.text);
        let use_fts = !fts_q.is_empty();
        if use_fts {
            let p = bind(&mut params, rusqlite::types::Value::Text(fts_q));
            if streamer_mode {
                // Under Streamer Mode, only match message bodies on FTS5 for incognito senders,
                // never allowing sender_riot_id to leak a hidden identity.
                clauses.push(format!(
                    "c.rowid IN (SELECT rowid FROM chat_messages_fts WHERE chat_messages_fts MATCH {p}) \
                     AND (c.is_self = 1 OR COALESCE(c.sender_incognito, 0) = 0 \
                          OR c.rowid IN (SELECT rowid FROM chat_messages_fts WHERE body MATCH {p}))"
                ));
            } else {
                clauses.push(format!(
                    "c.rowid IN (SELECT rowid FROM chat_messages_fts WHERE chat_messages_fts MATCH {p})"
                ));
            }
        }

        if !query.channels.is_empty() {
            let phs: Vec<String> = query
                .channels
                .iter()
                .map(|ch| {
                    bind(
                        &mut params,
                        rusqlite::types::Value::Text(ch.as_str().to_string()),
                    )
                })
                .collect();
            clauses.push(format!("c.channel IN ({})", phs.join(", ")));
        }
        if !query.excluded_channels.is_empty() {
            let phs: Vec<String> = query
                .excluded_channels
                .iter()
                .map(|ch| {
                    bind(
                        &mut params,
                        rusqlite::types::Value::Text(ch.as_str().to_string()),
                    )
                })
                .collect();
            clauses.push(format!("c.channel NOT IN ({})", phs.join(", ")));
        }
        if query.only_self {
            clauses.push("c.is_self = 1".to_string());
        }
        if let Some(mid) = query.match_id.as_deref().filter(|s| !s.trim().is_empty()) {
            let p = bind(
                &mut params,
                rusqlite::types::Value::Text(mid.trim().to_string()),
            );
            clauses.push(format!("c.match_id = {p}"));
        }
        if let Some(after) = query.after_ms {
            let p = bind(&mut params, rusqlite::types::Value::Integer(after));
            clauses.push(format!("c.sent_at_ms >= {p}"));
        }
        if let Some(before) = query.before_ms {
            let p = bind(&mut params, rusqlite::types::Value::Integer(before));
            clauses.push(format!("c.sent_at_ms <= {p}"));
        }
        if let Some(sender) = query.sender.as_deref().filter(|s| !s.trim().is_empty()) {
            let pat = format!(
                "%{}%",
                sender
                    .trim()
                    .to_ascii_lowercase()
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            let p = bind(&mut params, rusqlite::types::Value::Text(pat));
            let privacy = if streamer_mode {
                "AND (c.is_self = 1 OR COALESCE(c.sender_incognito, 0) = 0)"
            } else {
                ""
            };
            clauses.push(format!(
                "(lower(c.sender_riot_id) LIKE {p} ESCAPE '\\' OR lower(c.sender_puuid) LIKE {p} ESCAPE '\\') {privacy}"
            ));
        }

        let where_sql = if clauses.is_empty() {
            "1=1".to_string()
        } else {
            clauses.join(" AND ")
        };

        let count_sql = format!("SELECT COUNT(*) FROM chat_messages c WHERE {where_sql}");
        let total: i64 = self
            .conn
            .query_row(&count_sql, params_from_iter(params.iter()), |r| r.get(0))?;

        let limit_idx = params.len() + 1;
        let offset_idx = params.len() + 2;
        let order_by = match (query.sort, use_fts) {
            (ChatSort::Oldest, _) => "c.sent_at_ms ASC, c.id ASC",
            _ => "c.sent_at_ms DESC, c.id DESC",
        };
        let rows_sql = format!(
            "SELECT c.id, c.cid, c.channel, c.self_puuid, c.match_id, c.sender_puuid,
                    c.sender_game_name, c.sender_game_tag, c.body, c.sent_at_ms,
                    c.is_self, c.sender_incognito
             FROM chat_messages c
             WHERE {where_sql}
             ORDER BY {order_by}
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
        );
        params.push(rusqlite::types::Value::Integer(query.limit.max(1) as i64));
        params.push(rusqlite::types::Value::Integer(query.offset as i64));

        let mut stmt = self.conn.prepare(&rows_sql)?;
        let rows = stmt.query_map(params_from_iter(params.iter()), |r| {
            let ch_s: String = r.get(2)?;
            Ok(ChatMessageRecord {
                id: r.get(0)?,
                cid: r.get(1)?,
                channel: ChatChannel::from_db(&ch_s),
                self_puuid: r.get(3)?,
                match_id: r.get(4)?,
                sender_puuid: r.get(5)?,
                sender_game_name: r.get(6)?,
                sender_game_tag: r.get(7)?,
                body: r.get(8)?,
                sent_at_ms: r.get(9)?,
                is_self: r.get::<_, i32>(10)? != 0,
                sender_incognito: r.get::<_, Option<i32>>(11)?.map(|v| v != 0),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok((total.max(0) as usize, out))
    }

    // The UI's recent player directory is capped. Resolve older entries in one local query
    // without replacing the name captured at match time or changing privacy flags.
    pub(crate) fn fill_missing_roster_names(&self, matches: &mut [RecordedMatch]) -> Result<()> {
        let mut missing = HashMap::<String, Vec<&mut RecordedMatchPlayer>>::new();
        for player in matches.iter_mut().flat_map(|m| &mut m.players) {
            if !player.puuid.is_empty()
                && player
                    .riot_id
                    .as_deref()
                    .is_none_or(|id| id.trim().is_empty())
            {
                missing
                    .entry(player.puuid.to_ascii_lowercase())
                    .or_default()
                    .push(player);
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        let keys = serde_json::to_string(&missing.keys().collect::<Vec<_>>())?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT puuid, game_name, tag_line FROM players
             WHERE puuid IN (SELECT value FROM json_each(?1))
             UNION ALL SELECT puuid, game_name, tag_line FROM players
             WHERE puuid != lower(puuid) AND lower(puuid) IN (SELECT value FROM json_each(?1))",
        )?;
        let mut rows = stmt.query([keys])?;
        while let Some(row) = rows.next()? {
            let puuid: String = row.get(0)?;
            let name: String = row.get(1)?;
            let tag: String = row.get(2)?;
            if name.trim().is_empty() {
                continue;
            }
            let id = if tag.is_empty() {
                name
            } else {
                format!("{name}#{tag}")
            };
            if let Some(players) = missing.remove(&puuid.to_ascii_lowercase()) {
                for player in players {
                    player.riot_id = Some(id.clone());
                }
            }
        }
        Ok(())
    }
}

/// A single player observation for [`Storage::observe_players`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerObservation<'a> {
    pub puuid: &'a str,
    pub game_name: &'a str,
    pub tag_line: &'a str,
    /// None means this observation only carries a name.
    pub incognito: Option<bool>,
    pub seen_at: i64,
}

// Conditional `WHERE` clauses keep repeated observations from rewriting unchanged rows/pages.
const UPSERT_PLAYER_SQL: &str = "
    INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
    VALUES (?1, ?2, ?3, COALESCE(?4, 0), ?5)
    ON CONFLICT(puuid) DO UPDATE SET
        game_name = CASE WHEN excluded.game_name != '' THEN excluded.game_name ELSE players.game_name END,
        tag_line  = CASE WHEN excluded.tag_line  != '' THEN excluded.tag_line  ELSE players.tag_line  END,
        last_incognito = COALESCE(?4, players.last_incognito),
        last_seen_at   = MAX(players.last_seen_at, excluded.last_seen_at)
    WHERE excluded.last_seen_at >= players.last_seen_at
      AND ((excluded.game_name != '' AND players.game_name != excluded.game_name)
       OR (excluded.tag_line  != '' AND players.tag_line  != excluded.tag_line)
       OR players.last_incognito != ?4
       OR excluded.last_seen_at > players.last_seen_at)
";

const UPSERT_ALIAS_SQL: &str = "
    INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at)
    VALUES (?1, ?2, ?3, ?4, ?4)
    ON CONFLICT(puuid, game_name, tag_line) DO UPDATE SET
        last_seen_at = MAX(riot_id_history.last_seen_at, excluded.last_seen_at)
    WHERE excluded.last_seen_at > riot_id_history.last_seen_at
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_history_tracks_previous_aliases_by_puuid() {
        let mut db = Storage::open_in_memory().unwrap();
        let puuid = "11111111-1111-1111-1111-111111111111";

        db.observe_player(puuid, "OldName", "EUW", false, 1_000, true)
            .unwrap();
        db.observe_player(puuid, "NewName", "EUW", false, 2_000, true)
            .unwrap();

        let rec = db.get_player_record(puuid).unwrap().unwrap();
        assert_eq!(rec.riot_id(), "NewName#EUW");
        assert_eq!(rec.previous_aliases.len(), 1);
        assert_eq!(rec.previous_aliases[0].riot_id(), "OldName#EUW");
        assert_eq!(rec.previous_aliases[0].last_seen_at, 1_000);
    }

    #[test]
    fn dodge_list_crud_and_undo_snapshot() {
        let mut db = Storage::open_in_memory().unwrap();
        let puuid = "22222222-2222-2222-2222-222222222222";
        db.observe_player(puuid, "Finn", "ONE", false, 1_000, true)
            .unwrap();

        let entry = db.set_dodge(puuid, "AFK twice", 1_500).unwrap();
        assert_eq!(entry.note, "AFK twice");

        let dodged = db.list_dodged_players().unwrap();
        assert_eq!(dodged.len(), 1);
        assert_eq!(dodged[0].puuid, puuid);

        let removed = db.remove_dodge(puuid).unwrap().unwrap();
        assert_eq!(removed.note, "AFK twice");
        assert!(db.list_dodged_players().unwrap().is_empty());
    }

    #[test]
    fn zstd_match_cache_and_settings_roundtrip() {
        let db = Storage::open_in_memory().unwrap();
        let payload = br#"{"matchInfo":{"matchId":"m-123","isCompleted":true}}"#;
        db.put_match_payload("m-123", "competitive", 5000, payload, 5001)
            .unwrap();
        let restored = db.get_match_payload("m-123").unwrap().unwrap();
        assert_eq!(restored, payload);

        let payload2 = br#"{"matchInfo":{"matchId":"m-456","isCompleted":true}}"#;
        db.put_match_payload("m-456", "competitive", 5100, payload2, 5101)
            .unwrap();
        let batch = db
            .get_match_payloads_batch(&["m-123", "m-missing", "m-456"])
            .unwrap();
        assert_eq!(batch.len(), 2);
        assert_eq!(
            batch.get("m-123").map(Vec::as_slice),
            Some(payload.as_slice())
        );
        assert_eq!(
            batch.get("m-456").map(Vec::as_slice),
            Some(payload2.as_slice())
        );

        let mut settings = AppSettings::default();
        assert!(settings.streamer_mode);
        settings.dodge_list_enabled = false;
        settings.friends_enabled = false;
        db.save_settings(&settings).unwrap();
        assert_eq!(db.load_settings().unwrap(), settings);
        let before_save = db.conn.total_changes();
        db.save_settings(&settings).unwrap();
        assert_eq!(db.conn.total_changes(), before_save);
    }

    fn sample_match() -> RecordedMatch {
        RecordedMatch {
            match_id: "match-1".into(),
            self_puuid: "SELF-PUUID".into(),
            self_riot_id: "Nova#EUW".into(),
            map_id: "Ascent".into(),
            queue_id: "competitive".into(),
            server_label: "Frankfurt".into(),
            is_ffa: false,
            self_team: TeamSide::Red,
            self_agent_id: "sova".into(),
            outcome: MatchOutcome::Unknown,
            ally_rounds: None,
            enemy_rounds: None,
            self_kills: None,
            self_deaths: None,
            self_assists: None,
            self_rr_delta: None,
            started_at: 1_766_900_000,
            finalized: false,
            players: Vec::new(),
            ..Default::default()
        }
    }

    fn sample_roster_player(puuid: &str, riot_id: Option<&str>) -> RecordedMatchPlayer {
        RecordedMatchPlayer {
            puuid: puuid.into(),
            riot_id: riot_id.map(str::to_string),
            incognito: Some(true),
            hide_account_level: Some(true),
            account_level: None,
            team: TeamSide::Red,
            role: crate::models::ParticipantRole::Player,
            is_self: false,
            character_id: "omen".into(),
            recorded_tier: None,
            recorded_rr: None,
            kills: None,
            deaths: None,
            assists: None,
            party_id: None,
        }
    }

    #[test]
    fn history_recovers_older_names_after_reopen_without_replacing_recorded_ids() {
        let path = std::env::temp_dir().join(format!(
            "orb-history-{}-{}.db",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let mut db = Storage::open(&path).unwrap();
        let mut rec = sample_match();
        let mut player = RecordedMatchPlayer {
            puuid: "Older-ID".into(),
            riot_id: None,
            incognito: Some(true),
            hide_account_level: Some(true),
            account_level: None,
            team: TeamSide::Red,
            role: crate::models::ParticipantRole::Player,
            is_self: false,
            character_id: "omen".into(),
            recorded_tier: None,
            recorded_rr: None,
            kills: None,
            deaths: None,
            assists: None,
            party_id: None,
        };
        rec.players.push(player.clone());
        db.upsert_recorded_match(&rec).unwrap();
        rec.match_id = "match-2".into();
        player.riot_id = Some("Original#EU".into());
        rec.players = vec![player];
        db.upsert_recorded_match(&rec).unwrap();
        db.observe_player("older-id", "Current", "EU", false, 1, true)
            .unwrap();
        db.conn
            .execute_batch(
                "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<500)
             INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
             SELECT 'recent-' || i, 'Recent', 'EU', 0, 2 FROM n;",
            )
            .unwrap();
        drop(db);

        let db = Storage::open(&path).unwrap();
        let history = db.list_recorded_matches(2).unwrap();
        assert_eq!(history[0].players[0].riot_id.as_deref(), Some("Current#EU"));
        assert_eq!(history[0].players[0].incognito, Some(true));
        assert_eq!(
            history[1].players[0].riot_id.as_deref(),
            Some("Original#EU")
        );
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn recorded_matches_upsert_and_finalize_roundtrip() {
        let mut db = Storage::open_in_memory().unwrap();
        let mut rec = sample_match();
        db.upsert_recorded_match(&rec).unwrap();
        rec.outcome = MatchOutcome::Win;
        rec.ally_rounds = Some(13);
        rec.enemy_rounds = Some(9);
        rec.self_kills = Some(18);
        rec.self_deaths = Some(12);
        rec.self_assists = Some(7);
        rec.finalized = true;
        db.upsert_recorded_match(&rec).unwrap();

        let list = db.list_recorded_matches(20).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].outcome, MatchOutcome::Win);
        assert_eq!(list[0].ally_rounds, Some(13));
        assert!(list[0].finalized);
    }

    #[test]
    fn list_all_players_batches_previous_aliases_and_preserves_order() {
        let mut db = Storage::open_in_memory().unwrap();
        db.observe_player("p-1", "AlphaOne", "NA1", false, 1_000, true)
            .unwrap();
        db.observe_player("p-1", "AlphaTwo", "NA1", false, 2_000, true)
            .unwrap();
        db.observe_player("p-1", "AlphaCur", "NA1", false, 3_000, true)
            .unwrap();
        db.observe_player("p-2", "SoloName", "EUW", false, 2_500, true)
            .unwrap();

        let players = db.list_all_players(10).unwrap();
        assert_eq!(players.len(), 2);
        assert_eq!(players[0].puuid, "p-1");
        assert_eq!(players[0].riot_id(), "AlphaCur#NA1");
        assert_eq!(players[0].previous_aliases.len(), 2);
        assert_eq!(players[0].previous_aliases[0].riot_id(), "AlphaTwo#NA1");
        assert_eq!(players[0].previous_aliases[1].riot_id(), "AlphaOne#NA1");

        assert_eq!(players[1].puuid, "p-2");
        assert_eq!(players[1].riot_id(), "SoloName#EUW");
        assert!(players[1].previous_aliases.is_empty());

        db.shrink_memory();
    }

    #[test]
    fn observe_player_merges_without_redundant_writes_and_tracks_aliases() {
        let mut db = Storage::open_in_memory().unwrap();
        let init_changes = db.conn.total_changes();
        let puuid = "ABCDEF00-1111-4111-8111-111111111111";
        db.observe_player(puuid, "OldName", "EUW", false, 1_000, true)
            .unwrap();
        assert_eq!(db.conn.total_changes() - init_changes, 2);
        let before = db.conn.total_changes();

        // Empty names, an older timestamp and the same incognito flag leave the row untouched.
        db.observe_player(puuid, "", "", false, 500, true).unwrap();
        db.observe_player(puuid, "OldName", "EUW", false, 500, true)
            .unwrap();
        assert_eq!(db.conn.total_changes(), before);

        db.observe_player(puuid, "", "", true, 1_000, true).unwrap();
        assert_eq!(db.conn.total_changes(), before + 1);

        db.observe_player(puuid, "NewName", "EUW", true, 2_000, true)
            .unwrap();
        assert_eq!(db.conn.total_changes(), before + 3);
        let after_rename = db.conn.total_changes();
        db.observe_player(puuid, "NewName", "EUW", true, 2_000, true)
            .unwrap();
        assert_eq!(db.conn.total_changes(), after_rename);

        let rec = db
            .get_player_record(&puuid.to_ascii_lowercase())
            .unwrap()
            .unwrap();
        assert_eq!(rec.puuid, puuid.to_ascii_lowercase());
        assert_eq!(rec.riot_id(), "NewName#EUW");
        assert!(rec.last_incognito);
        assert_eq!(rec.last_seen_at, 2_000);
        assert_eq!(rec.previous_aliases.len(), 1);
        assert_eq!(rec.previous_aliases[0].riot_id(), "OldName#EUW");
        assert_eq!(rec.previous_aliases[0].first_seen_at, 1_000);
        assert_eq!(rec.previous_aliases[0].last_seen_at, 1_000);

        db.observe_player(puuid, "NewName", "EUW", true, 3_000, true)
            .unwrap();
        let (first, last): (i64, i64) = db
            .conn
            .query_row(
                "SELECT first_seen_at, last_seen_at FROM riot_id_history
                 WHERE puuid = ?1 AND game_name = 'NewName' AND tag_line = 'EUW'",
                params![puuid.to_ascii_lowercase()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(first, 2_000);
        assert_eq!(last, 3_000);

        db.observe_player("other-puuid", "Hidden", "NA1", false, 4_000, false)
            .unwrap();
        let history_rows: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM riot_id_history WHERE puuid = 'other-puuid'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(history_rows, 0);
        let other = db.get_player_record("OTHER-PUUID").unwrap().unwrap();
        assert_eq!(other.riot_id(), "Hidden#NA1");
        assert!(other.previous_aliases.is_empty());
    }

    #[test]
    fn observe_players_batch_matches_sequential_calls() {
        let mut batched = Storage::open_in_memory().unwrap();
        let mut sequential = Storage::open_in_memory().unwrap();
        let observations = [
            PlayerObservation {
                puuid: "P-BATCH",
                game_name: "OldName",
                tag_line: "EUW",
                incognito: Some(false),
                seen_at: 1_000,
            },
            PlayerObservation {
                puuid: "p-second",
                game_name: "Solo",
                tag_line: "NA1",
                incognito: Some(true),
                seen_at: 900,
            },
            PlayerObservation {
                puuid: "p-batch",
                game_name: "NewName",
                tag_line: "EUW",
                incognito: Some(false),
                seen_at: 2_000,
            },
            PlayerObservation {
                puuid: "p-batch",
                game_name: "",
                tag_line: "",
                incognito: Some(false),
                seen_at: 1_500,
            },
        ];
        batched.observe_players(&observations, true).unwrap();
        for obs in observations {
            sequential
                .observe_player(
                    obs.puuid,
                    obs.game_name,
                    obs.tag_line,
                    obs.incognito.unwrap(),
                    obs.seen_at,
                    true,
                )
                .unwrap();
        }
        for id in ["p-batch", "P-BATCH", "p-second", "missing"] {
            assert_eq!(
                batched.get_player_record(id).unwrap(),
                sequential.get_player_record(id).unwrap()
            );
        }
        assert_eq!(
            batched.list_all_players(10).unwrap(),
            sequential.list_all_players(10).unwrap()
        );

        let before = batched.conn.total_changes();
        batched.observe_players(&[], true).unwrap();
        assert_eq!(batched.conn.total_changes(), before);

        let mut no_track = Storage::open_in_memory().unwrap();
        no_track.observe_players(&observations[..1], false).unwrap();
        assert!(
            no_track
                .get_player_record("p-batch")
                .unwrap()
                .unwrap()
                .previous_aliases
                .is_empty()
        );
        let history_rows: i64 = no_track
            .conn
            .query_row("SELECT COUNT(*) FROM riot_id_history", [], |row| row.get(0))
            .unwrap();
        assert_eq!(history_rows, 0);
    }

    #[test]
    fn mixed_case_writes_reuse_new_and_legacy_players() {
        let mut db = Storage::open_in_memory().unwrap();
        db.conn
            .execute_batch("INSERT INTO players VALUES ('Old-ID','Old','EU',1,1)")
            .unwrap();
        for id in ["Old-ID", "New-ID"] {
            db.set_dodge(id, "note", 2).unwrap();
            db.observe_player(&id.to_lowercase(), "Current", "EU", true, 3, true)
                .unwrap();
            assert_eq!(
                db.get_dodge(&id.to_uppercase()).unwrap().unwrap().note,
                "note"
            );
            assert_eq!(
                db.get_player_record(id).unwrap().unwrap().game_name,
                "Current"
            );
            assert!(db.remove_dodge(&id.to_lowercase()).unwrap().is_some());
        }
        assert_eq!(db.list_all_players(10).unwrap().len(), 2);
    }

    #[test]
    fn dodge_upsert_update_and_delete_returning_preserve_created_at() {
        let mut db = Storage::open_in_memory().unwrap();
        let puuid = "p-dodge";
        let created = db.set_dodge(puuid, "First note", 1_500).unwrap();
        assert_eq!(created.created_at, 1_500);
        assert_eq!(created.updated_at, 1_500);
        assert_eq!(db.get_player_record(puuid).unwrap().unwrap().game_name, "");

        let updated = db.set_dodge(puuid, "Second note", 1_800).unwrap();
        assert_eq!(updated.created_at, 1_500);
        assert_eq!(updated.updated_at, 1_800);
        assert_eq!(updated.note, "Second note");
        assert_eq!(db.get_dodge(puuid).unwrap(), Some(updated.clone()));

        let removed = db.remove_dodge(puuid).unwrap().unwrap();
        assert_eq!(removed, updated);
        assert_eq!(db.remove_dodge(puuid).unwrap(), None);
        assert_eq!(db.get_dodge(puuid).unwrap(), None);
        assert!(db.get_player_record(puuid).unwrap().is_some());
    }

    #[test]
    fn get_player_record_finds_mixed_case_puuid_and_orders_aliases() {
        let db = Storage::open_in_memory().unwrap();
        db.conn
            .execute_batch(
                "
                INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
                VALUES ('MIXED-PUUID', 'Current', 'EU', 1, 5000);
                INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at) VALUES
                    ('MIXED-PUUID', 'Older', 'EU', 1000, 1200),
                    ('MIXED-PUUID', 'Recent', 'NA', 2000, 3000),
                    ('MIXED-PUUID', 'Current', 'EU', 4000, 5000);
                INSERT INTO dodge_list (puuid, reason, note, created_at, updated_at)
                VALUES ('MIXED-PUUID', '', 'Legacy note', 600, 700);
                ",
            )
            .unwrap();
        for lookup in ["mixed-puuid", "MIXED-PUUID", "Mixed-Puuid"] {
            let rec = db.get_player_record(lookup).unwrap().unwrap();
            assert_eq!(rec.puuid, "MIXED-PUUID");
            assert_eq!(rec.riot_id(), "Current#EU");
            assert!(rec.last_incognito);
            assert_eq!(rec.previous_aliases.len(), 2);
            assert_eq!(rec.previous_aliases[0].riot_id(), "Recent#NA");
            assert_eq!(rec.previous_aliases[1].riot_id(), "Older#EU");
            let dodge = rec.dodge.unwrap();
            assert_eq!(dodge.puuid, "MIXED-PUUID");
            assert_eq!(dodge.note, "Legacy note");
            assert_eq!(dodge.created_at, 600);
            assert_eq!(dodge.updated_at, 700);
        }
    }

    #[test]
    fn match_cache_keeps_first_payload_and_batch_handles_empty_and_duplicates() {
        let db = Storage::open_in_memory().unwrap();
        let first = br#"{"matchInfo":{"matchId":"m-immutable"}}"#;
        let second = br#"{"matchInfo":{"matchId":"m-replacement","different":true}}"#;
        db.put_match_payload("m-immutable", "competitive", 100, first, 101)
            .unwrap();
        let before = db.conn.total_changes();
        db.put_match_payload("m-immutable", "unrated", 200, second, 201)
            .unwrap();
        assert_eq!(db.conn.total_changes(), before);
        assert_eq!(
            db.get_match_payload("m-immutable").unwrap().as_deref(),
            Some(first.as_slice())
        );
        assert!(
            db.get_match_payloads_compressed_batch(&[])
                .unwrap()
                .is_empty()
        );
        let batch = db
            .get_match_payloads_compressed_batch(&["m-immutable", "m-immutable", "missing"])
            .unwrap();
        assert_eq!(batch.len(), 1);
        assert!(batch.contains_key("m-immutable"));
        let (queue, started): (String, i64) = db
            .conn
            .query_row(
                "SELECT queue_id, started_at FROM match_cache WHERE match_id = 'm-immutable'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(queue, "competitive");
        assert_eq!(started, 100);
    }

    #[test]
    fn static_cache_roundtrip_and_repeat_put_noop() {
        let db = Storage::open_in_memory().unwrap();
        db.put_static_cache("catalog_v3", "manifest-1", "{\"a\":1}", 10)
            .unwrap();
        let before = db.conn.total_changes();
        db.put_static_cache("catalog_v3", "manifest-1", "{\"a\":1}", 10)
            .unwrap();
        assert_eq!(db.conn.total_changes(), before);
        assert_eq!(
            db.get_static_cache("catalog_v3").unwrap(),
            Some(("manifest-1".into(), "{\"a\":1}".into(), 10))
        );
        db.put_static_cache("catalog_v3", "manifest-2", "{\"a\":2}", 20)
            .unwrap();
        assert_eq!(
            db.get_static_cache("catalog_v3").unwrap(),
            Some(("manifest-2".into(), "{\"a\":2}".into(), 20))
        );
    }

    #[test]
    fn recorded_match_merge_and_redundant_upsert_preserve_fields() {
        let mut db = Storage::open_in_memory().unwrap();
        let mut rec = sample_match();
        rec.outcome = MatchOutcome::Win;
        rec.ally_rounds = Some(13);
        rec.enemy_rounds = Some(9);
        rec.self_kills = Some(18);
        rec.self_deaths = Some(12);
        rec.self_assists = Some(7);
        rec.finalized = true;
        rec.players = vec![sample_roster_player("P-ROSTER", Some("Captured#EU"))];
        db.upsert_recorded_match(&rec).unwrap();

        let before_identical = db.conn.total_changes();
        db.upsert_recorded_match(&rec).unwrap();
        assert_eq!(db.conn.total_changes(), before_identical);

        let mut degraded = rec.clone();
        degraded.self_riot_id.clear();
        degraded.map_id.clear();
        degraded.queue_id.clear();
        degraded.server_label.clear();
        degraded.self_team = TeamSide::Unknown;
        degraded.self_agent_id.clear();
        degraded.outcome = MatchOutcome::Unknown;
        degraded.ally_rounds = None;
        degraded.enemy_rounds = None;
        degraded.self_kills = None;
        degraded.self_deaths = None;
        degraded.self_assists = None;
        degraded.finalized = false;
        degraded.players[0].riot_id = None;
        degraded.started_at = 1;
        db.upsert_recorded_match(&degraded).unwrap();
        assert_eq!(db.conn.total_changes(), before_identical);

        let list = db.list_recorded_matches(10).unwrap();
        assert_eq!(list.len(), 1);
        let mut expected = rec.clone();
        expected.self_puuid = "self-puuid".into();
        assert_eq!(list[0], expected);
        assert_eq!(list[0].started_at, 1_766_900_000);

        let mut changed = rec.clone();
        changed.map_id = "Haven".into();
        db.upsert_recorded_match(&changed).unwrap();
        assert_eq!(db.conn.total_changes(), before_identical + 1);
        assert_eq!(db.list_recorded_matches(10).unwrap()[0].map_id, "Haven");
    }

    #[test]
    fn fill_missing_roster_names_matches_mixed_case_players_without_overriding_captured_ids() {
        let mut db = Storage::open_in_memory().unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
                 VALUES ('MIXED-ROSTER', 'Current', 'EU', 0, 10);",
            )
            .unwrap();
        let mut rec = sample_match();
        rec.players = vec![
            sample_roster_player("MIXED-ROSTER", None),
            sample_roster_player("mixed-roster", None),
            sample_roster_player("UNKNOWN-ROSTER", None),
            sample_roster_player("KEEP-ID", Some("Captured#EU")),
        ];
        db.upsert_recorded_match(&rec).unwrap();

        let list = db.list_recorded_matches(10).unwrap();
        assert_eq!(list.len(), 1);
        let players = &list[0].players;
        assert_eq!(players[0].riot_id.as_deref(), Some("Current#EU"));
        assert_eq!(players[0].incognito, Some(true));
        assert_eq!(players[0].hide_account_level, Some(true));
        assert_eq!(players[1].riot_id.as_deref(), Some("Current#EU"));
        assert_eq!(players[2].riot_id, None);
        assert_eq!(players[3].riot_id.as_deref(), Some("Captured#EU"));
    }

    #[test]
    fn account_upsert_skips_noop_writes_and_preserves_session_privacy() {
        let db = Storage::open_in_memory().unwrap();
        let puuid = "ACCOUNT-PUUID";
        db.upsert_account(
            puuid,
            "Main",
            "EUW",
            "eu",
            "eu1",
            Some(50),
            Some(15),
            Some(40),
            Some(18),
            None,
            1_000,
        )
        .unwrap();
        let before = db.conn.total_changes();
        db.upsert_account(
            puuid,
            "Main",
            "EUW",
            "eu",
            "eu1",
            Some(50),
            Some(15),
            Some(40),
            Some(18),
            None,
            1_000,
        )
        .unwrap();
        assert_eq!(db.conn.total_changes(), before);

        db.upsert_account(puuid, "", "", "", "", None, None, None, None, None, 1_000)
            .unwrap();
        assert_eq!(db.conn.total_changes(), before);

        let blob = b"dpapi-encrypted-secret";
        db.upsert_account(
            puuid,
            "",
            "",
            "",
            "",
            None,
            Some(15),
            None,
            None,
            Some(blob),
            1_000,
        )
        .unwrap();
        assert_eq!(db.conn.total_changes(), before + 1);
        let after_blob = db.conn.total_changes();
        assert_eq!(
            db.get_account_session_blob(puuid).unwrap().as_deref(),
            Some(blob.as_slice())
        );
        db.upsert_account(
            puuid,
            "",
            "",
            "",
            "",
            None,
            Some(15),
            None,
            None,
            Some(blob),
            1_000,
        )
        .unwrap();
        assert_eq!(db.conn.total_changes(), after_blob);

        let accounts = db.list_saved_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        let acct = &accounts[0];
        assert_eq!(acct.puuid, puuid);
        assert_eq!(acct.game_name, "Main");
        assert_eq!(acct.account_level, Some(50));
        assert_eq!(acct.current_tier, Some(15));
        assert_eq!(acct.current_rr, Some(40));
        assert_eq!(acct.peak_tier, Some(18));
        assert!(acct.has_session);
        assert_eq!(acct.session_saved_at, Some(1_000));
        assert_eq!(acct.rank_updated_at, Some(1_000));
        assert_eq!(acct.last_used_at, 1_000);

        db.upsert_account(
            puuid,
            "",
            "",
            "",
            "",
            None,
            Some(15),
            None,
            None,
            Some(blob),
            2_000,
        )
        .unwrap();
        assert_eq!(db.conn.total_changes(), after_blob + 1);
        let acct = &db.list_saved_accounts().unwrap()[0];
        assert_eq!(acct.session_saved_at, Some(2_000));
        assert_eq!(acct.rank_updated_at, Some(2_000));
        assert_eq!(acct.last_used_at, 2_000);

        db.delete_saved_account(puuid).unwrap();
        assert!(db.list_saved_accounts().unwrap().is_empty());
        assert_eq!(db.get_account_session_blob(puuid).unwrap(), None);
    }

    #[test]
    fn chat_archive_fts5_search_and_streamer_mode_masking() {
        let mut db = Storage::open_in_memory().unwrap();
        let records = vec![
            ChatMessageRecord {
                id: "m-1".into(),
                cid: "room-all@ares-coregame.eu1.pvp.net".into(),
                channel: ChatChannel::All,
                self_puuid: "p-self".into(),
                match_id: Some("match-100".into()),
                sender_puuid: "p-ash".into(),
                sender_game_name: "Ash".into(),
                sender_game_tag: "AIR".into(),
                body: "gg wp nice clutch on B site".into(),
                sent_at_ms: 1_700_000_100_000,
                is_self: false,
                sender_incognito: Some(false),
            },
            ChatMessageRecord {
                id: "m-2".into(),
                cid: "p-alex@eu1.pvp.net".into(),
                channel: ChatChannel::Whisper,
                self_puuid: "p-self".into(),
                match_id: None,
                sender_puuid: "p-alex".into(),
                sender_game_name: "Alex".into(),
                sender_game_tag: "PRO".into(),
                body: "are we running scrims tonight?".into(),
                sent_at_ms: 1_700_000_200_000,
                is_self: false,
                sender_incognito: Some(false),
            },
            ChatMessageRecord {
                id: "m-3".into(),
                cid: "room-team@ares-coregame.eu1.pvp.net".into(),
                channel: ChatChannel::Team,
                self_puuid: "p-self".into(),
                match_id: Some("match-100".into()),
                sender_puuid: "p-secret".into(),
                sender_game_name: "SecretStreamer".into(),
                sender_game_tag: "9999".into(),
                body: "smoke heaven please".into(),
                sent_at_ms: 1_700_000_300_000,
                is_self: false,
                sender_incognito: Some(true),
            },
        ];

        let inserted = db.upsert_chat_messages(&records).unwrap();
        assert_eq!(inserted, 3);
        // Re-inserting identical IDs is a deduplicated no-op.
        assert_eq!(db.upsert_chat_messages(&records).unwrap(), 0);
        assert_eq!(db.chat_message_count().unwrap(), 3);

        // Full-text search via FTS5 + channel + sender filter.
        let q = ChatSearchQuery {
            channels: vec![ChatChannel::Whisper],
            sender: Some("Alex".into()),
            text: "scrims".into(),
            limit: 50,
            ..Default::default()
        };
        let (total, hits) = db.query_chat_messages(&q, false).unwrap();
        assert_eq!(total, 1);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "m-2");

        // Streamer Mode prevents matching an incognito sender by their real Riot ID.
        let incognito_q = ChatSearchQuery {
            sender: Some("SecretStreamer".into()),
            limit: 50,
            ..Default::default()
        };
        assert!(
            db.query_chat_messages(&incognito_q, true)
                .unwrap()
                .1
                .is_empty()
        );
        assert_eq!(
            db.query_chat_messages(&incognito_q, false).unwrap().1.len(),
            1
        );
    }
}
