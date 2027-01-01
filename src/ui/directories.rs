use rune::{Color, El, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Kit, ScrollBar, SegmentedControl, TextInput};
use rune_theme_opencode::icons as oc_icons;

use crate::models::{PlayerRecord, ProjectedIdentity};
use crate::ui::state::AppState;
use crate::ui::theme::{DensityMetrics, ICON_FLAG, selected_row_bg, ui_medium_style, ui_style};

pub fn view_dodge_list(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let query = s.search_edit.text.trim().to_ascii_lowercase();
    let filtered: Vec<&PlayerRecord> = s
        .dodged_players
        .iter()
        .filter(|rec| matches_search(rec, &query, s.settings.streamer_mode, true))
        .collect();

    let mut list = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0)
        .child(
            row()
                .h(30.0)
                .px(m.cell_inset)
                .gap(10.0)
                .center_y()
                .child(
                    el().w(220.0)
                        .child(text("Player").font(ui_style(k, 11.0)).color(k.c.text_faint)),
                )
                .child(
                    el().grow(1.0)
                        .child(text("Note").font(ui_style(k, 11.0)).color(k.c.text_faint)),
                )
                .child(
                    el().w(72.0)
                        .child(text("Remove").font(ui_style(k, 11.0)).color(k.c.text_faint)),
                ),
        )
        .child(el().h(0.5).fill(k.c.border_muted));

    if filtered.is_empty() {
        let empty_msg = if s.dodged_players.is_empty() {
            "No flagged players yet. Click any player in a match to add them."
        } else {
            "No players match your search."
        };
        list = list.child(
            el().padding(m.page_inset).child(
                text(empty_msg)
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            ),
        );
    } else {
        for (idx, rec) in filtered.iter().enumerate() {
            if idx > 0 {
                list = list.child(
                    el().key(format!("dodge-sep-{}", rec.puuid))
                        .h(0.5)
                        .mx(m.cell_inset)
                        .fill(k.c.border_muted),
                );
            }
            list = list.child(dodge_row(s, rec, k, m));
        }
    }

    col()
        .key("dodge-list-view")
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
                    text(format!("{} flagged", s.dodged_players.len()))
                        .font(ui_style(k, 13.0))
                        .color(k.c.text_muted),
                )
                .child(
                    TextInput::new(&s.search_edit)
                        .label("Search dodge list")
                        .width(Some(260.0))
                        .placeholder("Search players or notes…")
                        .on_edit(|s: &mut AppState| &mut s.search_edit)
                        .build(k)
                        .key("search-dodge"),
                ),
        )
        .child(list)
        .scroll_bar(k)
}

pub fn view_players_history(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let query = s.search_edit.text.trim().to_ascii_lowercase();
    let filtered: Vec<&PlayerRecord> = s
        .all_players
        .iter()
        .filter(|rec| {
            if s.players_renamed_only && rec.previous_aliases.is_empty() {
                return false;
            }
            matches_search(rec, &query, s.settings.streamer_mode, false)
        })
        .collect();

    let mut filter_row = row().gap(6.0).center_y();
    if s.settings.rename_history_enabled {
        filter_row = filter_row.child(
            SegmentedControl::new(
                &["All", "Renamed"],
                Some(usize::from(s.players_renamed_only)),
            )
            .key("players-filter-seg")
            .fit()
            .on_pick(|s: &mut AppState, idx: usize, _tx| {
                s.players_renamed_only = idx == 1;
            })
            .build(k),
        );
    }

    let mut list = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0)
        .child(
            row()
                .h(30.0)
                .px(m.cell_inset)
                .gap(10.0)
                .center_y()
                .child(
                    el().grow(1.0)
                        .child(text("Player").font(ui_style(k, 11.0)).color(k.c.text_faint)),
                )
                .child(
                    el().w(180.0).child(
                        text("Previous Names")
                            .font(ui_style(k, 11.0))
                            .color(k.c.text_faint),
                    ),
                )
                .child(
                    el().w(44.0)
                        .child(text("Flag").font(ui_style(k, 11.0)).color(k.c.text_faint)),
                ),
        )
        .child(el().h(0.5).fill(k.c.border_muted));

    if filtered.is_empty() {
        let msg = if s.all_players.is_empty() {
            "Players appear here automatically after your first match."
        } else {
            "No players match your search."
        };
        list = list.child(
            el().padding(m.page_inset)
                .child(text(msg).font(ui_style(k, 13.0)).color(k.c.text_muted)),
        );
    } else {
        for (idx, rec) in filtered.iter().enumerate() {
            if idx > 0 {
                list = list.child(
                    el().key(format!("hist-sep-{}", rec.puuid))
                        .h(0.5)
                        .mx(m.cell_inset)
                        .fill(k.c.border_muted),
                );
            }
            list = list.child(history_row(s, rec, k, m));
        }
    }

    col()
        .key("players-history-view")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(m.page_inset)
        .gap(m.group_gap)
        .child(
            row().justify_between().center_y().child(filter_row).child(
                TextInput::new(&s.search_edit)
                    .label("Search players")
                    .width(Some(260.0))
                    .placeholder("Search current or previous Riot IDs…")
                    .on_edit(|s: &mut AppState| &mut s.search_edit)
                    .build(k)
                    .key("search-players"),
            ),
        )
        .child(list)
        .scroll_bar(k)
}

fn dodge_row(s: &AppState, rec: &PlayerRecord, k: &Kit, m: DensityMetrics) -> El {
    let selected = s
        .inspector
        .as_ref()
        .is_some_and(|ins| ins.puuid.eq_ignore_ascii_case(&rec.puuid));
    let riot_id = rec.riot_id();
    let proj = ProjectedIdentity::project(
        Some(&riot_id),
        None,
        Some(rec.last_incognito),
        None,
        Some(true),
        s.settings.streamer_mode,
    );
    let note = if proj.can_show_note {
        rec.dodge
            .as_ref()
            .map(|d| d.note.as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or("—")
    } else {
        "Hidden"
    };
    let puuid_open = rec.puuid.clone();
    let puuid_del = rec.puuid.clone();

    let name_el = if proj.is_masked {
        row()
            .gap(6.0)
            .center_y()
            .child(
                text(&proj.display_name)
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
            .child(icon(&oc_icons::OUTLINE_EYE_SLASH, 13.0).color(k.c.text_faint))
    } else {
        row()
            .gap(6.0)
            .center_y()
            .child(icon(&ICON_FLAG, 13.0).color(k.c.warning.fg))
            .child(
                text(&proj.display_name)
                    .font(ui_medium_style(k, 13.0))
                    .color(k.c.text_base),
            )
    };

    row()
        .key(format!("dodge-{}", rec.puuid))
        .min_h(m.dir_row_h)
        .px(m.cell_inset)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .fill(if selected {
            selected_row_bg(k)
        } else {
            Color::TRANSPARENT
        })
        .hover(k.c.hover)
        .on_press(move |s: &mut AppState| s.open_inspector(puuid_open.clone()))
        .child(el().w(220.0).child(name_el))
        .child(
            el().grow(1.0)
                .child(text(note).font(ui_style(k, 13.0)).color(k.c.text_muted)),
        )
        .child(
            el().w(72.0).child(
                Button::new("Remove")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppState| s.remove_dodge_for_puuid(&puuid_del))
                    .build(k),
            ),
        )
}

fn history_row(s: &AppState, rec: &PlayerRecord, k: &Kit, m: DensityMetrics) -> El {
    let selected = s
        .inspector
        .as_ref()
        .is_some_and(|ins| ins.puuid.eq_ignore_ascii_case(&rec.puuid));
    let riot_id = rec.riot_id();
    let proj = ProjectedIdentity::project(
        Some(&riot_id),
        None,
        Some(rec.last_incognito),
        None,
        Some(true),
        s.settings.streamer_mode,
    );
    let prev_count = if s.settings.rename_history_enabled && proj.can_show_aliases {
        match rec.previous_aliases.len() {
            0 => "—".to_string(),
            1 => rec.previous_aliases[0].riot_id(),
            n => format!("{n} previous"),
        }
    } else {
        "—".to_string()
    };
    let puuid = rec.puuid.clone();

    row()
        .key(format!("hist-{}", rec.puuid))
        .min_h(m.dir_row_h)
        .px(m.cell_inset)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .fill(if selected {
            selected_row_bg(k)
        } else {
            Color::TRANSPARENT
        })
        .hover(k.c.hover)
        .on_press(move |s: &mut AppState| s.open_inspector(puuid.clone()))
        .child(
            el().grow(1.0).child(
                text(&proj.display_name)
                    .font(ui_medium_style(k, 13.0))
                    .color(k.c.text_base),
            ),
        )
        .child(
            el().w(180.0).child(
                text(prev_count)
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_muted),
            ),
        )
        .child(
            el().w(44.0)
                .child(if s.settings.dodge_list_enabled && rec.dodge.is_some() {
                    icon(&ICON_FLAG, 14.0).color(k.c.warning.fg)
                } else {
                    el()
                }),
        )
}

fn matches_search(
    rec: &PlayerRecord,
    query: &str,
    streamer_mode: bool,
    include_notes: bool,
) -> bool {
    if query.is_empty() {
        return true;
    }
    if streamer_mode && rec.last_incognito {
        return false;
    }
    if rec.riot_id().to_ascii_lowercase().contains(query) {
        return true;
    }
    if rec
        .previous_aliases
        .iter()
        .any(|a| a.riot_id().to_ascii_lowercase().contains(query))
    {
        return true;
    }
    if include_notes
        && let Some(d) = &rec.dodge
        && d.note.to_ascii_lowercase().contains(query)
    {
        return true;
    }
    false
}
