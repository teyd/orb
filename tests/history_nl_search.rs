//! Offline tests for the English-only rule-based Match History natural-language search parser,
//! dynamic StaticCatalog maps/agents, typo tolerance, history-derived suggestions, and SQL execution.

use orb::filter::{
    AgentRelation, CmpOp, DateFilter, FilterRule, MatchFilterQuery, NumericMetric, parse_query_bar,
    suggest_history_queries,
};
use orb::models::{MatchOutcome, ParticipantRole, RecordedMatch, RecordedMatchPlayer, TeamSide};
use orb::riot::static_data::{AgentAsset, MapAsset, StaticCatalog};
use orb::storage::Storage;

fn sample_catalog_with_custom_entries() -> StaticCatalog {
    let mut cat = StaticCatalog::default();
    cat.maps_by_url.insert(
        "/game/maps/triad/triad".to_string(),
        MapAsset {
            uuid: "map-haven".into(),
            display_name: "Haven".into(),
            map_url: "/Game/Maps/Triad/Triad".into(),
            list_view_icon_url: None,
        },
    );
    cat.maps_by_url.insert(
        "/game/maps/future/solaris".to_string(),
        MapAsset {
            uuid: "map-solaris".into(),
            display_name: "Solaris".into(),
            map_url: "/Game/Maps/Future/Solaris".into(),
            list_view_icon_url: None,
        },
    );
    cat.agents.insert(
        "add6443a-41bd-e414-f6ad-e58d267f4e95".to_string(),
        AgentAsset {
            uuid: "add6443a-41bd-e414-f6ad-e58d267f4e95".into(),
            display_name: "Jett".into(),
            role_name: Some("Duelist".into()),
            display_icon_url: None,
        },
    );
    cat.agents.insert(
        "agent-future-zephyr".to_string(),
        AgentAsset {
            uuid: "agent-future-zephyr".into(),
            display_name: "Zephyr".into(),
            role_name: Some("Initiator".into()),
            display_icon_url: None,
        },
    );
    cat
}

#[allow(clippy::too_many_arguments)]
fn sample_match(
    id: &str,
    map_id: &str,
    queue_id: &str,
    agent_id: &str,
    outcome: MatchOutcome,
    kills: u32,
    ally_riot_id: &str,
    ally_incognito: bool,
) -> RecordedMatch {
    RecordedMatch {
        match_id: id.into(),
        self_puuid: "self-puuid".into(),
        self_riot_id: "Nova#EUW".into(),
        map_id: map_id.into(),
        queue_id: queue_id.into(),
        server_label: "Frankfurt".into(),
        is_ffa: false,
        self_team: TeamSide::Blue,
        self_agent_id: agent_id.into(),
        outcome,
        ally_rounds: Some(if outcome == MatchOutcome::Win { 13 } else { 9 }),
        enemy_rounds: Some(if outcome == MatchOutcome::Win { 9 } else { 13 }),
        self_kills: Some(kills),
        self_deaths: Some(12),
        self_assists: Some(5),
        self_rr_delta: None,
        started_at: 1_760_000_000,
        finalized: true,
        players: vec![
            RecordedMatchPlayer {
                puuid: "self-puuid".into(),
                riot_id: Some("Nova#EUW".into()),
                incognito: Some(false),
                hide_account_level: Some(false),
                account_level: Some(140),
                team: TeamSide::Blue,
                role: ParticipantRole::Player,
                is_self: true,
                character_id: agent_id.into(),
                recorded_tier: Some(19),
                recorded_rr: Some(64),
                kills: Some(kills),
                deaths: Some(12),
                assists: Some(5),
                party_id: Some("p1".into()),
            },
            RecordedMatchPlayer {
                puuid: "ally-1".into(),
                riot_id: Some(ally_riot_id.into()),
                incognito: Some(ally_incognito),
                hide_account_level: Some(false),
                account_level: Some(90),
                team: TeamSide::Blue,
                role: ParticipantRole::Player,
                is_self: false,
                character_id: "agent-future-zephyr".into(),
                recorded_tier: Some(18),
                recorded_rr: Some(40),
                kills: Some(15),
                deaths: Some(13),
                assists: Some(8),
                party_id: Some("p1".into()),
            },
        ],
        ..Default::default()
    }
}

#[test]
fn parses_examples_dynamic_catalog_and_typos_end_to_end() {
    let cat = sample_catalog_with_custom_entries();

    // 1. "ranked wins on Haven"
    let (r1, q1) = parse_query_bar("ranked wins on Haven", &cat);
    assert!(q1.is_empty());
    assert_eq!(r1.len(), 3);
    assert!(matches!(&r1[0], FilterRule::Queue { queue_ids, .. } if queue_ids == &["competitive"]));
    assert!(
        matches!(&r1[1], FilterRule::Outcome { outcomes, .. } if outcomes == &[MatchOutcome::Win])
    );
    assert!(
        matches!(&r1[2], FilterRule::Map { map_ids, labels, .. } if map_ids == &["/game/maps/triad/triad"] && labels == &["Haven"])
    );

    // 2. "Jett games with 20+ kills"
    let (r2, q2) = parse_query_bar("Jett games with 20+ kills", &cat);
    assert!(q2.is_empty());
    assert_eq!(r2.len(), 2);
    assert!(
        matches!(&r2[0], FilterRule::Agent { relation: AgentRelation::Me, labels, .. } if labels == &["Jett"])
    );
    assert!(
        matches!(&r2[1], FilterRule::Numeric { metric: NumericMetric::Kills, op: CmpOp::Gte(v) } if (*v - 20.0).abs() < 1e-6)
    );

    // 3. Dynamic catalog map ("Solaris") and agent ("Zephyr") with typos ("Solairs", "Zehpyr")
    let (r3, q3) = parse_query_bar("Zehpyr games on Solairs last 14 days", &cat);
    assert!(q3.is_empty());
    assert_eq!(r3.len(), 3);
    assert!(matches!(&r3[0], FilterRule::Agent { labels, .. } if labels == &["Zephyr"]));
    assert!(matches!(&r3[1], FilterRule::Map { labels, .. } if labels == &["Solaris"]));
    assert!(matches!(&r3[2], FilterRule::Date(DateFilter::LastDays(14))));

    // 4. Legacy `key:value` syntax is excluded from user input by default
    let (r_old, q_old) = parse_query_bar("map:haven q:ranked", &cat);
    assert!(r_old.is_empty());
    assert_eq!(q_old, "map:haven q:ranked");
}

#[test]
fn suggestions_derive_from_history_and_respect_streamer_mode() {
    let cat = sample_catalog_with_custom_entries();
    let matches = vec![
        sample_match(
            "m1",
            "/game/maps/future/solaris",
            "competitive",
            "agent-future-zephyr",
            MatchOutcome::Win,
            24,
            "SecretDuo#EUW",
            true, // incognito!
        ),
        sample_match(
            "m2",
            "/game/maps/future/solaris",
            "competitive",
            "agent-future-zephyr",
            MatchOutcome::Win,
            21,
            "SecretDuo#EUW",
            true,
        ),
    ];

    // With Streamer Mode ON, incognito teammate must NOT appear in suggestions!
    let sugs_private = suggest_history_queries("", &matches, &cat, |_| true);
    assert!(
        sugs_private
            .iter()
            .any(|s| s.query == "ranked wins on Solaris")
    );
    assert!(
        sugs_private
            .iter()
            .any(|s| s.query == "Zephyr games with 20+ kills")
    );
    assert!(
        !sugs_private.iter().any(|s| s.query.contains("SecretDuo")),
        "Streamer Mode must suppress incognito teammates from suggestions"
    );

    // With Streamer Mode OFF, frequent teammate is suggested!
    let sugs_open = suggest_history_queries("", &matches, &cat, |_| false);
    assert!(sugs_open.iter().any(|s| s.query == "with SecretDuo#EUW"));

    // Live autocomplete with typo tolerance: "ranked wins on Hvaen" -> suggests Haven
    let ac = suggest_history_queries("ranked wins on Hvaen", &matches, &cat, |_| true);
    assert!(ac.iter().any(|s| s.query == "ranked wins on Haven"));
}

#[test]
fn natural_language_query_executes_against_sqlite_storage() {
    let dir = std::env::temp_dir().join(format!("orb_nl_sql_test_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let db_path = dir.join("nl.db");
    let _ = std::fs::remove_file(&db_path);

    let cat = sample_catalog_with_custom_entries();
    let mut storage = Storage::open(&db_path).unwrap();
    storage
        .upsert_recorded_match(&sample_match(
            "m-win-haven-jett",
            "/Game/Maps/Triad/Triad",
            "competitive",
            "add6443a-41bd-e414-f6ad-e58d267f4e95",
            MatchOutcome::Win,
            25,
            "Buddy#EUW",
            false,
        ))
        .unwrap();
    storage
        .upsert_recorded_match(&sample_match(
            "m-loss-solaris-zephyr",
            "/Game/Maps/Future/Solaris",
            "unrated",
            "agent-future-zephyr",
            MatchOutcome::Loss,
            11,
            "Buddy#EUW",
            false,
        ))
        .unwrap();

    let (rules, quick_text) = parse_query_bar("ranked wins on Haven", &cat);
    let (stats, rows) = storage
        .query_match_history(
            &MatchFilterQuery {
                rules,
                quick_text,
                limit: 50,
                offset: 0,
                ..Default::default()
            },
            true,
            1_760_001_000,
        )
        .unwrap();
    assert_eq!(stats.total_matches, 1);
    assert_eq!(rows[0].match_id, "m-win-haven-jett");

    let (rules2, quick2) = parse_query_bar("Jett games with 20+ kills", &cat);
    let (stats2, rows2) = storage
        .query_match_history(
            &MatchFilterQuery {
                rules: rules2,
                quick_text: quick2,
                limit: 50,
                offset: 0,
                ..Default::default()
            },
            true,
            1_760_001_000,
        )
        .unwrap();
    assert_eq!(stats2.total_matches, 1);
    assert_eq!(rows2[0].match_id, "m-win-haven-jett");

    drop(storage);
    let _ = std::fs::remove_dir_all(&dir);
}
