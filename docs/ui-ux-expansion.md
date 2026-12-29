# Spot UI expansion

Extend the [UI architecture](ui-ux-architecture.md) and its privacy, input and recovery rules.
This spec replaces the old lock glyphs, fixed team examples and corresponding screenshot expectations.
Treat new fields as adapter inputs subject to availability under the [Riot contract](valorant-api.md).

## Shared shell

- Keep the Hex two-tone shell from `rune-theme-opencode` with `k.c.bg_deep` behind the inset `k.c.bg_base` panel.
- Append Shop, Friends and Accounts below Players / History. Keep Settings pinned and existing shortcuts stable.
- Bind Ctrl+4, Ctrl+5 and Ctrl+6 respectively. Restore scroll and focus per route within the current session.
- Preserve the 48px phase and privacy header. Place route controls directly below it when space runs short.
- Use InterVariable 14/20 medium for sections, 13/20 for rows and 12/16 for metadata.
  Reserve IBM Plex Mono for identifiers. Enable tabular figures for counts, scores, balances, times and prices.
- Use rune-kit `Table<S>` for aligned columns, `ListRow` for actions and quiet `Badge` labels.
  Keep the 2px keyboard focus ring separate from status styling. All sizes below use logical pixels.
- Load PNGs on workers through the shared `ImageCache::file_scaled` pipeline at current monitor scale.
  Reserve image bounds during loading. Apply the same privacy projection to text, search and accessibility.

## 1. Agent portraits

Keep the 30px compact or 32px comfortable square, 6px corners and `SurfaceFit::Fill`.
Remove the adjacent state cell and its gap. Use a 48px compact or 56px comfortable agent column.
Draw strokes inside the clip at full opacity over the image. Keep the player column fixed across transitions.

| Phase and state | Portrait treatment |
|---|---|
| PREGAME · Choosing | Empty `k.c.layer_01` slot with 1px `k.c.border_muted` outline. No glyph. |
| PREGAME · Hovered or Selected | 65% image opacity and 1px solid `k.c.border_muted` outline. |
| PREGAME · Locked | 100% image opacity and 1.5px solid outline using the theme's primary text color at 85%. |
| In-Game | 100% image opacity with no status stroke, glyph, tooltip, announcement or reserved lock space. |

- A nonempty CharacterID establishes Selected. Require explicit evidence for Hovered or Locked.
  Pointer hover changes only the row background. Missing art retains the known state's frame.
- On portrait hover or row focus expose “Sage · Selected”, “Sage · Locked” or “Choosing” in select.
  In high contrast use a dashed provisional outline and a solid locked outline in system colors.
- Keep the aggregate enemy lock counter when supplied and valid. Preserve the existing unavailable fallback.
  Never synthesize enemy rows during select. In-game an unknown agent gets a neutral slot.

## 2. Modes and roster grouping

Show one quiet mode badge beside the map. Prefer the current match's verified queue label from
pregame or self presence. Clear stale values on match change. Omit unknown labels.

- Examples include Competitive, Swiftplay, Premier, Team Deathmatch and Skirmish: 2v2.
  Use the confirmed variant for Skirmish. A two-player team alone cannot identify the queue.
- For confirmed customs show Custom Game, with verified mode as secondary text when available.
  A mode identifier alone cannot distinguish Competitive from other queues on the same ruleset.
- In PREGAME count visible allies only. Keep enemy totals tied to the aggregate counter.
  For core matches, deduplicate by Subject and apply these grouping rules in order.

1. In customs move participants with `IsCoach == true` or explicit `IsAssociated == false` out of player totals.
   Missing association data alone leaves a player in the roster. A coach matching both rules appears once.
2. For FFA Deathmatch where each active player's `TeamID == Subject`, render one sticky “Players (14)” heading.
   Preserve service order and mark the local row with a quiet “You” badge beside the name. Omit side colors.
3. Otherwise group by returned TeamID. Resolve allies from the local playing Subject, even on Red.
   Show “Allies · Red (2)” and “Enemies · Blue (2)” or actual uneven counts. Recount on joins and departures.
   For an observing or unresolved self use “Red (3)” and “Blue (2)”. Keep unknown sides under “Players”.
4. Append “Coaches & Observers (n)” only when populated. Use muted 36/44px rows with identity,
   Coach or Observer and known side. Omit agent and combat columns. Keep inspector access by Subject.

Use one scroll area with 28px sticky headings and shared column widths. Preserve the focused Subject
and scroll anchor on changes. Never pad to five, cap at ten or infer missing players from queue size.

## 3. Shop

Place a wrapping wallet strip above Daily Offers. Display “1,250 VP”, “45 Radianite” and
“8,000 Kingdom Credits” with right-aligned amounts. Keep “Daily reset · 14h 22m” at the trailing edge.
Use the offer expiry and update at minute boundaries while visible. Show “<1m” in the final minute.
At expiry mark prices pending and refresh once. Show an em dash for missing values and preserve zeroes.

### Daily Offers

- Preserve the four offers in service order. Use four equal columns with 12px gaps at 836px available
  grid width or above, otherwise two columns by two rows. Measure after sidebar, insets and inspector.
- Give each card a `k.c.layer_01` surface, 8px radius, 0.5px muted border and 12px padding.
  Tint the top and left edges with `contentTiers.highlightColor` at 12% fading to transparent over 56px.
- Center the skin PNG in a 112px-high image area using `SurfaceFit::Fit`. Preserve the entire silhouette.
  Keep the name below in a two-line slot. Align the tier label left and “1,775 VP” right on the final line.
- Use neutral edges for unknown tiers and retain name and price if art fails. Expose full names on focus.
  Keep offers informational. Avoid purchase controls or pointer cues on static cards.

### Featured Bundle and Night Market

- Follow the grid with a single 88px Featured Bundle strip. Fit art in a 144px leading slot,
  place the title centrally and align the returned discounted bundle total at the trailing edge.
  Show a struck original only when supplied and higher. Never sum item prices to estimate the total.
- Render Night Market only for active, unexpired `BonusStore` offers. Reuse the grid with a “−35%”
  badge, prominent discounted VP and muted struck original. Remove the entire section on expiry.
- Reserve four loading slots on first load. Distinguish no offers from a failed refresh with one Retry.
  Clear wallet, offers and timers immediately on session change. Reject late results from the prior account.

## 4. Friends

- Pin a labeled “Search friends” `TextInput` above the list. Ctrl+F focuses it. Match visible Riot ID
  and tag locally, case-insensitively. Apply search before counting and omit empty groups.
- Use sticky disclosure headers in order In-Game, Online / Menu, Away, Offline with filtered counts.
  Default Offline closed. Expand matches during search and restore disclosure state when cleared.
- Use 44/52px rows with a 6px status dot, medium name, muted tag and one trailing activity pill.
  Use theme accent for playing, success for online, warning for away and a hollow muted ring for offline.
- Show “In-Game · Ascent · 8–6”, “Competitive · Party 2/5” or “In Menus” from fresh presence.
  Drop unavailable segments and clear stale activity. Expose status in text even without a pill.
- Sort by projected name within each group. Preserve selection by PUUID across presence changes.
  Wrap the pill below the ID when necessary. Keep the full row clickable, including the pill.
- Click or Enter on any friend, including offline, opens the existing Player Inspector by PUUID.
  Restore focus on close. If filtered out, return to search. Keep the existing drawer breakpoint.
- Distinguish “No friends yet”, “No results” with Clear search, and “Friends unavailable” with Retry.

## 5. Accounts and Waiting for Riot Client

Reuse one saved-account list on Accounts and below the waiting message, before local history links.
When empty, show “Sign in through Riot Client with Stay signed in enabled to save an account.”
Explain beside the list that Spot stores local Riot Client sessions encrypted with Windows DPAPI.
Spot never requests or stores passwords. Keep session contents out of UI, diagnostics and notifications.

- Use 64px minimum rows on `k.c.layer_01` with aligned Riot ID, region badge, Current, Peak, Level,
  session status and a neutral “Switch & Launch” button. Mark the connected account “Current”.
- Reuse the 22/24px current rank PNG with RR and independent peak PNG with division and act on focus.
  Label cached age. Preserve Unranked, hidden level and missing-data fallbacks from the inspector.
- Below 800px available width move ranks and level to line two. Keep status beside the action.
  Allow wrapping at large text sizes. Disable switching to the current account.
- When connected show “Save Current Account”. Validate “Stay signed in” before saving.
  If off or unverified, explain how to sign in again through Riot Client and leave existing records intact.
  Update by PUUID on success, mark Ready and confirm inline. Never duplicate a renamed account.
- For “Needs sign-in” disable switching and direct the user to sign in again and save the renewed session.
  Keep saved stats readable. Never present an embedded credential form.
- While `VALORANT-Win64-Shipping.exe` runs, disable every switch action in both locations.
  Show one inline “Close VALORANT to switch accounts” notice above the list and recheck on activation.
- One click on a Ready account starts “Switching…” then “Launching…”. Block concurrent actions.
  Clear prior live state immediately. Confirm the new Subject before displaying its data.
  On failure restore controls, explain the failed step and offer Retry or sign-in as appropriate.

## Verification plan

Capture and return Rune `--snap` PNGs for every UI check using synthetic data and a fixed clock.
Cover both densities at 1280×800 and 960×640, high contrast, large text and keyboard focus.
Include select transitions, icon-free core rows, uneven customs, observers, FFA and team modes.
Capture both shop grids, expiry, Night Market present and absent, friend regrouping and inspector return.
Check both account surfaces with no client, invalid save, expired session, running game and switch failure.
Pair account-switch and masked-search captures with accessibility checks for stale or hidden identities.
