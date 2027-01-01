pub mod accounts;
pub mod blocklist;
pub mod chat;
pub mod directories;
mod external_links;
pub mod friends;
pub mod inspector;
pub mod live_match;
mod live_preview;
pub mod match_history;
pub mod settings;
pub mod shop;
pub mod state;
mod sync;
pub mod theme;

use rune::{
    Anim, Color, Cx, El, Icon, ImageCache, Key, KeyEvent, Tx, Waker, WindowBackdrop, col, el, icon,
    row, text,
};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{GamePhase, MatchOutcome, WindowMaterial};
use crate::ui::accounts::view_accounts;
use crate::ui::blocklist::view_blocklist;
use crate::ui::chat::view_chat_archive;
use crate::ui::directories::{view_dodge_list, view_players_history};
use crate::ui::friends::{view_friends, view_whisper_panel};
use crate::ui::inspector::view_inspector;
use crate::ui::live_match::view_live_match;
use crate::ui::match_history::{
    format_detail_time, outcome_accent_color, selected_recorded_match, view_match_history,
};
use crate::ui::settings::view_settings;
use crate::ui::shop::view_shop;
use crate::ui::state::{AppState, Route, SettingsCategory};
use crate::ui::theme::{
    DensityMetrics, ICON_ACCOUNTS, ICON_BLOCK, ICON_FLAG, ICON_FRIENDS, ICON_HISTORY, ICON_LIVE,
    ICON_SHOP, ICON_USERS, app_kit, tabular_style, ui_medium_style, ui_style,
};

/// Sample only frames Rune already decided to draw. No polling timer or extra redraws.
#[cfg(feature = "perf-monitor")]
pub fn monitor_frames(app: rune::App<AppState>) -> rune::App<AppState> {
    use rune_perf_monitor::{MonitorConfig, WindowMonitor};
    use std::time::Duration;

    if !crate::runtime::is_dev() {
        return app;
    }
    let config = MonitorConfig {
        export_capacity: 0,
        ..Default::default()
    };
    let mut monitor = WindowMonitor::new(config).expect("valid monitor configuration");
    monitor.set_visible(true);
    let mut last_report = None;
    app.on_frame_observation_when(monitor.gate(), move |event| {
        let encoded = matches!(event, rune::FrameObservation::Encoded(_));
        monitor.observe(event);
        if encoded
            && let Some(frame) = monitor.latest_frame()
            && let Some(work) = frame.work
            && last_report
                .is_none_or(|last| frame.at.duration_since(last) >= Duration::from_secs(1))
        {
            last_report = Some(frame.at);
            eprintln!(
                "[Orb Dev] frame {} | work {work:.2?} | input p95 {:?}",
                frame.seq,
                monitor.input_to_frame_p95()
            );
        }
    })
}

pub fn setup(s: &mut AppState, waker: Waker) {
    s.waker = Some(waker.clone());
    // Headless fixture scenes hydrate icons synchronously so `--snap` captures real PNGs.
    // Normal windowed launches defer SQLite, icon decoding, notification registration, and the
    // background Riot runtime until `App::on_ready` (after Frame 1 is on screen).
    if s.is_fixture_scene {
        s.image_cache = Some(ImageCache::new(waker));
        s.hydrate_icon_images(true);
    }
}

pub fn poll(s: &mut AppState, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    // Apply window transparency + backdrop ONLY when preference actually changes (idle windows draw nothing).
    let wants_transparent = s.settings.window_material == WindowMaterial::Mica;
    if s.applied_backdrop != Some(s.settings.window_material)
        || s.applied_transparent != wants_transparent
    {
        let backdrop = match s.settings.window_material {
            WindowMaterial::SolidDark => WindowBackdrop::None,
            WindowMaterial::Mica => WindowBackdrop::Mica,
        };
        tx.set_window_transparent(wants_transparent);
        tx.set_window_backdrop(backdrop);
        s.applied_backdrop = Some(s.settings.window_material);
        s.applied_transparent = wants_transparent;
        changed = true;
    }
    if s.drain_riot_events() {
        changed = true;
    }
    changed |= s.copy_feedback.poll(now);
    // Schedule next penalty countdown tick only while penalties are visible and non-indefinite.
    if !s.account_penalties.is_empty()
        && !s.penalties_unverified
        && matches!(s.route, Route::LiveMatch | Route::Accounts)
    {
        let now_ts = chrono::Utc::now().timestamp();
        let next_delay = s
            .account_penalties
            .iter()
            .filter(|p| !p.is_indefinite)
            .filter_map(|p| p.expires_at)
            .map(|exp| {
                let rem = exp - now_ts;
                if rem <= 0 {
                    0.0
                } else if rem < 3600 {
                    1.0
                } else {
                    60.0
                }
            })
            .fold(f64::INFINITY, f64::min);
        if next_delay == 0.0 && !s.is_fixture_scene {
            s.request_penalties();
        } else if next_delay.is_finite() {
            tx.wake_at(now + next_delay);
        }
    }
    changed |= s.poll_sync(now, tx);
    // Auto-dismiss transient non-undo toasts after 4 seconds without polling continuously.
    if s.toast_message.is_some() && s.undo_dodge.is_none() {
        match s.toast_shown_at {
            None => {
                s.toast_shown_at = Some(now);
                tx.wake_at(now + 4.0);
            }
            Some(started) if now - started >= 4.0 => {
                s.toast_message = None;
                s.toast_shown_at = None;
                changed = true;
            }
            Some(started) => {
                tx.wake_at(started + 4.0);
            }
        }
    } else if s.toast_message.is_none() {
        s.toast_shown_at = None;
    }
    changed
}

fn matches_shortcut(ev: &KeyEvent, c: char) -> bool {
    if ev.is_command(c) {
        return true;
    }
    if ev.mods.ctrl
        && let Key::Text(ref ch) = ev.key
    {
        return ch.len() == 1 && ch.eq_ignore_ascii_case(&c.to_string());
    }
    false
}

fn handle_escape(s: &mut AppState) -> bool {
    if s.cancel_roster_block() {
        return true;
    }
    if s.history_popover.is_some() {
        s.history_popover = None;
        s.history_popover_search = rune::TextEdit::default();
        return true;
    }
    if s.batch_open_menu.is_some() {
        s.batch_open_menu = None;
        return true;
    }
    if s.tool_editor.is_some() {
        s.tool_editor = None;
        return true;
    }
    if let Some(ins) = &mut s.inspector
        && ins.open_in_open
    {
        ins.open_in_open = false;
        return true;
    }
    if s.route == Route::Friends && s.whisper_inspector_return && s.inspector.is_some() {
        s.back_to_whisper();
        return true;
    }
    if s.route == Route::Friends && s.friend_requests_open {
        s.friend_requests_open = false;
        return true;
    }
    if s.route == Route::Friends && s.active_whisper.is_some() {
        s.active_whisper = None;
        return true;
    }
    if s.inspector.is_some() {
        s.close_inspector();
        return true;
    }
    if s.route == Route::MatchHistory && s.selected_recorded_match.is_some() {
        s.batch_open_menu = None;
        s.selected_recorded_match = None;
        return true;
    }
    if s.route == Route::MatchHistory
        && s.insights_drill_return.is_some()
        && !s.history_insights_tab
        && let Some((prev_rules, prev_text)) = s.insights_drill_return.take()
    {
        s.history_rules = prev_rules;
        s.history_search_edit = rune::TextEdit::new(prev_text);
        s.history_insights_tab = true;
        s.trigger_history_query();
        return true;
    }
    if s.route == Route::LiveMatch && s.party_join_open {
        s.party_join_open = false;
        s.party_join_confirm_leave = false;
        return true;
    }
    if s.route == Route::LiveMatch && s.party_manage_open {
        s.party_manage_open = false;
        return true;
    }
    false
}

fn handle_ctrl_f(s: &mut AppState, tx: &mut Tx) -> bool {
    if s.route == Route::MatchHistory && s.history_popover.is_some() {
        tx.focus_in_and_reveal("search-history-picker", "input", true);
        tx.scroll_into_view("search-history-picker");
        return true;
    }
    let key = match s.route {
        Route::MatchHistory => {
            if s.selected_recorded_match.is_some() {
                s.batch_open_menu = None;
                s.selected_recorded_match = None;
                s.close_inspector();
            }
            "search-history"
        }
        Route::Friends => {
            if matches!(s.phase, GamePhase::WaitingForRiot) {
                return false;
            }
            if s.friend_requests_open {
                s.friend_requests_open = false;
            }
            "search-friends"
        }
        Route::PlayersHistory => "search-players",
        Route::DodgeList if s.settings.dodge_list_enabled => "search-dodge",
        Route::Blocklist => {
            if matches!(s.phase, GamePhase::WaitingForRiot) {
                return false;
            }
            "search-blocklist"
        }
        Route::Chat => "search-chat",
        _ => return false,
    };
    tx.focus_in_and_reveal(key, "input", true);
    tx.scroll_into_view(key);
    true
}

pub fn on_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key == Key::Function(5) {
        return s.retry_view();
    }
    if matches_shortcut(ev, 'f') && !ev.mods.alt && !ev.mods.shift {
        return handle_ctrl_f(s, tx);
    }
    if matches_shortcut(ev, '1') {
        navigate_to(s, Route::LiveMatch);
        return true;
    }
    if matches_shortcut(ev, '2') {
        navigate_to(s, Route::MatchHistory);
        return true;
    }
    if matches_shortcut(ev, '3') && s.settings.dodge_list_enabled {
        navigate_to(s, Route::DodgeList);
        return true;
    }
    if matches_shortcut(ev, '4') {
        navigate_to(s, Route::PlayersHistory);
        return true;
    }
    if matches_shortcut(ev, '5') {
        navigate_to(s, Route::Shop);
        return true;
    }
    if matches_shortcut(ev, '6') {
        navigate_to(s, Route::Friends);
        return true;
    }
    if matches_shortcut(ev, '7') {
        navigate_to(s, Route::Blocklist);
        return true;
    }
    if matches_shortcut(ev, '8') && s.settings.account_manager_enabled {
        navigate_to(s, Route::Accounts);
        return true;
    }
    if matches_shortcut(ev, ',') {
        navigate_to(s, Route::Settings);
        return true;
    }
    if ev.mods.alt
        && ev.key == Key::Left
        && s.route == Route::MatchHistory
        && s.selected_recorded_match.is_some()
    {
        s.batch_open_menu = None;
        s.selected_recorded_match = None;
        s.close_inspector();
        return true;
    }
    if ev.key == Key::Escape {
        return handle_escape(s);
    }
    false
}

pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let k = app_kit(s.settings.ui_font);
    let m = DensityMetrics::for_density(s.settings.ui_density);

    let shell_bg = if cx.window_backdrop().is_active() {
        Color::TRANSPARENT
    } else {
        k.c.bg_deep
    };

    let sidebar = view_sidebar(s, k, m);
    let mut link_menu = None;
    let panel_header = view_panel_header(s, k, &mut link_menu);

    let main_route = match s.route {
        Route::LiveMatch => view_live_match(s, k, m),
        Route::MatchHistory => view_match_history(s, k, m),
        Route::DodgeList if s.settings.dodge_list_enabled => view_dodge_list(s, k, m),
        Route::DodgeList => view_live_match(s, k, m),
        Route::PlayersHistory => view_players_history(s, k, m),
        Route::Shop => view_shop(s, k, m),
        Route::Friends => view_friends(s, k, m),
        Route::Blocklist => view_blocklist(s, k, m),
        Route::Chat if s.settings.chat_enabled => view_chat_archive(s, k, m),
        Route::Chat => view_live_match(s, k, m),
        Route::Accounts if s.settings.account_manager_enabled => view_accounts(s, k, m),
        Route::Accounts => view_live_match(s, k, m),
        Route::Settings => view_settings(s, k, m),
    };

    let mut panel_body = row()
        .key("orb-panel-body")
        .grow(1.0)
        .min_h(0.0)
        .child(main_route);
    if s.route == Route::Friends && !s.friend_requests_open {
        if s.whisper_inspector_return
            && let Some(ins) = &s.inspector
        {
            panel_body = panel_body
                .child(
                    el().key("orb-inspector-divider")
                        .w(0.5)
                        .fill(k.c.border_muted),
                )
                .child(view_inspector(s, ins, k, m));
        } else if let Some(w) = &s.active_whisper {
            panel_body = panel_body
                .child(
                    el().key("orb-whisper-divider")
                        .w(0.5)
                        .fill(k.c.border_muted),
                )
                .child(view_whisper_panel(w, k, m));
        }
    } else if s.route != Route::LiveMatch
        && s.route != Route::Friends
        && let Some(ins) = &s.inspector
    {
        panel_body = panel_body
            .child(
                el().key("orb-inspector-divider")
                    .w(0.5)
                    .fill(k.c.border_muted),
            )
            .child(view_inspector(s, ins, k, m));
    }

    // Hex Two-Tone Shell: raised rounded content panel over deep window canvas.
    let mut panel = col()
        .key("orb-panel")
        .grow(1.0)
        .min_h(0.0)
        .mt(8.0)
        .mr(8.0)
        .mb(8.0)
        .fill(k.c.bg_base)
        .radius(k.radius.xl)
        .border(0.5, k.c.border_muted)
        .clip_soft(0.0)
        .child(panel_header)
        .child(el().key("orb-panel-divider").h(0.5).fill(k.c.border_muted));

    if let Some(secs) = s.rate_limit_banner {
        panel = panel.child(
            row()
                .key("rate-limit-banner")
                .px(16.0)
                .py(6.0)
                .fill(k.c.warning.bg)
                .child(
                    text(format!("Riot is limiting requests · retrying in {secs}s"))
                        .font(ui_style(k, 12.0))
                        .color(k.c.warning.fg),
                ),
        );
    }

    if let Some(menu) = link_menu {
        panel = panel.child(
            row()
                .key("orb-link-menu")
                .justify_end()
                .px(16.0)
                .pt(10.0)
                .child(menu.w(260.0)),
        );
    }
    if s.batch_open_menu.is_some() {
        panel_body = panel_body.on_press(|s: &mut AppState| {
            s.batch_open_menu = None;
        });
    }
    panel = panel.child(panel_body);

    let mut overlays = Vec::new();

    match_history::build_history_filter_overlay(s, k, &mut overlays);
    if let Some(msg) = &s.toast_message {
        let mut actions = row().key("toast-actions").gap(6.0).center_y();
        if s.undo_dodge.is_some() {
            actions = actions.child(
                Button::new("Undo")
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut AppState| {
                        s.undo_last_dodge_removal();
                        s.toast_shown_at = None;
                    })
                    .build(k)
                    .key("toast-undo"),
            );
        }
        actions = actions.child(
            IconButton::new(&oc_icons::CLOSE)
                .label("Dismiss")
                .variant(IconButtonVariant::GhostMuted)
                .on_press(|s: &mut AppState| {
                    s.toast_message = None;
                    s.toast_shown_at = None;
                    s.undo_dodge = None;
                })
                .build(k)
                .key("toast-dismiss"),
        );

        let toast_pill = row()
            .key("toast-bar")
            .pin(None, None, Some(20.0), Some(20.0))
            .max_w(560.0)
            .px(14.0)
            .py(8.0)
            .gap(12.0)
            .center_y()
            .fill(k.c.layer_02)
            .border(0.5, k.c.border_base)
            .radius(k.radius.lg)
            .child(
                text(msg)
                    .min_w(0.0)
                    .shrink()
                    .wrap()
                    .font(ui_style(k, 12.5))
                    .color(k.c.text_base),
            )
            .child(actions);
        overlays.push(toast_pill);
    }

    let window = row()
        .key("orb-window")
        .fill(shell_bg)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        .on_key_preview(|s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| {
            // Intercept Escape and Ctrl/Cmd navigation chords before focused text inputs consume them.
            if ev.key == Key::Function(5)
                || ev.key == Key::Escape
                || ev.mods.ctrl
                || ev.mods.cmd
                || (ev.mods.alt && ev.key == Key::Left)
            {
                return on_key(s, ev, tx);
            }
            false
        })
        .child(sidebar)
        .child(panel);

    rune_kit::root(window, overlays)
}

/// Minimal, calm Hex-style panel header — supports native icon-only chevron drill-in on Match History.
fn view_panel_header(s: &AppState, k: &Kit, link_menu: &mut Option<El>) -> El {
    if s.route == Route::MatchHistory
        && let Some(rec) = selected_recorded_match(s)
    {
        let map_name = s
            .resolve_map_name(&rec.map_id)
            .unwrap_or_else(|| "Unknown Map".to_string());
        let q_label = match_history::queue_label(s, rec);
        let time_str = format_detail_time(rec.started_at);
        let meta = if q_label.is_empty() {
            format!("·  {time_str}")
        } else {
            format!("·  {q_label}  ·  {time_str}")
        };

        let left = row()
            .key("header-left-detail")
            .gap(10.0)
            .center_y()
            .min_w(0.0)
            .shrink()
            .child(
                Button::new("Match History")
                    .icon(&oc_icons::ARROW_LEFT)
                    .variant(ButtonVariant::Ghost)
                    .help("Back to Match History (Esc)")
                    .on_press(|s: &mut AppState| {
                        s.batch_open_menu = None;
                        s.selected_recorded_match = None;
                        s.close_inspector();
                    })
                    .build(k)
                    .key("back-to-match-history"),
            )
            .child(
                el().key("header-detail-sep")
                    .w(1.0)
                    .h(14.0)
                    .fill(k.c.border_base),
            )
            .child(
                text(map_name)
                    .key("header-detail-map")
                    .font(ui_medium_style(k, 15.0))
                    .color(k.c.text_base),
            )
            .child(
                text(meta)
                    .key("header-detail-meta")
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_muted),
            );

        let mut right = row().key("header-right-detail").gap(10.0).center_y();
        if rec.finalized && rec.outcome != MatchOutcome::Unknown {
            let outcome_word = match rec.outcome {
                MatchOutcome::Win => "Win",
                MatchOutcome::Loss => "Loss",
                MatchOutcome::Draw => "Draw",
                MatchOutcome::Remake => "Remake",
                MatchOutcome::Unknown => "",
            };
            right = right.child(
                text(outcome_word)
                    .key("header-detail-outcome")
                    .font(ui_medium_style(k, 13.0))
                    .color(outcome_accent_color(rec.outcome, rec.finalized, k)),
            );
        }
        if !rec.is_ffa
            && let (Some(a), Some(e)) = (rec.ally_rounds, rec.enemy_rounds)
        {
            right = right.child(
                text(format!("{a}–{e}"))
                    .key("header-detail-score")
                    .font(tabular_style(k, 14.0))
                    .color(k.c.text_base),
            );
        }
        if rec.finalized
            && !rec.is_ffa
            && rec.queue_id.eq_ignore_ascii_case("competitive")
            && matches!(
                rec.outcome,
                MatchOutcome::Win | MatchOutcome::Loss | MatchOutcome::Draw
            )
            && let Some(rr) = rec.self_rr_delta
        {
            let (rr_txt, rr_col) = theme::format_rr_delta(rr, k);
            right = right.child(
                text(rr_txt)
                    .key("header-detail-rr")
                    .font(tabular_style(k, 13.0))
                    .color(rr_col),
            );
        }

        if rec.finalized {
            right = right.child(
                external_links::picker(s, k, link_menu, external_links::Target::Match(rec))
                    .key("header-detail-links"),
            );
        }

        return row()
            .key("orb-header")
            .h(46.0)
            .px(16.0)
            .justify_between()
            .center_y()
            .child(left)
            .child(right);
    }

    let route_title = match s.route {
        Route::LiveMatch => "Live Match",
        Route::MatchHistory => "Match History",
        Route::DodgeList => "Dodge List",
        Route::PlayersHistory => "Players",
        Route::Shop => "Shop",
        Route::Friends => "Friends",
        Route::Blocklist => "Blocklist",
        Route::Chat => "Chat Archive",
        Route::Accounts => "Accounts",
        Route::Settings => "Settings",
    };

    // Show quiet muted phase context only when actively in Queue / Agent Select / In-Game.
    let quiet_context = match &s.phase {
        GamePhase::InQueue { queue_id, .. } => {
            let q = s.catalog.queue_display_name(queue_id, "", false);
            if q.is_empty() {
                Some("In Queue".to_string())
            } else {
                Some(format!("In Queue · {q}"))
            }
        }
        GamePhase::PreGame => Some("Agent Select".to_string()),
        GamePhase::InGame => Some("In-Game".to_string()),
        GamePhase::PostGame => Some("Post-Game".to_string()),
        _ => None,
    };

    let mut left = row().key("header-left-route").gap(10.0).center_y().child(
        text(route_title)
            .key("header-route-title")
            .font(ui_medium_style(k, 15.0))
            .color(k.c.text_base),
    );
    if let Some(ctx) = quiet_context {
        left = left.child(
            text(format!("·  {ctx}"))
                .key("header-route-context")
                .font(ui_style(k, 12.5))
                .color(k.c.text_muted),
        );
    }

    let mut right = row().key("header-right-route").gap(8.0).center_y();
    if let crate::updater::UpdateState::ReadyToRestart { version } = &s.update_state {
        right = right.child(
            Button::new(format!("Update v{version} ready"))
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut AppState| {
                    navigate_to(s, Route::Settings);
                    s.settings_category = SettingsCategory::AboutUpdates;
                })
                .build(k)
                .key("header-update-btn"),
        );
    }
    if s.settings.streamer_mode {
        right = right.child(
            row()
                .key("header-streamer-pill")
                .px(8.0)
                .py(4.0)
                .gap(5.0)
                .radius(k.radius.md)
                .center_y()
                .hover(k.c.hover)
                .help("Streamer Mode hides incognito players · Click to configure")
                .on_press(|s: &mut AppState| {
                    navigate_to(s, Route::Settings);
                    s.settings_category = SettingsCategory::AppearancePrivacy;
                })
                .child(icon(&oc_icons::OUTLINE_EYE_SLASH, 13.0).color(k.c.text_faint))
                .child(
                    text("Streamer Mode")
                        .font(ui_style(k, 11.5))
                        .color(k.c.text_muted),
                ),
        );
    }

    row()
        .key("orb-header")
        .h(46.0)
        .px(16.0)
        .justify_between()
        .center_y()
        .child(left)
        .child(right)
}

fn view_sidebar(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let riot_offline = matches!(s.phase, GamePhase::WaitingForRiot);
    let val_offline = matches!(
        s.phase,
        GamePhase::WaitingForRiot | GamePhase::WaitingForValorant { .. }
    );

    let mut top = col()
        .gap(2.0)
        .child(
            row()
                .h(48.0)
                .gap(8.0)
                .px(10.0)
                .center_y()
                .child(icon(&theme::BRAND_MARK, 21.0).color(k.c.text_base))
                .child(
                    text(crate::runtime::app_display_name())
                        .font(ui_medium_style(k, 15.0))
                        .color(k.c.text_base),
                ),
        )
        .child(nav_item(
            "Live Match",
            &ICON_LIVE,
            s.route == Route::LiveMatch,
            Route::LiveMatch,
            val_offline.then_some("Requires VALORANT"),
            k,
            m,
        ))
        .child(nav_item(
            "Match History",
            &ICON_HISTORY,
            s.route == Route::MatchHistory,
            Route::MatchHistory,
            None,
            k,
            m,
        ));
    let requires_riot = riot_offline.then_some("Requires Riot Client");
    for (route, label, glyph, hint) in [
        (Route::DodgeList, "Dodge List", &ICON_FLAG, None),
        (Route::PlayersHistory, "Players", &ICON_USERS, None),
        (
            Route::Shop,
            "Shop",
            &ICON_SHOP,
            val_offline.then_some("Requires VALORANT"),
        ),
        (Route::Friends, "Friends", &ICON_FRIENDS, requires_riot),
        (Route::Chat, "Chat", &oc_icons::BUBBLE_5, None),
        (Route::Blocklist, "Blocklist", &ICON_BLOCK, requires_riot),
        (Route::Accounts, "Accounts", &ICON_ACCOUNTS, None),
    ] {
        if route_enabled(s, route) {
            top = top.child(nav_item(label, glyph, s.route == route, route, hint, k, m));
        }
    }

    col()
        .key("orb-sidebar")
        .w(188.0)
        .padding(8.0)
        .justify_between()
        .child(top)
        .child(nav_item(
            "Settings",
            &oc_icons::SETTINGS_GEAR,
            s.route == Route::Settings,
            Route::Settings,
            None,
            k,
            m,
        ))
}

fn route_enabled(s: &AppState, target: Route) -> bool {
    match target {
        Route::PlayersHistory => s.settings.players_enabled,
        Route::Friends => s.settings.friends_enabled,
        Route::Blocklist => s.settings.blocklist_enabled,
        Route::Chat => s.settings.chat_enabled,
        Route::Shop => s.settings.shop_enabled,
        Route::Accounts => s.settings.account_manager_enabled,
        Route::DodgeList => s.settings.dodge_list_enabled,
        Route::LiveMatch | Route::MatchHistory | Route::Settings => true,
    }
}

fn navigate_to(s: &mut AppState, target: Route) {
    if !route_enabled(s, target) {
        return;
    }
    s.history_popover = None;
    s.history_popover_search = rune::TextEdit::default();
    s.batch_open_menu = None;
    s.tool_editor = None;
    if s.route != target {
        s.cancel_roster_block();
        s.close_inspector();
    } else if target == Route::MatchHistory && s.selected_recorded_match.is_some() {
        // Clicking Match History while viewing a match returns to the list.
        s.selected_recorded_match = None;
        s.close_inspector();
    }
    s.route = target;
    if s.is_fixture_scene {
        return;
    }
    match target {
        Route::MatchHistory => {
            s.hydrate_visible_icons();
            s.trigger_history_query();
        }
        Route::Shop => {
            s.request_shop(false);
            s.hydrate_visible_icons();
        }
        Route::Friends => {
            s.request_friends();
            s.request_friend_requests();
        }
        Route::Blocklist => {
            s.request_blocklist();
        }
        Route::Chat => {
            s.trigger_chat_query();
        }
        Route::Accounts => {
            s.valorant_running = crate::platform::is_valorant_running();
            s.hydrate_visible_icons();
        }
        _ => {}
    }
}

fn nav_item(
    label: &str,
    glyph: &'static Icon,
    active: bool,
    target: Route,
    offline_hint: Option<&'static str>,
    k: &Kit,
    m: DensityMetrics,
) -> El {
    let is_offline = offline_hint.is_some();
    let fg = if active {
        k.c.text_base
    } else if is_offline {
        k.c.text_faint
    } else {
        k.c.text_muted
    };
    let leading = row()
        .gap(8.0)
        .center_y()
        .child(icon(glyph, 15.0).color(fg))
        .child(
            text(label)
                .font(if active {
                    ui_medium_style(k, 13.0)
                } else {
                    ui_style(k, 13.0)
                })
                .color(fg),
        );
    let mut item = row()
        .key(format!("nav-{label}"))
        .h(m.nav_h)
        .px(10.0)
        .radius(k.radius.lg)
        .justify_between()
        .center_y()
        .fill(if active {
            k.c.layer_03
        } else {
            Color::TRANSPARENT
        })
        .on_press(move |s: &mut AppState| navigate_to(s, target))
        .child(leading);
    if let Some(hint) = offline_hint {
        item = item.help(hint);
    }
    if !active {
        item = item.hover(k.c.hover);
    }
    item
}

#[test]
fn disabled_pages_cannot_be_opened_by_shortcuts() {
    let mut s = AppState::default();
    s.settings.players_enabled = false;
    s.settings.friends_enabled = false;
    s.settings.shop_enabled = false;
    s.settings.blocklist_enabled = false;
    for route in [
        Route::PlayersHistory,
        Route::Shop,
        Route::Friends,
        Route::Blocklist,
    ] {
        navigate_to(&mut s, route);
        assert_eq!(s.route, Route::LiveMatch);
    }
    s.settings.friends_enabled = true;
    navigate_to(&mut s, Route::Friends);
    assert_eq!(s.route, Route::Friends);
    navigate_to(&mut s, Route::Blocklist);
    assert_eq!(s.route, Route::Friends);
    navigate_to(&mut s, Route::MatchHistory);
    assert_eq!(s.route, Route::MatchHistory);
}

#[test]
fn config_reload_closes_disabled_pages_and_keeps_history_available() {
    use crate::riot::RiotEvent;
    for route in [
        Route::PlayersHistory,
        Route::Friends,
        Route::Blocklist,
        Route::Shop,
    ] {
        let mut s = AppState {
            is_fixture_scene: true,
            ..AppState::default()
        };
        navigate_to(&mut s, route);
        assert_eq!(s.route, route);
        let mut settings = s.settings.clone();
        settings.players_enabled = false;
        settings.friends_enabled = false;
        settings.shop_enabled = false;
        settings.blocklist_enabled = false;
        s.events = Some(std::sync::Arc::new(std::sync::Mutex::new(vec![
            RiotEvent::ConfigReloaded(settings),
        ])));
        assert!(s.drain_riot_events());
        assert!(route_enabled(&s, s.route));
        navigate_to(&mut s, Route::MatchHistory);
        assert_eq!(s.route, Route::MatchHistory);
    }
}
