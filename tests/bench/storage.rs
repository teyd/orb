//! Reproducible synthetic, file-backed WAL SQLite storage benchmark.
//!
//! Compares the exact `v0.5.0` `src/storage.rs` (loaded from
//! `git show v0.5.0:src/storage.rs` into `target/orb-bench/storage_v050.rs`) against
//! the current `orb::storage::Storage` on identical synthetic datasets.
//!
//! Run scripts/bench-storage.ps1 to prepare the reference and execute this suite.

use std::collections::HashMap;
use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use orb::models::{
    AppSettings, MatchOutcome, ParticipantRole, RecordedMatch, RecordedMatchPlayer, TeamSide,
};
use rusqlite::{params, Connection};
use serde_json::json;

#[allow(dead_code)]
mod v050 {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/target/orb-bench/storage_v050.rs"
    ));
}

// ---------------------------------------------------------------------------
// Temporary file-backed databases (never the real user database)
// ---------------------------------------------------------------------------

struct TempDb {
    dir: PathBuf,
    path: PathBuf,
}

impl TempDb {
    fn new(label: &str) -> Self {
        let safe: String = label
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let unique = format!(
            "orb-bench-{}-{}-{}",
            safe,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).expect("create temp benchmark dir");
        let path = dir.join("data.db");
        Self { dir, path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn wal_size(path: &Path) -> u64 {
    file_size(&sidecar(path, "-wal"))
}

// ---------------------------------------------------------------------------
// Synthetic datasets
// ---------------------------------------------------------------------------

struct Dataset {
    label: &'static str,
    players: usize,
    dodged: usize,
    recorded_matches: usize,
    match_cache: usize,
    list_players_limit: usize,
    recorded_limit: usize,
    match_batch: usize,
}

impl Dataset {
    fn small() -> Self {
        Self {
            label: "small",
            players: 500,
            dodged: 20,
            recorded_matches: 50,
            match_cache: 20,
            list_players_limit: 500,
            recorded_limit: 50,
            match_batch: 20,
        }
    }

    fn large() -> Self {
        Self {
            label: "large",
            players: 20_000,
            dodged: 200,
            recorded_matches: 500,
            match_cache: 200,
            list_players_limit: 500,
            recorded_limit: 200,
            match_batch: 20,
        }
    }

    fn preflight() -> Self {
        Self {
            label: "preflight",
            players: 100,
            dodged: 4,
            recorded_matches: 10,
            match_cache: 5,
            list_players_limit: 100,
            recorded_limit: 10,
            match_batch: 5,
        }
    }
}

/// Lowercase PUUID matching the production `observe_player` invariant.
fn synthetic_puuid(i: usize) -> String {
    format!("00000000-{:04x}-4000-8000-{:012x}", i % 65536, i)
}

fn lookup_indices(players: usize) -> Vec<usize> {
    (0..10)
        .map(|k| (k * players) / 10 % players)
        .collect::<Vec<_>>()
}

fn lookup_ids(players: usize) -> Vec<String> {
    lookup_indices(players)
        .into_iter()
        .enumerate()
        .map(|(k, i)| {
            let id = synthetic_puuid(i);
            match k % 3 {
                0 => id,
                1 => id.to_ascii_uppercase(),
                _ => format!("{}{}", id[..8].to_ascii_uppercase(), &id[8..]),
            }
        })
        .collect()
}

/// Deterministic match-details-like JSON payload (~200 KiB uncompressed).
fn build_match_payload() -> Vec<u8> {
    let players: Vec<_> = (0..10)
        .map(|p| {
            json!({
                "subject": format!("00000000-0000-4000-8000-{p:012x}"),
                "gameName": format!("P{p}"),
                "tagLine": "EUW",
                "teamId": if p < 5 { "Blue" } else { "Red" },
                "characterId": format!("agent-{p}"),
                "stats": {
                    "score": 4200 + p * 137,
                    "roundsPlayed": 25,
                    "kills": 16 + p,
                    "deaths": 14 - (p % 3),
                    "assists": 6 + (p % 4),
                    "headshots": 5 + p,
                    "bodyshots": 20 + p * 3,
                    "legshots": 1 + (p % 2),
                    "damageDealt": 2800 + p * 211,
                    "damageReceived": 2500 + p * 197
                }
            })
        })
        .collect();
    let rounds: Vec<_> = (0..25)
        .map(|r| {
            let events: Vec<_> = (0..40)
                .map(|e| {
                    json!({
                        "eventId": e,
                        "roundTime": 100 + e * 53 + r * 17,
                        "type": "Kill",
                        "actor": (e + r) % 10,
                        "victim": (e * 3 + r + 1) % 10,
                        "weapon": "Vandal",
                        "damage": 120 + (e * 7) % 80,
                        "location": {
                            "x": -5000 + e * 211 + r * 31,
                            "y": 3000 + e * 97 + r * 13
                        }
                    })
                })
                .collect();
            json!({
                "roundNum": r,
                "winningTeam": if r % 2 == 0 { "Blue" } else { "Red" },
                "roundResult": "Eliminated",
                "roundCeremony": "CeremonyDefault",
                "plantSite": if r % 3 == 0 { "A" } else { "B" },
                "plantRoundTime": 1000 + r * 137,
                "defuseRoundTime": 2000 + r * 211,
                "events": events
            })
        })
        .collect();
    serde_json::to_vec(&json!({
        "matchInfo": {
            "matchId": "synthetic-match",
            "mapId": "Ascent",
            "queueId": "competitive",
            "isCompleted": true
        },
        "players": players,
        "rounds": rounds
    }))
    .expect("serialize synthetic payload")
}

fn build_recorded_match_players(ds: &Dataset, m: usize) -> Vec<RecordedMatchPlayer> {
    (0..10)
        .map(|slot| {
            let pidx = (m * 13 + slot * 97) % ds.players;
            let riot_id = if (m + slot) % 5 == 0 {
                None
            } else {
                Some(format!("Player{pidx:05}#EU{:02}", pidx % 100))
            };
            RecordedMatchPlayer {
                puuid: synthetic_puuid(pidx),
                riot_id,
                incognito: Some(slot % 4 == 0),
                hide_account_level: Some(false),
                account_level: Some(100 + (slot as u32) * 10),
                team: if slot < 5 {
                    TeamSide::Blue
                } else {
                    TeamSide::Red
                },
                role: ParticipantRole::Player,
                is_self: slot == 0,
                character_id: format!("agent-{slot}"),
                recorded_tier: Some(15 + (slot as u32 % 8)),
                recorded_rr: Some(50),
                kills: Some(15),
                deaths: Some(12),
                assists: Some(5),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Unified API over v0.5.0 reference and current Storage
// ---------------------------------------------------------------------------

trait StorageApi: Sized {
    fn open(path: &Path) -> Result<Self, String>;
    fn shrink_memory(&self);
    fn load_settings(&self) -> Result<AppSettings, String>;
    fn save_settings(&self, settings: &AppSettings) -> Result<(), String>;
    fn get_player_record(&self, puuid: &str) -> Result<Option<orb::models::PlayerRecord>, String>;
    fn list_all_players(&self, limit: usize) -> Result<Vec<orb::models::PlayerRecord>, String>;
    fn list_dodged_players(&self) -> Result<Vec<orb::models::PlayerRecord>, String>;
    fn list_recorded_matches(&self, limit: usize) -> Result<Vec<RecordedMatch>, String>;
    fn get_match_payload(&self, match_id: &str) -> Result<Option<Vec<u8>>, String>;
    fn get_match_payloads_compressed_batch(
        &self,
        match_ids: &[&str],
    ) -> Result<HashMap<String, Vec<u8>>, String>;
    fn put_match_payload(
        &self,
        match_id: &str,
        queue_id: &str,
        started_at: i64,
        raw_json: &[u8],
        cached_at: i64,
    ) -> Result<(), String>;
    fn observe_player(
        &mut self,
        puuid: &str,
        game_name: &str,
        tag_line: &str,
        incognito: bool,
        seen_at: i64,
        track_renames: bool,
    ) -> Result<(), String>;
    fn set_dodge(
        &mut self,
        puuid: &str,
        note: &str,
        now: i64,
    ) -> Result<orb::models::DodgeEntry, String>;
    fn remove_dodge(&mut self, puuid: &str) -> Result<Option<orb::models::DodgeEntry>, String>;
    fn upsert_recorded_match(&mut self, rec: &RecordedMatch) -> Result<(), String>;
}

macro_rules! impl_storage_api {
    ($ty:ty) => {
        impl StorageApi for $ty {
            fn open(path: &Path) -> Result<Self, String> {
                <$ty>::open(path).map_err(|e| e.to_string())
            }
            fn shrink_memory(&self) {
                <$ty>::shrink_memory(self);
            }
            fn load_settings(&self) -> Result<AppSettings, String> {
                <$ty>::load_settings(self).map_err(|e| e.to_string())
            }
            fn save_settings(&self, settings: &AppSettings) -> Result<(), String> {
                <$ty>::save_settings(self, settings).map_err(|e| e.to_string())
            }
            fn get_player_record(
                &self,
                puuid: &str,
            ) -> Result<Option<orb::models::PlayerRecord>, String> {
                <$ty>::get_player_record(self, puuid).map_err(|e| e.to_string())
            }
            fn list_all_players(
                &self,
                limit: usize,
            ) -> Result<Vec<orb::models::PlayerRecord>, String> {
                <$ty>::list_all_players(self, limit).map_err(|e| e.to_string())
            }
            fn list_dodged_players(&self) -> Result<Vec<orb::models::PlayerRecord>, String> {
                <$ty>::list_dodged_players(self).map_err(|e| e.to_string())
            }
            fn list_recorded_matches(&self, limit: usize) -> Result<Vec<RecordedMatch>, String> {
                <$ty>::list_recorded_matches(self, limit).map_err(|e| e.to_string())
            }
            fn get_match_payload(&self, match_id: &str) -> Result<Option<Vec<u8>>, String> {
                <$ty>::get_match_payload(self, match_id).map_err(|e| e.to_string())
            }
            fn get_match_payloads_compressed_batch(
                &self,
                match_ids: &[&str],
            ) -> Result<HashMap<String, Vec<u8>>, String> {
                <$ty>::get_match_payloads_compressed_batch(self, match_ids)
                    .map_err(|e| e.to_string())
            }
            fn put_match_payload(
                &self,
                match_id: &str,
                queue_id: &str,
                started_at: i64,
                raw_json: &[u8],
                cached_at: i64,
            ) -> Result<(), String> {
                <$ty>::put_match_payload(self, match_id, queue_id, started_at, raw_json, cached_at)
                    .map_err(|e| e.to_string())
            }
            fn observe_player(
                &mut self,
                puuid: &str,
                game_name: &str,
                tag_line: &str,
                incognito: bool,
                seen_at: i64,
                track_renames: bool,
            ) -> Result<(), String> {
                <$ty>::observe_player(
                    self,
                    puuid,
                    game_name,
                    tag_line,
                    incognito,
                    seen_at,
                    track_renames,
                )
                .map_err(|e| e.to_string())
            }
            fn set_dodge(
                &mut self,
                puuid: &str,
                note: &str,
                now: i64,
            ) -> Result<orb::models::DodgeEntry, String> {
                <$ty>::set_dodge(self, puuid, note, now).map_err(|e| e.to_string())
            }
            fn remove_dodge(
                &mut self,
                puuid: &str,
            ) -> Result<Option<orb::models::DodgeEntry>, String> {
                <$ty>::remove_dodge(self, puuid).map_err(|e| e.to_string())
            }
            fn upsert_recorded_match(&mut self, rec: &RecordedMatch) -> Result<(), String> {
                <$ty>::upsert_recorded_match(self, rec).map_err(|e| e.to_string())
            }
        }
    };
}

impl_storage_api!(v050::Storage);
impl_storage_api!(orb::storage::Storage);

// ---------------------------------------------------------------------------
// Seeding and inspection
// ---------------------------------------------------------------------------

fn checkpoint_db(path: &Path) -> Result<CheckpointInfo, String> {
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;")
        .map_err(|e| e.to_string())?;
    let t0 = Instant::now();
    let busy: i64 = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(CheckpointInfo { ms, busy })
}

struct CheckpointInfo {
    ms: f64,
    busy: i64,
}

fn seed_database<S: StorageApi>(path: &Path, ds: &Dataset) -> S {
    // Create the schema via the storage implementation under test.
    let db = S::open(path).expect("open storage to create schema");
    drop(db);

    let mut conn = Connection::open(path).expect("open raw conn for seeding");
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;
        PRAGMA temp_store = MEMORY;
        PRAGMA cache_size = -1000;
        ",
    )
    .expect("seed pragmas");

    let tx = conn.transaction().expect("begin seed tx");
    {
        let mut ins_player = tx
            .prepare(
                "INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .expect("prepare player insert");
        let mut ins_hist = tx
            .prepare(
                "INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .expect("prepare hist insert");
        let mut ins_dodge = tx
            .prepare(
                "INSERT INTO dodge_list (puuid, reason, note, created_at, updated_at)
                 VALUES (?1, '', ?2, ?3, ?4)",
            )
            .expect("prepare dodge insert");

        let base_ts: i64 = 1_700_000_000;
        let dodge_step = (ds.players / ds.dodged).max(1);
        for i in 0..ds.players {
            let puuid = synthetic_puuid(i);
            let game_name = format!("Player{i:05}");
            let tag_line = format!("EU{:02}", i % 100);
            // Deterministic pseudo-shuffled last_seen_at so PK order != last_seen_at order.
            let seen_offset = ((i.wrapping_mul(7919)) % ds.players) as i64 * 60;
            let last_seen = base_ts + seen_offset;

            ins_player
                .execute(params![
                    &puuid,
                    &game_name,
                    &tag_line,
                    (i % 7 == 0) as i32,
                    last_seen
                ])
                .expect("insert player");

            // Current alias in history.
            ins_hist
                .execute(params![
                    &puuid,
                    &game_name,
                    &tag_line,
                    last_seen - 3600,
                    last_seen
                ])
                .expect("insert current hist");

            // 20% of players have 1-2 previous aliases.
            if i % 5 == 0 {
                ins_hist
                    .execute(params![
                        &puuid,
                        format!("OldName{i:05}"),
                        &tag_line,
                        last_seen - 86_400,
                        last_seen - 7_200
                    ])
                    .expect("insert old hist 1");
                if i % 10 == 0 {
                    ins_hist
                        .execute(params![
                            &puuid,
                            format!("Ancient{i:05}"),
                            "NA1",
                            last_seen - 172_800,
                            last_seen - 90_000
                        ])
                        .expect("insert old hist 2");
                }
            }

            if i % dodge_step == 0 && (i / dodge_step) < ds.dodged {
                let updated = base_ts + ((i * 31) % 100_000) as i64;
                ins_dodge
                    .execute(params![
                        &puuid,
                        format!("Synthetic dodge note #{i}"),
                        updated - 1000,
                        updated
                    ])
                    .expect("insert dodge");
            }
        }
    }

    {
        let mut ins_match = tx
            .prepare(
                "INSERT INTO recorded_matches (
                    match_id, self_puuid, self_riot_id, map_id, queue_id, server_label,
                    is_ffa, self_team, self_agent_id, outcome, ally_rounds, enemy_rounds,
                    self_kills, self_deaths, self_assists, started_at, finalized, roster_json
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            )
            .expect("prepare recorded_match insert");

        let self_puuid = synthetic_puuid(0);
        let base_ts: i64 = 1_700_000_000;
        for m in 0..ds.recorded_matches {
            let players = build_recorded_match_players(ds, m);
            let roster_json = serde_json::to_string(&players).expect("serialize roster");
            let started_at = base_ts + ((m.wrapping_mul(3571)) % ds.recorded_matches) as i64 * 1800;
            ins_match
                .execute(params![
                    format!("match-{m:05}"),
                    &self_puuid,
                    "SelfPlayer#EU00",
                    "Ascent",
                    "competitive",
                    "Frankfurt",
                    0i32,
                    "Blue",
                    "sova",
                    if m % 2 == 0 { "Win" } else { "Loss" },
                    13i64,
                    9i64,
                    18i64,
                    12i64,
                    7i64,
                    started_at,
                    1i32,
                    roster_json,
                ])
                .expect("insert recorded_match");
        }
    }

    {
        let raw_payload = build_match_payload();
        let compressed = zstd::bulk::compress(&raw_payload, 3).expect("zstd compress");
        let mut ins_cache = tx
            .prepare(
                "INSERT INTO match_cache (match_id, queue_id, started_at, payload_zstd, cached_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .expect("prepare match_cache insert");
        for i in 0..ds.match_cache {
            ins_cache
                .execute(params![
                    format!("cached-match-{i:04}"),
                    "competitive",
                    1_700_000_000i64 + i as i64 * 1800,
                    &compressed,
                    1_700_000_500i64 + i as i64 * 1800,
                ])
                .expect("insert match_cache");
        }
    }

    tx.commit().expect("commit seed tx");
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .expect("checkpoint seed");
    drop(conn);

    let db = S::open(path).expect("reopen storage");
    db.save_settings(&AppSettings::default())
        .expect("save settings");
    checkpoint_db(path).expect("checkpoint after settings");
    db
}

struct DbMetrics {
    sqlite_version: String,
    user_version: i32,
    page_size: i64,
    page_count: i64,
    freelist_count: i64,
    db_bytes: u64,
    wal_bytes: u64,
    indexes: Vec<(String, String, String)>,
}

fn read_db_metrics(path: &Path) -> DbMetrics {
    let conn = Connection::open(path).expect("open metrics conn");
    conn.execute_batch("PRAGMA busy_timeout = 5000;")
        .expect("busy timeout");
    let sqlite_version: String = conn
        .query_row("SELECT sqlite_version()", [], |r| r.get(0))
        .expect("sqlite_version");
    let user_version: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .expect("user_version");
    let page_size: i64 = conn
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .expect("page_size");
    let page_count: i64 = conn
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .expect("page_count");
    let freelist_count: i64 = conn
        .query_row("PRAGMA freelist_count", [], |r| r.get(0))
        .expect("freelist_count");
    let mut stmt = conn
        .prepare(
            "SELECT name, tbl_name, sql FROM sqlite_master
             WHERE type = 'index' AND sql IS NOT NULL ORDER BY tbl_name, name",
        )
        .expect("list indexes");
    let indexes = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .expect("query indexes")
        .map(|r| r.expect("index row"))
        .collect();
    drop(stmt);
    drop(conn);
    DbMetrics {
        sqlite_version,
        user_version,
        page_size,
        page_count,
        freelist_count,
        db_bytes: file_size(path),
        wal_bytes: wal_size(path),
        indexes,
    }
}

fn print_db_metrics(m: &DbMetrics) {
    println!("  sqlite_version : {}", m.sqlite_version);
    println!("  user_version   : {}", m.user_version);
    println!(
        "  db file        : {} bytes ({:.2} KiB) | wal={} bytes",
        m.db_bytes,
        m.db_bytes as f64 / 1024.0,
        m.wal_bytes
    );
    println!(
        "  pages          : {} x {} bytes (freelist={})",
        m.page_count, m.page_size, m.freelist_count
    );
    println!("  indexes:");
    for (name, tbl, sql) in &m.indexes {
        println!("    - {tbl}.{name}: {}", sql.replace('\n', " "));
    }
}

// ---------------------------------------------------------------------------
// Timing
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Stats {
    median_us: f64,
    p95_us: f64,
    min_us: f64,
    max_us: f64,
    mean_us: f64,
}

fn median_us_from_durations(mut samples: Vec<Duration>) -> f64 {
    samples.sort_unstable();
    let n = samples.len();
    if n == 0 {
        return 0.0;
    }
    let us = |d: Duration| d.as_secs_f64() * 1_000_000.0;
    if n % 2 == 1 {
        us(samples[n / 2])
    } else {
        (us(samples[n / 2 - 1]) + us(samples[n / 2])) / 2.0
    }
}

fn bench<R, F: FnMut() -> R>(warmup: usize, iters: usize, mut f: F) -> Stats {
    for _ in 0..warmup {
        let _ = black_box(f());
    }
    let mut samples: Vec<Duration> = Vec::with_capacity(iters);
    let mut total = Duration::ZERO;
    for _ in 0..iters {
        let t0 = Instant::now();
        let out = f();
        let elapsed = t0.elapsed();
        black_box(out);
        samples.push(elapsed);
        total += elapsed;
    }
    samples.sort_unstable();
    let to_us = |d: Duration| d.as_secs_f64() * 1_000_000.0;
    let median = if iters % 2 == 1 {
        to_us(samples[iters / 2])
    } else {
        (to_us(samples[iters / 2 - 1]) + to_us(samples[iters / 2])) / 2.0
    };
    let p95_idx = (((iters as f64) * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(iters - 1);
    Stats {
        median_us: median,
        p95_us: to_us(samples[p95_idx]),
        min_us: to_us(samples[0]),
        max_us: to_us(samples[iters - 1]),
        mean_us: to_us(total) / iters as f64,
    }
}

fn time_us<R, F: FnMut() -> R>(mut f: F) -> f64 {
    let t0 = Instant::now();
    let out = f();
    let elapsed = t0.elapsed();
    black_box(out);
    elapsed.as_secs_f64() * 1_000_000.0
}

fn print_stats(label: &str, s: &Stats) {
    println!(
        "  {label:<50} median={:9.1} us | p95={:9.1} us | min={:8.1} us | max={:9.1} us | mean={:9.1} us",
        s.median_us, s.p95_us, s.min_us, s.max_us, s.mean_us
    );
}

// ---------------------------------------------------------------------------
// Query plans (SQL mirrors the Storage methods at benchmark time)
// ---------------------------------------------------------------------------

fn capture_plan(conn: &Connection, label: &str, sql: &str) -> (String, Vec<String>) {
    let explain = format!("EXPLAIN QUERY PLAN {sql}");
    let mut stmt = conn.prepare(&explain).expect("prepare explain");
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(3))
        .expect("query explain")
        .map(|r| r.expect("plan row"))
        .collect::<Vec<_>>();
    (label.to_string(), rows)
}

fn collect_query_plans(path: &Path, ds: &Dataset, version: &str) -> Vec<(String, Vec<String>)> {
    let conn = Connection::open(path).expect("open plan conn");
    conn.execute_batch("PRAGMA busy_timeout = 5000;")
        .expect("busy timeout");
    let sample = synthetic_puuid(0);
    let other = synthetic_puuid(1);
    let keys_json = serde_json::to_string(&vec![sample.clone(), other.clone()]).unwrap();
    let keys_json_sql = keys_json.replace('\'', "''");
    let is_v050 = version == "v0.5.0";
    let mut plans = Vec::new();
    if is_v050 {
        plans.push(capture_plan(
            &conn,
            "get_player_record.base",
            &format!(
                "SELECT puuid, game_name, tag_line, last_incognito, last_seen_at \
                 FROM players WHERE LOWER(puuid) = '{sample}'"
            ),
        ));
        plans.push(capture_plan(
            &conn,
            "get_player_record.previous_aliases",
            &format!(
                "SELECT game_name, tag_line, first_seen_at, last_seen_at \
                 FROM riot_id_history WHERE puuid = '{sample}' \
                 AND NOT (game_name = 'Player00000' AND tag_line = 'EU00') \
                 ORDER BY last_seen_at DESC"
            ),
        ));
        plans.push(capture_plan(
            &conn,
            "get_player_record.dodge",
            &format!(
                "SELECT puuid, note, created_at, updated_at FROM dodge_list WHERE puuid = '{sample}'"
            ),
        ));
    } else {
        plans.push(capture_plan(
            &conn,
            "get_player_record.joined",
            &format!(
                "SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at, \
                        h.game_name, h.tag_line, h.first_seen_at, h.last_seen_at, \
                        d.note, d.created_at, d.updated_at \
                 FROM players p \
                 LEFT JOIN riot_id_history h \
                   ON h.puuid = p.puuid \
                  AND NOT (h.game_name = p.game_name AND h.tag_line = p.tag_line) \
                 LEFT JOIN dodge_list d ON d.puuid = p.puuid \
                 WHERE p.puuid = COALESCE((SELECT puuid FROM players WHERE puuid != lower(puuid) AND lower(puuid) = '{sample}' ORDER BY puuid LIMIT 1), '{sample}')"
            ),
        ));
    }
    plans.push(capture_plan(
        &conn,
        "list_all_players.base",
        &format!(
            "SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at, \
                    d.note, d.created_at, d.updated_at \
             FROM players p LEFT JOIN dodge_list d ON d.puuid = p.puuid \
             ORDER BY p.last_seen_at DESC, p.puuid ASC LIMIT {}",
            ds.list_players_limit
        ),
    ));
    if is_v050 {
        plans.push(capture_plan(
            &conn,
            "list_all_players.aliases_batch",
            &format!(
                "SELECT puuid, game_name, tag_line, first_seen_at, last_seen_at \
                 FROM riot_id_history WHERE puuid IN (SELECT value FROM json_each('{keys_json_sql}')) \
                 ORDER BY last_seen_at DESC"
            ),
        ));
    } else {
        plans.push(capture_plan(
            &conn,
            "list_all_players.aliases_batch",
            &format!(
                "SELECT puuid, game_name, tag_line, first_seen_at, last_seen_at \
                 FROM riot_id_history WHERE puuid IN (SELECT value FROM json_each('{keys_json_sql}'))"
            ),
        ));
    }
    if is_v050 {
        plans.push(capture_plan(
            &conn,
            "list_dodged_players",
            "SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at, \
                    d.note, d.created_at, d.updated_at \
             FROM dodge_list d JOIN players p ON p.puuid = d.puuid \
             ORDER BY d.updated_at DESC, p.puuid ASC",
        ));
    } else {
        plans.push(capture_plan(
            &conn,
            "list_dodged_players",
            "SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at, \
                    d.note, d.created_at, d.updated_at \
             FROM dodge_list d CROSS JOIN players p ON p.puuid = d.puuid \
             ORDER BY d.updated_at DESC, p.puuid ASC",
        ));
    }
    plans.push(capture_plan(
        &conn,
        "list_recorded_matches",
        &format!(
            "SELECT match_id, self_puuid, self_riot_id, map_id, queue_id, server_label, \
                    is_ffa, self_team, self_agent_id, outcome, ally_rounds, enemy_rounds, \
                    self_kills, self_deaths, self_assists, started_at, finalized, roster_json \
             FROM recorded_matches ORDER BY started_at DESC, match_id ASC, self_puuid ASC LIMIT {}",
            ds.recorded_limit
        ),
    ));
    if is_v050 {
        plans.push(capture_plan(
            &conn,
            "fill_missing_roster_names",
            &format!(
                "SELECT puuid, game_name, tag_line FROM players \
                 WHERE puuid IN (SELECT value FROM json_each('{keys_json_sql}'))"
            ),
        ));
    } else {
        plans.push(capture_plan(
            &conn,
            "fill_missing_roster_names",
            &format!(
                "SELECT puuid, game_name, tag_line FROM players \
                 WHERE puuid != lower(puuid) AND lower(puuid) IN (SELECT value FROM json_each('{keys_json_sql}'))"
            ),
        ));
    }
    if is_v050 {
        plans.push(capture_plan(
            &conn,
            "get_match_payloads_compressed_batch",
            "SELECT match_id, payload_zstd FROM match_cache \
             WHERE match_id IN ('cached-match-0001', 'cached-match-0002')",
        ));
    } else {
        plans.push(capture_plan(
            &conn,
            "get_match_payloads_compressed_batch",
            "SELECT match_id, payload_zstd FROM match_cache \
             WHERE match_id IN (SELECT value FROM json_each('[\"cached-match-0001\",\"cached-match-0002\"]'))",
        ));
    }
    plans.push(capture_plan(
        &conn,
        "get_match_payload",
        "SELECT payload_zstd FROM match_cache WHERE match_id = 'cached-match-0010'",
    ));
    plans.push(capture_plan(
        &conn,
        "load_settings",
        "SELECT value_json FROM settings WHERE key = 'app_settings'",
    ));
    plans
}

fn print_query_plans(path: &Path, ds: &Dataset, version: &str) {
    println!(
        "\n=== EXPLAIN QUERY PLAN (version={version}, dataset={}) ===",
        ds.label
    );
    for (label, rows) in collect_query_plans(path, ds, version) {
        println!("  [{label}]");
        for row in rows {
            println!("    - {row}");
        }
    }
}

// ---------------------------------------------------------------------------
// Read/write suites
// ---------------------------------------------------------------------------

struct WriteResult {
    stats: Stats,
    ops: usize,
    db_before: u64,
    db_after_checkpoint: u64,
    checkpoint_ms: f64,
}

struct SuiteResult {
    reads: Vec<(String, Stats)>,
    writes: Vec<(String, WriteResult)>,
    db_bytes: u64,
}

fn run_write_workload<F: FnMut()>(
    path: &Path,
    label: &'static str,
    warmup: usize,
    iters: usize,
    mut f: F,
) -> WriteResult {
    checkpoint_db(path).expect("pre-write checkpoint");
    let db_before = file_size(path);
    let stats = bench(warmup, iters, &mut f);
    let wal_before_checkpoint = wal_size(path);
    let cp = checkpoint_db(path).expect("post-write checkpoint");
    let db_after_checkpoint = file_size(path);
    let wal_after_checkpoint = wal_size(path);
    println!(
        "  {label:<50} median={:9.1} us | p95={:9.1} us | min={:8.1} us | max={:9.1} us | ops={} | db+{:>7} B ({:.0} B/op) | wal_before_cp={} B | checkpoint={:.2} ms (busy={}) | wal_after={} B",
        stats.median_us,
        stats.p95_us,
        stats.min_us,
        stats.max_us,
        warmup + iters,
        db_after_checkpoint.saturating_sub(db_before),
        (db_after_checkpoint.saturating_sub(db_before)) as f64 / (warmup + iters) as f64,
        wal_before_checkpoint,
        cp.ms,
        cp.busy,
        wal_after_checkpoint
    );
    WriteResult {
        stats,
        ops: warmup + iters,
        db_before,
        db_after_checkpoint,
        checkpoint_ms: cp.ms,
    }
}

fn base_recorded_match(ds: &Dataset) -> RecordedMatch {
    RecordedMatch {
        match_id: "bench-write-match".into(),
        self_puuid: synthetic_puuid(0),
        self_riot_id: "SelfPlayer#EU00".into(),
        map_id: "Ascent".into(),
        queue_id: "competitive".into(),
        server_label: "Frankfurt".into(),
        is_ffa: false,
        self_team: TeamSide::Blue,
        self_agent_id: "sova".into(),
        outcome: MatchOutcome::Win,
        ally_rounds: Some(13),
        enemy_rounds: Some(10),
        self_kills: Some(20),
        self_deaths: Some(14),
        self_assists: Some(6),
        self_rr_delta: None,
        started_at: 1_800_000_000,
        finalized: true,
        players: build_recorded_match_players(ds, 0),
    }
}

fn raw_cache_sweep(path: &Path, ds: &Dataset) {
    println!(
        "\n=== RAW PAGE-CACHE SWEEP (dataset={}, full scan aggregate; not Storage API) ===",
        ds.label
    );
    let sql = "SELECT COUNT(*), COALESCE(SUM(LENGTH(game_name) + LENGTH(tag_line) + last_seen_at), 0) FROM players";
    for kib in [1000, 8000, 20000] {
        let conn = Connection::open(path).expect("open cache conn");
        conn.execute_batch(&format!(
            "PRAGMA busy_timeout = 5000; PRAGMA cache_size = -{kib}; PRAGMA temp_store = MEMORY;"
        ))
        .expect("cache pragmas");
        let mut cold = Vec::new();
        for _ in 0..5 {
            conn.execute_batch("PRAGMA shrink_memory;")
                .expect("shrink_memory");
            cold.push(Duration::from_secs_f64(
                time_us(|| {
                    let _: (i64, i64) = conn
                        .query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
                        .expect("aggregate");
                }) / 1_000_000.0,
            ));
        }
        let mut warm = Vec::new();
        for _ in 0..20 {
            warm.push(Duration::from_secs_f64(
                time_us(|| {
                    let _: (i64, i64) = conn
                        .query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
                        .expect("aggregate");
                }) / 1_000_000.0,
            ));
        }
        println!(
            "  cache_size=-{kib}KiB : cold_median={:8.1} us | warm_median={:8.1} us",
            median_us_from_durations(cold),
            median_us_from_durations(warm)
        );
    }
}

fn run_suite<S: StorageApi>(version: &'static str, ds: &Dataset) -> SuiteResult {
    let tmp = TempDb::new(&format!("{}-{}", version, ds.label));
    let path = tmp.path().to_path_buf();
    let db = seed_database::<S>(&path, ds);

    println!("\n==============================================================================");
    println!(
        "VERSION {version} | DATASET {} (players={}, dodged={}, matches={}, cache={})",
        ds.label, ds.players, ds.dodged, ds.recorded_matches, ds.match_cache
    );
    println!("==============================================================================");

    let cp = checkpoint_db(&path).expect("initial checkpoint");
    let metrics = read_db_metrics(&path);
    println!("  initial checkpoint: {:.2} ms (busy={})", cp.ms, cp.busy);
    print_db_metrics(&metrics);
    if ds.players >= 20_000 {
        print_query_plans(&path, ds, version);
    }

    println!("\n=== READ BENCHMARKS ===");
    let ids = lookup_ids(ds.players);
    let mut reads = Vec::new();

    for id in &ids {
        assert!(db.get_player_record(id).expect("lookup").is_some());
    }
    let mut idx = 0usize;
    let s = bench(20, 100, || {
        let id = &ids[idx % ids.len()];
        idx += 1;
        db.get_player_record(id)
    });
    print_stats("get_player_record (1 lookup, mixed-case input)", &s);
    reads.push(("get_player_record(1)".to_string(), s));

    let s = bench(5, 30, || {
        let mut out = Vec::with_capacity(ids.len());
        for id in &ids {
            out.push(db.get_player_record(id));
        }
        out
    });
    print_stats("get_player_record x10 (full lobby)", &s);
    reads.push(("get_player_record x10".to_string(), s));

    assert_eq!(
        db.list_all_players(ds.list_players_limit)
            .expect("list_all_players")
            .len(),
        ds.list_players_limit
    );
    let s = bench(5, 30, || db.list_all_players(ds.list_players_limit));
    print_stats(&format!("list_all_players({})", ds.list_players_limit), &s);
    reads.push(("list_all_players".to_string(), s));

    assert_eq!(
        db.list_dodged_players().expect("list_dodged").len(),
        ds.dodged
    );
    let s = bench(10, 100, || db.list_dodged_players());
    print_stats("list_dodged_players()", &s);
    reads.push(("list_dodged_players".to_string(), s));

    assert_eq!(
        db.list_recorded_matches(ds.recorded_limit)
            .expect("list_recorded")
            .len(),
        ds.recorded_limit
    );
    let s = bench(5, 30, || db.list_recorded_matches(ds.recorded_limit));
    print_stats(&format!("list_recorded_matches({})", ds.recorded_limit), &s);
    reads.push(("list_recorded_matches".to_string(), s));

    let batch_ids_owned: Vec<String> = (0..ds.match_batch)
        .map(|i| format!("cached-match-{i:04}"))
        .collect();
    let batch_ids: Vec<&str> = batch_ids_owned.iter().map(String::as_str).collect();
    assert_eq!(
        db.get_match_payloads_compressed_batch(&batch_ids)
            .expect("batch")
            .len(),
        ds.match_batch
    );
    let s = bench(10, 100, || {
        db.get_match_payloads_compressed_batch(&batch_ids)
    });
    print_stats(
        &format!("get_match_payloads_compressed_batch({})", ds.match_batch),
        &s,
    );
    reads.push(("get_match_payloads_compressed_batch".to_string(), s));

    assert!(db
        .get_match_payload("cached-match-0010")
        .expect("payload")
        .is_some());
    let s = bench(10, 100, || db.get_match_payload("cached-match-0010"));
    print_stats("get_match_payload(1, includes zstd decode)", &s);
    reads.push(("get_match_payload".to_string(), s));

    let settings = AppSettings::default();
    assert_eq!(db.load_settings().expect("settings"), settings);
    let s = bench(20, 100, || db.load_settings());
    print_stats("load_settings()", &s);
    reads.push(("load_settings".to_string(), s));

    // Connection/SQLite-cache cold vs warm.
    println!("\n=== CACHE COLD vs WARM ===");
    let mut cold_lookup = Vec::new();
    for _ in 0..5 {
        db.shrink_memory();
        cold_lookup.push(Duration::from_secs_f64(
            time_us(|| db.get_player_record(&ids[0])) / 1_000_000.0,
        ));
    }
    let warm_lookup = bench(10, 50, || db.get_player_record(&ids[0]));
    println!(
        "  get_player_record cold(after shrink_memory) median={:8.1} us | warm median={:8.1} us",
        median_us_from_durations(cold_lookup),
        warm_lookup.median_us
    );
    let mut cold_list = Vec::new();
    for _ in 0..3 {
        db.shrink_memory();
        cold_list.push(Duration::from_secs_f64(
            time_us(|| db.list_all_players(ds.list_players_limit)) / 1_000_000.0,
        ));
    }
    let warm_list = bench(5, 30, || db.list_all_players(ds.list_players_limit));
    println!(
        "  list_all_players cold(after shrink_memory)  median={:8.1} us | warm median={:8.1} us",
        median_us_from_durations(cold_list),
        warm_list.median_us
    );
    drop(db);
    let t_open = Instant::now();
    let mut db = S::open(&path).expect("reopen storage");
    let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;
    let t_first = Instant::now();
    let first = db.get_player_record(&ids[0]).expect("first lookup");
    let first_lookup_ms = t_first.elapsed().as_secs_f64() * 1000.0;
    assert!(first.is_some());
    println!(
        "  fresh open existing db: {:.3} ms | first get_player_record after open: {:.3} ms",
        open_ms, first_lookup_ms
    );

    if ds.players >= 20_000 {
        raw_cache_sweep(&path, ds);
    }

    println!("\n=== WRITE BENCHMARKS (checkpoint before/after each workload) ===");
    let mut writes = Vec::new();

    let mut w_ts: i64 = 1_800_000_000;
    let mut step: usize = 0;
    let wr = run_write_workload(
        &path,
        "observe_player update existing (renames=true)",
        10,
        100,
        || {
            step += 1;
            w_ts += 1;
            let pidx = (step * 97) % ds.players;
            let id = synthetic_puuid(pidx);
            db.observe_player(&id, "UpdatedName", "EUW", false, w_ts, true)
                .expect("observe update rename");
        },
    );
    writes.push(("observe_player update rename".to_string(), wr));

    let wr = run_write_workload(
        &path,
        "observe_player update existing (renames=false)",
        10,
        100,
        || {
            step += 1;
            w_ts += 1;
            let pidx = (step * 97) % ds.players;
            let id = synthetic_puuid(pidx);
            db.observe_player(&id, "UpdatedName", "EUW", false, w_ts, false)
                .expect("observe update no rename");
        },
    );
    writes.push(("observe_player update no-rename".to_string(), wr));

    let mut new_idx = ds.players + 1000;
    let wr = run_write_workload(
        &path,
        "observe_player insert new (renames=true)",
        10,
        200,
        || {
            new_idx += 1;
            w_ts += 1;
            let id = synthetic_puuid(new_idx);
            db.observe_player(&id, "BrandNewPlayer", "NA1", false, w_ts, true)
                .expect("observe insert");
        },
    );
    writes.push(("observe_player insert new".to_string(), wr));

    let dodge_step = (ds.players / ds.dodged).max(1);
    let mut dodge_idx = 777 % ds.players;
    if dodge_idx % dodge_step == 0 {
        dodge_idx = (dodge_idx + 1) % ds.players;
    }
    let dodge_puuid = synthetic_puuid(dodge_idx);
    let wr = run_write_workload(&path, "set_dodge + remove_dodge roundtrip", 5, 50, || {
        w_ts += 1;
        db.set_dodge(&dodge_puuid, "Bench note", w_ts)
            .expect("set_dodge");
        db.remove_dodge(&dodge_puuid).expect("remove_dodge");
    });
    writes.push(("set_dodge+remove_dodge".to_string(), wr));

    let mut rec = base_recorded_match(ds);
    let mut m_idx = 0usize;
    let wr = run_write_workload(
        &path,
        "upsert_recorded_match insert (10-player roster)",
        5,
        50,
        || {
            m_idx += 1;
            w_ts += 1;
            rec.match_id = format!("bench-write-match-{m_idx:06}");
            rec.started_at = w_ts;
            db.upsert_recorded_match(&rec)
                .expect("upsert_recorded_match");
        },
    );
    writes.push(("upsert_recorded_match insert".to_string(), wr));

    let raw_payload = build_match_payload();
    let mut c_idx = 0usize;
    let wr = run_write_workload(
        &path,
        "put_match_payload insert (zstd level 3)",
        2,
        20,
        || {
            c_idx += 1;
            w_ts += 1;
            let id = format!("bench-cached-match-{c_idx:05}");
            db.put_match_payload(&id, "competitive", w_ts, &raw_payload, w_ts + 1)
                .expect("put_match_payload");
        },
    );
    writes.push(("put_match_payload insert".to_string(), wr));

    let wr = run_write_workload(&path, "save_settings (single row upsert)", 10, 100, || {
        db.save_settings(&settings).expect("save_settings");
    });
    writes.push(("save_settings".to_string(), wr));

    if version == "current" && ds.players >= 20_000 {
        analyze_plan_experiment(&path);
    }

    drop(db);
    SuiteResult {
        reads,
        writes,
        db_bytes: metrics.db_bytes,
    }
}

fn analyze_plan_experiment(path: &Path) {
    println!("\n=== ANALYZE PLAN EXPERIMENT (current large, post-measurement) ===");
    let conn = Connection::open(path).expect("open analyze conn");
    conn.execute_batch("PRAGMA busy_timeout = 5000;")
        .expect("busy timeout");
    let dodged_sql = "SELECT p.puuid, p.game_name, p.tag_line, p.last_incognito, p.last_seen_at, \
                      d.note, d.created_at, d.updated_at \
                      FROM dodge_list d CROSS JOIN players p ON p.puuid = d.puuid \
                      ORDER BY d.updated_at DESC, p.puuid ASC";
    let before = capture_plan(&conn, "list_dodged_players.before_analyze", dodged_sql);
    let t0 = Instant::now();
    conn.execute_batch("ANALYZE;").expect("analyze");
    let analyze_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let after = capture_plan(&conn, "list_dodged_players.after_analyze", dodged_sql);
    println!("  ANALYZE duration: {:.2} ms", analyze_ms);
    println!("  before ANALYZE: {:?}", before.1);
    println!("  after ANALYZE : {:?}", after.1);
}

fn print_read_comparison(ds: &str, base: &SuiteResult, cur: &SuiteResult) {
    println!("\n--- READ MEDIAN COMPARISON: {ds} (current vs v0.5.0) ---");
    for (label, b) in &base.reads {
        if let Some((_, c)) = cur.reads.iter().find(|(l, _)| l == label) {
            println!(
                "  {label:<40} v0.5.0={:9.1} us  current={:9.1} us  ratio={:.2}x",
                b.median_us,
                c.median_us,
                c.median_us / b.median_us
            );
        }
    }
}

fn print_write_comparison(ds: &str, base: &SuiteResult, cur: &SuiteResult) {
    println!("\n--- WRITE MEDIAN / GROWTH COMPARISON: {ds} (current vs v0.5.0) ---");
    for (label, b) in &base.writes {
        if let Some((_, c)) = cur.writes.iter().find(|(l, _)| l == label) {
            let b_growth = b.db_after_checkpoint.saturating_sub(b.db_before) as f64 / b.ops as f64;
            let c_growth = c.db_after_checkpoint.saturating_sub(c.db_before) as f64 / c.ops as f64;
            println!(
                "  {label:<34} median v0.5.0={:9.1} us current={:9.1} us ({:.2}x) | growth v0.5.0={:6.0} B/op current={:6.0} B/op | ckpt v0.5.0={:5.2} ms current={:5.2} ms",
                b.stats.median_us,
                c.stats.median_us,
                c.stats.median_us / b.stats.median_us,
                b_growth,
                c_growth,
                b.checkpoint_ms,
                c.checkpoint_ms
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Migration: exact v0.5.0 database -> current Storage::open
// ---------------------------------------------------------------------------

fn bench_lobby_writes() {
    use orb::storage::{PlayerObservation, Storage};
    let ds = Dataset::large();
    let old = TempDb::new("lobby-v050");
    let new = TempDb::new("lobby-current");
    let mut baseline = seed_database::<v050::Storage>(old.path(), &ds);
    let mut current = seed_database::<Storage>(new.path(), &ds);
    let ids: Vec<_> = (0..10).map(|i| synthetic_puuid(i * 1901)).collect();
    let mut timestamp = 1_800_000_000;
    let sequential = bench(10, 101, || {
        timestamp += 1;
        for id in &ids {
            baseline.observe_player(id, "Updated", "EU", false, timestamp, true).unwrap();
        }
    });
    let mut rows: Vec<_> = ids.iter().map(|id| PlayerObservation {
        puuid: id, game_name: "Updated", tag_line: "EU", incognito: Some(false),
        seen_at: 1_800_000_000,
    }).collect();
    let batched = bench(10, 101, || {
        for row in &mut rows { row.seen_at += 1; }
        current.observe_players(&rows, true).unwrap();
    });
    for id in &ids {
        assert_eq!(baseline.get_player_record(id).unwrap(), current.get_player_record(id).unwrap());
    }
    println!("Lobby writes (10): v0.5.0 {:.1} us, current {:.1} us", sequential.median_us, batched.median_us);
}

fn bench_migration() {
    println!("\n==============================================================================");
    println!("MIGRATION TEST: v0.5.0 schema/database -> current Storage::open");
    println!("==============================================================================");
    let ds = Dataset::large();
    let tmp = TempDb::new("migration");
    let path = tmp.path();

    let seeded = seed_database::<v050::Storage>(path, &ds);
    drop(seeded);
    let before = read_db_metrics(path);
    println!(
        "  before: user_version={} db_bytes={} indexes={}",
        before.user_version,
        before.db_bytes,
        before.indexes.len()
    );
    println!(
        "  before indexes: {:?}",
        before
            .indexes
            .iter()
            .map(|(name, tbl, _)| format!("{tbl}.{name}"))
            .collect::<Vec<_>>()
    );

    // Baseline: opening an existing v0.5.0 database with v0.5.0 (no migration).
    let t0 = Instant::now();
    let vdb = v050::Storage::open(path).expect("v0.5.0 reopen");
    let baseline_open_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let ids = lookup_ids(ds.players);
    let expected_records: Vec<_> = ids
        .iter()
        .map(|id| vdb.get_player_record(id).expect("v050 lookup"))
        .collect();
    let expected_all = vdb
        .list_all_players(ds.list_players_limit)
        .expect("v050 list all");
    let expected_dodged = vdb.list_dodged_players().expect("v050 dodged");
    let expected_matches = vdb
        .list_recorded_matches(ds.recorded_limit)
        .expect("v050 recorded");
    let expected_settings = vdb.load_settings().expect("v050 settings");
    drop(vdb);
    println!(
        "  v0.5.0 baseline open existing db: {:.3} ms",
        baseline_open_ms
    );

    // Current Storage opens and migrates in place.
    let t0 = Instant::now();
    let cdb = orb::storage::Storage::open(path).expect("current open/migrate");
    let migrate_open_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let migrate_wal_bytes = wal_size(path);
    let migrate_cp = checkpoint_db(path).expect("post-migration checkpoint");
    let after = read_db_metrics(path);
    println!(
        "  current open+migrate: {:.3} ms | wal_after_migrate={} B | post-migrate checkpoint={:.2} ms",
        migrate_open_ms, migrate_wal_bytes, migrate_cp.ms
    );
    println!(
        "  after : user_version={} db_bytes={} (delta={:+} B, {:.2}%)",
        after.user_version,
        after.db_bytes,
        after.db_bytes as i64 - before.db_bytes as i64,
        (after.db_bytes as f64 / before.db_bytes.max(1) as f64 - 1.0) * 100.0
    );
    println!(
        "  after indexes: {:?}",
        after
            .indexes
            .iter()
            .map(|(name, tbl, _)| format!("{tbl}.{name}"))
            .collect::<Vec<_>>()
    );

    let actual_records: Vec<_> = ids
        .iter()
        .map(|id| cdb.get_player_record(id).expect("current lookup"))
        .collect();
    let actual_all = cdb
        .list_all_players(ds.list_players_limit)
        .expect("current list all");
    let actual_dodged = cdb.list_dodged_players().expect("current dodged");
    let actual_matches = cdb
        .list_recorded_matches(ds.recorded_limit)
        .expect("current recorded");
    let actual_settings = cdb.load_settings().expect("current settings");
    assert_eq!(expected_records, actual_records, "player records preserved");
    assert_eq!(expected_all, actual_all, "list_all_players preserved");
    assert_eq!(expected_dodged, actual_dodged, "dodge list preserved");
    assert_eq!(
        expected_matches, actual_matches,
        "recorded matches preserved"
    );
    assert_eq!(expected_settings, actual_settings, "settings preserved");
    let payload = cdb
        .get_match_payload("cached-match-0001")
        .expect("current payload")
        .expect("payload exists");
    assert!(!payload.is_empty());
    drop(cdb);

    let conn = Connection::open(path).expect("open check conn");
    let quick_check: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .expect("quick_check");
    let player_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM players", [], |r| r.get(0))
        .expect("count players");
    let match_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM recorded_matches", [], |r| r.get(0))
        .expect("count matches");
    println!(
        "  verification: quick_check={} players={} recorded_matches={} preserved=true",
        quick_check, player_count, match_count
    );
}

// ---------------------------------------------------------------------------
// Preflight warm-up (allocator / zstd / statement caches)
// ---------------------------------------------------------------------------

fn preflight_warmup<S: StorageApi>() {
    let ds = Dataset::preflight();
    let tmp = TempDb::new("preflight");
    let path = tmp.path().to_path_buf();
    let mut db = seed_database::<S>(&path, &ds);
    let ids = lookup_ids(ds.players);
    let batch_ids_owned: Vec<String> = (0..ds.match_batch)
        .map(|i| format!("cached-match-{i:04}"))
        .collect();
    let batch_ids: Vec<&str> = batch_ids_owned.iter().map(String::as_str).collect();
    let settings = AppSettings::default();
    for _ in 0..20 {
        let _ = db.get_player_record(&ids[0]);
        let _ = db.list_all_players(ds.list_players_limit);
        let _ = db.list_dodged_players();
        let _ = db.list_recorded_matches(ds.recorded_limit);
        let _ = db.get_match_payloads_compressed_batch(&batch_ids);
        let _ = db.load_settings();
    }
    for _ in 0..100 {
        let _ = db.get_match_payload("cached-match-0000");
    }
    let _ = db.save_settings(&settings);
    let _ = db.observe_player(
        &synthetic_puuid(999_999),
        "Preflight",
        "EUW",
        false,
        1,
        true,
    );
    drop(db);
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[test]
#[ignore = "Synthetic SQLite storage benchmark; run with --ignored --nocapture"]
fn bench_storage_suite() {
    let payload = build_match_payload();
    let compressed = zstd::bulk::compress(&payload, 3).expect("compress payload");
    println!("=== ORB SQLITE STORAGE BENCHMARK ===");
    println!(
        "  synthetic match payload: {} B raw -> {} B zstd(3) ({:.1}% ratio)",
        payload.len(),
        compressed.len(),
        compressed.len() as f64 / payload.len() as f64 * 100.0
    );
    println!("  temp dir: {}", std::env::temp_dir().display());

    preflight_warmup::<v050::Storage>();
    preflight_warmup::<orb::storage::Storage>();

    for ds in [Dataset::small(), Dataset::large()] {
        let base = run_suite::<v050::Storage>("v0.5.0", &ds);
        let cur = run_suite::<orb::storage::Storage>("current", &ds);
        print_read_comparison(ds.label, &base, &cur);
        print_write_comparison(ds.label, &base, &cur);
        println!(
            "\n--- DB FOOTPRINT: {} ---\n  v0.5.0: db={} B | current: db={} B (delta={:+} B, {:.2}%)",
            ds.label,
            base.db_bytes,
            cur.db_bytes,
            cur.db_bytes as i64 - base.db_bytes as i64,
            (cur.db_bytes as f64 / base.db_bytes.max(1) as f64 - 1.0) * 100.0
        );
    }

    bench_lobby_writes();
    bench_migration();
}
