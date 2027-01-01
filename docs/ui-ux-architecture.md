# Orb UI architecture

Orb keeps match phase visible, the roster easy to scan and player history one action away.
Pair the Orbit mark with the **Orb** wordmark in the sidebar. Never take focus when the match changes phase.
The [Riot contract](valorant-api.md) governs data availability and request timing. Examples use synthetic players.

## 1. Hex two-tone shell

Target native Windows 10/11, Rune D3D12, `CpuFirst::Auto` and PerMonitorV2. Pin `rune-theme-opencode` alongside Rune and Rune Kit at the same revision.
Set `k = rune_theme_opencode::kit(true)`. Register the theme's `FONTS` and use `FAMILIES` for InterVariable (Inter) and IBM Plex Mono.
Use `k.glyph` for standard actions and `rune_theme_opencode::icons` for additional artwork. Match custom icons to the theme's 16-unit outline grid.

All geometry uses logical pixels. Start at 1280 x 800, minimum 960 x 640. Keep native resizable window chrome and Snap.
Fill the client area with `k.c.bg_deep`. Lay out a full-height `Sidebar` and one flexible content panel in a horizontal row with zero gap.
The sidebar sits directly on the canvas. Apply the following chain to the content panel only.

```rust
.mt(8).mr(8).mb(8)
.fill(k.c.bg_base)
.radius(k.radius.xl)
.border(0.5, k.c.border_muted)
.clip_soft(0.0)
```

At 1280 x 800 client size the sidebar spans 184 and the panel starts at (184, 8), measuring 1088 x 784.
Use 160 below 1120 width and a 56-wide icon rail below 1024. Give rail buttons accessible names and tooltips.
Place 16px icons 8px before labels, inset navigation 8px and anchor Settings at the bottom. Mark selection with a quiet rounded fill.
Pin a 48px header inside the panel on every route. Show the phase and indicate Streamer Mode when masking is active. Collapse server, queue then map into a details popover.
Phase opens Live Match. Streamer Mode opens its setting. Restore each route's scroll, query, sort and focus.

```text
 Orb               .----------------------------------------------------------.
                    | Live Match    Agent Select / Ascent / Competitive    [On] |
 > [~] Live Match   |                                                          |
   [f] Dodge List   | Allies                                   Enemy locks 3/5 |
   [=] Players      | Agent   Player                         Current Peak  Lvl |
                    | [P]+    Nova#EUW  You                  [R] 54 RR [R] 173 |
                    | [P]o    Omen  [/]                      [R] 81 RR [R]   - |
                    | [P]+    Finn#ONE  [f] Left early       [R] 29 RR [R] 102 |
                    | [ ]     Rain#EU                        Unranked  [R]  39 |
                    | [P]o    Moss#FOX                       ...        -   81 |
                    |                                                          |
   [*] Settings     | Enemy identities appear when the match loads.            |
                    '----------------------------------------------------------'
```

Wireframe keys represent artwork. `[P]` is a portrait, `+` a closed lock, `o` an open lock, `[R]` a tier PNG, `[/]` a slashed eye and `[f]` a flag.
The header's abbreviated `[On]` stands for “Streamer Mode On”. The full directory label is “Players / History”.

### Rhythm and interaction

| Metric | Compact (default) | Comfortable |
|---|---:|---:|
| Page inset / group gap | 16 / 12 | 24 / 16 |
| Control / navigation height | 32 / 36 | 36 / 40 |
| Roster / directory row | 44 / 36 | 52 / 44 |
| Cell inset / portrait / tier | 8 / 30 / 22 | 12 / 32 / 24 |

- Use Inter 20/28 semibold for titles, 14/20 medium for sections, 13/20 for rows and 12/16 for metadata. Reserve IBM Plex Mono for identifiers and templates.
- Enable `'tnum' 1` for RR, levels, scores, timers and stats. Align numbers right. Preserve signs and real zeroes.
- Group related rows on `k.c.layer_01` with a 0.5px muted border and 0.5px dividers inset to the text edge. Keep headings on the base surface. Avoid nested cards and row shadows.
- Use Kit `ListRow` for navigation-like actions, settings and matches. Use `Table<S>` for aligned data. Set interactive row hover to `Anim::INSTANT`. Keep selection persistent and keyboard focus distinct with a 2px ring.
- Use `Switch::new(on).web()`, labeled `IconButton` controls with at least 28px targets, a quiet `Badge` for phase and a single `Callout` for a shared failure.
- Allow at most one `ButtonVariant::Contrast` action across the visible screen, including the inspector. Use neutral actions elsewhere.
- Keep movement to drawer entry and disclosures. Snap under reduced motion. Recompute sizes on DPI or text-scale changes and allow rows to grow.
- Default to Solid Dark. Optional Windows 11 Mica affects the deep shell only. Keep the panel opaque and fall back to solid on Windows 10, high contrast, disabled transparency or material failure.

## 2. Live Match

- **Waiting for Riot Client** shows “Orb connects automatically when Riot Client and VALORANT start.” Offer Players / History and, if enabled, Dodge List. No credentials or setup form. During startup token 400/500 show “Connecting…” with bounded exponential backoff. If only Riot Client is ready show “Waiting for VALORANT” and the active local alias when available.
- **Connected (Menu)** requires a confirmed menu state. Show a single self summary using the latest known self MMR, level and cached competitive results, newest first. Show age on cached data. With a cold cache use “Open profile to load recent games” and unavailable metrics. Do not fetch history on landing. Last match uses the most recent known completed detail, labeled by queue if known. Open selects self and expands that match.
- **Post-Game** is a transient menu variant on `INGAME → MENUS` with stored core match ID. Replace last match with “Finalizing match…” while caching that detail and refreshing self MMR once. Show outcome and updated rank as each arrives. Return to menu when settled, retaining any “Result pending” status. A canceled select goes straight to menu. A new match takes priority.
- On disconnect clear live rosters and pending external actions, keep local views usable and reconnect automatically. On account switch invalidate session state before showing the next alias. Never join cached self data by display name.

### Roster rendering

Resolve PNGs from the active valorant-api.com manifest. Download on workers to manifest-specific local paths. Share one `ImageCache`.
Use `ImageCache::file_scaled` as `cache.file_scaled(path, size_pt, scale)` with the current monitor scale. Pass ready pixels to `El::pixels_fit`.
Reserve exact bounds during decoding and retry. Never fetch, stat or decode files synchronously in a row callback.

| Cell | Contract |
|---|---|
| Agent | Join CharacterID to playable agent UUID from `/v1/agents`. Use `displayIcon` in a 30–32px square with `.pixels_fit(image.pixels(), SurfaceFit::Fill).clip_rounded(6.0)`. Expose the name through tooltip and accessibility only in this column. |
| State | Place a 12px indicator beside the portrait, outside its clip. Use `k.glyph.lock` at full foreground for confirmed Locked and a custom `UNLOCK` in muted foreground for Selected or Hovered. Announce the precise state on focus. |
| Choosing | Empty CharacterID in select gets a subtle empty slot with no glyph. For missing artwork on a known pick use a neutral image placeholder and retain the state and accessible name. |
| Current | Join the normalized tier to `/v1/competitivetiers` in the matching tier set. Use `smallIcon` at 22–24px with `.pixels_fit(image.pixels(), SurfaceFit::Fit)` followed by compact “54 RR”. |
| Peak | Resolve the peak independently using the same PNG renderer. Show the icon alone with full tier, division and act on hover and focus. Include division in the accessible name of both ranks. |
| Fallback | If tier artwork fails, use a short division such as D2 or A1. Never substitute colored dots. Distinguish Unranked, pending and unavailable. |
| Player | Keep the name medium and tag muted. Reserve space for a 14px amber custom `FLAG` before truncating a permitted inline note. A flag without a note stands alone. |

### Agent Select

Use the shell wireframe above. Preserve initial `AllyTeam.Players` order by Subject. A nonempty ID alone means Selected.
Only mark Hovered or Locked when the adapter has explicit evidence. The verified ally contract supplies no guaranteed lock field.

Bind the counter to `EnemyTeamLockCount` and `EnemyTeamSize`. Show “Enemy locks unavailable” for missing or inconsistent values. Never construct enemy rows or look up enemy identities here. Use self presence and lifecycle WebSocket events for transitions. While in PREGAME only, supplement RMS events with a coalesced 1.5–2 s match refresh. Stop immediately on exit. Resolve names in one batch and pace the five MMR reads. Hover changes update only affected cells.

### In-game

```text
 Allies / Red       Player                       Current    Peak    Lvl
 [P]+               Nova#EUW  You               [R] 54 RR   [R]    173
 [P]+               Omen [/] [f]                [R] 81 RR   [R]      -
 ...
 Enemies / Blue     Player                       Current    Peak    Lvl
 [P]+               Ash#AIR                     [R] 62 RR   [R]     94
 [P]+               Cove#EU [f] Left early      [R] 77 RR   [R]     87
 ...
```

Stack teams in one viewport with sticky 28px headings. Ten compact rows and two headings take 496px before group spacing.
Share widths of 64 / flexible / 128 / 80 / 64 for agent, player, current, peak and level. Below 760 use 56 / flexible / 104 / 56 / 48.
Below 560 move peak and level to a second line. Keep the flag visible and truncate the note first.

Find the local Subject in `Players[]` and use that TeamID for allies. Red can be friendly. If unresolved group by Blue/Red only. Use returned counts for partial or atypical matches. Missing in-game IDs get an unknown slot. Reuse allies, batch newly seen names and fetch only missing MMR, including when joining mid-game. No history fetch here. Preserve queue from this pregame or current self presence only. Use verified map lookup and trusted server labels when available. GamePodID is not itself a city. Omit unknown metadata, including unavailable pregame fields. Never infer queue from ModeID.

## 3. Player inspector

Click or Enter on a player opens a nonmodal right pane if at least 620 units remain for main content after navigation, insets and a 440-wide pane. Allow dragging from 420 to 560 within that constraint. Otherwise use a right-aligned modal drawer capped at 480 with scrim below the header. Keep the header readable. Pin identity and close, scroll one body, restore focus to the originating row on close. Changing size preserves selection, drafts and scroll anchor.

```text
 Nova#EUW                         [Copy] [Open] [x]
 [R] 54 RR     Peak [R] Ascendant 1        Lvl 173
 Competitive / latest 10               7/10 loaded
 K/D       ACS       ADR       HS%        Win rate
 1.24      234       151       27%             57%
 Recent    W  L  W  D  W  W  L  .  .  .
 > [P] Ascent                     W 13-9   16/12/7
 v [P] Haven                      L 10-13  13/16/5
       ACS 191     HS 22%       RR change -
 Rename History
 Seen as River#EUW                      6 days ago
 Dodge List                                   (on)
 Note   [Left early                        ] Save
```

1. Render local identity, latest available rank, flags, aliases and indexed cached matches immediately. Label older samples “Cached” until the current index arrives. Opening a profile requests one competitive history page for depth 5, 10 or 20. Offline show saved results with age. Missing live rank or level can stay unavailable. The verified startup budget includes no standalone account-level call.
2. Reconcile by MatchID in returned order, replace superseded slots, read immutable SQLite details first and queue only misses. Reserve row heights with static skeletons. Share in-flight requests. Show “7 of 10 loaded” and aggregate only resolved valid samples. Closing cancels queued work. Late completions may populate cache but cannot overwrite another selection. Expand rows in place, keeping highlight and focus tied to MatchID.
3. Show W, L, D with shape and text, most recent left. Each cell jumps to its match. Wrap 20 into two rows of ten as needed. Pending dots and unavailable dashes have descriptive labels. No results gives “No competitive matches yet”. Partial failure retains successes and offers Retry for misses after cooldown.
4. Use gameName and tagLine from name-service by Subject, never stripped match detail names. Copy writes the full current GameName#TagLine and confirms “Riot ID copied” in-app. Open in… lists enabled tools by name and destination host. Launch only on explicit selection through the Windows default browser. Missing required values disable that item with an explanation. No enabled tools links to External Links.
5. Rename History shows prior distinct observations newest first, excluding the current alias. Pair each with last seen local date on focus and relative age inline. “Seen as” indicates observation time across local accounts, never a claimed rename date. Use “No earlier names recorded” for an empty timeline.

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

## 4. Dodge List and Players / History

Dodge List stores one yes/no flag per PUUID and one optional note. The update timestamp is automatic. Flags are informational only.
In the inspector use one “Dodge List” web switch. Turning it on persists immediately and reveals a single-line Note `TextInput`.
Save the note with Enter or Save. Empty text clears it. Escape cancels editing. Confirm before discarding a dirty draft.
Turning the switch off or pressing Remove clears membership and note together. Offer a Kit `Toast` with Undo restoring both.
On write failure restore the previous state, retain the draft and show inline Retry.

```text
 Dodge List                                  [Search             ]
 Player                 Note                     Updated    Remove
 Finn#ONE               Left early               2 days ago    [x]
 Cove#EU                                         4 days ago    [x]
```

Show only flagged players, newest edit first. Use a labeled Remove `IconButton` that consumes the click. F2 edits a visible note inline.
Players / History lists current ID, earlier-name count, last seen and optional flag. Default to newest encounter and offer All / Renamed when tracking is enabled.
Both directories open the inspector. Virtualize by PUUID with sticky headers and pin active edits. Search permitted IDs, earlier names and list notes locally, case-insensitively.

Distinguish “Players appear here after your first match”, “No flagged players” and “No results” with Clear filters. Database unavailable shows “Local history unavailable” and Retry. Never imply a clean flag check when lookup failed. Show saved data read-only if writes fail.

### Single privacy projection

Derive a single presentation model before building rows, search indexes, accessibility names, clipboard actions, menus or notifications. Recheck at action time.

- Streamer Mode defaults **On**. For Incognito or unresolved privacy, show the agent alias or “Hidden” in muted text followed by a small `OUTLINE_EYE_SLASH` from the theme. Use “Streamer Mode · Identity hidden” for tooltip and accessible description. No pill. Leave other IDs visible.
- Apply restrictions only during agent select and play, scoped to the current match ID. Completed matches, player directories and archived conversations show known names even when a previous encounter was Incognito. Keep stats and a generic flag. Allow toggling membership but hide notes, note editing, real names, earlier identities, copy and external links. Exclude hidden values from search, sorting, accessibility and logs. Withhold level whenever disclosure is hidden or unknown.
- Switching On immediately dismisses identifying popovers, invalidates visible projections and clears sensitive queries. Previously copied text and opened browser pages cannot be recalled. Switching Off explains that real IDs may be shown. Rename tracking is independent and can persist observed aliases locally while masked.
- With Dodge List disabled remove route, filters, flags, inspector section, actions and notifications. Redirect an active list to Live Match. With tracking disabled stop recording alias changes, hide timelines, counts and prior-name search, retain current identity for encountered players. Both switches preserve existing saved records. Explain retention beside each switch.
- Optional Windows notification on first detected flagged player per game, including late joins. Deduplicate per subject across select and core IDs using the local match lifecycle. Coalesce simultaneous alerts into “2 flagged players in this match”. Use count-only text even with privacy off. Never include a note, ID or PUUID in payloads. Activation opens Live Match without changing privacy. Cancel pending alerts on exit or disable. In-app flags survive OS suppression.

## 5. Settings and About

Use a 172-wide category list and one scrolling detail column capped at 760. Below 820 available units replace the list with a category Select. Switches apply immediately and persist globally. On failure revert and show the cause alongside the control. Explicit Save applies to forms.

| Category | Controls and behavior |
|---|---|
| General | Windows Autostart off, Start Minimized to Tray off, Auto-Updates on. Startup and tray choices are independent. If tray registration fails, show the window. Tray provides Show Orb and Quit. Close exits. Automatic checks may stage downloads, restart requires user action. |
| Appearance & Privacy | Streamer Mode on with masking scope and tracking explanation. Window Material Solid Dark or Mica. UI Density Compact or Comfortable. Apply without restarting or losing focus. |
| Features | Dodge List on, Rename History tracking on, Dodge List Toast Notifications off and dependent on Dodge List. Match History depth 5 / 10 (default) / 20. Changing depth reuses cache and applies to the next profile request. |
| External Links | Reorder via Move up/down, enable, edit or delete tools. Confirm deletion. Restore defaults recreates missing built-ins without erasing custom entries. |
| About & Updates | Installed Orb version, Rune update status, static manifestId, a static data check in Orb Dev, resolved shared SQLite file path and Open Folder. Wrap long paths and offer copy for the manifest. |

The tool editor uses a Dialog with display name, enabled Switch, URL template, clickable variable reference and read-only live preview using synthetic data. Validate on edit and disable Save for blank or duplicate names, unknown variables, malformed escapes, unresolved braces or invalid URLs. Permit absolute HTTPS with fixed host, no credentials or host substitutions. Show the final host before launch. Revalidate expanded URLs and refuse control characters or a changed authority. Never preview by sending network requests.

| Default | Template |
|---|---|
| Tracker.gg | `https://tracker.gg/valorant/profile/riot/{name_url}%23{tag_url}/overview` |
| vtl.lol | `https://vtl.lol/id/{puuid}` |

`{puuid}` is the immutable subject. `{name}` and `{tag}` are raw GameName and TagLine without the separator, for safe literal values only. Reject raw delimiters that would change URL structure. `{name_url}` and `{tag_url}` percent-encode UTF-8 once per RFC 3986. `{name_plus}` uses the same encoding with spaces as + and literal plus as %2B. For “Blue Sky#EUW” show “Blue%20Sky%23EUW” in Tracker.gg. Keep vtl.lol PUUID-first. Offer `{name_plus}_{tag}` as a fallback identifier for templates supporting that form.

- Rune checks the GitHub Releases feed. Installed builds can stage an update and restart. Portable builds can open the download page. Manual checks remain available when automation is off in Orb. Orb Dev disables both manual and automatic updates.
- Check static data at startup and when reconnecting with a changed client version. Keep routine checks silent and preserve the last successful catalog on failure. Open Folder opens the containing directory, with an inline error if unavailable.

## 6. State and recovery

**State boundaries.** Use UI-thread `Tracked<T>` per session, navigation, settings group, roster order, individual player, inspector selection, history index, match detail, local query and edit draft. Read within the smallest relevant Rune region. Compare incoming values before mutating. A hover update invalidates one row, a privacy change invalidates every identity projection. Use `Live<T>` for latest-wins paint properties such as opacity, pane offset and progress fill. Keep meaningful progress text, accessible state, selection and conditional structure tracked. Never use a paint property to conceal sensitive text.

Workers own HTTP, WebSocket, SQLite WAL and update I/O. Deliver typed results to the UI with session generation, phase or match key and selection generation where relevant. Ignore stale UI deliveries. Cache immutable details by MatchID and index appearances by PUUID. Local flags and alias observations span accounts. Avoid remote work in render callbacks or row realization.

**Visible view updates.** Friends, Requests, Whispers, Blocklist and Shop use Rune wake deadlines while focused. Read failures retry after 5, 15 and 60 seconds. Keep the last good data and offer inline Retry. F5 requests the current social, shop or history view. Never repeat a send, block, invitation or other write automatically. Orb Dev logs synchronization details.

**Recovery.** Fetch season content once per session. Drive phase changes from self presence with the contract's nested and flat fallbacks plus lifecycle events. No idle HTTP loop. Share a paced 2–3 requests/s enrichment queue, prioritize live rows over history and deduplicate requests. On 429 suspend affected work through Retry-After, apply exponential backoff with jitter on repeat failures and pause affected pregame refresh too. Show “Riot is limiting requests · retrying in 18s” once per view. Keep cached values and local edits available. Disable manual retry until eligible. On empty remote 404 check client version freshness before declaring match exit. On auth loss re-enter discovery. Never render tokens, headers or raw service errors.

## 7. Input and verification

- Ctrl+1 Live Match, Ctrl+2 Dodge List when enabled, Ctrl+3 Players / History, Ctrl+, Settings. Keep bindings stable when a route disappears. Ctrl+F focuses directory search. Respect native text editing and IME composition.
- Tab traverses groups and controls. Arrow keys move through rows, Home/End reach boundaries, Enter opens, Space toggles focused switches or disclosures. F2 edits a note. Escape closes only the topmost popup, draft or pane. Trap focus in modal dialogs only. F6 cycles navigation, main and docked inspector.
- Provide accessible names for glyphs, row headers and status cells. Announce phase transitions and new alerts once, never each poll or countdown tick. Expose full permitted truncated text on focus and hover. Target 4.5:1 normal text and 3:1 control boundaries. Apply Kit increased contrast and Windows system colors when requested.

Use synthetic fixtures, fixed clock, deterministic ordering, solid material and offline adapters. With Rune devtools enabled, supply the fixture through the future test harness and pass `--size 1280x800 --snap artifacts/pregame.png` to the app. Capture and return a PNG for every UI test and visual check, including failures and intermediate states. Name files by scenario, dimensions, DPI, density and state. These are planned captures.

| Fixture family | Required captures and checks |
|---|---|
| Connection | Missing client, startup retry, client only, cold menu, populated menu, disconnect and account switch. No stale self card. |
| Select | Choosing, hover, lock, 3/5 counter, unknown queue, long Unicode name, masked flag and canceled select. No enemy rows or leaked note. |
| Game | Both self sides, ten rows, late join, missing portrait and tier art, both lock shapes and post-game pending then complete. Verify stable columns, side labels and single alert. |
| Inspector | Cache hit, partial 7/10, 429 cooldown, recovered, empty, unranked, historical peak, hidden level, draw, zero deaths, zero rounds and missing damage. Capture docked and modal focus return. |
| Directories | Large virtual scroll, filtered empty, note editing, save error, Undo, disabled features and privacy switch with an open profile. Pair screenshots with accessible-tree and clipboard assertions. |
| Settings | Each category, invalid template, encoded preview, updater progress and restart, stale manifest and read-only DB. Capture keyboard rings and reduced motion. |

Run core routes at 1280×800 and 960×640 in both densities. Include 125%, 150% and 200% Windows scaling, large text and high contrast. Inspect wrapping, focus visibility, scroll reach and header persistence. Supplement headless captures with native Windows screenshots for Mica, Windows 10 fallback, tray restoration, OS toast delivery and mixed-DPI monitor changes. Use synthetic identities throughout.
