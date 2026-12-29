use rune::Color;
use rune_kit::{Kit, PaletteSeed, StateColors};

use crate::models::UiDensity;

/// Construct a `Color` from `#RRGGBB`.
pub fn rgb(hex: u32) -> Color {
    Color::srgb(hex)
}

/// Construct a `Color` from `#RRGGBBAA`.
pub fn rgba(hex: u32) -> Color {
    Color::srgba(hex)
}

pub fn blue_team() -> Color {
    Color::srgb(0x84B9FF)
}

pub fn red_team() -> Color {
    Color::srgb(0xFF949A)
}

pub fn selected_row_bg() -> Color {
    Color::srgb(0x1E2D43)
}

/// Build the Spot dark `Kit` from `PaletteSeed` + exact overrides from `docs/ui-ux-architecture.md`.
pub fn spot_kit() -> Kit {
    let mut kit = Kit::from_palette(PaletteSeed {
        bg: rgb(0x101216),
        fg: rgb(0xEDF0F5),
        accent: rgb(0x94B5FF),
    });

    kit.c.page = rgb(0x101216);
    kit.c.bg_base = rgb(0x101216);
    kit.c.bg_deep = rgb(0x0C0E12);
    kit.c.layer_01 = rgb(0x171A20);
    kit.c.layer_02 = rgb(0x1D2129);
    kit.c.layer_03 = rgb(0x252B35);
    kit.c.layer_04 = rgb(0x303846);
    kit.c.surface_base = rgb(0x171A20);
    kit.c.surface_hover = rgb(0x252B35);

    kit.c.text_base = rgb(0xEDF0F5);
    kit.c.text_muted = rgb(0xB5BECC);
    kit.c.text_faint = rgb(0x98A4B6);
    kit.c.text_inverse = rgb(0x101216);

    kit.c.bg_accent = rgb(0x94B5FF);
    kit.c.text_accent = rgb(0xA9C6FF);
    kit.c.border_focus = rgb(0xB7D1FF);
    kit.c.submit_fg = rgb(0x101216);

    kit.c.border_muted = rgb(0x252B35);
    kit.c.border_base = rgb(0x343C49);
    kit.c.border_strong = rgb(0x758299);

    kit.c.hover = rgba(0xFFFFFF0A);
    kit.c.pressed = rgba(0xFFFFFF14);
    kit.c.scrim = rgba(0x05070B99);

    kit.c.success = StateColors {
        bg: rgb(0x142D25),
        fg: rgb(0x79D6AB),
        border: rgb(0x32634F),
        icon: rgb(0x79D6AB),
    };
    kit.c.warning = StateColors {
        bg: rgb(0x322719),
        fg: rgb(0xF5C572),
        border: rgb(0x765830),
        icon: rgb(0xF5C572),
    };
    kit.c.danger = StateColors {
        bg: rgb(0x351F26),
        fg: rgb(0xFF989B),
        border: rgb(0x80424B),
        icon: rgb(0xFF989B),
    };
    kit.c.info = StateColors {
        bg: rgb(0x192941),
        fg: rgb(0xA9C6FF),
        border: rgb(0x415E88),
        icon: rgb(0xA9C6FF),
    };

    kit
}

/// Rank tier swatch color matching `docs/ui-ux-architecture.md`.
pub fn rank_swatch_color(tier: u32) -> Option<Color> {
    match tier {
        0..=2 => Some(rgb(0x98A4B6)),   // Unranked
        3..=5 => Some(rgb(0xA59D99)),   // Iron
        6..=8 => Some(rgb(0xD89971)),   // Bronze
        9..=11 => Some(rgb(0xCBD3DE)),  // Silver
        12..=14 => Some(rgb(0xF0CC71)), // Gold
        15..=17 => Some(rgb(0x78D5CD)), // Platinum
        18..=20 => Some(rgb(0xC5A3FA)), // Diamond
        21..=23 => Some(rgb(0x72DDA2)), // Ascendant
        24..=26 => Some(rgb(0xFC859F)), // Immortal
        27 => Some(rgb(0xFFE6A1)),      // Radiant
        _ => None,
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
}

impl DensityMetrics {
    pub fn for_density(d: UiDensity) -> Self {
        match d {
            UiDensity::Compact => Self {
                page_inset: 16.0,
                group_gap: 12.0,
                control_h: 32.0,
                nav_h: 36.0,
                roster_row_h: 42.0,
                dir_row_h: 36.0,
                cell_inset: 8.0,
            },
            UiDensity::Comfortable => Self {
                page_inset: 24.0,
                group_gap: 16.0,
                control_h: 36.0,
                nav_h: 40.0,
                roster_row_h: 50.0,
                dir_row_h: 44.0,
                cell_inset: 12.0,
            },
        }
    }
}
