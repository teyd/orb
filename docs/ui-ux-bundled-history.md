# Spot | Live roster and recorded match history

All dimensions are logical pixels. Compact is the reference density.
Keep the 188 sidebar, 8 top/right/bottom panel margins, 46 panel header and 0.5 divider.
Keep the 440 Player Inspector and its 0.5 divider in the existing panel body.

## Live Match

In view_pregame and view_ingame, left-align one col().max_w(648.0).gap(m.group_gap).
Stretch the banner and roster to that same width inside the padded route scroll view.
Keep waiting and menu layouts unchanged. Leave spare room after the group on the panel.
Use the same cell builder in roster_header_row and roster_player_row for both teams.

| Compact cell | Width | Left edge from group origin |
| --- | ---: | ---: |
| Agent | 36 | 10 |
| Player | 240 maximum | 54 |
| Current rank | 126 | 62 + Player |
| RR | 40 | 196 + Player |
| Peak | 112 | 244 + Player |
| Lvl | 34 | 364 + Player |

Use row().px(m.cell_inset).gap(8.0).center_y() with five gaps and no spacer.
Fixed cells total 348. Compact adds 20 padding and 40 gaps, leaving width minus 408.
Only Player uses el().grow(1.0).min_w(0.0) inside the capped group.
Reserve 1 px for both panel borders in the following conservative sizing calculations.

- Closed at 1280, available = 1280 - 188 - 8 - 1 - 32 = 1051. Use 648.
- Open at 1280, available = 1051 - 440.5 = 610.5. Use 610.5 with Player 202.5.
- Current rank starts at x302 closed and x264.5 open, relative to the group.
- Comfortable uses 24 page and 12 cell insets. Open width 594.5 leaves Player 182.5.
- If the remaining padded route would be under 580, replace the route body with the
  Inspector while open. Keep the route mounted or save its scroll position for return.

~~~text
1280 x 800, compact, closed (schematic)
| sidebar | [ Ascent / Competitive                                                  ]   panel space   |
|         | [ Allies (5)                                                            ]                 |
|         | [ A    Player                Current rank  RR  Peak         Lvl         ]                 |
|         | [ J    Nova#EUW              Diamond 2     62  Ascendant 1   98         ]                 |

1280 x 800, compact, open
| sidebar | [ Ascent / Competitive                                              ] | Inspector 440 |
|         | [ Allies (5)                                                        ] |                |
|         | [ A    Player            Current rank  RR  Peak         Lvl         ] |                |
|         | [ J    Nova#EUW          Diamond 2     62  Ascendant 1   98         ] |                |
~~~

Keep banner 76, group gap 12, team and column headers 28 each, rows 44 minimum.
Ten compact rows plus nine 0.5 rules and page padding use 676.5 of about 736.5.
Allow vertical scrolling for observers, warnings, Comfortable and shorter windows.
Retain 30 portraits, pregame lock treatment, 22 tier icons and tabular_style numbers.
Keep 13 medium name joined to 12 muted tag. Measure the projected ID, up to 16 + # + 5.
Drop inline note first, then ellipsize the name before the tag. Reserve You and flag.
Expose the full allowed ID and note in the Inspector. Never wrap into the next row.
Apply Streamer Mode projection before measuring, searching or exposing accessible text.

## Hex selection

Keep bg_deep #080808, bg_base #121212, layer_01 #161616 and layer_02 #1C1C1F.
Use text_base #FAFAFA for active labels and text_muted #AEAEAE for inactive labels.

| Target | Resting fill | Active or selected fill |
| --- | --- | --- |
| Sidebar nav_item | transparent | k.c.pressed |
| Settings category | transparent | k.c.pressed |
| Inspector target in any table | transparent over layer_01 | selected_row_bg(k) = k.c.layer_03 (#242429) |

Remove #1A253A from the helper. Apply the inherited OpenCode pressed overlay directly.
Use k.c.hover only on inactive items. Preserve selection under hover and border_focus on focus.
Keep nav height 34, radius k.radius.lg and medium active label. No accent rail or logo.
Match row selection by Inspector PUUID. Closing it clears selection and preserves route.

## Match History

Add Route::MatchHistory immediately below Live Match, before optional Dodge List.
Rename Players / History to Players in navigation, header and waiting actions.
Keep PlayersHistory for encounters and rename history. Preserve existing shortcuts.
Use the single panel title Match History throughout list and detail.

Record each game observed in progress while Spot ran, including games joined mid-match.
Persist a pending reference in data.db keyed by (match_id, self_puuid). Retry after restart.
Finalize from the immutable match_cache payload. Reconnects update the same reference.
Exclude unrelated cache lookups. Keep all accounts across sign-outs and history depth changes.
Read summaries off-thread, newest started_at first with stable match and account tie-breaks.
Open full payloads on demand. Keep pending entries visible as Pending with unknown stats.

### List

Use col().grow(1.0).min_h(0.0).padding(m.page_inset).gap(m.group_gap).
Cap the inner column at 820. Keep the toolbar fixed above the scrolling list.
Use row().center_y().gap(8.0) with 32 controls in the following order.

- 148 tabular summary, e.g. Last 10 · 6W 3L 1D. Count up to ten filtered final results.
- 144 account and 112 queue Button controls, Neutral variant, opening single-select menus.
- TextInput::new(&s.history_search_edit) with its own on_edit binding and remaining width.
- Default to All accounts, All queues and empty search. Match map or visible Riot ID
  case-insensitively. Combine filters with AND. Reset list scroll on filter changes.

Use one layer_01 list with k.radius.lg, border_muted rules and keyed, virtualized rows.
Each 52 row includes its rule. Use 10 side insets, 8 gaps and these seven cells.

| Cell | Width | Content |
| --- | ---: | --- |
| Map | 48 | 48 x 32 cover crop or Badge::new(abbreviation) with Subtle variant |
| Result | 22 | Existing outcome_chip for W/L/D, dash while pending |
| Match | flexible | 13 medium map above 11 muted queue and relative time |
| Score | 64 | Own side first, e.g. 13–9, tabular |
| Self | 30 | agent_portrait with accessible agent name |
| K/D/A | 88 | 21 / 14 / 7, tabular |
| Account | 132 | Recorded account Riot ID, preserve tag on truncation |

Show exact local time on time hover. Use a dash for missing values. Hide score for FFA.
Use full-row on_press or Enter to replace the list with detail. Preserve filters and scroll.
With no recordings show “No matches recorded yet. Keep Spot open while you play.”
With no results show “No matches fit these filters.” and a Ghost Button labeled Clear filters.
On read failure show “Couldn’t load match history.” and a Neutral Retry button.

### Detail

Use a Ghost Back button, map, queue, local date/time, outcome and score in one compact row.
Reuse the 648 roster group, section headers, rules and projected identities from Live Match.
Use Agent 36, Player flexible, Rank 126 and K/D/A 100 with the same insets and gaps.
Group Allies then Enemies by recorded self team. Use one Players section for FFA.
Show recorded rank or a dash. Never substitute current rank. Mark recorded self as You.
Each player row calls s.open_inspector(puuid.clone()) and keeps detail underneath.
Escape dismisses Inspector edits first, then Inspector, then detail. Back restores list position.
