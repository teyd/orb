use rune::{Color, El, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{GamePhase, MatchOutcome, ProjectedIdentity, SelectionState, TeamSide};
use crate::riot::RosterPlayer;
use crate::ui::state::{Route, SpotApp};
use crate::ui::theme::{
    DensityMetrics, ICON_FLAG, agent_portrait, blue_team, lock_glyph, rank_icon, red_team,
    selected_row_bg, tabular_style, ui_medium_style, ui_style,
};

pub fn view_live_match(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    let content = match &s.phase {
        GamePhase::WaitingForRiot => view_waiting(s, k, m, None),
        GamePhase::WaitingForValorant { local_alias } => {
            view_waiting(s, k, m, local_alias.as_deref())
        }
        GamePhase::Menu | GamePhase::PostGame => view_menu(s, k, m),
        GamePhase::PreGame => view_pregame(s, k, m),
        GamePhase::InGame => view_ingame(s, k, m),
    };

    col()
        .key("live-match-scroll")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(m.page_inset)
        .gap(m.group_gap)
        .child(content)
}

fn view_waiting(s: &SpotApp, k: &Kit, m: DensityMetrics, local_alias: Option<&str>) -> El {
    let title = if local_alias.is_some() {
        "Waiting for VALORANT"
    } else {
        "Waiting for Riot Client"
    };
    let subtitle = match local_alias {
        Some(alias) => format!(
            "Signed in as {alias}. Launch VALORANT to automatically track Agent Select and live matches."
        ),
        None => "Spot connects automatically when Riot Client and VALORANT start.".to_string(),
    };

    let mut actions = row().gap(8.0).child(
        Button::new("Players / History")
            .variant(ButtonVariant::Neutral)
            .on_press(|s: &mut SpotApp| s.route = Route::PlayersHistory)
            .build(k),
    );
    if s.settings.dodge_list_enabled {
        actions = actions.child(
            Button::new("Dodge List")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut SpotApp| s.route = Route::DodgeList)
                .build(k),
        );
    }

    col()
        .key("waiting-card")
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .padding(m.page_inset)
        .gap(10.0)
        .child(text(title).font(ui_medium_style(k, 15.0)).color(k.c.text_base))
        .child(text(subtitle).font(ui_style(k, 13.0)).color(k.c.text_muted))
        .child(actions)
}

fn view_menu(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    let is_postgame = s.phase == GamePhase::PostGame;
    let alias = s.self_riot_id.as_deref().unwrap_or("Connected Account");

    let cur_rank_el = match &s.self_current_rank {
        Some(r) if !r.is_unranked() => {
            let rr_label = match r.rr {
                Some(rr) => format!("{} · {rr} RR", r.tier_name()),
                None => r.tier_name().to_string(),
            };
            row()
                .gap(8.0)
                .center_y()
                .child(rank_icon(k, s.tier_image(r.tier), m.tier_size, r.short_name()))
                .child(text(rr_label).font(tabular_style(k, 13.0)).color(k.c.text_base))
        }
        Some(_) => row()
            .gap(8.0)
            .center_y()
            .child(rank_icon(k, s.tier_image(0), m.tier_size, "—"))
            .child(text("Unranked").font(ui_style(k, 13.0)).color(k.c.text_muted)),
        None => text("Rank unavailable").font(ui_style(k, 13.0)).color(k.c.text_faint),
    };

    let peak_el = match &s.self_peak_rank {
        Some(p) => row()
            .gap(6.0)
            .center_y()
            .child(text("Peak").font(ui_style(k, 12.0)).color(k.c.text_faint))
            .child(rank_icon(k, s.tier_image(p.tier), m.tier_size, p.short_name()))
            .child(text(p.tier_name()).font(ui_style(k, 13.0)).color(k.c.text_muted)),
        None => text("Peak —").font(ui_style(k, 12.0)).color(k.c.text_faint),
    };

    let level_line = match s.self_level {
        Some(lvl) => format!("Level {lvl}"),
        None => "Level —".to_string(),
    };

    let mut streak = row().gap(5.0).center_y();
    if s.self_recent_matches.is_empty() {
        streak = streak.child(
            text("Open profile to load recent games")
                .font(ui_style(k, 12.0))
                .color(k.c.text_faint),
        );
    } else {
        streak = streak.child(text("Recent").font(ui_style(k, 12.0)).color(k.c.text_faint));
        for mt in s.self_recent_matches.iter().take(10) {
            streak = streak.child(outcome_chip(mt.outcome, k));
        }
    }

    let self_puuid = s.self_puuid.clone();
    let self_card = col()
        .key("self-summary-card")
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .padding(m.page_inset)
        .gap(12.0)
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    row()
                        .gap(14.0)
                        .center_y()
                        .child(text(alias).font(ui_medium_style(k, 16.0)).color(k.c.text_base))
                        .child(cur_rank_el),
                )
                .child(peak_el),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(text(level_line).font(tabular_style(k, 12.0)).color(k.c.text_faint))
                .child(streak),
        );

    let last_match_section = if is_postgame {
        col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .padding(m.page_inset)
            .gap(4.0)
            .child(
                text("Finalizing match…")
                    .font(ui_medium_style(k, 14.0))
                    .color(k.c.text_base),
            )
            .child(
                text("Caching match details and refreshing competitive rank.")
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_muted),
            )
    } else if let Some(last) = s.self_recent_matches.first() {
        let map = s
            .resolve_map_name(&last.map_id)
            .unwrap_or_else(|| "Unknown map".to_string());
        let score_str = match (last.ally_rounds, last.enemy_rounds) {
            (Some(a), Some(e)) => format!("{a}–{e}"),
            _ => "—".to_string(),
        };
        let kda = format!("{}/{}/{}", last.kills, last.deaths, last.assists);
        let open_puuid = self_puuid.clone();

        row()
            .key("last-match-card")
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .px(m.page_inset)
            .py(10.0)
            .justify_between()
            .center_y()
            .child(
                row()
                    .gap(12.0)
                    .center_y()
                    .child(text("Last match").font(ui_style(k, 12.0)).color(k.c.text_faint))
                    .child(agent_portrait(k, s.agent_image(&last.agent_id), 26.0))
                    .child(outcome_chip(last.outcome, k))
                    .child(text(map).font(ui_medium_style(k, 13.0)).color(k.c.text_base))
                    .child(text(score_str).font(tabular_style(k, 13.0)).color(k.c.text_base))
                    .child(text(kda).font(tabular_style(k, 13.0)).color(k.c.text_muted)),
            )
            .child(
                Button::new("Open")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut SpotApp| {
                        if let Some(puuid) = open_puuid.clone() {
                            s.open_inspector(puuid);
                        }
                    })
                    .build(k),
            )
    } else {
        col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .padding(m.page_inset)
            .child(
                text("Queue into a match to see teammates in Agent Select and all 10 players in-game.")
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
    };

    col()
        .gap(m.group_gap)
        .child(self_card)
        .child(last_match_section)
}

fn view_pregame(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    let Some(lm) = &s.live_match else {
        return view_menu(s, k, m);
    };

    let enemy_pill = match lm.enemy_lock_count {
        Some((locked, total)) => format!("Enemy locks {locked}/{total}"),
        None => "Enemy locks unavailable".to_string(),
    };

    let mut table = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0)
        .child(roster_header_row(k, m));

    for (idx, player) in lm.players.iter().enumerate() {
        if idx > 0 {
            table = table.child(row_divider(k, m.cell_inset));
        }
        table = table.child(roster_player_row(s, player, k, m));
    }

    col()
        .gap(m.group_gap)
        .child(
            row()
                .justify_between()
                .center_y()
                .child(text("Allies").font(ui_medium_style(k, 14.0)).color(k.c.text_base))
                .child(
                    Badge::new(enemy_pill)
                        .variant(BadgeVariant::Subtle)
                        .build(k),
                ),
        )
        .child(table)
        .child(
            text("Enemy identities appear when the match loads.")
                .font(ui_style(k, 12.0))
                .color(k.c.text_faint),
        )
}

fn view_ingame(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    let Some(lm) = &s.live_match else {
        return view_menu(s, k, m);
    };

    let ally_side = lm.self_team;
    let enemy_side = match ally_side {
        TeamSide::Blue => TeamSide::Red,
        TeamSide::Red => TeamSide::Blue,
        TeamSide::Unknown => TeamSide::Unknown,
    };

    let allies: Vec<&RosterPlayer> = lm.players.iter().filter(|p| p.team == ally_side).collect();
    let enemies: Vec<&RosterPlayer> = lm.players.iter().filter(|p| p.team != ally_side).collect();

    let mut container = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0);

    container = container
        .child(team_section_header("Allies", ally_side, k, m))
        .child(roster_header_row(k, m));
    for (idx, p) in allies.iter().enumerate() {
        if idx > 0 {
            container = container.child(row_divider(k, m.cell_inset));
        }
        container = container.child(roster_player_row(s, p, k, m));
    }

    container = container
        .child(row_divider(k, 0.0))
        .child(team_section_header("Enemies", enemy_side, k, m))
        .child(roster_header_row(k, m));
    for (idx, p) in enemies.iter().enumerate() {
        if idx > 0 {
            container = container.child(row_divider(k, m.cell_inset));
        }
        container = container.child(roster_player_row(s, p, k, m));
    }

    col().gap(m.group_gap).child(container)
}

fn row_divider(k: &Kit, inset: f32) -> El {
    el().h(0.5).mx(inset).fill(k.c.border_muted)
}

fn team_section_header(label: &str, side: TeamSide, k: &Kit, m: DensityMetrics) -> El {
    let side_color = match side {
        TeamSide::Blue => blue_team(),
        TeamSide::Red => red_team(),
        TeamSide::Unknown => k.c.border_strong,
    };
    let heading = format!("{label} · {}", side.label());
    row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(8.0)
        .center_y()
        .fill(k.c.layer_02)
        .child(el().w(3.0).h(12.0).radius(1.5).fill(side_color))
        .child(text(heading).font(ui_medium_style(k, 12.0)).color(k.c.text_muted))
}

fn roster_header_row(k: &Kit, m: DensityMetrics) -> El {
    row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(10.0)
        .center_y()
        .child(
            el().w(62.0)
                .child(text("Agent").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().grow(1.0)
                .child(text("Player").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(116.0)
                .child(text("Current").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(56.0)
                .child(text("Peak").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(44.0)
                .child(text("Lvl").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
}

fn roster_player_row(s: &SpotApp, p: &RosterPlayer, k: &Kit, m: DensityMetrics) -> El {
    let selected = s
        .inspector
        .as_ref()
        .is_some_and(|ins| ins.puuid.eq_ignore_ascii_case(&p.puuid));

    let agent_name = s.resolve_agent_name(&p.character_id);
    let riot_id = p.record.as_ref().map(|r| r.riot_id());
    let proj = ProjectedIdentity::project(
        riot_id.as_deref(),
        agent_name.as_deref(),
        p.incognito,
        p.account_level,
        p.hide_account_level,
        s.settings.streamer_mode,
    );

    let dodge = if s.settings.dodge_list_enabled {
        p.record.as_ref().and_then(|r| r.dodge.as_ref())
    } else {
        None
    };

    // Agent portrait + 12px Lock / Unlock icon (no agent text label in this column!)
    let agent_cell = row()
        .w(62.0)
        .gap(6.0)
        .center_y()
        .child(agent_portrait(
            k,
            s.agent_image(&p.character_id),
            m.portrait_size,
        ))
        .child(lock_glyph(
            k,
            p.selection_state == SelectionState::Locked,
            p.selection_state == SelectionState::Choosing,
        ));

    // Player identity: Name in medium, #Tag in muted; Streamer Mode uses subtle eye-slash icon (no pill).
    let mut name_row = row().gap(6.0).center_y();
    if proj.is_masked {
        name_row = name_row
            .child(
                text(&proj.display_name)
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
            .child(icon(&oc_icons::OUTLINE_EYE_SLASH, 13.0).color(k.c.text_faint));
    } else if let Some((name_part, tag_part)) = proj.display_name.split_once('#') {
        name_row = name_row.child(
            row()
                .center_y()
                .child(
                    text(name_part)
                        .font(ui_medium_style(k, 13.0))
                        .color(k.c.text_base),
                )
                .child(
                    text(format!("#{tag_part}"))
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_faint),
                ),
        );
    } else {
        name_row = name_row.child(
            text(&proj.display_name)
                .font(ui_medium_style(k, 13.0))
                .color(k.c.text_base),
        );
    }

    if p.is_self {
        name_row = name_row.child(
            text("You")
                .font(ui_style(k, 11.0))
                .color(k.c.text_faint),
        );
    }

    // Simplified Dodge List indicator: crisp 14px amber FLAG icon + optional inline note (no reason/pills)
    if let Some(d) = dodge {
        name_row = name_row.child(icon(&ICON_FLAG, 14.0).color(k.c.warning.fg));
        if proj.can_show_note && !d.note.is_empty() {
            name_row = name_row.child(
                text(&d.note)
                    .font(ui_style(k, 12.0))
                    .color(k.c.warning.fg),
            );
        }
    }

    // Current Rank PNG icon + tabular RR
    let current_cell = if p.mmr_loading && p.current_rank.is_none() {
        el().w(116.0)
            .child(text("…").font(ui_style(k, 12.0)).color(k.c.text_faint))
    } else if let Some(r) = &p.current_rank {
        if r.is_unranked() {
            row()
                .w(116.0)
                .gap(6.0)
                .center_y()
                .child(rank_icon(k, s.tier_image(0), m.tier_size, "—"))
                .child(text("Unranked").font(ui_style(k, 12.0)).color(k.c.text_faint))
        } else {
            let rr_str = r
                .rr
                .map(|rr| format!("{rr} RR"))
                .unwrap_or_else(|| r.short_name().to_string());
            row()
                .w(116.0)
                .gap(6.0)
                .center_y()
                .child(rank_icon(k, s.tier_image(r.tier), m.tier_size, r.short_name()))
                .child(text(rr_str).font(tabular_style(k, 12.0)).color(k.c.text_base))
        }
    } else {
        el().w(116.0)
            .child(text("—").font(ui_style(k, 12.0)).color(k.c.text_faint))
    };

    // Peak Rank PNG icon alone (clean & scannable)
    let peak_cell = if let Some(pk) = &p.peak_rank {
        el().w(56.0)
            .center_y()
            .child(rank_icon(k, s.tier_image(pk.tier), m.tier_size, pk.short_name()))
    } else {
        el().w(56.0)
            .child(text("—").font(ui_style(k, 12.0)).color(k.c.text_faint))
    };

    let level_text = match proj.visible_level {
        Some(lvl) => lvl.to_string(),
        None => "—".to_string(),
    };

    let puuid = p.puuid.clone();
    let row_bg = if selected {
        selected_row_bg(k)
    } else {
        Color::TRANSPARENT
    };

    row()
        .key(format!("roster-{}", p.puuid))
        .min_h(m.roster_row_h)
        .px(m.cell_inset)
        .py(5.0)
        .gap(10.0)
        .center_y()
        .fill(row_bg)
        .hover(k.c.hover)
        .on_press(move |s: &mut SpotApp| {
            s.open_inspector(puuid.clone());
        })
        .child(agent_cell)
        .child(el().grow(1.0).child(name_row))
        .child(current_cell)
        .child(peak_cell)
        .child(
            el().w(44.0).child(
                text(level_text)
                    .font(tabular_style(k, 12.0))
                    .color(k.c.text_muted),
            ),
        )
}

pub fn outcome_chip(outcome: MatchOutcome, k: &Kit) -> El {
    let (bg, fg, border) = match outcome {
        MatchOutcome::Win => (k.c.success.bg, k.c.success.fg, k.c.success.border),
        MatchOutcome::Loss => (k.c.danger.bg, k.c.danger.fg, k.c.danger.border),
        MatchOutcome::Draw => (k.c.info.bg, k.c.info.fg, k.c.info.border),
        MatchOutcome::Unknown => (k.c.layer_02, k.c.text_faint, k.c.border_muted),
    };
    el().w(22.0)
        .h(20.0)
        .center_y()
        .px(6.0)
        .radius(k.radius.sm)
        .fill(bg)
        .border(0.5, border)
        .child(text(outcome.short_label()).font(ui_medium_style(k, 11.0)).color(fg))
}
