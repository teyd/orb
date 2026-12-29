# Spot | Live roster and recorded match history

All sizes are logical pixels. Compact is the reference density.
Keep the 188 sidebar, 8 top/right/bottom margins, 46 panel header and 0.5 divider.
The 440 Player Inspector and its 0.5 divider share the body beneath the header.
Live Match, history list and detail fill the route between its page insets.

## Live Match

In `src/ui/live_match.rs`, remove `.max_w(648.0)` from `view_pregame` and `view_ingame`.
Use `col().gap(m.group_gap)` inside the existing padded scroll view. Stretch the 76 banner,
team headers, roster backgrounds, dividers and row hit targets to the same full width.
Keep waiting and menu layouts unchanged. Allow vertical scrolling for extra participants.

Share these fixed widths between `roster_header_row` and `roster_player_row` for every team.
Use `row().px(m.cell_inset).gap(6.0).center_y()` and `.w(...)` on each cell.
Measure x from the row's left edge. Comfortable adds 2 to each Compact x.

| Column | Width | Compact x | Content |
| --- | ---: | ---: | --- |
| Agent | 36 | 10 | 30 portrait, 32 Comfortable, retain pregame lock state |
| Player | 220 | 52 | Projected Riot ID and identity markers |
| Current rank | 110 | 278 | Tier icon, 4 gap, 12 tier name |
| RR | 32 | 394 | 12 tabular |
| Peak rank | 106 | 432 | Tier icon, 4 gap, 11.5 muted tier name |
| Lvl | 32 | 544 | 12 tabular, projected level |

Keep tier icons at 22 or 24 by density. Truncate tier text within the remaining cell.
Keep 28 section and column headers, minimum `m.roster_row_h` (44 Compact) and 0.5 rules.
Leave surplus after Lvl. Never distribute it between columns or grow the Player cell.
If a Dodge note is allowed, use only the trailing space after an 8 gap. Omit it when tight.

Inside Player, reserve the muted 12 tag, You, eye slash and 14 flag when applicable.
Join name and tag without a gap. Use `text(name).min_w(0.0).shrink().truncate()`
on the 13 medium name inside a width-constrained row. Keep short names next to their tag.
Apply the same ellipsis to untagged and masked names. Show the full permitted ID in Inspector.
Project identities before layout, filtering, tooltips and accessibility labels on both routes.

### Width checks

- Fixed cells total 536. Five gaps add 30. Side insets add 20 Compact or 24 Comfortable.
- At 1280, reserve 1 for panel borders. Compact has 1280 − 188 − 8 − 1 − 32 = 1051.
- Opening Inspector leaves 610.5 Compact or 594.5 Comfortable. Rows need 586 or 590.
- Reserve another 1 for roster borders. Current rank stays at x278 Compact in both states.
- If the padded route would fall below 587 Compact or 591 Comfortable with Inspector,
  show Inspector alone in the body until dismissed. Preserve the underlying route and scroll.

## Hex selection

Keep `bg_deep` #080808, `bg_base` #121212, `layer_01` #161616 and `layer_02` #1C1C1F.
Use `text_base` for active labels and `text_muted` for inactive labels.
Sidebar and Settings selections use `k.c.pressed` over a transparent resting fill.
Keep 34 Compact navigation height, `k.radius.lg` and medium active labels. No rail or logo.
Match Inspector selection by PUUID. Use `selected_row_bg(k)` from `k.c.layer_03` (#242429).
Apply `k.c.hover` only to inactive rows. Retain focus indication. Closing clears selection.

## Match History

Keep `Route::MatchHistory` below Live Match. Preserve Players for encounters and rename history.
Record games observed in progress, including mid-match joins. Exclude unrelated cache lookups.
Persist pending references by `(match_id, self_puuid)` in `data.db`. Reuse them on reconnect,
retry on restart and finalize from immutable `match_cache`. Retain all accounts across sign-outs
and history depth changes. Read summaries off-thread, newest start first, breaking ties by key.
Load full payloads on demand. Pending matches remain selectable.

### List and filters

In `src/ui/match_history.rs`, remove `.max_w(820.0)` from `view_match_list`.
Keep the toolbar above `match-history-scroll` with `m.page_inset` and `m.group_gap`.
Use 32 high controls with 8 gaps. Reserve 148 for the latest ten filtered known results,
144 for All accounts and 112 for All queues. Use Neutral buttons with single-select menus.
Give remaining space to `TextInput::new(&s.history_search_edit)` with its own `on_edit`.
Start empty. Match map or visible Riot ID case-insensitively. Combine filters with AND.
Reset scroll on filter changes. Keep filters and scroll when returning from detail.

Use one full-width `layer_01` card with `k.radius.lg` and muted 0.5 rules.
Inside the scroll viewport use `El::virtual_rows` with `match_key(rec)` and a 52 row estimate.
Build `recorded_match_row` as a full-width press target including its rule. Center vertically.
Use five 8 gaps and 10 right padding. The first child touches the left edge.

| Reading order | Width | Content |
| --- | ---: | --- |
| Outcome | 3 | Square-ended vertical bar, 36 high |
| Agent | 32 | 30 self portrait with accessible agent name |
| K/D/A | 100 | 13 tabular, primary text, e.g. 21 / 14 / 7 |
| Score | 64 | 13 tabular, own side first, e.g. 13–9 |
| Match | 196 | 13 medium map above 11 muted queue · relative time |
| Account | 132 | 12 muted recorded Riot ID, truncate name before tag |

The row needs 577. Use `.justify_between()` only between the fixed leading group through
Match and Account, with at least 8 between them. Keep all other gaps constant.
Truncate queue before time. Show exact local time on hover. Keep map art exclusive to detail.
Use `el().w(3.0).h(36.0).fill(color)` with `k.c.success.fg` for wins, `k.c.danger.fg`
for losses, `Color::srgb(0x819BC0)` for draws and `k.c.text_faint` for pending or unknown.
Include the outcome in the accessible row label. Remove history chips, thumbnails and badges.
Show Pending in K/D/A until finalized. Use — for missing values and leave FFA score space empty.
Press or Enter sets `s.selected_recorded_match = Some(match_key(rec))`.

With no recordings show “No matches recorded yet. Keep Spot open while you play.”
With no results show “No matches fit these filters.” and a Ghost Clear filters button.
On read failure show “Couldn’t load match history.” and a Neutral Retry button.

### Detail navigation

Follow Hex's `pane_header` in `anomalyco/hex/src/rune_ui/sidebar.rs`.
In `src/ui/mod.rs`, let `view_panel_header` and `view_match_history` share one lookup by
`selected_recorded_match` and `match_key` on the history route. A missing record shows the
list and its normal Match History title. Leave other routes unchanged.

For detail, replace the route title and phase context inside the existing fixed `spot-header`.
Import `IconButton` and `IconButtonVariant` from `rune_kit`. Put this first in the left group.

```rust
IconButton::new(&oc_icons::CHEVRON_LEFT)
    .variant(IconButtonVariant::GhostMuted)
    .label("Back to Match History")
    .on_press(|s: &mut SpotApp| s.selected_recorded_match = None)
    .build(k)
```

After an 8 gap show “Ascent · Competitive · Dec 29, 14:10” using local start time.
Use 15 medium map and muted 12 metadata. Truncate the title before the right group.
Right-align plain outcome text and 14 tabular score. Omit score for FFA or missing rounds.

In `src/ui/match_history.rs`, remove `header_bar`, the body Back button and the width cap
from `view_match_detail`. Start `match-detail-scroll` with a full-width 64 decorative strip
only when map art exists. Use `.pixels_fit(img.pixels(), SurfaceFit::Fill)`, rounded clipping
and a full-size child filled with `Color::srgb(0x09090B).alpha(0.68)`. Never repeat the title.
Follow with the full-width roster using Live insets and gaps. Fix Agent at 36, Player at 220,
recorded Rank at 110 and K/D/A at 100. Show — for unavailable rank. Mark recorded self as You.
Group Allies then Enemies by recorded team, or Players for FFA. Retain the empty roster message.
Player presses open Inspector over detail. Escape dismisses edits, then Inspector, then detail.
