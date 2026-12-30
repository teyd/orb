use chrono::{DateTime, Local};
use rune::{Color, El, Key, KeyEvent, ScrollSpec, col, el, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, Collapsible, IconButton, IconButtonVariant, Kit,
    ScrollBar, SegmentedControl, TextInput,
};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{FriendEntry, FriendStatus, GamePhase, PresenceMode};
use crate::riot::RiotCommand;
use crate::ui::state::{ActiveWhisperState, AppState, FriendsStatus};
use crate::ui::theme::{
    DensityMetrics, ICON_FRIENDS, disconnected_state_block, selected_row_bg, ui_medium_style,
    ui_style,
};

pub(super) fn chat_unavailable(s: &AppState, k: &Kit, m: DensityMetrics, blocklist: bool) -> El {
    let status = if blocklist {
        s.blocklist_status
    } else {
        s.friends_status
    };
    let is_stopped_404 = status == FriendsStatus::ChatStopped;
    let mut actions = vec![
        Button::new("Retry")
            .variant(ButtonVariant::Neutral)
            .on_press(move |s: &mut AppState| {
                if blocklist {
                    s.request_blocklist();
                } else {
                    s.request_friends();
                }
            })
            .build(k),
    ];

    let (title, message) = if is_stopped_404 {
        (
            "Riot chat is paused (HTTP 404)",
            "Riot Client stops local chat when minimized to the background or before VALORANT launches. Reopen Riot Client or start VALORANT, then retry.",
        )
    } else if s.presence_proxy_tls_rejected {
        if matches!(s.phase, GamePhase::WaitingForValorant { .. }) {
            actions.push(
                Button::new("Relaunch Direct (Online)")
                    .variant(ButtonVariant::Contrast)
                    .on_press(|s: &mut AppState| {
                        s.set_presence_mode(PresenceMode::Online);
                        if let Some(tx) = &s.cmd_tx {
                            let _ = tx.send(RiotCommand::RelaunchRiotDirect);
                        }
                    })
                    .build(k),
            );
        }
        (
            "Riot chat is disconnected (HTTP 503)",
            "Riot Client rejected the local proxy TLS certificate. Relaunch Riot Client directly in Online mode to restore chat.",
        )
    } else if s.presence_proxy_sessions > 0 {
        (
            "Riot chat is disconnected (HTTP 503)",
            "Wait for chat to reconnect in Riot Client, then retry.",
        )
    } else if matches!(s.phase, GamePhase::WaitingForValorant { .. }) {
        actions.push(
            Button::new("Relaunch Riot Client (Online)")
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut AppState| {
                    s.set_presence_mode(PresenceMode::Online);
                    if let Some(tx) = &s.cmd_tx {
                        let _ = tx.send(RiotCommand::RelaunchRiotDirect);
                    }
                })
                .build(k),
        );
        (
            "Riot chat is disconnected (HTTP 503)",
            "Riot Client could not reach chat (for example, after an Orb restart). Relaunch Riot Client directly in Online mode to reconnect.",
        )
    } else {
        (
            "Riot chat is disconnected (HTTP 503)",
            "Retry when chat reconnects. If Orb restarted while proxied, close VALORANT and relaunch Riot Client in Online mode.",
        )
    };
    col()
        .key(if blocklist { "blocklist-view" } else { "friends-view" })
        .grow(1.0)
        .min_h(0.0)
        .padding(m.page_inset)
        .child(disconnected_state_block(
            k,
            if blocklist { &super::theme::ICON_BLOCK } else { &ICON_FRIENDS },
            title,
            message,
            actions,
        ))
}

pub fn view_friends(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let riot_offline = matches!(s.phase, GamePhase::WaitingForRiot);
    if riot_offline && s.friends.is_empty() {
        return col()
            .key("friends-view")
            .grow(1.0)
            .min_h(0.0)
            .padding(m.page_inset)
            .child(disconnected_state_block(
                k,
                &ICON_FRIENDS,
                "Waiting for Riot Client",
                "Sign in to Riot Client to view your friends list.",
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
            ));
    }

    if s.friends.is_empty() {
        let (title, desc, actions) = match s.friends_status {
            FriendsStatus::ChatStopped | FriendsStatus::ChatUnavailable => {
                return chat_unavailable(s, k, m, false);
            }
            FriendsStatus::Loading => (
                "Loading friends…",
                "Reading your friends list from Riot Client.",
                Vec::new(),
            ),
            FriendsStatus::Failed => (
                "Couldn’t load friends",
                "Riot chat is unavailable. Retry once the friends list loads in Riot Client.",
                vec![
                    Button::new("Retry")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut AppState| s.request_friends())
                        .build(k),
                ],
            ),
            FriendsStatus::Loaded => (
                "No friends returned",
                "If you expected friends here, check Riot chat and refresh.",
                vec![
                    Button::new("Refresh")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut AppState| s.request_friends())
                        .build(k),
                ],
            ),
            FriendsStatus::Idle => (
                "Connect to Riot Client",
                "Your friends list will appear automatically once Riot Client is ready.",
                vec![
                    Button::new("Refresh")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut AppState| s.request_friends())
                        .build(k),
                ],
            ),
        };
        return col()
            .key("friends-view")
            .grow(1.0)
            .min_h(0.0)
            .padding(m.page_inset)
            .child(disconnected_state_block(k, &ICON_FRIENDS, title, desc, actions));
    }

    let query = s.friends_search_edit.text.trim().to_ascii_lowercase();
    let filtered: Vec<&FriendEntry> = s
        .friends
        .iter()
        .filter(|f| {
            if query.is_empty() {
                return true;
            }
            f.riot_id().to_ascii_lowercase().contains(&query)
        })
        .collect();

    let in_game: Vec<&FriendEntry> = filtered
        .iter()
        .copied()
        .filter(|f| matches!(f.status, FriendStatus::InGame | FriendStatus::AgentSelect))
        .collect();
    let online: Vec<&FriendEntry> = filtered
        .iter()
        .copied()
        .filter(|f| matches!(f.status, FriendStatus::InMenus | FriendStatus::OtherGame))
        .collect();
    let away: Vec<&FriendEntry> = filtered
        .iter()
        .copied()
        .filter(|f| f.status == FriendStatus::Away)
        .collect();
    let offline: Vec<&FriendEntry> = filtered
        .iter()
        .copied()
        .filter(|f| f.status == FriendStatus::Offline)
        .collect();

    let mut content = col()
        .key("friends-view")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(m.page_inset)
        .gap(m.group_gap)
        .child(presence_status_card(s, k, m))
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    TextInput::new(&s.friends_search_edit)
                        .width(Some(280.0))
                        .placeholder("Search friends…")
                        .on_edit(|s: &mut AppState| &mut s.friends_search_edit)
                        .build(k),
                )
                .child(
                    Button::new("Refresh")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| s.request_friends())
                        .build(k),
                ),
        );

    if filtered.is_empty() {
        return content.child(
            el().fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .padding(m.page_inset)
                .child(
                    text("No friends matching your search.")
                        .font(ui_style(k, 13.0))
                        .color(k.c.text_muted),
                ),
        );
    }

    if !in_game.is_empty() {
        content = content.child(friend_group("In-Game", &in_game, s, k, m));
    }
    if !online.is_empty() {
        content = content.child(friend_group("Online / Menu", &online, s, k, m));
    }
    if !away.is_empty() {
        content = content.child(friend_group("Away", &away, s, k, m));
    }
    if !offline.is_empty() {
        let show_offline = s.friends_offline_open || !query.is_empty();
        content = content.child(
            Collapsible::new(format!("Offline ({})", offline.len()), show_offline)
                .key("offline-friends-section")
                .ghost()
                .on_toggle(|s: &mut AppState| s.friends_offline_open = !s.friends_offline_open)
                .child(friend_rows_card(&offline, s, k, m))
                .build(k),
        );
    }

    content.scroll_bar(k)
}

fn friend_group(
    title: &str,
    items: &[&FriendEntry],
    s: &AppState,
    k: &Kit,
    m: DensityMetrics,
) -> El {
    col()
        .gap(6.0)
        .child(
            text(format!("{title} ({})", items.len()))
                .font(ui_medium_style(k, 12.0))
                .color(k.c.text_muted),
        )
        .child(friend_rows_card(items, s, k, m))
}

fn friend_rows_card(items: &[&FriendEntry], s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let mut card = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0);

    for (idx, f) in items.iter().enumerate() {
        if idx > 0 {
            card = card.child(el().h(0.5).mx(m.cell_inset).fill(k.c.border_muted));
        }
        let selected = s
            .active_whisper
            .as_ref()
            .is_some_and(|w| w.puuid.eq_ignore_ascii_case(&f.puuid));

        let dot = match f.status {
            FriendStatus::InGame | FriendStatus::AgentSelect => {
                el().size(7.0, 7.0).radius(3.5).fill(k.c.bg_accent)
            }
            FriendStatus::InMenus | FriendStatus::OtherGame => {
                el().size(7.0, 7.0).radius(3.5).fill(k.c.success.fg)
            }
            FriendStatus::Away => el().size(7.0, 7.0).radius(3.5).fill(k.c.warning.fg),
            FriendStatus::Offline => el()
                .size(7.0, 7.0)
                .radius(3.5)
                .border(1.0, k.c.text_faint),
        };

        let pill_variant = match f.status {
            FriendStatus::InGame | FriendStatus::AgentSelect => BadgeVariant::Accent,
            FriendStatus::InMenus | FriendStatus::OtherGame => BadgeVariant::Success,
            FriendStatus::Away => BadgeVariant::Warning,
            FriendStatus::Offline => BadgeVariant::Subtle,
        };

        let friend_owned = (*f).clone();
        let friend_for_key = (*f).clone();
        card = card.child(
            row()
                .key(format!("friend-{}", f.puuid))
                .min_h(m.roster_row_h)
                .px(m.cell_inset)
                .py(6.0)
                .justify_between()
                .center_y()
                .focusable(true)
                .fill(if selected {
                    selected_row_bg(k)
                } else {
                    Color::TRANSPARENT
                })
                .hover(k.c.hover)
                .on_press(move |s: &mut AppState| s.open_whisper(&friend_owned))
                .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
                    if ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ") {
                        s.open_whisper(&friend_for_key);
                        return true;
                    }
                    false
                })
                .child(
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(dot)
                        .child(
                            text(&f.game_name)
                                .font(ui_medium_style(k, 13.0))
                                .color(k.c.text_base),
                        )
                        .child(
                            text(format!("#{}", f.tag_line))
                                .font(ui_style(k, 12.0))
                                .color(k.c.text_faint),
                        ),
                )
                .child(
                    Badge::new(&f.activity_detail)
                        .variant(pill_variant)
                        .build(k),
                ),
        );
    }

    card
}

fn presence_status_card(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let cur = s.settings.presence_mode;
    let chat_broken = matches!(
        s.friends_status,
        FriendsStatus::ChatUnavailable | FriendsStatus::ChatStopped
    );
    let proxied_healthy =
        s.presence_proxy_sessions > 0 && !s.presence_proxy_tls_rejected && !chat_broken;
    let valorant_active = matches!(
        s.phase,
        GamePhase::Menu | GamePhase::InQueue { .. } | GamePhase::PreGame | GamePhase::InGame | GamePhase::PostGame
    );

    let selected_idx = match cur {
        PresenceMode::Online => 0,
        PresenceMode::Offline => 1,
        PresenceMode::Mobile => 2,
    };
    let mode_control = SegmentedControl::new(&["Online", "Invisible", "Mobile"], Some(selected_idx))
        .key("presence-mode-seg")
        .fit()
        .on_pick(|s: &mut AppState, idx: usize, _tx| {
            let mode = match idx {
                1 => PresenceMode::Offline,
                2 => PresenceMode::Mobile,
                _ => PresenceMode::Online,
            };
            s.set_presence_mode(mode);
        })
        .build(k);

    let status_pill = if s.presence_proxy_tls_rejected && cur != PresenceMode::Online {
        let mut status_row = row()
            .gap(8.0)
            .center_y()
            .child(
                Badge::new("Local TLS rejected")
                    .variant(BadgeVariant::Warning)
                    .build(k),
            );
        if !valorant_active {
            status_row = status_row.child(
                Button::new("Relaunch Direct (Online)")
                    .variant(ButtonVariant::Neutral)
                    .on_press(|s: &mut AppState| {
                        s.set_presence_mode(PresenceMode::Online);
                        if let Some(tx) = &s.cmd_tx {
                            let _ = tx.send(RiotCommand::RelaunchRiotDirect);
                        }
                    })
                    .build(k),
            );
        }
        status_row
    } else if proxied_healthy {
        let label = match cur {
            PresenceMode::Online => "Online (proxied)",
            PresenceMode::Offline => "Invisible active",
            PresenceMode::Mobile => "Mobile active",
        };
        Badge::new(label)
            .variant(if cur == PresenceMode::Online {
                BadgeVariant::Subtle
            } else {
                BadgeVariant::Success
            })
            .build(k)
    } else if cur != PresenceMode::Online {
        let mut btn = Button::new(format!("Relaunch Riot Client ({})", cur.label()))
            .variant(ButtonVariant::Neutral)
            .disabled(valorant_active)
            .on_press(|s: &mut AppState| {
                if let Some(tx) = &s.cmd_tx {
                    let _ = tx.send(RiotCommand::RelaunchRiotProxied);
                }
            });
        if valorant_active {
            btn = btn.help("Close VALORANT before relaunching Riot Client in Invisible Mode.");
        }
        btn.build(k)
    } else {
        Badge::new("Direct (Online)")
            .variant(BadgeVariant::Subtle)
            .build(k)
    };

    row()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .px(m.cell_inset + 4.0)
        .py(10.0)
        .justify_between()
        .center_y()
        .gap(12.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    text("Chat status")
                        .font(ui_medium_style(k, 13.0))
                        .color(k.c.text_base),
                )
                .child(mode_control),
        )
        .child(status_pill)
}

/// Right-side Whisper chat drawer shown when a friend is selected on the Friends page.
pub fn view_whisper_panel(w: &ActiveWhisperState, k: &Kit, _m: DensityMetrics) -> El {
    let cid_refresh = w.cid.clone();
    let header = row()
        .h(46.0)
        .px(16.0)
        .justify_between()
        .center_y()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    text(&w.riot_id)
                        .font(ui_medium_style(k, 14.0))
                        .color(k.c.text_base),
                )
                .child(
                    Badge::new("Whisper")
                        .variant(BadgeVariant::Subtle)
                        .build(k),
                ),
        )
        .child(
            row()
                .gap(4.0)
                .center_y()
                .child(
                    Button::new("Refresh")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppState| {
                            if let Some(tx) = &s.cmd_tx {
                                let _ = tx.send(RiotCommand::LoadWhisper {
                                    cid: cid_refresh.clone(),
                                });
                            }
                        })
                        .build(k),
                )
                .child(
                    IconButton::new(&oc_icons::CLOSE)
                        .variant(IconButtonVariant::GhostMuted)
                        .label("Close whisper chat")
                        .help("Close (Esc)")
                        .on_press(|s: &mut AppState| s.active_whisper = None)
                        .build(k),
                ),
        );

    let mut msg_list = col().gap(8.0).padding(16.0);
    if w.loading && w.messages.is_empty() {
        msg_list = msg_list.child(
            text("Loading recent messages…")
                .font(ui_style(k, 12.5))
                .color(k.c.text_muted),
        );
    } else if w.messages.is_empty() {
        msg_list = msg_list.child(
            text("No recent messages. Type below to send a Riot whisper.")
                .font(ui_style(k, 12.5))
                .color(k.c.text_faint),
        );
    } else {
        for msg in &w.messages {
            let ts = DateTime::from_timestamp_millis(msg.time_ms)
                .map(|dt| dt.with_timezone(&Local).format("%H:%M").to_string());
            let mut bubble = col()
                .max_w(300.0)
                .px(10.0)
                .py(7.0)
                .gap(3.0)
                .radius(k.radius.md)
                .fill(if msg.is_self {
                    k.c.layer_03
                } else {
                    k.c.layer_01
                })
                .border(0.5, k.c.border_muted)
                .child(
                    text(&msg.body)
                        .wrap()
                        .font(ui_style(k, 12.5))
                        .color(k.c.text_base),
                );
            if let Some(time_label) = ts {
                let ts_el = text(time_label)
                    .font(ui_style(k, 10.5))
                    .color(k.c.text_faint);
                bubble = bubble.child(if msg.is_self {
                    row().justify_end().child(ts_el)
                } else {
                    row().child(ts_el)
                });
            }
            let line = if msg.is_self {
                row().justify_end().child(bubble)
            } else {
                row().child(bubble)
            };
            msg_list = msg_list.child(line);
        }
    }

    let mut composer_wrap = col();
    if let Some(err) = &w.send_error {
        composer_wrap = composer_wrap.child(
            el().px(12.0).pt(6.0).child(
                text(err)
                    .wrap()
                    .font(ui_style(k, 11.5))
                    .color(k.c.danger.fg),
            ),
        );
    }
    let send_label = if w.sending { "Sending…" } else { "Send" };
    let composer = composer_wrap.child(
        row()
            .px(12.0)
            .py(10.0)
            .gap(8.0)
            .center_y()
            .child(
                el().grow(1.0).min_w(0.0).child(
                    TextInput::new(&w.draft)
                        .width(None)
                        .placeholder(format!("Whisper {}…", w.riot_id))
                        .on_edit(|s: &mut AppState| &mut s.active_whisper.as_mut().unwrap().draft)
                        .on_submit(|s: &mut AppState, _| s.send_active_whisper())
                        .build(k),
                ),
            )
            .child(
                Button::new(send_label)
                    .variant(ButtonVariant::Contrast)
                    .disabled(w.sending)
                    .on_press(|s: &mut AppState| s.send_active_whisper())
                    .build(k),
            ),
    );

    col()
        .key("whisper-panel")
        .w(380.0)
        .min_h(0.0)
        .fill(k.c.bg_base)
        .child(header)
        .child(el().h(0.5).fill(k.c.border_muted))
        .child(
            col()
                .key("whisper-transcript-scroll")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::stick_bottom())
                .child(msg_list)
                .scroll_bar(k),
        )
        .child(el().h(0.5).fill(k.c.border_muted))
        .child(composer)
}
