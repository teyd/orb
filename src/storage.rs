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
    #[error("foreign key integrity check failed with {count} violation(s)")]
    ForeignKeyViolation { count: usize },
}

pub type Result<T> = std::result::Result<T, StorageError>;

/// Highest schema version this build can open and migrate to.
const SCHEMA_VERSION: i32 = 5;

struct EmbeddedMigration {
    version: i32,
    sql: &'static str,
}

const MIGRATIONS: &[EmbeddedMigration] = &[
    EmbeddedMigration {
        version: 1,
        sql: include_str!("../migrations/0001_initial.sql"),
    },
    EmbeddedMigration {
        version: 2,
        sql: include_str!("../migrations/0002_player_indexes.sql"),
    },
    EmbeddedMigration {
        version: 3,
        sql: include_str!("../migrations/0003_recorded_match_players.sql"),
    },
    EmbeddedMigration {
        version: 4,
        sql: include_str!("../migrations/0004_chat_and_fts.sql"),
    },
    EmbeddedMigration {
        version: 5,
        sql: include_str!("../migrations/0005_strict_constraints_and_roster_integrity.sql"),
    },
];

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

fn fnv1a_128(parts: &[&[u8]]) -> u128 {
    const OFFSET_BASIS: u128 = 0x6c62272e07bb014262b821756295c58d;
    const PRIME: u128 = 0x0000000001000000000000000000013b;
    let mut hash = OFFSET_BASIS;
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            hash ^= 0xff;
            hash = hash.wrapping_mul(PRIME);
        }
        for &b in *part {
            hash ^= u128::from(b);
            hash = hash.wrapping_mul(PRIME);
        }
    }
    hash
}

fn fallback_chat_message_id(timestamp: i64, cid: &str, puuid: &str, body: &str) -> String {
    let sender = puuid.to_ascii_lowercase();
    let hash = fnv1a_128(&[
        &timestamp.to_le_bytes(),
        cid.as_bytes(),
        sender.as_bytes(),
        body.as_bytes(),
    ]);
    format!("gen-{timestamp}-{hash:032x}")
}

fn escape_like_pattern(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChatPrivacyMask<'a> {
    None,
    ActiveMatch(&'a str),
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatCursor {
    pub sent_at_ms: i64,
    pub id: String,
    pub cid: String,
}

impl ChatCursor {
    pub fn from_record(record: &ChatMessageRecord) -> Self {
        Self {
            sent_at_ms: record.sent_at_ms,
            id: record.id.clone(),
            cid: record.cid.clone(),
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
    pub cursor: Option<ChatCursor>,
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

    /// Open a dedicated read-only SQLite connection for costly queries (WAL readers never block
    /// the single writer connection). Assumes the writer connection has already migrated the schema.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let storage = Self {
            conn,
            path: Some(path.to_path_buf()),
        };
        storage.configure_read_only_pragmas()?;
        Ok(storage)
    }

    /// Open a companion read-only handle to the same database file, or `Ok(None)` for in-memory DBs.
    pub fn open_read_only_handle(&self) -> Result<Option<Self>> {
        self.path.as_deref().map(Self::open_read_only).transpose()
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn install_search_functions(conn: &Connection) -> rusqlite::Result<()> {
        use rusqlite::functions::FunctionFlags as Flags;
        conn.create_scalar_function(
            "orb_fold",
            1,
            Flags::SQLITE_UTF8 | Flags::SQLITE_DETERMINISTIC | Flags::SQLITE_INNOCUOUS,
            |ctx| {
                Ok(ctx
                    .get::<Option<String>>(0)?
                    .as_deref()
                    .map(crate::fold_search))
            },
        )
    }

    fn configure_pragmas(&self) -> Result<()> {
        Self::install_search_functions(&self.conn)?;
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

    fn configure_read_only_pragmas(&self) -> Result<()> {
        Self::install_search_functions(&self.conn)?;
        self.conn.execute_batch(
            "
            PRAGMA busy_timeout = 5000;
            PRAGMA query_only = ON;
            PRAGMA temp_store = MEMORY;
            PRAGMA cache_size = -1000;
            PRAGMA mmap_size = 0;
            ",
        )?;
        let query_only: i32 = self
            .conn
            .query_row("PRAGMA query_only", [], |row| row.get(0))?;
        if query_only != 1 {
            return Err(StorageError::PragmaNotApplied {
                pragma: "query_only",
                expected: 1,
                actual: query_only,
            });
        }
        Ok(())
    }

    /// Ask SQLite to free unused page-cache memory back to the OS allocator.
    pub fn shrink_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }

    fn migrate(&mut self) -> Result<()> {
        let observed: i32 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Self::ensure_supported_schema_version(observed)?;
        if observed == SCHEMA_VERSION {
            self.conn.execute_batch("PRAGMA journal_mode = WAL;")?;
            return Ok(());
        }

        // Table rebuilds in v5 require foreign_keys = OFF outside the transaction; restore and
        // verify foreign_keys = ON unconditionally before returning.
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let migrate_result = self.apply_pending_migrations();
        let fk_restore = self.enable_and_verify_foreign_keys();
        migrate_result?;
        fk_restore?;

        // WAL is persistent in the database header and cannot be changed inside a transaction.
        // Enabling it only after commit means a failed upgrade leaves journal mode untouched;
        // rejecting a newer schema above also happens before any write.
        self.conn.execute_batch("PRAGMA journal_mode = WAL;")?;
        Ok(())
    }

    fn enable_and_verify_foreign_keys(&self) -> Result<()> {
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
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

    fn apply_pending_migrations(&mut self) -> Result<()> {
        // All pending DDL and the user_version bump commit atomically. BEGIN IMMEDIATE takes the
        // write lock up front so two processes opening an old database cannot both migrate.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: i32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Self::ensure_supported_schema_version(current)?;
        if current == SCHEMA_VERSION {
            return Ok(());
        }

        for migration in MIGRATIONS {
            if current >= migration.version {
                continue;
            }
            match migration.version {
                3 => {
                    tx.execute_batch(migration.sql)?;
                    Self::backfill_v3_recorded_match_players(&tx)?;
                }
                5 => {
                    Self::ensure_rr_delta_column(&tx)?;
                    let custom_triggers = Self::capture_custom_triggers(&tx)?;
                    // Keep replays of legacy messages idempotent after the ID format change.
                    use rusqlite::functions::FunctionFlags;
                    tx.create_scalar_function(
                        "orb_v5_message_id",
                        4,
                        FunctionFlags::SQLITE_UTF8
                            | FunctionFlags::SQLITE_DETERMINISTIC
                            | FunctionFlags::SQLITE_DIRECTONLY,
                        |ctx| {
                            Ok(fallback_chat_message_id(
                                ctx.get(0)?,
                                &ctx.get::<String>(1)?,
                                &ctx.get::<String>(2)?,
                                &ctx.get::<String>(3)?,
                            ))
                        },
                    )?;
                    tx.execute_batch(migration.sql)?;
                    // SQLite keeps FTS statements active, so the helper expires with this connection.
                    for trigger_sql in custom_triggers {
                        tx.execute_batch(&trigger_sql)?;
                    }
                    Self::reconcile_v5_recorded_match_players(&tx)?;
                    Self::validate_foreign_keys(&tx)?;
                }
                _ => {
                    tx.execute_batch(migration.sql)?;
                }
            }
        }

        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(())
    }

    /// Capture any pre-existing non-managed triggers on tables rebuilt by v5 so they survive
    /// table replacement intact.
    fn capture_custom_triggers(tx: &rusqlite::Transaction<'_>) -> Result<Vec<String>> {
        let mut stmt = tx.prepare(
            "SELECT sql FROM sqlite_master
             WHERE type = 'trigger'
               AND sql IS NOT NULL
               AND tbl_name IN (
                   'players', 'riot_id_history', 'recorded_matches', 'recorded_match_players',
                   'chat_messages'
               )
               AND name NOT IN (
                   'trg_chat_messages_ai', 'trg_chat_messages_ad', 'trg_chat_messages_au'
               )
             ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    fn validate_foreign_keys(tx: &rusqlite::Transaction<'_>) -> Result<()> {
        let mut stmt = tx.prepare("PRAGMA foreign_key_check")?;
        let mut rows = stmt.query([])?;
        let mut count = 0usize;
        while rows.next()?.is_some() {
            count += 1;
        }
        if count > 0 {
            return Err(StorageError::ForeignKeyViolation { count });
        }
        Ok(())
    }

    /// Idempotently add the nullable `self_rr_delta` column to legacy databases (e.g. v0.9.2)
    /// before v5 rebuilds `recorded_matches`.
    fn ensure_rr_delta_column(conn: &Connection) -> Result<()> {
        let mut stmt = conn.prepare("PRAGMA table_info(recorded_matches)")?;
        let has_col = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .filter_map(|r| r.ok())
            .any(|name| name.eq_ignore_ascii_case("self_rr_delta"));
        if !has_col {
            conn.execute(
                "ALTER TABLE recorded_matches ADD COLUMN self_rr_delta INTEGER",
                [],
            )?;
        }
        Ok(())
    }

    /// Repair historical drift between `recorded_matches.roster_json` and `recorded_match_players`
    /// while preserving existing `recorded_match_players` rows for sparse/empty (`[]`) rosters.
    fn reconcile_v5_recorded_match_players(tx: &rusqlite::Transaction<'_>) -> Result<()> {
        // Stream one roster at a time. Defer changes to the scanned table until the cursor closes.
        let mut party_sizes = Vec::new();
        let mut stmt = tx.prepare(
            "SELECT match_id, self_puuid, is_ffa, self_team, roster_json, self_party_size
             FROM recorded_matches WHERE roster_json != '[]'",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let match_id: String = row.get(0)?;
            let self_puuid: String = row.get(1)?;
            let is_ffa: bool = row.get(2)?;
            let self_team_s: String = row.get(3)?;
            let roster_json: String = row.get(4)?;
            let existing_party_size: Option<i64> = row.get(5)?;
            let players: Vec<RecordedMatchPlayer> =
                serde_json::from_str(&roster_json).unwrap_or_default();
            if players.is_empty() {
                continue;
            }
            let self_team = TeamSide::from_db_str(&self_team_s);
            Self::reconcile_recorded_match_players(
                tx,
                &match_id,
                &self_puuid,
                self_team,
                is_ffa,
                &players,
            )?;
            if existing_party_size.is_none() {
                let self_pid = players
                    .iter()
                    .find(|p| p.is_self || p.puuid.eq_ignore_ascii_case(&self_puuid))
                    .and_then(|p| p.party_id.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(pid) = self_pid {
                    let sz = players
                        .iter()
                        .filter(|p| {
                            p.party_id
                                .as_deref()
                                .is_some_and(|x| x.trim().eq_ignore_ascii_case(pid))
                        })
                        .count() as i64;
                    if sz > 0 {
                        party_sizes.push((sz, match_id, self_puuid));
                    }
                }
            }
        }
        drop(rows);
        let mut update = tx.prepare(
            "UPDATE recorded_matches SET self_party_size = ?1 WHERE match_id = ?2 AND self_puuid = ?3",
        )?;
        for (size, match_id, self_puuid) in party_sizes {
            update.execute(params![size, match_id, self_puuid])?;
        }
        Ok(())
    }

    fn reconcile_recorded_match_players(
        tx: &rusqlite::Transaction<'_>,
        match_id: &str,
        self_puuid: &str,
        self_team: TeamSide,
        is_ffa: bool,
        players: &[RecordedMatchPlayer],
    ) -> Result<()> {
        if players.is_empty() {
            return Ok(());
        }
        let keep_puuids: Vec<String> = players
            .iter()
            .map(|p| p.puuid.to_ascii_lowercase())
            .collect();
        let keep_json = serde_json::to_string(&keep_puuids)?;
        {
            let mut del = tx.prepare_cached(
                "DELETE FROM recorded_match_players
                 WHERE match_id = ?1
                   AND self_puuid = ?2
                   AND player_puuid NOT IN (SELECT value FROM json_each(?3))",
            )?;
            del.execute(params![match_id, self_puuid, keep_json])?;
        }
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
        for p in players {
            Self::exec_recorded_match_player_row(
                &mut ins, match_id, self_puuid, self_team, is_ffa, p,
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
                Self::exec_recorded_match_player_row(
                    &mut ins,
                    &match_id,
                    &self_puuid,
                    self_team,
                    is_ffa,
                    p,
                )?;
            }
        }
        Ok(())
    }

    fn exec_recorded_match_player_row(
        stmt: &mut rusqlite::Statement<'_>,
        match_id: &str,
        self_puuid: &str,
        self_team: TeamSide,
        is_ffa: bool,
        p: &crate::models::RecordedMatchPlayer,
    ) -> rusqlite::Result<usize> {
        let is_ally = crate::filter::team_is_ally(p.team, self_team, is_ffa);
        stmt.execute(params![
            match_id,
            self_puuid,
            p.puuid.to_ascii_lowercase(),
            p.riot_id.as_deref().unwrap_or(""),
            p.incognito.map(i32::from),
            p.hide_account_level.map(i32::from),
            p.account_level.map(|v| v as i64),
            p.team.as_db_str(),
            i32::from(is_ally),
            p.role.as_db_str(),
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
        ])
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
        stmt.query_row(params![puuid], Self::map_dodge_row)
            .optional()
            .map_err(StorageError::from)
    }

    fn map_dodge_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DodgeEntry> {
        Ok(DodgeEntry {
            puuid: row.get(0)?,
            note: row.get(1)?,
            created_at: row.get(2)?,
            updated_at: row.get(3)?,
        })
    }

    fn map_player_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PlayerRecord> {
        let puuid: String = row.get(0)?;
        let dodge = row.get::<_, Option<String>>(5)?.map(|note| DodgeEntry {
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
    }

    pub fn get_dodge(&self, puuid: &str) -> Result<Option<DodgeEntry>> {
        let puuid = Self::player_key(&self.conn, puuid)?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT puuid, note, created_at, updated_at FROM dodge_list WHERE puuid = ?1",
        )?;
        stmt.query_row(params![puuid], Self::map_dodge_row)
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

    /// Fetch full player records (including previous aliases and Dodge List status) for many
    /// PUUIDs in two constant-count batched queries (eliminating N+1 roster lookups).
    /// Returned map is keyed by lowercase PUUID and preserves `get_player_record` mixed-case precedence.
    pub fn get_player_records_batch(
        &self,
        puuids: &[&str],
    ) -> Result<HashMap<String, PlayerRecord>> {
        let mut norm_keys: Vec<String> = Vec::with_capacity(puuids.len());
        let mut seen = std::collections::HashSet::with_capacity(puuids.len());
        for &p in puuids {
            if p.is_empty() {
                continue;
            }
            let lower = p.to_ascii_lowercase();
            if seen.insert(lower.clone()) {
                norm_keys.push(lower);
            }
        }
        if norm_keys.is_empty() {
            return Ok(HashMap::new());
        }

        let keys_json = serde_json::to_string(&norm_keys)?;
        let mut stmt = self.conn.prepare_cached(
            "
            SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at,
                   d.note, d.created_at, d.updated_at
            FROM players p
            LEFT JOIN dodge_list d ON d.puuid = p.puuid
            WHERE p.puuid IN (SELECT value FROM json_each(?1))
            UNION ALL
            SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at,
                   d.note, d.created_at, d.updated_at
            FROM players p
            LEFT JOIN dodge_list d ON d.puuid = p.puuid
            WHERE p.puuid != lower(p.puuid)
              AND lower(p.puuid) IN (SELECT value FROM json_each(?1))
            ",
        )?;
        let rows = stmt.query_map([keys_json], Self::map_player_row)?;
        let mut by_lower: HashMap<String, PlayerRecord> = HashMap::with_capacity(norm_keys.len());
        for item in rows {
            let rec = item?;
            let key = rec.puuid.to_ascii_lowercase();
            let replace = match by_lower.get(&key) {
                None => true,
                Some(existing) => {
                    let rec_mixed = rec.puuid != key;
                    let existing_mixed = existing.puuid != key;
                    match (rec_mixed, existing_mixed) {
                        (true, false) => true,
                        (false, true) => false,
                        (true, true) => rec.puuid < existing.puuid,
                        (false, false) => false,
                    }
                }
            };
            if replace {
                by_lower.insert(key, rec);
            }
        }

        if !by_lower.is_empty() {
            let exact_puuids: Vec<&str> = by_lower.values().map(|r| r.puuid.as_str()).collect();
            let exact_json = serde_json::to_string(&exact_puuids)?;
            let mut alias_stmt = self.conn.prepare_cached(
                "
                SELECT puuid, game_name, tag_line, first_seen_at, last_seen_at
                FROM riot_id_history
                WHERE puuid IN (SELECT value FROM json_each(?1))
                ",
            )?;
            let mut aliases_by_exact: HashMap<String, Vec<AliasObservation>> = HashMap::new();
            let mut alias_rows = alias_stmt.query([exact_json])?;
            while let Some(row) = alias_rows.next()? {
                let puuid: String = row.get(0)?;
                aliases_by_exact
                    .entry(puuid)
                    .or_default()
                    .push(AliasObservation {
                        game_name: row.get(1)?,
                        tag_line: row.get(2)?,
                        first_seen_at: row.get(3)?,
                        last_seen_at: row.get(4)?,
                    });
            }
            for rec in by_lower.values_mut() {
                if let Some(mut aliases) = aliases_by_exact.remove(&rec.puuid) {
                    aliases.retain(|a| a.game_name != rec.game_name || a.tag_line != rec.tag_line);
                    aliases.sort_by_key(|a| std::cmp::Reverse(a.last_seen_at));
                    rec.previous_aliases = aliases;
                }
            }
        }

        Ok(by_lower)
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
        let rows = stmt.query_map([], Self::map_player_row)?;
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
        let rows = stmt.query_map(params![limit as i64], Self::map_player_row)?;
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
        let upserted: Option<(String, bool)> = {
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
                RETURNING self_team, is_ffa
                ",
            )?;
            stmt.query_row(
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
                ],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)? != 0)),
            )
            .optional()?
        };
        if !rec.players.is_empty() {
            let effective = match upserted {
                Some((effective_team, effective_is_ffa)) => {
                    Some((TeamSide::from_db_str(&effective_team), effective_is_ffa))
                }
                None => {
                    let existing: Option<(bool, String, bool)> = tx
                        .prepare_cached(
                            "SELECT finalized, self_team, is_ffa
                             FROM recorded_matches
                             WHERE match_id = ?1 AND self_puuid = ?2",
                        )?
                        .query_row(params![rec.match_id, self_puuid], |r| {
                            Ok((
                                r.get::<_, i32>(0)? != 0,
                                r.get::<_, String>(1)?,
                                r.get::<_, i32>(2)? != 0,
                            ))
                        })
                        .optional()?;
                    existing.and_then(|(stored_finalized, stored_team, stored_is_ffa)| {
                        (!stored_finalized || rec.finalized)
                            .then_some((TeamSide::from_db_str(&stored_team), stored_is_ffa))
                    })
                }
            };
            if let Some((effective_team, effective_is_ffa)) = effective {
                Self::reconcile_recorded_match_players(
                    &tx,
                    &rec.match_id,
                    &self_puuid,
                    effective_team,
                    effective_is_ffa,
                    &rec.players,
                )?;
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
        // Keep counts, rows and hydrated names on the same WAL snapshot.
        let _snapshot = self.conn.unchecked_transaction()?;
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
        // Keep counts, rows and hydrated names on the same WAL snapshot.
        let _snapshot = self.conn.unchecked_transaction()?;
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
                COALESCE(NULLIF(rmp.riot_id, ''), (
                    SELECT p.game_name || CASE WHEN p.tag_line = '' THEN '' ELSE '#' || p.tag_line END
                    FROM players p WHERE p.puuid = rmp.player_puuid AND p.game_name != ''
                ), ''),
                rmp.incognito,
                m.outcome,
                m.started_at,
                m.self_kills,
                m.self_deaths,
                (rmp.party_id != '' AND rmp.party_id = coalesce(rs.party_id,'')),
                m.self_party_size, m.match_id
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

                let match_id = r.get_ref(9)?.as_str().map_err(rusqlite::Error::from)?;
                let masked_now = query.masks_match(streamer_mode, match_id)
                    && (riot_id.trim().is_empty() || incognito != Some(0));
                if masked_now && query.active_match_id.is_some() {
                    continue;
                }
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

    /// Facets and live match counts across the entire database, including matches outside the recent roster cache.
    pub fn history_domains(&self) -> Result<crate::filter::HistoryDomains> {
        let mut domains = crate::filter::HistoryDomains::default();
        let mut stmt = self.conn.prepare_cached(
            "SELECT trim(server_label), self_riot_id, map_id, queue_id, self_agent_id, trim(season_id), outcome, COUNT(*)
             FROM recorded_matches
             GROUP BY trim(server_label), self_riot_id, map_id, queue_id, self_agent_id, trim(season_id), outcome",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let server: String = row.get(0)?;
            let account: String = row.get(1)?;
            let map_id: String = row.get(2)?;
            let queue_id: String = row.get(3)?;
            let agent_id: String = row.get(4)?;
            let season_id: String = row.get(5)?;
            let outcome: String = row.get(6)?;
            let count: i64 = row.get(7)?;
            domains.record_bucket(crate::filter::HistoryDomainBucket {
                server: &server,
                account: &account,
                map_id: &map_id,
                queue_id: &queue_id,
                agent_id: &agent_id,
                season_id: &season_id,
                outcome: &outcome,
                count: count.max(0) as usize,
            });
        }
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
                   OR (excluded.sender_game_tag != '' AND chat_messages.sender_game_tag = '')
                   OR (excluded.sender_incognito IS NOT NULL AND chat_messages.sender_incognito IS NOT excluded.sender_incognito)",
            )?;
            for m in msgs {
                if m.body.trim().is_empty() || m.cid.trim().is_empty() {
                    continue;
                }
                let id = if m.id.trim().is_empty() {
                    fallback_chat_message_id(m.sent_at_ms, &m.cid, &m.sender_puuid, &m.body)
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

    /// Batch-lookup `last_incognito` from `players` for a set of PUUIDs (case-insensitive).
    pub fn get_players_incognito_batch(&self, puuids: &[String]) -> Result<HashMap<String, bool>> {
        let unique: std::collections::HashSet<String> = puuids
            .iter()
            .map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| !p.is_empty())
            .collect();
        if unique.is_empty() {
            return Ok(HashMap::new());
        }
        let keys = serde_json::to_string(&unique.into_iter().collect::<Vec<_>>())?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT puuid, last_incognito FROM players
             WHERE puuid IN (SELECT value FROM json_each(?1))
             UNION ALL
             SELECT puuid, last_incognito FROM players
             WHERE puuid != lower(puuid) AND lower(puuid) IN (SELECT value FROM json_each(?1))",
        )?;
        let mut rows = stmt.query([keys])?;
        let mut out = HashMap::new();
        while let Some(row) = rows.next()? {
            let puuid: String = row.get(0)?;
            let incognito: bool = row.get::<_, i32>(1)? != 0;
            out.insert(puuid.to_ascii_lowercase(), incognito);
        }
        Ok(out)
    }

    /// Total number of archived chat messages in SQLite.
    pub fn chat_message_count(&self) -> Result<usize> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM chat_messages", [], |r| r.get(0))?;
        Ok(count.max(0) as usize)
    }

    /// Legacy chat query API: when `streamer_mode` is true without an `active_match_id`,
    /// masks all incognito/unknown non-self senders globally.
    pub fn query_chat_messages(
        &self,
        query: &ChatSearchQuery,
        streamer_mode: bool,
    ) -> Result<(usize, Vec<ChatMessageRecord>)> {
        let mask = if streamer_mode {
            ChatPrivacyMask::All
        } else {
            ChatPrivacyMask::None
        };
        self.query_chat_messages_with_mask(query, mask)
    }

    /// Query archived chat messages with Unicode search (`orb_fold`), cursor pagination
    /// `(sent_at_ms, id, cid)`, active-match Streamer Mode privacy enforcement, and
    /// player name hydration for messages archived without a sender name.
    pub fn query_chat_messages_scoped(
        &self,
        query: &ChatSearchQuery,
        streamer_mode: bool,
        active_match_id: Option<&str>,
    ) -> Result<(usize, Vec<ChatMessageRecord>)> {
        let mask = match (
            streamer_mode,
            active_match_id.map(str::trim).filter(|s| !s.is_empty()),
        ) {
            (true, Some(mid)) => ChatPrivacyMask::ActiveMatch(mid),
            _ => ChatPrivacyMask::None,
        };
        self.query_chat_messages_with_mask(query, mask)
    }

    fn query_chat_messages_with_mask(
        &self,
        query: &ChatSearchQuery,
        mask: ChatPrivacyMask<'_>,
    ) -> Result<(usize, Vec<ChatMessageRecord>)> {
        // Keep counts, rows and hydrated names on the same WAL snapshot.
        let _snapshot = self.conn.unchecked_transaction()?;
        let mut clauses: Vec<String> = Vec::new();
        let mut params: Vec<rusqlite::types::Value> = Vec::new();

        let bind =
            |params: &mut Vec<rusqlite::types::Value>, v: rusqlite::types::Value| -> String {
                params.push(v);
                format!("?{}", params.len())
            };

        let unmasked_sql: Option<String> = match mask {
            ChatPrivacyMask::None => None,
            ChatPrivacyMask::All => Some("(c.is_self = 1 OR c.sender_incognito = 0)".to_string()),
            ChatPrivacyMask::ActiveMatch(mid) => {
                let p_mid = bind(
                    &mut params,
                    rusqlite::types::Value::Text(mid.to_ascii_lowercase()),
                );
                Some(format!(
                    "(c.is_self = 1 OR c.match_id IS NULL OR lower(c.match_id) != {p_mid} OR c.sender_incognito = 0)"
                ))
            }
        };

        // Use the prefix index to narrow ordinary searches. Keep candidates needing
        // full case folding or late name resolution, then apply privacy per term.
        let fts = sanitize_fts5_query(&query.text);
        if !fts.is_empty()
            && query
                .text
                .split_whitespace()
                .all(|w| w.chars().all(char::is_alphanumeric))
        {
            let term = bind(&mut params, rusqlite::types::Value::Text(fts));
            clauses.push(format!(
                "c.rowid IN (
                SELECT rowid FROM chat_messages_fts WHERE chat_messages_fts MATCH {term}
                UNION ALL
                SELECT rowid FROM chat_messages
                WHERE sender_riot_id = '' OR body GLOB '*[^ -~]*' OR sender_riot_id GLOB '*[^ -~]*'
            )"
            ));
        }
        for word in query.text.split_whitespace() {
            let folded = crate::fold_search(word);
            if folded.is_empty() {
                continue;
            }
            let pat = format!("%{}%", escape_like_pattern(&folded));
            let p = bind(&mut params, rusqlite::types::Value::Text(pat));
            let body_match = format!("orb_fold(c.body) LIKE {p} ESCAPE '\\'");
            let sender_match = format!(
                "(orb_fold(c.sender_riot_id) LIKE {p} ESCAPE '\\' \
                  OR (c.sender_riot_id = '' AND c.sender_puuid != '' AND EXISTS ( \
                      SELECT 1 FROM players p \
                      WHERE (p.puuid = c.sender_puuid OR (p.puuid != lower(p.puuid) AND lower(p.puuid) = lower(c.sender_puuid))) \
                        AND p.game_name != '' \
                        AND orb_fold(CASE WHEN p.tag_line != '' THEN p.game_name || '#' || p.tag_line ELSE p.game_name END) LIKE {p} ESCAPE '\\' \
                  )))"
            );
            if let Some(unmasked) = &unmasked_sql {
                clauses.push(format!("({body_match} OR ({unmasked} AND {sender_match}))"));
            } else {
                clauses.push(format!("({body_match} OR {sender_match})"));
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
            let folded = crate::fold_search(sender.trim());
            if !folded.is_empty() {
                let pat = format!("%{}%", escape_like_pattern(&folded));
                let p = bind(&mut params, rusqlite::types::Value::Text(pat));
                let sender_match = format!(
                    "(orb_fold(c.sender_riot_id) LIKE {p} ESCAPE '\\' \
                      OR orb_fold(c.sender_puuid) LIKE {p} ESCAPE '\\' \
                      OR (c.sender_riot_id = '' AND c.sender_puuid != '' AND EXISTS ( \
                          SELECT 1 FROM players p \
                          WHERE (p.puuid = c.sender_puuid OR (p.puuid != lower(p.puuid) AND lower(p.puuid) = lower(c.sender_puuid))) \
                            AND p.game_name != '' \
                            AND orb_fold(CASE WHEN p.tag_line != '' THEN p.game_name || '#' || p.tag_line ELSE p.game_name END) LIKE {p} ESCAPE '\\' \
                      )))"
                );
                if let Some(unmasked) = &unmasked_sql {
                    clauses.push(format!("({sender_match} AND {unmasked})"));
                } else {
                    clauses.push(sender_match);
                }
            }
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

        let mut row_where = where_sql;
        if let Some(cursor) = &query.cursor {
            let p_ts = bind(
                &mut params,
                rusqlite::types::Value::Integer(cursor.sent_at_ms),
            );
            let p_id = bind(&mut params, rusqlite::types::Value::Text(cursor.id.clone()));
            let p_cid = bind(
                &mut params,
                rusqlite::types::Value::Text(cursor.cid.clone()),
            );
            let cmp = match query.sort {
                ChatSort::Oldest => ">",
                ChatSort::Newest | ChatSort::Relevance => "<",
            };
            row_where = format!(
                "({row_where}) AND (c.sent_at_ms, c.id, c.cid) {cmp} ({p_ts}, {p_id}, {p_cid})"
            );
        }

        let order_by = match query.sort {
            ChatSort::Oldest => "c.sent_at_ms ASC, c.id ASC, c.cid ASC",
            ChatSort::Newest | ChatSort::Relevance => "c.sent_at_ms DESC, c.id DESC, c.cid DESC",
        };
        let limit = bind(
            &mut params,
            rusqlite::types::Value::Integer(query.limit.max(1) as i64),
        );
        let rows_sql = format!(
            "SELECT c.id, c.cid, c.channel, c.self_puuid, c.match_id, c.sender_puuid,
                    c.sender_game_name, c.sender_game_tag, c.body, c.sent_at_ms,
                    c.is_self, c.sender_incognito
             FROM chat_messages c
             WHERE {row_where}
             ORDER BY {order_by}
             LIMIT {limit}"
        );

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
        self.fill_missing_chat_sender_names(&mut out)?;
        Ok((total.max(0) as usize, out))
    }

    /// Hydrate missing archived sender names from `players` by `puuid` in one batch query
    /// without replacing names captured at archive time or altering privacy flags.
    fn fill_missing_chat_sender_names(&self, msgs: &mut [ChatMessageRecord]) -> Result<()> {
        let mut missing: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, msg) in msgs.iter().enumerate() {
            if !msg.sender_puuid.trim().is_empty() && msg.sender_game_name.trim().is_empty() {
                missing
                    .entry(msg.sender_puuid.trim().to_ascii_lowercase())
                    .or_default()
                    .push(idx);
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        let keys = serde_json::to_string(&missing.keys().collect::<Vec<_>>())?;
        let mut stmt = self.conn.prepare_cached(
            "SELECT puuid, game_name, tag_line FROM players
             WHERE puuid IN (SELECT value FROM json_each(?1))
             UNION ALL
             SELECT puuid, game_name, tag_line FROM players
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
            if let Some(indices) = missing.remove(&puuid.to_ascii_lowercase()) {
                for idx in indices {
                    msgs[idx].sender_game_name = name.clone();
                    msgs[idx].sender_game_tag = tag.clone();
                }
            }
        }
        Ok(())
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

    #[test]
    fn open_read_only_enforces_query_only_and_installs_search_functions() {
        let mem = Storage::open_in_memory().unwrap();
        assert!(mem.open_read_only_handle().unwrap().is_none());

        let unique = format!(
            "orb_ro_test_{}_{}.db",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        );
        let path = std::env::temp_dir().join(unique);
        let _ = std::fs::remove_file(&path);

        let mut writer = Storage::open(&path).unwrap();
        writer
            .observe_player("p-ro-1", "Café", "EUW", false, 100, true)
            .unwrap();
        let mut ro = writer.open_read_only_handle().unwrap().unwrap();

        // Read-only connection can read and invoke installed search functions (`orb_fold`).
        let folded: String = ro
            .conn
            .query_row("SELECT orb_fold('Café')", [], |r| r.get(0))
            .unwrap();
        assert_eq!(folded, crate::fold_search("Café"));
        assert_eq!(
            ro.get_player_record("p-ro-1").unwrap().unwrap().game_name,
            "Café"
        );

        // Writes through the read-only connection are rejected by SQLite.
        assert!(ro.set_dodge("p-ro-1", "blocked write", 200).is_err());

        // Single writer writes remain visible to the dedicated read-only connection under WAL.
        writer.set_dodge("p-ro-1", "writer ok", 200).unwrap();
        assert_eq!(
            ro.get_player_record("p-ro-1")
                .unwrap()
                .unwrap()
                .dodge
                .unwrap()
                .note,
            "writer ok"
        );

        drop(ro);
        drop(writer);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn get_player_records_batch_matches_single_lookup_semantics() {
        let mut db = Storage::open_in_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
                 VALUES (?1, ?2, ?3, 0, ?4)",
                params!["Mixed-Case-1", "Current", "EUW", 300],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
                 VALUES (?1, ?2, ?3, 0, ?4)",
                params!["mixed-case-1", "LowerShadow", "EUW", 100],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at)
                 VALUES (?1, 'OldOne', 'EUW', 10, 50), (?1, 'NewerAlias', 'EUW', 60, 200), (?1, 'Current', 'EUW', 250, 300)",
                params!["Mixed-Case-1"],
            )
            .unwrap();
        db.observe_player("p-2", "PlayerTwo", "NA1", true, 400, true)
            .unwrap();
        db.set_dodge("p-2", "toxic", 410).unwrap();

        let batch = db
            .get_player_records_batch(&["MIXED-CASE-1", "mixed-case-1", "P-2", "", "missing"])
            .unwrap();
        assert_eq!(batch.len(), 2);
        assert_eq!(
            batch.get("mixed-case-1"),
            db.get_player_record("mixed-case-1").unwrap().as_ref()
        );
        assert_eq!(
            batch.get("p-2"),
            db.get_player_record("p-2").unwrap().as_ref()
        );
        let mixed = batch.get("mixed-case-1").unwrap();
        assert_eq!(mixed.puuid, "Mixed-Case-1");
        assert_eq!(mixed.previous_aliases.len(), 2);
        assert_eq!(mixed.previous_aliases[0].game_name, "NewerAlias");
        assert_eq!(mixed.previous_aliases[1].game_name, "OldOne");
        assert!(db.get_player_records_batch(&[]).unwrap().is_empty());
    }

    #[test]
    fn chat_missing_id_uses_stable_content_hash_without_length_collisions() {
        let mut db = Storage::open_in_memory().unwrap();
        let m1 = ChatMessageRecord {
            id: String::new(),
            cid: "room-all@ares-coregame.eu1.pvp.net".into(),
            channel: ChatChannel::All,
            self_puuid: "p-self".into(),
            match_id: Some("match-1".into()),
            sender_puuid: "p-ash".into(),
            sender_game_name: "Ash".into(),
            sender_game_tag: "AIR".into(),
            body: "gg".into(),
            sent_at_ms: 1_700_000_000_000,
            is_self: false,
            sender_incognito: Some(false),
        };
        let mut m2 = m1.clone();
        m2.body = "nt".into(); // Same length (2), same timestamp, same sender, same cid.

        assert_eq!(
            db.upsert_chat_messages(&[m1.clone(), m2.clone()]).unwrap(),
            2
        );
        assert_eq!(db.chat_message_count().unwrap(), 2);
        // Re-upserting identical messages without IDs is a stable no-op.
        assert_eq!(db.upsert_chat_messages(&[m1, m2]).unwrap(), 0);

        let (_, rows) = db
            .query_chat_messages_scoped(
                &ChatSearchQuery {
                    limit: 10,
                    ..Default::default()
                },
                false,
                None,
            )
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0].id, rows[1].id);
        assert!(rows.iter().all(|r| r.id.starts_with("gen-1700000000000-")));
    }

    #[test]
    fn chat_cursor_pagination_handles_ties_and_live_inserts() {
        let mut db = Storage::open_in_memory().unwrap();
        let make = |id: &str, cid: &str, ts: i64, body: &str| ChatMessageRecord {
            id: id.into(),
            cid: cid.into(),
            channel: ChatChannel::All,
            self_puuid: "p-self".into(),
            match_id: Some("m-1".into()),
            sender_puuid: "p-1".into(),
            sender_game_name: "Ash".into(),
            sender_game_tag: "EUW".into(),
            body: body.into(),
            sent_at_ms: ts,
            is_self: false,
            sender_incognito: Some(false),
        };
        let records = vec![
            make("a", "cid-1", 1000, "msg-1"),
            make("a", "cid-2", 1000, "msg-2"), // tied sent_at_ms AND tied id, distinct cid
            make("b", "cid-1", 1000, "msg-3"), // tied sent_at_ms, distinct id
            make("c", "cid-1", 2000, "msg-4"),
            make("d", "cid-1", 3000, "msg-5"),
        ];
        assert_eq!(db.upsert_chat_messages(&records).unwrap(), 5);

        // Newest-first cursor pagination: page 1 -> [d, c], then insert a newer message (ts=4000),
        // page 2 must still continue strictly after `c` without duplicating `c`.
        let (total1, p1) = db
            .query_chat_messages_scoped(
                &ChatSearchQuery {
                    sort: ChatSort::Newest,
                    limit: 2,
                    ..Default::default()
                },
                false,
                None,
            )
            .unwrap();
        assert_eq!(total1, 5);
        assert_eq!(
            p1.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            vec!["msg-5", "msg-4"]
        );

        // Live insert at top while user paginates.
        assert_eq!(
            db.upsert_chat_messages(&[make("e", "cid-1", 4000, "msg-6")])
                .unwrap(),
            1
        );

        let (total2, p2) = db
            .query_chat_messages_scoped(
                &ChatSearchQuery {
                    sort: ChatSort::Newest,
                    limit: 2,
                    cursor: Some(ChatCursor::from_record(p1.last().unwrap())),
                    ..Default::default()
                },
                false,
                None,
            )
            .unwrap();
        assert_eq!(total2, 6);
        assert_eq!(
            p2.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            vec!["msg-3", "msg-2"]
        );

        let (_, p3) = db
            .query_chat_messages_scoped(
                &ChatSearchQuery {
                    sort: ChatSort::Newest,
                    limit: 2,
                    cursor: Some(ChatCursor::from_record(p2.last().unwrap())),
                    ..Default::default()
                },
                false,
                None,
            )
            .unwrap();
        assert_eq!(
            p3.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            vec!["msg-1"]
        );

        // Oldest-first cursor pagination across tied (sent_at_ms, id, cid).
        let (_, old1) = db
            .query_chat_messages_scoped(
                &ChatSearchQuery {
                    sort: ChatSort::Oldest,
                    limit: 2,
                    ..Default::default()
                },
                false,
                None,
            )
            .unwrap();
        assert_eq!(
            old1.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            vec!["msg-1", "msg-2"]
        );
        let (_, old2) = db
            .query_chat_messages_scoped(
                &ChatSearchQuery {
                    sort: ChatSort::Oldest,
                    limit: 2,
                    cursor: Some(ChatCursor::from_record(old1.last().unwrap())),
                    ..Default::default()
                },
                false,
                None,
            )
            .unwrap();
        assert_eq!(
            old2.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            vec!["msg-3", "msg-4"]
        );
    }

    #[test]
    fn chat_batch_privacy_lookup_and_stale_privacy_updates() {
        let mut db = Storage::open_in_memory().unwrap();
        db.observe_player("p-incog", "HiddenOne", "EUW", true, 100, true)
            .unwrap();
        db.observe_player("p-open", "OpenOne", "EUW", false, 100, true)
            .unwrap();

        let map = db
            .get_players_incognito_batch(&[
                "P-INCOG".into(),
                "p-open".into(),
                "p-missing".into(),
                "".into(),
            ])
            .unwrap();
        assert_eq!(map.get("p-incog"), Some(&true));
        assert_eq!(map.get("p-open"), Some(&false));
        assert!(!map.contains_key("p-missing"));

        let mut rec = ChatMessageRecord {
            id: "m-stale".into(),
            cid: "room-team@ares-coregame.eu1.pvp.net".into(),
            channel: ChatChannel::Team,
            self_puuid: "p-self".into(),
            match_id: Some("match-live".into()),
            sender_puuid: "p-incog".into(),
            sender_game_name: "HiddenOne".into(),
            sender_game_tag: "EUW".into(),
            body: "pushing A".into(),
            sent_at_ms: 1_700_000_500_000,
            is_self: false,
            sender_incognito: Some(false), // Initially stale
        };
        assert_eq!(db.upsert_chat_messages(&[rec.clone()]).unwrap(), 1);

        // Correcting stale false -> true must update the row.
        rec.sender_incognito = Some(true);
        assert_eq!(db.upsert_chat_messages(&[rec.clone()]).unwrap(), 1);
        // Same value again is a no-op.
        assert_eq!(db.upsert_chat_messages(&[rec.clone()]).unwrap(), 0);
        // Unknown (None) must not wipe an existing known privacy flag.
        rec.sender_incognito = None;
        assert_eq!(db.upsert_chat_messages(&[rec.clone()]).unwrap(), 0);

        let (_, rows) = db
            .query_chat_messages_scoped(
                &ChatSearchQuery {
                    limit: 10,
                    ..Default::default()
                },
                false,
                None,
            )
            .unwrap();
        assert_eq!(rows[0].sender_incognito, Some(true));

        // Correcting true -> false must also update.
        rec.sender_incognito = Some(false);
        assert_eq!(db.upsert_chat_messages(&[rec]).unwrap(), 1);
        let (_, rows) = db
            .query_chat_messages_scoped(
                &ChatSearchQuery {
                    limit: 10,
                    ..Default::default()
                },
                false,
                None,
            )
            .unwrap();
        assert_eq!(rows[0].sender_incognito, Some(false));
    }

    #[test]
    fn chat_scoped_streamer_mode_masks_only_active_match_and_reveals_historical() {
        let mut db = Storage::open_in_memory().unwrap();
        let records = vec![
            ChatMessageRecord {
                id: "live-incog".into(),
                cid: "live-team@ares-coregame.eu1.pvp.net".into(),
                channel: ChatChannel::Team,
                self_puuid: "p-self".into(),
                match_id: Some("match-live".into()),
                sender_puuid: "p-secret".into(),
                sender_game_name: "SecretLive".into(),
                sender_game_tag: "9999".into(),
                body: "smoke heaven".into(),
                sent_at_ms: 1000,
                is_self: false,
                sender_incognito: Some(true),
            },
            ChatMessageRecord {
                id: "live-unknown".into(),
                cid: "live-team@ares-coregame.eu1.pvp.net".into(),
                channel: ChatChannel::Team,
                self_puuid: "p-self".into(),
                match_id: Some("match-live".into()),
                sender_puuid: "p-unknown".into(),
                sender_game_name: "UnknownLive".into(),
                sender_game_tag: "1111".into(),
                body: "flash mid".into(),
                sent_at_ms: 1100,
                is_self: false,
                sender_incognito: None,
            },
            ChatMessageRecord {
                id: "live-open".into(),
                cid: "live-team@ares-coregame.eu1.pvp.net".into(),
                channel: ChatChannel::Team,
                self_puuid: "p-self".into(),
                match_id: Some("match-live".into()),
                sender_puuid: "p-open".into(),
                sender_game_name: "OpenLive".into(),
                sender_game_tag: "2222".into(),
                body: "buying op".into(),
                sent_at_ms: 1200,
                is_self: false,
                sender_incognito: Some(false),
            },
            ChatMessageRecord {
                id: "old-incog".into(),
                cid: "old-team@ares-coregame.eu1.pvp.net".into(),
                channel: ChatChannel::Team,
                self_puuid: "p-self".into(),
                match_id: Some("match-old".into()),
                sender_puuid: "p-old-secret".into(),
                sender_game_name: "SecretOld".into(),
                sender_game_tag: "7777".into(),
                body: "gg yesterday".into(),
                sent_at_ms: 500,
                is_self: false,
                sender_incognito: Some(true),
            },
        ];
        db.upsert_chat_messages(&records).unwrap();

        // Streamer Mode ON during active match "match-live":
        // 1. Incognito & unknown senders in active match cannot be found by sender or text search.
        for name in ["SecretLive", "UnknownLive"] {
            let sender_q = ChatSearchQuery {
                sender: Some(name.into()),
                limit: 10,
                ..Default::default()
            };
            assert!(
                db.query_chat_messages_scoped(&sender_q, true, Some("match-live"))
                    .unwrap()
                    .1
                    .is_empty(),
                "active match sender {name} must be masked in sender search"
            );
            let text_q = ChatSearchQuery {
                text: name.into(),
                limit: 10,
                ..Default::default()
            };
            assert!(
                db.query_chat_messages_scoped(&text_q, true, Some("match-live"))
                    .unwrap()
                    .1
                    .is_empty(),
                "active match sender {name} must be masked in text search"
            );
        }
        // 2. Body search still finds active-match incognito message by body.
        let body_q = ChatSearchQuery {
            text: "heaven".into(),
            limit: 10,
            ..Default::default()
        };
        assert_eq!(
            db.query_chat_messages_scoped(&body_q, true, Some("match-live"))
                .unwrap()
                .1
                .len(),
            1
        );
        // 3. Non-incognito sender in active match and incognito sender in historical match ARE searchable.
        for name in ["OpenLive", "SecretOld"] {
            let q = ChatSearchQuery {
                sender: Some(name.into()),
                limit: 10,
                ..Default::default()
            };
            assert_eq!(
                db.query_chat_messages_scoped(&q, true, Some("match-live"))
                    .unwrap()
                    .1
                    .len(),
                1,
                "expected {name} to be searchable"
            );
        }
        // 4. Streamer Mode OFF during active match reveals immediately.
        let q_live = ChatSearchQuery {
            sender: Some("SecretLive".into()),
            limit: 10,
            ..Default::default()
        };
        assert_eq!(
            db.query_chat_messages_scoped(&q_live, false, Some("match-live"))
                .unwrap()
                .1
                .len(),
            1
        );
        // 5. After match ends (active_match_id = None), Streamer Mode ON reveals historical chat.
        assert_eq!(
            db.query_chat_messages_scoped(&q_live, true, None)
                .unwrap()
                .1
                .len(),
            1
        );
        // 6. Legacy bool API masks unknown privacy (`None`) globally when streamer_mode = true.
        let q_unknown = ChatSearchQuery {
            sender: Some("UnknownLive".into()),
            limit: 10,
            ..Default::default()
        };
        assert!(
            db.query_chat_messages(&q_unknown, true)
                .unwrap()
                .1
                .is_empty()
        );
    }

    #[test]
    fn chat_unicode_search_uses_orb_fold_and_hydrates_missing_sender_names() {
        let mut db = Storage::open_in_memory().unwrap();
        db.observe_player("p-cafe", "Café", "EUW", true, 100, true)
            .unwrap();
        let records = vec![ChatMessageRecord {
            id: "u-1".into(),
            cid: "room-all@ares-coregame.eu1.pvp.net".into(),
            channel: ChatChannel::All,
            self_puuid: "p-self".into(),
            match_id: Some("match-live".into()),
            sender_puuid: "p-cafe".into(),
            sender_game_name: String::new(), // Missing archived name -> hydrated from players
            sender_game_tag: String::new(),
            body: "Привет Straße!".into(),
            sent_at_ms: 2000,
            is_self: false,
            sender_incognito: Some(true),
        }];
        db.upsert_chat_messages(&records).unwrap();

        // Active match with Streamer Mode ON must not leak hydrated name via sender search.
        let sender_q = ChatSearchQuery {
            sender: Some("CAFÉ".into()),
            limit: 10,
            ..Default::default()
        };
        assert!(
            db.query_chat_messages_scoped(&sender_q, true, Some("match-live"))
                .unwrap()
                .1
                .is_empty()
        );

        // Once match ends (active_match_id = None), Unicode sender search finds & hydrates name.
        let (total, hits) = db
            .query_chat_messages_scoped(&sender_q, true, None)
            .unwrap();
        assert_eq!(total, 1);
        assert_eq!(hits[0].sender_game_name, "Café");
        assert_eq!(hits[0].sender_game_tag, "EUW");
        assert_eq!(hits[0].sender_riot_id(), "Café#EUW");

        // Unicode body search via orb_fold matches Cyrillic case-folding and ß <-> ss.
        let text_q = ChatSearchQuery {
            text: "привет strasse".into(),
            limit: 10,
            ..Default::default()
        };
        let (total, hits) = db
            .query_chat_messages_scoped(&text_q, true, Some("match-live"))
            .unwrap();
        assert_eq!(total, 1);
        assert_eq!(hits[0].id, "u-1");
        assert_eq!(hits[0].sender_riot_id(), "Café#EUW");
    }
}
