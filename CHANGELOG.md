## Unreleased

## Orb 0.9.10

### new

- Restructured Settings into six focused sections (General, Appearance, Privacy, Features, External Links, Diagnostics & About).
- Added independent toggles for **Respect Incognito Names** and **Respect Hidden Account Levels**, configurable **Live Match Columns**, **Close Button** behavior (Minimize to Tray or Exit), **Party Detection**, and **Match Found Notification**.

### improvements

- Live matches detect phase transitions immediately and load ally/enemy ranks faster.
- Recent form shows wins, losses and draws as W, L and D. Matches without a result no longer show clock icons.
- Orb checks the local Riot Client for missing public player names and unresolved names in recorded matches.
- Agent select shows a question mark before a pick, a gray overlay for a tentative pick and the full-color portrait after lock-in.
- Removed the Account Manager feature and its saved account data.

### fixes

- Hardened mid-game startup, phase sync, queue and mode labels (such as Swiftplay), Deathmatch and Custom Observer outcomes, partial name batches, and match finalization.
- Disconnected custom games with no rounds played now show “No result” in Match History.
- Orb retries missing Riot IDs after a match, keeps known names when a lookup returns empty fields, and preserves Agent Select rank and party state across updates.
- Live Match shows “Riot ID unavailable” when Riot returns no name and Streamer Mode is off, and shows private account levels when level privacy is turned off.
- The Riot rate limit banner counts down every second and disappears when the wait ends.

## Orb 0.9.9

### new

- Match History suggests filters as you type. Pick a suggestion or use quick filters for wins, ranked games, flagged players and more.
- Filter matches by Act, month or custom dates. The filter menu shows how many matches each option would include.
- Remove saved accounts from Account Manager.

### improvements

- Streamer Mode hides Incognito names during agent select and play. Completed matches show available Riot IDs in search, match details and Insights.
- Player searches recognize Unicode case variants and equivalent accent spellings.
- Match history, player lookups and chat now load in the background. Load older chat messages without losing your place.
- Match History shows the active sort order alongside your filters.

### fixes

- Account switching preserves trusted-device sessions and handles temporary Riot Client startup errors.
- Orb repairs outdated rosters so removed players no longer appear in match searches and Insights.
- Different chat messages of the same length sent at the same time no longer overwrite each other when Riot omits the message ID.

## Orb 0.9.8

### improvements

- **Faster Match History queries and smoother typing:** Added covering SQLite indexes and streamlined player-search and Insights queries (up to 60–79% faster p95 latency on large histories), and cached live search previews and suggestions across frames to eliminate typing frame spikes.
- **Smaller binary & native Rune UI polish:** Removed a duplicate TLS crypto stack to trim binary size, adopted native `rune-kit` dividers and badges for better accessibility, and keyed dynamic UI elements consistently across all views.

### fixes

- **Runtime stability:** Removed potential panic paths in diagnostics logging, legacy migration, Riot session updates, and live Twitch detection.

## Orb 0.9.7

### new

- **Chat Archive with instant full-text search:** Automatically archives Team, All, Agent Select, Party, and Whisper messages locally with instant full-text search, channel filter pills, `My messages` toggle, highlighted search matches, `View match` links, Streamer Mode sender protection, and a **Settings → Features → Chat Archive** toggle.
- **Extended match metrics:** Store and filter by ACS, HS%, ADR, First Bloods, Aces, match duration, surrenders, season/act, and player rank/level snapshots directly from Riot match details.

### improvements

- **Human-Language Search v3 & unified `Understood:` live preview:** Support symbolic operators (`>30% hs`, `>=25 kills`, `<10 deaths`), ranges (`15-25 kills`, `positive/negative rr`), calendar-aware dates (`today`, `yesterday`, `this week`, `last weekend`, `this month`), `OR` groups (`Ascent or Bind`), worst-metric sorts (`worst kd`, `lowest rr`), removable live chips, and 1-click zero-result recovery (`Ignore "..."` / `Drop "..."`) across Match History and Chat Archive.
- **Search bar keyboard & focus polish:** Keep input focus intact when pressing `Enter` to pin filters as chips, support `Space`/`Enter` on suggestion chips, and align committed filter chips with live preview chips.

### fixes

- **In-app auto-updater staging state:** Reuse a single `rune-update` platform instance across update checks, prevent background checks from clearing an already-staged update, and handle already-installed restarts without triggering `No staged update ready to install.`.

## Orb 0.9.6

### improvements

- **Optimistic UI with automatic rollback:** Unblock, Live Match Block/Unblock, Friend Requests (accept, decline, cancel), and Party Open/Closed toggles now update the interface immediately and roll back cleanly if Riot rejects the request.
- **Bulk tracker exclusions:** `Open All`, `Open Team`, `Open Allies`, and `Open Enemy Team` now skip yourself and your party (duo/stack) by default, with configurable toggles under **Settings → External Links**.
- **Native Riot party codes:** Removed the custom `orb://join/<code>` link button in favor of Riot's native 6-character party code (`Copy code`).

### fixes

- **Fresh-match `Seen` count:** Excluded the active live match from the `Seen` column so first-time players in a new lobby show `—` instead of `1×`.
- **New whisper conversations:** Treated HTTP 404 when loading whisper history for a friend with no prior messages as an empty chat instead of a load error.

## Orb 0.9.5

### new

- **Filter System v2 in Match History:** Edit filter chips directly (including multi-value toggling), save/update/rename named Saved Views, sort full SQLite results by newest, oldest, kills, K/D, or RR change, filter by server, deaths, assists, and RR, and get single-filter removal suggestions when a query returns zero matches.
- **Direct Live Match blocking:** Block or unblock players on Riot directly from the Live Match roster during Agent Select and in-game with inline confirmation.
- **Switchable feature pages:** Choose whether Players, Shop, Friends, and Blocklist appear in the sidebar without losing saved matches or Riot account data.
- **Lightweight Windows 11 setup stub (`OrbSetup.exe`):** Replace the 41 MB dual-mode installer with a dedicated 0.64 MB High-DPI dark-mode native Windows 11 stub (`~14.2 MiB` total installer) that suppresses window flicker on fast installs.

### improvements

- **Automatic background sync:** Remove all seven generic Refresh buttons across Friends, Requests, Whispers, Blocklist, Shop, and Static Data. Views stay current automatically via Riot WebSocket events and focused polling, pause when Orb loses focus, offer inline `Retry` actions on failure, and support `F5` for manual sync.
- **Full-history search & inspector:** Match PUUIDs and rename history in bare quick search (while respecting Streamer Mode), open match details beyond the recent 200-match cache, and compute Encounter Inspector ally/enemy records across the entire SQLite database.
- **Menu recent games:** Populate the Menu recent-match strip and last-match summary directly from local recorded matches in live sessions.
- **Remove legacy Match History Depth setting:** Recorded matches remain permanently available in Match History.

### fixes

- **Auto-updater manifest (`latest.json`):** Emit valid `rune-update` `schema: 1` manifests validated by `rune-update`'s parser during packaging and unit tests, and support `schema: 1` in the portable update check fallback.
- **Riot blocklist decoding:** Display the Riot blocklist cleanly when the client returns both `name` and `game_name` fields on the same row.
- **Whisper reliability:** Preserve loaded messages, unsent drafts, and send errors when a background message read fails.
- **Toast layout:** Keep status notifications and action buttons inside the window at all sizes, including minimum width.

## Orb 0.9.4

### improvements

- Migrate auto-updates and Windows release packaging from Velopack + `.NET 10` to official pure-Rust **`rune-update`** (`.tar.zst` bundles + `latest.json` GitHub Releases feed).
- Replace C `zstd` (`zstd-sys`) and the custom Win32 directory watcher with official **`rune-zstd`** and **`rune-fs-watch`**, remove the unused `reqwest` `zstd` feature to eliminate C `zstd-sys` from builds, and add an opt-in **`perf-monitor`** feature (`rune-perf-monitor`).
- Optimize SQLite WAL PRAGMAs (`mmap_size = 0`, `journal_size_limit = 8 MiB`, `wal_autocheckpoint = 1000`), enable indexed `queue_id` and `players` / `riot_id_history` lookups in Match History filters (~3x faster ranked map queries), and collapse `query_history_insights` into a single `recorded_matches` pass with a `LEFT JOIN` for teammates.
- Eliminate per-frame `RecordedMatch` / `HistoryInsights` / `Kit` clones and eager AI prompt formatting in UI views, expand CI test coverage to all integration test suites with shared rust-cache keys, resolve all `clippy --all-targets` warnings, and unify offline empty states and Settings copy across views.

### fixes

- Hide party controls when only Riot Client is open. An absent party no longer shows a 404 warning.
- Keep the tag and all whisper actions visible for long Riot IDs. Hover over the name to see the full ID.
- Group mobile-only friends under Offline and show the active game when a friend has multiple presences.
- Resolve a full Riot ID to a unique PUUID before blocking. Keep the entered ID if the request fails and prevent duplicate submissions.

## Orb 0.9.3

### new

- Add **Local Insights** (`Matches | Insights`) inside Match History powered by 100% local SQLite aggregation: Map win-rate bars, Agent performance (Avg K/D/A), and Streamer-Mode-safe Played Together teammate stats, with 1-click drill-in back to filtered matches.
- Add **Party Control** (`/parties/v1/...`) on the Menu dashboard and Friends list: view party members and ready status, toggle Open/Closed access, generate/copy/disable party codes and `orb://join/<code>` links, join parties by code, and invite online friends directly.
- Add **Friend Requests** (`/chat/v4/friendrequests`) inside Friends to accept/decline incoming requests, cancel outgoing requests, and add friends by `Name#TAG`.
- Add **Account Restrictions / Queue Penalty** status (`GET /restrictions/v3/penalties`) with live countdown on the Menu dashboard and Accounts tab.
- Show signed **Competitive RR deltas** (`+19 RR` / `-14 RR`) in Match History rows and detail headers, global **`Ctrl+F`** search focus across all searchable pages, and a **Whisper → Encounter Inspector** jump button.

### ui & ux

- Unify centered, minimalist empty states across Live Match, Friends, and Shop (`Waiting for Riot Client` with a single `Launch Riot Client` action).
- Add multi-select filtering with checkmarks and keyboard submit in the Match History `+ Filter` popover, and fix the popover search input width overflow.
- Protect party badges (`P1`, `P2`, …) from colliding with long player names in Match History details, and clean up sidebar offline indicators and header spacing.

### fixes

- Remove the local Deceive-style XMPP presence proxy (which broke chat and sign-in on newer Riot Client TLS checks) and launch Riot Client visibly without `CREATE_NO_WINDOW` so it no longer drops into `AppBackground` mode after startup.
- Receive incoming Friends whisper messages automatically via local chat events and active-drawer polling, preserve unsent drafts when re-clicking or switching friends, wrap long chat messages, show local message timestamps, and surface send failures cleanly.
- Fix Windows `Ctrl+1..8` / `Ctrl+,` navigation shortcuts and make `Esc` close popovers, menus, and drawers even while a text input is focused.
- Resolve player names from recorded matches and the active account in the Player Inspector instead of falling back to `"Player"`, and close external-link menus on outside clicks and sidebar re-selection.

## Orb 0.9.2

### new

- Replace the legacy Match History query syntax with an offline **English-only natural-language search** (e.g. `ranked wins on Haven`, `Jett games with 20+ kills`), complete with removable filter chips, history-driven suggestions, typo tolerance, and dynamic catalog maps and agents.
- Configure **profile and match links per website** in Settings › External Links (Tracker.gg, vtl.lol, or custom HTTPS templates), drag to reorder defaults, and use the same website picker across match details and player profiles.
- Add an opt-in, sanitized **local session recorder** (`dev_capture.db`, disabled by default) and deterministic offline mock replay test suite.

### improvements & performance

- Show **“Copied”** on prompt buttons and a green check on icon buttons for two seconds, and surface clipboard errors instead of ignoring them silently.
- Speed up the Match History **Dodge List filter by ~90x** (from ~671 ms to ~7.4 ms on 5,000 matches / 50,000 player rows) via indexed SQLite joins, and add a repeatable SQLite scale benchmark.

### fixes

- Harden the local presence proxy against split UTF-8 and XML chunks, launch Riot Client directly without the proxy in Online mode, and show clearer recovery states when Riot's local chat endpoints return HTTP 404 or 503.
- Register the Orbit window icon across native Windows scenes and add the missing scrollbar to Settings.

## Orb 0.9.1

### fixes

- Preserve Riot's regional chat server selection in Invisible and Mobile modes. Fully exit Riot Client and Orb after updating, then launch Riot Client from Orb to reload the chat configuration.
- Show a retry action when the friends list fails to load. Keep the roster available if only presence details fail.
- Clear stale social data on account changes and improve tray window handling.
- Recognize remakes separately in match history and improve scrolling in long lists.

## Orb 0.9.0

### new

- Add **Friends Whisper Chat** (`/chat/v6/messages`): clicking a friend opens a right-side Whisper chat drawer to read recent messages and send live Riot whispers (works as soon as Riot Client is open).
- Add a dedicated **Blocklist** page (`/chat/v4/blocked`) in the sidebar to view blocked Riot players, block players by `Name#TAG`, and unblock players directly from Orb.

## Orb 0.8.0

### new

- Upgrade SQLite to **Schema v3** with a normalized `recorded_match_players` table, party-size indexing, and automatic v2→v3 backfill so complex Match History filters run across 100% of recorded matches in under 2 ms.
- Replace the old Match History cycle buttons with a **Linear-style Complex Filter System**: unified search & token bar (`map:ascent`, `vs:alice`, `me:jett`, `q:ranked`, `kd>=1.5`, `last:30d`, `party:duo`, `has:dodge`, `is:ot`), categorized **`+ Filter`** cascading popover, interactive 3-segment composable chips (`[Field | op | value | ×]`), and true full-database aggregate stats (`matches · W/L/D · WR% · K/D`).

## Orb 0.7.0

### new

- Add **Invisible / Mobile Mode** (Deceive-style native Rust local Config + XMPP presence proxy): appear Offline or Mobile to Riot friends without leaving party, agent select, or team chat, with zero memory injection and instant live switching without restarting Riot Client.
- Add **Native Windows System Tray** (`Shell_NotifyIconW`) with left-click restore, right-click context menu (`Open Orb`, `Online` / `Invisible (Offline)` / `Mobile`, `Quit Orb`), and working `Start Minimized to Tray`.
- Automatically route Riot Client launches, Account Switches, and Add Account sign-ins through Orb's local presence proxy so Invisible Mode stays active with zero online flash.

## Orb 0.6.2

### new

- Add **Party / Stack Detection**: exact premade party badges (`P1`, `P2`, …) in Match History Detail (from `match-details` `partyId`), exact local party detection in Live Match via `/chat/v4/presences`, and a lightweight paced 1-last-match heuristic for other players in your lobby.
- Automatically finalize completed matches in SQLite on post-game and on session reconnect (extracting outcome, round score, per-player K/D/A, and party IDs) so finished matches and Deathmatches no longer stay `Pending`.

### fixes & polish

- Fix the Dodge List note `Save` button overflowing off-screen in the right-side Encounter panel, replace `FFA` with `DM`, omit redundant `—` dashes on DM rows, fix singular `"Seen in 1 match"`, and remove the redundant clock icon on `Pending` / `DM` Match History rows.
- Refresh `README.md` copy and screenshots and add an MIT `LICENSE`.

## Orb 0.6.1

### ui & ux

- Replace the left Match History vertical bar with a clean 14 px directional outcome mark (`Win` / `Loss` / `Draw` / `Pending`) paired with a tinted tabular score (`13–9`).
- Replace the `<` back chevron in Match History detail with a native desktop `← Match History | <Map>` header button.
- Add native Rune `SortableList` drag-and-drop reordering with a left `⋮⋮` grip handle (and `Alt+↑` / `Alt+↓` keyboard support) in Settings › External Links, removing the `^` / `v` buttons and cleaning up user-facing copy.

### improvements

- Gate background update checks on the `Automatic updates` toggle (on startup + every 6 hours) and add a unit test ensuring every `AppSettings` key stays documented in the AI agent prompt.
- Add `Swatinem/rust-cache@v2` to the GitHub Actions release workflow and exclude `scripts/*.ps1` from GitHub language stats via `.gitattributes`.

## Orb 0.6.0

### new

- Remove the right-hand Riot-API player tracker drawer from Live Match and expand the roster to a full-width scout table with zero-extra-request **Act WR (Games)**, local **Seen** counts, right-aligned tabular numerals, 2 px amber Dodge rails, and inline Copy / Dodge / Open row actions.
- Add dynamic **Open Team / Open All** split-buttons in Live Match team headers and map banner using native staggered Win32 `ShellExecuteExW` (respecting the user's dynamic `external_tools` order and Streamer Mode privacy).
- Replace the Riot-API inspector on Players & Dodge List with a 100% local SQLite **Encounter History** panel (As Ally / As Enemy W–L cards, Dodge note, Rename History timeline with date ranges, and clickable local matches).

### improvements

- Unify split-buttons (`Tracker.gg | ▾`, `Open Team | ▾`) into a single pill with matching height and a 0.5 px inner divider.
- Remove the sidebar connection status footer to keep navigation clean.

## Orb 0.5.4

### ui & ux

- Upgrade dark theme contrast and surface hierarchy (`text_faint` WCAG AA, clearer card elevation, crisp high-contrast primary buttons).
- Replace dead offline toolbars and stretched text strips with centered disconnected states across `Friends`, `Shop`, and `Live Match`, including an `Open Riot Client` action.
- Add a sidebar connection status footer (`Riot Client offline` / `Riot Client ready` / `VALORANT connected`), dimmed offline indicators on unavailable tabs, and a header `Streamer Mode` indicator.
- Move copy buttons directly next to their values (Riot ID in the inspector, `config.toml`, `data.db`, and `manifestId` in Settings) with inline 2-second checkmark feedback.
- Replace `Open in…` with a dynamic split-button using the first enabled External Link as 1-click default plus a dropdown for additional tools, and add reorder controls in Settings.
- Replace the layout-shifting footer toast bar with a floating bottom-right toast overlay that auto-dismisses transient notifications.
- Add a visual download progress bar to Settings › About & Updates and separate `Idle` from `Up to date`.

### fixes

- Keep the Friends list working when only Riot Client is open (`WaitingForValorant`), auto-load Friends on connect, and report local chat fetch failures instead of silently doing nothing.

## Orb 0.5.3

### fixes

- Replace `taskkill.exe` with native Win32 process termination (`CreateToolhelp32Snapshot` + `TerminateProcess`, including `Riot Client.exe`) and launch Riot Client with `CREATE_NO_WINDOW` so zero console windows ever flash on account switch.
- Auto-refresh saved DPAPI account sessions on connect and before switching so Riot Client's rotating refresh tokens stay valid.
- Detect Riot Client Sign Out and rejected/expired sessions automatically, clearing stale session blobs so accounts flip to `Needs sign-in` instead of staying `Ready`.
- Wire real Velopack auto-updates (`UpdateManager` against GitHub Releases) with download progress, `Restart to Update`, silent startup checks, and a portable/dev release-feed check.

### improvements

- Add an `Add Account` flow that clears only local Riot Client session state without calling Sign Out (preserving existing saved sessions).
- Remove the non-functional `Launch VALORANT after switching accounts` option and shorten the account action button to `Switch`.

## Orb 0.5.2

### fixes

- Clear stale live-match state when returning to the menu and ignore late match or rank events from previous lobbies.
- Clear active rate-limit banners on account switch or logout, and expire cooldowns cleanly when overlapping HTTP 429 retries finish.
- Prevent older player observations from overwriting newer Riot IDs or Streamer Mode privacy flags in SQLite.

### testing

- Add deterministic Tear property tests (`tear-pbt`) and a stateful session model (`tear-host`, `scripts/test-sessions.ps1`) for account switching, lobby lifecycle, SQLite integrity, and rate-limit cooldowns.
- Run Tear property and session regression tests automatically in the Windows release workflow.

## Orb 0.5.1

### SQLite

- Speed up player lookups, recent players and the Dodge List. Save lobby names in one transaction.
- Avoid reloading 200 matches on rank updates and Dodge List edits.
- Preserve privacy flags during name refreshes and keep late live updates from replacing completed match results.
- Upgrade existing databases automatically. The new indexes use additional disk space and can make individual player writes slower.

## Orb 0.5.0

### new

- Switch between Inter, Segoe UI and Calibri in Settings > Appearance & Privacy. The change applies immediately. Existing configurations keep Inter.

### performance

- Solid Dark uses Rune's CPU renderer to avoid initializing a graphics driver at launch. Mica keeps DirectX 12.
- Load the local database after the first frame and decode images as needed. Fetch player aliases in one batch.
- Reduce idle CPU use with native Windows folder notifications and adaptive Riot checks.
- Add a repeatable Windows benchmark in `scripts/bench.ps1`. Build with `--features tooling` for headless snapshots.

## Orb 0.4.3

### privacy

- Twitch live detection is off by default. Streamer Mode stays on by default. Explicit preferences in existing configurations are preserved.

## Orb 0.4.2

### new

- Toggle Account Manager under Settings > Features. Turning it off hides Accounts and its shortcut, pauses account updates and preserves saved sessions.

### improvements

- Replace result badges with directional marks for wins and losses and a neutral line for draws.
- Load the shop automatically when VALORANT connects. Keep offers visible during refresh and show a retry action only after failures.

### fixes

- Keep copy, profile links and close controls visible for long Riot IDs.
- Prevent duplicate shop requests and stuck loading states. Respect Riot cooldowns and avoid showing a failed wallet request as a zero balance.

## Orb 0.4.1

### new

- See KAST, damage differential per round, first kills, first deaths and opening duel win rate in the player inspector. KAST uses a five-second trade window.
- Compare agents and maps across loaded competitive matches from the last 90 days. See how often the selected agent played on this map. Use Load older to expand the sample by up to 20 matches at a time.
- Copy a diagnostic prompt in Settings > About & Updates. It asks a local AI agent to investigate logs, redact private details and request approval before publishing a GitHub issue.

### improvements

- Reuse recent competitive updates and cached match details, cancel obsolete inspections and honor longer Riot cooldowns.

### fixes

- Show signed RR changes from competitive updates when available, including zero.

## Orb 0.4.0

### new

- Spot is now Orb, with the Orbit icon on Windows, in the installer and in the sidebar.
- Install Orb separately and close Spot before the first launch. Orb imports the previous local database and settings once, keeping the originals intact. Later changes are independent.
- Choose whether switching accounts launches VALORANT or only opens Riot Client.
- Enable optional rotating local diagnostic logs under Settings > General.

### improvements

- Streamline match history and the waiting screen, resize settings, and bound the rank and shop caches.

### fixes

- Clear stale account data on sign-out, recognize newer persistent sessions, and verify the active account before saving.
- Recover missing player names from local history and use agent names when Riot IDs are unavailable.

## Spot 0.3.0

### new

- twitch live detection: check whether players in your match are currently streaming VALORANT live on Twitch (`game.id == 516575`) via a single batched HTTP/2 `gql.twitch.tv` request, with a purple `LIVE` badge in Live Match, a clickable stream card (`Watch` + viewer count + title) in the Player Inspector, strict Streamer Mode suppression, and a toggle under Settings › Features
- recorded match history: automatically persist every match observed while Spot is running across all accounts in `data.db`, with stats-first rows (`3px` outcome bar, Agent, K/D/A, Score, Map, Queue, Account), account/queue/search filters, and native Hex panel-header chevron drill-in to the full 10-player scoreboard

### improvements

- performance: replace sequential match-detail and MMR loading with 4-way HTTP/2 multiplexing, single-flight `match_id` deduplication, a 60-second MMR TTL cache, shared `429 Retry-After` cooldowns, and single-query SQLite batch hydration (~4–6× faster uncached history, ~1–5 ms cached)
- live match: keep the banner and roster full-width with a fixed `220px` Player column and native `.truncate()` ellipsis so Current Rank, RR, Peak Rank, and Level sit immediately beside the player name
- sidebar & shell: adopt authentic Hex neutral selection (`k.c.pressed` for Sidebar & Settings navigation, `k.c.layer_03` for selected table rows)

### fixes

- match history: fix uneven toolbar spacing and resolve queue mode from `mode_id` / FFA fallback when Riot omits `QueueID`
- live match: hide trailing Dodge notes when the Player Inspector is open so narrow viewports never clip notes

## Spot 0.2.0

### new

- live match: automatic background authentication via the local Riot lockfile, `ShooterGame.log`, and local WAMP WebSocket with mid-match startup hydration, live queue detection (`In Queue`), Agent Select lock states, and map splash banners cached from `valorant-api.com`
- live match: dynamic roster support for Competitive, Unrated, Deathmatch (unified FFA table), and Custom Games (2v2, Coaches, and Observers) with real Agent portraits, Current Rank, dedicated RR column, Episode 1–4 normalized Peak Rank, and Account Level
- inspector: click any player to view K/D, ACS, ADR, HS%, Win Rate, an aligned tabular match history (`Res`, `Map`, `Score`, `K/D/A`, `ACS`, `HS%`, `RR`), Riot ID rename history, one-click Riot ID copy, and customizable `Open in…` external tracker links
- dodge list: local cross-account SQLite (WAL) player flagging with optional notes, inline amber indicators in Live Match, and optional count-only Windows toast notifications
- shop & friends: live Daily Storefront (`POST /store/v3/storefront`), VP/RP/KC wallet balances, Featured Bundles, Night Market, and searchable Friends presence grouped by live status
- accounts: Windows DPAPI-encrypted local account switcher with cached rank snapshots and safe Riot Client session handoff
- settings: Hex-style two-tone Rune shell in high-contrast Solid Dark (plus optional Windows 11 Mica), Streamer Mode (on by default), central hot-reloaded `config.toml` with copyable AI Agent prompt, Windows Autostart, and Velopack delta auto-updates

### fixes

- riot api: batch `PUT /name-service/v2/players` in chunks of 10 so large lobbies no longer drop Riot IDs as `Unknown`
- riot api: fetch self account level from `/account-xp/v1/players/{puuid}` and serve cached SQLite match history instantly while respecting `429 Retry-After` cooldowns
