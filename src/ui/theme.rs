use rune::{Color, El, Icon, Image, SurfaceFit, TextStyle, el, icon};
use rune_kit::Kit;

use crate::models::UiDensity;

/// Build Spot's dark `Kit` from `rune-theme-opencode` (`anomalyco/hex` standard).
pub fn spot_kit() -> &'static Kit {
    rune_theme_opencode::kit(true)
}

pub fn blue_team() -> Color {
    Color::srgb(0x84B9FF)
}

pub fn red_team() -> Color {
    Color::srgb(0xFF949A)
}

pub fn selected_row_bg(k: &Kit) -> Color {
    k.c.layer_02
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
pub static ICON_FLAG: Icon = Icon {
    name: "spot-flag",
    view: 16.0,
    body: r#"<path d="M3.25 14V2.5M3.25 2.5h8.75l-1.6 3.1 1.6 3.1H3.25" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static ICON_UNLOCK: Icon = Icon {
    name: "spot-unlock",
    view: 16.0,
    body: r#"<rect x="3" y="7.25" width="10" height="6.75" rx="1.75" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M5.5 7.25V5a2.5 2.5 0 0 1 4.85-.85" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static ICON_LIVE: Icon = Icon {
    name: "spot-live",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.25" fill="currentColor"/><path d="M4.6 11.4a4.8 4.8 0 0 1 0-6.8M11.4 4.6a4.8 4.8 0 0 1 0 6.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
};

pub static ICON_USERS: Icon = Icon {
    name: "spot-users",
    view: 16.0,
    body: r#"<circle cx="6.25" cy="5.5" r="2.25" stroke="currentColor" stroke-width="1.35" fill="none"/><path d="M2.25 13c.4-2.1 2-3.25 4-3.25s3.6 1.15 4 3.25" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/><path d="M10.75 4.2a2 2 0 0 1 0 3.6M11.75 9.9c1.2.35 2.1 1.35 2.35 3.1" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" fill="none"/>"#,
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

/// Render a Valorant Competitive Tier PNG (`smallIcon`), or a clean text fallback (never a dot).
pub fn rank_icon(k: &Kit, img: Option<&Image>, size: f32, fallback_short: &str) -> El {
    if let Some(image) = img {
        el()
            .size(size, size)
            .role("img")
            .pixels_fit(image.pixels(), SurfaceFit::Fit)
    } else {
        el()
            .min_w(size)
            .h(size)
            .center_y()
            .child(
                rune::text(fallback_short)
                    .font(tabular_style(k, 11.0))
                    .color(k.c.text_muted),
            )
    }
}

/// Crisp 12px Lock / Unlock indicator icon beside an Agent portrait.
pub fn lock_glyph(k: &Kit, locked: bool, choosing: bool) -> El {
    if choosing {
        el().size(12.0, 12.0)
    } else if locked {
        icon(&k.glyph.lock, 12.0).color(k.c.text_base)
    } else {
        icon(&ICON_UNLOCK, 12.0).color(k.c.text_faint)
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
