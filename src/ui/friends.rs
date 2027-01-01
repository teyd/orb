use chrono::{DateTime, Local};
use rune::{Color, El, Key, KeyEvent, ScrollSpec, col, el, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, Collapsible, IconButton, IconButtonVariant, Kit,
    ScrollBar, TextInput,
};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{FriendEntry, FriendRequestDirection, FriendStatus, GamePhase};
use crate::riot::RiotCommand;
use crate::ui::state::{ActiveWhisperState, AppState, FriendsStatus};
use crate::ui::theme::{
    DensityMetrics, ICON_FRIENDS, ICON_HISTORY, disconnected_state_block, selected_row_bg,
    ui_medium_style, ui_style,
};

pub(super) fn recovery(k: &Kit, label: &str, retry: fn(&mut AppState)) -> El {
    row()
        .gap(8.)
        .center_y()
        .child(
            text(label)
                .wrap()
                .font(ui_style(k, 12.5))
                .color(k.c.text_muted),
        )
        .child(
            Button::new("Retry")
                .variant(ButtonVariant::Neutral)
                .on_press(retry)
                .build(k),
        )
}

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
    } else if matches!(s.phase, GamePhase::WaitingForValorant { .. }) {
        actions.push(
            Button::new("Relaunch Riot Client")
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut AppState| {
                    if let Some(tx) = &s.cmd_tx {
                        let _ = tx.send(RiotCommand::RelaunchRiotDirect);
                    }
                })
                .build(k),
        );
        (
            "Riot chat is disconnected (HTTP 503)",
            "Riot Client could not reach chat. Retry or relaunch Riot Client to reconnect.",
        )
    } else {
        (
            "Riot chat is disconnected (HTTP 503)",
            "Retry when chat reconnects in Riot Client.",
        )
    };
    col()
        .key(if blocklist {
            "blocklist-view"
        } else {
            "friends-view"
        })
        .grow(1.0)
        .min_h(0.0)
        .padding(m.page_inset)
        .child(disconnected_state_block(
            k,
            if blocklist {
                &super::theme::ICON_BLOCK
            } else {
                &ICON_FRIENDS
            },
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

    if s.friend_requests_open {
        return view_friend_requests(s, k, m);
    }

    let incoming_count = s
        .friend_requests
        .iter()
        .filter(|r| r.direction == FriendRequestDirection::Incoming)
        .count();
    let requests_label = if incoming_count > 0 {
        format!("Requests ({incoming_count})")
    } else {
        "Requests".to_string()
    };

    let toolbar = row()
        .justify_between()
        .center_y()
        .gap(8.0)
        .child(
            el().grow(1.0).min_w(0.0).max_w(320.0).child(
                TextInput::new(&s.friends_search_edit)
                    .label("Search friends")
                    .width(None)
                    .placeholder("Search friends…")
                    .on_edit(|s: &mut AppState| &mut s.friends_search_edit)
                    .build(k)
                    .key("search-friends"),
            ),
        )
        .child(
            row().gap(8.0).center_y().child(
                Button::new(requests_label)
                    .variant(ButtonVariant::Neutral)
                    .press_on_return(true)
                    .on_press(|s: &mut AppState| {
                        s.friend_requests_open = true;
                        s.friend_request_error = None;
                        s.request_friend_requests();
                    })
                    .build(k)
                    .key("friends-requests-btn"),
            ),
        );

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
                "No friends yet",
                "Open Requests above to add a friend by Name#TAG.",
                Vec::new(),
            ),
            FriendsStatus::Idle => (
                "Connect to Riot Client",
                "Your friends list will appear automatically once Riot Client is ready.",
                Vec::new(),
            ),
        };
        return col()
            .key("friends-view")
            .grow(1.0)
            .min_h(0.0)
            .padding(m.page_inset)
            .gap(m.group_gap)
            .child(toolbar)
            .child(disconnected_state_block(
                k,
                &ICON_FRIENDS,
                title,
                desc,
                actions,
            ));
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
        .child(toolbar);
    if s.friends_status.failed() {
        content = content.child(recovery(
            k,
            "Couldn’t update friends.",
            AppState::request_friends,
        ));
    }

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
            card = card.child(
                el().key(format!("friend-sep-{}", f.puuid))
                    .h(0.5)
                    .mx(m.cell_inset)
                    .fill(k.c.border_muted),
            );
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
            FriendStatus::Offline => el().size(7.0, 7.0).radius(3.5).border(1.0, k.c.text_faint),
        };

        let pill_variant = match f.status {
            FriendStatus::InGame | FriendStatus::AgentSelect => BadgeVariant::Accent,
            FriendStatus::InMenus | FriendStatus::OtherGame => BadgeVariant::Success,
            FriendStatus::Away => BadgeVariant::Warning,
            FriendStatus::Offline => BadgeVariant::Subtle,
        };

        let friend_owned = (*f).clone();
        let friend_for_key = (*f).clone();
        let can_invite = s.phase == GamePhase::Menu
            && s.party_available()
            && matches!(f.status, FriendStatus::InMenus | FriendStatus::OtherGame)
            && s.party.as_ref().is_some_and(|p| {
                !p.is_full()
                    && !p
                        .members
                        .iter()
                        .any(|mem| mem.puuid.eq_ignore_ascii_case(&f.puuid))
            });
        let puuid_low = f.puuid.to_ascii_lowercase();
        let is_inviting = s.party_inviting_puuids.contains(&puuid_low);
        let is_invited = s.party_invited_puuids.contains(&puuid_low);

        let primary_row = row()
            .key(format!("friend-{}", f.puuid))
            .grow(1.0)
            .min_w(0.0)
            .min_h(m.roster_row_h)
            .px(m.cell_inset)
            .py(6.0)
            .justify_between()
            .center_y()
            .focusable(true)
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
                    .min_w(0.0)
                    .shrink()
                    .child(dot)
                    .child(
                        text(&f.game_name)
                            .min_w(0.0)
                            .shrink()
                            .truncate()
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
            );

        let mut outer = row()
            .center_y()
            .fill(if selected {
                selected_row_bg(k)
            } else {
                Color::TRANSPARENT
            })
            .hover(k.c.hover)
            .child(primary_row);

        if can_invite {
            let friend_inv = (*f).clone();
            let inv_label = if is_inviting {
                "Sending…"
            } else if is_invited {
                "Invited"
            } else {
                "Invite"
            };
            outer = outer.child(
                el().pr(m.cell_inset).child(
                    Button::new(inv_label)
                        .variant(ButtonVariant::Ghost)
                        .disabled(is_inviting || is_invited)
                        .press_on_return(true)
                        .on_press(move |s: &mut AppState| s.invite_friend_to_party(&friend_inv))
                        .build(k),
                ),
            );
        }

        card = card.child(outer);
    }

    card
}

fn view_friend_requests(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let header = row().justify_between().center_y().child(
        Button::new("Back to friends")
            .icon(&oc_icons::ARROW_LEFT)
            .variant(ButtonVariant::Ghost)
            .press_on_return(true)
            .on_press(|s: &mut AppState| s.friend_requests_open = false)
            .build(k),
    );

    let mut add_box = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .px(m.cell_inset + 4.0)
        .py(10.0)
        .gap(6.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    el().grow(1.0).min_w(0.0).child(
                        TextInput::new(&s.friend_request_input)
                            .label("Add friend")
                            .width(None)
                            .placeholder("Name#TAG")
                            .on_edit(|s: &mut AppState| &mut s.friend_request_input)
                            .on_submit(|s: &mut AppState, _| s.submit_friend_request())
                            .build(k)
                            .key("add-friend-input"),
                    ),
                )
                .child(
                    Button::new(if s.friend_request_sending {
                        "Sending…"
                    } else {
                        "Send request"
                    })
                    .variant(ButtonVariant::Contrast)
                    .disabled(s.friend_request_sending)
                    .press_on_return(true)
                    .on_press(|s: &mut AppState| s.submit_friend_request())
                    .build(k),
                ),
        );
    if let Some(err) = &s.friend_request_error {
        add_box = add_box.child(
            text(err)
                .wrap()
                .font(ui_style(k, 12.0))
                .color(k.c.danger.fg),
        );
    }

    let incoming: Vec<&crate::models::FriendRequest> = s
        .friend_requests
        .iter()
        .filter(|r| r.direction == FriendRequestDirection::Incoming)
        .collect();
    let outgoing: Vec<&crate::models::FriendRequest> = s
        .friend_requests
        .iter()
        .filter(|r| r.direction == FriendRequestDirection::Outgoing)
        .collect();

    let mut page = col()
        .key("friend-requests-view")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(m.page_inset)
        .gap(m.group_gap)
        .child(header)
        .child(add_box);

    if s.friend_requests_status.failed() {
        page = page.child(recovery(
            k,
            "Couldn’t update requests.",
            AppState::request_friend_requests,
        ));
        if s.friend_requests.is_empty() {
            return page;
        }
    }
    if s.friend_requests_status == FriendsStatus::Loading && s.friend_requests.is_empty() {
        page = page.child(
            el().fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .padding(m.page_inset)
                .child(
                    text("Loading requests…")
                        .font(ui_style(k, 13.0))
                        .color(k.c.text_muted),
                ),
        );
    } else if incoming.is_empty() && outgoing.is_empty() {
        page = page.child(
            el().fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .padding(m.page_inset)
                .child(
                    text("No pending requests.")
                        .font(ui_style(k, 13.0))
                        .color(k.c.text_muted),
                ),
        );
    } else {
        if !incoming.is_empty() {
            let mut card = col()
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .clip_soft(0.0);
            for (idx, req) in incoming.iter().enumerate() {
                if idx > 0 {
                    card = card.child(
                        el().key(format!("freq-in-sep-{}", req.pid))
                            .h(0.5)
                            .mx(m.cell_inset)
                            .fill(k.c.border_muted),
                    );
                }
                let busy = s.friend_request_pending_pids.contains(&req.pid);
                let req_acc = (*req).clone();
                let pid_dec = req.pid.clone();
                card = card.child(
                    row()
                        .key(format!("freq-in-{}", req.pid))
                        .min_h(m.roster_row_h)
                        .px(m.cell_inset)
                        .py(6.0)
                        .justify_between()
                        .center_y()
                        .gap(10.0)
                        .child(
                            row()
                                .min_w(0.0)
                                .shrink()
                                .center_y()
                                .child(
                                    text(&req.game_name)
                                        .min_w(0.0)
                                        .shrink()
                                        .truncate()
                                        .font(ui_medium_style(k, 13.0))
                                        .color(k.c.text_base),
                                )
                                .child(
                                    text(format!("#{}", req.tag_line))
                                        .font(ui_style(k, 12.0))
                                        .color(k.c.text_faint),
                                ),
                        )
                        .child(
                            row()
                                .gap(8.0)
                                .center_y()
                                .child(
                                    Button::new("Accept")
                                        .variant(ButtonVariant::Neutral)
                                        .disabled(busy)
                                        .press_on_return(true)
                                        .on_press(move |s: &mut AppState| {
                                            s.accept_friend_request(&req_acc);
                                        })
                                        .build(k),
                                )
                                .child(
                                    Button::new("Decline")
                                        .variant(ButtonVariant::Ghost)
                                        .disabled(busy)
                                        .press_on_return(true)
                                        .on_press(move |s: &mut AppState| {
                                            s.delete_friend_request(&pid_dec);
                                        })
                                        .build(k),
                                ),
                        ),
                );
            }
            page = page.child(
                col()
                    .gap(6.0)
                    .child(
                        text(format!("Incoming ({})", incoming.len()))
                            .font(ui_medium_style(k, 12.0))
                            .color(k.c.text_muted),
                    )
                    .child(card),
            );
        }

        if !outgoing.is_empty() {
            let mut card = col()
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .clip_soft(0.0);
            for (idx, req) in outgoing.iter().enumerate() {
                if idx > 0 {
                    card = card.child(
                        el().key(format!("freq-out-sep-{}", req.pid))
                            .h(0.5)
                            .mx(m.cell_inset)
                            .fill(k.c.border_muted),
                    );
                }
                let busy = s.friend_request_pending_pids.contains(&req.pid);
                let pid_cancel = req.pid.clone();
                card = card.child(
                    row()
                        .key(format!("freq-out-{}", req.pid))
                        .min_h(m.roster_row_h)
                        .px(m.cell_inset)
                        .py(6.0)
                        .justify_between()
                        .center_y()
                        .gap(10.0)
                        .child(
                            row()
                                .min_w(0.0)
                                .shrink()
                                .center_y()
                                .child(
                                    text(&req.game_name)
                                        .min_w(0.0)
                                        .shrink()
                                        .truncate()
                                        .font(ui_medium_style(k, 13.0))
                                        .color(k.c.text_base),
                                )
                                .child(
                                    text(format!("#{}", req.tag_line))
                                        .font(ui_style(k, 12.0))
                                        .color(k.c.text_faint),
                                ),
                        )
                        .child(
                            Button::new("Cancel")
                                .variant(ButtonVariant::Ghost)
                                .disabled(busy)
                                .press_on_return(true)
                                .on_press(move |s: &mut AppState| {
                                    s.delete_friend_request(&pid_cancel);
                                })
                                .build(k),
                        ),
                );
            }
            page = page.child(
                col()
                    .gap(6.0)
                    .child(
                        text(format!("Outgoing ({})", outgoing.len()))
                            .font(ui_medium_style(k, 12.0))
                            .color(k.c.text_muted),
                    )
                    .child(card),
            );
        }
    }

    page.scroll_bar(k)
}

/// Right-side Whisper chat drawer shown when a friend is selected on the Friends page.
pub fn view_whisper_panel(w: &ActiveWhisperState, k: &Kit, _m: DensityMetrics) -> El {
    let (name, tag) = w
        .riot_id
        .split_at(w.riot_id.rfind('#').unwrap_or(w.riot_id.len()));
    let header = row()
        .h(46.0)
        .px(16.0)
        .gap(8.0)
        .justify_between()
        .center_y()
        .child(
            row()
                .min_w(0.0)
                .shrink()
                .help(&w.riot_id)
                .center_y()
                .child(
                    text(name)
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .font(ui_medium_style(k, 14.0))
                        .color(k.c.text_base),
                )
                .child(text(tag).font(ui_style(k, 13.0)).color(k.c.text_muted)),
        )
        .child(
            row()
                .gap(4.0)
                .center_y()
                .child(
                    IconButton::new(&ICON_HISTORY)
                        .variant(IconButtonVariant::GhostMuted)
                        .label("View encounters")
                        .help("View local encounters")
                        .press_on_return(true)
                        .on_press(|s: &mut AppState| s.open_whisper_inspector())
                        .build(k)
                        .key("whisper-encounters"),
                )
                .child(
                    IconButton::new(&oc_icons::CLOSE)
                        .variant(IconButtonVariant::GhostMuted)
                        .label("Close whisper chat")
                        .help("Close (Esc)")
                        .press_on_return(true)
                        .on_press(|s: &mut AppState| s.active_whisper = None)
                        .build(k),
                ),
        );

    let mut msg_list = col().gap(8.0).padding(16.0);
    if w.read_failed {
        msg_list = msg_list.child(recovery(
            k,
            "Couldn’t load new messages.",
            AppState::request_transcript,
        ));
    }
    if w.loading && w.messages.is_empty() {
        msg_list = msg_list.child(
            text("Loading recent messages…")
                .font(ui_style(k, 12.5))
                .color(k.c.text_muted),
        );
    } else if w.messages.is_empty() && !w.read_failed {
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
                        .placeholder("Write a message…")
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
