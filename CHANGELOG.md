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
