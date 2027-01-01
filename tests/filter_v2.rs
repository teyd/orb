//! Filter System v2 integration tests:
//! - Serde roundtrip for all `FilterRule` / `HistorySort` / `MatchFilterQuery` types
//! - `parse_history_sort` natural phrases, `sort:...`, `sort by ...`, quoted preservation
//! - SQLite `ORDER BY` before `LIMIT`/`OFFSET` with NULLS LAST and stable ties
//! - Exact SQL vs in-memory parity for Server, RR delta, Assists, Deaths, all sort modes,
//!   and pagination
//! - Player PUUID / alias / legacy mixed-case PUUID matching and Streamer Mode masking

use orb::filter::{
    AgentRelation, CmpOp, DateFilter, DodgeFilter, FilterRule, HistorySort, MatchFilterQuery,
    NumericMetric, PartyBucket, PlayerRelation, SetOp, filter_matches_in_memory_at,
    parse_history_sort, parse_query_bar,
};
use orb::models::{MatchOutcome, ParticipantRole, RecordedMatch, RecordedMatchPlayer, TeamSide};
use orb::riot::static_data::StaticCatalog;
use orb::storage::Storage;

const NOW_TS: i64 = 1_760_100_000;

#[allow(clippy::too_many_arguments)]
fn make_match(
    match_id: &str,
    self_puuid: &str,
    started_at: i64,
    server_label: &str,
    outcome: MatchOutcome,
    kills: Option<u32>,
    deaths: Option<u32>,
    assists: Option<u32>,
    rr_delta: Option<i32>,
    players: Vec<RecordedMatchPlayer>,
) -> RecordedMatch {
    RecordedMatch {
        match_id: match_id.into(),
        self_puuid: self_puuid.into(),
        self_riot_id: "Nova#EUW".into(),
        map_id: "/game/maps/triad/triad".into(),
        queue_id: "competitive".into(),
        server_label: server_label.into(),
        is_ffa: false,
        self_team: TeamSide::Blue,
        self_agent_id: "add6443a-41bd-e414-f6ad-e58d267f4e95".into(),
        outcome,
        ally_rounds: Some(if outcome == MatchOutcome::Win { 13 } else { 9 }),
        enemy_rounds: Some(if outcome == MatchOutcome::Win { 9 } else { 13 }),
        self_kills: kills,
        self_deaths: deaths,
        self_assists: assists,
        self_rr_delta: rr_delta,
        started_at,
        finalized: outcome != MatchOutcome::Unknown,
        players,
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn make_player(
    puuid: &str,
    riot_id: Option<&str>,
    incognito: Option<bool>,
    team: TeamSide,
    is_self: bool,
    role: ParticipantRole,
    character_id: &str,
    party_id: Option<&str>,
) -> RecordedMatchPlayer {
    RecordedMatchPlayer {
        puuid: puuid.into(),
        riot_id: riot_id.map(str::to_string),
        incognito,
        hide_account_level: Some(false),
        account_level: Some(100),
        team,
        role,
        is_self,
        character_id: character_id.into(),
        recorded_tier: Some(19),
        recorded_rr: Some(50),
        kills: Some(15),
        deaths: Some(12),
        assists: Some(6),
        party_id: party_id.map(str::to_string),
    }
}

fn assert_sql_memory_parity(
    db: &Storage,
    all_matches: &[RecordedMatch],
    query: &MatchFilterQuery,
    streamer_mode: bool,
) {
    let catalog = StaticCatalog::default();
    let (sql_stats, sql_rows) = db
        .query_match_history(query, streamer_mode, NOW_TS)
        .expect("SQL query failed");
    let (mem_stats, mem_rows) =
        filter_matches_in_memory_at(all_matches, query, &catalog, streamer_mode, NOW_TS);

    assert_eq!(sql_stats, mem_stats, "stats mismatch for query {query:?}");
    let sql_ids: Vec<(&str, &str)> = sql_rows
        .iter()
        .map(|m| (m.match_id.as_str(), m.self_puuid.as_str()))
        .collect();
    let mem_ids: Vec<(&str, &str)> = mem_rows
        .iter()
        .map(|m| (m.match_id.as_str(), m.self_puuid.as_str()))
        .collect();
    assert_eq!(
        sql_ids, mem_ids,
        "row order/set mismatch for query {query:?}"
    );
}

#[test]
fn filter_types_and_query_serde_json_roundtrip() {
    assert_eq!(HistorySort::default(), HistorySort::Newest);
    assert_eq!(HistorySort::Newest.label(), "Newest");
    assert_eq!(HistorySort::Oldest.label(), "Oldest");
    assert_eq!(HistorySort::Kills.label(), "Highest Kills");
    assert_eq!(HistorySort::Kd.label(), "Best K/D");
    assert_eq!(HistorySort::Rr.label(), "Highest RR");

    let query = MatchFilterQuery {
        active_match_id: None,
        rules: vec![
            FilterRule::Date(DateFilter::LastDays(7)),
            FilterRule::Date(DateFilter::After(1_700_000_000)),
            FilterRule::Date(DateFilter::Before(1_800_000_000)),
            FilterRule::Map {
                op: SetOp::IsAnyOf,
                map_ids: vec!["/game/maps/triad/triad".into()],
                labels: vec!["Haven".into()],
            },
            FilterRule::Queue {
                op: SetOp::IsNoneOf,
                queue_ids: vec!["deathmatch".into()],
                labels: vec!["Deathmatch".into()],
            },
            FilterRule::Server {
                op: SetOp::IsAnyOf,
                servers: vec!["Frankfurt".into(), "Paris".into()],
            },
            FilterRule::Agent {
                relation: AgentRelation::Enemy,
                op: SetOp::IsAnyOf,
                agent_ids: vec!["a3bfb853-43b2-7238-a4f1-ad90e9e46bcc".into()],
                labels: vec!["Reyna".into()],
            },
            FilterRule::Player {
                relation: PlayerRelation::WithAlly,
                query: "Buddy#EUW".into(),
            },
            FilterRule::Outcome {
                op: SetOp::IsAnyOf,
                outcomes: vec![MatchOutcome::Win, MatchOutcome::Draw],
            },
            FilterRule::Account {
                op: SetOp::IsAnyOf,
                accounts: vec!["Nova#EUW".into()],
            },
            FilterRule::Dodge(DodgeFilter::EnemyDodged),
            FilterRule::Party {
                op: SetOp::IsAnyOf,
                buckets: vec![PartyBucket::Duo, PartyBucket::Trio],
            },
            FilterRule::Numeric {
                metric: NumericMetric::Kd,
                op: CmpOp::Gte(1.5),
            },
            FilterRule::Numeric {
                metric: NumericMetric::Kills,
                op: CmpOp::Gte(20.0),
            },
            FilterRule::Numeric {
                metric: NumericMetric::Deaths,
                op: CmpOp::Lte(10.0),
            },
            FilterRule::Numeric {
                metric: NumericMetric::Assists,
                op: CmpOp::Gte(8.0),
            },
            FilterRule::Numeric {
                metric: NumericMetric::ScoreDiff,
                op: CmpOp::Lte(3.0),
            },
            FilterRule::Numeric {
                metric: NumericMetric::Rr,
                op: CmpOp::Gte(20.0),
            },
            FilterRule::Overtime(true),
            FilterRule::DecidedTeamOnly,
        ],
        quick_text: "hello".into(),
        sort: HistorySort::Rr,
        limit: 75,
        offset: 10,
    };

    let json = serde_json::to_string(&query).expect("serialize MatchFilterQuery");
    let decoded: MatchFilterQuery =
        serde_json::from_str(&json).expect("deserialize MatchFilterQuery");
    assert_eq!(decoded, query);

    // Backwards compatibility: missing `sort` defaults to `HistorySort::Newest`.
    let legacy_json = r#"{"rules":[],"quick_text":"","limit":50,"offset":0}"#;
    let legacy: MatchFilterQuery = serde_json::from_str(legacy_json).expect("deserialize legacy");
    assert_eq!(legacy.sort, HistorySort::Newest);
}

#[test]
fn parse_history_sort_handles_natural_phrases_directives_and_quotes() {
    let catalog = StaticCatalog::default();

    let cases = [
        (
            "ranked wins highest kills",
            Some(HistorySort::Kills),
            "ranked wins",
        ),
        ("best kd on Haven", Some(HistorySort::Kd), "on Haven"),
        ("Jett games best k/d", Some(HistorySort::Kd), "Jett games"),
        (
            "highest rr last 7 days",
            Some(HistorySort::Rr),
            "last 7 days",
        ),
        ("oldest first ranked", Some(HistorySort::Oldest), "ranked"),
        (
            "newest first duo wins",
            Some(HistorySort::Newest),
            "duo wins",
        ),
        ("sort:kills ranked", Some(HistorySort::Kills), "ranked"),
        ("sort:kd Haven", Some(HistorySort::Kd), "Haven"),
        ("sort:rr", Some(HistorySort::Rr), ""),
        ("sort:oldest", Some(HistorySort::Oldest), ""),
        ("sort:newest", Some(HistorySort::Newest), ""),
        (
            "sort by kills on Haven",
            Some(HistorySort::Kills),
            "on Haven",
        ),
        (
            "order by highest rr ranked",
            Some(HistorySort::Rr),
            "ranked",
        ),
        ("ranked wins on Haven", None, "ranked wins on Haven"),
        ("sort:unknown ranked", None, "sort:unknown ranked"),
        (
            r#"with "Highest Kills" oldest first"#,
            Some(HistorySort::Oldest),
            r#"with "Highest Kills""#,
        ),
    ];

    for (input, expected_sort, expected_rest) in cases {
        let (sort, rest) = parse_history_sort(input);
        assert_eq!(sort, expected_sort, "sort mismatch for `{input}`");
        assert_eq!(rest, expected_rest, "rest mismatch for `{input}`");
    }

    // Pipeline with `parse_query_bar` (signature unchanged):
    let (sort, rest) = parse_history_sort(
        "ranked wins on Frankfurt server 10+ assists under 12 deaths 20+ rr highest rr",
    );
    assert_eq!(sort, Some(HistorySort::Rr));
    let (rules, quick) = parse_query_bar(&rest, &catalog);
    assert!(
        quick.is_empty(),
        "unexpected leftover quick_text: `{quick}`"
    );
    assert!(rules.iter().any(|r| matches!(r, FilterRule::Server { op: SetOp::IsAnyOf, servers } if servers == &["Frankfurt"])));
    assert!(rules.iter().any(|r| matches!(r, FilterRule::Numeric { metric: NumericMetric::Assists, op: CmpOp::Gte(v) } if (*v - 10.0).abs() < 1e-6)));
    assert!(rules.iter().any(|r| matches!(r, FilterRule::Numeric { metric: NumericMetric::Deaths, op: CmpOp::Lte(v) } if (*v - 12.0).abs() < 1e-6)));
    assert!(rules.iter().any(|r| matches!(r, FilterRule::Numeric { metric: NumericMetric::Rr, op: CmpOp::Gte(v) } if (*v - 20.0).abs() < 1e-6)));
}

#[test]
fn sql_sort_before_limit_with_stable_ties_and_memory_parity() {
    let mut db = Storage::open_in_memory().unwrap();

    // Matches designed to test:
    // - Ties on started_at (m-tie-a vs m-tie-b)
    // - Ties on kills (25 kills across two timestamps)
    // - 0 deaths K/D (10 / 0 => 10.0, higher than 25 / 10 => 2.5)
    // - Negative, zero, positive, and None RR delta
    // - None kills / None deaths sorting LAST
    let matches = vec![
        make_match(
            "m-oldest",
            "self-a",
            1_000,
            "Frankfurt",
            MatchOutcome::Win,
            Some(25),
            Some(10),
            Some(4),
            Some(28),
            vec![],
        ),
        make_match(
            "m-tie-b",
            "self-a",
            2_000,
            "Paris",
            MatchOutcome::Loss,
            Some(25),
            Some(10),
            Some(9),
            Some(-18),
            vec![],
        ),
        make_match(
            "m-tie-a",
            "self-a",
            2_000,
            "London",
            MatchOutcome::Win,
            Some(10),
            Some(0),
            Some(12),
            Some(0),
            vec![],
        ),
        make_match(
            "m-mid",
            "self-a",
            3_000,
            "Frankfurt",
            MatchOutcome::Win,
            Some(18),
            Some(9),
            Some(2),
            Some(28),
            vec![],
        ),
        make_match(
            "m-newest-nulls",
            "self-a",
            4_000,
            "",
            MatchOutcome::Unknown,
            None,
            None,
            None,
            None,
            vec![],
        ),
    ];

    for m in &matches {
        db.upsert_recorded_match(m).unwrap();
    }

    // 1. Newest: m-newest-nulls (4000), m-mid (3000), m-tie-a (2000, 'a'<'b'), m-tie-b (2000), m-oldest (1000)
    let q_newest = MatchFilterQuery {
        sort: HistorySort::Newest,
        limit: 10,
        ..Default::default()
    };
    let (stats, rows) = db.query_match_history(&q_newest, false, NOW_TS).unwrap();
    assert_eq!(stats.total_matches, 5);
    assert_eq!(
        rows.iter().map(|m| m.match_id.as_str()).collect::<Vec<_>>(),
        vec!["m-newest-nulls", "m-mid", "m-tie-a", "m-tie-b", "m-oldest"]
    );
    assert_sql_memory_parity(&db, &matches, &q_newest, false);

    // 2. Oldest: m-oldest, m-tie-a, m-tie-b, m-mid, m-newest-nulls
    let q_oldest = MatchFilterQuery {
        sort: HistorySort::Oldest,
        limit: 10,
        ..Default::default()
    };
    let (_, rows) = db.query_match_history(&q_oldest, false, NOW_TS).unwrap();
    assert_eq!(
        rows.iter().map(|m| m.match_id.as_str()).collect::<Vec<_>>(),
        vec!["m-oldest", "m-tie-a", "m-tie-b", "m-mid", "m-newest-nulls"]
    );
    assert_sql_memory_parity(&db, &matches, &q_oldest, false);

    // 3. Kills: 25 (ts 2000: m-tie-b), 25 (ts 1000: m-oldest), 18 (m-mid), 10 (m-tie-a), None (m-newest-nulls)
    let q_kills = MatchFilterQuery {
        sort: HistorySort::Kills,
        limit: 10,
        ..Default::default()
    };
    let (_, rows) = db.query_match_history(&q_kills, false, NOW_TS).unwrap();
    assert_eq!(
        rows.iter().map(|m| m.match_id.as_str()).collect::<Vec<_>>(),
        vec!["m-tie-b", "m-oldest", "m-mid", "m-tie-a", "m-newest-nulls"]
    );
    assert_sql_memory_parity(&db, &matches, &q_kills, false);

    // 4. Kd: 10/1=10.0 (m-tie-a), 25/10=2.5 (m-tie-b, ts 2000), 25/10=2.5 (m-oldest, ts 1000), 18/9=2.0 (m-mid), None (m-newest-nulls)
    let q_kd = MatchFilterQuery {
        sort: HistorySort::Kd,
        limit: 10,
        ..Default::default()
    };
    let (_, rows) = db.query_match_history(&q_kd, false, NOW_TS).unwrap();
    assert_eq!(
        rows.iter().map(|m| m.match_id.as_str()).collect::<Vec<_>>(),
        vec!["m-tie-a", "m-tie-b", "m-oldest", "m-mid", "m-newest-nulls"]
    );
    assert_sql_memory_parity(&db, &matches, &q_kd, false);

    // 5. Rr: +28 (m-mid, ts 3000), +28 (m-oldest, ts 1000), 0 (m-tie-a), -18 (m-tie-b), None (m-newest-nulls)
    let q_rr = MatchFilterQuery {
        sort: HistorySort::Rr,
        limit: 10,
        ..Default::default()
    };
    let (_, rows) = db.query_match_history(&q_rr, false, NOW_TS).unwrap();
    assert_eq!(
        rows.iter().map(|m| m.match_id.as_str()).collect::<Vec<_>>(),
        vec!["m-mid", "m-oldest", "m-tie-a", "m-tie-b", "m-newest-nulls"]
    );
    assert_sql_memory_parity(&db, &matches, &q_rr, false);

    // 6. Sort MUST run BEFORE LIMIT/OFFSET, while aggregate stats reflect all 5 matches!
    let q_paged = MatchFilterQuery {
        sort: HistorySort::Kills,
        limit: 2,
        offset: 1,
        ..Default::default()
    };
    let (paged_stats, paged_rows) = db.query_match_history(&q_paged, false, NOW_TS).unwrap();
    assert_eq!(paged_stats.total_matches, 5);
    assert_eq!(
        paged_rows
            .iter()
            .map(|m| m.match_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m-oldest", "m-mid"]
    );
    assert_sql_memory_parity(&db, &matches, &q_paged, false);
}

#[test]
fn domain_filters_server_rr_assists_deaths_have_full_sql_memory_parity() {
    let mut db = Storage::open_in_memory().unwrap();
    let matches = vec![
        make_match(
            "m1",
            "self-a",
            1_000,
            "Frankfurt",
            MatchOutcome::Win,
            Some(22),
            Some(8),
            Some(11),
            Some(24),
            vec![],
        ),
        make_match(
            "m2",
            "self-a",
            2_000,
            "Paris",
            MatchOutcome::Loss,
            Some(14),
            Some(18),
            Some(3),
            Some(-19),
            vec![],
        ),
        make_match(
            "m3",
            "self-a",
            3_000,
            "London",
            MatchOutcome::Win,
            Some(16),
            Some(10),
            Some(7),
            Some(15),
            vec![],
        ),
        make_match(
            "m4",
            "self-a",
            4_000,
            "",
            MatchOutcome::Draw,
            Some(12),
            Some(12),
            Some(5),
            None,
            vec![],
        ),
    ];
    for m in &matches {
        db.upsert_recorded_match(m).unwrap();
    }

    assert_eq!(
        db.history_domains()
            .unwrap()
            .servers
            .into_iter()
            .collect::<Vec<_>>(),
        vec!["Frankfurt", "London", "Paris"]
    );

    let queries = vec![
        // Server IsAnyOf (case-insensitive + trimmed)
        MatchFilterQuery {
            rules: vec![FilterRule::Server {
                op: SetOp::IsAnyOf,
                servers: vec![" frankfurt ".into(), "LONDON".into()],
            }],
            ..Default::default()
        },
        // Server IsNoneOf (excludes empty server_label too)
        MatchFilterQuery {
            rules: vec![FilterRule::Server {
                op: SetOp::IsNoneOf,
                servers: vec!["Frankfurt".into()],
            }],
            ..Default::default()
        },
        // RR >= 20
        MatchFilterQuery {
            rules: vec![FilterRule::Numeric {
                metric: NumericMetric::Rr,
                op: CmpOp::Gte(20.0),
            }],
            ..Default::default()
        },
        // RR <= -10 (negative threshold, excludes None)
        MatchFilterQuery {
            rules: vec![FilterRule::Numeric {
                metric: NumericMetric::Rr,
                op: CmpOp::Lte(-10.0),
            }],
            ..Default::default()
        },
        // Assists >= 7
        MatchFilterQuery {
            rules: vec![FilterRule::Numeric {
                metric: NumericMetric::Assists,
                op: CmpOp::Gte(7.0),
            }],
            ..Default::default()
        },
        // Deaths <= 10
        MatchFilterQuery {
            rules: vec![FilterRule::Numeric {
                metric: NumericMetric::Deaths,
                op: CmpOp::Lte(10.0),
            }],
            ..Default::default()
        },
        // Combined Server + Deaths + Assists + Sort by RR
        MatchFilterQuery {
            rules: vec![
                FilterRule::Server {
                    op: SetOp::IsAnyOf,
                    servers: vec!["Frankfurt".into(), "London".into()],
                },
                FilterRule::Numeric {
                    metric: NumericMetric::Deaths,
                    op: CmpOp::Lte(10.0),
                },
                FilterRule::Numeric {
                    metric: NumericMetric::Assists,
                    op: CmpOp::Gte(7.0),
                },
            ],
            sort: HistorySort::Rr,
            ..Default::default()
        },
    ];

    for q in &queries {
        assert_sql_memory_parity(&db, &matches, q, false);
    }

    // Spot-check exact results for key queries:
    let (_, srv_in) = db.query_match_history(&queries[0], false, NOW_TS).unwrap();
    assert_eq!(
        srv_in
            .iter()
            .map(|m| m.match_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m3", "m1"]
    );

    let (_, srv_not) = db.query_match_history(&queries[1], false, NOW_TS).unwrap();
    assert_eq!(
        srv_not
            .iter()
            .map(|m| m.match_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m3", "m2"]
    );

    let (_, rr_neg) = db.query_match_history(&queries[3], false, NOW_TS).unwrap();
    assert_eq!(
        rr_neg
            .iter()
            .map(|m| m.match_id.as_str())
            .collect::<Vec<_>>(),
        vec!["m2"]
    );
}

#[test]
fn player_puuid_alias_and_streamer_mode_masking() {
    let mut db = Storage::open_in_memory().unwrap();

    // Seed a visible ally with rename history, an incognito enemy with rename history,
    // and an unknown-incognito (None) ally.
    db.observe_player("ALLY-VIS-PUUID", "OldBuddy", "EUW", false, 500, true)
        .unwrap();
    db.observe_player("ALLY-VIS-PUUID", "NewBuddy", "EUW", false, 900, true)
        .unwrap();
    db.observe_player("ENEMY-INC-PUUID", "OldShadow", "EUW", true, 500, true)
        .unwrap();
    db.observe_player("ENEMY-INC-PUUID", "SecretEnemy", "EUW", true, 900, true)
        .unwrap();
    db.observe_player("ALLY-UNK-PUUID", "UnknownFlag", "EUW", false, 900, true)
        .unwrap();

    let m_main = make_match(
        "m-players",
        "self-a",
        2_000,
        "Frankfurt",
        MatchOutcome::Win,
        Some(20),
        Some(10),
        Some(6),
        Some(21),
        vec![
            make_player(
                "self-a",
                Some("Nova#EUW"),
                Some(false),
                TeamSide::Blue,
                true,
                ParticipantRole::Player,
                "jett",
                Some("p1"),
            ),
            make_player(
                "ALLY-VIS-PUUID",
                Some("NewBuddy#EUW"),
                Some(false),
                TeamSide::Blue,
                false,
                ParticipantRole::Player,
                "omen",
                Some("p1"),
            ),
            make_player(
                "ALLY-UNK-PUUID",
                Some("UnknownFlag#EUW"),
                None,
                TeamSide::Blue,
                false,
                ParticipantRole::Player,
                "sova",
                None,
            ),
            make_player(
                "ENEMY-INC-PUUID",
                Some("SecretEnemy#EUW"),
                Some(true),
                TeamSide::Red,
                false,
                ParticipantRole::Player,
                "reyna",
                None,
            ),
            make_player(
                "COACH-PUUID",
                Some("CoachName#EUW"),
                Some(false),
                TeamSide::Blue,
                false,
                ParticipantRole::Coach,
                "sage",
                None,
            ),
        ],
    );
    db.upsert_recorded_match(&m_main).unwrap();

    let mut coached = m_main.clone();
    coached.match_id = "coached".into();
    coached.players[0].role = ParticipantRole::Coach;
    let mut insights_db = Storage::open_in_memory().unwrap();
    insights_db.upsert_recorded_match(&coached).unwrap();
    insights_db.upsert_recorded_match(&m_main).unwrap();
    let insights = insights_db
        .query_history_insights(&MatchFilterQuery::default(), true, NOW_TS)
        .unwrap();
    assert_eq!(insights.decided_games, 1);
    assert_eq!(insights.teammates.len(), 1);
    assert_eq!(insights.teammates[0].display_name, "NewBuddy#EUW");
    assert_eq!(insights.teammates[0].duo_games, 1);

    // 1. Visible ally matches by current Riot ID, PUUID (case-insensitive), AND old alias even with streamer_mode = true.
    for q_str in [
        "NewBuddy#EUW",
        "ally-vis-puuid",
        "ALLY-VIS-PUUID",
        "OldBuddy#EUW",
    ] {
        let q = MatchFilterQuery {
            rules: vec![FilterRule::Player {
                relation: PlayerRelation::WithAlly,
                query: q_str.into(),
            }],
            ..Default::default()
        };
        let (stats, rows) = db.query_match_history(&q, true, NOW_TS).unwrap();
        assert_eq!(
            stats.total_matches, 1,
            "visible ally should match `{q_str}` in streamer mode"
        );
        assert_eq!(rows[0].match_id, "m-players");
    }

    // 2. Incognito enemy MUST NOT match by Riot ID, PUUID, OR old alias when streamer_mode = true!
    for q_str in ["SecretEnemy#EUW", "enemy-inc-puuid", "OldShadow#EUW"] {
        let q = MatchFilterQuery {
            rules: vec![FilterRule::Player {
                relation: PlayerRelation::AgainstEnemy,
                query: q_str.into(),
            }],
            ..Default::default()
        };
        let (stats_masked, _) = db.query_match_history(&q, true, NOW_TS).unwrap();
        assert_eq!(
            stats_masked.total_matches, 0,
            "incognito enemy must be masked for `{q_str}` in streamer mode"
        );

        // With streamer_mode = false, all three match!
        let (stats_open, _) = db.query_match_history(&q, false, NOW_TS).unwrap();
        assert_eq!(
            stats_open.total_matches, 1,
            "incognito enemy should match `{q_str}` when streamer mode is OFF"
        );
    }

    // 3. Unknown incognito (`None`) MUST be conservatively masked when streamer_mode = true!
    let q_unk = MatchFilterQuery {
        rules: vec![FilterRule::Player {
            relation: PlayerRelation::WithAlly,
            query: "ally-unk-puuid".into(),
        }],
        ..Default::default()
    };
    assert_eq!(
        db.query_match_history(&q_unk, true, NOW_TS)
            .unwrap()
            .0
            .total_matches,
        0
    );
    assert_eq!(
        db.query_match_history(&q_unk, false, NOW_TS)
            .unwrap()
            .0
            .total_matches,
        1
    );

    // 4. Coach role is excluded from Player filter in both SQL and memory.
    let q_coach = MatchFilterQuery {
        rules: vec![FilterRule::Player {
            relation: PlayerRelation::Any,
            query: "CoachName".into(),
        }],
        ..Default::default()
    };
    assert_eq!(
        db.query_match_history(&q_coach, false, NOW_TS)
            .unwrap()
            .0
            .total_matches,
        0
    );
    assert_sql_memory_parity(&db, std::slice::from_ref(&m_main), &q_coach, false);

    // 5. Quick text also respects streamer_mode masking for incognito players.
    let q_quick = MatchFilterQuery {
        quick_text: "SecretEnemy".into(),
        ..Default::default()
    };
    assert_eq!(
        db.query_match_history(&q_quick, true, NOW_TS)
            .unwrap()
            .0
            .total_matches,
        0
    );
    assert_eq!(
        db.query_match_history(&q_quick, false, NOW_TS)
            .unwrap()
            .0
            .total_matches,
        1
    );
    assert_sql_memory_parity(&db, std::slice::from_ref(&m_main), &q_quick, true);
    assert_sql_memory_parity(&db, std::slice::from_ref(&m_main), &q_quick, false);
}

#[test]
fn active_privacy_does_not_hide_previous_encounters_or_change_raw_names() {
    let mut db = Storage::open_in_memory().unwrap();
    let mut matches = Vec::new();
    for (id, ts) in [("older", NOW_TS - 60), ("active", NOW_TS)] {
        let rec = make_match(
            id,
            "me",
            ts,
            "EU",
            MatchOutcome::Win,
            Some(4),
            Some(2),
            None,
            None,
            vec![make_player(
                "other",
                Some("StraßeÉЖ#EU"),
                Some(true),
                TeamSide::Blue,
                false,
                ParticipantRole::Player,
                "sage",
                None,
            )],
        );
        db.upsert_recorded_match(&rec).unwrap();
        matches.push(rec);
    }
    for text in ["STRASSEÉж", "strasseE\u{301}Ж", "other"] {
        let q = MatchFilterQuery {
            active_match_id: Some("active".into()),
            quick_text: text.into(),
            ..Default::default()
        };
        assert_sql_memory_parity(&db, &matches, &q, true);
        let (_, visible) = db.query_match_history(&q, true, NOW_TS).unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].match_id, "older");
        assert_eq!(
            db.query_match_history(&q, false, NOW_TS).unwrap().1.len(),
            2
        );
        assert!(!serde_json::to_string(&q).unwrap().contains("active"));
    }
}
