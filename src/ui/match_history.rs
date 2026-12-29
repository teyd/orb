use chrono::{DateTime, Local, Utc};
use rune::{Color, El, ScrollSpec, SurfaceFit, TextEdit, col, el, icon, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit, TextInput};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{
    MatchOutcome, ParticipantRole, ProjectedIdentity, RecordedMatch, RecordedMatchPlayer, TeamSide,
};
use crate::ui::live_match::outcome_chip;
use crate::ui::state::SpotApp;
use crate::ui::theme::{
    DensityMetrics, agent_portrait, blue_team, rank_icon, red_team, selected_row_bg, tabular_style,
    ui_medium_style, ui_style,
};

pub fn view_match_history(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    if let Some(selected_key) = &s.selected_recorded_match
        && let Some(rec) = s
            .recorded_matches
            .iter()
            .find(|r| match_key(r) == *selected_key)
    {
        return view_match_detail(s, rec, k, m);
    }
    view_match_list(s, k, m)
}

pub fn match_key(rec: &RecordedMatch) -> String {
    format!("{}:{}", rec.match_id, rec.self_puuid)
}

fn view_match_list(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    let query = s.history_search_edit.text.trim().to_ascii_lowercase();

    // Collect distinct accounts & queues for cycling filters.
    let mut accounts: Vec<String> = Vec::new();
    let mut queues: Vec<String> = Vec::new();
    for rec in &s.recorded_matches {
        if !rec.self_riot_id.is_empty() && !accounts.contains(&rec.self_riot_id) {
            accounts.push(rec.self_riot_id.clone());
        }
        let q_label = queue_label(s, rec);
        if !q_label.is_empty() && !queues.contains(&q_label) {
            queues.push(q_label);
        }
    }

    let filtered: Vec<&RecordedMatch> = s
        .recorded_matches
        .iter()
        .filter(|rec| {
            if let Some(acc) = &s.history_account_filter
                && rec.self_riot_id != *acc
            {
                return false;
            }
            if let Some(qf) = &s.history_queue_filter
                && queue_label(s, rec) != *qf
            {
                return false;
            }
            if !query.is_empty() {
                let map_name = s
                    .resolve_map_name(&rec.map_id)
                    .unwrap_or_else(|| rec.map_id.clone())
                    .to_ascii_lowercase();
                let acc_match = rec.self_riot_id.to_ascii_lowercase().contains(&query);
                let player_match = rec.players.iter().any(|p| {
                    let proj = ProjectedIdentity::project(
                        p.riot_id.as_deref(),
                        s.resolve_agent_name(&p.character_id).as_deref(),
                        p.incognito,
                        p.account_level,
                        p.hide_account_level,
                        s.settings.streamer_mode,
                    );
                    proj.display_name.to_ascii_lowercase().contains(&query)
                });
                if !map_name.contains(&query) && !acc_match && !player_match {
                    return false;
                }
            }
            true
        })
        .collect();

    // Summary over up to 10 most recent filtered finalized matches.
    let mut wins = 0usize;
    let mut losses = 0usize;
    let mut draws = 0usize;
    let mut final_count = 0usize;
    for rec in &filtered {
        if rec.finalized && rec.outcome != MatchOutcome::Unknown {
            match rec.outcome {
                MatchOutcome::Win => wins += 1,
                MatchOutcome::Loss => losses += 1,
                MatchOutcome::Draw => draws += 1,
                MatchOutcome::Unknown => {}
            }
            final_count += 1;
            if final_count >= 10 {
                break;
            }
        }
    }
    let summary_text = if final_count == 0 {
        format!("{} recorded", filtered.len())
    } else if draws > 0 {
        format!("Last {final_count} · {wins}W {losses}L {draws}D")
    } else {
        format!("Last {final_count} · {wins}W {losses}L")
    };

    let acc_btn_label = s
        .history_account_filter
        .as_deref()
        .unwrap_or("All accounts")
        .to_string();
    let accounts_cycle = accounts.clone();

    let queue_btn_label = s
        .history_queue_filter
        .as_deref()
        .unwrap_or("All queues")
        .to_string();
    let queues_cycle = queues.clone();

    let toolbar = row()
        .center_y()
        .gap(8.0)
        .child(
            el().w(148.0).child(
                text(summary_text)
                    .font(tabular_style(k, 12.5))
                    .color(k.c.text_muted),
            ),
        )
        .child(
            el().w(144.0).child(
                Button::new(acc_btn_label)
                    .variant(ButtonVariant::Neutral)
                    .on_press(move |s: &mut SpotApp| {
                        s.history_account_filter =
                            cycle_filter(s.history_account_filter.as_deref(), &accounts_cycle);
                    })
                    .build(k),
            ),
        )
        .child(
            el().w(112.0).child(
                Button::new(queue_btn_label)
                    .variant(ButtonVariant::Neutral)
                    .on_press(move |s: &mut SpotApp| {
                        s.history_queue_filter =
                            cycle_filter(s.history_queue_filter.as_deref(), &queues_cycle);
                    })
                    .build(k),
            ),
        )
        .child(
            el().grow(1.0).min_w(0.0).child(
                TextInput::new(&s.history_search_edit)
                    .placeholder("Search map or player…")
                    .on_edit(|s: &mut SpotApp| &mut s.history_search_edit)
                    .build(k),
            ),
        );

    let list_body = if s.recorded_matches.is_empty() {
        col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .padding(m.page_inset)
            .child(
                text("No matches recorded yet. Keep Spot open while you play.")
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
    } else if filtered.is_empty() {
        row()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .padding(m.page_inset)
            .justify_between()
            .center_y()
            .child(
                text("No matches fit these filters.")
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
            .child(
                Button::new("Clear filters")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut SpotApp| {
                        s.history_account_filter = None;
                        s.history_queue_filter = None;
                        s.history_search_edit = TextEdit::default();
                    })
                    .build(k),
            )
    } else {
        let mut card = col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .clip_soft(0.0);
        for (idx, rec) in filtered.iter().enumerate() {
            if idx > 0 {
                card = card.child(el().h(0.5).mx(10.0).fill(k.c.border_muted));
            }
            card = card.child(recorded_match_row(s, rec, k));
        }
        card
    };

    col()
        .key("match-history-root")
        .grow(1.0)
        .min_h(0.0)
        .padding(m.page_inset)
        .gap(m.group_gap)
        .child(
            col()
                .max_w(820.0)
                .grow(1.0)
                .min_h(0.0)
                .gap(m.group_gap)
                .child(toolbar)
                .child(
                    col()
                        .key("match-history-scroll")
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec::default())
                        .child(list_body),
                ),
        )
}

fn recorded_match_row(s: &SpotApp, rec: &RecordedMatch, k: &Kit) -> El {
    let map_name = s
        .resolve_map_name(&rec.map_id)
        .unwrap_or_else(|| "Unknown".to_string());
    let q_label = queue_label(s, rec);
    let rel_time = format_relative_time(rec.started_at);
    let subline = if q_label.is_empty() {
        rel_time
    } else {
        format!("{q_label} · {rel_time}")
    };

    // 48×32 map cover thumbnail or subtle abbreviation badge.
    let map_cell = if let Some(img) = s.map_image(&rec.map_id) {
        el().w(48.0)
            .h(32.0)
            .radius(k.radius.sm)
            .clip_rounded(k.radius.sm)
            .fill(k.c.layer_02)
            .border(0.5, k.c.border_muted)
            .pixels_fit(img.pixels(), SurfaceFit::Fill)
    } else {
        let abbr: String = map_name.chars().take(3).collect::<String>().to_uppercase();
        el().w(48.0)
            .h(32.0)
            .center_y()
            .child(Badge::new(abbr).variant(BadgeVariant::Subtle).build(k))
    };

    let result_cell = if rec.finalized && rec.outcome != MatchOutcome::Unknown {
        el().w(22.0).center_y().child(outcome_chip(rec.outcome, k))
    } else {
        el().w(22.0)
            .center_y()
            .child(text("—").font(tabular_style(k, 12.0)).color(k.c.text_faint))
    };

    let score_str = if rec.is_ffa {
        "—".to_string()
    } else {
        match (rec.ally_rounds, rec.enemy_rounds) {
            (Some(a), Some(e)) => format!("{a}–{e}"),
            _ => "—".to_string(),
        }
    };

    let kda_str = match (rec.self_kills, rec.self_deaths, rec.self_assists) {
        (Some(ki), Some(de), Some(asst)) => format!("{ki} / {de} / {asst}"),
        _ if !rec.finalized => "Pending".to_string(),
        _ => "—".to_string(),
    };

    let account_str = if rec.self_riot_id.is_empty() {
        "—".to_string()
    } else {
        rec.self_riot_id.clone()
    };

    let key = match_key(rec);
    let key_press = key.clone();

    row()
        .key(format!("rec-match-{key}"))
        .h(52.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .hover(k.c.hover)
        .on_press(move |s: &mut SpotApp| {
            s.selected_recorded_match = Some(key_press.clone());
        })
        .child(map_cell)
        .child(result_cell)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(map_name)
                        .font(ui_medium_style(k, 13.0))
                        .color(k.c.text_base),
                )
                .child(
                    text(subline)
                        .font(ui_style(k, 11.0))
                        .color(k.c.text_muted),
                ),
        )
        .child(
            el().w(64.0).child(
                text(score_str)
                    .font(tabular_style(k, 13.0))
                    .color(k.c.text_base),
            ),
        )
        .child(
            el().w(30.0)
                .center_y()
                .child(agent_portrait(k, s.agent_image(&rec.self_agent_id), 28.0)),
        )
        .child(
            el().w(88.0).child(
                text(kda_str)
                    .font(tabular_style(k, 12.0))
                    .color(if rec.finalized {
                        k.c.text_base
                    } else {
                        k.c.text_faint
                    }),
            ),
        )
        .child(
            el().w(132.0).child(
                text(account_str)
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_muted),
            ),
        )
}

fn view_match_detail(s: &SpotApp, rec: &RecordedMatch, k: &Kit, m: DensityMetrics) -> El {
    let map_name = s
        .resolve_map_name(&rec.map_id)
        .unwrap_or_else(|| "Unknown Map".to_string());
    let q_label = queue_label(s, rec);
    let local_time = format_local_time(rec.started_at);
    let score_str = if rec.is_ffa {
        None
    } else {
        match (rec.ally_rounds, rec.enemy_rounds) {
            (Some(a), Some(e)) => Some(format!("{a}–{e}")),
            _ => None,
        }
    };

    let mut header_left = row()
        .gap(10.0)
        .center_y()
        .child(
            Button::new("← Back")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut SpotApp| {
                    s.selected_recorded_match = None;
                })
                .build(k),
        )
        .child(
            text(map_name)
                .font(ui_medium_style(k, 15.0))
                .color(k.c.text_base),
        );
    if !q_label.is_empty() {
        header_left = header_left.child(
            text(format!("·  {q_label}"))
                .font(ui_style(k, 12.5))
                .color(k.c.text_muted),
        );
    }
    header_left = header_left.child(
        text(format!("·  {local_time}"))
            .font(ui_style(k, 12.0))
            .color(k.c.text_faint),
    );

    let mut header_right = row().gap(8.0).center_y();
    if rec.finalized && rec.outcome != MatchOutcome::Unknown {
        header_right = header_right.child(outcome_chip(rec.outcome, k));
    }
    if let Some(sc) = score_str {
        header_right = header_right.child(
            text(sc)
                .font(tabular_style(k, 14.0))
                .color(k.c.text_base),
        );
    }

    let header_bar = row()
        .justify_between()
        .center_y()
        .child(header_left)
        .child(header_right);

    let active_players: Vec<&RecordedMatchPlayer> = rec
        .players
        .iter()
        .filter(|p| p.role == ParticipantRole::Player)
        .collect();

    let mut roster_card = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0);

    if active_players.is_empty() {
        roster_card = roster_card.padding(m.page_inset).child(
            text("Roster snapshot unavailable for this recorded match.")
                .font(ui_style(k, 13.0))
                .color(k.c.text_muted),
        );
    } else if rec.is_ffa {
        roster_card = roster_card
            .child(plain_header(&format!("Players ({})", active_players.len()), k, m))
            .child(detail_columns_header(k, m));
        for (idx, p) in active_players.iter().enumerate() {
            if idx > 0 {
                roster_card = roster_card.child(el().h(0.5).mx(m.cell_inset).fill(k.c.border_muted));
            }
            roster_card = roster_card.child(detail_player_row(s, p, k, m));
        }
    } else {
        let ally_side = rec.self_team;
        let enemy_side = match ally_side {
            TeamSide::Blue => TeamSide::Red,
            TeamSide::Red => TeamSide::Blue,
            TeamSide::Unknown => TeamSide::Blue,
        };
        let allies: Vec<&RecordedMatchPlayer> = active_players
            .iter()
            .copied()
            .filter(|p| p.team == ally_side)
            .collect();
        let enemies: Vec<&RecordedMatchPlayer> = active_players
            .iter()
            .copied()
            .filter(|p| p.team != ally_side)
            .collect();

        roster_card = roster_card
            .child(team_header(
                &format!("Allies · {} ({})", ally_side.label(), allies.len()),
                ally_side,
                k,
                m,
            ))
            .child(detail_columns_header(k, m));
        for (idx, p) in allies.iter().enumerate() {
            if idx > 0 {
                roster_card = roster_card.child(el().h(0.5).mx(m.cell_inset).fill(k.c.border_muted));
            }
            roster_card = roster_card.child(detail_player_row(s, p, k, m));
        }

        if !enemies.is_empty() {
            roster_card = roster_card
                .child(el().h(0.5).fill(k.c.border_muted))
                .child(team_header(
                    &format!("Enemies · {} ({})", enemy_side.label(), enemies.len()),
                    enemy_side,
                    k,
                    m,
                ))
                .child(detail_columns_header(k, m));
            for (idx, p) in enemies.iter().enumerate() {
                if idx > 0 {
                    roster_card = roster_card.child(el().h(0.5).mx(m.cell_inset).fill(k.c.border_muted));
                }
                roster_card = roster_card.child(detail_player_row(s, p, k, m));
            }
        }
    }

    col()
        .key("match-detail-scroll")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(m.page_inset)
        .child(
            col()
                .max_w(648.0)
                .gap(m.group_gap)
                .child(header_bar)
                .child(roster_card),
        )
}

fn plain_header(title: &str, k: &Kit, m: DensityMetrics) -> El {
    row()
        .h(28.0)
        .px(m.cell_inset)
        .center_y()
        .fill(k.c.layer_02)
        .child(text(title).font(ui_medium_style(k, 12.0)).color(k.c.text_muted))
}

fn team_header(title: &str, side: TeamSide, k: &Kit, m: DensityMetrics) -> El {
    let accent = match side {
        TeamSide::Blue => blue_team(),
        TeamSide::Red => red_team(),
        TeamSide::Unknown => k.c.border_strong,
    };
    row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(8.0)
        .center_y()
        .fill(k.c.layer_02)
        .child(el().w(3.0).h(12.0).radius(1.5).fill(accent))
        .child(text(title).font(ui_medium_style(k, 12.0)).color(k.c.text_muted))
}

fn detail_columns_header(k: &Kit, m: DensityMetrics) -> El {
    row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(8.0)
        .center_y()
        .child(el().w(36.0).child(text("Agent").font(ui_style(k, 11.0)).color(k.c.text_faint)))
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .child(text("Player").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(el().w(126.0).child(text("Rank").font(ui_style(k, 11.0)).color(k.c.text_faint)))
        .child(el().w(100.0).child(text("K/D/A").font(ui_style(k, 11.0)).color(k.c.text_faint)))
}

fn detail_player_row(s: &SpotApp, p: &RecordedMatchPlayer, k: &Kit, m: DensityMetrics) -> El {
    let selected = s
        .inspector
        .as_ref()
        .is_some_and(|ins| ins.puuid.eq_ignore_ascii_case(&p.puuid));

    let agent_name = s.resolve_agent_name(&p.character_id);
    let proj = ProjectedIdentity::project(
        p.riot_id.as_deref(),
        agent_name.as_deref(),
        p.incognito,
        p.account_level,
        p.hide_account_level,
        s.settings.streamer_mode,
    );

    let mut name_row = row().gap(6.0).center_y();
    if proj.is_masked {
        name_row = name_row
            .child(
                text(&proj.display_name)
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
            .child(icon(&oc_icons::OUTLINE_EYE_SLASH, 13.0).color(k.c.text_faint));
    } else if let Some((name, tag)) = proj.display_name.split_once('#') {
        name_row = name_row.child(
            row()
                .center_y()
                .child(text(name).font(ui_medium_style(k, 13.0)).color(k.c.text_base))
                .child(text(format!("#{tag}")).font(ui_style(k, 12.0)).color(k.c.text_faint)),
        );
    } else {
        name_row = name_row.child(
            text(&proj.display_name)
                .font(ui_medium_style(k, 13.0))
                .color(k.c.text_base),
        );
    }
    if p.is_self {
        name_row = name_row.child(text("You").font(ui_style(k, 11.0)).color(k.c.text_accent));
    }

    let rank_cell = match p.recorded_tier {
        Some(t) if t > 2 => {
            let name = crate::models::tier_full_name(t);
            let short = crate::models::tier_short_name(t);
            row()
                .w(126.0)
                .gap(6.0)
                .center_y()
                .child(rank_icon(k, s.tier_image(t), m.tier_size, short))
                .child(text(name).font(ui_style(k, 12.0)).color(k.c.text_base))
        }
        Some(_) => row()
            .w(126.0)
            .gap(6.0)
            .center_y()
            .child(rank_icon(k, s.tier_image(0), m.tier_size, "—"))
            .child(text("Unranked").font(ui_style(k, 12.0)).color(k.c.text_faint)),
        None => el()
            .w(126.0)
            .child(text("—").font(ui_style(k, 12.0)).color(k.c.text_faint)),
    };

    let kda_str = match (p.kills, p.deaths, p.assists) {
        (Some(ki), Some(de), Some(asst)) => format!("{ki} / {de} / {asst}"),
        _ => "—".to_string(),
    };

    let puuid = p.puuid.clone();
    let mut row_el = row()
        .key(format!("detail-player-{}", p.puuid))
        .min_h(m.roster_row_h)
        .px(m.cell_inset)
        .py(5.0)
        .gap(8.0)
        .center_y()
        .fill(if selected {
            selected_row_bg(k)
        } else {
            Color::TRANSPARENT
        })
        .on_press(move |s: &mut SpotApp| s.open_inspector(puuid.clone()))
        .child(
            el().w(36.0)
                .center_y()
                .child(agent_portrait(k, s.agent_image(&p.character_id), m.portrait_size)),
        )
        .child(el().grow(1.0).min_w(0.0).child(name_row))
        .child(rank_cell)
        .child(
            el().w(100.0)
                .child(text(kda_str).font(tabular_style(k, 12.0)).color(k.c.text_muted)),
        );
    if !selected {
        row_el = row_el.hover(k.c.hover);
    }
    row_el
}

fn queue_label(s: &SpotApp, rec: &RecordedMatch) -> String {
    s.catalog.queue_display_name(&rec.queue_id, "", false)
}

fn cycle_filter(current: Option<&str>, options: &[String]) -> Option<String> {
    if options.is_empty() {
        return None;
    }
    match current {
        None => Some(options[0].clone()),
        Some(cur) => {
            if let Some(pos) = options.iter().position(|o| o == cur) {
                if pos + 1 < options.len() {
                    Some(options[pos + 1].clone())
                } else {
                    None
                }
            } else {
                None
            }
        }
    }
}

fn format_relative_time(ts: i64) -> String {
    let now = Utc::now().timestamp();
    let diff = (now - ts).max(0);
    if diff < 60 {
        "Just now".to_string()
    } else if diff < 3_600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3_600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}

fn format_local_time(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.with_timezone(&Local).format("%b %d, %H:%M").to_string())
        .unwrap_or_else(|| "—".to_string())
}
