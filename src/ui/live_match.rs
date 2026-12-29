use rune::{Color, El, ScrollSpec, SurfaceFit, col, el, icon, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{GamePhase, MatchOutcome, MatchSummary, ParticipantRole, ProjectedIdentity, TeamSide};
use crate::riot::{RiotCommand, RosterPlayer};
use crate::ui::state::{AppState, Route};
use crate::ui::theme::{
    DensityMetrics, ICON_FLAG, ICON_LIVE, agent_portrait, agent_portrait_pregame, blue_team,
    disconnected_state_block, rank_icon, red_team, selected_row_bg, tabular_style, ui_medium_style,
    ui_style,
};

pub fn view_live_match(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let content = match &s.phase {
        GamePhase::WaitingForRiot => disconnected_state_block(
            k,
            &ICON_LIVE,
            "Riot Client isn’t connected",
            "Sign in to Riot Client and launch VALORANT. Orb detects your match automatically.",
            vec![
                Button::new("Open Riot Client")
                    .variant(ButtonVariant::Contrast)
                    .on_press(|s: &mut AppState| {
                        if let Some(tx) = &s.cmd_tx {
                            let _ = tx.send(RiotCommand::LaunchRiotClient);
                        }
                    })
                    .build(k),
                Button::new("Match History")
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut AppState| s.route = Route::MatchHistory)
                    .build(k),
            ],
        ),
        GamePhase::WaitingForValorant { local_alias } => {
            let hint = local_alias.as_ref().map_or_else(
                || "Launch VALORANT to track your next match. Friends and local history are ready.".to_string(),
                |alias| format!("Signed in as {alias}. Launch VALORANT to track your next match."),
            );
            disconnected_state_block(
                k,
                &ICON_LIVE,
                "VALORANT isn’t running",
                &hint,
                vec![
                    Button::new("Match History")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut AppState| s.route = Route::MatchHistory)
                        .build(k),
                    Button::new("Friends")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| {
                            s.route = Route::Friends;
                            s.request_friends();
                        })
                        .build(k),
                ],
            )
        }
        GamePhase::Menu | GamePhase::PostGame | GamePhase::InQueue { .. } => view_menu(s, k, m),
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

fn view_menu(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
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

    let streak = if s.self_recent_matches.is_empty() {
        text("Open profile to load recent games")
            .font(ui_style(k, 12.0))
            .color(k.c.text_faint)
    } else {
        outcome_strip(&s.self_recent_matches[..s.self_recent_matches.len().min(10)], k)
    };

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
                    .child(outcome_mark(last.outcome, k))
                    .child(agent_portrait(k, s.agent_image(&last.agent_id), 26.0))
                    .child(text(map).font(ui_medium_style(k, 13.0)).color(k.c.text_base))
                    .child(text(score_str).font(tabular_style(k, 13.0)).color(k.c.text_base))
                    .child(text(kda).font(tabular_style(k, 13.0)).color(k.c.text_muted)),
            )
            .child(
                Button::new("Open")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppState| {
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

    let mut root = col().gap(m.group_gap);

    if let GamePhase::InQueue {
        queue_id,
        party_size,
    } = &s.phase
    {
        let queue_name = s.catalog.queue_display_name(queue_id, "", false);
        let title = if queue_name.is_empty() {
            "Searching for Match…".to_string()
        } else {
            format!("In Queue · {queue_name}")
        };
        let party_label = party_size
            .map(|(sz, max)| format!("Party {sz}/{max}"))
            .unwrap_or_else(|| "Matchmaking".to_string());
        root = root.child(
            row()
                .key("in-queue-banner")
                .fill(k.c.info.bg)
                .border(0.5, k.c.info.border)
                .radius(k.radius.lg)
                .px(m.page_inset)
                .py(12.0)
                .justify_between()
                .center_y()
                .child(
                    col()
                        .gap(2.0)
                        .child(text(title).font(ui_medium_style(k, 14.0)).color(k.c.info.fg))
                        .child(
                            text("Agent Select will appear here automatically once a match is found.")
                                .font(ui_style(k, 12.0))
                                .color(k.c.text_muted),
                        ),
                )
                .child(
                    Badge::new(party_label)
                        .variant(BadgeVariant::Accent)
                        .build(k),
                ),
        );
    }

    root.child(self_card).child(last_match_section)
}

fn view_map_banner(
    s: &AppState,
    map_id: &str,
    queue_label: &str,
    server: &str,
    right_badge: Option<String>,
    k: &Kit,
) -> El {
    let map_name = s
        .resolve_map_name(map_id)
        .unwrap_or_else(|| "Unknown Map".to_string());
    let mut meta_parts: Vec<&str> = Vec::new();
    if !queue_label.is_empty() {
        meta_parts.push(queue_label);
    }
    if !server.is_empty() {
        meta_parts.push(server);
    }
    let meta = meta_parts.join("  ·  ");

    let mut overlay = row()
        .grow(1.0)
        .h(76.0)
        .px(18.0)
        .fill(Color::srgb(0x09090B).alpha(0.68))
        .justify_between()
        .center_y()
        .child(
            col()
                .gap(3.0)
                .child(
                    text(map_name)
                        .font(ui_medium_style(k, 18.0))
                        .color(k.c.text_base),
                )
                .child(
                    text(meta)
                        .font(ui_style(k, 12.5))
                        .color(k.c.text_muted),
                ),
        );

    if let Some(badge) = right_badge {
        overlay = overlay.child(Badge::new(badge).variant(BadgeVariant::Subtle).build(k));
    }

    let mut banner = el()
        .key("map-splash-banner")
        .h(76.0)
        .radius(k.radius.lg)
        .clip_rounded(k.radius.lg)
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_base)
        .child(overlay);

    if let Some(img) = s.map_image(map_id) {
        banner = banner.pixels_fit(img.pixels(), SurfaceFit::Fill);
    }
    banner
}

fn view_pregame(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let Some(lm) = &s.live_match else {
        return view_menu(s, k, m);
    };

    let enemy_pill = match lm.enemy_lock_count {
        Some((locked, total)) => format!("Enemy locks {locked}/{total}"),
        None => "Enemy locks unavailable".to_string(),
    };
    let queue_label = s
        .catalog
        .queue_display_name(&lm.queue_id, &lm.mode_id, lm.is_custom);
    let banner = view_map_banner(
        s,
        &lm.map_id,
        &queue_label,
        &lm.server_label,
        Some(enemy_pill),
        k,
    );

    let mut table = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0)
        .child(plain_section_header(
            &format!("Allies ({})", lm.players.len()),
            k,
            m,
        ))
        .child(roster_header_row(k, m));

    for (idx, player) in lm.players.iter().enumerate() {
        if idx > 0 {
            table = table.child(row_divider(k, m.cell_inset));
        }
        table = table.child(roster_player_row(s, player, true, k, m));
    }

    col()
        .gap(m.group_gap)
        .child(banner)
        .child(table)
        .child(
            text("Enemy identities appear when the match loads.")
                .font(ui_style(k, 12.0))
                .color(k.c.text_faint),
        )
}

fn view_ingame(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let Some(lm) = &s.live_match else {
        return view_menu(s, k, m);
    };

    let queue_label = s
        .catalog
        .queue_display_name(&lm.queue_id, &lm.mode_id, lm.is_custom);
    let banner = view_map_banner(s, &lm.map_id, &queue_label, &lm.server_label, None, k);

    let active_players: Vec<&RosterPlayer> = lm
        .players
        .iter()
        .filter(|p| p.role == ParticipantRole::Player)
        .collect();
    let coaches_and_obs: Vec<&RosterPlayer> = lm
        .players
        .iter()
        .filter(|p| p.role != ParticipantRole::Player)
        .collect();

    let mut container = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0);

    if lm.is_ffa {
        // FFA Deathmatch: unified Players (N) list with no Blue/Red split.
        container = container
            .child(plain_section_header(
                &format!("Players ({})", active_players.len()),
                k,
                m,
            ))
            .child(roster_header_row(k, m));
        for (idx, p) in active_players.iter().enumerate() {
            if idx > 0 {
                container = container.child(row_divider(k, m.cell_inset));
            }
            container = container.child(roster_player_row(s, p, false, k, m));
        }
    } else {
        let ally_side = lm.self_team;
        let (first_label, first_side, second_label, second_side, first_list, second_list) =
            if ally_side != TeamSide::Unknown {
                let enemy_side = match ally_side {
                    TeamSide::Blue => TeamSide::Red,
                    TeamSide::Red => TeamSide::Blue,
                    TeamSide::Unknown => TeamSide::Unknown,
                };
                let allies: Vec<&RosterPlayer> = active_players
                    .iter()
                    .copied()
                    .filter(|p| p.team == ally_side)
                    .collect();
                let enemies: Vec<&RosterPlayer> = active_players
                    .iter()
                    .copied()
                    .filter(|p| p.team != ally_side)
                    .collect();
                (
                    format!("Allies · {} ({})", ally_side.label(), allies.len()),
                    ally_side,
                    format!("Enemies · {} ({})", enemy_side.label(), enemies.len()),
                    enemy_side,
                    allies,
                    enemies,
                )
            } else {
                let red: Vec<&RosterPlayer> = active_players
                    .iter()
                    .copied()
                    .filter(|p| p.team == TeamSide::Red)
                    .collect();
                let blue: Vec<&RosterPlayer> = active_players
                    .iter()
                    .copied()
                    .filter(|p| p.team != TeamSide::Red)
                    .collect();
                (
                    format!("Red ({})", red.len()),
                    TeamSide::Red,
                    format!("Blue ({})", blue.len()),
                    TeamSide::Blue,
                    red,
                    blue,
                )
            };

        container = container
            .child(team_section_header(&first_label, first_side, k, m))
            .child(roster_header_row(k, m));
        for (idx, p) in first_list.iter().enumerate() {
            if idx > 0 {
                container = container.child(row_divider(k, m.cell_inset));
            }
            container = container.child(roster_player_row(s, p, false, k, m));
        }

        if !second_list.is_empty() {
            container = container
                .child(row_divider(k, 0.0))
                .child(team_section_header(&second_label, second_side, k, m))
                .child(roster_header_row(k, m));
            for (idx, p) in second_list.iter().enumerate() {
                if idx > 0 {
                    container = container.child(row_divider(k, m.cell_inset));
                }
                container = container.child(roster_player_row(s, p, false, k, m));
            }
        }
    }

    // Optional Coaches & Observers section for Custom Games.
    if !coaches_and_obs.is_empty() {
        container = container.child(row_divider(k, 0.0)).child(plain_section_header(
            &format!("Coaches & Observers ({})", coaches_and_obs.len()),
            k,
            m,
        ));
        for (idx, p) in coaches_and_obs.iter().enumerate() {
            if idx > 0 {
                container = container.child(row_divider(k, m.cell_inset));
            }
            container = container.child(coach_observer_row(s, p, k, m));
        }
    }

    col()
        .gap(m.group_gap)
        .child(banner)
        .child(container)
}

fn plain_section_header(title: &str, k: &Kit, m: DensityMetrics) -> El {
    row()
        .h(28.0)
        .px(m.cell_inset)
        .center_y()
        .fill(k.c.layer_02)
        .child(text(title).font(ui_medium_style(k, 12.0)).color(k.c.text_muted))
}

fn coach_observer_row(s: &AppState, p: &RosterPlayer, k: &Kit, m: DensityMetrics) -> El {
    let riot_id = s.player_name(&p.puuid, p.record.as_ref().map(|r| r.riot_id()));
    let proj = ProjectedIdentity::project(
        riot_id.as_deref(),
        None,
        p.incognito,
        p.account_level,
        p.hide_account_level,
        s.settings.streamer_mode,
    );
    let role_str = match p.role {
        ParticipantRole::Coach => format!("Coach · {}", p.team.label()),
        ParticipantRole::Observer => "Observer".to_string(),
        ParticipantRole::Player => "Player".to_string(),
    };
    let puuid = p.puuid.clone();
    row()
        .key(format!("staff-{}", p.puuid))
        .min_h(m.dir_row_h)
        .px(m.cell_inset)
        .py(5.0)
        .justify_between()
        .center_y()
        .hover(k.c.hover)
        .on_press(move |s: &mut AppState| s.open_inspector(puuid.clone()))
        .child(
            text(&proj.display_name)
                .font(ui_style(k, 13.0))
                .color(k.c.text_muted),
        )
        .child(Badge::new(role_str).variant(BadgeVariant::Subtle).build(k))
}

fn row_divider(k: &Kit, inset: f32) -> El {
    el().h(0.5).mx(inset).fill(k.c.border_muted)
}

fn team_section_header(heading: &str, side: TeamSide, k: &Kit, m: DensityMetrics) -> El {
    let side_color = match side {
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
        .child(el().w(3.0).h(12.0).radius(1.5).fill(side_color))
        .child(text(heading).font(ui_medium_style(k, 12.0)).color(k.c.text_muted))
}

fn roster_header_row(k: &Kit, m: DensityMetrics) -> El {
    row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(6.0)
        .center_y()
        .child(
            el().w(36.0)
                .child(text("Agent").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(220.0).min_w(128.0).shrink()
                .child(text("Player").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(110.0)
                .child(text("Current rank").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(32.0)
                .child(text("RR").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(106.0)
                .child(text("Peak rank").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(32.0)
                .child(text("Lvl").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
}

fn roster_player_row(
    s: &AppState,
    p: &RosterPlayer,
    is_pregame: bool,
    k: &Kit,
    m: DensityMetrics,
) -> El {
    let selected = s
        .inspector
        .as_ref()
        .is_some_and(|ins| ins.puuid.eq_ignore_ascii_case(&p.puuid));

    let agent_name = s.resolve_agent_name(&p.character_id);
    let riot_id = s.player_name(&p.puuid, p.record.as_ref().map(|r| r.riot_id()));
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

    // Agent portrait: in PREGAME show clean opacity/border lock state; in INGAME zero lock indicator.
    let portrait = if is_pregame {
        agent_portrait_pregame(k, s.agent_image(&p.character_id), m.portrait_size, p.selection_state)
    } else {
        agent_portrait(k, s.agent_image(&p.character_id), m.portrait_size)
    };
    let agent_cell = el().w(36.0).center_y().child(portrait);

    // Fixed 220px Player cell with native `.truncate()` ellipsis on long names.
    let mut name_row = row().w(220.0).min_w(128.0).shrink().gap(5.0).center_y().clip_soft(0.0);
    if proj.is_masked {
        name_row = name_row
            .child(
                text(&proj.display_name)
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
            .child(icon(&oc_icons::OUTLINE_EYE_SLASH, 13.0).color(k.c.text_faint));
    } else if let Some((name_part, tag_part)) = proj.display_name.split_once('#') {
        name_row = name_row.child(
            row()
                .min_w(0.0)
                .shrink()
                .center_y()
                .child(
                    text(name_part)
                        .min_w(0.0)
                        .shrink()
                        .truncate()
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
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(ui_medium_style(k, 13.0))
                .color(k.c.text_base),
        );
    }

    if p.is_self {
        name_row = name_row.child(
            text("You")
                .font(ui_style(k, 11.0))
                .color(k.c.text_accent),
        );
    }

    // Compact amber FLAG icon inside Player cell; optional note trails cleanly after Lvl.
    if dodge.is_some() {
        name_row = name_row.child(icon(&ICON_FLAG, 14.0).color(k.c.warning.fg));
    }

    // Verified Live Twitch stream indicator (strictly suppressed when Streamer Mode masks player).
    if !proj.is_masked
        && let Some(stream) = s.twitch_stream(&p.puuid)
    {
        let (label, bg, fg) = if stream.high_confidence {
            (
                "LIVE",
                Color::srgb(0x9146FF).alpha(0.22),
                Color::srgb(0xBF94FF),
            )
        } else {
            (
                "Live",
                Color::srgb(0x9146FF).alpha(0.14),
                Color::srgb(0xAEAEAE),
            )
        };
        name_row = name_row.child(
            el().px(5.0)
                .py(1.0)
                .radius(4.0)
                .fill(bg)
                .border(0.5, Color::srgb(0x9146FF).alpha(0.45))
                .child(text(label).font(ui_medium_style(k, 10.0)).color(fg)),
        );
    }

    // Current Rank PNG icon + tier name (110px fixed, immediately after Player).
    let current_cell = if p.mmr_loading && p.current_rank.is_none() {
        el().w(110.0)
            .child(text("…").font(ui_style(k, 12.0)).color(k.c.text_faint))
    } else if let Some(r) = &p.current_rank {
        if r.is_unranked() {
            row()
                .w(110.0)
                .gap(4.0)
                .center_y()
                .child(rank_icon(k, s.tier_image(0), m.tier_size, "—"))
                .child(
                    text("Unranked")
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_faint),
                )
        } else {
            row()
                .w(110.0)
                .gap(4.0)
                .center_y()
                .child(rank_icon(k, s.tier_image(r.tier), m.tier_size, r.short_name()))
                .child(
                    text(r.tier_name())
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_base),
                )
        }
    } else {
        el().w(110.0)
            .child(text("—").font(ui_style(k, 12.0)).color(k.c.text_faint))
    };

    // Dedicated RR column (32px fixed, tabular numerals)
    let rr_text = p
        .current_rank
        .as_ref()
        .filter(|r| !r.is_unranked())
        .and_then(|r| r.rr)
        .map(|rr| rr.to_string())
        .unwrap_or_else(|| "—".to_string());
    let rr_cell = el().w(32.0).child(
        text(rr_text)
            .font(tabular_style(k, 12.0))
            .color(k.c.text_base),
    );

    // Peak Rank PNG icon + tier name (106px fixed)
    let peak_cell = if let Some(pk) = &p.peak_rank {
        row()
            .w(106.0)
            .gap(4.0)
            .center_y()
            .child(rank_icon(k, s.tier_image(pk.tier), m.tier_size, pk.short_name()))
            .child(
                text(pk.tier_name())
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(ui_style(k, 11.5))
                    .color(k.c.text_muted),
            )
    } else {
        el().w(106.0)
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

    let mut row_el = row()
        .key(format!("roster-{}", p.puuid))
        .min_h(m.roster_row_h)
        .px(m.cell_inset)
        .py(5.0)
        .gap(6.0)
        .center_y()
        .fill(row_bg)
        .on_press(move |s: &mut AppState| {
            s.open_inspector(puuid.clone());
        })
        .child(agent_cell)
        .child(name_row)
        .child(current_cell)
        .child(rr_cell)
        .child(peak_cell)
        .child(
            el().w(32.0).child(
                text(level_text)
                    .font(tabular_style(k, 12.0))
                    .color(k.c.text_muted),
            ),
        );

    if s.inspector.is_none()
        && let Some(d) = dodge
        && proj.can_show_note
        && !d.note.is_empty()
    {
        row_el = row_el.child(
            el().grow(1.0).min_w(0.0).pl(8.0).child(
                text(&d.note)
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(ui_style(k, 12.0))
                    .color(k.c.warning.fg),
            ),
        );
    }

    if !selected {
        row_el = row_el.hover(k.c.hover);
    }
    row_el
}

pub fn outcome_strip(matches: &[MatchSummary], k: &Kit) -> El {
    let label = match matches.len() {
        1 => "Last match".to_string(),
        n => format!("Last {n} matches"),
    };
    let mut marks = row().gap(if matches.len() > 16 { 1.0 } else { 2.0 }).center_y();
    for mt in matches {
        marks = marks.child(outcome_mark(mt.outcome, k));
    }
    row()
        .center_y()
        .justify_between()
        .gap(12.0)
        .child(text(label).font(ui_style(k, 12.0)).color(k.c.text_muted))
        .child(marks)
}

/// Keep outcomes distinguishable by shape even without color.
pub fn outcome_mark(outcome: MatchOutcome, k: &Kit) -> El {
    use crate::ui::theme::{ICON_DRAW, ICON_LOSS, ICON_WIN};
    use rune_kit::glyphs;

    let (symbol, tint, label) = match outcome {
        MatchOutcome::Win => (&ICON_WIN, k.c.success.fg, "Win"),
        MatchOutcome::Loss => (&ICON_LOSS, k.c.danger.fg, "Loss"),
        MatchOutcome::Draw => (&ICON_DRAW, k.c.text_muted, "Draw"),
        MatchOutcome::Unknown => (&glyphs::CLOCK, k.c.text_faint, "Result unavailable"),
    };
    icon(symbol, 14.0).color(tint).role("img").label(label)
}
