# Local development and Windows verification

Use PowerShell 7 from the repository root with Rust, rustfmt, Clippy, Visual Studio C++ x64 Build Tools and the Windows SDK installed. The scripts load the Visual Studio environment when needed.

## Develop locally

```powershell
./scripts/dev.ps1 -Watch
./scripts/dev.ps1 -Scene whisper_long_name -Watch
./scripts/dev.ps1 -Scene match_history -Snap
./scripts/dev.ps1 -Live -Perf
```

The default scene is `ingame`. Use `target/debug/orb.exe --list-scenes` after a tooling build to list the fixtures. Scenes use synthetic data, skip background services and discard settings changes. Closing and reopening a scene resets its state.

`-Snap` writes a PNG and an element tree under `artifacts/dev/`. Combine it with `-Watch` for repeated captures. In an interactive window, `-Perf` prints frame work and input timing to the terminal at most once per second while drawing.

`-Watch` watches Rust, Cargo and asset inputs. A successful build replaces only the process started by this script. A failed build leaves the last working window open. Ctrl+C stops the watcher. Orb runs from a private copy under `target/orb-dev` so Windows can relink the next build. Rune's native DLL reload requires a separate dynamic library target and reload-safe state. A process restart also exercises startup and teardown of the tray, SQLite and Riot service.

`-Live` connects to the signed-in Riot Client. It can read real player and match information and store it locally. It blocks Riot mutations by default. Logging and pseudonymized lifecycle capture are always enabled in this mode. Capture records event summaries. The full local database and live window can contain real names. Never share them as test artifacts.

For manual tests with consenting test accounts, `-Live -AllowSocialActions` enables real chat, blocking, friend requests and party actions for that run. The window title changes to **Live social actions**. Account switching, client launches and updates remain disabled. Offline tools always override live mode.

| State | Orb | Orb Dev |
| --- | --- | --- |
| Settings under `%APPDATA%` | `Orb/config.toml` | `OrbDev/config.toml` |
| SQLite, assets, logs and capture under `%LOCALAPPDATA%` | `Orb/` | `OrbDev/` |
| Autostart and updates | User settings | Off |

Offline scenes can use cached public PNGs in `%LOCALAPPDATA%\OrbDev\assets\1559405B13B67E2B` under `agents`, `tiers` and `maps`. Missing images use the UI fallbacks. Avoid copying any databases, credentials or personal shop data into fixtures.

## Reproduce a failure offline

```powershell
./scripts/dev.ps1 -Replay client-only
./scripts/dev.ps1 -Replay history
./scripts/dev.ps1 -Replay blocking
./scripts/dev.ps1 -Replay lifecycle
```

Each command runs one deterministic test and exits. The client-only replay covers chat recovery with no party request. History sends two queries through SQLite and delivers their results out of order. Blocking checks alias lookup and a single PUUID request against a loopback server. Lifecycle covers phases, retries, match results, account transitions and capture privacy. These tests use synthetic inputs and never replay a user's credentials.

## Check and push

From a Visual Studio x64 developer shell, use `cargo lint`, `cargo test-fast` or `cargo test-scale` to run a single check. The fast suite skips the SQLite scale benchmark. The PowerShell entry points below also initialize MSVC for ordinary terminals.

To diagnose Rune, run `. ./scripts/build-env.ps1` and then `Invoke-OrbRune doctor` from the repository root. The helper builds the CLI from the Rune checkout selected by Cargo.lock under `target/rune-cli`. Full verification runs `Invoke-OrbRune check --pins-only`. Use Orb's watcher for everyday work because it keeps the last successful build open during compilation.

Enable the local pre-push hook once per clone with `git config --local core.hooksPath .githooks` if you have no custom hooks. It checks the current working tree on ordinary pushes and runs the full checks plus packaging on version tag pushes. Commit the changes you want tested first. The hook never creates a branch or tag.

- Run `./scripts/check.ps1` for formatting, strict Clippy and offline tests. Cargo discovers integration tests automatically. Live probes remain ignored.
- Run `./scripts/check.ps1 -Full` before shipping. It adds Clippy with developer features, 200 Tear sessions, the SQLite scale benchmark and headless Rune checks. Review the PNGs and element trees in the printed `artifacts/ui/` folder. Timing numbers are diagnostic and depend on the machine.
- Use `./scripts/test-ui.ps1` to repeat just the interaction and layout checks. Use synthetic scenes for screenshots.
- Commit small changes and update **Unreleased**. Push directly with `git push`. An ordinary branch push does not publish an application.

## Verify a release locally

1. Run `./scripts/release.ps1 -DryRun` with Windows bsdtar with libzstd support. The script builds the Windows executable, checks its version, builds Orb-Setup.exe with Rune, extracts the installer and update bundle, compares both copies of orb.exe and verifies the update manifest under `artifacts/release/`. It never tags or uploads files.
2. Run `./scripts/bench.ps1 -Runs 3` after the dry run for startup, CPU and memory. This opens and closes benchmark windows with a temporary profile. The installed Orb can stay open. Use `-Legacy` for older binaries without profile support.
3. On a test PC, run Orb-Setup.exe, check the Start menu shortcut and Windows uninstall entry, then verify the Orbit icon, window, tray menu, minimize, restore and exit at 100% and 150% scaling.
4. Check the actual release build on a test account. Verify Riot Client alone, VALORANT startup, agent select, match recording, reconnect and account changes. Check streamer masking in results and links. Only exercise chat and account mutations with consenting test accounts.
5. For an update, verify that the previous version can read the Rune feed, preserve settings and history, recover from an interrupted download and restart on the new version. Portable builds may direct the user to GitHub Releases.
6. Only a version tag matching Cargo.toml starts the Windows release workflow. The tag job runs the same packaging script and publishes after tests and packaging succeed.
