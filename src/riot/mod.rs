pub mod api;
pub mod local;
pub mod static_data;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use notify::{EventKind, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::config::ConfigFile;
use crate::models::{
    AppSettings, FriendEntry, FriendStatus, GamePhase, MatchSummary, ParticipantRole, PlayerRecord,
    RankInfo, SavedAccount, SelectionState, ShopSnapshot, TeamSide,
};
use crate::platform;
use crate::riot::api::{RemoteRiotClient, RiotApiError, RiotSessionAuth, SeasonMetadata, parse_match_summary};
use crate::riot::local::{
    LocalRiotClient, LockfileData, ShooterLogInfo, connect_local_ws, parse_valorant_private_presence,
};
use crate::riot::static_data::{StaticCatalog, download_shop_icons, sync_static_catalog};
use crate::storage::Storage;

/// Live roster slot displayed in Agent Select or In-Game.
#[derive(Debug, Clone)]
pub struct RosterPlayer {
    pub puuid: String,
    pub team: TeamSide,
    pub role: ParticipantRole,
    pub is_self: bool,
    pub character_id: String,
    pub selection_state: SelectionState,
    pub account_level: Option<u32>,
    pub incognito: Option<bool>,
    pub hide_account_level: Option<bool>,
    pub current_rank: Option<RankInfo>,
    pub peak_rank: Option<RankInfo>,
    pub mmr_loading: bool,
    pub record: Option<PlayerRecord>,
}

/// Snapshot of the current match (Pre-Game or In-Game).
#[derive(Debug, Clone, Default)]
pub struct LiveMatchSnapshot {
    pub match_id: String,
    pub map_id: String,
    pub queue_id: String,
    pub mode_id: String,
    pub is_custom: bool,
    pub is_ffa: bool,
    pub server_label: String,
    pub self_team: TeamSide,
    pub enemy_lock_count: Option<(u32, u32)>,
    pub players: Vec<RosterPlayer>,
}

/// Commands sent from the Rune UI thread to the background Riot service.
#[derive(Debug, Clone)]
pub enum RiotCommand {
    InspectPlayer {
        puuid: String,
        depth: usize,
        generation: u64,
    },
    LoadShop,
    LoadFriends,
    SaveCurrentAccount,
    SwitchAccount(String),
    DeleteSavedAccount(String),
    RefreshStaticData,
    CheckUpdates,
    SetTrackRenames(bool),
}

/// Events sent from the background Riot service to the Rune UI thread.
#[derive(Debug, Clone)]
pub enum RiotEvent {
    PhaseChanged {
        phase: GamePhase,
        self_puuid: Option<String>,
        self_riot_id: Option<String>,
    },
    SelfRankUpdated {
        current: Option<RankInfo>,
        peak: Option<RankInfo>,
        account_level: Option<u32>,
    },
    NamesResolved(Vec<PlayerRecord>),
    MatchUpdated(LiveMatchSnapshot),
    PlayerRankLoaded {
        puuid: String,
        current: Option<RankInfo>,
        peak: Option<RankInfo>,
        record: Option<PlayerRecord>,
    },
    PlayerHistoryProgress {
        puuid: String,
        generation: u64,
        loaded: usize,
        total: usize,
        matches: Vec<MatchSummary>,
        rate_limited_secs: Option<u64>,
    },
    ShopLoaded(ShopSnapshot),
    FriendsLoaded(Vec<FriendEntry>),
    AccountsUpdated(Vec<SavedAccount>),
    StaticCatalogUpdated {
        catalog: StaticCatalog,
        refreshed: bool,
    },
    RateLimitNotice(Option<u64>),
    LocalDirectoriesChanged,
    ConfigReloaded(AppSettings),
    StatusMessage(String),
}

/// Spawn the single bounded Tokio background runtime (2 worker threads) driving Riot auth,
/// WebSocket lifecycle events, paced API requests, and static data caching.
pub fn spawn_riot_service(
    storage: Arc<Mutex<Storage>>,
    waker: rune::Waker,
    track_renames_initial: bool,
) -> (
    mpsc::UnboundedSender<RiotCommand>,
    Arc<Mutex<Vec<RiotEvent>>>,
) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<RiotCommand>();
    let event_queue: Arc<Mutex<Vec<RiotEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let event_queue_bg = Arc::clone(&event_queue);

    std::thread::Builder::new()
        .name("spot-riot-rt".to_string())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("failed to build Tokio runtime");

            rt.block_on(run_service_loop(
                storage,
                cmd_rx,
                event_queue_bg,
                waker,
                track_renames_initial,
            ));
        })
        .expect("failed to spawn Riot background thread");

    (cmd_tx, event_queue)
}

fn push_event(queue: &Arc<Mutex<Vec<RiotEvent>>>, waker: &rune::Waker, event: RiotEvent) {
    if let Ok(mut guard) = queue.lock() {
        guard.push(event);
    }
    waker();
}

async fn run_service_loop(
    storage: Arc<Mutex<Storage>>,
    mut cmd_rx: mpsc::UnboundedReceiver<RiotCommand>,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
    mut track_renames: bool,
) {
    let remote = match RemoteRiotClient::new() {
        Ok(c) => Arc::new(c),
        Err(e) => {
            warn!("failed to create remote HTTP client: {e}");
            return;
        }
    };

    // Load cached static catalog immediately and check `/v1/version` asynchronously.
    let mut catalog = storage
        .lock()
        .ok()
        .and_then(|s| StaticCatalog::load_from_storage(&s))
        .unwrap_or_default();
    if !catalog.manifest_id.is_empty() {
        push_event(
            &events,
            &waker,
            RiotEvent::StaticCatalogUpdated {
                catalog: catalog.clone(),
                refreshed: false,
            },
        );
    }

    match sync_static_catalog(remote.http(), (!catalog.manifest_id.is_empty()).then_some(&catalog))
        .await
    {
        Ok((new_cat, refreshed)) => {
            if refreshed {
                if let Ok(json) = serde_json::to_string(&new_cat)
                    && let Ok(db) = storage.lock()
                {
                    let _ = db.put_static_cache(
                        "catalog_v3",
                        &new_cat.manifest_id,
                        &json,
                        new_cat.updated_at,
                    );
                }
            }
            catalog = new_cat;
            push_event(
                &events,
                &waker,
                RiotEvent::StaticCatalogUpdated {
                    catalog: catalog.clone(),
                    refreshed,
                },
            );
        }
        Err(e) => {
            warn!("valorant-api.com sync failed (using cached data if any): {e}");
        }
    }

    // Watch Riot Client lockfile folder so we react immediately on launch/close.
    let (fs_tx, mut fs_rx) = mpsc::unbounded_channel::<()>();
    let _watcher = start_lockfile_watcher(fs_tx);

    // Watch central `config.toml` so AI-agent or manual edits hot-reload immediately.
    let (cfg_tx, mut cfg_rx) = mpsc::unbounded_channel::<()>();
    let _cfg_watcher = start_config_watcher(cfg_tx);

    let mut active_auth: Option<RiotSessionAuth> = None;
    let mut seasons = SeasonMetadata::default();
    let mut current_phase = GamePhase::WaitingForRiot;
    let mut last_queue_id = String::new();
    let mut last_core_match_id: Option<String> = None;
    let mut cached_ranks: HashMap<String, (Option<RankInfo>, Option<RankInfo>)> = HashMap::new();

    let mut reconnect_tick = tokio::time::interval(Duration::from_secs(3));
    let mut pregame_poll = tokio::time::interval(Duration::from_millis(1800));
    let mut active_pregame_id: Option<String> = None;

    loop {
        // Attempt auto-auth whenever disconnected.
        if active_auth.is_none()
            && let Ok(lockfile) = LockfileData::read_default()
            && let Ok(local) = LocalRiotClient::new(lockfile.clone())
        {
            match bootstrap_session(&local, &remote, &catalog).await {
                Ok(BootstrapResult::RiotClientOnly { alias }) => {
                    if !matches!(current_phase, GamePhase::WaitingForValorant { .. }) {
                        current_phase = GamePhase::WaitingForValorant {
                            local_alias: alias.clone(),
                        };
                        push_event(
                            &events,
                            &waker,
                            RiotEvent::PhaseChanged {
                                phase: current_phase.clone(),
                                self_puuid: None,
                                self_riot_id: alias,
                            },
                        );
                    }
                }
                Ok(BootstrapResult::Connected {
                    auth,
                    self_riot_id,
                    season_meta,
                    initial_phase,
                }) => {
                    info!("connected to local Riot Client & VALORANT session");
                    seasons = season_meta;
                    current_phase = initial_phase.clone();
                    if let Ok(mut db) = storage.lock()
                        && let Some((name, tag)) = self_riot_id.as_deref().and_then(|s| s.split_once('#'))
                    {
                        let _ = db.observe_player(
                            &auth.self_puuid,
                            name,
                            tag,
                            false,
                            Utc::now().timestamp(),
                            track_renames,
                        );
                    }
                    push_event(
                        &events,
                        &waker,
                        RiotEvent::PhaseChanged {
                            phase: initial_phase.clone(),
                            self_puuid: Some(auth.self_puuid.clone()),
                            self_riot_id: self_riot_id.clone(),
                        },
                    );
                    // Fetch self current + peak rank and account level in parallel once on connect.
                    let (ranks_res, level_res) = tokio::join!(
                        remote.get_player_ranks(&auth, &auth.self_puuid, &seasons),
                        remote.get_account_level(&auth)
                    );
                    let self_level = level_res.ok().filter(|&l| l > 0);
                    if let Ok(ranks) = ranks_res {
                        cached_ranks.insert(
                            auth.self_puuid.clone(),
                            (ranks.current.clone(), ranks.peak.clone()),
                        );
                        if let Ok(db) = storage.lock() {
                            let (gname, gtag) = self_riot_id
                                .as_deref()
                                .and_then(|s| s.split_once('#'))
                                .unwrap_or(("", ""));
                            let _ = db.upsert_account(
                                &auth.self_puuid,
                                gname,
                                gtag,
                                &auth.region,
                                &auth.shard,
                                self_level,
                                ranks.current.as_ref().map(|r| r.tier),
                                ranks.current.as_ref().and_then(|r| r.rr),
                                ranks.peak.as_ref().map(|r| r.tier),
                                None,
                                Utc::now().timestamp(),
                            );
                            if let Ok(accts) = db.list_saved_accounts() {
                                push_event(&events, &waker, RiotEvent::AccountsUpdated(accts));
                            }
                        }
                        push_event(
                            &events,
                            &waker,
                            RiotEvent::SelfRankUpdated {
                                current: ranks.current,
                                peak: ranks.peak,
                                account_level: self_level,
                            },
                        );
                    } else if let Some(lvl) = self_level {
                        push_event(
                            &events,
                            &waker,
                            RiotEvent::SelfRankUpdated {
                                current: None,
                                peak: None,
                                account_level: Some(lvl),
                            },
                        );
                    }
                    // Immediately hydrate active Pre-Game or In-Game match if Spot was launched mid-match!
                    match initial_phase {
                        GamePhase::PreGame => {
                            if let Ok(mid) = remote.get_pregame_match_id(&auth).await {
                                active_pregame_id = Some(mid.clone());
                                if let Ok(pg) = remote.get_pregame_match(&auth, &mid).await {
                                    if !pg.queue_id.is_empty() {
                                        last_queue_id = pg.queue_id.clone();
                                    }
                                    let snap = build_pregame_snapshot(&pg, &auth.self_puuid, &cached_ranks, &storage);
                                    let puuids: Vec<String> = snap.players.iter().map(|p| p.puuid.clone()).collect();
                                    push_event(&events, &waker, RiotEvent::MatchUpdated(snap));
                                    enrich_players(
                                        Arc::clone(&remote),
                                        Arc::clone(&storage),
                                        auth.clone(),
                                        seasons.clone(),
                                        puuids,
                                        track_renames,
                                        Arc::clone(&events),
                                        waker.clone(),
                                    );
                                }
                            }
                        }
                        GamePhase::InGame => {
                            if let Ok(mid) = remote.get_coregame_match_id(&auth).await {
                                last_core_match_id = Some(mid.clone());
                                if let Ok(cg) = remote.get_coregame_match(&auth, &mid).await {
                                    let snap = build_coregame_snapshot(&cg, &auth.self_puuid, &last_queue_id, &cached_ranks, &storage);
                                    let puuids: Vec<String> = snap.players.iter().map(|p| p.puuid.clone()).collect();
                                    push_event(&events, &waker, RiotEvent::MatchUpdated(snap));
                                    enrich_players(
                                        Arc::clone(&remote),
                                        Arc::clone(&storage),
                                        auth.clone(),
                                        seasons.clone(),
                                        puuids,
                                        track_renames,
                                        Arc::clone(&events),
                                        waker.clone(),
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                    active_auth = Some(auth);
                    // Spawn local WS listener that notifies us on phase/RMS changes.
                    let ws_lf = lockfile.clone();
                    let ws_events = Arc::clone(&events);
                    let ws_waker = waker.clone();
                    let ws_remote = Arc::clone(&remote);
                    let ws_auth = active_auth.clone().unwrap();
                    let ws_seasons = seasons.clone();
                    let ws_storage = Arc::clone(&storage);
                    tokio::spawn(async move {
                        run_local_ws_listener(
                            ws_lf,
                            ws_auth,
                            ws_remote,
                            ws_seasons,
                            ws_storage,
                            ws_events,
                            ws_waker,
                            track_renames,
                        )
                        .await;
                    });
                }
                Err(e) => {
                    debug!("auto-auth waiting: {e}");
                }
            }
        }

        tokio::select! {
            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    RiotCommand::SetTrackRenames(v) => {
                        track_renames = v;
                    }
                    RiotCommand::RefreshStaticData => {
                        match sync_static_catalog(remote.http(), (!catalog.manifest_id.is_empty()).then_some(&catalog)).await {
                            Ok((new_cat, refreshed)) => {
                                if refreshed
                                    && let Ok(json) = serde_json::to_string(&new_cat)
                                    && let Ok(db) = storage.lock()
                                {
                                    let _ = db.put_static_cache("catalog_v3", &new_cat.manifest_id, &json, new_cat.updated_at);
                                }
                                catalog = new_cat;
                                push_event(&events, &waker, RiotEvent::StaticCatalogUpdated { catalog: catalog.clone(), refreshed });
                            }
                            Err(e) => {
                                push_event(&events, &waker, RiotEvent::StatusMessage(format!("Static refresh failed: {e}")));
                            }
                        }
                    }
                    RiotCommand::InspectPlayer { puuid, depth, generation } => {
                        let Some(auth) = active_auth.clone() else {
                            push_event(&events, &waker, RiotEvent::PlayerHistoryProgress {
                                puuid,
                                generation,
                                loaded: 0,
                                total: 0,
                                matches: Vec::new(),
                                rate_limited_secs: None,
                            });
                            continue;
                        };
                        let remote_c = Arc::clone(&remote);
                        let storage_c = Arc::clone(&storage);
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        tokio::spawn(async move {
                            load_player_history_on_demand(
                                remote_c,
                                storage_c,
                                auth,
                                puuid,
                                depth,
                                generation,
                                events_c,
                                waker_c,
                            ).await;
                        });
                    }
                    RiotCommand::LoadShop => {
                        let Some(auth) = active_auth.clone() else {
                            push_event(&events, &waker, RiotEvent::StatusMessage("Connect to VALORANT to load your Daily Shop".to_string()));
                            continue;
                        };
                        let remote_c = Arc::clone(&remote);
                        let cat_c = catalog.clone();
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        tokio::spawn(async move {
                            match remote_c.post_storefront(&auth, &cat_c).await {
                                Ok(shop) => {
                                    let mut icon_jobs = Vec::new();
                                    for o in &shop.daily_offers {
                                        if let Some(u) = &o.icon_url {
                                            icon_jobs.push((o.offer_id.clone(), u.clone()));
                                        }
                                    }
                                    for o in &shop.night_market {
                                        if let Some(u) = &o.icon_url {
                                            icon_jobs.push((o.offer_id.clone(), u.clone()));
                                        }
                                    }
                                    if let Some(b) = &shop.featured_bundle
                                        && let Some(u) = &b.icon_url
                                    {
                                        icon_jobs.push((b.bundle_uuid.clone(), u.clone()));
                                    }
                                    download_shop_icons(remote_c.http(), &cat_c.manifest_id, icon_jobs).await;
                                    push_event(&events_c, &waker_c, RiotEvent::ShopLoaded(shop));
                                }
                                Err(e) => {
                                    push_event(&events_c, &waker_c, RiotEvent::StatusMessage(format!("Failed to load shop: {e}")));
                                }
                            }
                        });
                    }
                    RiotCommand::LoadFriends => {
                        let cat_c = catalog.clone();
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        tokio::spawn(async move {
                            if let Ok(lf) = LockfileData::read_default()
                                && let Ok(local) = LocalRiotClient::new(lf)
                            {
                                let friends = load_friends_with_presences(&local, &cat_c).await;
                                push_event(&events_c, &waker_c, RiotEvent::FriendsLoaded(friends));
                            }
                        });
                    }
                    RiotCommand::SaveCurrentAccount => {
                        let Some(auth) = active_auth.clone() else {
                            push_event(&events, &waker, RiotEvent::StatusMessage("Sign in to Riot Client first".to_string()));
                            continue;
                        };
                        match platform::snapshot_riot_private_settings()
                            .and_then(|raw| platform::dpapi_protect(&raw))
                        {
                            Ok(blob) => {
                                let (gname, gtag) = if let Ok(lf) = LockfileData::read_default()
                                    && let Ok(local) = LocalRiotClient::new(lf)
                                    && let Ok(al) = local.fetch_active_alias().await
                                {
                                    (al.game_name, al.tag_line)
                                } else {
                                    (String::new(), String::new())
                                };
                                let (cur_tier, cur_rr, peak_tier) = cached_ranks
                                    .get(&auth.self_puuid)
                                    .map(|(c, p)| {
                                        (
                                            c.as_ref().map(|r| r.tier),
                                            c.as_ref().and_then(|r| r.rr),
                                            p.as_ref().map(|r| r.tier),
                                        )
                                    })
                                    .unwrap_or((None, None, None));
                                if let Ok(db) = storage.lock() {
                                    let _ = db.upsert_account(
                                        &auth.self_puuid,
                                        &gname,
                                        &gtag,
                                        &auth.region,
                                        &auth.shard,
                                        None,
                                        cur_tier,
                                        cur_rr,
                                        peak_tier,
                                        Some(&blob),
                                        Utc::now().timestamp(),
                                    );
                                    if let Ok(accts) = db.list_saved_accounts() {
                                        push_event(&events, &waker, RiotEvent::AccountsUpdated(accts));
                                    }
                                }
                                push_event(&events, &waker, RiotEvent::StatusMessage("Account session saved (Windows DPAPI encrypted)".to_string()));
                            }
                            Err(e) => {
                                push_event(&events, &waker, RiotEvent::StatusMessage(e));
                            }
                        }
                    }
                    RiotCommand::SwitchAccount(target_puuid) => {
                        let blob_opt = storage
                            .lock()
                            .ok()
                            .and_then(|db| db.get_account_session_blob(&target_puuid).ok().flatten());
                        let Some(blob) = blob_opt else {
                            push_event(&events, &waker, RiotEvent::StatusMessage("Session missing — sign in through Riot Client first".to_string()));
                            continue;
                        };
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        tokio::task::spawn_blocking(move || {
                            match platform::dpapi_unprotect(&blob)
                                .and_then(|yaml| platform::switch_riot_account_and_launch(&yaml))
                            {
                                Ok(()) => push_event(&events_c, &waker_c, RiotEvent::StatusMessage("Switched account and launched Riot Client".to_string())),
                                Err(e) => push_event(&events_c, &waker_c, RiotEvent::StatusMessage(e)),
                            }
                        });
                    }
                    RiotCommand::DeleteSavedAccount(target_puuid) => {
                        if let Ok(db) = storage.lock() {
                            let _ = db.delete_saved_account(&target_puuid);
                            if let Ok(accts) = db.list_saved_accounts() {
                                push_event(&events, &waker, RiotEvent::AccountsUpdated(accts));
                            }
                        }
                    }
                    RiotCommand::CheckUpdates => {
                        push_event(&events, &waker, RiotEvent::StatusMessage("Checked for updates (unpackaged dev build)".to_string()));
                    }
                }
            }
            Some(()) = cfg_rx.recv() => {
                let cfg = ConfigFile::default_file();
                if let Ok(new_settings) = cfg.load() {
                    track_renames = new_settings.rename_history_enabled;
                    push_event(&events, &waker, RiotEvent::ConfigReloaded(new_settings));
                }
            }
            Some(()) = fs_rx.recv() => {
                if LockfileData::read_default().is_err() && active_auth.is_some() {
                    active_auth = None;
                    active_pregame_id = None;
                    last_core_match_id = None;
                    current_phase = GamePhase::WaitingForRiot;
                    push_event(&events, &waker, RiotEvent::PhaseChanged {
                        phase: GamePhase::WaitingForRiot,
                        self_puuid: None,
                        self_riot_id: None,
                    });
                }
            }
            _ = pregame_poll.tick(), if active_pregame_id.is_some() => {
                if let (Some(auth), Some(match_id)) = (&active_auth, &active_pregame_id) {
                    if let Ok(pg) = remote.get_pregame_match(auth, match_id).await {
                        if !pg.queue_id.is_empty() {
                            last_queue_id = pg.queue_id.clone();
                        }
                        let snap = build_pregame_snapshot(&pg, &auth.self_puuid, &cached_ranks, &storage);
                        push_event(&events, &waker, RiotEvent::MatchUpdated(snap));
                    } else {
                        active_pregame_id = None;
                    }
                }
            }
            _ = reconnect_tick.tick() => {
                if let Some(auth) = &active_auth {
                    // Check if lockfile disappeared.
                    if LockfileData::read_default().is_err() {
                        active_auth = None;
                        active_pregame_id = None;
                        current_phase = GamePhase::WaitingForRiot;
                        push_event(&events, &waker, RiotEvent::PhaseChanged {
                            phase: GamePhase::WaitingForRiot,
                            self_puuid: None,
                            self_riot_id: None,
                        });
                    } else if let Ok(sess) = remote.get_session(auth).await {
                        match sess.loop_state.as_str() {
                            "PREGAME" => {
                                if current_phase != GamePhase::PreGame || active_pregame_id.is_none() {
                                    current_phase = GamePhase::PreGame;
                                    push_event(&events, &waker, RiotEvent::PhaseChanged {
                                        phase: GamePhase::PreGame,
                                        self_puuid: Some(auth.self_puuid.clone()),
                                        self_riot_id: None,
                                    });
                                    if let Ok(mid) = remote.get_pregame_match_id(auth).await {
                                        active_pregame_id = Some(mid.clone());
                                        if let Ok(pg) = remote.get_pregame_match(auth, &mid).await {
                                            if !pg.queue_id.is_empty() {
                                                last_queue_id = pg.queue_id.clone();
                                            }
                                            let snap = build_pregame_snapshot(&pg, &auth.self_puuid, &cached_ranks, &storage);
                                            let puuids: Vec<String> = snap.players.iter().map(|p| p.puuid.clone()).collect();
                                            push_event(&events, &waker, RiotEvent::MatchUpdated(snap));
                                            enrich_players(
                                                Arc::clone(&remote),
                                                Arc::clone(&storage),
                                                auth.clone(),
                                                seasons.clone(),
                                                puuids,
                                                track_renames,
                                                Arc::clone(&events),
                                                waker.clone(),
                                            );
                                        }
                                    }
                                }
                            }
                            "INGAME" => {
                                active_pregame_id = None;
                                if current_phase != GamePhase::InGame || last_core_match_id.is_none() {
                                    current_phase = GamePhase::InGame;
                                    push_event(&events, &waker, RiotEvent::PhaseChanged {
                                        phase: GamePhase::InGame,
                                        self_puuid: Some(auth.self_puuid.clone()),
                                        self_riot_id: None,
                                    });
                                    if let Ok(mid) = remote.get_coregame_match_id(auth).await {
                                        last_core_match_id = Some(mid.clone());
                                        if let Ok(cg) = remote.get_coregame_match(auth, &mid).await {
                                            let snap = build_coregame_snapshot(&cg, &auth.self_puuid, &last_queue_id, &cached_ranks, &storage);
                                            let puuids: Vec<String> = snap.players.iter().map(|p| p.puuid.clone()).collect();
                                            push_event(&events, &waker, RiotEvent::MatchUpdated(snap));
                                            enrich_players(
                                                Arc::clone(&remote),
                                                Arc::clone(&storage),
                                                auth.clone(),
                                                seasons.clone(),
                                                puuids,
                                                track_renames,
                                                Arc::clone(&events),
                                                waker.clone(),
                                            );
                                        }
                                    }
                                }
                            }
                            _ => {
                                active_pregame_id = None;
                                if current_phase == GamePhase::InGame {
                                    current_phase = GamePhase::PostGame;
                                    push_event(&events, &waker, RiotEvent::PhaseChanged {
                                        phase: GamePhase::PostGame,
                                        self_puuid: Some(auth.self_puuid.clone()),
                                        self_riot_id: None,
                                    });
                                    if let Some(last_mid) = last_core_match_id.take() {
                                        let r = Arc::clone(&remote);
                                        let s = Arc::clone(&storage);
                                        let a = auth.clone();
                                        let ev = Arc::clone(&events);
                                        let wk = waker.clone();
                                        let seas = seasons.clone();
                                        tokio::spawn(async move {
                                            tokio::time::sleep(Duration::from_secs(3)).await;
                                            if let Ok(raw) = r.get_match_details_raw(&a, &last_mid).await
                                                && let Ok(db) = s.lock()
                                            {
                                                let _ = db.put_match_payload(&last_mid, "", Utc::now().timestamp(), &raw, Utc::now().timestamp());
                                            }
                                            if let Ok(ranks) = r.get_player_ranks(&a, &a.self_puuid, &seas).await {
                                                push_event(&ev, &wk, RiotEvent::SelfRankUpdated {
                                                    current: ranks.current,
                                                    peak: ranks.peak,
                                                    account_level: None,
                                                });
                                            }
                                            push_event(&ev, &wk, RiotEvent::PhaseChanged {
                                                phase: GamePhase::Menu,
                                                self_puuid: Some(a.self_puuid.clone()),
                                                self_riot_id: None,
                                            });
                                        });
                                    }
                                } else if current_phase != GamePhase::PostGame {
                                    // In MENUS: inspect local presence to distinguish Menu vs InQueue (MATCHMAKING).
                                    let detected = detect_menu_or_queue_phase(&auth.self_puuid).await;
                                    if current_phase != detected {
                                        current_phase = detected.clone();
                                        push_event(&events, &waker, RiotEvent::PhaseChanged {
                                            phase: detected,
                                            self_puuid: Some(auth.self_puuid.clone()),
                                            self_riot_id: None,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

enum BootstrapResult {
    RiotClientOnly {
        alias: Option<String>,
    },
    Connected {
        auth: RiotSessionAuth,
        self_riot_id: Option<String>,
        season_meta: SeasonMetadata,
        initial_phase: GamePhase,
    },
}

async fn bootstrap_session(
    local: &LocalRiotClient,
    remote: &RemoteRiotClient,
    catalog: &StaticCatalog,
) -> Result<BootstrapResult, String> {
    let ent = local
        .fetch_entitlements()
        .await
        .map_err(|e| format!("entitlements: {e}"))?;

    let alias = local.fetch_active_alias().await.ok().and_then(|a| {
        if a.game_name.is_empty() {
            None
        } else {
            Some(format!("{}#{}", a.game_name, a.tag_line))
        }
    });

    let log_info = ShooterLogInfo::read_default().unwrap_or_default();
    let Some(shard) = log_info.shard else {
        return Ok(BootstrapResult::RiotClientOnly { alias });
    };
    let region = log_info.region.unwrap_or_else(|| shard.clone());
    let client_version = log_info
        .client_version
        .or_else(|| (!catalog.riot_client_version.is_empty()).then(|| catalog.riot_client_version.clone()))
        .ok_or_else(|| "missing client version".to_string())?;

    let auth = RiotSessionAuth {
        access_token: ent.access_token,
        entitlements_jwt: ent.token,
        client_version,
        client_platform: RiotSessionAuth::default_client_platform_b64(),
        region,
        shard,
        self_puuid: ent.subject,
    };

    let season_meta = remote.get_seasons(&auth).await.unwrap_or_default();

    // Determine initial phase from local presence or GLZ session.
    let mut initial_phase = GamePhase::Menu;
    if let Ok(presences) = local.fetch_presences().await {
        for p in presences.presences {
            if p.puuid.eq_ignore_ascii_case(&auth.self_puuid)
                && p.product == "valorant"
                && let Some(priv_b64) = p.private.as_deref()
                && let Some(parsed) = parse_valorant_private_presence(priv_b64)
            {
                initial_phase = phase_from_parsed_presence(&parsed);
            }
        }
    }

    Ok(BootstrapResult::Connected {
        auth,
        self_riot_id: alias,
        season_meta,
        initial_phase,
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_local_ws_listener(
    lockfile: LockfileData,
    auth: RiotSessionAuth,
    remote: Arc<RemoteRiotClient>,
    seasons: SeasonMetadata,
    storage: Arc<Mutex<Storage>>,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
    track_renames: bool,
) {
    let Ok(mut ws) = connect_local_ws(&lockfile).await else {
        return;
    };

    for topic in [
        "OnJsonApiEvent_chat_v4_presences",
        "OnJsonApiEvent_riot-messaging-service_v1_message",
        "OnJsonApiEvent_rnet-lifecycle_v1_product-context-phase",
    ] {
        let frame = format!("[5, \"{topic}\"]");
        if ws.send(Message::Text(frame.into())).await.is_err() {
            return;
        }
    }

    let mut last_phase: Option<GamePhase> = None;
    while let Some(Ok(msg)) = ws.next().await {
        let Message::Text(text) = msg else { continue };
        let Ok(arr) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let Some(topic) = arr.get(1).and_then(|v| v.as_str()) else {
            continue;
        };
        if topic == "OnJsonApiEvent_chat_v4_presences"
            && let Some(presences) = arr.pointer("/2/data/presences").and_then(|v| v.as_array())
        {
            for p in presences {
                let is_self = p
                    .get("puuid")
                    .and_then(|x| x.as_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case(&auth.self_puuid));
                if !is_self {
                    continue;
                }
                if let Some(priv_b64) = p.get("private").and_then(|x| x.as_str())
                    && let Some(parsed) = parse_valorant_private_presence(priv_b64)
                {
                    let phase = phase_from_parsed_presence(&parsed);
                    if last_phase.as_ref() != Some(&phase) {
                        last_phase = Some(phase.clone());
                        push_event(
                            &events,
                            &waker,
                            RiotEvent::PhaseChanged {
                                phase,
                                self_puuid: Some(auth.self_puuid.clone()),
                                self_riot_id: None,
                            },
                        );
                    }
                }
            }
        }
        let _ = (&remote, &seasons, &storage, track_renames);
    }
}

fn phase_from_parsed_presence(parsed: &local::ParsedPresence) -> GamePhase {
    match parsed.session_loop_state.as_deref() {
        Some("PREGAME") => GamePhase::PreGame,
        Some("INGAME") => GamePhase::InGame,
        _ => {
            if parsed
                .party_state
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case("MATCHMAKING"))
            {
                let party_size = match (parsed.party_size, parsed.max_party_size) {
                    (Some(s), Some(m)) => Some((s, m)),
                    _ => None,
                };
                GamePhase::InQueue {
                    queue_id: parsed.queue_id.clone().unwrap_or_default(),
                    party_size,
                }
            } else {
                GamePhase::Menu
            }
        }
    }
}

async fn detect_menu_or_queue_phase(self_puuid: &str) -> GamePhase {
    if let Ok(lf) = LockfileData::read_default()
        && let Ok(local) = LocalRiotClient::new(lf)
        && let Ok(presences) = local.fetch_presences().await
    {
        for p in presences.presences {
            if p.puuid.eq_ignore_ascii_case(self_puuid)
                && p.product == "valorant"
                && let Some(priv_b64) = p.private.as_deref()
                && let Some(parsed) = parse_valorant_private_presence(priv_b64)
            {
                return phase_from_parsed_presence(&parsed);
            }
        }
    }
    GamePhase::Menu
}

fn build_pregame_snapshot(
    pg: &api::PregameMatchResponse,
    self_puuid: &str,
    cached_ranks: &HashMap<String, (Option<RankInfo>, Option<RankInfo>)>,
    storage: &Arc<Mutex<Storage>>,
) -> LiveMatchSnapshot {
    let db = storage.lock().ok();
    let mut players = Vec::new();
    let self_team = pg
        .ally_team
        .as_ref()
        .map(|t| match t.team_id.as_str() {
            "Blue" => TeamSide::Blue,
            "Red" => TeamSide::Red,
            _ => TeamSide::Unknown,
        })
        .unwrap_or(TeamSide::Unknown);

    if let Some(ally) = &pg.ally_team {
        for p in &ally.players {
            let sel = if p.character_id.is_empty() {
                SelectionState::Choosing
            } else if p.character_selection_state.eq_ignore_ascii_case("locked") {
                SelectionState::Locked
            } else {
                SelectionState::Selected
            };
            let (cur, pk) = cached_ranks
                .get(&p.subject)
                .cloned()
                .unwrap_or((None, None));
            let rec = db
                .as_ref()
                .and_then(|s| s.get_player_record(&p.subject).ok().flatten());
            players.push(RosterPlayer {
                puuid: p.subject.clone(),
                team: self_team,
                role: ParticipantRole::Player,
                is_self: p.subject.eq_ignore_ascii_case(self_puuid),
                character_id: p.character_id.clone(),
                selection_state: sel,
                account_level: Some(p.player_identity.account_level),
                incognito: Some(p.player_identity.incognito),
                hide_account_level: Some(p.player_identity.hide_account_level),
                current_rank: cur,
                peak_rank: pk,
                mmr_loading: true,
                record: rec,
            });
        }
    }

    LiveMatchSnapshot {
        match_id: pg.id.clone(),
        map_id: pg.map_id.clone(),
        queue_id: pg.queue_id.clone(),
        mode_id: pg.mode.clone(),
        is_custom: pg.provisioning_flow_id.eq_ignore_ascii_case("CustomGame"),
        is_ffa: false,
        server_label: format_server_pod(&pg.game_pod_id),
        self_team,
        enemy_lock_count: (pg.enemy_team_size > 0)
            .then_some((pg.enemy_team_lock_count, pg.enemy_team_size)),
        players,
    }
}

fn build_coregame_snapshot(
    cg: &api::CoreGameMatchResponse,
    self_puuid: &str,
    queue_id: &str,
    cached_ranks: &HashMap<String, (Option<RankInfo>, Option<RankInfo>)>,
    storage: &Arc<Mutex<Storage>>,
) -> LiveMatchSnapshot {
    let db = storage.lock().ok();
    let is_custom = cg.provisioning_flow.eq_ignore_ascii_case("CustomGame");

    // Detect FFA Deathmatch: queue/mode is deathmatch, OR TeamID != Blue/Red, OR all >5 players share one team.
    let active_team_ids: Vec<&str> = cg
        .players
        .iter()
        .filter(|p| !p.is_coach && p.is_associated)
        .map(|p| p.team_id.as_str())
        .collect();
    let all_same_team = active_team_ids.len() > 5
        && active_team_ids
            .first()
            .is_some_and(|first| active_team_ids.iter().all(|t| t.eq_ignore_ascii_case(first)));
    let is_ffa = queue_id.eq_ignore_ascii_case("deathmatch")
        || cg.mode_id.to_ascii_lowercase().contains("deathmatch")
        || all_same_team
        || (!active_team_ids.is_empty()
            && active_team_ids
                .iter()
                .all(|t| !t.eq_ignore_ascii_case("Blue") && !t.eq_ignore_ascii_case("Red")));

    let self_team = if is_ffa {
        TeamSide::Unknown
    } else {
        cg.players
            .iter()
            .find(|p| p.subject.eq_ignore_ascii_case(self_puuid) && !p.is_coach && p.is_associated)
            .map(|p| match p.team_id.as_str() {
                "Blue" => TeamSide::Blue,
                "Red" => TeamSide::Red,
                _ => TeamSide::Unknown,
            })
            .unwrap_or(TeamSide::Unknown)
    };

    let players = cg
        .players
        .iter()
        .map(|p| {
            let side = match p.team_id.as_str() {
                "Blue" => TeamSide::Blue,
                "Red" => TeamSide::Red,
                _ => TeamSide::Unknown,
            };
            let role = if p.is_coach {
                ParticipantRole::Coach
            } else if is_custom && !p.is_associated {
                ParticipantRole::Observer
            } else {
                ParticipantRole::Player
            };
            let (cur, pk) = cached_ranks
                .get(&p.subject)
                .cloned()
                .unwrap_or((None, None));
            let rec = db
                .as_ref()
                .and_then(|s| s.get_player_record(&p.subject).ok().flatten());
            RosterPlayer {
                puuid: p.subject.clone(),
                team: side,
                role,
                is_self: p.subject.eq_ignore_ascii_case(self_puuid),
                character_id: p.character_id.clone(),
                selection_state: SelectionState::Locked,
                account_level: Some(p.player_identity.account_level),
                incognito: Some(p.player_identity.incognito),
                hide_account_level: Some(p.player_identity.hide_account_level),
                current_rank: cur,
                peak_rank: pk,
                mmr_loading: true,
                record: rec,
            }
        })
        .collect();

    LiveMatchSnapshot {
        match_id: cg.match_id.clone(),
        map_id: cg.map_id.clone(),
        queue_id: queue_id.to_string(),
        mode_id: cg.mode_id.clone(),
        is_custom,
        is_ffa,
        server_label: format_server_pod(&cg.game_pod_id),
        self_team,
        enemy_lock_count: None,
        players,
    }
}

async fn load_friends_with_presences(
    local: &LocalRiotClient,
    catalog: &StaticCatalog,
) -> Vec<FriendEntry> {
    let (friends_res, presences_res) = tokio::join!(local.fetch_friends(), local.fetch_presences());
    let Ok(friends) = friends_res else {
        return Vec::new();
    };
    let presence_map: HashMap<String, local::LocalPresence> = presences_res
        .map(|p| {
            p.presences
                .into_iter()
                .map(|pr| (pr.puuid.to_ascii_lowercase(), pr))
                .collect()
        })
        .unwrap_or_default();

    let mut list: Vec<FriendEntry> = friends
        .friends
        .into_iter()
        .map(|f| {
            let key = f.puuid.to_ascii_lowercase();
            let (status, activity_detail, party_info) = if let Some(pr) = presence_map.get(&key) {
                if pr.product == "valorant" {
                    if let Some(parsed) = pr
                        .private
                        .as_deref()
                        .and_then(parse_valorant_private_presence)
                    {
                        let party = match (parsed.party_size, parsed.max_party_size) {
                            (Some(s), Some(m)) if m > 1 => Some((s, m)),
                            _ => None,
                        };
                        match parsed.session_loop_state.as_deref() {
                            Some("INGAME") => {
                                let map = parsed
                                    .map_id
                                    .as_deref()
                                    .and_then(|m| catalog.map_name(m))
                                    .unwrap_or("Match");
                                let detail = match (parsed.ally_score, parsed.enemy_score) {
                                    (Some(a), Some(e)) => format!("In-Game · {map} · {a}–{e}"),
                                    _ => format!("In-Game · {map}"),
                                };
                                (FriendStatus::InGame, detail, party)
                            }
                            Some("PREGAME") => {
                                (FriendStatus::AgentSelect, "Agent Select".to_string(), party)
                            }
                            _ if pr.state == "away" || parsed.is_idle => {
                                (FriendStatus::Away, "Away".to_string(), party)
                            }
                            _ => {
                                let q = parsed
                                    .queue_id
                                    .as_deref()
                                    .map(|q| catalog.queue_display_name(q, "", false))
                                    .filter(|s| !s.is_empty());
                                let detail = match (q, party) {
                                    (Some(q), Some((s, m))) => format!("{q} · Party {s}/{m}"),
                                    (None, Some((s, m))) => format!("In Menus · Party {s}/{m}"),
                                    (Some(q), None) => format!("In Menus · {q}"),
                                    (None, None) => "In Menus".to_string(),
                                };
                                (FriendStatus::InMenus, detail, party)
                            }
                        }
                    } else if pr.state == "away" {
                        (FriendStatus::Away, "Away".to_string(), None)
                    } else {
                        (FriendStatus::InMenus, "In Menus".to_string(), None)
                    }
                } else if pr.state == "away" {
                    (FriendStatus::Away, "Away".to_string(), None)
                } else {
                    (FriendStatus::OtherGame, "Riot Client".to_string(), None)
                }
            } else {
                (FriendStatus::Offline, "Offline".to_string(), None)
            };

            FriendEntry {
                puuid: f.puuid,
                game_name: f.game_name,
                tag_line: f.game_tag,
                status,
                activity_detail,
                party_info,
            }
        })
        .collect();

    list.sort_by(|a, b| {
        a.status
            .cmp(&b.status)
            .then_with(|| a.game_name.to_ascii_lowercase().cmp(&b.game_name.to_ascii_lowercase()))
    });
    list
}

#[allow(clippy::too_many_arguments)]
fn enrich_players(
    remote: Arc<RemoteRiotClient>,
    storage: Arc<Mutex<Storage>>,
    auth: RiotSessionAuth,
    seasons: SeasonMetadata,
    puuids: Vec<String>,
    track_renames: bool,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
) {
    tokio::spawn(async move {
        // 1. Batch name-service call (chunked by 10 inside batch_name_service) + immediate UI update.
        if let Ok(entries) = remote.batch_name_service(&auth, &puuids).await {
            let now = Utc::now().timestamp();
            let mut resolved_records = Vec::with_capacity(entries.len());
            if let Ok(mut db) = storage.lock() {
                for e in entries {
                    let (gname, gtag) = if !e.game_name.is_empty() {
                        (e.game_name.as_str(), e.tag_line.as_str())
                    } else if let Some((n, t)) = e.display_name.split_once('#') {
                        (n, t)
                    } else {
                        (e.display_name.as_str(), "")
                    };
                    let _ = db.observe_player(&e.subject, gname, gtag, false, now, track_renames);
                    if let Ok(Some(rec)) = db.get_player_record(&e.subject) {
                        resolved_records.push(rec);
                    }
                }
            }
            if !resolved_records.is_empty() {
                push_event(&events, &waker, RiotEvent::NamesResolved(resolved_records));
            }
            push_event(&events, &waker, RiotEvent::LocalDirectoriesChanged);
        }

        // 2. Paced MMR requests (~2.5 req/s -> 400ms spacing) to stay safely under Riot rate limits.
        for puuid in puuids {
            let mut attempt = 0_u32;
            loop {
                match remote.get_player_ranks(&auth, &puuid, &seasons).await {
                    Ok(ranks) => {
                        let rec = storage
                            .lock()
                            .ok()
                            .and_then(|db| db.get_player_record(&puuid).ok().flatten());
                        push_event(
                            &events,
                            &waker,
                            RiotEvent::PlayerRankLoaded {
                                puuid: puuid.clone(),
                                current: ranks.current,
                                peak: ranks.peak,
                                record: rec,
                            },
                        );
                        break;
                    }
                    Err(RiotApiError::RateLimited(secs)) if attempt < 2 => {
                        attempt += 1;
                        push_event(&events, &waker, RiotEvent::RateLimitNotice(Some(secs)));
                        tokio::time::sleep(Duration::from_secs(secs.clamp(2, 30))).await;
                        push_event(&events, &waker, RiotEvent::RateLimitNotice(None));
                    }
                    Err(_) => {
                        let rec = storage
                            .lock()
                            .ok()
                            .and_then(|db| db.get_player_record(&puuid).ok().flatten());
                        push_event(
                            &events,
                            &waker,
                            RiotEvent::PlayerRankLoaded {
                                puuid: puuid.clone(),
                                current: None,
                                peak: None,
                                record: rec,
                            },
                        );
                        break;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn load_player_history_on_demand(
    remote: Arc<RemoteRiotClient>,
    storage: Arc<Mutex<Storage>>,
    auth: RiotSessionAuth,
    puuid: String,
    depth: usize,
    generation: u64,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
) {
    let history = match remote.get_match_history(&auth, &puuid, depth).await {
        Ok(h) => h,
        Err(RiotApiError::RateLimited(secs)) => {
            push_event(
                &events,
                &waker,
                RiotEvent::PlayerHistoryProgress {
                    puuid,
                    generation,
                    loaded: 0,
                    total: 0,
                    matches: Vec::new(),
                    rate_limited_secs: Some(secs),
                },
            );
            return;
        }
        Err(_) => {
            push_event(
                &events,
                &waker,
                RiotEvent::PlayerHistoryProgress {
                    puuid,
                    generation,
                    loaded: 0,
                    total: 0,
                    matches: Vec::new(),
                    rate_limited_secs: None,
                },
            );
            return;
        }
    };

    let total = history.len();
    let mut slots: Vec<Option<MatchSummary>> = vec![None; total];
    let mut misses: Vec<(usize, String, String, i64)> = Vec::new();

    // Pass 1: Hydrate ALL SQLite-cached matches instantaneously (0 ms, zero network!).
    {
        if let Ok(db) = storage.lock() {
            for (idx, item) in history.iter().enumerate() {
                if let Ok(Some(bytes)) = db.get_match_payload(&item.match_id)
                    && let Some(summary) = parse_match_summary(&bytes, &puuid)
                {
                    slots[idx] = Some(summary);
                } else {
                    misses.push((idx, item.match_id.clone(), item.queue_id.clone(), item.game_start_time));
                }
            }
        }
    }

    let mut loaded_count = total - misses.len();
    let collect_ordered = |slots: &[Option<MatchSummary>]| -> Vec<MatchSummary> {
        slots.iter().filter_map(|s| s.clone()).collect()
    };

    // Push cached matches immediately so UI shows results on frame 1!
    push_event(
        &events,
        &waker,
        RiotEvent::PlayerHistoryProgress {
            puuid: puuid.clone(),
            generation,
            loaded: loaded_count,
            total,
            matches: collect_ordered(&slots),
            rate_limited_secs: None,
        },
    );

    // Pass 2: Fetch only uncached matches with automatic 429 cooldown recovery (banner auto-clears!).
    for (idx, match_id, queue_id, start_ms) in misses {
        let mut attempts = 0u32;
        let raw_opt = loop {
            match remote.get_match_details_raw(&auth, &match_id).await {
                Ok(bytes) => {
                    if let Ok(db) = storage.lock() {
                        let _ = db.put_match_payload(
                            &match_id,
                            &queue_id,
                            start_ms / 1000,
                            &bytes,
                            Utc::now().timestamp(),
                        );
                    }
                    break Some(bytes);
                }
                Err(RiotApiError::RateLimited(secs)) if attempts < 2 => {
                    attempts += 1;
                    let wait = secs.clamp(2, 20);
                    push_event(
                        &events,
                        &waker,
                        RiotEvent::PlayerHistoryProgress {
                            puuid: puuid.clone(),
                            generation,
                            loaded: loaded_count,
                            total,
                            matches: collect_ordered(&slots),
                            rate_limited_secs: Some(wait),
                        },
                    );
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    // Auto-clear rate limit notice before retrying!
                    push_event(
                        &events,
                        &waker,
                        RiotEvent::PlayerHistoryProgress {
                            puuid: puuid.clone(),
                            generation,
                            loaded: loaded_count,
                            total,
                            matches: collect_ordered(&slots),
                            rate_limited_secs: None,
                        },
                    );
                }
                Err(_) => break None,
            }
        };

        if let Some(raw) = raw_opt
            && let Some(summary) = parse_match_summary(&raw, &puuid)
        {
            slots[idx] = Some(summary);
        }
        loaded_count += 1;

        push_event(
            &events,
            &waker,
            RiotEvent::PlayerHistoryProgress {
                puuid: puuid.clone(),
                generation,
                loaded: loaded_count,
                total,
                matches: collect_ordered(&slots),
                rate_limited_secs: None,
            },
        );
        tokio::time::sleep(Duration::from_millis(280)).await;
    }
}

fn format_server_pod(pod: &str) -> String {
    let p = pod.to_ascii_lowercase();
    if p.contains("fra1") || p.contains("frankfurt") {
        "Frankfurt".to_string()
    } else if p.contains("lhr1") || p.contains("london") {
        "London".to_string()
    } else if p.contains("cdg1") || p.contains("paris") {
        "Paris".to_string()
    } else if p.contains("arn1") || p.contains("stockholm") {
        "Stockholm".to_string()
    } else if p.contains("mad1") || p.contains("madrid") {
        "Madrid".to_string()
    } else if p.contains("waw1") || p.contains("warsaw") {
        "Warsaw".to_string()
    } else if p.contains("ist1") || p.contains("istanbul") {
        "Istanbul".to_string()
    } else if p.contains("ash1") || p.contains("virginia") {
        "N. Virginia".to_string()
    } else if p.contains("ord1") || p.contains("illinois") {
        "Illinois".to_string()
    } else if p.contains("dfw1") || p.contains("texas") {
        "Texas".to_string()
    } else if p.contains("sjc1") || p.contains("california") {
        "N. California".to_string()
    } else if p.contains("pdx1") || p.contains("oregon") {
        "Oregon".to_string()
    } else if p.contains("tyo1") || p.contains("tokyo") {
        "Tokyo".to_string()
    } else {
        String::new()
    }
}

fn start_config_watcher(
    tx: mpsc::UnboundedSender<()>,
) -> Option<notify::RecommendedWatcher> {
    let cfg_path = ConfigFile::default_path();
    let dir = cfg_path.parent()?.to_path_buf();
    let _ = std::fs::create_dir_all(&dir);
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(_))
            && ev.paths.iter().any(|p| p.file_name() == cfg_path.file_name())
        {
            let _ = tx.send(());
        }
    })
    .ok()?;
    watcher.watch(&dir, RecursiveMode::NonRecursive).ok()?;
    Some(watcher)
}

fn start_lockfile_watcher(
    tx: mpsc::UnboundedSender<()>,
) -> Option<notify::RecommendedWatcher> {
    let lockfile_path = LockfileData::default_path();
    let dir = lockfile_path.parent()?.to_path_buf();
    if !dir.exists() {
        return None;
    }
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && matches!(
                ev.kind,
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            )
        {
            let _ = tx.send(());
        }
    })
    .ok()?;
    watcher.watch(&dir, RecursiveMode::NonRecursive).ok()?;
    Some(watcher)
}
