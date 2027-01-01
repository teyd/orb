use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use rune::{Image, ImageCache, TextEdit};
use tokio::sync::mpsc;

use crate::config::ConfigFile;
use crate::models::{
    AliasObservation, AppSettings, DodgeEntry, ExternalTool, FriendEntry, FriendStatus, GamePhase,
    MatchOutcome, MatchSummary, NightMarketOffer, ParticipantRole, PlayerRecord, ProjectedIdentity,
    RankInfo, RecordedMatch, RecordedMatchPlayer, SelectionState, ShopBundle,
    ShopOfferItem, ShopSnapshot, TeamSide, TwitchStreamInfo, WalletBalances, WindowMaterial,
};
use crate::platform;
use crate::riot::static_data::StaticCatalog;
use crate::riot::{LiveMatchSnapshot, RiotCommand, RiotEvent, RosterPlayer};
use crate::storage::Storage;

/// Use Rune's clock so late frames skip missed seconds and headless replays stay deterministic.
#[derive(Clone, Copy)]
pub struct RetryBanner {
    pub seconds: u64,
    deadline: Option<f64>,
}

impl RetryBanner {
    fn new(seconds: u64) -> Self {
        Self {
            seconds,
            deadline: None,
        }
    }

    pub fn tick(&mut self, now: f64) -> Option<f64> {
        let deadline = *self.deadline.get_or_insert(now + self.seconds as f64);
        self.seconds = (deadline - now).ceil() as u64;
        (self.seconds > 0).then(|| deadline - (self.seconds - 1) as f64)
    }
}

#[test]
fn retry_banner_tracks_deadline_and_skips_late_frames() {
    let mut banner = RetryBanner::new(60);
    assert_eq!(banner.tick(10.25), Some(11.25));
    assert_eq!(banner.seconds, 60);
    assert_eq!(banner.tick(11.25), Some(12.25));
    assert_eq!(banner.seconds, 59);
    assert_eq!(banner.tick(69.75), Some(70.25));
    assert_eq!(banner.seconds, 1);
    assert_eq!(banner.tick(70.25), None);
    assert_eq!(banner.seconds, 0);
    assert_eq!(RetryBanner::new(0).tick(1.0), None);
}

fn load_png_dir<K: Eq + std::hash::Hash>(
    cache: &ImageCache,
    dir: &std::path::Path,
    size: f32,
    wait_sync: bool,
    target: &mut HashMap<K, Image>,
    parse_key: impl Fn(&str) -> Option<K>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("png")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && let Some(key) = parse_key(stem)
            && let std::collections::hash_map::Entry::Vacant(e) = target.entry(key)
        {
            let img = cache.file_scaled(&path, size, 2.0);
            if wait_sync {
                let _ = img.wait();
            }
            e.insert(img);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Route {
    #[default]
    LiveMatch,
    MatchHistory,
    DodgeList,
    PlayersHistory,
    Shop,
    Friends,
    Chat,
    Blocklist,
    Settings,
}

#[derive(Debug, Clone)]
pub struct ActiveWhisperState {
    pub puuid: String,
    pub cid: String,
    pub riot_id: String,
    pub messages: Vec<crate::models::WhisperMessage>,
    pub draft: TextEdit,
    pub loading: bool,
    pub sending: bool,
    pub send_error: Option<String>,
    pub read_failed: bool,
    pub read_len: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    General,
    Appearance,
    Privacy,
    Features,
    ExternalLinks,
    DiagnosticsAbout,
}

impl SettingsCategory {
    pub const ALL: [Self; 6] = [
        Self::General,
        Self::Appearance,
        Self::Privacy,
        Self::Features,
        Self::ExternalLinks,
        Self::DiagnosticsAbout,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Privacy => "Privacy",
            Self::Features => "Features",
            Self::ExternalLinks => "External Links",
            Self::DiagnosticsAbout => "Diagnostics & About",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryFilterFacet {
    Player,
    Server,
    Rr,
    Assists,
    Deaths,
    AnyAgent,
    Date,
    Season,
    Map,
    Queue,
    Outcome,
    Account,
    MyAgent,
    AllyAgent,
    EnemyAgent,
    Dodge,
    Party,
    Kd,
    Kills,
    ScoreDiff,
    Overtime,
}

impl HistoryFilterFacet {
    pub fn label(self) -> &'static str {
        match self {
            Self::Player => "Player",
            Self::Server => "Server",
            Self::Rr => "RR change",
            Self::Assists => "Assists",
            Self::Deaths => "Deaths",
            Self::AnyAgent => "Any agent",
            Self::Date => "Date range",
            Self::Season => "Act / Season",
            Self::Map => "Map",
            Self::Queue => "Queue",
            Self::Outcome => "Outcome",
            Self::Account => "Account",
            Self::MyAgent => "My Agent",
            Self::AllyAgent => "Ally Agent",
            Self::EnemyAgent => "Enemy Agent",
            Self::Dodge => "Dodge flagged",
            Self::Party => "Party size",
            Self::Kd => "K/D ratio",
            Self::Kills => "Kills",
            Self::ScoreDiff => "Score difference",
            Self::Overtime => "Overtime",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryFilterStep {
    Views,
    Edit(usize, HistoryFilterFacet),
    Facets,
    PickValues(HistoryFilterFacet),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Breakdown {
    #[default]
    Recent,
    Agents,
    Maps,
}

#[derive(Debug, Clone)]
pub struct InspectorState {
    pub puuid: String,
    pub generation: u64,
    pub loading: bool,
    pub loaded_count: usize,
    pub total_count: usize,
    pub matches: Vec<MatchSummary>,
    pub breakdown: Breakdown,
    pub older: Vec<MatchSummary>,
    pub page_start: usize,
    pub page_size: usize,
    pub expanded_match_id: Option<String>,
    pub rate_limited_secs: Option<u64>,
    pub note_draft: TextEdit,
    pub open_in_open: bool,
    pub encounters: Vec<RecordedMatch>,
}

impl InspectorState {
    pub fn sample(&self, now: i64) -> Vec<&MatchSummary> {
        self.matches
            .iter()
            .chain(&self.older)
            .filter(|m| (now - 90 * 86400..=now).contains(&m.started_at))
            .collect()
    }

    pub fn new(puuid: String, generation: u64, dodge: Option<&DodgeEntry>) -> Self {
        let note_text = dodge.map(|d| d.note.clone()).unwrap_or_default();
        Self {
            puuid,
            generation,
            loading: true,
            loaded_count: 0,
            total_count: 0,
            matches: Vec::new(),
            breakdown: Breakdown::Recent,
            older: Vec::new(),
            page_start: 0,
            page_size: 10,
            expanded_match_id: None,
            rate_limited_secs: None,
            note_draft: TextEdit::new(note_text),
            open_in_open: false,
            encounters: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolEditorState {
    pub editing_id: Option<String>,
    pub name_edit: TextEdit,
    pub url_edit: TextEdit,
    pub match_edit: TextEdit,
    pub enabled: bool,
}

pub struct AppState {
    pub cmd_tx: Option<mpsc::UnboundedSender<RiotCommand>>,
    pub events: Option<Arc<Mutex<Vec<RiotEvent>>>>,
    pub waker: Option<rune::Waker>,
    pub services_started: bool,
    pub directory_mutation_gen: u64,
    pub match_write_gen: u64,

    /// Off-thread Rune image decoder & pre-resolved icon handles (zero file I/O in `view()`).
    pub image_cache: Option<ImageCache>,
    pub agent_images: HashMap<String, Image>,
    pub tier_images: HashMap<u32, Image>,
    pub shop_images: HashMap<String, Image>,
    pub map_images: HashMap<String, Image>,

    pub shop: Option<ShopSnapshot>,
    pub(super) sync: super::sync::SyncState,
    pub shop_status: ShopStatus,
    pub friends: Vec<FriendEntry>,
    pub friends_status: FriendsStatus,
    pub friends_search_edit: TextEdit,
    pub friends_offline_open: bool,
    pub active_whisper: Option<ActiveWhisperState>,
    pub whisper_drafts: HashMap<String, TextEdit>,
    pub blocked_players: Vec<crate::models::BlockedPlayer>,
    pub blocklist_status: FriendsStatus,
    pub block_input: TextEdit,
    pub block_pending: bool,
    pub roster_block: Option<RosterBlock>,
    pub optimistic_unblocks: HashMap<String, (usize, crate::models::BlockedPlayer)>,
    pub optimistic_roster_block: Option<(String, Option<(usize, crate::models::BlockedPlayer)>)>,
    pub optimistic_friend_requests: HashMap<String, (usize, crate::models::FriendRequest)>,
    pub optimistic_party_accessibility: Option<crate::models::PartyAccessibility>,
    pub block_search: TextEdit,
    pub chat_messages: Vec<crate::models::ChatMessageRecord>,
    /// Full unfiltered pool backing fixture scenes so search/filter toggles behave realistically.
    pub chat_fixture_pool: Vec<crate::models::ChatMessageRecord>,
    pub chat_total_count: usize,
    pub chat_search_edit: TextEdit,
    pub chat_channel_filter: Vec<crate::models::ChatChannel>,
    pub chat_only_self: bool,
    pub chat_sort: crate::storage::ChatSort,
    pub chat_query_gen: u64,
    pub chat_query_failed: bool,
    pub chat_loading_more: bool,

    pub settings: AppSettings,
    pub applied_backdrop: Option<WindowMaterial>,
    pub applied_transparent: bool,
    pub route: Route,
    pub settings_category: SettingsCategory,

    pub phase: GamePhase,
    pub self_puuid: Option<String>,
    pub self_riot_id: Option<String>,
    pub self_level: Option<u32>,
    pub self_current_rank: Option<RankInfo>,
    pub self_peak_rank: Option<RankInfo>,
    pub self_recent_matches: Vec<MatchSummary>,

    pub live_match: Option<LiveMatchSnapshot>,
    pub twitch_streams: HashMap<String, TwitchStreamInfo>,
    pub twitch_checked_keys: HashSet<String>,
    pub catalog: StaticCatalog,
    pub inspector: Option<InspectorState>,
    pub next_inspector_gen: u64,

    pub dodged_players: Vec<PlayerRecord>,
    pub all_players: Vec<PlayerRecord>,
    pub recorded_matches: Vec<RecordedMatch>,
    pub history_filtered_matches: Option<Vec<RecordedMatch>>,
    pub history_stats: Option<crate::filter::HistoryAggregateStats>,
    pub history_domains: crate::filter::HistoryDomains,
    pub history_relax: Option<usize>,
    pub history_failed: bool,
    pub history_sort: crate::filter::HistorySort,
    pub history_rules: Vec<crate::filter::FilterRule>,
    pub history_query_gen: u64,
    pub history_insights_tab: bool,
    pub history_insights: Option<crate::models::HistoryInsights>,
    pub history_insights_gen: u64,
    pub history_insights_loading: bool,
    pub history_insights_failed: bool,
    pub insights_expand_maps: bool,
    pub insights_expand_agents: bool,
    pub insights_expand_teammates: bool,
    pub insights_drill_return: Option<(Vec<crate::filter::FilterRule>, String)>,
    pub history_popover: Option<HistoryFilterStep>,
    pub history_popover_search: TextEdit,
    pub selected_recorded_match: Option<String>,
    pub history_search_edit: TextEdit,
    pub search_edit: TextEdit,
    pub players_renamed_only: bool,

    // 0.9.3: Account Penalties, Friend Requests, Party Control, and Whisper -> Inspector jump
    pub account_penalties: Vec<crate::models::AccountPenalty>,
    pub penalties_unverified: bool,
    pub penalties_expanded: bool,
    pub friend_requests: Vec<crate::models::FriendRequest>,
    pub friend_requests_open: bool,
    pub friend_requests_status: FriendsStatus,
    pub friend_request_input: TextEdit,
    pub friend_request_error: Option<String>,
    pub friend_request_pending_pids: HashSet<String>,
    pub friend_request_sending: bool,
    pub whisper_inspector_return: bool,
    pub valorant_active: bool,
    pub party: Option<crate::models::PartyState>,
    pub party_loading: bool,
    pub party_error: Option<String>,
    pub party_manage_open: bool,
    pub party_join_open: bool,
    pub party_join_input: TextEdit,
    pub party_join_confirm_leave: bool,
    pub party_busy: bool,
    pub party_invited_puuids: HashSet<String>,
    pub party_inviting_puuids: HashSet<String>,

    pub tool_editor: Option<ToolEditorState>,
    pub tool_sortable: rune_kit::SortableState,
    pub batch_open_menu: Option<String>,
    pub toast_message: Option<String>,
    pub toast_shown_at: Option<f64>,
    pub undo_dodge: Option<DodgeEntry>,
    pub rate_limit_banner: Option<RetryBanner>,
    pub update_state: crate::updater::UpdateState,
    pub copy_feedback: crate::ui::theme::CopyFeedback,
    pub config_path_display: String,
    pub db_path_display: String,
    pub tray_handle: Option<crate::tray::TrayHandle>,
    pub notified_match_keys: HashSet<String>,
    pub notified_pregame_match_id: Option<String>,
    /// Bounded per-PUUID (lowercase) post-match name retry count for missing recorded-match names.
    pub name_retry_attempts: HashMap<String, u8>,
    pub is_fixture_scene: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FriendsStatus {
    ChatStopped,
    ChatUnavailable,
    #[default]
    Idle,
    Loading,
    Loaded,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ShopStatus {
    #[default]
    Idle,
    Loading,
    Fresh,
    Failed,
    Limited,
}

impl ShopStatus {
    fn can_request(self, manual: bool, cached: bool) -> bool {
        match self {
            Self::Idle => manual || !cached,
            Self::Failed => manual,
            Self::Loading | Self::Fresh | Self::Limited => false,
        }
    }
}

#[test]
fn shop_requests_are_coalesced_and_retries_are_explicit() {
    use ShopStatus::*;
    for status in [Loading, Fresh, Limited] {
        assert!(!status.can_request(false, false));
        assert!(!status.can_request(true, true));
    }
    assert!(Idle.can_request(false, false));
    assert!(!Idle.can_request(false, true));
    assert!(Idle.can_request(true, true));
    assert!(!Failed.can_request(false, false));
    assert!(Failed.can_request(true, false));
}

impl Default for AppState {
    fn default() -> Self {
        let config_path_display = ConfigFile::default_path().display().to_string();
        Self::from_settings(AppSettings::default(), config_path_display)
    }
}

fn merge_pregame_snapshot(existing: &mut LiveMatchSnapshot, incoming: LiveMatchSnapshot) {
    existing.map_id = incoming.map_id;
    existing.queue_id = incoming.queue_id;
    existing.mode_id = incoming.mode_id;
    existing.server_label = incoming.server_label;
    existing.self_team = incoming.self_team;
    existing.enemy_lock_count = incoming.enemy_lock_count;

    let mut previous: HashMap<String, RosterPlayer> = std::mem::take(&mut existing.players)
        .into_iter()
        .map(|p| (p.puuid.to_ascii_lowercase(), p))
        .collect();
    let mut players = Vec::with_capacity(incoming.players.len());
    for incoming_player in incoming.players {
        if let Some(mut player) = previous.remove(&incoming_player.puuid.to_ascii_lowercase()) {
            player.character_id = incoming_player.character_id;
            player.selection_state = incoming_player.selection_state;
            player.account_level = incoming_player.account_level;
            player.incognito = incoming_player.incognito;
            player.hide_account_level = incoming_player.hide_account_level;
            if player.party_id.is_none() {
                player.party_id = incoming_player.party_id;
            }
            if player.record.is_none() {
                player.record = incoming_player.record;
            }
            players.push(player);
        } else {
            players.push(incoming_player);
        }
    }
    existing.players = players;
}

fn merge_recorded_matches_snapshot(
    current: &[RecordedMatch],
    mut incoming: Vec<RecordedMatch>,
    active_match_id: Option<&str>,
) -> Vec<RecordedMatch> {
    let same_record = |a: &RecordedMatch, b: &RecordedMatch| {
        a.match_id == b.match_id && a.self_puuid.eq_ignore_ascii_case(&b.self_puuid)
    };
    for cur in current {
        if let Some(inc) = incoming.iter_mut().find(|m| same_record(m, cur)) {
            if inc.finalized {
                continue;
            }
            let is_active =
                active_match_id.is_some_and(|id| !id.is_empty() && cur.match_id == id);
            if cur.finalized || is_active {
                *inc = cur.clone();
                continue;
            }
            for player in &mut inc.players {
                if let Some(cur_player) = cur
                    .players
                    .iter()
                    .find(|p| p.puuid.eq_ignore_ascii_case(&player.puuid))
                {
                    if cur_player.recorded_tier.is_some() {
                        player.recorded_tier = cur_player.recorded_tier;
                    }
                    if cur_player.recorded_rr.is_some() {
                        player.recorded_rr = cur_player.recorded_rr;
                    }
                    if cur_player.party_id.is_some() {
                        player.party_id = cur_player.party_id.clone();
                    }
                }
            }
        } else {
            incoming.push(cur.clone());
        }
    }
    incoming.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.match_id.cmp(&b.match_id))
            .then_with(|| a.self_puuid.cmp(&b.self_puuid))
    });
    incoming.truncate(200);
    incoming
}

#[derive(Debug, Clone)]
pub struct RosterBlock {
    pub puuid: String,
    pub blocked: bool,
    pub pending: bool,
}

impl AppState {
    /// Featherweight launch constructor: avoids SQLite, legacy migration, process enumeration,
    /// and PNG decoding before Frame 1 is presented; heavy hydration runs asynchronously from `App::on_ready`.
    pub fn from_settings(settings: AppSettings, config_path_display: String) -> Self {
        let db_path_display = Storage::default_db_path().display().to_string();
        let initial_transparent = settings.window_material == WindowMaterial::Mica;
        let applied_backdrop = Some(settings.window_material);

        Self {
            cmd_tx: None,
            events: None,
            waker: None,
            services_started: false,
            directory_mutation_gen: 0,
            match_write_gen: 0,
            image_cache: None,
            agent_images: HashMap::new(),
            tier_images: HashMap::new(),
            shop_images: HashMap::new(),
            map_images: HashMap::new(),
            shop: None,
            sync: Default::default(),
            shop_status: ShopStatus::Idle,
            friends: Vec::new(),
            friends_status: FriendsStatus::Idle,
            friends_search_edit: TextEdit::default(),
            friends_offline_open: false,
            active_whisper: None,
            whisper_drafts: HashMap::new(),
            blocked_players: Vec::new(),
            blocklist_status: FriendsStatus::Idle,
            block_input: TextEdit::default(),
            block_pending: false,
            roster_block: None,
            optimistic_unblocks: HashMap::new(),
            optimistic_roster_block: None,
            optimistic_friend_requests: HashMap::new(),
            optimistic_party_accessibility: None,
            block_search: TextEdit::default(),
            chat_messages: Vec::new(),
            chat_fixture_pool: Vec::new(),
            chat_total_count: 0,
            chat_search_edit: TextEdit::default(),
            chat_channel_filter: Vec::new(),
            chat_only_self: false,
            chat_sort: crate::storage::ChatSort::Newest,
            chat_query_gen: 0,
            chat_query_failed: false,
            chat_loading_more: false,
            settings,
            applied_backdrop,
            applied_transparent: initial_transparent,
            route: Route::LiveMatch,
            settings_category: SettingsCategory::General,
            phase: GamePhase::WaitingForRiot,
            self_puuid: None,
            self_riot_id: None,
            self_level: None,
            self_current_rank: None,
            self_peak_rank: None,
            self_recent_matches: Vec::new(),
            live_match: None,
            twitch_streams: HashMap::new(),
            twitch_checked_keys: HashSet::new(),
            catalog: StaticCatalog::default(),
            inspector: None,
            next_inspector_gen: 1,
            dodged_players: Vec::new(),
            all_players: Vec::new(),
            recorded_matches: Vec::new(),
            history_filtered_matches: None,
            history_stats: None,
            history_domains: Default::default(),
            history_relax: None,
            history_failed: false,
            history_sort: Default::default(),
            history_rules: Vec::new(),
            history_query_gen: 0,
            history_insights_tab: false,
            history_insights: None,
            history_insights_gen: 0,
            history_insights_loading: false,
            history_insights_failed: false,
            insights_expand_maps: false,
            insights_expand_agents: false,
            insights_expand_teammates: false,
            insights_drill_return: None,
            history_popover: None,
            history_popover_search: TextEdit::default(),
            selected_recorded_match: None,
            history_search_edit: TextEdit::default(),
            search_edit: TextEdit::default(),
            players_renamed_only: false,
            account_penalties: Vec::new(),
            penalties_unverified: false,
            penalties_expanded: false,
            friend_requests: Vec::new(),
            friend_requests_open: false,
            friend_requests_status: FriendsStatus::Idle,
            friend_request_input: TextEdit::default(),
            friend_request_error: None,
            friend_request_pending_pids: HashSet::new(),
            friend_request_sending: false,
            whisper_inspector_return: false,
            valorant_active: false,
            party: None,
            party_loading: false,
            party_error: None,
            party_manage_open: false,
            party_join_open: false,
            party_join_input: TextEdit::default(),
            party_join_confirm_leave: false,
            party_busy: false,
            party_invited_puuids: HashSet::new(),
            party_inviting_puuids: HashSet::new(),
            tool_editor: None,
            tool_sortable: rune_kit::SortableState::new().cancel_outside_bounds_x(24.0),
            batch_open_menu: None,
            toast_message: None,
            toast_shown_at: None,
            undo_dodge: None,
            rate_limit_banner: None,
            update_state: crate::updater::UpdateState::Idle,
            copy_feedback: Default::default(),
            config_path_display,
            db_path_display,
            tray_handle: None,
            notified_match_keys: HashSet::new(),
            notified_pregame_match_id: None,
            name_retry_attempts: HashMap::new(),
            is_fixture_scene: false,
        }
    }

    /// Start background storage hydration and Riot monitoring once Frame 1 has been presented.
    pub fn start_background_services(&mut self) {
        if self.is_fixture_scene || self.services_started || crate::runtime::is_offline() {
            return;
        }
        self.services_started = true;
        if self.settings.logging_enabled() || crate::runtime::force_live_diagnostics() {
            self.apply_logging();
        }
        if let Some(waker) = self.waker.clone() {
            let auto_updates_enabled = self.settings.auto_updates && !crate::runtime::isolated();
            let dev_capture_enabled =
                self.settings.dev_capture_enabled || crate::runtime::force_live_diagnostics();
            let (tx, events) = crate::riot::spawn_riot_service(
                waker,
                self.settings.rename_history_enabled,
                self.settings.party_detection_enabled,
                auto_updates_enabled,
                dev_capture_enabled,
            );
            let cmd_tx_tray = tx.clone();
            let tray = crate::tray::spawn_system_tray(move |action| match action {
                crate::tray::TrayAction::OpenWindow => {
                    #[cfg(windows)]
                    crate::tray::show_orb_window(true);
                }
                crate::tray::TrayAction::Quit => {
                    let _ = cmd_tx_tray.send(RiotCommand::Shutdown);
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    std::process::exit(0);
                }
            });
            if self.settings.start_minimized {
                tray.hide_main_window();
            }
            self.tray_handle = Some(tray);
            self.cmd_tx = Some(tx);
            self.events = Some(events);
        }
    }

    pub fn active_match_id(&self) -> Option<&str> {
        if !matches!(self.phase, GamePhase::PreGame | GamePhase::InGame) {
            return None;
        }
        self.live_match
            .as_ref()
            .map(|m| m.match_id.as_str())
            .filter(|id| !id.is_empty())
    }

    pub fn history_masking(&self) -> bool {
        self.settings.streamer_mode && self.active_match_id().is_some()
    }

    pub fn masks_record(&self, id: &str) -> bool {
        self.settings.streamer_mode && self.active_match_id() == Some(id)
    }

    pub fn masks_current_view(&self) -> bool {
        match self.route {
            Route::LiveMatch => {
                self.settings.streamer_mode
                    && matches!(self.phase, GamePhase::PreGame | GamePhase::InGame)
            }
            Route::MatchHistory => super::match_history::selected_recorded_match(self)
                .is_some_and(|m| self.masks_record(&m.match_id)),
            _ => false,
        }
    }

    pub fn active_history_query(&self) -> crate::filter::MatchFilterQuery {
        let (sort, text) = crate::filter::parse_history_sort(&self.history_search_edit.text);
        let (inline_rules, quick_text) = crate::filter::parse_query_bar(&text, &self.catalog);
        let mut rules = self.history_rules.clone();
        rules.extend(inline_rules);
        crate::filter::MatchFilterQuery {
            active_match_id: self.active_match_id().map(str::to_owned),
            sort: sort.unwrap_or(self.history_sort),
            rules,
            quick_text,
            limit: 150,
            offset: 0,
        }
    }

    pub fn trigger_history_query(&mut self) {
        self.history_relax = None;
        let query = self.active_history_query();
        if self.is_fixture_scene {
            let (stats, matched) = crate::filter::filter_matches_in_memory(
                &self.recorded_matches,
                &query,
                &self.catalog,
                self.history_masking(),
            );
            if stats.total_matches == 0 && query.quick_text.is_empty() && query.rules.len() > 1 {
                self.history_relax = crate::filter::relax_history_rule(&query, |q| {
                    crate::filter::filter_matches_in_memory(
                        &self.recorded_matches,
                        q,
                        &self.catalog,
                        self.history_masking(),
                    )
                    .0
                    .total_matches
                        > 0
                });
            }
            self.history_stats = Some(stats);
            self.history_filtered_matches = Some(matched.into_iter().cloned().collect());
            if self.history_insights_tab {
                self.history_insights = Some(crate::filter::compute_insights_in_memory(
                    &self.recorded_matches,
                    &query,
                    &self.catalog,
                    self.history_masking(),
                ));
                self.history_insights_loading = false;
                self.history_insights_failed = false;
            }
            return;
        }
        if query.rules.is_empty() && query.quick_text.trim().is_empty() {
            self.history_filtered_matches = None;
            self.history_stats = None;
        }
        self.history_query_gen = self.history_query_gen.wrapping_add(1);
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::QueryMatchHistory {
                generation: self.history_query_gen,
                query,
                streamer_mode: self.history_masking(),
            });
        }
        if self.history_insights_tab {
            self.trigger_history_insights();
        }
    }

    pub fn trigger_history_insights(&mut self) {
        let query = self.active_history_query();
        if self.is_fixture_scene {
            self.history_insights = Some(crate::filter::compute_insights_in_memory(
                &self.recorded_matches,
                &query,
                &self.catalog,
                self.history_masking(),
            ));
            self.history_insights_loading = false;
            self.history_insights_failed = false;
            return;
        }
        self.history_insights_gen = self.history_insights_gen.wrapping_add(1);
        self.history_insights_loading = self.history_insights.is_none();
        self.history_insights_failed = false;
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::QueryHistoryInsights {
                generation: self.history_insights_gen,
                query,
                streamer_mode: self.history_masking(),
            });
        }
    }

    pub fn request_penalties(&mut self) {
        if self.is_fixture_scene {
            return;
        }
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::LoadPenalties);
        }
    }

    pub fn request_friend_requests(&mut self) {
        if self.is_fixture_scene || !self.settings.friends_enabled {
            return;
        }
        if self.friend_requests_status == FriendsStatus::Loading {
            return;
        }
        self.friend_requests_status = FriendsStatus::Loading;
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::LoadFriendRequests);
        }
    }

    pub fn submit_friend_request(&mut self) {
        if !self.settings.friends_enabled || self.friend_request_sending {
            return;
        }
        let raw = self.friend_request_input.text.trim().to_string();
        let mut parts = raw.split('#');
        let Some(name) = parts.next() else {
            self.friend_request_error = Some("Use Name#TAG".into());
            return;
        };
        let Some(tag) = parts.next() else {
            self.friend_request_error = Some("Use Name#TAG".into());
            return;
        };
        if parts.next().is_some() || name.trim().is_empty() || tag.trim().is_empty() {
            self.friend_request_error = Some("Use Name#TAG".into());
            return;
        }
        self.friend_request_error = None;
        if self.is_fixture_scene {
            self.friend_requests.push(crate::models::FriendRequest {
                pid: format!("out-{}", self.friend_requests.len()),
                puuid: String::new(),
                game_name: name.trim().to_string(),
                tag_line: tag.trim().to_string(),
                direction: crate::models::FriendRequestDirection::Outgoing,
            });
            self.friend_request_input = TextEdit::default();
            return;
        }
        self.friend_request_sending = true;
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::SendFriendRequest {
                game_name: name.trim().to_string(),
                tag_line: tag.trim().to_string(),
            });
        }
    }

    pub fn accept_friend_request(&mut self, req: &crate::models::FriendRequest) {
        if !self.settings.friends_enabled || self.friend_request_pending_pids.contains(&req.pid) {
            return;
        }
        if self.is_fixture_scene {
            self.friend_requests.retain(|r| r.pid != req.pid);
            return;
        }
        self.friend_request_pending_pids.insert(req.pid.clone());
        if let Some(pos) = self.friend_requests.iter().position(|r| r.pid == req.pid) {
            let removed = self.friend_requests.remove(pos);
            self.optimistic_friend_requests
                .insert(req.pid.clone(), (pos, removed));
        }
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::AcceptFriendRequest {
                pid: req.pid.clone(),
                game_name: req.game_name.clone(),
                tag_line: req.tag_line.clone(),
            });
        }
    }

    pub fn delete_friend_request(&mut self, pid: &str) {
        if !self.settings.friends_enabled || self.friend_request_pending_pids.contains(pid) {
            return;
        }
        if self.is_fixture_scene {
            self.friend_requests.retain(|r| r.pid != pid);
            return;
        }
        self.friend_request_pending_pids.insert(pid.to_string());
        if let Some(pos) = self.friend_requests.iter().position(|r| r.pid == pid) {
            let removed = self.friend_requests.remove(pos);
            self.optimistic_friend_requests
                .insert(pid.to_string(), (pos, removed));
        }
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::DeleteFriendRequest {
                pid: pid.to_string(),
            });
        }
    }

    pub fn party_available(&self) -> bool {
        self.valorant_active
            && matches!(
                self.phase,
                GamePhase::Menu | GamePhase::InQueue { .. } | GamePhase::PostGame
            )
    }

    fn clear_party_state(&mut self) {
        self.party = None;
        self.party_loading = false;
        self.party_error = None;
        self.party_manage_open = false;
        self.party_join_open = false;
        self.party_join_input = TextEdit::default();
        self.party_join_confirm_leave = false;
        self.party_busy = false;
        self.party_invited_puuids.clear();
        self.party_inviting_puuids.clear();
        self.optimistic_party_accessibility = None;
    }

    pub fn request_party(&mut self) {
        if self.is_fixture_scene || !self.party_available() {
            return;
        }
        self.party_loading = self.party.is_none();
        self.party_error = None;
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::LoadParty);
        }
    }

    pub fn parse_party_join_code(raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let code = if let Some(rest) = trimmed.strip_prefix("orb://join/") {
            if rest.contains('/') || rest.contains('?') || rest.contains('#') {
                return None;
            }
            rest
        } else {
            trimmed
        };
        if code.is_empty()
            || code.len() > 32
            || !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return None;
        }
        Some(code.to_string())
    }

    pub fn submit_join_party_by_code(&mut self, force_leave: bool) {
        if self.party_busy || !self.party_available() {
            return;
        }
        let Some(code) = Self::parse_party_join_code(&self.party_join_input.text) else {
            self.party_error = Some("Enter a valid 6-character party code.".into());
            return;
        };
        let in_multi_party = self.party.as_ref().is_some_and(|p| p.members.len() > 1);
        if in_multi_party && !force_leave {
            self.party_join_confirm_leave = true;
            return;
        }
        self.party_join_confirm_leave = false;
        self.party_error = None;
        if self.is_fixture_scene {
            self.party_join_input = TextEdit::default();
            self.party_join_open = false;
            self.toast_message = Some("Joined party".into());
            return;
        }
        self.party_busy = true;
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::JoinPartyByCode { code });
        }
    }

    pub fn invite_friend_to_party(&mut self, friend: &FriendEntry) {
        if !self.party_available() {
            return;
        }
        let Some(party_id) = self.party.as_ref().map(|p| p.party_id.clone()) else {
            return;
        };
        let key = friend.puuid.to_ascii_lowercase();
        if self.party_inviting_puuids.contains(&key) || self.party_invited_puuids.contains(&key) {
            return;
        }
        if self.is_fixture_scene {
            self.party_invited_puuids.insert(key);
            return;
        }
        self.party_inviting_puuids.insert(key);
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::InviteFriendToParty {
                party_id,
                puuid: friend.puuid.clone(),
                game_name: friend.game_name.clone(),
                tag_line: friend.tag_line.clone(),
            });
        }
    }

    pub fn open_whisper_inspector(&mut self) {
        if !self.settings.friends_enabled {
            return;
        }
        if let Some(w) = &self.active_whisper {
            let puuid = w.puuid.clone();
            self.whisper_inspector_return = true;
            self.open_inspector(puuid);
        }
    }

    pub fn back_to_whisper(&mut self) {
        self.close_inspector();
        self.whisper_inspector_return = false;
    }

    pub fn commit_history_search_bar(&mut self) {
        let query = self.active_history_query();
        self.history_sort = query.sort;
        self.history_rules = query.rules;
        // Replace in place so the focused search input keeps its identity and caret focus.
        self.history_search_edit.replace_text(query.quick_text);
        self.trigger_history_query();
    }

    /// Snap a Type-to-Snap completion directly into `history_rules` (or `history_sort`) and
    /// remove only the completed trailing token from the search bar, preserving input focus.
    pub fn snap_history_completion(
        &mut self,
        rule: Option<crate::filter::FilterRule>,
        sort: Option<crate::filter::HistorySort>,
    ) {
        let cleaned = crate::filter::strip_trailing_query_token(&self.history_search_edit.text);
        self.history_search_edit.replace_text(cleaned);
        if let Some(sort) = sort {
            self.history_sort = sort;
        }
        if let Some(rule) = rule
            && !self.is_history_rule_selected(&rule)
        {
            self.history_rules.push(rule);
        }
        self.trigger_history_query();
    }

    /// Toggle a 1-click Smart Lens rule directly in `history_rules`.
    pub fn toggle_smart_lens(&mut self, rule: crate::filter::FilterRule) {
        if let Some(pos) = self.history_rules.iter().position(|r| r == &rule) {
            self.history_rules.remove(pos);
        } else {
            self.history_rules.push(rule);
        }
        self.trigger_history_query();
    }

    /// Live facet domains with match counts, falling back to the loaded match slice in offline scenes.
    pub fn effective_history_domains(&self) -> std::borrow::Cow<'_, crate::filter::HistoryDomains> {
        if self.history_domains.total_matches > 0 {
            std::borrow::Cow::Borrowed(&self.history_domains)
        } else {
            std::borrow::Cow::Owned(crate::filter::HistoryDomains::from_matches(
                &self.recorded_matches,
            ))
        }
    }

    pub fn send_cmd(&self, cmd: RiotCommand) -> bool {
        self.cmd_tx.as_ref().is_some_and(|tx| tx.send(cmd).is_ok())
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast_message = Some(msg.into());
        self.toast_shown_at = None;
    }

    pub fn close_history_popover(&mut self) {
        self.history_popover = None;
        self.history_popover_search = TextEdit::default();
    }

    pub fn add_history_rule(&mut self, rule: crate::filter::FilterRule) {
        self.history_rules.push(rule);
        self.close_history_popover();
        self.trigger_history_query();
    }

    pub fn is_history_rule_selected(&self, rule: &crate::filter::FilterRule) -> bool {
        self.history_rules.iter().any(|r| r.contains_single(rule))
    }

    pub fn toggle_or_add_history_rule(&mut self, rule: crate::filter::FilterRule) {
        if let Some(HistoryFilterStep::Edit(idx, _)) = self.history_popover {
            let mut keep_open = false;
            let mut remove_empty = false;
            if let Some(current) = self.history_rules.get_mut(idx) {
                match current.toggle_single(rule) {
                    Ok(empty) => {
                        keep_open = true;
                        remove_empty = empty;
                    }
                    Err(mut replacement) => {
                        replacement.copy_op_from(current);
                        *current = replacement;
                    }
                }
            }
            if remove_empty && idx < self.history_rules.len() {
                self.history_rules.remove(idx);
                keep_open = false;
            }
            if !keep_open {
                self.close_history_popover();
            }
            self.trigger_history_query();
            return;
        }
        let is_multi_select = rule.is_multi_select();
        if is_multi_select {
            if let Some(pos) = self.history_rules.iter().position(|r| r.same_bucket(&rule)) {
                if let Ok(true) = self.history_rules[pos].toggle_single(rule) {
                    self.history_rules.remove(pos);
                }
            } else {
                self.history_rules.push(rule);
            }
        } else {
            self.history_rules.push(rule);
            self.close_history_popover();
        }
        self.trigger_history_query();
    }

    pub fn remove_history_rule(&mut self, idx: usize) {
        if idx < self.history_rules.len() {
            self.history_rules.remove(idx);
            self.trigger_history_query();
        }
    }

    pub fn toggle_history_rule_op(&mut self, idx: usize) {
        if let Some(rule) = self.history_rules.get_mut(idx) {
            rule.toggle_operator();
            self.trigger_history_query();
        }
    }

    pub fn invalidate_history_privacy(&mut self) {
        self.history_filtered_matches = None;
        self.history_stats = None;
        self.history_insights = None;
        self.history_insights_gen = self.history_insights_gen.wrapping_add(1);
        self.trigger_history_query();
        if self.settings.chat_enabled {
            self.trigger_chat_query();
        }
    }

    pub fn save_history_view(&mut self) {
        let name = self.history_popover_search.text.trim();
        if name.is_empty() {
            return;
        }
        let query = self.active_history_query();
        if let Some(existing) = self
            .settings
            .history_views
            .iter_mut()
            .find(|v| v.name.eq_ignore_ascii_case(name))
        {
            existing.name = name.to_string();
            existing.rules = query.rules;
            existing.search = query.quick_text;
            existing.sort = query.sort;
        } else {
            self.settings
                .history_views
                .push(crate::models::HistoryView {
                    name: name.to_string(),
                    rules: query.rules,
                    search: query.quick_text,
                    sort: query.sort,
                });
        }
        self.history_popover_search = TextEdit::default();
        self.persist_settings();
    }

    pub fn update_history_view(&mut self, idx: usize) {
        if idx >= self.settings.history_views.len() {
            return;
        }
        let typed = self.history_popover_search.text.trim().to_string();
        let query = self.active_history_query();
        let conflict = !typed.is_empty()
            && self
                .settings
                .history_views
                .iter()
                .enumerate()
                .any(|(i, v)| i != idx && v.name.eq_ignore_ascii_case(&typed));
        if let Some(view) = self.settings.history_views.get_mut(idx) {
            if !typed.is_empty() && !conflict {
                view.name = typed;
            }
            view.rules = query.rules;
            view.search = query.quick_text;
            view.sort = query.sort;
        }
        self.history_popover_search = TextEdit::default();
        self.persist_settings();
    }

    pub fn apply_history_view(&mut self, idx: usize) {
        let Some(view) = self.settings.history_views.get(idx) else {
            return;
        };
        self.history_sort = view.sort;
        self.history_rules = view.rules.clone();
        self.history_search_edit = TextEdit::new(view.search.clone());
        self.history_popover = None;
        self.history_popover_search = TextEdit::default();
        self.insights_drill_return = None;
        self.trigger_history_query();
    }

    pub fn active_chat_query(&self) -> crate::storage::ChatSearchQuery {
        let mut q = crate::filter::parse_chat_query_bar(&self.chat_search_edit.text);
        for &ch in &self.chat_channel_filter {
            if !q.channels.contains(&ch) {
                q.channels.push(ch);
            }
        }
        if self.chat_only_self {
            q.only_self = true;
        }
        if q.sort == crate::storage::ChatSort::Newest
            && self.chat_sort != crate::storage::ChatSort::Newest
        {
            q.sort = self.chat_sort;
        }
        q.limit = 200;
        q
    }

    pub fn toggle_chat_channel_pill(&mut self, ch: crate::models::ChatChannel) {
        if self.active_chat_query().channels.contains(&ch) {
            self.remove_chat_filter_part(crate::filter::ChatFilterPart::Channel(ch));
        } else {
            self.chat_channel_filter.push(ch);
            self.trigger_chat_query();
        }
    }

    pub fn toggle_chat_only_self_pill(&mut self) {
        if self.active_chat_query().only_self {
            self.remove_chat_filter_part(crate::filter::ChatFilterPart::OnlySelf);
        } else {
            self.chat_only_self = true;
            self.trigger_chat_query();
        }
    }

    pub fn remove_chat_filter_part(&mut self, part: crate::filter::ChatFilterPart) {
        match part {
            crate::filter::ChatFilterPart::Channel(ch) => {
                self.chat_channel_filter.retain(|c| *c != ch);
            }
            crate::filter::ChatFilterPart::OnlySelf => {
                self.chat_only_self = false;
            }
            _ => {}
        }
        let stripped = crate::filter::strip_chat_filter_part(&self.chat_search_edit.text, part);
        self.chat_search_edit.replace_text(stripped);
        self.trigger_chat_query();
    }

    pub fn apply_chat_example(&mut self, example: &str) {
        self.chat_channel_filter.clear();
        self.chat_only_self = false;
        self.chat_search_edit.replace_text(example);
        self.trigger_chat_query();
    }

    pub fn clear_chat_search_text(&mut self) {
        self.chat_search_edit.clear();
        self.trigger_chat_query();
    }

    /// Returns `true` when Streamer Mode should mask incognito/unknown non-self senders
    /// for `msg` (only while Streamer Mode is enabled and `msg` belongs to the active
    /// PreGame/InGame match).
    pub fn chat_message_streamer_mask_active(
        &self,
        msg: &crate::models::ChatMessageRecord,
    ) -> bool {
        if !self.settings.streamer_mode || msg.is_self {
            return false;
        }
        let Some(active_mid) = self.active_match_id() else {
            return false;
        };
        msg.match_id
            .as_deref()
            .is_some_and(|mid| mid.eq_ignore_ascii_case(active_mid))
    }

    /// Single Streamer Mode identity projection for a chat archive message (display & copy).
    pub fn project_chat_sender(
        &self,
        msg: &crate::models::ChatMessageRecord,
    ) -> crate::models::ProjectedIdentity {
        let raw_id = msg.sender_riot_id();
        let mask_active = self.chat_message_streamer_mask_active(msg);
        crate::models::ProjectedIdentity::project(
            (!raw_id.is_empty()).then_some(raw_id.as_str()),
            None,
            if msg.is_self {
                Some(false)
            } else {
                msg.sender_incognito
            },
            None,
            None,
            mask_active,
        )
    }

    /// Returns the sender Riot ID to copy, or `None` if masked by Streamer Mode or empty.
    pub fn chat_sender_copy_text(&self, msg: &crate::models::ChatMessageRecord) -> Option<String> {
        let proj = self.project_chat_sender(msg);
        proj.can_copy_id.then(|| msg.sender_riot_id())
    }

    pub fn trigger_chat_query(&mut self) {
        self.chat_loading_more = false;
        self.run_chat_query(None, false);
    }

    pub fn load_more_chat_messages(&mut self) {
        if self.chat_loading_more
            || self.chat_messages.is_empty()
            || self.chat_messages.len() >= self.chat_total_count
        {
            return;
        }
        let Some(last) = self.chat_messages.last() else {
            return;
        };
        let cursor = crate::storage::ChatCursor::from_record(last);
        self.chat_loading_more = true;
        self.run_chat_query(Some(cursor), true);
    }

    fn run_chat_query(&mut self, cursor: Option<crate::storage::ChatCursor>, append: bool) {
        self.chat_query_gen = self.chat_query_gen.wrapping_add(1);
        let generation = self.chat_query_gen;
        let mut query = self.active_chat_query();
        query.cursor = cursor;
        let active_match_id = self.active_match_id().map(str::to_string);
        if self.is_fixture_scene {
            if !self.chat_fixture_pool.is_empty() {
                let mut matched: Vec<crate::models::ChatMessageRecord> = self
                    .chat_fixture_pool
                    .iter()
                    .filter(|m| {
                        if !query.channels.is_empty() && !query.channels.contains(&m.channel) {
                            return false;
                        }
                        if query.excluded_channels.contains(&m.channel) {
                            return false;
                        }
                        if query.only_self && !m.is_self {
                            return false;
                        }
                        if query.after_ms.is_some_and(|after| m.sent_at_ms < after) {
                            return false;
                        }
                        if query.before_ms.is_some_and(|before| m.sent_at_ms > before) {
                            return false;
                        }
                        let is_masked = self.chat_message_streamer_mask_active(m)
                            && m.sender_incognito.unwrap_or(true);
                        if let Some(sender) = query
                            .sender
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            if is_masked {
                                return false;
                            }
                            let needle = crate::fold_search(sender);
                            let riot_id_match =
                                crate::fold_search(&m.sender_riot_id()).contains(&needle);
                            let puuid_match = crate::fold_search(&m.sender_puuid).contains(&needle);
                            if !riot_id_match && !puuid_match {
                                return false;
                            }
                        }
                        let body_folded = crate::fold_search(&m.body);
                        let sender_folded = if is_masked {
                            String::new()
                        } else {
                            crate::fold_search(&m.sender_riot_id())
                        };
                        query.text.split_whitespace().all(|w| {
                            let wf = crate::fold_search(w);
                            wf.is_empty()
                                || body_folded.contains(&wf)
                                || (!is_masked && sender_folded.contains(&wf))
                        })
                    })
                    .cloned()
                    .collect();
                match query.sort {
                    crate::storage::ChatSort::Oldest => {
                        matched.sort_by(|a, b| {
                            a.sent_at_ms
                                .cmp(&b.sent_at_ms)
                                .then_with(|| a.id.cmp(&b.id))
                                .then_with(|| a.cid.cmp(&b.cid))
                        });
                    }
                    crate::storage::ChatSort::Newest | crate::storage::ChatSort::Relevance => {
                        matched.sort_by(|a, b| {
                            b.sent_at_ms
                                .cmp(&a.sent_at_ms)
                                .then_with(|| b.id.cmp(&a.id))
                                .then_with(|| b.cid.cmp(&a.cid))
                        });
                    }
                }
                let total = matched.len();
                if let Some(c) = &query.cursor {
                    matched.retain(|m| match query.sort {
                        crate::storage::ChatSort::Oldest => {
                            (m.sent_at_ms, m.id.as_str(), m.cid.as_str())
                                > (c.sent_at_ms, c.id.as_str(), c.cid.as_str())
                        }
                        crate::storage::ChatSort::Newest | crate::storage::ChatSort::Relevance => {
                            (m.sent_at_ms, m.id.as_str(), m.cid.as_str())
                                < (c.sent_at_ms, c.id.as_str(), c.cid.as_str())
                        }
                    });
                }
                matched.truncate(query.limit.max(1));
                self.chat_total_count = total;
                if append {
                    for msg in matched {
                        if !self
                            .chat_messages
                            .iter()
                            .any(|existing| existing.id == msg.id && existing.cid == msg.cid)
                        {
                            self.chat_messages.push(msg);
                        }
                    }
                } else {
                    self.chat_messages = matched;
                }
            }
            self.chat_loading_more = false;
            return;
        }
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::QueryChatMessages {
                generation,
                query,
                streamer_mode: self.settings.streamer_mode,
                active_match_id,
                append,
            });
        }
    }

    pub fn clear_chat_filters(&mut self) {
        self.chat_search_edit.clear();
        self.chat_channel_filter.clear();
        self.chat_only_self = false;
        self.chat_sort = crate::storage::ChatSort::Newest;
        self.trigger_chat_query();
    }

    pub fn clear_history_filters(&mut self) {
        self.history_sort = Default::default();
        self.history_rules.clear();
        self.history_search_edit.clear();
        self.close_history_popover();
        self.history_filtered_matches = None;
        self.history_stats = None;
        self.trigger_history_query();
    }

    pub fn clear_history_search_text(&mut self) {
        self.history_search_edit.clear();
        self.trigger_history_query();
    }

    /// Drop only the unrecognized plain-text portion of the live search bar, keeping all
    /// structured natural-language filters, committed filter chips, and sort directives.
    pub fn drop_history_quick_text(&mut self) {
        let stripped =
            crate::filter::strip_history_quick_text(&self.history_search_edit.text, &self.catalog);
        self.history_search_edit.replace_text(stripped);
        self.trigger_history_query();
    }

    /// Remove one live-parsed structured rule chip from the search bar text.
    pub fn remove_live_history_rule(&mut self, live_idx: usize) {
        if let Some(stripped) = crate::filter::strip_history_rule(
            &self.history_search_edit.text,
            live_idx,
            &self.catalog,
        ) {
            self.history_search_edit.replace_text(stripped);
            self.trigger_history_query();
        }
    }

    pub fn remove_live_history_sort(&mut self) {
        let (_, remainder) = crate::filter::parse_history_sort(&self.history_search_edit.text);
        self.history_search_edit.replace_text(remainder);
        self.trigger_history_query();
    }

    pub fn open_whisper(&mut self, friend: &FriendEntry) {
        if !self.settings.friends_enabled {
            return;
        }
        let cid = if friend.pid.is_empty() {
            friend.puuid.clone()
        } else {
            friend.pid.clone()
        };
        self.inspector = None;

        // Re-clicking the already-open friend preserves the current draft and transcript.
        if let Some(w) = &mut self.active_whisper
            && w.puuid.eq_ignore_ascii_case(&friend.puuid)
        {
            w.cid = cid.clone();
            w.riot_id = friend.riot_id();
            self.request_transcript();
            return;
        }

        // Persist any non-empty draft from the previously open conversation.
        if let Some(prev) = self.active_whisper.take() {
            let key = prev.puuid.to_ascii_lowercase();
            if prev.draft.text.trim().is_empty() {
                self.whisper_drafts.remove(&key);
            } else {
                self.whisper_drafts.insert(key, prev.draft);
            }
        }

        let restored_draft = self
            .whisper_drafts
            .remove(&friend.puuid.to_ascii_lowercase())
            .unwrap_or_default();

        self.sync.transcript = Default::default();
        self.active_whisper = Some(ActiveWhisperState {
            puuid: friend.puuid.clone(),
            cid: cid.clone(),
            riot_id: friend.riot_id(),
            messages: Vec::new(),
            draft: restored_draft,
            loading: !self.is_fixture_scene,
            sending: false,
            send_error: None,
            read_failed: false,
            read_len: 0,
        });
        if !self.is_fixture_scene
            && let Some(tx) = &self.cmd_tx
        {
            let _ = tx.send(RiotCommand::LoadWhisper { cid });
        }
    }

    pub fn send_active_whisper(&mut self) {
        if !self.settings.friends_enabled {
            return;
        }
        let Some(w) = &mut self.active_whisper else {
            return;
        };
        if w.sending {
            return;
        }
        let body = w.draft.text.trim().to_string();
        if body.is_empty() {
            return;
        }
        let cid = w.cid.clone();
        w.draft = TextEdit::default();
        w.send_error = None;
        if self.is_fixture_scene {
            w.messages.push(crate::models::WhisperMessage {
                id: format!("local-{}", w.messages.len()),
                cid,
                sender_puuid: "self-1".into(),
                sender_name: "Nova#EUW".into(),
                body,
                time_ms: Utc::now().timestamp_millis(),
                is_self: true,
            });
            return;
        }
        w.sending = true;
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::SendWhisper { cid, body });
        }
    }

    pub fn cancel_roster_block(&mut self) -> bool {
        self.roster_block
            .take_if(|action| !action.pending)
            .is_some()
    }

    pub fn roster_block_action(&mut self, puuid: &str, blocked: bool, confirm: bool) {
        if !self.settings.blocklist_enabled
            || self.route != Route::LiveMatch
            || self.blocklist_status != FriendsStatus::Loaded
            || self.block_pending
            || self.roster_block.as_ref().is_some_and(|a| a.pending)
            || puuid.trim().is_empty()
            || self
                .self_puuid
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(puuid))
            || self.find_roster_player(puuid).is_none_or(|p| p.is_self)
        {
            return;
        }
        let entry = self
            .blocked_players
            .iter()
            .find(|p| p.puuid.eq_ignore_ascii_case(puuid));
        if entry.is_some() == blocked {
            self.cancel_roster_block();
            return;
        }
        if !confirm {
            self.roster_block = Some(RosterBlock {
                puuid: puuid.into(),
                blocked,
                pending: false,
            });
            return;
        }
        let Some(action) = &mut self.roster_block else {
            return;
        };
        if action.puuid != puuid || action.blocked != blocked {
            return;
        }
        let pid = entry.map(|p| p.pid.clone()).unwrap_or_default();
        if self.cmd_tx.as_ref().is_some_and(|tx| {
            tx.send(RiotCommand::SetRosterBlock {
                puuid: puuid.into(),
                blocked,
                pid,
            })
            .is_ok()
        }) {
            action.pending = true;
            if blocked {
                let (game_name, tag_line) = self
                    .find_roster_player(puuid)
                    .and_then(|p| p.record.as_ref())
                    .map(|r| (r.game_name.clone(), r.tag_line.clone()))
                    .unwrap_or_default();
                self.optimistic_roster_block = Some((puuid.to_ascii_lowercase(), None));
                if !self
                    .blocked_players
                    .iter()
                    .any(|p| p.puuid.eq_ignore_ascii_case(puuid))
                {
                    self.blocked_players.push(crate::models::BlockedPlayer {
                        puuid: puuid.to_string(),
                        pid: String::new(),
                        game_name,
                        tag_line,
                    });
                }
            } else if let Some(pos) = self
                .blocked_players
                .iter()
                .position(|p| p.puuid.eq_ignore_ascii_case(puuid))
            {
                let removed = self.blocked_players.remove(pos);
                self.optimistic_roster_block =
                    Some((puuid.to_ascii_lowercase(), Some((pos, removed))));
            }
        } else {
            self.roster_block = None;
            self.toast_message = Some("Connect to Riot Client to change your blocklist.".into());
            self.toast_shown_at = None;
        }
    }

    pub fn request_blocklist(&mut self) {
        if self.is_fixture_scene || !self.settings.blocklist_enabled {
            return;
        }
        if self.blocklist_status == FriendsStatus::Loading
            || self.roster_block.as_ref().is_some_and(|a| a.pending)
        {
            return;
        }
        self.blocklist_status = FriendsStatus::Loading;
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::LoadBlocklist);
        }
    }

    fn block_target(&self) -> Option<(&str, &str)> {
        let (name, tag) = self.block_input.text.split_once('#')?;
        let (name, tag) = (name.trim(), tag.trim());
        (!name.is_empty() && !tag.is_empty() && !tag.contains('#')).then_some((name, tag))
    }

    pub fn submit_block_player(&mut self) {
        if !self.settings.blocklist_enabled || self.block_pending {
            return;
        }
        let Some((name, tag)) = self.block_target() else {
            self.toast_message = Some("Enter a full Riot ID (Name#TAG)".to_string());
            return;
        };
        self.block_pending = self.cmd_tx.as_ref().is_some_and(|tx| {
            tx.send(RiotCommand::BlockPlayer {
                game_name: name.to_string(),
                tag_line: tag.to_string(),
            })
            .is_ok()
        });
        if !self.block_pending {
            self.toast_message = Some("Connect to Riot Client to block a player.".into());
        }
    }

    pub fn unblock_player(&mut self, puuid: String, pid: String) {
        if !self.settings.blocklist_enabled {
            return;
        }
        let key = puuid.to_ascii_lowercase();
        if self.optimistic_unblocks.contains_key(&key) {
            return;
        }
        if let Some(pos) = self
            .blocked_players
            .iter()
            .position(|p| p.puuid.eq_ignore_ascii_case(&puuid))
        {
            let removed = self.blocked_players.remove(pos);
            self.optimistic_unblocks.insert(key.clone(), (pos, removed));
        }
        if let Some(tx) = &self.cmd_tx {
            if tx.send(RiotCommand::UnblockPlayer { puuid, pid }).is_err() {
                if let Some((pos, prev)) = self.optimistic_unblocks.remove(&key) {
                    let at = pos.min(self.blocked_players.len());
                    self.blocked_players.insert(at, prev);
                }
                self.toast_message =
                    Some("Connect to Riot Client to change your blocklist.".into());
            }
        } else if let Some((pos, prev)) = self.optimistic_unblocks.remove(&key) {
            let at = pos.min(self.blocked_players.len());
            self.blocked_players.insert(at, prev);
            self.toast_message = Some("Connect to Riot Client to change your blocklist.".into());
        }
    }

    fn ensure_image_cache(&mut self) -> bool {
        if self.image_cache.is_none()
            && let Some(waker) = &self.waker
        {
            self.image_cache = Some(ImageCache::new(waker.clone()));
        }
        self.image_cache.is_some()
    }

    fn assets_manifest_root(&self) -> std::path::PathBuf {
        let manifest = if self.catalog.manifest_id.is_empty() {
            "1559405B13B67E2B"
        } else {
            self.catalog.manifest_id.as_str()
        };
        StaticCatalog::assets_root_dir().join(manifest)
    }

    /// Hydrate only the icon categories actually displayed by the current screen/phase.
    pub fn hydrate_visible_icons(&mut self) {
        if self.is_fixture_scene {
            return;
        }
        let need_agents_and_tiers =
            !matches!(
                self.phase,
                GamePhase::WaitingForRiot | GamePhase::WaitingForValorant { .. }
            ) || self.route == Route::MatchHistory;
        let need_shop =
            self.settings.shop_enabled && self.route == Route::Shop && self.shop.is_some();
        let active_map = self
            .live_match
            .as_ref()
            .map(|lm| lm.map_id.clone())
            .filter(|id| !id.is_empty());

        if !need_agents_and_tiers && !need_shop && active_map.is_none() {
            return;
        }
        if !self.ensure_image_cache() {
            return;
        }
        if need_agents_and_tiers {
            self.hydrate_agent_and_tier_images(false);
        }
        if need_shop {
            self.hydrate_shop_images(false);
        }
        if let Some(map_id) = active_map {
            self.hydrate_single_map_image(&map_id, false);
        }
    }

    fn hydrate_agent_and_tier_images(&mut self, wait_sync: bool) {
        let root = self.assets_manifest_root();
        let Some(cache) = &self.image_cache else {
            return;
        };
        load_png_dir(
            cache,
            &root.join("agents"),
            32.0,
            wait_sync,
            &mut self.agent_images,
            |stem| Some(stem.to_ascii_lowercase()),
        );
        load_png_dir(
            cache,
            &root.join("tiers"),
            24.0,
            wait_sync,
            &mut self.tier_images,
            |stem| stem.parse::<u32>().ok(),
        );
    }

    fn hydrate_shop_images(&mut self, wait_sync: bool) {
        let root = self.assets_manifest_root();
        let Some(cache) = &self.image_cache else {
            return;
        };
        if let Some(shop) = &self.shop {
            let ids: HashSet<_> = shop
                .daily_offers
                .iter()
                .map(|o| &o.offer_id)
                .chain(shop.night_market.iter().map(|o| &o.offer_id))
                .chain(shop.featured_bundle.iter().map(|b| &b.bundle_uuid))
                .map(|id| id.to_ascii_lowercase())
                .collect();
            self.shop_images.retain(|key, _| ids.contains(key));
            let shop_dir = root.join("shop");
            for key in ids {
                if !key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                {
                    continue;
                }
                let path = shop_dir.join(format!("{key}.png"));
                if !self.shop_images.contains_key(&key) && path.is_file() {
                    let img = cache.file_scaled(&path, 220.0, 2.0);
                    if wait_sync {
                        let _ = img.wait();
                    }
                    self.shop_images.insert(key, img);
                }
            }
        }
    }

    fn hydrate_single_map_image(&mut self, map_id: &str, wait_sync: bool) {
        let key: String = self
            .resolve_map_name(map_id)
            .unwrap_or_else(|| map_id.rsplit('/').next().unwrap_or(map_id).to_string())
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if key.is_empty() || self.map_images.contains_key(&key) {
            return;
        }
        let path = self
            .assets_manifest_root()
            .join("maps")
            .join(format!("{key}.png"));
        let Some(cache) = &self.image_cache else {
            return;
        };
        if path.is_file() {
            // Keep only the active map banner in memory.
            self.map_images.clear();
            let img = cache.file_scaled(&path, 520.0, 2.0);
            if wait_sync {
                let _ = img.wait();
            }
            self.map_images.insert(key, img);
        }
    }

    /// Preload cached Agent, Rank, Shop, and Map PNGs into `ImageCache` off the frame loop.
    /// In headless fixture scenes (`wait_sync = true`), awaits decode so `--snap` renders real PNGs.
    pub fn hydrate_icon_images(&mut self, wait_sync: bool) {
        if !self.ensure_image_cache() {
            return;
        }
        self.hydrate_agent_and_tier_images(wait_sync);
        self.hydrate_shop_images(wait_sync);

        // Load cached map listViewIcon banner PNGs (fixture scenes or explicit full hydrate).
        let maps_dir = self.assets_manifest_root().join("maps");
        let Some(cache) = &self.image_cache else {
            return;
        };
        load_png_dir(
            cache,
            &maps_dir,
            520.0,
            wait_sync,
            &mut self.map_images,
            |stem| Some(stem.to_ascii_lowercase()),
        );
    }

    /// Release off-screen caches when Rune's idle rest timer fires.
    pub fn on_rest_cleanup(&mut self) {
        if self.live_match.is_none() {
            self.map_images.clear();
        }
        if self.route != Route::Shop && self.shop.is_none() {
            self.shop_images.clear();
        }
        if !self.is_fixture_scene {
            self.send_cmd(RiotCommand::ShrinkStorageMemory);
        }
    }

    pub fn map_image(&self, map_id: &str) -> Option<&Image> {
        if map_id.is_empty() {
            return None;
        }
        if let Some(name) = self.resolve_map_name(map_id) {
            let key: String = name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if let Some(img) = self.map_images.get(&key) {
                return Some(img);
            }
        }
        let direct: String = map_id
            .rsplit('/')
            .next()
            .unwrap_or(map_id)
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        self.map_images.get(&direct)
    }

    pub fn shop_image(&self, id: &str) -> Option<&Image> {
        self.shop_images.get(&id.to_ascii_lowercase())
    }

    pub fn agent_image(&self, character_id: &str) -> Option<&Image> {
        if character_id.is_empty() {
            return None;
        }
        self.agent_images.get(&character_id.to_ascii_lowercase())
    }

    pub fn tier_image(&self, tier: u32) -> Option<&Image> {
        self.tier_images.get(&tier)
    }

    pub fn apply_logging(&mut self) {
        if self.is_fixture_scene || crate::runtime::is_offline() {
            return;
        }
        let enabled = self.settings.logging_enabled() || crate::runtime::force_live_diagnostics();
        if !crate::diagnostics::configure(enabled) {
            self.settings.diagnostic_logging = Some(false);
            self.toast_message = Some("Could not open the diagnostic log folder".into());
        }
    }

    pub fn persist_settings(&mut self) {
        if self.is_fixture_scene || crate::runtime::is_offline() {
            return;
        }
        let cfg = ConfigFile::default_file();
        if let Err(e) = cfg.save(&self.settings) {
            self.toast_message = Some(format!("Failed to save config.toml: {e}"));
        }
    }

    pub fn twitch_stream(&self, puuid: &str) -> Option<&TwitchStreamInfo> {
        if !self.settings.twitch_live_enabled {
            return None;
        }
        self.twitch_streams.get(&puuid.to_ascii_lowercase())
    }

    /// Trigger a single batched Twitch GQL lookup for unmasked players in the active match.
    pub fn trigger_twitch_check_for_live_match(&mut self) {
        if self.is_fixture_scene || !self.settings.twitch_live_enabled {
            return;
        }
        let Some(lm) = &self.live_match else { return };
        let Some(tx) = &self.cmd_tx else { return };

        let mut to_check: Vec<(String, String, String)> = Vec::new();
        for p in &lm.players {
            let Some(rec) = &p.record else { continue };
            if rec.game_name.is_empty() {
                continue;
            }
            let riot_id = rec.riot_id();
            let proj = ProjectedIdentity::project(
                Some(&riot_id),
                None,
                p.incognito,
                p.account_level,
                p.hide_account_level,
                self.settings.streamer_mode,
            );
            // Streamer Mode privacy: never query Twitch for masked Incognito players.
            if proj.is_masked {
                continue;
            }
            let key = format!("{}:{}", lm.match_id, p.puuid.to_ascii_lowercase());
            if self.twitch_checked_keys.insert(key) {
                to_check.push((
                    p.puuid.to_ascii_lowercase(),
                    rec.game_name.clone(),
                    rec.tag_line.clone(),
                ));
            }
        }
        if !to_check.is_empty() {
            let _ = tx.send(RiotCommand::CheckTwitchStreams(to_check));
        }
    }

    pub fn player_name(&self, puuid: &str, known: Option<String>) -> Option<String> {
        known.filter(|id| !id.trim().is_empty()).or_else(|| {
            self.all_players
                .iter()
                .find(|r| r.puuid.eq_ignore_ascii_case(puuid) && !r.game_name.trim().is_empty())
                .map(PlayerRecord::riot_id)
        })
    }

    pub fn resolve_missing_recorded_match_names(&mut self) {
        const MAX_RECORDED_NAME_RETRIES: u8 = 2;
        let Some(tx) = &self.cmd_tx else { return };
        let active_id = self.active_match_id().map(str::to_owned);
        let mut missing: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for rec in self.recorded_matches.iter().take(10) {
            if active_id.as_deref() == Some(rec.match_id.as_str()) {
                continue;
            }
            for p in &rec.players {
                let trimmed = p.puuid.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let key = trimmed.to_ascii_lowercase();
                if self.name_retry_attempts.get(&key).copied().unwrap_or(0)
                    >= MAX_RECORDED_NAME_RETRIES
                {
                    continue;
                }
                if self.player_name(trimmed, p.riot_id.clone()).is_none() && seen.insert(key) {
                    missing.push(trimmed.to_string());
                }
            }
        }
        if !missing.is_empty() {
            missing.truncate(10);
            for puuid in &missing {
                let entry = self
                    .name_retry_attempts
                    .entry(puuid.to_ascii_lowercase())
                    .or_insert(0);
                *entry = entry.saturating_add(1);
            }
            if self.name_retry_attempts.len() > 256 {
                let recent_keys: HashSet<String> = self
                    .recorded_matches
                    .iter()
                    .take(10)
                    .flat_map(|r| r.players.iter().map(|p| p.puuid.to_ascii_lowercase()))
                    .collect();
                self.name_retry_attempts
                    .retain(|k, _| recent_keys.contains(k));
            }
            let _ = tx.send(RiotCommand::ResolveNames(missing));
        }
    }

    pub fn record_live_match_snapshot(&mut self) {
        if self.is_fixture_scene || self.phase != GamePhase::InGame {
            return;
        }
        let Some(lm) = &self.live_match else { return };
        let Some(self_puuid) = &self.self_puuid else {
            return;
        };
        if lm.match_id.is_empty() {
            return;
        }
        let self_agent_id = lm
            .players
            .iter()
            .find(|p| p.is_self)
            .map(|p| p.character_id.clone())
            .unwrap_or_default();
        let players: Vec<RecordedMatchPlayer> = lm
            .players
            .iter()
            .map(|p| RecordedMatchPlayer {
                puuid: p.puuid.clone(),
                riot_id: p
                    .record
                    .as_ref()
                    .filter(|r| !r.game_name.trim().is_empty())
                    .map(PlayerRecord::riot_id),
                incognito: p.incognito,
                hide_account_level: p.hide_account_level,
                account_level: p.account_level,
                team: p.team,
                role: p.role,
                is_self: p.is_self,
                character_id: p.character_id.clone(),
                recorded_tier: p.current_rank.as_ref().map(|r| r.tier),
                recorded_rr: p.current_rank.as_ref().and_then(|r| r.rr),
                kills: None,
                deaths: None,
                assists: None,
                party_id: p.party_id.clone(),
            })
            .collect();
        let queue_resolved = if !lm.queue_id.is_empty() {
            lm.queue_id.clone()
        } else {
            let q = self
                .catalog
                .queue_display_name(&lm.queue_id, &lm.mode_id, lm.is_custom);
            if !q.is_empty() {
                q
            } else if lm.is_ffa {
                "deathmatch".to_string()
            } else if lm.mode_id.starts_with('/') {
                String::new()
            } else {
                lm.mode_id.clone()
            }
        };
        let rec = RecordedMatch {
            match_id: lm.match_id.clone(),
            self_puuid: self_puuid.to_ascii_lowercase(),
            self_riot_id: self.self_riot_id.clone().unwrap_or_default(),
            map_id: lm.map_id.clone(),
            queue_id: queue_resolved,
            server_label: lm.server_label.clone(),
            is_ffa: lm.is_ffa,
            self_team: lm.self_team,
            self_agent_id,
            outcome: MatchOutcome::Unknown,
            ally_rounds: None,
            enemy_rounds: None,
            self_kills: None,
            self_deaths: None,
            self_assists: None,
            self_rr_delta: None,
            started_at: Utc::now().timestamp(),
            finalized: false,
            players,
            ..Default::default()
        };
        if let Some(existing) = self.recorded_matches.iter_mut().find(|m| {
            m.match_id == rec.match_id && m.self_puuid.eq_ignore_ascii_case(&rec.self_puuid)
        }) {
            if !existing.finalized {
                *existing = rec.clone();
            }
        } else {
            self.recorded_matches.insert(0, rec.clone());
            self.recorded_matches.truncate(200);
        }
        self.refresh_self_recent_matches();
        self.match_write_gen = self.match_write_gen.wrapping_add(1);
        self.send_cmd(RiotCommand::UpsertRecordedMatch {
            record: rec,
            refresh_list: true,
            write_gen: self.match_write_gen,
        });
    }

    fn fill_missing_roster_names_from_players(&mut self) -> bool {
        if self.all_players.is_empty() || self.recorded_matches.is_empty() {
            return false;
        }
        let by_puuid: HashMap<String, String> = self
            .all_players
            .iter()
            .filter(|r| !r.game_name.trim().is_empty())
            .map(|r| (r.puuid.to_ascii_lowercase(), r.riot_id()))
            .collect();
        if by_puuid.is_empty() {
            return false;
        }
        let mut changed = false;
        for rec in &mut self.recorded_matches {
            for p in &mut rec.players {
                if p.riot_id.as_deref().is_none_or(|id| id.trim().is_empty())
                    && let Some(name) = by_puuid.get(&p.puuid.to_ascii_lowercase())
                {
                    p.riot_id = Some(name.clone());
                    changed = true;
                }
            }
        }
        changed
    }

    /// Derive the Menu recent-match strip and last-match summary from local recorded matches.
    pub fn refresh_self_recent_matches(&mut self) {
        if self.is_fixture_scene {
            return;
        }
        let self_puuid = self.self_puuid.as_deref();
        self.self_recent_matches = self
            .recorded_matches
            .iter()
            .filter(|m| {
                m.finalized && self_puuid.is_none_or(|p| m.self_puuid.eq_ignore_ascii_case(p))
            })
            .take(10)
            .map(|m| {
                let agent_id = if !m.self_agent_id.is_empty() {
                    m.self_agent_id.clone()
                } else {
                    m.players
                        .iter()
                        .find(|p| p.is_self)
                        .map(|p| p.character_id.clone())
                        .unwrap_or_default()
                };
                let rounds_played = match (m.ally_rounds, m.enemy_rounds) {
                    (Some(a), Some(e)) => a + e,
                    _ => 0,
                };
                MatchSummary {
                    match_id: m.match_id.clone(),
                    map_id: m.map_id.clone(),
                    queue_id: m.queue_id.clone(),
                    agent_id,
                    started_at: m.started_at,
                    outcome: m.outcome,
                    surrendered: false,
                    ally_rounds: m.ally_rounds,
                    enemy_rounds: m.enemy_rounds,
                    kills: m.self_kills.unwrap_or(0),
                    deaths: m.self_deaths.unwrap_or(0),
                    assists: m.self_assists.unwrap_or(0),
                    score: 0,
                    rounds_played,
                    damage: None,
                    headshots: None,
                    bodyshots: None,
                    legshots: None,
                    combat: Default::default(),
                    rr_delta: m.self_rr_delta,
                }
            })
            .collect();
    }

    pub fn open_inspector(&mut self, puuid: String) {
        self.next_inspector_gen = self.next_inspector_gen.wrapping_add(1);
        let generation = self.next_inspector_gen;
        let existing_dodge = self.find_player_record(&puuid).and_then(|r| r.dodge);
        let mut ins = InspectorState::new(puuid.clone(), generation, existing_dodge.as_ref());
        ins.loading = false;
        self.inspector = Some(ins);
        if !self.is_fixture_scene {
            self.send_cmd(RiotCommand::LoadPlayerEncounters { puuid, generation });
        }
    }

    /// Count how many previous locally recorded matches include `puuid` as another player
    /// (zero I/O; excludes the currently active live match so fresh lobbies show `—`).
    pub fn local_seen_count(&self, puuid: &str) -> usize {
        let active_match_id = self.live_match.as_ref().map(|m| m.match_id.as_str());
        self.recorded_matches
            .iter()
            .filter(|m| {
                if active_match_id.is_some_and(|active| !active.is_empty() && m.match_id == active)
                {
                    return false;
                }
                m.players
                    .iter()
                    .any(|p| !p.is_self && p.puuid.eq_ignore_ascii_case(puuid))
            })
            .count()
    }

    /// Return the current user's party ID in the active live match, if known.
    pub fn self_live_party_id(&self) -> Option<&str> {
        self.live_match
            .as_ref()
            .and_then(|lm| lm.players.iter().find(|p| p.is_self))
            .and_then(|p| p.party_id.as_deref())
            .filter(|id| !id.is_empty())
    }

    /// Whether a roster player should be skipped by `Open All` / `Open Team` / `Open Allies`
    /// based on the user's self/party bulk-open exclusion settings.
    pub fn is_excluded_from_bulk_open(
        &self,
        p: &crate::riot::RosterPlayer,
        self_party_id: Option<&str>,
    ) -> bool {
        let is_self = p.is_self
            || self
                .self_puuid
                .as_deref()
                .is_some_and(|sp| sp.eq_ignore_ascii_case(&p.puuid));
        if is_self {
            return self.settings.bulk_open_ignore_self;
        }
        if !self.settings.bulk_open_ignore_party {
            return false;
        }
        if let (Some(my_party), Some(their_party)) = (self_party_id, p.party_id.as_deref())
            && !their_party.is_empty()
            && my_party.eq_ignore_ascii_case(their_party)
        {
            return true;
        }
        self.party.as_ref().is_some_and(|party| {
            party
                .members
                .iter()
                .any(|m| m.puuid.eq_ignore_ascii_case(&p.puuid))
        })
    }

    /// Open a single player in the chosen enabled external tool (respecting Streamer Mode).
    pub fn open_player_in_tool(
        &mut self,
        puuid: &str,
        riot_id: Option<&str>,
        incognito: Option<bool>,
        tool_idx: usize,
    ) {
        let proj = crate::models::ProjectedIdentity::project(
            riot_id,
            None,
            incognito,
            None,
            None,
            self.masks_current_view(),
        );
        if !proj.can_open_external {
            self.toast_message = Some(
                if proj.is_masked {
                    "Player is hidden by Streamer Mode"
                } else {
                    "Riot ID unavailable"
                }
                .to_string(),
            );
            return;
        }
        let enabled: Vec<_> = self
            .settings
            .external_tools
            .iter()
            .filter(|t| t.profile_enabled())
            .collect();
        let Some(tool) = enabled.get(tool_idx).or_else(|| enabled.first()) else {
            self.route = Route::Settings;
            self.settings_category = SettingsCategory::ExternalLinks;
            return;
        };
        let id = riot_id.unwrap_or_default();
        let (name, tag) = id.split_once('#').unwrap_or((id, ""));
        match crate::models::expand_template(&tool.url_template, puuid, name, tag) {
            Ok(url) => {
                if let Err(e) = crate::platform::open_external_url(&url) {
                    self.toast_message = Some(e);
                }
            }
            Err(e) => self.toast_message = Some(e),
        }
    }

    /// Open a team/lobby batch of players in the chosen enabled external tool, skipping
    /// Streamer-Mode-masked or unresolved players.
    pub fn open_players_batch_in_tool(
        &mut self,
        players: &[crate::riot::RosterPlayer],
        tool_idx: usize,
        group_label: &str,
    ) {
        let enabled: Vec<_> = self
            .settings
            .external_tools
            .iter()
            .filter(|t| t.profile_enabled())
            .cloned()
            .collect();
        let Some(tool) = enabled.get(tool_idx).or_else(|| enabled.first()) else {
            self.route = Route::Settings;
            self.settings_category = SettingsCategory::ExternalLinks;
            return;
        };
        let self_party_id = self.self_live_party_id().map(str::to_string);
        let mut urls = Vec::new();
        let mut skipped = 0usize;
        for p in players {
            if p.role != crate::models::ParticipantRole::Player
                || self.is_excluded_from_bulk_open(p, self_party_id.as_deref())
            {
                continue;
            }
            let riot_id = p
                .record
                .as_ref()
                .map(|r| r.riot_id())
                .filter(|s| !s.is_empty());
            let proj = crate::models::ProjectedIdentity::project(
                riot_id.as_deref(),
                None,
                p.incognito,
                p.account_level,
                p.hide_account_level,
                self.settings.streamer_mode,
            );
            if !proj.can_open_external {
                skipped += 1;
                continue;
            }
            let id = riot_id.as_deref().unwrap_or_default();
            let (name, tag) = id.split_once('#').unwrap_or((id, ""));
            if let Ok(url) = crate::models::expand_template(&tool.url_template, &p.puuid, name, tag)
            {
                urls.push(url);
            }
        }
        self.batch_open_menu = None;
        if urls.is_empty() {
            self.toast_message = Some(if skipped > 0 {
                format!("No {group_label} profiles have a visible Riot ID")
            } else {
                format!("No {group_label} profiles available to open")
            });
            return;
        }
        match crate::platform::open_external_urls_batch(urls) {
            Ok(n) => {
                let msg = if skipped > 0 {
                    format!(
                        "Opening {n} {} on {} ({skipped} unavailable)",
                        if n == 1 { "profile" } else { "profiles" },
                        tool.name
                    )
                } else {
                    format!(
                        "Opening {n} {} on {}",
                        if n == 1 { "profile" } else { "profiles" },
                        tool.name
                    )
                };
                self.toast_message = Some(msg);
            }
            Err(e) => self.toast_message = Some(e),
        }
    }

    pub fn toggle_dodge_quick(&mut self, puuid: &str) {
        let is_flagged = self
            .find_player_record(puuid)
            .and_then(|r| r.dodge)
            .is_some();
        if is_flagged {
            self.remove_dodge_for_puuid(puuid);
        } else {
            let now = chrono::Utc::now().timestamp();
            self.apply_dodge_in_memory(
                puuid,
                Some(DodgeEntry {
                    puuid: puuid.to_string(),
                    note: String::new(),
                    created_at: now,
                    updated_at: now,
                }),
            );
            if !self.is_fixture_scene {
                self.directory_mutation_gen = self.directory_mutation_gen.wrapping_add(1);
                self.send_cmd(RiotCommand::SetDodge {
                    puuid: puuid.to_string(),
                    note: String::new(),
                    timestamp: now,
                    mutation_gen: self.directory_mutation_gen,
                });
            }
            self.toast_message = Some("Added to Dodge List".to_string());
        }
    }

    fn clear_friends_state(&mut self) {
        self.sync.reset_friends();
        self.friends.clear();
        self.friends_status = FriendsStatus::Idle;
        self.friends_search_edit = TextEdit::default();
        self.friends_offline_open = false;
        self.active_whisper = None;
        self.whisper_drafts.clear();
        self.whisper_inspector_return = false;
        self.friend_requests.clear();
        self.friend_requests_open = false;
        self.friend_requests_status = FriendsStatus::Idle;
        self.friend_request_input = TextEdit::default();
        self.friend_request_error = None;
        self.friend_request_pending_pids.clear();
        self.friend_request_sending = false;
        self.optimistic_friend_requests.clear();
    }

    fn clear_blocklist_state(&mut self) {
        self.sync.reset_blocklist();
        self.roster_block = None;
        self.blocked_players.clear();
        self.block_pending = false;
        self.optimistic_unblocks.clear();
        self.optimistic_roster_block = None;
        self.block_input = TextEdit::default();
        self.blocklist_status = FriendsStatus::Idle;
        self.block_search = TextEdit::default();
    }

    fn clear_shop_state(&mut self) {
        self.sync.reset_shop();
        self.shop = None;
        self.shop_status = ShopStatus::Idle;
        self.shop_images.clear();
    }

    pub fn apply_feature_settings(&mut self) {
        if !self.settings.friends_enabled {
            self.clear_friends_state();
        }
        if !self.settings.blocklist_enabled {
            self.clear_blocklist_state();
        }
        if !self.settings.shop_enabled {
            self.clear_shop_state();
        }
        if self.settings.blocklist_enabled
            && self.live_match.is_some()
            && self.blocklist_status == FriendsStatus::Idle
        {
            self.request_blocklist();
        }
        if !self.settings.players_enabled {
            self.players_renamed_only = false;
        }
        let leaving = !super::route_enabled(self, self.route);
        if (!self.settings.players_enabled && !self.settings.dodge_list_enabled)
            || (leaving && matches!(self.route, Route::PlayersHistory | Route::DodgeList))
        {
            self.search_edit = TextEdit::default();
        }
        if leaving {
            if self.inspector.is_some() {
                self.close_inspector();
            }
            self.route = Route::LiveMatch;
        }
    }

    pub fn request_friends(&mut self) {
        if !self.settings.friends_enabled {
            self.friends_status = FriendsStatus::Idle;
            return;
        }
        if matches!(self.phase, GamePhase::WaitingForRiot) {
            self.friends_status = FriendsStatus::Idle;
            return;
        }
        if self.is_fixture_scene || self.friends_status == FriendsStatus::Loading {
            return;
        }
        self.friends_status = FriendsStatus::Loading;
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(RiotCommand::LoadFriends);
        }
    }

    pub fn request_shop(&mut self, manual: bool) {
        if !self.settings.shop_enabled {
            return;
        }
        let Some(owner) = self.self_puuid.as_ref() else {
            return;
        };
        if matches!(
            self.phase,
            GamePhase::WaitingForRiot | GamePhase::WaitingForValorant { .. }
        ) || !self.shop_status.can_request(manual, self.shop.is_some())
        {
            return;
        }
        self.shop_status = if self
            .cmd_tx
            .as_ref()
            .is_some_and(|tx| tx.send(RiotCommand::LoadShop(owner.clone())).is_ok())
        {
            ShopStatus::Loading
        } else {
            ShopStatus::Failed
        };
    }

    pub fn close_inspector(&mut self) {
        self.inspector = None;
        self.send_cmd(RiotCommand::CloseInspector);
    }

    pub fn find_roster_player(&self, puuid: &str) -> Option<&RosterPlayer> {
        self.live_match
            .as_ref()?
            .players
            .iter()
            .find(|p| p.puuid.eq_ignore_ascii_case(puuid))
    }

    pub fn find_player_record(&self, puuid: &str) -> Option<PlayerRecord> {
        if let Some(rp) = self.find_roster_player(puuid)
            && let Some(rec) = &rp.record
        {
            return Some(rec.clone());
        }
        if let Some(rec) = self
            .dodged_players
            .iter()
            .find(|r| r.puuid.eq_ignore_ascii_case(puuid))
        {
            return Some(rec.clone());
        }
        if let Some(rec) = self
            .all_players
            .iter()
            .find(|r| r.puuid.eq_ignore_ascii_case(puuid))
        {
            return Some(rec.clone());
        }
        None
    }

    pub fn toggle_dodge_for_inspector(&mut self) {
        let Some(ins) = &self.inspector else { return };
        let puuid = ins.puuid.clone();
        let is_flagged = self
            .find_player_record(&puuid)
            .and_then(|r| r.dodge)
            .is_some();
        if is_flagged {
            self.remove_dodge_for_puuid(&puuid);
        } else {
            self.save_dodge_for_inspector();
        }
    }

    pub fn save_dodge_for_inspector(&mut self) {
        let Some(ins) = &self.inspector else { return };
        let puuid = ins.puuid.clone();
        let note = ins.note_draft.text.trim().to_string();
        let now = Utc::now().timestamp();

        let entry = DodgeEntry {
            puuid: puuid.clone(),
            note: note.clone(),
            created_at: now,
            updated_at: now,
        };

        self.apply_dodge_in_memory(&puuid, Some(entry));
        if !self.is_fixture_scene {
            self.directory_mutation_gen = self.directory_mutation_gen.wrapping_add(1);
            self.send_cmd(RiotCommand::SetDodge {
                puuid,
                note,
                timestamp: now,
                mutation_gen: self.directory_mutation_gen,
            });
        }
        self.toast_message = Some("Saved to Dodge List".to_string());
    }

    pub fn remove_dodge_for_puuid(&mut self, puuid: &str) {
        let removed = self.find_player_record(puuid).and_then(|r| r.dodge);
        if let Some(old) = removed {
            self.undo_dodge = Some(old);
            self.apply_dodge_in_memory(puuid, None);
            if !self.is_fixture_scene {
                self.directory_mutation_gen = self.directory_mutation_gen.wrapping_add(1);
                self.send_cmd(RiotCommand::RemoveDodge {
                    puuid: puuid.to_string(),
                    mutation_gen: self.directory_mutation_gen,
                });
            }
            self.toast_message = Some("Removed from Dodge List".to_string());
        }
    }

    pub fn undo_last_dodge_removal(&mut self) {
        let Some(old) = self.undo_dodge.take() else {
            return;
        };
        let puuid = old.puuid.clone();
        let note = old.note.clone();
        let timestamp = old.updated_at;
        self.apply_dodge_in_memory(&puuid, Some(old));
        if !self.is_fixture_scene {
            self.directory_mutation_gen = self.directory_mutation_gen.wrapping_add(1);
            self.send_cmd(RiotCommand::SetDodge {
                puuid,
                note,
                timestamp,
                mutation_gen: self.directory_mutation_gen,
            });
        }
        self.toast_message = Some("Restored Dodge List entry".to_string());
    }

    fn apply_dodge_in_memory(&mut self, puuid: &str, entry: Option<DodgeEntry>) {
        if let Some(lm) = &mut self.live_match {
            for p in &mut lm.players {
                if p.puuid.eq_ignore_ascii_case(puuid)
                    && let Some(rec) = &mut p.record
                {
                    rec.dodge = entry.clone();
                }
            }
        }
        for rec in &mut self.all_players {
            if rec.puuid.eq_ignore_ascii_case(puuid) {
                rec.dodge = entry.clone();
            }
        }
        if let Some(entry) = entry {
            if let Some(existing) = self
                .dodged_players
                .iter_mut()
                .find(|r| r.puuid.eq_ignore_ascii_case(puuid))
            {
                existing.dodge = Some(entry);
            } else if let Some(mut rec) = self.find_player_record(puuid) {
                rec.dodge = Some(entry);
                self.dodged_players.insert(0, rec);
            }
        } else {
            self.dodged_players
                .retain(|r| !r.puuid.eq_ignore_ascii_case(puuid));
        }
    }

    pub fn resolve_agent_name(&self, character_id: &str) -> Option<String> {
        if character_id.is_empty() {
            return None;
        }
        if let Some(name) = self.catalog.agent_name(character_id) {
            return Some(name.to_string());
        }
        match character_id {
            "sova" | "omen" | "sage" | "raze" | "fade" | "jett" | "cypher" | "neon" | "harbor"
            | "kayo" => Some(match character_id {
                "kayo" => "KAY/O".to_string(),
                other => {
                    let mut chars = other.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                        None => String::new(),
                    }
                }
            }),
            _ => None,
        }
    }

    pub fn resolve_map_name(&self, map_id: &str) -> Option<String> {
        if map_id.is_empty() {
            return None;
        }
        if let Some(name) = self.catalog.map_name(map_id) {
            return Some(name.to_string());
        }
        let last = map_id.rsplit('/').next().unwrap_or(map_id);
        if last.is_empty() {
            None
        } else {
            Some(last.to_string())
        }
    }

    /// Process queued background `RiotEvent`s on the UI thread.
    pub fn drain_riot_events(&mut self) -> bool {
        let Some(queue) = &self.events else {
            return false;
        };
        let drained: Vec<RiotEvent> = {
            let Ok(mut guard) = queue.lock() else {
                return false;
            };
            if guard.is_empty() {
                return false;
            }
            std::mem::take(&mut *guard)
        };

        let previous_active = self.active_match_id().map(str::to_owned);
        // Flush each rank batch before a possible match or account transition.
        let mut ranks_changed = false;
        for ev in drained {
            if ranks_changed && !matches!(&ev, RiotEvent::PlayerRankLoaded { .. }) {
                self.persist_live_ranks();
                ranks_changed = false;
            }
            match ev {
                RiotEvent::BootstrapLoaded {
                    db_path_display,
                    dodged_players,
                    all_players,
                    recorded_matches,
                    catalog,
                } => {
                    self.db_path_display = db_path_display;
                    self.dodged_players = dodged_players;
                    self.all_players = all_players;
                    self.recorded_matches = recorded_matches;
                    self.refresh_self_recent_matches();
                    self.catalog = catalog;
                    self.hydrate_visible_icons();
                }
                RiotEvent::PhaseChanged {
                    phase,
                    self_puuid,
                    self_riot_id,
                } => {
                    let entered_postgame =
                        phase == GamePhase::PostGame && self.phase != GamePhase::PostGame;
                    let entered_menu = phase == GamePhase::Menu
                        && !matches!(self.phase, GamePhase::Menu | GamePhase::InQueue { .. });
                    let entered_lobby_from_waiting = matches!(
                        self.phase,
                        GamePhase::WaitingForRiot | GamePhase::WaitingForValorant { .. }
                    ) && matches!(
                        phase,
                        GamePhase::Menu | GamePhase::InQueue { .. } | GamePhase::PostGame
                    );
                    let account_changed = self_puuid.as_ref().is_some_and(|next| {
                        self.self_puuid
                            .as_ref()
                            .is_some_and(|old| !old.eq_ignore_ascii_case(next))
                    });
                    if matches!(phase, GamePhase::WaitingForRiot) || account_changed {
                        self.clear_friends_state();
                        self.clear_blocklist_state();
                    }
                    if matches!(
                        phase,
                        GamePhase::WaitingForRiot | GamePhase::WaitingForValorant { .. }
                    ) || account_changed
                    {
                        self.self_puuid = None;
                        self.self_riot_id = None;
                        self.self_current_rank = None;
                        self.self_peak_rank = None;
                        self.self_level = None;
                        self.self_recent_matches.clear();
                        self.account_penalties.clear();
                        self.penalties_unverified = false;
                        self.penalties_expanded = false;
                        self.valorant_active = false;
                        self.clear_party_state();
                        self.inspector = None;
                        self.clear_shop_state();
                        self.twitch_streams.clear();
                        self.twitch_checked_keys.clear();
                        self.toast_message = None;
                        self.toast_shown_at = None;
                        self.rate_limit_banner = None;
                        self.live_match = None;
                        self.notified_match_keys.clear();
                        self.name_retry_attempts.clear();
                    }
                    if !matches!(phase, GamePhase::PreGame | GamePhase::InGame) {
                        self.live_match = None;
                        self.cancel_roster_block();
                        self.notified_match_keys.clear();
                        self.twitch_checked_keys.clear();
                        self.twitch_streams.clear();
                    }
                    self.phase = phase.clone();
                    if let Some(p) = self_puuid {
                        self.self_puuid = Some(p);
                        self.refresh_self_recent_matches();
                    }
                    if let Some(id) = self_riot_id {
                        self.self_riot_id = Some(id);
                    }
                    if (entered_menu || entered_lobby_from_waiting) && !self.is_fixture_scene {
                        self.request_penalties();
                        self.request_party();
                    }
                    if self.settings.shop_enabled && self.route == Route::Shop {
                        self.request_shop(false);
                    }
                    if self.settings.friends_enabled
                        && self.route == Route::Friends
                        && !matches!(self.phase, GamePhase::WaitingForRiot)
                        && self.friends_status == FriendsStatus::Idle
                        && self.friends.is_empty()
                    {
                        self.request_friends();
                        self.request_friend_requests();
                    }
                    if self.settings.blocklist_enabled
                        && self.route == Route::Blocklist
                        && !matches!(self.phase, GamePhase::WaitingForRiot)
                        && self.blocklist_status == FriendsStatus::Idle
                        && self.blocked_players.is_empty()
                    {
                        self.request_blocklist();
                    }
                    self.hydrate_visible_icons();
                    if (entered_postgame || entered_menu) && !self.is_fixture_scene {
                        self.resolve_missing_recorded_match_names();
                    }
                }
                RiotEvent::SelfRankUpdated {
                    current,
                    peak,
                    account_level,
                } => {
                    if current.is_some() {
                        self.self_current_rank = current;
                    }
                    if peak.is_some() {
                        self.self_peak_rank = peak;
                    }
                    if let Some(lvl) = account_level {
                        self.self_level = Some(lvl);
                    }
                }
                RiotEvent::NamesResolved(records) => {
                    for rec in &records {
                        let has_name = !rec.game_name.trim().is_empty();
                        if has_name {
                            self.name_retry_attempts
                                .remove(&rec.puuid.to_ascii_lowercase());
                        }
                        if let Some(lm) = &mut self.live_match {
                            for p in &mut lm.players {
                                if p.puuid.eq_ignore_ascii_case(&rec.puuid) {
                                    let keep_existing_name = !has_name
                                        && p.record
                                            .as_ref()
                                            .is_some_and(|old| !old.game_name.trim().is_empty());
                                    if !keep_existing_name {
                                        p.record = Some(rec.clone());
                                    }
                                }
                            }
                        }
                        if let Some(existing) = self
                            .all_players
                            .iter_mut()
                            .find(|r| r.puuid.eq_ignore_ascii_case(&rec.puuid))
                        {
                            if has_name || existing.game_name.trim().is_empty() {
                                *existing = rec.clone();
                            } else {
                                existing.last_incognito = rec.last_incognito;
                                existing.last_seen_at = existing.last_seen_at.max(rec.last_seen_at);
                            }
                        } else {
                            self.all_players.push(rec.clone());
                        }
                        if let Some(existing) = self
                            .dodged_players
                            .iter_mut()
                            .find(|r| r.puuid.eq_ignore_ascii_case(&rec.puuid))
                        {
                            if has_name || existing.game_name.trim().is_empty() {
                                *existing = rec.clone();
                            } else {
                                existing.last_incognito = rec.last_incognito;
                                existing.last_seen_at = existing.last_seen_at.max(rec.last_seen_at);
                            }
                        }
                    }
                    if self.fill_missing_roster_names_from_players() {
                        super::match_history::invalidate_suggestions();
                        if self.history_filtered_matches.is_some()
                            || self.history_insights_tab
                            || !self.history_rules.is_empty()
                            || !self.history_search_edit.text.trim().is_empty()
                        {
                            self.trigger_history_query();
                        }
                    }
                    self.record_live_match_snapshot();
                    self.trigger_twitch_check_for_live_match();
                }
                RiotEvent::MatchUpdated(snap) => {
                    if !matches!(self.phase, GamePhase::PreGame | GamePhase::InGame) {
                        continue;
                    }
                    let same_match = self
                        .live_match
                        .as_ref()
                        .is_some_and(|old| old.match_id == snap.match_id);
                    if !same_match {
                        self.cancel_roster_block();
                        self.request_blocklist();
                        self.twitch_checked_keys.clear();
                        self.twitch_streams.clear();
                        self.notified_match_keys.clear();
                    }
                    if self.phase == GamePhase::PreGame
                        && self.settings.match_found_toast_enabled
                        && !self.is_fixture_scene
                        && !snap.match_id.is_empty()
                        && self.notified_pregame_match_id.as_deref()
                            != Some(snap.match_id.as_str())
                    {
                        self.notified_pregame_match_id = Some(snap.match_id.clone());
                        platform::send_match_found_toast();
                    }
                    if self.settings.dodge_list_enabled && self.settings.dodge_toast_enabled {
                        let mut newly_flagged = 0usize;
                        for p in &snap.players {
                            if p.record.as_ref().and_then(|r| r.dodge.as_ref()).is_some() {
                                let dedupe_key = format!("{}:{}", snap.match_id, p.puuid);
                                if self.notified_match_keys.insert(dedupe_key) {
                                    newly_flagged += 1;
                                }
                            }
                        }
                        if newly_flagged > 0 {
                            platform::send_dodge_match_toast(newly_flagged);
                        }
                    }
                    if self.phase == GamePhase::PreGame && same_match {
                        if let Some(existing) = &mut self.live_match {
                            merge_pregame_snapshot(existing, snap);
                        }
                    } else {
                        self.live_match = Some(snap);
                    }
                    self.hydrate_visible_icons();
                    self.record_live_match_snapshot();
                    self.trigger_twitch_check_for_live_match();
                }
                RiotEvent::TwitchStreamsLoaded(found) => {
                    for (puuid, info) in found {
                        self.twitch_streams.insert(puuid.to_ascii_lowercase(), info);
                    }
                }
                RiotEvent::PlayerRankLoaded {
                    match_id,
                    puuid,
                    current,
                    peak,
                } => {
                    if let Some(lm) = &mut self.live_match
                        && lm.match_id == match_id
                    {
                        for p in &mut lm.players {
                            if p.puuid.eq_ignore_ascii_case(&puuid) {
                                p.current_rank = current.clone();
                                p.peak_rank = peak.clone();
                                p.mmr_loading = false;
                                ranks_changed |= current.is_some();
                            }
                        }
                    }
                }
                RiotEvent::PlayerHistoryProgress {
                    puuid,
                    generation,
                    loaded,
                    total,
                    matches,
                    rate_limited_secs,
                } => {
                    let mut finalized_updates = Vec::new();
                    if loaded == total
                        && !matches.is_empty()
                        && self
                            .self_puuid
                            .as_deref()
                            .is_some_and(|sp| sp.eq_ignore_ascii_case(&puuid))
                        && !self.is_fixture_scene
                    {
                        for rec in &mut self.recorded_matches {
                            if rec.finalized {
                                continue;
                            }
                            if let Some(ms) = matches.iter().find(|m| m.match_id == rec.match_id) {
                                if !rec.is_ffa {
                                    rec.outcome = ms.outcome;
                                    rec.ally_rounds = ms.ally_rounds;
                                    rec.enemy_rounds = ms.enemy_rounds;
                                }
                                rec.self_kills = Some(ms.kills);
                                rec.self_deaths = Some(ms.deaths);
                                rec.self_assists = Some(ms.assists);
                                rec.finalized = true;
                                finalized_updates.push(rec.clone());
                            }
                        }
                    }
                    if !finalized_updates.is_empty() {
                        self.refresh_self_recent_matches();
                        self.match_write_gen = self.match_write_gen.wrapping_add(1);
                        self.send_cmd(RiotCommand::FinalizeRecordedMatches {
                            records: finalized_updates,
                            write_gen: self.match_write_gen,
                        });
                    }
                    if let Some(ins) = &mut self.inspector
                        && ins.puuid.eq_ignore_ascii_case(&puuid)
                        && ins.generation == generation
                    {
                        ins.loaded_count = loaded;
                        ins.total_count = total;
                        if ins.page_start == 0 {
                            ins.matches = matches;
                        } else {
                            for m in matches {
                                if !ins
                                    .matches
                                    .iter()
                                    .chain(&ins.older)
                                    .any(|p| p.match_id == m.match_id)
                                {
                                    ins.older.push(m);
                                }
                            }
                        }
                        ins.rate_limited_secs = rate_limited_secs;
                        ins.loading = loaded < total;
                    }
                }
                // A response may arrive after the user has switched a feature off.
                RiotEvent::ShopLoaded(_)
                | RiotEvent::ShopIconsReady
                | RiotEvent::ShopExpired
                | RiotEvent::ShopRefreshReady
                | RiotEvent::ShopFailed
                | RiotEvent::ShopRetryReady
                | RiotEvent::ShopLimited
                    if !self.settings.shop_enabled =>
                {
                    continue;
                }
                RiotEvent::FriendsLoaded(_)
                | RiotEvent::FriendsStopped
                | RiotEvent::FriendsUnavailable
                | RiotEvent::FriendsFailed
                | RiotEvent::WhisperSent { .. }
                | RiotEvent::WhisperLoadFailed { .. }
                | RiotEvent::WhisperLoaded { .. }
                | RiotEvent::WhisperMessageReceived(_)
                | RiotEvent::WhisperSendFailed { .. }
                | RiotEvent::FriendRequestsLoaded(_)
                | RiotEvent::FriendRequestsFailed { .. }
                | RiotEvent::FriendRequestMutationDone { .. }
                    if !self.settings.friends_enabled =>
                {
                    continue;
                }
                RiotEvent::BlocklistLoaded(_)
                | RiotEvent::BlocklistStopped
                | RiotEvent::BlocklistUnavailable
                | RiotEvent::BlocklistFailed
                | RiotEvent::UnblockFinished { .. }
                    if !self.settings.blocklist_enabled =>
                {
                    continue;
                }
                RiotEvent::ShopLoaded(shop) => {
                    if self.shop_status == ShopStatus::Loading {
                        self.sync.shop_loaded();
                        self.shop = Some(shop);
                        self.shop_status = ShopStatus::Fresh;
                        self.hydrate_visible_icons();
                    }
                }
                RiotEvent::ShopIconsReady => {
                    self.hydrate_visible_icons();
                }
                RiotEvent::ShopRefreshReady => {
                    if self.shop_status == ShopStatus::Fresh {
                        self.shop_status = ShopStatus::Idle;
                    }
                }
                RiotEvent::ShopFailed | RiotEvent::ShopRetryReady => {
                    if matches!(self.shop_status, ShopStatus::Loading | ShopStatus::Limited) {
                        self.sync.shop.finish(false, 300);
                        self.shop_status = ShopStatus::Failed;
                    }
                }
                RiotEvent::ShopLimited => {
                    self.shop_status = ShopStatus::Limited;
                }
                RiotEvent::FriendsLoaded(friends) => {
                    self.friends = friends;
                    self.friends_status = FriendsStatus::Loaded;
                    self.sync.friends.finish(true, 30);
                }
                RiotEvent::FriendsStopped => {
                    self.friends_status = FriendsStatus::ChatStopped;
                    self.sync.friends.finish(false, 30);
                }
                RiotEvent::FriendsUnavailable => {
                    self.friends_status = FriendsStatus::ChatUnavailable;
                    self.sync.friends.finish(false, 30);
                }
                RiotEvent::FriendsFailed => {
                    self.friends_status = FriendsStatus::Failed;
                    self.sync.friends.finish(false, 30);
                }
                RiotEvent::SocialChanged => self.sync.social_changed(),
                RiotEvent::ShopExpired => self.sync.shop.invalidate(),
                RiotEvent::WhisperSent { cid } => {
                    if let Some(w) = &mut self.active_whisper
                        && w.cid == cid
                    {
                        w.sending = false;
                        w.send_error = None;
                        self.sync.transcript.invalidate();
                    }
                }
                RiotEvent::WhisperLoadFailed { cid } => {
                    if let Some(w) = &mut self.active_whisper
                        && w.cid == cid
                    {
                        w.loading = false;
                        w.read_failed = true;
                        self.sync.transcript.finish(false, 8);
                    }
                }
                RiotEvent::WhisperLoaded { cid, mut messages } => {
                    if let Some(w) = &mut self.active_whisper
                        && w.cid == cid
                    {
                        // Preserve events delivered while the snapshot was in flight.
                        if w.messages.len() > w.read_len {
                            for msg in &w.messages {
                                if !messages.iter().any(|m| {
                                    if msg.id.is_empty() {
                                        m.time_ms == msg.time_ms
                                            && m.sender_puuid == msg.sender_puuid
                                            && m.body == msg.body
                                    } else {
                                        m.id == msg.id
                                    }
                                }) {
                                    messages.push(msg.clone());
                                }
                            }
                            messages.sort_by_key(|m| m.time_ms);
                        }
                        w.messages = messages;
                        w.loading = false;
                        w.read_failed = false;
                        self.sync.transcript.finish(true, 8);
                    }
                }
                RiotEvent::WhisperMessageReceived(msg) => {
                    if let Some(w) = &mut self.active_whisper
                        && (w.cid == msg.cid
                            || (!msg.is_self && msg.sender_puuid.eq_ignore_ascii_case(&w.puuid)))
                    {
                        let already =
                            !msg.id.is_empty() && w.messages.iter().any(|m| m.id == msg.id);
                        if !already {
                            w.messages.push(msg.clone());
                            w.messages.sort_by_key(|m| m.time_ms);
                        }
                        if msg.is_self {
                            w.sending = false;
                            w.send_error = None;
                        }
                    }
                }
                RiotEvent::WhisperSendFailed { cid, body, error } => {
                    if let Some(w) = &mut self.active_whisper
                        && w.cid == cid
                    {
                        w.sending = false;
                        w.send_error = Some(error);
                        if w.draft.text.trim().is_empty() {
                            w.draft = TextEdit::new(body);
                        }
                    }
                }
                RiotEvent::BlockPlayerFinished {
                    game_name,
                    tag_line,
                    result,
                } => {
                    if !self.settings.blocklist_enabled || !self.block_pending {
                        continue;
                    }
                    self.block_pending = false;
                    self.toast_shown_at = None;
                    self.toast_message = Some(match result {
                        Ok(()) => {
                            if self.block_target() == Some((game_name.as_str(), tag_line.as_str()))
                            {
                                self.block_input = TextEdit::default();
                            }
                            format!("Blocked {game_name}#{tag_line}")
                        }
                        Err(message) => message,
                    });
                }
                RiotEvent::RosterBlockFinished {
                    puuid,
                    blocked,
                    result,
                } => {
                    if !self
                        .roster_block
                        .as_ref()
                        .is_some_and(|a| a.pending && a.puuid == puuid && a.blocked == blocked)
                    {
                        continue;
                    }
                    self.roster_block = None;
                    let optimistic = self.optimistic_roster_block.take();
                    self.toast_shown_at = None;
                    self.toast_message = Some(match result {
                        Ok(()) => {
                            self.request_blocklist();
                            if blocked {
                                "Player blocked".into()
                            } else {
                                "Player unblocked".into()
                            }
                        }
                        Err(message) => {
                            if let Some((opt_key, prev)) = optimistic
                                && opt_key.eq_ignore_ascii_case(&puuid)
                            {
                                if blocked {
                                    self.blocked_players
                                        .retain(|p| !p.puuid.eq_ignore_ascii_case(&puuid));
                                } else if let Some((pos, restored)) = prev
                                    && !self
                                        .blocked_players
                                        .iter()
                                        .any(|p| p.puuid.eq_ignore_ascii_case(&restored.puuid))
                                {
                                    let at = pos.min(self.blocked_players.len());
                                    self.blocked_players.insert(at, restored);
                                }
                            }
                            message
                        }
                    });
                }
                RiotEvent::UnblockFinished { puuid, result } => {
                    let key = puuid.to_ascii_lowercase();
                    let prev = self.optimistic_unblocks.remove(&key);
                    self.toast_shown_at = None;
                    self.toast_message = Some(match result {
                        Ok(()) => "Player unblocked".into(),
                        Err(message) => {
                            if let Some((pos, restored)) = prev
                                && !self
                                    .blocked_players
                                    .iter()
                                    .any(|p| p.puuid.eq_ignore_ascii_case(&restored.puuid))
                            {
                                let at = pos.min(self.blocked_players.len());
                                self.blocked_players.insert(at, restored);
                            }
                            message
                        }
                    });
                }
                RiotEvent::BlocklistLoaded(list) => {
                    self.cancel_roster_block();
                    self.blocked_players = list;
                    self.blocklist_status = FriendsStatus::Loaded;
                    self.sync.blocklist.finish(true, 120);
                }
                RiotEvent::BlocklistStopped => {
                    self.blocklist_status = FriendsStatus::ChatStopped;
                    self.sync.blocklist.finish(false, 120);
                }
                RiotEvent::BlocklistUnavailable => {
                    self.blocklist_status = FriendsStatus::ChatUnavailable;
                    self.sync.blocklist.finish(false, 120);
                }
                RiotEvent::BlocklistFailed => {
                    self.blocklist_status = FriendsStatus::Failed;
                    self.sync.blocklist.finish(false, 120);
                }
                RiotEvent::StaticCatalogUpdated { catalog, .. } => {
                    self.catalog = catalog;
                    self.hydrate_visible_icons();
                }
                RiotEvent::RateLimitNotice(secs) => {
                    self.rate_limit_banner = secs.map(RetryBanner::new);
                    if secs.is_none()
                        && let Some(ins) = &mut self.inspector
                    {
                        ins.rate_limited_secs = None;
                    }
                }
                RiotEvent::DirectoriesLoaded {
                    applied_mutation_gen,
                    dodged_players,
                    all_players,
                } => {
                    if !self.is_fixture_scene && applied_mutation_gen >= self.directory_mutation_gen
                    {
                        self.dodged_players = dodged_players;
                        self.all_players = all_players;
                        let mut dodge_by_puuid: HashMap<String, Option<DodgeEntry>> =
                            HashMap::new();
                        for rec in self.all_players.iter().chain(self.dodged_players.iter()) {
                            dodge_by_puuid
                                .insert(rec.puuid.to_ascii_lowercase(), rec.dodge.clone());
                        }
                        if let Some(lm) = &mut self.live_match {
                            for p in &mut lm.players {
                                if let Some(rec) = &mut p.record {
                                    rec.dodge = dodge_by_puuid
                                        .get(&p.puuid.to_ascii_lowercase())
                                        .cloned()
                                        .flatten();
                                }
                            }
                        }
                        if self.fill_missing_roster_names_from_players() {
                            super::match_history::invalidate_suggestions();
                            if self.history_filtered_matches.is_some()
                                || self.history_insights_tab
                                || !self.history_rules.is_empty()
                                || !self.history_search_edit.text.trim().is_empty()
                            {
                                self.trigger_history_query();
                            }
                        }
                    }
                }
                RiotEvent::DodgeMutationFailed { error, .. } => {
                    self.toast_message = Some(format!("Failed to update Dodge List: {error}"));
                }
                RiotEvent::PlayerEncountersLoaded {
                    puuid,
                    generation,
                    encounters,
                } => {
                    if let Some(ins) = &mut self.inspector
                        && ins.generation == generation
                        && ins.puuid.eq_ignore_ascii_case(&puuid)
                    {
                        ins.encounters = encounters;
                    }
                }
                RiotEvent::RecordedMatchesUpdated(list) => {
                    if !self.is_fixture_scene {
                        let active_match_id = self
                            .live_match
                            .as_ref()
                            .map(|m| m.match_id.clone())
                            .filter(|id| !id.is_empty());
                        self.recorded_matches = merge_recorded_matches_snapshot(
                            &self.recorded_matches,
                            list,
                            active_match_id.as_deref(),
                        );
                        self.refresh_self_recent_matches();
                        if self.history_filtered_matches.is_some()
                            || self.history_insights_tab
                            || self.history_sort != Default::default()
                            || !self.history_rules.is_empty()
                            || !self.history_search_edit.text.trim().is_empty()
                        {
                            self.trigger_history_query();
                        }
                    }
                }
                RiotEvent::RecordedMatchesSynced {
                    applied_write_gen,
                    matches,
                } => {
                    if !self.is_fixture_scene && applied_write_gen >= self.match_write_gen {
                        self.recorded_matches = matches;
                        super::match_history::invalidate_suggestions();
                        self.refresh_self_recent_matches();
                        if self.history_filtered_matches.is_some()
                            || self.history_insights_tab
                            || self.history_sort != Default::default()
                            || !self.history_rules.is_empty()
                            || !self.history_search_edit.text.trim().is_empty()
                        {
                            self.trigger_history_query();
                        }
                    }
                }
                RiotEvent::PartiesUpdated { match_id, parties } => {
                    let mut updated = false;
                    if let Some(lm) = &mut self.live_match
                        && lm.match_id == match_id
                    {
                        for p in &mut lm.players {
                            if let Some(pid) = parties.get(&p.puuid.to_ascii_lowercase())
                                && p.party_id.as_deref() != Some(pid.as_str())
                            {
                                p.party_id = Some(pid.clone());
                                updated = true;
                            }
                        }
                    }
                    if updated {
                        self.record_live_match_snapshot();
                    }
                }
                RiotEvent::HistoryDomains(domains) => self.history_domains = domains,
                RiotEvent::MatchHistoryFailed { generation } => {
                    if generation == self.history_query_gen {
                        self.history_failed = true;
                    }
                }
                RiotEvent::MatchHistoryQueried {
                    relax,
                    generation,
                    stats,
                    matches,
                } => {
                    if generation == self.history_query_gen {
                        self.history_relax = relax;
                        self.history_failed = false;
                        self.history_stats = Some(stats);
                        self.history_filtered_matches = Some(matches);
                    }
                }
                RiotEvent::HistoryInsightsQueried {
                    generation,
                    insights,
                } => {
                    if generation == self.history_insights_gen {
                        self.history_insights = Some(insights);
                        self.history_insights_loading = false;
                        self.history_insights_failed = false;
                    }
                }
                RiotEvent::HistoryInsightsFailed { generation } => {
                    if generation == self.history_insights_gen {
                        self.history_insights_loading = false;
                        self.history_insights_failed = true;
                    }
                }
                RiotEvent::ChatMessagesArchived => {
                    if self.settings.chat_enabled && self.route == Route::Chat {
                        self.trigger_chat_query();
                    }
                }
                RiotEvent::ChatMessagesQueried {
                    generation,
                    total,
                    messages,
                    append,
                } => {
                    if generation == self.chat_query_gen {
                        self.chat_total_count = total;
                        if append {
                            for msg in messages {
                                if !self.chat_messages.iter().any(|existing| {
                                    existing.id == msg.id && existing.cid == msg.cid
                                }) {
                                    self.chat_messages.push(msg);
                                }
                            }
                        } else {
                            self.chat_messages = messages;
                        }
                        self.chat_query_failed = false;
                        self.chat_loading_more = false;
                    }
                }
                RiotEvent::ChatMessagesFailed { generation } => {
                    if generation == self.chat_query_gen {
                        self.chat_query_failed = true;
                        self.chat_loading_more = false;
                    }
                }
                RiotEvent::PenaltiesLoaded { puuid, penalties } => {
                    if self
                        .self_puuid
                        .as_deref()
                        .is_none_or(|me| me.eq_ignore_ascii_case(&puuid))
                    {
                        self.account_penalties = penalties;
                        self.penalties_unverified = false;
                    }
                }
                RiotEvent::PenaltiesFailed => {
                    if !self.account_penalties.is_empty() {
                        self.penalties_unverified = true;
                    }
                }
                RiotEvent::FriendRequestsLoaded(reqs) => {
                    self.friend_requests = reqs;
                    self.friend_requests_status = FriendsStatus::Loaded;
                    self.sync.requests.finish(true, 60);
                }
                RiotEvent::FriendRequestsFailed { status_code } => {
                    self.sync.requests.finish(false, 60);
                    self.friend_requests_status = match status_code {
                        Some(404) => FriendsStatus::ChatStopped,
                        Some(503) => FriendsStatus::ChatUnavailable,
                        _ => FriendsStatus::Failed,
                    };
                }
                RiotEvent::FriendRequestMutationDone {
                    pid,
                    ok,
                    accepted: _,
                    error,
                } => {
                    if let Some(p) = pid {
                        self.friend_request_pending_pids.remove(&p);
                        let prev = self.optimistic_friend_requests.remove(&p);
                        if !ok
                            && let Some((pos, restored)) = prev
                            && !self.friend_requests.iter().any(|r| r.pid == restored.pid)
                        {
                            let at = pos.min(self.friend_requests.len());
                            self.friend_requests.insert(at, restored);
                        }
                    } else {
                        self.friend_request_sending = false;
                        if ok {
                            self.friend_request_input = TextEdit::default();
                            self.friend_request_error = None;
                            self.toast_message = Some("Friend request sent".into());
                        }
                    }
                    if let Some(err) = error {
                        self.friend_request_error = Some(err);
                    }
                }
                RiotEvent::ValorantSessionChanged { active } => {
                    let was_active = self.valorant_active;
                    self.valorant_active = active;
                    if !active {
                        self.clear_party_state();
                    } else if !was_active && self.party.is_none() && !self.party_loading {
                        self.request_party();
                    }
                }
                RiotEvent::PartyLoaded { puuid, party } => {
                    if !self.party_available() {
                        self.clear_party_state();
                        continue;
                    }
                    if self
                        .self_puuid
                        .as_deref()
                        .is_none_or(|me| me.eq_ignore_ascii_case(&puuid))
                    {
                        if party.is_none() {
                            self.clear_party_state();
                            continue;
                        }
                        let changed_party = self.party.as_ref().map(|p| p.party_id.as_str())
                            != party.as_ref().map(|p| p.party_id.as_str());
                        if changed_party {
                            self.party_invited_puuids.clear();
                            self.party_inviting_puuids.clear();
                        }
                        self.party = party;
                        self.party_loading = false;
                        self.party_busy = false;
                        self.party_error = None;
                        self.optimistic_party_accessibility = None;
                        self.party_join_confirm_leave = false;
                        if self.party_join_open && self.party.is_some() {
                            self.party_join_input = TextEdit::default();
                            self.party_join_open = false;
                        }
                    }
                }
                RiotEvent::PartyFailed { error } => {
                    if !self.party_available() {
                        self.clear_party_state();
                        continue;
                    }
                    if let Some(prev) = self.optimistic_party_accessibility.take()
                        && let Some(party) = &mut self.party
                    {
                        party.accessibility = Some(prev);
                    }
                    self.party_loading = false;
                    self.party_busy = false;
                    self.party_error = Some(error);
                }
                RiotEvent::PartyInviteResult { puuid, ok, error } => {
                    let key = puuid.to_ascii_lowercase();
                    self.party_inviting_puuids.remove(&key);
                    if !self.party_available() {
                        continue;
                    }
                    if ok {
                        self.party_invited_puuids.insert(key);
                    } else if let Some(err) = error {
                        self.toast_message = Some(err);
                    }
                }
                RiotEvent::ConfigReloaded(new_settings) => {
                    if self.settings != new_settings {
                        let privacy_changed =
                            self.settings.streamer_mode != new_settings.streamer_mode;
                        self.settings = new_settings;
                        if privacy_changed {
                            self.invalidate_history_privacy();
                        }
                        self.apply_feature_settings();
                        self.apply_logging();
                        self.toast_message = Some("Reloaded config.toml".to_string());
                    }
                }
                RiotEvent::UpdateStatus(state) => {
                    self.update_state = state;
                }
                RiotEvent::StatusMessage(msg) => {
                    self.toast_message = Some(msg);
                }
            }
        }
        if ranks_changed {
            self.persist_live_ranks();
        }
        if self.settings.streamer_mode && previous_active.as_deref() != self.active_match_id() {
            self.invalidate_history_privacy();
        }
        true
    }

    // Only the active roster changed. Avoid reloading up to 200 match rosters.
    fn persist_live_ranks(&mut self) {
        if self.is_fixture_scene || self.phase != GamePhase::InGame {
            return;
        }
        let (Some(live), Some(account)) = (&self.live_match, &self.self_puuid) else {
            return;
        };
        let Some(saved) = self
            .recorded_matches
            .iter_mut()
            .find(|m| m.match_id == live.match_id && m.self_puuid.eq_ignore_ascii_case(account))
        else {
            self.record_live_match_snapshot();
            return;
        };
        if saved.finalized {
            return;
        }
        let mut updated = saved.clone();
        for player in &mut updated.players {
            if let Some(rank) = live
                .players
                .iter()
                .find(|p| p.puuid.eq_ignore_ascii_case(&player.puuid))
                .and_then(|p| p.current_rank.as_ref())
            {
                player.recorded_tier = Some(rank.tier);
                player.recorded_rr = rank.rr;
            }
        }
        if updated != *saved {
            *saved = updated.clone();
            self.match_write_gen = self.match_write_gen.wrapping_add(1);
            self.send_cmd(RiotCommand::UpsertRecordedMatch {
                record: updated,
                refresh_list: false,
                write_gen: self.match_write_gen,
            });
        }
    }
}

#[test]
fn rank_batch_preserves_match_identity_and_final_results() {
    let mut state = AppState::from_settings(AppSettings::default(), String::new());
    scene_ingame(&mut state);
    state.is_fixture_scene = false;
    let (tx, mut rx) = mpsc::unbounded_channel();
    state.cmd_tx = Some(tx);
    state.record_live_match_snapshot();
    assert!(matches!(
        rx.try_recv().unwrap(),
        RiotCommand::UpsertRecordedMatch {
            refresh_list: true,
            write_gen: 1,
            ..
        }
    ));
    let mut expected = state.recorded_matches[0].clone();
    let mut rank = state.live_match.as_ref().unwrap().players[0]
        .current_rank
        .clone()
        .unwrap();
    let mut events = Vec::new();
    for player in &mut expected.players {
        rank.rr = Some(99);
        player.recorded_tier = Some(rank.tier);
        player.recorded_rr = rank.rr;
        events.push(RiotEvent::PlayerRankLoaded {
            match_id: expected.match_id.clone(),
            puuid: player.puuid.clone(),
            current: Some(rank.clone()),
            peak: None,
        });
    }
    state.events = Some(Arc::new(Mutex::new(events)));
    assert!(state.drain_riot_events());
    assert_eq!(state.recorded_matches[0], expected);
    // Entire rank batch collapses into one background upsert without reloading 200 matches.
    match rx.try_recv().unwrap() {
        RiotCommand::UpsertRecordedMatch {
            record,
            refresh_list,
            write_gen,
        } => {
            assert_eq!(record, expected);
            assert!(!refresh_list);
            assert_eq!(write_gen, 2);
        }
        other => panic!("expected UpsertRecordedMatch, got {other:?}"),
    }
    assert!(rx.try_recv().is_err());

    state.recorded_matches[0].finalized = true;
    state.recorded_matches[0].players[0].recorded_rr = Some(42);
    state.persist_live_ranks();
    assert_eq!(state.recorded_matches[0].players[0].recorded_rr, Some(42));
    assert!(rx.try_recv().is_err());
}

#[test]
fn ui_db_events_drop_stale_generations_and_emit_typed_commands() {
    let mut state = AppState::from_settings(AppSettings::default(), String::new());
    let (tx, mut rx) = mpsc::unbounded_channel();
    state.cmd_tx = Some(tx);

    // 1. Opening inspector twice dispatches two encounter loads; stale generation is ignored.
    state.open_inspector("p-old".into());
    let gen_old = state.inspector.as_ref().unwrap().generation;
    assert!(matches!(
        rx.try_recv().unwrap(),
        RiotCommand::LoadPlayerEncounters { puuid, generation } if puuid == "p-old" && generation == gen_old
    ));
    state.open_inspector("p-new".into());
    let gen_new = state.inspector.as_ref().unwrap().generation;
    assert!(matches!(
        rx.try_recv().unwrap(),
        RiotCommand::LoadPlayerEncounters { puuid, generation } if puuid == "p-new" && generation == gen_new
    ));

    let stale_enc = RecordedMatch {
        match_id: "m-stale".into(),
        ..Default::default()
    };
    let fresh_enc = RecordedMatch {
        match_id: "m-fresh".into(),
        ..Default::default()
    };
    state.events = Some(Arc::new(Mutex::new(vec![
        RiotEvent::PlayerEncountersLoaded {
            puuid: "p-old".into(),
            generation: gen_old,
            encounters: vec![stale_enc],
        },
        RiotEvent::PlayerEncountersLoaded {
            puuid: "p-new".into(),
            generation: gen_new,
            encounters: vec![fresh_enc.clone()],
        },
    ])));
    assert!(state.drain_riot_events());
    assert_eq!(
        state.inspector.as_ref().unwrap().encounters,
        vec![fresh_enc]
    );

    // 2. Dodge mutations bump directory_mutation_gen; older DirectoriesLoaded snapshots are dropped.
    state.toggle_dodge_quick("p-new");
    let dir_gen = state.directory_mutation_gen;
    assert_eq!(dir_gen, 1);
    assert!(matches!(
        rx.try_recv().unwrap(),
        RiotCommand::SetDodge { puuid, mutation_gen: 1, .. } if puuid == "p-new"
    ));

    let stale_player = PlayerRecord {
        puuid: "p-stale".into(),
        game_name: "Stale".into(),
        tag_line: "000".into(),
        last_incognito: false,
        last_seen_at: 1,
        previous_aliases: Vec::new(),
        dodge: None,
    };
    let fresh_player = PlayerRecord {
        puuid: "p-new".into(),
        game_name: "Fresh".into(),
        tag_line: "EUW".into(),
        last_incognito: false,
        last_seen_at: 2,
        previous_aliases: Vec::new(),
        dodge: None,
    };
    state.recorded_matches = vec![RecordedMatch {
        match_id: "m-1".into(),
        players: vec![RecordedMatchPlayer {
            puuid: "p-new".into(),
            riot_id: None,
            incognito: None,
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
        }],
        ..Default::default()
    }];
    state.events = Some(Arc::new(Mutex::new(vec![
        RiotEvent::DirectoriesLoaded {
            applied_mutation_gen: 0,
            dodged_players: vec![stale_player.clone()],
            all_players: vec![stale_player],
        },
        RiotEvent::DirectoriesLoaded {
            applied_mutation_gen: 1,
            dodged_players: Vec::new(),
            all_players: vec![fresh_player.clone()],
        },
    ])));
    assert!(state.drain_riot_events());
    assert_eq!(state.all_players, vec![fresh_player]);
    assert_eq!(
        state.recorded_matches[0].players[0].riot_id.as_deref(),
        Some("Fresh#EUW")
    );

    // 3. Stale RecordedMatchesSynced is ignored when match_write_gen is ahead.
    state.match_write_gen = 4;
    state.events = Some(Arc::new(Mutex::new(vec![
        RiotEvent::RecordedMatchesSynced {
            applied_write_gen: 3,
            matches: Vec::new(),
        },
    ])));
    assert!(state.drain_riot_events());
    assert_eq!(state.recorded_matches.len(), 1);

    // 4. Rest cleanup dispatches ShrinkStorageMemory off the UI thread.
    state.on_rest_cleanup();
    assert!(matches!(
        rx.try_recv().unwrap(),
        RiotCommand::ShrinkStorageMemory
    ));
}

#[test]
fn pregame_snapshot_refresh_merges_mutable_fields_and_preserves_enriched_state() {
    let mut state = AppState::from_settings(AppSettings::default(), String::new());
    scene_pregame(&mut state);
    state.is_fixture_scene = false;

    let original_rank = state.live_match.as_ref().unwrap().players[0]
        .current_rank
        .clone();
    let original_peak = state.live_match.as_ref().unwrap().players[0]
        .peak_rank
        .clone();
    let original_record = state.live_match.as_ref().unwrap().players[0]
        .record
        .clone();
    {
        let self_player = &mut state.live_match.as_mut().unwrap().players[0];
        self_player.party_id = Some("party-alpha".into());
        self_player.mmr_loading = true;
        self_player.record.as_mut().unwrap().dodge = Some(DodgeEntry {
            puuid: "self-1".into(),
            note: "keep".into(),
            created_at: 1,
            updated_at: 2,
        });
    }

    let mut incoming_self = make_fixture_player(
        "self-1",
        "Ignored",
        "XXX",
        TeamSide::Red,
        true,
        "jett",
        SelectionState::Choosing,
        1,
        None,
        1,
        1,
        true,
        true,
        None,
        None,
    );
    incoming_self.current_rank = None;
    incoming_self.peak_rank = None;
    incoming_self.mmr_loading = true;
    incoming_self.record = None;
    incoming_self.party_id = Some("incoming-party".into());

    let mut incoming_p3 = make_fixture_player(
        "p-3",
        "Finn",
        "ONE",
        TeamSide::Red,
        false,
        "sage",
        SelectionState::Locked,
        18,
        Some(29),
        20,
        102,
        false,
        false,
        None,
        None,
    );
    incoming_p3.party_id = Some("party-new".into());
    incoming_p3.record = None;

    let incoming_p6 = make_fixture_player(
        "p-6",
        "Newcomer",
        "EUW",
        TeamSide::Red,
        false,
        "raze",
        SelectionState::Selected,
        12,
        Some(3),
        15,
        50,
        false,
        false,
        None,
        None,
    );

    state.events = Some(Arc::new(Mutex::new(vec![RiotEvent::MatchUpdated(
        LiveMatchSnapshot {
            match_id: "pg-1".into(),
            map_id: "Haven".into(),
            queue_id: "Unrated".into(),
            mode_id: "Bomb".into(),
            is_custom: false,
            is_ffa: false,
            server_label: "London".into(),
            self_team: TeamSide::Red,
            enemy_lock_count: Some((4, 5)),
            players: vec![incoming_self, incoming_p3, incoming_p6],
        },
    )])));
    assert!(state.drain_riot_events());

    let lm = state.live_match.as_ref().unwrap();
    assert_eq!(lm.map_id, "Haven");
    assert_eq!(lm.queue_id, "Unrated");
    assert_eq!(lm.mode_id, "Bomb");
    assert_eq!(lm.server_label, "London");
    assert_eq!(lm.self_team, TeamSide::Red);
    assert_eq!(lm.enemy_lock_count, Some((4, 5)));
    assert_eq!(lm.players.len(), 3);
    assert!(!lm.players.iter().any(|p| p.puuid == "p-2" || p.puuid == "p-5"));
    assert!(lm.players.iter().any(|p| p.puuid == "p-6"));

    let self_player = &lm.players[0];
    assert_eq!(self_player.puuid, "self-1");
    assert_eq!(self_player.character_id, "jett");
    assert_eq!(self_player.selection_state, SelectionState::Choosing);
    assert_eq!(self_player.account_level, Some(1));
    assert_eq!(self_player.incognito, Some(true));
    assert_eq!(self_player.hide_account_level, Some(true));
    assert_eq!(self_player.current_rank, original_rank);
    assert_eq!(self_player.peak_rank, original_peak);
    assert!(self_player.mmr_loading);
    assert_eq!(self_player.party_id.as_deref(), Some("party-alpha"));
    let rec = self_player.record.as_ref().unwrap();
    assert_eq!(rec.game_name, original_record.as_ref().unwrap().game_name);
    assert_eq!(
        rec.dodge.as_ref().map(|d| d.note.as_str()),
        Some("keep")
    );

    let p3 = lm.players.iter().find(|p| p.puuid == "p-3").unwrap();
    assert_eq!(p3.party_id.as_deref(), Some("party-new"));
    assert_eq!(
        p3.record
            .as_ref()
            .and_then(|r| r.dodge.as_ref())
            .map(|d| d.note.as_str()),
        Some("Left early")
    );
}

#[test]
fn player_history_progress_skips_finalized_and_ffa_scores() {
    let mut state = AppState::from_settings(AppSettings::default(), String::new());
    let (tx, mut rx) = mpsc::unbounded_channel();
    state.cmd_tx = Some(tx);
    state.self_puuid = Some("self-1".into());
    state.recorded_matches = vec![
        RecordedMatch {
            match_id: "m-final".into(),
            self_puuid: "self-1".into(),
            outcome: MatchOutcome::Loss,
            ally_rounds: Some(1),
            enemy_rounds: Some(2),
            self_kills: Some(1),
            self_deaths: Some(2),
            self_assists: Some(3),
            finalized: true,
            ..Default::default()
        },
        RecordedMatch {
            match_id: "m-open".into(),
            self_puuid: "self-1".into(),
            outcome: MatchOutcome::Unknown,
            finalized: false,
            ..Default::default()
        },
        RecordedMatch {
            match_id: "m-ffa".into(),
            self_puuid: "self-1".into(),
            is_ffa: true,
            outcome: MatchOutcome::Unknown,
            finalized: false,
            ..Default::default()
        },
    ];
    let summary = |match_id: &str, outcome: MatchOutcome| MatchSummary {
        match_id: match_id.into(),
        map_id: "Ascent".into(),
        queue_id: "competitive".into(),
        agent_id: "sova".into(),
        started_at: 1,
        outcome,
        surrendered: false,
        ally_rounds: Some(13),
        enemy_rounds: Some(5),
        kills: 21,
        deaths: 10,
        assists: 4,
        score: 5000,
        rounds_played: 18,
        damage: Some(3000),
        headshots: Some(10),
        bodyshots: Some(20),
        legshots: Some(2),
        combat: Default::default(),
        rr_delta: None,
    };
    state.events = Some(Arc::new(Mutex::new(vec![
        RiotEvent::PlayerHistoryProgress {
            puuid: "self-1".into(),
            generation: 1,
            loaded: 1,
            total: 1,
            matches: vec![
                summary("m-final", MatchOutcome::Win),
                summary("m-open", MatchOutcome::Win),
                summary("m-ffa", MatchOutcome::Loss),
            ],
            rate_limited_secs: None,
        },
    ])));
    assert!(state.drain_riot_events());

    let by_id = |id: &str| {
        state
            .recorded_matches
            .iter()
            .find(|m| m.match_id == id)
            .unwrap()
    };
    let finalized = by_id("m-final");
    assert_eq!(finalized.outcome, MatchOutcome::Loss);
    assert_eq!(finalized.ally_rounds, Some(1));
    assert_eq!(finalized.enemy_rounds, Some(2));
    assert_eq!(finalized.self_kills, Some(1));

    let open = by_id("m-open");
    assert!(open.finalized);
    assert_eq!(open.outcome, MatchOutcome::Win);
    assert_eq!(open.ally_rounds, Some(13));
    assert_eq!(open.enemy_rounds, Some(5));
    assert_eq!(open.self_kills, Some(21));

    let ffa = by_id("m-ffa");
    assert!(ffa.finalized);
    assert_eq!(ffa.outcome, MatchOutcome::Unknown);
    assert_eq!(ffa.ally_rounds, None);
    assert_eq!(ffa.enemy_rounds, None);
    assert_eq!(ffa.self_kills, Some(21));

    match rx.try_recv().unwrap() {
        RiotCommand::FinalizeRecordedMatches { records, .. } => {
            let ids: Vec<&str> = records.iter().map(|r| r.match_id.as_str()).collect();
            assert_eq!(ids, vec!["m-open", "m-ffa"]);
        }
        other => panic!("expected FinalizeRecordedMatches, got {other:?}"),
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn recorded_matches_update_preserves_active_and_newer_optimistic_state() {
    let mut state = AppState::from_settings(AppSettings::default(), String::new());
    state.is_fixture_scene = false;
    state.phase = GamePhase::InGame;
    state.self_puuid = Some("self-1".into());
    state.live_match = Some(LiveMatchSnapshot {
        match_id: "m-live".into(),
        ..Default::default()
    });
    let player = |puuid: &str, tier: Option<u32>, rr: Option<i32>, party: Option<&str>| {
        RecordedMatchPlayer {
            puuid: puuid.into(),
            riot_id: None,
            incognito: None,
            hide_account_level: None,
            account_level: None,
            team: TeamSide::Blue,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: String::new(),
            recorded_tier: tier,
            recorded_rr: rr,
            kills: None,
            deaths: None,
            assists: None,
            party_id: party.map(ToOwned::to_owned),
        }
    };
    state.recorded_matches = vec![
        RecordedMatch {
            match_id: "m-live".into(),
            self_puuid: "self-1".into(),
            started_at: 500,
            finalized: false,
            players: vec![player("p-live", Some(20), Some(77), Some("party-live"))],
            ..Default::default()
        },
        RecordedMatch {
            match_id: "m-open".into(),
            self_puuid: "self-1".into(),
            started_at: 400,
            finalized: false,
            players: vec![player("p-open", Some(18), Some(55), Some("party-open"))],
            ..Default::default()
        },
        RecordedMatch {
            match_id: "m-race".into(),
            self_puuid: "self-1".into(),
            started_at: 350,
            finalized: true,
            outcome: MatchOutcome::Win,
            players: vec![player("p-race", Some(19), Some(40), None)],
            ..Default::default()
        },
        RecordedMatch {
            match_id: "m-now-final".into(),
            self_puuid: "self-1".into(),
            started_at: 300,
            finalized: false,
            outcome: MatchOutcome::Unknown,
            players: vec![player("p-final", None, None, None)],
            ..Default::default()
        },
    ];
    state.events = Some(Arc::new(Mutex::new(vec![
        RiotEvent::RecordedMatchesUpdated(vec![
            RecordedMatch {
                match_id: "m-open".into(),
                self_puuid: "self-1".into(),
                started_at: 400,
                finalized: false,
                players: vec![player("p-open", Some(10), Some(11), None)],
                ..Default::default()
            },
            RecordedMatch {
                match_id: "m-race".into(),
                self_puuid: "self-1".into(),
                started_at: 350,
                finalized: false,
                outcome: MatchOutcome::Unknown,
                players: vec![player("p-race", None, None, None)],
                ..Default::default()
            },
            RecordedMatch {
                match_id: "m-now-final".into(),
                self_puuid: "self-1".into(),
                started_at: 300,
                finalized: true,
                outcome: MatchOutcome::Win,
                players: vec![player("p-final", Some(21), Some(12), Some("party-f"))],
                ..Default::default()
            },
        ]),
    ])));
    assert!(state.drain_riot_events());

    let by_id = |id: &str| {
        state
            .recorded_matches
            .iter()
            .find(|m| m.match_id == id)
            .unwrap()
    };
    let live = by_id("m-live");
    assert!(!live.finalized);
    assert_eq!(live.players[0].recorded_tier, Some(20));
    assert_eq!(live.players[0].recorded_rr, Some(77));
    assert_eq!(live.players[0].party_id.as_deref(), Some("party-live"));

    let open = by_id("m-open");
    assert_eq!(open.players[0].recorded_tier, Some(18));
    assert_eq!(open.players[0].recorded_rr, Some(55));
    assert_eq!(open.players[0].party_id.as_deref(), Some("party-open"));

    let race = by_id("m-race");
    assert!(race.finalized);
    assert_eq!(race.outcome, MatchOutcome::Win);
    assert_eq!(race.players[0].recorded_rr, Some(40));

    let now_final = by_id("m-now-final");
    assert!(now_final.finalized);
    assert_eq!(now_final.outcome, MatchOutcome::Win);
    assert_eq!(now_final.players[0].recorded_rr, Some(12));
}

#[test]
fn directories_loaded_syncs_live_match_dodge_state() {
    let mut state = AppState::from_settings(AppSettings::default(), String::new());
    scene_ingame(&mut state);
    state.is_fixture_scene = false;

    let p2_dodge = {
        let p2 = state.live_match.as_mut().unwrap().players[1]
            .record
            .as_mut()
            .unwrap();
        p2.dodge = Some(DodgeEntry {
            puuid: "p-2".into(),
            note: "optimistic".into(),
            created_at: 1,
            updated_at: 2,
        });
        p2.clone()
    };
    let mut p3_record = state.live_match.as_ref().unwrap().players[2]
        .record
        .clone()
        .unwrap();
    p3_record.dodge = Some(DodgeEntry {
        puuid: "p-3".into(),
        note: "authoritative".into(),
        created_at: 3,
        updated_at: 4,
    });
    let mut p2_authoritative = p2_dodge;
    p2_authoritative.dodge = None;

    state.events = Some(Arc::new(Mutex::new(vec![
        RiotEvent::DirectoriesLoaded {
            applied_mutation_gen: 0,
            dodged_players: vec![p3_record.clone()],
            all_players: vec![p2_authoritative, p3_record],
        },
    ])));
    assert!(state.drain_riot_events());

    let lm = state.live_match.as_ref().unwrap();
    assert!(
        lm.players[1]
            .record
            .as_ref()
            .unwrap()
            .dodge
            .is_none()
    );
    assert_eq!(
        lm.players[2]
            .record
            .as_ref()
            .unwrap()
            .dodge
            .as_ref()
            .map(|d| d.note.as_str()),
        Some("authoritative")
    );
}

pub type SceneEntry = (&'static str, fn(&mut AppState));

/// Deterministic synthetic scenes for headless `--scene <name> --snap <file.png>` verification.
pub static SCENES: &[SceneEntry] = &[
    ("waiting", scene_waiting),
    ("menu", scene_menu),
    ("menu_unscored", |s| {
        scene_menu(s);
        s.self_recent_matches.truncate(3);
        for m in &mut s.self_recent_matches {
            m.outcome = MatchOutcome::Unknown;
            m.queue_id = "deathmatch".into();
        }
    }),
    ("history_custom", |s| {
        scene_match_history(s);
        let rec = &mut s.recorded_matches[0];
        rec.queue_id = "Custom Game".into();
        rec.ally_rounds = Some(0);
        rec.enemy_rounds = Some(0);
        rec.outcome = MatchOutcome::Remake;
        rec.self_kills = Some(0);
        rec.self_deaths = Some(0);
        rec.self_assists = Some(0);
    }),
    ("riot_client_only", |s| {
        scene_menu(s);
        s.valorant_active = false;
        s.party_error = Some("Party unavailable (not found (404))".into());
    }),
    ("party_unavailable", |s| {
        scene_menu(s);
        s.party_error = Some("Party unavailable (unexpected status 503)".into());
    }),
    ("in_queue", scene_in_queue),
    ("pregame", scene_pregame),
    ("ingame", scene_ingame),
    ("ingame_cooldown", |s| {
        scene_ingame(s);
        s.settings.streamer_mode = false;
        s.rate_limit_banner = Some(RetryBanner::new(60));
        let player = &mut s.live_match.as_mut().unwrap().players[1];
        player.record = None;
        let id = player.puuid.clone();
        s.all_players.retain(|p| p.puuid != id);
    }),
    ("ingame_names", |s| {
        scene_ingame(s);
        s.settings.streamer_mode = false;
    }),
    ("ingame_blocked", |s| {
        scene_ingame(s);
        s.blocked_players.push(crate::models::BlockedPlayer {
            puuid: "p-2".into(),
            pid: "p-2@chat".into(),
            game_name: "HiddenPro".into(),
            tag_line: "EUW".into(),
        });
    }),
    ("long_name", |s| {
        scene_ingame(s);
        let player = &mut s.live_match.as_mut().unwrap().players[2];
        let record = player.record.as_mut().unwrap();
        record.game_name = "此去泉台招旧部 旌旗十万斩阎罗".into();
        record.tag_line = "中国人能飞".into();
    }),
    ("results_20", |s| {
        scene_ingame(s);
        let ins = s.inspector.as_mut().unwrap();
        ins.matches = ins
            .matches
            .iter()
            .cycle()
            .take(20)
            .enumerate()
            .map(|(i, m)| {
                let mut m = m.clone();
                m.match_id = format!("fixture-{i}");
                m
            })
            .collect();
        ins.loaded_count = 20;
        ins.total_count = 20;
        ins.page_size = 20;
    }),
    ("agents", |s| {
        scene_ingame(s);
        s.inspector.as_mut().unwrap().breakdown = Breakdown::Agents;
    }),
    ("maps", |s| {
        scene_ingame(s);
        s.inspector.as_mut().unwrap().breakdown = Breakdown::Maps;
    }),
    ("match_history", scene_match_history_search),
    ("match_history_suggestions", scene_match_history_suggestions),
    ("match_history_leftover", scene_match_history_leftover),
    ("match_history_detail", scene_match_history_detail),
    ("insights", scene_insights),
    ("menu_party", scene_menu_party),
    ("friend_requests", scene_friend_requests),
    ("custom_2v2", scene_custom_2v2),
    ("deathmatch", scene_deathmatch),
    ("missing_names", scene_missing_names),
    ("missing_history", scene_missing_history),
    ("shop", scene_shop),
    ("shop_offline", |s| {
        init_fixture_base(s);
        s.route = Route::Shop;
        s.self_puuid = None;
    }),
    ("shop_loading", |s| {
        scene_menu(s);
        s.route = Route::Shop;
        s.shop_status = ShopStatus::Loading;
    }),
    ("shop_error", |s| {
        scene_menu(s);
        s.route = Route::Shop;
        s.shop_status = ShopStatus::Failed;
    }),
    ("friends", scene_friends),
    ("chat", scene_chat),
    ("chat_no_query", scene_chat_no_query),
    ("chat_no_results", scene_chat_no_results),
    ("friends_products", |s| {
        scene_friends(s);
        s.friends_offline_open = true;
        for (index, product) in [(2, "League of Legends"), (3, "Riot Client")] {
            let friend = &mut s.friends[index];
            friend.status = FriendStatus::OtherGame;
            friend.activity_detail = product.into();
            friend.party_info = None;
        }
    }),
    ("whisper_long_name", |s| {
        scene_friends(s);
        s.friends_offline_open = true;
        let friend = &mut s.friends[0];
        friend.game_name = "WMWMWMWMWMWMWMWM".into();
        friend.tag_line = "WWW99".into();
        let selected = friend.clone();
        s.open_whisper(&selected);
    }),
    ("block_pending", |s| {
        scene_menu(s);
        s.route = Route::Blocklist;
        s.blocklist_status = FriendsStatus::Loaded;
        s.block_input = TextEdit::new("Sample Player#EUW");
        s.block_pending = true;
    }),
    ("sync_failure", |s| {
        scene_friends(s);
        let friend = s.friends.first().unwrap().clone();
        s.open_whisper(&friend);
        let w = s.active_whisper.as_mut().unwrap();
        w.read_failed = true;
        w.draft = TextEdit::new("Ready for another game?");
    }),
    ("blocklist_unavailable", |s| {
        init_fixture_base(s);
        s.route = Route::Blocklist;
        s.phase = GamePhase::WaitingForValorant { local_alias: None };
        s.blocklist_status = FriendsStatus::ChatUnavailable;
    }),
    ("friends_failed", |s| {
        scene_friends(s);
        s.friends.clear();
        s.friends_status = FriendsStatus::Failed;
    }),
    ("friends_offline", |s| {
        init_fixture_base(s);
        s.route = Route::Friends;
        s.phase = GamePhase::WaitingForRiot;
        s.friends.clear();
    }),
    ("dodge_list", scene_dodge_list),
    ("settings", scene_settings_links),
    ("settings_link_edit", |s| {
        scene_settings_links(s);
        let t = &s.settings.external_tools[1];
        s.tool_editor = Some(ToolEditorState {
            editing_id: Some(t.id.clone()),
            name_edit: TextEdit::new(t.name.clone()),
            url_edit: TextEdit::new(t.url_template.clone()),
            match_edit: TextEdit::new(t.match_template()),
            enabled: t.enabled,
        });
    }),
    ("history_vtl", |s| {
        scene_match_history_detail(s);
        s.settings.external_tools[0].enabled = false;
    }),
    ("profile_links", |s| {
        scene_ingame(s);
        let mut inspector = s.inspector.take().unwrap();
        inspector.open_in_open = true;
        scene_match_history_detail(s);
        s.inspector = Some(inspector);
    }),
    ("history_links", |s| {
        scene_match_history_detail(s);
        s.batch_open_menu = Some(s.recorded_matches[0].match_id.clone());
    }),
    ("settings_general", scene_settings_general),
    ("font_segoe", |s| {
        scene_settings_general(s);
        s.settings_category = SettingsCategory::Appearance;
        s.settings.ui_font = crate::models::UiFont::SegoeUi;
    }),
    ("font_calibri", |s| {
        scene_ingame(s);
        s.settings.ui_font = crate::models::UiFont::Calibri;
    }),
    ("settings_appearance", |s| {
        scene_settings_general(s);
        s.settings_category = SettingsCategory::Appearance;
        s.settings.ui_density = crate::models::UiDensity::Comfortable;
    }),
    ("settings_privacy", |s| {
        scene_settings_general(s);
        s.settings_category = SettingsCategory::Privacy;
    }),
    ("ingame_comfortable", |s| {
        scene_ingame(s);
        s.settings.ui_density = crate::models::UiDensity::Comfortable;
    }),
    ("settings_features", scene_settings_features),
    ("settings_about", scene_settings_about),
    ("player_copied", |s| {
        scene_ingame(s);
        s.copy_feedback
            .show(super::theme::CopyTarget::Roster("p-3".into()), 0.0);
    }),
    ("prompt_copied", |s| {
        scene_settings_about(s);
        s.copy_feedback
            .show(super::theme::CopyTarget::DiagnosticsPrompt, 0.0);
    }),
    ("path_copied", |s| {
        scene_settings_about(s);
        s.copy_feedback.show(super::theme::CopyTarget::Config, 0.0);
    }),
];

#[test]
fn ninety_day_sample_preserves_recent_window_and_excludes_future_games() {
    let now = 1_766_900_000;
    let mut ins = InspectorState::new("p".into(), 1, None);
    ins.matches = synthetic_matches();
    ins.older = ins.matches.split_off(1);
    ins.older[0].started_at = now - 90 * 86400;
    ins.older[1].started_at = now - 90 * 86400 - 1;
    ins.older[2].started_at = now + 1;
    ins.older[3].started_at = 0;
    let sample = ins.sample(now);
    assert_eq!(sample.len(), 2);
    assert_eq!(ins.matches.len(), 1);
    let stats = crate::models::AggregateStats::from_refs(sample);
    assert_eq!(stats.sample_count, 2);
    assert_eq!(stats.combat.opening_pct(), Some(60.0));
}

fn synthetic_matches() -> Vec<MatchSummary> {
    vec![
        MatchSummary {
            match_id: "m-1".into(),
            map_id: "Ascent".into(),
            queue_id: "competitive".into(),
            agent_id: "sova".into(),
            started_at: 1_766_900_000,
            outcome: MatchOutcome::Win,
            surrendered: false,
            ally_rounds: Some(13),
            enemy_rounds: Some(9),
            kills: 18,
            deaths: 12,
            assists: 7,
            score: 5280,
            rounds_played: 22,
            damage: 3490.into(),
            headshots: Some(14),
            bodyshots: Some(34),
            legshots: Some(4),
            combat: crate::models::RoundStats {
                rounds: 20,
                kast: 15,
                first_bloods: 3,
                first_deaths: 2,
                damage_delta: 220,
                damage_rounds: 20,
            },
            rr_delta: Some(21),
        },
        MatchSummary {
            match_id: "m-2".into(),
            map_id: "Haven".into(),
            queue_id: "competitive".into(),
            agent_id: "sage".into(),
            started_at: 1_766_850_000,
            outcome: MatchOutcome::Loss,
            surrendered: false,
            ally_rounds: Some(10),
            enemy_rounds: Some(13),
            kills: 13,
            deaths: 16,
            assists: 5,
            score: 4393,
            rounds_played: 23,
            damage: 3180.into(),
            headshots: Some(9),
            bodyshots: Some(29),
            legshots: Some(3),
            combat: crate::models::RoundStats {
                rounds: 20,
                kast: 15,
                first_bloods: 3,
                first_deaths: 2,
                damage_delta: 220,
                damage_rounds: 20,
            },
            rr_delta: Some(-17),
        },
        MatchSummary {
            match_id: "m-3".into(),
            map_id: "Bind".into(),
            queue_id: "competitive".into(),
            agent_id: "sova".into(),
            started_at: 1_766_800_000,
            outcome: MatchOutcome::Win,
            surrendered: false,
            ally_rounds: Some(13),
            enemy_rounds: Some(7),
            kills: 19,
            deaths: 11,
            assists: 8,
            score: 5120,
            rounds_played: 20,
            damage: 3250.into(),
            headshots: Some(13),
            bodyshots: Some(28),
            legshots: Some(2),
            combat: crate::models::RoundStats {
                rounds: 20,
                kast: 15,
                first_bloods: 3,
                first_deaths: 2,
                damage_delta: 220,
                damage_rounds: 20,
            },
            rr_delta: Some(24),
        },
        MatchSummary {
            match_id: "m-4".into(),
            map_id: "Split".into(),
            queue_id: "competitive".into(),
            agent_id: "fade".into(),
            started_at: 1_766_750_000,
            outcome: MatchOutcome::Draw,
            surrendered: false,
            ally_rounds: Some(14),
            enemy_rounds: Some(14),
            kills: 21,
            deaths: 19,
            assists: 9,
            score: 6160,
            rounds_played: 28,
            damage: 4120.into(),
            headshots: Some(15),
            bodyshots: Some(39),
            legshots: Some(5),
            combat: crate::models::RoundStats {
                rounds: 20,
                kast: 15,
                first_bloods: 3,
                first_deaths: 2,
                damage_delta: 220,
                damage_rounds: 20,
            },
            rr_delta: Some(0),
        },
        MatchSummary {
            match_id: "m-5".into(),
            map_id: "Lotus".into(),
            queue_id: "competitive".into(),
            agent_id: "sova".into(),
            started_at: 1_766_700_000,
            outcome: MatchOutcome::Win,
            surrendered: false,
            ally_rounds: Some(13),
            enemy_rounds: Some(11),
            kills: 20,
            deaths: 14,
            assists: 6,
            score: 5640,
            rounds_played: 24,
            damage: 3680.into(),
            headshots: Some(16),
            bodyshots: Some(32),
            legshots: Some(4),
            combat: crate::models::RoundStats {
                rounds: 20,
                kast: 15,
                first_bloods: 3,
                first_deaths: 2,
                damage_delta: 220,
                damage_rounds: 20,
            },
            rr_delta: Some(19),
        },
    ]
}

#[allow(clippy::too_many_arguments)]
fn make_fixture_player(
    puuid: &str,
    name: &str,
    tag: &str,
    team: TeamSide,
    is_self: bool,
    agent: &str,
    sel: SelectionState,
    tier: u32,
    rr: Option<i32>,
    peak: u32,
    level: u32,
    incognito: bool,
    hide_level: bool,
    prev_alias: Option<(&str, &str)>,
    dodge_note: Option<&str>,
) -> RosterPlayer {
    let previous_aliases = prev_alias
        .map(|(n, t)| {
            vec![AliasObservation {
                game_name: n.into(),
                tag_line: t.into(),
                first_seen_at: 1_766_000_000,
                last_seen_at: 1_766_400_000,
            }]
        })
        .unwrap_or_default();
    let dodge_entry = dodge_note.map(|note| DodgeEntry {
        puuid: puuid.into(),
        note: note.into(),
        created_at: 1_766_500_000,
        updated_at: 1_766_800_000,
    });
    RosterPlayer {
        puuid: puuid.into(),
        team,
        role: ParticipantRole::Player,
        is_self,
        character_id: agent.into(),
        selection_state: sel,
        account_level: Some(level),
        incognito: Some(incognito),
        hide_account_level: Some(hide_level),
        current_rank: Some(RankInfo {
            tier,
            rr,
            leaderboard_rank: None,
            season_id: Some("act-now".into()),
            season_name: Some("Episode 9 · Act 3".into()),
            act_wins: (tier > 2).then_some(14 + (level % 15)),
            act_games: (tier > 2).then_some(28 + (level % 20)),
        }),
        peak_rank: Some(RankInfo {
            tier: peak,
            rr: None,
            leaderboard_rank: None,
            season_id: Some("act-peak".into()),
            season_name: Some("Episode 8 · Act 2".into()),
            act_wins: None,
            act_games: None,
        }),
        mmr_loading: false,
        record: Some(PlayerRecord {
            puuid: puuid.into(),
            game_name: name.into(),
            tag_line: tag.into(),
            last_incognito: incognito,
            last_seen_at: 1_766_950_000,
            previous_aliases,
            dodge: dodge_entry,
        }),
        party_id: None,
    }
}

fn init_fixture_base(s: &mut AppState) {
    s.is_fixture_scene = true;
    s.settings = AppSettings::default();
    s.catalog.manifest_id = "1559405B13B67E2B".into();
    s.catalog.riot_client_version = "release-13.11-shipping-8-6022148".into();
    let app = crate::runtime::data_dir_name();
    s.config_path_display = format!(r"%APPDATA%\{app}\config.toml");
    s.db_path_display = format!(r"%LOCALAPPDATA%\{app}\data.db");
}

fn scene_waiting(s: &mut AppState) {
    init_fixture_base(s);
    s.phase = GamePhase::WaitingForRiot;
    s.route = Route::LiveMatch;
}

fn scene_menu(s: &mut AppState) {
    init_fixture_base(s);
    s.phase = GamePhase::Menu;
    s.valorant_active = true;
    s.self_puuid = Some("self-1".into());
    s.self_riot_id = Some("Nova#EUW".into());
    s.self_level = Some(173);
    s.self_current_rank = Some(RankInfo {
        tier: 19,
        rr: Some(54),
        leaderboard_rank: None,
        season_id: None,
        season_name: Some("Episode 9 · Act 3".into()),
        act_wins: Some(24),
        act_games: Some(42),
    });
    s.self_peak_rank = Some(RankInfo {
        tier: 21,
        rr: None,
        leaderboard_rank: None,
        season_id: None,
        season_name: Some("Episode 8 · Act 2".into()),
        act_wins: None,
        act_games: None,
    });
    s.self_recent_matches = synthetic_matches();
}

fn scene_in_queue(s: &mut AppState) {
    scene_menu(s);
    s.phase = GamePhase::InQueue {
        queue_id: "competitive".into(),
        party_size: Some((2, 5)),
    };
}

fn scene_pregame(s: &mut AppState) {
    scene_menu(s);
    s.blocklist_status = FriendsStatus::Loaded;
    s.phase = GamePhase::PreGame;
    s.live_match = Some(LiveMatchSnapshot {
        match_id: "pg-1".into(),
        map_id: "Ascent".into(),
        queue_id: "Competitive".into(),
        mode_id: String::new(),
        is_custom: false,
        is_ffa: false,
        server_label: "Frankfurt".into(),
        self_team: TeamSide::Blue,
        enemy_lock_count: Some((3, 5)),
        players: vec![
            make_fixture_player(
                "self-1",
                "Nova",
                "EUW",
                TeamSide::Blue,
                true,
                "sova",
                SelectionState::Locked,
                19,
                Some(54),
                21,
                173,
                false,
                false,
                None,
                None,
            ),
            make_fixture_player(
                "p-2",
                "HiddenPro",
                "EUW",
                TeamSide::Blue,
                false,
                "omen",
                SelectionState::Selected,
                17,
                Some(81),
                19,
                128,
                true,
                true,
                None,
                None,
            ),
            make_fixture_player(
                "p-3",
                "Finn",
                "ONE",
                TeamSide::Blue,
                false,
                "sage",
                SelectionState::Locked,
                18,
                Some(29),
                20,
                102,
                false,
                false,
                Some(("River", "EUW")),
                Some("Left early"),
            ),
            make_fixture_player(
                "p-4",
                "Rain",
                "EU",
                TeamSide::Blue,
                false,
                "",
                SelectionState::Choosing,
                0,
                None,
                14,
                39,
                false,
                false,
                None,
                None,
            ),
            make_fixture_player(
                "p-5",
                "Moss",
                "FOX",
                TeamSide::Blue,
                false,
                "fade",
                SelectionState::Selected,
                16,
                Some(42),
                18,
                81,
                false,
                false,
                None,
                None,
            ),
        ],
    });
}

fn scene_ingame(s: &mut AppState) {
    scene_menu(s);
    s.blocklist_status = FriendsStatus::Loaded;
    s.phase = GamePhase::InGame;
    let mut players = vec![
        make_fixture_player(
            "self-1",
            "Nova",
            "EUW",
            TeamSide::Red,
            true,
            "sova",
            SelectionState::Locked,
            19,
            Some(54),
            21,
            173,
            false,
            false,
            Some(("River", "EUW")),
            None,
        ),
        make_fixture_player(
            "p-2",
            "HiddenPro",
            "EUW",
            TeamSide::Red,
            false,
            "omen",
            SelectionState::Locked,
            17,
            Some(81),
            19,
            128,
            true,
            true,
            None,
            None,
        ),
        make_fixture_player(
            "p-3",
            "Finn",
            "ONE",
            TeamSide::Red,
            false,
            "sage",
            SelectionState::Locked,
            18,
            Some(29),
            20,
            102,
            false,
            false,
            None,
            Some("Left early"),
        ),
        make_fixture_player(
            "p-4",
            "Rain",
            "EU",
            TeamSide::Red,
            false,
            "raze",
            SelectionState::Locked,
            0,
            None,
            14,
            39,
            false,
            false,
            None,
            None,
        ),
        make_fixture_player(
            "p-5",
            "Moss",
            "FOX",
            TeamSide::Red,
            false,
            "fade",
            SelectionState::Locked,
            15,
            Some(10),
            16,
            81,
            false,
            false,
            Some(("Kite", "EU")),
            None,
        ),
        make_fixture_player(
            "e-1",
            "Ash",
            "AIR",
            TeamSide::Blue,
            false,
            "jett",
            SelectionState::Locked,
            19,
            Some(62),
            20,
            94,
            false,
            false,
            None,
            None,
        ),
        make_fixture_player(
            "e-2",
            "Mint",
            "EU",
            TeamSide::Blue,
            false,
            "cypher",
            SelectionState::Locked,
            16,
            Some(7),
            18,
            126,
            false,
            false,
            None,
            None,
        ),
        make_fixture_player(
            "e-3",
            "Sky",
            "RUN",
            TeamSide::Blue,
            false,
            "neon",
            SelectionState::Locked,
            20,
            Some(32),
            21,
            211,
            false,
            false,
            Some(("Bolt", "EUW")),
            None,
        ),
        make_fixture_player(
            "e-4",
            "Cove",
            "EU",
            TeamSide::Blue,
            false,
            "harbor",
            SelectionState::Locked,
            17,
            Some(77),
            17,
            87,
            false,
            false,
            None,
            Some("Throws spike"),
        ),
        make_fixture_player(
            "e-5",
            "Byte",
            "BOT",
            TeamSide::Blue,
            false,
            "kayo",
            SelectionState::Locked,
            18,
            Some(25),
            19,
            142,
            false,
            false,
            None,
            None,
        ),
    ];
    players[0].party_id = Some("party-alpha".into());
    players[4].party_id = Some("party-alpha".into());
    players[5].party_id = Some("party-beta".into());
    players[7].party_id = Some("party-beta".into());
    s.live_match = Some(LiveMatchSnapshot {
        match_id: "cg-1".into(),
        map_id: "Ascent".into(),
        queue_id: "Competitive".into(),
        mode_id: String::new(),
        is_custom: false,
        is_ffa: false,
        server_label: "Frankfurt".into(),
        self_team: TeamSide::Red,
        enemy_lock_count: None,
        players,
    });
    let mut ins = InspectorState::new(
        "p-3".into(),
        1,
        Some(&DodgeEntry {
            puuid: "p-3".into(),
            note: "Left early".into(),
            created_at: 1_766_500_000,
            updated_at: 1_766_800_000,
        }),
    );
    ins.loading = false;
    ins.loaded_count = 5;
    ins.total_count = 5;
    ins.matches = synthetic_matches();
    ins.matches[1].agent_id = "sage".into();
    ins.matches[2].agent_id = "sage".into();
    ins.page_size = 5;
    ins.expanded_match_id = Some("m-2".into());
    s.inspector = Some(ins);
}

fn scene_dodge_list(s: &mut AppState) {
    scene_ingame(s);
    s.inspector = None;
    s.route = Route::DodgeList;
    s.dodged_players = s
        .live_match
        .as_ref()
        .unwrap()
        .players
        .iter()
        .filter_map(|p| p.record.clone())
        .filter(|r| r.dodge.is_some())
        .collect();
}

fn scene_settings_general(s: &mut AppState) {
    scene_menu(s);
    s.route = Route::Settings;
    s.settings_category = SettingsCategory::General;
}

fn scene_settings_features(s: &mut AppState) {
    scene_menu(s);
    s.route = Route::Settings;
    s.settings_category = SettingsCategory::Features;
}

fn scene_settings_links(s: &mut AppState) {
    scene_menu(s);
    s.route = Route::Settings;
    s.settings_category = SettingsCategory::ExternalLinks;
    s.settings.external_tools = ExternalTool::defaults();
}

fn scene_settings_about(s: &mut AppState) {
    scene_menu(s);
    s.route = Route::Settings;
    s.settings_category = SettingsCategory::DiagnosticsAbout;
}

fn scene_custom_2v2(s: &mut AppState) {
    scene_menu(s);
    s.phase = GamePhase::InGame;
    let mut coach = make_fixture_player(
        "c-1",
        "Tactician",
        "COACH",
        TeamSide::Red,
        false,
        "",
        SelectionState::Locked,
        24,
        Some(120),
        26,
        210,
        false,
        false,
        None,
        None,
    );
    coach.role = ParticipantRole::Coach;
    let mut obs = make_fixture_player(
        "o-1",
        "Caster",
        "OBS",
        TeamSide::Unknown,
        false,
        "",
        SelectionState::Locked,
        0,
        None,
        0,
        55,
        false,
        false,
        None,
        None,
    );
    obs.role = ParticipantRole::Observer;

    s.live_match = Some(LiveMatchSnapshot {
        match_id: "cg-2v2".into(),
        map_id: "Ascent".into(),
        queue_id: String::new(),
        mode_id: "Skirmish".into(),
        is_custom: true,
        is_ffa: false,
        server_label: "Frankfurt".into(),
        self_team: TeamSide::Red,
        enemy_lock_count: None,
        players: vec![
            make_fixture_player(
                "self-1",
                "Nova",
                "EUW",
                TeamSide::Red,
                true,
                "sova",
                SelectionState::Locked,
                19,
                Some(54),
                21,
                173,
                false,
                false,
                None,
                None,
            ),
            make_fixture_player(
                "p-2",
                "Finn",
                "ONE",
                TeamSide::Red,
                false,
                "sage",
                SelectionState::Locked,
                18,
                Some(29),
                20,
                102,
                false,
                false,
                None,
                Some("Left early"),
            ),
            make_fixture_player(
                "e-1",
                "Ash",
                "AIR",
                TeamSide::Blue,
                false,
                "jett",
                SelectionState::Locked,
                19,
                Some(62),
                20,
                94,
                false,
                false,
                None,
                None,
            ),
            make_fixture_player(
                "e-2",
                "Sky",
                "RUN",
                TeamSide::Blue,
                false,
                "neon",
                SelectionState::Locked,
                20,
                Some(32),
                21,
                211,
                false,
                false,
                None,
                None,
            ),
            coach,
            obs,
        ],
    });
}

fn scene_deathmatch(s: &mut AppState) {
    scene_menu(s);
    s.phase = GamePhase::InGame;
    s.live_match = Some(LiveMatchSnapshot {
        match_id: "cg-dm".into(),
        map_id: "Haven".into(),
        queue_id: "Deathmatch".into(),
        mode_id: "Deathmatch".into(),
        is_custom: false,
        is_ffa: true,
        server_label: "Frankfurt".into(),
        self_team: TeamSide::Unknown,
        enemy_lock_count: None,
        players: vec![
            make_fixture_player(
                "self-1",
                "Nova",
                "EUW",
                TeamSide::Unknown,
                true,
                "jett",
                SelectionState::Locked,
                19,
                Some(54),
                21,
                173,
                false,
                false,
                None,
                None,
            ),
            make_fixture_player(
                "d-2",
                "Ash",
                "AIR",
                TeamSide::Unknown,
                false,
                "raze",
                SelectionState::Locked,
                21,
                Some(18),
                22,
                144,
                false,
                false,
                None,
                None,
            ),
            make_fixture_player(
                "d-3",
                "Mint",
                "EU",
                TeamSide::Unknown,
                false,
                "neon",
                SelectionState::Locked,
                17,
                Some(65),
                19,
                88,
                false,
                false,
                None,
                None,
            ),
            make_fixture_player(
                "d-4",
                "HiddenPro",
                "EUW",
                TeamSide::Unknown,
                false,
                "omen",
                SelectionState::Locked,
                20,
                Some(40),
                21,
                120,
                true,
                true,
                None,
                None,
            ),
            make_fixture_player(
                "d-5",
                "Cove",
                "EU",
                TeamSide::Unknown,
                false,
                "cypher",
                SelectionState::Locked,
                16,
                Some(12),
                18,
                95,
                false,
                false,
                None,
                Some("Throws spike"),
            ),
            make_fixture_player(
                "d-6",
                "Byte",
                "BOT",
                TeamSide::Unknown,
                false,
                "kayo",
                SelectionState::Locked,
                18,
                Some(77),
                19,
                130,
                false,
                false,
                None,
                None,
            ),
        ],
    });
}

fn scene_missing_names(s: &mut AppState) {
    scene_deathmatch(s);
    s.settings.streamer_mode = false;
    let players = &mut s.live_match.as_mut().unwrap().players;
    for i in [1, 2, 3] {
        players[i].record = None;
        players[i].incognito = Some(true);
    }
    let mut ins = InspectorState::new("d-4".into(), 1, None);
    ins.loading = false;
    ins.matches = synthetic_matches();
    ins.loaded_count = ins.matches.len();
    ins.total_count = ins.loaded_count;
    s.inspector = Some(ins);
}

fn scene_missing_history(s: &mut AppState) {
    scene_match_history_detail(s);
    s.settings.streamer_mode = false;
    s.recorded_matches[0].players[1].riot_id = Some(String::new());
    let mut ins = InspectorState::new("p-2".into(), 1, None);
    ins.loading = false;
    s.inspector = Some(ins);
}

fn scene_shop(s: &mut AppState) {
    scene_menu(s);
    s.route = Route::Shop;
    s.shop = Some(ShopSnapshot {
        wallet: WalletBalances {
            vp: 2_450,
            radianite: 65,
            kingdom_credits: 8_200,
        },
        daily_remaining_secs: 14 * 3600 + 22 * 60,
        daily_offers: vec![
            ShopOfferItem {
                offer_id: "reaver_vandal".into(),
                display_name: "Reaver Vandal".into(),
                tier_name: "Premium".into(),
                tier_color_rgb: 0xD1548D,
                cost_vp: 1_775,
                icon_url: None,
            },
            ShopOfferItem {
                offer_id: "kuronami_vandal".into(),
                display_name: "Kuronami Vandal".into(),
                tier_name: "Exclusive".into(),
                tier_color_rgb: 0xF5955B,
                cost_vp: 2_375,
                icon_url: None,
            },
            ShopOfferItem {
                offer_id: "recon_phantom".into(),
                display_name: "Recon Phantom".into(),
                tier_name: "Premium".into(),
                tier_color_rgb: 0xD1548D,
                cost_vp: 1_775,
                icon_url: None,
            },
            ShopOfferItem {
                offer_id: "protocol_sheriff".into(),
                display_name: "Protocol 781-A Sheriff".into(),
                tier_name: "Ultra".into(),
                tier_color_rgb: 0xFAD663,
                cost_vp: 2_475,
                icon_url: None,
            },
        ],
        featured_bundle: Some(ShopBundle {
            bundle_uuid: "featured_bundle".into(),
            display_name: "Kuronami Collection".into(),
            remaining_secs: 6 * 86400 + 4 * 3600,
            total_vp: Some(9_500),
            icon_url: None,
        }),
        night_market_remaining_secs: Some(5 * 86400 + 11 * 3600),
        night_market: vec![
            NightMarketOffer {
                offer_id: "prime_vandal".into(),
                display_name: "Prime Vandal".into(),
                tier_name: "Premium".into(),
                tier_color_rgb: 0xD1548D,
                base_vp: 1_775,
                discount_vp: 1_154,
                discount_percent: 35,
                icon_url: None,
            },
            NightMarketOffer {
                offer_id: "oni_phantom".into(),
                display_name: "Oni Phantom".into(),
                tier_name: "Premium".into(),
                tier_color_rgb: 0xD1548D,
                base_vp: 1_775,
                discount_vp: 1_029,
                discount_percent: 42,
                icon_url: None,
            },
        ],
    });
}

fn scene_chat(s: &mut AppState) {
    scene_menu(s);
    s.route = Route::Chat;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let match_a = "00000000-0000-4000-8000-000000000001";
    let match_b = "00000000-0000-4000-8000-000000000002";
    let pool = vec![
        crate::models::ChatMessageRecord {
            id: "chat-1".into(),
            cid: format!("{match_a}-all@ares-coregame.eu1.pvp.net"),
            channel: crate::models::ChatChannel::All,
            self_puuid: "self-1".into(),
            match_id: Some(match_a.into()),
            sender_puuid: "e-1".into(),
            sender_game_name: "Ash".into(),
            sender_game_tag: "AIR".into(),
            body: "gg wp nice clutch on B site".into(),
            sent_at_ms: now_ms - 180_000,
            is_self: false,
            sender_incognito: Some(false),
        },
        crate::models::ChatMessageRecord {
            id: "chat-2".into(),
            cid: format!("{match_a}-all@ares-coregame.eu1.pvp.net"),
            channel: crate::models::ChatChannel::All,
            self_puuid: "self-1".into(),
            match_id: Some(match_a.into()),
            sender_puuid: "a-2".into(),
            sender_game_name: "HiddenPlayer".into(),
            sender_game_tag: "0001".into(),
            body: "gg close one".into(),
            sent_at_ms: now_ms - 300_000,
            is_self: false,
            sender_incognito: Some(true),
        },
        crate::models::ChatMessageRecord {
            id: "chat-3".into(),
            cid: format!("{match_a}-all@ares-coregame.eu1.pvp.net"),
            channel: crate::models::ChatChannel::All,
            self_puuid: "self-1".into(),
            match_id: Some(match_a.into()),
            sender_puuid: "self-1".into(),
            sender_game_name: "Nova".into(),
            sender_game_tag: "EUW".into(),
            body: "gg team, great holds".into(),
            sent_at_ms: now_ms - 480_000,
            is_self: true,
            sender_incognito: Some(false),
        },
        crate::models::ChatMessageRecord {
            id: "chat-4".into(),
            cid: format!("{match_a}-red@ares-coregame.eu1.pvp.net"),
            channel: crate::models::ChatChannel::Team,
            self_puuid: "self-1".into(),
            match_id: Some(match_a.into()),
            sender_puuid: "self-1".into(),
            sender_game_name: "Nova".into(),
            sender_game_tag: "EUW".into(),
            body: "eco this round, play together mid".into(),
            sent_at_ms: now_ms - 720_000,
            is_self: true,
            sender_incognito: Some(false),
        },
        crate::models::ChatMessageRecord {
            id: "chat-5".into(),
            cid: "f-1@eu1.pvp.net".into(),
            channel: crate::models::ChatChannel::Whisper,
            self_puuid: "self-1".into(),
            match_id: None,
            sender_puuid: "f-1".into(),
            sender_game_name: "Moss".into(),
            sender_game_tag: "FOX".into(),
            body: "gg last game, down for duo after this?".into(),
            sent_at_ms: now_ms - 1_320_000,
            is_self: false,
            sender_incognito: Some(false),
        },
        crate::models::ChatMessageRecord {
            id: "chat-6".into(),
            cid: format!("{match_b}-pregame@ares-coregame.eu1.pvp.net"),
            channel: crate::models::ChatChannel::PreGame,
            self_puuid: "self-1".into(),
            match_id: Some(match_b.into()),
            sender_puuid: "p-6".into(),
            sender_game_name: "Rin".into(),
            sender_game_tag: "JP".into(),
            body: "i can flex omen or kj, who else".into(),
            sent_at_ms: now_ms - 2_100_000,
            is_self: false,
            sender_incognito: Some(false),
        },
        crate::models::ChatMessageRecord {
            id: "chat-7".into(),
            cid: "party-1@ares-coregame.eu1.pvp.net".into(),
            channel: crate::models::ChatChannel::Party,
            self_puuid: "self-1".into(),
            match_id: None,
            sender_puuid: "self-1".into(),
            sender_game_name: "Nova".into(),
            sender_game_tag: "EUW".into(),
            body: "inviting sky in a sec".into(),
            sent_at_ms: now_ms - 3_600_000,
            is_self: true,
            sender_incognito: Some(false),
        },
        crate::models::ChatMessageRecord {
            id: "chat-8".into(),
            cid: format!("{match_a}-all@ares-coregame.eu1.pvp.net"),
            channel: crate::models::ChatChannel::All,
            self_puuid: "self-1".into(),
            match_id: Some(match_a.into()),
            sender_puuid: "e-9".into(),
            sender_game_name: "Kite".into(),
            sender_game_tag: "NA".into(),
            body: "nt everyone".into(),
            sent_at_ms: now_ms - 4_800_000,
            is_self: false,
            sender_incognito: Some(false),
        },
    ];
    s.chat_fixture_pool = pool;
    s.chat_search_edit = TextEdit::new("all chat gg");
    s.trigger_chat_query();
}

fn scene_chat_no_query(s: &mut AppState) {
    scene_chat(s);
    s.chat_search_edit = TextEdit::default();
    s.trigger_chat_query();
}

fn scene_chat_no_results(s: &mut AppState) {
    scene_chat(s);
    s.chat_search_edit = TextEdit::new("all chat zzznotfound");
    s.trigger_chat_query();
}

fn scene_friends(s: &mut AppState) {
    scene_menu(s);
    s.route = Route::Friends;
    s.friends = vec![
        FriendEntry {
            puuid: "f-1".into(),
            pid: "f-1@eu1.pvp.net".into(),
            game_name: "Ash".into(),
            tag_line: "AIR".into(),
            status: FriendStatus::InGame,
            activity_detail: "In-Game · Ascent · 8–6".into(),
            party_info: Some((2, 5)),
        },
        FriendEntry {
            puuid: "f-2".into(),
            pid: "f-2@eu1.pvp.net".into(),
            game_name: "Sky".into(),
            tag_line: "RUN".into(),
            status: FriendStatus::AgentSelect,
            activity_detail: "Agent Select".into(),
            party_info: None,
        },
        FriendEntry {
            puuid: "f-3".into(),
            pid: "f-3@eu1.pvp.net".into(),
            game_name: "Mint".into(),
            tag_line: "EU".into(),
            status: FriendStatus::InMenus,
            activity_detail: "Competitive · Party 2/5".into(),
            party_info: Some((2, 5)),
        },
        FriendEntry {
            puuid: "f-4".into(),
            pid: "f-4@eu1.pvp.net".into(),
            game_name: "Moss".into(),
            tag_line: "FOX".into(),
            status: FriendStatus::Away,
            activity_detail: "Away".into(),
            party_info: None,
        },
        FriendEntry {
            puuid: "f-5".into(),
            pid: "f-5@eu1.pvp.net".into(),
            game_name: "Byte".into(),
            tag_line: "BOT".into(),
            status: FriendStatus::Offline,
            activity_detail: "Offline".into(),
            party_info: None,
        },
    ];
}

fn synthetic_recorded_matches() -> Vec<RecordedMatch> {
    let now = Utc::now().timestamp();
    let roster_ascent = vec![
        RecordedMatchPlayer {
            puuid: "self-1".into(),
            riot_id: Some("Nova#EUW".into()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(173),
            team: TeamSide::Red,
            role: ParticipantRole::Player,
            is_self: true,
            character_id: "sova".into(),
            recorded_tier: Some(19),
            recorded_rr: Some(54),
            kills: Some(18),
            deaths: Some(12),
            assists: Some(7),
            party_id: Some("party-alpha".into()),
        },
        RecordedMatchPlayer {
            puuid: "p-2".into(),
            riot_id: Some("HiddenPro#EUW".into()),
            incognito: Some(true),
            hide_account_level: Some(true),
            account_level: Some(128),
            team: TeamSide::Red,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: "omen".into(),
            recorded_tier: Some(17),
            recorded_rr: Some(81),
            kills: Some(15),
            deaths: Some(14),
            assists: Some(9),
            party_id: None,
        },
        RecordedMatchPlayer {
            puuid: "p-3".into(),
            riot_id: Some("Finn#ONE".into()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(102),
            team: TeamSide::Red,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: "sage".into(),
            recorded_tier: Some(18),
            recorded_rr: Some(29),
            kills: Some(14),
            deaths: Some(13),
            assists: Some(11),
            party_id: None,
        },
        RecordedMatchPlayer {
            puuid: "p-4".into(),
            riot_id: Some("Rain#EU".into()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(39),
            team: TeamSide::Red,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: "raze".into(),
            recorded_tier: Some(0),
            recorded_rr: None,
            kills: Some(21),
            deaths: Some(15),
            assists: Some(4),
            party_id: None,
        },
        RecordedMatchPlayer {
            puuid: "p-5".into(),
            riot_id: Some("Moss#FOX".into()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(81),
            team: TeamSide::Red,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: "fade".into(),
            recorded_tier: Some(15),
            recorded_rr: Some(10),
            kills: Some(11),
            deaths: Some(14),
            assists: Some(8),
            party_id: Some("party-alpha".into()),
        },
        RecordedMatchPlayer {
            puuid: "e-1".into(),
            riot_id: Some("Ash#AIR".into()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(94),
            team: TeamSide::Blue,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: "jett".into(),
            recorded_tier: Some(19),
            recorded_rr: Some(62),
            kills: Some(19),
            deaths: Some(16),
            assists: Some(3),
            party_id: Some("party-beta".into()),
        },
        RecordedMatchPlayer {
            puuid: "e-2".into(),
            riot_id: Some("Mint#EU".into()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(126),
            team: TeamSide::Blue,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: "cypher".into(),
            recorded_tier: Some(16),
            recorded_rr: Some(7),
            kills: Some(12),
            deaths: Some(16),
            assists: Some(5),
            party_id: None,
        },
        RecordedMatchPlayer {
            puuid: "e-3".into(),
            riot_id: Some("Sky#RUN".into()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(211),
            team: TeamSide::Blue,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: "neon".into(),
            recorded_tier: Some(20),
            recorded_rr: Some(32),
            kills: Some(17),
            deaths: Some(17),
            assists: Some(4),
            party_id: Some("party-beta".into()),
        },
        RecordedMatchPlayer {
            puuid: "e-4".into(),
            riot_id: Some("Cove#EU".into()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(87),
            team: TeamSide::Blue,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: "harbor".into(),
            recorded_tier: Some(17),
            recorded_rr: Some(77),
            kills: Some(9),
            deaths: Some(16),
            assists: Some(6),
            party_id: None,
        },
        RecordedMatchPlayer {
            puuid: "e-5".into(),
            riot_id: Some("Byte#BOT".into()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(142),
            team: TeamSide::Blue,
            role: ParticipantRole::Player,
            is_self: false,
            character_id: "kayo".into(),
            recorded_tier: Some(18),
            recorded_rr: Some(25),
            kills: Some(11),
            deaths: Some(15),
            assists: Some(8),
            party_id: None,
        },
    ];
    vec![
        RecordedMatch {
            match_id: "00000000-0000-4000-8000-000000000001".into(),
            self_puuid: "self-1".into(),
            self_riot_id: "Nova#EUW".into(),
            map_id: "Ascent".into(),
            queue_id: "competitive".into(),
            server_label: "Frankfurt".into(),
            is_ffa: false,
            self_team: TeamSide::Red,
            self_agent_id: "sova".into(),
            outcome: MatchOutcome::Win,
            ally_rounds: Some(13),
            enemy_rounds: Some(9),
            self_kills: Some(18),
            self_deaths: Some(12),
            self_assists: Some(7),
            self_rr_delta: Some(21),
            started_at: now - 1_800,
            finalized: true,
            players: roster_ascent.clone(),
            ..Default::default()
        },
        RecordedMatch {
            match_id: "rec-2".into(),
            self_puuid: "self-1".into(),
            self_riot_id: "Nova#EUW".into(),
            map_id: "Haven".into(),
            queue_id: "competitive".into(),
            server_label: "Frankfurt".into(),
            is_ffa: false,
            self_team: TeamSide::Blue,
            self_agent_id: "sage".into(),
            outcome: MatchOutcome::Loss,
            ally_rounds: Some(10),
            enemy_rounds: Some(13),
            self_kills: Some(13),
            self_deaths: Some(16),
            self_assists: Some(5),
            self_rr_delta: Some(-14),
            started_at: now - 5_400,
            finalized: true,
            players: roster_ascent.clone(),
            ..Default::default()
        },
        RecordedMatch {
            match_id: "rec-3".into(),
            self_puuid: "acc-2".into(),
            self_riot_id: "AltNova#EU".into(),
            map_id: "Bind".into(),
            queue_id: "competitive".into(),
            server_label: "Paris".into(),
            is_ffa: false,
            self_team: TeamSide::Red,
            self_agent_id: "jett".into(),
            outcome: MatchOutcome::Win,
            ally_rounds: Some(13),
            enemy_rounds: Some(7),
            self_kills: Some(22),
            self_deaths: Some(10),
            self_assists: Some(4),
            self_rr_delta: Some(19),
            started_at: now - 14_400,
            finalized: true,
            players: roster_ascent.clone(),
            ..Default::default()
        },
        RecordedMatch {
            match_id: "rec-4".into(),
            self_puuid: "self-1".into(),
            self_riot_id: "Nova#EUW".into(),
            map_id: "Split".into(),
            queue_id: "competitive".into(),
            server_label: "Frankfurt".into(),
            is_ffa: false,
            self_team: TeamSide::Red,
            self_agent_id: "fade".into(),
            outcome: MatchOutcome::Draw,
            ally_rounds: Some(14),
            enemy_rounds: Some(14),
            self_kills: Some(21),
            self_deaths: Some(19),
            self_assists: Some(9),
            self_rr_delta: Some(0),
            started_at: now - 86_400,
            finalized: true,
            players: roster_ascent,
            ..Default::default()
        },
    ]
}

fn scene_match_history(s: &mut AppState) {
    scene_menu(s);
    s.route = Route::MatchHistory;
    s.recorded_matches = synthetic_recorded_matches();
    s.selected_recorded_match = None;
}

fn scene_match_history_search(s: &mut AppState) {
    scene_match_history(s);
    s.history_search_edit = TextEdit::new("ranked wins on ascent with 15+ kills best kd");
    s.trigger_history_query();
}

fn scene_match_history_suggestions(s: &mut AppState) {
    scene_match_history(s);
    s.trigger_history_query();
}

fn scene_match_history_leftover(s: &mut AppState) {
    scene_match_history(s);
    s.history_search_edit = TextEdit::new("ranked wins on ascent with 15+ kills clutch");
    s.trigger_history_query();
}

fn scene_match_history_detail(s: &mut AppState) {
    scene_match_history(s);
    s.selected_recorded_match = Some("00000000-0000-4000-8000-000000000001:self-1".into());
}

fn scene_insights(s: &mut AppState) {
    scene_match_history(s);
    // Add extra synthetic matches so Maps, Agents, and Played Together show both >=3 and <3 samples.
    let base = s.recorded_matches.clone();
    for i in 0..3 {
        let mut m = base[0].clone();
        m.match_id = format!("ins-ascent-{i}");
        m.started_at -= (i as i64 + 1) * 7_200;
        s.recorded_matches.push(m);
    }
    for i in 0..2 {
        let mut m = base[1].clone();
        m.match_id = format!("ins-haven-{i}");
        m.outcome = MatchOutcome::Win;
        m.ally_rounds = Some(13);
        m.enemy_rounds = Some(8);
        m.started_at -= (i as i64 + 1) * 9_000;
        s.recorded_matches.push(m);
    }
    s.history_insights_tab = true;
    s.trigger_history_insights();
}

fn scene_menu_party(s: &mut AppState) {
    scene_menu(s);
    let now = Utc::now().timestamp();
    s.account_penalties = vec![crate::models::AccountPenalty {
        id: "pen-1".into(),
        reason: "QUEUE_DODGE".into(),
        label: "Competitive queue restricted".into(),
        is_queue_restriction: true,
        is_indefinite: false,
        expires_at: Some(now + 848),
    }];
    s.party = Some(crate::models::PartyState {
        party_id: "party-demo-1".into(),
        accessibility: Some(crate::models::PartyAccessibility::Closed),
        queue_id: "competitive".into(),
        max_size: Some(5),
        invite_code: Some("ORB79K".into()),
        can_manage: true,
        members: vec![
            crate::models::PartyMember {
                puuid: "self-1".into(),
                riot_id: Some("Nova#EUW".into()),
                is_self: true,
                is_leader: true,
                is_ready: Some(true),
                incognito: Some(false),
            },
            crate::models::PartyMember {
                puuid: "p-5".into(),
                riot_id: Some("Moss#FOX".into()),
                is_self: false,
                is_leader: false,
                is_ready: Some(true),
                incognito: Some(false),
            },
            crate::models::PartyMember {
                puuid: "p-3".into(),
                riot_id: Some("Finn#ONE".into()),
                is_self: false,
                is_leader: false,
                is_ready: Some(false),
                incognito: Some(false),
            },
        ],
    });
    s.party_manage_open = true;
    s.settings.streamer_mode = false;
}

fn scene_friend_requests(s: &mut AppState) {
    scene_friends(s);
    s.friend_requests = vec![
        crate::models::FriendRequest {
            pid: "in-1@eu1.pvp.net".into(),
            puuid: "req-1".into(),
            game_name: "Kestrel".into(),
            tag_line: "EUW".into(),
            direction: crate::models::FriendRequestDirection::Incoming,
        },
        crate::models::FriendRequest {
            pid: "out-1@eu1.pvp.net".into(),
            puuid: "req-2".into(),
            game_name: "Vesper".into(),
            tag_line: "DE".into(),
            direction: crate::models::FriendRequestDirection::Outgoing,
        },
    ];
    s.friend_requests_status = FriendsStatus::Loaded;
    s.friend_requests_open = true;
}

#[test]
fn streamer_mode_follows_live_phase_without_rewriting_history() {
    let mut state = AppState::default();
    scene_ingame(&mut state);
    state.is_fixture_scene = true;
    state.settings.streamer_mode = true;
    let id = state.active_match_id().unwrap().to_owned();
    for phase in [GamePhase::PreGame, GamePhase::InGame] {
        state.phase = phase;
        assert!(state.masks_current_view());
        assert!(state.masks_record(&id));
        assert!(!state.masks_record("previous"));
        state.settings.streamer_mode = false;
        assert!(!state.masks_current_view());
        assert!(!state.masks_record(&id));
        state.settings.streamer_mode = true;
    }
    state.events = Some(Arc::new(Mutex::new(vec![RiotEvent::PhaseChanged {
        phase: GamePhase::PostGame,
        self_puuid: None,
        self_riot_id: None,
    }])));
    assert!(state.drain_riot_events());
    assert!(!state.masks_record(&id));
    assert!(state.settings.streamer_mode);
    assert_eq!(state.active_history_query().active_match_id, None);
}

#[cfg(test)]
mod block_tests {
    use super::*;

    #[test]
    fn roster_block_requires_confirmation_and_refreshes_after_success() {
        let mut s = AppState::default();
        scene_ingame(&mut s);
        s.is_fixture_scene = false;
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.cmd_tx = Some(tx);
        let events = Arc::new(Mutex::new(Vec::new()));
        s.events = Some(events.clone());
        for id in ["self-1", "unknown", ""] {
            s.roster_block_action(id, true, false);
            assert!(s.roster_block.is_none());
        }
        s.roster_block_action("p-2", true, false);
        assert!(s.cancel_roster_block());
        s.roster_block_action("p-2", true, true);
        assert!(rx.try_recv().is_err());
        s.roster_block_action("p-2", true, false);
        s.roster_block_action("p-3", true, true);
        assert!(rx.try_recv().is_err());
        for _ in 0..2 {
            s.roster_block_action("p-2", true, true);
        }
        assert!(
            matches!(rx.try_recv(), Ok(RiotCommand::SetRosterBlock {puuid,blocked:true,pid}) if puuid=="p-2" && pid.is_empty())
        );
        assert!(rx.try_recv().is_err());
        assert!(!s.cancel_roster_block());
        events.lock().unwrap().push(RiotEvent::RosterBlockFinished {
            puuid: "p-2".into(),
            blocked: true,
            result: Ok(()),
        });
        s.drain_riot_events();
        assert!(matches!(rx.try_recv(), Ok(RiotCommand::LoadBlocklist)));
        assert_eq!(s.blocklist_status, FriendsStatus::Loading);
        events.lock().unwrap().push(RiotEvent::BlocklistLoaded(vec![
            crate::models::BlockedPlayer {
                puuid: "P-2".into(),
                pid: "player@chat".into(),
                game_name: String::new(),
                tag_line: String::new(),
            },
        ]));
        s.drain_riot_events();
        for confirm in [false, true] {
            s.roster_block_action("p-2", false, confirm);
        }
        assert!(
            matches!(rx.try_recv(),Ok(RiotCommand::SetRosterBlock {puuid,blocked:false,pid}) if puuid=="p-2" && pid=="player@chat")
        );
        events.lock().unwrap().push(RiotEvent::RosterBlockFinished {
            puuid: "p-2".into(),
            blocked: false,
            result: Err("Rejected".into()),
        });
        s.drain_riot_events();
        assert_eq!(s.toast_message.as_deref(), Some("Rejected"));
        assert_eq!(s.blocked_players.len(), 1);
        assert!(s.roster_block.is_none());
        s.settings.blocklist_enabled = false;
        s.roster_block_action("p-2", false, false);
        assert!(s.roster_block.is_none());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn block_submits_once_and_only_clears_the_successful_target() {
        let mut s = AppState::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.cmd_tx = Some(tx);
        let events = Arc::new(Mutex::new(Vec::new()));
        s.events = Some(Arc::clone(&events));
        let finish = |result| {
            events.lock().unwrap().push(RiotEvent::BlockPlayerFinished {
                game_name: "Test Name".into(),
                tag_line: "EUW".into(),
                result,
            });
        };
        s.block_input = TextEdit::new("Test Name#EUW#extra");
        s.submit_block_player();
        assert!(rx.try_recv().is_err());
        s.block_input = TextEdit::new(" Test Name # EUW ");
        s.submit_block_player();
        s.submit_block_player();
        assert!(
            matches!(rx.try_recv(), Ok(RiotCommand::BlockPlayer { game_name, tag_line })
            if game_name == "Test Name" && tag_line == "EUW")
        );
        assert!(rx.try_recv().is_err());
        finish(Err("Lookup failed".into()));
        s.drain_riot_events();
        assert!(!s.block_pending);
        assert_eq!(s.toast_message.as_deref(), Some("Lookup failed"));
        assert_eq!(s.block_input.text, " Test Name # EUW ");

        s.submit_block_player();
        s.block_input = TextEdit::new("New Player#ABC");
        finish(Ok(()));
        s.drain_riot_events();
        assert_eq!(s.block_input.text, "New Player#ABC");
        s.block_input = TextEdit::new("Test Name#EUW");
        s.submit_block_player();
        finish(Ok(()));
        s.drain_riot_events();
        assert!(s.block_input.text.is_empty());
        assert!(!s.block_pending);
    }
}

#[cfg(test)]
mod whisper_tests {
    use super::*;
    use crate::models::{FriendEntry, FriendStatus, WhisperMessage};
    use crate::riot::RiotEvent;

    fn sample_friend(puuid: &str, name: &str) -> FriendEntry {
        FriendEntry {
            puuid: puuid.into(),
            pid: format!("{puuid}@eu1.pvp.net"),
            game_name: name.into(),
            tag_line: "EUW".into(),
            status: FriendStatus::InMenus,
            activity_detail: "In Lobby".into(),
            party_info: None,
        }
    }

    #[test]
    fn reclicking_same_friend_preserves_draft_and_switching_restores_saved_draft() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.is_fixture_scene = true;
        let alice = sample_friend("f-alice", "Alice");
        let bob = sample_friend("f-bob", "Bob");

        s.open_whisper(&alice);
        s.active_whisper.as_mut().unwrap().draft = TextEdit::new("still typing this");
        s.open_whisper(&alice);
        assert_eq!(
            s.active_whisper.as_ref().unwrap().draft.text,
            "still typing this"
        );

        s.open_whisper(&bob);
        assert!(s.active_whisper.as_ref().unwrap().draft.text.is_empty());

        s.open_whisper(&alice);
        assert_eq!(
            s.active_whisper.as_ref().unwrap().draft.text,
            "still typing this"
        );
    }

    #[test]
    fn incoming_whisper_appends_deduped_and_send_failure_restores_draft() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.is_fixture_scene = true;
        let alice = sample_friend("f-alice", "Alice");
        s.open_whisper(&alice);
        let cid = s.active_whisper.as_ref().unwrap().cid.clone();

        let msg = WhisperMessage {
            id: "msg-1".into(),
            cid: cid.clone(),
            sender_puuid: "f-alice".into(),
            sender_name: "Alice#EUW".into(),
            body: "Ready to queue?".into(),
            time_ms: 1_700_000_000_000,
            is_self: false,
        };
        let evs = Arc::new(Mutex::new(Vec::new()));
        s.events = Some(Arc::clone(&evs));
        evs.lock()
            .unwrap()
            .push(RiotEvent::WhisperMessageReceived(msg.clone()));
        evs.lock()
            .unwrap()
            .push(RiotEvent::WhisperMessageReceived(msg));
        assert!(s.drain_riot_events());
        assert_eq!(s.active_whisper.as_ref().unwrap().messages.len(), 1);

        s.active_whisper.as_mut().unwrap().sending = true;
        evs.lock().unwrap().push(RiotEvent::WhisperSendFailed {
            cid,
            body: "On my way!".into(),
            error: "HTTP 503".into(),
        });
        assert!(s.drain_riot_events());
        let w = s.active_whisper.as_ref().unwrap();
        assert!(!w.sending);
        assert_eq!(w.send_error.as_deref(), Some("HTTP 503"));
        assert_eq!(w.draft.text, "On my way!");
        let cid = w.cid.clone();
        evs.lock()
            .unwrap()
            .push(RiotEvent::WhisperLoadFailed { cid: cid.clone() });
        s.drain_riot_events();
        let w = s.active_whisper.as_ref().unwrap();
        assert!(w.read_failed);
        assert_eq!(w.messages.len(), 1);
        assert_eq!(w.draft.text, "On my way!");
        assert_eq!(w.send_error.as_deref(), Some("HTTP 503"));
        evs.lock().unwrap().push(RiotEvent::WhisperLoaded {
            cid,
            messages: vec![],
        });
        s.drain_riot_events();
        let w = s.active_whisper.as_ref().unwrap();
        assert!(!w.read_failed);
        assert_eq!(w.messages.len(), 1);
        assert_eq!(w.send_error.as_deref(), Some("HTTP 503"));
    }

    #[test]
    fn views_round_trip_sort_rules_and_text_and_edits_preserve_exclusions() {
        use crate::filter::{DateFilter, FilterRule, HistorySort, SetOp};
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.is_fixture_scene = true;
        s.history_search_edit = TextEdit::new("best kd");
        s.history_rules = vec![
            FilterRule::Date(DateFilter::LastDays(7)),
            FilterRule::Queue {
                queue_ids: vec!["competitive".into()],
                labels: vec!["Competitive".into()],
                op: SetOp::IsNoneOf,
            },
        ];
        s.history_popover_search = TextEdit::new("Practice");
        s.save_history_view();
        let data = toml::to_string(&s.settings).unwrap();
        s.settings = toml::from_str(&data).unwrap();
        s.clear_history_filters();
        s.apply_history_view(0);
        assert_eq!(s.history_sort, HistorySort::Kd);
        assert_eq!(s.history_rules.len(), 2);
        s.history_popover = Some(HistoryFilterStep::Edit(1, HistoryFilterFacet::Queue));
        s.toggle_or_add_history_rule(FilterRule::Queue {
            queue_ids: vec!["unrated".into()],
            labels: vec!["Unrated".into()],
            op: SetOp::IsAnyOf,
        });
        assert!(
            matches!(&s.history_rules[1], FilterRule::Queue { op: SetOp::IsNoneOf, queue_ids, .. } if queue_ids == &["competitive", "unrated"])
        );
        s.toggle_or_add_history_rule(FilterRule::Queue {
            queue_ids: vec!["competitive".into()],
            labels: vec!["Competitive".into()],
            op: SetOp::IsAnyOf,
        });
        assert!(
            matches!(&s.history_rules[1], FilterRule::Queue { op: SetOp::IsNoneOf, queue_ids, .. } if queue_ids == &["unrated"])
        );
        assert_eq!(s.history_rules.len(), 2);

        // In-place update & rename of an existing saved view
        s.history_popover_search = TextEdit::new("Practice v2");
        s.update_history_view(0);
        assert_eq!(s.settings.history_views.len(), 1);
        assert_eq!(s.settings.history_views[0].name, "Practice v2");
    }

    #[test]
    fn refresh_self_recent_matches_populates_menu_from_recorded_matches() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.recorded_matches = synthetic_recorded_matches();
        s.self_puuid = s.recorded_matches.first().map(|m| m.self_puuid.clone());
        s.refresh_self_recent_matches();
        assert!(!s.self_recent_matches.is_empty());
        assert!(s.self_recent_matches.len() <= 10);
    }

    #[test]
    fn local_seen_count_excludes_current_live_match() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        let recorded = synthetic_recorded_matches();
        let active = recorded[0].clone();
        let target_puuid = active
            .players
            .iter()
            .find(|p| !p.is_self)
            .unwrap()
            .puuid
            .clone();
        s.recorded_matches = vec![active.clone()];
        assert_eq!(s.local_seen_count(&target_puuid), 1);

        s.live_match = Some(LiveMatchSnapshot {
            match_id: active.match_id.clone(),
            map_id: active.map_id.clone(),
            queue_id: active.queue_id.clone(),
            mode_id: String::new(),
            server_label: String::new(),
            is_ffa: false,
            is_custom: false,
            self_team: TeamSide::Blue,
            players: Vec::new(),
            enemy_lock_count: None,
        });
        assert_eq!(s.local_seen_count(&target_puuid), 0);
    }

    #[test]
    fn bulk_open_excludes_self_and_party_by_default_and_respects_toggles() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        assert!(s.settings.bulk_open_ignore_self);
        assert!(s.settings.bulk_open_ignore_party);

        let make_player = |puuid: &str, is_self: bool, party_id: Option<&str>| RosterPlayer {
            puuid: puuid.to_string(),
            team: TeamSide::Blue,
            role: ParticipantRole::Player,
            is_self,
            character_id: String::new(),
            selection_state: SelectionState::Locked,
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(100),
            party_id: party_id.map(str::to_string),
            current_rank: None,
            peak_rank: None,
            mmr_loading: false,
            record: None,
        };

        let me = make_player("me-1", true, Some("party-a"));
        let duo = make_player("duo-1", false, Some("party-a"));
        let random = make_player("rand-1", false, Some("party-b"));

        assert!(s.is_excluded_from_bulk_open(&me, Some("party-a")));
        assert!(s.is_excluded_from_bulk_open(&duo, Some("party-a")));
        assert!(!s.is_excluded_from_bulk_open(&random, Some("party-a")));

        s.settings.bulk_open_ignore_self = false;
        s.settings.bulk_open_ignore_party = false;
        assert!(!s.is_excluded_from_bulk_open(&me, Some("party-a")));
        assert!(!s.is_excluded_from_bulk_open(&duo, Some("party-a")));
    }

    #[test]
    fn optimistic_unblock_and_friend_request_and_party_rollback_on_failure() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.cmd_tx = Some(tx);
        s.events = Some(Arc::clone(&events));
        s.phase = GamePhase::Menu;
        s.valorant_active = true;

        // 1. Optimistic unblock + rollback on failure
        s.blocked_players = vec![crate::models::BlockedPlayer {
            puuid: "blk-1".into(),
            pid: "blk-1@eu1.pvp.net".into(),
            game_name: "Troll".into(),
            tag_line: "EUW".into(),
        }];
        s.unblock_player("blk-1".into(), "blk-1@eu1.pvp.net".into());
        assert!(s.blocked_players.is_empty());
        assert!(rx.try_recv().is_ok());

        events.lock().unwrap().push(RiotEvent::UnblockFinished {
            puuid: "blk-1".into(),
            result: Err("Failed to unblock player".into()),
        });
        s.drain_riot_events();
        assert_eq!(s.blocked_players.len(), 1);
        assert_eq!(s.blocked_players[0].puuid, "blk-1");

        // 2. Optimistic friend request delete + rollback on failure
        let req = crate::models::FriendRequest {
            pid: "req-1@eu1.pvp.net".into(),
            puuid: "req-1".into(),
            game_name: "Duo".into(),
            tag_line: "EUW".into(),
            direction: crate::models::FriendRequestDirection::Incoming,
        };
        s.friend_requests = vec![req];
        s.delete_friend_request("req-1@eu1.pvp.net");
        assert!(s.friend_requests.is_empty());
        assert!(rx.try_recv().is_ok());

        events
            .lock()
            .unwrap()
            .push(RiotEvent::FriendRequestMutationDone {
                pid: Some("req-1@eu1.pvp.net".into()),
                ok: false,
                accepted: false,
                error: Some("HTTP 503".into()),
            });
        s.drain_riot_events();
        assert_eq!(s.friend_requests.len(), 1);
        assert_eq!(s.friend_requests[0].pid, "req-1@eu1.pvp.net");

        // 3. Optimistic party accessibility flip + rollback on PartyFailed
        s.party = Some(crate::models::PartyState {
            party_id: "party-1".into(),
            accessibility: Some(crate::models::PartyAccessibility::Open),
            queue_id: "competitive".into(),
            max_size: Some(5),
            can_manage: true,
            invite_code: None,
            members: Vec::new(),
        });
        s.optimistic_party_accessibility = Some(crate::models::PartyAccessibility::Closed);
        events.lock().unwrap().push(RiotEvent::PartyFailed {
            error: "HTTP 500".into(),
        });
        s.drain_riot_events();
        assert_eq!(
            s.party.as_ref().unwrap().accessibility,
            Some(crate::models::PartyAccessibility::Closed)
        );
    }

    #[test]
    fn empty_query_suggests_only_a_proven_removal() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.is_fixture_scene = true;
        scene_match_history(&mut s);
        s.history_search_edit = TextEdit::new("ranked wins");
        s.commit_history_search_bar();
        assert!(!s.history_filtered_matches.as_ref().unwrap().is_empty());
        s.add_history_rule(crate::filter::FilterRule::Numeric {
            metric: crate::filter::NumericMetric::Kills,
            op: crate::filter::CmpOp::Gte(999.),
        });
        assert!(s.history_filtered_matches.as_ref().unwrap().is_empty());
        let index = s.history_relax.unwrap();
        assert_eq!(index, s.history_rules.len() - 1);
        s.remove_history_rule(index);
        assert!(!s.history_filtered_matches.as_ref().unwrap().is_empty());
        assert_eq!(s.history_relax, None);
    }

    #[test]
    fn match_history_live_chips_and_leftover_drop_keep_structured_rules() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        scene_match_history(&mut s);
        s.history_search_edit =
            TextEdit::new("ranked wins on ascent with 15+ kills clutch best kd");
        s.trigger_history_query();
        assert!(s.history_filtered_matches.as_ref().unwrap().is_empty());

        s.drop_history_quick_text();
        assert_eq!(
            s.history_search_edit.text,
            "ranked wins on ascent with 15+ kills best kd"
        );
        assert!(!s.history_filtered_matches.as_ref().unwrap().is_empty());
        assert_eq!(
            s.history_filtered_matches.as_ref().unwrap()[0].map_id,
            "Ascent"
        );

        s.history_search_edit = TextEdit::new("ranked wins on ascent with 15+ kills clutch");
        s.trigger_history_query();
        s.remove_live_history_rule(3);
        assert_eq!(s.history_search_edit.text, "ranked wins on ascent clutch");
        assert!(
            s.active_history_query()
                .rules
                .iter()
                .all(|r| !matches!(r, crate::filter::FilterRule::Numeric { .. }))
        );

        s.history_search_edit = TextEdit::new("ranked wins on ascent clutch");
        s.trigger_history_query();
        s.remove_live_history_rule(0);
        assert_eq!(s.history_search_edit.text, "wins on ascent clutch");
        s.remove_live_history_sort();

        s.history_search_edit = TextEdit::new("ranked wins on ascent best kd clutch");
        s.remove_live_history_sort();
        assert_eq!(s.history_search_edit.text, "ranked wins on ascent clutch");
    }

    #[test]
    fn search_bar_edits_preserve_input_identity_and_focus() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        scene_match_history(&mut s);
        s.history_search_edit = TextEdit::new("ranked wins on ascent best kd");
        s.history_search_edit.focused = true;
        let original = s.history_search_edit.clone();

        s.commit_history_search_bar();
        assert_eq!(s.history_search_edit.text, "");
        assert!(s.history_search_edit.focused);
        assert!(s.history_search_edit.same_model(&original));
        assert_eq!(s.history_rules.len(), 3);

        // Simulate further typing into the still-focused field after Enter commits chips.
        s.history_search_edit.replace_text("haven");
        s.trigger_history_query();
        assert_eq!(s.history_search_edit.text, "haven");
        assert!(s.history_search_edit.focused);

        // Chip removals and reset also update text in place without dropping focus/identity.
        let original = s.history_search_edit.clone();
        s.drop_history_quick_text();
        s.clear_history_search_text();
        assert!(s.history_search_edit.same_model(&original));
        assert!(s.history_search_edit.focused);

        s.chat_search_edit = TextEdit::new("all chat gg");
        s.chat_search_edit.focused = true;
        let chat_model = s.chat_search_edit.clone();
        s.remove_chat_filter_part(crate::filter::ChatFilterPart::Text);
        assert_eq!(s.chat_search_edit.text, "all chat");
        assert!(s.chat_search_edit.same_model(&chat_model));
        assert!(s.chat_search_edit.focused);
    }

    #[test]
    fn chat_archive_pills_and_removable_chips_stay_in_sync() {
        use crate::filter::ChatFilterPart;
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        scene_chat(&mut s);
        assert_eq!(s.chat_messages.len(), 3);
        assert!(
            s.chat_messages
                .iter()
                .all(|m| m.channel == crate::models::ChatChannel::All)
        );

        s.remove_chat_filter_part(ChatFilterPart::Channel(crate::models::ChatChannel::All));
        assert_eq!(s.chat_search_edit.text, "gg");
        assert!(s.active_chat_query().channels.is_empty());
        // Removing the channel filter widens results to the Whisper that also contains "gg".
        assert_eq!(s.chat_messages.len(), 4);

        s.remove_chat_filter_part(ChatFilterPart::Text);
        assert_eq!(s.chat_search_edit.text, "");
        assert_eq!(s.chat_messages.len(), 8);

        s.toggle_chat_channel_pill(crate::models::ChatChannel::Team);
        assert_eq!(s.chat_messages.len(), 1);
        assert!(
            s.active_chat_query()
                .channels
                .contains(&crate::models::ChatChannel::Team)
        );

        s.toggle_chat_only_self_pill();
        assert!(s.active_chat_query().only_self);
        assert_eq!(s.chat_messages.len(), 1);

        s.toggle_chat_only_self_pill();
        assert!(!s.active_chat_query().only_self);
        s.toggle_chat_channel_pill(crate::models::ChatChannel::Team);
        assert!(s.chat_channel_filter.is_empty());
        assert_eq!(s.chat_messages.len(), 8);
    }

    #[test]
    fn chat_streamer_mode_active_match_scoping_copy_cursor_and_requery() {
        let settings = AppSettings {
            streamer_mode: true,
            chat_enabled: true,
            ..Default::default()
        };
        let mut s = AppState::from_settings(settings, String::new());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        s.cmd_tx = Some(tx);
        s.route = Route::Chat;
        s.phase = GamePhase::InGame;
        s.live_match = Some(LiveMatchSnapshot {
            match_id: "match-live".into(),
            map_id: String::new(),
            queue_id: "competitive".into(),
            mode_id: String::new(),
            server_label: String::new(),
            is_ffa: false,
            is_custom: false,
            self_team: crate::models::TeamSide::Blue,
            players: Vec::new(),
            enemy_lock_count: None,
        });

        let live_incog = crate::models::ChatMessageRecord {
            id: "c-1".into(),
            cid: "room-team@ares-coregame.eu1.pvp.net".into(),
            channel: crate::models::ChatChannel::Team,
            self_puuid: "p-self".into(),
            match_id: Some("match-live".into()),
            sender_puuid: "p-incog".into(),
            sender_game_name: "Secret".into(),
            sender_game_tag: "9999".into(),
            body: "smoke A".into(),
            sent_at_ms: 2000,
            is_self: false,
            sender_incognito: Some(true),
        };
        let old_incog = crate::models::ChatMessageRecord {
            id: "c-2".into(),
            cid: "old-team@ares-coregame.eu1.pvp.net".into(),
            channel: crate::models::ChatChannel::Team,
            self_puuid: "p-self".into(),
            match_id: Some("match-old".into()),
            sender_puuid: "p-old".into(),
            sender_game_name: "OldSecret".into(),
            sender_game_tag: "7777".into(),
            body: "gg".into(),
            sent_at_ms: 1000,
            is_self: false,
            sender_incognito: Some(true),
        };

        // Active match incognito is masked for display & copy; historical match is unmasked.
        assert!(s.project_chat_sender(&live_incog).is_masked);
        assert_eq!(s.chat_sender_copy_text(&live_incog), None);
        assert!(!s.project_chat_sender(&old_incog).is_masked);
        assert_eq!(
            s.chat_sender_copy_text(&old_incog).as_deref(),
            Some("OldSecret#7777")
        );

        // Disabling Streamer Mode reveals immediately and requeries chat.
        s.settings.streamer_mode = false;
        s.invalidate_history_privacy();
        assert!(!s.project_chat_sender(&live_incog).is_masked);
        assert_eq!(
            s.chat_sender_copy_text(&live_incog).as_deref(),
            Some("Secret#9999")
        );
        let mut saw_settings_requery = false;
        while let Ok(cmd) = rx.try_recv() {
            if let RiotCommand::QueryChatMessages {
                streamer_mode,
                active_match_id,
                append,
                ..
            } = cmd
            {
                assert!(!streamer_mode);
                assert_eq!(active_match_id.as_deref(), Some("match-live"));
                assert!(!append);
                saw_settings_requery = true;
            }
        }
        assert!(saw_settings_requery);

        // Re-enable Streamer Mode, then end the match via PhaseChanged -> unmasks & requeries.
        s.settings.streamer_mode = true;
        s.events = Some(Arc::new(Mutex::new(vec![RiotEvent::PhaseChanged {
            phase: GamePhase::PostGame,
            self_puuid: Some("p-self".into()),
            self_riot_id: None,
        }])));
        s.drain_riot_events();
        assert_eq!(s.active_match_id(), None);
        assert!(!s.project_chat_sender(&live_incog).is_masked);
        assert_eq!(
            s.chat_sender_copy_text(&live_incog).as_deref(),
            Some("Secret#9999")
        );
        let mut saw_phase_requery = false;
        while let Ok(cmd) = rx.try_recv() {
            if let RiotCommand::QueryChatMessages {
                streamer_mode,
                active_match_id,
                append,
                ..
            } = cmd
            {
                assert!(streamer_mode);
                assert_eq!(active_match_id, None);
                assert!(!append);
                saw_phase_requery = true;
            }
        }
        assert!(saw_phase_requery);

        // Cursor pagination via load_more_chat_messages sends cursor + append=true and deduplicates.
        let query_gen = s.chat_query_gen;
        s.events = Some(Arc::new(Mutex::new(vec![RiotEvent::ChatMessagesQueried {
            generation: query_gen,
            total: 2,
            messages: vec![live_incog.clone()],
            append: false,
        }])));
        s.drain_riot_events();
        assert_eq!(s.chat_messages.len(), 1);
        assert_eq!(s.chat_total_count, 2);

        s.load_more_chat_messages();
        assert!(s.chat_loading_more);
        let cmd = rx.try_recv().expect("expected cursor QueryChatMessages");
        let append_gen = match cmd {
            RiotCommand::QueryChatMessages {
                generation,
                query,
                append,
                ..
            } => {
                assert!(append);
                let c = query.cursor.expect("expected ChatCursor");
                assert_eq!(c.sent_at_ms, live_incog.sent_at_ms);
                assert_eq!(c.id, live_incog.id);
                assert_eq!(c.cid, live_incog.cid);
                generation
            }
            other => panic!("unexpected command: {other:?}"),
        };

        s.events = Some(Arc::new(Mutex::new(vec![RiotEvent::ChatMessagesQueried {
            generation: append_gen,
            total: 2,
            messages: vec![live_incog, old_incog],
            append: true,
        }])));
        s.drain_riot_events();
        assert!(!s.chat_loading_more);
        assert_eq!(s.chat_messages.len(), 2);
        assert_eq!(s.chat_messages[0].id, "c-1");
        assert_eq!(s.chat_messages[1].id, "c-2");
    }

    #[test]
    fn toggle_or_add_history_rule_supports_multi_select_and_removal() {
        use crate::filter::{FilterRule, SetOp};
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.is_fixture_scene = true;
        s.history_popover = Some(HistoryFilterStep::PickValues(HistoryFilterFacet::Map));

        let ascent = FilterRule::Map {
            op: SetOp::IsAnyOf,
            map_ids: vec!["ascent".into()],
            labels: vec!["Ascent".into()],
        };
        let haven = FilterRule::Map {
            op: SetOp::IsAnyOf,
            map_ids: vec!["haven".into()],
            labels: vec!["Haven".into()],
        };

        s.toggle_or_add_history_rule(ascent.clone());
        assert!(s.history_popover.is_some());
        assert!(s.is_history_rule_selected(&ascent));

        s.toggle_or_add_history_rule(haven.clone());
        assert_eq!(s.history_rules.len(), 1);
        assert!(s.is_history_rule_selected(&ascent));
        assert!(s.is_history_rule_selected(&haven));

        s.toggle_or_add_history_rule(ascent.clone());
        assert!(!s.is_history_rule_selected(&ascent));
        assert!(s.is_history_rule_selected(&haven));

        s.toggle_or_add_history_rule(haven.clone());
        assert!(s.history_rules.is_empty());
    }
}

#[cfg(test)]
mod party_state_tests {
    use super::*;
    use crate::models::{FriendEntry, FriendStatus, PartyAccessibility, PartyMember, PartyState};

    fn sample_party() -> PartyState {
        PartyState {
            party_id: "party-1".into(),
            accessibility: Some(PartyAccessibility::Closed),
            queue_id: "competitive".into(),
            max_size: Some(5),
            invite_code: Some("ORB123".into()),
            can_manage: true,
            members: vec![PartyMember {
                puuid: "self-1".into(),
                riot_id: Some("Nova#EUW".into()),
                is_self: true,
                is_leader: true,
                is_ready: Some(true),
                incognito: Some(false),
            }],
        }
    }

    fn sample_friend() -> FriendEntry {
        FriendEntry {
            puuid: "friend-1".into(),
            pid: "friend-1@eu1.pvp.net".into(),
            game_name: "Finn".into(),
            tag_line: "ONE".into(),
            status: FriendStatus::InMenus,
            activity_detail: "In Menus".into(),
            party_info: None,
        }
    }

    #[test]
    fn riot_client_only_hides_party_actions_and_ignores_stale_party_events() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.cmd_tx = Some(tx);
        let evs = Arc::new(Mutex::new(Vec::new()));
        s.events = Some(Arc::clone(&evs));

        // Boot with Riot Client only (old ShooterGame.log -> Menu phase, valorant_active = false).
        evs.lock().unwrap().extend([
            RiotEvent::ValorantSessionChanged { active: false },
            RiotEvent::PhaseChanged {
                phase: GamePhase::Menu,
                self_puuid: Some("self-1".into()),
                self_riot_id: Some("Nova#EUW".into()),
            },
        ]);
        s.drain_riot_events();

        assert_eq!(s.phase, GamePhase::Menu);
        assert_eq!(s.self_puuid.as_deref(), Some("self-1"));
        assert!(!s.party_available());
        assert!(s.party.is_none());
        assert!(!s.party_loading);
        assert!(s.party_error.is_none());

        // LoadPenalties + ResolveNames may run, but LoadParty must NOT be sent.
        let mut cmds = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            cmds.push(cmd);
        }
        assert!(!cmds.iter().any(|c| matches!(c, RiotCommand::LoadParty)));

        // Party actions are gated off while only Riot Client is running.
        s.request_party();
        s.party_join_input = TextEdit::new("ORB123");
        s.submit_join_party_by_code(false);
        s.invite_friend_to_party(&sample_friend());
        assert!(rx.try_recv().is_err());
        assert!(!s.party_loading);
        assert!(!s.party_busy);

        // Stale in-flight party responses/errors must not leak into client-only UI.
        evs.lock().unwrap().extend([
            RiotEvent::PartyLoaded {
                puuid: "self-1".into(),
                party: Some(sample_party()),
            },
            RiotEvent::PartyFailed {
                error: "Party unavailable (not found (404))".into(),
            },
        ]);
        s.drain_riot_events();
        assert!(s.party.is_none());
        assert!(s.party_error.is_none());
    }

    #[test]
    fn party_transitions_in_and_out_clear_stale_state_and_keep_active_errors() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.cmd_tx = Some(tx);
        let evs = Arc::new(Mutex::new(Vec::new()));
        s.events = Some(Arc::clone(&evs));

        // Start in client-only Menu.
        evs.lock().unwrap().extend([
            RiotEvent::ValorantSessionChanged { active: false },
            RiotEvent::PhaseChanged {
                phase: GamePhase::Menu,
                self_puuid: Some("self-1".into()),
                self_riot_id: Some("Nova#EUW".into()),
            },
        ]);
        s.drain_riot_events();
        while rx.try_recv().is_ok() {}

        // Transition IN: VALORANT launches -> automatically requests party.
        evs.lock()
            .unwrap()
            .push(RiotEvent::ValorantSessionChanged { active: true });
        s.drain_riot_events();
        assert!(s.party_available());
        assert!(s.party_loading);
        assert!(matches!(rx.try_recv(), Ok(RiotCommand::LoadParty)));

        // Real error in active VALORANT stays visible and allows Retry.
        evs.lock().unwrap().push(RiotEvent::PartyFailed {
            error: "Party unavailable (unexpected status 503)".into(),
        });
        s.drain_riot_events();
        assert!(!s.party_loading);
        assert_eq!(
            s.party_error.as_deref(),
            Some("Party unavailable (unexpected status 503)")
        );
        s.request_party();
        assert!(s.party_loading);
        assert!(s.party_error.is_none());
        assert!(matches!(rx.try_recv(), Ok(RiotCommand::LoadParty)));

        // Party loads successfully and user opens drawers/invites.
        evs.lock().unwrap().push(RiotEvent::PartyLoaded {
            puuid: "self-1".into(),
            party: Some(sample_party()),
        });
        s.drain_riot_events();
        assert!(s.party.is_some());
        s.party_manage_open = true;
        s.party_join_open = true;
        s.party_join_input = TextEdit::new("XYZ999");
        s.party_invited_puuids.insert("friend-1".into());

        // Transition OUT: VALORANT closes while Riot Client remains open.
        evs.lock()
            .unwrap()
            .push(RiotEvent::ValorantSessionChanged { active: false });
        s.drain_riot_events();
        assert!(!s.party_available());
        assert!(s.party.is_none());
        assert!(!s.party_loading);
        assert!(s.party_error.is_none());
        assert!(!s.party_manage_open);
        assert!(!s.party_join_open);
        assert!(s.party_join_input.text.is_empty());
        assert!(s.party_invited_puuids.is_empty());
        // Menu phase and identity remain intact for Shop / Rank access.
        assert_eq!(s.phase, GamePhase::Menu);
        assert_eq!(s.self_puuid.as_deref(), Some("self-1"));
    }

    #[test]
    fn menu_fixture_requires_an_active_session_to_show_party() {
        let mut s = AppState::default();
        scene_menu_party(&mut s);
        assert!(s.party_available());
        s.valorant_active = false;
        assert!(!s.party_available());
    }

    #[test]
    fn app_state_default_is_pure_and_starts_no_services() {
        let s = AppState::default();
        assert_eq!(s.settings, AppSettings::default());
        assert!(!s.services_started);
        assert!(s.cmd_tx.is_none());
        assert!(s.tray_handle.is_none());
    }
}

#[cfg(test)]
mod feature_settings_tests {
    use super::*;
    use crate::models::{
        BlockedPlayer, FriendEntry, FriendRequest, FriendRequestDirection, FriendStatus,
        PartyAccessibility, PartyMember, PartyState, ShopSnapshot, WalletBalances, WhisperMessage,
    };

    fn sample_friend() -> FriendEntry {
        FriendEntry {
            puuid: "f-1".into(),
            pid: "f-1@eu1.pvp.net".into(),
            game_name: "Ash".into(),
            tag_line: "AIR".into(),
            status: FriendStatus::InMenus,
            activity_detail: "In Lobby".into(),
            party_info: None,
        }
    }

    fn sample_request() -> FriendRequest {
        FriendRequest {
            pid: "req-1@eu1.pvp.net".into(),
            puuid: "req-1".into(),
            game_name: "Kestrel".into(),
            tag_line: "EUW".into(),
            direction: FriendRequestDirection::Incoming,
        }
    }

    fn sample_blocked() -> BlockedPlayer {
        BlockedPlayer {
            puuid: "b-1".into(),
            pid: "b-1@eu1.pvp.net".into(),
            game_name: "BlockedOne".into(),
            tag_line: "EUW".into(),
        }
    }

    fn sample_shop() -> ShopSnapshot {
        ShopSnapshot {
            wallet: WalletBalances {
                vp: 1_000,
                radianite: 50,
                kingdom_credits: 2_500,
            },
            daily_remaining_secs: 3_600,
            daily_offers: Vec::new(),
            featured_bundle: None,
            night_market_remaining_secs: None,
            night_market: Vec::new(),
        }
    }

    fn sample_party() -> PartyState {
        PartyState {
            party_id: "party-1".into(),
            accessibility: Some(PartyAccessibility::Closed),
            queue_id: "competitive".into(),
            max_size: Some(5),
            invite_code: Some("ORB123".into()),
            can_manage: true,
            members: vec![PartyMember {
                puuid: "self-1".into(),
                riot_id: Some("Nova#EUW".into()),
                is_self: true,
                is_leader: true,
                is_ready: Some(true),
                incognito: Some(false),
            }],
        }
    }

    #[test]
    fn apply_feature_settings_resets_disabled_features_and_preserves_unrelated_state() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.phase = GamePhase::Menu;
        s.valorant_active = true;
        s.self_puuid = Some("self-1".into());
        s.party = Some(sample_party());
        s.party_manage_open = true;
        s.party_invited_puuids.insert("f-1".into());
        s.all_players.push(PlayerRecord {
            puuid: "p-1".into(),
            game_name: "Finn".into(),
            tag_line: "ONE".into(),
            last_incognito: false,
            last_seen_at: 1_766_900_000,
            previous_aliases: Vec::new(),
            dodge: None,
        });

        // Populate friends, whispers, friend requests, blocklist, shop, and players UI state.
        let friend = sample_friend();
        s.friends = vec![friend.clone()];
        s.friends_status = FriendsStatus::Loaded;
        s.friends_search_edit = TextEdit::new("ash");
        s.friends_offline_open = true;
        s.open_whisper(&friend);
        s.whisper_drafts
            .insert("f-2".into(), TextEdit::new("draft"));
        s.open_whisper_inspector();
        assert!(s.inspector.is_some());
        s.friend_requests = vec![sample_request()];
        s.friend_requests_open = true;
        s.friend_requests_status = FriendsStatus::Loaded;
        s.friend_request_input = TextEdit::new("Kestrel#EUW");
        s.friend_request_error = Some("err".into());
        s.friend_request_pending_pids.insert("req-1".into());
        s.friend_request_sending = true;

        s.blocked_players = vec![sample_blocked()];
        s.blocklist_status = FriendsStatus::Loaded;
        s.block_input = TextEdit::new("Bad#EUW");
        s.block_pending = true;
        s.block_search = TextEdit::new("bad");

        s.shop = Some(sample_shop());
        s.shop_status = ShopStatus::Fresh;

        s.players_renamed_only = true;
        s.search_edit = TextEdit::new("finn");

        // Disabling Friends resets friends/whisper/request state and redirects Route::Friends,
        // while keeping independent party, blocklist, shop, and all_players intact.
        s.route = Route::Friends;
        s.settings.friends_enabled = false;
        s.apply_feature_settings();

        assert_eq!(s.route, Route::LiveMatch);
        assert!(s.friends.is_empty());
        assert_eq!(s.friends_status, FriendsStatus::Idle);
        assert!(s.friends_search_edit.text.is_empty());
        assert!(!s.friends_offline_open);
        assert!(s.active_whisper.is_none());
        assert!(s.whisper_drafts.is_empty());
        assert!(!s.whisper_inspector_return);
        assert!(s.friend_requests.is_empty());
        assert!(!s.friend_requests_open);
        assert_eq!(s.friend_requests_status, FriendsStatus::Idle);
        assert!(s.friend_request_input.text.is_empty());
        assert!(s.friend_request_error.is_none());
        assert!(s.friend_request_pending_pids.is_empty());
        assert!(!s.friend_request_sending);

        assert!(s.party.is_some());
        assert!(s.party_manage_open);
        assert!(s.party_invited_puuids.contains("f-1"));
        assert_eq!(s.blocked_players.len(), 1);
        assert!(s.shop.is_some());
        assert!(s.inspector.is_none());
        assert_eq!(s.all_players.len(), 1);
        assert_eq!(s.search_edit.text, "finn");

        // Disabling Blocklist clears blocklist state and redirects Route::Blocklist.
        s.route = Route::Blocklist;
        s.settings.blocklist_enabled = false;
        s.apply_feature_settings();

        assert_eq!(s.route, Route::LiveMatch);
        assert!(s.blocked_players.is_empty());
        assert_eq!(s.blocklist_status, FriendsStatus::Idle);
        assert!(s.block_input.text.is_empty());
        assert!(!s.block_pending);
        assert!(s.block_search.text.is_empty());
        assert!(s.shop.is_some());
        assert!(s.party.is_some());

        // Disabling Shop clears shop state and redirects Route::Shop.
        s.route = Route::Shop;
        s.settings.shop_enabled = false;
        s.apply_feature_settings();

        assert_eq!(s.route, Route::LiveMatch);
        assert!(s.shop.is_none());
        assert_eq!(s.shop_status, ShopStatus::Idle);
        assert!(s.party.is_some());

        // Disabling Players while viewing Dodge List preserves shared search_edit and Dodge List route.
        s.route = Route::DodgeList;
        s.open_inspector("p-1".into());
        s.settings.players_enabled = false;
        s.apply_feature_settings();

        assert_eq!(s.route, Route::DodgeList);
        assert!(s.inspector.is_some());
        assert!(!s.players_renamed_only);
        assert_eq!(s.search_edit.text, "finn");
        assert_eq!(s.all_players.len(), 1);

        // Disabling Players while on Route::PlayersHistory clears search_edit and redirects.
        s.route = Route::PlayersHistory;
        s.apply_feature_settings();

        assert_eq!(s.route, Route::LiveMatch);
        assert!(s.search_edit.text.is_empty());
        assert_eq!(s.all_players.len(), 1);
    }

    #[test]
    fn disabled_features_guard_actions_and_ignore_drain_events_while_preserving_party() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.cmd_tx = Some(tx);
        let evs = Arc::new(Mutex::new(Vec::new()));
        s.events = Some(Arc::clone(&evs));
        s.phase = GamePhase::Menu;
        s.valorant_active = true;
        s.self_puuid = Some("self-1".into());
        s.settings.friends_enabled = false;
        s.settings.blocklist_enabled = false;
        s.settings.shop_enabled = false;

        let friend = sample_friend();
        let req = sample_request();
        s.friend_request_input = TextEdit::new("Kestrel#EUW");
        s.block_input = TextEdit::new("Bad#EUW");

        s.request_friends();
        s.request_friend_requests();
        s.submit_friend_request();
        s.accept_friend_request(&req);
        s.delete_friend_request(&req.pid);
        s.open_whisper(&friend);
        s.send_active_whisper();
        s.open_whisper_inspector();
        s.request_blocklist();
        s.submit_block_player();
        s.unblock_player("b-1".into(), "b-1@eu1.pvp.net".into());
        s.request_shop(true);

        assert!(rx.try_recv().is_err());
        assert_eq!(s.friends_status, FriendsStatus::Idle);
        assert_eq!(s.friend_requests_status, FriendsStatus::Idle);
        assert!(!s.friend_request_sending);
        assert!(s.friend_request_pending_pids.is_empty());
        assert!(s.active_whisper.is_none());
        assert_eq!(s.blocklist_status, FriendsStatus::Idle);
        assert!(!s.block_pending);
        assert_eq!(s.shop_status, ShopStatus::Idle);

        // Disabled feature events are ignored in drain, while independent party events still apply.
        evs.lock().unwrap().extend([
            RiotEvent::FriendsLoaded(vec![friend]),
            RiotEvent::FriendsFailed,
            RiotEvent::WhisperLoaded {
                cid: "f-1@eu1.pvp.net".into(),
                messages: Vec::new(),
            },
            RiotEvent::WhisperMessageReceived(WhisperMessage {
                id: "m-1".into(),
                cid: "f-1@eu1.pvp.net".into(),
                sender_puuid: "f-1".into(),
                sender_name: "Ash#AIR".into(),
                body: "hello".into(),
                time_ms: 1,
                is_self: false,
            }),
            RiotEvent::WhisperSendFailed {
                cid: "f-1@eu1.pvp.net".into(),
                body: "hi".into(),
                error: "err".into(),
            },
            RiotEvent::FriendRequestsLoaded(vec![req]),
            RiotEvent::FriendRequestsFailed {
                status_code: Some(503),
            },
            RiotEvent::FriendRequestMutationDone {
                pid: None,
                ok: true,
                accepted: false,
                error: None,
            },
            RiotEvent::BlocklistLoaded(vec![sample_blocked()]),
            RiotEvent::BlocklistFailed,
            RiotEvent::BlockPlayerFinished {
                game_name: "Bad".into(),
                tag_line: "EUW".into(),
                result: Ok(()),
            },
            RiotEvent::ShopLoaded(sample_shop()),
            RiotEvent::ShopLimited,
            RiotEvent::ShopFailed,
            RiotEvent::PartyLoaded {
                puuid: "self-1".into(),
                party: Some(sample_party()),
            },
        ]);
        assert!(s.drain_riot_events());

        assert!(s.friends.is_empty());
        assert_eq!(s.friends_status, FriendsStatus::Idle);
        assert!(s.friend_requests.is_empty());
        assert_eq!(s.friend_requests_status, FriendsStatus::Idle);
        assert!(s.active_whisper.is_none());
        assert!(s.blocked_players.is_empty());
        assert_eq!(s.blocklist_status, FriendsStatus::Idle);
        assert!(s.shop.is_none());
        assert_eq!(s.shop_status, ShopStatus::Idle);
        assert!(s.toast_message.is_none());

        assert!(s.party.is_some());
        s.request_party();
        assert!(matches!(rx.try_recv(), Ok(RiotCommand::LoadParty)));
    }

    #[test]
    fn config_reloaded_applies_feature_settings() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        let evs = Arc::new(Mutex::new(Vec::new()));
        s.events = Some(Arc::clone(&evs));
        s.is_fixture_scene = true;
        s.route = Route::Shop;
        s.shop = Some(sample_shop());
        s.shop_status = ShopStatus::Fresh;
        s.friends = vec![sample_friend()];
        s.friends_status = FriendsStatus::Loaded;

        let mut next = s.settings.clone();
        next.shop_enabled = false;
        next.friends_enabled = false;
        evs.lock().unwrap().push(RiotEvent::ConfigReloaded(next));

        assert!(s.drain_riot_events());
        assert_eq!(s.route, Route::LiveMatch);
        assert!(s.shop.is_none());
        assert_eq!(s.shop_status, ShopStatus::Idle);
        assert!(s.friends.is_empty());
        assert_eq!(s.friends_status, FriendsStatus::Idle);
    }

    fn sample_recorded_player(
        puuid: &str,
        riot_id: Option<&str>,
        incognito: Option<bool>,
    ) -> RecordedMatchPlayer {
        RecordedMatchPlayer {
            puuid: puuid.into(),
            riot_id: riot_id.map(str::to_owned),
            incognito,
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
        }
    }

    #[test]
    fn postgame_retry_runs_with_streamer_mode_and_is_bounded() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.settings.streamer_mode = true;
        s.phase = GamePhase::InGame;
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.cmd_tx = Some(tx);
        let evs = Arc::new(Mutex::new(Vec::new()));
        s.events = Some(Arc::clone(&evs));
        s.recorded_matches = vec![RecordedMatch {
            match_id: "m-1".into(),
            self_puuid: "p-self".into(),
            players: vec![
                sample_recorded_player("p-missing-1", None, Some(true)),
                sample_recorded_player("p-known", Some("Known#EUW"), Some(false)),
            ],
            ..Default::default()
        }];

        // Transition InGame -> PostGame must trigger retry even with Streamer Mode enabled.
        evs.lock().unwrap().push(RiotEvent::PhaseChanged {
            phase: GamePhase::PostGame,
            self_puuid: Some("p-self".into()),
            self_riot_id: None,
        });
        assert!(s.drain_riot_events());
        let mut resolve_batches = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            if let RiotCommand::ResolveNames(ids) = cmd {
                resolve_batches.push(ids);
            }
        }
        assert_eq!(resolve_batches, vec![vec!["p-missing-1".to_string()]]);

        // Transition PostGame -> Menu gets at most 1 more retry (total 2), then stops.
        evs.lock().unwrap().push(RiotEvent::PhaseChanged {
            phase: GamePhase::Menu,
            self_puuid: Some("p-self".into()),
            self_riot_id: None,
        });
        assert!(s.drain_riot_events());
        resolve_batches.clear();
        while let Ok(cmd) = rx.try_recv() {
            if let RiotCommand::ResolveNames(ids) = cmd {
                resolve_batches.push(ids);
            }
        }
        assert_eq!(resolve_batches, vec![vec!["p-missing-1".to_string()]]);

        // Further Menu transitions must NOT loop on still-blank PUUIDs.
        s.phase = GamePhase::PostGame;
        evs.lock().unwrap().push(RiotEvent::PhaseChanged {
            phase: GamePhase::Menu,
            self_puuid: Some("p-self".into()),
            self_riot_id: None,
        });
        assert!(s.drain_riot_events());
        resolve_batches.clear();
        while let Ok(cmd) = rx.try_recv() {
            if let RiotCommand::ResolveNames(ids) = cmd {
                resolve_batches.push(ids);
            }
        }
        assert!(resolve_batches.is_empty());
    }

    #[test]
    fn names_resolved_refreshes_ui_and_recorded_matches_across_streamer_toggles() {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.settings.streamer_mode = true;
        s.phase = GamePhase::PostGame;
        let evs = Arc::new(Mutex::new(Vec::new()));
        s.events = Some(Arc::clone(&evs));
        s.recorded_matches = vec![RecordedMatch {
            match_id: "m-2".into(),
            self_puuid: "p-self".into(),
            players: vec![sample_recorded_player("p-incog", None, Some(true))],
            ..Default::default()
        }];
        s.name_retry_attempts.insert("p-incog".into(), 1);

        evs.lock()
            .unwrap()
            .push(RiotEvent::NamesResolved(vec![PlayerRecord {
                puuid: "p-incog".into(),
                game_name: "Shadow".into(),
                tag_line: "EUW".into(),
                last_incognito: true,
                last_seen_at: 200,
                dodge: None,
                previous_aliases: Vec::new(),
            }]));
        assert!(s.drain_riot_events());

        assert_eq!(
            s.recorded_matches[0].players[0].riot_id.as_deref(),
            Some("Shadow#EUW")
        );
        assert_eq!(
            s.player_name("p-incog", None).as_deref(),
            Some("Shadow#EUW")
        );
        assert!(!s.name_retry_attempts.contains_key("p-incog"));

        // Toggling streamer_mode off/on never loses the resolved name.
        s.settings.streamer_mode = false;
        assert_eq!(
            s.recorded_matches[0].players[0].riot_id.as_deref(),
            Some("Shadow#EUW")
        );
        s.settings.streamer_mode = true;
        assert_eq!(
            s.recorded_matches[0].players[0].riot_id.as_deref(),
            Some("Shadow#EUW")
        );
    }

    #[test]
    fn entering_lobby_phases_from_waiting_requests_party_and_penalties() {
        let targets = [
            GamePhase::Menu,
            GamePhase::InQueue {
                queue_id: "competitive".into(),
                party_size: Some((1, 5)),
            },
            GamePhase::PostGame,
        ];
        let sources = [
            GamePhase::WaitingForRiot,
            GamePhase::WaitingForValorant { local_alias: None },
        ];
        for source in sources {
            for target in &targets {
                let mut s = AppState::from_settings(AppSettings::default(), String::new());
                s.phase = source.clone();
                s.valorant_active = true;
                let (tx, mut rx) = mpsc::unbounded_channel();
                s.cmd_tx = Some(tx);
                let evs = Arc::new(Mutex::new(Vec::new()));
                s.events = Some(Arc::clone(&evs));

                evs.lock().unwrap().push(RiotEvent::PhaseChanged {
                    phase: target.clone(),
                    self_puuid: Some("self-1".into()),
                    self_riot_id: Some("Nova#EUW".into()),
                });
                assert!(s.drain_riot_events());

                let mut saw_party = false;
                let mut saw_penalties = false;
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        RiotCommand::LoadParty => saw_party = true,
                        RiotCommand::LoadPenalties => saw_penalties = true,
                        _ => {}
                    }
                }
                assert!(
                    saw_party,
                    "expected LoadParty for {source:?} -> {target:?}"
                );
                assert!(
                    saw_penalties,
                    "expected LoadPenalties for {source:?} -> {target:?}"
                );
            }
        }
    }
}
