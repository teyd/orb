# Orb 0.9.3 · History, friends and party

Extend [Orb UI expansion](ui-ux-expansion.md) and [local search](match-history-search.md). Keep the Orbit mark, sidebar order and route shortcuts. All new actions live at their point of use. Endpoint names identify adapter boundaries. The UI consumes confirmed capabilities and results, without assuming payload fields, permissions or URI registration.

## Shell and interaction contract

Use the existing Hex shell and `app_kit`. Preserve the 188 sidebar, 8 outer inset, 46 panel header and 0.5 divider in `src/ui/mod.rs`. All values are logical pixels, Compact / Comfortable. Follow `DensityMetrics` for page insets 16/24, group gaps 12/16, control height 32/36, row padding on each side 10/12 and roster rows 44/52. Keep user font selection, 14 medium section titles, 13 row text and 12 muted metadata. Use `tabular_style` for every changing number, signed value and percentage. Use `mono_style` only for codes. Keep surfaces flat, with `k.c.layer_01` for grouped rows, inset 0.5 `border_muted` separators and `hover` on an actionable row.

- Read `cx.layout_size("orb-panel")` in the shell. Pass available width down after any divider, drawer and insets. Use the narrow layout until measured. Keep the measurement independent of the child branch. Reserve 16 for scroll clearance and rounding in the budgets below.
- Compose with `row()`, `col()`, `el()` and `text(...)`. A flexible label needs `.grow(1.0).min_w(0.0).shrink()` on its lane and `.min_w(0.0).shrink().truncate()` on text. Keep actions intrinsic. Wrap actionable explanations. If text scaling would cut actions, move the group intact to a second line. One vertical viewport per pane, using a stable key, `.grow(1.0).min_h(0.0).scroll(ScrollSpec::default())`, then `.scroll_bar(k)` with `rune_kit::ScrollBar` in scope. Keep Whisper's bottom-following transcript.
- Use `Button` for verbs, `IconButton` for familiar compact actions. Give both `.press_on_return(true)` before `.build(k)`. Hard-disable unavailable actions with `.disabled(true)` and explain the reason once nearby. For custom action rows use `.role("button").label(...).focusable(true).press_on_return().on_press(...)` and `.focus_ring(2.0, -2.0, k.c.border_focus)`. A single activation path handles Space, Enter and click. Remove duplicate manual key handlers on converted rows. Tab and Shift+Tab follow visual order. Keep nested actions as siblings of the primary hit target.
- Keep transient state per signed-in subject and operation. Reject late completions after account, party, thread or request changes. Clear sensitive drafts, invite codes, timers, pending actions and return targets on sign-out or switch. Announce state changes once, never once per second. Retain the current keyboard target across refresh by stable identity. Render only permitted identity text in names, suggestions, search, tooltips, accessibility, copy and notifications. Use `ProjectedIdentity::project` for recorded participants. Keep server redactions even with Streamer Mode off.

## 1. Find and return

### Ctrl+F

Use Orb's existing `on_key` for the unfocused window and the `orb-window` ancestor's `.on_key_preview(...)` for descendants. Rename the unused transaction parameter to `tx`. Check `matches_shortcut(ev, 'f') && !ev.mods.alt && !ev.mods.shift` before navigation. This covers command and Ctrl+text events and leaves AltGr alone. Consume exactly once when there is a destination. Key the **built** field, keeping its edit lens and existing change and submit handlers.

```rust
TextInput::new(&s.friends_search_edit)
    .label("Search friends")
    .width(None)
    .height(m.control_h)
    .on_edit(|s: &mut AppState| &mut s.friends_search_edit)
    .build(k)
    .key("search-friends")
```

| Surface | Built element key | Editor |
| --- | --- | --- |
| Match History, both tabs | `search-history` | `history_search_edit` |
| Friends roster | `search-friends` | `friends_search_edit` |
| Players | `search-players` | `search_edit` |
| Dodge List, when enabled | `search-dodge` | `search_edit` |
| Blocklist | `search-blocklist` | `block_search`, never `block_input` |
| Open History filter picker | `search-history-picker` | `history_popover_search` |

For the chosen key use `tx.focus_in_and_reveal(key, "input", true)` and return `true`. Rune Kit keys each inner editor `input`, so scope it to the unique built field. For a search already focused but scrolled away, also request `tx.scroll_into_view(key)`. Keep existing text and selection. There is no public `Tx::focus_key` at this revision. Do not write `TextEdit.focused` directly. If closing a pane removes the current edit lens, preserve the draft with its focus flag released through normal focus handling before parking it.

- The open picker owns Ctrl+F. Give its content the same preview handler because the overlay is a sibling of the window. Esc closes it and returns to `add-filter-btn`. Other modal editors keep their shortcuts. Never focus through a blocking surface.
- From match detail return to the list, dismiss its Inspector and focus History in the same transaction. From Requests or a full-width Friends drill-in restore the roster, parking drafts. From split Whisper move focus to roster search without closing the chat. Apply the same reveal policy to Players and Dodge List when their Inspector takes the pane. When no search is reachable, including disconnected placeholders, return `false`.
- Enter preserves History's English parser and commits chips. Directory searches filter as typed. Enter there must never send a whisper, invite or block. Esc dismisses the foremost transient surface first. With only search focused, Esc releases focus via `tx.blur()` and retains filters. Use explicit Clear for clearing. Keep Players and Dodge List keys distinct even though both currently bind `search_edit`. Use the same split threshold as Friends for their Inspector. Below 680 usable width stack the two Blocklist action groups and let the filter fill its line.

### Whisper → Encounters

Keep friend row activation opening Whisper. In its 46-high header place a quiet clock between Refresh and Close. Use `IconButton::new(&crate::ui::theme::ICON_HISTORY).variant(IconButtonVariant::GhostMuted).side(m.control_h).label("View encounters").help("View local encounters").press_on_return(true)`, wire the action and key the built button `whisper-encounters`. Reserve 32 horizontal padding, 80 Refresh, two 36 buttons and two 4 gaps. The remaining 188 at width 380 belongs to the projected name. Drop the Whisper badge first.

Keep the Friends route. Model one visible secondary pane at a time, either Whisper or Encounters. Change the current Friends exclusion in the shell. Call `open_inspector(w.puuid.clone())` by subject, never chat CID or display name. Render the existing local Inspector, including “No recorded encounters yet” for a friend absent from history. Preserve the active thread, unsent selection, transcript position, roster query, disclosure and scroll. Pause hidden transcript polling. No remote lookup on jump.

- Allow a split only if the raw panel fits the 380 Whisper or 440 Inspector plus 0.5 divider and **510** for the roster. Otherwise replace the body with the secondary pane, filling its width. In a split, keep the Friends toolbar live in both secondary states. Give the Inspector a visible “Back to Whisper” in place of its close action, moving optional external actions below the header if needed. Focus Back on entry. Back or Esc closes the Inspector before the retained Whisper and restores `tx.focus_and_reveal("whisper-encounters", tx.by_keys())`. Whisper Close or Esc saves the draft and returns to the originating friend or search if gone.
- An encounter opening match detail carries a one-use origin. Back, Alt+Left or Esc returns to that encounter, then Whisper. Explicit sidebar navigation cancels the origin. Close an open link picker before unwinding any pane. Preserve note edits through the existing save path.

## 2. Competitive RR

Use one formatter in `recorded_match_row` and the detail branch of `view_panel_header`. Bind an optional signed change to the exact `(match_id, self_puuid)` perspective. Keep absent values nullable through storage and refresh. Never subtract rank snapshots or use a participant's `recorded_rr`. Require a finalized Competitive match, a known win, loss or draw, and a supplied delta. Omit the entire element for missing data, pending, remake, unknown, FFA and other queues.

- Keep the 52-high list row and 72-wide score lane. With a delta, stack the existing mark and score over a 12-point change aligned under the score. Without it center the original line. Use `+19 RR`, `-14 RR` or `0 RR` with `k.c.success.fg`, `k.c.danger.fg` or `k.c.text_muted` by **sign**. Keep the sign audible and visible. No pill or extra column. For a longer change use the whole lane on line two.
- Keep 32 portrait, 100 K/D/A, 72 score, 196 map and 132 account, four 8 gaps and 24 padding, 588 total. Below that shrink map then account. Show single-pane detail when a side Inspector would leave less than 588 for content. Detail order is Back, map, flexible queue/time, outcome, score, 13-point delta, external action. Collapse time then queue into the detail body before truncating the map. Add a gap only for a present delta.

## 3. Account restrictions

Use the signed-in account's `GET /restrictions/v3/penalties` result. In Menu insert one quiet strip just after `self-summary-card`. In Accounts put the same line beneath the Current account's main row, inside its grouping. If unsaved, place it under Saved Accounts with “Current account” as prefix. Never attach it to a saved alternate. Keep the existing running-game switch notice independent. Below 800 usable width stack Accounts header actions and put ranks and level on a second row. Keep the penalty beneath both lines so it never competes with Switch.

- Clean, initially unknown or signed out contributes zero height, gap, badge or toast. A confirmed restriction uses `k.c.warning.bg`, a 0.5 warning border, 12 horizontal and 8 vertical padding. Show a plain, scoped type such as “Competitive queue restricted” and trailing “14m 08s left”. Use “Restriction active” for an unmapped type and “End time unavailable” when necessary. Only say “Indefinite” if confirmed.
- Prioritize queue restrictions, then longest remaining duration. A quiet “+2 more” button expands the other types and times inline. Reorder only on refresh or expiry. Keep readable text at high contrast.
- Compute from the authoritative end instant each wake. Use days/hours, hours/minutes, then minutes/seconds below one hour. Round up at the displayed precision. In Orb's poll schedule `tx.wake_at(tx.clock() + delay_seconds)` at the next visible change or expiry, whichever is earlier. Recompute on resume. Stop scheduling when hidden. At expiry replace the timer with “Checking…” and refresh once. On failure retain only a previously confirmed warning with “Status unverified” and Retry, without a stale countdown. A successful empty result removes it.

## 4. Friends and requests

Keep one pinned toolbar above the scrollable presence card and roster. Use a flexible “Search friends” field, “Requests” with the nonzero incoming count in its label, and Refresh. Reserve 116 and 80 for actions, with two 8 gaps. Below 480 usable width put the actions below search and stack Chat status, mode selector and recovery text. Mount this toolbar even for a loaded empty roster. Replace early empty returns so a new account can add a friend.

Requests replaces the roster body and any drawer. Preserve the roster position and drafts. Show “Back to friends”, then one Add Friend line with a labeled `TextInput`, placeholder `Name#TAG`, and “Send request”. Focus the input on entry. Below it, show only populated Incoming and Outgoing groups in that order. Use 44/52 rows with a flexible Riot ID, muted tag and an 8 gap between actions. Incoming has neutral Accept and ghost Decline. Outgoing has ghost Cancel. Leave these actions individually reachable, with no row press. Back or Esc restores the Requests trigger. Ctrl+F goes to roster search.

| State | Behavior |
| --- | --- |
| First read / refresh | “Loading requests…” on first read. Keep confirmed rows on refresh. Show “No pending requests” only after confirmed empty. Add Friend remains available when chat is healthy. |
| Submit | Trim outer whitespace. Require one separator and nonempty name and tag. Preserve internal spaces and Unicode. Show “Use Name#TAG” inline for malformed input. Enter in this field and Send request share one guarded action. Keep input on failure. Clear on confirmation. |
| Mutation | Bind Accept, Decline and Cancel to the pending record and direction. Lock both actions on that row while pending. Reconcile requests after success or a vanished record and refresh friends after acceptance. Focus the next enabled action, then previous, then Add Friend. Report duplicates or failure beside the affected item. Never replay a write automatically. |
| Riot absent / chat paused / disconnected | Reuse the applicable `chat_unavailable` recovery copy for 404 or 503, including only valid relaunch actions. When signed out show the existing Riot Client entry point. Keep same-session cached rows readable as stale with writes disabled. Show one recovery block with Retry. Keep a working roster accessible if only Requests failed. |

Use `GET /chat/v4/friendrequests` for both directions, `POST` for sending and `DELETE` for declining or canceling. Keep acceptance semantics in the adapter and enable Accept only for a confirmed incoming request. Reconcile a missing record before interpreting a write-time 404 as paused chat. Keep searchable roster IDs within the existing social identity policy. Never use a chat identity to unmask an encounter.

## 5. Party control

Keep the Live Match header unchanged. In Menu use one disclosure between the self summary (including any warning) and Last match. Its closed row reads “Party 3/5 · 2 ready” with “Closed” and “Manage” trailing. Omit unconfirmed capacity or ready counts. Reuse the existing queue banner for matchmaking. Do not duplicate its party count. Expanded content stays in `live-match-scroll`.

1. **Members.** Replace Manage with “Done”. Show one 36/44 line per member, leader first then service order. Use projected name, “You” or “Leader” when applicable, and trailing Ready, Not ready or “—” when unknown. In Streamer Mode show “Hidden” for private or unresolved members, including in accessibility text. These are status only. Keep the header count current. Never infer leadership from row order.
2. **Access.** Pair “Party access” with `SegmentedControl::new(&["Closed", "Open"], Some(index)).label("Party access").fit().no_focus_follows()`. Wire `.on_pick(...)` and `.build(k)`. Arrow keys explore, Enter or Space commits. Show the confirmed value until acknowledged. Require management permission. For others render static access text. If unknown omit the selector.
3. **Your code.** With no code, show “Generate code” for permitted members. With a confirmed active code show the complete code and separate “Copy code”, “Copy link” and “Disable code” actions as permitted. Copy code writes exactly the raw code. Copy link writes only `orb://join/{code}` with the validated code as one URI segment. Keep the plain fallback available independently. Reuse Orb's two-second copy feedback per target. Use labeled buttons and leave their widths steady. Never auto-copy or log the code. In Streamer Mode conceal the code on screen and in accessibility text. Keep intentional copy available to authorized users.
4. **Join.** A separate “Join by code” disclosure reveals a single-line input and Join. Accept a trimmed plain code or the exact Orb join URI, preserving case. Reject extra path components, query, fragment and malformed input. Enter submits only inside the join field. A deep link may prefill this same confirmation flow if a handler exists. Never join on paste or launch. Warn before replacing a multi-member party and require explicit “Leave and join”. On success clear the field and refresh membership. Keep the entry and specific recovery text for invalid, expired or full parties.
5. **Friends.** Add a quiet “Invite” sibling after activity for an eligible online friend. Reserve 88 for its longest state. Below 480 move activity under the ID. Keep the friend's primary action opening Whisper. Tab from the friend to Invite. Activation must never open chat. Show “Sending…” then “Invited” only after confirmation, deduplicated by party and friend. Restore Invite on rejection or expiry.

Apply `/parties/v1/...` results only to the current session and party. Recheck permissions, phase and membership at activation. Serialize party changes. Refresh on acknowledgement or conflict. Retire a disabled, rotated or stale code immediately, including its copy handlers. Disable generation while pending. In Streamer Mode also mask the Join field after entry and redact any error echo. Keep the code lane flexible, with actions on a second line below 640 or when necessary. Esc closes Join, then Manage, restoring the corresponding trigger. Preserve typed code during a recoverable error.

| Local phase | Visible behavior |
| --- | --- |
| No Riot or VALORANT, Agent Select, In-Game | Keep the current waiting or roster surface. Hide all party controls and Friends invites. Clear actionable code and pending confirmations. |
| In Queue / Post-Game | Read-only members and ready state if current. In Queue, use the banner as the Members disclosure. No invite, access, code or join action. Recheck on Menu. |
| Menu loading / failure | One “Loading party…” line or “Party unavailable” with Retry. No stale controls. A confirmed solo party can still generate or join when permitted. |
| Menu ready | Hide inapplicable actions for members, offline or in-game friends and unsupported functions. Show “Party full” once in the summary when confirmed. Hide invites at capacity or if restricted by service policy. A queue penalty alone does not establish party permissions. |

## 6. Insights inside Match History

**One ledger, three short sections.** Put Matches and Insights in the History toolbar, defaulting to Matches. Keep the existing English search, English only label and + Filter alongside. The right edge of each section follows the same numeric grid. The only chart is a thin map win-rate bar. Avoid a second navigation rail, tile grid, decorative icons and repeated totals.

### Composition

Use `SegmentedControl::new(&["Matches", "Insights"], Some(index)).key("history-mode").label("History view").as_tabs().width(Some(184.0)).no_focus_follows()`, then `.on_pick(...).build(k)`. One Tab stop for the group, arrows move focus and Space or Enter selects. Preserve each tab's scroll anchor and expanded sections. Search and rules are shared. Keep search flexible with 220 minimum, English only 88, + Filter 80 and three 8 gaps. Move summary, optional Clear, suggestions and wrapping chips into the top of the scroll body. Below 620 put the selector on its own line. Keep Ctrl+F stable across both tabs.

In Insights a single muted line reads “42 decided games · All accounts · Local” or “12 decided games · Filtered · Local”. Offer Clear when filtered. Follow with **Maps**, **Agents**, **Played together**. Each has a 28-high heading with column labels, then the first three sorted entries. Put a small “All 9” action beside the title only if more exist. It expands in place and becomes “Less”. Preserve that trigger's position. Use one inset row surface per section, 44/52 rows, 12/16 between groups. Let the third section scroll naturally. No nested lists or fixed-height chart blocks.

| Leading label | Context | Games | W–L | WR | Avg K/D |
| --- | --- | ---: | ---: | ---: | ---: |
| Haven | Win-rate bar | 18 | 11–7 | 61% | 1.14 |
| Sage with portrait | 15.2 / 13.1 / 8.6 | 12 | 7–5 | 58% | 1.20 |
| Lumi#EUW | 4 duo games | 6 | 4–2 | 67% | 1.07 |

- At 820 usable width and up use 208 for context, otherwise 152. Right-align fixed numeric lanes of 60, 84, 64 and 64. Use five 10 gaps. At 700 width with 24 padding, 202 remains for the label. Below 620 move context to a second line, keeping numeric lanes aligned. Scale by reflowing before clipping. Use full projected text in the accessible label, including the row action.
- **Maps** place a 4-high, radius-2 `layer_03` track in the context lane. Within it use `el().h(4.0).w_frac(fraction).radius(2.0).fill(k.c.text_accent)` where fraction is unrounded wins / games clamped to 0…1. Omit fill at zero. Keep the percentage as text. Use a single hue for the entire range. Order by unrounded WR descending, then games descending.
- **Agents** use `agent_portrait` at 30/32, 8 gap, then name. Keep a neutral slot for unavailable cached art. Label context “Avg K/D/A” and show per-game kills, deaths and assists to one decimal. SQLite lacks complete combat score and rounds for ACS. Use K/D/A throughout this release.
- **Played together** shows the top teammates by games together, then WR. Show “N duo games” only for confirmed two-person parties including self. Otherwise use “Ally” if party evidence is missing or “N in party” for known larger stacks. Figures describe the local player's results alongside this teammate. Keep this section informational. Avoid a player search that could expose a former alias.
- Agents sort by games then WR descending. For all sections put groups with fewer than three games last, use muted labels and neutral bar fill, and retain every number and action. Break ties by visible label, then stable ID. A single “Muted rows have fewer than 3 games” note appears only when relevant. Say “Small sample” on row focus. Do not rank or reward streaks.

### Local query and drill-in

- Run a parameterized SQLite aggregation on a worker over the active History predicate **before** its 150-result page and independent of the 200-record in-memory cache. Use one consistent read. Count a finalized, non-FFA win or loss once per `(match_id, self_puuid)` where self played on a known team. Exclude observers, coaches, pending results, remakes, draws and unknown outcomes. All accounts counts perspectives, including two accounts in the same game. Respect active account filters. Use only local catalog data and already cached portraits. No API, name resolution, asset download or external profile lookup on entry, filter, expand or drill-in.
- Group maps by map ID and agents by self agent ID. Missing IDs skip only their own breakdown. Unknown labels can use “Unknown map” or “Unknown agent” with the recorded ID retained internally. Compute WR as wins / (wins + losses), rounded to whole percent for display. Average per-game `kills / max(1, deaths)` to two decimals, matching the History K/D filter convention. Use only complete source values per statistic. Show “—” for an unavailable average. Keep true zeroes.
- Join `recorded_match_players` by **both** match and self keys. Use other `Player` rows with `is_ally = 1`, `is_self = 0`, a known matching team and distinct nonempty player PUUID. Count once per teammate and perspective. Check self and ally share a nonempty party ID and count playing members before calling it a duo. Use a correlated self-role check for eligibility. Never join the full roster into map or agent totals.
- Project privacy **before** grouping, ranking or counting teammates. With Streamer Mode on omit masked and unresolved identities, including any group with mixed hidden and visible history in scope. Never merge everyone named Hidden or resolve through rename history. With it off group by PUUID and show the latest permitted recorded name. Exclude server-redacted identities. Clear stale rows synchronously on privacy changes. Key results by query generation, privacy, source revision and account scope. Discard out-of-order results.
- Clicking or pressing Enter on a map or agent opens Matches with the same scope and a removable `FilterRule::Map` or `FilterRule::Agent` using `AgentRelation::Me`, `SetOp::IsAnyOf`, one canonical ID and its label. Reuse an identical rule. Narrow a multi-value inclusion without losing exclusions, other agents, other filters or uncommitted text. Carry the eligible population predicate as a visible removable “Decided team games” chip so counts reconcile. This needs an explicit predicate beyond the existing Outcome rule. Query once, reset list scroll and focus the first match or search. Resolve older detail keys from filtered SQLite results when absent from the in-memory cache.
- Keep a snapshot of source filters, query text, row key and scroll before drill-in. A contextual “Back to Insights” or Esc from the drilled list restores them after any open picker, Inspector or detail closes. If focus is in search, the first Esc releases the editor and the next returns. Manual filter edits end that return shortcut. Always keep the tab selector reachable.
- First read shows “Reading local matches…”. Empty database shows “No matches recorded yet. Keep Orb open while you play.” Empty eligible set shows “No decided team games in this selection” with Clear filters when applicable. Empty teammate section uses “No visible teammates in these games.” A local read failure offers “Couldn’t read local history” and Retry. Leave Matches available offline.

## Verification Log (Pass 1 & Pass 2)

**Pass 1 · Rune source and idiom audit.** Checked `fbd2fa8c73c98b1a9f09ede28b907eb611edebab`. `crates/rune-el/src/el/tx/focus.rs` and `crates/rune-kit-core/src/controls/text_input/mod.rs` resolved the focus target to the scoped inner `input`. Replaced the proposed `focus_key` and keyed the built element. Checked layout, scrolling, sizing, paint, wake deadlines and focus rings in `rune-el`, controls and tokens in `rune-kit-core`, manual selection in `rune-headless/src/segmented_tests.rs` and Orb’s clock against `rune-text-types/src/icon/mod.rs`. Added explicit Return activation and separated Invite from Whisper.

**Pass 2 · Craft, density and edge cases.** Rendered synthetic component studies and checked the following budgets. Widths subtract sidebar, outer margin, both page insets and 16 clearance. The viewport excludes the header, insets, mode toolbar and one gap.

| Canvas | Density | Usable width | History search | Insights label | Scroll viewport | Friends secondary pane |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| 1160×720 | Compact | 916 | 540 | 366 | 581.5 | Split |
| 1160×720 | Comfortable | 900 | 524 | 346 | 557.5 | Split |
| 960×640 | Compact | 716 | 340 | 222 | 501.5 | Full width |
| 960×640 | Comfortable | 700 | 324 | 202 | 477.5 | Full width |

Walked Tab, Ctrl+F, Esc and Enter through search, drill-in, chat, requests and party states with Streamer Mode on and off, offline, 404 and 503. Moved summaries into scroll, kept RR within the score lane, removed the redundant Whisper badge at tight widths and preserved request access on an empty roster. At the smallest size the first two Insights groups remain readable and the rest scrolls. A banner or extra chips use available scroll space.

These are design checks. The native window currently has a 1200×680 minimum in `src/main.rs`. The two canvases are stress cases. Validate the implemented controls with Rune fixture PNGs, accessibility trees and keyboard replay before release. No live client actions were exercised.
