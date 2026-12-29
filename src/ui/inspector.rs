use chrono::{DateTime, Local};
use rune::{El, ScrollSpec, col, el, icon, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, IconButton, IconButtonVariant, Kit, Switch,
    TextInput,
};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{MatchOutcome, ProjectedIdentity, TeamSide, expand_template};
use crate::platform;
use crate::ui::live_match::outcome_mark;
use crate::ui::match_history::match_key as recorded_match_key;
use crate::ui::state::{AppState, InspectorState, Route, SettingsCategory};
use crate::ui::theme::{
    DensityMetrics, agent_portrait, inline_copy_button, split_action_pill, tabular_style,
    ui_medium_style, ui_style,
};

fn format_date_short(ts: i64) -> String {
    DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.with_timezone(&Local).format("%b %d").to_string())
        .unwrap_or_else(|| "—".to_string())
}

/// 100% local, zero-Riot-API player encounter history panel shown on Players, Dodge List,
/// and Match History detail views.
pub fn view_inspector(s: &AppState, ins: &InspectorState, k: &Kit, _m: DensityMetrics) -> El {
    let record = s.find_player_record(&ins.puuid);
    let riot_id = s.player_name(&ins.puuid, record.as_ref().map(|r| r.riot_id()));
    let incognito = record.as_ref().map(|r| r.last_incognito);

    let proj = ProjectedIdentity::project(
        riot_id.as_deref(),
        None,
        incognito,
        None,
        None,
        s.settings.streamer_mode,
    );

    let mut title_row = row()
        .grow(1.0)
        .min_w(0.0)
        .shrink()
        .gap(4.0)
        .center_y()
        .child(
            text(&proj.display_name)
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(ui_medium_style(k, 15.0))
                .color(if proj.is_masked {
                    k.c.text_muted
                } else {
                    k.c.text_base
                }),
        );
    if proj.is_masked {
        title_row = title_row.child(icon(&oc_icons::OUTLINE_EYE_SLASH, 14.0).color(k.c.text_faint));
    } else if proj.can_copy_id {
        let id_to_copy = riot_id.clone().unwrap_or_default();
        title_row = title_row.child(inline_copy_button(
            k,
            ins.copy_id.is_copied(),
            "Copy Riot ID",
            move |s: &mut AppState| match platform::copy_to_clipboard(&id_to_copy) {
                Ok(()) => {
                    if let Some(ins) = &mut s.inspector {
                        ins.copy_id.trigger();
                    }
                }
                Err(e) => s.toast_message = Some(e),
            },
        ));
    }

    let enabled_tools: Vec<_> = s
        .settings
        .external_tools
        .iter()
        .filter(|t| t.enabled)
        .cloned()
        .collect();

    let mut header_actions = row().gap(6.0).center_y();
    if proj.can_open_external {
        if let Some(primary) = enabled_tools.first() {
            let id = riot_id.as_deref().unwrap_or_default();
            let (name, tag) = id.split_once('#').unwrap_or((id, ""));
            let game_name = name.to_owned();
            let tag_line = tag.to_owned();
            let puuid = ins.puuid.clone();
            let tmpl = primary.url_template.clone();
            header_actions = header_actions.child(split_action_pill(
                k,
                &primary.name,
                format!("Open in {}", primary.name),
                enabled_tools.len() > 1,
                move |s: &mut AppState| {
                    match expand_template(&tmpl, &puuid, &game_name, &tag_line) {
                        Ok(url) => {
                            if let Err(e) = platform::open_external_url(&url) {
                                s.toast_message = Some(e);
                            }
                        }
                        Err(e) => s.toast_message = Some(e),
                    }
                },
                |s: &mut AppState| {
                    if let Some(ins) = &mut s.inspector {
                        ins.open_in_open = !ins.open_in_open;
                    }
                },
            ));
        } else {
            header_actions = header_actions.child(
                Button::new("Set up links")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppState| {
                        s.route = Route::Settings;
                        s.settings_category = SettingsCategory::ExternalLinks;
                        s.close_inspector();
                    })
                    .build(k),
            );
        }
    }
    header_actions = header_actions.child(
        IconButton::new(&oc_icons::CLOSE)
            .label("Close panel")
            .variant(IconButtonVariant::GhostMuted)
            .on_press(|s: &mut AppState| s.close_inspector())
            .build(k),
    );

    let header = row()
        .h(48.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(title_row)
        .child(header_actions);

    let mut body = col()
        .key("inspector-body")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(16.0)
        .gap(14.0);

    // Dropdown for secondary enabled external tools
    if ins.open_in_open && proj.can_open_external && enabled_tools.len() > 1 {
        let mut menu = col()
            .fill(k.c.layer_02)
            .border(0.5, k.c.border_base)
            .radius(k.radius.md)
            .padding(6.0)
            .gap(4.0);
        let id = riot_id.as_deref().unwrap_or_default();
        let (name, tag) = id.split_once('#').unwrap_or((id, ""));
        let game_name = name.to_owned();
        let tag_line = tag.to_owned();
        let puuid = ins.puuid.clone();
        for tool in enabled_tools.iter().skip(1) {
            let host = tool.host_label().unwrap_or_default();
            let label = if host.is_empty() || tool.name.eq_ignore_ascii_case(&host) {
                tool.name.clone()
            } else {
                format!("{}  ({host})", tool.name)
            };
            let tmpl = tool.url_template.clone();
            let p_c = puuid.clone();
            let n_c = game_name.clone();
            let t_c = tag_line.clone();
            menu = menu.child(
                Button::new(label)
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppState| {
                        match expand_template(&tmpl, &p_c, &n_c, &t_c) {
                            Ok(url) => {
                                if let Err(e) = platform::open_external_url(&url) {
                                    s.toast_message = Some(e);
                                }
                            }
                            Err(e) => s.toast_message = Some(e),
                        }
                        if let Some(ins) = &mut s.inspector {
                            ins.open_in_open = false;
                        }
                    })
                    .build(k),
            );
        }
        menu = menu.child(el().h(0.5).fill(k.c.border_muted)).child(
            Button::new("Manage external links…")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppState| {
                    s.route = Route::Settings;
                    s.settings_category = SettingsCategory::ExternalLinks;
                    s.close_inspector();
                })
                .build(k),
        );
        body = body.child(menu);
    }

    // Collect local recorded encounters with this player across all accounts
    let mut ally_w = 0u32;
    let mut ally_l = 0u32;
    let mut enemy_w = 0u32;
    let mut enemy_l = 0u32;
    let mut encounters = Vec::new();
    for m in &s.recorded_matches {
        if let Some(p) = m
            .players
            .iter()
            .find(|p| !p.is_self && p.puuid.eq_ignore_ascii_case(&ins.puuid))
        {
            let relation = if m.is_ffa {
                "FFA"
            } else if m.self_team != TeamSide::Unknown && p.team == m.self_team {
                "Ally"
            } else if m.self_team != TeamSide::Unknown && p.team != TeamSide::Unknown {
                "Enemy"
            } else {
                "—"
            };
            if m.finalized && !m.is_ffa {
                match (relation, m.outcome) {
                    ("Ally", MatchOutcome::Win) => ally_w += 1,
                    ("Ally", MatchOutcome::Loss) => ally_l += 1,
                    ("Enemy", MatchOutcome::Win) => enemy_w += 1,
                    ("Enemy", MatchOutcome::Loss) => enemy_l += 1,
                    _ => {}
                }
            }
            encounters.push((m, p, relation));
        }
    }

    // 1. Relationship summary strip (As ally vs As enemy)
    let summary_card = |label: &str, w: u32, l: u32| {
        let total = w + l;
        let sub = if total > 0 {
            let wr = ((w as f64 / total as f64) * 100.0).round() as u32;
            format!("{total} decided · {wr}% WR")
        } else {
            "No decided matches".to_string()
        };
        col()
            .grow(1.0)
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.md)
            .px(12.0)
            .py(10.0)
            .gap(3.0)
            .child(text(label).font(ui_style(k, 11.5)).color(k.c.text_faint))
            .child(
                text(format!("{w}W · {l}L"))
                    .font(tabular_style(k, 15.0))
                    .color(k.c.text_base),
            )
            .child(text(sub).font(ui_style(k, 11.5)).color(k.c.text_muted))
    };

    body = body.child(
        row()
            .gap(8.0)
            .child(summary_card("As ally", ally_w, ally_l))
            .child(summary_card("As enemy", enemy_w, enemy_l)),
    );

    // 2. Local Dodge List Card
    if s.settings.dodge_list_enabled {
        let is_flagged = record.as_ref().and_then(|r| r.dodge.as_ref()).is_some();

        let mut dodge_card = col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.md)
            .padding(12.0)
            .gap(10.0)
            .child(
                row()
                    .justify_between()
                    .center_y()
                    .child(
                        col()
                            .gap(2.0)
                            .child(
                                text("Dodge List")
                                    .font(ui_medium_style(k, 13.0))
                                    .color(k.c.text_base),
                            )
                            .child(
                                text("Flag this player locally across all accounts.")
                                    .font(ui_style(k, 11.5))
                                    .color(k.c.text_faint),
                            ),
                    )
                    .child(
                        Switch::new(is_flagged)
                            .web()
                            .label("Dodge List flag")
                            .hide_label()
                            .on_toggle(|s: &mut AppState| s.toggle_dodge_for_inspector())
                            .build(k),
                    ),
            );

        if is_flagged && proj.can_show_note {
            dodge_card = dodge_card.child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(
                        TextInput::new(&ins.note_draft)
                            .width(None)
                            .placeholder("Add note (e.g. AFK, toxic)…")
                            .on_edit(|s: &mut AppState| {
                                &mut s
                                    .inspector
                                    .as_mut()
                                    .expect("inspector active")
                                    .note_draft
                            })
                            .build(k),
                    )
                    .child(
                        Button::new("Save")
                            .variant(ButtonVariant::Contrast)
                            .on_press(|s: &mut AppState| s.save_dodge_for_inspector())
                            .build(k),
                    ),
            );
        }
        body = body.child(dodge_card);
    }

    // 3. Rename History Timeline
    if s.settings.rename_history_enabled {
        let mut rename_sec = col().gap(6.0).child(
            text("Rename History")
                .font(ui_medium_style(k, 13.0))
                .color(k.c.text_base),
        );
        if proj.is_masked {
            rename_sec = rename_sec.child(
                text("Hidden while Streamer Mode is active.")
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_faint),
            );
        } else if let Some(rec) = &record
            && !rec.previous_aliases.is_empty()
        {
            let mut card = col()
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.md)
                .padding(10.0)
                .gap(6.0);
            for alias in &rec.previous_aliases {
                let span = format!(
                    "{} → {}",
                    format_date_short(alias.first_seen_at),
                    format_date_short(alias.last_seen_at)
                );
                card = card.child(
                    row()
                        .justify_between()
                        .center_y()
                        .child(
                            text(alias.riot_id())
                                .font(ui_style(k, 12.5))
                                .color(k.c.text_muted),
                        )
                        .child(text(span).font(ui_style(k, 11.0)).color(k.c.text_faint)),
                );
            }
            rename_sec = rename_sec.child(card);
        } else {
            rename_sec = rename_sec.child(
                text("No earlier names recorded.")
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_faint),
            );
        }
        body = body.child(rename_sec);
    }

    // 4. Local Recorded Encounters List
    let mut enc_sec = col().gap(8.0).child(
        row()
            .justify_between()
            .center_y()
            .child(
                text(format!("Seen in {} matches", encounters.len()))
                    .font(ui_medium_style(k, 13.0))
                    .color(k.c.text_base),
            )
            .child(
                text("Local SQLite")
                    .font(ui_style(k, 11.0))
                    .color(k.c.text_faint),
            ),
    );

    if encounters.is_empty() {
        enc_sec = enc_sec.child(
            el().fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.md)
                .padding(12.0)
                .child(
                    text("No locally recorded matches with this player yet.")
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_muted),
                ),
        );
    } else {
        let mut list = col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.md)
            .clip_soft(0.0);

        for (idx, (rec, p, relation)) in encounters.iter().enumerate() {
            if idx > 0 {
                list = list.child(el().h(0.5).mx(10.0).fill(k.c.border_muted));
            }
            let map_name = s
                .resolve_map_name(&rec.map_id)
                .unwrap_or_else(|| "Unknown".to_string());
            let score = match (rec.ally_rounds, rec.enemy_rounds) {
                (Some(a), Some(e)) if !rec.is_ffa => format!("{a}–{e}"),
                _ => "—".to_string(),
            };
            let kda = match (p.kills, p.deaths, p.assists) {
                (Some(k_), Some(d_), Some(a_)) => format!("{k_}/{d_}/{a_}"),
                _ => String::new(),
            };
            let rel_variant = match *relation {
                "Ally" => BadgeVariant::Accent,
                "Enemy" => BadgeVariant::Danger,
                _ => BadgeVariant::Subtle,
            };
            let match_key = recorded_match_key(rec);

            list = list.child(
                row()
                    .key(format!("enc-{match_key}"))
                    .h(46.0)
                    .px(10.0)
                    .gap(8.0)
                    .center_y()
                    .hover(k.c.hover)
                    .on_press(move |s: &mut AppState| {
                        s.selected_recorded_match = Some(match_key.clone());
                        s.route = Route::MatchHistory;
                    })
                    .child(outcome_mark(rec.outcome, k))
                    .child(agent_portrait(k, s.agent_image(&p.character_id), 24.0))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(1.0)
                            .child(
                                text(map_name)
                                    .min_w(0.0)
                                    .shrink()
                                    .truncate()
                                    .font(ui_medium_style(k, 12.5))
                                    .color(k.c.text_base),
                            )
                            .child(
                                text(format_date_short(rec.started_at))
                                    .font(ui_style(k, 11.0))
                                    .color(k.c.text_faint),
                            ),
                    )
                    .child(Badge::new(*relation).variant(rel_variant).build(k))
                    .child(
                        col()
                            .w(56.0)
                            .items_end()
                            .gap(1.0)
                            .child(
                                text(score)
                                    .font(tabular_style(k, 12.0))
                                    .color(k.c.text_base),
                            )
                            .child(
                                text(kda)
                                    .font(tabular_style(k, 10.5))
                                    .color(k.c.text_faint),
                            ),
                    ),
            );
        }
        enc_sec = enc_sec.child(list);
    }
    body = body.child(enc_sec);

    col()
        .key("inspector-panel")
        .w(440.0)
        .min_w(420.0)
        .fill(k.c.bg_base)
        .child(header)
        .child(el().h(0.5).fill(k.c.border_muted))
        .child(body)
}
