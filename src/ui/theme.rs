use std::sync::OnceLock;

use rune::{Color, El, Family, Icon, Image, SurfaceFit, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::{
    Badge, ButtonVariant, CopyButton, CopyButtonState, Divider, IconButtonVariant, Kit,
};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{UiDensity, UiFont};

/// Build Orb's high-contrast Solid Dark `Kit` (grounded in `rune-theme-opencode` + `anomalyco/hex`
/// deep neutral surfaces: `#080808` shell, `#121212` panel, `#161616` cards, `#FAFAFA` / `#AEAEAE` text).
/// Cached per `UiFont` to avoid cloning `Kit` on every frame.
pub fn app_kit(font: UiFont) -> &'static Kit {
    static INTER: OnceLock<Kit> = OnceLock::new();
    static SEGOE: OnceLock<Kit> = OnceLock::new();
    static CALIBRI: OnceLock<Kit> = OnceLock::new();

    let slot = match font {
        UiFont::Inter => &INTER,
        UiFont::SegoeUi => &SEGOE,
        UiFont::Calibri => &CALIBRI,
    };
    slot.get_or_init(|| build_app_kit(font))
}

fn build_app_kit(font: UiFont) -> Kit {
    let mut k = rune_theme_opencode::kit(true).clone();
    // Rune resolves installed families on demand and falls back to our bundled Inter.
    if font != UiFont::Inter {
        let ty = &mut k.ty;
        for style in [
            &mut ty.ui,
            &mut ty.ui_medium,
            &mut ty.ui_compact,
            &mut ty.small,
            &mut ty.small_medium,
            &mut ty.body,
            &mut ty.body_medium,
            &mut ty.text_small,
            &mut ty.text_small_medium,
            &mut ty.text_xsmall,
            &mut ty.text_xsmall_medium,
        ] {
            style.family = Family::Named(font.label());
        }
    }
    k.c.page = Color::srgb(0x080808);
    k.c.bg_deep = Color::srgb(0x080808);
    k.c.bg_base = Color::srgb(0x121212);
    k.c.layer_01 = Color::srgb(0x19191E);
    k.c.layer_02 = Color::srgb(0x222228);
    k.c.layer_03 = Color::srgb(0x2B2B33);
    k.c.layer_04 = Color::srgb(0x363641);
    k.c.surface_base = Color::srgb(0x141418);
    k.c.surface_hover = Color::srgb(0x25252C);

    k.c.text_base = Color::srgb(0xFAFAFA);
    k.c.text_muted = Color::srgb(0xB4B4BC);
    k.c.text_faint = Color::srgb(0x8A8A93);

    k.c.border_muted = Color::srgb(0x2F2F38);
    k.c.border_base = Color::srgb(0x3D3D49);
    k.c.border_strong = Color::srgb(0x5A5A68);

    k.c.bg_contrast = Color::srgb(0xF2F2F2);
    k.c.text_contrast = Color::srgb(0x121212);
    k.c.bg_button_neutral = Color::srgb(0x232329);

    k.c.bg_accent = Color::srgb(0x5B82F6);
    k.c.text_accent = Color::srgb(0xA2BCFF);
    k.c.border_focus = Color::srgb(0xA2BCFF);
    k
}

pub fn blue_team() -> Color {
    Color::srgb(0x7AB4FF)
}

pub fn red_team() -> Color {
    Color::srgb(0xFF7B85)
}

pub fn selected_row_bg(k: &Kit) -> Color {
    k.c.layer_03
}

/// Text style with `'tnum' 1` tabular numerals for live numbers (RR, K/D, ACS, HS%, levels).
pub fn tabular_style(k: &Kit, size: f32) -> TextStyle {
    TextStyle {
        size,
        line_height: (size * 1.38).round(),
        ..k.ty.ui
    }
    .features("'tnum' 1")
}

pub fn ui_style(k: &Kit, size: f32) -> TextStyle {
    TextStyle {
        size,
        line_height: (size * 1.38).round(),
        ..k.ty.ui
    }
}

pub fn ui_medium_style(k: &Kit, size: f32) -> TextStyle {
    TextStyle {
        size,
        line_height: (size * 1.38).round(),
        ..k.ty.ui_medium
    }
}

pub fn mono_style(k: &Kit, size: f32) -> TextStyle {
    TextStyle {
        size,
        line_height: (size * 1.4).round(),
        ..k.ty.mono
    }
}

/// Custom 16-unit outline icons matching `rune-theme-opencode`'s stroke grid.
pub static ICON_WIN: Icon = Icon {
    name: "result-win",
    view: 16.0,
    body: r#"<path d="M3.5 10.25L8 5.75L12.5 10.25" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_LOSS: Icon = Icon {
    name: "result-loss",
    view: 16.0,
    body: r#"<path d="M3.5 5.75L8 10.25L12.5 5.75" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ICON_DRAW: Icon = Icon {
    name: "result-draw",
    view: 16.0,
    body: r#"<path d="M3.5 8H12.5" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};

pub static ICON_FLAG: Icon = Icon {
    name: "orb-flag",
    view: 16.0,
    body: r#"<path d="M3.25 14V2.5M3.25 2.5h8.75l-1.6 3.1 1.6 3.1H3.25" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static ICON_GRIP: Icon = Icon {
    name: "orb-grip",
    view: 16.0,
    body: r#"<circle cx="5.5" cy="4" r="1.25" fill="currentColor"/><circle cx="10.5" cy="4" r="1.25" fill="currentColor"/><circle cx="5.5" cy="8" r="1.25" fill="currentColor"/><circle cx="10.5" cy="8" r="1.25" fill="currentColor"/><circle cx="5.5" cy="12" r="1.25" fill="currentColor"/><circle cx="10.5" cy="12" r="1.25" fill="currentColor"/>"#,
};

pub static ICON_LIVE: Icon = Icon {
    name: "orb-live",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.25" fill="currentColor"/><path d="M4.6 11.4a4.8 4.8 0 0 1 0-6.8M11.4 4.6a4.8 4.8 0 0 1 0 6.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static ICON_USERS: Icon = Icon {
    name: "orb-users",
    view: 16.0,
    body: r#"<circle cx="6.25" cy="5.5" r="2.25" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M2.25 13c.4-2.1 2-3.25 4-3.25s3.6 1.15 4 3.25" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/><path d="M10.75 4.2a2 2 0 0 1 0 3.6M11.75 9.9c1.2.35 2.1 1.35 2.35 3.1" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static ICON_SHOP: Icon = Icon {
    name: "orb-shop",
    view: 16.0,
    body: r#"<path d="M2.5 5.5h11l-.9 7.25a1.25 1.25 0 0 1-1.24 1.1H4.64a1.25 1.25 0 0 1-1.24-1.1L2.5 5.5Z" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" fill="none"/><path d="M5.5 5.5V4.25a2.5 2.5 0 0 1 5 0V5.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static ICON_FRIENDS: Icon = Icon {
    name: "orb-friends",
    view: 16.0,
    body: r#"<circle cx="8" cy="5.25" r="2.35" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M3.25 13.25c.55-2.35 2.35-3.6 4.75-3.6s4.2 1.25 4.75 3.6" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static ICON_BLOCK: Icon = Icon {
    name: "orb-block",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M4.2 4.2L11.8 11.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_ACCOUNTS: Icon = Icon {
    name: "orb-accounts",
    view: 16.0,
    body: r#"<rect x="2.25" y="3.25" width="11.5" height="9.5" rx="1.75" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M5 7h6M5 9.75h3.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static ICON_HISTORY: Icon = Icon {
    name: "orb-history",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.75" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M8 4.75V8l2.25 1.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// Render a Valorant Agent portrait PNG (`displayIcon`) with rounded clip, or a quiet empty slot.
pub fn agent_portrait(k: &Kit, img: Option<&Image>, size: f32) -> El {
    let radius = 6.0;
    let mut slot = el()
        .size(size, size)
        .radius(radius)
        .clip_rounded(radius)
        .fill(k.c.layer_02)
        .border(0.5, k.c.border_muted)
        .role("img");
    if let Some(image) = img {
        slot = slot.pixels_fit(image.pixels(), SurfaceFit::Fill);
    }
    slot
}

/// Agent Select (`PREGAME`) portrait state: Choosing = empty slot, Selected = 65% opacity + muted
/// border, Locked = 100% opacity + crisp 1.5px primary outline (zero floating padlocks).
pub fn agent_portrait_pregame(
    k: &Kit,
    img: Option<&Image>,
    size: f32,
    state: crate::models::SelectionState,
) -> El {
    use crate::models::SelectionState;
    let radius = 6.0;
    match state {
        SelectionState::Choosing => el()
            .size(size, size)
            .radius(radius)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_muted)
            .role("img"),
        SelectionState::Selected => {
            let mut slot = el()
                .size(size, size)
                .radius(radius)
                .clip_rounded(radius)
                .fill(k.c.layer_02)
                .border(1.0, k.c.border_muted)
                .opacity(0.65)
                .role("img");
            if let Some(image) = img {
                slot = slot.pixels_fit(image.pixels(), SurfaceFit::Fill);
            }
            slot
        }
        SelectionState::Locked => {
            let mut slot = el()
                .size(size, size)
                .radius(radius)
                .clip_rounded(radius)
                .fill(k.c.layer_02)
                .border(1.5, k.c.text_base.alpha(0.85))
                .role("img");
            if let Some(image) = img {
                slot = slot.pixels_fit(image.pixels(), SurfaceFit::Fill);
            }
            slot
        }
    }
}

/// Render a Valorant Competitive Tier PNG (`smallIcon`), or a clean text fallback (never a dot).
pub fn rank_icon(k: &Kit, img: Option<&Image>, size: f32, fallback_short: &str) -> El {
    if let Some(image) = img {
        el().size(size, size)
            .role("img")
            .pixels_fit(image.pixels(), SurfaceFit::Fit)
    } else {
        el().min_w(size).h(size).center_y().child(
            rune::text(fallback_short)
                .font(tabular_style(k, 11.0))
                .color(k.c.text_muted),
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DensityMetrics {
    pub page_inset: f32,
    pub group_gap: f32,
    pub control_h: f32,
    pub nav_h: f32,
    pub roster_row_h: f32,
    pub dir_row_h: f32,
    pub cell_inset: f32,
    pub portrait_size: f32,
    pub tier_size: f32,
}

impl DensityMetrics {
    pub fn for_density(d: UiDensity) -> Self {
        match d {
            UiDensity::Compact => Self {
                page_inset: 16.0,
                group_gap: 12.0,
                control_h: 32.0,
                nav_h: 34.0,
                roster_row_h: 44.0,
                dir_row_h: 36.0,
                cell_inset: 10.0,
                portrait_size: 30.0,
                tier_size: 22.0,
            },
            UiDensity::Comfortable => Self {
                page_inset: 24.0,
                group_gap: 16.0,
                control_h: 36.0,
                nav_h: 38.0,
                roster_row_h: 52.0,
                dir_row_h: 44.0,
                cell_inset: 12.0,
                portrait_size: 32.0,
                tier_size: 24.0,
            },
        }
    }
}

pub static BRAND_MARK: Icon = Icon {
    name: "orbit",
    view: 100.0,
    body: include_str!("../../assets/mark.svg"),
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyTarget {
    Manifest,
    Database,
    Config,
    DiagnosticsPrompt,
    ConfigPrompt,
    PartyCode,
    Inspector(String),
    Roster(String),
}

#[derive(Default, Debug, Clone)]
pub struct CopyFeedback {
    target: Option<CopyTarget>,
    timer: CopyButtonState,
}

impl CopyFeedback {
    pub fn poll(&mut self, now: f64) -> bool {
        if self.timer.poll(now) {
            self.target = None;
            return true;
        }
        false
    }

    pub fn show(&mut self, target: CopyTarget, now: f64) {
        let _ = self.timer.trigger(now, 2.0);
        self.target = self.timer.is_copied().then_some(target);
    }
}

#[test]
fn copy_confirmation_tracks_only_the_last_action_and_restarts_on_repeat() {
    let mut feedback = CopyFeedback::default();
    feedback.show(CopyTarget::ConfigPrompt, 0.0);
    feedback.show(CopyTarget::ConfigPrompt, 1.0);
    assert!(!feedback.poll(2.0));
    assert_eq!(feedback.target, Some(CopyTarget::ConfigPrompt));
    feedback.show(CopyTarget::Roster("a".into()), 2.25);
    assert!(!feedback.poll(3.0));
    assert_eq!(feedback.target, Some(CopyTarget::Roster("a".into())));
    assert!(feedback.poll(4.25));
    assert_eq!(feedback.target, None);
    assert!(!feedback.poll(5.0));
}

pub fn copy_button(
    k: &Kit,
    s: &super::state::AppState,
    target: CopyTarget,
    label: &'static str,
    payload: impl Fn() -> String + 'static,
) -> El {
    if matches!(target, CopyTarget::Manifest) && s.catalog.manifest_id.is_empty() {
        return el();
    }
    let labeled = matches!(
        target,
        CopyTarget::DiagnosticsPrompt | CopyTarget::ConfigPrompt | CopyTarget::PartyCode
    );
    let fixed_w = match target {
        CopyTarget::DiagnosticsPrompt | CopyTarget::ConfigPrompt => Some(196.0),
        CopyTarget::PartyCode => Some(104.0),
        _ => None,
    };
    let copied = s.copy_feedback.target.as_ref() == Some(&target);
    let copy = move |s: &mut super::state::AppState, tx: &mut Tx| {
        let value = payload();
        let result = if value.is_empty() {
            Err("Nothing to copy yet.".to_owned())
        } else {
            crate::platform::copy_to_clipboard(&value)
        };
        match result {
            Ok(()) => {
                s.copy_feedback.show(target.clone(), tx.clock());
                if let Some((_, due)) = s.copy_feedback.timer.due() {
                    tx.wake_at(due);
                }
                tx.announce("Copied to clipboard", rune::LiveRegion::Polite);
            }
            Err(error) => {
                s.copy_feedback = CopyFeedback::default();
                s.toast_shown_at = None;
                s.toast_message = Some(error);
            }
        }
    };
    if labeled && copied {
        let b = rune_kit::Button::new("Copied")
            .variant(ButtonVariant::Neutral)
            .help("Copied to clipboard")
            .on_press(copy)
            .build(k);
        return if let Some(w) = fixed_w { b.w(w) } else { b };
    }
    let button = CopyButton::on_press_tx(copy)
        .icon(&oc_icons::COPY)
        .copied_icon(&oc_icons::CHECK)
        .icon_variant(IconButtonVariant::GhostMuted)
        .variant(ButtonVariant::Neutral)
        .label(label)
        .show_label(labeled)
        .help(label)
        .copied(copied)
        .copied_label("Copied")
        .copied_help("Copied to clipboard")
        .build(k);
    if let Some(w) = fixed_w {
        button.w(w)
    } else {
        button
    }
}

/// Calm, centered empty/disconnected state block shared across Live Match, Friends, and Shop.
pub fn disconnected_state_block(
    k: &Kit,
    glyph: &'static Icon,
    title: &str,
    description: &str,
    actions: Vec<El>,
) -> El {
    let mut card = col()
        .w(360.0)
        .items_center()
        .gap(8.0)
        .child(icon(glyph, 24.0).color(k.c.text_muted))
        .child(
            text(title)
                .align(rune::Align::Center)
                .font(ui_medium_style(k, 15.0))
                .color(k.c.text_base),
        )
        .child(
            text(description)
                .wrap()
                .align(rune::Align::Center)
                .font(ui_style(k, 13.0))
                .color(k.c.text_muted),
        );

    if !actions.is_empty() {
        let mut btn_row = row().pt(6.0).gap(8.0).center_y();
        for btn in actions {
            btn_row = btn_row.child(btn);
        }
        card = card.child(btn_row);
    }

    col().grow(1.0).min_h(260.0).center().child(card)
}

/// Accessible 0.5px horizontal divider built on `rune_kit::Divider` (`role="separator"`).
pub fn divider_h(k: &Kit) -> El {
    Divider::horizontal().build(k).h(0.5).fill(k.c.border_muted)
}

/// Accessible 0.5px vertical divider built on `rune_kit::Divider` (`role="separator"`).
pub fn divider_v(k: &Kit) -> El {
    Divider::vertical().build(k).w(0.5).fill(k.c.border_muted)
}

/// Unified split-button pill: shared outer border & radius, matching 28px height, 0.5px inner divider.
pub fn split_action_pill<S: 'static>(
    k: &Kit,
    primary_label: impl Into<String>,
    primary_help: impl Into<String>,
    show_dropdown: bool,
    on_primary: impl Fn(&mut S) + 'static,
    on_dropdown: impl Fn(&mut S) + 'static,
) -> El {
    let primary = row()
        .h(28.0)
        .px(10.0)
        .center_y()
        .hover(k.c.hover)
        .help(primary_help)
        .on_press(on_primary)
        .child(
            text(primary_label.into())
                .font(ui_medium_style(k, 12.0))
                .color(k.c.text_base),
        );

    let mut pill = row()
        .h(28.0)
        .radius(k.radius.md)
        .fill(k.c.bg_button_neutral)
        .border(0.5, k.c.border_base)
        .clip_rounded(k.radius.md)
        .center_y()
        .child(primary);

    if show_dropdown {
        let chevron = row()
            .w(26.0)
            .h(28.0)
            .center()
            .hover(k.c.hover)
            .help("Choose another external link")
            .on_press(on_dropdown)
            .child(icon(&oc_icons::CHEVRON_DOWN, 13.0).color(k.c.text_muted));
        pill = pill
            .child(divider_v(k).h(18.0).fill(k.c.border_base))
            .child(chevron);
    }
    pill
}

/// Compact colored pill identifying players queued together in a party (2+ stack).
pub fn party_badge(k: &Kit, group: u8, size: usize) -> El {
    let accent = match group {
        1 => Color::srgb(0x58A6FF), // Sky blue
        2 => Color::srgb(0xD2A8FF), // Soft purple
        3 => Color::srgb(0xF0B429), // Warm amber
        4 => Color::srgb(0x3FB950), // Mint green
        _ => Color::srgb(0xFF7B72), // Coral
    };
    Badge::new(format!("P{group}"))
        .colors(accent.alpha(0.16), accent, Some(accent.alpha(0.45)))
        .font(tabular_style(k, 10.0))
        .build(k)
        .h(16.0)
        .px(5.0)
        .radius(4.0)
        .help(format!("Party {group} · {size} players queued together"))
}

/// Format a signed Competitive RR delta (`+19 RR`, `-14 RR`, `0 RR`) with semantic color.
pub fn format_rr_delta(delta: i32, k: &Kit) -> (String, Color) {
    if delta > 0 {
        (format!("+{delta} RR"), k.c.success.fg)
    } else if delta < 0 {
        (format!("{delta} RR"), k.c.danger.fg)
    } else {
        ("0 RR".to_string(), k.c.text_muted)
    }
}

/// Format remaining duration until `expires_at` (Unix seconds) at the spec's display precision.
pub fn format_penalty_remaining(
    expires_at: Option<i64>,
    is_indefinite: bool,
    now_ts: i64,
) -> String {
    if is_indefinite {
        return "Indefinite".to_string();
    }
    let Some(exp) = expires_at else {
        return "End time unavailable".to_string();
    };
    let rem = exp - now_ts;
    if rem <= 0 {
        return "Checking…".to_string();
    }
    if rem >= 86_400 {
        let days = rem / 86_400;
        let hours = ((rem % 86_400) + 3599) / 3600;
        format!("{days}d {hours}h left")
    } else if rem >= 3600 {
        let hours = rem / 3600;
        let mins = ((rem % 3600) + 59) / 60;
        format!("{hours}h {mins:02}m left")
    } else {
        let mins = rem / 60;
        let secs = rem % 60;
        format!("{mins}m {secs:02}s left")
    }
}

/// Calm warning strip for active account restrictions (`GET /restrictions/v3/penalties`).
/// Returns `None` when clean (zero height, gap, or chrome).
pub fn penalties_strip(s: &super::state::AppState, k: &Kit, prefix: Option<&str>) -> Option<El> {
    if s.account_penalties.is_empty() {
        return None;
    }
    let now_ts = chrono::Utc::now().timestamp();
    let first = &s.account_penalties[0];
    let title = match prefix {
        Some(p) => format!("{p} · {}", first.label),
        None => first.label.clone(),
    };
    let trailing = if s.penalties_unverified {
        row()
            .gap(8.0)
            .center_y()
            .child(
                text("Status unverified")
                    .font(ui_style(k, 12.0))
                    .color(k.c.warning.fg),
            )
            .child(
                rune_kit::Button::new("Retry")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut super::state::AppState| s.request_penalties())
                    .build(k),
            )
    } else {
        let mut r = row().gap(8.0).center_y().child(
            text(format_penalty_remaining(
                first.expires_at,
                first.is_indefinite,
                now_ts,
            ))
            .font(tabular_style(k, 12.0))
            .color(k.c.warning.fg),
        );
        if s.account_penalties.len() > 1 {
            let extra = s.account_penalties.len() - 1;
            let btn_label = if s.penalties_expanded {
                "Less".to_string()
            } else {
                format!("+{extra} more")
            };
            r = r.child(
                rune_kit::Button::new(btn_label)
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut super::state::AppState| {
                        s.penalties_expanded = !s.penalties_expanded;
                    })
                    .build(k),
            );
        }
        r
    };

    let mut box_el = col()
        .key("account-penalties-strip")
        .fill(k.c.warning.bg)
        .border(0.5, k.c.warning.border)
        .radius(k.radius.md)
        .px(12.0)
        .py(8.0)
        .gap(6.0)
        .child(
            row()
                .justify_between()
                .center_y()
                .gap(12.0)
                .child(
                    text(title)
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .font(ui_medium_style(k, 12.5))
                        .color(k.c.warning.fg),
                )
                .child(trailing),
        );

    if s.penalties_expanded && s.account_penalties.len() > 1 {
        for p in &s.account_penalties[1..] {
            box_el = box_el.child(
                row()
                    .justify_between()
                    .center_y()
                    .gap(12.0)
                    .child(
                        text(&p.label)
                            .min_w(0.0)
                            .shrink()
                            .truncate()
                            .font(ui_style(k, 12.0))
                            .color(k.c.warning.fg),
                    )
                    .child(
                        text(format_penalty_remaining(
                            p.expires_at,
                            p.is_indefinite,
                            now_ts,
                        ))
                        .font(tabular_style(k, 12.0))
                        .color(k.c.warning.fg),
                    ),
            );
        }
    }

    Some(box_el)
}

pub fn surface_card_col(k: &Kit) -> El {
    col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
}

pub fn plain_section_header(title: &str, k: &Kit, m: DensityMetrics) -> El {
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

pub fn riot_id_label(name: &str, tag: &str, k: &Kit) -> El {
    row()
        .min_w(0.0)
        .shrink()
        .center_y()
        .child(
            text(name)
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(ui_medium_style(k, 13.0))
                .color(k.c.text_base),
        )
        .child(
            text(format!("#{tag}"))
                .font(ui_style(k, 12.0))
                .color(k.c.text_faint),
        )
}

pub fn projected_name_label(
    proj: &crate::models::ProjectedIdentity,
    masked_gap: f32,
    k: &Kit,
) -> El {
    if proj.is_masked {
        row()
            .min_w(0.0)
            .shrink()
            .gap(masked_gap)
            .center_y()
            .child(
                text(&proj.display_name)
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
            .child(icon(&oc_icons::OUTLINE_EYE_SLASH, 13.0).color(k.c.text_faint))
    } else if let Some((name, tag)) = proj.display_name.split_once('#') {
        riot_id_label(name, tag, k)
    } else {
        row().min_w(0.0).shrink().center_y().child(
            text(&proj.display_name)
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(ui_medium_style(k, 13.0))
                .color(k.c.text_base),
        )
    }
}

pub fn rank_tier_cell(
    s: &super::state::AppState,
    tier: Option<u32>,
    k: &Kit,
    m: DensityMetrics,
) -> El {
    match tier {
        Some(t) if t > 2 => row()
            .w(110.0)
            .gap(4.0)
            .center_y()
            .child(rank_icon(
                k,
                s.tier_image(t),
                m.tier_size,
                crate::models::tier_short_name(t),
            ))
            .child(
                text(crate::models::tier_full_name(t))
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_base),
            ),
        Some(_) => row()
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
            ),
        None => el()
            .w(110.0)
            .child(text("—").font(ui_style(k, 12.0)).color(k.c.text_faint)),
    }
}
