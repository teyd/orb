use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, params_from_iter, Connection, OptionalExtension, TransactionBehavior};
use thiserror::Error;

use crate::models::{
    AliasObservation, AppSettings, DodgeEntry, MatchOutcome, PlayerRecord, RecordedMatch,
    RecordedMatchPlayer, SavedAccount, TeamSide,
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
const SCHEMA_VERSION: i32 = 2;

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
    /// Default Windows shared database path: `%LOCALAPPDATA%\Orb\data.db`.
    pub fn default_db_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Orb").join("data.db")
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
                ON players(lower(puuid));
        ";

        let observed: i32 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Self::ensure_supported_schema_version(observed)?;
        if observed == SCHEMA_VERSION {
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
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        // WAL is persistent in the database header and cannot be changed inside a transaction.
        // Enabling it only after commit means a failed upgrade leaves journal mode untouched;
        // rejecting a newer schema above also happens before any write.
        self.conn.execute_batch("PRAGMA journal_mode = WAL;")?;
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

    /// Upsert a player observation by immutable PUUID (lowercased) and optionally record rename history.
    pub fn observe_player(
        &mut self,
        puuid: &str,
        game_name: &str,
        tag_line: &str,
        incognito: bool,
        seen_at: i64,
        track_renames: bool,
    ) -> Result<()> {
        let puuid = puuid.to_ascii_lowercase();
        let tx = self.conn.transaction()?;
        tx.execute(
            "
            INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(puuid) DO UPDATE SET
                game_name = CASE WHEN excluded.game_name != '' THEN excluded.game_name ELSE players.game_name END,
                tag_line  = CASE WHEN excluded.tag_line  != '' THEN excluded.tag_line  ELSE players.tag_line  END,
                last_incognito = excluded.last_incognito,
                last_seen_at   = MAX(players.last_seen_at, excluded.last_seen_at)
            ",
            params![&puuid, game_name, tag_line, i32::from(incognito), seen_at],
        )?;

        if track_renames && !game_name.is_empty() {
            tx.execute(
                "
                INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at)
                VALUES (?1, ?2, ?3, ?4, ?4)
                ON CONFLICT(puuid, game_name, tag_line) DO UPDATE SET
                    last_seen_at = MAX(riot_id_history.last_seen_at, excluded.last_seen_at)
                ",
                params![&puuid, game_name, tag_line, seen_at],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Flag or update a player on the local Dodge List (Yes/No + optional note).
    pub fn set_dodge(&mut self, puuid: &str, note: &str, now: i64) -> Result<DodgeEntry> {
        let tx = self.conn.transaction()?;
        // Ensure parent player row exists even if flagged before full name resolution.
        tx.execute(
            "
            INSERT OR IGNORE INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
            VALUES (?1, '', '', 0, ?2)
            ",
            params![puuid, now],
        )?;
        tx.execute(
            "
            INSERT INTO dodge_list (puuid, reason, note, created_at, updated_at)
            VALUES (?1, '', ?2, ?3, ?3)
            ON CONFLICT(puuid) DO UPDATE SET
                note = excluded.note,
                updated_at = excluded.updated_at
            ",
            params![puuid, note, now],
        )?;
        let created_at: i64 = tx.query_row(
            "SELECT created_at FROM dodge_list WHERE puuid = ?1",
            params![puuid],
            |row| row.get(0),
        )?;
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
        let existing = self.get_dodge(puuid)?;
        if existing.is_some() {
            self.conn
                .execute("DELETE FROM dodge_list WHERE puuid = ?1", params![puuid])?;
        }
        Ok(existing)
    }

    pub fn get_dodge(&self, puuid: &str) -> Result<Option<DodgeEntry>> {
        self.conn
            .query_row(
                "SELECT puuid, note, created_at, updated_at FROM dodge_list WHERE puuid = ?1",
                params![puuid],
                |row| {
                    Ok(DodgeEntry {
                        puuid: row.get(0)?,
                        note: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// Fetch a full player record including previous aliases (excluding the current Riot ID) and Dodge List status.
    pub fn get_player_record(&self, puuid: &str) -> Result<Option<PlayerRecord>> {
        let puuid_norm = puuid.to_ascii_lowercase();
        let base = self
            .conn
            .query_row(
                "SELECT puuid, game_name, tag_line, last_incognito, last_seen_at FROM players WHERE LOWER(puuid) = ?1",
                params![puuid_norm],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i32>(3)? != 0,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?;

        let Some((puuid, game_name, tag_line, last_incognito, last_seen_at)) = base else {
            return Ok(None);
        };

        let previous_aliases = self.previous_aliases_for(&puuid, &game_name, &tag_line)?;
        let dodge = self.get_dodge(&puuid)?;

        Ok(Some(PlayerRecord {
            puuid,
            game_name,
            tag_line,
            last_incognito,
            last_seen_at,
            previous_aliases,
            dodge,
        }))
    }

    fn previous_aliases_for(
        &self,
        puuid: &str,
        current_name: &str,
        current_tag: &str,
    ) -> Result<Vec<AliasObservation>> {
        let mut stmt = self.conn.prepare(
            "
            SELECT game_name, tag_line, first_seen_at, last_seen_at
            FROM riot_id_history
            WHERE puuid = ?1 AND NOT (game_name = ?2 AND tag_line = ?3)
            ORDER BY last_seen_at DESC
            ",
        )?;
        let rows = stmt.query_map(params![puuid, current_name, current_tag], |row| {
            Ok(AliasObservation {
                game_name: row.get(0)?,
                tag_line: row.get(1)?,
                first_seen_at: row.get(2)?,
                last_seen_at: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// List all flagged players in a single batched query (no N+1).
    pub fn list_dodged_players(&self) -> Result<Vec<PlayerRecord>> {
        let mut stmt = self.conn.prepare_cached(
            "
            SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at,
                   d.note, d.created_at, d.updated_at
            FROM dodge_list d
            JOIN players p ON p.puuid = d.puuid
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
                ORDER BY last_seen_at DESC
                ",
            )?;
            let mut aliases_by_puuid: HashMap<String, Vec<AliasObservation>> = HashMap::new();
            let mut alias_rows = alias_stmt.query([keys_json])?;
            while let Some(row) = alias_rows.next()? {
                let puuid: String = row.get(0)?;
                aliases_by_puuid.entry(puuid).or_default().push(AliasObservation {
                    game_name: row.get(1)?,
                    tag_line: row.get(2)?,
                    first_seen_at: row.get(3)?,
                    last_seen_at: row.get(4)?,
                });
            }
            for rec in &mut records {
                if let Some(mut aliases) = aliases_by_puuid.remove(&rec.puuid) {
                    aliases.retain(|a| a.game_name != rec.game_name || a.tag_line != rec.tag_line);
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
        let mut stmt = self
            .conn
            .prepare_cached("SELECT session_blob_dpapi FROM accounts WHERE puuid = ?1")?;
        stmt.query_row(params![puuid], |row| row.get(0))
            .optional()
            .map(|opt| opt.flatten())
            .map_err(StorageError::from)
    }

    pub fn delete_saved_account(&self, puuid: &str) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare_cached("DELETE FROM accounts WHERE puuid = ?1")?;
        stmt.execute(params![puuid])?;
        Ok(())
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
        let compressed = zstd::bulk::compress(raw_json, 3)?;
        self.conn.execute(
            "
            INSERT INTO match_cache (match_id, queue_id, started_at, payload_zstd, cached_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(match_id) DO NOTHING
            ",
            params![match_id, queue_id, started_at, compressed, cached_at],
        )?;
        Ok(())
    }

    /// Read a cached match-details JSON payload by MatchID.
    pub fn get_match_payload(&self, match_id: &str) -> Result<Option<Vec<u8>>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT payload_zstd FROM match_cache WHERE match_id = ?1",
                params![match_id],
                |row| row.get(0),
            )
            .optional()?;
        match blob {
            Some(bytes) => {
                // Riot match-details JSON is typically 150 KiB - 1.5 MiB uncompressed.
                let decoded = zstd::stream::decode_all(bytes.as_slice())?;
                Ok(Some(decoded))
            }
            None => Ok(None),
        }
    }

    /// Batch-fetch zstd-compressed match payloads in a single SQLite `IN (...)` query so callers
    /// can drop the `Storage` lock before running CPU-bound zstd decompression and JSON parsing.
    pub fn get_match_payloads_compressed_batch(
        &self,
        match_ids: &[&str],
    ) -> Result<HashMap<String, Vec<u8>>> {
        if match_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let placeholders = vec!["?"; match_ids.len()].join(", ");
        let sql = format!(
            "SELECT match_id, payload_zstd FROM match_cache WHERE match_id IN ({placeholders})"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(match_ids.iter()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = HashMap::with_capacity(match_ids.len());
        for item in rows {
            let (id, blob) = item?;
            out.insert(id, blob);
        }
        Ok(out)
    }

    /// Batch-fetch and decompress cached match-details JSON payloads in a single SQLite query.
    pub fn get_match_payloads_batch(
        &self,
        match_ids: &[&str],
    ) -> Result<HashMap<String, Vec<u8>>> {
        let compressed = self.get_match_payloads_compressed_batch(match_ids)?;
        let mut out = HashMap::with_capacity(compressed.len());
        for (id, blob) in compressed {
            let decoded = zstd::stream::decode_all(blob.as_slice())?;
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
        self.conn.execute(
            "
            INSERT INTO static_cache (cache_key, manifest_id, payload_json, updated_at)
            VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(cache_key) DO UPDATE SET
                manifest_id = excluded.manifest_id,
                payload_json = excluded.payload_json,
                updated_at = excluded.updated_at
            ",
            params![cache_key, manifest_id, payload_json, updated_at],
        )?;
        Ok(())
    }

    pub fn get_static_cache(&self, cache_key: &str) -> Result<Option<(String, String, i64)>> {
        self.conn
            .query_row(
                "SELECT manifest_id, payload_json, updated_at FROM static_cache WHERE cache_key = ?1",
                params![cache_key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(StorageError::from)
    }

    pub fn load_settings(&self) -> Result<AppSettings> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = 'app_settings'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match json {
            Some(raw) => Ok(serde_json::from_str(&raw)?),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        let raw = serde_json::to_string(settings)?;
        self.conn.execute(
            "
            INSERT INTO settings (key, value_json)
            VALUES ('app_settings', ?1)
            ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json
            ",
            params![raw],
        )?;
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
            MatchOutcome::Unknown => "Unknown",
        };
        self.conn.execute(
            "
            INSERT INTO recorded_matches (
                match_id, self_puuid, self_riot_id, map_id, queue_id, server_label,
                is_ffa, self_team, self_agent_id, outcome, ally_rounds, enemy_rounds,
                self_kills, self_deaths, self_assists, started_at, finalized, roster_json
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
            ON CONFLICT(match_id, self_puuid) DO UPDATE SET
                self_riot_id  = CASE WHEN excluded.self_riot_id != '' THEN excluded.self_riot_id ELSE recorded_matches.self_riot_id END,
                map_id        = CASE WHEN excluded.map_id != '' THEN excluded.map_id ELSE recorded_matches.map_id END,
                queue_id      = CASE WHEN excluded.queue_id != '' THEN excluded.queue_id ELSE recorded_matches.queue_id END,
                server_label  = CASE WHEN excluded.server_label != '' THEN excluded.server_label ELSE recorded_matches.server_label END,
                is_ffa        = excluded.is_ffa,
                self_team     = CASE WHEN excluded.self_team != 'Unknown' THEN excluded.self_team ELSE recorded_matches.self_team END,
                self_agent_id = CASE WHEN excluded.self_agent_id != '' THEN excluded.self_agent_id ELSE recorded_matches.self_agent_id END,
                outcome       = CASE WHEN excluded.outcome != 'Unknown' THEN excluded.outcome ELSE recorded_matches.outcome END,
                ally_rounds   = COALESCE(excluded.ally_rounds, recorded_matches.ally_rounds),
                enemy_rounds  = COALESCE(excluded.enemy_rounds, recorded_matches.enemy_rounds),
                self_kills    = COALESCE(excluded.self_kills, recorded_matches.self_kills),
                self_deaths   = COALESCE(excluded.self_deaths, recorded_matches.self_deaths),
                self_assists  = COALESCE(excluded.self_assists, recorded_matches.self_assists),
                finalized     = MAX(recorded_matches.finalized, excluded.finalized),
                roster_json   = CASE WHEN excluded.roster_json != '[]' THEN excluded.roster_json ELSE recorded_matches.roster_json END
            ",
            params![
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
                rec.started_at,
                i32::from(rec.finalized),
                roster_json,
            ],
        )?;
        Ok(())
    }

    pub fn list_recorded_matches(&self, limit: usize) -> Result<Vec<RecordedMatch>> {
        let mut stmt = self.conn.prepare_cached(
            "
            SELECT match_id, self_puuid, self_riot_id, map_id, queue_id, server_label,
                   is_ffa, self_team, self_agent_id, outcome, ally_rounds, enemy_rounds,
                   self_kills, self_deaths, self_assists, started_at, finalized, roster_json
            FROM recorded_matches
            ORDER BY started_at DESC, match_id ASC, self_puuid ASC
            LIMIT ?1
            ",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let team_s: String = r.get(7)?;
            let outcome_s: String = r.get(9)?;
            let roster_raw: String = r.get(17)?;
            let players: Vec<RecordedMatchPlayer> =
                serde_json::from_str(&roster_raw).unwrap_or_default();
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
                    _ => MatchOutcome::Unknown,
                },
                ally_rounds: r.get::<_, Option<i64>>(10)?.map(|v| v as u32),
                enemy_rounds: r.get::<_, Option<i64>>(11)?.map(|v| v as u32),
                self_kills: r.get::<_, Option<i64>>(12)?.map(|v| v as u32),
                self_deaths: r.get::<_, Option<i64>>(13)?.map(|v| v as u32),
                self_assists: r.get::<_, Option<i64>>(14)?.map(|v| v as u32),
                started_at: r.get(15)?,
                finalized: r.get::<_, i32>(16)? != 0,
                players,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        self.fill_missing_roster_names(&mut out)?;
        Ok(out)
    }

    // The UI's recent player directory is capped. Resolve older entries in one local query
    // without replacing the name captured at match time or changing privacy flags.
    fn fill_missing_roster_names(&self, matches: &mut [RecordedMatch]) -> Result<()> {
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
             WHERE puuid IN (SELECT value FROM json_each(?1))",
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
            if let Some(players) = missing.remove(&puuid) {
                for player in players {
                    player.riot_id = Some(id.clone());
                }
            }
        }
        Ok(())
    }
}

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
        assert_eq!(batch.get("m-123").map(Vec::as_slice), Some(payload.as_slice()));
        assert_eq!(batch.get("m-456").map(Vec::as_slice), Some(payload2.as_slice()));

        let mut settings = AppSettings::default();
        assert!(settings.streamer_mode);
        settings.dodge_list_enabled = false;
        settings.match_history_depth = 20;
        db.save_settings(&settings).unwrap();
        assert_eq!(db.load_settings().unwrap(), settings);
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
            started_at: 1_766_900_000,
            finalized: false,
            players: Vec::new(),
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
}
