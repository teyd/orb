use chrono::{DateTime, Local};
use rune::{El, ScrollSpec, col, el, icon, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, IconButton, IconButtonVariant, Kit, ScrollBar,
    Switch, TextInput,
};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{MatchOutcome, ProjectedIdentity, TeamSide};
use crate::ui::live_match::outcome_mark;
use crate::ui::match_history::match_key as recorded_match_key;
use crate::ui::state::{AppState, InspectorState, Route};
use crate::ui::theme::{
    CopyTarget, agent_portrait, copy_button, divider_h, tabular_style, ui_medium_style, ui_style,
};

fn format_date_short(ts: i64) -> String {
    DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.with_timezone(&Local).format("%b %d").to_string())
        .unwrap_or_else(|| "—".to_string())
}

/// 100% local, zero-Riot-API player encounter history panel shown on Players, Dodge List,
/// and Match History detail views.
pub fn view_inspector(
    s: &AppState,
    ins: &InspectorState,
    k: &Kit,
    _m: super::theme::DensityMetrics,
) -> El {
    let record = s.find_player_record(&ins.puuid);
    let selected = super::match_history::selected_recorded_match(s);
    let recorded_player = selected
        .into_iter()
        .chain(&s.recorded_matches)
        .find_map(|m| {
            m.players
                .iter()
                .find(|p| p.puuid.eq_ignore_ascii_case(&ins.puuid))
        });
    let fallback_riot_id = record
        .as_ref()
        .map(|r| r.riot_id())
        .filter(|id| !id.trim().is_empty())
        .or_else(|| {
            recorded_player
                .and_then(|p| p.riot_id.clone())
                .filter(|id| !id.trim().is_empty())
        })
        .or_else(|| {
            if s.self_puuid
                .as_deref()
                .is_some_and(|me| me.eq_ignore_ascii_case(&ins.puuid))
            {
                s.self_riot_id.clone()
            } else {
                None
            }
        });
    let riot_id = s.player_name(&ins.puuid, fallback_riot_id);
    let agent_name = recorded_player.and_then(|p| s.resolve_agent_name(&p.character_id));
    let incognito = if s.route == super::state::Route::LiveMatch {
        s.live_match
            .as_ref()
            .and_then(|m| {
                m.players
                    .iter()
                    .find(|p| p.puuid.eq_ignore_ascii_case(&ins.puuid))
            })
            .and_then(|p| p.incognito)
    } else {
        recorded_player.and_then(|p| p.incognito)
    };

    let proj = ProjectedIdentity::project(
        riot_id.as_deref(),
        agent_name.as_deref(),
        incognito,
        None,
        None,
        s.masks_current_view(),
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
        title_row = title_row.child(copy_button(
            k,
            s,
            CopyTarget::Inspector(ins.puuid.clone()),
            "Copy Riot ID",
            move || id_to_copy.clone(),
        ));
    }

    let mut link_menu = None;
    let mut header_actions = row().gap(6.0).center_y();
    if proj.can_open_external {
        header_actions = header_actions.child(super::external_links::picker(
            s,
            k,
            &mut link_menu,
            super::external_links::Target::Profile(ins, riot_id.as_deref().unwrap_or_default()),
        ));
    }
    if s.whisper_inspector_return && s.route == Route::Friends {
        header_actions = header_actions.child(
            Button::new("Back to Whisper")
                .variant(ButtonVariant::Ghost)
                .help("Return to whisper chat (Esc)")
                .press_on_return(true)
                .on_press(|s: &mut AppState| s.back_to_whisper())
                .build(k)
                .key("back-to-whisper"),
        );
    } else {
        header_actions = header_actions.child(
            IconButton::new(&oc_icons::CLOSE)
                .label("Close panel")
                .help("Close (Esc)")
                .variant(IconButtonVariant::GhostMuted)
                .press_on_return(true)
                .on_press(|s: &mut AppState| s.close_inspector())
                .build(k),
        );
    }

    let header = row()
        .h(46.0)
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

    if let Some(menu) = link_menu {
        body = body.child(menu.key("inspector-link-menu"));
    }
    if ins.open_in_open {
        body = body.on_press(|s: &mut AppState| {
            if let Some(i) = &mut s.inspector {
                i.open_in_open = false;
            }
        });
    }

    // Collect local recorded encounters with this player across all accounts
    let mut ally_w = 0u32;
    let mut ally_l = 0u32;
    let mut enemy_w = 0u32;
    let mut enemy_l = 0u32;
    let mut encounters = Vec::new();
    let encounter_source: &[crate::models::RecordedMatch] = if !ins.encounters.is_empty() {
        &ins.encounters
    } else {
        &s.recorded_matches
    };
    for m in encounter_source {
        if let Some(p) = m
            .players
            .iter()
            .find(|p| !p.is_self && p.puuid.eq_ignore_ascii_case(&ins.puuid))
        {
            let relation = if m.is_ffa {
                "DM"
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
            .key("inspector-summary")
            .gap(8.0)
            .child(summary_card("As ally", ally_w, ally_l))
            .child(summary_card("As enemy", enemy_w, enemy_l)),
    );

    // 2. Local Dodge List Card
    if s.settings.dodge_list_enabled {
        let is_flagged = record.as_ref().and_then(|r| r.dodge.as_ref()).is_some();

        let mut dodge_card = col()
            .key("inspector-dodge")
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
                        el().grow(1.0).min_w(0.0).child(
                            TextInput::new(&ins.note_draft)
                                .width(None)
                                .placeholder("Add note (e.g. AFK, toxic)…")
                                .on_edit(|s: &mut AppState| {
                                    &mut s.inspector.as_mut().expect("inspector active").note_draft
                                })
                                .build(k),
                        ),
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
        let mut rename_sec = col().key("inspector-renames").gap(6.0).child(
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
    let seen_label = if encounters.len() == 1 {
        "Seen in 1 match".to_string()
    } else {
        format!("Seen in {} matches", encounters.len())
    };
    let mut enc_sec = col().key("inspector-encounters").gap(8.0).child(
        text(seen_label)
            .font(ui_medium_style(k, 13.0))
            .color(k.c.text_base),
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
                list = list.child(
                    divider_h(k)
                        .key(format!("enc-sep-{}", rec.match_id))
                        .mx(10.0),
                );
            }
            let map_name = s
                .resolve_map_name(&rec.map_id)
                .unwrap_or_else(|| "Unknown".to_string());
            let score = match (rec.ally_rounds, rec.enemy_rounds) {
                (Some(a), Some(e)) if !rec.is_ffa => format!("{a}–{e}"),
                _ => String::new(),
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

            let mut enc_row = row()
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
                .child(Badge::new(*relation).variant(rel_variant).build(k));

            if !score.is_empty() || !kda.is_empty() {
                let mut right_col = col().w(56.0).items_end().gap(1.0);
                if !score.is_empty() {
                    right_col = right_col.child(
                        text(score)
                            .font(tabular_style(k, 12.0))
                            .color(k.c.text_base),
                    );
                }
                if !kda.is_empty() {
                    right_col = right_col
                        .child(text(kda).font(tabular_style(k, 10.5)).color(k.c.text_faint));
                }
                enc_row = enc_row.child(right_col);
            }

            list = list.child(enc_row);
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
        .child(divider_h(k))
        .child(body.scroll_bar(k))
}
