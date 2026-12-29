pub mod directories;
pub mod inspector;
pub mod live_match;
pub mod settings;
pub mod state;
pub mod theme;

use std::sync::Arc;

use rune::{Color, Cx, El, Key, KeyEvent, Tx, Waker, WindowBackdrop, col, el, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit};

use crate::models::{GamePhase, WindowMaterial};
use crate::riot::spawn_riot_service;
use crate::ui::directories::{view_dodge_list, view_players_history};
use crate::ui::inspector::view_inspector;
use crate::ui::live_match::view_live_match;
use crate::ui::settings::view_settings;
use crate::ui::state::{Route, SettingsCategory, SpotApp};
use crate::ui::theme::{DensityMetrics, selected_row_bg, spot_kit};

pub fn setup(s: &mut SpotApp, waker: Waker) {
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
    let backdrop = match s.settings.window_material {
        WindowMaterial::SolidDark => WindowBackdrop::None,
        WindowMaterial::Mica => WindowBackdrop::Mica,
    };
    tx.set_window_backdrop(backdrop);
    s.drain_riot_events()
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

    let bg = if cx.window_backdrop().is_active() {
        Color::TRANSPARENT
    } else {
        k.c.page
    };

    let header = view_header(s, &k);
    let sidebar = view_sidebar(s, &k, m);

    let main_route = match s.route {
        Route::LiveMatch => view_live_match(s, &k, m),
        Route::DodgeList if s.settings.dodge_list_enabled => view_dodge_list(s, &k, m),
        Route::DodgeList => view_live_match(s, &k, m),
        Route::PlayersHistory => view_players_history(s, &k, m),
        Route::Settings => view_settings(s, &k, m),
    };

    let mut body_row = row().grow(1.0).min_h(0.0).child(sidebar).child(main_route);
    if let Some(ins) = &s.inspector {
        body_row = body_row.child(view_inspector(s, ins, &k, m));
    }

    let mut root = col()
        .key("spot-window")
        .fill(bg)
        .child(header);

    if let Some(secs) = s.rate_limit_banner {
        root = root.child(
            row()
                .px(16.0)
                .py(6.0)
                .fill(k.c.warning.bg)
                .border(1.0, k.c.warning.border)
                .child(
                    text(format!("Riot is limiting requests · retrying in {secs}s"))
                        .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                        .color(k.c.warning.fg),
                ),
        );
    }

    root = root.child(body_row);

    // Compact bottom status / Undo toast bar when active
    if let Some(msg) = &s.toast_message {
        let bar = row()
            .px(16.0)
            .py(8.0)
            .justify_between()
            .center_y()
            .fill(k.c.layer_02)
            .border(1.0, k.c.border_base)
            .child(text(msg).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_base));

        let mut actions = row().gap(8.0).center_y();
        if s.undo_dodge.is_some() {
            actions = actions.child(
                Button::new("Undo")
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut SpotApp| s.undo_last_dodge_removal())
                    .build(&k),
            );
        }
        actions = actions.child(
            Button::new("Dismiss")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut SpotApp| {
                    s.toast_message = None;
                    s.undo_dodge = None;
                })
                .build(&k),
        );
        root = root.child(bar.child(actions));
    }

    root
}

fn view_header(s: &SpotApp, k: &Kit) -> El {
    let phase_label = build_phase_pill_text(s);
    let phase_variant = match s.phase {
        GamePhase::InGame | GamePhase::PreGame => BadgeVariant::Accent,
        GamePhase::Menu | GamePhase::PostGame => BadgeVariant::Success,
        GamePhase::WaitingForRiot | GamePhase::WaitingForValorant { .. } => {
            BadgeVariant::Subtle
        }
    };

    let privacy_text = if s.settings.streamer_mode {
        "Streamer Mode On"
    } else {
        "Streamer Mode Off"
    };
    let privacy_variant = if s.settings.streamer_mode {
        BadgeVariant::Success
    } else {
        BadgeVariant::Warning
    };

    row()
        .key("spot-header")
        .h(48.0)
        .px(16.0)
        .justify_between()
        .center_y()
        .fill(k.c.bg_deep)
        .border(1.0, k.c.border_muted)
        .child(
            row()
                .gap(16.0)
                .center_y()
                .child(text("Spot").font(rune::TextStyle { size: 15.0, line_height: (15.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                .child(
                    el().on_press(|s: &mut SpotApp| s.route = Route::LiveMatch)
                        .child(Badge::new(phase_label).variant(phase_variant).build(k)),
                ),
        )
        .child(
            el().on_press(|s: &mut SpotApp| {
                s.route = Route::Settings;
                s.settings_category = SettingsCategory::AppearancePrivacy;
            })
            .child(Badge::new(privacy_text).variant(privacy_variant).build(k)),
        )
}

fn build_phase_pill_text(s: &SpotApp) -> String {
    match s.phase {
        GamePhase::PreGame | GamePhase::InGame => {
            let mut parts = vec![s.phase.label().to_string()];
            if let Some(lm) = &s.live_match {
                if let Some(map) = s.resolve_map_name(&lm.map_id) {
                    parts.push(map);
                }
                if !lm.queue_id.is_empty() {
                    parts.push(lm.queue_id.clone());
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
    let mut top = col().gap(4.0).child(nav_item(
        "Live Match",
        s.route == Route::LiveMatch,
        Route::LiveMatch,
        k,
        m,
    ));
    if s.settings.dodge_list_enabled {
        top = top.child(nav_item(
            "Dodge List",
            s.route == Route::DodgeList,
            Route::DodgeList,
            k,
            m,
        ));
    }
    top = top.child(nav_item(
        "Players / History",
        s.route == Route::PlayersHistory,
        Route::PlayersHistory,
        k,
        m,
    ));

    col()
        .key("spot-sidebar")
        .w(184.0)
        .padding(10.0)
        .justify_between()
        .fill(k.c.bg_deep)
        .border(1.0, k.c.border_muted)
        .child(top)
        .child(nav_item(
            "Settings",
            s.route == Route::Settings,
            Route::Settings,
            k,
            m,
        ))
}

fn nav_item(label: &str, active: bool, target: Route, k: &Kit, m: DensityMetrics) -> El {
    row()
        .key(format!("nav-{label}"))
        .h(m.nav_h)
        .px(10.0)
        .radius(6.0)
        .center_y()
        .fill(if active {
            selected_row_bg()
        } else {
            Color::TRANSPARENT
        })
        .on_press(move |s: &mut SpotApp| s.route = target)
        .child(
            text(label)
                .font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui })
                .color(if active { k.c.text_base } else { k.c.text_muted }),
        )
}
