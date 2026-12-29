use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

use crate::models::{AliasObservation, AppSettings, DodgeEntry, DodgeReason, PlayerRecord};

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("compression error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, StorageError>;

/// Shared cross-account SQLite database keyed by immutable Riot PUUID.
pub struct Storage {
    conn: Connection,
    path: Option<PathBuf>,
}

impl Storage {
    /// Default Windows shared database path: `%LOCALAPPDATA%\Spot\data.db`.
    pub fn default_db_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Spot").join("data.db")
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
        self.conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;
            PRAGMA temp_store = MEMORY;
            ",
        )?;
        Ok(())
    }

    fn migrate(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "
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
            ",
        )?;
        Ok(())
    }

    /// Upsert a player observation by immutable PUUID and optionally record rename history.
    pub fn observe_player(
        &mut self,
        puuid: &str,
        game_name: &str,
        tag_line: &str,
        incognito: bool,
        seen_at: i64,
        track_renames: bool,
    ) -> Result<()> {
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
            params![puuid, game_name, tag_line, i32::from(incognito), seen_at],
        )?;

        if track_renames && !game_name.is_empty() {
            tx.execute(
                "
                INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at)
                VALUES (?1, ?2, ?3, ?4, ?4)
                ON CONFLICT(puuid, game_name, tag_line) DO UPDATE SET
                    last_seen_at = MAX(riot_id_history.last_seen_at, excluded.last_seen_at)
                ",
                params![puuid, game_name, tag_line, seen_at],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Flag or update a player on the local Dodge List.
    pub fn set_dodge(
        &mut self,
        puuid: &str,
        reason: DodgeReason,
        note: &str,
        now: i64,
    ) -> Result<DodgeEntry> {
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
            VALUES (?1, ?2, ?3, ?4, ?4)
            ON CONFLICT(puuid) DO UPDATE SET
                reason = excluded.reason,
                note = excluded.note,
                updated_at = excluded.updated_at
            ",
            params![puuid, reason.as_str(), note, now],
        )?;
        let created_at: i64 = tx.query_row(
            "SELECT created_at FROM dodge_list WHERE puuid = ?1",
            params![puuid],
            |row| row.get(0),
        )?;
        tx.commit()?;

        Ok(DodgeEntry {
            puuid: puuid.to_string(),
            reason,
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
                "SELECT puuid, reason, note, created_at, updated_at FROM dodge_list WHERE puuid = ?1",
                params![puuid],
                |row| {
                    let reason_str: String = row.get(1)?;
                    Ok(DodgeEntry {
                        puuid: row.get(0)?,
                        reason: DodgeReason::from_db(&reason_str),
                        note: row.get(2)?,
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// Fetch a full player record including previous aliases (excluding the current Riot ID) and Dodge List status.
    pub fn get_player_record(&self, puuid: &str) -> Result<Option<PlayerRecord>> {
        let base = self
            .conn
            .query_row(
                "SELECT puuid, game_name, tag_line, last_incognito, last_seen_at FROM players WHERE puuid = ?1",
                params![puuid],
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

    /// List all flagged players sorted by latest Dodge List update.
    pub fn list_dodged_players(&self) -> Result<Vec<PlayerRecord>> {
        let mut stmt = self.conn.prepare(
            "
            SELECT p.puuid
            FROM dodge_list d
            JOIN players p ON p.puuid = d.puuid
            ORDER BY d.updated_at DESC, p.puuid ASC
            ",
        )?;
        let puuids: Vec<String> = stmt
            .query_map([], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        let mut records = Vec::with_capacity(puuids.len());
        for puuid in puuids {
            if let Some(rec) = self.get_player_record(&puuid)? {
                records.push(rec);
            }
        }
        Ok(records)
    }

    /// List all encountered players sorted by most recently seen.
    pub fn list_all_players(&self, limit: usize) -> Result<Vec<PlayerRecord>> {
        let mut stmt = self.conn.prepare(
            "
            SELECT puuid
            FROM players
            ORDER BY last_seen_at DESC, puuid ASC
            LIMIT ?1
            ",
        )?;
        let puuids: Vec<String> = stmt
            .query_map(params![limit as i64], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        let mut records = Vec::with_capacity(puuids.len());
        for puuid in puuids {
            if let Some(rec) = self.get_player_record(&puuid)? {
                records.push(rec);
            }
        }
        Ok(records)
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

        let entry = db
            .set_dodge(puuid, DodgeReason::Afk, "AFK twice", 1_500)
            .unwrap();
        assert_eq!(entry.reason, DodgeReason::Afk);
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

        let mut settings = AppSettings::default();
        assert!(settings.streamer_mode);
        settings.dodge_list_enabled = false;
        settings.match_history_depth = 20;
        db.save_settings(&settings).unwrap();
        assert_eq!(db.load_settings().unwrap(), settings);
    }
}
