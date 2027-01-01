use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit,
    ScrollBar,
};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{GamePhase, SavedAccount, tier_short_name};
use crate::riot::RiotCommand;
use crate::ui::state::AppState;
use crate::ui::theme::{
    DensityMetrics, divider_h, rank_icon, tabular_style, ui_medium_style, ui_style,
};

pub fn view_accounts(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    col()
        .key("accounts-view")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(m.page_inset)
        .gap(m.group_gap)
        .child(view_accounts_section(s, k, m))
        .scroll_bar(k)
}

fn view_accounts_section(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let is_connected = s.self_puuid.is_some();
    let mut header_actions = row().key("acct-header-actions").gap(8.0).center_y();
    if !s.valorant_running {
        header_actions = header_actions.child(
            Button::new("Add Account")
                .variant(ButtonVariant::Neutral)
                .on_press(|s: &mut AppState| {
                    if let Some(tx) = &s.cmd_tx {
                        let _ = tx.send(RiotCommand::AddAccount);
                    }
                })
                .build(k)
                .key("acct-add-btn"),
        );
    }
    if is_connected {
        header_actions = header_actions.child(
            Button::new("Save Current Account")
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut AppState| {
                    if let Some(tx) = &s.cmd_tx {
                        let _ = tx.send(RiotCommand::SaveCurrentAccount);
                    }
                })
                .build(k)
                .key("acct-save-btn"),
        );
    }

    let header = row()
        .justify_between()
        .center_y()
        .child(
            col()
                .gap(2.0)
                .child(
                    text("Saved Accounts")
                        .font(ui_medium_style(k, 14.0))
                        .color(k.c.text_base),
                )
                .child(
                    text("Encrypted local Riot sessions. Keep Orb running while playing and switch here instead of signing out in Riot Client.")
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_faint),
                ),
        )
        .child(header_actions);

    let mut section = col().gap(10.0).child(header.key("acct-header"));

    if s.valorant_running {
        section = section.child(
            el().key("acct-val-running")
                .fill(k.c.warning.bg)
                .border(0.5, k.c.warning.border)
                .radius(k.radius.md)
                .px(12.0)
                .py(8.0)
                .child(
                    text("Close VALORANT to switch accounts.")
                        .font(ui_style(k, 12.0))
                        .color(k.c.warning.fg),
                ),
        );
    }

    if s.saved_accounts.is_empty() {
        return section.child(
            el().key("acct-empty")
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .padding(m.page_inset)
                .child(
                    text("Sign in through Riot Client with \"Stay signed in\" enabled, then save your account here for 1-click switching.")
                        .font(ui_style(k, 13.0))
                        .color(k.c.text_muted),
                ),
        );
    }

    let mut list = col()
        .key("acct-list")
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0);

    let mut current_in_list = false;
    for (idx, acct) in s.saved_accounts.iter().enumerate() {
        if idx > 0 {
            list = list.child(
                divider_h(k)
                    .key(format!("acct-sep-{}", acct.puuid))
                    .mx(12.0),
            );
        }
        let is_cur = !matches!(s.phase, GamePhase::WaitingForRiot)
            && s.self_puuid
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(&acct.puuid));
        list = list.child(account_row(s, acct, k, m));
        if is_cur {
            current_in_list = true;
            if let Some(strip) = crate::ui::theme::penalties_strip(s, k, None) {
                list = list.child(
                    el().key("acct-cur-penalties")
                        .px(12.0)
                        .pb(10.0)
                        .child(strip),
                );
            }
        }
    }

    if !current_in_list
        && let Some(strip) = crate::ui::theme::penalties_strip(s, k, Some("Current account"))
    {
        section = section.child(strip);
    }

    section.child(list)
}

fn account_row(s: &AppState, acct: &SavedAccount, k: &Kit, m: DensityMetrics) -> El {
    let is_current = !matches!(s.phase, GamePhase::WaitingForRiot)
        && s.self_puuid
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(&acct.puuid));

    let cur_rank_el = match acct.current_tier {
        Some(tier) if tier > 2 => {
            let rr = acct
                .current_rr
                .map(|r| format!("{r} RR"))
                .unwrap_or_else(|| tier_short_name(tier).to_string());
            row()
                .w(110.0)
                .gap(6.0)
                .center_y()
                .child(rank_icon(
                    k,
                    s.tier_image(tier),
                    m.tier_size,
                    tier_short_name(tier),
                ))
                .child(text(rr).font(tabular_style(k, 12.0)).color(k.c.text_base))
        }
        Some(_) => row()
            .w(110.0)
            .gap(6.0)
            .center_y()
            .child(rank_icon(k, s.tier_image(0), m.tier_size, "—"))
            .child(
                text("Unranked")
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_faint),
            ),
        None => el()
            .w(110.0)
            .child(text("—").font(ui_style(k, 12.0)).color(k.c.text_faint)),
    };

    let peak_el = match acct.peak_tier {
        Some(pt) if pt > 2 => el().w(48.0).center_y().child(rank_icon(
            k,
            s.tier_image(pt),
            m.tier_size,
            tier_short_name(pt),
        )),
        _ => el()
            .w(48.0)
            .child(text("—").font(ui_style(k, 12.0)).color(k.c.text_faint)),
    };

    let lvl_str = acct
        .account_level
        .map(|l| format!("Lvl {l}"))
        .unwrap_or_else(|| "—".to_string());

    let status_badge = if is_current {
        Badge::new("Current")
            .variant(BadgeVariant::Success)
            .build(k)
    } else if acct.has_session {
        Badge::new("Ready").variant(BadgeVariant::Accent).build(k)
    } else {
        Badge::new("Needs sign-in")
            .variant(BadgeVariant::Warning)
            .build(k)
    };

    let puuid_switch = acct.puuid.clone();
    let puuid_delete = acct.puuid.clone();
    let can_switch = acct.has_session && !is_current && !s.valorant_running;
    let action_btn = if can_switch {
        Button::new("Switch")
            .variant(ButtonVariant::Neutral)
            .on_press(move |s: &mut AppState| {
                if let Some(tx) = &s.cmd_tx {
                    let _ = tx.send(RiotCommand::SwitchAccount {
                        target_puuid: puuid_switch.clone(),
                    });
                }
            })
            .build(k)
            .key(format!("acct-switch-{}", acct.puuid))
    } else {
        el().key(format!("acct-switch-empty-{}", acct.puuid))
    };

    let remove_btn = IconButton::new(&oc_icons::CLOSE)
        .control_size(ControlSize::Small)
        .variant(IconButtonVariant::GhostMuted)
        .label("Remove saved account")
        .help("Remove this account from Orb's saved list (does not affect Riot Client or Match History)")
        .on_press(move |s: &mut AppState| {
            if let Some(tx) = &s.cmd_tx {
                let _ = tx.send(RiotCommand::DeleteSavedAccount(puuid_delete.clone()));
            }
        })
        .build(k)
        .key(format!("acct-del-{}", acct.puuid));

    row()
        .key(format!("acct-{}", acct.puuid))
        .min_h(60.0)
        .px(14.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .justify_between()
        .child(
            row()
                .grow(1.0)
                .gap(8.0)
                .center_y()
                .child(
                    text(&acct.game_name)
                        .font(ui_medium_style(k, 13.0))
                        .color(k.c.text_base),
                )
                .child(
                    text(format!("#{}", acct.tag_line))
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_faint),
                )
                .child(if !acct.region.is_empty() {
                    Badge::new(acct.region.to_ascii_uppercase())
                        .variant(BadgeVariant::Subtle)
                        .build(k)
                } else {
                    el()
                }),
        )
        .child(cur_rank_el)
        .child(peak_el)
        .child(
            el().w(56.0).child(
                text(lvl_str)
                    .font(tabular_style(k, 12.0))
                    .color(k.c.text_faint),
            ),
        )
        .child(el().w(96.0).child(status_badge))
        .child(
            row()
                .w(116.0)
                .gap(6.0)
                .center_y()
                .justify_end()
                .child(action_btn)
                .child(remove_btn),
        )
}
