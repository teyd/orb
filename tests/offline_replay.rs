//! Offline deterministic replay tests exercising the REAL production Riot service handlers
//! (`poll_session_phase_step`, `finalize_match_with_retry` with real `SharedRateLimiter` 429
//! Retry-After backoff timing, `load_friends_event`, `load_blocklist_event`,
//! `record_session_disconnect`, `record_account_switch_transition`) against a local loopback
//! mock HTTP server.
//!
//! Guarantees:
//! - Zero production network traffic, zero local Riot Client access, zero real account/settings access.
//! - Zero manual `capture.record_*` calls in the replay flow: every row in `dev_capture.db` is
//!   produced by the real production service event handlers.
//! - Captured events are read back from `dev_capture.db` and deterministically replayed.
//! - Tests default-OFF behavior, live deactivation, and raw-file zero-leak privacy invariants.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orb::dev_capture::{
    CaptureDisconnectReason, DevCaptureSink, read_capture_events, replay_captured_events,
};
use orb::models::{
    AppSettings, GamePhase, MatchOutcome, ParticipantRole, RecordedMatch, RecordedMatchPlayer,
    TeamSide,
};
use orb::riot::RiotCommand;
use orb::riot::api::{RemoteRiotClient, RiotApiError, RiotSessionAuth};
use orb::riot::local::{LocalRiotClient, LockfileData};
use orb::riot::static_data::StaticCatalog;
use orb::riot::{
    RiotEvent, SharedRateLimiter, finalize_match_with_retry, load_blocklist_event,
    load_friends_event, poll_session_phase_step, record_account_switch_transition,
    record_session_disconnect,
};
use orb::storage::Storage;
use orb::ui::state::{AppState, FriendsStatus, SCENES};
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

type MockRouteHandler = Arc<dyn Fn(&str, usize) -> MockRouteResponse + Send + Sync>;

async fn spawn_mock_http(handler: MockRouteHandler) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));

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

#[tokio::test]
async fn party_lookup_distinguishes_absence_from_service_failure() {
    let (port, server) = spawn_mock_http(Arc::new(|path, hit| {
        assert_eq!(path, "/parties/v1/players/self");
        match hit {
            1 => MockRouteResponse::status(404, "Not Found", "{}"),
            2 => MockRouteResponse::status(503, "Service Unavailable", "{}"),
            _ => MockRouteResponse::ok_json(json!({ "CurrentPartyID": "party-1" })),
        }
    }))
    .await;
    let remote = RemoteRiotClient::new().unwrap();
    let auth = RiotSessionAuth {
        access_token: "mock".into(),
        entitlements_jwt: "mock".into(),
        client_version: "test".into(),
        client_platform: RiotSessionAuth::default_client_platform_b64(),
        region: "eu".into(),
        shard: "eu".into(),
        self_puuid: "self".into(),
        base_url_override: Some(format!("http://127.0.0.1:{port}")),
    };
    assert_eq!(remote.get_player_party_id(&auth).await.unwrap(), None);
    assert!(matches!(
        remote.get_player_party_id(&auth).await,
        Err(RiotApiError::Status(503))
    ));
    assert_eq!(
        remote.get_player_party_id(&auth).await.unwrap().as_deref(),
        Some("party-1")
    );
    server.abort();
}

fn seed_unfinalized_match(storage: &mut Storage, match_id: &str, self_puuid: &str, riot_id: &str) {
    let rec = RecordedMatch {
        match_id: match_id.to_string(),
        self_puuid: self_puuid.to_string(),
        self_riot_id: riot_id.to_string(),
        map_id: "/Game/Maps/Triad/Triad".to_string(),
        queue_id: "competitive".to_string(),
        server_label: "Frankfurt".to_string(),
        is_ffa: false,
        self_team: TeamSide::Blue,
        self_agent_id: "add6443a-41bd-e414-f6ad-e58d267f4e95".to_string(),
        outcome: MatchOutcome::Unknown,
        ally_rounds: None,
        enemy_rounds: None,
        self_kills: None,
        self_deaths: None,
        self_assists: None,
        self_rr_delta: None,
        started_at: 1_735_500_000,
        finalized: false,
        players: vec![RecordedMatchPlayer {
            puuid: self_puuid.to_string(),
            riot_id: Some(riot_id.to_string()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(150),
            team: TeamSide::Blue,
            role: ParticipantRole::Player,
            is_self: true,
            character_id: "add6443a-41bd-e414-f6ad-e58d267f4e95".to_string(),
            recorded_tier: Some(18),
            recorded_rr: Some(50),
            kills: None,
            deaths: None,
            assists: None,
            party_id: None,
        }],
        ..Default::default()
    };
    storage.upsert_recorded_match(&rec).unwrap();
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
            "gameName": format!("SecretPlayer{i}"),
            "tagLine": "EUW",
            "teamId": if i < 5 { "Blue" } else { "Red" },
            "partyId": if i < 2 { "party-duo-secret" } else { "" },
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

fn noop_waker() -> rune::Waker {
    Arc::new(|| {})
}

#[tokio::test]
async fn client_only_recovery() {
    let (port, server) = spawn_mock_http(Arc::new(|path, hit| match (path, hit) {
        ("/chat/v4/friends", 1) => MockRouteResponse::status(503, "Service Unavailable", "{}"),
        ("/chat/v4/friends", _) => MockRouteResponse::ok_json(json!({"friends": []})),
        ("/chat/v4/presences", _) => MockRouteResponse::ok_json(json!({"presences": []})),
        _ => panic!("unexpected local route: {path}"),
    }))
    .await;
    let client = LocalRiotClient::new(LockfileData {
        name: "test".into(),
        pid: 1,
        port,
        password: "mock".into(),
        protocol: "http".into(),
    })
    .unwrap();
    let mut state = AppState::from_settings(AppSettings::default(), String::new());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    state.cmd_tx = Some(tx);
    let events = Arc::new(Mutex::new(vec![
        RiotEvent::ValorantSessionChanged { active: false },
        RiotEvent::PhaseChanged {
            phase: GamePhase::Menu,
            self_puuid: Some("self".into()),
            self_riot_id: None,
        },
    ]));
    state.events = Some(events.clone());
    state.drain_riot_events();
    while let Ok(cmd) = rx.try_recv() {
        assert!(!matches!(cmd, RiotCommand::LoadParty));
    }
    for expected in [FriendsStatus::ChatUnavailable, FriendsStatus::Loaded] {
        state.request_friends();
        assert!(matches!(rx.try_recv(), Ok(RiotCommand::LoadFriends)));
        let response = load_friends_event(
            &client,
            &StaticCatalog::default(),
            &DevCaptureSink::disabled(),
        )
        .await;
        events.lock().unwrap().push(response);
        state.drain_riot_events();
        assert_eq!(state.friends_status, expected);
        assert!(!state.party_available());
        assert!(state.party_error.is_none());
    }
    server.abort();
}

#[test]
fn history_query_replay() {
    // Seed from the screenshot scene, then exercise the asynchronous SQL path.
    let mut state = AppState::from_settings(AppSettings::default(), String::new());
    let (_, setup) = SCENES
        .iter()
        .find(|(name, _)| *name == "match_history")
        .unwrap();
    setup(&mut state);
    let mut db = Storage::open_in_memory().unwrap();
    for record in &state.recorded_matches {
        db.upsert_recorded_match(record).unwrap();
    }
    state.is_fixture_scene = false;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    state.cmd_tx = Some(tx);
    let events = Arc::new(Mutex::new(Vec::new()));
    state.events = Some(events.clone());
    state.trigger_history_query();
    state.history_search_edit = rune::TextEdit::new("ranked wins");
    state.commit_history_search_bar();
    let mut responses = Vec::new();
    for _ in 0..2 {
        let RiotCommand::QueryMatchHistory {
            generation,
            query,
            streamer_mode,
        } = rx.try_recv().unwrap()
        else {
            panic!("expected a history query")
        };
        assert!(!streamer_mode);
        let (stats, matches) = db
            .query_match_history(&query, streamer_mode, 1_735_500_000)
            .unwrap();
        responses.push(RiotEvent::MatchHistoryQueried {
            relax: None,
            generation,
            stats,
            matches,
        });
    }
    // Simulate the unfiltered query finishing last.
    events.lock().unwrap().extend(responses.into_iter().rev());
    state.drain_riot_events();
    let rows = state.history_filtered_matches.unwrap();
    assert!(!rows.is_empty() && rows.len() < state.recorded_matches.len());
    assert!(
        rows.iter()
            .all(|m| m.outcome == MatchOutcome::Win && m.queue_id == "competitive")
    );
}

#[tokio::test]
async fn real_service_handlers_capture_and_deterministically_replay_full_lifecycle() {
    let dir = std::env::temp_dir().join(format!("orb_real_service_replay_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let data_db_path = dir.join("data.db");
    let capture_db_path = dir.join("dev_capture.db");
    let _ = std::fs::remove_file(&data_db_path);
    let _ = std::fs::remove_file(&capture_db_path);

    let acct_a = "aaaa1111-2222-4333-8444-555566667777";
    let acct_b = "bbbb1111-2222-4333-8444-555566667777";
    let secret_token = "Bearer_SUPER_SECRET_TOKEN_XYZ";
    let secret_jwt = "ENTITLEMENT_SUPER_SECRET_JWT_XYZ";
    let secret_riot_id = "SecretAlpha#EUW";

    let phase_step = Arc::new(AtomicUsize::new(0));
    let phase_step_c = Arc::clone(&phase_step);
    let acct_a_s = acct_a.to_string();

    let (port, server_task) = spawn_mock_http(Arc::new(move |path, hit| {
        if path.starts_with("/session/v1/sessions/") {
            let loop_state = match phase_step_c.load(Ordering::SeqCst) {
                0 => "MENUS",
                1 => "PREGAME",
                2 => "INGAME",
                _ => "MENUS",
            };
            return MockRouteResponse::ok_json(json!({
                "loopState": loop_state,
                "loopStateMetadata": ""
            }));
        }
        if path == "/match-details/v1/matches/match-overtime-001" {
            // First hit returns HTTP 429 with Retry-After: 2 to test real SharedRateLimiter backoff!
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
                2 => MockRouteResponse::status(
                    503,
                    "Service Unavailable",
                    r#"{"errorCode":"CHAT_DISCONNECTED"}"#,
                ),
                _ => MockRouteResponse::ok_json(json!({ "friends": [] })),
            };
        }
        if path == "/chat/v4/presences" {
            return MockRouteResponse::ok_json(json!({ "presences": [] }));
        }
        if path == "/chat/v4/blocked" {
            return match hit {
                1 => MockRouteResponse::status(
                    503,
                    "Service Unavailable",
                    r#"{"errorCode":"CHAT_DISCONNECTED"}"#,
                ),
                _ => MockRouteResponse::ok_json(json!({ "blocked": [] })),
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

    let storage = Arc::new(Mutex::new(Storage::open(&data_db_path).unwrap()));
    {
        let mut db = storage.lock().unwrap();
        seed_unfinalized_match(&mut db, "match-overtime-001", acct_a, secret_riot_id);
        seed_unfinalized_match(&mut db, "match-remake-002", acct_a, secret_riot_id);
        seed_unfinalized_match(&mut db, "match-surrender-003", acct_a, secret_riot_id);
    }

    let dev_capture = DevCaptureSink::open(&capture_db_path).unwrap();
    let events = Arc::new(Mutex::new(Vec::<RiotEvent>::new()));
    let waker = noop_waker();
    let rate_limiter = SharedRateLimiter::new();
    let mut current_phase = GamePhase::WaitingForRiot;

    // 1. Real production phase transitions: WaitingForRiot -> Menu -> PreGame -> InGame -> PostGame
    let p0 = poll_session_phase_step(
        &remote,
        &auth_a,
        &mut current_phase,
        &dev_capture,
        &events,
        &waker,
    )
    .await
    .unwrap();
    assert_eq!(p0, GamePhase::Menu);

    phase_step.store(1, Ordering::SeqCst);
    let p1 = poll_session_phase_step(
        &remote,
        &auth_a,
        &mut current_phase,
        &dev_capture,
        &events,
        &waker,
    )
    .await
    .unwrap();
    assert_eq!(p1, GamePhase::PreGame);

    phase_step.store(2, Ordering::SeqCst);
    let p2 = poll_session_phase_step(
        &remote,
        &auth_a,
        &mut current_phase,
        &dev_capture,
        &events,
        &waker,
    )
    .await
    .unwrap();
    assert_eq!(p2, GamePhase::InGame);

    phase_step.store(3, Ordering::SeqCst);
    let p3 = poll_session_phase_step(
        &remote,
        &auth_a,
        &mut current_phase,
        &dev_capture,
        &events,
        &waker,
    )
    .await
    .unwrap();
    assert_eq!(p3, GamePhase::PostGame);

    // 2. Real production match finalization with real SharedRateLimiter 429 Retry-After=2s backoff!
    let t_429 = Instant::now();
    let ok_ot = finalize_match_with_retry(
        &remote,
        &storage,
        &auth_a,
        "match-overtime-001",
        &rate_limiter,
        &dev_capture,
        &events,
        &waker,
    )
    .await;
    let backoff_elapsed = t_429.elapsed();
    assert!(ok_ot, "overtime match must finalize after 429 retry");
    assert!(
        backoff_elapsed >= Duration::from_millis(1800),
        "SharedRateLimiter must honor Retry-After=2s backoff (actual {:?})",
        backoff_elapsed
    );

    // 3. Real production finalization for Remake and Surrender
    assert!(
        finalize_match_with_retry(
            &remote,
            &storage,
            &auth_a,
            "match-remake-002",
            &rate_limiter,
            &dev_capture,
            &events,
            &waker,
        )
        .await
    );
    assert!(
        finalize_match_with_retry(
            &remote,
            &storage,
            &auth_a,
            "match-surrender-003",
            &rate_limiter,
            &dev_capture,
            &events,
            &waker,
        )
        .await
    );

    // 4. Real production Friends & Blocklist 404 / 503 / 200 recovery handlers
    let local = LocalRiotClient::new(LockfileData {
        name: "Riot Client".into(),
        pid: 1234,
        port,
        password: "test-password".into(),
        protocol: "http".into(),
    })
    .unwrap();
    let catalog = StaticCatalog::default();
    assert!(matches!(
        load_friends_event(&local, &catalog, &dev_capture).await,
        RiotEvent::FriendsStopped
    ));
    assert!(matches!(
        load_friends_event(&local, &catalog, &dev_capture).await,
        RiotEvent::FriendsUnavailable
    ));
    assert!(matches!(
        load_friends_event(&local, &catalog, &dev_capture).await,
        RiotEvent::FriendsLoaded(_)
    ));
    assert!(matches!(
        load_blocklist_event(&local, &dev_capture).await,
        RiotEvent::BlocklistUnavailable
    ));
    assert!(matches!(
        load_blocklist_event(&local, &dev_capture).await,
        RiotEvent::BlocklistLoaded(_)
    ));

    // 5. Real production Disconnect & Account Switch handlers
    record_session_disconnect(
        &mut current_phase,
        CaptureDisconnectReason::LockfileRemoved,
        &dev_capture,
        &events,
        &waker,
    );
    assert_eq!(current_phase, GamePhase::WaitingForRiot);
    record_account_switch_transition(Some(acct_a), acct_b, &dev_capture);
    dev_capture.checkpoint();

    // Verify emitted RiotEvents included RateLimitNotice(Some(2)) and RecordedMatchesUpdated
    {
        let evs = events.lock().unwrap();
        assert!(
            evs.iter()
                .any(|e| matches!(e, RiotEvent::RateLimitNotice(Some(2))))
        );
        assert!(
            evs.iter()
                .any(|e| matches!(e, RiotEvent::RateLimitNotice(None)))
        );
        assert!(
            evs.iter()
                .any(|e| matches!(e, RiotEvent::RecordedMatchesUpdated(_)))
        );
    }

    // 6. Read back dev_capture.db and deterministically replay all captured events!
    let captured = read_capture_events(&capture_db_path).unwrap();
    let summary = replay_captured_events(&captured);
    assert_eq!(summary.phase_transitions.len(), 5);
    assert_eq!(
        summary.phase_transitions[0],
        ("WaitingforRiotClient".into(), "ConnectedMenu".into())
    );
    assert_eq!(summary.finalized_matches, 3);
    assert_eq!(summary.overtimes, 1);
    assert_eq!(summary.remakes, 1);
    assert_eq!(summary.surrenders, 1);
    assert_eq!(summary.rate_limits_429, 1);
    assert_eq!(summary.max_retry_after_secs, 2);
    assert_eq!(summary.chat_404_count, 1);
    assert_eq!(summary.chat_503_count, 2);
    assert!(
        summary
            .disconnects
            .contains(&CaptureDisconnectReason::ChatStopped404)
    );
    assert!(
        summary
            .disconnects
            .contains(&CaptureDisconnectReason::ChatUnavailable503)
    );
    assert!(
        summary
            .disconnects
            .contains(&CaptureDisconnectReason::LockfileRemoved)
    );
    assert_eq!(
        summary.account_switches,
        vec![(Some("acct_0001".to_string()), "acct_0002".to_string())]
    );

    // 7. Strict privacy / zero-leak byte scan on dev_capture.db
    drop(dev_capture);
    let raw_bytes = std::fs::read(&capture_db_path).unwrap();
    let raw_text = String::from_utf8_lossy(&raw_bytes);
    for forbidden in [
        acct_a,
        acct_b,
        "match-overtime-001",
        "match-remake-002",
        "match-surrender-003",
        secret_token,
        secret_jwt,
        secret_riot_id,
        "SecretPlayer0",
        "party-duo-secret",
    ] {
        assert!(
            !raw_text.contains(forbidden),
            "dev_capture.db leaked sensitive value: {forbidden}"
        );
    }

    server_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dev_capture_disabled_by_default_and_stops_immediately_on_deactivation() {
    assert!(
        !AppSettings::default().dev_capture_enabled,
        "dev_capture_enabled MUST default to false"
    );

    let dir = std::env::temp_dir().join(format!(
        "orb_dev_capture_toggle_test_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let capture_db_path = dir.join("dev_capture.db");
    let _ = std::fs::remove_file(&capture_db_path);

    // 1. When disabled, calling record_* does nothing and never creates dev_capture.db
    let sink = DevCaptureSink::disabled();
    assert!(!sink.is_enabled());
    sink.record_phase_transition("WaitingForRiot", "Menu", Some("real-puuid-1"));
    sink.record_account_switch(Some("real-puuid-1"), "real-puuid-2");
    assert!(
        !capture_db_path.exists(),
        "disabled DevCaptureSink must never create dev_capture.db"
    );

    // 2. Enabling writes sanitized events; disabling stops recording immediately!
    sink.set_enabled(true, &capture_db_path);
    assert!(sink.is_enabled());
    sink.record_phase_transition("WaitingForRiot", "Menu", Some("real-puuid-1"));
    sink.set_enabled(false, &capture_db_path);
    assert!(!sink.is_enabled());

    // Further calls after deactivation MUST NOT be recorded
    sink.record_phase_transition("Menu", "PreGame", Some("real-puuid-1"));
    sink.record_disconnect(CaptureDisconnectReason::LockfileRemoved);
    sink.record_account_switch(Some("real-puuid-1"), "real-puuid-2");

    let events = read_capture_events(&capture_db_path).unwrap();
    assert_eq!(
        events.len(),
        1,
        "no events may be recorded after set_enabled(false)"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
