# Spot UI architecture and design system

Spot answers three questions in order. What phase am I in? Who is in my match? What have I seen about this player before? Keep the first answer visible across routes, the second in stable rows and the third one click away. The window never takes focus on a phase change. Use only the text **Spot** for branding.

Scope covers the native Windows 10/11 application. [Riot contract](valorant-api.md) governs data and request timing. Layouts use synthetic examples. Defaults beyond Streamer Mode are design choices. Rune names reference [anomalyco/rune at fbd2fa8](https://github.com/anomalyco/rune/tree/fbd2fa8c73c98b1a9f09ede28b907eb611edebab). Recheck feature flags when pinning dependencies.

## 1. Visual system

Use native Rune D3D12 with `CpuFirst::Auto`, PerMonitorV2 and Rune Kit throughout. Use one dark canvas, one divider per group and aligned numerical columns. Reserve filled accent for the primary action. Give warnings a small labeled marker beside the affected player. Avoid illuminated borders, oversized rank art and repeated card shadows.

### Color and depth

Pass `PaletteSeed { bg, fg, accent }` with sRGB values `#101216`, `#EDF0F5`, `#94B5FF` respectively to `Kit::from_palette`. Apply these overrides once to the generated `Kit.c` (`Palette`). Inherit other computed roles. Hex with eight digits uses trailing alpha.

| Roles in order | Values in order |
|---|---|
| page, bg_base, bg_deep | #101216, #101216, #0C0E12 |
| layer_01, layer_02, layer_03, layer_04 | #171A20, #1D2129, #252B35, #303846 |
| surface_base, surface_raised, surface_float, surface_hover | #171A20, #1D2129, #252B35, #252B35 |
| text_base, text_muted, text_faint, text_inverse | #EDF0F5, #B5BECC, #98A4B6, #101216 |
| bg_accent, text_accent, border_focus, submit_fg | #94B5FF, #A9C6FF, #B7D1FF, #101216 |
| border_muted, border_base, border_strong | #252B35, #343C49, #758299 |
| hover, pressed, scrim | #FFFFFF0A, #FFFFFF14, #05070B99 |
| success (win), warning (flag), danger (error/loss), info (draw), each fg and icon | #79D6AB, #F5C572, #FF989B, #A9C6FF |
| Same states, bg / border | #142D25 / #32634F, #322719 / #765830, #351F26 / #80424B, #192941 / #415E88 |

Spot semantic extensions map Blue to #84B9FF and Red to #FF949A. Use the actual side word plus a 3-unit bar. Flagged uses warning with a flag and “Dodge List”. Reserve red destructive actions for deletion. Selected rows use #1E2D43 with a 2-unit accent inset. Keyboard focus adds a separate 2-unit ring with 2-unit gap.

Rank swatches only, with visible neutral tier and division text. Unranked #98A4B6, Iron #A59D99, Bronze #D89971, Silver #CBD3DE, Gold #F0CC71, Platinum #78D5CD, Diamond #C5A3FA, Ascendant #72DDA2, Immortal #FC859F, Radiant #FFE6A1. Unknown has no swatch.

Use `Elevation.raised` for the pinned inspector edge, `floating` for popovers and `overlay` for modal dialogs above the scrim. Rows and panels stay flat. Use Solid Dark by default. With `windows-system-material` enabled, offer Mica on supported Windows 11 hosts for the shell only. Acrylic may back transient menus when supported. Keep content opaque. Fall back to solid on Windows 10, disabled transparency, high contrast or host failure. Show the effective material, retain the preference.

### Type, geometry and motion

Use Segoe UI Variable when installed, otherwise Segoe UI with system glyph fallback. Sizes are logical units at 100%, given as size/line height. Use `Type.ui` 13/20 regular, `ui_medium` 13/20 medium for identities and actions, `ui_compact` 13/16 for dense rows, `body_medium` 14/20 for groups, `text_xsmall` 12/16 for metadata and `mono` 12/18 for IDs. Derive page title 20/28 and stat value 18/24 semibold. Use tabular numerals, right align metrics and retain signs on RR changes.

| Spot metrics alongside Kit Metrics | Compact (default) | Comfortable |
|---|---:|---:|
| Page inset / group gap | 16 / 12 | 24 / 16 |
| Control / navigation height | 32 / 36 | 36 / 40 |
| Roster / directory row | 42 / 36 | 50 / 44 |
| Cell inset / icon / portrait | 8 / 16 / 28 | 12 / 16 / 32 |

Use spacing 4, 8, 12, 16, 24, 32. `Radius` xs/sm/md/lg/xl = 3/5/8/10/14. Only phase and count pills get a full radius. Hit areas at least 28 square. Snap hairlines to one device pixel after scaling. Recalculate text, bounds and column widths on monitor changes. Respect Windows text scaling and allow rows to grow before clipping.

Use `rune-motion` analytic `Spring::new(duration, bounce)` in seconds for `Motion.control` (0.12, 0), `overlay` (0.16, 0) and `disclosure` (0.22, 0). Retarget in flight. Slide the inspector content 12 units while fading in. Lock changes replace the symbol in place. Never reorder on hydration. With reduced motion, snap to final properties and show static loading placeholders.

## 2. Window and navigation

Default 1280×800, minimum 960×640 logical window. Use native resizable chrome with system menu, Snap, minimize, maximize and close. Dimensions below use measured client space. The 48-high header spans every route above scrolling surfaces, including the inspector. Preserve phase and privacy text first, elide server then queue then map into a focusable details popover.

```text
+--------------------------------------------------------------------------+
| Spot             [Connected (Menu)]                    [Streamer Mode On]|
+-----------------+--------------------------------------------------------+
| > Live Match    | Live Match                                             |
|   Dodge List    |                                                        |
|   Players /     | Nova#EUW   Diamond 2 · 54 RR    Peak Ascendant 1        |
|     History     | Level 173                     Recent   W L W D W       |
|                 |                                                        |
|                 | Last match     Ascent   13–9   Sova   16/12/7    Open  |
|   Settings      |                                                        |
+-----------------+--------------------------------------------------------+
```

Use a 184-wide sidebar, 160 below 1120, and a 56-wide rail below 1024 with named navigation buttons, tooltips and visible active marker. Anchor Settings at bottom. Remove Dodge List entirely when disabled. Preserve per-route scroll, query, sort and focused row. The phase pill returns to Live Match. The privacy badge opens the Streamer Mode setting and always spells out On or Off.

### Waiting and menu

- **Waiting for Riot Client** shows “Spot connects automatically when Riot Client and VALORANT start.” Offer Players / History and, if enabled, Dodge List. No credentials or setup form. During startup token 400/500 show “Connecting…” with bounded exponential backoff. If only Riot Client is ready show “Waiting for VALORANT” and the active local alias when available.
- **Connected (Menu)** requires a confirmed menu state. Show the self card above using the latest known self MMR, level and cached competitive results, newest first. Show age on cached data. With a cold cache use “Open profile to load recent games” and unavailable metrics. Do not fetch history on landing. Last match uses the most recent known completed detail, labeled by queue if known. Open selects self and expands that match.
- **Post-Game** is a transient menu variant on `INGAME → MENUS` with stored core match ID. Replace last match with “Finalizing match…” while caching that detail and refreshing self MMR once. Show outcome and updated rank as each arrives. Return to menu when settled, retaining any “Result pending” status. A canceled select goes straight to menu. A new match takes priority.
- On disconnect clear live rosters and pending external actions, keep local views usable and reconnect automatically. On account switch invalidate session state before showing the next alias. Never join cached self data by display name.

### Agent Select

```text
+----------------------------------------------------------------------------+
| Spot   [Agent Select · Ascent · Competitive · Frankfurt] [Streamer Mode On] |
+------------+---------------------------------------------------------------+
| Live Match | Allies                               Enemies locked: 3/5      |
|            | Riot hides enemy identities until match load.                 |
|            | Agent / state    Player              Rank / RR   Peak   Level |
|            | Sova   Locked    Nova#EUW · You      D2   54     A1       173 |
|            | Omen   Hovered   Omen [Masked]       P3   81     D2         — |
|            | Sage   Locked    Finn#ONE [Alias]    D1   29     D3       102 |
|            |                  Flag · AFK twice                             |
|            | —      Choosing  Rain#EU             Unranked    G3        39 |
|            | Fade   Selected  Moss#FOX            Loading…     —        81 |
+------------+---------------------------------------------------------------+
```

Render `AllyTeam.Players` in initial slot order, normally five. Key by Subject. Preserve slots through updates. Empty CharacterID means Choosing. Use Hovered or Locked only with explicit selection evidence from the adapter. The contract does not establish a lock field for allies, so a nonempty ID alone yields Selected. Use full rank names where space permits, expanded labels on focus otherwise. Alias means a different prior ID exists. A flag occupies the second line with a single truncated note when permitted.

Bind the counter to `EnemyTeamLockCount` and `EnemyTeamSize`. Show “Enemy locks unavailable” for missing or inconsistent values. Never construct enemy rows or look up enemy identities here. Use self presence and lifecycle WebSocket events for transitions. While in PREGAME only, supplement RMS events with a coalesced 1.5–2 s match refresh. Stop immediately on exit. Resolve names in one batch and pace the five MMR reads. Hover changes update only affected cells.


### In-Game

```text
+---------------------------------------------------------------------------+
| Spot   [In-Game · Ascent · Competitive · Frankfurt]     [Streamer Mode On] |
+------------+--------------------------------------------------------------+
| Live Match | Allies · Red            Player           Rank / RR Peak   Lvl |
|            | Sova   Locked           Nova#EUW · You   D2   54   A1     173 |
|            | Omen   Locked           Omen [Masked]    P3   81   D2       — |
|            | Sage   Locked           Finn#ONE [Flag]  D1   29   D3     102 |
|            | Raze   Locked           Rain#EU          Unranked  G3      39 |
|            | Fade   Locked           Moss#FOX [Alias] P1   10   P2      81 |
|            | Enemies · Blue          Player           Rank / RR Peak   Lvl |
|            | Jett   Locked           Ash#AIR          D2   62   D3      94 |
|            | Cypher Locked           Mint#EU          P2    7   D1     126 |
|            | Neon   Locked           Sky#RUN [Alias]  D3   32   A1     211 |
|            | Harbor Locked           Cove#EU [Flag]   P3   77   P3      87 |
|            | KAY/O  Locked           Byte#BOT         D1   25   D2     142 |
+------------+--------------------------------------------------------------+
```

Stack both groups on a shared column grid with 28-high section headers and a single scroll viewport. Ten compact rows plus headings take 476 units. At short heights keep the current section header sticky. Allocate agent/state 160, rank/RR 144, peak 112, level 64 and remaining width to identity. Below 760 available units use 104/104/76/48, lock glyph with accessible state, abbreviated divisions and second-line badges. Below 560 move peak and level to a secondary line and allow taller rows. Never hide a flag behind overflow.

Find the local Subject in `Players[]` and use that TeamID for allies. Red can be friendly. If unresolved group by Blue/Red only. Use returned counts for partial or atypical matches. Missing agent art gets text, missing ID gets “Unknown”. Reuse allies, batch newly seen names and fetch only missing MMR, including when joining mid-game. No history fetch here. Preserve queue from this pregame or current self presence only. Use verified map lookup and trusted server labels when available. GamePodID is not itself a city. Omit unknown metadata, including unavailable pregame fields. Never infer queue from ModeID.

## 3. Player inspector

Click or Enter on a player opens a nonmodal right pane if at least 620 units remain for main content after navigation, insets and a 440-wide pane. Allow dragging from 420 to 560 within that constraint. Otherwise use a right-aligned modal drawer capped at 480 with scrim below the header. Keep the header readable. Pin identity and close, scroll one body, restore focus to the originating row on close. Changing size preserves selection, drafts and scroll anchor.

```text
+--------------------------------------------------+
| Nova#EUW                  Copy ID   Open in…   × |
| Competitive · latest 10            7/10 loaded   |
| Diamond 2 · 54 RR   Peak Ascendant 1    Lvl 173  |
|                     Episode 8 · Act 2            |
| K/D    ACS    ADR     HS%     Win rate           |
| 1.24   234    151     27%     57%                |
| Recent     W  L  W  D  W  W  L  ·  ·  ·          |
| > Sova · Ascent              W 13–9   16/12/7    |
| v Sage · Haven               L 10–13  13/16/5    |
|   ACS 191     HS 22%       RR change —           |
| Rename History                                   |
| Seen as River#EUW · 6 days ago                   |
| Dodge List                            [Flag]     |
| Reason [AFK v]   Note [                       ]  |
| Updated 2 days ago                        Save   |
+--------------------------------------------------+
```

1. Render local identity, latest available rank, flags, aliases and indexed cached matches immediately. Label older samples “Cached” until the current index arrives. Opening a profile requests one competitive history page for depth 5, 10 or 20. Offline show saved results with age. Missing live rank or level can stay unavailable. The verified startup budget includes no standalone account-level call.
2. Reconcile by MatchID in returned order, replace superseded slots, read immutable SQLite details first and queue only misses. Reserve row heights with static skeletons. Share in-flight requests. Show “7 of 10 loaded” and aggregate only resolved valid samples. Closing cancels queued work. Late completions may populate cache but cannot overwrite another selection. Expand rows in place, keeping highlight and focus tied to MatchID.
3. Show W, L, D with shape and text, most recent left. Each cell jumps to its match. Wrap 20 into two rows of ten as needed. Pending dots and unavailable dashes have descriptive labels. No results gives “No competitive matches yet”. Partial failure retains successes and offers Retry for misses after cooldown.
4. Use gameName and tagLine from name-service by Subject, never stripped match detail names. Copy writes the full current GameName#TagLine and confirms “Riot ID copied” in-app. Open in… lists enabled tools by name and destination host. Launch only on explicit selection through the Windows default browser. Missing required values disable that item with an explanation. No enabled tools links to External Links.
5. Rename History shows prior distinct observations newest first, excluding the current alias. Pair each with last seen local date on focus and relative age inline. “Seen as” indicates observation time across local accounts, never a claimed rename date. Use “No earlier names recorded” for an empty timeline.
6. Flag immediately persists by PUUID. Show optional reason Select (None, AFK, Disruptive, Other), single-line editable note and last edit timestamp. Save by button or Enter. Escape cancels the draft. Confirm discard when leaving a dirty form. Unflag removes membership and associated note with an in-app Undo holding the prior record briefly. Roll back failed writes, preserve drafts and display inline Retry. Flags provide information only.

### Stat definitions

| Field | Source and display rule |
|---|---|
| Current | Active act from session content joined to competitive SeasonalInfoBySeasonID. Show tier and valid RankedRating including 0. Show positive LeaderboardRank only for Immortal or Radiant. Explicit placement tiers 0–2 show Unranked with no RR. Absent data shows an em dash with reason. |
| All-time peak | Highest known competitive seasonal tier or positive-win WinsByTier key above 2, including current attained rank. Before Ep 5 Act 1 (`2de5423b-4aad-02ad-8d9b-c0a931958861`), add 3 to each raw tier above 20 once before comparing. Compare act start dates, never UUID order. Prefer latest tied act. Join episode by date. Exclude ambiguous historical mappings and label incomplete coverage “Known peak”. |
| Level | PlayerIdentity.AccountLevel if disclosed. Hidden and unknown have distinct accessible labels. Never derive from borders. |
| K/D, ACS | Sum kills / max(1, sum deaths). ACS = sum score / sum positive rounds played over valid paired stats. Show two decimals for K/D and nearest integer for ACS. |
| ADR, HS% | Match subject in roundResults.playerStats, sum damage entries. ADR = total damage / corresponding rounds played. HS% = 100 × heads / (heads + bodies + legs). Never use roundDamage for hit zones. Exclude incomplete samples per metric. |
| Outcome and score | VoteDraw gives D. For Completed or Surrendered use the subject's team and teams.won, annotating surrender. Show own rounds first only when both scores are known. Unknown completion, absent teams or unsupported modes stay neutral. |
| Win rate | 100 × wins / (W + L + D), rounded to nearest percent. Show sample count and draw treatment on focus. Compute totals over the selected competitive window, never average per-match percentages. |
| RR change | Signed only when a reliable change is linked to that exact match. Verified details do not guarantee it. Omit or show — otherwise. Never subtract unrelated snapshots. |

Zero denominators except guarded K/D, missing records and null round arrays yield — for affected metrics. Preserve real zero values. Show each metric's contributing game count on focus. Keep rank independent of history depth.

## 4. Local directories and privacy

**Dodge List** opens flagged players sorted by latest edit. Columns are player, reason, note, updated and Unflag. **Players / History** opens all locally encountered subjects sorted by last seen with current ID, previous-name count, last seen and optional flag. Offer All and Renamed filters when tracking is enabled. Both share the inspector. Use a virtualized table keyed by PUUID with sticky sortable headers. Search visible current and prior IDs case-insensitively, plus visible notes in Dodge List. Offer reason filter there. Keep search local. Resolve ties by stable internal key. At narrow widths merge timestamps and metadata into the player cell. F2 or the note action edits inline without opening a row. Pin the active edit through virtualization.

Distinguish “Players appear here after your first match”, “No flagged players” and “No results” with Clear filters. Database unavailable shows “Local history unavailable” and Retry. Never imply a clean flag check when lookup failed. Show saved data read-only if writes fail.

### Single privacy projection

Derive a single presentation model before building rows, search indexes, accessibility names, clipboard actions, menus or notifications. Recheck at action time.

- Streamer Mode defaults **On**. For Incognito use agent name or “Hidden” with a Masked badge. Treat unresolved privacy as masked while on. Carry the restriction to directories and historical views for the same PUUID using the latest known identity policy, with any active mask taking priority. Non-incognito IDs remain visible. Explicitly describe this scope in Settings.
- Masked players retain stats and generic flag/earlier-name indicators. Suppress actual aliases, note text, free-form reasons, copy, URL actions including PUUID links, and identifying tooltips. Allow flag/unflag. Never expose raw IDs through search matches, sorting, accessible text or diagnostic output. HideAccountLevel always wins, even with Streamer Mode off. Unknown disclosure status withholds level.
- Switching On immediately dismisses identifying popovers, invalidates visible projections and clears sensitive queries. Previously copied text and opened browser pages cannot be recalled. Switching Off explains that real IDs may be shown. Rename tracking is independent and can persist observed aliases locally while masked.
- With Dodge List disabled remove route, filters, badges, inspector section, actions and notifications. Redirect an active list to Live Match. With tracking disabled stop recording alias changes, hide timelines, badges and prior-name search, retain current identity for encountered players. Both switches preserve existing saved records. Explain retention beside each switch.
- Optional Windows notification on first detected flagged player per game, including late joins. Deduplicate per subject across select and core IDs using the local match lifecycle. Coalesce simultaneous alerts into “2 flagged players in this match”. Use count-only text even with privacy off. Never include a note, ID or PUUID in payloads. Activation opens Live Match without changing privacy. Cancel pending alerts on exit or disable. In-app flags survive OS suppression.


## 5. Settings and About

```text
+----------------------------------------------------------------------------+
| Spot   [Connected (Menu)]                              [Streamer Mode On] |
+------------+---------------------------------------------------------------+
| Live Match | Settings                                                      |
| Dodge List | General         | External Links                               |
| Players /  | Appearance &    | Open in…                          [Add tool] |
| History    | Privacy         | Tracker.gg    tracker.gg     On   Edit   …   |
|            | Features        | vtl.lol       vtl.lol        On   Edit   …   |
|            | > External Links|                                              |
| Settings   | About & Updates | Variables   {puuid} {name} {tag}             |
|            |                 |             {name_url} {tag_url} {name_plus} |
+------------+---------------------------------------------------------------+
```

Use a 172-wide category list and one scrolling detail column capped at 760. Below 820 available units replace the list with a category Select. Switches apply immediately and persist globally. On failure revert and show the cause alongside the control. Explicit Save applies to forms.

| Category | Controls and behavior |
|---|---|
| General | Windows Autostart off, Start Minimized to Tray off, Auto-Updates on. Startup and tray choices are independent. If tray registration fails, show the window. Tray provides Show Spot and Quit. Close exits. Automatic checks may stage downloads, restart requires user action. |
| Appearance & Privacy | Streamer Mode on with masking scope and tracking explanation. Window Material Solid Dark or Mica. UI Density Compact or Comfortable. Apply without restarting or losing focus. |
| Features | Dodge List on, Rename History tracking on, Dodge List Toast Notifications off and dependent on Dodge List. Match History depth 5 / 10 (default) / 20. Changing depth reuses cache and applies to the next profile request. |
| External Links | Reorder via Move up/down, enable, edit or delete tools. Confirm deletion. Restore defaults recreates missing built-ins without erasing custom entries. |
| About & Updates | Installed Spot version, Velopack status, last check, static manifestId and last successful lookup, Refresh Static Data, resolved shared SQLite file path and Open Folder. Wrap long paths and offer copy for the manifest. |

### Tool editor

Use a Dialog with display name, enabled Switch, URL template, clickable variable reference and read-only live preview using synthetic data. Validate on edit and disable Save for blank or duplicate names, unknown variables, malformed escapes, unresolved braces or invalid URLs. Permit absolute HTTPS with fixed host, no credentials or host substitutions. Show the final host before launch. Revalidate expanded URLs and refuse control characters or a changed authority. Never preview by sending network requests.

| Default | Template |
|---|---|
| Tracker.gg | `https://tracker.gg/valorant/profile/riot/{name_url}%23{tag_url}/overview` |
| vtl.lol | `https://vtl.lol/id/{puuid}` |

`{puuid}` is the immutable subject. `{name}` and `{tag}` are raw GameName and TagLine without the separator, for safe literal values only. Reject raw delimiters that would change URL structure. `{name_url}` and `{tag_url}` percent-encode UTF-8 once per RFC 3986. `{name_plus}` uses the same encoding with spaces as + and literal plus as %2B. For “Blue Sky#EUW” show “Blue%20Sky%23EUW” in Tracker.gg. Keep vtl.lol PUUID-first. Offer `{name_plus}_{tag}` as a fallback identifier for templates supporting that form.

### Maintenance states

- Velopack moves from Check for Updates to Checking, then Up to date or Available with version and Download. Show determinate progress when known, then Downloaded and Restart to Update. Protect unsaved edits and warn during an active match. Allow Later. Show Retry on failure and explain unavailable updater in unpackaged builds. Manual check remains available when automation is off.
- Check static version at startup. Refresh Static Data repeats that check. Unchanged manifest means “Already current”. Only a changed manifest or initial population loads playable agents, maps, competitive tiers, weapons, player cards and content tiers. Stage a complete replacement before switching manifest. Retain the last good cache on failure and show “Using saved data” with timestamp and Retry. Do not rely on ETag. Open Folder opens the containing directory, with an inline error if unavailable.

## 6. Rune composition and state ownership

Enable `dx12-backend`, optional `windows-system-material`, and `rune-kit` features `shell-layout` and `table`. Use the data `Table<S>`, distinct from Markdown rendering. Names below identify primitives and application compositions.

| Surface | Components and ownership |
|---|---|
| Shell and navigation | Rune `App`, `SplitView`, `Sidebar`, Kit `Button` and `Tooltip`. Compose the status and privacy controls from buttons with `Badge` and text. Use `Popover` for phase details. |
| Waiting, self summary and results | Rune `El` rows/columns, Kit typography, `Spinner`, `Skeleton`, `Button`. Build streaks from labeled focusable cells with `Tooltip`. |
| Rosters and local directories | `Table<S>` with shared cell renderers, `Badge`, lock glyph and `Tooltip`. Fixed live order, virtual rows for directories. Search and note drafts use `TextInput`, filters use `Select`. Separate row activation from child actions. |
| Inspector | Trailing `SplitView` pane with pane motion or right-aligned `Dialog`. `Popover` for Open in…, `Button` for Copy and Flag, `Select` for reason, `TextInput` for note. Use virtual table rows for long alias lists and keyed disclosure buttons for at most 20 matches. |
| Settings | `Sidebar` or `Select` for categories, `Switch` for binary settings, `SegmentedControl` for depth and density, `Select` for material, `Dialog` for tool forms and confirmations. |
| Feedback | Kit `Toast` for local success and Undo, inline text for persistent failures. Use `rune-notify` identity registration, `available`, `post` and `on_click` for optional Windows notifications. Failure leaves the in-app alert accessible. |

**State boundaries.** Use UI-thread `Tracked<T>` per session, navigation, settings group, roster order, individual player, inspector selection, history index, match detail, local query and edit draft. Read within the smallest relevant Rune region. Compare incoming values before mutating. A hover update invalidates one row, a privacy change invalidates every identity projection. Use `Live<T>` for latest-wins paint properties such as opacity, pane offset and progress fill. Keep meaningful progress text, accessible state, selection and conditional structure tracked. Never use a paint property to conceal sensitive text.

Workers own HTTP, WebSocket, SQLite WAL and update I/O. Deliver typed results to the UI with session generation, phase or match key and selection generation where relevant. Ignore stale UI deliveries. Cache immutable details by MatchID and index appearances by PUUID. Local flags and alias observations span accounts. Avoid remote work in render callbacks or row realization.

**Recovery.** Fetch season content once per session. Drive phase changes from self presence with the contract's nested and flat fallbacks plus lifecycle events. No idle HTTP loop. Share a paced 2–3 requests/s enrichment queue, prioritize live rows over history and deduplicate requests. On 429 suspend affected work through Retry-After, apply exponential backoff with jitter on repeat failures and pause affected pregame refresh too. Show “Riot is limiting requests · retrying in 18s” once per view. Keep cached values and local edits available. Disable manual retry until eligible. On empty remote 404 check client version freshness before declaring match exit. On auth loss re-enter discovery. Never render tokens, headers or raw service errors.

## 7. Input and verification

- Ctrl+1 Live Match, Ctrl+2 Dodge List when enabled, Ctrl+3 Players / History, Ctrl+, Settings. Keep bindings stable when a route disappears. Ctrl+F focuses directory search. Respect native text editing and IME composition.
- Tab traverses groups and controls. Arrow keys move through rows, Home/End reach boundaries, Enter opens, Space toggles focused switches or disclosures. F2 edits a note. Escape closes only the topmost popup, draft or pane. Trap focus in modal dialogs only. F6 cycles navigation, main and docked inspector.
- Provide accessible names for glyphs, row headers and status cells. Announce phase transitions and new alerts once, never each poll or countdown tick. Expose full permitted truncated text on focus and hover. Target 4.5:1 normal text and 3:1 control boundaries. Apply Kit increased contrast and Windows system colors when requested.

### Screenshot acceptance plan

Use synthetic fixtures, fixed clock, deterministic ordering, solid material and offline adapters. With Rune devtools enabled, supply the fixture through the future test harness and pass `--size 1280x800 --snap artifacts/pregame.png` to the app. Capture and return a PNG for every UI test and visual check, including failures and intermediate states. Name files by scenario, dimensions, DPI, density and state. These are planned captures.

| Fixture family | Required captures and checks |
|---|---|
| Connection | Missing client, startup retry, client only, cold menu, populated menu, disconnect and account switch. No stale self card. |
| Select | Choosing, hover, lock, 3/5 counter, unknown queue, long Unicode name, masked flag and canceled select. No enemy rows or leaked note. |
| Game | Both self sides, ten rows, late join, missing agent art and post-game pending then complete. Verify stable columns, side labels and single alert. |
| Inspector | Cache hit, partial 7/10, 429 cooldown, recovered, empty, unranked, historical peak, hidden level, draw, zero deaths, zero rounds and missing damage. Capture docked and modal focus return. |
| Directories | Large virtual scroll, filtered empty, note editing, save error, Undo, disabled features and privacy switch with an open profile. Pair screenshots with accessible-tree and clipboard assertions. |
| Settings | Each category, invalid template, encoded preview, updater progress and restart, stale manifest and read-only DB. Capture keyboard rings and reduced motion. |

Run core routes at 1280×800 and 960×640 in both densities. Include 125%, 150% and 200% Windows scaling, large text and high contrast. Inspect wrapping, focus visibility, scroll reach and header persistence. Supplement headless captures with native Windows screenshots for Mica, Windows 10 fallback, tray restoration, OS toast delivery and mixed-DPI monitor changes. Use synthetic identities throughout.

