//! Deterministic offline replay tests against real `RemoteRiotClient`, `LocalRiotClient`,
//! `Storage`, match parsers, and `DevCaptureRecorder` using a local loopback mock HTTP server.
//!
//! Covers:
//! - Full phase lifecycle (Menu -> PreGame -> InGame -> finalized MatchDetails)
//! - Remake, Surrender, and Overtime match parsing & persistence
//! - HTTP 429 + Retry-After backoff and retry recovery
//! - Local chat 404 (backgrounded/paused) and 503 (disconnected) error handling
//! - Account switch + strict data-leak verification on `dev_capture.db`

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use orb::dev_capture::{CaptureDisconnectReason, CaptureEndpoint, DevCaptureRecorder};
use orb::models::{AppSettings, MatchOutcome};
use orb::riot::api::{
    RemoteRiotClient, RiotApiError, RiotSessionAuth, parse_match_summary,
    parse_recorded_match_details,
};
use orb::riot::local::{LocalError, LocalRiotClient, LockfileData};
use orb::storage::Storage;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct MockRouteResponse {
    status: u16,
    reason: &'static str,
    extra_headers: Vec<(String, String)>,
    body: String,
}

impl MockRouteResponse {
    fn ok_json(val: serde_json::Value) -> Self {
        Self {
            status: 200,
            reason: "OK",
            extra_headers: vec![("Content-Type".into(), "application/json".into())],
            body: val.to_string(),
        }
    }

    fn status(code: u16, reason: &'static str, body: &str) -> Self {
        Self {
            status: code,
            reason,
            extra_headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.to_string(),
        }
    }
}

/// Spawn a minimal deterministic local HTTP/1.1 mock server on `127.0.0.1:0`.
async fn spawn_mock_http(
    handler: Arc<dyn Fn(&str, usize) -> MockRouteResponse + Send + Sync>,
) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits: Arc<std::sync::Mutex<HashMap<String, usize>>> =
        Arc::new(std::sync::Mutex::new(HashMap::new()));

    let handle = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let h = Arc::clone(&handler);
            let hits_c = Arc::clone(&hits);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = match stream.read(&mut buf).await {
                    Ok(n) if n > 0 => n,
                    _ => return,
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();

                let count = {
                    let mut g = hits_c.lock().unwrap();
                    let entry = g.entry(path.clone()).or_insert(0);
                    *entry += 1;
                    *entry
                };

                let resp = h(&path, count);
                let mut header = format!(
                    "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    resp.status,
                    resp.reason,
                    resp.body.len()
                );
                for (k, v) in resp.extra_headers {
                    header.push_str(&format!("{k}: {v}\r\n"));
                }
                header.push_str("\r\n");
                let _ = stream.write_all(header.as_bytes()).await;
                let _ = stream.write_all(resp.body.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    (port, handle)
}

fn build_match_details_json(
    match_id: &str,
    self_puuid: &str,
    blue_rounds: u32,
    red_rounds: u32,
    surrendered: bool,
    remake: bool,
) -> serde_json::Value {
    let total_rounds = blue_rounds + red_rounds;
    let mut players = Vec::new();
    for i in 0..10u32 {
        let puuid = if i == 0 {
            self_puuid.to_string()
        } else {
            format!("00000000-0000-4000-8000-{i:012x}")
        };
        players.push(json!({
            "subject": puuid,
            "gameName": format!("Player{i}"),
            "tagLine": "EUW",
            "teamId": if i < 5 { "Blue" } else { "Red" },
            "partyId": if i < 2 { "party-duo-1" } else { "" },
            "characterId": "add6443a-41bd-e414-f6ad-e58d267f4e95",
            "competitiveTier": 18,
            "accountLevel": 120 + i,
            "stats": {
                "score": 4500,
                "roundsPlayed": total_rounds,
                "kills": if i == 0 { 22 } else { 12 },
                "deaths": 14,
                "assists": 6
            }
        }));
    }

    let mut round_results = Vec::new();
    for r in 0..total_rounds {
        let winning_team = if r < blue_rounds { "Blue" } else { "Red" };
        let is_last = r + 1 == total_rounds;
        let round_result = if is_last && surrendered {
            "Surrendered"
        } else if is_last && remake {
            "Remake"
        } else {
            "Eliminated"
        };
        let ceremony = if is_last && remake {
            "CeremonyRemake"
        } else {
            "CeremonyDefault"
        };
        round_results.push(json!({
            "roundNum": r,
            "winningTeam": winning_team,
            "roundResult": round_result,
            "roundCeremony": ceremony,
            "playerStats": [
                {
                    "subject": self_puuid,
                    "kills": [],
                    "damage": [{ "damage": 160, "headshots": 1, "bodyshots": 2, "legshots": 0 }]
                }
            ]
        }));
    }

    let blue_won = !remake && blue_rounds > red_rounds;
    let red_won = !remake && red_rounds > blue_rounds;
    let completion_state = if remake {
        "Remake"
    } else if surrendered {
        "Surrendered"
    } else {
        "Completed"
    };

    json!({
        "matchInfo": {
            "matchId": match_id,
            "mapId": "/Game/Maps/Triad/Triad",
            "queueID": "competitive",
            "gameStartMillis": 1735500000000i64,
            "isCompleted": true,
            "completionState": completion_state
        },
        "players": players,
        "teams": [
            {
                "teamId": "Blue",
                "won": blue_won,
                "roundsPlayed": total_rounds,
                "roundsWon": blue_rounds
            },
            {
                "teamId": "Red",
                "won": red_won,
                "roundsPlayed": total_rounds,
                "roundsWon": red_rounds
            }
        ],
        "roundResults": round_results
    })
}

#[tokio::test]
async fn deterministic_offline_replay_covers_phases_outcomes_429_disconnect_and_account_switch() {
    let dir = std::env::temp_dir().join(format!(
        "orb_offline_replay_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let data_db_path = dir.join("data.db");
    let capture_db_path = dir.join("dev_capture.db");
    let _ = std::fs::remove_file(&data_db_path);
    let _ = std::fs::remove_file(&capture_db_path);

    let acct_a = "aaaa1111-2222-4333-8444-555566667777";
    let acct_b = "bbbb1111-2222-4333-8444-555566667777";
    let secret_token = "Bearer_SUPER_SECRET_TOKEN_XYZ";
    let secret_jwt = "ENTITLEMENT_SUPER_SECRET_JWT_XYZ";

    let phase_step = Arc::new(AtomicUsize::new(0));
    let phase_step_c = Arc::clone(&phase_step);
    let acct_a_s = acct_a.to_string();

    let (port, server_task) = spawn_mock_http(Arc::new(move |path, hit| {
        if path.starts_with("/session/v1/sessions/") {
            let step = phase_step_c.load(Ordering::SeqCst);
            let loop_state = match step {
                0 => "MENUS",
                1 => "PREGAME",
                _ => "INGAME",
            };
            return MockRouteResponse::ok_json(json!({
                "loopState": loop_state,
                "loopStateMetadata": ""
            }));
        }
        if path.starts_with("/pregame/v1/players/") {
            return MockRouteResponse::ok_json(json!({ "MatchID": "match-overtime-001" }));
        }
        if path == "/pregame/v1/matches/match-overtime-001" {
            return MockRouteResponse::ok_json(json!({
                "ID": "match-overtime-001",
                "MapID": "/Game/Maps/Triad/Triad",
                "Mode": "/Game/GameModes/Bomb/BombGameMode.BombGameMode_C",
                "QueueID": "competitive",
                "ProvisioningFlowID": "Matchmaking",
                "GamePodID": "aresriot.aws-euc1-prod.eu-gp-frankfurt-1",
                "EnemyTeamSize": 5,
                "EnemyTeamLockCount": 3,
                "AllyTeam": {
                    "TeamID": "Blue",
                    "Players": [{
                        "Subject": acct_a_s,
                        "CharacterID": "add6443a-41bd-e414-f6ad-e58d267f4e95",
                        "CharacterSelectionState": "locked",
                        "CompetitiveTier": 18,
                        "PlayerIdentity": {
                            "Subject": acct_a_s,
                            "PlayerCardID": "",
                            "AccountLevel": 150,
                            "Incognito": false,
                            "HideAccountLevel": false
                        }
                    }]
                }
            }));
        }
        if path.starts_with("/core-game/v1/players/") {
            return MockRouteResponse::ok_json(json!({ "MatchID": "match-overtime-001" }));
        }
        if path == "/match-details/v1/matches/match-overtime-001" {
            // First hit returns HTTP 429 with Retry-After: 2; second hit succeeds!
            if hit == 1 {
                return MockRouteResponse {
                    status: 429,
                    reason: "Too Many Requests",
                    extra_headers: vec![("Retry-After".into(), "2".into())],
                    body: r#"{"message":"rate limited"}"#.into(),
                };
            }
            return MockRouteResponse::ok_json(build_match_details_json(
                "match-overtime-001",
                &acct_a_s,
                14,
                12,
                false,
                false,
            ));
        }
        if path == "/match-details/v1/matches/match-remake-002" {
            return MockRouteResponse::ok_json(build_match_details_json(
                "match-remake-002",
                &acct_a_s,
                1,
                1,
                false,
                true,
            ));
        }
        if path == "/match-details/v1/matches/match-surrender-003" {
            return MockRouteResponse::ok_json(build_match_details_json(
                "match-surrender-003",
                &acct_a_s,
                4,
                8,
                true,
                false,
            ));
        }
        if path == "/chat/v4/friends" {
            return match hit {
                1 => MockRouteResponse::status(404, "Not Found", r#"{"errorCode":"CHAT_STOPPED"}"#),
                2 => MockRouteResponse::status(503, "Service Unavailable", r#"{"errorCode":"CHAT_DISCONNECTED"}"#),
                _ => MockRouteResponse::ok_json(json!({ "friends": [] })),
            };
        }
        MockRouteResponse::status(404, "Not Found", "{}")
    }))
    .await;

    let remote = RemoteRiotClient::new().unwrap();
    let auth_a = RiotSessionAuth {
        access_token: secret_token.to_string(),
        entitlements_jwt: secret_jwt.to_string(),
        client_version: "release-13.11-shipping-8-6022148".to_string(),
        client_platform: RiotSessionAuth::default_client_platform_b64(),
        region: "eu".to_string(),
        shard: "eu".to_string(),
        self_puuid: acct_a.to_string(),
        base_url_override: Some(format!("http://127.0.0.1:{port}")),
    };

    let mut storage = Storage::open(&data_db_path).unwrap();
    let mut capture = DevCaptureRecorder::open(&capture_db_path).unwrap();
    assert!(!AppSettings::default().dev_capture_enabled, "dev capture must default to OFF");

    // 1. Phase progression: Menu -> PreGame -> InGame
    let s0 = remote.get_session(&auth_a).await.unwrap();
    assert_eq!(s0.loop_state, "MENUS");
    capture
        .record_phase_transition(1000, "WaitingForRiot", "Menu", Some(acct_a))
        .unwrap();

    phase_step.store(1, Ordering::SeqCst);
    let s1 = remote.get_session(&auth_a).await.unwrap();
    assert_eq!(s1.loop_state, "PREGAME");
    let pg_id = remote.get_pregame_match_id(&auth_a).await.unwrap();
    let pg = remote.get_pregame_match(&auth_a, &pg_id).await.unwrap();
    assert_eq!(pg.queue_id, "competitive");
    capture
        .record_phase_transition(2000, "Menu", "PreGame", Some(acct_a))
        .unwrap();

    phase_step.store(2, Ordering::SeqCst);
    let s2 = remote.get_session(&auth_a).await.unwrap();
    assert_eq!(s2.loop_state, "INGAME");
    capture
        .record_phase_transition(3000, "PreGame", "InGame", Some(acct_a))
        .unwrap();

    // 2. HTTP 429 / Retry-After backoff then retry succeeds (Overtime 14-12 Win)
    let first_try = remote
        .get_match_details_raw(&auth_a, "match-overtime-001")
        .await;
    match first_try {
        Err(RiotApiError::RateLimited(secs)) => {
            assert_eq!(secs, 2);
            capture
                .record_http_outcome(4000, CaptureEndpoint::PdMatchDetails, 429, Some(secs))
                .unwrap();
        }
        other => panic!("expected 429 RateLimited, got {other:?}"),
    }

    let overtime_raw = remote
        .get_match_details_raw(&auth_a, "match-overtime-001")
        .await
        .unwrap();
    let overtime_sum = parse_match_summary(&overtime_raw, acct_a).unwrap();
    assert_eq!(overtime_sum.outcome, MatchOutcome::Win);
    assert_eq!(overtime_sum.ally_rounds, Some(14));
    assert_eq!(overtime_sum.enemy_rounds, Some(12));
    assert!(!overtime_sum.surrendered);
    let fin_ot = parse_recorded_match_details(&overtime_raw, acct_a).unwrap();
    assert_eq!(fin_ot.outcome, MatchOutcome::Win);
    storage
        .upsert_recorded_match(&finalized_to_recorded(&fin_ot, acct_a, "Alpha#EUW"))
        .unwrap();
    capture
        .record_match_lifecycle(
            4100,
            "match-overtime-001",
            "competitive",
            "/Game/Maps/Triad/Triad",
            false,
            10,
            overtime_sum.ally_rounds,
            overtime_sum.enemy_rounds,
            overtime_sum.outcome,
            overtime_sum.surrendered,
            true,
        )
        .unwrap();

    // 3. Remake match (1-1 with completionState=Remake & CeremonyRemake)
    let remake_raw = remote
        .get_match_details_raw(&auth_a, "match-remake-002")
        .await
        .unwrap();
    let remake_sum = parse_match_summary(&remake_raw, acct_a).unwrap();
    assert_eq!(remake_sum.outcome, MatchOutcome::Remake);
    let fin_rm = parse_recorded_match_details(&remake_raw, acct_a).unwrap();
    assert_eq!(fin_rm.outcome, MatchOutcome::Remake);
    storage
        .upsert_recorded_match(&finalized_to_recorded(&fin_rm, acct_a, "Alpha#EUW"))
        .unwrap();
    capture
        .record_match_lifecycle(
            5000,
            "match-remake-002",
            "competitive",
            "/Game/Maps/Triad/Triad",
            false,
            10,
            remake_sum.ally_rounds,
            remake_sum.enemy_rounds,
            remake_sum.outcome,
            remake_sum.surrendered,
            true,
        )
        .unwrap();

    // 4. Surrender match (4-8 Loss with surrendered=true)
    let surr_raw = remote
        .get_match_details_raw(&auth_a, "match-surrender-003")
        .await
        .unwrap();
    let surr_sum = parse_match_summary(&surr_raw, acct_a).unwrap();
    assert_eq!(surr_sum.outcome, MatchOutcome::Loss);
    assert!(surr_sum.surrendered);
    let fin_surr = parse_recorded_match_details(&surr_raw, acct_a).unwrap();
    assert_eq!(fin_surr.outcome, MatchOutcome::Loss);
    storage
        .upsert_recorded_match(&finalized_to_recorded(&fin_surr, acct_a, "Alpha#EUW"))
        .unwrap();
    capture
        .record_match_lifecycle(
            6000,
            "match-surrender-003",
            "competitive",
            "/Game/Maps/Triad/Triad",
            false,
            10,
            surr_sum.ally_rounds,
            surr_sum.enemy_rounds,
            surr_sum.outcome,
            surr_sum.surrendered,
            true,
        )
        .unwrap();

    // 5. Local chat Disconnect / 404 -> 503 -> Recovery
    let local = LocalRiotClient::new(LockfileData {
        name: "Riot Client".into(),
        pid: 1234,
        port,
        password: "test-password".into(),
        protocol: "http".into(),
    })
    .unwrap();
    assert!(matches!(
        local.fetch_friends().await,
        Err(LocalError::Status(404))
    ));
    capture
        .record_disconnect(7000, CaptureDisconnectReason::ChatStopped404)
        .unwrap();
    assert!(matches!(
        local.fetch_friends().await,
        Err(LocalError::Status(503))
    ));
    capture
        .record_disconnect(7100, CaptureDisconnectReason::ChatUnavailable503)
        .unwrap();
    let recovered_friends = local.fetch_friends().await.unwrap();
    assert!(recovered_friends.friends.is_empty());

    // 6. Account Switch (acct_a -> acct_b)
    capture.record_account_switch(8000, Some(acct_a), acct_b).unwrap();
    capture.checkpoint().unwrap();

    // Verify Storage persisted all 3 matches cleanly.
    let saved_matches = storage.list_recorded_matches(10).unwrap();
    assert_eq!(saved_matches.len(), 3);

    // Verify dev_capture.db events and strict zero-leak invariant!
    let events = capture.list_events().unwrap();
    assert_eq!(events.len(), 10);
    drop(capture);

    let raw_capture = std::fs::read(&capture_db_path).unwrap();
    let raw_text = String::from_utf8_lossy(&raw_capture);
    for forbidden in [
        acct_a,
        acct_b,
        "match-overtime-001",
        "match-remake-002",
        "match-surrender-003",
        secret_token,
        secret_jwt,
        "Alpha#EUW",
        "Player0",
    ] {
        assert!(
            !raw_text.contains(forbidden),
            "dev_capture.db leaked sensitive field: {forbidden}"
        );
    }

    server_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

fn finalized_to_recorded(
    fin: &orb::riot::api::FinalizedMatchDetails,
    self_puuid: &str,
    self_riot_id: &str,
) -> orb::models::RecordedMatch {
    use orb::models::{ParticipantRole, RecordedMatch, RecordedMatchPlayer, TeamSide};
    let players: Vec<RecordedMatchPlayer> = fin
        .players
        .iter()
        .map(|p| RecordedMatchPlayer {
            puuid: p.subject.clone(),
            riot_id: None,
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(120),
            team: if p.team_id.eq_ignore_ascii_case("Blue") {
                TeamSide::Blue
            } else if p.team_id.eq_ignore_ascii_case("Red") {
                TeamSide::Red
            } else {
                TeamSide::Unknown
            },
            role: ParticipantRole::Player,
            is_self: p.subject.eq_ignore_ascii_case(self_puuid),
            character_id: p.character_id.clone(),
            recorded_tier: Some(18),
            recorded_rr: None,
            kills: p.kills,
            deaths: p.deaths,
            assists: p.assists,
            party_id: p.party_id.clone(),
        })
        .collect();
    let self_p = players.iter().find(|p| p.is_self);
    RecordedMatch {
        match_id: fin.match_id.clone(),
        self_puuid: self_puuid.to_string(),
        self_riot_id: self_riot_id.to_string(),
        map_id: "/Game/Maps/Triad/Triad".to_string(),
        queue_id: "competitive".to_string(),
        server_label: "Frankfurt".to_string(),
        is_ffa: false,
        self_team: self_p.map(|p| p.team).unwrap_or(TeamSide::Blue),
        self_agent_id: self_p.map(|p| p.character_id.clone()).unwrap_or_default(),
        outcome: fin.outcome,
        ally_rounds: fin.ally_rounds,
        enemy_rounds: fin.enemy_rounds,
        self_kills: self_p.and_then(|p| p.kills),
        self_deaths: self_p.and_then(|p| p.deaths),
        self_assists: self_p.and_then(|p| p.assists),
        started_at: fin.started_at,
        finalized: true,
        players,
    }
}
