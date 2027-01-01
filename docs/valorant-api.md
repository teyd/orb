# Valorant Local & Remote API Specification (Verified)

> Audited against `https://valdocs.prometheuz.me/` (OpenAPI 3.1.0, v0.10.1), `https://valorant-api.com/`, and live read-only probes against Riot Client + VALORANT (`eu` shard, Patch `release-13.11-shipping-8-6022148`).

---

## 1. Local Discovery & Automatic Authentication

### Files on Windows (MUST open with `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE` / `share_mode(0x7)`)
1. **Riot Client Lockfile:** `%LOCALAPPDATA%\Riot Games\Riot Client\Config\lockfile`
   - Single-line format: `name:pid:port:password:protocol`
   - Local HTTP base: `https://127.0.0.1:{port}` (self-signed TLS certificate)
   - Local WebSocket: `wss://127.0.0.1:{port}/` (self-signed TLS certificate)
   - Auth header: `Authorization: Basic base64("riot:" + password)`
2. **VALORANT Log:** `%LOCALAPPDATA%\VALORANT\Saved\Logs\ShooterGame.log`
   - `X-Riot-ClientVersion`: parsed from `CI server version: <version>` (fallback: `GET https://valorant-api.com/v1/version` -> `data.riotClientVersion`).
   - `{region}` and `{shard}`: parsed from `https://glz-{region}-1.{shard}.a.pvp.net` (or `https://pd.{shard}.a.pvp.net`).
   - **Important:** Do **NOT** use `/riotclient/region-locale` (returns LoL platform IDs like `EUW1`) or `/chat/v1/session` (`region` can mismatch Valorant shard) for Valorant region/shard discovery.

### Local Endpoints (`https://127.0.0.1:{port}`)
- `GET /entitlements/v1/token` -> `{ accessToken, token, subject, issuer, entitlements }`
  - `accessToken` -> `Authorization: Bearer <accessToken>`
  - `token` -> `X-Riot-Entitlements-JWT: <token>`
  - `subject` -> local player's immutable `puuid`
  - *Note:* During Riot Client startup, returns `400`/`500` (`"Entitlements token is not ready yet"` / `"RPC_ERROR"`); retry with backoff.
- `GET /player-account/aliases/v1/active` -> `{ active, game_name, tag_line, created_datetime }` (works even when only Riot Client is running).
- `GET /player-account/aliases/v1/lookup?gameName=...&tagLine=...` returns an array of `{ alias: { game_name, tag_line }, puuid }`. Encode each query value and require a unique match for the full Riot ID before blocking. Cached aliases can belong to a different player after a rename.
- `POST /chat/v4/blocked` uses `ChatBlockPid` in the client's `GET /swagger/v3/openapi.json`. Orb sends `{"puuid":"<resolved PUUID>"}`. The documented success response is HTTP 204 with no body. Refresh with `GET /chat/v4/blocked`. The friend request fields `game_name` and `game_tag` do not identify a block target.
- `GET /chat/v4/presences` -> `{ presences: [...] }`
  - `product` can be `"valorant"`, `"riot_client"`, `"league_of_legends"`, `"bacon"`, etc. — parse with a string/fallback variant.
  - A player can have multiple records. Group by PUUID and prefer an active game over the launcher. Orb groups mobile-only and offline records under Offline.
  - `private` is Base64 JSON only when `product == "valorant"` and non-empty.
  - **Defensive `sessionLoopState` extraction** (Riot alternates between flat and nested JSON):
    ```text
    private.matchPresenceData?.sessionLoopState
      ?? private.sessionLoopState
      ?? private.partyOwnerSessionLoopState
      ?? private.partyPresenceData?.partyOwnerSessionLoopState
    ```

### Local WebSocket (`wss://127.0.0.1:{port}/`, WAMP v1)
- Subscribe frames:
  - `[5, "OnJsonApiEvent_chat_v4_presences"]`
  - `[5, "OnJsonApiEvent_riot-messaging-service_v1_message"]`
  - `[5, "OnJsonApiEvent_rnet-lifecycle_v1_product-context-phase"]`
- Incoming event frame:
  - `[8, "<eventName>", { "data": <payload>, "eventType": "Create"|"Update"|"Delete", "uri": "<uri>" }]`
- Phase transitions:
  - `MENUS` <-> `PREGAME` <-> `INGAME`
  - `OnJsonApiEvent_chat_v4_presences` does **not** fire on teammate agent hovers/locks -> run a lightweight 1.5–2.0s poll on `/pregame/v1/matches/{id}` **only while in `PREGAME`** (in addition to RMS `ares-pregame` events).
  - Post-Game is detected on the `INGAME -> MENUS` transition using the stored `coreGameMatchId`.

---

## 2. Remote Endpoints & Required Headers

All `glz`, `pd`, and `shared` endpoints require:
1. `Authorization: Bearer {accessToken}`
2. `X-Riot-Entitlements-JWT: {entitlementsToken}`
3. `X-Riot-ClientVersion: {riotClientVersion}`
4. `X-Riot-ClientPlatform`: Base64-encoded `{"platformType":"PC","platformOS":"Windows","platformOSVersion":"10.0.26200.1.256.64bit","platformChipset":"Unknown"}`

> **Critical Gotcha (verified live):** Missing `X-Riot-ClientPlatform` or `X-Riot-ClientVersion` returns HTTP `400`. A **stale** `X-Riot-ClientVersion` returns HTTP `404` with an empty body — indistinguishable from "not in match" unless version freshness is verified.

### Game Lifecycle (`https://glz-{region}-1.{shard}.a.pvp.net`)
- `GET /session/v1/sessions/{puuid}` -> `{ loopState: "MENUS"|"PREGAME"|"INGAME", loopStateMetadata }` (`404` when `VALORANT.exe` is not running).
- `GET /pregame/v1/players/{puuid}` -> `{ Subject, MatchID, Version }`
- `GET /pregame/v1/matches/{preGameMatchId}` returns allied players and may return a null `EnemyTeam`. Team size and lock count do not establish that player identities are available. Orb Dev logs request duration, slot count, nonempty Subject count and the number of nonzero UUID-shaped subjects. These counts do not verify identity or uniqueness. No opponent identifiers are logged by this diagnostic.
  - `CharacterID`, `QueueID`, `PreferredLevelBorderID`, and `SeasonalBadgeInfo.SeasonID` can be `""` (empty string) rather than valid UUIDs.
  - `PlayerIdentity`: `{ Subject, PlayerCardID, PlayerTitleID, AccountLevel, PreferredLevelBorderID, Incognito, HideAccountLevel }`.
- `GET /core-game/v1/players/{puuid}` -> `{ Subject, MatchID, Version }`
- `GET /core-game/v1/matches/{currentGameMatchId}` -> all 10 `Players[]` (`Subject`, `TeamID: "Blue"|"Red"`, `CharacterID`, `PlayerIdentity`, `SeasonalBadgeInfo`), `MapID`, `GamePodID`, `ModeID`, `ProvisioningFlow`.
  - *Note:* `core-game` does **not** return `QueueID`; retain it from `pregame` or self presence.

### Player Data & Content (`https://pd.{shard}.a.pvp.net` & `https://shared.{shard}.a.pvp.net`)
- `GET https://shared.{shard}.a.pvp.net/content-service/v3/content` -> `Seasons[]` (`ID`, `Name`, `Type: "episode"|"act"`, `StartTime`, `EndTime`, `IsActive`).
- `PUT https://pd.{shard}.a.pvp.net/name-service/v2/players`
  - Body: `["puuid1", "puuid2", ...]` -> Response: `[{ DisplayName, Subject, GameName, TagLine }]`.
  - HTTP 200 can include blank names for Incognito players. Keep existing aliases and retry missing names after the match.
- Local Riot Client `POST /player-account/lookup/v2/namesets-for-puuids` accepts `{"puuids":["..."]}` and returns `namesets[].alias.{gameName,tagLine}`. Verified against the active account with `cargo test --lib live_namesets_matches_active_alias -- --ignored`. This check requires a signed-in client and prints no identity fields.
  - After a successful but incomplete name service response, Orb checks up to 20 missing public live IDs or recorded IDs once. It ignores unrequested, duplicate, incomplete or errored rows.
- `GET https://pd.{shard}.a.pvp.net/mmr/v1/players/{puuid}`
  - `QueueSkills.competitive.SeasonalInfoBySeasonID[seasonId]`: `CompetitiveTier`, `RankedRating`, `LeaderboardRank`, `NumberOfWins`, `NumberOfGames`, `WinsByTier`.
  - Treat `QueueSkills.competitive`, `SeasonalInfoBySeasonID`, `WinsByTier`, and `LatestCompetitiveUpdate` as optional/nullable.
  - **Peak Rank Normalization:**
    - Ignore `WinsByTier` keys `<= 2` (key `"0"` records placement wins).
    - Episodes 1–4 (all Acts prior to Ep 5 Act 1 `2de5423b-4aad-02ad-8d9b-c0a931958861`) lacked Ascendant (`21–23`): for those Acts only, normalize any `tier > 20` via `tier + 3` (`21->24`, `22->25`, `23->26`, `24->27`) before taking the all-time maximum.
- `GET https://pd.{shard}.a.pvp.net/match-history/v1/history/{puuid}?startIndex=0&endIndex=10&queue=competitive`
- `GET https://pd.{shard}.a.pvp.net/match-details/v1/matches/{matchID}`
  - `players[].gameName` and `tagLine` are stripped to `""` on current patches; always resolve via `name-service`.
  - **K/D:** `stats.kills / max(1, stats.deaths)`.
  - **ACS:** `stats.score / stats.roundsPlayed` (guard `roundsPlayed > 0`).
  - **HS% & ADR:** Aggregate from `roundResults[].playerStats[]` (matching `subject`) -> `damage[]` (`headshots`, `bodyshots`, `legshots`, `damage`). `players[].roundDamage` does **not** contain hit zones.
  - **Win/Loss/Draw:** Check `teams[]` (`won`) and `matchInfo.completionState` (`"Completed"`, `"Surrendered"`, `"VoteDraw"`). Guard nullable `roundResults`/`teams` for Deathmatch.

---

## 3. Minimal Request Budget & Rate-Limit Strategy

1. **Startup:** Local auth + WS connect + `1x` `GET /content-service/v3/content` (cached for session).
2. **Phase transitions:** Driven by local WebSocket (`0` background HTTP polling).
3. **Enter `PREGAME` (5 allies):** `1x` pregame match + `1x` batch `PUT /name-service/v2/players` + `5x` `GET /mmr/v1/players/{puuid}` (paced at ~2–3 req/s). Total: ~7–8 calls.
4. **Enter `INGAME` (10 players):** `1x` core-game match + `1x` batch `name-service` (5 enemies) + `5x` `mmr` (5 enemies; reuse cached allies). Total: ~7–8 calls.
5. **On-Demand Player Click:** `1x` `match-history` -> diff against immutable SQLite `match_cache` -> fetch `match-details` **only** for uncached `MatchID`s (throttled ~2–3 req/s with `Retry-After` + exponential backoff on `429`).
6. **Post-Game (`INGAME -> MENUS`):** `1x` `match-details` (cache in SQLite) + `1x` self `mmr`.

---

## 4. Static Data (`valorant-api.com`) & External Profile Links

### `valorant-api.com` Caching
- Does **not** return `ETag` (only Cloudflare `Last-Modified` with 4h TTL).
- Check `GET https://valorant-api.com/v1/version` (~300 bytes) on startup; re-fetch `/v1/agents?isPlayableCharacter=true`, `/v1/maps`, `/v1/competitivetiers`, `/v1/weapons`, `/v1/playercards`, and `/v1/contenttiers` **only when `manifestId` changes**.

### Default External Profile URL Templates (User-Configurable)
- **Tracker.gg:** `https://tracker.gg/valorant/profile/riot/{name_url}%23{tag_url}/overview` (RFC 3986 percent-encoding: `%20` for spaces, `%23` for `#`).
- **vtl.lol:** `https://vtl.lol/id/{puuid}` (preferred, rename-immune; fallback `{name_plus}_{tag}`).
- Supported template variables for custom user tools: `{puuid}`, `{name}`, `{tag}`, `{name_url}`, `{tag_url}`, `{name_plus}`.
