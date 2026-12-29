use rune::{Color, El, ScrollSpec, col, el, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit};

use crate::models::{GamePhase, MatchOutcome, ProjectedIdentity, RankInfo, TeamSide};
use crate::riot::RosterPlayer;
use crate::ui::state::{Route, SpotApp};
use crate::ui::theme::{DensityMetrics, blue_team, rank_swatch_color, red_team, selected_row_bg};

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
        None => "Spot connects automatically in the background when Riot Client and VALORANT start."
            .to_string(),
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
        .gap(12.0)
        .child(
            text("Live Match")
                .font(rune::TextStyle { size: 20.0, line_height: (20.0 * 1.38), ..k.ty.ui })
                .color(k.c.text_base),
        )
        .child(
            col()
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_muted)
                .radius(8.0)
                .padding(m.page_inset)
                .gap(10.0)
                .child(text(title).font(rune::TextStyle { size: 15.0, line_height: (15.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                .child(text(subtitle).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted))
                .child(actions),
        )
}

fn view_menu(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    let is_postgame = s.phase == GamePhase::PostGame;
    let alias = s
        .self_riot_id
        .as_deref()
        .unwrap_or("Connected Account");

    let rank_line = match &s.self_current_rank {
        Some(r) if !r.is_unranked() => match r.rr {
            Some(rr) => format!("{} · {} RR", r.tier_name(), rr),
            None => r.tier_name().to_string(),
        },
        Some(_) => "Unranked".to_string(),
        None => "Rank unavailable".to_string(),
    };
    let peak_line = match &s.self_peak_rank {
        Some(p) => format!("Peak {}", p.tier_name()),
        None => "Peak —".to_string(),
    };
    let level_line = match s.self_level {
        Some(lvl) => format!("Level {lvl}"),
        None => "Level —".to_string(),
    };

    let mut streak = row().gap(6.0).center_y();
    if s.self_recent_matches.is_empty() {
        streak = streak.child(
            text("Open profile to load recent games")
                .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                .color(k.c.text_faint),
        );
    } else {
        streak = streak.child(text("Recent").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint));
        for mt in s.self_recent_matches.iter().take(10) {
            streak = streak.child(outcome_chip(mt.outcome, k));
        }
    }

    let self_puuid = s.self_puuid.clone();
    let self_card = col()
        .key("self-summary-card")
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .radius(8.0)
        .padding(m.page_inset)
        .gap(10.0)
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    row()
                        .gap(12.0)
                        .center_y()
                        .child(text(alias).font(rune::TextStyle { size: 16.0, line_height: (16.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                        .child(rank_pill(s.self_current_rank.as_ref(), &rank_line, k)),
                )
                .child(text(peak_line).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted)),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(text(level_line).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))
                .child(streak),
        );

    let last_match_section = if is_postgame {
        col()
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_muted)
            .radius(8.0)
            .padding(m.page_inset)
            .gap(6.0)
            .child(text("Finalizing match…").font(rune::TextStyle { size: 14.0, line_height: (14.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
            .child(
                text("Caching match details and refreshing competitive rank.")
                    .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                    .color(k.c.text_muted),
            )
    } else if let Some(last) = s.self_recent_matches.first() {
        let map = s
            .resolve_map_name(&last.map_id)
            .unwrap_or_else(|| "Unknown map".to_string());
        let agent = s
            .resolve_agent_name(&last.agent_id)
            .unwrap_or_else(|| "Agent".to_string());
        let score_str = match (last.ally_rounds, last.enemy_rounds) {
            (Some(a), Some(e)) => format!("{a}–{e}"),
            _ => "—".to_string(),
        };
        let kda = format!("{}/{}/{}", last.kills, last.deaths, last.assists);
        let open_puuid = self_puuid.clone();

        row()
            .key("last-match-card")
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_muted)
            .radius(8.0)
            .padding(m.page_inset)
            .justify_between()
            .center_y()
            .child(
                row()
                    .gap(14.0)
                    .center_y()
                    .child(text("Last match").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))
                    .child(outcome_chip(last.outcome, k))
                    .child(text(map).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                    .child(text(score_str).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                    .child(text(agent).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted))
                    .child(text(kda).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted)),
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
            .border(1.0, k.c.border_muted)
            .radius(8.0)
            .padding(m.page_inset)
            .child(
                text("Queue into a match to see teammates in Agent Select and all 10 players in-game.")
                    .font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui })
                    .color(k.c.text_muted),
            )
    };

    col()
        .gap(m.group_gap)
        .child(text("Live Match").font(rune::TextStyle { size: 20.0, line_height: (20.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
        .child(self_card)
        .child(last_match_section)
}

fn view_pregame(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    let Some(lm) = &s.live_match else {
        return view_menu(s, k, m);
    };

    let enemy_pill = match lm.enemy_lock_count {
        Some((locked, total)) => format!("Enemies locked: {locked}/{total}"),
        None => "Enemy locks unavailable".to_string(),
    };

    let mut table = col()
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .radius(8.0)
        .child(roster_header_row(k, m));

    for player in &lm.players {
        table = table.child(roster_player_row(s, player, k, m));
    }

    col()
        .gap(m.group_gap)
        .child(
            row()
                .justify_between()
                .center_y()
                .child(text("Allies").font(rune::TextStyle { size: 16.0, line_height: (16.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                .child(
                    Badge::new(enemy_pill)
                        .variant(BadgeVariant::Subtle)
                        .build(k),
                ),
        )
        .child(
            text("Riot hides enemy identities until match load.")
                .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                .color(k.c.text_faint),
        )
        .child(table)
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
        .border(1.0, k.c.border_muted)
        .radius(8.0);

    container = container
        .child(team_section_header("Allies", ally_side, k, m))
        .child(roster_header_row(k, m));
    for p in allies {
        container = container.child(roster_player_row(s, p, k, m));
    }

    container = container
        .child(team_section_header("Enemies", enemy_side, k, m))
        .child(roster_header_row(k, m));
    for p in enemies {
        container = container.child(roster_player_row(s, p, k, m));
    }

    col().gap(m.group_gap).child(container)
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
        .child(el().w(3.0).h(14.0).radius(1.5).fill(side_color))
        .child(text(heading).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted))
}

fn roster_header_row(k: &Kit, m: DensityMetrics) -> El {
    row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(10.0)
        .center_y()
        .border(1.0, k.c.border_muted)
        .child(el().w(148.0).child(text("Agent / State").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)))
        .child(el().grow(1.0).child(text("Player").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)))
        .child(el().w(130.0).child(text("Rank / RR").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)))
        .child(el().w(96.0).child(text("Peak").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)))
        .child(el().w(52.0).child(text("Level").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)))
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
    let has_prev_alias = s.settings.rename_history_enabled
        && p.record
            .as_ref()
            .is_some_and(|r| !r.previous_aliases.is_empty());

    let mut name_row = row().gap(6.0).center_y().child(
        text(if p.is_self {
            format!("{} · You", proj.display_name)
        } else {
            proj.display_name.clone()
        })
        .font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui })
        .color(k.c.text_base),
    );
    if proj.is_masked {
        name_row = name_row.child(
            Badge::new("Masked")
                .variant(BadgeVariant::Subtle)
                .build(k),
        );
    }
    if has_prev_alias {
        name_row = name_row.child(
            Badge::new("Alias")
                .variant(BadgeVariant::Accent)
                .build(k),
        );
    }
    if dodge.is_some() {
        name_row = name_row.child(
            Badge::new("Dodge List")
                .variant(BadgeVariant::Warning)
                .build(k),
        );
    }

    let mut identity_col = col().grow(1.0).gap(2.0).child(name_row);
    if let Some(d) = dodge
        && proj.can_show_note
        && !d.note.is_empty()
    {
        identity_col = identity_col.child(
            text(format!("Flag · {}", d.note))
                .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                .color(k.c.warning.fg),
        );
    }

    let rank_cell = if p.mmr_loading && p.current_rank.is_none() {
        el().w(130.0)
            .child(text("Loading…").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))
    } else if let Some(r) = &p.current_rank {
        let label = if r.is_unranked() {
            "Unranked".to_string()
        } else if let Some(rr) = r.rr {
            format!("{}  {rr}", r.short_name())
        } else {
            r.short_name().to_string()
        };
        el().w(130.0).child(rank_pill(Some(r), &label, k))
    } else {
        el().w(130.0).child(text("—").font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))
    };

    let peak_cell = if let Some(pk) = &p.peak_rank {
        el().w(96.0).child(rank_pill(Some(pk), pk.short_name(), k))
    } else {
        el().w(96.0).child(text("—").font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))
    };

    let level_text = match proj.visible_level {
        Some(lvl) => lvl.to_string(),
        None => "—".to_string(),
    };

    let puuid = p.puuid.clone();
    let row_bg = if selected {
        selected_row_bg()
    } else {
        Color::TRANSPARENT
    };

    row()
        .key(format!("roster-{}", p.puuid))
        .min_h(m.roster_row_h)
        .px(m.cell_inset)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .fill(row_bg)
        .on_press(move |s: &mut SpotApp| {
            s.open_inspector(puuid.clone());
        })
        .child(
            row()
                .w(148.0)
                .gap(8.0)
                .center_y()
                .child(
                    text(agent_name.unwrap_or_else(|| "—".to_string()))
                        .font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui })
                        .color(k.c.text_base),
                )
                .child(
                    text(p.selection_state.label())
                        .font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui })
                        .color(k.c.text_faint),
                ),
        )
        .child(identity_col)
        .child(rank_cell)
        .child(peak_cell)
        .child(el().w(52.0).child(text(level_text).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted)))
}

pub fn rank_pill(rank: Option<&RankInfo>, label: &str, k: &Kit) -> El {
    let swatch = rank.and_then(|r| rank_swatch_color(r.tier));
    let mut r = row().gap(6.0).center_y();
    if let Some(color) = swatch {
        r = r.child(el().w(8.0).h(8.0).radius(4.0).fill(color));
    }
    r.child(text(label).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
}

pub fn outcome_chip(outcome: MatchOutcome, k: &Kit) -> El {
    let (bg, fg, border) = match outcome {
        MatchOutcome::Win => (k.c.success.bg, k.c.success.fg, k.c.success.border),
        MatchOutcome::Loss => (k.c.danger.bg, k.c.danger.fg, k.c.danger.border),
        MatchOutcome::Draw => (k.c.info.bg, k.c.info.fg, k.c.info.border),
        MatchOutcome::Unknown => (k.c.layer_02, k.c.text_faint, k.c.border_muted),
    };
    el().px(6.0)
        .py(2.0)
        .radius(4.0)
        .fill(bg)
        .border(1.0, border)
        .child(text(outcome.short_label()).font(rune::TextStyle { size: 11.0, line_height: (11.0 * 1.38), ..k.ty.ui }).color(fg))
}
