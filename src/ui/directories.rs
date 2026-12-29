use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Kit, TextInput};

use crate::models::{PlayerRecord, ProjectedIdentity};
use crate::ui::state::SpotApp;
use crate::ui::theme::{DensityMetrics, selected_row_bg};

pub fn view_dodge_list(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
    let query = s.search_edit.text.trim().to_ascii_lowercase();
    let filtered: Vec<&PlayerRecord> = s
        .dodged_players
        .iter()
        .filter(|rec| matches_search(rec, &query, s.settings.streamer_mode, true))
        .collect();

    let mut list = col()
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .radius(8.0)
        .child(
            row()
                .h(30.0)
                .px(m.cell_inset)
                .gap(10.0)
                .center_y()
                .border(1.0, k.c.border_muted)
                .child(el().w(200.0).child(text("Player").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)))
                .child(el().w(96.0).child(text("Reason").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)))
                .child(el().grow(1.0).child(text("Note").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)))
                .child(el().w(80.0).child(text("Action").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))),
        );

    if filtered.is_empty() {
        let empty_msg = if s.dodged_players.is_empty() {
            "No flagged players yet. Click any player in a match to flag them for dodging."
        } else {
            "No results matching your search."
        };
        list = list.child(
            el().padding(m.page_inset)
                .child(text(empty_msg).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted)),
        );
    } else {
        for rec in filtered {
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
                .child(text("Dodge List").font(rune::TextStyle { size: 20.0, line_height: (20.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                .child(
                    Badge::new(format!("{} flagged", s.dodged_players.len()))
                        .variant(BadgeVariant::Warning)
                        .build(k),
                ),
        )
        .child(
            TextInput::new(&s.search_edit)
                .placeholder("Search flagged players or notes…")
                .on_edit(|s: &mut SpotApp| &mut s.search_edit)
                .build(k),
        )
        .child(list)
}

pub fn view_players_history(s: &SpotApp, k: &Kit, m: DensityMetrics) -> El {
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

    let mut filter_row = row().gap(8.0).center_y();
    if s.settings.rename_history_enabled {
        filter_row = filter_row
            .child(
                Button::new("All")
                    .variant(if !s.players_renamed_only {
                        ButtonVariant::Submit
                    } else {
                        ButtonVariant::Ghost
                    })
                    .on_press(|s: &mut SpotApp| s.players_renamed_only = false)
                    .build(k),
            )
            .child(
                Button::new("Renamed")
                    .variant(if s.players_renamed_only {
                        ButtonVariant::Submit
                    } else {
                        ButtonVariant::Ghost
                    })
                    .on_press(|s: &mut SpotApp| s.players_renamed_only = true)
                    .build(k),
            );
    }

    let mut list = col()
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .radius(8.0)
        .child(
            row()
                .h(30.0)
                .px(m.cell_inset)
                .gap(10.0)
                .center_y()
                .border(1.0, k.c.border_muted)
                .child(el().grow(1.0).child(text("Player").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)))
                .child(
                    el().w(140.0)
                        .child(text("Previous Names").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint)),
                )
                .child(el().w(110.0).child(text("Status").font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_faint))),
        );

    if filtered.is_empty() {
        let msg = if s.all_players.is_empty() {
            "Players appear here automatically after your first match."
        } else {
            "No results matching your search."
        };
        list = list.child(el().padding(m.page_inset).child(text(msg).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted)));
    } else {
        for rec in filtered {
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
            row()
                .justify_between()
                .center_y()
                .child(text("Players / History").font(rune::TextStyle { size: 20.0, line_height: (20.0 * 1.38), ..k.ty.ui }).color(k.c.text_base))
                .child(filter_row),
        )
        .child(
            TextInput::new(&s.search_edit)
                .placeholder("Search current or previous Riot IDs…")
                .on_edit(|s: &mut SpotApp| &mut s.search_edit)
                .build(k),
        )
        .child(list)
}

fn dodge_row(s: &SpotApp, rec: &PlayerRecord, k: &Kit, m: DensityMetrics) -> El {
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
    let reason = rec
        .dodge
        .as_ref()
        .map(|d| d.reason.as_str())
        .unwrap_or("None");
    let note = if proj.can_show_note {
        rec.dodge
            .as_ref()
            .map(|d| d.note.as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or("—")
    } else {
        "Hidden (Streamer Mode)"
    };
    let puuid_open = rec.puuid.clone();
    let puuid_del = rec.puuid.clone();

    row()
        .key(format!("dodge-{}", rec.puuid))
        .min_h(m.dir_row_h)
        .px(m.cell_inset)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .fill(if selected {
            selected_row_bg()
        } else {
            rune::Color::TRANSPARENT
        })
        .on_press(move |s: &mut SpotApp| s.open_inspector(puuid_open.clone()))
        .child(
            el().w(200.0)
                .child(text(&proj.display_name).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_base)),
        )
        .child(
            el().w(96.0).child(
                Badge::new(reason)
                    .variant(BadgeVariant::Warning)
                    .build(k),
            ),
        )
        .child(el().grow(1.0).child(text(note).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted)))
        .child(
            el().w(80.0).child(
                Button::new("Unflag")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut SpotApp| s.remove_dodge_for_puuid(&puuid_del))
                    .build(k),
            ),
        )
}

fn history_row(s: &SpotApp, rec: &PlayerRecord, k: &Kit, m: DensityMetrics) -> El {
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
            1 => format!("1 ({})", rec.previous_aliases[0].riot_id()),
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
            selected_row_bg()
        } else {
            rune::Color::TRANSPARENT
        })
        .on_press(move |s: &mut SpotApp| s.open_inspector(puuid.clone()))
        .child(
            el().grow(1.0)
                .child(text(&proj.display_name).font(rune::TextStyle { size: 13.0, line_height: (13.0 * 1.38), ..k.ty.ui }).color(k.c.text_base)),
        )
        .child(
            el().w(140.0)
                .child(text(prev_count).font(rune::TextStyle { size: 12.0, line_height: (12.0 * 1.38), ..k.ty.ui }).color(k.c.text_muted)),
        )
        .child(el().w(110.0).child(
            if s.settings.dodge_list_enabled && rec.dodge.is_some() {
                Badge::new("Dodge List")
                    .variant(BadgeVariant::Warning)
                    .build(k)
            } else {
                el()
            },
        ))
}

fn matches_search(rec: &PlayerRecord, query: &str, streamer_mode: bool, include_notes: bool) -> bool {
    if query.is_empty() {
        return true;
    }
    // Never leak masked Riot IDs or notes via search matches.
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
