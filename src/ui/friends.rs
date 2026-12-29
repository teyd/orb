use rune::{Color, El, ScrollSpec, col, el, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit, TextInput};

use crate::models::{FriendEntry, FriendStatus, GamePhase};
use crate::riot::RiotCommand;
use crate::ui::state::{AppState, FriendsStatus};
use crate::ui::theme::{
    DensityMetrics, ICON_FRIENDS, disconnected_state_block, selected_row_bg, ui_medium_style,
    ui_style,
};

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
                "Riot Client isn’t connected",
                "Sign in to Riot Client to see your friends list. VALORANT doesn’t need to be open.",
                vec![
                    Button::new("Open Riot Client")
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
            FriendsStatus::Loading => (
                "Loading friends…",
                "Reading your friends list from Riot Client.",
                Vec::new(),
            ),
            FriendsStatus::Failed => (
                "Couldn’t load friends",
                "Riot Client didn’t respond to the local chat request.",
                vec![
                    Button::new("Retry")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut AppState| s.request_friends())
                        .build(k),
                ],
            ),
            FriendsStatus::Loaded => (
                "No friends yet",
                "Your Riot friends list is currently empty.",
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
        let header = row()
            .px(10.0)
            .py(6.0)
            .radius(k.radius.md)
            .justify_between()
            .center_y()
            .hover(k.c.hover)
            .on_press(|s: &mut AppState| s.friends_offline_open = !s.friends_offline_open)
            .child(
                text(format!("Offline ({})", offline.len()))
                    .font(ui_medium_style(k, 12.0))
                    .color(k.c.text_faint),
            )
            .child(
                text(if show_offline { "Hide" } else { "Show" })
                    .font(ui_style(k, 11.0))
                    .color(k.c.text_faint),
            );
        if show_offline {
            content = content
                .child(header)
                .child(friend_rows_card(&offline, s, k, m));
        } else {
            content = content.child(header);
        }
    }

    content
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
            .inspector
            .as_ref()
            .is_some_and(|ins| ins.puuid.eq_ignore_ascii_case(&f.puuid));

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

        let puuid = f.puuid.clone();
        card = card.child(
            row()
                .key(format!("friend-{}", f.puuid))
                .min_h(m.roster_row_h)
                .px(m.cell_inset)
                .py(6.0)
                .justify_between()
                .center_y()
                .fill(if selected {
                    selected_row_bg(k)
                } else {
                    Color::TRANSPARENT
                })
                .hover(k.c.hover)
                .on_press(move |s: &mut AppState| s.open_inspector(puuid.clone()))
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
