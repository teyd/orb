use rune::{El, ScrollSpec, TextEdit, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, ScrollBar, TextInput};

use crate::models::{BlockedPlayer, GamePhase};
use crate::riot::RiotCommand;
use crate::ui::state::{AppState, FriendsStatus};
use crate::ui::theme::{
    DensityMetrics, ICON_BLOCK, disconnected_state_block, ui_medium_style, ui_style,
};

pub fn view_blocklist(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let riot_offline = matches!(s.phase, GamePhase::WaitingForRiot);
    if riot_offline && s.blocked_players.is_empty() {
        return col()
            .key("blocklist-view")
            .grow(1.0)
            .min_h(0.0)
            .padding(m.page_inset)
            .child(disconnected_state_block(
                k,
                &ICON_BLOCK,
                "Waiting for Riot Client",
                "Sign in to Riot Client to view and manage your blocklist.",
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

    if matches!(
        s.blocklist_status,
        FriendsStatus::ChatStopped | FriendsStatus::ChatUnavailable
    ) && s.blocked_players.is_empty()
    {
        return super::friends::chat_unavailable(s, k, m, true);
    }

    let add_bar = row()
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
                    TextInput::new(&s.block_input)
                        .width(Some(260.0))
                        .placeholder("Riot ID to block (Name#TAG)…")
                        .on_edit(|s: &mut AppState| &mut s.block_input)
                        .on_submit(|s: &mut AppState, _| s.submit_block_player())
                        .build(k),
                )
                .child(
                    Button::new(if s.block_pending {
                        "Blocking…"
                    } else {
                        "Block"
                    })
                    .variant(ButtonVariant::Contrast)
                    .disabled(s.block_pending)
                    .on_press(|s: &mut AppState| s.submit_block_player())
                    .build(k),
                ),
        )
        .child(
            row().gap(8.0).center_y().child(
                TextInput::new(&s.block_search)
                    .label("Filter blocked")
                    .width(Some(200.0))
                    .placeholder("Filter blocked…")
                    .on_edit(|s: &mut AppState| &mut s.block_search)
                    .build(k)
                    .key("search-blocklist"),
            ),
        );

    let q = s.block_search.text.trim().to_ascii_lowercase();
    let filtered: Vec<&BlockedPlayer> = s
        .blocked_players
        .iter()
        .filter(|b| q.is_empty() || b.riot_id().to_ascii_lowercase().contains(&q))
        .collect();

    let body = if s.blocked_players.is_empty() && s.blocklist_status.failed() {
        super::friends::recovery(
            k,
            "Couldn’t load your Riot blocklist.",
            AppState::request_blocklist,
        )
    } else if s.blocked_players.is_empty() {
        let msg = match s.blocklist_status {
            FriendsStatus::Loading => "Loading blocked players from Riot Client…",
            FriendsStatus::Idle => "Waiting for Riot Client…",
            _ => "Your Riot blocklist is empty.",
        };
        col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .padding(m.page_inset)
            .child(text(msg).font(ui_style(k, 13.0)).color(k.c.text_muted))
    } else if filtered.is_empty() {
        row()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .padding(m.page_inset)
            .justify_between()
            .center_y()
            .child(
                text("No blocked players match your filter.")
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
            .child(
                Button::new("Clear")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppState| s.block_search = TextEdit::default())
                    .build(k),
            )
    } else {
        let mut card = col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .clip_soft(0.0);
        for (idx, b) in filtered.iter().enumerate() {
            if idx > 0 {
                card = card.child(
                    el().key(format!("blocked-sep-{}", b.puuid))
                        .h(0.5)
                        .mx(m.cell_inset)
                        .fill(k.c.border_muted),
                );
            }
            let puuid = b.puuid.clone();
            let pid = b.pid.clone();
            let display_name = if b.game_name.is_empty() {
                "Player".to_string()
            } else {
                b.game_name.clone()
            };
            let tag_str = if b.tag_line.is_empty() {
                String::new()
            } else {
                format!("#{}", b.tag_line)
            };
            card = card.child(
                row()
                    .key(format!("blocked-{}", b.puuid))
                    .min_h(m.dir_row_h)
                    .px(m.cell_inset + 4.0)
                    .py(6.0)
                    .justify_between()
                    .center_y()
                    .hover(k.c.hover)
                    .child(
                        row()
                            .gap(2.0)
                            .center_y()
                            .child(
                                text(display_name)
                                    .font(ui_medium_style(k, 13.0))
                                    .color(k.c.text_base),
                            )
                            .child(text(tag_str).font(ui_style(k, 12.0)).color(k.c.text_faint)),
                    )
                    .child(
                        Button::new("Unblock")
                            .variant(ButtonVariant::Ghost)
                            .on_press(move |s: &mut AppState| {
                                s.unblock_player(puuid.clone(), pid.clone());
                            })
                            .build(k),
                    ),
            );
        }
        card
    };

    col()
        .key("blocklist-view")
        .grow(1.0)
        .min_h(0.0)
        .padding(m.page_inset)
        .gap(m.group_gap)
        .child(add_bar)
        .child(
            if !s.blocked_players.is_empty() && s.blocklist_status.failed() {
                super::friends::recovery(
                    k,
                    "Couldn’t update your blocklist.",
                    AppState::request_blocklist,
                )
            } else {
                el()
            },
        )
        .child(
            col()
                .key("blocklist-scroll")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(body)
                .scroll_bar(k),
        )
}
