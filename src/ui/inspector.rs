use rune::{El, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant, Kit, Switch, TextInput};
use rune_theme_opencode::icons as oc_icons;

use crate::ui::state::Breakdown;
use crate::models::{AggregateStats, MatchSummary, ProjectedIdentity, expand_template};
use crate::platform;
use crate::ui::live_match::{outcome_mark, outcome_strip};
use crate::ui::state::{InspectorState, Route, SettingsCategory, AppState};
use crate::ui::theme::{
    DensityMetrics, agent_portrait, rank_icon, tabular_style, ui_medium_style, ui_style,
};

pub fn view_inspector(s: &AppState, ins: &InspectorState, k: &Kit, m: DensityMetrics) -> El {
    let recorded = super::match_history::selected_recorded_match(s)
        .filter(|_| s.route == Route::MatchHistory)
        .and_then(|m| m.players.iter().find(|p| p.puuid.eq_ignore_ascii_case(&ins.puuid)));
    let roster = s.find_roster_player(&ins.puuid).filter(|_| recorded.is_none());
    let record = s.find_player_record(&ins.puuid);
    let (agent_name, riot_id, incognito, level, hide_level) = if let Some(p) = recorded {
        (
            s.resolve_agent_name(&p.character_id),
            s.player_name(&p.puuid, p.riot_id.clone()),
            p.incognito,
            p.account_level,
            p.hide_account_level,
        )
    } else {
        (
            roster.and_then(|r| s.resolve_agent_name(&r.character_id)),
            s.player_name(&ins.puuid, record.as_ref().map(|r| r.riot_id())),
            roster.map(|r| r.incognito).unwrap_or_else(|| record.as_ref().map(|r| r.last_incognito)),
            roster.and_then(|r| r.account_level),
            roster.and_then(|r| r.hide_account_level),
        )
    };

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

    // Pinned Inspector Header: [ RiotID [Copy] ] <--- gap ---> [ PrimaryTool | ▾ ] [ × ]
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
                .color(if proj.is_masked { k.c.text_muted } else { k.c.text_base }),
        );
    if proj.is_masked {
        title_row = title_row.child(icon(&oc_icons::OUTLINE_EYE_SLASH, 14.0).color(k.c.text_faint));
    } else if proj.can_copy_id {
        let id_to_copy = riot_id.clone().unwrap_or_default();
        title_row = title_row.child(crate::ui::theme::inline_copy_button(
            k,
            ins.copy_id.is_copied(),
            "Copy Riot ID",
            move |s: &mut AppState| {
                match platform::copy_to_clipboard(&id_to_copy) {
                    Ok(()) => {
                        if let Some(ins) = &mut s.inspector {
                            ins.copy_id.trigger();
                        }
                    }
                    Err(e) => s.toast_message = Some(e),
                }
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
            let primary_btn = Button::new(&primary.name)
                .variant(ButtonVariant::Neutral)
                .on_press(move |s: &mut AppState| {
                    match expand_template(&tmpl, &puuid, &game_name, &tag_line) {
                        Ok(url) => {
                            if let Err(e) = platform::open_external_url(&url) {
                                s.toast_message = Some(e);
                            }
                        }
                        Err(e) => s.toast_message = Some(e),
                    }
                })
                .build(k);

            if enabled_tools.len() > 1 {
                header_actions = header_actions.child(
                    row()
                        .gap(2.0)
                        .center_y()
                        .child(primary_btn)
                        .child(
                            IconButton::new(&oc_icons::CHEVRON_DOWN)
                                .label("More external links")
                                .variant(IconButtonVariant::Neutral)
                                .on_press(|s: &mut AppState| {
                                    if let Some(ins) = &mut s.inspector {
                                        ins.open_in_open = !ins.open_in_open;
                                    }
                                })
                                .build(k),
                        ),
                );
            } else {
                header_actions = header_actions.child(primary_btn);
            }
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
            .label("Close inspector")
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

    // Dropdown for additional enabled tools when chevron is toggled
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
        menu = menu
            .child(el().h(0.5).fill(k.c.border_muted))
            .child(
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

    // Current Rank PNG + Peak Rank PNG + Level strip
    let cur_el = match current_rank {
        Some(r) if !r.is_unranked() => {
            let label = match (r.rr, r.leaderboard_rank) {
                (Some(rr), Some(lb)) => format!("{rr} RR · #{lb}"),
                (Some(rr), None) => format!("{rr} RR"),
                _ => r.tier_name().to_string(),
            };
            row()
                .gap(6.0)
                .center_y()
                .child(rank_icon(k, s.tier_image(r.tier), m.tier_size, r.short_name()))
                .child(text(label).font(tabular_style(k, 13.0)).color(k.c.text_base))
        }
        Some(_) => row()
            .gap(6.0)
            .center_y()
            .child(rank_icon(k, s.tier_image(0), m.tier_size, "—"))
            .child(text("Unranked").font(ui_style(k, 12.0)).color(k.c.text_muted)),
        None => text("—").font(ui_style(k, 12.0)).color(k.c.text_faint),
    };

    let peak_el = match peak_rank {
        Some(p) => row()
            .gap(6.0)
            .center_y()
            .child(text("Peak").font(ui_style(k, 12.0)).color(k.c.text_faint))
            .child(rank_icon(k, s.tier_image(p.tier), m.tier_size, p.short_name()))
            .child(text(p.tier_name()).font(ui_style(k, 12.0)).color(k.c.text_muted)),
        None => text("Peak —").font(ui_style(k, 12.0)).color(k.c.text_faint),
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
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.md)
            .px(12.0)
            .py(10.0)
            .child(cur_el)
            .child(peak_el)
            .child(text(lvl_str).font(tabular_style(k, 12.0)).color(k.c.text_faint)),
    );

    // Verified Live Twitch stream card (never displayed when Streamer Mode masks this player).
    if !proj.is_masked
        && let Some(stream) = s.twitch_stream(&ins.puuid)
    {
        let stream_url = stream.url();
        let meta_line = if stream.high_confidence {
            format!("Live on Twitch · twitch.tv/{} · {} viewers", stream.login, stream.viewers_count)
        } else {
            format!("Possible stream · twitch.tv/{} · {} viewers", stream.login, stream.viewers_count)
        };
        body = body.child(
            row()
                .key("inspector-twitch-live")
                .fill(rune::Color::srgb(0x9146FF).alpha(0.12))
                .border(0.5, rune::Color::srgb(0x9146FF).alpha(0.42))
                .radius(k.radius.md)
                .px(12.0)
                .py(8.0)
                .gap(10.0)
                .justify_between()
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(meta_line)
                                .min_w(0.0)
                                .shrink()
                                .truncate()
                                .font(ui_medium_style(k, 12.0))
                                .color(rune::Color::srgb(0xBF94FF)),
                        )
                        .child(
                            text(&stream.title)
                                .min_w(0.0)
                                .shrink()
                                .truncate()
                                .font(ui_style(k, 11.5))
                                .color(k.c.text_muted),
                        ),
                )
                .child(
                    Button::new("Watch")
                        .variant(ButtonVariant::Neutral)
                        .on_press(move |s: &mut AppState| {
                            if let Err(e) = platform::open_external_url(&stream_url) {
                                s.toast_message = Some(e);
                            }
                        })
                        .build(k),
                ),
        );
    }

    // Window & loading status
    let status_text = if let Some(secs) = ins.rate_limited_secs {
        format!("Riot rate limit · wait at least {secs}s")
    } else if ins.loading && ins.page_start == 0 {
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
    body = body.child(text(status_text).font(ui_style(k, 12.0)).color(k.c.text_faint));

    // 5-Metric Stats Grid (tabular numerals)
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

    let combat = stats.combat;
    let count = |n: u32| if combat.rounds == 0 { "—".into() } else { n.to_string() };
    body = body.child(row().gap(8.0)
        .child(stat_tile("KAST", percent(combat.kast_pct()), k))
        .child(stat_tile("DDΔ", combat.dd_per_round().map_or_else(|| "—".into(), |d| format!("{d:+.0}")), k))
        .child(stat_tile("First kills", count(combat.first_bloods), k))
        .child(stat_tile("First deaths", count(combat.first_deaths), k))
        .child(stat_tile("Opening", percent(combat.opening_pct()), k)));

    let context_agent = recorded.map(|p| p.character_id.as_str())
        .or_else(|| roster.map(|p| p.character_id.as_str()));
    let context_map = if recorded.is_some() {
        super::match_history::selected_recorded_match(s).map(|m| m.map_id.as_str())
    } else {
        roster.and_then(|_| s.live_match.as_ref()).map(|m| m.map_id.as_str())
    };
    let now = if s.is_fixture_scene { 1_766_900_001 } else { chrono::Utc::now().timestamp() };
    let sample = ins.sample(now);
    if let (Some(agent), Some(map), Some(name)) = (context_agent, context_map, agent_name)
        && let Some(map_name) = s.resolve_map_name(map)
        && !sample.is_empty()
    {
        let plays = sample.iter().filter(|m| m.agent_id.eq_ignore_ascii_case(agent));
        let on_map = plays.clone().filter(|m| m.map_id.eq_ignore_ascii_case(map)).count();
        let line = format!("{name}  {} of {}  ·  {on_map} on {map_name}  ·  Last 90 days (sample)", plays.count(), sample.len());
        body = body.child(text(line).wrap().font(ui_medium_style(k, 12.0)).color(k.c.text_muted));
    }

    let mut tabs = row().gap(4.0);
    for (mode, label) in [(Breakdown::Recent, "Recent"), (Breakdown::Agents, "Agents"), (Breakdown::Maps, "Maps")] {
        tabs = tabs.child(Button::new(label)
            .variant(if ins.breakdown == mode { ButtonVariant::Neutral } else { ButtonVariant::Ghost })
            .on_press(move |s: &mut AppState| {
                if let Some(ins) = &mut s.inspector { ins.breakdown = mode; }
            }).build(k));
    }
    body = body.child(tabs);
    if ins.breakdown != Breakdown::Recent {
        let by_agent = ins.breakdown == Breakdown::Agents;
        let active = if by_agent { context_agent } else { context_map };
        let mut bar = row().center_y().justify_between()
            .child(text(format!("Last 90 days · {} matches loaded", sample.len()))
                .font(ui_style(k, 12.0)).color(k.c.text_muted));
        if ins.loading {
            bar = bar.child(text(format!("{}/{}", ins.loaded_count, ins.total_count))
                .font(tabular_style(k, 12.0)).color(k.c.text_muted));
        } else if ins.total_count >= ins.page_size && ins.rate_limited_secs.is_none()
            && ins.matches.iter().chain(&ins.older).all(|m| m.started_at >= now - 90 * 86400)
        {
            bar = bar.child(Button::new("Load older")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut AppState| s.load_older_matches()).build(k));
        }
        body = body.child(bar).child(breakdown_table(s, k, &sample, by_agent, active));
    } else {
        if !ins.matches.is_empty() {
            body = body.child(outcome_strip(&ins.matches, k));
        } else if !ins.loading {
            body = body.child(text("No competitive matches loaded")
                .font(ui_style(k, 12.0)).color(k.c.text_faint));
        }

        // Aligned Tabular Match History (all key stats visible inline per row)
        let mut match_list = col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .clip_soft(0.0)
            .child(
                row()
                    .h(26.0)
                    .px(10.0)
                    .gap(6.0)
                    .center_y()
                    .fill(k.c.layer_02)
                    .child(el().w(14.0))
                    .child(el().grow(1.0).child(text("Map").font(ui_style(k, 10.5)).color(k.c.text_faint)))
                    .child(el().w(40.0).child(text("Score").font(ui_style(k, 10.5)).color(k.c.text_faint)))
                    .child(el().w(58.0).child(text("K/D/A").font(ui_style(k, 10.5)).color(k.c.text_faint)))
                    .child(el().w(30.0).child(text("ACS").font(ui_style(k, 10.5)).color(k.c.text_faint)))
                    .child(el().w(32.0).child(text("HS%").font(ui_style(k, 10.5)).color(k.c.text_faint)))
                    .child(el().w(34.0).child(text("RR").font(ui_style(k, 10.5)).color(k.c.text_faint))),
            );
        for (idx, mt) in ins.matches.iter().enumerate() {
            if idx > 0 {
                match_list = match_list.child(el().h(0.5).mx(10.0).fill(k.c.border_muted));
            }
            let map = s
                .resolve_map_name(&mt.map_id)
                .unwrap_or_else(|| "Map".to_string());
            let score = match (mt.ally_rounds, mt.enemy_rounds) {
                (Some(a), Some(e)) => format!("{a}–{e}"),
                _ => "—".to_string(),
            };
            let kda = format!("{}/{}/{}", mt.kills, mt.deaths, mt.assists);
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
            let (rr_str, rr_color) = match mt.rr_delta {
                Some(d) if d > 0 => (format!("+{d}"), k.c.success.fg),
                Some(d) if d < 0 => (format!("{d}"), k.c.danger.fg),
                Some(_) => ("0".to_string(), k.c.text_muted),
                None => ("—".to_string(), k.c.text_faint),
            };

            let row_el = row()
                .key(format!("ins-match-{}", mt.match_id))
                .h(34.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .hover(k.c.hover)
                .child(outcome_mark(mt.outcome, k))
                .child(
                    row()
                        .grow(1.0)
                        .gap(6.0)
                        .center_y()
                        .child(agent_portrait(k, s.agent_image(&mt.agent_id), 20.0))
                        .child(text(map).font(ui_medium_style(k, 12.0)).color(k.c.text_base)),
                )
                .child(
                    el().w(40.0)
                        .child(text(score).font(tabular_style(k, 12.0)).color(k.c.text_base)),
                )
                .child(
                    el().w(58.0)
                        .child(text(kda).font(tabular_style(k, 11.5)).color(k.c.text_muted)),
                )
                .child(
                    el().w(30.0)
                        .child(text(acs).font(tabular_style(k, 11.5)).color(k.c.text_muted)),
                )
                .child(
                    el().w(32.0)
                        .child(text(hs).font(tabular_style(k, 11.5)).color(k.c.text_muted)),
                )
                .child(
                    el().w(34.0)
                        .child(text(rr_str).font(tabular_style(k, 12.0)).color(rr_color)),
                );
            match_list = match_list.child(row_el);
        }
        if !ins.matches.is_empty() {
            body = body.child(match_list);
        }
    }

    // Rename History section
    if s.settings.rename_history_enabled {
        let mut rename_box = col()
            .gap(4.0)
            .pt(4.0)
            .child(
                text("Rename History")
                    .font(ui_medium_style(k, 13.0))
                    .color(k.c.text_base),
            );
        if !proj.can_show_aliases {
            rename_box = rename_box.child(
                text(if s.settings.streamer_mode { "Hidden while Streamer Mode is active" } else { "Riot ID unavailable" })
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_faint),
            );
        } else if let Some(rec) = &record
            && !rec.previous_aliases.is_empty()
        {
            for alias in &rec.previous_aliases {
                rename_box = rename_box.child(
                    text(format!("Seen as {}", alias.riot_id()))
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_muted),
                );
            }
        } else {
            rename_box = rename_box.child(
                text("No earlier names recorded")
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_faint),
            );
        }
        body = body.child(rename_box);
    }

    // Radically simplified Dodge List: clean stacked toggle row + optional Note input (NO reasons!)
    if s.settings.dodge_list_enabled {
        let is_flagged = record.as_ref().and_then(|r| r.dodge.as_ref()).is_some();

        let mut dodge_col = col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .padding(12.0)
            .gap(10.0)
            .child(
                row()
                    .gap(12.0)
                    .justify_between()
                    .center_y()
                    .child(
                        col()
                            .grow(1.0)
                            .gap(2.0)
                            .child(
                                text("Dodge List")
                                    .font(ui_medium_style(k, 13.0))
                                    .color(k.c.text_base),
                            )
                            .child(
                                text("Flag this player locally across all accounts.")
                                    .font(ui_style(k, 12.0))
                                    .color(k.c.text_muted),
                            ),
                    )
                    .child(
                        Switch::new(is_flagged)
                            .web()
                            .label("Dodge List")
                            .hide_label()
                            .on_toggle(|s: &mut AppState| s.toggle_dodge_for_inspector())
                            .build(k),
                    ),
            );

        if is_flagged && proj.can_show_note {
            dodge_col = dodge_col.child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(
                        el().grow(1.0).child(
                            TextInput::new(&ins.note_draft)
                                .placeholder("Optional note (e.g., Left early)…")
                                .on_edit(|s: &mut AppState| {
                                    &mut s
                                        .inspector
                                        .as_mut()
                                        .expect("inspector active")
                                        .note_draft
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
        body = body.child(dodge_col);
    }

    col()
        .key("player-inspector")
        .w(440.0)
        .fill(k.c.bg_base)
        .child(header)
        .child(el().h(0.5).fill(k.c.border_muted))
        .child(body)
}

fn percent(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |v| format!("{v:.0}%"))
}

fn breakdown_table(s: &AppState, k: &Kit, sample: &[&MatchSummary], by_agent: bool, active: Option<&str>) -> El {
    let mut groups = std::collections::BTreeMap::<String, Vec<&MatchSummary>>::new();
    for &m in sample {
        let id = if by_agent { &m.agent_id } else { &m.map_id };
        groups.entry(id.to_ascii_lowercase()).or_default().push(m);
    }
    let selected = |id: &str| active.is_some_and(|a| a.eq_ignore_ascii_case(id));
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(id, games)| (!selected(id), std::cmp::Reverse(games.len())));
    let line = |name: String, cells: [String; 5], highlight: bool, header: bool| {
        let color = if header { k.c.text_faint } else { k.c.text_base };
        let mut line = row().px(10.0).center_y().h(if header { 26.0 } else { 32.0 });
        if highlight || header { line = line.fill(k.c.layer_02); }
        line = line.child(text(name).grow(1.0).min_w(0.0).truncate()
            .font(ui_medium_style(k, 12.0)).color(color));
        for (value, width) in cells.into_iter().zip([46.0, 52.0, 54.0, 48.0, 42.0]) {
            line = line.child(el().w(width).child(text(value).font(tabular_style(k, 11.5)).color(color)));
        }
        line
    };
    let mut table = col().fill(k.c.layer_01).border(0.5, k.c.border_muted).radius(k.radius.md)
        .clip_soft(0.0).child(line(if by_agent { "Agent" } else { "Map" }.into(),
            ["Games","WR","K/D","ACS","HS%"].map(String::from), false, true));
    for (id, games) in groups {
        let name = if by_agent { s.resolve_agent_name(&games[0].agent_id) }
            else { s.resolve_map_name(&games[0].map_id) }.unwrap_or_else(|| "—".into());
        let stats = AggregateStats::from_refs(games);
        table = table.child(line(name, [
            stats.sample_count.to_string(), percent(stats.win_rate),
            stats.kd.map_or_else(|| "—".into(), |v| format!("{v:.2}")),
            stats.acs.map_or_else(|| "—".into(), |v| format!("{v:.0}")),
            percent(stats.hs_pct),
        ], selected(&id), false));
    }
    table
}

fn stat_tile(label: &str, value: String, k: &Kit) -> El {
    col()
        .grow(1.0)
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.md)
        .padding(8.0)
        .gap(2.0)
        .child(text(label).font(ui_style(k, 11.0)).color(k.c.text_faint))
        .child(text(value).font(tabular_style(k, 15.0)).color(k.c.text_base))
}
