pub mod accounts;
pub mod blocklist;
pub mod directories;
pub mod friends;
pub mod inspector;
pub mod live_match;
pub mod match_history;
pub mod settings;
pub mod shop;
pub mod state;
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
    if s.copy_config.poll(now, tx) {
        changed = true;
    }
    if s.copy_db.poll(now, tx) {
        changed = true;
    }
    if s.copy_manifest.poll(now, tx) {
        changed = true;
    }
    if let Some(ins) = &mut s.inspector
        && ins.copy_id.poll(now, tx)
    {
        changed = true;
    }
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

pub fn on_key(s: &mut AppState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    if ev.mods.ctrl
        && let Key::Text(ref ch) = ev.key
    {
        match ch.as_str() {
            "1" => {
                navigate_to(s, Route::LiveMatch);
                return true;
            }
            "2" if s.settings.dodge_list_enabled => {
                navigate_to(s, Route::DodgeList);
                return true;
            }
            "3" => {
                navigate_to(s, Route::PlayersHistory);
                return true;
            }
            "4" => {
                navigate_to(s, Route::Shop);
                return true;
            }
            "5" => {
                navigate_to(s, Route::Friends);
                return true;
            }
            "6" if s.settings.account_manager_enabled => {
                navigate_to(s, Route::Accounts);
                return true;
            }
            "," => {
                navigate_to(s, Route::Settings);
                return true;
            }
            _ => {}
        }
    }
    if ev.mods.alt && ev.key == Key::Left {
        if s.route == Route::MatchHistory && s.selected_recorded_match.is_some() {
            s.selected_recorded_match = None;
            s.close_inspector();
            return true;
        }
    }
    if ev.key == Key::Escape {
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
        if s.route == Route::Friends && s.active_whisper.is_some() {
            s.active_whisper = None;
            return true;
        }
        if let Some(ins) = &mut s.inspector {
            if ins.open_in_open {
                ins.open_in_open = false;
                return true;
            }
            s.close_inspector();
            return true;
        }
        if s.route == Route::MatchHistory && s.selected_recorded_match.is_some() {
            s.selected_recorded_match = None;
            return true;
        }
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

    let sidebar = view_sidebar(s, &k, m);
    let panel_header = view_panel_header(s, &k);

    let main_route = match s.route {
        Route::LiveMatch => view_live_match(s, &k, m),
        Route::MatchHistory => view_match_history(s, &k, m),
        Route::DodgeList if s.settings.dodge_list_enabled => view_dodge_list(s, &k, m),
        Route::DodgeList => view_live_match(s, &k, m),
        Route::PlayersHistory => view_players_history(s, &k, m),
        Route::Shop => view_shop(s, &k, m),
        Route::Friends => view_friends(s, &k, m),
        Route::Blocklist => view_blocklist(s, &k, m),
        Route::Accounts if s.settings.account_manager_enabled => view_accounts(s, &k, m),
        Route::Accounts => view_live_match(s, &k, m),
        Route::Settings => view_settings(s, &k, m),
    };

    let mut panel_body = row().grow(1.0).min_h(0.0).child(main_route);
    if s.route == Route::Friends
        && let Some(w) = &s.active_whisper
    {
        panel_body = panel_body
            .child(el().w(0.5).fill(k.c.border_muted))
            .child(view_whisper_panel(w, &k, m));
    } else if s.route != Route::LiveMatch
        && s.route != Route::Friends
        && let Some(ins) = &s.inspector
    {
        panel_body = panel_body
            .child(el().w(0.5).fill(k.c.border_muted))
            .child(view_inspector(s, ins, &k, m));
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
        .child(el().h(0.5).fill(k.c.border_muted));

    if let Some(secs) = s.rate_limit_banner {
        panel = panel.child(
            row()
                .key("rate-limit-banner")
                .px(16.0)
                .py(6.0)
                .fill(k.c.warning.bg)
                .child(
                    text(format!("Riot is limiting requests · retrying in {secs}s"))
                        .font(ui_style(&k, 12.0))
                        .color(k.c.warning.fg),
                ),
        );
    }

    panel = panel.child(panel_body);

    let mut overlays = Vec::new();
    match_history::build_history_filter_overlay(s, &k, &mut overlays);
    if s.route == Route::MatchHistory
        && let Some(rec) = selected_recorded_match(s)
        && s.batch_open_menu.as_deref() == Some(rec.match_id.as_str())
    {
        let mut menu = col().gap(2.0);
        for (name, url) in match_links(s, rec).skip(1) {
            menu = menu.child(
                Button::new(name)
                    .variant(ButtonVariant::Ghost)
                    .help(&url)
                    .on_press(move |s: &mut AppState| open_match_link(s, &url))
                    .build(&k),
            );
        }
        rune_kit::Popover::new("match-links")
            .anchor_key("match-link-trigger")
            .boundary("orb-panel")
            .placement(rune_kit::Placement::BottomEnd)
            .width(210.0)
            .open(true)
            .on_close(|s: &mut AppState| s.batch_open_menu = None)
            .child(menu)
            .build_overlay(&k, &mut overlays);
    }
    if let Some(msg) = &s.toast_message {
        let mut actions = row().gap(6.0).center_y();
        if s.undo_dodge.is_some() {
            actions = actions.child(
                Button::new("Undo")
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut AppState| {
                        s.undo_last_dodge_removal();
                        s.toast_shown_at = None;
                    })
                    .build(&k),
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
                .build(&k),
        );

        let toast_pill = row()
            .key("toast-bar")
            .px(14.0)
            .py(8.0)
            .gap(12.0)
            .center_y()
            .fill(k.c.layer_02)
            .border(0.5, k.c.border_base)
            .radius(k.radius.lg)
            .child(text(msg).font(ui_style(&k, 12.5)).color(k.c.text_base))
            .child(actions);

        overlays.push(
            col()
                .grow(1.0)
                .justify_end()
                .items_end()
                .padding(20.0)
                .child(toast_pill),
        );
    }

    let window = row()
        .key("orb-window")
        .fill(shell_bg)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        .child(sidebar)
        .child(panel);

    rune_kit::root(window, overlays)
}

fn match_links<'a>(
    s: &'a AppState,
    rec: &'a crate::models::RecordedMatch,
) -> impl Iterator<Item = (&'a str, String)> {
    s.settings.external_tools.iter().filter_map(move |tool| {
        let url = tool.match_url(&rec.match_id, &rec.self_puuid)?;
        Some((tool.name.as_str(), url))
    })
}

fn open_match_link(s: &mut AppState, url: &str) {
    s.batch_open_menu = None;
    if let Err(error) = crate::platform::open_external_url(url) {
        s.toast_message = Some(error);
    }
}

fn external_match_button(s: &AppState, k: &Kit, rec: &crate::models::RecordedMatch) -> El {
    let mut links = match_links(s, rec);
    let Some((name, url)) = links.next() else { return el() };
    let id = rec.match_id.clone();
    let open = s.batch_open_menu.as_deref() == Some(id.as_str());
    let button = theme::split_action_pill(
        k,
        format!("Match on {name}"),
        format!("Open match in {name}. External sites may show player names."),
        links.next().is_some(),
        move |s: &mut AppState| open_match_link(s, &url),
        move |s: &mut AppState| s.batch_open_menu = (!open).then(|| id.clone()),
    );
    rune_kit::Popover::new("match-links")
        .trigger(button.key("match-link-trigger"))
        .open(open)
        .build_trigger(k)
}

/// Minimal, calm Hex-style panel header — supports native icon-only chevron drill-in on Match History.
fn view_panel_header(s: &AppState, k: &Kit) -> El {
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
                        s.selected_recorded_match = None;
                        s.close_inspector();
                    })
                    .build(k)
                    .key("back-to-match-history"),
            )
            .child(el().w(1.0).h(14.0).fill(k.c.border_base))
            .child(
                text(map_name)
                    .font(ui_medium_style(k, 15.0))
                    .color(k.c.text_base),
            )
            .child(
                text(meta)
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_muted),
            );

        let mut right = row().gap(10.0).center_y();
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
                    .font(ui_medium_style(k, 13.0))
                    .color(outcome_accent_color(rec.outcome, rec.finalized, k)),
            );
        }
        if !rec.is_ffa
            && let (Some(a), Some(e)) = (rec.ally_rounds, rec.enemy_rounds)
        {
            right = right.child(
                text(format!("{a}–{e}"))
                    .font(tabular_style(k, 14.0))
                    .color(k.c.text_base),
            );
        }

        if rec.finalized {
            right = right.child(external_match_button(s, k, rec));
        }

        return row()
            .key("orb-header")
            .h(46.0)
            .px(12.0)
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

    let mut left = row().gap(10.0).center_y().child(
        text(route_title)
            .font(ui_medium_style(k, 15.0))
            .color(k.c.text_base),
    );
    if let Some(ctx) = quiet_context {
        left = left.child(
            text(format!("·  {ctx}"))
                .font(ui_style(k, 12.5))
                .color(k.c.text_muted),
        );
    }

    let mut right = row().gap(8.0).center_y();
    if let crate::updater::UpdateState::ReadyToRestart { version } = &s.update_state {
        right = right.child(
            Button::new(format!("Update v{version} ready"))
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut AppState| {
                    navigate_to(s, Route::Settings);
                    s.settings_category = SettingsCategory::AboutUpdates;
                })
                .build(k),
        );
    }
    if s.settings.streamer_mode {
        right = right.child(
            row()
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
            row().h(48.0)
                .gap(8.0)
                .px(10.0)
                .center_y()
                .child(icon(&theme::BRAND_MARK, 21.0).color(k.c.text_base))
                .child(text(crate::APP_NAME).font(ui_medium_style(k, 15.0)).color(k.c.text_base)),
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
    if s.settings.dodge_list_enabled {
        top = top.child(nav_item(
            "Dodge List",
            &ICON_FLAG,
            s.route == Route::DodgeList,
            Route::DodgeList,
            None,
            k,
            m,
        ));
    }
    top = top
        .child(nav_item(
            "Players",
            &ICON_USERS,
            s.route == Route::PlayersHistory,
            Route::PlayersHistory,
            None,
            k,
            m,
        ))
        .child(nav_item(
            "Shop",
            &ICON_SHOP,
            s.route == Route::Shop,
            Route::Shop,
            val_offline.then_some("Requires VALORANT"),
            k,
            m,
        ))
        .child(nav_item(
            "Friends",
            &ICON_FRIENDS,
            s.route == Route::Friends,
            Route::Friends,
            riot_offline.then_some("Requires Riot Client"),
            k,
            m,
        ))
        .child(nav_item(
            "Blocklist",
            &ICON_BLOCK,
            s.route == Route::Blocklist,
            Route::Blocklist,
            riot_offline.then_some("Requires Riot Client"),
            k,
            m,
        ));
    if s.settings.account_manager_enabled {
        top = top.child(nav_item(
            "Accounts",
            &ICON_ACCOUNTS,
            s.route == Route::Accounts,
            Route::Accounts,
            None,
            k,
            m,
        ));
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

fn navigate_to(s: &mut AppState, target: Route) {
    if target == Route::Accounts && !s.settings.account_manager_enabled { return; }
    if s.route != target {
        s.close_inspector();
        s.history_popover = None;
        s.batch_open_menu = None;
        s.tool_editor = None;
    }
    s.route = target;
    if s.is_fixture_scene {
        return;
    }
    match target {
        Route::MatchHistory => s.hydrate_visible_icons(),
        Route::Shop => {
            s.request_shop(false);
            s.hydrate_visible_icons();
        }
        Route::Friends => {
            s.request_friends();
        }
        Route::Blocklist => {
            s.request_blocklist();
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
    if is_offline && !active {
        item = item.child(el().w(6.0).h(6.0).radius(3.0).border(1.0, k.c.text_faint));
    }
    if let Some(hint) = offline_hint {
        item = item.help(hint);
    }
    if !active {
        item = item.hover(k.c.hover);
    }
    item
}
