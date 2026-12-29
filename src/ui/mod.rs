pub mod accounts;
pub mod directories;
pub mod friends;
pub mod inspector;
pub mod live_match;
pub mod settings;
pub mod shop;
pub mod state;
pub mod theme;

use std::sync::Arc;

use rune::{
    Anim, Color, Cx, El, Icon, ImageCache, Key, KeyEvent, Tx, Waker, WindowBackdrop, col, el, icon,
    row, text,
};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{GamePhase, WindowMaterial};
use crate::riot::{RiotCommand, spawn_riot_service};
use crate::ui::accounts::view_accounts;
use crate::ui::directories::{view_dodge_list, view_players_history};
use crate::ui::friends::view_friends;
use crate::ui::inspector::view_inspector;
use crate::ui::live_match::view_live_match;
use crate::ui::settings::view_settings;
use crate::ui::shop::view_shop;
use crate::ui::state::{Route, SettingsCategory, SpotApp};
use crate::ui::theme::{
    DensityMetrics, ICON_ACCOUNTS, ICON_FLAG, ICON_FRIENDS, ICON_LIVE, ICON_SHOP, ICON_USERS,
    selected_row_bg, spot_kit, ui_medium_style, ui_style,
};

pub fn setup(s: &mut SpotApp, waker: Waker) {
    // Initialize Rune's off-thread ImageCache once and pre-hydrate cached Agent/Rank PNGs.
    s.image_cache = Some(ImageCache::new(waker.clone()));
    s.hydrate_icon_images(s.is_fixture_scene);

    if s.is_fixture_scene {
        return;
    }

    // Register Windows notification identity for optional Dodge List toasts.
    let _ = rune_notify::register(&rune_notify::Identity::new("Spot.App", "Spot"));

    if let Some(storage) = &s.storage {
        let (tx, events) = spawn_riot_service(
            Arc::clone(storage),
            waker,
            s.settings.rename_history_enabled,
        );
        s.cmd_tx = Some(tx);
        s.events = Some(events);
    }
}

pub fn poll(s: &mut SpotApp, _now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    // Apply window backdrop ONLY when preference actually changes (idle windows draw nothing).
    if s.applied_backdrop != Some(s.settings.window_material) {
        let backdrop = match s.settings.window_material {
            WindowMaterial::SolidDark => WindowBackdrop::None,
            WindowMaterial::Mica => WindowBackdrop::Mica,
        };
        tx.set_window_backdrop(backdrop);
        s.applied_backdrop = Some(s.settings.window_material);
        changed = true;
    }
    if s.drain_riot_events() {
        changed = true;
    }
    changed
}

pub fn on_key(s: &mut SpotApp, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    if ev.mods.ctrl
        && let Key::Text(ref ch) = ev.key
    {
        match ch.as_str() {
            "1" => {
                s.route = Route::LiveMatch;
                return true;
            }
            "2" if s.settings.dodge_list_enabled => {
                s.route = Route::DodgeList;
                return true;
            }
            "3" => {
                s.route = Route::PlayersHistory;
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
            "6" => {
                navigate_to(s, Route::Accounts);
                return true;
            }
            "," => {
                s.route = Route::Settings;
                return true;
            }
            _ => {}
        }
    }
    if ev.key == Key::Escape {
        if s.tool_editor.is_some() {
            s.tool_editor = None;
            return true;
        }
        if let Some(ins) = &mut s.inspector {
            if ins.open_in_open {
                ins.open_in_open = false;
                return true;
            }
            s.inspector = None;
            return true;
        }
    }
    false
}

pub fn view(s: &SpotApp, cx: &mut Cx<SpotApp>) -> El {
    let k = spot_kit();
    let m = DensityMetrics::for_density(s.settings.ui_density);

    let shell_bg = if cx.window_backdrop().is_active() {
        Color::TRANSPARENT
    } else {
        k.c.bg_deep
    };

    let sidebar = view_sidebar(s, k, m);
    let panel_header = view_panel_header(s, k);

    let main_route = match s.route {
        Route::LiveMatch => view_live_match(s, k, m),
        Route::DodgeList if s.settings.dodge_list_enabled => view_dodge_list(s, k, m),
        Route::DodgeList => view_live_match(s, k, m),
        Route::PlayersHistory => view_players_history(s, k, m),
        Route::Shop => view_shop(s, k, m),
        Route::Friends => view_friends(s, k, m),
        Route::Accounts => view_accounts(s, k, m),
        Route::Settings => view_settings(s, k, m),
    };

    let mut panel_body = row().grow(1.0).min_h(0.0).child(main_route);
    if let Some(ins) = &s.inspector {
        panel_body = panel_body
            .child(el().w(0.5).fill(k.c.border_muted))
            .child(view_inspector(s, ins, k, m));
    }

    // Hex Two-Tone Shell: raised rounded content panel over deep window canvas.
    let mut panel = col()
        .key("spot-panel")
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
                        .font(ui_style(k, 12.0))
                        .color(k.c.warning.fg),
                ),
        );
    }

    panel = panel.child(panel_body);

    if let Some(msg) = &s.toast_message {
        let bar = row()
            .key("toast-bar")
            .px(16.0)
            .py(8.0)
            .justify_between()
            .center_y()
            .fill(k.c.layer_01)
            .child(text(msg).font(ui_style(k, 12.0)).color(k.c.text_base));

        let mut actions = row().gap(8.0).center_y();
        if s.undo_dodge.is_some() {
            actions = actions.child(
                Button::new("Undo")
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut SpotApp| s.undo_last_dodge_removal())
                    .build(k),
            );
        }
        actions = actions.child(
            Button::new("Dismiss")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut SpotApp| {
                    s.toast_message = None;
                    s.undo_dodge = None;
                })
                .build(k),
        );
        panel = panel
            .child(el().key("toast-divider").h(0.5).fill(k.c.border_muted))
            .child(bar.child(actions));
    }

    let window = row()
        .key("spot-window")
        .fill(shell_bg)
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        .child(sidebar)
        .child(panel);

    rune_kit::root(window, Vec::new())
}

fn view_panel_header(s: &SpotApp, k: &Kit) -> El {
    let route_title = match s.route {
        Route::LiveMatch => "Live Match",
        Route::DodgeList => "Dodge List",
        Route::PlayersHistory => "Players / History",
        Route::Shop => "Shop",
        Route::Friends => "Friends",
        Route::Accounts => "Accounts",
        Route::Settings => "Settings",
    };
    let phase_label = build_phase_pill_text(s);
    let phase_variant = match s.phase {
        GamePhase::InGame | GamePhase::PreGame | GamePhase::InQueue { .. } => BadgeVariant::Accent,
        GamePhase::Menu | GamePhase::PostGame => BadgeVariant::Success,
        GamePhase::WaitingForRiot | GamePhase::WaitingForValorant { .. } => BadgeVariant::Subtle,
    };

    let (privacy_icon, privacy_text, privacy_color) = if s.settings.streamer_mode {
        (&oc_icons::OUTLINE_EYE_SLASH, "Streamer Mode On", k.c.text_muted)
    } else {
        (&oc_icons::OUTLINE_EYE, "Streamer Mode Off", k.c.warning.fg)
    };

    row()
        .key("spot-header")
        .h(48.0)
        .px(16.0)
        .justify_between()
        .center_y()
        .child(
            row()
                .gap(12.0)
                .center_y()
                .child(
                    text(route_title)
                        .font(ui_medium_style(k, 15.0))
                        .color(k.c.text_base),
                )
                .child(
                    el().on_press(|s: &mut SpotApp| s.route = Route::LiveMatch)
                        .child(Badge::new(phase_label).variant(phase_variant).build(k)),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .px(8.0)
                .py(5.0)
                .radius(k.radius.md)
                .center_y()
                .hover(k.c.hover)
                .on_press(|s: &mut SpotApp| {
                    s.route = Route::Settings;
                    s.settings_category = SettingsCategory::AppearancePrivacy;
                })
                .child(icon(privacy_icon, 14.0).color(privacy_color))
                .child(text(privacy_text).font(ui_style(k, 12.0)).color(privacy_color)),
        )
}

fn build_phase_pill_text(s: &SpotApp) -> String {
    match &s.phase {
        GamePhase::InQueue { queue_id, .. } => {
            let q = s.catalog.queue_display_name(queue_id, "", false);
            if q.is_empty() {
                "In Queue".to_string()
            } else {
                format!("In Queue · {q}")
            }
        }
        GamePhase::PreGame | GamePhase::InGame => {
            let mut parts = vec![s.phase.label().to_string()];
            if let Some(lm) = &s.live_match {
                if let Some(map) = s.resolve_map_name(&lm.map_id) {
                    parts.push(map);
                }
                let mode_label = s
                    .catalog
                    .queue_display_name(&lm.queue_id, &lm.mode_id, lm.is_custom);
                if !mode_label.is_empty() {
                    parts.push(mode_label);
                }
                if !lm.server_label.is_empty() {
                    parts.push(lm.server_label.clone());
                }
            }
            parts.join(" · ")
        }
        _ => s.phase.label().to_string(),
    }
}

fn view_sidebar(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    let mut top = col()
        .gap(2.0)
        .child(
            el().h(48.0)
                .px(10.0)
                .center_y()
                .child(text("Spot").font(ui_medium_style(k, 15.0)).color(k.c.text_base)),
        )
        .child(nav_item(
            "Live Match",
            &ICON_LIVE,
            s.route == Route::LiveMatch,
            Route::LiveMatch,
            k,
            m,
        ));
    if s.settings.dodge_list_enabled {
        top = top.child(nav_item(
            "Dodge List",
            &ICON_FLAG,
            s.route == Route::DodgeList,
            Route::DodgeList,
            k,
            m,
        ));
    }
    top = top
        .child(nav_item(
            "Players / History",
            &ICON_USERS,
            s.route == Route::PlayersHistory,
            Route::PlayersHistory,
            k,
            m,
        ))
        .child(nav_item(
            "Shop",
            &ICON_SHOP,
            s.route == Route::Shop,
            Route::Shop,
            k,
            m,
        ))
        .child(nav_item(
            "Friends",
            &ICON_FRIENDS,
            s.route == Route::Friends,
            Route::Friends,
            k,
            m,
        ))
        .child(nav_item(
            "Accounts",
            &ICON_ACCOUNTS,
            s.route == Route::Accounts,
            Route::Accounts,
            k,
            m,
        ));

    col()
        .key("spot-sidebar")
        .w(188.0)
        .padding(8.0)
        .justify_between()
        .child(top)
        .child(nav_item(
            "Settings",
            &oc_icons::SETTINGS_GEAR,
            s.route == Route::Settings,
            Route::Settings,
            k,
            m,
        ))
}

fn navigate_to(s: &mut SpotApp, target: Route) {
    s.route = target;
    if s.is_fixture_scene {
        return;
    }
    match target {
        Route::Shop => {
            if s.shop.is_none()
                && let Some(tx) = &s.cmd_tx
            {
                s.shop_loading = true;
                let _ = tx.send(RiotCommand::LoadShop);
            }
        }
        Route::Friends => {
            if let Some(tx) = &s.cmd_tx {
                let _ = tx.send(RiotCommand::LoadFriends);
            }
        }
        Route::Accounts => {
            s.valorant_running = crate::platform::is_valorant_running();
        }
        _ => {}
    }
}

fn nav_item(
    label: &str,
    glyph: &'static Icon,
    active: bool,
    target: Route,
    k: &Kit,
    m: DensityMetrics,
) -> El {
    let fg = if active { k.c.text_base } else { k.c.text_muted };
    row()
        .key(format!("nav-{label}"))
        .h(m.nav_h)
        .px(10.0)
        .gap(8.0)
        .radius(k.radius.lg)
        .center_y()
        .fill(if active {
            selected_row_bg(k)
        } else {
            Color::TRANSPARENT
        })
        .hover(k.c.hover)
        .on_press(move |s: &mut SpotApp| navigate_to(s, target))
        .child(icon(glyph, 15.0).color(fg))
        .child(
            text(label)
                .font(if active {
                    ui_medium_style(k, 13.0)
                } else {
                    ui_style(k, 13.0)
                })
                .color(fg),
        )
}
