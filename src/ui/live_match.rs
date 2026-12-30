use rune::{Color, El, ScrollSpec, SurfaceFit, col, el, icon, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, IconButton, IconButtonVariant, Kit, ScrollBar,
    SegmentedControl, TextInput,
};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{
    GamePhase, MatchOutcome, MatchSummary, ParticipantRole, ProjectedIdentity, TeamSide,
    compute_party_groups,
};
use crate::riot::{RiotCommand, RosterPlayer};
use crate::ui::state::{AppState, FriendsStatus, Route};
use crate::ui::theme::{
    DensityMetrics, ICON_BLOCK, ICON_FLAG, ICON_LIVE, agent_portrait, agent_portrait_pregame,
    blue_team, disconnected_state_block, party_badge, rank_icon, red_team, split_action_pill,
    tabular_style, ui_medium_style, ui_style,
};

pub fn view_live_match(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let content = match &s.phase {
        GamePhase::WaitingForRiot => disconnected_state_block(
            k,
            &ICON_LIVE,
            "Waiting for Riot Client",
            "Sign in and launch VALORANT to start tracking.",
            vec![
                Button::new("Launch Riot Client")
                    .variant(ButtonVariant::Contrast)
                    .on_press(|s: &mut AppState| {
                        if let Some(tx) = &s.cmd_tx {
                            let _ = tx.send(RiotCommand::LaunchRiotClient);
                        }
                    })
                    .build(k),
            ],
        ),
        GamePhase::WaitingForValorant { local_alias } => {
            let hint = local_alias.as_ref().map_or_else(
                || "Launch VALORANT to start tracking your next match.".to_string(),
                |alias| format!("Signed in as {alias}. Launch VALORANT to start tracking."),
            );
            disconnected_state_block(k, &ICON_LIVE, "Waiting for VALORANT", &hint, Vec::new())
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
        .scroll_bar(k)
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
                .child(rank_icon(
                    k,
                    s.tier_image(r.tier),
                    m.tier_size,
                    r.short_name(),
                ))
                .child(
                    text(rr_label)
                        .font(tabular_style(k, 13.0))
                        .color(k.c.text_base),
                )
        }
        Some(_) => row()
            .gap(8.0)
            .center_y()
            .child(rank_icon(k, s.tier_image(0), m.tier_size, "—"))
            .child(
                text("Unranked")
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            ),
        None => text("Rank unavailable")
            .font(ui_style(k, 13.0))
            .color(k.c.text_faint),
    };

    let peak_el = match &s.self_peak_rank {
        Some(p) => row()
            .gap(6.0)
            .center_y()
            .child(text("Peak").font(ui_style(k, 12.0)).color(k.c.text_faint))
            .child(rank_icon(
                k,
                s.tier_image(p.tier),
                m.tier_size,
                p.short_name(),
            ))
            .child(
                text(p.tier_name())
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            ),
        None => text("Peak —").font(ui_style(k, 12.0)).color(k.c.text_faint),
    };

    let level_line = match s.self_level {
        Some(lvl) => format!("Level {lvl}"),
        None => "Level —".to_string(),
    };

    let streak = if s.self_recent_matches.is_empty() {
        text("Play a match to track recent games")
            .font(ui_style(k, 12.0))
            .color(k.c.text_faint)
    } else {
        outcome_strip(
            &s.self_recent_matches[..s.self_recent_matches.len().min(10)],
            k,
        )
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
                        .child(
                            text(alias)
                                .font(ui_medium_style(k, 16.0))
                                .color(k.c.text_base),
                        )
                        .child(cur_rank_el),
                )
                .child(peak_el),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    text(level_line)
                        .font(tabular_style(k, 12.0))
                        .color(k.c.text_faint),
                )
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
                text("Saving match details and refreshing competitive rank.")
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
        let _ = self_puuid;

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
                    .child(
                        text("Last match")
                            .font(ui_style(k, 12.0))
                            .color(k.c.text_faint),
                    )
                    .child(outcome_mark(last.outcome, k))
                    .child(agent_portrait(k, s.agent_image(&last.agent_id), 26.0))
                    .child(
                        text(map)
                            .font(ui_medium_style(k, 13.0))
                            .color(k.c.text_base),
                    )
                    .child(
                        text(score_str)
                            .font(tabular_style(k, 13.0))
                            .color(k.c.text_base),
                    )
                    .child(text(kda).font(tabular_style(k, 13.0)).color(k.c.text_muted)),
            )
            .child(
                Button::new("Match History")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppState| {
                        s.route = Route::MatchHistory;
                        s.hydrate_visible_icons();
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

    root = root.child(self_card);
    if let Some(strip) = crate::ui::theme::penalties_strip(s, k, None) {
        root = root.child(strip);
    }
    if let Some(party_card) = view_party_card(s, k, m) {
        root = root.child(party_card);
    }
    root.child(last_match_section)
}

fn view_party_card(s: &AppState, k: &Kit, m: DensityMetrics) -> Option<El> {
    if !s.party_available() {
        return None;
    }
    let is_menu = s.phase == GamePhase::Menu;
    let is_read_only = matches!(s.phase, GamePhase::InQueue { .. } | GamePhase::PostGame);
    if !is_menu && !is_read_only {
        return None;
    }

    if s.party_loading && s.party.is_none() {
        return Some(
            row()
                .key("party-card")
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .px(m.page_inset)
                .py(10.0)
                .child(
                    text("Loading party…")
                        .font(ui_style(k, 12.5))
                        .color(k.c.text_muted),
                ),
        );
    }

    if s.party.is_none() {
        if let Some(err) = &s.party_error {
            return Some(
                row()
                    .key("party-card")
                    .fill(k.c.layer_01)
                    .border(0.5, k.c.border_muted)
                    .radius(k.radius.lg)
                    .px(m.page_inset)
                    .py(10.0)
                    .justify_between()
                    .center_y()
                    .child(text(err).font(ui_style(k, 12.5)).color(k.c.text_muted))
                    .child(
                        Button::new("Retry")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut AppState| s.request_party())
                            .build(k),
                    ),
            );
        }
        return None;
    }

    let party = s.party.as_ref()?;
    let count = party.members.len();
    let ready = party.ready_count();
    let summary = if let Some(max) = party.max_size {
        if party.is_full() {
            format!("Party {count}/{max} · Party full")
        } else if count > 1 {
            format!("Party {count}/{max} · {ready} ready")
        } else {
            format!("Party {count}/{max}")
        }
    } else if count > 1 {
        format!("Party {count} · {ready} ready")
    } else {
        format!("Party {count}")
    };

    let mut header_right = row().gap(8.0).center_y();
    if let Some(acc) = party.accessibility {
        header_right = header_right.child(
            text(acc.label())
                .font(ui_style(k, 12.0))
                .color(k.c.text_faint),
        );
    }
    if is_menu {
        header_right = header_right.child(
            Button::new(if s.party_join_open {
                "Cancel join"
            } else {
                "Join by code"
            })
            .variant(ButtonVariant::Ghost)
            .press_on_return(true)
            .on_press(|s: &mut AppState| {
                s.party_join_open = !s.party_join_open;
                s.party_join_confirm_leave = false;
                s.party_error = None;
            })
            .build(k),
        );
    }
    header_right = header_right.child(
        Button::new(if s.party_manage_open {
            "Done"
        } else {
            "Manage"
        })
        .variant(ButtonVariant::Neutral)
        .press_on_return(true)
        .on_press(|s: &mut AppState| s.party_manage_open = !s.party_manage_open)
        .build(k),
    );

    let mut card = col()
        .key("party-card")
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .px(m.page_inset)
        .py(10.0)
        .gap(10.0)
        .child(
            row()
                .justify_between()
                .center_y()
                .gap(12.0)
                .child(
                    text(summary)
                        .font(ui_medium_style(k, 13.0))
                        .color(k.c.text_base),
                )
                .child(header_right),
        );

    if s.party_join_open && is_menu {
        let mut join_row = row().gap(8.0).center_y().child(
            el().grow(1.0).min_w(0.0).child(
                TextInput::new(&s.party_join_input)
                    .label("Party code")
                    .width(None)
                    .placeholder("Party code or orb://join/…")
                    .on_edit(|s: &mut AppState| &mut s.party_join_input)
                    .on_submit(|s: &mut AppState, _| s.submit_join_party_by_code(false))
                    .build(k)
                    .key("party-join-input"),
            ),
        );
        if s.party_join_confirm_leave {
            join_row = join_row.child(
                Button::new("Leave and join")
                    .variant(ButtonVariant::Contrast)
                    .disabled(s.party_busy)
                    .press_on_return(true)
                    .on_press(|s: &mut AppState| s.submit_join_party_by_code(true))
                    .build(k),
            );
        } else {
            join_row = join_row.child(
                Button::new(if s.party_busy { "Joining…" } else { "Join" })
                    .variant(ButtonVariant::Contrast)
                    .disabled(s.party_busy)
                    .press_on_return(true)
                    .on_press(|s: &mut AppState| s.submit_join_party_by_code(false))
                    .build(k),
            );
        }
        let mut join_box = col().gap(6.0).child(join_row);
        if s.party_join_confirm_leave {
            join_box = join_box.child(
                text("You are in a party with other players. Confirm to leave it and join the new code.")
                    .wrap()
                    .font(ui_style(k, 12.0))
                    .color(k.c.warning.fg),
            );
        }
        if let Some(err) = &s.party_error {
            join_box = join_box.child(
                text(err)
                    .wrap()
                    .font(ui_style(k, 12.0))
                    .color(k.c.danger.fg),
            );
        }
        card = card
            .child(el().h(0.5).fill(k.c.border_muted))
            .child(join_box);
    }

    if s.party_manage_open {
        card = card.child(el().h(0.5).fill(k.c.border_muted));

        // 1. Members list
        let mut members_col = col().gap(4.0);
        for mem in &party.members {
            let masked = s.settings.streamer_mode
                && !mem.is_self
                && (mem.incognito != Some(false) || mem.riot_id.is_none());
            let name = if masked {
                "Hidden".to_string()
            } else {
                mem.riot_id
                    .clone()
                    .or_else(|| s.player_name(&mem.puuid, None))
                    .unwrap_or_else(|| {
                        if mem.is_self {
                            "You".into()
                        } else {
                            "Player".into()
                        }
                    })
            };
            let mut left = row().gap(6.0).center_y().min_w(0.0).shrink().child(
                text(name)
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(ui_medium_style(k, 12.5))
                    .color(if masked {
                        k.c.text_muted
                    } else {
                        k.c.text_base
                    }),
            );
            if mem.is_self {
                left = left.child(text("You").font(ui_style(k, 11.0)).color(k.c.text_accent));
            }
            if mem.is_leader {
                left = left.child(Badge::new("Leader").variant(BadgeVariant::Subtle).build(k));
            }
            let ready_str = match mem.is_ready {
                Some(true) => ("Ready", k.c.success.fg),
                Some(false) => ("Not ready", k.c.text_faint),
                None => ("—", k.c.text_faint),
            };
            members_col = members_col.child(
                row()
                    .h(32.0)
                    .justify_between()
                    .center_y()
                    .child(left)
                    .child(text(ready_str.0).font(ui_style(k, 12.0)).color(ready_str.1)),
            );
        }
        card = card.child(members_col);

        // 2. Access & Invite Code (Menu only)
        if is_menu {
            if let Some(acc) = party.accessibility {
                let party_id = party.party_id.clone();
                let access_right = if party.can_manage {
                    let idx = usize::from(acc == crate::models::PartyAccessibility::Open);
                    SegmentedControl::new(&["Closed", "Open"], Some(idx))
                        .key("party-access-seg")
                        .label("Party access")
                        .fit()
                        .no_focus_follows()
                        .on_pick(move |s: &mut AppState, picked: usize, _| {
                            let next = if picked == 1 {
                                crate::models::PartyAccessibility::Open
                            } else {
                                crate::models::PartyAccessibility::Closed
                            };
                            if let Some(p) = &mut s.party {
                                p.accessibility = Some(next);
                            }
                            if !s.is_fixture_scene
                                && let Some(tx) = &s.cmd_tx
                            {
                                s.party_busy = true;
                                let _ = tx.send(RiotCommand::SetPartyAccessibility {
                                    party_id: party_id.clone(),
                                    accessibility: next,
                                });
                            }
                        })
                        .build(k)
                } else {
                    text(acc.label())
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_muted)
                };
                card = card.child(
                    row()
                        .justify_between()
                        .center_y()
                        .child(
                            text("Party access")
                                .font(ui_style(k, 12.5))
                                .color(k.c.text_muted),
                        )
                        .child(access_right),
                );
            }

            // 3. Party Invite Code
            let party_id_gen = party.party_id.clone();
            let party_id_dis = party.party_id.clone();
            let code_row = if let Some(code) = &party.invite_code {
                let shown = if s.settings.streamer_mode {
                    "••••••".to_string()
                } else {
                    code.clone()
                };
                let raw_code = code.clone();
                let link_code = format!("orb://join/{code}");
                let mut actions = row()
                    .gap(6.0)
                    .center_y()
                    .child(crate::ui::theme::copy_button(
                        k,
                        s,
                        crate::ui::theme::CopyTarget::PartyCode,
                        "Copy code",
                        move || raw_code.clone(),
                    ))
                    .child(crate::ui::theme::copy_button(
                        k,
                        s,
                        crate::ui::theme::CopyTarget::PartyLink,
                        "Copy link",
                        move || link_code.clone(),
                    ));
                if party.can_manage {
                    actions = actions.child(
                        Button::new("Disable code")
                            .variant(ButtonVariant::Ghost)
                            .disabled(s.party_busy)
                            .press_on_return(true)
                            .on_press(move |s: &mut AppState| {
                                if s.is_fixture_scene {
                                    if let Some(p) = &mut s.party {
                                        p.invite_code = None;
                                    }
                                    return;
                                }
                                if let Some(tx) = &s.cmd_tx {
                                    s.party_busy = true;
                                    let _ = tx.send(RiotCommand::DisablePartyCode {
                                        party_id: party_id_dis.clone(),
                                    });
                                }
                            })
                            .build(k),
                    );
                }
                row()
                    .justify_between()
                    .center_y()
                    .gap(10.0)
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(
                                text("Party code")
                                    .font(ui_style(k, 12.5))
                                    .color(k.c.text_muted),
                            )
                            .child(
                                text(shown)
                                    .font(crate::ui::theme::mono_style(k, 12.5))
                                    .color(k.c.text_base),
                            ),
                    )
                    .child(actions)
            } else if party.can_manage {
                row()
                    .justify_between()
                    .center_y()
                    .child(
                        text("Party code")
                            .font(ui_style(k, 12.5))
                            .color(k.c.text_muted),
                    )
                    .child(
                        Button::new(if s.party_busy {
                            "Generating…"
                        } else {
                            "Generate code"
                        })
                        .variant(ButtonVariant::Neutral)
                        .disabled(s.party_busy)
                        .press_on_return(true)
                        .on_press(move |s: &mut AppState| {
                            if s.is_fixture_scene {
                                if let Some(p) = &mut s.party {
                                    p.invite_code = Some("ORB42X".into());
                                }
                                return;
                            }
                            if let Some(tx) = &s.cmd_tx {
                                s.party_busy = true;
                                let _ = tx.send(RiotCommand::GeneratePartyCode {
                                    party_id: party_id_gen.clone(),
                                });
                            }
                        })
                        .build(k),
                    )
            } else {
                row().child(
                    text("No active party code")
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_faint),
                )
            };
            card = card.child(code_row);
        }
    }

    Some(card)
}

fn view_map_banner(
    s: &AppState,
    map_id: &str,
    queue_label: &str,
    server: &str,
    right_badge: Option<El>,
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
                .child(text(meta).font(ui_style(k, 12.5)).color(k.c.text_muted)),
        );

    if let Some(badge) = right_badge {
        overlay = overlay.child(badge);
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

fn launchable_count(s: &AppState, players: &[&RosterPlayer]) -> usize {
    players
        .iter()
        .filter(|p| {
            if p.role != ParticipantRole::Player {
                return false;
            }
            let riot_id = s.player_name(&p.puuid, p.record.as_ref().map(|r| r.riot_id()));
            ProjectedIdentity::project(
                riot_id.as_deref(),
                None,
                p.incognito,
                p.account_level,
                p.hide_account_level,
                s.settings.streamer_mode,
            )
            .can_open_external
        })
        .count()
}

fn flagged_count(s: &AppState, players: &[&RosterPlayer]) -> usize {
    if !s.settings.dodge_list_enabled {
        return 0;
    }
    players
        .iter()
        .filter(|p| p.record.as_ref().and_then(|r| r.dodge.as_ref()).is_some())
        .count()
}

fn batch_open_control(
    s: &AppState,
    menu_id: &'static str,
    label_prefix: &str,
    group_label: &'static str,
    players: &[&RosterPlayer],
    k: &Kit,
) -> El {
    let enabled_tools: Vec<_> = s
        .settings
        .external_tools
        .iter()
        .filter(|t| t.profile_enabled())
        .cloned()
        .collect();
    let Some(primary) = enabled_tools.first() else {
        return el();
    };
    let count = launchable_count(s, players);
    if count == 0 {
        return el();
    }
    let roster_owned: Vec<RosterPlayer> = players.iter().map(|p| (*p).clone()).collect();
    let roster_for_menu = roster_owned.clone();
    let is_open = s.batch_open_menu.as_deref() == Some(menu_id);

    let pill = split_action_pill(
        k,
        format!("{label_prefix} ({count})"),
        format!("Open {count} profiles in {}", primary.name),
        enabled_tools.len() > 1,
        move |s: &mut AppState| {
            s.open_players_batch_in_tool(&roster_owned, 0, group_label);
        },
        move |s: &mut AppState| {
            if s.batch_open_menu.as_deref() == Some(menu_id) {
                s.batch_open_menu = None;
            } else {
                s.batch_open_menu = Some(menu_id.to_string());
            }
        },
    );

    if !is_open || enabled_tools.len() <= 1 {
        return pill;
    }

    let mut choices = row().gap(4.0).center_y().child(pill);
    for (idx, tool) in enabled_tools.iter().enumerate().skip(1) {
        let roster_c = roster_for_menu.clone();
        choices = choices.child(
            Button::new(&tool.name)
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut AppState| {
                    s.open_players_batch_in_tool(&roster_c, idx, group_label);
                })
                .build(k),
        );
    }
    choices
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
        Some(
            Badge::new(enemy_pill)
                .variant(BadgeVariant::Subtle)
                .build(k),
        ),
        k,
    );

    let all_refs: Vec<&RosterPlayer> = lm.players.iter().collect();
    let ally_action = batch_open_control(s, "pregame-allies", "Open Allies", "ally", &all_refs, k);
    let ally_flags = flagged_count(s, &all_refs);

    let mut table = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0)
        .child(team_section_header(
            &format!("Allies ({})", lm.players.len()),
            lm.self_team,
            ally_flags,
            ally_action,
            k,
            m,
        ))
        .child(roster_header_row(s, k, m));

    let party_groups = compute_party_groups(
        lm.players
            .iter()
            .map(|p| (p.puuid.as_str(), p.party_id.as_deref())),
    );
    for (idx, player) in lm.players.iter().enumerate() {
        if idx > 0 {
            table = table.child(row_divider(k, m.cell_inset));
        }
        let party = party_groups
            .get(&player.puuid.to_ascii_lowercase())
            .copied();
        table = table.child(roster_player_row(s, player, true, party, k, m));
    }

    col().gap(m.group_gap).child(banner).child(table).child(
        text("Enemy identities appear when the match loads.")
            .font(ui_style(k, 12.0))
            .color(k.c.text_faint),
    )
}

fn view_ingame(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let Some(lm) = &s.live_match else {
        return view_menu(s, k, m);
    };

    let active_players: Vec<&RosterPlayer> = lm
        .players
        .iter()
        .filter(|p| p.role == ParticipantRole::Player)
        .collect();
    let party_groups = compute_party_groups(
        active_players
            .iter()
            .map(|p| (p.puuid.as_str(), p.party_id.as_deref())),
    );
    let coaches_and_obs: Vec<&RosterPlayer> = lm
        .players
        .iter()
        .filter(|p| p.role != ParticipantRole::Player)
        .collect();

    let queue_label = s
        .catalog
        .queue_display_name(&lm.queue_id, &lm.mode_id, lm.is_custom);
    let open_all = batch_open_control(s, "ingame-all", "Open All", "lobby", &active_players, k);
    let banner = view_map_banner(
        s,
        &lm.map_id,
        &queue_label,
        &lm.server_label,
        Some(open_all),
        k,
    );

    let mut container = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0);

    if lm.is_ffa {
        let flags = flagged_count(s, &active_players);
        container = container
            .child(team_section_header(
                &format!("Players ({})", active_players.len()),
                TeamSide::Unknown,
                flags,
                el(),
                k,
                m,
            ))
            .child(roster_header_row(s, k, m));
        for (idx, p) in active_players.iter().enumerate() {
            if idx > 0 {
                container = container.child(row_divider(k, m.cell_inset));
            }
            let party = party_groups.get(&p.puuid.to_ascii_lowercase()).copied();
            container = container.child(roster_player_row(s, p, false, party, k, m));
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

        let first_action = batch_open_control(s, "team-first", "Open Team", "ally", &first_list, k);
        let first_flags = flagged_count(s, &first_list);
        container = container
            .child(team_section_header(
                &first_label,
                first_side,
                first_flags,
                first_action,
                k,
                m,
            ))
            .child(roster_header_row(s, k, m));
        for (idx, p) in first_list.iter().enumerate() {
            if idx > 0 {
                container = container.child(row_divider(k, m.cell_inset));
            }
            let party = party_groups.get(&p.puuid.to_ascii_lowercase()).copied();
            container = container.child(roster_player_row(s, p, false, party, k, m));
        }

        if !second_list.is_empty() {
            let second_action = batch_open_control(
                s,
                "team-second",
                "Open Enemy Team",
                "enemy",
                &second_list,
                k,
            );
            let second_flags = flagged_count(s, &second_list);
            container = container
                .child(row_divider(k, 0.0))
                .child(team_section_header(
                    &second_label,
                    second_side,
                    second_flags,
                    second_action,
                    k,
                    m,
                ))
                .child(roster_header_row(s, k, m));
            for (idx, p) in second_list.iter().enumerate() {
                if idx > 0 {
                    container = container.child(row_divider(k, m.cell_inset));
                }
                let party = party_groups.get(&p.puuid.to_ascii_lowercase()).copied();
                container = container.child(roster_player_row(s, p, false, party, k, m));
            }
        }
    }

    // Optional Coaches & Observers section for Custom Games.
    if !coaches_and_obs.is_empty() {
        container = container
            .child(row_divider(k, 0.0))
            .child(plain_section_header(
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

    col().gap(m.group_gap).child(banner).child(container)
}

fn plain_section_header(title: &str, k: &Kit, m: DensityMetrics) -> El {
    row()
        .h(28.0)
        .px(m.cell_inset)
        .center_y()
        .fill(k.c.layer_02)
        .child(
            text(title)
                .font(ui_medium_style(k, 12.0))
                .color(k.c.text_muted),
        )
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

fn team_section_header(
    heading: &str,
    side: TeamSide,
    flagged: usize,
    right_action: El,
    k: &Kit,
    m: DensityMetrics,
) -> El {
    let side_color = match side {
        TeamSide::Blue => blue_team(),
        TeamSide::Red => red_team(),
        TeamSide::Unknown => k.c.border_strong,
    };
    let mut left = row()
        .gap(8.0)
        .center_y()
        .child(el().w(3.0).h(12.0).radius(1.5).fill(side_color))
        .child(
            text(heading)
                .font(ui_medium_style(k, 12.0))
                .color(k.c.text_muted),
        );
    if flagged > 0 {
        left = left.child(
            row()
                .gap(4.0)
                .center_y()
                .child(icon(&ICON_FLAG, 12.0).color(k.c.warning.fg))
                .child(
                    text(format!("{flagged} flagged"))
                        .font(ui_medium_style(k, 11.5))
                        .color(k.c.warning.fg),
                ),
        );
    }
    row()
        .h(36.0)
        .px(m.cell_inset)
        .justify_between()
        .center_y()
        .fill(k.c.layer_02)
        .child(left)
        .child(right_action)
}

fn action_width(s: &AppState) -> f32 {
    if s.settings.blocklist_enabled {
        112.0
    } else {
        84.0
    }
}

fn roster_header_row(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(8.0)
        .center_y()
        .child(
            el().w(36.0)
                .child(text("Agent").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().grow(1.0)
                .min_w(180.0)
                .child(text("Player").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(110.0).child(
                text("Current rank")
                    .font(ui_style(k, 11.0))
                    .color(k.c.text_faint),
            ),
        )
        .child(
            row()
                .w(34.0)
                .justify_end()
                .child(text("RR").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(106.0).child(
                text("Peak rank")
                    .font(ui_style(k, 11.0))
                    .color(k.c.text_faint),
            ),
        )
        .child(
            row()
                .w(84.0)
                .justify_end()
                .help("Current Act competitive winrate and games played")
                .child(text("Act WR").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            row()
                .w(44.0)
                .justify_end()
                .help("Locally recorded matches with this player")
                .child(text("Seen").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            row()
                .w(34.0)
                .justify_end()
                .child(text("Lvl").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(el().w(action_width(s)))
}

fn roster_block_button(s: &AppState, p: &RosterPlayer, k: &Kit) -> El {
    let blocked = s
        .blocked_players
        .iter()
        .any(|entry| entry.puuid.eq_ignore_ascii_case(&p.puuid));
    let busy = s.block_pending || s.roster_block.as_ref().is_some_and(|a| a.pending);
    let read_only = crate::runtime::is_dev()
        && !crate::runtime::social_actions_enabled()
        && !s.is_fixture_scene;
    let label = match s.blocklist_status {
        FriendsStatus::Loading => "Loading Riot blocklist…",
        FriendsStatus::Loaded if read_only => "Blocking is disabled in read-only mode",
        FriendsStatus::Loaded if busy => "Updating Riot blocklist…",
        FriendsStatus::Loaded if blocked => "Unblock on Riot",
        FriendsStatus::Loaded => "Block on Riot",
        _ => "Retry loading Riot blocklist",
    };
    let mut button = IconButton::new(&ICON_BLOCK)
        .label(label)
        .help(label)
        .variant(if blocked {
            IconButtonVariant::Danger
        } else {
            IconButtonVariant::GhostMuted
        });
    match s.blocklist_status {
        FriendsStatus::Loading => {}
        FriendsStatus::Loaded if busy || read_only => {}
        FriendsStatus::Loaded => {
            let id = p.puuid.clone();
            button = button
                .on_press(move |s: &mut AppState| s.roster_block_action(&id, !blocked, false));
        }
        _ => button = button.on_press(|s: &mut AppState| s.request_blocklist()),
    }
    let key = if blocked { "unblock" } else { "block" };
    button.build(k).key(format!("roster-{key}-{}", p.puuid))
}

fn roster_player_row(
    s: &AppState,
    p: &RosterPlayer,
    is_pregame: bool,
    party: Option<(u8, usize)>,
    k: &Kit,
    m: DensityMetrics,
) -> El {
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

    let portrait = if is_pregame {
        agent_portrait_pregame(
            k,
            s.agent_image(&p.character_id),
            m.portrait_size,
            p.selection_state,
        )
    } else {
        agent_portrait(k, s.agent_image(&p.character_id), m.portrait_size)
    };
    let agent_cell = el().w(36.0).center_y().child(portrait);

    let mut name_text = row().min_w(0.0).shrink().gap(4.0).center_y().clip_soft(0.0);
    if proj.is_masked {
        name_text = name_text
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
        name_text = name_text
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
            );
    } else {
        name_text = name_text.child(
            text(&proj.display_name)
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(ui_medium_style(k, 13.0))
                .color(k.c.text_base),
        );
    }

    let mut markers = row().gap(5.0).center_y();
    if p.is_self {
        markers = markers.child(text("You").font(ui_style(k, 11.0)).color(k.c.text_accent));
    }
    if let Some((group, size)) = party {
        markers = markers.child(party_badge(k, group, size));
    }
    if let Some(d) = dodge {
        let mut flag_el = row()
            .gap(4.0)
            .center_y()
            .child(icon(&ICON_FLAG, 13.0).color(k.c.warning.fg));
        if proj.can_show_note && !d.note.is_empty() {
            flag_el = flag_el.help(&d.note).child(
                text(&d.note)
                    .max_w(140.0)
                    .truncate()
                    .font(ui_style(k, 11.5))
                    .color(k.c.warning.fg),
            );
        }
        markers = markers.child(flag_el);
    }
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
        markers = markers.child(
            el().px(5.0)
                .py(1.0)
                .radius(4.0)
                .fill(bg)
                .border(0.5, Color::srgb(0x9146FF).alpha(0.45))
                .child(text(label).font(ui_medium_style(k, 10.0)).color(fg)),
        );
    }

    let name_cell = row()
        .grow(1.0)
        .min_w(180.0)
        .gap(6.0)
        .center_y()
        .child(name_text)
        .child(markers);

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
                .child(rank_icon(
                    k,
                    s.tier_image(r.tier),
                    m.tier_size,
                    r.short_name(),
                ))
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

    let rr_text = p
        .current_rank
        .as_ref()
        .filter(|r| !r.is_unranked())
        .and_then(|r| r.rr)
        .map(|rr| rr.to_string())
        .unwrap_or_else(|| "—".to_string());
    let rr_cell = row().w(34.0).justify_end().child(
        text(rr_text)
            .font(tabular_style(k, 12.0))
            .color(k.c.text_base),
    );

    let peak_cell = if let Some(pk) = &p.peak_rank {
        row()
            .w(106.0)
            .gap(4.0)
            .center_y()
            .child(rank_icon(
                k,
                s.tier_image(pk.tier),
                m.tier_size,
                pk.short_name(),
            ))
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

    let act_wr_cell = if p.mmr_loading && p.current_rank.is_none() {
        row()
            .w(84.0)
            .justify_end()
            .child(text("…").font(tabular_style(k, 12.0)).color(k.c.text_faint))
    } else if let Some(r) = &p.current_rank
        && let (Some(pct), Some(games)) = (r.act_winrate_pct(), r.act_games.filter(|&g| g > 0))
    {
        let wins = r.act_wins.unwrap_or(0).min(games);
        let losses = games.saturating_sub(wins);
        row()
            .w(84.0)
            .justify_end()
            .gap(3.0)
            .center_y()
            .help(format!(
                "Current Act · {pct}% ({wins}W–{losses}L, {games} games)"
            ))
            .child(
                text(format!("{pct}%"))
                    .font(tabular_style(k, 12.0))
                    .color(k.c.text_base),
            )
            .child(
                text(format!("({games}G)"))
                    .font(tabular_style(k, 11.0))
                    .color(k.c.text_faint),
            )
    } else {
        row()
            .w(84.0)
            .justify_end()
            .child(text("—").font(tabular_style(k, 12.0)).color(k.c.text_faint))
    };

    let seen = if p.is_self || proj.is_masked {
        0
    } else {
        s.local_seen_count(&p.puuid)
    };
    let seen_cell = row().w(44.0).justify_end().child(
        text(if seen > 0 {
            format!("{seen}×")
        } else {
            "—".to_string()
        })
        .font(tabular_style(k, 12.0))
        .color(if seen > 0 {
            k.c.text_muted
        } else {
            k.c.text_faint
        }),
    );

    let level_text = match proj.visible_level {
        Some(lvl) => lvl.to_string(),
        None => "—".to_string(),
    };
    let level_cell = row().w(34.0).justify_end().child(
        text(level_text)
            .font(tabular_style(k, 12.0))
            .color(k.c.text_muted),
    );

    // Main clickable area opens the player directly in the user's first enabled External Link.
    let puuid_open = p.puuid.clone();
    let riot_id_open = riot_id.clone();
    let incog_open = p.incognito;
    let mut main_area = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(agent_cell)
        .child(name_cell)
        .child(current_cell)
        .child(rr_cell)
        .child(peak_cell)
        .child(act_wr_cell)
        .child(seen_cell)
        .child(level_cell);
    if proj.can_open_external {
        main_area = main_area.on_press(move |s: &mut AppState| {
            s.open_player_in_tool(&puuid_open, riot_id_open.as_deref(), incog_open, 0);
        });
    }

    let mut actions = row().w(action_width(s)).justify_end().gap(2.0).center_y();
    if proj.can_copy_id {
        let id_copy = riot_id.clone().unwrap_or_default();
        actions = actions.child(super::theme::copy_button(
            k,
            s,
            super::theme::CopyTarget::Roster(p.puuid.clone()),
            "Copy Riot ID",
            move || id_copy.clone(),
        ));
    }
    if s.settings.dodge_list_enabled && !p.is_self {
        let puuid_flag = p.puuid.clone();
        let is_flagged = dodge.is_some();
        actions = actions.child(
            IconButton::new(&ICON_FLAG)
                .label(if is_flagged {
                    "Remove from Dodge List"
                } else {
                    "Add to Dodge List"
                })
                .help(if is_flagged {
                    "Remove from Dodge List"
                } else {
                    "Add to Dodge List"
                })
                .variant(if is_flagged {
                    IconButtonVariant::GhostDanger
                } else {
                    IconButtonVariant::GhostMuted
                })
                .on_press(move |s: &mut AppState| s.toggle_dodge_quick(&puuid_flag))
                .build(k),
        );
    }
    if s.settings.blocklist_enabled && !p.is_self && !p.puuid.trim().is_empty() {
        actions = actions.child(roster_block_button(s, p, k));
    }
    if proj.can_open_external {
        let puuid_btn = p.puuid.clone();
        let riot_id_btn = riot_id.clone();
        let incog_btn = p.incognito;
        actions = actions.child(
            IconButton::new(&oc_icons::OUTLINE_ARROW_UP_RIGHT)
                .label("Open profile")
                .help("Open in default external tracker")
                .variant(IconButtonVariant::GhostMuted)
                .on_press(move |s: &mut AppState| {
                    s.open_player_in_tool(&puuid_btn, riot_id_btn.as_deref(), incog_btn, 0);
                })
                .build(k),
        );
    }

    if let Some(action) = &s.roster_block
        && action.puuid == p.puuid
    {
        let blocked = action.blocked;
        let id = p.puuid.clone();
        actions = row().w(action_width(s)).justify_end().center_y().gap(2.0);
        if action.pending {
            actions = actions.child(
                text(if blocked {
                    "Blocking…"
                } else {
                    "Unblocking…"
                })
                .font(ui_style(k, 12.0))
                .color(k.c.text_muted),
            );
        } else {
            actions = actions
                .child(
                    Button::new(if blocked { "Block" } else { "Unblock" })
                        .variant(ButtonVariant::Neutral)
                        .on_press(move |s: &mut AppState| s.roster_block_action(&id, blocked, true))
                        .build(k)
                        .key(format!("confirm-block-{}", p.puuid)),
                )
                .child(
                    IconButton::new(&oc_icons::CLOSE)
                        .label("Cancel")
                        .help("Cancel (Esc)")
                        .variant(IconButtonVariant::GhostMuted)
                        .on_press(|s: &mut AppState| {
                            s.cancel_roster_block();
                        })
                        .build(k)
                        .key(format!("cancel-block-{}", p.puuid)),
                );
        }
    }

    let mut row_el = row()
        .key(format!("roster-{}", p.puuid))
        .min_h(m.roster_row_h)
        .pl(if dodge.is_some() {
            (m.cell_inset - 6.0).max(2.0)
        } else {
            m.cell_inset
        })
        .pr(m.cell_inset)
        .py(5.0)
        .gap(8.0)
        .center_y()
        .hover(k.c.hover);
    if dodge.is_some() {
        row_el = row_el.child(
            el().w(2.0)
                .h(m.roster_row_h - 14.0)
                .radius(1.0)
                .fill(k.c.warning.fg),
        );
    }
    row_el.child(main_area).child(actions)
}

pub fn outcome_strip(matches: &[MatchSummary], k: &Kit) -> El {
    let label = match matches.len() {
        1 => "Last match".to_string(),
        n => format!("Last {n} matches"),
    };
    let mut marks = row()
        .gap(if matches.len() > 16 { 1.0 } else { 2.0 })
        .center_y();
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
        MatchOutcome::Remake => (&ICON_DRAW, k.c.text_faint, "Remake"),
        MatchOutcome::Unknown => (&glyphs::CLOCK, k.c.text_faint, "Result unavailable"),
    };
    icon(symbol, 14.0).color(tint).role("img").label(label)
}
