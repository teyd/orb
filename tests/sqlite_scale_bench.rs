//! Reproducible 5,000 matches / 50,000 players SQLite scale benchmark.
//!
//! Measures Match History filter latencies (median / p95), `EXPLAIN QUERY PLAN`,
//! WAL growth & checkpoint time, DB file size, and SQLite/process memory footprint
//! on a temporary file-backed WAL database (never touches `%LOCALAPPDATA%\Orb\data.db`).
//!
//! Run with:
//! `cargo test --test sqlite_scale_bench -- --nocapture`

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use orb::filter::{
    AgentRelation, CmpOp, DateFilter, DodgeFilter, FilterRule, MatchFilterQuery, NumericMetric,
    PartyBucket, PlayerRelation, SetOp, compile_match_filter,
};
use orb::models::{MatchOutcome, ParticipantRole, RecordedMatchPlayer, TeamSide};
use orb::storage::Storage;
use rusqlite::{Connection, params};

const PLAYER_COUNT: usize = 50_000;
const DODGED_COUNT: usize = 500;
const MATCH_COUNT: usize = 5_000;
const BASE_TS: i64 = 1_760_000_000;

struct TempBenchDb {
    dir: PathBuf,
    path: PathBuf,
}

impl TempBenchDb {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "orb-scale-bench-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("create temp bench dir");
        let path = dir.join("scale_5k_50k.db");
        Self { dir, path }
    }
}

impl Drop for TempBenchDb {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn wal_size(path: &Path) -> u64 {
    let mut os = path.as_os_str().to_os_string();
    os.push("-wal");
    file_size(&PathBuf::from(os))
}

fn synthetic_puuid(i: usize) -> String {
    format!("00000000-{:04x}-4000-8000-{:012x}", i % 65536, i)
}

fn seed_50k_players_5k_matches(path: &Path) -> Duration {
    let t0 = Instant::now();
    // Ensure schema is initialized via Storage::open first.
    {
        let _storage = Storage::open(path).expect("init schema");
    }

    let mut conn = Connection::open(path).expect("open raw conn for bulk seed");
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
    )
    .unwrap();

    let maps = [
        "/Game/Maps/Triad/Triad",     // Haven
        "/Game/Maps/Ascent/Ascent",   // Ascent
        "/Game/Maps/Duality/Duality", // Bind
        "/Game/Maps/Bonsai/Bonsai",   // Split
        "/Game/Maps/Port/Port",       // Icebox
        "/Game/Maps/Foxtrot/Foxtrot", // Breeze
        "/Game/Maps/Canyon/Canyon",   // Fracture
        "/Game/Maps/Pitt/Pitt",       // Pearl
        "/Game/Maps/Jam/Jam",         // Lotus
        "/Game/Maps/Juliett/Juliett", // Sunset
    ];
    let queues = [
        "competitive",
        "unrated",
        "swiftplay",
        "deathmatch",
        "spikerush",
    ];
    let agents = [
        "add6443a-41bd-e414-f6ad-e58d267f4e95", // Jett
        "a3bfb853-43b2-7238-a4f1-ad90e9e46bcc", // Reyna
        "8e253930-4c05-31dd-1b6c-968525494517", // Omen
        "569fdd95-4d10-43ab-ca70-79becc718b46", // Sage
        "320b2a48-4d9b-a075-30f1-1f93a9b638fa", // Sova
        "117ed9e3-49f3-6512-3ccf-0cada7e3823b", // Cypher
        "f94c3b30-42be-e959-889c-5aa313dba261", // Raze
        "22697a3d-45bf-8dd7-4fec-84a9e28c69d7", // Chamber
        "707eab51-4836-f488-046a-cda6bf494859", // Viper
        "6f2a04ca-43e0-be17-7f36-b3908627744d", // Skye
    ];

    let tx = conn.transaction().unwrap();
    {
        let mut p_stmt = tx
            .prepare(
                "INSERT INTO players (puuid, game_name, tag_line, last_incognito, last_seen_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .unwrap();
        let mut a_stmt = tx
            .prepare(
                "INSERT INTO riot_id_history (puuid, game_name, tag_line, first_seen_at, last_seen_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .unwrap();
        let mut d_stmt = tx
            .prepare(
                "INSERT INTO dodge_list (puuid, note, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .unwrap();

        for i in 0..PLAYER_COUNT {
            let puuid = synthetic_puuid(i);
            let name = format!("Player{i:05}");
            let tag = format!("EU{:02}", i % 100);
            let seen = BASE_TS - (i as i64) * 30;
            p_stmt
                .execute(params![puuid, name, tag, i32::from(i % 10 == 0), seen])
                .unwrap();
            if i % 5 == 0 {
                a_stmt
                    .execute(params![
                        puuid,
                        format!("Old{i:05}"),
                        "OLD",
                        seen - 86400,
                        seen - 3600
                    ])
                    .unwrap();
            }
            if i < DODGED_COUNT {
                d_stmt
                    .execute(params![puuid, format!("Dodge note {i}"), seen - 500, seen])
                    .unwrap();
            }
        }
    }

    {
        let mut m_stmt = tx
            .prepare(
                "INSERT INTO recorded_matches (
                    match_id, self_puuid, self_riot_id, map_id, queue_id, server_label,
                    is_ffa, self_team, self_agent_id, outcome, ally_rounds, enemy_rounds,
                    self_kills, self_deaths, self_assists, started_at, finalized, roster_json,
                    self_party_size
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 1, ?17, ?18)",
            )
            .unwrap();
        let mut mp_stmt = tx
            .prepare(
                "INSERT INTO recorded_match_players (
                    match_id, self_puuid, player_puuid, riot_id, incognito, team,
                    is_ally, is_self, character_id, kills, deaths, assists, party_id
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )
            .unwrap();

        let self_puuid = synthetic_puuid(0);
        for m in 0..MATCH_COUNT {
            let match_id = format!("match-{m:05}");
            let map_id = maps[m % maps.len()];
            let queue_id = queues[m % queues.len()];
            let self_agent = agents[m % agents.len()];
            let is_ot = m % 12 == 0;
            let (outcome, outcome_str, ally_r, enemy_r) = if m % 40 == 0 {
                (MatchOutcome::Remake, "Remake", 1u32, 1u32)
            } else if is_ot {
                (MatchOutcome::Win, "Win", 14u32, 12u32)
            } else if m % 2 == 0 {
                (MatchOutcome::Win, "Win", 13u32, 8u32)
            } else {
                (MatchOutcome::Loss, "Loss", 9u32, 13u32)
            };
            let self_kills = 10 + (m % 22) as u32;
            let self_deaths = 8 + (m % 14) as u32;
            let self_assists = 3 + (m % 9) as u32;
            let started_at = BASE_TS - (m as i64) * 3600;
            let party_size: i64 = match m % 5 {
                0 => 1,
                1 => 2,
                2 => 3,
                3 => 5,
                _ => 2,
            };

            let mut players = Vec::with_capacity(10);
            for slot in 0..10usize {
                let pidx = if slot == 0 {
                    0
                } else {
                    (m * 17 + slot * 101) % PLAYER_COUNT
                };
                let puuid = synthetic_puuid(pidx);
                let riot_id = format!("Player{pidx:05}#EU{:02}", pidx % 100);
                let team = if slot < 5 {
                    TeamSide::Blue
                } else {
                    TeamSide::Red
                };
                let agent = if slot == 0 {
                    self_agent
                } else {
                    agents[(m + slot) % agents.len()]
                };
                let party_id = if (slot as i64) < party_size {
                    Some(format!("party-{m}"))
                } else {
                    None
                };
                let k = if slot == 0 { self_kills } else { 12 };
                let d = if slot == 0 { self_deaths } else { 12 };
                let a = if slot == 0 { self_assists } else { 5 };
                players.push(RecordedMatchPlayer {
                    puuid,
                    riot_id: Some(riot_id),
                    incognito: Some(false),
                    hide_account_level: Some(false),
                    account_level: Some(120),
                    team,
                    role: ParticipantRole::Player,
                    is_self: slot == 0,
                    character_id: agent.to_string(),
                    recorded_tier: Some(18),
                    recorded_rr: Some(50),
                    kills: Some(k),
                    deaths: Some(d),
                    assists: Some(a),
                    party_id,
                });
            }
            let roster_json = serde_json::to_string(&players).unwrap();
            let _ = outcome;
            m_stmt
                .execute(params![
                    match_id,
                    self_puuid,
                    "Player00000#EU00",
                    map_id,
                    queue_id,
                    "Frankfurt",
                    0i32,
                    "Blue",
                    self_agent,
                    outcome_str,
                    ally_r as i64,
                    enemy_r as i64,
                    self_kills as i64,
                    self_deaths as i64,
                    self_assists as i64,
                    started_at,
                    roster_json,
                    party_size,
                ])
                .unwrap();

            for (slot, p) in players.iter().enumerate() {
                let team_str = if slot < 5 { "Blue" } else { "Red" };
                mp_stmt
                    .execute(params![
                        match_id,
                        self_puuid,
                        p.puuid,
                        p.riot_id.as_deref().unwrap_or(""),
                        0i32,
                        team_str,
                        i32::from(slot < 5),
                        i32::from(slot == 0),
                        p.character_id,
                        p.kills.unwrap_or(0) as i64,
                        p.deaths.unwrap_or(0) as i64,
                        p.assists.unwrap_or(0) as i64,
                        p.party_id.as_deref().unwrap_or(""),
                    ])
                    .unwrap();
            }
        }
    }
    tx.commit().unwrap();
    t0.elapsed()
}

fn measure_ms(iters: usize, mut f: impl FnMut()) -> (f64, f64) {
    // Warmup
    for _ in 0..3 {
        f();
    }
    let mut times = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t = Instant::now();
        f();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.total_cmp(b));
    let med = times[times.len() / 2];
    let p95 = times[((times.len() as f64 * 0.95).floor() as usize).min(times.len() - 1)];
    (med, p95)
}

fn explain_query_plan(path: &Path, query: &MatchFilterQuery, now: i64) -> String {
    let conn = Connection::open(path).unwrap();
    orb::storage::Storage::install_search_functions(&conn).unwrap();
    let compiled = compile_match_filter(query, false, now);
    let sql = format!(
        "EXPLAIN QUERY PLAN SELECT m.match_id FROM recorded_matches AS m WHERE {} ORDER BY m.started_at DESC LIMIT {}",
        compiled.where_sql, query.limit
    );
    let mut stmt = conn.prepare(&sql).unwrap();
    let rows = stmt
        .query_map(rusqlite::params_from_iter(compiled.params.iter()), |r| {
            r.get::<_, String>(3)
        })
        .unwrap();
    rows.filter_map(|r| r.ok()).collect::<Vec<_>>().join(" | ")
}

#[test]
fn sqlite_5k_matches_50k_players_scale_benchmark() {
    let db = TempBenchDb::new();
    let seed_dur = seed_50k_players_5k_matches(&db.path);
    let wal_before = wal_size(&db.path);
    let db_before = file_size(&db.path);

    let storage = Storage::open(&db.path).expect("open Storage");
    let ckpt_start = Instant::now();
    {
        let raw = Connection::open(&db.path).unwrap();
        raw.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }
    let ckpt_ms = ckpt_start.elapsed().as_secs_f64() * 1000.0;
    let db_after = file_size(&db.path);
    let wal_after = wal_size(&db.path);

    let (page_count, page_size): (i64, i64) = {
        let raw = Connection::open(&db.path).unwrap();
        let pc: i64 = raw
            .query_row("PRAGMA page_count;", [], |r| r.get(0))
            .unwrap();
        let ps: i64 = raw
            .query_row("PRAGMA page_size;", [], |r| r.get(0))
            .unwrap();
        (pc, ps)
    };

    let queries: Vec<(&str, f64, MatchFilterQuery)> = vec![
        (
            "Unfiltered recent (limit 150)",
            50.0,
            MatchFilterQuery {
                rules: vec![],
                quick_text: String::new(),
                limit: 150,
                offset: 0,
                ..Default::default()
            },
        ),
        (
            "Ranked wins on Haven",
            40.0,
            MatchFilterQuery {
                rules: vec![
                    FilterRule::Queue {
                        op: SetOp::IsAnyOf,
                        queue_ids: vec!["competitive".into()],
                        labels: vec!["Ranked".into()],
                    },
                    FilterRule::Outcome {
                        op: SetOp::IsAnyOf,
                        outcomes: vec![MatchOutcome::Win],
                    },
                    FilterRule::Map {
                        op: SetOp::IsAnyOf,
                        map_ids: vec!["/Game/Maps/Triad/Triad".into()],
                        labels: vec!["Haven".into()],
                    },
                ],
                quick_text: String::new(),
                limit: 150,
                offset: 0,
                ..Default::default()
            },
        ),
        (
            "Jett games with 20+ kills",
            40.0,
            MatchFilterQuery {
                rules: vec![
                    FilterRule::Agent {
                        relation: AgentRelation::Me,
                        op: SetOp::IsAnyOf,
                        agent_ids: vec!["add6443a-41bd-e414-f6ad-e58d267f4e95".into()],
                        labels: vec!["Jett".into()],
                    },
                    FilterRule::Numeric {
                        metric: NumericMetric::Kills,
                        op: CmpOp::Gte(20.0),
                    },
                ],
                quick_text: String::new(),
                limit: 150,
                offset: 0,
                ..Default::default()
            },
        ),
        (
            "Flagged players in last 30d",
            60.0,
            MatchFilterQuery {
                rules: vec![
                    FilterRule::Dodge(DodgeFilter::AnyDodged),
                    FilterRule::Date(DateFilter::LastDays(30)),
                ],
                quick_text: String::new(),
                limit: 150,
                offset: 0,
                ..Default::default()
            },
        ),
        (
            "Overtime Duo matches",
            40.0,
            MatchFilterQuery {
                rules: vec![
                    FilterRule::Overtime(true),
                    FilterRule::Party {
                        op: SetOp::IsAnyOf,
                        buckets: vec![PartyBucket::Duo],
                    },
                ],
                quick_text: String::new(),
                limit: 150,
                offset: 0,
                ..Default::default()
            },
        ),
        (
            "Quick text player search",
            80.0,
            MatchFilterQuery {
                rules: vec![],
                quick_text: "Player00123".into(),
                limit: 150,
                offset: 0,
                ..Default::default()
            },
        ),
        (
            "Player filter (ally/rename)",
            120.0,
            MatchFilterQuery {
                rules: vec![FilterRule::Player {
                    relation: PlayerRelation::WithAlly,
                    query: "Player00101".into(),
                }],
                quick_text: String::new(),
                limit: 150,
                offset: 0,
                ..Default::default()
            },
        ),
    ];

    println!("\n=== SQLite Scale Benchmark (5,000 matches / 50,000 players) ===");
    println!(
        "Seed time: {:.1} ms | DB size: {:.2} MiB (before ckpt {:.2} MiB) | WAL before ckpt: {:.2} MiB | WAL after ckpt: {} B | Checkpoint: {:.2} ms | Pages: {} x {} B",
        seed_dur.as_secs_f64() * 1000.0,
        db_after as f64 / (1024.0 * 1024.0),
        db_before as f64 / (1024.0 * 1024.0),
        wal_before as f64 / (1024.0 * 1024.0),
        wal_after,
        ckpt_ms,
        page_count,
        page_size
    );
    println!("| Query | Target p95 | Measured Median | Measured p95 | Matches | Query Plan |");
    println!("| --- | ---: | ---: | ---: | ---: | --- |");

    for (label, target_p95_ms, q) in &queries {
        let mut last_count = 0usize;
        let (med, p95) = measure_ms(21, || {
            let (stats, rows) = storage.query_match_history(q, false, BASE_TS).unwrap();
            last_count = stats.total_matches;
            assert!(rows.len() <= q.limit);
        });
        let plan = explain_query_plan(&db.path, q, BASE_TS);
        println!(
            "| {label} | <= {target_p95_ms:.0} ms | {med:.2} ms | {p95:.2} ms | {last_count} | `{plan}` |"
        );
    }

    // Measure Insights aggregation on all 5,000 matches
    let insights_query = MatchFilterQuery::default();
    let mut insights_decided = 0usize;
    let (ins_med, ins_p95) = measure_ms(11, || {
        let ins = storage
            .query_history_insights(&insights_query, false, BASE_TS)
            .unwrap();
        insights_decided = ins.decided_games;
        assert!(ins.decided_games > 0);
        assert!(!ins.maps.is_empty());
        assert!(!ins.agents.is_empty());
    });
    println!(
        "| query_history_insights (all 5k) | <= 120 ms | {ins_med:.2} ms | {ins_p95:.2} ms | {insights_decided} | `maps + agents + teammates` |"
    );

    // Measure directory lookups on 50,000 players
    let (list_p_med, list_p_p95) = measure_ms(15, || {
        let rows = storage.list_all_players(500).unwrap();
        assert_eq!(rows.len(), 500);
    });
    let (list_d_med, list_d_p95) = measure_ms(15, || {
        let rows = storage.list_dodged_players().unwrap();
        assert_eq!(rows.len(), DODGED_COUNT);
    });
    println!(
        "| list_all_players(500) @ 50k | <= 30 ms | {list_p_med:.2} ms | {list_p_p95:.2} ms | 500 | `idx_players_last_seen` |"
    );
    println!(
        "| list_dodged_players() @ 500 | <= 20 ms | {list_d_med:.2} ms | {list_d_p95:.2} ms | {DODGED_COUNT} | `dodge_list JOIN players` |"
    );

    storage.shrink_memory();
    let (sqlite_mem_cur, sqlite_mem_peak) = unsafe {
        (
            rusqlite::ffi::sqlite3_memory_used(),
            rusqlite::ffi::sqlite3_memory_highwater(0),
        )
    };
    println!(
        "SQLite heap RAM: current {:.2} MiB (after shrink_memory) | peak {:.2} MiB",
        sqlite_mem_cur as f64 / (1024.0 * 1024.0),
        sqlite_mem_peak as f64 / (1024.0 * 1024.0),
    );
}
