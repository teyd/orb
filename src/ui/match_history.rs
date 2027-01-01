use std::borrow::Cow;
use std::cell::RefCell;

use chrono::{DateTime, Local, Utc};
use rune::{Color, El, Key, KeyEvent, ScrollSpec, TextEdit, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Placement, Popover,
    ScrollBar, SegmentedControl, TextInput,
};
use rune_theme_opencode::icons as oc_icons;

use crate::filter::{
    AgentRelation, CmpOp, DateFilter, DodgeFilter, FilterRule, HistoryAggregateStats, HistorySort,
    NumericMetric, PartyBucket, SearchSuggestion, SetOp,
};
use crate::models::{
    MatchOutcome, ParticipantRole, ProjectedIdentity, RecordedMatch, RecordedMatchPlayer, TeamSide,
    compute_party_groups,
};
use crate::ui::live_preview::{LiveChipProps, enter_pin_hint, live_chip, understood_card};
use crate::ui::state::{AppState, HistoryFilterFacet, HistoryFilterStep, Route};
use crate::ui::theme::{
    DensityMetrics, agent_portrait, blue_team, divider_h, divider_v, party_badge, red_team,
    selected_row_bg, tabular_style, ui_medium_style, ui_style,
};

pub fn view_match_history(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    if let Some(rec) = selected_recorded_match(s) {
        return view_match_detail(s, rec, k, m);
    }
    view_match_list(s, k, m)
}

pub fn selected_recorded_match(s: &AppState) -> Option<&RecordedMatch> {
    let key = s.selected_recorded_match.as_deref()?;
    s.history_filtered_matches
        .iter()
        .flatten()
        .chain(&s.recorded_matches)
        .find(|r| match_key(r) == key)
}

pub fn match_key(rec: &RecordedMatch) -> String {
    format!("{}:{}", rec.match_id, rec.self_puuid)
}

pub fn format_detail_time(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.with_timezone(&Local).format("%b %d, %H:%M").to_string())
        .unwrap_or_else(|| "—".to_string())
}

pub fn outcome_accent_color(outcome: MatchOutcome, finalized: bool, k: &Kit) -> Color {
    if !finalized {
        return k.c.text_faint;
    }
    match outcome {
        MatchOutcome::Win => k.c.success.fg,
        MatchOutcome::Loss => k.c.danger.fg,
        MatchOutcome::Draw => Color::srgb(0x819BC0),
        MatchOutcome::Remake => k.c.text_muted,
        MatchOutcome::Unknown => k.c.text_faint,
    }
}

#[derive(Default)]
struct HistoryViewCache {
    sug_key: (String, usize, String, usize, usize, Option<String>),
    suggestions: Vec<SearchSuggestion>,
    preview_key: (String, usize, usize),
    preview: Option<CachedLivePreview>,
}

#[derive(Clone)]
struct CachedLivePreview {
    sort: Option<HistorySort>,
    /// `(summary, can_strip)` for each live-parsed rule.
    rules: Vec<(String, bool)>,
    leftover: String,
}

thread_local! {
    static HISTORY_VIEW_CACHE: RefCell<HistoryViewCache> = RefCell::new(HistoryViewCache::default());
}

pub(super) fn invalidate_suggestions() {
    HISTORY_VIEW_CACHE.with(|cell| *cell.borrow_mut() = HistoryViewCache::default());
}

fn cached_suggestions(s: &AppState) -> Vec<SearchSuggestion> {
    let first_id = s
        .recorded_matches
        .first()
        .map(|m| m.match_id.as_str())
        .unwrap_or("");
    let maps_len = s.catalog.maps_by_url.len();
    let agents_len = s.catalog.agents.len();
    let active = s.active_match_id().filter(|_| s.settings.streamer_mode);

    HISTORY_VIEW_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let hit = cache.sug_key.0 == s.history_search_edit.text
            && cache.sug_key.1 == s.recorded_matches.len()
            && cache.sug_key.2 == first_id
            && cache.sug_key.3 == maps_len
            && cache.sug_key.4 == agents_len
            && cache.sug_key.5.as_deref() == active;
        if !hit {
            cache.suggestions = crate::filter::suggest_history_queries(
                &s.history_search_edit.text,
                &s.recorded_matches,
                &s.catalog,
                |id| s.masks_record(id),
            );
            cache.sug_key = (
                s.history_search_edit.text.clone(),
                s.recorded_matches.len(),
                first_id.to_owned(),
                maps_len,
                agents_len,
                active.map(str::to_owned),
            );
        }
        cache.suggestions.clone()
    })
}

fn cached_live_preview(s: &AppState) -> Option<CachedLivePreview> {
    if s.history_search_edit.text.trim().is_empty() {
        return None;
    }
    let maps_len = s.catalog.maps_by_url.len();
    let agents_len = s.catalog.agents.len();

    HISTORY_VIEW_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let hit = cache.preview_key.0 == s.history_search_edit.text
            && cache.preview_key.1 == maps_len
            && cache.preview_key.2 == agents_len;
        if !hit {
            let (live_sort, remainder) =
                crate::filter::parse_history_sort(&s.history_search_edit.text);
            let (live_rules, live_text) = crate::filter::parse_query_bar(&remainder, &s.catalog);
            cache.preview =
                if live_sort.is_some() || !live_rules.is_empty() || !live_text.trim().is_empty() {
                    let rules = live_rules
                        .iter()
                        .enumerate()
                        .map(|(idx, rule)| {
                            let summary = live_rule_summary(rule);
                            let can_strip = crate::filter::strip_history_rule(
                                &s.history_search_edit.text,
                                idx,
                                &s.catalog,
                            )
                            .is_some();
                            (summary, can_strip)
                        })
                        .collect();
                    Some(CachedLivePreview {
                        sort: live_sort,
                        rules,
                        leftover: live_text,
                    })
                } else {
                    None
                };
            cache.preview_key = (s.history_search_edit.text.clone(), maps_len, agents_len);
        }
        cache.preview.clone()
    })
}

fn view_match_list(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let has_active_filters = s.history_sort != Default::default()
        || !s.history_rules.is_empty()
        || !s.history_search_edit.text.trim().is_empty();

    let (stats, filtered): (HistoryAggregateStats, Vec<&RecordedMatch>) =
        if let Some(cached) = &s.history_filtered_matches {
            let st = s.history_stats.unwrap_or_default();
            (st, cached.iter().collect())
        } else {
            let query = s.active_history_query();
            crate::filter::filter_matches_in_memory(
                &s.recorded_matches,
                &query,
                &s.catalog,
                s.history_masking(),
            )
        };

    let summary_text = stats.format_summary();

    let add_filter_btn = Popover::new("history-add-filter")
        .trigger(
            Button::new("+ Filter")
                .variant(ButtonVariant::Neutral)
                .help("Add structured filters (Map, Queue, Agent, Player, K/D, Party, Date)")
                .on_press(|s: &mut AppState| {
                    if s.history_popover.is_some() {
                        s.history_popover = None;
                    } else {
                        s.history_popover = Some(HistoryFilterStep::Facets);
                        s.history_popover_search = TextEdit::default();
                    }
                })
                .build(k)
                .key("add-filter-btn"),
        )
        .open(matches!(
            s.history_popover,
            Some(HistoryFilterStep::Facets | HistoryFilterStep::PickValues(_))
        ))
        .build_trigger(k);

    let mut right_summary = row().gap(10.0).center_y().child(
        text(summary_text)
            .font(tabular_style(k, 12.0))
            .color(k.c.text_faint),
    );
    if has_active_filters {
        right_summary = right_summary.child(
            Button::new("Clear")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppState| s.clear_history_filters())
                .build(k),
        );
    }

    let mode_tabs = SegmentedControl::new(
        &["Matches", "Insights"],
        Some(usize::from(s.history_insights_tab)),
    )
    .key("history-mode")
    .label("History view")
    .as_tabs()
    .width(Some(184.0))
    .no_focus_follows()
    .on_pick(|s: &mut AppState, idx: usize, _| {
        let next = idx == 1;
        if s.history_insights_tab != next {
            s.history_insights_tab = next;
            if next {
                s.insights_drill_return = None;
                s.trigger_history_insights();
            }
        }
    })
    .build(k);

    let toolbar = row()
        .justify_between()
        .center_y()
        .gap(10.0)
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(8.0)
                .center_y()
                .child(
                    el().grow(1.0).min_w(220.0).max_w(420.0).child(
                        TextInput::new(&s.history_search_edit)
                            .label("Search match history")
                            .width(None)
                            .placeholder("Search in English (e.g. ranked wins on Haven)…")
                            .on_edit(|s: &mut AppState| &mut s.history_search_edit)
                            .on_change(|s: &mut AppState, _| s.trigger_history_query())
                            .on_submit(|s: &mut AppState, _| s.commit_history_search_bar())
                            .build(k)
                            .key("search-history"),
                    ),
                )
                .child(
                    Popover::new("history-views")
                        .trigger(
                            Button::new(format!("Sort: {}", s.history_sort.label()))
                                .variant(ButtonVariant::Neutral)
                                .help("Sort matches and manage saved views")
                                .on_press(|s: &mut AppState| {
                                    s.history_popover = (s.history_popover
                                        != Some(HistoryFilterStep::Views))
                                    .then_some(HistoryFilterStep::Views);
                                    s.history_popover_search = TextEdit::default();
                                })
                                .build(k)
                                .key("history-views-btn"),
                        )
                        .open(s.history_popover == Some(HistoryFilterStep::Views))
                        .build_trigger(k),
                )
                .child(add_filter_btn),
        )
        .child(mode_tabs);

    let mut summary_strip = row().justify_between().center_y().gap(10.0);
    if !s.history_insights_tab && s.insights_drill_return.is_some() {
        summary_strip = summary_strip.child(
            Button::new("Back to Insights")
                .icon(&oc_icons::ARROW_LEFT)
                .variant(ButtonVariant::Ghost)
                .press_on_return(true)
                .on_press(|s: &mut AppState| {
                    if let Some((prev_rules, prev_text)) = s.insights_drill_return.take() {
                        s.history_rules = prev_rules;
                        s.history_search_edit = TextEdit::new(prev_text);
                        s.history_insights_tab = true;
                        s.trigger_history_query();
                    }
                })
                .build(k)
                .key("back-to-insights"),
        );
    } else {
        summary_strip = summary_strip.child(el());
    }
    summary_strip = summary_strip.child(right_summary);

    let suggestions = cached_suggestions(s);
    let domains = s.effective_history_domains();
    let typed_completions = if !s.history_search_edit.text.trim().is_empty() {
        crate::filter::suggest_typed_completions(
            &s.history_search_edit.text,
            &domains,
            &s.catalog,
            &s.recorded_matches,
            |id| s.masks_record(id),
        )
    } else {
        Vec::new()
    };

    let suggestions_row = if !typed_completions.is_empty() {
        // Linear/Raycast-style Type-to-Snap pill completions with live facet counts.
        let mut srow = row()
            .key("history-type-to-snap")
            .flex_wrap()
            .gap(6.0)
            .center_y();
        srow = srow.child(
            text("Snap filter")
                .font(ui_style(k, 11.5))
                .color(k.c.text_faint),
        );
        for comp in typed_completions {
            let rule_press = comp.rule.clone();
            let sort_press = comp.sort;
            let rule_key = comp.rule.clone();
            let sort_key = comp.sort;
            let mut pill = row()
                .key(comp.key)
                .h(26.0)
                .px(9.0)
                .gap(5.0)
                .radius(k.radius.md)
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_base)
                .center_y()
                .focusable(true)
                .hover(k.c.info.bg)
                .help("Click or press Enter to snap this filter into a chip")
                .on_press(move |s: &mut AppState| {
                    s.snap_history_completion(rule_press.clone(), sort_press);
                })
                .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
                    if ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ") {
                        s.snap_history_completion(rule_key.clone(), sort_key);
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text(format!("+ {}:", comp.prefix))
                        .font(ui_style(k, 11.0))
                        .color(k.c.text_accent),
                )
                .child(
                    text(comp.label)
                        .font(ui_medium_style(k, 11.5))
                        .color(k.c.text_base),
                );
            if let Some(cnt) = comp.count {
                pill = pill.child(
                    text(cnt.to_string())
                        .font(tabular_style(k, 11.0))
                        .color(k.c.text_faint),
                );
            }
            srow = srow.child(pill);
        }
        Some(srow)
    } else if s.history_search_edit.text.trim().is_empty() && s.history_rules.is_empty() {
        // Zero-typing 1-click Smart Lenses for everyday workflows.
        let mut srow = row()
            .key("history-smart-lenses")
            .flex_wrap()
            .gap(6.0)
            .center_y();
        srow = srow.child(
            text("Quick filters")
                .font(ui_style(k, 11.5))
                .color(k.c.text_faint),
        );
        for lens in crate::filter::smart_history_lenses() {
            let count = domains.count_for_rule(&lens.rule);
            let rule_press = lens.rule.clone();
            let rule_key = lens.rule;
            let mut pill = row()
                .key(format!("history-lens-{}", lens.id))
                .h(26.0)
                .px(9.0)
                .gap(5.0)
                .radius(k.radius.md)
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_base)
                .center_y()
                .focusable(true)
                .hover(k.c.layer_02)
                .help("Apply quick filter")
                .on_press(move |s: &mut AppState| s.toggle_smart_lens(rule_press.clone()))
                .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
                    if ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ") {
                        s.toggle_smart_lens(rule_key.clone());
                        true
                    } else {
                        false
                    }
                })
                .child(
                    text(lens.label)
                        .font(ui_style(k, 11.5))
                        .color(k.c.text_base),
                );
            if let Some(cnt) = count.filter(|&c| c > 0) {
                pill = pill.child(
                    text(cnt.to_string())
                        .font(tabular_style(k, 11.0))
                        .color(k.c.text_faint),
                );
            }
            srow = srow.child(pill);
        }
        Some(srow)
    } else if suggestions.is_empty() {
        None
    } else {
        let mut srow = row()
            .key("history-suggestions")
            .flex_wrap()
            .gap(6.0)
            .center_y();
        let heading = if s.history_search_edit.text.trim().is_empty() {
            "Suggestions"
        } else {
            "Autocomplete"
        };
        srow = srow.child(text(heading).font(ui_style(k, 11.5)).color(k.c.text_faint));
        for (idx, sug) in suggestions.into_iter().enumerate() {
            let query_to_apply = sug.query.clone();
            let query_on_key = query_to_apply.clone();
            srow = srow.child(
                row()
                    .key(format!("history-sug-{idx}"))
                    .h(26.0)
                    .px(9.0)
                    .radius(k.radius.md)
                    .fill(k.c.layer_01)
                    .border(0.5, k.c.border_base)
                    .center_y()
                    .focusable(true)
                    .hover(k.c.layer_02)
                    .help(sug.category)
                    .on_press(move |s: &mut AppState| {
                        s.history_search_edit.replace_text(query_to_apply.clone());
                        s.commit_history_search_bar();
                    })
                    .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
                        if ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ") {
                            s.history_search_edit.replace_text(query_on_key.clone());
                            s.commit_history_search_bar();
                            true
                        } else {
                            false
                        }
                    })
                    .child(
                        text(sug.label)
                            .font(ui_style(k, 11.5))
                            .color(k.c.text_muted),
                    ),
            );
        }
        Some(srow)
    };

    let live_preview = cached_live_preview(s).map(|preview| {
        let only_plain_text = preview.rules.is_empty() && preview.sort.is_none();
        let mut chips = Vec::new();
        for (idx, (summary, can_strip)) in preview.rules.into_iter().enumerate() {
            if can_strip {
                chips.push(live_chip(
                    LiveChipProps {
                        key: format!("history-live-rule-{idx}"),
                        prefix: "",
                        value: summary,
                        fg: k.c.info.fg,
                        value_fg: k.c.info.fg,
                        bg: k.c.info.bg,
                        border: k.c.info.border,
                        help: "Remove this filter from the search bar",
                    },
                    move |s: &mut AppState| s.remove_live_history_rule(idx),
                    k,
                ));
            } else {
                chips.push(
                    row()
                        .key(format!("history-live-static-{idx}"))
                        .h(26.0)
                        .px(9.0)
                        .radius(k.radius.md)
                        .fill(k.c.info.bg)
                        .border(0.5, k.c.info.border)
                        .center_y()
                        .child(
                            text(summary)
                                .font(ui_medium_style(k, 11.5))
                                .color(k.c.info.fg),
                        ),
                );
            }
        }
        if let Some(sort) = preview.sort {
            chips.push(live_chip(
                LiveChipProps {
                    key: "history-live-sort".to_string(),
                    prefix: "Sort: ",
                    value: sort.label().to_string(),
                    fg: k.c.text_accent,
                    value_fg: k.c.text_accent,
                    bg: k.c.layer_02,
                    border: k.c.border_base,
                    help: "Remove this sort phrase from the search bar",
                },
                |s: &mut AppState| s.remove_live_history_sort(),
                k,
            ));
        }
        if !preview.leftover.trim().is_empty() {
            let prefix = if only_plain_text {
                "Text search: "
            } else {
                "Also matching text: "
            };
            let help = if only_plain_text {
                "Clear plain text search (matched against player names, map, and server)"
            } else {
                "Ignore this unrecognized text and keep your structured filters"
            };
            chips.push(live_chip(
                LiveChipProps {
                    key: "history-live-leftover".to_string(),
                    prefix,
                    value: format!("\"{}\"", preview.leftover.trim()),
                    fg: k.c.text_muted,
                    value_fg: k.c.text_base,
                    bg: k.c.layer_02,
                    border: k.c.border_base,
                    help,
                },
                |s: &mut AppState| s.drop_history_quick_text(),
                k,
            ));
        }

        let hint = if only_plain_text {
            "Matched against player names, map, or server · click a chip to remove"
        } else {
            "Click a chip to remove"
        };
        let right_actions = if only_plain_text {
            Vec::new()
        } else {
            vec![enter_pin_hint(k)]
        };
        understood_card(hint, right_actions, chips, k)
    });

    let has_live_preview = live_preview.is_some();
    let chips_row = if s.history_rules.is_empty() && live_preview.is_none() {
        None
    } else {
        let mut col_chips = col().gap(6.0);
        if !s.history_rules.is_empty() {
            let mut wrap = row()
                .key("history-active-chips-row")
                .flex_wrap()
                .gap(6.0)
                .center_y();
            if has_live_preview {
                wrap = wrap.child(
                    text("Active filters:")
                        .key("history-active-filters-label")
                        .font(ui_style(k, 11.5))
                        .color(k.c.text_faint),
                );
            }
            for (idx, rule) in s.history_rules.iter().enumerate() {
                wrap = wrap.child(filter_chip(idx, rule, k));
            }
            col_chips = col_chips.child(wrap);
        }
        if let Some(preview) = live_preview {
            col_chips = col_chips.child(preview.key("history-live-preview"));
        }
        Some(col_chips)
    };

    let list_body = if s.recorded_matches.is_empty() && filtered.is_empty() {
        col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .padding(m.page_inset)
            .child(
                text("No matches recorded yet. Keep Orb open while you play.")
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
    } else if filtered.is_empty() {
        let relax = s.history_relax.filter(|i| *i < s.history_rules.len());
        let query = s.active_history_query();
        let leftover = query.quick_text.trim().to_string();
        let can_drop_leftover = !leftover.is_empty() && !query.rules.is_empty();

        let message = if relax.is_some() {
            "No matches meet all filters. Removing this condition restores results.".to_string()
        } else if can_drop_leftover {
            let base = format!("No matches for your filters with \"{leftover}\" added.");
            if s.history_masking() {
                format!("{base} Hidden player names are excluded.")
            } else {
                base
            }
        } else {
            empty_reason(s)
        };

        let mut actions = row().gap(8.0).center_y();
        if let Some(idx) = relax {
            actions = actions.child(
                Button::new(format!("Remove {}", s.history_rules[idx].field_label()))
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppState| s.remove_history_rule(idx))
                    .build(k)
                    .key("history-empty-relax"),
            );
        }
        actions = actions.child(
            Button::new("Clear filters")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppState| s.clear_history_filters())
                .build(k)
                .key("history-empty-clear"),
        );
        if can_drop_leftover {
            let short = if leftover.chars().count() > 22 {
                format!("{}…", leftover.chars().take(20).collect::<String>())
            } else {
                leftover.clone()
            };
            actions = actions.child(
                Button::new(format!("Ignore \"{short}\""))
                    .variant(ButtonVariant::Neutral)
                    .help("Drop the extra plain text and search with your structured filters only")
                    .on_press(|s: &mut AppState| s.drop_history_quick_text())
                    .build(k)
                    .key("history-ignore-leftover"),
            );
        }

        row()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .padding(m.page_inset)
            .gap(12.0)
            .justify_between()
            .center_y()
            .child(
                text(message)
                    .wrap()
                    .min_w(0.)
                    .shrink()
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
            .child(actions)
    } else {
        let now_ts = Utc::now().timestamp();
        let mut card = col()
            .fill(k.c.layer_01)
            .border(0.5, k.c.border_muted)
            .radius(k.radius.lg)
            .clip_soft(0.0);
        for (idx, rec) in filtered.iter().enumerate() {
            if idx > 0 {
                card = card.child(
                    divider_h(k)
                        .key(format!("history-separator-{idx}"))
                        .mx(10.0),
                );
            }
            card = card.child(recorded_match_row(s, rec, now_ts, k));
        }
        card
    };

    let mut root = col()
        .key("match-history-root")
        .grow(1.0)
        .min_h(0.0)
        .padding(m.page_inset)
        .gap(m.group_gap)
        .child(toolbar.key("history-toolbar"));

    if s.history_insights_tab {
        if let Some(chips) = chips_row {
            root = root.child(chips.key("history-chips"));
        }
        return root.child(view_history_insights(s, has_active_filters, k, m));
    }

    if s.history_failed {
        root = root.child(
            super::friends::recovery(
                k,
                "Couldn’t update match history.",
                AppState::trigger_history_query,
            )
            .key("history-failed"),
        );
    }
    let mut scroll_inner = col()
        .gap(m.group_gap)
        .child(summary_strip.key("history-summary"));
    if let Some(sugs) = suggestions_row {
        scroll_inner = scroll_inner.child(sugs.key("history-suggestions"));
    }
    if let Some(chips) = chips_row {
        scroll_inner = scroll_inner.child(chips.key("history-chips"));
    }
    scroll_inner = scroll_inner.child(list_body.key("history-results"));

    root.child(
        col()
            .key("match-history-scroll")
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(scroll_inner)
            .scroll_bar(k),
    )
}

fn view_history_insights(s: &AppState, has_active_filters: bool, k: &Kit, m: DensityMetrics) -> El {
    let insights: Option<Cow<'_, crate::models::HistoryInsights>> =
        if let Some(cached) = &s.history_insights {
            Some(Cow::Borrowed(cached))
        } else if s.is_fixture_scene {
            let query = s.active_history_query();
            Some(Cow::Owned(crate::filter::compute_insights_in_memory(
                &s.recorded_matches,
                &query,
                &s.catalog,
                s.history_masking(),
            )))
        } else {
            None
        };

    let mut scroll_inner = col().gap(m.group_gap);

    if s.history_insights_failed {
        scroll_inner = scroll_inner.child(
            row()
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .padding(m.page_inset)
                .justify_between()
                .center_y()
                .child(
                    text("Couldn’t read local history.")
                        .font(ui_style(k, 13.0))
                        .color(k.c.text_muted),
                )
                .child(
                    Button::new("Retry")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut AppState| s.trigger_history_insights())
                        .build(k),
                ),
        );
    } else if s.history_insights_loading && insights.is_none() {
        scroll_inner = scroll_inner.child(
            el().fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .padding(m.page_inset)
                .child(
                    text("Reading local matches…")
                        .font(ui_style(k, 13.0))
                        .color(k.c.text_muted),
                ),
        );
    } else if let Some(ins) = insights.as_deref() {
        if ins.decided_games == 0 {
            let msg = if s.recorded_matches.is_empty() && !has_active_filters {
                "No matches recorded yet. Keep Orb open while you play."
            } else {
                "No decided team games in this selection."
            };
            let mut empty = row()
                .fill(k.c.layer_01)
                .border(0.5, k.c.border_muted)
                .radius(k.radius.lg)
                .padding(m.page_inset)
                .justify_between()
                .center_y()
                .child(text(msg).font(ui_style(k, 13.0)).color(k.c.text_muted));
            if has_active_filters {
                empty = empty.child(
                    Button::new("Clear filters")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| s.clear_history_filters())
                        .build(k),
                );
            }
            scroll_inner = scroll_inner.child(empty);
        } else {
            let scope_word = if has_active_filters {
                "Filtered"
            } else {
                "All accounts"
            };
            let mut scope_row = row().justify_between().center_y().child(
                text(format!(
                    "{} decided games · {scope_word} · Local",
                    ins.decided_games
                ))
                .font(tabular_style(k, 12.0))
                .color(k.c.text_faint),
            );
            if has_active_filters {
                scope_row = scope_row.child(
                    Button::new("Clear")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| s.clear_history_filters())
                        .build(k),
                );
            }
            scroll_inner = scroll_inner.child(scope_row);

            let mut any_small_sample = false;

            // 1. Maps section
            if !ins.maps.is_empty() {
                let (rows_card, has_small) = insights_ledger_card(
                    &ins.maps,
                    s.insights_expand_maps,
                    "insight-map-sep-",
                    |item| (&item.map_id, item.games),
                    k,
                    m,
                    |item, small| {
                        let map_name = s
                            .resolve_map_name(&item.map_id)
                            .unwrap_or_else(|| "Unknown map".to_string());
                        let wr_frac = item.win_rate_frac();
                        let bar_fill = if small {
                            k.c.text_faint
                        } else {
                            k.c.text_accent
                        };
                        let mut track = el()
                            .w(180.0)
                            .h(4.0)
                            .radius(2.0)
                            .fill(k.c.layer_03)
                            .clip_rounded(2.0);
                        if wr_frac > 0.0 {
                            track =
                                track.child(el().h(4.0).w_frac(wr_frac).radius(2.0).fill(bar_fill));
                        }
                        let map_id_drill = item.map_id.clone();
                        let map_lbl_drill = map_name.clone();
                        InsightsLedgerRowProps {
                            key: format!("insight-map-{}", item.map_id),
                            leading: text(map_name)
                                .min_w(0.0)
                                .shrink()
                                .truncate()
                                .font(ui_medium_style(k, 13.0))
                                .color(if small { k.c.text_muted } else { k.c.text_base }),
                            context: track,
                            games: item.games,
                            wins: item.wins,
                            losses: item.losses,
                            wr_pct: item.win_rate_pct(),
                            kd_txt: format_avg_kd(item.avg_kd),
                            small,
                            on_drill: Some(Box::new(move |s: &mut AppState| {
                                drill_into_insights_rule(
                                    s,
                                    FilterRule::Map {
                                        op: SetOp::IsAnyOf,
                                        map_ids: vec![map_id_drill.clone()],
                                        labels: vec![map_lbl_drill.clone()],
                                    },
                                );
                            })),
                        }
                    },
                );
                any_small_sample |= has_small;
                scroll_inner = scroll_inner.child(insights_section_block(
                    InsightsSectionProps {
                        title: "Maps",
                        context_col: "Win rate",
                        total: ins.maps.len(),
                        expanded: s.insights_expand_maps,
                        card: rows_card,
                    },
                    |s: &mut AppState| s.insights_expand_maps = !s.insights_expand_maps,
                    k,
                    m,
                ));
            }

            // 2. Agents section
            if !ins.agents.is_empty() {
                let (rows_card, has_small) = insights_ledger_card(
                    &ins.agents,
                    s.insights_expand_agents,
                    "insight-agent-sep-",
                    |item| (&item.agent_id, item.games),
                    k,
                    m,
                    |item, small| {
                        let agent_name = s
                            .resolve_agent_name(&item.agent_id)
                            .unwrap_or_else(|| "Unknown agent".to_string());
                        let kda_txt = match (item.avg_kills, item.avg_deaths, item.avg_assists) {
                            (Some(ki), Some(de), Some(asst)) => {
                                format!("{ki:.1} / {de:.1} / {asst:.1}")
                            }
                            _ => "—".to_string(),
                        };
                        let agent_id_drill = item.agent_id.clone();
                        let agent_lbl_drill = agent_name.clone();
                        let leading = row()
                            .gap(8.0)
                            .center_y()
                            .min_w(0.0)
                            .shrink()
                            .child(agent_portrait(
                                k,
                                s.agent_image(&item.agent_id),
                                m.portrait_size,
                            ))
                            .child(
                                text(agent_name)
                                    .min_w(0.0)
                                    .shrink()
                                    .truncate()
                                    .font(ui_medium_style(k, 13.0))
                                    .color(if small { k.c.text_muted } else { k.c.text_base }),
                            );
                        InsightsLedgerRowProps {
                            key: format!("insight-agent-{}", item.agent_id),
                            leading,
                            context: text(kda_txt)
                                .font(tabular_style(k, 12.0))
                                .color(k.c.text_muted),
                            games: item.games,
                            wins: item.wins,
                            losses: item.losses,
                            wr_pct: item.win_rate_pct(),
                            kd_txt: format_avg_kd(item.avg_kd),
                            small,
                            on_drill: Some(Box::new(move |s: &mut AppState| {
                                drill_into_insights_rule(
                                    s,
                                    FilterRule::Agent {
                                        relation: AgentRelation::Me,
                                        op: SetOp::IsAnyOf,
                                        agent_ids: vec![agent_id_drill.clone()],
                                        labels: vec![agent_lbl_drill.clone()],
                                    },
                                );
                            })),
                        }
                    },
                );
                any_small_sample |= has_small;
                scroll_inner = scroll_inner.child(insights_section_block(
                    InsightsSectionProps {
                        title: "Agents",
                        context_col: "Avg K/D/A",
                        total: ins.agents.len(),
                        expanded: s.insights_expand_agents,
                        card: rows_card,
                    },
                    |s: &mut AppState| s.insights_expand_agents = !s.insights_expand_agents,
                    k,
                    m,
                ));
            }

            // 3. Played together section (informational, Streamer-Mode safe)
            let mates_card = if ins.teammates.is_empty() {
                el().fill(k.c.layer_01)
                    .border(0.5, k.c.border_muted)
                    .radius(k.radius.lg)
                    .padding(m.page_inset)
                    .child(
                        text("No visible teammates in these games.")
                            .font(ui_style(k, 12.5))
                            .color(k.c.text_faint),
                    )
            } else {
                let (rows_card, has_small) = insights_ledger_card(
                    &ins.teammates,
                    s.insights_expand_teammates,
                    "insight-mate-sep-",
                    |item| (&item.puuid, item.games),
                    k,
                    m,
                    |item, small| InsightsLedgerRowProps {
                        key: format!("insight-mate-{}", item.puuid),
                        leading: text(&item.display_name)
                            .min_w(0.0)
                            .shrink()
                            .truncate()
                            .font(ui_medium_style(k, 13.0))
                            .color(if small { k.c.text_muted } else { k.c.text_base }),
                        context: text(item.context_label())
                            .font(ui_style(k, 12.0))
                            .color(k.c.text_muted),
                        games: item.games,
                        wins: item.wins,
                        losses: item.losses,
                        wr_pct: item.win_rate_pct(),
                        kd_txt: format_avg_kd(item.avg_kd),
                        small,
                        on_drill: None,
                    },
                );
                any_small_sample |= has_small;
                rows_card
            };
            scroll_inner = scroll_inner.child(insights_section_block(
                InsightsSectionProps {
                    title: "Played together",
                    context_col: "Party",
                    total: ins.teammates.len(),
                    expanded: s.insights_expand_teammates,
                    card: mates_card,
                },
                |s: &mut AppState| s.insights_expand_teammates = !s.insights_expand_teammates,
                k,
                m,
            ));

            if any_small_sample {
                scroll_inner = scroll_inner.child(
                    text("Muted rows have fewer than 3 games.")
                        .font(ui_style(k, 11.5))
                        .color(k.c.text_faint),
                );
            }
        }
    }

    col()
        .key("match-insights-scroll")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(scroll_inner)
        .scroll_bar(k)
}

struct InsightsSectionProps<'a> {
    title: &'a str,
    context_col: &'a str,
    total: usize,
    expanded: bool,
    card: El,
}

fn insights_section_block(
    props: InsightsSectionProps<'_>,
    on_toggle: impl Fn(&mut AppState) + 'static,
    k: &Kit,
    m: DensityMetrics,
) -> El {
    let mut left_hdr = row().grow(1.0).min_w(0.0).gap(8.0).center_y().child(
        text(props.title)
            .font(ui_medium_style(k, 14.0))
            .color(k.c.text_base),
    );
    if props.total > 3 {
        let lbl = if props.expanded {
            "Less".to_string()
        } else {
            format!("All {}", props.total)
        };
        left_hdr = left_hdr.child(
            Button::new(lbl)
                .variant(ButtonVariant::Ghost)
                .press_on_return(true)
                .on_press(on_toggle)
                .build(k),
        );
    }

    let hdr = row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(10.0)
        .center_y()
        .child(left_hdr)
        .child(
            el().w(180.0).child(
                text(props.context_col)
                    .font(ui_style(k, 11.5))
                    .color(k.c.text_faint),
            ),
        )
        .child(
            row()
                .w(60.0)
                .justify_end()
                .child(text("Games").font(ui_style(k, 11.5)).color(k.c.text_faint)),
        )
        .child(
            row()
                .w(84.0)
                .justify_end()
                .child(text("W–L").font(ui_style(k, 11.5)).color(k.c.text_faint)),
        )
        .child(
            row()
                .w(64.0)
                .justify_end()
                .child(text("WR").font(ui_style(k, 11.5)).color(k.c.text_faint)),
        )
        .child(
            row().w(64.0).justify_end().child(
                text("Avg K/D")
                    .font(ui_style(k, 11.5))
                    .color(k.c.text_faint),
            ),
        );

    col().gap(4.0).child(hdr).child(props.card)
}

type DrillCallback = Box<dyn Fn(&mut AppState) + 'static>;

struct InsightsLedgerRowProps {
    key: String,
    leading: El,
    context: El,
    games: usize,
    wins: usize,
    losses: usize,
    wr_pct: u32,
    kd_txt: String,
    small: bool,
    on_drill: Option<DrillCallback>,
}

fn insights_ledger_row(props: InsightsLedgerRowProps, k: &Kit, m: DensityMetrics) -> El {
    let num_col = if props.small {
        k.c.text_muted
    } else {
        k.c.text_base
    };
    let mut r = row()
        .key(props.key)
        .min_h(m.roster_row_h)
        .px(m.cell_inset)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .child(el().grow(1.0).min_w(0.0).shrink().child(props.leading))
        .child(el().w(180.0).center_y().child(props.context))
        .child(
            row().w(60.0).justify_end().child(
                text(props.games.to_string())
                    .font(tabular_style(k, 13.0))
                    .color(num_col),
            ),
        )
        .child(
            row().w(84.0).justify_end().child(
                text(format!("{}–{}", props.wins, props.losses))
                    .font(tabular_style(k, 13.0))
                    .color(num_col),
            ),
        )
        .child(
            row().w(64.0).justify_end().child(
                text(format!("{}%", props.wr_pct))
                    .font(tabular_style(k, 13.0))
                    .color(num_col),
            ),
        )
        .child(
            row().w(64.0).justify_end().child(
                text(props.kd_txt)
                    .font(tabular_style(k, 13.0))
                    .color(k.c.text_muted),
            ),
        );
    if let Some(cb) = props.on_drill {
        r = r
            .focusable(true)
            .hover(k.c.hover)
            .on_press(move |s: &mut AppState| cb(s));
    }
    r
}

fn drill_into_insights_rule(s: &mut AppState, target: FilterRule) {
    s.insights_drill_return = Some((s.history_rules.clone(), s.history_search_edit.text.clone()));
    if !s
        .history_rules
        .iter()
        .any(|r| matches!(r, FilterRule::DecidedTeamOnly))
    {
        s.history_rules.push(FilterRule::DecidedTeamOnly);
    }
    match &target {
        FilterRule::Map { .. } => {
            s.history_rules.retain(|r| {
                !matches!(
                    r,
                    FilterRule::Map {
                        op: SetOp::IsAnyOf,
                        ..
                    }
                )
            });
        }
        FilterRule::Agent {
            relation: AgentRelation::Me,
            ..
        } => {
            s.history_rules.retain(|r| {
                !matches!(
                    r,
                    FilterRule::Agent {
                        relation: AgentRelation::Me,
                        op: SetOp::IsAnyOf,
                        ..
                    }
                )
            });
        }
        _ => {}
    }
    s.history_rules.push(target);
    s.history_insights_tab = false;
    s.trigger_history_query();
}

fn views_menu(s: &AppState, k: &Kit) -> El {
    let name = s.history_popover_search.text.trim();
    let exists = s
        .settings
        .history_views
        .iter()
        .any(|v| v.name.eq_ignore_ascii_case(name));
    let mut list = col().padding(6.0).gap(2.0).child(
        Button::new(if exists {
            "Update existing view"
        } else {
            "Save current view"
        })
        .disabled(name.is_empty())
        .variant(ButtonVariant::Neutral)
        .on_press(|s: &mut AppState| s.save_history_view())
        .build(k)
        .key("save-history-view"),
    );
    if !s.settings.history_views.is_empty() {
        list = list.child(
            el().px(8.0).pt(4.0).pb(2.0).child(
                text("Saved views")
                    .font(ui_medium_style(k, 11.0))
                    .color(k.c.text_faint),
            ),
        );
    }
    for (idx, view) in s.settings.history_views.iter().enumerate() {
        list = list.child(
            row()
                .key(format!("saved-view-row-{idx}"))
                .gap(4.0)
                .center_y()
                .child(
                    row()
                        .key(format!("load-view-{idx}"))
                        .grow(1.0)
                        .min_w(0.0)
                        .h(28.0)
                        .px(8.0)
                        .radius(k.radius.sm)
                        .center_y()
                        .focusable(true)
                        .hover(k.c.hover)
                        .on_press(move |s: &mut AppState| s.apply_history_view(idx))
                        .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
                            if ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ") {
                                s.apply_history_view(idx);
                                return true;
                            }
                            false
                        })
                        .child(
                            text(view.name.clone())
                                .min_w(0.0)
                                .shrink()
                                .truncate()
                                .font(ui_style(k, 12.5))
                                .color(k.c.text_base),
                        ),
                )
                .child(
                    IconButton::new(&oc_icons::CHECK)
                        .variant(IconButtonVariant::GhostMuted)
                        .label(format!("Update view {}", view.name))
                        .on_press(move |s: &mut AppState| s.update_history_view(idx))
                        .build(k),
                )
                .child(
                    IconButton::new(&oc_icons::CLOSE)
                        .variant(IconButtonVariant::GhostMuted)
                        .label(format!("Delete view {}", view.name))
                        .on_press(move |s: &mut AppState| {
                            if idx < s.settings.history_views.len() {
                                s.settings.history_views.remove(idx);
                                s.persist_settings();
                            }
                        })
                        .build(k),
                ),
        );
    }
    list = list.child(divider_h(k).my(4.0)).child(
        el().px(8.0).pt(2.0).pb(2.0).child(
            text("Sort matches")
                .font(ui_medium_style(k, 11.0))
                .color(k.c.text_faint),
        ),
    );
    for sort in crate::filter::HistorySort::ALL {
        let active = sort == s.history_sort;
        let apply_sort = move |s: &mut AppState| {
            let query = s.active_history_query();
            s.history_rules = query.rules;
            s.history_search_edit.replace_text(query.quick_text);
            s.history_sort = sort;
            s.history_popover = None;
            s.history_popover_search = TextEdit::default();
            s.trigger_history_query();
        };
        let mut opt_row = row()
            .key(format!("sort-{sort:?}"))
            .h(28.0)
            .px(8.0)
            .radius(k.radius.sm)
            .justify_between()
            .center_y()
            .focusable(true)
            .hover(k.c.hover)
            .on_press(apply_sort)
            .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
                if ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ") {
                    apply_sort(s);
                    return true;
                }
                false
            })
            .child(
                text(sort.label())
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(if active {
                        ui_medium_style(k, 12.5)
                    } else {
                        ui_style(k, 12.5)
                    })
                    .color(k.c.text_base),
            );
        if active {
            opt_row = opt_row.child(icon(&oc_icons::CHECK, 13.0).color(k.c.text_accent));
        }
        list = list.child(opt_row);
    }
    list
}

fn empty_reason(s: &AppState) -> String {
    let query = s.active_history_query();
    if !query.quick_text.is_empty() {
        return if s.history_masking() {
            "No results. Check the spelling or remove the search text. Hidden player names are excluded.".into()
        } else {
            "No results. Check the spelling or remove the search text.".into()
        };
    }
    if let Some(rule) = query
        .rules
        .iter()
        .find(|r| matches!(r, FilterRule::Date(_)))
    {
        return format!(
            "No matches in this date range ({}). Try a wider range.",
            rule.value_summary()
        );
    }
    if let Some(rule) = query.rules.last() {
        return format!(
            "No matches with all filters applied. Try removing {} ({}).",
            rule.field_label(),
            rule.value_summary()
        );
    }
    "No matches found.".into()
}

/// Compact, human-readable summary for a live natural-language filter chip.
fn live_rule_summary(rule: &FilterRule) -> String {
    let field = rule.field_label();
    let op = rule.op_label();
    let val = rule.value_summary();
    if matches!(rule, FilterRule::DecidedTeamOnly) {
        return val;
    }
    if matches!(rule, FilterRule::Overtime(_)) {
        return if matches!(rule, FilterRule::Overtime(true)) {
            "Overtime games".to_string()
        } else {
            "No overtime games".to_string()
        };
    }
    if matches!(rule, FilterRule::Date(_)) {
        return format!("{field}: {val}");
    }
    if op == "is" {
        format!("{field}: {val}")
    } else {
        format!("{field} {op} {val}")
    }
}

fn rule_facet(rule: &FilterRule) -> Option<HistoryFilterFacet> {
    use HistoryFilterFacet as F;
    Some(match rule {
        FilterRule::Date(_) => F::Date,
        FilterRule::Season { .. } => F::Season,
        FilterRule::Map { .. } => F::Map,
        FilterRule::Queue { .. } => F::Queue,
        FilterRule::Server { .. } => F::Server,
        FilterRule::Player { .. } => F::Player,
        FilterRule::Outcome { .. } => F::Outcome,
        FilterRule::Account { .. } => F::Account,
        FilterRule::Agent { relation, .. } => match relation {
            AgentRelation::Me => F::MyAgent,
            AgentRelation::Ally => F::AllyAgent,
            AgentRelation::Enemy => F::EnemyAgent,
            AgentRelation::Any => F::AnyAgent,
        },
        FilterRule::Dodge(_) => F::Dodge,
        FilterRule::Party { .. } => F::Party,
        FilterRule::Numeric { metric, .. } => match metric {
            NumericMetric::Kd => F::Kd,
            NumericMetric::Kills => F::Kills,
            NumericMetric::Deaths => F::Deaths,
            NumericMetric::Assists => F::Assists,
            NumericMetric::Rr => F::Rr,
            NumericMetric::ScoreDiff => F::ScoreDiff,
            NumericMetric::Acs
            | NumericMetric::HsPct
            | NumericMetric::Adr
            | NumericMetric::FirstBloods
            | NumericMetric::Aces
            | NumericMetric::DurationMins => return None,
        },
        FilterRule::Overtime(_) => F::Overtime,
        FilterRule::DecidedTeamOnly => return None,
    })
}

fn filter_chip(idx: usize, rule: &FilterRule, k: &Kit) -> El {
    let facet = rule_facet(rule);
    let mut value = el()
        .px(8.0)
        .h_full()
        .center_y()
        .key(format!("history-value-{idx}"));
    if let Some(facet) = facet {
        value = value
            .hover(k.c.hover)
            .focusable(true)
            .help("Edit filter value")
            .on_press(move |s: &mut AppState| {
                s.history_popover = Some(HistoryFilterStep::Edit(idx, facet));
                s.history_popover_search = TextEdit::default();
            })
            .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
                if ev.key != Key::Enter {
                    return false;
                }
                s.history_popover = Some(HistoryFilterStep::Edit(idx, facet));
                s.history_popover_search = TextEdit::default();
                true
            });
    }
    row()
        .key(format!("filter-chip-{idx}"))
        .h(26.0)
        .radius(k.radius.md)
        .fill(k.c.layer_02)
        .border(0.5, k.c.border_base)
        .clip_rounded(k.radius.md)
        .center_y()
        .child(
            el().px(9.0).h_full().center_y().child(
                text(rule.field_label())
                    .font(ui_style(k, 11.0))
                    .color(k.c.text_muted),
            ),
        )
        .child(divider_v(k))
        .child(
            row()
                .px(5.0)
                .h_full()
                .center_y()
                .hover(k.c.hover)
                .help("Click to toggle operator")
                .on_press(move |s: &mut AppState| s.toggle_history_rule_op(idx))
                .child(
                    text(rule.op_label())
                        .font(ui_style(k, 11.5))
                        .color(k.c.text_accent),
                ),
        )
        .child(divider_v(k))
        .child(
            value.child(
                text(rule.value_summary())
                    .max_w(200.0)
                    .truncate()
                    .font(ui_medium_style(k, 11.5))
                    .color(k.c.text_base),
            ),
        )
        .child(
            el().pr(3.0).h_full().center_y().child(
                IconButton::new(&oc_icons::CLOSE)
                    .control_size(ControlSize::Mini)
                    .variant(IconButtonVariant::GhostMuted)
                    .label(format!("Remove {} filter", rule.field_label()))
                    .on_press(move |s: &mut AppState| s.remove_history_rule(idx))
                    .build(k),
            ),
        )
}

pub fn build_history_filter_overlay(s: &AppState, k: &Kit, overlays: &mut Vec<El>) {
    if s.route != Route::MatchHistory || s.selected_recorded_match.is_some() {
        return;
    }
    let Some(step) = s.history_popover else {
        return;
    };

    let q = crate::fold_search(s.history_popover_search.text.trim());

    let mut first_facet: Option<HistoryFilterFacet> = None;
    let mut first_option: Option<FilterRule> = None;

    let body = match step {
        HistoryFilterStep::Views => views_menu(s, k),
        HistoryFilterStep::Facets => {
            let groups: &[(&str, &[HistoryFilterFacet])] = &[
                (
                    "Match",
                    &[
                        HistoryFilterFacet::Date,
                        HistoryFilterFacet::Season,
                        HistoryFilterFacet::Map,
                        HistoryFilterFacet::Queue,
                        HistoryFilterFacet::Outcome,
                        HistoryFilterFacet::Account,
                        HistoryFilterFacet::Server,
                    ],
                ),
                (
                    "Agents & Players",
                    &[
                        HistoryFilterFacet::Player,
                        HistoryFilterFacet::AnyAgent,
                        HistoryFilterFacet::MyAgent,
                        HistoryFilterFacet::AllyAgent,
                        HistoryFilterFacet::EnemyAgent,
                        HistoryFilterFacet::Dodge,
                        HistoryFilterFacet::Party,
                    ],
                ),
                (
                    "Performance",
                    &[
                        HistoryFilterFacet::Kd,
                        HistoryFilterFacet::Kills,
                        HistoryFilterFacet::Deaths,
                        HistoryFilterFacet::Assists,
                        HistoryFilterFacet::Rr,
                        HistoryFilterFacet::ScoreDiff,
                        HistoryFilterFacet::Overtime,
                    ],
                ),
            ];
            let mut list = col().gap(2.0).padding(6.0);
            for (group_name, facets) in groups {
                let visible: Vec<HistoryFilterFacet> = facets
                    .iter()
                    .copied()
                    .filter(|f| q.is_empty() || crate::fold_search(f.label()).contains(&q))
                    .collect();
                if visible.is_empty() {
                    continue;
                }
                if first_facet.is_none() {
                    first_facet = visible.first().copied();
                }
                list = list.child(
                    el().px(8.0).pt(6.0).pb(2.0).child(
                        text(*group_name)
                            .font(ui_medium_style(k, 11.0))
                            .color(k.c.text_faint),
                    ),
                );
                for facet in visible {
                    list = list.child(
                        row()
                            .h(28.0)
                            .px(8.0)
                            .radius(k.radius.sm)
                            .justify_between()
                            .center_y()
                            .focusable(true)
                            .hover(k.c.hover)
                            .on_press(move |s: &mut AppState| {
                                if facet == HistoryFilterFacet::Overtime {
                                    s.add_history_rule(FilterRule::Overtime(true));
                                } else {
                                    s.history_popover = Some(HistoryFilterStep::PickValues(facet));
                                    s.history_popover_search = TextEdit::default();
                                }
                            })
                            .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
                                if ev.key == Key::Enter
                                    || matches!(&ev.key, Key::Text(t) if t == " ")
                                {
                                    if facet == HistoryFilterFacet::Overtime {
                                        s.add_history_rule(FilterRule::Overtime(true));
                                    } else {
                                        s.history_popover =
                                            Some(HistoryFilterStep::PickValues(facet));
                                        s.history_popover_search = TextEdit::default();
                                    }
                                    return true;
                                }
                                false
                            })
                            .child(
                                text(facet.label())
                                    .font(ui_style(k, 12.5))
                                    .color(k.c.text_base),
                            ),
                    );
                }
            }
            list
        }
        HistoryFilterStep::PickValues(facet) | HistoryFilterStep::Edit(_, facet) => {
            let is_multi = matches!(
                facet,
                HistoryFilterFacet::Map
                    | HistoryFilterFacet::Queue
                    | HistoryFilterFacet::Server
                    | HistoryFilterFacet::Outcome
                    | HistoryFilterFacet::Account
                    | HistoryFilterFacet::MyAgent
                    | HistoryFilterFacet::AllyAgent
                    | HistoryFilterFacet::EnemyAgent
                    | HistoryFilterFacet::Party
            );
            let mut list = col().gap(2.0).padding(6.0);
            let back_btn = row()
                .h(28.0)
                .px(6.0)
                .gap(6.0)
                .center_y()
                .radius(k.radius.sm)
                .focusable(true)
                .hover(k.c.hover)
                .on_press(|s: &mut AppState| {
                    s.history_popover = Some(HistoryFilterStep::Facets);
                    s.history_popover_search = TextEdit::default();
                })
                .child(icon(&oc_icons::ARROW_LEFT, 13.0).color(k.c.text_muted))
                .child(
                    text(facet.label())
                        .font(ui_medium_style(k, 12.5))
                        .color(k.c.text_base),
                );
            let mut step_header = row().justify_between().center_y().child(back_btn);
            if is_multi {
                step_header = step_header.child(
                    Button::new("Done")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| {
                            s.history_popover = None;
                            s.history_popover_search = TextEdit::default();
                        })
                        .build(k),
                );
            }
            list = list.child(step_header);
            list = list.child(divider_h(k).my(4.0));

            let mut options = build_facet_options(s, facet, &q);
            if let Some(metric) = match facet {
                HistoryFilterFacet::Kd => Some(NumericMetric::Kd),
                HistoryFilterFacet::Kills => Some(NumericMetric::Kills),
                HistoryFilterFacet::Deaths => Some(NumericMetric::Deaths),
                HistoryFilterFacet::Assists => Some(NumericMetric::Assists),
                HistoryFilterFacet::Rr => Some(NumericMetric::Rr),
                HistoryFilterFacet::ScoreDiff => Some(NumericMetric::ScoreDiff),
                _ => None,
            } && let Ok(v) = q.parse::<f64>()
                && v.is_finite()
                && (metric == NumericMetric::Kd || v.fract() == 0.)
            {
                options = [CmpOp::Gte(v), CmpOp::Lte(v)]
                    .into_iter()
                    .map(|op| {
                        (
                            format!("{} {} {v}", metric.label(), op.op_label()),
                            FilterRule::Numeric { metric, op },
                        )
                    })
                    .collect();
            }
            if options.is_empty() {
                list = list.child(
                    el().px(8.0).py(6.0).child(
                        text(if facet == HistoryFilterFacet::Player {
                            "Type a player name or Riot ID."
                        } else {
                            "No matching options."
                        })
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_faint),
                    ),
                );
            } else {
                first_option = options.first().map(|(_, r)| r.clone());
                let domains = s.effective_history_domains();
                for (label, rule) in options {
                    let checked = s.is_history_rule_selected(&rule);
                    let live_count = domains.count_for_rule(&rule);
                    let rule_press = rule.clone();
                    let rule_key = rule.clone();
                    let mut right_meta = row().gap(6.0).center_y();
                    if let Some(cnt) = live_count {
                        right_meta = right_meta.child(
                            text(cnt.to_string())
                                .font(tabular_style(k, 11.0))
                                .color(k.c.text_faint),
                        );
                    }
                    if checked {
                        right_meta =
                            right_meta.child(icon(&oc_icons::CHECK, 13.0).color(k.c.text_accent));
                    }
                    let opt_row = row()
                        .h(28.0)
                        .px(8.0)
                        .radius(k.radius.sm)
                        .justify_between()
                        .center_y()
                        .focusable(true)
                        .hover(k.c.hover)
                        .on_press(move |s: &mut AppState| {
                            s.toggle_or_add_history_rule(rule_press.clone())
                        })
                        .on_key(move |s: &mut AppState, ev: &KeyEvent, _| {
                            if ev.key == Key::Enter || matches!(&ev.key, Key::Text(t) if t == " ") {
                                s.toggle_or_add_history_rule(rule_key.clone());
                                return true;
                            }
                            false
                        })
                        .child(
                            text(label)
                                .min_w(0.0)
                                .shrink()
                                .truncate()
                                .font(ui_style(k, 12.5))
                                .color(k.c.text_base),
                        )
                        .child(right_meta);
                    list = list.child(opt_row);
                }
            }
            list
        }
    };

    let content = col()
        .child(
            el().px(8.0).py(6.0).min_w(0.0).child(
                TextInput::new(&s.history_popover_search)
                    .label(if step == HistoryFilterStep::Views {
                        "View name"
                    } else {
                        "Search filters"
                    })
                    .width(None)
                    .placeholder(match step {
                        HistoryFilterStep::Views => "Name this view…",
                        HistoryFilterStep::PickValues(HistoryFilterFacet::Date)
                        | HistoryFilterStep::Edit(_, HistoryFilterFacet::Date) => {
                            "2026-12-15 or 2026-12-01..2026-12-20"
                        }
                        _ => "Search…",
                    })
                    .on_edit(|s: &mut AppState| &mut s.history_popover_search)
                    .on_submit(move |s: &mut AppState, _| {
                        if step == HistoryFilterStep::Views {
                            s.save_history_view();
                            return;
                        }
                        if let Some(facet) = first_facet {
                            if facet == HistoryFilterFacet::Overtime {
                                s.add_history_rule(FilterRule::Overtime(true));
                            } else {
                                s.history_popover = Some(HistoryFilterStep::PickValues(facet));
                                s.history_popover_search = TextEdit::default();
                            }
                        } else if let Some(rule) = &first_option {
                            s.toggle_or_add_history_rule(rule.clone());
                        }
                    })
                    .build(k)
                    .key("search-history-picker"),
            ),
        )
        .child(divider_h(k))
        .child(
            col()
                .key("history-popover-scroll")
                .max_h(280.0)
                .scroll(ScrollSpec::default())
                .child(body)
                .scroll_bar(k),
        );

    let (id, anchor) = match step {
        HistoryFilterStep::Views => ("history-views", "history-views-btn".to_string()),
        HistoryFilterStep::Edit(idx, _) => ("history-edit", format!("history-value-{idx}")),
        _ => ("history-add-filter", "add-filter-btn".to_string()),
    };
    Popover::new(id)
        .anchor_key(anchor)
        .boundary("orb-panel")
        .placement(Placement::BottomStart)
        .padding(0.0)
        .width(260.0)
        .open(true)
        .on_close(|s: &mut AppState| {
            s.history_popover = None;
            s.history_popover_search = TextEdit::default();
        })
        .child(content)
        .build_overlay(k, overlays);
}

fn build_facet_options(
    s: &AppState,
    facet: HistoryFilterFacet,
    q: &str,
) -> Vec<(String, FilterRule)> {
    let matches_q = |label: &str| q.is_empty() || crate::fold_search(label).contains(q);
    match facet {
        HistoryFilterFacet::Date => {
            let mut out = Vec::new();
            if let Some(custom) = crate::filter::parse_custom_date_input(q) {
                let lbl = custom.label();
                out.push((format!("Custom: {lbl}"), FilterRule::Date(custom)));
            }
            for (l, df) in [
                ("Today", crate::filter::parse_custom_date_input("today")),
                ("Last 24 hours", Some(DateFilter::LastDays(1))),
                ("Last 7 days", Some(DateFilter::LastDays(7))),
                ("Last 30 days", Some(DateFilter::LastDays(30))),
                ("Last 90 days", Some(DateFilter::LastDays(90))),
            ] {
                if let Some(df) = df
                    && matches_q(l)
                {
                    out.push((l.to_string(), FilterRule::Date(df)));
                }
            }
            out
        }
        HistoryFilterFacet::Season => {
            let domains = s.effective_history_domains();
            let mut seasons: Vec<(String, String, usize)> = domains
                .seasons
                .iter()
                .map(|id| {
                    let label = s.catalog.season_name(id).unwrap_or(id.as_str()).to_string();
                    let cnt = domains
                        .season_counts
                        .get(&id.to_ascii_lowercase())
                        .copied()
                        .unwrap_or(0);
                    (id.clone(), label, cnt)
                })
                .filter(|(_, label, _)| matches_q(label))
                .collect();
            seasons.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
            seasons
                .into_iter()
                .map(|(id, label, _)| {
                    (
                        label.clone(),
                        FilterRule::Season {
                            op: SetOp::IsAnyOf,
                            season_ids: vec![id],
                            labels: vec![label],
                        },
                    )
                })
                .collect()
        }
        HistoryFilterFacet::Queue => {
            let known = [
                ("Competitive", "competitive"),
                ("Unrated", "unrated"),
                ("Swiftplay", "swiftplay"),
                ("Spike Rush", "spikerush"),
                ("Deathmatch", "deathmatch"),
                ("Team Deathmatch", "hurm"),
                ("Premier", "premier"),
            ];
            let extra: std::collections::BTreeSet<_> = s
                .history_domains
                .queues
                .iter()
                .chain(s.recorded_matches.iter().map(|m| &m.queue_id))
                .map(String::as_str)
                .filter(|id| {
                    !id.is_empty() && !known.iter().any(|(_, v)| v.eq_ignore_ascii_case(id))
                })
                .collect();
            known
                .into_iter()
                .chain(extra.into_iter().map(|id| (id, id)))
                .filter(|(l, _)| matches_q(l))
                .map(|(l, id)| {
                    (
                        l.to_string(),
                        FilterRule::Queue {
                            op: SetOp::IsAnyOf,
                            queue_ids: vec![id.to_string()],
                            labels: vec![l.to_string()],
                        },
                    )
                })
                .collect()
        }
        HistoryFilterFacet::Outcome => [
            ("Win", MatchOutcome::Win),
            ("Loss", MatchOutcome::Loss),
            ("Draw", MatchOutcome::Draw),
            ("Remake", MatchOutcome::Remake),
        ]
        .into_iter()
        .filter(|(l, _)| matches_q(l))
        .map(|(l, o)| {
            (
                l.to_string(),
                FilterRule::Outcome {
                    op: SetOp::IsAnyOf,
                    outcomes: vec![o],
                },
            )
        })
        .collect(),
        HistoryFilterFacet::Map => {
            let mut maps: Vec<(String, String)> = s
                .catalog
                .maps_by_url
                .iter()
                .map(|(url, a)| (a.display_name.clone(), url.clone()))
                .collect();
            for id in s
                .history_domains
                .maps
                .iter()
                .chain(s.recorded_matches.iter().map(|m| &m.map_id))
            {
                if id.is_empty() {
                    continue;
                }
                let name = s.resolve_map_name(id).unwrap_or_else(|| id.clone());
                if !maps.iter().any(|(n, _)| n == &name) {
                    maps.push((name, id.clone()));
                }
            }
            maps.sort_by(|a, b| a.0.cmp(&b.0));
            maps.into_iter()
                .filter(|(n, _)| matches_q(n))
                .map(|(name, id)| {
                    (
                        name.clone(),
                        FilterRule::Map {
                            op: SetOp::IsAnyOf,
                            map_ids: vec![id],
                            labels: vec![name],
                        },
                    )
                })
                .collect()
        }
        HistoryFilterFacet::Account => {
            let mut accs: Vec<String> = s
                .history_domains
                .accounts
                .iter()
                .filter(|v| !v.is_empty())
                .cloned()
                .collect();
            for rec in &s.recorded_matches {
                if !rec.self_riot_id.is_empty() && !accs.contains(&rec.self_riot_id) {
                    accs.push(rec.self_riot_id.clone());
                }
            }
            for a in &s.saved_accounts {
                let id = a.riot_id();
                if !id.is_empty() && !accs.contains(&id) {
                    accs.push(id);
                }
            }
            accs.into_iter()
                .filter(|n| matches_q(n))
                .map(|acc| {
                    (
                        acc.clone(),
                        FilterRule::Account {
                            op: SetOp::IsAnyOf,
                            accounts: vec![acc],
                        },
                    )
                })
                .collect()
        }
        HistoryFilterFacet::AnyAgent
        | HistoryFilterFacet::MyAgent
        | HistoryFilterFacet::AllyAgent
        | HistoryFilterFacet::EnemyAgent => {
            let rel = match facet {
                HistoryFilterFacet::AnyAgent => AgentRelation::Any,
                HistoryFilterFacet::MyAgent => AgentRelation::Me,
                HistoryFilterFacet::AllyAgent => AgentRelation::Ally,
                _ => AgentRelation::Enemy,
            };
            let mut agents: Vec<(String, String)> = s
                .catalog
                .agents
                .iter()
                .map(|(id, a)| (a.display_name.clone(), id.clone()))
                .collect();
            agents.sort_by(|a, b| a.0.cmp(&b.0));
            agents
                .into_iter()
                .filter(|(n, _)| matches_q(n))
                .map(|(name, id)| {
                    (
                        name.clone(),
                        FilterRule::Agent {
                            relation: rel,
                            op: SetOp::IsAnyOf,
                            agent_ids: vec![id],
                            labels: vec![name],
                        },
                    )
                })
                .collect()
        }
        HistoryFilterFacet::Dodge => [
            DodgeFilter::AnyDodged,
            DodgeFilter::AllyDodged,
            DodgeFilter::EnemyDodged,
            DodgeFilter::NoneDodged,
        ]
        .into_iter()
        .filter(|d| matches_q(d.label()))
        .map(|d| (d.label().to_string(), FilterRule::Dodge(d)))
        .collect(),
        HistoryFilterFacet::Party => [
            PartyBucket::Solo,
            PartyBucket::Duo,
            PartyBucket::Trio,
            PartyBucket::FiveStack,
            PartyBucket::AnyStack,
        ]
        .into_iter()
        .filter(|b| matches_q(b.label()))
        .map(|b| {
            (
                b.label().to_string(),
                FilterRule::Party {
                    op: SetOp::IsAnyOf,
                    buckets: vec![b],
                },
            )
        })
        .collect(),
        HistoryFilterFacet::Kd => [
            ("K/D >= 1.0", CmpOp::Gte(1.0)),
            ("K/D >= 1.5", CmpOp::Gte(1.5)),
            ("K/D >= 2.0", CmpOp::Gte(2.0)),
            ("K/D <= 0.8", CmpOp::Lte(0.8)),
        ]
        .into_iter()
        .filter(|(l, _)| matches_q(l))
        .map(|(l, op)| {
            (
                l.to_string(),
                FilterRule::Numeric {
                    metric: NumericMetric::Kd,
                    op,
                },
            )
        })
        .collect(),
        HistoryFilterFacet::Kills => [
            ("Kills >= 20", CmpOp::Gte(20.0)),
            ("Kills >= 25", CmpOp::Gte(25.0)),
            ("Kills >= 30", CmpOp::Gte(30.0)),
        ]
        .into_iter()
        .filter(|(l, _)| matches_q(l))
        .map(|(l, op)| {
            (
                l.to_string(),
                FilterRule::Numeric {
                    metric: NumericMetric::Kills,
                    op,
                },
            )
        })
        .collect(),
        HistoryFilterFacet::ScoreDiff => [
            ("Stomp (diff >= 5)", CmpOp::Gte(5.0)),
            ("Close game (diff <= 2)", CmpOp::Lte(2.0)),
        ]
        .into_iter()
        .filter(|(l, _)| matches_q(l))
        .map(|(l, op)| {
            (
                l.to_string(),
                FilterRule::Numeric {
                    metric: NumericMetric::ScoreDiff,
                    op,
                },
            )
        })
        .collect(),
        HistoryFilterFacet::Player => {
            use crate::filter::PlayerRelation;
            let name = s.history_popover_search.text.trim();
            if name.is_empty() {
                return vec![];
            }
            [
                PlayerRelation::Any,
                PlayerRelation::WithAlly,
                PlayerRelation::AgainstEnemy,
            ]
            .into_iter()
            .map(|relation| {
                (
                    format!("{} · {name}", relation.label()),
                    FilterRule::Player {
                        relation,
                        query: name.into(),
                    },
                )
            })
            .collect()
        }
        HistoryFilterFacet::Server => {
            let mut servers: std::collections::BTreeSet<_> = s
                .recorded_matches
                .iter()
                .map(|m| m.server_label.clone())
                .chain(s.history_domains.servers.iter().cloned())
                .filter(|v| !v.is_empty() && matches_q(v))
                .collect();
            if !q.is_empty() && !servers.iter().any(|v| v.eq_ignore_ascii_case(q)) {
                servers.insert(q.into());
            }
            servers
                .into_iter()
                .map(|server| {
                    (
                        server.clone(),
                        FilterRule::Server {
                            op: SetOp::IsAnyOf,
                            servers: vec![server],
                        },
                    )
                })
                .collect()
        }
        HistoryFilterFacet::Deaths | HistoryFilterFacet::Assists | HistoryFilterFacet::Rr => {
            let metric = match facet {
                HistoryFilterFacet::Deaths => NumericMetric::Deaths,
                HistoryFilterFacet::Assists => NumericMetric::Assists,
                _ => NumericMetric::Rr,
            };
            [5., 10., 15., 20.]
                .into_iter()
                .flat_map(|v| [CmpOp::Gte(v), CmpOp::Lte(v)])
                .map(|op| {
                    (
                        format!("{} {} {}", metric.label(), op.op_label(), op.value()),
                        FilterRule::Numeric { metric, op },
                    )
                })
                .filter(|(label, _)| matches_q(label))
                .collect()
        }
        HistoryFilterFacet::Overtime => vec![
            (
                "Overtime (26+ rounds)".to_string(),
                FilterRule::Overtime(true),
            ),
            ("No overtime".to_string(), FilterRule::Overtime(false)),
        ],
    }
}

fn recorded_outcome_mark(outcome: MatchOutcome, finalized: bool, k: &Kit) -> Option<El> {
    use crate::ui::theme::{ICON_DRAW, ICON_LOSS, ICON_WIN};

    if !finalized {
        return None;
    }
    let tint = outcome_accent_color(outcome, finalized, k);
    let (glyph, label) = match outcome {
        MatchOutcome::Win => (&ICON_WIN, "Win"),
        MatchOutcome::Loss => (&ICON_LOSS, "Loss"),
        MatchOutcome::Draw => (&ICON_DRAW, "Draw"),
        MatchOutcome::Remake => return None,
        MatchOutcome::Unknown => return None,
    };
    Some(icon(glyph, 14.0).color(tint).role("img").label(label))
}

/// Stats-first full-width Match History row:
/// `[Agent 32] [K/D/A 100] [Outcome + Score 72] [Map + Queue/Time 196] ... [Account 132]`
fn recorded_match_row(s: &AppState, rec: &RecordedMatch, now_ts: i64, k: &Kit) -> El {
    let map_name = s
        .resolve_map_name(&rec.map_id)
        .unwrap_or_else(|| "Unknown".to_string());
    let q_label = queue_label(s, rec);
    let rel_time = format_relative_time(rec.started_at, now_ts);
    let subline = if q_label.is_empty() {
        rel_time
    } else {
        format!("{q_label} · {rel_time}")
    };

    let outcome_color = outcome_accent_color(rec.outcome, rec.finalized, k);

    let score_str = if rec.is_ffa || !rec.finalized {
        String::new()
    } else if rec.queue_id.eq_ignore_ascii_case("Custom Game")
        && matches!(rec.outcome, MatchOutcome::Unknown | MatchOutcome::Remake)
        && (rec.ally_rounds, rec.enemy_rounds) == (Some(0), Some(0))
    {
        "No result".to_string()
    } else if rec.outcome == MatchOutcome::Remake {
        "Remake".to_string()
    } else {
        match (rec.ally_rounds, rec.enemy_rounds) {
            (Some(a), Some(e)) => format!("{a}–{e}"),
            _ => "—".to_string(),
        }
    };

    let kda_str = match (rec.self_kills, rec.self_deaths, rec.self_assists) {
        (Some(ki), Some(de), Some(asst)) => format!("{ki} / {de} / {asst}"),
        _ if !rec.finalized => "Pending".to_string(),
        _ => "—".to_string(),
    };

    let account_str = if rec.self_riot_id.is_empty() {
        "—".to_string()
    } else {
        rec.self_riot_id.clone()
    };

    let mut score_top = row().gap(6.0).center_y();
    if let Some(mark) = recorded_outcome_mark(rec.outcome, rec.finalized, k) {
        score_top = score_top.child(mark);
    }
    if !score_str.is_empty() {
        score_top = score_top.child(
            text(score_str)
                .font(tabular_style(k, 13.0))
                .color(outcome_color),
        );
    } else if rec.finalized && rec.is_ffa {
        score_top = score_top.child(text("DM").font(ui_style(k, 11.5)).color(k.c.text_faint));
    }

    let rr_line = if rec.finalized
        && !rec.is_ffa
        && rec.queue_id.eq_ignore_ascii_case("competitive")
        && matches!(
            rec.outcome,
            MatchOutcome::Win | MatchOutcome::Loss | MatchOutcome::Draw
        ) {
        rec.self_rr_delta.map(|rr| {
            let (txt, col) = crate::ui::theme::format_rr_delta(rr, k);
            text(txt).font(tabular_style(k, 11.5)).color(col)
        })
    } else {
        None
    };

    let score_cell = if let Some(rr_el) = rr_line {
        col().w(72.0).gap(1.0).child(score_top).child(rr_el)
    } else {
        el().w(72.0).center_y().child(score_top)
    };

    let leading = row()
        .gap(8.0)
        .center_y()
        .child(el().w(32.0).center_y().child(agent_portrait(
            k,
            s.agent_image(&rec.self_agent_id),
            30.0,
        )))
        .child(
            el().w(100.0)
                .child(
                    text(kda_str)
                        .font(tabular_style(k, 13.0))
                        .color(if rec.finalized {
                            k.c.text_base
                        } else {
                            k.c.text_faint
                        }),
                ),
        )
        .child(score_cell)
        .child(
            col()
                .w(196.0)
                .gap(1.0)
                .child(
                    text(map_name)
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .font(ui_medium_style(k, 13.0))
                        .color(k.c.text_base),
                )
                .child(
                    text(subline)
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .font(ui_style(k, 11.0))
                        .color(k.c.text_muted),
                ),
        );

    let key = match_key(rec);
    let key_press = key.clone();

    row()
        .key(format!("rec-match-{key}"))
        .h(52.0)
        .px(12.0)
        .gap(8.0)
        .justify_between()
        .center_y()
        .hover(k.c.hover)
        .on_press(move |s: &mut AppState| {
            s.selected_recorded_match = Some(key_press.clone());
        })
        .child(leading)
        .child(
            el().w(132.0).child(
                text(account_str)
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_muted),
            ),
        )
}

fn view_match_detail(s: &AppState, rec: &RecordedMatch, k: &Kit, m: DensityMetrics) -> El {
    let active_players: Vec<&RecordedMatchPlayer> = rec
        .players
        .iter()
        .filter(|p| p.role == ParticipantRole::Player)
        .collect();
    let party_groups = compute_party_groups(
        active_players
            .iter()
            .map(|p| (p.puuid.as_str(), p.party_id.as_deref())),
    );

    let mut roster_card = col()
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .clip_soft(0.0);

    if active_players.is_empty() {
        roster_card = roster_card.padding(m.page_inset).child(
            text("Roster snapshot unavailable for this recorded match.")
                .font(ui_style(k, 13.0))
                .color(k.c.text_muted),
        );
    } else if rec.is_ffa {
        roster_card = roster_card
            .child(plain_header(
                &format!("Players ({})", active_players.len()),
                k,
                m,
            ))
            .child(detail_columns_header(k, m));
        for (idx, p) in active_players.iter().enumerate() {
            if idx > 0 {
                roster_card = roster_card.child(divider_h(k).mx(m.cell_inset));
            }
            let party = party_groups.get(&p.puuid.to_ascii_lowercase()).copied();
            roster_card = roster_card.child(detail_player_row(s, p, party, k, m));
        }
    } else {
        let ally_side = rec.self_team;
        let enemy_side = match ally_side {
            TeamSide::Blue => TeamSide::Red,
            TeamSide::Red => TeamSide::Blue,
            TeamSide::Unknown => TeamSide::Blue,
        };
        let allies: Vec<&RecordedMatchPlayer> = active_players
            .iter()
            .copied()
            .filter(|p| p.team == ally_side)
            .collect();
        let enemies: Vec<&RecordedMatchPlayer> = active_players
            .iter()
            .copied()
            .filter(|p| p.team != ally_side)
            .collect();

        roster_card = roster_card
            .child(team_header(
                &format!("Allies · {} ({})", ally_side.label(), allies.len()),
                ally_side,
                k,
                m,
            ))
            .child(detail_columns_header(k, m));
        for (idx, p) in allies.iter().enumerate() {
            if idx > 0 {
                roster_card = roster_card.child(divider_h(k).mx(m.cell_inset));
            }
            let party = party_groups.get(&p.puuid.to_ascii_lowercase()).copied();
            roster_card = roster_card.child(detail_player_row(s, p, party, k, m));
        }

        if !enemies.is_empty() {
            roster_card = roster_card
                .child(divider_h(k))
                .child(team_header(
                    &format!("Enemies · {} ({})", enemy_side.label(), enemies.len()),
                    enemy_side,
                    k,
                    m,
                ))
                .child(detail_columns_header(k, m));
            for (idx, p) in enemies.iter().enumerate() {
                if idx > 0 {
                    roster_card = roster_card.child(divider_h(k).mx(m.cell_inset));
                }
                let party = party_groups.get(&p.puuid.to_ascii_lowercase()).copied();
                roster_card = roster_card.child(detail_player_row(s, p, party, k, m));
            }
        }
    }

    col()
        .key("match-detail-scroll")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .padding(m.page_inset)
        .child(roster_card)
        .scroll_bar(k)
}

fn format_avg_kd(avg_kd: Option<f64>) -> String {
    avg_kd
        .map(|v| format!("{v:.2}"))
        .unwrap_or_else(|| "—".to_string())
}

fn insights_ledger_card<T>(
    items: &[T],
    expanded: bool,
    sep_prefix: &str,
    meta: impl Fn(&T) -> (&str, usize),
    k: &Kit,
    m: DensityMetrics,
    mut make_props: impl FnMut(&T, bool) -> InsightsLedgerRowProps,
) -> (El, bool) {
    let show_count = if expanded {
        items.len()
    } else {
        items.len().min(3)
    };
    let mut rows_card = super::theme::surface_card_col(k).clip_soft(0.0);
    let mut any_small = false;
    for (idx, item) in items.iter().take(show_count).enumerate() {
        let (id, games) = meta(item);
        if idx > 0 {
            rows_card = rows_card.child(
                divider_h(k)
                    .key(format!("{sep_prefix}{id}"))
                    .mx(m.cell_inset),
            );
        }
        let small = games < 3;
        any_small |= small;
        rows_card = rows_card.child(insights_ledger_row(make_props(item, small), k, m));
    }
    (rows_card, any_small)
}

fn plain_header(title: &str, k: &Kit, m: DensityMetrics) -> El {
    super::theme::plain_section_header(title, k, m)
}

fn team_header(title: &str, side: TeamSide, k: &Kit, m: DensityMetrics) -> El {
    let accent = match side {
        TeamSide::Blue => blue_team(),
        TeamSide::Red => red_team(),
        TeamSide::Unknown => k.c.border_strong,
    };
    row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(8.0)
        .center_y()
        .fill(k.c.layer_02)
        .child(el().w(3.0).h(12.0).radius(1.5).fill(accent))
        .child(
            text(title)
                .font(ui_medium_style(k, 12.0))
                .color(k.c.text_muted),
        )
}

fn detail_columns_header(k: &Kit, m: DensityMetrics) -> El {
    row()
        .h(28.0)
        .px(m.cell_inset)
        .gap(6.0)
        .center_y()
        .child(
            el().w(36.0)
                .child(text("Agent").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().grow(1.0)
                .min_w(200.0)
                .child(text("Player").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(110.0)
                .child(text("Rank").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
        .child(
            el().w(100.0)
                .child(text("K/D/A").font(ui_style(k, 11.0)).color(k.c.text_faint)),
        )
}

fn detail_player_row(
    s: &AppState,
    p: &RecordedMatchPlayer,
    party: Option<(u8, usize)>,
    k: &Kit,
    m: DensityMetrics,
) -> El {
    let selected = s
        .inspector
        .as_ref()
        .is_some_and(|ins| ins.puuid.eq_ignore_ascii_case(&p.puuid));

    let agent_name = s.resolve_agent_name(&p.character_id);
    // Fall back to in-memory `all_players` directory (zero DB I/O in `view()`) for older snapshots
    // recorded before `NamesResolved` arrived.
    let resolved_riot_id = s.player_name(&p.puuid, p.riot_id.clone());
    let proj = ProjectedIdentity::project(
        resolved_riot_id.as_deref(),
        agent_name.as_deref(),
        p.incognito,
        p.account_level,
        p.hide_account_level,
        s.masks_current_view(),
    );

    let mut name_row = row()
        .grow(1.0)
        .min_w(200.0)
        .gap(6.0)
        .center_y()
        .child(super::theme::projected_name_label(&proj, 5.0, k));
    if p.is_self {
        name_row = name_row.child(text("You").font(ui_style(k, 11.0)).color(k.c.text_accent));
    }
    if let Some((group, size)) = party {
        name_row = name_row.child(party_badge(k, group, size));
    }

    let rank_cell = super::theme::rank_tier_cell(s, p.recorded_tier, k, m);

    let kda_str = match (p.kills, p.deaths, p.assists) {
        (Some(ki), Some(de), Some(asst)) => format!("{ki} / {de} / {asst}"),
        _ => "—".to_string(),
    };

    let puuid = p.puuid.clone();
    let mut row_el = row()
        .key(format!("detail-player-{}", p.puuid))
        .min_h(m.roster_row_h)
        .px(m.cell_inset)
        .py(5.0)
        .gap(6.0)
        .center_y()
        .fill(if selected {
            selected_row_bg(k)
        } else {
            Color::TRANSPARENT
        })
        .on_press(move |s: &mut AppState| s.open_inspector(puuid.clone()))
        .child(el().w(36.0).center_y().child(agent_portrait(
            k,
            s.agent_image(&p.character_id),
            m.portrait_size,
        )))
        .child(name_row)
        .child(rank_cell)
        .child(
            el().w(100.0).child(
                text(kda_str)
                    .font(tabular_style(k, 12.0))
                    .color(k.c.text_muted),
            ),
        );
    if !selected {
        row_el = row_el.hover(k.c.hover);
    }
    row_el
}

pub(super) fn queue_label(s: &AppState, rec: &RecordedMatch) -> String {
    let resolved = s.catalog.queue_display_name(&rec.queue_id, "", false);
    if !resolved.is_empty() {
        resolved
    } else if rec.is_ffa {
        "Deathmatch".to_string()
    } else if !rec.queue_id.is_empty() {
        rec.queue_id.clone()
    } else {
        String::new()
    }
}

fn format_relative_time(ts: i64, now: i64) -> String {
    let diff = (now - ts).max(0);
    if diff < 60 {
        "Just now".to_string()
    } else if diff < 3_600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3_600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}
