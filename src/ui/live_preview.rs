//! Shared `Understood:` live-preview card and removable chip primitives so Match History
//! and Chat Archive present identical header typography, chip metrics, and clear actions.

use std::rc::Rc;

use rune::{Color, El, Key, KeyEvent, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons as oc_icons;

use super::state::AppState;
use super::theme::{ui_medium_style, ui_style};

pub fn understood_card(
    hint: impl Into<String>,
    right_actions: Vec<El>,
    chips: Vec<El>,
    k: &Kit,
) -> El {
    let mut chips_row = row()
        .key("understood-chips")
        .gap(6.0)
        .flex_wrap()
        .center_y();
    for chip in chips {
        chips_row = chips_row.child(chip);
    }

    let mut right = row().key("understood-actions").gap(6.0).center_y();
    for action in right_actions {
        right = right.child(action);
    }

    col()
        .w_full()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_base)
        .radius(k.radius.md)
        .px(10.0)
        .py(8.0)
        .gap(8.0)
        .child(
            row()
                .justify_between()
                .center_y()
                .gap(10.0)
                .child(
                    row()
                        .key("understood-title")
                        .gap(6.0)
                        .center_y()
                        .child(icon(&oc_icons::MAGNIFYING_GLASS, 12.0).color(k.c.text_accent))
                        .child(
                            text("Understood:")
                                .font(ui_medium_style(k, 11.5))
                                .color(k.c.text_base),
                        )
                        .child(
                            text(hint.into())
                                .font(ui_style(k, 11.0))
                                .color(k.c.text_faint),
                        ),
                )
                .child(right),
        )
        .child(chips_row)
}

/// Primary in-card action on Match History's live preview (commits inline rules to chips).
pub fn apply_preview_button(k: &Kit) -> El {
    Button::new("Apply")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .help("Turn these filters into removable filter chips")
        .on_press(|s: &mut AppState| s.commit_history_search_bar())
        .build(k)
        .key("history-live-apply")
}

/// Compact `×` in the `Understood:` header that clears only the search box text.
pub fn clear_box_button(
    key: &'static str,
    help: &'static str,
    on_press: fn(&mut AppState),
    k: &Kit,
) -> El {
    IconButton::new(&oc_icons::CLOSE)
        .control_size(ControlSize::Mini)
        .variant(IconButtonVariant::GhostMuted)
        .label(help)
        .help(help)
        .on_press(move |s: &mut AppState| on_press(s))
        .build(k)
        .key(key)
}

#[allow(clippy::too_many_arguments)]
pub fn live_chip(
    key: String,
    prefix: String,
    value: String,
    fg: Color,
    value_fg: Color,
    bg: Color,
    border: Color,
    help: impl Into<String>,
    on_press: impl Fn(&mut AppState) + 'static,
    k: &Kit,
) -> El {
    let cb: Rc<dyn Fn(&mut AppState)> = Rc::new(on_press);
    let cb_key = cb.clone();
    let mut r = row()
        .key(key)
        .h(26.0)
        .px(9.0)
        .gap(5.0)
        .radius(k.radius.md)
        .fill(bg)
        .border(0.5, border)
        .center_y()
        .focusable(true)
        .hover(bg.mix(fg, 0.1))
        .help(help)
        .on_press(move |s: &mut AppState| cb(s))
        .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
            if ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ") {
                cb_key(s);
                true
            } else {
                false
            }
        });
    if !prefix.is_empty() {
        r = r.child(text(prefix).font(ui_style(k, 11.0)).color(fg.alpha(0.88)));
    }
    r.child(text(value).font(ui_medium_style(k, 11.5)).color(value_fg))
        .child(icon(&oc_icons::CLOSE, 11.0).color(fg.alpha(0.8)))
}
