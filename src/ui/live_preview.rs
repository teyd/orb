//! Shared `Understood:` live-preview card and removable chip primitives so Match History
//! and Chat Archive present identical header typography, chip metrics, and clear actions.

use std::rc::Rc;

use rune::{Color, El, Key, KeyEvent, col, icon, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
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

/// Subtle keyboard-only hint for pinning live preview rules as editable chips on `Enter`.
pub fn enter_pin_hint(k: &Kit) -> El {
    text("↵ Keep as chips")
        .font(ui_style(k, 11.0))
        .color(k.c.text_faint)
        .key("history-live-pin-hint")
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

pub struct LiveChipProps<'a> {
    pub key: String,
    pub prefix: &'a str,
    pub value: String,
    pub fg: Color,
    pub value_fg: Color,
    pub bg: Color,
    pub border: Color,
    pub help: &'a str,
}

pub fn live_chip(
    props: LiveChipProps<'_>,
    on_press: impl Fn(&mut AppState) + 'static,
    k: &Kit,
) -> El {
    let cb: Rc<dyn Fn(&mut AppState)> = Rc::new(on_press);
    let cb_key = cb.clone();
    let mut r = row()
        .key(props.key)
        .h(26.0)
        .px(9.0)
        .gap(5.0)
        .radius(k.radius.md)
        .fill(props.bg)
        .border(0.5, props.border)
        .center_y()
        .focusable(true)
        .hover(props.bg.mix(props.fg, 0.1))
        .help(props.help)
        .on_press(move |s: &mut AppState| cb(s))
        .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
            if ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ") {
                cb_key(s);
                true
            } else {
                false
            }
        });
    if !props.prefix.is_empty() {
        r = r.child(
            text(props.prefix)
                .font(ui_style(k, 11.0))
                .color(props.fg.alpha(0.88)),
        );
    }
    r.child(
        text(props.value)
            .font(ui_medium_style(k, 11.5))
            .color(props.value_fg),
    )
    .child(icon(&oc_icons::CLOSE, 11.0).color(props.fg.alpha(0.8)))
}
