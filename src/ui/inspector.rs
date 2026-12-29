use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit, TextInput};

use crate::models::{
    AggregateStats, DodgeReason, ProjectedIdentity, expand_template,
};
use crate::platform;
use crate::ui::live_match::{outcome_chip, rank_pill};
use crate::ui::state::{InspectorState, Route, SettingsCategory, SpotApp};
use crate::ui::theme::{DensityMetrics};

pub fn view_inspector(s: &SpotApp, ins: &InspectorState, k: &Kit, m: DensityMetrics) -> El {
    let roster = s.find_roster_player(&ins.puuid);
    let record = s.find_player_record(&ins.puuid);

    let agent_name = roster.and_then(|r| s.resolve_agent_name(&r.character_id));
    let riot_id = record.as_ref().map(|r| r.riot_id());
    let incognito = roster
        .and_then(|r| r.incognito)
        .or_else(|| record.as_ref().map(|r| r.last_incognito));
    let level = roster.and_then(|r| r.account_level);
    let hide_level = roster.and_then(|r| r.hide_account_level);

    let proj = ProjectedIdentity::project(
        riot_id.as_deref(),
        agent_name.as_deref(),
        incognito,
        level,
        hide_level,
        s.settings.streamer_mode,
    );

    let current_rank = roster
        .and_then(|r| r.current_rank.as_ref())
        .or_else(|| {
            s.self_puuid
                .as_deref()
                .filter(|p| p.eq_ignore_ascii_case(&ins.puuid))
                .and(s.self_current_rank.as_ref())
        });
    let peak_rank = roster
        .and_then(|r| r.peak_rank.as_ref())
        .or_else(|| {
            s.self_puuid
                .as_deref()
                .filter(|p| p.eq_ignore_ascii_case(&ins.puuid))
                .and(s.self_peak_rank.as_ref())
        });

    let stats = AggregateStats::from_matches(&ins.matches);

    // Pinned Inspector Header
    let mut header_actions = row().gap(6.0).center_y();
    if proj.can_copy_id {
        let id_to_copy = riot_id.clone().unwrap_or_default();
        header_actions = header_actions.child(
            Button::new("Copy ID")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut SpotApp| {
                    s.toast_message = Some(format!("Riot ID copied: {id_to_copy}"));
                })
                .build(k),
        );
    }
    if proj.can_open_external {
        header_actions = header_actions.child(
            Button::new("Open in…")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut SpotApp| {
                    if let Some(ins) = &mut s.inspector {
                        ins.open_in_open = !ins.open_in_open;
                    }
                })
                .build(k),
        );
    }
    header_actions = header_actions.child(
        Button::new("×")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut SpotApp| s.inspector = None)
            .build(k),
    );

    let header = row()
        .px(16.0)
        .py(12.0)
        .justify_between()
        .center_y()
        .border(1.0, k.c.border_muted)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(text(&proj.display_name).font(rune::TextStyle { size: 15.0, line_height: (15.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                .child(if proj.is_masked {
                    Badge::new("Masked")
                        .variant(BadgeVariant::Subtle)
                        .build(k)
                } else {
                    el()
                }),
        )
        .child(header_actions);

    let mut body = col()
        .key("inspector-body")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(16.0)
        .gap(14.0);

    // Optional "Open in..." dropdown menu when toggled open
    if ins.open_in_open && proj.can_open_external {
        let enabled_tools: Vec<_> = s
            .settings
            .external_tools
            .iter()
            .filter(|t| t.enabled)
            .cloned()
            .collect();
        let mut menu = col()
            .fill(k.c.layer_03)
            .border(1.0, k.c.border_base)
            .radius(6.0)
            .padding(8.0)
            .gap(4.0);
        if enabled_tools.is_empty() {
            menu = menu.child(
                Button::new("Configure External Links in Settings…")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut SpotApp| {
                        s.route = Route::Settings;
                        s.settings_category = SettingsCategory::ExternalLinks;
                        s.inspector = None;
                    })
                    .build(k),
            );
        } else {
            let game_name = record
                .as_ref()
                .map(|r| r.game_name.clone())
                .unwrap_or_default();
            let tag_line = record
                .as_ref()
                .map(|r| r.tag_line.clone())
                .unwrap_or_default();
            let puuid = ins.puuid.clone();
            for tool in enabled_tools {
                let host = tool.host_label().unwrap_or_default();
                let label = format!("{}  ({host})", tool.name);
                let tmpl = tool.url_template.clone();
                let p_c = puuid.clone();
                let n_c = game_name.clone();
                let t_c = tag_line.clone();
                menu = menu.child(
                    Button::new(label)
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut SpotApp| {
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
        }
        body = body.child(menu);
    }

    // Window & loading status
    let status_text = if let Some(secs) = ins.rate_limited_secs {
        format!("Riot is limiting requests · retrying in {secs}s")
    } else if ins.loading {
        format!(
            "Competitive · latest {}   {}/{} loaded",
            s.settings.match_history_depth, ins.loaded_count, ins.total_count
        )
    } else {
        format!(
            "Competitive · latest {}   {} loaded",
            s.settings.match_history_depth,
            ins.matches.len()
        )
    };
    body = body.child(text(status_text).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint));

    // Rank / Peak / Level summary strip
    let cur_str = match current_rank {
        Some(r) if !r.is_unranked() => match (r.rr, r.leaderboard_rank) {
            (Some(rr), Some(lb)) => format!("{} · {rr} RR · #{lb}", r.tier_name()),
            (Some(rr), None) => format!("{} · {rr} RR", r.tier_name()),
            _ => r.tier_name().to_string(),
        },
        Some(_) => "Unranked".to_string(),
        None => "—".to_string(),
    };
    let peak_str = match peak_rank {
        Some(p) => format!("Peak {}", p.tier_name()),
        None => "Peak —".to_string(),
    };
    let lvl_str = match proj.visible_level {
        Some(l) => format!("Lvl {l}"),
        None if proj.level_hidden => "Lvl Hidden".to_string(),
        None => "Lvl —".to_string(),
    };

    body = body.child(
        row()
            .justify_between()
            .center_y()
            .fill(k.c.layer_02)
            .radius(6.0)
            .padding(10.0)
            .child(rank_pill(current_rank, &cur_str, k))
            .child(text(peak_str).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted))
            .child(text(lvl_str).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)),
    );

    // 5-Metric Stats Grid
    body = body.child(
        row()
            .gap(8.0)
            .child(stat_tile(
                "K/D",
                stats
                    .kd
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "—".to_string()),
                k,
            ))
            .child(stat_tile(
                "ACS",
                stats
                    .acs
                    .map(|v| format!("{:.0}", v.round()))
                    .unwrap_or_else(|| "—".to_string()),
                k,
            ))
            .child(stat_tile(
                "ADR",
                stats
                    .adr
                    .map(|v| format!("{:.0}", v.round()))
                    .unwrap_or_else(|| "—".to_string()),
                k,
            ))
            .child(stat_tile(
                "HS%",
                stats
                    .hs_pct
                    .map(|v| format!("{:.0}%", v.round()))
                    .unwrap_or_else(|| "—".to_string()),
                k,
            ))
            .child(stat_tile(
                "Win rate",
                stats
                    .win_rate
                    .map(|v| format!("{:.0}%", v.round()))
                    .unwrap_or_else(|| "—".to_string()),
                k,
            )),
    );

    // Recent W/L/D Strip + Expandable Match List
    let mut streak = row().gap(6.0).center_y().child(
        text("Recent").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint),
    );
    for mt in &ins.matches {
        streak = streak.child(outcome_chip(mt.outcome, k));
    }
    if ins.matches.is_empty() && !ins.loading {
        streak = streak.child(
            text("No competitive matches yet")
                .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                .color(k.c.text_faint),
        );
    }
    body = body.child(streak);

    let mut match_list = col().gap(4.0);
    for mt in &ins.matches {
        let expanded = ins.expanded_match_id.as_deref() == Some(mt.match_id.as_str());
        let map = s
            .resolve_map_name(&mt.map_id)
            .unwrap_or_else(|| "Map".to_string());
        let agent = s
            .resolve_agent_name(&mt.agent_id)
            .unwrap_or_else(|| "Agent".to_string());
        let score = match (mt.ally_rounds, mt.enemy_rounds) {
            (Some(a), Some(e)) => format!("{a}–{e}"),
            _ => "—".to_string(),
        };
        let kda = format!("{}/{}/{}", mt.kills, mt.deaths, mt.assists);
        let mid = mt.match_id.clone();

        let mut card = col()
            .key(format!("ins-match-{}", mt.match_id))
            .fill(k.c.layer_02)
            .radius(5.0)
            .px(10.0)
            .py(6.0)
            .gap(4.0)
            .on_press(move |s: &mut SpotApp| {
                if let Some(ins) = &mut s.inspector {
                    if ins.expanded_match_id.as_deref() == Some(mid.as_str()) {
                        ins.expanded_match_id = None;
                    } else {
                        ins.expanded_match_id = Some(mid.clone());
                    }
                }
            })
            .child(
                row()
                    .justify_between()
                    .center_y()
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(outcome_chip(mt.outcome, k))
                            .child(text(format!("{agent} · {map}")).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_base)),
                    )
                    .child(
                        row()
                            .gap(10.0)
                            .center_y()
                            .child(text(score).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted))
                            .child(text(kda).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted)),
                    ),
            );

        if expanded {
            let acs = if mt.rounds_played > 0 {
                format!("{}", (mt.score as f64 / mt.rounds_played as f64).round() as u32)
            } else {
                "—".to_string()
            };
            let hs = match (mt.headshots, mt.bodyshots, mt.legshots) {
                (Some(h), Some(b), Some(l)) if h + b + l > 0 => {
                    format!("{:.0}%", (h as f64 / (h + b + l) as f64) * 100.0)
                }
                _ => "—".to_string(),
            };
            let rr = match mt.rr_delta {
                Some(d) if d > 0 => format!("+{d} RR"),
                Some(d) => format!("{d} RR"),
                None => "—".to_string(),
            };
            card = card.child(
                row()
                    .gap(16.0)
                    .pt(2.0)
                    .child(text(format!("ACS {acs}")).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))
                    .child(text(format!("HS {hs}")).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))
                    .child(text(format!("RR {rr}")).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)),
            );
        }
        match_list = match_list.child(card);
    }
    body = body.child(match_list);

    // Rename History section
    if s.settings.rename_history_enabled {
        let mut rename_box = col()
            .gap(4.0)
            .pt(6.0)
            .child(text("Rename History").font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_base));
        if !proj.can_show_aliases {
            rename_box = rename_box.child(
                text("Hidden while Streamer Mode is active")
                    .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                    .color(k.c.text_faint),
            );
        } else if let Some(rec) = &record
            && !rec.previous_aliases.is_empty()
        {
            for alias in &rec.previous_aliases {
                rename_box = rename_box.child(
                    text(format!("Seen as {}", alias.riot_id()))
                        .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                        .color(k.c.text_muted),
                );
            }
        } else {
            rename_box = rename_box.child(
                text("No earlier names recorded")
                    .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                    .color(k.c.text_faint),
            );
        }
        body = body.child(rename_box);
    }

    // Dodge List controls (completely hidden when Dodge List is disabled)
    if s.settings.dodge_list_enabled {
        let is_flagged = record.as_ref().and_then(|r| r.dodge.as_ref()).is_some();
        let puuid_unflag = ins.puuid.clone();

        let mut reason_row = row().gap(6.0).center_y();
        for r in DodgeReason::ALL {
            let active = ins.reason_draft == r;
            reason_row = reason_row.child(
                Button::new(r.as_str())
                    .variant(if active {
                        ButtonVariant::Submit
                    } else {
                        ButtonVariant::Ghost
                    })
                    .on_press(move |s: &mut SpotApp| {
                        if let Some(ins) = &mut s.inspector {
                            ins.reason_draft = r;
                        }
                    })
                    .build(k),
            );
        }

        let mut dodge_col = col()
            .gap(8.0)
            .pt(6.0)
            .child(
                row()
                    .justify_between()
                    .center_y()
                    .child(text("Dodge List").font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                    .child(if is_flagged {
                        Button::new("Unflag")
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |s: &mut SpotApp| {
                                s.remove_dodge_for_puuid(&puuid_unflag);
                            })
                            .build(k)
                    } else {
                        Badge::new("Not flagged")
                            .variant(BadgeVariant::Subtle)
                            .build(k)
                    }),
            )
            .child(reason_row);

        if proj.can_show_note {
            dodge_col = dodge_col.child(
                TextInput::new(&ins.note_draft)
                    .placeholder("Add note (e.g., AFK, throws spike)…")
                    .on_edit(|s: &mut SpotApp| {
                        &mut s
                            .inspector
                            .as_mut()
                            .expect("inspector active")
                            .note_draft
                    })
                    .build(k),
            );
        }

        dodge_col = dodge_col.child(
            row().justify_between().center_y().child(
                Button::new(if is_flagged { "Save Flag" } else { "Add to Dodge List" })
                    .variant(ButtonVariant::Submit)
                    .on_press(|s: &mut SpotApp| s.save_dodge_for_inspector())
                    .build(k),
            ),
        );
        body = body.child(dodge_col);
    }

    let _ = m;
    col()
        .key("player-inspector")
        .w(440.0)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .child(header)
        .child(body)
}

fn stat_tile(label: &str, value: String, k: &Kit) -> El {
    col()
        .grow(1.0)
        .fill(k.c.layer_02)
        .radius(6.0)
        .padding(8.0)
        .gap(2.0)
        .child(text(label).font(rune::TextStyle { size: 11.0, line_height: (11.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))
        .child(text(value).font(rune::TextStyle { size: 16.0, line_height: (16.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
}
