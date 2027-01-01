use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use orb::models::AppSettings;
use orb::storage::{Storage, StorageError};
use rusqlite::{Connection, params};

/// Exact v1 schema shipped by Orb 0.5.0/0.5.1 before schema version 2.
const V1_SCHEMA: &str = r#"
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
"#;

const LEGACY_TABLES_V0: &str = r#"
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

CREATE TABLE IF NOT EXISTS dodge_list (
    puuid           TEXT PRIMARY KEY REFERENCES players(puuid) ON DELETE CASCADE,
    reason          TEXT NOT NULL DEFAULT 'None',
    note            TEXT NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);
"#;

const PLAYER_1: &str = "AABBCCDD-0001-4000-8000-000000000001";
const PLAYER_2: &str = "00000000-0002-4000-8000-000000000002";
const PLAYER_3: &str = "00000000-0003-4000-8000-000000000003";

static NEXT_DB_ID: AtomicU64 = AtomicU64::new(0);

struct TempDb {
    path: PathBuf,
}

impl TempDb {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let id = NEXT_DB_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "orb-sqlite-migrations-{}-{label}-{nonce}-{id}.db",
            std::process::id()
        ));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let _ = fs::remove_file(format!("{}{suffix}", self.path.display()));
        }
    }
}

fn user_version(conn: &Connection) -> i32 {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("read user_version")
}

fn journal_mode(conn: &Connection) -> String {
    conn.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
        .expect("read journal_mode")
        .to_ascii_lowercase()
}

fn object_exists(conn: &Connection, kind: &str, name: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = ?1 AND name = ?2)",
        params![kind, name],
        |row| row.get::<_, bool>(0),
    )
    .expect("query sqlite_master")
}

fn index_names(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL ORDER BY name",
        )
        .expect("prepare index list");
    stmt.query_map([], |row| row.get(0))
        .expect("query indexes")
        .map(|row| row.expect("index name"))
        .collect()
}

fn assert_integrity(conn: &Connection) {
    let check: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(check, "ok");
    let mut stmt = conn
        .prepare("PRAGMA foreign_key_check")
        .expect("prepare foreign_key_check");
    let violations: Vec<(String, i64, String, i64)> = stmt
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .expect("run foreign_key_check")
        .map(|row| row.expect("fk violation row"))
        .collect();
    assert!(
        violations.is_empty(),
        "foreign key violations: {violations:?}"
    );
}

fn explain_plan(conn: &Connection, sql: &str) -> String {
    let mut stmt = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .expect("prepare explain");
    let rows: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(3))
        .expect("query explain")
        .map(|row| row.expect("plan row"))
        .collect();
    rows.join("\n")
}

fn seed_v1_data(conn: &Connection) {
    let settings_json = r#"{"match_history_depth":20,"streamer_mode":false}"#;

    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .expect("fk on");
    conn.execute_batch(
        "
        INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at) VALUES
            ('AABBCCDD-0001-4000-8000-000000000001', 'LegacyOne', 'EUW', 1, 5000),
            ('00000000-0002-4000-8000-000000000002', 'LegacyTwo', 'NA1', 0, 7000),
            ('00000000-0003-4000-8000-000000000003', 'LegacyThree', 'NA1', 0, 5000);

        INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at) VALUES
            ('AABBCCDD-0001-4000-8000-000000000001', 'LegacyOne', 'EUW', 300, 5000),
            ('AABBCCDD-0001-4000-8000-000000000001', 'OldOne', 'EUW', 100, 200),
            ('00000000-0002-4000-8000-000000000002', 'LegacyTwo', 'NA1', 400, 7000);

        INSERT INTO dodge_list (puuid, reason, note, created_at, updated_at)
            VALUES ('AABBCCDD-0001-4000-8000-000000000001', 'None', 'Legacy note', 100, 200);

        INSERT INTO match_cache (match_id, queue_id, started_at, payload_zstd, cached_at)
            VALUES ('match-1', 'competitive', 1234, x'7a7374642d706c616365686f6c646572', 5678);

        INSERT INTO static_cache (cache_key, manifest_id, payload_json, updated_at)
            VALUES ('agents', 'manifest-1', '{\"ok\":true}', 42);
        ",
    )
    .expect("seed core v1 rows");
    conn.execute(
        "INSERT INTO settings (key, value_json) VALUES ('app_settings', ?1)",
        params![settings_json],
    )
    .expect("seed settings");
    conn.execute(
        "
        INSERT INTO accounts (
            puuid, game_name, tag_line, region, shard,
            account_level, current_tier, current_rr, peak_tier,
            session_blob_dpapi, session_saved_at, rank_updated_at, last_used_at
        ) VALUES (?1, 'LegacyTwo', 'NA1', 'eu', 'eu-west',
                  123, 15, 77, 18, x'6470617069', 1111, 2222, 3333)
        ",
        params![PLAYER_2],
    )
    .expect("seed account");
    conn.execute(
        "
        INSERT INTO recorded_matches (
            match_id, self_puuid, self_riot_id, map_id, queue_id, server_label,
            is_ffa, self_team, self_agent_id, outcome, ally_rounds, enemy_rounds,
            self_kills, self_deaths, self_assists, started_at, finalized, roster_json
        ) VALUES ('match-1', ?1, 'LegacyTwo#NA1', 'Ascent', 'competitive', 'Frankfurt',
                  0, 'Blue', 'sova', 'Win', 13, 9, 20, 12, 5, 9999, 1, '[]')
        ",
        params![PLAYER_2],
    )
    .expect("seed recorded match");
}

fn assert_v1_seed_intact(conn: &Connection) {
    let players: Vec<(String, String, String, i32, i64)> = conn
        .prepare(
            "SELECT puuid, game_name, tag_line, last_incognito, last_seen_at
             FROM players ORDER BY puuid",
        )
        .expect("prepare players")
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .expect("query players")
        .map(|row| row.expect("player row"))
        .collect();
    assert_eq!(
        players,
        vec![
            (PLAYER_2.into(), "LegacyTwo".into(), "NA1".into(), 0, 7000),
            (PLAYER_3.into(), "LegacyThree".into(), "NA1".into(), 0, 5000),
            (PLAYER_1.into(), "LegacyOne".into(), "EUW".into(), 1, 5000),
        ]
    );

    let history: Vec<(String, String, String, i64, i64)> = conn
        .prepare(
            "SELECT puuid, game_name, tag_line, first_seen_at, last_seen_at
             FROM riot_id_history ORDER BY id",
        )
        .expect("prepare history")
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .expect("query history")
        .map(|row| row.expect("history row"))
        .collect();
    assert_eq!(history.len(), 3);
    assert_eq!(
        history[1],
        (PLAYER_1.into(), "OldOne".into(), "EUW".into(), 100, 200)
    );

    let dodge: (String, String, String, i64, i64) = conn
        .query_row(
            "SELECT puuid, reason, note, created_at, updated_at FROM dodge_list",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .expect("query dodge");
    assert_eq!(
        dodge,
        (
            PLAYER_1.into(),
            "None".into(),
            "Legacy note".into(),
            100,
            200
        )
    );

    let cache: (String, String, i64, Vec<u8>, i64) = conn
        .query_row(
            "SELECT match_id, queue_id, started_at, payload_zstd, cached_at FROM match_cache",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .expect("query match_cache");
    assert_eq!(cache.0, "match-1");
    assert_eq!(cache.1, "competitive");
    assert_eq!(cache.2, 1234);
    assert_eq!(cache.3, b"zstd-placeholder");
    assert_eq!(cache.4, 5678);

    let static_row: (String, String, i64) = conn
        .query_row(
            "SELECT manifest_id, payload_json, updated_at FROM static_cache WHERE cache_key = 'agents'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("query static_cache");
    assert_eq!(
        static_row,
        ("manifest-1".into(), "{\"ok\":true}".into(), 42)
    );

    let settings_json: String = conn
        .query_row(
            "SELECT value_json FROM settings WHERE key = 'app_settings'",
            [],
            |row| row.get(0),
        )
        .expect("query settings");
    let settings: AppSettings = serde_json::from_str(&settings_json).expect("parse settings");
    assert!(!settings.streamer_mode);
    assert!(
        settings.friends_enabled
            && settings.blocklist_enabled
            && settings.shop_enabled
            && settings.players_enabled
    );

    type AccountRow = (
        String,
        String,
        String,
        String,
        i64,
        i64,
        i64,
        i64,
        Vec<u8>,
        i64,
        i64,
        i64,
    );
    let account: AccountRow = conn
        .query_row(
            "SELECT game_name, tag_line, region, shard, account_level, current_tier,
                    current_rr, peak_tier, session_blob_dpapi, session_saved_at,
                    rank_updated_at, last_used_at
             FROM accounts WHERE puuid = ?1",
            params![PLAYER_2],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ))
            },
        )
        .expect("query account");
    assert_eq!(
        account,
        (
            "LegacyTwo".into(),
            "NA1".into(),
            "eu".into(),
            "eu-west".into(),
            123,
            15,
            77,
            18,
            b"dpapi".to_vec(),
            1111,
            2222,
            3333
        )
    );

    let recorded: (
        String,
        String,
        String,
        String,
        String,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = conn
        .query_row(
            "SELECT self_puuid, self_riot_id, map_id, queue_id, server_label, ally_rounds,
                    enemy_rounds, self_kills, self_deaths, self_assists, started_at, finalized
             FROM recorded_matches WHERE match_id = 'match-1'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ))
            },
        )
        .expect("query recorded_matches");
    assert_eq!(
        recorded,
        (
            PLAYER_2.into(),
            "LegacyTwo#NA1".into(),
            "Ascent".into(),
            "competitive".into(),
            "Frankfurt".into(),
            13,
            9,
            20,
            12,
            5,
            9999,
            1
        )
    );
}

#[test]
fn fresh_install_creates_v2_schema_indexes_and_reopens() {
    let tmp = TempDb::new("fresh");
    let db = Storage::open(tmp.path()).expect("fresh open");
    drop(db);

    let conn = Connection::open(tmp.path()).expect("raw open");
    assert_eq!(user_version(&conn), 4);
    assert_integrity(&conn);
    for table in [
        "players",
        "riot_id_history",
        "dodge_list",
        "match_cache",
        "static_cache",
        "settings",
        "accounts",
        "recorded_matches",
        "recorded_match_players",
    ] {
        assert!(
            object_exists(&conn, "table", table),
            "missing table {table}"
        );
    }
    assert_eq!(
        index_names(&conn),
        vec![
            "idx_chat_channel_sent_at",
            "idx_chat_match_sent_at",
            "idx_chat_sender_sent_at",
            "idx_chat_sent_at",
            "idx_players_last_seen",
            "idx_players_lower_puuid",
            "idx_recorded_matches_started",
            "idx_riot_id_history_puuid",
            "idx_rm_account_started",
            "idx_rm_queue_map_started",
            "idx_rm_started_outcome",
            "idx_rm_stats_cover",
            "idx_rmp_agent_match",
            "idx_rmp_match_party",
            "idx_rmp_non_player_self",
            "idx_rmp_player_match",
            "idx_rmp_teammate_cover",
        ]
    );
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("journal_mode");
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

    let index_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_players_last_seen'",
            [],
            |row| row.get(0),
        )
        .expect("last_seen index sql");
    assert!(index_sql.contains("last_seen_at DESC"), "{index_sql}");
    assert!(index_sql.contains("puuid ASC"), "{index_sql}");
    let expr_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_players_lower_puuid'",
            [],
            |row| row.get(0),
        )
        .expect("expression index sql");
    assert!(
        expr_sql.to_ascii_lowercase().contains("lower(puuid)"),
        "{expr_sql}"
    );

    let mut xinfo = conn
        .prepare("PRAGMA index_xinfo('idx_players_last_seen')")
        .expect("prepare index_xinfo");
    let key_columns: Vec<(String, i32, i32)> = xinfo
        .query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i32>(3)?,
                row.get::<_, i32>(5)?,
            ))
        })
        .expect("query index_xinfo")
        .map(|row| row.expect("xinfo row"))
        .filter(|(_, _, key)| *key == 1)
        .map(|(name, desc, key)| (name.expect("key column name"), desc, key))
        .collect();
    assert_eq!(
        key_columns,
        vec![("last_seen_at".into(), 1, 1), ("puuid".into(), 0, 1)]
    );
    drop(xinfo);
    drop(conn);

    let mut db = Storage::open(tmp.path()).expect("reopen");
    db.observe_player("MixedCase-Player", "Fresh", "EUW", false, 100, true)
        .expect("observe");
    let rec = db
        .get_player_record("mixedcase-player")
        .expect("get_player_record")
        .expect("player exists");
    assert_eq!(rec.riot_id(), "Fresh#EUW");
    drop(db);

    let conn = Connection::open(tmp.path()).expect("raw reopen");
    assert_eq!(user_version(&conn), 4);
    assert_eq!(index_names(&conn).len(), 17);
    assert_integrity(&conn);
}

#[test]
fn upgrades_v1_to_v2_preserving_all_data_and_reopens_idempotently() {
    let tmp = TempDb::new("v1-to-v2");
    {
        let conn = Connection::open(tmp.path()).expect("create v1");
        conn.execute_batch(V1_SCHEMA).expect("v1 schema");
        conn.pragma_update(None, "user_version", 1)
            .expect("version 1");
        seed_v1_data(&conn);
        assert_eq!(user_version(&conn), 1);
        assert!(!object_exists(&conn, "index", "idx_players_last_seen"));
        assert!(!object_exists(&conn, "index", "idx_players_lower_puuid"));
    }

    let db = Storage::open(tmp.path()).expect("upgrade v1 to v2");
    let rec = db
        .get_player_record("aabbccdd-0001-4000-8000-000000000001")
        .expect("case-insensitive lookup")
        .expect("legacy mixed-case player found");
    assert_eq!(rec.puuid, PLAYER_1);
    assert_eq!(rec.riot_id(), "LegacyOne#EUW");
    assert_eq!(rec.previous_aliases.len(), 1);
    assert_eq!(rec.previous_aliases[0].riot_id(), "OldOne#EUW");
    assert_eq!(
        rec.dodge.as_ref().map(|d| d.note.as_str()),
        Some("Legacy note")
    );

    let players = db.list_all_players(10).expect("list_all_players");
    assert_eq!(
        players.iter().map(|p| p.puuid.as_str()).collect::<Vec<_>>(),
        vec![PLAYER_2, PLAYER_3, PLAYER_1]
    );
    assert!(!db.load_settings().expect("load_settings").streamer_mode);
    drop(db);

    let conn = Connection::open(tmp.path()).expect("inspect upgraded db");
    assert_eq!(user_version(&conn), 4);
    assert_integrity(&conn);
    assert_v1_seed_intact(&conn);
    assert_eq!(
        index_names(&conn),
        vec![
            "idx_chat_channel_sent_at",
            "idx_chat_match_sent_at",
            "idx_chat_sender_sent_at",
            "idx_chat_sent_at",
            "idx_players_last_seen",
            "idx_players_lower_puuid",
            "idx_recorded_matches_started",
            "idx_riot_id_history_puuid",
            "idx_rm_account_started",
            "idx_rm_queue_map_started",
            "idx_rm_started_outcome",
            "idx_rm_stats_cover",
            "idx_rmp_agent_match",
            "idx_rmp_match_party",
            "idx_rmp_non_player_self",
            "idx_rmp_player_match",
            "idx_rmp_teammate_cover",
        ]
    );
    drop(conn);

    let db = Storage::open(tmp.path()).expect("reopen upgraded db");
    let rec = db
        .get_player_record(PLAYER_1)
        .expect("lookup after reopen")
        .expect("player after reopen");
    assert_eq!(rec.riot_id(), "LegacyOne#EUW");
    drop(db);

    let conn = Connection::open(tmp.path()).expect("inspect reopened db");
    assert_eq!(user_version(&conn), 4);
    assert_integrity(&conn);
    assert_v1_seed_intact(&conn);
    assert_eq!(index_names(&conn).len(), 17);
}

#[test]
fn upgrades_unversioned_v0_legacy_database_to_v2() {
    let tmp = TempDb::new("v0-to-v2");
    {
        let conn = Connection::open(tmp.path()).expect("create v0");
        conn.execute_batch(LEGACY_TABLES_V0).expect("legacy tables");
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("fk on");
        conn.execute_batch(
            "
            INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
                VALUES ('AABBCCDD-0001-4000-8000-000000000001', 'V0Name', 'EUW', 0, 900);
            INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at)
                VALUES ('AABBCCDD-0001-4000-8000-000000000001', 'V0Old', 'EUW', 100, 200);
            INSERT INTO dodge_list (puuid, reason, note, created_at, updated_at)
                VALUES ('AABBCCDD-0001-4000-8000-000000000001', 'None', 'V0 dodge', 100, 200);
            ",
        )
        .expect("seed v0 rows");
        assert_eq!(user_version(&conn), 0);
    }

    let db = Storage::open(tmp.path()).expect("upgrade v0 to v2");
    let rec = db
        .get_player_record("aabbccdd-0001-4000-8000-000000000001")
        .expect("v0 player lookup")
        .expect("v0 player preserved");
    assert_eq!(rec.riot_id(), "V0Name#EUW");
    assert_eq!(rec.previous_aliases.len(), 1);
    assert_eq!(rec.previous_aliases[0].riot_id(), "V0Old#EUW");
    assert_eq!(
        rec.dodge.as_ref().map(|d| d.note.as_str()),
        Some("V0 dodge")
    );
    drop(db);

    let conn = Connection::open(tmp.path()).expect("inspect v0 upgrade");
    assert_eq!(user_version(&conn), 4);
    assert_integrity(&conn);
    for table in [
        "players",
        "riot_id_history",
        "dodge_list",
        "match_cache",
        "static_cache",
        "settings",
        "accounts",
        "recorded_matches",
        "recorded_match_players",
    ] {
        assert!(
            object_exists(&conn, "table", table),
            "missing table {table}"
        );
    }
    assert_eq!(
        index_names(&conn),
        vec![
            "idx_chat_channel_sent_at",
            "idx_chat_match_sent_at",
            "idx_chat_sender_sent_at",
            "idx_chat_sent_at",
            "idx_players_last_seen",
            "idx_players_lower_puuid",
            "idx_recorded_matches_started",
            "idx_riot_id_history_puuid",
            "idx_rm_account_started",
            "idx_rm_queue_map_started",
            "idx_rm_started_outcome",
            "idx_rm_stats_cover",
            "idx_rmp_agent_match",
            "idx_rmp_match_party",
            "idx_rmp_non_player_self",
            "idx_rmp_player_match",
            "idx_rmp_teammate_cover",
        ]
    );
    let note: String = conn
        .query_row("SELECT note FROM dodge_list", [], |row| row.get(0))
        .expect("dodge note");
    assert_eq!(note, "V0 dodge");
}

#[test]
fn rejects_newer_schema_version_without_modifying_database() {
    let tmp = TempDb::new("newer");
    {
        let conn = Connection::open(tmp.path()).expect("create future db");
        conn.execute_batch(
            "
            CREATE TABLE future_only (id INTEGER PRIMARY KEY, note TEXT NOT NULL);
            INSERT INTO future_only (id, note) VALUES (1, 'keep me');
            PRAGMA user_version = 5;
            ",
        )
        .expect("future schema");
    }
    let before = fs::read(tmp.path()).expect("read bytes before");

    let err = match Storage::open(tmp.path()) {
        Ok(_) => panic!("opening a newer schema must fail"),
        Err(err) => err,
    };
    assert!(
        matches!(
            err,
            StorageError::UnsupportedSchema {
                found: 5,
                supported: 4
            }
        ),
        "unexpected error: {err:?}"
    );

    assert_eq!(fs::read(tmp.path()).expect("read bytes after"), before);
    assert!(!PathBuf::from(format!("{}-wal", tmp.path().display())).exists());
    assert!(!PathBuf::from(format!("{}-shm", tmp.path().display())).exists());

    let conn = Connection::open(tmp.path()).expect("inspect future db");
    assert_eq!(user_version(&conn), 5);
    let note: String = conn
        .query_row("SELECT note FROM future_only WHERE id = 1", [], |row| {
            row.get(0)
        })
        .expect("future row intact");
    assert_eq!(note, "keep me");
    assert!(!object_exists(&conn, "table", "players"));
    assert!(!object_exists(&conn, "index", "idx_players_last_seen"));
}

#[test]
fn v1_to_v2_failure_rolls_back_indexes_and_version() {
    let tmp = TempDb::new("v1-rollback");
    {
        let conn = Connection::open(tmp.path()).expect("create v1");
        conn.execute_batch(V1_SCHEMA).expect("v1 schema");
        conn.pragma_update(None, "user_version", 1)
            .expect("version 1");
        seed_v1_data(&conn);
        // A conflicting object makes the second v2 index statement fail after the first ran.
        conn.execute_batch("CREATE TABLE idx_players_lower_puuid (x INTEGER);")
            .expect("conflict object");
        assert!(!object_exists(&conn, "index", "idx_players_last_seen"));
    }

    let err = match Storage::open(tmp.path()) {
        Ok(_) => panic!("migration must fail on conflicting object"),
        Err(err) => err,
    };
    assert!(
        matches!(err, StorageError::Sqlite(_)),
        "unexpected error: {err:?}"
    );

    let conn = Connection::open(tmp.path()).expect("inspect rolled back v1");
    assert_eq!(user_version(&conn), 1);
    assert_eq!(journal_mode(&conn), "delete");
    assert_integrity(&conn);
    assert!(!object_exists(&conn, "index", "idx_players_last_seen"));
    assert!(!object_exists(&conn, "index", "idx_players_lower_puuid"));
    assert!(object_exists(&conn, "table", "idx_players_lower_puuid"));
    assert_v1_seed_intact(&conn);
}

#[test]
fn v0_to_v2_failure_rolls_back_v1_tables_and_version() {
    let tmp = TempDb::new("v0-rollback");
    {
        let conn = Connection::open(tmp.path()).expect("create v0");
        conn.execute_batch(LEGACY_TABLES_V0).expect("legacy tables");
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("fk on");
        conn.execute_batch(
            "
            INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
                VALUES ('AABBCCDD-0001-4000-8000-000000000001', 'V0Name', 'EUW', 0, 900);
            CREATE TABLE idx_players_lower_puuid (x INTEGER);
            ",
        )
        .expect("seed v0 and conflict");
        assert_eq!(user_version(&conn), 0);
    }

    let err = match Storage::open(tmp.path()) {
        Ok(_) => panic!("migration must fail on conflicting object"),
        Err(err) => err,
    };
    assert!(
        matches!(err, StorageError::Sqlite(_)),
        "unexpected error: {err:?}"
    );

    let conn = Connection::open(tmp.path()).expect("inspect rolled back v0");
    assert_eq!(user_version(&conn), 0);
    assert_eq!(journal_mode(&conn), "delete");
    assert_integrity(&conn);
    assert!(!object_exists(&conn, "table", "settings"));
    assert!(!object_exists(&conn, "table", "match_cache"));
    assert!(!object_exists(&conn, "index", "idx_players_last_seen"));
    assert!(!object_exists(&conn, "index", "idx_players_lower_puuid"));
    assert!(!object_exists(&conn, "index", "idx_riot_id_history_puuid"));
    assert!(object_exists(&conn, "table", "idx_players_lower_puuid"));
    let name: String = conn
        .query_row(
            "SELECT game_name FROM players WHERE puuid = 'AABBCCDD-0001-4000-8000-000000000001'",
            [],
            |row| row.get(0),
        )
        .expect("legacy player intact");
    assert_eq!(name, "V0Name");
}

#[test]
fn foreign_keys_are_enforced_and_cascade_after_migration() {
    let tmp = TempDb::new("foreign-keys");
    {
        let conn = Connection::open(tmp.path()).expect("create v1");
        conn.execute_batch(V1_SCHEMA).expect("v1 schema");
        conn.pragma_update(None, "user_version", 1)
            .expect("version 1");
        conn.execute_batch(
            "
            CREATE TRIGGER fk_cascade_probe AFTER INSERT ON players
            WHEN NEW.puuid = 'probe-cascade'
            BEGIN
                INSERT INTO dodge_list (puuid, reason, note, created_at, updated_at)
                    VALUES (NEW.puuid, 'None', 'probe', 0, 0);
                DELETE FROM players WHERE puuid = NEW.puuid;
            END;

            CREATE TRIGGER fk_orphan_probe AFTER INSERT ON players
            WHEN NEW.puuid = 'probe-orphan'
            BEGIN
                INSERT INTO dodge_list (puuid, reason, note, created_at, updated_at)
                    VALUES ('missing-parent', 'None', 'orphan', 0, 0);
            END;
            ",
        )
        .expect("probe triggers");
    }

    let mut db = Storage::open(tmp.path()).expect("upgrade v1");
    db.observe_player("probe-cascade", "Probe", "EU", false, 1, false)
        .expect("cascade probe should succeed");
    let err = db
        .observe_player("probe-orphan", "Probe", "EU", false, 2, false)
        .expect_err("orphan insert must fail when foreign_keys is ON");
    assert!(
        matches!(err, StorageError::Sqlite(_)),
        "unexpected error: {err:?}"
    );
    assert!(
        err.to_string().to_ascii_lowercase().contains("foreign key"),
        "unexpected error message: {err}"
    );
    drop(db);

    let conn = Connection::open(tmp.path()).expect("inspect foreign keys");
    assert_eq!(user_version(&conn), 4);
    assert_integrity(&conn);

    let cascade_players: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM players WHERE puuid = 'probe-cascade'",
            [],
            |row| row.get(0),
        )
        .expect("count cascade player");
    let cascade_dodges: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM dodge_list WHERE puuid = 'probe-cascade'",
            [],
            |row| row.get(0),
        )
        .expect("count cascade dodge");
    assert_eq!(cascade_players, 0);
    assert_eq!(cascade_dodges, 0);

    let orphan_players: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM players WHERE puuid = 'probe-orphan'",
            [],
            |row| row.get(0),
        )
        .expect("count orphan player");
    let orphan_dodges: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM dodge_list WHERE puuid = 'missing-parent'",
            [],
            |row| row.get(0),
        )
        .expect("count orphan dodge");
    assert_eq!(orphan_players, 0);
    assert_eq!(orphan_dodges, 0);

    for table in ["dodge_list", "riot_id_history"] {
        let mut stmt = conn
            .prepare(&format!("PRAGMA foreign_key_list({table})"))
            .expect("prepare foreign_key_list");
        let fks: Vec<(String, String, String, String)> = stmt
            .query_map([], |row| {
                Ok((row.get(2)?, row.get(3)?, row.get(4)?, row.get(6)?))
            })
            .expect("query foreign_key_list")
            .map(|row| row.expect("fk row"))
            .collect();
        assert_eq!(
            fks,
            vec![(
                "players".into(),
                "puuid".into(),
                "puuid".into(),
                "CASCADE".into()
            )],
            "unexpected foreign keys on {table}"
        );
    }
}

#[test]
fn explain_query_plan_uses_v2_indexes() {
    let tmp = TempDb::new("eqp");
    {
        let conn = Connection::open(tmp.path()).expect("create db");
        conn.execute_batch(V1_SCHEMA).expect("v1 schema");
        conn.pragma_update(None, "user_version", 1)
            .expect("version 1");
        seed_v1_data(&conn);
    }
    let db = Storage::open(tmp.path()).expect("upgrade to v2");
    drop(db);
    let conn = Connection::open(tmp.path()).expect("raw inspect");

    let lookup_plan = explain_plan(
        &conn,
        "SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at,
                h.game_name, h.tag_line, h.first_seen_at, h.last_seen_at,
                d.note, d.created_at, d.updated_at
         FROM players p
         LEFT JOIN riot_id_history h ON h.puuid = p.puuid
           AND NOT (h.game_name = p.game_name AND h.tag_line = p.tag_line)
         LEFT JOIN dodge_list d ON d.puuid = p.puuid
         WHERE p.puuid = COALESCE((SELECT puuid FROM players WHERE puuid != lower(puuid) AND lower(puuid) = 'aabbccdd-0001-4000-8000-000000000001' ORDER BY puuid LIMIT 1), 'aabbccdd-0001-4000-8000-000000000001')",
    );
    assert!(
        lookup_plan.contains("idx_players_lower_puuid"),
        "case-insensitive lookup did not use expression index:\n{lookup_plan}"
    );

    let list_plan = explain_plan(
        &conn,
        "SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at,
                d.note, d.created_at, d.updated_at
         FROM players p
         LEFT JOIN dodge_list d ON d.puuid = p.puuid
         ORDER BY p.last_seen_at DESC, p.puuid ASC
         LIMIT 500",
    );
    assert!(
        list_plan.contains("idx_players_last_seen"),
        "list_all_players did not use last_seen index:\n{list_plan}"
    );
    assert!(
        !list_plan
            .to_ascii_uppercase()
            .contains("TEMP B-TREE FOR ORDER BY"),
        "list_all_players still sorts in a temp b-tree:\n{list_plan}"
    );

    let batch_plan = explain_plan(
        &conn,
        "SELECT puuid, game_name, tag_line FROM players
         WHERE puuid != lower(puuid) AND lower(puuid) IN (SELECT value FROM json_each('[\"aabbccdd-0001-4000-8000-000000000001\"]'))",
    );
    assert!(
        batch_plan.contains("idx_players_lower_puuid"),
        "batch case-insensitive lookup did not use expression index:\n{batch_plan}"
    );
}
