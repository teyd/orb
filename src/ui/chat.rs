//! Local Chat Archive view: searches all archived VALORANT chat messages
//! (Team Chat, All Chat, Agent Select, Party Chat, and Whispers) stored locally
//! with natural-language filters and strict Streamer Mode projection.

use std::rc::Rc;

use rune::{Color, El, Key, KeyEvent, Span, col, el, icon, row, text};
use rune_kit::{Badge, Button, ButtonVariant, ControlSize, Kit, ScrollBar, TextInput};
use rune_theme_opencode::icons as oc_icons;

use crate::filter::ChatFilterPart;
use crate::models::{ChatChannel, ChatMessageRecord};
use crate::storage::ChatSort;

use super::live_preview::{LiveChipProps, clear_box_button, live_chip, understood_card};
use super::state::{AppState, Route};
use super::theme::{
    DensityMetrics, divider_h, divider_v, tabular_style, ui_medium_style, ui_style,
};

fn pill_badge(label: String, fg: Color, bg: Color, border: Color, k: &Kit) -> El {
    Badge::new(label)
        .colors(bg, fg, Some(border))
        .font(ui_medium_style(k, 11.0))
        .build(k)
        .h(20.0)
        .px(7.0)
        .radius(k.radius.sm)
}

fn pressable_pill(
    key: String,
    on_press: impl Fn(&mut AppState) + 'static,
    help: &'static str,
    build_content: impl FnOnce() -> Vec<El>,
    fill: Color,
    border: Color,
    hover_fill: Color,
) -> El {
    let cb: Rc<dyn Fn(&mut AppState)> = Rc::new(on_press);
    let cb_key = cb.clone();
    let mut r = row()
        .key(key)
        .h(28.0)
        .px(11.0)
        .gap(6.0)
        .radius(14.0)
        .fill(fill)
        .border(0.5, border)
        .center_y()
        .focusable(true)
        .hover(hover_fill)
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
    for child in build_content() {
        r = r.child(child);
    }
    r
}

fn channel_dot_color(ch: ChatChannel, k: &Kit) -> Color {
    match ch {
        ChatChannel::All => k.c.warning.fg,
        ChatChannel::Team => k.c.info.fg,
        ChatChannel::PreGame => k.c.text_muted,
        ChatChannel::Party => k.c.success.fg,
        ChatChannel::Whisper => Color::srgb(0xC7A8FF),
    }
}

fn filter_pill(
    key: String,
    label: &'static str,
    active: bool,
    dot: Option<Color>,
    help: &'static str,
    on_press: impl Fn(&mut AppState) + 'static,
    k: &Kit,
) -> El {
    let (fill, border, fg) = if active {
        (k.c.info.bg, k.c.info.fg.alpha(0.6), k.c.text_base)
    } else {
        (k.c.layer_01, k.c.border_base, k.c.text_muted)
    };
    pressable_pill(
        key,
        on_press,
        help,
        move || {
            let mut items = Vec::with_capacity(3);
            if let Some(dot_color) = dot {
                items.push(el().w(6.0).h(6.0).radius(3.0).fill(dot_color));
            }
            items.push(text(label).font(ui_medium_style(k, 12.0)).color(fg));
            if active {
                items.push(icon(&oc_icons::CHECK, 12.0).color(k.c.info.fg));
            }
            items
        },
        fill,
        border,
        if active { k.c.info.bg } else { k.c.layer_02 },
    )
}

fn chat_removable_chip(
    key: String,
    prefix: &str,
    value: String,
    tones: (Color, Color, Color),
    part: ChatFilterPart,
    help: &'static str,
    k: &Kit,
) -> El {
    let (fg, bg, border) = tones;
    let value_fg = if part == ChatFilterPart::Text {
        k.c.text_base
    } else {
        fg
    };
    live_chip(
        LiveChipProps {
            key,
            prefix,
            value,
            fg,
            value_fg,
            bg,
            border,
            help,
        },
        move |s: &mut AppState| s.remove_chat_filter_part(part),
        k,
    )
}

fn chat_channel_full_label(ch: ChatChannel) -> &'static str {
    match ch {
        ChatChannel::All => "All chat",
        ChatChannel::Team => "Team chat",
        ChatChannel::Party => "Party chat",
        ChatChannel::PreGame => "Agent Select",
        ChatChannel::Whisper => "Whispers",
    }
}

fn format_chat_date_range(after_ms: Option<i64>, before_ms: Option<i64>) -> String {
    use chrono::{Local, TimeZone};
    let fmt_day = |ms: i64| {
        Local
            .timestamp_opt(ms / 1000, 0)
            .single()
            .map(|dt| dt.format("%b %d").to_string())
            .unwrap_or_else(|| "—".to_string())
    };
    match (after_ms, before_ms) {
        (Some(a), Some(b)) => format!("{} – {}", fmt_day(a), fmt_day(b)),
        (Some(a), None) => format!("Since {}", fmt_day(a)),
        (None, Some(b)) => format!("Before {}", fmt_day(b)),
        (None, None) => "Date".to_string(),
    }
}

pub fn view_chat_archive(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let active_query = s.active_chat_query();

    let has_any_filter = !s.chat_search_edit.text.trim().is_empty()
        || !s.chat_channel_filter.is_empty()
        || s.chat_only_self
        || !active_query.channels.is_empty()
        || !active_query.excluded_channels.is_empty()
        || active_query.only_self
        || active_query.sender.is_some()
        || active_query.after_ms.is_some()
        || active_query.before_ms.is_some()
        || !active_query.text.trim().is_empty();

    let header_meta = if has_any_filter {
        format!(
            "{} matching {}",
            s.chat_total_count,
            if s.chat_total_count == 1 {
                "message"
            } else {
                "messages"
            }
        )
    } else {
        format!(
            "{} archived {}",
            s.chat_total_count,
            if s.chat_total_count == 1 {
                "message"
            } else {
                "messages"
            }
        )
    };

    let search_row = row()
        .gap(8.0)
        .center_y()
        .child(
            el().grow(1.0).min_w(0.0).child(
                TextInput::new(&s.chat_search_edit)
                    .label("Search chat archive")
                    .width(None)
                    .placeholder(
                        "Search chats in plain English — e.g. \"all chat gg\" or \"whispers yesterday\"",
                    )
                    .on_edit(|s: &mut AppState| &mut s.chat_search_edit)
                    .on_change(|s: &mut AppState, _| s.trigger_chat_query())
                    .on_submit(|s: &mut AppState, _| s.trigger_chat_query())
                    .build(k)
                    .key("search-chat"),
            ),
        )
        .child(
            Button::new(format!("Sort: {}", s.chat_sort.label()))
                .variant(ButtonVariant::Outline)
                .help("Change message order (also works in search: \"oldest\" or \"newest\")")
                .on_press(|s: &mut AppState| {
                    s.chat_sort = match s.chat_sort {
                        ChatSort::Newest => ChatSort::Oldest,
                        ChatSort::Oldest | ChatSort::Relevance => ChatSort::Newest,
                    };
                    s.trigger_chat_query();
                })
                .build(k)
                .key("chat-sort-toggle"),
        )
        .child(
            text(header_meta)
                .font(tabular_style(k, 12.0))
                .color(k.c.text_muted),
        );

    // Channel filter pills + "My messages" toggle + Clear all
    let mut pills = row().gap(6.0).flex_wrap().center_y();
    for ch in ChatChannel::ALL {
        let selected = active_query.channels.contains(&ch);
        let help = if selected {
            "Remove this channel filter"
        } else {
            "Show only this channel (combine channels to include several)"
        };
        pills = pills.child(filter_pill(
            format!("chat-ch-{}", ch.as_str()),
            ch.label(),
            selected,
            Some(channel_dot_color(ch, k)),
            help,
            move |s: &mut AppState| s.toggle_chat_channel_pill(ch),
            k,
        ));
    }

    pills = pills.child(
        divider_v(k)
            .key("chat-pills-sep")
            .h(18.0)
            .mx(4.0)
            .fill(k.c.border_base),
    );
    pills = pills.child(filter_pill(
        "chat-only-self".to_string(),
        "My messages",
        active_query.only_self,
        None,
        "Show only messages I sent",
        |s: &mut AppState| s.toggle_chat_only_self_pill(),
        k,
    ));

    if has_any_filter {
        pills = pills.child(
            Button::new("Clear all")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .help("Reset search text and all channel filters")
                .on_press(|s: &mut AppState| s.clear_chat_filters())
                .build(k)
                .key("chat-clear"),
        );
    }

    let mut toolbar = col()
        .key("chat-toolbar")
        .px(m.page_inset)
        .pt(12.0)
        .pb(10.0)
        .gap(8.0)
        .child(search_row.key("chat-search-row"))
        .child(pills.key("chat-pills-row"));

    // Helpful plain-English example chips when the search box is empty.
    if s.chat_search_edit.text.trim().is_empty() {
        let mut examples = row()
            .key("chat-examples")
            .gap(6.0)
            .flex_wrap()
            .center_y()
            .child(
                text("Try an example:")
                    .font(ui_style(k, 11.5))
                    .color(k.c.text_faint),
            );
        for (idx, (label, query)) in [
            ("\"all chat gg\"", "all chat gg"),
            ("\"my messages in team chat\"", "my messages in team chat"),
            ("\"whispers yesterday\"", "whispers yesterday"),
            ("\"agent select from me\"", "agent select from me"),
        ]
        .into_iter()
        .enumerate()
        {
            examples = examples.child(
                pressable_pill(
                    format!("chat-example-{idx}"),
                    move |s: &mut AppState| s.apply_chat_example(query),
                    "Use this example search",
                    move || vec![text(label).font(ui_style(k, 11.5)).color(k.c.text_muted)],
                    k.c.layer_01,
                    k.c.border_muted,
                    k.c.layer_02,
                )
                .h(26.0)
                .px(10.0),
            );
        }
        toolbar = toolbar.child(examples);
    }

    // Live "Understood:" interpretation strip: structured filters vs free-text words.
    if !s.chat_search_edit.text.trim().is_empty() {
        let mut chips = Vec::new();
        for ch in &active_query.channels {
            chips.push(chat_removable_chip(
                format!("chat-und-ch-{}", ch.as_str()),
                "Channel: ",
                chat_channel_full_label(*ch).to_string(),
                (k.c.info.fg, k.c.info.bg, k.c.info.border),
                ChatFilterPart::Channel(*ch),
                "Remove this channel filter",
                k,
            ));
        }
        for ch in &active_query.excluded_channels {
            chips.push(chat_removable_chip(
                format!("chat-und-excl-{}", ch.as_str()),
                "Exclude: ",
                ch.label().to_string(),
                (k.c.warning.fg, k.c.warning.bg, k.c.warning.border),
                ChatFilterPart::ExcludedChannel(*ch),
                "Remove this exclusion",
                k,
            ));
        }
        if let Some(sender) = &active_query.sender {
            chips.push(chat_removable_chip(
                "chat-und-sender".to_string(),
                "Sender: ",
                sender.clone(),
                (k.c.info.fg, k.c.info.bg, k.c.info.border),
                ChatFilterPart::Sender,
                "Remove sender filter",
                k,
            ));
        }
        if active_query.only_self {
            chips.push(chat_removable_chip(
                "chat-und-self".to_string(),
                "Scope: ",
                "Only my messages".to_string(),
                (k.c.success.fg, k.c.success.bg, k.c.success.border),
                ChatFilterPart::OnlySelf,
                "Remove \"my messages\" filter",
                k,
            ));
        }
        if active_query.after_ms.is_some() || active_query.before_ms.is_some() {
            chips.push(chat_removable_chip(
                "chat-und-date".to_string(),
                "Date: ",
                format_chat_date_range(active_query.after_ms, active_query.before_ms),
                (k.c.info.fg, k.c.info.bg, k.c.info.border),
                ChatFilterPart::DateRange,
                "Remove date filter",
                k,
            ));
        }
        if !active_query.text.trim().is_empty() {
            chips.push(chat_removable_chip(
                "chat-und-text".to_string(),
                "Text search: ",
                format!("\"{}\"", active_query.text.trim()),
                (k.c.text_muted, k.c.layer_02, k.c.border_base),
                ChatFilterPart::Text,
                "Remove keyword search and keep only filters",
                k,
            ));
        }

        toolbar = toolbar.child(
            understood_card(
                "Live preview · click a chip to remove",
                vec![clear_box_button(
                    "chat-clear-text",
                    "Clear search box text (keeps channel pills)",
                    AppState::clear_chat_search_text,
                    k,
                )],
                chips,
                k,
            )
            .key("chat-understood"),
        );
    }

    let mut page = col()
        .key("chat-archive-view")
        .grow(1.0)
        .min_h(0.0)
        .child(toolbar)
        .child(divider_h(k).key("chat-toolbar-sep"));

    if s.chat_query_failed {
        page = page.child(
            row()
                .key("chat-query-failed")
                .mx(m.page_inset)
                .mt(12.0)
                .px(12.0)
                .py(8.0)
                .radius(k.radius.md)
                .fill(k.c.warning.bg)
                .justify_between()
                .center_y()
                .child(
                    text("Could not query the local chat archive.")
                        .font(ui_style(k, 12.5))
                        .color(k.c.warning.fg),
                )
                .child(
                    Button::new("Retry")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| s.trigger_chat_query())
                        .build(k),
                ),
        );
    }

    let highlight_terms: Vec<String> = active_query
        .text
        .split_whitespace()
        .map(crate::fold_search)
        .filter(|w| !w.is_empty())
        .collect();

    let body = if s.chat_messages.is_empty() {
        if has_any_filter {
            let has_structured_filter = !active_query.channels.is_empty()
                || !active_query.excluded_channels.is_empty()
                || active_query.only_self
                || active_query.sender.is_some()
                || active_query.after_ms.is_some()
                || active_query.before_ms.is_some();
            let keyword = active_query.text.trim();
            let can_drop_keyword = has_structured_filter && !keyword.is_empty();

            let clear_variant = if can_drop_keyword {
                ButtonVariant::Ghost
            } else {
                ButtonVariant::Neutral
            };
            let mut empty_actions = row().gap(8.0).center_y().justify_center().child(
                Button::new("Clear all filters")
                    .variant(clear_variant)
                    .help("Reset search text and all channel filters")
                    .on_press(|s: &mut AppState| s.clear_chat_filters())
                    .build(k)
                    .key("chat-empty-clear"),
            );
            if can_drop_keyword {
                let short = if keyword.chars().count() > 20 {
                    format!("{}…", keyword.chars().take(18).collect::<String>())
                } else {
                    keyword.to_string()
                };
                empty_actions = empty_actions.child(
                    Button::new(format!("Drop \"{short}\""))
                        .variant(ButtonVariant::Neutral)
                        .help("Keep channel and sender filters, remove keyword search")
                        .on_press(|s: &mut AppState| {
                            s.remove_chat_filter_part(ChatFilterPart::Text)
                        })
                        .build(k)
                        .key("chat-empty-drop-text"),
                );
            }

            let hint = if can_drop_keyword {
                "Try dropping the keyword above while keeping your filters, or reset all."
            } else {
                "Try removing a filter above or searching for a shorter word."
            };

            col()
                .grow(1.0)
                .center()
                .padding(32.0)
                .gap(10.0)
                .child(icon(&oc_icons::MAGNIFYING_GLASS, 26.0).color(k.c.text_faint))
                .child(
                    text("No messages match these filters")
                        .font(ui_medium_style(k, 14.5))
                        .color(k.c.text_base),
                )
                .child(
                    text(hint)
                        .wrap()
                        .font(ui_style(k, 12.5))
                        .color(k.c.text_muted),
                )
                .child(el().h(4.0))
                .child(empty_actions)
        } else {
            col()
                .grow(1.0)
                .center()
                .padding(32.0)
                .gap(10.0)
                .child(icon(&oc_icons::BUBBLE_5, 28.0).color(k.c.text_accent))
                .child(
                    text("Your chat archive is ready")
                        .font(ui_medium_style(k, 15.0))
                        .color(k.c.text_base),
                )
                .child(
                    text("Orb automatically saves Team, All, Agent Select, Party, and Whisper chats on this PC while it is open.")
                        .wrap()
                        .max_w(460.0)
                        .font(ui_style(k, 12.5))
                        .color(k.c.text_muted),
                )
                .child(
                    text("Once you play or chat, your messages will appear here. Nothing is uploaded.")
                        .wrap()
                        .max_w(460.0)
                        .font(ui_style(k, 12.5))
                        .color(k.c.text_faint),
                )
        }
    } else {
        let mut list = col().px(m.page_inset).py(12.0).gap(8.0);
        for msg in &s.chat_messages {
            list = list.child(chat_message_row(s, msg, &highlight_terms, k));
        }
        if s.chat_messages.len() < s.chat_total_count {
            let remaining = s.chat_total_count - s.chat_messages.len();
            let label = if s.chat_loading_more {
                "Loading more…".to_string()
            } else {
                format!("Load more ({remaining} remaining)")
            };
            list = list.child(
                row()
                    .key("chat-load-more-row")
                    .pt(4.0)
                    .justify_center()
                    .child(
                        Button::new(label)
                            .variant(ButtonVariant::Outline)
                            .disabled(s.chat_loading_more)
                            .on_press(|s: &mut AppState| s.load_more_chat_messages())
                            .build(k)
                            .key("chat-load-more"),
                    ),
            );
        }
        col()
            .grow(1.0)
            .min_h(0.0)
            .scroll(rune::ScrollSpec::default())
            .key("chat-archive-scroll")
            .child(list)
            .scroll_bar(k)
    };

    page.child(body.key("chat-archive-body"))
}

fn keyword_spans(body: &str, terms: &[String], fg: Color, bg: Color) -> Vec<Span> {
    if terms.is_empty() || body.is_empty() {
        return Vec::new();
    }
    let mut folded = String::with_capacity(body.len());
    let mut starts: Vec<usize> = Vec::with_capacity(body.len());
    let mut ends: Vec<usize> = Vec::with_capacity(body.len());
    for (orig_start, ch) in body.char_indices() {
        let orig_end = orig_start + ch.len_utf8();
        let piece = crate::fold_search(&body[orig_start..orig_end]);
        let before = folded.len();
        folded.push_str(&piece);
        let added = folded.len() - before;
        for _ in 0..added {
            starts.push(orig_start);
            ends.push(orig_end);
        }
    }

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for term in terms {
        if term.is_empty() || term.len() > folded.len() {
            continue;
        }
        let mut search_from = 0usize;
        while search_from < folded.len() {
            let Some(rel) = folded[search_from..].find(term.as_str()) else {
                break;
            };
            let f_start = search_from + rel;
            let f_end = f_start + term.len();
            if f_start < starts.len() && f_end > 0 && f_end <= ends.len() {
                let orig_start = starts[f_start];
                let orig_end = ends[f_end - 1];
                if orig_start < orig_end
                    && body.is_char_boundary(orig_start)
                    && body.is_char_boundary(orig_end)
                {
                    ranges.push((orig_start, orig_end));
                }
            }
            search_from = f_end.max(search_from + 1);
            while search_from < folded.len() && !folded.is_char_boundary(search_from) {
                search_from += 1;
            }
        }
    }
    ranges.sort_unstable();
    let mut disjoint: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if disjoint
            .last()
            .is_none_or(|&(_, last_end)| start >= last_end)
        {
            disjoint.push((start, end));
        }
    }
    disjoint
        .into_iter()
        .map(|(s, e)| Span::new(s, e).bold().color(fg).bg(bg, 1.5))
        .collect()
}

fn chat_message_row(
    s: &AppState,
    msg: &ChatMessageRecord,
    highlight_terms: &[String],
    k: &Kit,
) -> El {
    let raw_id = msg.sender_riot_id();
    let proj = s.project_chat_sender(msg);

    let (badge_fg, badge_bg, badge_border) = match msg.channel {
        ChatChannel::All => (k.c.warning.fg, k.c.warning.bg, k.c.warning.border),
        ChatChannel::Team => (k.c.info.fg, k.c.info.bg, k.c.info.border),
        ChatChannel::PreGame => (k.c.text_muted, k.c.layer_02, k.c.border_base),
        ChatChannel::Party => (k.c.success.fg, k.c.success.bg, k.c.success.border),
        ChatChannel::Whisper => (
            Color::srgb(0xC7A8FF),
            Color::srgb(0x262035),
            Color::srgb(0x473B6B),
        ),
    };

    let mut sender_cluster = row().gap(7.0).center_y().child(pill_badge(
        msg.channel.label().to_string(),
        badge_fg,
        badge_bg,
        badge_border,
        k,
    ));

    if msg.is_self {
        let self_name = if raw_id.is_empty() {
            "You".to_string()
        } else {
            raw_id.clone()
        };
        sender_cluster = sender_cluster
            .child(
                text(self_name)
                    .font(ui_medium_style(k, 12.5))
                    .color(k.c.text_base),
            )
            .child(pill_badge(
                "You".to_string(),
                k.c.info.fg,
                k.c.info.bg,
                k.c.info.border,
                k,
            ));
    } else if proj.is_masked {
        sender_cluster = sender_cluster
            .child(icon(&oc_icons::SHIELD, 12.0).color(k.c.text_faint))
            .child(
                text("Hidden")
                    .font(ui_medium_style(k, 12.5))
                    .color(k.c.text_muted),
            )
            .child(
                pill_badge(
                    "Stream safe".to_string(),
                    k.c.text_faint,
                    k.c.layer_02,
                    k.c.border_muted,
                    k,
                )
                .help("Player name hidden by Streamer Mode"),
            );
    } else {
        sender_cluster = sender_cluster.child(
            text(proj.display_name.clone())
                .font(ui_medium_style(k, 12.5))
                .color(k.c.text_base),
        );
    }

    let ts = format_chat_timestamp(msg.sent_at_ms);
    let mut right = row()
        .gap(10.0)
        .center_y()
        .child(text(ts).font(tabular_style(k, 11.5)).color(k.c.text_faint));
    if let Some(mid) = &msg.match_id {
        let match_key = format!("{}:{}", mid, msg.self_puuid);
        right = right.child(
            Button::new("View match")
                .icon(&oc_icons::OUTLINE_ARROW_UP_RIGHT)
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .help("Open this match in Match History")
                .on_press(move |s: &mut AppState| {
                    s.selected_recorded_match = Some(match_key.clone());
                    s.route = Route::MatchHistory;
                    s.hydrate_visible_icons();
                })
                .build(k)
                .key(format!("chat-view-match-{}-{}", msg.id, msg.cid)),
        );
    }

    let header = row()
        .justify_between()
        .center_y()
        .gap(8.0)
        .child(sender_cluster)
        .child(right);

    // Crisp bold body text on a soft warm wash stands apart from the solid amber channel badge.
    let spans = keyword_spans(
        &msg.body,
        highlight_terms,
        k.c.text_base,
        k.c.warning.fg.alpha(0.2),
    );

    col()
        .key(format!("chat-msg-{}-{}", msg.id, msg.cid))
        .fill(k.c.layer_01)
        .border(
            0.5,
            if msg.is_self {
                k.c.info.fg.alpha(0.35)
            } else {
                k.c.border_muted
            },
        )
        .radius(k.radius.md)
        .px(12.0)
        .py(10.0)
        .gap(6.0)
        .child(header)
        .child(
            text(msg.body.clone())
                .wrap()
                .font(ui_style(k, 13.5))
                .color(k.c.text_base)
                .spans(spans),
        )
}

fn format_chat_timestamp(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let secs = ms / 1000;
    Local
        .timestamp_opt(secs, 0)
        .single()
        .map(|dt| dt.format("%b %d · %H:%M").to_string())
        .unwrap_or_else(|| "—".to_string())
}
