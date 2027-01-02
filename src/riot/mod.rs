pub mod api;
pub mod local;
pub mod static_data;
pub mod twitch;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use futures_util::{SinkExt, StreamExt, stream};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::config::ConfigFile;
use crate::dev_capture::{
    CaptureDisconnectReason, CaptureEndpoint, DevCaptureRecorder, DevCaptureSink,
};
use crate::models::{
    AppSettings, BlockedPlayer, FriendEntry, FriendStatus, GamePhase, MatchSummary,
    ParticipantRole, PlayerRecord, RankInfo, RecordedMatch, SelectionState, ShopSnapshot, TeamSide,
    TwitchStreamInfo, WhisperMessage,
};
use crate::platform;
use crate::riot::api::{
    RemoteRiotClient, RiotApiError, RiotSessionAuth, SeasonMetadata, parse_match_summary,
};
use crate::riot::local::{
    LocalRiotClient, LockfileData, ShooterLogInfo, connect_local_ws,
    parse_valorant_private_presence,
};
use crate::riot::static_data::{StaticCatalog, download_shop_icons, sync_static_catalog};
use crate::storage::{PlayerObservation, Storage};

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
    pub party_id: Option<String>,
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
        start: usize,
        generation: u64,
    },
    CloseInspector,
    LoadShop(String),
    LoadFriends,
    LoadWhisper {
        cid: String,
    },
    SendWhisper {
        cid: String,
        body: String,
    },
    LoadBlocklist,
    BlockPlayer {
        game_name: String,
        tag_line: String,
    },
    UnblockPlayer {
        puuid: String,
        pid: String,
    },
    SetRosterBlock {
        puuid: String,
        blocked: bool,
        pid: String,
    },
    LaunchRiotClient,
    RefreshStaticData,
    CheckUpdates,
    DownloadUpdate,
    ApplyUpdate,
    SetTrackRenames(bool),
    SetPartyDetection(bool),
    SetAutoUpdates(bool),
    SetDevCapture(bool),
    Shutdown,
    QueryMatchHistory {
        generation: u64,
        query: crate::filter::MatchFilterQuery,
        streamer_mode: bool,
    },
    QueryHistoryInsights {
        generation: u64,
        query: crate::filter::MatchFilterQuery,
        streamer_mode: bool,
    },
    QueryChatMessages {
        generation: u64,
        query: crate::storage::ChatSearchQuery,
        streamer_mode: bool,
        active_match_id: Option<String>,
        append: bool,
    },
    LoadPenalties,
    LoadFriendRequests,
    SendFriendRequest {
        game_name: String,
        tag_line: String,
    },
    AcceptFriendRequest {
        pid: String,
        game_name: String,
        tag_line: String,
    },
    DeleteFriendRequest {
        pid: String,
    },
    LoadParty,
    SetPartyAccessibility {
        party_id: String,
        accessibility: crate::models::PartyAccessibility,
    },
    GeneratePartyCode {
        party_id: String,
    },
    DisablePartyCode {
        party_id: String,
    },
    JoinPartyByCode {
        code: String,
    },
    InviteFriendToParty {
        party_id: String,
        puuid: String,
        game_name: String,
        tag_line: String,
    },
    CheckTwitchStreams(Vec<(String, String, String)>),
    ResolveNames(Vec<String>),
    LoadPlayerEncounters {
        puuid: String,
        generation: u64,
    },
    SetDodge {
        puuid: String,
        note: String,
        timestamp: i64,
        mutation_gen: u64,
    },
    RemoveDodge {
        puuid: String,
        mutation_gen: u64,
    },
    UpsertRecordedMatch {
        record: RecordedMatch,
        refresh_list: bool,
        write_gen: u64,
    },
    FinalizeRecordedMatches {
        records: Vec<RecordedMatch>,
        write_gen: u64,
    },
    ShrinkStorageMemory,
}

const READ_ONLY_COMMAND_MESSAGE: &str = "This action is disabled in Orb Dev.";

impl RiotCommand {
    /// Only interactive live sessions can opt in to social actions.
    /// Every `RiotCommand` variant must be classified explicitly (no wildcard fallback).
    fn allowed_in_dev(&self, social: bool) -> bool {
        match self {
            Self::InspectPlayer { .. }
            | Self::CloseInspector
            | Self::LoadShop(_)
            | Self::LoadFriends
            | Self::LoadWhisper { .. }
            | Self::LoadBlocklist
            | Self::RefreshStaticData
            | Self::SetTrackRenames(_)
            | Self::SetPartyDetection(_)
            | Self::SetDevCapture(_)
            | Self::Shutdown
            | Self::QueryMatchHistory { .. }
            | Self::QueryHistoryInsights { .. }
            | Self::QueryChatMessages { .. }
            | Self::LoadPenalties
            | Self::LoadFriendRequests
            | Self::LoadParty
            | Self::CheckTwitchStreams(_)
            | Self::ResolveNames(_)
            | Self::LoadPlayerEncounters { .. }
            | Self::SetDodge { .. }
            | Self::RemoveDodge { .. }
            | Self::UpsertRecordedMatch { .. }
            | Self::FinalizeRecordedMatches { .. }
            | Self::ShrinkStorageMemory => true,

            Self::SendWhisper { .. }
            | Self::BlockPlayer { .. }
            | Self::UnblockPlayer { .. }
            | Self::SetRosterBlock { .. }
            | Self::SendFriendRequest { .. }
            | Self::AcceptFriendRequest { .. }
            | Self::DeleteFriendRequest { .. }
            | Self::SetPartyAccessibility { .. }
            | Self::GeneratePartyCode { .. }
            | Self::DisablePartyCode { .. }
            | Self::JoinPartyByCode { .. }
            | Self::InviteFriendToParty { .. } => social,

            Self::LaunchRiotClient
            | Self::CheckUpdates
            | Self::DownloadUpdate
            | Self::ApplyUpdate
            | Self::SetAutoUpdates(_) => false,
        }
    }
}

fn read_only_rejection_event(cmd: RiotCommand) -> Option<RiotEvent> {
    match cmd {
        RiotCommand::SendWhisper { cid, body } => Some(RiotEvent::WhisperSendFailed {
            cid,
            body,
            error: READ_ONLY_COMMAND_MESSAGE.to_string(),
        }),
        RiotCommand::BlockPlayer {
            game_name,
            tag_line,
        } => Some(RiotEvent::BlockPlayerFinished {
            game_name,
            tag_line,
            result: Err(READ_ONLY_COMMAND_MESSAGE.to_string()),
        }),
        RiotCommand::UnblockPlayer { puuid, .. } => Some(RiotEvent::UnblockFinished {
            puuid,
            result: Err(READ_ONLY_COMMAND_MESSAGE.to_string()),
        }),
        RiotCommand::SetRosterBlock { puuid, blocked, .. } => {
            Some(RiotEvent::RosterBlockFinished {
                puuid,
                blocked,
                result: Err(READ_ONLY_COMMAND_MESSAGE.to_string()),
            })
        }
        RiotCommand::SendFriendRequest { .. } => Some(RiotEvent::FriendRequestMutationDone {
            pid: None,
            ok: false,
            accepted: false,
            error: Some(READ_ONLY_COMMAND_MESSAGE.to_string()),
        }),
        RiotCommand::AcceptFriendRequest { pid, .. } | RiotCommand::DeleteFriendRequest { pid } => {
            Some(RiotEvent::FriendRequestMutationDone {
                pid: Some(pid),
                ok: false,
                accepted: false,
                error: Some(READ_ONLY_COMMAND_MESSAGE.to_string()),
            })
        }
        RiotCommand::SetPartyAccessibility { .. }
        | RiotCommand::GeneratePartyCode { .. }
        | RiotCommand::DisablePartyCode { .. }
        | RiotCommand::JoinPartyByCode { .. } => Some(RiotEvent::PartyFailed {
            error: READ_ONLY_COMMAND_MESSAGE.to_string(),
        }),
        RiotCommand::InviteFriendToParty { puuid, .. } => Some(RiotEvent::PartyInviteResult {
            puuid,
            ok: false,
            error: Some(READ_ONLY_COMMAND_MESSAGE.to_string()),
        }),
        RiotCommand::CheckUpdates | RiotCommand::DownloadUpdate | RiotCommand::ApplyUpdate => {
            Some(RiotEvent::UpdateStatus(crate::updater::UpdateState::Error(
                "Updates are disabled in Orb Dev.".to_string(),
            )))
        }
        RiotCommand::SetAutoUpdates(_) => None,
        _ => Some(RiotEvent::StatusMessage(
            READ_ONLY_COMMAND_MESSAGE.to_string(),
        )),
    }
}

/// Events sent from the background Riot service to the Rune UI thread.
#[derive(Debug, Clone)]
pub enum RiotEvent {
    BootstrapLoaded {
        db_path_display: String,
        dodged_players: Vec<PlayerRecord>,
        all_players: Vec<PlayerRecord>,
        recorded_matches: Vec<RecordedMatch>,
        catalog: StaticCatalog,
    },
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
        match_id: String,
        puuid: String,
        current: Option<RankInfo>,
        peak: Option<RankInfo>,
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
    ShopIconsReady,
    ShopFailed,
    ShopLimited,
    ShopRetryReady,
    ShopRefreshReady,
    ShopExpired,
    SocialChanged,
    FriendsLoaded(Vec<FriendEntry>),
    FriendsFailed,
    FriendsStopped,
    FriendsUnavailable,
    WhisperLoaded {
        cid: String,
        messages: Vec<WhisperMessage>,
    },
    WhisperLoadFailed {
        cid: String,
    },
    WhisperSent {
        cid: String,
    },
    WhisperMessageReceived(WhisperMessage),
    WhisperSendFailed {
        cid: String,
        body: String,
        error: String,
    },
    BlocklistLoaded(Vec<BlockedPlayer>),
    BlockPlayerFinished {
        game_name: String,
        tag_line: String,
        result: Result<(), String>,
    },
    RosterBlockFinished {
        puuid: String,
        blocked: bool,
        result: Result<(), String>,
    },
    UnblockFinished {
        puuid: String,
        result: Result<(), String>,
    },
    BlocklistFailed,
    BlocklistStopped,
    BlocklistUnavailable,
    TwitchStreamsLoaded(HashMap<String, TwitchStreamInfo>),
    StaticCatalogUpdated {
        catalog: StaticCatalog,
        refreshed: bool,
    },
    RateLimitNotice(Option<u64>),
    DirectoriesLoaded {
        applied_mutation_gen: u64,
        dodged_players: Vec<PlayerRecord>,
        all_players: Vec<PlayerRecord>,
    },
    DodgeMutationFailed {
        puuid: String,
        error: String,
    },
    PlayerEncountersLoaded {
        puuid: String,
        generation: u64,
        encounters: Vec<RecordedMatch>,
    },
    RecordedMatchesUpdated(Vec<RecordedMatch>),
    RecordedMatchesSynced {
        applied_write_gen: u64,
        matches: Vec<RecordedMatch>,
    },
    PartiesUpdated {
        match_id: String,
        parties: HashMap<String, String>,
    },
    HistoryDomains(crate::filter::HistoryDomains),
    MatchHistoryFailed {
        generation: u64,
    },
    MatchHistoryQueried {
        relax: Option<usize>,
        generation: u64,
        stats: crate::filter::HistoryAggregateStats,
        matches: Vec<RecordedMatch>,
    },
    HistoryInsightsQueried {
        generation: u64,
        insights: crate::models::HistoryInsights,
    },
    HistoryInsightsFailed {
        generation: u64,
    },
    ChatMessagesArchived,
    ChatMessagesQueried {
        generation: u64,
        total: usize,
        messages: Vec<crate::models::ChatMessageRecord>,
        append: bool,
    },
    ChatMessagesFailed {
        generation: u64,
    },
    PenaltiesLoaded {
        puuid: String,
        penalties: Vec<crate::models::AccountPenalty>,
    },
    PenaltiesFailed,
    FriendRequestsLoaded(Vec<crate::models::FriendRequest>),
    FriendRequestsFailed {
        status_code: Option<u16>,
    },
    FriendRequestMutationDone {
        pid: Option<String>,
        ok: bool,
        accepted: bool,
        error: Option<String>,
    },
    ValorantSessionChanged {
        active: bool,
    },
    PartyLoaded {
        puuid: String,
        party: Option<crate::models::PartyState>,
    },
    PartyFailed {
        error: String,
    },
    PartyInviteResult {
        puuid: String,
        ok: bool,
        error: Option<String>,
    },
    ConfigReloaded(AppSettings),
    UpdateStatus(crate::updater::UpdateState),
    StatusMessage(String),
}

/// Spawn the single-threaded Tokio background runtime driving post-Frame-1 SQLite bootstrap,
/// Riot auth, WebSocket lifecycle events, paced API requests, and static data caching.
pub fn spawn_riot_service(
    waker: rune::Waker,
    track_renames_initial: bool,
    party_detection_initial: bool,
    auto_updates_enabled: bool,
    dev_capture_enabled: bool,
) -> (
    mpsc::UnboundedSender<RiotCommand>,
    Arc<Mutex<Vec<RiotEvent>>>,
) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<RiotCommand>();
    let event_queue: Arc<Mutex<Vec<RiotEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let event_queue_bg = Arc::clone(&event_queue);

    std::thread::Builder::new()
        .name("orb-riot-rt".to_string())
        .spawn(move || {
            // Run one-time legacy data import (stable only) and initial SQLite hydration off the UI thread after Frame 1.
            if !crate::runtime::isolated() {
                let _ = crate::migration::import_legacy_data();
            }

            let storage = Storage::open_default()
                .ok()
                .map(|mut s| {
                    if crate::runtime::dev_seed_enabled() {
                        match crate::dev_seed::seed_dev_mock_data(&mut s, "", "") {
                            Ok(summary) => tracing::info!(
                                "dev_seed: merged {} mock matches, {} players, {} dodge entries, {} chat messages",
                                summary.matches,
                                summary.players,
                                summary.dodge_entries,
                                summary.chat_messages
                            ),
                            Err(err) => tracing::warn!("dev_seed: failed: {err}"),
                        }
                    }
                    Arc::new(Mutex::new(s))
                });
            let (dodged_players, all_players, recorded_matches, catalog, db_path_display) =
                if let Some(st) = &storage {
                    if let Ok(db) = st.lock() {
                        let res = (
                            db.list_dodged_players().unwrap_or_default(),
                            db.list_all_players(500).unwrap_or_default(),
                            db.list_recorded_matches(200).unwrap_or_default(),
                            StaticCatalog::load_from_storage(&db).unwrap_or_default(),
                            db.db_path()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| Storage::default_db_path().display().to_string()),
                        );
                        db.shrink_memory();
                        res
                    } else {
                        (
                            Vec::new(),
                            Vec::new(),
                            Vec::new(),
                            StaticCatalog::default(),
                            Storage::default_db_path().display().to_string(),
                        )
                    }
                } else {
                    (
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        StaticCatalog::default(),
                        Storage::default_db_path().display().to_string(),
                    )
                };

            push_event(
                &event_queue_bg,
                &waker,
                RiotEvent::BootstrapLoaded {
                    db_path_display,
                    dodged_players,
                    all_players,
                    recorded_matches,
                    catalog: catalog.clone(),
                },
            );

            let Some(storage) = storage else {
                warn!("failed to open local SQLite database; background Riot service stopped");
                return;
            };

            let read_storage = storage
                .lock()
                .ok()
                .and_then(|db| match db.open_read_only_handle() {
                    Ok(ro) => ro,
                    Err(err) => {
                        warn!("failed to open dedicated read-only SQLite connection: {err}");
                        None
                    }
                })
                .map(|ro| Arc::new(Mutex::new(ro)))
                .unwrap_or_else(|| Arc::clone(&storage));

            if let Some(domains) = read_storage
                .lock()
                .ok()
                .and_then(|db| db.history_domains().ok())
            {
                push_event(&event_queue_bg, &waker, RiotEvent::HistoryDomains(domains));
            }
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build Tokio runtime");

            rt.block_on(run_service_loop(
                storage,
                read_storage,
                catalog,
                cmd_rx,
                event_queue_bg,
                waker,
                track_renames_initial,
                party_detection_initial,
                auto_updates_enabled,
                dev_capture_enabled,
            ));
        })
        .expect("failed to spawn Riot background thread");

    (cmd_tx, event_queue)
}

// Keep ally MMR warm across full Agent Select (~85s) + loading screen so In-Game only fetches enemies.
const MMR_CACHE_TTL: Duration = Duration::from_secs(300);
const HTTP2_CONCURRENCY_LIMIT: usize = 4;
const PD_MIN_REQUEST_GAP_MS: u64 = 90;

/// Shared monotonic cooldown & pacing gate so outgoing Riot PD requests stay under rate limits
/// and any `429 Retry-After` pauses all concurrent HTTP/2 tasks cleanly.
#[derive(Clone)]
pub struct SharedRateLimiter {
    epoch: tokio::time::Instant,
    changed: Arc<tokio::sync::Notify>,
    until_ms: Arc<AtomicU64>,
    next_slot_ms: Arc<AtomicU64>,
}

impl Default for SharedRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedRateLimiter {
    pub fn new() -> Self {
        Self {
            epoch: tokio::time::Instant::now(),
            changed: Arc::new(tokio::sync::Notify::new()),
            until_ms: Arc::new(AtomicU64::new(0)),
            next_slot_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    /// Recheck both gates after every wake so a shared cooldown never ends in a burst.
    pub async fn pace_request(&self, min_gap_ms: u64) {
        loop {
            self.wait_until_clear().await;
            let now = self.now_ms();
            let prev = self.next_slot_ms.load(Ordering::Acquire);
            if prev > now {
                tokio::time::sleep(Duration::from_millis(prev - now)).await;
                continue;
            }
            if self
                .next_slot_ms
                .compare_exchange(
                    prev,
                    now.saturating_add(min_gap_ms),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return;
            }
        }
    }

    /// Record a `429 Retry-After` cooldown (at least two seconds) and return the clamped wait.
    pub fn record_429(&self, retry_after_secs: u64) -> u64 {
        let wait_secs = retry_after_secs.max(2);
        let target_ms = self.now_ms().saturating_add(wait_secs.saturating_mul(1000));
        if self.until_ms.fetch_max(target_ms, Ordering::AcqRel) < target_ms {
            self.changed.notify_one();
        }
        self.remaining_secs().unwrap_or(wait_secs)
    }

    fn remaining_duration(&self) -> Option<Duration> {
        let rem_ms = self
            .until_ms
            .load(Ordering::Acquire)
            .saturating_sub(self.now_ms());
        (rem_ms > 0).then(|| Duration::from_millis(rem_ms))
    }

    pub fn remaining_secs(&self) -> Option<u64> {
        self.remaining_duration()
            .map(|d| (d.as_millis() as u64).div_ceil(1000))
    }

    // The session loop owns expiry, so cancelling a request cannot strand the banner.
    async fn next_expiry(&self, last: u64) -> u64 {
        loop {
            let deadline = self.until_ms.load(Ordering::Acquire);
            if deadline == last {
                self.changed.notified().await;
            } else if let Some(wait) = self.remaining_duration() {
                tokio::time::sleep(wait).await;
            } else {
                return deadline;
            }
        }
    }

    pub async fn wait_until_clear(&self) {
        while let Some(rem) = self.remaining_duration() {
            tokio::time::sleep(rem).await;
        }
    }
}

type MatchFlightPayload = Option<Arc<Vec<u8>>>;
type MatchFlightMap = HashMap<String, watch::Receiver<Option<MatchFlightPayload>>>;

/// Single-flight deduplicator for `GET /match-details/v1/matches/{id}` so shared matches across
/// players or rapid back-and-forth clicks never issue duplicate network requests.
#[derive(Clone, Default)]
struct MatchInFlightDeduper {
    in_flight: Arc<Mutex<MatchFlightMap>>,
}

enum MatchFlightRole {
    Leader(MatchFlightGuard),
    Follower(watch::Receiver<Option<MatchFlightPayload>>),
}

struct MatchFlightGuard {
    match_id: String,
    tx: Option<watch::Sender<Option<MatchFlightPayload>>>,
    map: Arc<Mutex<MatchFlightMap>>,
}

impl MatchFlightGuard {
    fn complete(mut self, payload: MatchFlightPayload) {
        if let Ok(mut guard) = self.map.lock() {
            guard.remove(&self.match_id);
        }
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(payload));
        }
    }
}

impl Drop for MatchFlightGuard {
    fn drop(&mut self) {
        if self.tx.is_some() {
            if let Ok(mut guard) = self.map.lock() {
                guard.remove(&self.match_id);
            }
            // Dropping `tx` wakes any followers with `Err(RecvError)` so they never hang.
            self.tx.take();
        }
    }
}

impl MatchInFlightDeduper {
    fn acquire(&self, match_id: &str) -> MatchFlightRole {
        let mut guard = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rx) = guard.get(match_id) {
            return MatchFlightRole::Follower(rx.clone());
        }
        let (tx, rx) = watch::channel(None);
        guard.insert(match_id.to_string(), rx);
        MatchFlightRole::Leader(MatchFlightGuard {
            match_id: match_id.to_string(),
            tx: Some(tx),
            map: Arc::clone(&self.in_flight),
        })
    }
}

#[derive(Clone)]
struct CachedMmrEntry {
    current: Option<RankInfo>,
    peak: Option<RankInfo>,
    fetched_at: Instant,
}

/// In-memory TTL cache for player MMR responses, keyed by lowercased PUUID.
#[derive(Clone, Default)]
struct MmrTtlCache {
    entries: Arc<Mutex<HashMap<String, CachedMmrEntry>>>,
}

impl MmrTtlCache {
    fn get_fresh(
        &self,
        puuid: &str,
        ttl: Duration,
    ) -> Option<(Option<RankInfo>, Option<RankInfo>)> {
        let key = puuid.to_ascii_lowercase();
        let guard = self.entries.lock().ok()?;
        let entry = guard.get(&key)?;
        (entry.fetched_at.elapsed() < ttl).then(|| (entry.current.clone(), entry.peak.clone()))
    }

    fn get_with_freshness(
        &self,
        puuid: &str,
        ttl: Duration,
    ) -> Option<(Option<RankInfo>, Option<RankInfo>, bool)> {
        let key = puuid.to_ascii_lowercase();
        let guard = self.entries.lock().ok()?;
        let entry = guard.get(&key)?;
        Some((
            entry.current.clone(),
            entry.peak.clone(),
            entry.fetched_at.elapsed() < ttl,
        ))
    }

    fn insert(&self, puuid: &str, current: Option<RankInfo>, peak: Option<RankInfo>) {
        let key = puuid.to_ascii_lowercase();
        if let Ok(mut guard) = self.entries.lock() {
            // Retain stale ranks for the current lobby, without growing across a long session.
            const MAX_ENTRIES: usize = 128;
            if guard.len() >= MAX_ENTRIES && !guard.contains_key(&key) {
                guard.retain(|_, entry| entry.fetched_at.elapsed() < MMR_CACHE_TTL);
                if guard.len() >= MAX_ENTRIES
                    && let Some(oldest) = guard
                        .iter()
                        .min_by_key(|(_, entry)| entry.fetched_at)
                        .map(|(id, _)| id.clone())
                {
                    guard.remove(&oldest);
                }
            }
            guard.insert(
                key,
                CachedMmrEntry {
                    current,
                    peak,
                    fetched_at: Instant::now(),
                },
            );
        }
    }
}

fn push_event(queue: &Arc<Mutex<Vec<RiotEvent>>>, waker: &rune::Waker, event: RiotEvent) {
    if let Ok(mut guard) = queue.lock() {
        guard.push(event);
    }
    waker();
}

async fn execute_roster_block(
    client: Result<LocalRiotClient, local::LocalError>,
    puuid: String,
    blocked: bool,
    pid: String,
) -> RiotEvent {
    let result = match client {
        Ok(local) if blocked => local
            .block_player_by_puuid(&puuid)
            .await
            .map_err(|err| err.to_string()),
        Ok(local) => local
            .unblock_player(&puuid, &pid)
            .await
            .map_err(|err| match err {
                local::LocalError::Status(status) => {
                    format!("Couldn’t unblock player (HTTP {status})")
                }
                _ => {
                    "Riot Client didn’t confirm the unblock. Refresh the blocklist to check.".into()
                }
            }),
        Err(_) => {
            warn!(
                stage = "client",
                blocked, "Riot Client unavailable for roster block mutation"
            );
            Err(if blocked {
                "Connect to Riot Client to block a player.".into()
            } else {
                "Connect to Riot Client to unblock a player.".into()
            })
        }
    };
    RiotEvent::RosterBlockFinished {
        puuid,
        blocked,
        result,
    }
}

const SHOP_EXPIRY_BUFFER_SECS: u64 = 2;
const STATIC_SYNC_MIN_RETRY_GAP: Duration = Duration::from_secs(300);
const STATIC_SYNC_RECONNECT_MAX_AGE: Duration = Duration::from_secs(30 * 60);

const LOCAL_WS_TOPICS: &[&str] = &[
    "OnJsonApiEvent_chat_v4_presences",
    "OnJsonApiEvent_chat_v4_friends",
    "OnJsonApiEvent_chat_v4_friendrequests",
    "OnJsonApiEvent_chat_v4_blocked",
    "OnJsonApiEvent_chat_v6_messages",
    "OnJsonApiEvent_riot-messaging-service_v1_message",
    "OnJsonApiEvent_rnet-lifecycle_v1_product-context-phase",
];

fn dev_sync_logging_enabled() -> bool {
    crate::runtime::is_dev()
}

fn replace_task(
    slot: &mut Option<tokio::task::AbortHandle>,
    handle: tokio::task::AbortHandle,
    kind: &'static str,
) {
    if let Some(prev) = slot.replace(handle) {
        prev.abort();
        if dev_sync_logging_enabled() {
            debug!(target: "orb::riot", kind, "sync: cancelled superseded read task");
        }
    }
}

fn next_shop_expiry_delay(shop: &ShopSnapshot) -> Option<Duration> {
    let min_secs = [
        Some(shop.daily_remaining_secs),
        shop.featured_bundle.as_ref().map(|b| b.remaining_secs),
        shop.night_market_remaining_secs,
    ]
    .into_iter()
    .flatten()
    .filter(|&secs| secs > 0)
    .min()?;
    Some(Duration::from_secs(
        (min_secs as u64).saturating_add(SHOP_EXPIRY_BUFFER_SECS),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StaticSyncReason {
    Startup,
    Manual,
    IncompleteCatalog,
    PatchDetected,
    ReconnectStale,
}

impl StaticSyncReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Startup => "startup",
            Self::Manual => "manual",
            Self::IncompleteCatalog => "incomplete_catalog",
            Self::PatchDetected => "patch_detected",
            Self::ReconnectStale => "reconnect_stale",
        }
    }
}

fn silent_static_sync_reason(
    catalog: &StaticCatalog,
    client_version: Option<&str>,
    is_reconnect: bool,
    last_attempt: Option<Instant>,
    last_success: Option<Instant>,
    now: Instant,
) -> Option<StaticSyncReason> {
    if let Some(prev) = last_attempt
        && now.saturating_duration_since(prev) < STATIC_SYNC_MIN_RETRY_GAP
    {
        return None;
    }
    if catalog.manifest_id.is_empty()
        || catalog.agents.is_empty()
        || catalog.tiers.is_empty()
        || catalog.skin_levels.is_empty()
    {
        return Some(StaticSyncReason::IncompleteCatalog);
    }
    if let Some(ver) = client_version.map(str::trim).filter(|s| !s.is_empty())
        && !catalog.riot_client_version.eq_ignore_ascii_case(ver)
    {
        return Some(StaticSyncReason::PatchDetected);
    }
    if is_reconnect
        && last_success
            .is_none_or(|ts| now.saturating_duration_since(ts) >= STATIC_SYNC_RECONNECT_MAX_AGE)
    {
        return Some(StaticSyncReason::ReconnectStale);
    }
    None
}

type StaticSyncResult = (
    Result<(StaticCatalog, bool), static_data::StaticDataError>,
    StaticSyncReason,
);

fn spawn_static_catalog_sync(
    http: reqwest::Client,
    existing: StaticCatalog,
    reason: StaticSyncReason,
    tx: mpsc::UnboundedSender<StaticSyncResult>,
) {
    if dev_sync_logging_enabled() {
        debug!(
            target: "orb::riot",
            reason = reason.as_str(),
            manifest = %existing.manifest_id,
            "sync: starting static catalog check"
        );
    }
    tokio::spawn(async move {
        let prev = (!existing.manifest_id.is_empty()).then_some(&existing);
        let res = sync_static_catalog(&http, prev).await;
        let _ = tx.send((res, reason));
    });
}

/// Run a local Riot Client read guarded by lockfile stability. Any lockfile read failure or
/// rotation (before or during the read) aborts the stale result and emits the caller's failure
/// event so UI loading states never hang.
async fn run_lockfile_guarded<F, Fut>(
    expected_lockfile: Option<LockfileData>,
    read_lockfile: impl Fn() -> Result<LockfileData, local::LocalError>,
    on_abort: impl Fn() -> RiotEvent,
    load: F,
) -> RiotEvent
where
    F: FnOnce(LockfileData) -> Fut,
    Fut: std::future::Future<Output = RiotEvent>,
{
    let Ok(lockfile) = read_lockfile() else {
        return on_abort();
    };
    if expected_lockfile.is_some_and(|expected| expected != lockfile) {
        return on_abort();
    }
    let event = load(lockfile.clone()).await;
    if read_lockfile().ok().as_ref() != Some(&lockfile) {
        return on_abort();
    }
    event
}

async fn load_whisper_event(
    client: Result<LocalRiotClient, local::LocalError>,
    cid: String,
    self_puuid: &str,
) -> RiotEvent {
    match client {
        Ok(local) => match local.fetch_whisper_messages(&cid).await {
            Ok(msgs) => {
                let mapped = map_whisper_messages(msgs, self_puuid);
                if dev_sync_logging_enabled() {
                    debug!(
                        target: "orb::riot",
                        count = mapped.len(),
                        "sync: whisper history loaded"
                    );
                }
                RiotEvent::WhisperLoaded {
                    cid,
                    messages: mapped,
                }
            }
            Err(err) => {
                if dev_sync_logging_enabled() {
                    debug!(
                        target: "orb::riot",
                        error = %err,
                        "sync: whisper history load failed"
                    );
                }
                RiotEvent::WhisperLoadFailed { cid }
            }
        },
        Err(err) => {
            if dev_sync_logging_enabled() {
                debug!(
                    target: "orb::riot",
                    error = %err,
                    "sync: whisper history unavailable (no local client)"
                );
            }
            RiotEvent::WhisperLoadFailed { cid }
        }
    }
}

async fn send_whisper_event(
    client: Result<LocalRiotClient, local::LocalError>,
    cid: String,
    body: String,
) -> RiotEvent {
    match client {
        Ok(local) => match local.send_whisper_message(&cid, &body).await {
            Ok(()) => {
                if dev_sync_logging_enabled() {
                    debug!(target: "orb::riot", "sync: whisper sent");
                }
                RiotEvent::WhisperSent { cid }
            }
            Err(err) => {
                if dev_sync_logging_enabled() {
                    debug!(
                        target: "orb::riot",
                        error = %err,
                        "sync: whisper send failed"
                    );
                }
                RiotEvent::WhisperSendFailed {
                    cid,
                    body,
                    error: format!("Couldn’t send message ({err})"),
                }
            }
        },
        Err(_) => {
            if dev_sync_logging_enabled() {
                debug!(
                    target: "orb::riot",
                    "sync: whisper send failed (Riot Client chat unavailable)"
                );
            }
            RiotEvent::WhisperSendFailed {
                cid,
                body,
                error: "Riot Client chat is unavailable.".into(),
            }
        }
    }
}

fn valid_ws_event_type(payload: &serde_json::Value) -> bool {
    match payload.get("eventType").and_then(|v| v.as_str()) {
        Some(t) => {
            t.eq_ignore_ascii_case("Create")
                || t.eq_ignore_ascii_case("Update")
                || t.eq_ignore_ascii_case("Delete")
        }
        None => true,
    }
}

fn has_nonempty_list_or_identity(data: &serde_json::Value, list_keys: &[&str]) -> bool {
    for key in list_keys {
        if let Some(arr) = data.get(*key).and_then(|v| v.as_array()) {
            return !arr.is_empty();
        }
    }
    data.get("puuid")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
        || data
            .get("pid")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty())
}

fn classify_ws_social_change(
    topic: &str,
    payload: &serde_json::Value,
    self_puuid: &str,
) -> Option<&'static str> {
    if !valid_ws_event_type(payload) {
        return None;
    }
    let data = payload.get("data")?;
    match topic {
        "OnJsonApiEvent_chat_v4_presences" => {
            let presences = data.get("presences")?.as_array()?;
            let has_nonself = presences.iter().any(|p| {
                p.get("puuid")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .is_some_and(|puuid| {
                        !puuid.is_empty() && !puuid.eq_ignore_ascii_case(self_puuid)
                    })
            });
            has_nonself.then_some("presence")
        }
        "OnJsonApiEvent_chat_v4_friends" => {
            has_nonempty_list_or_identity(data, &["friends"]).then_some("friends")
        }
        "OnJsonApiEvent_chat_v4_friendrequests" => {
            has_nonempty_list_or_identity(data, &["requests"]).then_some("friend_requests")
        }
        "OnJsonApiEvent_chat_v4_blocked" => {
            has_nonempty_list_or_identity(data, &["blocked", "blocked_players", "players"])
                .then_some("blocklist")
        }
        _ => None,
    }
}

enum DbWriteJob {
    SetDodge {
        puuid: String,
        note: String,
        timestamp: i64,
        mutation_gen: u64,
    },
    RemoveDodge {
        puuid: String,
        mutation_gen: u64,
    },
    UpsertRecordedMatch {
        record: Box<RecordedMatch>,
        refresh_list: bool,
        write_gen: u64,
    },
    FinalizeRecordedMatches {
        records: Vec<RecordedMatch>,
        write_gen: u64,
    },
    ShrinkMemory {
        read_storage: Arc<Mutex<Storage>>,
    },
}

fn load_directories_event(db: &Storage, applied_mutation_gen: u64) -> RiotEvent {
    RiotEvent::DirectoriesLoaded {
        applied_mutation_gen,
        dodged_players: db.list_dodged_players().unwrap_or_default(),
        all_players: db.list_all_players(500).unwrap_or_default(),
    }
}

fn run_db_write_job(
    storage: &Arc<Mutex<Storage>>,
    applied_dir_gen: &Arc<AtomicU64>,
    applied_match_gen: &Arc<AtomicU64>,
    job: DbWriteJob,
) -> Vec<RiotEvent> {
    let mut out = Vec::new();
    match job {
        DbWriteJob::SetDodge {
            puuid,
            note,
            timestamp,
            mutation_gen,
        } => {
            if let Ok(mut db) = storage.lock() {
                let res = db.set_dodge(&puuid, &note, timestamp);
                applied_dir_gen.fetch_max(mutation_gen, Ordering::AcqRel);
                let applied = applied_dir_gen.load(Ordering::Acquire);
                if let Err(err) = res {
                    out.push(RiotEvent::DodgeMutationFailed {
                        puuid,
                        error: err.to_string(),
                    });
                }
                out.push(load_directories_event(&db, applied));
            }
        }
        DbWriteJob::RemoveDodge {
            puuid,
            mutation_gen,
        } => {
            if let Ok(mut db) = storage.lock() {
                let res = db.remove_dodge(&puuid);
                applied_dir_gen.fetch_max(mutation_gen, Ordering::AcqRel);
                let applied = applied_dir_gen.load(Ordering::Acquire);
                if let Err(err) = res {
                    out.push(RiotEvent::DodgeMutationFailed {
                        puuid,
                        error: err.to_string(),
                    });
                }
                out.push(load_directories_event(&db, applied));
            }
        }
        DbWriteJob::UpsertRecordedMatch {
            record,
            refresh_list,
            write_gen,
        } => {
            if let Ok(mut db) = storage.lock() {
                if let Err(error) = db.upsert_recorded_match(&record) {
                    tracing::warn!(%error, "Could not save the match snapshot");
                    return out;
                }
                applied_match_gen.fetch_max(write_gen, Ordering::AcqRel);
                if refresh_list {
                    let applied = applied_match_gen.load(Ordering::Acquire);
                    let Ok(matches) = db.list_recorded_matches(200) else {
                        tracing::warn!("Could not refresh recorded matches");
                        return out;
                    };
                    out.push(RiotEvent::RecordedMatchesSynced {
                        applied_write_gen: applied,
                        matches,
                    });
                }
            }
        }
        DbWriteJob::FinalizeRecordedMatches { records, write_gen } => {
            if let Ok(mut db) = storage.lock() {
                let mut updated = false;
                for rec in &records {
                    if db.upsert_recorded_match(rec).is_ok() {
                        updated = true;
                    }
                }
                applied_match_gen.fetch_max(write_gen, Ordering::AcqRel);
                if updated {
                    let applied = applied_match_gen.load(Ordering::Acquire);
                    let Ok(matches) = db.list_recorded_matches(200) else {
                        tracing::warn!("Could not refresh recorded matches");
                        return out;
                    };
                    out.push(RiotEvent::RecordedMatchesSynced {
                        applied_write_gen: applied,
                        matches,
                    });
                }
            }
        }
        DbWriteJob::ShrinkMemory { read_storage } => {
            if let Ok(db) = storage.lock() {
                db.shrink_memory();
            }
            if !Arc::ptr_eq(storage, &read_storage)
                && let Ok(ro) = read_storage.lock()
            {
                ro.shrink_memory();
            }
        }
    }
    out
}

fn spawn_db_writer(
    storage: Arc<Mutex<Storage>>,
    applied_dir_gen: Arc<AtomicU64>,
    applied_match_gen: Arc<AtomicU64>,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
) -> std::sync::mpsc::Sender<DbWriteJob> {
    let (tx, rx) = std::sync::mpsc::channel::<DbWriteJob>();
    tokio::task::spawn_blocking(move || {
        while let Ok(job) = rx.recv() {
            for ev in run_db_write_job(&storage, &applied_dir_gen, &applied_match_gen, job) {
                push_event(&events, &waker, ev);
            }
        }
    });
    tx
}

#[allow(clippy::too_many_arguments)]
async fn run_service_loop(
    storage: Arc<Mutex<Storage>>,
    read_storage: Arc<Mutex<Storage>>,
    mut catalog: StaticCatalog,
    mut cmd_rx: mpsc::UnboundedReceiver<RiotCommand>,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
    mut track_renames: bool,
    mut party_detection_enabled: bool,
    mut auto_updates_enabled: bool,
    dev_capture_initial: bool,
) {
    let isolated = crate::runtime::isolated();
    let force_live_diag = crate::runtime::force_live_diagnostics();
    let updates_allowed = !isolated;
    auto_updates_enabled = auto_updates_enabled && updates_allowed;
    let dev_mode = crate::runtime::is_dev();
    let dev_capture = if dev_mode && (dev_capture_initial || force_live_diag) {
        DevCaptureSink::open_default().unwrap_or_else(|_| DevCaptureSink::disabled())
    } else {
        DevCaptureSink::disabled()
    };
    // Lazily build the TLS/HTTP client on first remote request so idle startups with no Riot Client
    // avoid blocking launch on Windows root certificate store enumeration.
    let mut remote_slot: Option<Arc<RemoteRiotClient>> = None;
    let get_remote = |slot: &mut Option<Arc<RemoteRiotClient>>| -> Option<Arc<RemoteRiotClient>> {
        if let Some(c) = slot {
            return Some(Arc::clone(c));
        }
        match RemoteRiotClient::new() {
            Ok(c) => {
                let arc = Arc::new(c);
                *slot = Some(Arc::clone(&arc));
                Some(arc)
            }
            Err(_) => {
                warn!("failed to create remote HTTP client");
                None
            }
        }
    };

    // Watch Riot Client lockfile folder so we react immediately on launch/close.
    let (fs_tx, mut fs_rx) = mpsc::unbounded_channel::<()>();
    let mut lockfile_watcher = start_lockfile_watcher(fs_tx.clone());
    // Separate channel for ShooterGame.log so frequent in-game log writes never starve `reconnect_sleep`.
    let (log_fs_tx, mut log_fs_rx) = mpsc::unbounded_channel::<()>();
    let mut shooter_log_watcher = start_shooter_log_watcher(log_fs_tx.clone());

    // Watch central `config.toml` so AI-agent or manual edits hot-reload immediately.
    let (cfg_tx, mut cfg_rx) = mpsc::unbounded_channel::<()>();
    let _cfg_watcher = start_config_watcher(cfg_tx);

    let mut reads = SessionReadTasks::default();
    let mut session_tasks = tokio::task::JoinSet::<()>::new();
    let newest_history = Arc::new(AtomicU64::new(0));
    let newest_insights = Arc::new(AtomicU64::new(0));
    let newest_encounters = Arc::new(AtomicU64::new(0));
    let applied_dir_gen = Arc::new(AtomicU64::new(0));
    let applied_match_gen = Arc::new(AtomicU64::new(0));
    let db_write_tx = spawn_db_writer(
        Arc::clone(&storage),
        Arc::clone(&applied_dir_gen),
        Arc::clone(&applied_match_gen),
        Arc::clone(&events),
        waker.clone(),
    );
    let mut session_gen: u64 = 0;
    let mut has_connected_before = false;
    let mut active_local: Option<LocalRiotClient> = None;
    let mut reset_session = false;
    let mut auth_wait_logged = false;
    let mut active_auth: Option<RiotSessionAuth> = None;
    let mut seasons = SeasonMetadata::default();
    let mut last_seasons_retry: Option<Instant> = None;
    let mut last_shooter_log_fingerprint: Option<(u64, u128)> = None;
    let mut current_phase = GamePhase::WaitingForRiot;
    let mut valorant_active = false;
    let mut last_queue_id = String::new();
    let mut last_core_match_id: Option<String> = None;
    let mmr_cache = MmrTtlCache::default();
    let rate_limiter = SharedRateLimiter::new();
    let phase_wake = Arc::new(tokio::sync::Notify::new());
    let mut cleared_deadline = 0;
    let match_deduper = MatchInFlightDeduper::default();

    // Shop offer expiry timer owned by the service loop so new shop loads replace it and
    // session resets cancel it cleanly.
    let (shop_expiry_tx, mut shop_expiry_rx) = mpsc::unbounded_channel::<(u64, Option<Duration>)>();
    let mut shop_expiry_armed = false;
    let shop_expiry_sleep = tokio::time::sleep(Duration::from_secs(3600));
    tokio::pin!(shop_expiry_sleep);

    // Non-blocking static catalog sync channel (startup, manual refresh, and silent reconnect/patch).
    let (catalog_sync_tx, mut catalog_sync_rx) = mpsc::unbounded_channel::<StaticSyncResult>();
    let mut catalog_sync_in_flight = false;
    let mut catalog_manual_pending = false;
    let mut last_catalog_sync_attempt: Option<Instant> = None;
    let mut last_catalog_sync_success: Option<Instant> = None;

    // Schedule one-shot background static catalog check 1.2s after boot so Frame 1 and local
    // Riot Client detection are never delayed by remote HTTPS or TLS root loading.
    let mut catalog_sync_done = crate::runtime::is_benchmark();
    let catalog_sync_timer = tokio::time::sleep(Duration::from_millis(1200));
    tokio::pin!(catalog_sync_timer);

    // Silent background update check 8s after boot, then every 6 hours while auto_updates is enabled.
    let update_check_timer = tokio::time::sleep(Duration::from_secs(8));
    tokio::pin!(update_check_timer);
    let pending_update_info: Arc<Mutex<Option<crate::updater::PendingUpdate>>> =
        Arc::new(Mutex::new(None));
    let mut last_active_puuid: Option<String> = None;

    // Adaptive disconnected polling: 3s while connected; when disconnected and the Riot Config
    // directory is watched, rely on OS file events with a 30s fallback; otherwise back off 5->15->30s.
    let mut disconnected_polls: u32 = 0;
    let next_poll_delay = |connected: bool, has_watcher: bool, polls: u32| -> Duration {
        if connected {
            Duration::from_secs(3)
        } else if has_watcher {
            Duration::from_secs(30)
        } else {
            match polls {
                0 => Duration::from_secs(5),
                1 => Duration::from_secs(15),
                _ => Duration::from_secs(30),
            }
        }
    };
    let reconnect_sleep = tokio::time::sleep(next_poll_delay(false, lockfile_watcher.is_some(), 0));
    tokio::pin!(reconnect_sleep);

    let mut active_pregame_id: Option<String> = None;
    let pregame_sleep = tokio::time::sleep(Duration::from_millis(1800));
    tokio::pin!(pregame_sleep);

    loop {
        if reset_session {
            session_gen = session_gen.wrapping_add(1);
            session_tasks.shutdown().await;
            reads.clear();
            shop_expiry_armed = false;
            active_local = None;
            active_auth = None;
            valorant_active = false;
            active_pregame_id = None;
            last_core_match_id = None;
            last_queue_id.clear();
            last_shooter_log_fingerprint = None;
            disconnected_polls = 0;
            reset_session = false;
            info!("local session cleared");
            let reason = if LockfileData::read_default().is_err() {
                CaptureDisconnectReason::LockfileRemoved
            } else {
                CaptureDisconnectReason::AuthExpired
            };
            if dev_sync_logging_enabled() {
                debug!(
                    target: "orb::riot",
                    session_gen,
                    "sync: session reset complete; all in-flight reads and timers cancelled"
                );
            }
            record_session_disconnect(&mut current_phase, reason, &dev_capture, &events, &waker);
        }
        // Attempt auto-auth whenever disconnected.
        if !crate::runtime::is_benchmark()
            && active_auth.is_none()
            && let Ok(lockfile) = LockfileData::read_default()
            && let Ok(local) = LocalRiotClient::new(lockfile.clone())
            && let Some(remote) = get_remote(&mut remote_slot)
        {
            match bootstrap_session(&local, &remote, &catalog).await {
                Ok(BootstrapResult::RiotClientOnly { puuid, alias }) => {
                    if last_active_puuid
                        .as_deref()
                        .is_some_and(|prev| !prev.eq_ignore_ascii_case(&puuid))
                    {
                        session_gen = session_gen.wrapping_add(1);
                        session_tasks.shutdown().await;
                        reads.clear();
                        shop_expiry_armed = false;
                        if dev_sync_logging_enabled() {
                            debug!(
                                target: "orb::riot",
                                session_gen,
                                "sync: account changed in RiotClientOnly; cancelled stale reads"
                            );
                        }
                    }
                    valorant_active = false;
                    last_active_puuid = Some(puuid.clone());
                    if !catalog_sync_in_flight
                        && let Some(reason) = silent_static_sync_reason(
                            &catalog,
                            None,
                            has_connected_before,
                            last_catalog_sync_attempt,
                            last_catalog_sync_success,
                            Instant::now(),
                        )
                    {
                        catalog_sync_done = true;
                        catalog_sync_in_flight = true;
                        last_catalog_sync_attempt = Some(Instant::now());
                        spawn_static_catalog_sync(
                            remote.http().clone(),
                            catalog.clone(),
                            reason,
                            catalog_sync_tx.clone(),
                        );
                    }
                    if !matches!(&current_phase, GamePhase::WaitingForValorant { local_alias } if *local_alias == alias)
                    {
                        let next_phase = GamePhase::WaitingForValorant {
                            local_alias: alias.clone(),
                        };
                        dev_capture.record_phase_transition(
                            current_phase.label(),
                            next_phase.label(),
                            Some(&puuid),
                        );
                        current_phase = next_phase;
                        push_event(
                            &events,
                            &waker,
                            RiotEvent::PhaseChanged {
                                phase: current_phase.clone(),
                                self_puuid: Some(puuid),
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
                    valorant_active: initial_valorant_active,
                    queue_id: initial_queue_id,
                }) => {
                    let auth = *auth;
                    let is_reconnect = has_connected_before;
                    has_connected_before = true;
                    session_gen = session_gen.wrapping_add(1);
                    last_active_puuid = Some(auth.self_puuid.clone());
                    auth_wait_logged = false;
                    valorant_active = initial_valorant_active;
                    info!("connected to local Riot Client & VALORANT session");
                    if dev_sync_logging_enabled() {
                        debug!(
                            target: "orb::riot",
                            session_gen,
                            is_reconnect,
                            valorant_active,
                            phase = initial_phase.label(),
                            "sync: session connected"
                        );
                    }
                    if !catalog_sync_in_flight
                        && let Some(reason) = silent_static_sync_reason(
                            &catalog,
                            Some(&auth.client_version),
                            is_reconnect,
                            last_catalog_sync_attempt,
                            last_catalog_sync_success,
                            Instant::now(),
                        )
                    {
                        catalog_sync_done = true;
                        catalog_sync_in_flight = true;
                        last_catalog_sync_attempt = Some(Instant::now());
                        spawn_static_catalog_sync(
                            remote.http().clone(),
                            catalog.clone(),
                            reason,
                            catalog_sync_tx.clone(),
                        );
                    }
                    let _ = merge_seasons(&mut seasons, *season_meta);
                    last_seasons_retry = if seasons.active_act_id.is_some() {
                        None
                    } else {
                        Some(Instant::now())
                    };
                    dev_capture.record_phase_transition(
                        current_phase.label(),
                        initial_phase.label(),
                        Some(&auth.self_puuid),
                    );
                    apply_queue_clear_for_transition(
                        &mut last_queue_id,
                        &current_phase,
                        &initial_phase,
                    );
                    current_phase = initial_phase.clone();
                    if matches!(initial_phase, GamePhase::PreGame | GamePhase::InGame)
                        && let Some(queue_id) = initial_queue_id
                        && !queue_id.trim().is_empty()
                    {
                        last_queue_id = queue_id;
                    }
                    if let Ok(mut db) = storage.lock()
                        && let Some((name, tag)) =
                            self_riot_id.as_deref().and_then(|s| s.split_once('#'))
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
                        RiotEvent::ValorantSessionChanged {
                            active: initial_valorant_active,
                        },
                    );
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
                        mmr_cache.insert(
                            &auth.self_puuid,
                            ranks.current.clone(),
                            ranks.peak.clone(),
                        );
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
                    // Immediately hydrate active Pre-Game or In-Game match if Orb was launched mid-match!
                    match initial_phase {
                        GamePhase::PreGame => {
                            if let Ok(mid) = remote.get_pregame_match_id(&auth).await {
                                active_pregame_id = Some(mid.clone());
                                let (pg_res, local_parties) = tokio::join!(
                                    remote.get_pregame_match(&auth, &mid),
                                    fetch_local_party_map(&local),
                                );
                                if let Ok(pg) = pg_res {
                                    if !pg.queue_id.is_empty() {
                                        last_queue_id = pg.queue_id.clone();
                                    }
                                    let snap = build_pregame_snapshot(
                                        &pg,
                                        &auth.self_puuid,
                                        &mmr_cache,
                                        &storage,
                                        &local_parties,
                                    );
                                    dispatch_live_snapshot(
                                        snap,
                                        local_parties,
                                        &mut session_tasks,
                                        &EnrichContext {
                                            remote: &remote,
                                            local: &local,
                                            storage: &storage,
                                            auth: &auth,
                                            seasons: &seasons,
                                            track_renames,
                                            party_detection_enabled,
                                            mmr_cache: &mmr_cache,
                                            rate_limiter: &rate_limiter,
                                            events: &events,
                                            waker: &waker,
                                            applied_dir_gen: &applied_dir_gen,
                                            dev_capture: &dev_capture,
                                        },
                                    );
                                }
                            }
                        }
                        GamePhase::InGame => {
                            if let Ok(mid) = remote.get_coregame_match_id(&auth).await {
                                last_core_match_id = Some(mid.clone());
                                let (cg_res, local_parties) = tokio::join!(
                                    remote.get_coregame_match(&auth, &mid),
                                    fetch_local_party_map(&local),
                                );
                                if let Ok(cg) = cg_res {
                                    let snap = build_coregame_snapshot(
                                        &cg,
                                        &auth.self_puuid,
                                        &last_queue_id,
                                        &mmr_cache,
                                        &storage,
                                        &local_parties,
                                    );
                                    dispatch_live_snapshot(
                                        snap,
                                        local_parties,
                                        &mut session_tasks,
                                        &EnrichContext {
                                            remote: &remote,
                                            local: &local,
                                            storage: &storage,
                                            auth: &auth,
                                            seasons: &seasons,
                                            track_renames,
                                            party_detection_enabled,
                                            mmr_cache: &mmr_cache,
                                            rate_limiter: &rate_limiter,
                                            events: &events,
                                            waker: &waker,
                                            applied_dir_gen: &applied_dir_gen,
                                            dev_capture: &dev_capture,
                                        },
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                    let finalize_auth = auth.clone();
                    let ws_auth = auth.clone();
                    active_local = Some(local);
                    active_auth = Some(auth);
                    disconnected_polls = 0;
                    reconnect_sleep
                        .as_mut()
                        .reset(tokio::time::Instant::now() + Duration::from_secs(3));
                    if active_pregame_id.is_some() {
                        pregame_sleep
                            .as_mut()
                            .reset(tokio::time::Instant::now() + Duration::from_millis(1800));
                    }
                    // Finalize any older unfinalized recorded matches in the background.
                    spawn_finalize_pending_matches(
                        &mut session_tasks,
                        Arc::clone(&remote),
                        Arc::clone(&storage),
                        finalize_auth,
                        last_core_match_id.as_deref(),
                        rate_limiter.clone(),
                        dev_capture.clone(),
                        Arc::clone(&events),
                        waker.clone(),
                    );
                    // Spawn local WS listener that notifies us on phase/RMS changes.
                    let ws_lf = lockfile.clone();
                    let ws_events = Arc::clone(&events);
                    let ws_waker = waker.clone();
                    let ws_storage = Arc::clone(&storage);
                    let ws_cap = dev_capture.clone();
                    let ws_phase_wake = Arc::clone(&phase_wake);
                    session_tasks.spawn(async move {
                        run_local_ws_listener(
                            ws_lf,
                            ws_auth,
                            ws_storage,
                            ws_cap,
                            ws_phase_wake,
                            ws_events,
                            ws_waker,
                        )
                        .await;
                    });
                }
                Err(_) => {
                    if !auth_wait_logged {
                        debug!("waiting for a valid local session");
                        auth_wait_logged = true;
                    }
                    reset_session = current_phase != GamePhase::WaitingForRiot;
                }
            }
        }

        tokio::select! {
            deadline = rate_limiter.next_expiry(cleared_deadline) => {
                cleared_deadline = deadline;
                push_event(&events, &waker, RiotEvent::RateLimitNotice(None));
            }
            () = phase_wake.notified(), if active_auth.is_some() => {
                // Local WebSocket observed a phase transition; poll immediately instead of
                // waiting up to 3s for the periodic timer.
                reconnect_sleep.as_mut().reset(tokio::time::Instant::now());
            }
            Some(result) = session_tasks.join_next(), if !session_tasks.is_empty() => {
                if result.is_err_and(|e| !e.is_cancelled()) {
                    warn!("session task failed");
                }
            }
            Some(cmd) = cmd_rx.recv() => {
                if isolated && !cmd.allowed_in_dev(crate::runtime::social_actions_enabled()) {
                    if let Some(ev) = read_only_rejection_event(cmd) {
                        push_event(&events, &waker, ev);
                    }
                    continue;
                }
                if matches!(
                    cmd,
                    RiotCommand::LoadParty
                        | RiotCommand::SetPartyAccessibility { .. }
                        | RiotCommand::GeneratePartyCode { .. }
                        | RiotCommand::DisablePartyCode { .. }
                        | RiotCommand::JoinPartyByCode { .. }
                        | RiotCommand::InviteFriendToParty { .. }
                ) && (active_auth.is_none() || !valorant_active)
                {
                    push_event(
                        &events,
                        &waker,
                        RiotEvent::ValorantSessionChanged { active: false },
                    );
                    continue;
                }
                match cmd {
                    RiotCommand::SetAutoUpdates(enabled) => {
                        auto_updates_enabled = enabled && updates_allowed;
                        if auto_updates_enabled {
                            update_check_timer
                                .as_mut()
                                .reset(tokio::time::Instant::now() + Duration::from_secs(6 * 3600));
                        }
                    }
                    RiotCommand::SetDevCapture(enabled) => {
                        dev_capture.set_enabled(
                            dev_mode && (enabled || force_live_diag),
                            &DevCaptureRecorder::default_db_path(),
                        );
                    }
                    RiotCommand::SetTrackRenames(v) => {
                        track_renames = v;
                    }
                    RiotCommand::SetPartyDetection(v) => {
                        party_detection_enabled = v;
                    }
                    RiotCommand::CheckTwitchStreams(players) => {
                        let Some(remote) = get_remote(&mut remote_slot) else { continue };
                        let http = remote.http().clone();
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        session_tasks.spawn(async move {
                            let found = twitch::check_live_valorant_streams(&http, &players).await;
                            if !found.is_empty() {
                                push_event(
                                    &events_c,
                                    &waker_c,
                                    RiotEvent::TwitchStreamsLoaded(found),
                                );
                            }
                        });
                    }
                    RiotCommand::ResolveNames(puuids) => {
                        let local = active_local.clone();
                        let Some(auth) = active_auth.clone() else {
                            continue;
                        };
                        let Some(remote_c) = get_remote(&mut remote_slot) else { continue };
                        let storage_c = Arc::clone(&storage);
                        let dir_gen_c = Arc::clone(&applied_dir_gen);
                        let rate_c = rate_limiter.clone();
                        let cap_c = dev_capture.clone();
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        let tr = track_renames;
                        session_tasks.spawn(async move {
                            let unique_puuids = dedupe_puuids(puuids);
                            if unique_puuids.is_empty() {
                                return;
                            }
                            let empty_privacy = HashMap::new();
                            let result = run_pd_with_retry_result(
                                &rate_c,
                                &events_c,
                                &waker_c,
                                false,
                                || remote_c.batch_name_service(&auth, &unique_puuids),
                            )
                            .await;
                            record_name_service_diagnostics(
                                "recorded_retry",
                                &unique_puuids,
                                &empty_privacy,
                                &result,
                                &cap_c,
                            );
                            if let Ok(mut entries) = result {
                                if let Some(local) = local {
                                    supplement_names(&local, &unique_puuids, None, &mut entries).await;
                                }
                                let (resolved, dirs_ev) = storage_c
                                    .lock()
                                    .map(|mut db| {
                                        let resolved =
                                            save_names(&mut db, &entries, &empty_privacy, tr);
                                        let dirs_ev = (!resolved.is_empty()).then(|| {
                                            load_directories_event(
                                                &db,
                                                dir_gen_c.load(Ordering::Acquire),
                                            )
                                        });
                                        (resolved, dirs_ev)
                                    })
                                    .unwrap_or((Vec::new(), None));
                                if !resolved.is_empty() {
                                    push_event(
                                        &events_c,
                                        &waker_c,
                                        RiotEvent::NamesResolved(resolved),
                                    );
                                    if let Some(ev) = dirs_ev {
                                        push_event(&events_c, &waker_c, ev);
                                    }
                                }
                            }
                        });
                    }
                    RiotCommand::RefreshStaticData => {
                        let Some(remote) = get_remote(&mut remote_slot) else {
                            push_event(
                                &events,
                                &waker,
                                RiotEvent::StatusMessage(
                                    "Static refresh failed: network client unavailable".into(),
                                ),
                            );
                            continue;
                        };
                        if catalog_sync_in_flight {
                            catalog_manual_pending = true;
                            continue;
                        }
                        catalog_sync_done = true;
                        catalog_sync_in_flight = true;
                        last_catalog_sync_attempt = Some(Instant::now());
                        spawn_static_catalog_sync(
                            remote.http().clone(),
                            catalog.clone(),
                            StaticSyncReason::Manual,
                            catalog_sync_tx.clone(),
                        );
                    }
                    RiotCommand::InspectPlayer { puuid, depth, start, generation } => {
                        if let Some(task) = reads.inspection.take() {
                            task.abort();
                        }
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
                        let Some(remote_c) = get_remote(&mut remote_slot) else { continue };
                        let storage_c = Arc::clone(&storage);
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        let rate_limiter_c = rate_limiter.clone();
                        let match_deduper_c = match_deduper.clone();
                        reads.inspection = Some(session_tasks.spawn(async move {
                            load_player_history_on_demand(
                                remote_c,
                                storage_c,
                                auth,
                                puuid,
                                depth,
                                start,
                                generation,
                                rate_limiter_c,
                                match_deduper_c,
                                events_c,
                                waker_c,
                            ).await;
                        }));
                    }
                    RiotCommand::CloseInspector => {
                        if let Some(task) = reads.inspection.take() {
                            task.abort();
                        }
                    }
                    RiotCommand::LoadShop(owner) => {
                        // A session reset already cleared the previous owner’s pending request.
                        let Some(auth) = active_auth
                            .clone()
                            .filter(|a| a.self_puuid.eq_ignore_ascii_case(&owner))
                        else {
                            continue;
                        };
                        let Some(remote_c) = get_remote(&mut remote_slot) else {
                            push_event(&events, &waker, RiotEvent::ShopFailed);
                            continue;
                        };
                        let cat_c = catalog.clone();
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        let limiter = rate_limiter.clone();
                        let cap_c = dev_capture.clone();
                        let expiry_tx = shop_expiry_tx.clone();
                        let req_session_gen = session_gen;
                        let handle = session_tasks.spawn(async move {
                            match remote_c.post_storefront(&auth, &cat_c, &limiter).await {
                                Ok(shop) => {
                                    cap_c.record_http_outcome(CaptureEndpoint::PdStorefront, 200, None);
                                    let expiry_delay = next_shop_expiry_delay(&shop);
                                    let _ = expiry_tx.send((req_session_gen, expiry_delay));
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
                                    push_event(&events_c, &waker_c, RiotEvent::ShopLoaded(shop));
                                    download_shop_icons(remote_c.http(), &cat_c.manifest_id, icon_jobs).await;
                                    push_event(&events_c, &waker_c, RiotEvent::ShopIconsReady);
                                    tokio::time::sleep(Duration::from_secs(10)).await;
                                    push_event(&events_c, &waker_c, RiotEvent::ShopRefreshReady);
                                }
                                Err(RiotApiError::RateLimited(secs)) => {
                                    limiter.record_429(secs);
                                    cap_c.record_http_outcome(
                                        CaptureEndpoint::PdStorefront,
                                        429,
                                        Some(secs),
                                    );
                                    warn!("daily shop rate limited");
                                    push_event(&events_c, &waker_c, RiotEvent::ShopLimited);
                                    limiter.wait_until_clear().await;
                                    push_event(&events_c, &waker_c, RiotEvent::ShopRetryReady);
                                }
                                Err(_) => {
                                    warn!("daily shop request failed");
                                    push_event(&events_c, &waker_c, RiotEvent::ShopFailed);
                                }
                            }
                        });
                        replace_task(&mut reads.shop, handle, "shop");
                    }
                    RiotCommand::LoadFriends => {
                        let cat_c = catalog.clone();
                        let cap_c = dev_capture.clone();
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        let expected_lockfile = active_local.as_ref().map(|l| l.lockfile().clone());
                        let merge_mock = crate::runtime::dev_seed_enabled();
                        let handle = session_tasks.spawn(async move {
                            let mut event = run_lockfile_guarded(
                                expected_lockfile,
                                LockfileData::read_default,
                                || RiotEvent::FriendsFailed,
                                |lf| async move {
                                    let Ok(local) = LocalRiotClient::new(lf) else {
                                        return RiotEvent::FriendsFailed;
                                    };
                                    load_friends_event(&local, &cat_c, &cap_c).await
                                },
                            )
                            .await;
                            if merge_mock {
                                match &mut event {
                                    RiotEvent::FriendsLoaded(list) => {
                                        list.extend(crate::dev_seed::mock_friends());
                                    }
                                    RiotEvent::FriendsFailed => {
                                        event = RiotEvent::FriendsLoaded(
                                            crate::dev_seed::mock_friends(),
                                        );
                                    }
                                    _ => {}
                                }
                            }
                            push_event(&events_c, &waker_c, event);
                        });
                        replace_task(&mut reads.friends, handle, "friends");
                    }
                    RiotCommand::LoadWhisper { cid } => {
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        let self_puuid = active_auth
                            .as_ref()
                            .map(|a| a.self_puuid.clone())
                            .or_else(|| last_active_puuid.clone())
                            .unwrap_or_default();
                        let expected_lockfile = active_local.as_ref().map(|l| l.lockfile().clone());
                        if crate::runtime::dev_seed_enabled() && crate::dev_seed::is_mock_id(&cid) {
                            let friend_puuid = cid.split('@').next().unwrap_or(&cid).to_string();
                            let friend_name = crate::dev_seed::mock_friends()
                                .into_iter()
                                .find(|f| f.puuid.eq_ignore_ascii_case(&friend_puuid))
                                .map(|f| f.riot_id())
                                .unwrap_or_else(|| "MockFriend".to_string());
                            let mut msgs = crate::dev_seed::mock_whispers(
                                &friend_puuid,
                                &friend_name,
                                &self_puuid,
                                "You",
                            );
                            if let Ok(db) = storage.lock() {
                                let q = crate::storage::ChatSearchQuery {
                                    channels: vec![crate::models::ChatChannel::Whisper],
                                    limit: 50,
                                    sort: crate::storage::ChatSort::Oldest,
                                    ..Default::default()
                                };
                                if let Ok((_, archived)) = db.query_chat_messages(&q, false) {
                                    for m in archived {
                                        if m.cid.eq_ignore_ascii_case(&cid)
                                            && !msgs.iter().any(|x| x.id == m.id)
                                        {
                                            msgs.push(crate::models::WhisperMessage {
                                                id: m.id.clone(),
                                                cid: m.cid.clone(),
                                                sender_puuid: m.sender_puuid.clone(),
                                                sender_name: if m.is_self {
                                                    "You".to_string()
                                                } else {
                                                    m.sender_riot_id()
                                                },
                                                body: m.body,
                                                time_ms: m.sent_at_ms,
                                                is_self: m.is_self,
                                            });
                                        }
                                    }
                                }
                            }
                            msgs.sort_by_key(|m| m.time_ms);
                            push_event(
                                &events_c,
                                &waker_c,
                                RiotEvent::WhisperLoaded { cid, messages: msgs },
                            );
                            continue;
                        }
                        let handle = session_tasks.spawn(async move {
                            let cid_abort = cid.clone();
                            let event = run_lockfile_guarded(
                                expected_lockfile,
                                LockfileData::read_default,
                                move || RiotEvent::WhisperLoadFailed {
                                    cid: cid_abort.clone(),
                                },
                                |lf| async move {
                                    let client = LocalRiotClient::new(lf);
                                    load_whisper_event(client, cid, &self_puuid).await
                                },
                            )
                            .await;
                            push_event(&events_c, &waker_c, event);
                        });
                        replace_task(&mut reads.whisper, handle, "whisper");
                    }
                    RiotCommand::SendWhisper { cid, body } => {
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        if crate::runtime::dev_seed_enabled() && crate::dev_seed::is_mock_id(&cid) {
                            let now_ms = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis() as i64)
                                .unwrap_or(0);
                            let self_puuid = active_auth
                                .as_ref()
                                .map(|a| a.self_puuid.clone())
                                .or_else(|| last_active_puuid.clone())
                                .unwrap_or_else(|| "dev-mock-self".to_string());
                            let rec = crate::models::ChatMessageRecord {
                                id: format!("dev-mock-whisper-sent-{now_ms}"),
                                cid: cid.clone(),
                                channel: crate::models::ChatChannel::Whisper,
                                self_puuid: self_puuid.clone(),
                                match_id: None,
                                sender_puuid: self_puuid,
                                sender_game_name: "You".to_string(),
                                sender_game_tag: "DEV".to_string(),
                                body: body.clone(),
                                sent_at_ms: now_ms,
                                is_self: true,
                                sender_incognito: Some(false),
                            };
                            if let Ok(mut db) = storage.lock() {
                                let _ = db.upsert_chat_messages(&[rec]);
                            }
                            push_event(&events_c, &waker_c, RiotEvent::WhisperSent { cid });
                            continue;
                        }
                        session_tasks.spawn(async move {
                            let client = LockfileData::read_default().and_then(LocalRiotClient::new);
                            let event = send_whisper_event(client, cid, body).await;
                            push_event(&events_c, &waker_c, event);
                        });
                    }
                    RiotCommand::LoadBlocklist => {
                        let cap_c = dev_capture.clone();
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        let expected_lockfile = active_local.as_ref().map(|l| l.lockfile().clone());
                        let handle = session_tasks.spawn(async move {
                            let event = run_lockfile_guarded(
                                expected_lockfile,
                                LockfileData::read_default,
                                || RiotEvent::BlocklistFailed,
                                |lf| async move {
                                    let Ok(local) = LocalRiotClient::new(lf) else {
                                        return RiotEvent::BlocklistFailed;
                                    };
                                    load_blocklist_event(&local, &cap_c).await
                                },
                            )
                            .await;
                            push_event(&events_c, &waker_c, event);
                        });
                        replace_task(&mut reads.blocklist, handle, "blocklist");
                    }
                    RiotCommand::BlockPlayer { game_name, tag_line } => {
                        let cap = dev_capture.clone();
                        let events = Arc::clone(&events);
                        let waker = waker.clone();
                        session_tasks.spawn(async move {
                            let client = LockfileData::read_default().and_then(LocalRiotClient::new);
                            let result = match &client {
                                Ok(local) => local
                                    .block_player_by_riot_id(&game_name, &tag_line)
                                    .await
                                    .map_err(|err| err.to_string()),
                                Err(_) => {
                                    warn!(stage = "client", "Riot Client unavailable for block");
                                    Err("Connect to Riot Client to block a player.".into())
                                }
                            };
                            let refresh = result.is_ok();
                            push_event(
                                &events,
                                &waker,
                                RiotEvent::BlockPlayerFinished { game_name, tag_line, result },
                            );
                            if refresh && let Ok(local) = client {
                                let event = load_blocklist_event(&local, &cap).await;
                                push_event(&events, &waker, event);
                            }
                        });
                    }
                    RiotCommand::UnblockPlayer { puuid, pid } => {
                        let cap_c = dev_capture.clone();
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        session_tasks.spawn(async move {
                            if let Ok(lf) = LockfileData::read_default()
                                && let Ok(local) = LocalRiotClient::new(lf)
                            {
                                match local.unblock_player(&puuid, &pid).await {
                                    Ok(()) => {
                                        push_event(
                                            &events_c,
                                            &waker_c,
                                            RiotEvent::UnblockFinished {
                                                puuid: puuid.clone(),
                                                result: Ok(()),
                                            },
                                        );
                                        let event = load_blocklist_event(&local, &cap_c).await;
                                        push_event(&events_c, &waker_c, event);
                                    }
                                    Err(_) => push_event(
                                        &events_c,
                                        &waker_c,
                                        RiotEvent::UnblockFinished {
                                            puuid: puuid.clone(),
                                            result: Err("Failed to unblock player".into()),
                                        },
                                    ),
                                }
                            } else {
                                push_event(
                                    &events_c,
                                    &waker_c,
                                    RiotEvent::UnblockFinished {
                                        puuid: puuid.clone(),
                                        result: Err(
                                            "Connect to Riot Client to change your blocklist."
                                                .into(),
                                        ),
                                    },
                                );
                            }
                        });
                    }
                    RiotCommand::SetRosterBlock {
                        puuid,
                        blocked,
                        pid,
                    } => {
                        let events = Arc::clone(&events);
                        let waker = waker.clone();
                        session_tasks.spawn(async move {
                            let client = LockfileData::read_default().and_then(LocalRiotClient::new);
                            let event = execute_roster_block(client, puuid, blocked, pid).await;
                            push_event(&events, &waker, event);
                        });
                    }
                    RiotCommand::LaunchRiotClient => {
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        tokio::task::spawn_blocking(move || {
                            match platform::launch_riot_client() {
                                Ok(()) => push_event(
                                    &events_c,
                                    &waker_c,
                                    RiotEvent::StatusMessage("Opening Riot Client…".into()),
                                ),
                                Err(e) => push_event(&events_c, &waker_c, RiotEvent::StatusMessage(e)),
                            }
                        });
                    }
                    RiotCommand::Shutdown => {
                        session_tasks.shutdown().await;
                        break;
                    }
                    RiotCommand::QueryMatchHistory {
                        generation,
                        query,
                        streamer_mode,
                    } => {
                        let st = Arc::clone(&read_storage);
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        let latest = Arc::clone(&newest_history);
                        latest.store(generation, Ordering::Release);
                        tokio::task::spawn_blocking(move || {
                            let current = || latest.load(Ordering::Acquire) == generation;
                            if !current() { return; }
                            let now = Utc::now().timestamp();
                            let response = st.lock().ok().and_then(|db| {
                                if !current() { return None; }
                                let (stats, matches) = db.query_match_history(&query, streamer_mode, now).ok()?;
                                let relax = if stats.total_matches == 0 && query.quick_text.is_empty() && query.rules.len() > 1 {
                                    crate::filter::relax_history_rule(&query, |candidate| {
                                        current() && db.has_history_match(candidate, streamer_mode, now).unwrap_or(false)
                                    })
                                } else {
                                    None
                                };
                                Some(RiotEvent::MatchHistoryQueried { generation, stats, matches, relax })
                            });
                            if current() {
                                push_event(&ev, &wk, response.unwrap_or(RiotEvent::MatchHistoryFailed { generation }));
                            }
                        });
                    }
                    RiotCommand::QueryHistoryInsights { generation, query, streamer_mode } => {
                        let st = Arc::clone(&read_storage);
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        let latest = Arc::clone(&newest_insights);
                        latest.store(generation, Ordering::Release);
                        tokio::task::spawn_blocking(move || {
                            let current = || latest.load(Ordering::Acquire) == generation;
                            if !current() { return; }
                            let result = st.lock().ok().filter(|_| current()).and_then(|db| {
                                db.query_history_insights(&query, streamer_mode, Utc::now().timestamp()).ok()
                            });
                            if current() {
                                let event = match result {
                                    Some(insights) => RiotEvent::HistoryInsightsQueried { generation, insights },
                                    None => RiotEvent::HistoryInsightsFailed { generation },
                                };
                                push_event(&ev, &wk, event);
                            }
                        });
                    }
                    RiotCommand::LoadPlayerEncounters { puuid, generation } => {
                        let st = Arc::clone(&read_storage);
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        let latest = Arc::clone(&newest_encounters);
                        latest.store(generation, Ordering::Release);
                        tokio::task::spawn_blocking(move || {
                            let current = || latest.load(Ordering::Acquire) == generation;
                            if !current() {
                                return;
                            }
                            let encounters = st
                                .lock()
                                .ok()
                                .filter(|_| current())
                                .and_then(|db| db.list_player_encounters(&puuid, 2000).ok())
                                .unwrap_or_default();
                            if current() {
                                push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::PlayerEncountersLoaded {
                                        puuid,
                                        generation,
                                        encounters,
                                    },
                                );
                            }
                        });
                    }
                    RiotCommand::SetDodge {
                        puuid,
                        note,
                        timestamp,
                        mutation_gen,
                    } => {
                        let _ = db_write_tx.send(DbWriteJob::SetDodge {
                            puuid,
                            note,
                            timestamp,
                            mutation_gen,
                        });
                    }
                    RiotCommand::RemoveDodge {
                        puuid,
                        mutation_gen,
                    } => {
                        let _ = db_write_tx.send(DbWriteJob::RemoveDodge {
                            puuid,
                            mutation_gen,
                        });
                    }
                    RiotCommand::UpsertRecordedMatch {
                        record,
                        refresh_list,
                        write_gen,
                    } => {
                        let _ = db_write_tx.send(DbWriteJob::UpsertRecordedMatch {
                            record: Box::new(record),
                            refresh_list,
                            write_gen,
                        });
                    }
                    RiotCommand::FinalizeRecordedMatches { records, write_gen } => {
                        let _ = db_write_tx.send(DbWriteJob::FinalizeRecordedMatches {
                            records,
                            write_gen,
                        });
                    }
                    RiotCommand::ShrinkStorageMemory => {
                        let _ = db_write_tx.send(DbWriteJob::ShrinkMemory {
                            read_storage: Arc::clone(&read_storage),
                        });
                    }
                    RiotCommand::QueryChatMessages {
                        generation,
                        query,
                        streamer_mode,
                        active_match_id,
                        append,
                    } => {
                        let st = Arc::clone(&read_storage);
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        tokio::task::spawn_blocking(move || {
                            let response = st.lock().ok().and_then(|db| {
                                let (total, messages) = db
                                    .query_chat_messages_scoped(
                                        &query,
                                        streamer_mode,
                                        active_match_id.as_deref(),
                                    )
                                    .ok()?;
                                Some(RiotEvent::ChatMessagesQueried {
                                    generation,
                                    total,
                                    messages,
                                    append,
                                })
                            });
                            push_event(
                                &ev,
                                &wk,
                                response.unwrap_or(RiotEvent::ChatMessagesFailed { generation }),
                            );
                        });
                    }
                    RiotCommand::LoadPenalties => {
                        let Some(auth) = active_auth.clone() else {
                            continue;
                        };
                        let Some(remote) = get_remote(&mut remote_slot) else {
                            push_event(&events, &waker, RiotEvent::PenaltiesFailed);
                            continue;
                        };
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        let handle = session_tasks.spawn(async move {
                            match remote.get_penalties(&auth).await {
                                Ok(penalties) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::PenaltiesLoaded {
                                        puuid: auth.self_puuid,
                                        penalties,
                                    },
                                ),
                                Err(_) => push_event(&ev, &wk, RiotEvent::PenaltiesFailed),
                            }
                        });
                        replace_task(&mut reads.penalties, handle, "penalties");
                    }
                    RiotCommand::LoadFriendRequests => {
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        let expected_lockfile = active_local.as_ref().map(|l| l.lockfile().clone());
                        let merge_mock = crate::runtime::dev_seed_enabled();
                        let handle = session_tasks.spawn(async move {
                            let abort_merge_mock = merge_mock;
                            let event = run_lockfile_guarded(
                                expected_lockfile,
                                LockfileData::read_default,
                                move || {
                                    if abort_merge_mock {
                                        RiotEvent::FriendRequestsLoaded(
                                            crate::dev_seed::mock_friend_requests(),
                                        )
                                    } else {
                                        RiotEvent::FriendRequestsFailed { status_code: None }
                                    }
                                },
                                |lf| async move {
                                    let res = match LocalRiotClient::new(lf) {
                                        Ok(local) => local.fetch_friend_requests().await,
                                        Err(e) => Err(e),
                                    };
                                    match res {
                                        Ok(mut reqs) => {
                                            if merge_mock {
                                                reqs.extend(
                                                    crate::dev_seed::mock_friend_requests(),
                                                );
                                            }
                                            RiotEvent::FriendRequestsLoaded(reqs)
                                        }
                                        Err(_) if merge_mock => RiotEvent::FriendRequestsLoaded(
                                            crate::dev_seed::mock_friend_requests(),
                                        ),
                                        Err(local::LocalError::Status(code)) => {
                                            RiotEvent::FriendRequestsFailed {
                                                status_code: Some(code),
                                            }
                                        }
                                        Err(_) => RiotEvent::FriendRequestsFailed {
                                            status_code: None,
                                        },
                                    }
                                },
                            )
                            .await;
                            push_event(&ev, &wk, event);
                        });
                        replace_task(&mut reads.friend_requests, handle, "friend_requests");
                    }
                    RiotCommand::SendFriendRequest {
                        game_name,
                        tag_line,
                    } => {
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        session_tasks.spawn(async move {
                            let res = match LockfileData::read_default()
                                .and_then(LocalRiotClient::new)
                            {
                                Ok(local) => {
                                    let r = local.send_friend_request(&game_name, &tag_line).await;
                                    if r.is_ok()
                                        && let Ok(reqs) = local.fetch_friend_requests().await
                                    {
                                        push_event(&ev, &wk, RiotEvent::FriendRequestsLoaded(reqs));
                                    }
                                    r
                                }
                                Err(e) => Err(e),
                            };
                            match res {
                                Ok(()) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::FriendRequestMutationDone {
                                        pid: None,
                                        ok: true,
                                        accepted: false,
                                        error: None,
                                    },
                                ),
                                Err(e) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::FriendRequestMutationDone {
                                        pid: None,
                                        ok: false,
                                        accepted: false,
                                        error: Some(format!("Couldn’t send request ({e})")),
                                    },
                                ),
                            }
                        });
                    }
                    RiotCommand::AcceptFriendRequest {
                        pid,
                        game_name,
                        tag_line,
                    } => {
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        let cat_c = catalog.clone();
                        let cap_c = dev_capture.clone();
                        session_tasks.spawn(async move {
                            let res = match LockfileData::read_default()
                                .and_then(LocalRiotClient::new)
                            {
                                Ok(local) => {
                                    let r = local.send_friend_request(&game_name, &tag_line).await;
                                    if let Ok(reqs) = local.fetch_friend_requests().await {
                                        push_event(&ev, &wk, RiotEvent::FriendRequestsLoaded(reqs));
                                    }
                                    if r.is_ok() {
                                        let friends_ev =
                                            load_friends_event(&local, &cat_c, &cap_c).await;
                                        push_event(&ev, &wk, friends_ev);
                                    }
                                    r
                                }
                                Err(e) => Err(e),
                            };
                            push_event(
                                &ev,
                                &wk,
                                RiotEvent::FriendRequestMutationDone {
                                    pid: Some(pid),
                                    ok: res.is_ok(),
                                    accepted: res.is_ok(),
                                    error: res.err().map(|e| format!("Couldn’t accept ({e})")),
                                },
                            );
                        });
                    }
                    RiotCommand::DeleteFriendRequest { pid } => {
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        session_tasks.spawn(async move {
                            let res = match LockfileData::read_default()
                                .and_then(LocalRiotClient::new)
                            {
                                Ok(local) => {
                                    let r = local.delete_friend_request(&pid).await;
                                    if let Ok(reqs) = local.fetch_friend_requests().await {
                                        push_event(&ev, &wk, RiotEvent::FriendRequestsLoaded(reqs));
                                    }
                                    r
                                }
                                Err(e) => Err(e),
                            };
                            push_event(
                                &ev,
                                &wk,
                                RiotEvent::FriendRequestMutationDone {
                                    pid: Some(pid),
                                    ok: res.is_ok(),
                                    accepted: false,
                                    error: res.err().map(|e| format!("Couldn’t update request ({e})")),
                                },
                            );
                        });
                    }
                    RiotCommand::LoadParty => {
                        let Some(auth) = active_auth.clone() else { continue };
                        let Some(remote) = get_remote(&mut remote_slot) else {
                            push_event(
                                &events,
                                &waker,
                                RiotEvent::PartyFailed {
                                    error: "Party unavailable (network client unavailable)".into(),
                                },
                            );
                            continue;
                        };
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        let handle = session_tasks.spawn(async move {
                            match load_party_with_names(&remote, &auth).await {
                                Ok(party) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::PartyLoaded {
                                        puuid: auth.self_puuid,
                                        party,
                                    },
                                ),
                                Err(e) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::PartyFailed {
                                        error: format!("Party unavailable ({e})"),
                                    },
                                ),
                            }
                        });
                        replace_task(&mut reads.party, handle, "party");
                    }
                    RiotCommand::SetPartyAccessibility {
                        party_id,
                        accessibility,
                    } => {
                        let Some(auth) = active_auth.clone() else { continue };
                        let Some(remote) = get_remote(&mut remote_slot) else { continue };
                        spawn_party_mutation(
                            &mut session_tasks,
                            remote,
                            auth,
                            Arc::clone(&events),
                            waker.clone(),
                            "Couldn’t update party access",
                            move |remote, auth| async move {
                                remote
                                    .set_party_accessibility(&auth, &party_id, accessibility)
                                    .await
                            },
                        );
                    }
                    RiotCommand::GeneratePartyCode { party_id } => {
                        let Some(auth) = active_auth.clone() else { continue };
                        let Some(remote) = get_remote(&mut remote_slot) else { continue };
                        spawn_party_mutation(
                            &mut session_tasks,
                            remote,
                            auth,
                            Arc::clone(&events),
                            waker.clone(),
                            "Couldn’t generate party code",
                            move |remote, auth| async move {
                                remote.generate_party_code(&auth, &party_id).await
                            },
                        );
                    }
                    RiotCommand::DisablePartyCode { party_id } => {
                        let Some(auth) = active_auth.clone() else { continue };
                        let Some(remote) = get_remote(&mut remote_slot) else { continue };
                        spawn_party_mutation(
                            &mut session_tasks,
                            remote,
                            auth,
                            Arc::clone(&events),
                            waker.clone(),
                            "Couldn’t disable party code",
                            move |remote, auth| async move {
                                remote.disable_party_code(&auth, &party_id).await
                            },
                        );
                    }
                    RiotCommand::JoinPartyByCode { code } => {
                        let Some(auth) = active_auth.clone() else { continue };
                        let Some(remote) = get_remote(&mut remote_slot) else { continue };
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        session_tasks.spawn(async move {
                            match remote.join_party_by_code(&auth, &code).await {
                                Ok(_) => match load_party_with_names(&remote, &auth).await {
                                    Ok(party) => push_event(
                                        &ev,
                                        &wk,
                                        RiotEvent::PartyLoaded {
                                            puuid: auth.self_puuid,
                                            party,
                                        },
                                    ),
                                    Err(e) => push_event(
                                        &ev,
                                        &wk,
                                        RiotEvent::PartyFailed {
                                            error: format!("Joined, but couldn’t refresh party ({e})"),
                                        },
                                    ),
                                },
                                Err(RiotApiError::NotFound | RiotApiError::Status(404)) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::PartyFailed {
                                        error: "Party code is invalid or expired.".into(),
                                    },
                                ),
                                Err(RiotApiError::Status(409)) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::PartyFailed {
                                        error: "That party is full or closed.".into(),
                                    },
                                ),
                                Err(e) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::PartyFailed {
                                        error: format!("Couldn’t join party ({e})"),
                                    },
                                ),
                            }
                        });
                    }
                    RiotCommand::InviteFriendToParty {
                        party_id,
                        puuid,
                        game_name,
                        tag_line,
                    } => {
                        let Some(auth) = active_auth.clone() else { continue };
                        let Some(remote) = get_remote(&mut remote_slot) else { continue };
                        let ev = Arc::clone(&events);
                        let wk = waker.clone();
                        session_tasks.spawn(async move {
                            match remote
                                .invite_to_party_by_name(&auth, &party_id, &game_name, &tag_line)
                                .await
                            {
                                Ok(()) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::PartyInviteResult {
                                        puuid,
                                        ok: true,
                                        error: None,
                                    },
                                ),
                                Err(e) => push_event(
                                    &ev,
                                    &wk,
                                    RiotEvent::PartyInviteResult {
                                        puuid,
                                        ok: false,
                                        error: Some(format!("Invite failed ({e})")),
                                    },
                                ),
                            }
                        });
                    }
                    RiotCommand::CheckUpdates => {
                        if let Some(remote) = get_remote(&mut remote_slot) {
                            let http = remote.http().clone();
                            let events_c = Arc::clone(&events);
                            let waker_c = waker.clone();
                            let pending_c = Arc::clone(&pending_update_info);
                            tokio::spawn(async move {
                                let (state, info) = crate::updater::check_for_updates(&http).await;
                                if let Ok(mut guard) = pending_c.lock() {
                                    *guard = info;
                                }
                                push_event(&events_c, &waker_c, RiotEvent::UpdateStatus(state));
                            });
                        }
                    }
                    RiotCommand::DownloadUpdate => {
                        let info_opt = pending_update_info
                            .lock()
                            .ok()
                            .and_then(|g| g.clone());
                        let Some(info) = info_opt else {
                            push_event(
                                &events,
                                &waker,
                                RiotEvent::UpdateStatus(crate::updater::UpdateState::Error(
                                    "Check for updates first".to_string(),
                                )),
                            );
                            continue;
                        };
                        let version = info.version.clone();
                        push_event(
                            &events,
                            &waker,
                            RiotEvent::UpdateStatus(crate::updater::UpdateState::Downloading {
                                version: version.clone(),
                                percent: 0,
                            }),
                        );
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        tokio::task::spawn_blocking(move || {
                            let ev_p = Arc::clone(&events_c);
                            let wk_p = waker_c.clone();
                            let ver_p = version.clone();
                            match crate::updater::download_update_blocking(&info, move |percent| {
                                push_event(
                                    &ev_p,
                                    &wk_p,
                                    RiotEvent::UpdateStatus(
                                        crate::updater::UpdateState::Downloading {
                                            version: ver_p.clone(),
                                            percent,
                                        },
                                    ),
                                );
                            }) {
                                Ok(ver) => push_event(
                                    &events_c,
                                    &waker_c,
                                    RiotEvent::UpdateStatus(
                                        crate::updater::UpdateState::ReadyToRestart { version: ver },
                                    ),
                                ),
                                Err(e) => push_event(
                                    &events_c,
                                    &waker_c,
                                    RiotEvent::UpdateStatus(crate::updater::UpdateState::Error(e)),
                                ),
                            }
                        });
                    }
                    RiotCommand::ApplyUpdate => {
                        let info_opt = pending_update_info
                            .lock()
                            .ok()
                            .and_then(|g| g.clone());
                        let events_c = Arc::clone(&events);
                        let waker_c = waker.clone();
                        tokio::task::spawn_blocking(move || {
                            if let Err(e) =
                                crate::updater::apply_update_and_restart_blocking(info_opt.as_ref())
                            {
                                push_event(
                                    &events_c,
                                    &waker_c,
                                    RiotEvent::UpdateStatus(crate::updater::UpdateState::Error(e)),
                                );
                            }
                        });
                    }
                }
            }
            () = &mut update_check_timer, if auto_updates_enabled => {
                update_check_timer
                    .as_mut()
                    .reset(tokio::time::Instant::now() + Duration::from_secs(6 * 3600));
                if let Some(remote) = get_remote(&mut remote_slot) {
                    let http = remote.http().clone();
                    let events_c = Arc::clone(&events);
                    let waker_c = waker.clone();
                    let pending_c = Arc::clone(&pending_update_info);
                    tokio::spawn(async move {
                        let already_staged = pending_c
                            .lock()
                            .ok()
                            .is_some_and(|g| g.as_ref().is_some_and(|p| p.is_staged()));
                        if already_staged {
                            return;
                        }
                        let (state, info) = crate::updater::check_for_updates(&http).await;
                        if let Ok(mut guard) = pending_c.lock()
                            && !guard.as_ref().is_some_and(|p| p.is_staged())
                        {
                            *guard = info;
                        }
                        if matches!(
                            state,
                            crate::updater::UpdateState::Available { .. }
                                | crate::updater::UpdateState::ReadyToRestart { .. }
                        ) {
                            push_event(&events_c, &waker_c, RiotEvent::UpdateStatus(state));
                        }
                    });
                }
            }
            Some((msg_gen, delay_opt)) = shop_expiry_rx.recv() => {
                if msg_gen == session_gen && active_auth.is_some() {
                    if let Some(delay) = delay_opt {
                        shop_expiry_sleep
                            .as_mut()
                            .reset(tokio::time::Instant::now() + delay);
                        shop_expiry_armed = true;
                        if dev_sync_logging_enabled() {
                            debug!(
                                target: "orb::riot",
                                secs = delay.as_secs(),
                                "sync: armed shop expiry timer"
                            );
                        }
                    } else {
                        shop_expiry_armed = false;
                    }
                }
            }
            () = &mut shop_expiry_sleep, if shop_expiry_armed => {
                shop_expiry_armed = false;
                if active_auth.is_some() {
                    if dev_sync_logging_enabled() {
                        debug!(target: "orb::riot", "sync: shop offer timer expired");
                    }
                    push_event(&events, &waker, RiotEvent::ShopExpired);
                }
            }
            Some((sync_res, reason)) = catalog_sync_rx.recv() => {
                catalog_sync_in_flight = false;
                let report_errors =
                    reason == StaticSyncReason::Manual || catalog_manual_pending;
                catalog_manual_pending = false;
                match sync_res {
                    Ok((new_cat, refreshed)) => {
                        last_catalog_sync_success = Some(Instant::now());
                        if refreshed
                            && let Ok(json) = serde_json::to_string(&new_cat)
                            && let Ok(db) = storage.lock()
                        {
                            let _ = db.put_static_cache(
                                "catalog_v3",
                                &new_cat.manifest_id,
                                &json,
                                new_cat.updated_at,
                            );
                            db.shrink_memory();
                        }
                        if dev_sync_logging_enabled() {
                            debug!(
                                target: "orb::riot",
                                reason = reason.as_str(),
                                refreshed,
                                manifest = %new_cat.manifest_id,
                                "sync: static catalog check complete"
                            );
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
                        if report_errors {
                            push_event(
                                &events,
                                &waker,
                                RiotEvent::StatusMessage(format!("Static refresh failed: {e}")),
                            );
                        } else {
                            warn!("valorant-api.com sync failed (using cached data if any)");
                            if dev_sync_logging_enabled() {
                                debug!(
                                    target: "orb::riot",
                                    reason = reason.as_str(),
                                    error = %e,
                                    "sync: silent static catalog sync failed"
                                );
                            }
                        }
                    }
                }
            }
            () = &mut catalog_sync_timer, if !catalog_sync_done => {
                catalog_sync_done = true;
                if !catalog_sync_in_flight
                    && let Some(remote) = get_remote(&mut remote_slot)
                {
                    catalog_sync_in_flight = true;
                    last_catalog_sync_attempt = Some(Instant::now());
                    spawn_static_catalog_sync(
                        remote.http().clone(),
                        catalog.clone(),
                        StaticSyncReason::Startup,
                        catalog_sync_tx.clone(),
                    );
                }
            }
            Some(()) = cfg_rx.recv() => {
                let cfg = ConfigFile::default_file();
                if let Ok(new_settings) = cfg.load() {
                    track_renames = new_settings.rename_history_enabled;
                    party_detection_enabled = new_settings.party_detection_enabled;
                    dev_capture.set_enabled(
                        dev_mode && (new_settings.dev_capture_enabled || force_live_diag),
                        &DevCaptureRecorder::default_db_path(),
                    );
                    push_event(&events, &waker, RiotEvent::ConfigReloaded(new_settings));
                }
            }
            Some(()) = fs_rx.recv() => {
                disconnected_polls = 0;
                reconnect_sleep.as_mut().reset(tokio::time::Instant::now() + next_poll_delay(active_auth.is_some(), lockfile_watcher.is_some(), 0));
                let lock = LockfileData::read_default().ok();
                reset_session = active_local.as_ref().is_some_and(|local| {
                    lock.as_ref() != Some(local.lockfile())
                }) || (lock.is_none() && current_phase != GamePhase::WaitingForRiot);
            }
            Some(()) = log_fs_rx.recv(), if active_auth.is_none() || !valorant_active => {
                // VALORANT created or updated ShooterGame.log while inactive; wake shortly to detect launch/shard change.
                while log_fs_rx.try_recv().is_ok() {}
                disconnected_polls = 0;
                reconnect_sleep.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(250));
            }
            () = &mut pregame_sleep, if active_pregame_id.is_some() => {
                pregame_sleep.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(1800));
                if let (Some(auth), Some(match_id)) = (&active_auth, &active_pregame_id)
                    && let Some(remote) = get_remote(&mut remote_slot)
                {
                    let (pg_res, local_parties) = tokio::join!(
                        remote.get_pregame_match(auth, match_id),
                        async {
                            match &active_local {
                                Some(l) => fetch_local_party_map(l).await,
                                None => HashMap::new(),
                            }
                        }
                    );
                    if let Ok(pg) = pg_res {
                        if !pg.queue_id.is_empty() {
                            last_queue_id = pg.queue_id.clone();
                        }
                        let snap = build_pregame_snapshot(&pg, &auth.self_puuid, &mmr_cache, &storage, &local_parties);
                        push_event(&events, &waker, RiotEvent::MatchUpdated(snap));
                    } else {
                        active_pregame_id = None;
                    }
                }
            }
            () = &mut reconnect_sleep => {
                if lockfile_watcher.is_none() {
                    lockfile_watcher = start_lockfile_watcher(fs_tx.clone());
                }
                if shooter_log_watcher.is_none() {
                    shooter_log_watcher = start_shooter_log_watcher(log_fs_tx.clone());
                }
                if active_auth.is_none() {
                    disconnected_polls = disconnected_polls.saturating_add(1);
                } else {
                    disconnected_polls = 0;
                }
                reconnect_sleep.as_mut().reset(
                    tokio::time::Instant::now()
                        + next_poll_delay(active_auth.is_some(), lockfile_watcher.is_some(), disconnected_polls),
                );
                if active_local.is_none() && current_phase != GamePhase::WaitingForRiot
                    && LockfileData::read_default().is_err()
                {
                    reset_session = true;
                }
                if let (Some(auth), Some(local)) = (&mut active_auth, &active_local)
                    && let Some(remote) = get_remote(&mut remote_slot)
                {
                    let Some(ent) = verified_session(local, &auth.self_puuid).await else {
                        reset_session = true;
                        continue;
                    };
                    auth.access_token = ent.access_token;
                    auth.entitlements_jwt = ent.token;
                    if !valorant_active
                        && refresh_shooter_log_auth_if_changed(
                            &mut last_shooter_log_fingerprint,
                            auth,
                            &mut seasons,
                        )
                    {
                        last_seasons_retry = None;
                    }
                    if should_retry_seasons(
                        seasons.active_act_id.as_deref(),
                        last_seasons_retry,
                        Instant::now(),
                    ) {
                        last_seasons_retry = Some(Instant::now());
                        if let Ok(meta) = remote.get_seasons(auth).await
                            && merge_seasons(&mut seasons, meta)
                        {
                            last_seasons_retry = None;
                        }
                    }
                    let session = remote.get_session(auth).await;
                    if let Ok(sess) = session {
                        if !valorant_active {
                            valorant_active = true;
                            push_event(&events, &waker, RiotEvent::ValorantSessionChanged { active: true });
                        }
                        match sess.loop_state.as_str() {
                            "PREGAME" => {
                                if current_phase != GamePhase::PreGame || active_pregame_id.is_none() {
                                    if current_phase != GamePhase::PreGame {
                                        dev_capture.record_phase_transition(
                                            current_phase.label(),
                                            GamePhase::PreGame.label(),
                                            Some(&auth.self_puuid),
                                        );
                                        apply_queue_clear_for_transition(
                                            &mut last_queue_id,
                                            &current_phase,
                                            &GamePhase::PreGame,
                                        );
                                    }
                                    current_phase = GamePhase::PreGame;
                                    push_event(&events, &waker, RiotEvent::PhaseChanged {
                                        phase: GamePhase::PreGame,
                                        self_puuid: Some(auth.self_puuid.clone()),
                                        self_riot_id: None,
                                    });
                                    if let Ok(mid) = remote.get_pregame_match_id(auth).await {
                                        active_pregame_id = Some(mid.clone());
                                        let (pg_res, local_parties) = tokio::join!(
                                            remote.get_pregame_match(auth, &mid),
                                            fetch_local_party_map(local),
                                        );
                                        if let Ok(pg) = pg_res {
                                            if !pg.queue_id.is_empty() {
                                                last_queue_id = pg.queue_id.clone();
                                            }
                                            let snap = build_pregame_snapshot(&pg, &auth.self_puuid, &mmr_cache, &storage, &local_parties);
                                            dispatch_live_snapshot(
                                                snap,
                                                local_parties,
                                                &mut session_tasks,
                                                &EnrichContext {
                                                    remote: &remote,
                                                    local,
                                                    storage: &storage,
                                                    auth,
                                                    seasons: &seasons,
                                                    track_renames,
                                                    party_detection_enabled,
                                                    mmr_cache: &mmr_cache,
                                                    rate_limiter: &rate_limiter,
                                                    events: &events,
                                                    waker: &waker,
                                                    applied_dir_gen: &applied_dir_gen,
                                                    dev_capture: &dev_capture,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                            "INGAME" => {
                                active_pregame_id = None;
                                if current_phase != GamePhase::InGame || last_core_match_id.is_none() {
                                    if current_phase != GamePhase::InGame {
                                        dev_capture.record_phase_transition(
                                            current_phase.label(),
                                            GamePhase::InGame.label(),
                                            Some(&auth.self_puuid),
                                        );
                                        apply_queue_clear_for_transition(
                                            &mut last_queue_id,
                                            &current_phase,
                                            &GamePhase::InGame,
                                        );
                                    }
                                    current_phase = GamePhase::InGame;
                                    push_event(&events, &waker, RiotEvent::PhaseChanged {
                                        phase: GamePhase::InGame,
                                        self_puuid: Some(auth.self_puuid.clone()),
                                        self_riot_id: None,
                                    });
                                    if last_queue_id.is_empty()
                                        && let Some(queue_id) =
                                            presence_queue_id(local, &auth.self_puuid).await
                                    {
                                        last_queue_id = queue_id;
                                    }
                                    if let Ok(mid) = remote.get_coregame_match_id(auth).await {
                                        last_core_match_id = Some(mid.clone());
                                        let (cg_res, local_parties) = tokio::join!(
                                            remote.get_coregame_match(auth, &mid),
                                            fetch_local_party_map(local),
                                        );
                                        if let Ok(cg) = cg_res {
                                            if last_queue_id.is_empty()
                                                && coregame_is_ffa(&cg, &last_queue_id)
                                            {
                                                last_queue_id = "deathmatch".to_string();
                                            }
                                            let snap = build_coregame_snapshot(&cg, &auth.self_puuid, &last_queue_id, &mmr_cache, &storage, &local_parties);
                                            dispatch_live_snapshot(
                                                snap,
                                                local_parties,
                                                &mut session_tasks,
                                                &EnrichContext {
                                                    remote: &remote,
                                                    local,
                                                    storage: &storage,
                                                    auth,
                                                    seasons: &seasons,
                                                    track_renames,
                                                    party_detection_enabled,
                                                    mmr_cache: &mmr_cache,
                                                    rate_limiter: &rate_limiter,
                                                    events: &events,
                                                    waker: &waker,
                                                    applied_dir_gen: &applied_dir_gen,
                                                    dev_capture: &dev_capture,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                            _ => {
                                active_pregame_id = None;
                                if current_phase == GamePhase::InGame || last_core_match_id.is_some() {
                                    dev_capture.record_phase_transition(
                                        current_phase.label(),
                                        GamePhase::PostGame.label(),
                                        Some(&auth.self_puuid),
                                    );
                                    apply_queue_clear_for_transition(
                                        &mut last_queue_id,
                                        &current_phase,
                                        &GamePhase::PostGame,
                                    );
                                    current_phase = GamePhase::PostGame;
                                    push_event(&events, &waker, RiotEvent::PhaseChanged {
                                        phase: GamePhase::PostGame,
                                        self_puuid: Some(auth.self_puuid.clone()),
                                        self_riot_id: None,
                                    });
                                    if let Some(last_mid) = last_core_match_id.take() {
                                        spawn_post_match_finalization(
                                            &mut session_tasks,
                                            Arc::clone(&remote),
                                            Arc::clone(&storage),
                                            auth.clone(),
                                            last_mid,
                                            seasons.clone(),
                                            mmr_cache.clone(),
                                            rate_limiter.clone(),
                                            dev_capture.clone(),
                                            Arc::clone(&events),
                                            waker.clone(),
                                        );
                                    }
                                } else {
                                    // Only the session poll may leave PostGame. A delayed stats task
                                    // must never send a new lobby back to the menu.
                                    // In MENUS: inspect local presence to distinguish Menu vs InQueue (MATCHMAKING).
                                    let detected = detect_menu_or_queue_phase(&auth.self_puuid).await;
                                    if current_phase != detected {
                                        dev_capture.record_phase_transition(
                                            current_phase.label(),
                                            detected.label(),
                                            Some(&auth.self_puuid),
                                        );
                                        apply_queue_clear_for_transition(
                                            &mut last_queue_id,
                                            &current_phase,
                                            &detected,
                                        );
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
                    } else if valorant_active && matches!(session, Err(RiotApiError::NotFound)) {
                        // Keep the Riot account connected. Closing VALORANT mid-match still
                        // finalizes over PD while the Riot Client remains open.
                        valorant_active = false;
                        active_pregame_id = None;
                        apply_queue_clear_for_transition(
                            &mut last_queue_id,
                            &current_phase,
                            &GamePhase::Menu,
                        );
                        push_event(&events, &waker, RiotEvent::ValorantSessionChanged { active: false });
                        if current_phase != GamePhase::Menu {
                            dev_capture.record_phase_transition(
                                current_phase.label(),
                                GamePhase::Menu.label(),
                                Some(&auth.self_puuid),
                            );
                            current_phase = GamePhase::Menu;
                            push_event(&events, &waker, RiotEvent::PhaseChanged {
                                phase: GamePhase::Menu,
                                self_puuid: Some(auth.self_puuid.clone()),
                                self_riot_id: None,
                            });
                        }
                        if let Some(last_mid) = last_core_match_id.take() {
                            spawn_post_match_finalization(
                                &mut session_tasks,
                                Arc::clone(&remote),
                                Arc::clone(&storage),
                                auth.clone(),
                                last_mid,
                                seasons.clone(),
                                mmr_cache.clone(),
                                rate_limiter.clone(),
                                dev_capture.clone(),
                                Arc::clone(&events),
                                waker.clone(),
                            );
                        }
                    }
                }
            }
        }
    }
}

fn valid_identity(ent: &local::LocalEntitlements, expected: &str) -> bool {
    !expected.trim().is_empty()
        && ent.subject.eq_ignore_ascii_case(expected)
        && !ent.access_token.is_empty()
        && !ent.token.is_empty()
}

async fn verified_session(
    local: &LocalRiotClient,
    expected: &str,
) -> Option<local::LocalEntitlements> {
    if LockfileData::read_default().ok().as_ref() != Some(local.lockfile()) {
        return None;
    }
    let ent = local.fetch_entitlements().await.ok()?;
    valid_identity(&ent, expected).then_some(ent)
}

enum BootstrapResult {
    RiotClientOnly {
        puuid: String,
        alias: Option<String>,
    },
    Connected {
        auth: Box<RiotSessionAuth>,
        self_riot_id: Option<String>,
        season_meta: Box<SeasonMetadata>,
        initial_phase: GamePhase,
        valorant_active: bool,
        queue_id: Option<String>,
    },
}

fn glz_authoritative_phase(loop_state: &str) -> Option<GamePhase> {
    match loop_state {
        "PREGAME" => Some(GamePhase::PreGame),
        "INGAME" => Some(GamePhase::InGame),
        _ => None,
    }
}

fn resolve_bootstrap_phase(
    glz_loop_state: Option<&str>,
    presence_phase: Option<GamePhase>,
) -> GamePhase {
    if let Some(phase) = glz_loop_state.and_then(glz_authoritative_phase) {
        return phase;
    }
    match presence_phase {
        Some(GamePhase::InQueue {
            queue_id,
            party_size,
        }) => GamePhase::InQueue {
            queue_id,
            party_size,
        },
        _ => GamePhase::Menu,
    }
}

fn self_valorant_presence(
    presences: &[local::LocalPresence],
    self_puuid: &str,
) -> Option<local::ParsedPresence> {
    presences.iter().find_map(|p| {
        (p.puuid.eq_ignore_ascii_case(self_puuid)
            && p.product.eq_ignore_ascii_case("valorant")
            && !is_offline_presence(p))
        .then_some(p.private.as_deref())
        .flatten()
        .and_then(parse_valorant_private_presence)
    })
}

async fn presence_queue_id(local: &LocalRiotClient, self_puuid: &str) -> Option<String> {
    let presences = local.fetch_presences().await.ok()?;
    self_valorant_presence(&presences.presences, self_puuid)?
        .queue_id
        .filter(|queue_id| !queue_id.trim().is_empty())
}

fn apply_queue_clear_for_transition(last_queue_id: &mut String, from: &GamePhase, to: &GamePhase) {
    let exits_live_match = matches!(from, GamePhase::PreGame | GamePhase::InGame)
        && matches!(
            to,
            GamePhase::PostGame | GamePhase::Menu | GamePhase::InQueue { .. }
        );
    if exits_live_match {
        last_queue_id.clear();
    }
}

const SEASONS_RETRY_INTERVAL: Duration = Duration::from_secs(30);

fn merge_seasons(current: &mut SeasonMetadata, candidate: SeasonMetadata) -> bool {
    if candidate.active_act_id.is_some() {
        *current = candidate;
        true
    } else {
        false
    }
}

fn should_retry_seasons(
    active_act_id: Option<&str>,
    last_attempt: Option<Instant>,
    now: Instant,
) -> bool {
    active_act_id.is_none()
        && last_attempt.is_none_or(|at| now.saturating_duration_since(at) >= SEASONS_RETRY_INTERVAL)
}

fn clean_log_field(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn apply_shooter_log_info(
    info: &ShooterLogInfo,
    auth: &mut RiotSessionAuth,
    seasons: &mut SeasonMetadata,
) -> bool {
    let mut changed = false;
    if let Some(region) = clean_log_field(info.region.as_deref())
        && !region.eq_ignore_ascii_case(&auth.region)
    {
        auth.region = region.to_string();
        changed = true;
    }
    if let Some(shard) = clean_log_field(info.shard.as_deref())
        && !shard.eq_ignore_ascii_case(&auth.shard)
    {
        auth.shard = shard.to_string();
        changed = true;
    }
    if let Some(version) = clean_log_field(info.client_version.as_deref())
        && version != auth.client_version
    {
        auth.client_version = version.to_string();
        changed = true;
    }
    if changed {
        seasons.active_act_id = None;
    }
    changed
}

fn shooter_log_fingerprint() -> Option<(u64, u128)> {
    let meta = std::fs::metadata(ShooterLogInfo::default_path()).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Some((meta.len(), modified))
}

fn refresh_shooter_log_auth_if_changed(
    last_fingerprint: &mut Option<(u64, u128)>,
    auth: &mut RiotSessionAuth,
    seasons: &mut SeasonMetadata,
) -> bool {
    let current = shooter_log_fingerprint();
    if current.is_none() {
        *last_fingerprint = None;
        return false;
    }
    if current == *last_fingerprint {
        return false;
    }
    let Ok(info) = ShooterLogInfo::read_default() else {
        return false;
    };
    *last_fingerprint = current;
    apply_shooter_log_info(&info, auth, seasons)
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

    if !valid_identity(&ent, &ent.subject) {
        return Err("No active Riot account".into());
    }
    let alias = local.fetch_active_alias().await.ok().and_then(|a| {
        if a.game_name.is_empty() {
            None
        } else {
            Some(format!("{}#{}", a.game_name, a.tag_line))
        }
    });

    let log_info = ShooterLogInfo::read_default().unwrap_or_default();
    let Some(shard) = log_info.shard else {
        return Ok(BootstrapResult::RiotClientOnly {
            puuid: ent.subject,
            alias,
        });
    };
    let region = log_info.region.unwrap_or_else(|| shard.clone());
    let client_version = log_info
        .client_version
        .or_else(|| {
            (!catalog.riot_client_version.is_empty()).then(|| catalog.riot_client_version.clone())
        })
        .ok_or_else(|| "missing client version".to_string())?;

    let auth = RiotSessionAuth {
        access_token: ent.access_token,
        entitlements_jwt: ent.token,
        client_version,
        client_platform: RiotSessionAuth::default_client_platform_b64(),
        region,
        shard,
        self_puuid: ent.subject,
        base_url_override: None,
    };

    let (season_res, session_res, presences_res) = tokio::join!(
        remote.get_seasons(&auth),
        remote.get_session(&auth),
        local.fetch_presences(),
    );
    let season_meta = season_res.unwrap_or_default();

    // GLZ owns live Pregame/Ingame state; local presence only distinguishes Menu vs InQueue.
    let self_presence = presences_res
        .ok()
        .and_then(|presences| self_valorant_presence(&presences.presences, &auth.self_puuid));
    let presence_phase = self_presence.as_ref().map(phase_from_parsed_presence);
    let presence_queue_id = self_presence
        .as_ref()
        .and_then(|parsed| parsed.queue_id.clone())
        .filter(|queue_id| !queue_id.trim().is_empty());
    let glz_loop_state = session_res
        .as_ref()
        .ok()
        .map(|sess| sess.loop_state.as_str());
    let initial_phase = resolve_bootstrap_phase(glz_loop_state, presence_phase);
    let valorant_active = session_res.is_ok() || self_presence.is_some();

    Ok(BootstrapResult::Connected {
        auth: Box::new(auth),
        self_riot_id: alias,
        season_meta: Box::new(season_meta),
        initial_phase,
        valorant_active,
        queue_id: presence_queue_id,
    })
}

#[derive(Default)]
struct SessionReadTasks {
    inspection: Option<tokio::task::AbortHandle>,
    whisper: Option<tokio::task::AbortHandle>,
    friends: Option<tokio::task::AbortHandle>,
    friend_requests: Option<tokio::task::AbortHandle>,
    blocklist: Option<tokio::task::AbortHandle>,
    shop: Option<tokio::task::AbortHandle>,
    party: Option<tokio::task::AbortHandle>,
    penalties: Option<tokio::task::AbortHandle>,
}

impl SessionReadTasks {
    fn clear(&mut self) {
        *self = Self::default();
    }
}

struct EnrichContext<'a> {
    local: &'a LocalRiotClient,
    remote: &'a Arc<RemoteRiotClient>,
    storage: &'a Arc<Mutex<Storage>>,
    auth: &'a RiotSessionAuth,
    seasons: &'a SeasonMetadata,
    track_renames: bool,
    party_detection_enabled: bool,
    mmr_cache: &'a MmrTtlCache,
    rate_limiter: &'a SharedRateLimiter,
    events: &'a Arc<Mutex<Vec<RiotEvent>>>,
    waker: &'a rune::Waker,
    applied_dir_gen: &'a Arc<AtomicU64>,
    dev_capture: &'a DevCaptureSink,
}

fn dispatch_live_snapshot(
    snap: LiveMatchSnapshot,
    local_parties: HashMap<String, String>,
    session_tasks: &mut tokio::task::JoinSet<()>,
    ctx: &EnrichContext<'_>,
) {
    let match_id = snap.match_id.clone();
    let roster = snap
        .players
        .iter()
        .map(|p| (p.puuid.clone(), p.incognito))
        .collect();
    let team_roster: Vec<(String, TeamSide)> = snap
        .players
        .iter()
        .map(|p| (p.puuid.clone(), p.team))
        .collect();
    let is_ffa = snap.is_ffa;
    push_event(ctx.events, ctx.waker, RiotEvent::MatchUpdated(snap));
    enrich_players(
        ctx.local.clone(),
        session_tasks,
        Arc::clone(ctx.remote),
        Arc::clone(ctx.storage),
        ctx.auth.clone(),
        ctx.seasons.clone(),
        match_id,
        roster,
        team_roster,
        local_parties,
        is_ffa,
        ctx.track_renames,
        ctx.party_detection_enabled,
        ctx.mmr_cache.clone(),
        ctx.rate_limiter.clone(),
        Arc::clone(ctx.events),
        ctx.waker.clone(),
        Arc::clone(ctx.applied_dir_gen),
        ctx.dev_capture.clone(),
    );
}

fn spawn_party_mutation<F, Fut>(
    session_tasks: &mut tokio::task::JoinSet<()>,
    remote: Arc<RemoteRiotClient>,
    auth: RiotSessionAuth,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
    err_prefix: &'static str,
    op: F,
) where
    F: FnOnce(Arc<RemoteRiotClient>, RiotSessionAuth) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<crate::models::PartyState, RiotApiError>> + Send,
{
    session_tasks.spawn(async move {
        match op(Arc::clone(&remote), auth.clone()).await {
            Ok(mut party) => {
                resolve_party_member_names(&remote, &auth, &mut party).await;
                push_event(
                    &events,
                    &waker,
                    RiotEvent::PartyLoaded {
                        puuid: auth.self_puuid,
                        party: Some(party),
                    },
                );
            }
            Err(e) => push_event(
                &events,
                &waker,
                RiotEvent::PartyFailed {
                    error: format!("{err_prefix} ({e})"),
                },
            ),
        }
    });
}

async fn run_pd_with_retry_result<T, F, Fut>(
    rate_limiter: &SharedRateLimiter,
    events: &Arc<Mutex<Vec<RiotEvent>>>,
    waker: &rune::Waker,
    check_initial_cooldown: bool,
    mut op: F,
) -> Result<T, RiotApiError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, RiotApiError>>,
{
    let mut attempt = 0_u32;
    loop {
        if check_initial_cooldown && let Some(wait) = rate_limiter.remaining_secs() {
            push_event(events, waker, RiotEvent::RateLimitNotice(Some(wait)));
            rate_limiter.wait_until_clear().await;
            push_event(events, waker, RiotEvent::RateLimitNotice(None));
        }
        rate_limiter.pace_request(PD_MIN_REQUEST_GAP_MS).await;
        match op().await {
            Ok(val) => return Ok(val),
            Err(RiotApiError::RateLimited(secs)) if attempt < 2 => {
                attempt += 1;
                let wait = rate_limiter.record_429(secs);
                push_event(events, waker, RiotEvent::RateLimitNotice(Some(wait)));
                rate_limiter.wait_until_clear().await;
                push_event(events, waker, RiotEvent::RateLimitNotice(None));
            }
            Err(RiotApiError::RateLimited(secs)) => {
                rate_limiter.record_429(secs);
                return Err(RiotApiError::RateLimited(secs));
            }
            Err(err) => return Err(err),
        }
    }
}

async fn run_pd_with_retry<T, F, Fut>(
    rate_limiter: &SharedRateLimiter,
    events: &Arc<Mutex<Vec<RiotEvent>>>,
    waker: &rune::Waker,
    check_initial_cooldown: bool,
    op: F,
) -> Option<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, RiotApiError>>,
{
    run_pd_with_retry_result(rate_limiter, events, waker, check_initial_cooldown, op)
        .await
        .ok()
}

async fn run_local_ws_listener(
    lockfile: LockfileData,
    auth: RiotSessionAuth,
    storage: Arc<Mutex<Storage>>,
    dev_capture: DevCaptureSink,
    phase_wake: Arc<tokio::sync::Notify>,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
) {
    let mut backoff = Duration::from_secs(2);
    let mut connected_once = false;
    let mut last_phase: Option<GamePhase> = None;

    loop {
        if LockfileData::read_default().ok().as_ref() != Some(&lockfile) {
            return;
        }
        let Ok(mut ws) = connect_local_ws(&lockfile).await else {
            if dev_sync_logging_enabled() {
                debug!(
                    target: "orb::riot",
                    retry_secs = backoff.as_secs(),
                    "sync: local ws connect failed; retrying"
                );
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(10));
            continue;
        };

        let mut subscribed = true;
        for topic in LOCAL_WS_TOPICS {
            let frame = format!("[5, \"{topic}\"]");
            if ws.send(Message::Text(frame.into())).await.is_err() {
                dev_capture.record_disconnect(CaptureDisconnectReason::WebsocketClosed);
                subscribed = false;
                break;
            }
        }
        if !subscribed {
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(10));
            continue;
        }

        backoff = Duration::from_secs(2);
        if connected_once {
            if dev_sync_logging_enabled() {
                debug!(
                    target: "orb::riot",
                    "sync: local ws reconnected; emitting SocialChanged"
                );
            }
            push_event(&events, &waker, RiotEvent::SocialChanged);
        } else if dev_sync_logging_enabled() {
            debug!(
                target: "orb::riot",
                topics = LOCAL_WS_TOPICS.len(),
                "sync: local ws subscribed"
            );
        }
        connected_once = true;

        while let Some(Ok(msg)) = ws.next().await {
            let Message::Text(text) = msg else { continue };
            let Ok(arr) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            if arr.get(0).and_then(|v| v.as_u64()) != Some(8) {
                continue;
            }
            let Some(topic) = arr.get(1).and_then(|v| v.as_str()) else {
                continue;
            };
            if let Some(payload) = arr.get(2)
                && let Some(reason) = classify_ws_social_change(topic, payload, &auth.self_puuid)
            {
                if dev_sync_logging_enabled() {
                    debug!(
                        target: "orb::riot",
                        topic,
                        reason,
                        "sync: emitting SocialChanged"
                    );
                }
                push_event(&events, &waker, RiotEvent::SocialChanged);
            }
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
                    let product = p
                        .get("product")
                        .and_then(|x| x.as_str())
                        .unwrap_or_default();
                    let state = p.get("state").and_then(|x| x.as_str()).unwrap_or_default();
                    if !product.eq_ignore_ascii_case("valorant") || is_offline_presence_state(state)
                    {
                        continue;
                    }
                    if let Some(priv_b64) = p.get("private").and_then(|x| x.as_str())
                        && let Some(parsed) = parse_valorant_private_presence(priv_b64)
                        && record_ws_presence_phase(&mut last_phase, &parsed)
                    {
                        // GLZ polling owns PhaseChanged; the WS only wakes the poll loop early.
                        phase_wake.notify_one();
                    }
                }
            }
            if topic == "OnJsonApiEvent_chat_v6_messages"
                && let Some(raw_msgs) = arr.pointer("/2/data/messages")
                && let Ok(msgs) =
                    serde_json::from_value::<Vec<local::LocalChatMessage>>(raw_msgs.clone())
            {
                let archived = archive_local_chat_messages(&storage, &msgs, &auth.self_puuid, None);
                if archived > 0 {
                    push_event(&events, &waker, RiotEvent::ChatMessagesArchived);
                }
                let whisper_only: Vec<local::LocalChatMessage> = msgs
                    .into_iter()
                    .filter(|m| {
                        classify_chat_channel(&m.cid, &m.msg_type)
                            == crate::models::ChatChannel::Whisper
                    })
                    .collect();
                for mapped in map_whisper_messages(whisper_only, &auth.self_puuid) {
                    push_event(&events, &waker, RiotEvent::WhisperMessageReceived(mapped));
                }
            }
        }

        dev_capture.record_disconnect(CaptureDisconnectReason::WebsocketClosed);
        if dev_sync_logging_enabled() {
            debug!(
                target: "orb::riot",
                retry_secs = backoff.as_secs(),
                "sync: local ws disconnected; scheduling reconnect"
            );
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(10));
    }
}

fn record_ws_presence_phase(
    last_phase: &mut Option<GamePhase>,
    parsed: &local::ParsedPresence,
) -> bool {
    let phase = phase_from_parsed_presence(parsed);
    if last_phase.as_ref() == Some(&phase) {
        return false;
    }
    *last_phase = Some(phase);
    true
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
                && p.product.eq_ignore_ascii_case("valorant")
                && !is_offline_presence(&p)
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
    mmr_cache: &MmrTtlCache,
    storage: &Arc<Mutex<Storage>>,
    local_parties: &HashMap<String, String>,
) -> LiveMatchSnapshot {
    let records = pg
        .ally_team
        .as_ref()
        .and_then(|ally| {
            let puuids: Vec<&str> = ally.players.iter().map(|p| p.subject.as_str()).collect();
            storage
                .lock()
                .ok()
                .and_then(|s| s.get_player_records_batch(&puuids).ok())
        })
        .unwrap_or_default();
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
            let (cur, pk, is_fresh) = mmr_cache
                .get_with_freshness(&p.subject, MMR_CACHE_TTL)
                .unwrap_or((None, None, false));
            let rec = records.get(&p.subject.to_ascii_lowercase()).cloned();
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
                mmr_loading: !is_fresh,
                record: rec,
                party_id: local_parties.get(&p.subject.to_ascii_lowercase()).cloned(),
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

fn coregame_is_ffa(cg: &api::CoreGameMatchResponse, queue_id: &str) -> bool {
    // Detect FFA Deathmatch: queue/mode is deathmatch, OR TeamID != Blue/Red, OR all >5 players share one team.
    let active_team_ids: Vec<&str> = cg
        .players
        .iter()
        .filter(|p| !p.is_coach && p.is_associated)
        .map(|p| p.team_id.as_str())
        .collect();
    let all_same_team = active_team_ids.len() > 5
        && active_team_ids.first().is_some_and(|first| {
            active_team_ids
                .iter()
                .all(|t| t.eq_ignore_ascii_case(first))
        });
    queue_id.eq_ignore_ascii_case("deathmatch")
        || cg.mode_id.to_ascii_lowercase().contains("deathmatch")
        || all_same_team
        || (!active_team_ids.is_empty()
            && active_team_ids
                .iter()
                .all(|t| !t.eq_ignore_ascii_case("Blue") && !t.eq_ignore_ascii_case("Red")))
}

fn build_coregame_snapshot(
    cg: &api::CoreGameMatchResponse,
    self_puuid: &str,
    queue_id: &str,
    mmr_cache: &MmrTtlCache,
    storage: &Arc<Mutex<Storage>>,
    local_parties: &HashMap<String, String>,
) -> LiveMatchSnapshot {
    let puuids: Vec<&str> = cg.players.iter().map(|p| p.subject.as_str()).collect();
    let records = storage
        .lock()
        .ok()
        .and_then(|s| s.get_player_records_batch(&puuids).ok())
        .unwrap_or_default();
    let is_custom = cg.provisioning_flow.eq_ignore_ascii_case("CustomGame");
    let is_ffa = coregame_is_ffa(cg, queue_id);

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
            let (cur, pk, is_fresh) = mmr_cache
                .get_with_freshness(&p.subject, MMR_CACHE_TTL)
                .unwrap_or((None, None, false));
            let rec = records.get(&p.subject.to_ascii_lowercase()).cloned();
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
                mmr_loading: !is_fresh,
                record: rec,
                party_id: local_parties.get(&p.subject.to_ascii_lowercase()).cloned(),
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

fn is_offline_presence_state(state: &str) -> bool {
    let trimmed = state.trim();
    trimmed.eq_ignore_ascii_case("offline") || trimmed.eq_ignore_ascii_case("mobile")
}

fn is_offline_presence(pr: &local::LocalPresence) -> bool {
    is_offline_presence_state(&pr.state) || pr.product.trim().eq_ignore_ascii_case("riot_mobile")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ProductKind {
    Valorant,
    KnownGame,
    UnknownProduct,
    RiotClient,
    Empty,
}

fn classify_other_product(product: &str) -> (ProductKind, &'static str) {
    match product.trim().to_ascii_lowercase().as_str() {
        "valorant" => (ProductKind::Valorant, "VALORANT"),
        "league_of_legends" | "lol" => (ProductKind::KnownGame, "League of Legends"),
        "tft" | "teamfight_tactics" => (ProductKind::KnownGame, "Teamfight Tactics"),
        "bacon" | "lor" | "legends_of_runeterra" => {
            (ProductKind::KnownGame, "Legends of Runeterra")
        }
        "wildrift" | "wild_rift" => (ProductKind::KnownGame, "Wild Rift"),
        "lion" | "2xko" => (ProductKind::KnownGame, "2XKO"),
        "keystone" | "riot_client" | "riot-client" | "riotclient" => {
            (ProductKind::RiotClient, "Riot Client")
        }
        "" => (ProductKind::Empty, "Online"),
        _ => (ProductKind::UnknownProduct, "Online"),
    }
}

struct ClassifiedPresence {
    status: FriendStatus,
    activity_detail: String,
    party_info: Option<(u32, u32)>,
    product: ProductKind,
    has_private: bool,
}

impl ClassifiedPresence {
    // Break ties on the displayed values so the result is independent of wire order.
    fn priority(&self) -> (u8, ProductKind, bool, bool, &str, Option<(u32, u32)>) {
        let activity = match self.status {
            FriendStatus::InGame => 0,
            FriendStatus::AgentSelect => 1,
            FriendStatus::InMenus | FriendStatus::OtherGame => 2,
            FriendStatus::Away => 3,
            FriendStatus::Offline => 4,
        };
        (
            activity,
            self.product,
            !self.has_private,
            self.party_info.is_none(),
            &self.activity_detail,
            self.party_info,
        )
    }
}

fn classify_friend_presence(
    pr: &local::LocalPresence,
    catalog: &StaticCatalog,
) -> Option<ClassifiedPresence> {
    if is_offline_presence(pr) {
        return None;
    }

    let is_away = pr.state.trim().eq_ignore_ascii_case("away");
    let (product_kind, product_label) = classify_other_product(&pr.product);
    let mut has_private = false;

    let (status, activity_detail, party_info) = if product_kind == ProductKind::Valorant {
        if let Some(parsed) = pr
            .private
            .as_deref()
            .and_then(parse_valorant_private_presence)
        {
            has_private = true;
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
                Some("PREGAME") => (FriendStatus::AgentSelect, "Agent Select".to_string(), party),
                _ if is_away || parsed.is_idle => (FriendStatus::Away, "Away".to_string(), party),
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
        } else if is_away {
            (FriendStatus::Away, "Away".to_string(), None)
        } else {
            (FriendStatus::InMenus, "In Menus".to_string(), None)
        }
    } else if is_away {
        (FriendStatus::Away, "Away".to_string(), None)
    } else {
        (FriendStatus::OtherGame, product_label.to_string(), None)
    };

    Some(ClassifiedPresence {
        status,
        activity_detail,
        party_info,
        product: product_kind,
        has_private,
    })
}

fn build_friend_entries(
    friends: Vec<local::LocalFriend>,
    presences: Vec<local::LocalPresence>,
    catalog: &StaticCatalog,
) -> Vec<FriendEntry> {
    let mut presence_map: HashMap<String, ClassifiedPresence> = HashMap::new();
    for pr in presences {
        let Some(candidate) = classify_friend_presence(&pr, catalog) else {
            continue;
        };
        if pr.puuid.is_empty() {
            continue;
        }
        let key = pr.puuid.to_ascii_lowercase();
        match presence_map.get_mut(&key) {
            Some(existing) if candidate.priority() < existing.priority() => *existing = candidate,
            Some(_) => {}
            None => {
                presence_map.insert(key, candidate);
            }
        }
    }

    let mut list: Vec<FriendEntry> = friends
        .into_iter()
        .map(|f| {
            let key = f.puuid.to_ascii_lowercase();
            let (status, activity_detail, party_info) = if let Some(pr) = presence_map.get(&key) {
                (pr.status, pr.activity_detail.clone(), pr.party_info)
            } else {
                (FriendStatus::Offline, "Offline".to_string(), None)
            };

            FriendEntry {
                puuid: f.puuid,
                pid: f.pid,
                game_name: f.game_name,
                tag_line: f.game_tag,
                status,
                activity_detail,
                party_info,
            }
        })
        .collect();

    list.sort_by(|a, b| {
        a.status.cmp(&b.status).then_with(|| {
            a.game_name
                .to_ascii_lowercase()
                .cmp(&b.game_name.to_ascii_lowercase())
        })
    });
    list
}

async fn load_friends_with_presences(
    local: &LocalRiotClient,
    catalog: &StaticCatalog,
) -> Result<Vec<FriendEntry>, local::LocalError> {
    let (friends_res, presences_res) = tokio::join!(local.fetch_friends(), local.fetch_presences());
    let friends = friends_res?;
    if friends.friends.is_empty() {
        presences_res?;
        return Ok(Vec::new());
    }
    let presences = presences_res.map(|p| p.presences).unwrap_or_default();
    Ok(build_friend_entries(friends.friends, presences, catalog))
}

fn map_whisper_messages(
    msgs: Vec<local::LocalChatMessage>,
    self_puuid: &str,
) -> Vec<WhisperMessage> {
    let mut out: Vec<WhisperMessage> = msgs
        .into_iter()
        .filter(|m| !m.body.is_empty())
        .map(|m| {
            let sender_name = if m.game_tag.is_empty() {
                m.game_name.clone()
            } else {
                format!("{}#{}", m.game_name, m.game_tag)
            };
            let is_self = !self_puuid.is_empty() && m.puuid.eq_ignore_ascii_case(self_puuid);
            let time_ms = m.timestamp_ms();
            WhisperMessage {
                id: m.id,
                cid: m.cid,
                sender_puuid: m.puuid,
                sender_name,
                body: m.body,
                time_ms,
                is_self,
            }
        })
        .collect();
    out.sort_by_key(|m| m.time_ms);
    out
}

fn dedupe_puuids(puuids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::with_capacity(puuids.len());
    let mut unique = Vec::with_capacity(puuids.len());
    for puuid in puuids {
        let trimmed = puuid.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_ascii_lowercase()) {
            unique.push(trimmed.to_string());
        }
    }
    unique
}

fn record_name_service_diagnostics(
    source: &'static str,
    requested_puuids: &[String],
    privacy: &HashMap<String, Option<bool>>,
    result: &Result<Vec<api::NameServiceEntry>, RiotApiError>,
    dev_capture: &DevCaptureSink,
) -> api::NameServiceBatchReport {
    match result {
        Ok(_) => dev_capture.record_http_outcome(CaptureEndpoint::PdNameService, 200, None),
        Err(RiotApiError::RateLimited(secs)) => {
            dev_capture.record_http_outcome(CaptureEndpoint::PdNameService, 429, Some(*secs));
        }
        Err(RiotApiError::NotFound) => {
            dev_capture.record_http_outcome(CaptureEndpoint::PdNameService, 404, None);
        }
        Err(RiotApiError::Unauthorized) => {
            dev_capture.record_http_outcome(CaptureEndpoint::PdNameService, 401, None);
        }
        Err(RiotApiError::Status(code)) => {
            dev_capture.record_http_outcome(CaptureEndpoint::PdNameService, *code, None);
        }
        Err(_) => {}
    }

    let report = api::summarize_name_service_outcome(requested_puuids, privacy, result);
    if report.failed > 0 || report.blank > 0 || report.missing > 0 {
        warn!(
            target: "orb::riot",
            source,
            requested = report.requested,
            returned = report.returned,
            resolved = report.resolved,
            blank = report.blank,
            missing = report.missing,
            failed = report.failed,
            incognito_requested = report.incognito_requested,
            incognito_resolved = report.incognito_resolved,
            incognito_blank = report.incognito_blank,
            incognito_missing = report.incognito_missing,
            status_code = report.status_code,
            failure_category = report.failure_category,
            "name_service batch incomplete"
        );
    } else if report.requested > 0 {
        info!(
            target: "orb::riot",
            source,
            requested = report.requested,
            returned = report.returned,
            resolved = report.resolved,
            blank = report.blank,
            missing = report.missing,
            failed = report.failed,
            incognito_requested = report.incognito_requested,
            incognito_resolved = report.incognito_resolved,
            status_code = report.status_code,
            "name_service batch resolved"
        );
    }
    report
}

fn missing_names(
    ids: &[String],
    live: Option<&HashMap<String, Option<bool>>>,
    entries: &[api::NameServiceEntry],
) -> Vec<String> {
    ids.iter()
        .filter(|id| {
            if let Some(flags) = live
                && flags.get(&id.to_ascii_lowercase()) != Some(&Some(false))
            {
                return false;
            }
            !entries
                .iter()
                .any(|e| e.subject.eq_ignore_ascii_case(id) && e.resolved_name_parts().is_some())
        })
        .take(20)
        .cloned()
        .collect()
}

async fn supplement_names(
    local: &LocalRiotClient,
    ids: &[String],
    live: Option<&HashMap<String, Option<bool>>>,
    entries: &mut Vec<api::NameServiceEntry>,
) {
    let missing = missing_names(ids, live, entries);
    if missing.is_empty() {
        return;
    }
    let result = local.lookup_namesets(&missing).await;
    if dev_sync_logging_enabled() {
        tracing::info!(
            live = live.is_some(),
            requested = missing.len(),
            resolved = result.as_ref().map_or(0, Vec::len),
            failed = result.is_err(),
            "local namesets fallback"
        );
    }
    if let Ok(found) = result {
        entries.retain(|e| {
            !found
                .iter()
                .any(|n| n.subject.eq_ignore_ascii_case(&e.subject))
        });
        entries.extend(found);
    }
}

#[test]
fn fallback_skips_known_names_and_requires_explicit_live_visibility() {
    let ids = ["A", "B", "C", "D"].map(String::from);
    let flags = HashMap::from([
        ("a".into(), Some(false)),
        ("b".into(), Some(true)),
        ("c".into(), Some(false)),
    ]);
    let entries = [api::NameServiceEntry {
        subject: "a".into(),
        game_name: "Nova".into(),
        tag_line: "EU".into(),
        display_name: String::new(),
    }];
    assert_eq!(missing_names(&ids, Some(&flags), &entries), ["C"]);
    assert_eq!(missing_names(&ids, None, &entries), ["B", "C", "D"]);
}

fn save_names(
    db: &mut Storage,
    entries: &[api::NameServiceEntry],
    privacy: &HashMap<String, Option<bool>>,
    track_renames: bool,
) -> Vec<PlayerRecord> {
    let now = Utc::now().timestamp();
    let mut batch = Vec::with_capacity(entries.len());
    for e in entries {
        let subject = e.subject.trim();
        let (game_name, tag_line) = e.resolved_name_parts().unwrap_or(("", ""));
        let flag = privacy
            .get(&subject.to_ascii_lowercase())
            .copied()
            .flatten();
        if subject.is_empty() || (game_name.is_empty() && flag.is_none()) {
            continue;
        }
        // A historical name lookup contains no information about the player's privacy.
        batch.push(PlayerObservation {
            puuid: subject,
            game_name,
            tag_line,
            incognito: flag,
            seen_at: now,
        });
    }
    if db.observe_players(&batch, track_renames).is_err() {
        warn!("Could not save player name batch");
        return Vec::new();
    }
    let puuids: Vec<&str> = batch.iter().map(|p| p.puuid).collect();
    let records = db.get_player_records_batch(&puuids).unwrap_or_default();
    batch
        .iter()
        .filter_map(|p| records.get(&p.puuid.to_ascii_lowercase()).cloned())
        .collect()
}

#[test]
fn name_refresh_preserves_privacy_until_next_roster_observation() {
    let mut db = Storage::open_in_memory().unwrap();
    let mut entries = [api::NameServiceEntry {
        subject: "Player-A".into(),
        display_name: "Old#EU".into(),
        game_name: String::new(),
        tag_line: String::new(),
    }];
    let mut flags = HashMap::from([("player-a".into(), Some(true))]);
    assert!(save_names(&mut db, &entries, &flags, true)[0].last_incognito);
    entries[0].display_name = "New#EU".into();
    let result = save_names(&mut db, &entries, &HashMap::new(), true);
    assert!(result[0].last_incognito);
    assert_eq!(result[0].riot_id(), "New#EU");
    assert_eq!(result[0].previous_aliases.len(), 1);
    flags.insert("player-a".into(), Some(false));
    assert!(!save_names(&mut db, &entries, &flags, true)[0].last_incognito);
}

#[allow(clippy::too_many_arguments)]
fn enrich_players(
    local: LocalRiotClient,
    session_tasks: &mut tokio::task::JoinSet<()>,
    remote: Arc<RemoteRiotClient>,
    storage: Arc<Mutex<Storage>>,
    auth: RiotSessionAuth,
    seasons: SeasonMetadata,
    match_id: String,
    roster: Vec<(String, Option<bool>)>,
    team_roster: Vec<(String, TeamSide)>,
    local_parties: HashMap<String, String>,
    is_ffa: bool,
    track_renames: bool,
    party_detection_enabled: bool,
    mmr_cache: MmrTtlCache,
    rate_limiter: SharedRateLimiter,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
    applied_dir_gen: Arc<AtomicU64>,
    dev_capture: DevCaptureSink,
) {
    session_tasks.spawn(async move {
        // Deduplicate PUUIDs case-insensitively while preserving roster order.
        let mut privacy = HashMap::with_capacity(roster.len());
        let mut unique_puuids = Vec::with_capacity(roster.len());
        for (puuid, flag) in roster {
            let trimmed = puuid.trim();
            if trimmed.is_empty() {
                continue;
            }
            let key = trimmed.to_ascii_lowercase();
            if !privacy.contains_key(&key) {
                unique_puuids.push(trimmed.to_string());
            }
            privacy
                .entry(key)
                .and_modify(|v: &mut Option<bool>| *v = (*v).max(flag))
                .or_insert(flag);
        }

        // Overlap name-service batch resolution and concurrent MMR fetching on the shared HTTP/2 pool.
        let names_fut = {
            let remote = Arc::clone(&remote);
            let storage = Arc::clone(&storage);
            let auth = auth.clone();
            let puuids = unique_puuids.clone();
            let rate_limiter = rate_limiter.clone();
            let events = Arc::clone(&events);
            let waker = waker.clone();
            let applied_dir_gen = Arc::clone(&applied_dir_gen);
            let dev_capture = dev_capture.clone();
            async move {
                if puuids.is_empty() {
                    return;
                }
                let result =
                    run_pd_with_retry_result(&rate_limiter, &events, &waker, false, || {
                        remote.batch_name_service(&auth, &puuids)
                    })
                    .await;
                record_name_service_diagnostics(
                    "live_roster",
                    &puuids,
                    &privacy,
                    &result,
                    &dev_capture,
                );
                if let Ok(mut entries) = result {
                    supplement_names(&local, &puuids, Some(&privacy), &mut entries).await;
                    let (resolved_records, dirs_ev) = storage
                        .lock()
                        .map(|mut db| {
                            let resolved = save_names(&mut db, &entries, &privacy, track_renames);
                            let dirs_ev = load_directories_event(
                                &db,
                                applied_dir_gen.load(Ordering::Acquire),
                            );
                            (resolved, Some(dirs_ev))
                        })
                        .unwrap_or((Vec::new(), None));
                    if !resolved_records.is_empty() {
                        push_event(&events, &waker, RiotEvent::NamesResolved(resolved_records));
                    }
                    if let Some(ev) = dirs_ev {
                        push_event(&events, &waker, ev);
                    }
                }
            }
        };

        let mmr_fut = {
            let match_id = match_id.clone();
            let remote = Arc::clone(&remote);
            let auth = auth.clone();
            let seasons = seasons.clone();
            let mmr_cache = mmr_cache.clone();
            let rate_limiter = rate_limiter.clone();
            let events = Arc::clone(&events);
            let waker = waker.clone();
            async move {
                // Partition into fresh 60s TTL cache hits vs network misses.
                let mut to_fetch = Vec::with_capacity(unique_puuids.len());
                for puuid in unique_puuids {
                    if let Some((current, peak)) = mmr_cache.get_fresh(&puuid, MMR_CACHE_TTL) {
                        push_event(
                            &events,
                            &waker,
                            RiotEvent::PlayerRankLoaded {
                                match_id: match_id.clone(),
                                puuid,
                                current,
                                peak,
                            },
                        );
                    } else {
                        to_fetch.push(puuid);
                    }
                }

                // Fetch remaining PUUIDs concurrently (up to 2 in flight over HTTP/2) with shared 429 cooldown.
                let mut fetches = stream::iter(to_fetch)
                    .map(|puuid| {
                        let match_id = match_id.clone();
                        let remote = Arc::clone(&remote);
                        let auth = auth.clone();
                        let seasons = seasons.clone();
                        let mmr_cache = mmr_cache.clone();
                        let rate_limiter = rate_limiter.clone();
                        let events = Arc::clone(&events);
                        let waker = waker.clone();
                        async move {
                            let (current, peak) = match run_pd_with_retry(
                                &rate_limiter,
                                &events,
                                &waker,
                                true,
                                || remote.get_player_ranks(&auth, &puuid, &seasons),
                            )
                            .await
                            {
                                Some(ranks) => {
                                    mmr_cache.insert(
                                        &puuid,
                                        ranks.current.clone(),
                                        ranks.peak.clone(),
                                    );
                                    (ranks.current, ranks.peak)
                                }
                                None => (None, None),
                            };
                            push_event(
                                &events,
                                &waker,
                                RiotEvent::PlayerRankLoaded {
                                    match_id,
                                    puuid,
                                    current,
                                    peak,
                                },
                            );
                        }
                    })
                    .buffer_unordered(HTTP2_CONCURRENCY_LIMIT);

                while fetches.next().await.is_some() {}
            }
        };

        // Overlap name-service batch resolution and concurrent MMR fetching on the shared HTTP/2
        // pool: `names_fut` is polled first so the single batch PUT claims the first pacing slot,
        // while MMR requests start immediately behind it without waiting for local fallback/DB I/O.
        tokio::join!(names_fut, mmr_fut);

        // Lightweight 1-last-match party heuristic for non-FFA matches (runs after MMR so
        // ranks always appear first, paced via the shared rate limiter + match_cache).
        if party_detection_enabled && !is_ffa && team_roster.len() >= 2 {
            let inferred = infer_live_parties(
                &remote,
                &storage,
                &auth,
                &team_roster,
                &local_parties,
                &rate_limiter,
            )
            .await;
            if !inferred.is_empty() {
                push_event(
                    &events,
                    &waker,
                    RiotEvent::PartiesUpdated {
                        match_id,
                        parties: inferred,
                    },
                );
            }
        }
    });
}

async fn fetch_local_party_map(local: &LocalRiotClient) -> HashMap<String, String> {
    let Ok(resp) = local.fetch_presences().await else {
        return HashMap::new();
    };
    let mut map = HashMap::new();
    for pr in resp.presences {
        if pr.product.eq_ignore_ascii_case("valorant")
            && !is_offline_presence(&pr)
            && let Some(parsed) = pr
                .private
                .as_deref()
                .and_then(parse_valorant_private_presence)
            && let Some(pid) = parsed.party_id
        {
            let trimmed = pid.trim();
            if !trimmed.is_empty() {
                map.insert(pr.puuid.to_ascii_lowercase(), trimmed.to_string());
            }
        }
    }
    map
}

fn classify_chat_channel(cid: &str, msg_type: &str) -> crate::models::ChatChannel {
    let lower_cid = cid.to_ascii_lowercase();
    if lower_cid.contains("ares-pregame") {
        return crate::models::ChatChannel::PreGame;
    }
    if lower_cid.contains("ares-parties") {
        return crate::models::ChatChannel::Party;
    }
    if lower_cid.contains("ares-coregame") {
        if lower_cid.contains("-all@") || lower_cid.contains("_all@") || lower_cid.contains(".all@")
        {
            return crate::models::ChatChannel::All;
        }
        return crate::models::ChatChannel::Team;
    }
    if msg_type.eq_ignore_ascii_case("groupchat") {
        return crate::models::ChatChannel::Team;
    }
    crate::models::ChatChannel::Whisper
}

fn archive_local_chat_messages(
    storage: &Arc<Mutex<Storage>>,
    msgs: &[local::LocalChatMessage],
    self_puuid: &str,
    active_match_id: Option<&str>,
) -> usize {
    if msgs.is_empty() {
        return 0;
    }
    let mut records = Vec::new();
    for m in msgs {
        let body = m.body.trim();
        if body.is_empty() || m.msg_type.eq_ignore_ascii_case("system") {
            continue;
        }
        let channel = classify_chat_channel(&m.cid, &m.msg_type);
        let (game_name, game_tag) = m.resolved_name_tag();
        let is_self = !self_puuid.is_empty() && m.puuid.eq_ignore_ascii_case(self_puuid);
        let match_id = match channel {
            crate::models::ChatChannel::PreGame
            | crate::models::ChatChannel::Team
            | crate::models::ChatChannel::All => {
                active_match_id.map(str::to_string).or_else(|| {
                    // Extract leading UUID from MUC cid if present (e.g. "<uuid>-blue@ares-coregame...").
                    let prefix = m.cid.split('@').next().unwrap_or("");
                    let candidate = prefix.get(..36)?;
                    (candidate.chars().filter(|c| *c == '-').count() == 4)
                        .then(|| candidate.to_string())
                })
            }
            _ => None,
        };
        records.push(crate::models::ChatMessageRecord {
            id: m.id.clone(),
            cid: m.cid.clone(),
            channel,
            self_puuid: self_puuid.to_string(),
            match_id,
            sender_puuid: m.puuid.clone(),
            sender_game_name: game_name,
            sender_game_tag: game_tag,
            body: body.to_string(),
            sent_at_ms: m.timestamp_ms(),
            is_self,
            sender_incognito: None,
        });
    }
    if records.is_empty() {
        return 0;
    }
    if let Ok(mut db) = storage.lock() {
        let lookup_puuids: Vec<String> = records
            .iter()
            .filter(|r| !r.is_self && !r.sender_puuid.trim().is_empty())
            .map(|r| r.sender_puuid.clone())
            .collect();
        if let Ok(privacy_map) = db.get_players_incognito_batch(&lookup_puuids) {
            for r in &mut records {
                if !r.is_self
                    && !r.sender_puuid.trim().is_empty()
                    && let Some(&incognito) =
                        privacy_map.get(&r.sender_puuid.trim().to_ascii_lowercase())
                {
                    r.sender_incognito = Some(incognito);
                }
            }
        }
        db.upsert_chat_messages(&records).unwrap_or(0)
    } else {
        0
    }
}

fn apply_finalized_details(rec: &mut RecordedMatch, raw_json: &[u8]) -> bool {
    let Some(details) = api::parse_recorded_match_details(raw_json, &rec.self_puuid) else {
        return false;
    };
    if !rec.is_ffa {
        rec.outcome = details.outcome;
        rec.ally_rounds = details.ally_rounds;
        rec.enemy_rounds = details.enemy_rounds;
    }
    rec.self_acs = details.self_acs.or(rec.self_acs);
    rec.self_hs_pct = details.self_hs_pct.or(rec.self_hs_pct);
    rec.self_adr = details.self_adr.or(rec.self_adr);
    rec.self_first_bloods = details.self_first_bloods.or(rec.self_first_bloods);
    rec.self_aces = details.self_aces.or(rec.self_aces);
    rec.duration_secs = details.duration_secs.or(rec.duration_secs);
    rec.surrendered = rec.surrendered || details.surrendered;
    if !details.season_id.is_empty() {
        rec.season_id = details.season_id;
    }
    if rec.queue_id.is_empty() && !details.queue_id.is_empty() {
        rec.queue_id = details.queue_id.clone();
    }
    if let Some(started_at) = details.started_at {
        rec.started_at = started_at;
    }
    let detail_by_puuid: HashMap<String, &api::FinalizedPlayerDetail> = details
        .players
        .iter()
        .map(|p| (p.subject.to_ascii_lowercase(), p))
        .collect();
    for p in &mut rec.players {
        if let Some(d) = detail_by_puuid.get(&p.puuid.to_ascii_lowercase()) {
            p.kills = d.kills;
            p.deaths = d.deaths;
            p.assists = d.assists;
            if d.party_id.is_some() {
                p.party_id = d.party_id.clone();
            }
            if p.recorded_tier.is_none() {
                p.recorded_tier = d.competitive_tier;
            }
            if p.account_level.is_none() {
                p.account_level = d.account_level;
            }
            if p.is_self {
                rec.self_kills = d.kills;
                rec.self_deaths = d.deaths;
                rec.self_assists = d.assists;
            }
        }
    }
    if rec.self_kills.is_none()
        && let Some(self_d) = detail_by_puuid.get(&rec.self_puuid.to_ascii_lowercase())
    {
        rec.self_kills = self_d.kills;
        rec.self_deaths = self_d.deaths;
        rec.self_assists = self_d.assists;
    }
    rec.finalized = true;
    true
}

fn finalize_recorded_match_in_db(
    db: &mut Storage,
    match_id: &str,
    self_puuid: &str,
    raw_json: &[u8],
) -> Option<RecordedMatch> {
    let details = api::parse_recorded_match_details(raw_json, self_puuid)?;
    let mut matches = db.list_recorded_matches(200).ok()?;
    let existing = matches
        .iter()
        .position(|m| m.match_id == match_id && m.self_puuid.eq_ignore_ascii_case(self_puuid));
    let rec = match existing {
        Some(idx) => &mut matches[idx],
        None => {
            // The optimistic snapshot may not have reached SQLite yet (e.g. Orb launched
            // right before match end); construct a minimal row so finalization is not lost.
            matches.push(RecordedMatch {
                match_id: if details.match_id.is_empty() {
                    match_id.to_string()
                } else {
                    details.match_id.clone()
                },
                self_puuid: self_puuid.to_ascii_lowercase(),
                map_id: details.map_id.clone(),
                queue_id: details.queue_id.clone(),
                started_at: details.started_at.unwrap_or_else(|| Utc::now().timestamp()),
                ..Default::default()
            });
            matches.last_mut()?
        }
    };
    if !apply_finalized_details(rec, raw_json) {
        return None;
    }
    db.upsert_recorded_match(rec).ok()?;
    Some(rec.clone())
}

/// Shared production Friends loader with structured opt-in dev capture (200/404/503).
pub async fn load_friends_event(
    local: &LocalRiotClient,
    catalog: &StaticCatalog,
    dev_capture: &DevCaptureSink,
) -> RiotEvent {
    match load_friends_with_presences(local, catalog).await {
        Ok(friends) => {
            dev_capture.record_http_outcome(CaptureEndpoint::LocalFriends, 200, None);
            RiotEvent::FriendsLoaded(friends)
        }
        Err(local::LocalError::Status(404)) => {
            dev_capture.record_http_outcome(CaptureEndpoint::LocalFriends, 404, None);
            dev_capture.record_disconnect(CaptureDisconnectReason::ChatStopped404);
            RiotEvent::FriendsStopped
        }
        Err(local::LocalError::Status(503)) => {
            dev_capture.record_http_outcome(CaptureEndpoint::LocalFriends, 503, None);
            dev_capture.record_disconnect(CaptureDisconnectReason::ChatUnavailable503);
            RiotEvent::FriendsUnavailable
        }
        Err(local::LocalError::Status(code)) => {
            dev_capture.record_http_outcome(CaptureEndpoint::LocalFriends, code, None);
            RiotEvent::FriendsFailed
        }
        Err(_) => RiotEvent::FriendsFailed,
    }
}

/// Shared production Blocklist loader with structured opt-in dev capture (200/404/503).
pub async fn load_blocklist_event(
    local: &LocalRiotClient,
    dev_capture: &DevCaptureSink,
) -> RiotEvent {
    match local.fetch_blocked_players().await {
        Ok(list) => {
            dev_capture.record_http_outcome(CaptureEndpoint::LocalBlocklist, 200, None);
            let mapped = list
                .into_iter()
                .map(|b| BlockedPlayer {
                    puuid: b.puuid,
                    pid: b.pid,
                    game_name: b.game_name,
                    tag_line: b.game_tag,
                })
                .collect();
            RiotEvent::BlocklistLoaded(mapped)
        }
        Err(local::LocalError::Status(404)) => {
            dev_capture.record_http_outcome(CaptureEndpoint::LocalBlocklist, 404, None);
            dev_capture.record_disconnect(CaptureDisconnectReason::ChatStopped404);
            RiotEvent::BlocklistStopped
        }
        Err(local::LocalError::Status(503)) => {
            dev_capture.record_http_outcome(CaptureEndpoint::LocalBlocklist, 503, None);
            dev_capture.record_disconnect(CaptureDisconnectReason::ChatUnavailable503);
            RiotEvent::BlocklistUnavailable
        }
        Err(local::LocalError::Status(code)) => {
            dev_capture.record_http_outcome(CaptureEndpoint::LocalBlocklist, code, None);
            RiotEvent::BlocklistFailed
        }
        Err(_) => RiotEvent::BlocklistFailed,
    }
}

/// Shared production session-phase poll step driving `PhaseChanged` and opt-in `PhaseTransition` capture.
pub async fn poll_session_phase_step(
    remote: &RemoteRiotClient,
    auth: &RiotSessionAuth,
    current_phase: &mut GamePhase,
    dev_capture: &DevCaptureSink,
    events: &Arc<Mutex<Vec<RiotEvent>>>,
    waker: &rune::Waker,
) -> Result<GamePhase, RiotApiError> {
    let sess = match remote.get_session(auth).await {
        Ok(s) => {
            dev_capture.record_http_outcome(CaptureEndpoint::GlzSession, 200, None);
            s
        }
        Err(RiotApiError::RateLimited(secs)) => {
            dev_capture.record_http_outcome(CaptureEndpoint::GlzSession, 429, Some(secs));
            return Err(RiotApiError::RateLimited(secs));
        }
        Err(RiotApiError::Unauthorized) => {
            dev_capture.record_http_outcome(CaptureEndpoint::GlzSession, 401, None);
            return Err(RiotApiError::Unauthorized);
        }
        Err(e) => return Err(e),
    };
    let next_phase = match sess.loop_state.as_str() {
        "PREGAME" => GamePhase::PreGame,
        "INGAME" => GamePhase::InGame,
        _ => {
            if *current_phase == GamePhase::InGame {
                GamePhase::PostGame
            } else {
                GamePhase::Menu
            }
        }
    };
    if *current_phase != next_phase {
        dev_capture.record_phase_transition(
            current_phase.label(),
            next_phase.label(),
            Some(&auth.self_puuid),
        );
        *current_phase = next_phase.clone();
        push_event(
            events,
            waker,
            RiotEvent::PhaseChanged {
                phase: next_phase.clone(),
                self_puuid: Some(auth.self_puuid.clone()),
                self_riot_id: None,
            },
        );
    }
    Ok(next_phase)
}

/// Shared production session disconnect handler.
pub fn record_session_disconnect(
    current_phase: &mut GamePhase,
    reason: CaptureDisconnectReason,
    dev_capture: &DevCaptureSink,
    events: &Arc<Mutex<Vec<RiotEvent>>>,
    waker: &rune::Waker,
) {
    dev_capture.record_disconnect(reason);
    if *current_phase != GamePhase::WaitingForRiot {
        dev_capture.record_phase_transition(
            current_phase.label(),
            GamePhase::WaitingForRiot.label(),
            None,
        );
    }
    *current_phase = GamePhase::WaitingForRiot;
    push_event(
        events,
        waker,
        RiotEvent::PhaseChanged {
            phase: GamePhase::WaitingForRiot,
            self_puuid: None,
            self_riot_id: None,
        },
    );
}

/// Shared production account-switch capture helper.
pub fn record_account_switch_transition(
    from_puuid: Option<&str>,
    to_puuid: &str,
    dev_capture: &DevCaptureSink,
) {
    dev_capture.record_account_switch(from_puuid, to_puuid);
}

/// Shared production match finalization with real `SharedRateLimiter` 429/Retry-After backoff,
/// SQLite persistence, `RecordedMatchesUpdated` emission, and sanitized `MatchLifecycle` capture.
#[allow(clippy::too_many_arguments)]
pub async fn finalize_match_with_retry(
    remote: &RemoteRiotClient,
    storage: &Arc<Mutex<Storage>>,
    auth: &RiotSessionAuth,
    match_id: &str,
    rate_limiter: &SharedRateLimiter,
    dev_capture: &DevCaptureSink,
    events: &Arc<Mutex<Vec<RiotEvent>>>,
    waker: &rune::Waker,
) -> bool {
    let mut raw_opt: Option<Vec<u8>> = None;
    for attempt in 0..2 {
        rate_limiter.pace_request(PD_MIN_REQUEST_GAP_MS).await;
        match remote.get_match_details_raw(auth, match_id).await {
            Ok(bytes) => {
                dev_capture.record_http_outcome(CaptureEndpoint::PdMatchDetails, 200, None);
                raw_opt = Some(bytes);
                break;
            }
            Err(RiotApiError::RateLimited(secs)) => {
                let wait = rate_limiter.record_429(secs);
                dev_capture.record_http_outcome(CaptureEndpoint::PdMatchDetails, 429, Some(secs));
                push_event(events, waker, RiotEvent::RateLimitNotice(Some(wait)));
                if attempt == 0 {
                    rate_limiter.wait_until_clear().await;
                    push_event(events, waker, RiotEvent::RateLimitNotice(None));
                } else {
                    break;
                }
            }
            Err(RiotApiError::NotFound) => {
                dev_capture.record_http_outcome(CaptureEndpoint::PdMatchDetails, 404, None);
                break;
            }
            Err(RiotApiError::Status(code)) => {
                dev_capture.record_http_outcome(CaptureEndpoint::PdMatchDetails, code, None);
                break;
            }
            Err(_) => break,
        }
    }
    let Some(raw) = raw_opt else {
        return false;
    };
    let mut finalized_rec: Option<RecordedMatch> = None;
    let mut updated_list: Option<Vec<RecordedMatch>> = None;
    if let Ok(mut db) = storage.lock() {
        let now = Utc::now().timestamp();
        let _ = db.put_match_payload(match_id, "", now, &raw, now);
        if let Some(rec) = finalize_recorded_match_in_db(&mut db, match_id, &auth.self_puuid, &raw)
        {
            finalized_rec = Some(rec);
            updated_list = db.list_recorded_matches(200).ok();
        }
    }
    if let Some(rec) = finalized_rec {
        dev_capture.record_finalized_match(&rec, rec.surrendered);
        if let Some(list) = updated_list {
            push_event(events, waker, RiotEvent::RecordedMatchesUpdated(list));
        }
        true
    } else {
        false
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_post_match_finalization(
    session_tasks: &mut tokio::task::JoinSet<()>,
    remote: Arc<RemoteRiotClient>,
    storage: Arc<Mutex<Storage>>,
    auth: RiotSessionAuth,
    match_id: String,
    seasons: SeasonMetadata,
    mmr_cache: MmrTtlCache,
    rate_limiter: SharedRateLimiter,
    dev_capture: DevCaptureSink,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
) {
    session_tasks.spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let finalized = finalize_match_with_retry(
            &remote,
            &storage,
            &auth,
            &match_id,
            &rate_limiter,
            &dev_capture,
            &events,
            &waker,
        )
        .await;
        if !finalized {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let _ = finalize_match_with_retry(
                &remote,
                &storage,
                &auth,
                &match_id,
                &rate_limiter,
                &dev_capture,
                &events,
                &waker,
            )
            .await;
        }
        if let Ok(ranks) = remote
            .get_player_ranks(&auth, &auth.self_puuid, &seasons)
            .await
        {
            mmr_cache.insert(&auth.self_puuid, ranks.current.clone(), ranks.peak.clone());
            push_event(
                &events,
                &waker,
                RiotEvent::SelfRankUpdated {
                    current: ranks.current,
                    peak: ranks.peak,
                    account_level: None,
                },
            );
        }
    });
}

fn pending_match_needs_finalization(
    record: &RecordedMatch,
    self_puuid: &str,
    active_match_id: Option<&str>,
) -> bool {
    !record.finalized
        && record.self_puuid.eq_ignore_ascii_case(self_puuid)
        && !active_match_id.is_some_and(|active| record.match_id.eq_ignore_ascii_case(active))
}

#[allow(clippy::too_many_arguments)]
fn spawn_finalize_pending_matches(
    session_tasks: &mut tokio::task::JoinSet<()>,
    remote: Arc<RemoteRiotClient>,
    storage: Arc<Mutex<Storage>>,
    auth: RiotSessionAuth,
    active_match_id: Option<&str>,
    rate_limiter: SharedRateLimiter,
    dev_capture: DevCaptureSink,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
) {
    let active_match_id = active_match_id.map(ToOwned::to_owned);
    session_tasks.spawn(async move {
        let pending: Vec<RecordedMatch> = storage
            .lock()
            .ok()
            .and_then(|db| db.list_recorded_matches(50).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|m| {
                pending_match_needs_finalization(m, &auth.self_puuid, active_match_id.as_deref())
            })
            .take(8)
            .collect();
        if pending.is_empty() {
            return;
        }
        let mut updated_any = false;
        for mut rec in pending {
            let cached = storage
                .lock()
                .ok()
                .and_then(|db| db.get_match_payload(&rec.match_id).ok().flatten());
            let raw = if let Some(bytes) = cached {
                Some(bytes)
            } else {
                rate_limiter.wait_until_clear().await;
                rate_limiter.pace_request(PD_MIN_REQUEST_GAP_MS).await;
                match remote.get_match_details_raw(&auth, &rec.match_id).await {
                    Ok(bytes) => {
                        dev_capture.record_http_outcome(CaptureEndpoint::PdMatchDetails, 200, None);
                        if let Ok(db) = storage.lock() {
                            let ts = Utc::now().timestamp();
                            let _ = db.put_match_payload(
                                &rec.match_id,
                                &rec.queue_id,
                                rec.started_at,
                                &bytes,
                                ts,
                            );
                        }
                        Some(bytes)
                    }
                    Err(RiotApiError::RateLimited(secs)) => {
                        rate_limiter.record_429(secs);
                        dev_capture.record_http_outcome(
                            CaptureEndpoint::PdMatchDetails,
                            429,
                            Some(secs),
                        );
                        break;
                    }
                    Err(_) => None,
                }
            };
            if let Some(bytes) = raw
                && apply_finalized_details(&mut rec, &bytes)
                && let Ok(mut db) = storage.lock()
                && db.upsert_recorded_match(&rec).is_ok()
            {
                dev_capture.record_finalized_match(&rec, rec.surrendered);
                updated_any = true;
            }
        }
        if updated_any
            && let Ok(db) = storage.lock()
            && let Ok(list) = db.list_recorded_matches(200)
        {
            push_event(&events, &waker, RiotEvent::RecordedMatchesUpdated(list));
        }
    });
}

async fn infer_live_parties(
    remote: &RemoteRiotClient,
    storage: &Arc<Mutex<Storage>>,
    auth: &RiotSessionAuth,
    team_roster: &[(String, TeamSide)],
    known_parties: &HashMap<String, String>,
    rate_limiter: &SharedRateLimiter,
) -> HashMap<String, String> {
    let mut team_by_puuid: HashMap<String, TeamSide> = HashMap::new();
    for (p, t) in team_roster {
        team_by_puuid.insert(p.to_ascii_lowercase(), *t);
    }
    let mut result = known_parties.clone();
    let mut checked_matches: HashSet<String> = HashSet::new();
    let now = Utc::now().timestamp();

    // Probe up to 6 players who don't yet have a known party_id.
    let candidates: Vec<String> = team_roster
        .iter()
        .map(|(p, _)| p.clone())
        .filter(|p| !result.contains_key(&p.to_ascii_lowercase()))
        .take(6)
        .collect();

    for puuid in candidates {
        if result.contains_key(&puuid.to_ascii_lowercase()) {
            continue;
        }
        if rate_limiter.remaining_secs().is_some() {
            break;
        }
        let Ok(hist) = remote
            .get_match_history(auth, &puuid, 0, rate_limiter)
            .await
        else {
            continue;
        };
        let Some(latest) = hist.first() else {
            continue;
        };
        // Only treat matches from the last 2 hours as a current-session party signal.
        let started_secs = latest.game_start_time / 1000;
        if started_secs > 0 && now.saturating_sub(started_secs) > 7_200 {
            continue;
        }
        if !checked_matches.insert(latest.match_id.clone()) {
            continue;
        }
        let cached = storage
            .lock()
            .ok()
            .and_then(|db| db.get_match_payload(&latest.match_id).ok().flatten());
        let raw = if let Some(bytes) = cached {
            bytes
        } else {
            if rate_limiter.remaining_secs().is_some() {
                break;
            }
            rate_limiter.pace_request(PD_MIN_REQUEST_GAP_MS).await;
            match remote.get_match_details_raw(auth, &latest.match_id).await {
                Ok(bytes) => {
                    if let Ok(db) = storage.lock() {
                        let _ = db.put_match_payload(
                            &latest.match_id,
                            &latest.queue_id,
                            started_secs,
                            &bytes,
                            now,
                        );
                    }
                    bytes
                }
                Err(RiotApiError::RateLimited(secs)) => {
                    rate_limiter.record_429(secs);
                    break;
                }
                Err(_) => continue,
            }
        };

        let Some(details) = api::parse_recorded_match_details(&raw, &puuid) else {
            continue;
        };
        // Group players from that previous match by (party_id, current_team) and only keep
        // groups of size >= 2 who are ALSO on the same team in the live match.
        let mut buckets: HashMap<(String, TeamSide), Vec<String>> = HashMap::new();
        for dp in details.players {
            let dp_key = dp.subject.to_ascii_lowercase();
            let Some(&cur_team) = team_by_puuid.get(&dp_key) else {
                continue;
            };
            if let Some(pid) = dp.party_id {
                buckets.entry((pid, cur_team)).or_default().push(dp_key);
            }
        }
        for ((pid, _), members) in buckets {
            if members.len() >= 2 {
                for m in members {
                    result.entry(m).or_insert_with(|| pid.clone());
                }
            }
        }
    }

    result
}

// Keep the retry policy independent of HTTP so tests can inject deterministic responses.
async fn history_with_retry<T, F: Future<Output = Result<T, RiotApiError>>>(
    limiter: &SharedRateLimiter,
    mut request: impl FnMut() -> F,
    mut report: impl FnMut(Option<u64>),
) -> Option<T> {
    if let Some(wait) = limiter.remaining_secs() {
        report(Some(wait));
        limiter.wait_until_clear().await;
    }
    for attempt in 0..=1 {
        match request().await {
            Ok(value) => return Some(value),
            Err(RiotApiError::RateLimited(secs)) => {
                report(Some(limiter.record_429(secs)));
                if attempt == 0 {
                    limiter.wait_until_clear().await;
                }
            }
            Err(_) => {
                report(None);
                return None;
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
async fn load_player_history_on_demand(
    remote: Arc<RemoteRiotClient>,
    storage: Arc<Mutex<Storage>>,
    auth: RiotSessionAuth,
    puuid: String,
    depth: usize,
    start: usize,
    generation: u64,
    rate_limiter: SharedRateLimiter,
    match_deduper: MatchInFlightDeduper,
    events: Arc<Mutex<Vec<RiotEvent>>>,
    waker: rune::Waker,
) {
    let Some(mut history) = history_with_retry(
        &rate_limiter,
        || remote.get_match_history(&auth, &puuid, start, &rate_limiter),
        |rate_limited_secs| {
            push_event(
                &events,
                &waker,
                RiotEvent::PlayerHistoryProgress {
                    puuid: puuid.clone(),
                    generation,
                    loaded: 0,
                    total: 0,
                    matches: Vec::new(),
                    rate_limited_secs,
                },
            );
        },
    )
    .await
    else {
        return;
    };

    // Do not fetch a duplicate detail or attach RR to a different match.
    let mut ids = HashSet::new();
    history.retain(|item| !item.match_id.is_empty() && ids.insert(item.match_id.clone()));
    history.truncate(depth.min(20));
    if start > 0 {
        let cutoff = (Utc::now().timestamp() - 90 * 86400) * 1000;
        history.retain(|item| item.game_start_time >= cutoff);
    }
    let total = history.len();
    let mut slots: Vec<Option<MatchSummary>> = vec![None; total];
    let mut misses: Vec<(usize, String, String, i64)> = Vec::new();

    // Pass 1: Instant SQLite batch hydration in ONE `IN (...)` query; release DB lock before zstd + JSON parse.
    let compressed_hits = {
        let id_refs: Vec<&str> = history.iter().map(|h| h.match_id.as_str()).collect();
        storage
            .lock()
            .ok()
            .and_then(|db| db.get_match_payloads_compressed_batch(&id_refs).ok())
            .unwrap_or_default()
    };

    for (idx, item) in history.iter().enumerate() {
        if let Some(zstd_blob) = compressed_hits.get(&item.match_id)
            && let Ok(raw_bytes) = rune_zstd::decompress(zstd_blob.as_slice())
            && let Some(summary) = parse_match_summary(&raw_bytes, &puuid)
            && summary.match_id == item.match_id
        {
            slots[idx] = Some(MatchSummary {
                rr_delta: item.rr_delta,
                ..summary
            });
        } else {
            misses.push((
                idx,
                item.match_id.clone(),
                item.queue_id.clone(),
                item.game_start_time,
            ));
        }
    }

    let mut loaded_count = total - misses.len();
    let collect_ordered = |slots: &[Option<MatchSummary>]| -> Vec<MatchSummary> {
        slots.iter().filter_map(|s| s.clone()).collect()
    };

    // Emit a single immediate progress event with all cached matches before touching the network!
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

    if misses.is_empty() {
        return;
    }

    // Pass 2: Bounded concurrent HTTP/2 fetching (up to 4 in flight) with single-flight deduplication
    // and shared atomic `429 Retry-After` coordination.
    let mut fetch_stream = stream::iter(misses)
        .map(|(idx, match_id, queue_id, start_ms)| {
            let remote = Arc::clone(&remote);
            let storage = Arc::clone(&storage);
            let auth = auth.clone();
            let puuid = puuid.clone();
            let rate_limiter = rate_limiter.clone();
            let match_deduper = match_deduper.clone();
            let events = Arc::clone(&events);
            let waker = waker.clone();
            async move {
                let raw_arc: Option<Arc<Vec<u8>>> = match match_deduper.acquire(&match_id) {
                    MatchFlightRole::Follower(mut rx) => match rx.wait_for(|v| v.is_some()).await {
                        Ok(val) => val.clone().flatten(),
                        Err(_) => storage
                            .lock()
                            .ok()
                            .and_then(|db| db.get_match_payload(&match_id).ok().flatten())
                            .map(Arc::new),
                    },
                    MatchFlightRole::Leader(guard) => {
                        // Double-check SQLite in case a previous leader completed right before acquire.
                        let cached = storage
                            .lock()
                            .ok()
                            .and_then(|db| db.get_match_payload(&match_id).ok().flatten());
                        if let Some(bytes) = cached {
                            let arc = Arc::new(bytes);
                            guard.complete(Some(Arc::clone(&arc)));
                            Some(arc)
                        } else {
                            let fetched =
                                run_pd_with_retry(&rate_limiter, &events, &waker, true, || {
                                    remote.get_match_details_raw(&auth, &match_id)
                                })
                                .await
                                .map(|bytes| {
                                    if let Ok(db) = storage.lock() {
                                        let _ = db.put_match_payload(
                                            &match_id,
                                            &queue_id,
                                            start_ms / 1000,
                                            &bytes,
                                            Utc::now().timestamp(),
                                        );
                                    }
                                    Arc::new(bytes)
                                });
                            guard.complete(fetched.clone());
                            fetched
                        }
                    }
                };

                let summary = raw_arc
                    .as_deref()
                    .and_then(|raw| parse_match_summary(raw, &puuid));
                (idx, summary)
            }
        })
        .buffer_unordered(HTTP2_CONCURRENCY_LIMIT);

    while let Some((idx, summary)) = fetch_stream.next().await {
        if let Some(s) = summary
            && s.match_id == history[idx].match_id
        {
            slots[idx] = Some(MatchSummary {
                rr_delta: history[idx].rr_delta,
                ..s
            });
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
                rate_limited_secs: rate_limiter.remaining_secs(),
            },
        );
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

fn start_config_watcher(tx: mpsc::UnboundedSender<()>) -> Option<platform::DirWatcher> {
    let cfg_path = ConfigFile::default_path();
    let dir = cfg_path.parent()?.to_path_buf();
    let _ = std::fs::create_dir_all(&dir);
    platform::DirWatcher::watch_dir(&dir, move || {
        let _ = tx.send(());
    })
}

fn start_lockfile_watcher(tx: mpsc::UnboundedSender<()>) -> Option<platform::DirWatcher> {
    let lockfile_path = LockfileData::default_path();
    let dir = lockfile_path.parent()?.to_path_buf();
    platform::DirWatcher::watch_dir(&dir, move || {
        let _ = tx.send(());
    })
}

fn start_shooter_log_watcher(tx: mpsc::UnboundedSender<()>) -> Option<platform::DirWatcher> {
    let log_path = ShooterLogInfo::default_path();
    let dir = log_path.parent()?.to_path_buf();
    platform::DirWatcher::watch_dir(&dir, move || {
        let _ = tx.send(());
    })
}

async fn resolve_party_member_names(
    remote: &RemoteRiotClient,
    auth: &RiotSessionAuth,
    party: &mut crate::models::PartyState,
) {
    let puuids: Vec<String> = party
        .members
        .iter()
        .filter(|m| !m.puuid.is_empty())
        .map(|m| m.puuid.clone())
        .collect();
    if puuids.is_empty() {
        return;
    }
    if let Ok(resolved) = remote.batch_name_service(auth, &puuids).await {
        for member in &mut party.members {
            if let Some(entry) = resolved
                .iter()
                .find(|e| e.subject.trim().eq_ignore_ascii_case(&member.puuid))
                && let Some((game_name, tag_line)) = entry.resolved_name_parts()
            {
                member.riot_id = Some(if tag_line.is_empty() {
                    game_name.to_string()
                } else {
                    format!("{game_name}#{tag_line}")
                });
            }
        }
    }
}

async fn load_party_with_names(
    remote: &RemoteRiotClient,
    auth: &RiotSessionAuth,
) -> Result<Option<crate::models::PartyState>, RiotApiError> {
    let Some(party_id) = remote.get_player_party_id(auth).await? else {
        return Ok(None);
    };
    let mut party = match remote.get_party(auth, &party_id).await {
        Ok(party) => party,
        Err(RiotApiError::NotFound | RiotApiError::Status(404)) => return Ok(None),
        Err(e) => return Err(e),
    };
    resolve_party_member_names(remote, auth, &mut party).await;
    Ok(Some(party))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn friend(puuid: &str, name: &str) -> local::LocalFriend {
        local::LocalFriend {
            puuid: puuid.into(),
            pid: format!("{puuid}@eu1.pvp.net"),
            game_name: name.into(),
            game_tag: "EUW".into(),
            note: String::new(),
        }
    }

    fn presence(
        puuid: &str,
        product: &str,
        state: &str,
        private: Option<&str>,
    ) -> local::LocalPresence {
        local::LocalPresence {
            puuid: puuid.into(),
            product: product.into(),
            state: state.into(),
            private: private.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn mobile_and_offline_presences_are_treated_as_offline() {
        let catalog = StaticCatalog::default();
        let friends = vec![
            friend("p-mobile", "Mob"),
            friend("p-offline", "Off"),
            friend("p-riot-mob", "RMob"),
        ];
        let presences = vec![
            presence("p-mobile", "valorant", "mobile", None),
            presence("p-offline", "league_of_legends", "offline", None),
            presence("p-riot-mob", "riot_mobile", "chat", None),
        ];

        let entries = build_friend_entries(friends, presences, &catalog);
        assert_eq!(entries.len(), 3);
        for e in &entries {
            assert_eq!(
                e.status,
                FriendStatus::Offline,
                "expected offline for {}",
                e.game_name
            );
            assert_eq!(e.activity_detail, "Offline");
        }
    }

    #[test]
    fn duplicate_presences_select_active_product_deterministically_regardless_of_order() {
        use base64::Engine as _;
        let catalog = StaticCatalog::default();
        let ingame_b64 = base64::engine::general_purpose::STANDARD
            .encode(r#"{"sessionLoopState":"INGAME","partySize":2,"maxPartySize":5}"#);

        // Case 1: VALORANT In-Game beats Riot Client, mobile, and offline in either order.
        let forward = vec![
            presence("p-val", "keystone", "chat", None),
            presence("p-val", "valorant", "mobile", None),
            presence("p-val", "valorant", "chat", Some(&ingame_b64)),
            presence("p-val", "valorant", "offline", None),
        ];
        let mut reversed = forward.clone();
        reversed.reverse();

        let e_fwd = build_friend_entries(vec![friend("p-val", "Val")], forward, &catalog);
        let e_rev = build_friend_entries(vec![friend("p-val", "Val")], reversed, &catalog);
        assert_eq!(e_fwd, e_rev);
        assert_eq!(e_fwd[0].status, FriendStatus::InGame);
        assert_eq!(e_fwd[0].party_info, Some((2, 5)));

        // Case 2: Known other game beats Riot Client and Away in either order.
        let lol_fwd = vec![
            presence("p-lol", "keystone", "chat", None),
            presence("p-lol", "league_of_legends", "away", None),
            presence("p-lol", "league_of_legends", "chat", None),
        ];
        let mut lol_rev = lol_fwd.clone();
        lol_rev.reverse();
        let l_fwd = build_friend_entries(vec![friend("p-lol", "Lol")], lol_fwd, &catalog);
        let l_rev = build_friend_entries(vec![friend("p-lol", "Lol")], lol_rev, &catalog);
        assert_eq!(l_fwd, l_rev);
        assert_eq!(l_fwd[0].status, FriendStatus::OtherGame);
        assert_eq!(l_fwd[0].activity_detail, "League of Legends");

        // Case 3: Two equal-tier known games still resolve deterministically across orders.
        let tie_a = vec![
            presence("p-tie", "league_of_legends", "chat", None),
            presence("p-tie", "bacon", "chat", None),
        ];
        let tie_b = vec![
            presence("p-tie", "bacon", "chat", None),
            presence("p-tie", "league_of_legends", "chat", None),
        ];
        assert_eq!(
            build_friend_entries(vec![friend("p-tie", "Tie")], tie_a, &catalog),
            build_friend_entries(vec![friend("p-tie", "Tie")], tie_b, &catalog),
        );
    }

    #[test]
    fn other_games_are_labeled_accurately_and_unknowns_are_not_mislabeled_as_riot_client() {
        let catalog = StaticCatalog::default();
        let cases = [
            ("p-lol", "Lol", "league_of_legends", "League of Legends"),
            ("p-tft", "Tft", "tft", "Teamfight Tactics"),
            ("p-lor", "Lor", "bacon", "Legends of Runeterra"),
            ("p-wr", "Wr", "wildrift", "Wild Rift"),
            ("p-2xko", "Two", "lion", "2XKO"),
            ("p-rc", "Rc", "keystone", "Riot Client"),
            ("p-rc2", "Rc2", "riot_client", "Riot Client"),
            ("p-unk", "Unk", "mystery_future_title", "Online"),
            ("p-empty", "Emp", "", "Online"),
        ];

        let friends: Vec<_> = cases
            .iter()
            .map(|(id, name, _, _)| friend(id, name))
            .collect();
        let presences: Vec<_> = cases
            .iter()
            .map(|(id, _, prod, _)| presence(id, prod, "chat", None))
            .collect();

        let entries = build_friend_entries(friends, presences, &catalog);
        for (id, _, prod, expected) in cases {
            let entry = entries.iter().find(|e| e.puuid == id).unwrap();
            assert_eq!(entry.status, FriendStatus::OtherGame);
            assert_eq!(
                entry.activity_detail, expected,
                "product `{prod}` should label as `{expected}`"
            );
            if prod == "mystery_future_title" || prod.is_empty() {
                assert_ne!(entry.activity_detail, "Riot Client");
            }
        }
    }

    #[test]
    fn session_identity_rejects_logout_and_account_changes() {
        let mut ent = local::LocalEntitlements {
            subject: "account-a".into(),
            access_token: "fixture".into(),
            token: "fixture".into(),
        };
        assert!(valid_identity(&ent, "ACCOUNT-A"));
        assert!(!valid_identity(&ent, "account-b"));
        ent.access_token.clear();
        assert!(!valid_identity(&ent, "account-a"));
        ent.subject.clear();
        assert!(!valid_identity(&ent, ""));
    }

    #[tear_pbt::test(runs = 96)]
    fn cooldown_handles_overlapping_retries(first: u8, second: u8, elapsed: u16) {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap()
            .block_on(async {
                let limiter = SharedRateLimiter::new();
                limiter.record_429(first.into());
                let gap = u64::from(elapsed);
                tokio::time::advance(Duration::from_millis(gap)).await;
                let deadline =
                    (u64::from(first).max(2) * 1000).max(gap + u64::from(second).max(2) * 1000);
                assert_eq!(
                    limiter.clone().record_429(second.into()),
                    (deadline - gap).div_ceil(1000)
                );
                assert_eq!(limiter.next_expiry(0).await, deadline);
                assert!(limiter.remaining_secs().is_none());
                let (a, b) = tokio::join!(
                    async {
                        limiter.pace_request(160).await;
                        limiter.now_ms()
                    },
                    async {
                        limiter.pace_request(160).await;
                        limiter.now_ms()
                    }
                );
                assert!(a.min(b) >= deadline && a.abs_diff(b) >= 160);
            });
    }

    #[tear_pbt::test(runs = 96)]
    fn history_retries_only_once_on_429(code: u8, seconds: u8, repeat: bool) {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap()
            .block_on(async {
                let limiter = SharedRateLimiter::new();
                let mut times = Vec::new();
                let mut notices = Vec::new();
                let result = history_with_retry(
                    &limiter,
                    || {
                        times.push(limiter.now_ms());
                        std::future::ready(match code % 4 {
                            0 => Err(RiotApiError::Unauthorized),
                            1 => Err(RiotApiError::Status(504)),
                            2 if repeat || times.len() == 1 => {
                                Err(RiotApiError::RateLimited(seconds.into()))
                            }
                            _ => Ok(42),
                        })
                    },
                    |notice| notices.push(notice),
                )
                .await;
                match code % 4 {
                    2 => {
                        assert_eq!(times.len(), 2);
                        assert!(times[1] >= u64::from(seconds).max(2) * 1000);
                        assert_eq!(result, (!repeat).then_some(42));
                        assert_eq!(limiter.remaining_secs().is_some(), repeat);
                        assert_eq!(notices.len(), if repeat { 2 } else { 1 });
                    }
                    3 => assert_eq!((times.len(), result, notices), (1, Some(42), vec![])),
                    _ => assert_eq!((times.len(), result, notices), (1, None, vec![None])),
                }
            });
    }

    #[test]
    fn shared_rate_limiter_clamps_and_monotonic_max() {
        let limiter = SharedRateLimiter::new();
        assert!(limiter.remaining_secs().is_none());

        assert_eq!(limiter.record_429(1), 2);
        assert!(limiter.remaining_secs().is_some());

        assert_eq!(limiter.record_429(120), 120);
        let rem = limiter.remaining_secs().unwrap();
        assert!((119..=120).contains(&rem));
    }

    #[test]
    fn rank_cache_stays_bounded_across_lobbies() {
        let cache = MmrTtlCache::default();
        for index in 0..500 {
            cache.insert(&index.to_string(), None, None);
        }
        assert!(cache.entries.lock().unwrap().len() <= 128);
        assert!(cache.get_fresh("499", MMR_CACHE_TTL).is_some());
    }

    #[test]
    fn mmr_ttl_cache_respects_ttl_and_case_insensitivity() {
        let cache = MmrTtlCache::default();
        let rank = RankInfo {
            tier: 21,
            rr: Some(45),
            leaderboard_rank: None,
            season_id: None,
            season_name: None,
            act_wins: Some(14),
            act_games: Some(25),
        };
        cache.insert("AbCd-1234", Some(rank.clone()), Some(rank));

        let hit = cache.get_fresh("abcd-1234", Duration::from_secs(60));
        assert!(hit.is_some());
        assert_eq!(hit.unwrap().0.unwrap().tier, 21);

        // Zero TTL forces expiration.
        assert!(cache.get_fresh("abcd-1234", Duration::ZERO).is_none());
    }

    #[tokio::test]
    async fn single_flight_match_deduper_coalesces_followers_and_cleans_up_on_drop() {
        let deduper = MatchInFlightDeduper::default();

        // Leader + follower share the same payload without duplicate work.
        let leader = match deduper.acquire("match-shared") {
            MatchFlightRole::Leader(g) => g,
            MatchFlightRole::Follower(_) => panic!("first caller must be leader"),
        };
        let mut follower_rx = match deduper.acquire("match-shared") {
            MatchFlightRole::Follower(rx) => rx,
            MatchFlightRole::Leader(_) => panic!("second caller must be follower"),
        };

        let payload = Arc::new(b"{\"matchInfo\":{}}".to_vec());
        leader.complete(Some(Arc::clone(&payload)));

        let received = follower_rx
            .wait_for(|v| v.is_some())
            .await
            .unwrap()
            .clone()
            .flatten()
            .unwrap();
        assert_eq!(received.as_slice(), payload.as_slice());

        // Dropping a leader without calling complete() wakes followers cleanly and frees the key.
        let cancelled_leader = match deduper.acquire("match-drop") {
            MatchFlightRole::Leader(g) => g,
            MatchFlightRole::Follower(_) => panic!("expected leader"),
        };
        let mut waiting_rx = match deduper.acquire("match-drop") {
            MatchFlightRole::Follower(rx) => rx,
            MatchFlightRole::Leader(_) => panic!("expected follower"),
        };
        drop(cancelled_leader);
        assert!(waiting_rx.wait_for(|v| v.is_some()).await.is_err());

        // Subsequent caller can acquire leadership again.
        assert!(matches!(
            deduper.acquire("match-drop"),
            MatchFlightRole::Leader(_)
        ));
    }

    async fn spawn_party_mock_server(responses: Vec<(u16, &'static str)>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for (status, body) in responses {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let reason = match status {
                    200 => "OK",
                    404 => "Not Found",
                    503 => "Service Unavailable",
                    _ => "Error",
                };
                let reply = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        format!("http://{addr}")
    }

    fn mock_auth(base_url: String) -> RiotSessionAuth {
        RiotSessionAuth {
            access_token: "tok".into(),
            entitlements_jwt: "ent".into(),
            client_version: "release-09.04".into(),
            client_platform: "plat".into(),
            region: "eu".into(),
            shard: "eu".into(),
            self_puuid: "self-puuid".into(),
            base_url_override: Some(base_url),
        }
    }

    #[tokio::test]
    async fn load_party_treats_expected_404_as_none_and_preserves_real_errors() {
        let remote = RemoteRiotClient::new().unwrap();

        // 1. Missing player party (HTTP 404) -> Ok(None), no spurious error.
        let base_404 =
            spawn_party_mock_server(vec![(404, r#"{"errorCode":"PLAYER_DOES_NOT_EXIST"}"#)]).await;
        let res = load_party_with_names(&remote, &mock_auth(base_404)).await;
        assert_eq!(res.unwrap(), None);

        // 2. Party disappeared between player lookup and party fetch (HTTP 404) -> Ok(None).
        let base_party_404 = spawn_party_mock_server(vec![
            (200, r#"{"CurrentPartyID":"party-gone"}"#),
            (404, r#"{"errorCode":"PARTY_DOES_NOT_EXIST"}"#),
        ])
        .await;
        let res = load_party_with_names(&remote, &mock_auth(base_party_404)).await;
        assert_eq!(res.unwrap(), None);

        // 3. Real server error (HTTP 503) -> Err(Status(503)) preserved for active VALORANT retry.
        let base_503 = spawn_party_mock_server(vec![(503, r#"{"message":"unavailable"}"#)]).await;
        let err = load_party_with_names(&remote, &mock_auth(base_503))
            .await
            .unwrap_err();
        assert!(matches!(err, RiotApiError::Status(503)));
    }

    #[test]
    fn read_only_whitelist_allows_reads_and_blocks_all_mutations_and_launches() {
        let allowed = [
            RiotCommand::InspectPlayer {
                puuid: "p".into(),
                depth: 5,
                start: 0,
                generation: 1,
            },
            RiotCommand::CloseInspector,
            RiotCommand::LoadShop("p".into()),
            RiotCommand::LoadFriends,
            RiotCommand::LoadWhisper { cid: "c".into() },
            RiotCommand::LoadBlocklist,
            RiotCommand::RefreshStaticData,
            RiotCommand::SetTrackRenames(true),
            RiotCommand::SetPartyDetection(true),
            RiotCommand::SetDevCapture(true),
            RiotCommand::Shutdown,
            RiotCommand::QueryMatchHistory {
                generation: 1,
                query: crate::filter::MatchFilterQuery::default(),
                streamer_mode: true,
            },
            RiotCommand::QueryHistoryInsights {
                generation: 1,
                query: crate::filter::MatchFilterQuery::default(),
                streamer_mode: true,
            },
            RiotCommand::LoadPenalties,
            RiotCommand::LoadFriendRequests,
            RiotCommand::LoadParty,
            RiotCommand::CheckTwitchStreams(Vec::new()),
            RiotCommand::ResolveNames(Vec::new()),
            RiotCommand::LoadPlayerEncounters {
                puuid: "p".into(),
                generation: 1,
            },
            RiotCommand::SetDodge {
                puuid: "p".into(),
                note: "toxic".into(),
                timestamp: 100,
                mutation_gen: 1,
            },
            RiotCommand::RemoveDodge {
                puuid: "p".into(),
                mutation_gen: 2,
            },
            RiotCommand::UpsertRecordedMatch {
                record: RecordedMatch::default(),
                refresh_list: true,
                write_gen: 1,
            },
            RiotCommand::FinalizeRecordedMatches {
                records: Vec::new(),
                write_gen: 2,
            },
            RiotCommand::ShrinkStorageMemory,
        ];
        for cmd in &allowed {
            assert!(cmd.allowed_in_dev(false), "expected allowed: {cmd:?}");
        }

        let blocked = [
            RiotCommand::SendWhisper {
                cid: "c".into(),
                body: "hi".into(),
            },
            RiotCommand::BlockPlayer {
                game_name: "A".into(),
                tag_line: "EUW".into(),
            },
            RiotCommand::UnblockPlayer {
                puuid: "p".into(),
                pid: "pid".into(),
            },
            RiotCommand::SetRosterBlock {
                puuid: "p".into(),
                blocked: true,
                pid: String::new(),
            },
            RiotCommand::SetRosterBlock {
                puuid: "p".into(),
                blocked: false,
                pid: "pid".into(),
            },
            RiotCommand::LaunchRiotClient,
            RiotCommand::CheckUpdates,
            RiotCommand::DownloadUpdate,
            RiotCommand::ApplyUpdate,
            RiotCommand::SetAutoUpdates(true),
            RiotCommand::SendFriendRequest {
                game_name: "A".into(),
                tag_line: "EUW".into(),
            },
            RiotCommand::AcceptFriendRequest {
                pid: "pid".into(),
                game_name: "A".into(),
                tag_line: "EUW".into(),
            },
            RiotCommand::DeleteFriendRequest { pid: "pid".into() },
            RiotCommand::SetPartyAccessibility {
                party_id: "pty".into(),
                accessibility: crate::models::PartyAccessibility::Open,
            },
            RiotCommand::GeneratePartyCode {
                party_id: "pty".into(),
            },
            RiotCommand::DisablePartyCode {
                party_id: "pty".into(),
            },
            RiotCommand::JoinPartyByCode {
                code: "ABC123".into(),
            },
            RiotCommand::InviteFriendToParty {
                party_id: "pty".into(),
                puuid: "p".into(),
                game_name: "A".into(),
                tag_line: "EUW".into(),
            },
        ];
        for cmd in blocked {
            assert!(!cmd.allowed_in_dev(false), "expected blocked: {cmd:?}");
            match &cmd {
                RiotCommand::BlockPlayer { .. }
                | RiotCommand::UnblockPlayer { .. }
                | RiotCommand::SetRosterBlock { .. }
                | RiotCommand::SendWhisper { .. }
                | RiotCommand::InviteFriendToParty { .. } => assert!(cmd.allowed_in_dev(true)),
                RiotCommand::ApplyUpdate | RiotCommand::LaunchRiotClient => {
                    assert!(!cmd.allowed_in_dev(true))
                }
                _ => {}
            }
            // Verify rejection events reset UI pending states cleanly.
            let is_auto = matches!(cmd, RiotCommand::SetAutoUpdates(_));
            let expected_roster = match &cmd {
                RiotCommand::SetRosterBlock { puuid, blocked, .. } => {
                    Some((puuid.clone(), *blocked))
                }
                _ => None,
            };
            let ev = read_only_rejection_event(cmd);
            assert_eq!(ev.is_none(), is_auto);
            if let Some((expected_puuid, expected_blocked)) = expected_roster {
                match ev {
                    Some(RiotEvent::RosterBlockFinished {
                        puuid,
                        blocked,
                        result,
                    }) => {
                        assert_eq!(puuid, expected_puuid);
                        assert_eq!(blocked, expected_blocked);
                        assert_eq!(result, Err(READ_ONLY_COMMAND_MESSAGE.to_string()));
                    }
                    other => panic!("expected RosterBlockFinished, got {other:?}"),
                }
            }
        }
    }

    #[tokio::test]
    async fn execute_roster_block_always_emits_single_completion_event() {
        for blocked in [true, false] {
            let event = execute_roster_block(
                Err(local::LocalError::LockfileMissing),
                "target".into(),
                blocked,
                String::new(),
            )
            .await;
            assert!(
                matches!(event, RiotEvent::RosterBlockFinished { puuid, blocked: actual, result: Err(_) } if puuid=="target" && actual==blocked)
            );
        }
    }

    #[test]
    fn ws_social_change_classifies_genuine_events_and_filters_noise() {
        let self_puuid = "self-1111";

        // Self-only presence is ignored for SocialChanged.
        let self_only = serde_json::json!({
            "eventType": "Update",
            "data": { "presences": [{ "puuid": "SELF-1111", "state": "chat" }] }
        });
        assert_eq!(
            classify_ws_social_change("OnJsonApiEvent_chat_v4_presences", &self_only, self_puuid),
            None
        );

        // Non-self presence triggers SocialChanged (including mixed batches).
        let mixed = serde_json::json!({
            "eventType": "Update",
            "data": {
                "presences": [
                    { "puuid": "self-1111", "state": "chat" },
                    { "puuid": "friend-2222", "state": "offline" }
                ]
            }
        });
        assert_eq!(
            classify_ws_social_change("OnJsonApiEvent_chat_v4_presences", &mixed, self_puuid),
            Some("presence")
        );

        // Empty presences array does not emit SocialChanged.
        let empty_presences = serde_json::json!({
            "eventType": "Update",
            "data": { "presences": [] }
        });
        assert_eq!(
            classify_ws_social_change(
                "OnJsonApiEvent_chat_v4_presences",
                &empty_presences,
                self_puuid
            ),
            None
        );

        // Friends, friend requests, and blocklist events require genuine payloads.
        let friend_add = serde_json::json!({
            "eventType": "Create",
            "data": { "friends": [{ "puuid": "f1" }] }
        });
        assert_eq!(
            classify_ws_social_change("OnJsonApiEvent_chat_v4_friends", &friend_add, self_puuid),
            Some("friends")
        );
        let friend_empty = serde_json::json!({
            "eventType": "Update",
            "data": { "friends": [] }
        });
        assert_eq!(
            classify_ws_social_change("OnJsonApiEvent_chat_v4_friends", &friend_empty, self_puuid),
            None
        );

        let req_in = serde_json::json!({
            "eventType": "Create",
            "data": { "requests": [{ "pid": "f2@eu1.pvp.net" }] }
        });
        assert_eq!(
            classify_ws_social_change("OnJsonApiEvent_chat_v4_friendrequests", &req_in, self_puuid),
            Some("friend_requests")
        );

        let blocked_del = serde_json::json!({
            "eventType": "Delete",
            "data": { "blocked": [{ "puuid": "b1" }] }
        });
        assert_eq!(
            classify_ws_social_change("OnJsonApiEvent_chat_v4_blocked", &blocked_del, self_puuid),
            Some("blocklist")
        );

        // Whisper messages are handled directly, not via SocialChanged.
        let whisper = serde_json::json!({
            "eventType": "Create",
            "data": { "messages": [{ "id": "m1", "body": "hi" }] }
        });
        assert_eq!(
            classify_ws_social_change("OnJsonApiEvent_chat_v6_messages", &whisper, self_puuid),
            None
        );
    }

    #[test]
    fn shop_expiry_delay_uses_earliest_positive_offer_duration_with_buffer() {
        let mut shop = ShopSnapshot {
            daily_remaining_secs: 3600,
            featured_bundle: Some(crate::models::ShopBundle {
                bundle_uuid: "b1".into(),
                display_name: "Bundle".into(),
                remaining_secs: 86_400,
                total_vp: None,
                icon_url: None,
            }),
            night_market_remaining_secs: Some(120),
            ..Default::default()
        };
        assert_eq!(
            next_shop_expiry_delay(&shop),
            Some(Duration::from_secs(120 + SHOP_EXPIRY_BUFFER_SECS))
        );

        // Non-positive durations are ignored instead of causing immediate loops.
        shop.night_market_remaining_secs = Some(0);
        assert_eq!(
            next_shop_expiry_delay(&shop),
            Some(Duration::from_secs(3600 + SHOP_EXPIRY_BUFFER_SECS))
        );

        let expired = ShopSnapshot {
            daily_remaining_secs: 0,
            featured_bundle: None,
            night_market_remaining_secs: Some(-5),
            ..Default::default()
        };
        assert_eq!(next_shop_expiry_delay(&expired), None);
    }

    #[test]
    fn silent_static_sync_detects_incomplete_patch_and_stale_reconnect() {
        let now = Instant::now();
        let empty = StaticCatalog::default();
        assert_eq!(
            silent_static_sync_reason(&empty, Some("release-10.01"), false, None, None, now),
            Some(StaticSyncReason::IncompleteCatalog)
        );

        let mut complete = StaticCatalog {
            manifest_id: "m1".into(),
            riot_client_version: "release-10.01".into(),
            ..Default::default()
        };
        complete.agents.insert(
            "a".into(),
            static_data::AgentAsset {
                uuid: "a".into(),
                display_name: "Jett".into(),
                role_name: None,
                display_icon_url: None,
            },
        );
        complete.tiers.insert(
            3,
            static_data::TierAsset {
                tier: 3,
                tier_name: "Iron 1".into(),
                small_icon_url: None,
            },
        );
        complete.skin_levels.insert(
            "s".into(),
            static_data::SkinOfferAsset {
                level_uuid: "s".into(),
                display_name: "Skin".into(),
                content_tier_uuid: None,
                display_icon_url: None,
            },
        );

        // Matching version on first connect does not need an extra silent sync.
        assert_eq!(
            silent_static_sync_reason(
                &complete,
                Some("release-10.01"),
                false,
                None,
                Some(now),
                now
            ),
            None
        );

        // Client version mismatch triggers patch sync.
        assert_eq!(
            silent_static_sync_reason(
                &complete,
                Some("release-10.02"),
                false,
                None,
                Some(now),
                now
            ),
            Some(StaticSyncReason::PatchDetected)
        );

        // Recent attempt is throttled by STATIC_SYNC_MIN_RETRY_GAP.
        assert_eq!(
            silent_static_sync_reason(
                &complete,
                Some("release-10.02"),
                true,
                Some(now),
                Some(now),
                now
            ),
            None
        );

        // Stale reconnect triggers silent sync once past retry gap.
        let later = now + STATIC_SYNC_RECONNECT_MAX_AGE + Duration::from_secs(1);
        assert_eq!(
            silent_static_sync_reason(
                &complete,
                Some("release-10.01"),
                true,
                Some(now),
                Some(now),
                later
            ),
            Some(StaticSyncReason::ReconnectStale)
        );
    }

    async fn spawn_local_http_mock(
        responses: Vec<(u16, &'static str)>,
    ) -> (LockfileData, Arc<AtomicU64>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let count = Arc::new(AtomicU64::new(0));
        let count_bg = Arc::clone(&count);
        tokio::spawn(async move {
            for (status, body) in responses {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                count_bg.fetch_add(1, Ordering::AcqRel);
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let reason = match status {
                    200 => "OK",
                    503 => "Service Unavailable",
                    _ => "Error",
                };
                let reply = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        let lf = LockfileData {
            name: "Riot Client".into(),
            pid: 1,
            port,
            password: "pw".into(),
            protocol: "http".into(),
        };
        (lf, count)
    }

    #[tokio::test]
    async fn whisper_load_and_send_events_handle_errors_and_skip_followup_fetch() {
        // 1. LoadWhisper succeeds with explicit messages array.
        let (lf_ok, _) = spawn_local_http_mock(vec![(
            200,
            r#"{"messages":[{"id":"m1","cid":"c1","puuid":"p1","game_name":"A","game_tag":"EUW","body":"hey","time":1000}]}"#,
        )])
        .await;
        let ev = load_whisper_event(LocalRiotClient::new(lf_ok), "c1".into(), "self").await;
        assert!(
            matches!(ev, RiotEvent::WhisperLoaded { cid, messages } if cid == "c1" && messages.len() == 1)
        );

        // 2. LoadWhisper emits WhisperLoadFailed on HTTP error, missing messages field, or missing lockfile.
        let (lf_err, _) = spawn_local_http_mock(vec![(503, r#"{"error":"down"}"#)]).await;
        let ev = load_whisper_event(LocalRiotClient::new(lf_err), "c2".into(), "self").await;
        assert!(matches!(ev, RiotEvent::WhisperLoadFailed { cid } if cid == "c2"));

        let (lf_malformed, _) =
            spawn_local_http_mock(vec![(200, r#"{"errorCode":"CHAT_DISCONNECTED"}"#)]).await;
        let ev = load_whisper_event(LocalRiotClient::new(lf_malformed), "c3".into(), "self").await;
        assert!(matches!(ev, RiotEvent::WhisperLoadFailed { cid } if cid == "c3"));

        let ev =
            load_whisper_event(Err(local::LocalError::LockfileMissing), "c4".into(), "self").await;
        assert!(matches!(ev, RiotEvent::WhisperLoadFailed { cid } if cid == "c4"));

        // 3. SendWhisper emits WhisperSent and issues ONLY 1 HTTP request (no direct followup GET).
        let (lf_send, req_count) = spawn_local_http_mock(vec![(200, r#"{}"#)]).await;
        let ev =
            send_whisper_event(LocalRiotClient::new(lf_send), "c5".into(), "hello".into()).await;
        assert!(matches!(ev, RiotEvent::WhisperSent { cid } if cid == "c5"));
        assert_eq!(req_count.load(Ordering::Acquire), 1);

        // 4. SendWhisper emits WhisperSendFailed on failure.
        let (lf_send_err, _) = spawn_local_http_mock(vec![(503, r#"{}"#)]).await;
        let ev = send_whisper_event(
            LocalRiotClient::new(lf_send_err),
            "c6".into(),
            "hello".into(),
        )
        .await;
        assert!(
            matches!(ev, RiotEvent::WhisperSendFailed { cid, body, .. } if cid == "c6" && body == "hello")
        );
    }

    #[tokio::test]
    async fn lockfile_guard_emits_failure_events_on_mismatch_and_rotation() {
        let lf_a = LockfileData {
            name: "Riot Client".into(),
            pid: 1,
            port: 1001,
            password: "a".into(),
            protocol: "https".into(),
        };
        let lf_b = LockfileData {
            name: "Riot Client".into(),
            pid: 2,
            port: 1002,
            password: "b".into(),
            protocol: "https".into(),
        };

        // An expected-lockfile mismatch aborts before loading and emits each failure event.
        let ev = run_lockfile_guarded(
            Some(lf_a.clone()),
            || Ok(lf_b.clone()),
            || RiotEvent::FriendsFailed,
            |_| async { RiotEvent::FriendsLoaded(Vec::new()) },
        )
        .await;
        assert!(matches!(ev, RiotEvent::FriendsFailed));

        let ev = run_lockfile_guarded(
            Some(lf_a.clone()),
            || Ok(lf_b.clone()),
            || RiotEvent::WhisperLoadFailed { cid: "c1".into() },
            |_| async {
                RiotEvent::WhisperLoaded {
                    cid: "c1".into(),
                    messages: Vec::new(),
                }
            },
        )
        .await;
        assert!(matches!(ev, RiotEvent::WhisperLoadFailed { cid } if cid == "c1"));

        let ev = run_lockfile_guarded(
            Some(lf_a.clone()),
            || Ok(lf_b.clone()),
            || RiotEvent::BlocklistFailed,
            |_| async { RiotEvent::BlocklistLoaded(Vec::new()) },
        )
        .await;
        assert!(matches!(ev, RiotEvent::BlocklistFailed));

        let ev = run_lockfile_guarded(
            Some(lf_a.clone()),
            || Ok(lf_b.clone()),
            || RiotEvent::FriendRequestsFailed { status_code: None },
            |_| async { RiotEvent::FriendRequestsLoaded(Vec::new()) },
        )
        .await;
        assert!(matches!(
            ev,
            RiotEvent::FriendRequestsFailed { status_code: None }
        ));

        // Rotation while the read is in flight discards the stale result and emits the failure.
        let calls = std::cell::Cell::new(0);
        let rotating = || {
            let n = calls.get();
            calls.set(n + 1);
            Ok(if n == 0 { lf_a.clone() } else { lf_b.clone() })
        };
        let ev = run_lockfile_guarded(
            None,
            rotating,
            || RiotEvent::BlocklistFailed,
            |_| async { RiotEvent::BlocklistLoaded(Vec::new()) },
        )
        .await;
        assert!(matches!(ev, RiotEvent::BlocklistFailed));
        assert_eq!(calls.get(), 2);

        // A stable lockfile returns the loaded event.
        let stable = || Ok(lf_a.clone());
        let ev = run_lockfile_guarded(
            Some(lf_a.clone()),
            stable,
            || RiotEvent::BlocklistFailed,
            |_| async { RiotEvent::BlocklistLoaded(Vec::new()) },
        )
        .await;
        assert!(matches!(ev, RiotEvent::BlocklistLoaded(_)));
    }

    #[test]
    fn db_write_job_serializes_dodge_and_match_writes_with_generation_tracking() {
        let storage = Arc::new(Mutex::new(Storage::open_in_memory().unwrap()));
        storage
            .lock()
            .unwrap()
            .observe_player("p-1", "Alpha", "EUW", false, 100, true)
            .unwrap();
        let dir_gen = Arc::new(AtomicU64::new(0));
        let match_gen = Arc::new(AtomicU64::new(0));

        // 1. SetDodge advances applied_dir_gen and returns DirectoriesLoaded with the dodged player.
        let evs = run_db_write_job(
            &storage,
            &dir_gen,
            &match_gen,
            DbWriteJob::SetDodge {
                puuid: "p-1".into(),
                note: "troll".into(),
                timestamp: 200,
                mutation_gen: 1,
            },
        );
        assert_eq!(dir_gen.load(Ordering::Acquire), 1);
        assert_eq!(evs.len(), 1);
        assert!(matches!(
            &evs[0],
            RiotEvent::DirectoriesLoaded {
                applied_mutation_gen: 1,
                dodged_players,
                ..
            } if dodged_players.len() == 1 && dodged_players[0].dodge.as_ref().unwrap().note == "troll"
        ));

        // 2. RemoveDodge advances applied_dir_gen and clears dodged_players.
        let evs = run_db_write_job(
            &storage,
            &dir_gen,
            &match_gen,
            DbWriteJob::RemoveDodge {
                puuid: "p-1".into(),
                mutation_gen: 2,
            },
        );
        assert_eq!(dir_gen.load(Ordering::Acquire), 2);
        assert!(matches!(
            &evs[0],
            RiotEvent::DirectoriesLoaded {
                applied_mutation_gen: 2,
                dodged_players,
                ..
            } if dodged_players.is_empty()
        ));

        // 3. UpsertRecordedMatch with refresh_list=true emits RecordedMatchesSynced with write_gen.
        let mut rec = RecordedMatch {
            match_id: "m-1".into(),
            self_puuid: "p-self".into(),
            started_at: 300,
            ..Default::default()
        };
        let evs = run_db_write_job(
            &storage,
            &dir_gen,
            &match_gen,
            DbWriteJob::UpsertRecordedMatch {
                record: Box::new(rec.clone()),
                refresh_list: true,
                write_gen: 5,
            },
        );
        assert_eq!(match_gen.load(Ordering::Acquire), 5);
        assert!(matches!(
            &evs[0],
            RiotEvent::RecordedMatchesSynced {
                applied_write_gen: 5,
                matches,
            } if matches.len() == 1 && matches[0].match_id == "m-1"
        ));

        // 4. FinalizeRecordedMatches persists finalized fields and advances write_gen.
        rec.finalized = true;
        rec.outcome = crate::models::MatchOutcome::Win;
        let evs = run_db_write_job(
            &storage,
            &dir_gen,
            &match_gen,
            DbWriteJob::FinalizeRecordedMatches {
                records: vec![rec],
                write_gen: 6,
            },
        );
        assert_eq!(match_gen.load(Ordering::Acquire), 6);
        assert!(matches!(
            &evs[0],
            RiotEvent::RecordedMatchesSynced {
                applied_write_gen: 6,
                matches,
            } if matches.len() == 1
                && matches[0].finalized
                && matches[0].outcome == crate::models::MatchOutcome::Win
        ));

        // 5. ShrinkMemory completes cleanly.
        let evs = run_db_write_job(
            &storage,
            &dir_gen,
            &match_gen,
            DbWriteJob::ShrinkMemory {
                read_storage: Arc::clone(&storage),
            },
        );
        assert!(evs.is_empty());
    }

    #[test]
    fn build_pregame_and_coregame_snapshots_batch_lookup_roster_records() {
        let storage = Arc::new(Mutex::new(Storage::open_in_memory().unwrap()));
        {
            let mut db = storage.lock().unwrap();
            db.observe_player("P-Alpha", "OldName", "EUW", false, 100, true)
                .unwrap();
            db.observe_player("P-Alpha", "NewName", "EUW", false, 200, true)
                .unwrap();
            db.set_dodge("P-Alpha", "grief", 210).unwrap();
            db.observe_player("p-beta", "Beta", "NA1", true, 220, true)
                .unwrap();
        }
        let mmr_cache = MmrTtlCache::default();
        let parties = HashMap::new();

        let pg = api::PregameMatchResponse {
            id: "pg-1".into(),
            map_id: "Ascent".into(),
            mode: "Bomb".into(),
            provisioning_flow_id: "Matchmaking".into(),
            game_pod_id: String::new(),
            queue_id: "competitive".into(),
            ally_team: Some(api::PregameTeam {
                team_id: "Blue".into(),
                players: vec![
                    api::PregamePlayer {
                        subject: "p-alpha".into(),
                        character_id: "sova".into(),
                        character_selection_state: "locked".into(),
                        player_identity: api::RawPlayerIdentity {
                            account_level: 100,
                            incognito: false,
                            hide_account_level: false,
                        },
                    },
                    api::PregamePlayer {
                        subject: "P-BETA".into(),
                        character_id: "jett".into(),
                        character_selection_state: "selected".into(),
                        player_identity: api::RawPlayerIdentity {
                            account_level: 50,
                            incognito: true,
                            hide_account_level: false,
                        },
                    },
                ],
            }),
            enemy_team_size: 5,
            enemy_team_lock_count: 2,
            enemy_team: None,
        };
        let pg_snap = build_pregame_snapshot(&pg, "p-alpha", &mmr_cache, &storage, &parties);
        assert_eq!(pg_snap.players.len(), 2);
        let alpha = pg_snap.players[0].record.as_ref().unwrap();
        assert_eq!(alpha.riot_id(), "NewName#EUW");
        assert_eq!(alpha.previous_aliases.len(), 1);
        assert_eq!(alpha.dodge.as_ref().unwrap().note, "grief");
        assert_eq!(
            pg_snap.players[1].record.as_ref().unwrap().riot_id(),
            "Beta#NA1"
        );

        let cg = api::CoreGameMatchResponse {
            match_id: "cg-1".into(),
            map_id: "Ascent".into(),
            mode_id: "Bomb".into(),
            provisioning_flow: "Matchmaking".into(),
            game_pod_id: String::new(),
            players: vec![
                api::CoreGamePlayer {
                    subject: "p-alpha".into(),
                    team_id: "Blue".into(),
                    character_id: "sova".into(),
                    is_coach: false,
                    is_associated: true,
                    player_identity: api::RawPlayerIdentity {
                        account_level: 100,
                        incognito: false,
                        hide_account_level: false,
                    },
                },
                api::CoreGamePlayer {
                    subject: "P-BETA".into(),
                    team_id: "Red".into(),
                    character_id: "jett".into(),
                    is_coach: false,
                    is_associated: true,
                    player_identity: api::RawPlayerIdentity {
                        account_level: 50,
                        incognito: true,
                        hide_account_level: false,
                    },
                },
            ],
        };
        let cg_snap = build_coregame_snapshot(
            &cg,
            "p-alpha",
            "competitive",
            &mmr_cache,
            &storage,
            &parties,
        );
        assert_eq!(cg_snap.players.len(), 2);
        assert_eq!(
            cg_snap.players[0].record.as_ref().unwrap().riot_id(),
            "NewName#EUW"
        );
        assert_eq!(
            cg_snap.players[1].record.as_ref().unwrap().riot_id(),
            "Beta#NA1"
        );
    }

    #[test]
    fn archive_local_chat_messages_batches_privacy_and_updates_stale_incognito() {
        let storage = Arc::new(Mutex::new(Storage::open_in_memory().unwrap()));
        {
            let mut db = storage.lock().unwrap();
            db.observe_player("p-a", "Alpha", "EUW", false, 100, true)
                .unwrap();
            db.observe_player("p-b", "Beta", "EUW", true, 100, true)
                .unwrap();
        }
        let msgs: Vec<local::LocalChatMessage> = serde_json::from_value(serde_json::json!([
            {
                "id": "cm-1",
                "cid": "11111111-1111-1111-1111-111111111111-blue@ares-coregame.eu1.pvp.net",
                "puuid": "P-A",
                "game_name": "Alpha",
                "game_tag": "EUW",
                "body": "gl hf",
                "time": 1_700_000_001_000_i64,
                "type": "groupchat"
            },
            {
                "id": "cm-2",
                "cid": "11111111-1111-1111-1111-111111111111-blue@ares-coregame.eu1.pvp.net",
                "puuid": "p-b",
                "game_name": "Beta",
                "game_tag": "EUW",
                "body": "ready",
                "time": 1_700_000_002_000_i64,
                "type": "groupchat"
            }
        ]))
        .unwrap();

        let count = archive_local_chat_messages(&storage, &msgs, "p-self", None);
        assert_eq!(count, 2);

        // Update p-a to incognito = true and re-archive: stale false must be corrected.
        storage
            .lock()
            .unwrap()
            .observe_player("p-a", "Alpha", "EUW", true, 200, true)
            .unwrap();
        let updated = archive_local_chat_messages(&storage, &msgs, "p-self", None);
        assert_eq!(updated, 1);

        let db = storage.lock().unwrap();
        let (_, rows) = db
            .query_chat_messages_scoped(
                &crate::storage::ChatSearchQuery {
                    sort: crate::storage::ChatSort::Oldest,
                    limit: 10,
                    ..Default::default()
                },
                false,
                None,
            )
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "cm-1");
        assert_eq!(rows[0].sender_incognito, Some(true));
        assert_eq!(rows[1].id, "cm-2");
        assert_eq!(rows[1].sender_incognito, Some(true));
    }

    #[test]
    fn save_names_hydrates_recorded_matches_dynamically_from_players() {
        let mut db = Storage::open_in_memory().unwrap();
        let rec = RecordedMatch {
            match_id: "m-post".into(),
            self_puuid: "p-self".into(),
            self_riot_id: "Self#EUW".into(),
            map_id: "Ascent".into(),
            queue_id: "competitive".into(),
            finalized: true,
            started_at: 1_700_000_000,
            players: vec![
                crate::models::RecordedMatchPlayer {
                    puuid: "p-incog".into(),
                    riot_id: None,
                    incognito: Some(true),
                    hide_account_level: None,
                    account_level: None,
                    team: TeamSide::Blue,
                    role: ParticipantRole::Player,
                    is_self: false,
                    character_id: String::new(),
                    recorded_tier: None,
                    recorded_rr: None,
                    kills: None,
                    deaths: None,
                    assists: None,
                    party_id: None,
                },
                crate::models::RecordedMatchPlayer {
                    puuid: "p-known".into(),
                    riot_id: Some("Existing#EUW".into()),
                    incognito: Some(false),
                    hide_account_level: None,
                    account_level: None,
                    team: TeamSide::Red,
                    role: ParticipantRole::Player,
                    is_self: false,
                    character_id: String::new(),
                    recorded_tier: None,
                    recorded_rr: None,
                    kills: None,
                    deaths: None,
                    assists: None,
                    party_id: None,
                },
            ],
            ..Default::default()
        };
        db.upsert_recorded_match(&rec).unwrap();

        // Live match observes blank incognito entry first; retry later supplies DisplayName.
        let blank_entries = [api::NameServiceEntry {
            subject: "p-incog".into(),
            display_name: "   ".into(),
            game_name: String::new(),
            tag_line: String::new(),
        }];
        let flags = HashMap::from([("p-incog".to_string(), Some(true))]);
        let initial = save_names(&mut db, &blank_entries, &flags, true);
        assert_eq!(initial.len(), 1);
        assert!(initial[0].game_name.is_empty());
        assert!(initial[0].last_incognito);
        assert_eq!(
            db.list_recorded_matches(10).unwrap()[0].players[0].riot_id,
            None
        );

        let postgame_entries = [api::NameServiceEntry {
            subject: "p-incog".into(),
            display_name: "Resolved#NA1".into(),
            game_name: "  ".into(),
            tag_line: String::new(),
        }];
        let resolved = save_names(&mut db, &postgame_entries, &HashMap::new(), true);
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].riot_id(), "Resolved#NA1");
        assert!(resolved[0].last_incognito);

        // Storage::list_recorded_matches dynamically hydrates missing names from players
        // while preserving already-recorded Riot IDs.
        let hydrated = db.list_recorded_matches(10).unwrap();
        assert_eq!(hydrated.len(), 1);
        assert_eq!(
            hydrated[0].players[0].riot_id.as_deref(),
            Some("Resolved#NA1")
        );
        assert_eq!(
            hydrated[0].players[1].riot_id.as_deref(),
            Some("Existing#EUW")
        );
    }

    fn test_auth() -> RiotSessionAuth {
        RiotSessionAuth {
            access_token: "token".into(),
            entitlements_jwt: "jwt".into(),
            client_version: "09.09.00.1234567".into(),
            client_platform: RiotSessionAuth::default_client_platform_b64(),
            region: "eu".into(),
            shard: "eu".into(),
            self_puuid: "p-self".into(),
            base_url_override: None,
        }
    }

    #[test]
    fn ws_presence_phase_changes_only_wake_once_per_transition() {
        let mut last_phase = None;
        let mut parsed = local::ParsedPresence {
            session_loop_state: Some("MENUS".into()),
            ..Default::default()
        };
        assert!(record_ws_presence_phase(&mut last_phase, &parsed));
        assert_eq!(last_phase, Some(GamePhase::Menu));
        assert!(!record_ws_presence_phase(&mut last_phase, &parsed));

        parsed.session_loop_state = Some("INGAME".into());
        assert!(record_ws_presence_phase(&mut last_phase, &parsed));
        assert_eq!(last_phase, Some(GamePhase::InGame));
        assert!(!record_ws_presence_phase(&mut last_phase, &parsed));
    }

    #[test]
    fn queue_id_clears_when_leaving_live_match_for_lobby_phases() {
        let in_queue = GamePhase::InQueue {
            queue_id: "competitive".into(),
            party_size: None,
        };
        for (from, to) in [
            (GamePhase::PreGame, GamePhase::PostGame),
            (GamePhase::InGame, GamePhase::Menu),
            (GamePhase::InGame, in_queue.clone()),
        ] {
            let mut queue_id = "competitive".to_string();
            apply_queue_clear_for_transition(&mut queue_id, &from, &to);
            assert!(queue_id.is_empty(), "expected clear for {from:?} -> {to:?}");
        }
        for (from, to) in [
            (GamePhase::PreGame, GamePhase::InGame),
            (
                GamePhase::Menu,
                GamePhase::InQueue {
                    queue_id: "unrated".into(),
                    party_size: None,
                },
            ),
            (GamePhase::InGame, GamePhase::PreGame),
        ] {
            let mut queue_id = "competitive".to_string();
            apply_queue_clear_for_transition(&mut queue_id, &from, &to);
            assert_eq!(queue_id, "competitive");
        }
    }

    #[test]
    fn bootstrap_phase_prefers_glz_live_state_and_uses_presence_only_for_queue() {
        let in_queue = GamePhase::InQueue {
            queue_id: "competitive".into(),
            party_size: Some((2, 5)),
        };
        assert_eq!(
            resolve_bootstrap_phase(Some("PREGAME"), Some(GamePhase::InGame)),
            GamePhase::PreGame
        );
        assert_eq!(
            resolve_bootstrap_phase(Some("INGAME"), Some(in_queue.clone())),
            GamePhase::InGame
        );
        assert_eq!(
            resolve_bootstrap_phase(Some("MENUS"), Some(in_queue.clone())),
            in_queue
        );
        assert_eq!(
            resolve_bootstrap_phase(None, Some(in_queue.clone())),
            in_queue
        );
        assert_eq!(
            resolve_bootstrap_phase(Some("MENUS"), Some(GamePhase::PreGame)),
            GamePhase::Menu
        );
        assert_eq!(resolve_bootstrap_phase(None, None), GamePhase::Menu);
    }

    #[test]
    fn self_valorant_presence_extracts_active_presence_only() {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(
            r#"{"sessionLoopState":"MENUS","partyState":"MATCHMAKING","queueId":"competitive"}"#,
        );
        let presences = vec![
            presence("p-self", "valorant", "mobile", Some(&b64)),
            presence("p-other", "valorant", "chat", Some(&b64)),
            presence("p-self", "valorant", "chat", Some(&b64)),
        ];
        let parsed = self_valorant_presence(&presences, "P-SELF").unwrap();
        assert_eq!(parsed.queue_id.as_deref(), Some("competitive"));
        assert!(self_valorant_presence(&presences[..2], "p-self").is_none());
    }

    #[test]
    fn season_merge_preserves_existing_metadata_when_refresh_is_incomplete() {
        let mut seasons = SeasonMetadata {
            active_act_id: Some("act-a".into()),
            season_names: HashMap::from([("act-a".to_string(), "Act A".to_string())]),
            ..Default::default()
        };
        let mut incomplete = SeasonMetadata::default();
        incomplete
            .season_names
            .insert("stale".to_string(), "Stale".to_string());
        assert!(!merge_seasons(&mut seasons, incomplete));
        assert_eq!(seasons.active_act_id.as_deref(), Some("act-a"));
        assert_eq!(seasons.season_names.len(), 1);

        let complete = SeasonMetadata {
            active_act_id: Some("act-b".into()),
            ..Default::default()
        };
        assert!(merge_seasons(&mut seasons, complete));
        assert_eq!(seasons.active_act_id.as_deref(), Some("act-b"));
    }

    #[test]
    fn season_retry_is_throttled_to_thirty_seconds_until_active_act_exists() {
        let now = Instant::now();
        assert!(!should_retry_seasons(Some("act"), None, now));
        assert!(should_retry_seasons(None, None, now));
        assert!(!should_retry_seasons(None, Some(now), now));
        assert!(!should_retry_seasons(
            None,
            Some(now),
            now + Duration::from_secs(29)
        ));
        assert!(should_retry_seasons(
            None,
            Some(now),
            now + Duration::from_secs(30)
        ));
    }

    #[test]
    fn shooter_log_info_updates_auth_fields_and_invalidates_seasons() {
        let mut auth = test_auth();
        let mut seasons = SeasonMetadata {
            active_act_id: Some("act-old".into()),
            ..Default::default()
        };
        let info = ShooterLogInfo {
            region: Some("na".into()),
            shard: Some("na".into()),
            client_version: Some("10.01.00.9999999".into()),
        };
        assert!(apply_shooter_log_info(&info, &mut auth, &mut seasons));
        assert_eq!(auth.region, "na");
        assert_eq!(auth.shard, "na");
        assert_eq!(auth.client_version, "10.01.00.9999999");
        assert!(seasons.active_act_id.is_none());

        seasons.active_act_id = Some("act-new".into());
        assert!(!apply_shooter_log_info(&info, &mut auth, &mut seasons));
        assert_eq!(seasons.active_act_id.as_deref(), Some("act-new"));

        let empty = ShooterLogInfo::default();
        assert!(!apply_shooter_log_info(&empty, &mut auth, &mut seasons));
        assert_eq!(auth.region, "na");
    }

    #[test]
    fn pending_match_finalization_skips_only_the_active_glz_match() {
        let rec = RecordedMatch {
            match_id: "match-active".into(),
            self_puuid: "p-self".into(),
            started_at: Utc::now().timestamp(),
            ..Default::default()
        };
        assert!(pending_match_needs_finalization(&rec, "p-self", None));
        assert!(pending_match_needs_finalization(
            &rec,
            "p-self",
            Some("other-match")
        ));
        assert!(!pending_match_needs_finalization(
            &rec,
            "p-self",
            Some("MATCH-ACTIVE")
        ));
        assert!(!pending_match_needs_finalization(&rec, "p-other", None));
        let mut finalized = rec.clone();
        finalized.finalized = true;
        assert!(!pending_match_needs_finalization(
            &finalized, "p-self", None
        ));
    }

    #[test]
    fn finalize_recorded_match_in_db_inserts_minimal_row_when_snapshot_missing() {
        let mut db = Storage::open_in_memory().unwrap();
        let raw = serde_json::json!({
            "matchInfo": {
                "matchId": "m-late",
                "mapId": "/Game/Maps/Ascent/Ascent",
                "queueID": "competitive",
                "gameStartMillis": 1_700_000_000_000_i64,
                "completionState": "Completed"
            },
            "players": [{
                "subject": "p-self",
                "teamId": "Blue",
                "characterId": "sova",
                "stats": { "kills": 18, "deaths": 12, "assists": 7 }
            }],
            "teams": [
                { "teamId": "Blue", "won": true, "roundsWon": 13 },
                { "teamId": "Red", "won": false, "roundsWon": 9 }
            ]
        })
        .to_string();

        let rec = finalize_recorded_match_in_db(&mut db, "m-late", "p-self", raw.as_bytes())
            .expect("missing snapshot should still finalize");
        assert_eq!(rec.match_id, "m-late");
        assert_eq!(rec.self_puuid, "p-self");
        assert_eq!(rec.map_id, "/Game/Maps/Ascent/Ascent");
        assert_eq!(rec.queue_id, "competitive");
        assert_eq!(rec.started_at, 1_700_000_000);
        assert!(rec.finalized);
        assert_eq!(rec.outcome, crate::models::MatchOutcome::Win);
        assert_eq!(rec.ally_rounds, Some(13));
        assert_eq!(rec.enemy_rounds, Some(9));
        assert_eq!(rec.self_kills, Some(18));
        assert_eq!(rec.self_deaths, Some(12));
        assert_eq!(rec.self_assists, Some(7));

        let stored = db.list_recorded_matches(10).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].match_id, "m-late");
        assert_eq!(stored[0].map_id, "/Game/Maps/Ascent/Ascent");
        assert_eq!(stored[0].queue_id, "competitive");
        assert_eq!(stored[0].started_at, 1_700_000_000);
        assert!(stored[0].finalized);
        assert_eq!(stored[0].outcome, crate::models::MatchOutcome::Win);
    }

    #[test]
    fn apply_finalized_details_backfills_queue_id_and_start_time() {
        let raw = serde_json::json!({
            "matchInfo": {
                "matchId": "m-1",
                "queueID": "competitive",
                "gameStartMillis": 1_700_000_000_000_i64,
                "completionState": "Completed"
            },
            "players": [{
                "subject": "p-self",
                "teamId": "Blue",
                "characterId": "sova",
                "stats": { "kills": 5, "deaths": 3, "assists": 2 }
            }]
        });
        let mut rec = RecordedMatch {
            match_id: "m-1".into(),
            self_puuid: "p-self".into(),
            started_at: 42,
            ..Default::default()
        };
        assert!(apply_finalized_details(
            &mut rec,
            raw.to_string().as_bytes()
        ));
        assert_eq!(rec.queue_id, "competitive");
        assert_eq!(rec.started_at, 1_700_000_000);
        assert!(rec.finalized);

        let mut existing = RecordedMatch {
            match_id: "m-1".into(),
            self_puuid: "p-self".into(),
            queue_id: "custom".into(),
            started_at: 1_700_000_000,
            ..Default::default()
        };
        assert!(apply_finalized_details(
            &mut existing,
            raw.to_string().as_bytes()
        ));
        assert_eq!(existing.queue_id, "custom");
        assert_eq!(existing.started_at, 1_700_000_000);
    }
}
