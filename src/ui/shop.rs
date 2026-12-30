use rune::{Color, El, ScrollSpec, SurfaceFit, col, el, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit, ScrollBar};

use crate::models::{GamePhase, NightMarketOffer, ShopOfferItem};
use crate::riot::RiotCommand;
use crate::ui::state::{AppState, ShopStatus};
use crate::ui::theme::{
    DensityMetrics, ICON_SHOP, disconnected_state_block, tabular_style, ui_medium_style, ui_style,
};

pub fn view_shop(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let mut page = col()
        .key("shop-view")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(m.page_inset)
        .gap(16.0);

    let retry = || Button::new("Retry")
        .variant(ButtonVariant::Neutral)
        .on_press(|s: &mut AppState| s.request_shop(true))
        .build(k);
    let Some(shop) = &s.shop else {
        let (title, hint, actions) = match s.shop_status {
            ShopStatus::Loading => (
                "Loading daily offers…",
                "Fetching your storefront from VALORANT.",
                Vec::new(),
            ),
            ShopStatus::Failed => (
                "Couldn’t load the shop",
                "Check your VALORANT connection and try again.",
                vec![retry()],
            ),
            ShopStatus::Limited => (
                "Shop temporarily unavailable",
                "Retry will appear once Riot allows more requests.",
                Vec::new(),
            ),
            _ if matches!(s.phase, GamePhase::WaitingForRiot) => (
                "Riot Client isn’t connected",
                "Open Riot Client and launch VALORANT. Your daily store loads automatically.",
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
            ),
            _ => (
                "VALORANT isn’t running",
                "Start VALORANT to view your daily store, bundles, and wallet.",
                Vec::new(),
            ),
        };
        return page.child(disconnected_state_block(k, &ICON_SHOP, title, hint, actions));
    };

    let note = |label: &str| text(label).font(ui_style(k, 12.0)).color(k.c.text_muted);
    let action = match s.shop_status {
        ShopStatus::Loading => note("Refreshing…"),
        ShopStatus::Fresh => note("Updated"),
        ShopStatus::Limited => note("Rate limited"),
        ShopStatus::Failed => row().gap(8.0).center_y().child(note("Refresh failed")).child(retry()),
        ShopStatus::Idle => Button::new("Refresh")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppState| s.request_shop(true))
            .build(k),
    };

    // Wallet strip + Daily Reset countdown
    let wallet_strip = row()
        .justify_between()
        .center_y()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .px(14.0)
        .py(10.0)
        .child(
            row()
                .gap(20.0)
                .center_y()
                .child(wallet_item("VP", shop.wallet.vp, k.c.text_accent, k))
                .child(wallet_item("Radianite", shop.wallet.radianite, k.c.text_base, k))
                .child(wallet_item(
                    "Kingdom Credits",
                    shop.wallet.kingdom_credits,
                    k.c.text_muted,
                    k,
                )),
        )
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(
                    text(format!(
                        "Daily reset · {}",
                        format_duration(shop.daily_remaining_secs)
                    ))
                    .font(tabular_style(k, 12.0))
                    .color(k.c.text_faint),
                )
                .child(action),
        );

    page = page.child(wallet_strip);

    // 4 Daily Skin Offers
    let mut offers_row = row().gap(12.0);
    for offer in &shop.daily_offers {
        offers_row = offers_row.child(daily_offer_card(s, offer, k));
    }
    page = page.child(
        col()
            .gap(8.0)
            .child(
                text("Daily Offers")
                    .font(ui_medium_style(k, 14.0))
                    .color(k.c.text_base),
            )
            .child(if shop.daily_offers.is_empty() {
                note("No daily offers available.")
            } else {
                offers_row
            }),
    );

    // Featured Bundle Strip
    if let Some(bundle) = &shop.featured_bundle {
        let img_slot = if let Some(img) = s.shop_image(&bundle.bundle_uuid) {
            el().w(144.0)
                .h(68.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .pixels_fit(img.pixels(), SurfaceFit::Fill)
        } else {
            el().w(144.0)
                .h(68.0)
                .radius(6.0)
                .fill(k.c.layer_02)
                .border(0.5, k.c.border_muted)
                .center_y()
                .px(12.0)
                .child(text("Bundle").font(ui_style(k, 12.0)).color(k.c.text_faint))
        };

        let price_str = bundle
            .total_vp
            .map(|vp| format!("{} VP", format_thousands(vp)))
            .unwrap_or_else(|| "—".to_string());

        page = page.child(
            col()
                .gap(8.0)
                .child(
                    text("Featured Bundle")
                        .font(ui_medium_style(k, 14.0))
                        .color(k.c.text_base),
                )
                .child(
                    row()
                        .fill(k.c.layer_01)
                        .border(0.5, k.c.border_muted)
                        .radius(k.radius.lg)
                        .padding(12.0)
                        .gap(16.0)
                        .center_y()
                        .justify_between()
                        .child(
                            row()
                                .gap(16.0)
                                .center_y()
                                .child(img_slot)
                                .child(
                                    col()
                                        .gap(4.0)
                                        .child(
                                            text(&bundle.display_name)
                                                .font(ui_medium_style(k, 15.0))
                                                .color(k.c.text_base),
                                        )
                                        .child(
                                            text(format!(
                                                "Ends in {}",
                                                format_duration(bundle.remaining_secs)
                                            ))
                                            .font(tabular_style(k, 12.0))
                                            .color(k.c.text_faint),
                                        ),
                                ),
                        )
                        .child(
                            text(price_str)
                                .font(tabular_style(k, 15.0))
                                .color(k.c.text_base),
                        ),
                ),
        );
    }

    // Night Market (shown only when active)
    if !shop.night_market.is_empty() {
        let mut nm_row = row().gap(12.0);
        for offer in &shop.night_market {
            nm_row = nm_row.child(night_market_card(s, offer, k));
        }
        let nm_header = match shop.night_market_remaining_secs {
            Some(secs) => format!("Night Market · {}", format_duration(secs)),
            None => "Night Market".to_string(),
        };
        page = page.child(
            col()
                .gap(8.0)
                .child(
                    text(nm_header)
                        .font(ui_medium_style(k, 14.0))
                        .color(k.c.text_base),
                )
                .child(nm_row),
        );
    }

    page.scroll_bar(k)
}

fn wallet_item(label: &str, amount: i64, color: Color, k: &Kit) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(
            text(format_thousands(amount))
                .font(tabular_style(k, 14.0))
                .color(color),
        )
        .child(text(label).font(ui_style(k, 12.0)).color(k.c.text_faint))
}

fn daily_offer_card(s: &AppState, offer: &ShopOfferItem, k: &Kit) -> El {
    let accent = Color::srgb(offer.tier_color_rgb);
    let art = if let Some(img) = s.shop_image(&offer.offer_id) {
        el().w_full()
            .min_w(0.0)
            .h(92.0)
            .pixels_fit(img.pixels(), SurfaceFit::Fit)
    } else {
        el().w_full()
            .min_w(0.0)
            .h(92.0)
            .radius(6.0)
            .fill(accent.alpha(0.08))
            .center_y()
            .px(12.0)
            .child(
                text(&offer.tier_name)
                    .font(ui_style(k, 12.0))
                    .color(accent),
            )
    };

    col()
        .key(format!("shop-offer-{}", offer.offer_id))
        .grow(1.0)
        .min_w(0.0)
        .fill(k.c.layer_01)
        .border(0.5, accent.alpha(0.45))
        .radius(k.radius.lg)
        .padding(12.0)
        .gap(10.0)
        .clip_soft(0.0)
        .child(art)
        .child(
            text(&offer.display_name)
                .font(ui_medium_style(k, 13.0))
                .color(k.c.text_base),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(text(&offer.tier_name).font(ui_style(k, 11.0)).color(accent))
                .child(
                    text(format!("{} VP", format_thousands(offer.cost_vp)))
                        .font(tabular_style(k, 13.0))
                        .color(k.c.text_base),
                ),
        )
}

fn night_market_card(s: &AppState, offer: &NightMarketOffer, k: &Kit) -> El {
    let accent = Color::srgb(offer.tier_color_rgb);
    let art = if let Some(img) = s.shop_image(&offer.offer_id) {
        el().h(84.0).pixels_fit(img.pixels(), SurfaceFit::Fit)
    } else {
        el().h(84.0)
            .radius(6.0)
            .fill(accent.alpha(0.08))
            .center_y()
            .px(12.0)
            .child(text(&offer.tier_name).font(ui_style(k, 12.0)).color(accent))
    };

    col()
        .key(format!("nm-offer-{}", offer.offer_id))
        .grow(1.0)
        .fill(k.c.layer_01)
        .border(0.5, accent.alpha(0.45))
        .radius(k.radius.lg)
        .padding(12.0)
        .gap(8.0)
        .child(
            row().justify_between().center_y().child(
                Badge::new(format!("-{}%", offer.discount_percent))
                    .variant(BadgeVariant::Success)
                    .build(k),
            ),
        )
        .child(art)
        .child(
            text(&offer.display_name)
                .font(ui_medium_style(k, 13.0))
                .color(k.c.text_base),
        )
        .child(
            row()
                .justify_between()
                .center_y()
                .child(
                    text(format!("{} VP", format_thousands(offer.base_vp)))
                        .font(tabular_style(k, 11.0))
                        .color(k.c.text_faint),
                )
                .child(
                    text(format!("{} VP", format_thousands(offer.discount_vp)))
                        .font(tabular_style(k, 13.0))
                        .color(k.c.success.fg),
                ),
        )
}

fn format_thousands(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 && ch != '-' {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn format_duration(secs: i64) -> String {
    if secs <= 60 {
        return "<1m".to_string();
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else {
        format!("{hours}h {mins}m")
    }
}
