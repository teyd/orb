# Orb Pre-1.0 Live Verification Checklist

This checklist separates **offline-verified automated checks** from **manual live Windows checks** that require a real signed-in Riot Client / VALORANT installation or published Velopack release.

> **Important:** Automated agent runs NEVER touch live Riot Clients, accounts, settings, or send real chat messages. Every live item below stays **open** until executed manually on a test Windows machine.

---

## 1. Automated Offline Coverage (Verified in CI / Local Cargo Tests)

- [x] **Deceive Presence Proxy & UTF-8/XML Framing** (`tests/presence_proxy_regression.rs`):
  - Multi-byte UTF-8 split at 1–17 byte chunk boundaries (zero `U+FFFD` corruption).
  - Split `<presence>`, `<iq>`, and `<message>` XML stanzas across TCP chunks.
  - Roster `<iq>`, party/team MUC `<presence to="...">`, `<presence type="unavailable"/>`, and groupchat `<message>` pass through byte-for-byte untouched.
  - Live `Online` <-> `Offline` (Invisible) <-> `Mobile` mode switching at safe stanza boundaries.
  - Direct launch (`[]` args) prioritized in `Online` mode across all launchers.
  - Persisted affinity route restoration across proxy restarts + graceful shutdown.
- [x] **Sanitized Dev Capture & Offline Mock Replay** (`src/dev_capture.rs`, `tests/offline_replay.rs`):
  - `dev_capture_enabled` defaults to `false`; separate `dev_capture.db`; zero network upload.
  - Raw SQLite byte scan proves zero leakage of real PUUIDs, Match IDs, Bearer tokens, Entitlements JWTs, cookies, Riot IDs, or chat text.
  - Deterministic mock replay of `Menu -> PreGame -> InGame -> PostGame`, Remake, Surrender, Overtime (14–12), HTTP 429 + `Retry-After` backoff, HTTP 404/503 chat recovery, and Account Switch.
- [x] **SQLite Scale Benchmark (5,000 matches / 50,000 players)** (`tests/sqlite_scale_bench.rs`, [`docs/sqlite-bench.md`](sqlite-bench.md)):
  - All filter latencies, `EXPLAIN QUERY PLAN`, WAL checkpoint, DB size, and SQLite heap RAM verified against targets.
- [x] **Match History Natural-Language Search** (`src/filter.rs`, `tests/history_nl_search.rs`):
  - English-only rule-based offline parser (`ranked wins on Haven`, `Jett games with 20+ kills`, typo tolerance, dynamic catalog maps/agents, removable chips, history-based suggestions).
- [x] **Rune Headless Visual Verification** (`cargo build --features tooling` + `--snap`):
  - Scrollbars on overflow verified across Players, Dodge List, Match History, Friends, Accounts, and Settings.

---

## 2. Open Live Verification Items (Manual on Windows)

### A. Installation & Velopack Auto-Updates
- [ ] Fresh install from Velopack `Setup.exe` creates Start Menu shortcut and launches Orb with Orbit icon.
- [ ] Upgrade from previous version (`0.9.x` -> next pre-1.0 build) via Velopack preserves `%APPDATA%\Orb\config.toml` and `%LOCALAPPDATA%\Orb\data.db`.
- [ ] Rollback / failed update download shows clear error in Settings > About & Updates without corrupting the install.
- [ ] Post-update restart does not leave orphaned Riot chat connections in HTTP 503 when running in Online mode.

### B. Windows System Tray & Lifecycle
- [ ] `Start Minimized to Tray` launches hidden; tray icon tooltip and Orbit icon render crisply on 100%/150% DPI.
- [ ] Tray right-click menu: `Open Orb`, `Online` / `Invisible (Offline)` / `Mobile`, and `Quit Orb` work without ghost tray icons.
- [ ] `Quit Orb` cleanly closes the presence proxy and exits all background threads.

### C. Friends, Blocklist & Deceive Presence
- [ ] **Direct Online launch**: Launching Riot Client from Orb in `Online` mode connects directly without `--client-config-url`, and `tests/chat_health.rs` (`--ignored`) reports `OK` for `friends`, `presences`, and `blocklist`.
- [ ] **Backgrounded Riot Client (HTTP 404)**: Minimizing Riot Client to tray/background shows `"Riot chat is paused (HTTP 404)"` (not a generic error or misleading "active" badge); reopening Riot Client + clicking Retry restores Friends.
- [ ] **Disconnected Chat (HTTP 503)**: Shows `"Riot chat is disconnected (HTTP 503)"` with `"Relaunch Riot Client (Online)"` recovery action when VALORANT is closed.
- [ ] **Local TLS rejection**: If Riot Client rejects the local proxy self-signed cert (`CERTIFICATE_VERIFY_FAILED`), UI displays `"Local TLS rejected"` warning badge and offers `"Relaunch Direct (Online)"` instead of `"Invisible active"`.
- [ ] **Whisper drawer & Blocklist**: Sending/receiving a whisper with a consenting test friend and blocking/unblocking a test entry work cleanly.

### D. Account Manager & Account Switching
- [ ] Save Account A (with "Stay signed in"), Add Account B, and switch A -> B -> A while VALORANT is closed.
- [ ] Switch button is disabled with clear warning banner while VALORANT is running.
- [ ] Switching accounts in `Online` mode launches Riot Client directly (no proxy arg) and updates `self_puuid` / `Accounts` badges cleanly.
- [ ] Expired/revoked session (`invalid_grant`) clears the stale DPAPI snapshot and prompts re-sign-in.

### E. Live Match Phases (Ranked & Deathmatch)
- [ ] **Ranked (Competitive)**: `Menu -> In Queue -> Agent Select (PreGame) -> In-Game -> Post-Game`, verifying ally/enemy lock counts, party badges, current/peak rank icons, and finalized match recording in Match History.
- [ ] **Deathmatch (FFA)**: All players rendered in FFA layout without Blue/Red team split; finalized stats and outcome recorded accurately.
- [ ] **Remake**: Early remake match (`completionState == Remake`) displays `"Remake"` badge and does not skew Win/Loss/Winrate stats.
- [ ] **Surrender & Overtime**: Surrendered loss and 14–12+ overtime match display accurate scores and filter cleanly in Match History.

### F. Error & Privacy Cases
- [ ] **Streamer Mode ON (default)**: Incognito players masked as Agent name across Live Match, Match History, Players, Dodge List, search, copy, and external links.
- [ ] **Rate Limit (HTTP 429)**: Banner appears with countdown and clears automatically after cooldown expires.
- [ ] **Opt-in Dev Capture**: Toggling `Local Dev Capture Recorder` ON creates `%LOCALAPPDATA%\Orb\dev_capture.db`, records pseudonymized events only, and toggling OFF stops recording.
