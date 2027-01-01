# Orb — Agent & Engineering Guidelines

## Project Overview
**Orb** is a 100% native Windows desktop Valorant companion application written in **Rust (Edition 2024, Rust 1.99.1)** using the **`anomalyco/rune`** GPU UI framework (`dx12-backend`, `rune-kit`, `rune-notify`).

## Hard Rules
1. **English Only in Git:** All code, comments, documentation, `AGENTS.md`, UI strings (unless localized later), and git commit messages MUST be written in English.
2. **Small, Meaningful Commits:** Keep commits focused, atomic, and descriptive (Conventional Commits style preferred, e.g. `docs: ...`, `feat: ...`, `chore: ...`).
3. **Visual Verification with Screenshots:** Every UI test or visual verification MUST capture and return screenshots (using Rune's headless `--snap` tooling or rendered captures).
4. **Branding:** Use the approved Orbit mark for Orb. Do not add placeholder logos.
5. **Keep the README short.** Limit it to 150 visible words, 45 per section including headings, and three screenshots. Use Rune scenes with sample data, descriptive alt text and stable download links. Keep technical detail in `docs/`.

## Release Cadence
Keep commits small and bundle related fixes and improvements into fewer, more substantial releases. Accumulate tested changes under `Unreleased` in the changelog. Before bumping the version and tagging a release, organize the release section in `CHANGELOG.md` into user-facing `### new`, `### improvements`, and `### fixes` subsections (omitting empty subsections and keeping internal dev/tooling trivia out of release notes). Ship the stable Windows installer as `OrbSetup.exe` so `README.md` download links stay stable across releases. Reserve single-fix releases for urgent regressions, security issues, or an explicit user request.

## Model Routing Policy
- **UI/UX Design & Architecture:** GPT Astra 6.3 (`gpt-6.3-astra`, Medium reasoning effort).
- **Logic & Implementation:** Gemini Neon (Medium).
- **Research, API Verification & Code Review:** Gemini Hydrogen (High).

## Technical Architecture
- **Target OS:** Windows 10/11 `x86_64-pc-windows-msvc` only.
- **UI Stack:** `anomalyco/rune` (native D3D12 + Win32 + `CpuFirst::Auto`) + `rune-kit` + `rune-notify`.
- **Windows Optimizations:** `rust-lld`, Hybrid MSVC CRT (`+crt-static` + dynamic `ucrt.lib`), `/SUBSYSTEM:WINDOWS`, `/STACK:8388608` (8 MiB stack), `/DELAYLOAD` for non-frame-1 DLLs, `SegmentHeap` + `PerMonitorV2` manifest, `std::alloc::System`.
- **Data & Persistence:** Shared cross-account SQLite (`rusqlite` bundled, WAL mode) keyed by immutable Riot `puuid`, storing Riot ID rename history, Dodge List entries/notes, immutable match detail cache, `valorant-api.com` static cache (keyed by `manifestId`), and user settings.
- **Auto-Updates:** Official Rune updater (`rune-update` with `.tar.zst` + `latest.json` GitHub Releases feed).

## SQLite review
Use the [Database Deslop skill](.agents/skills/database-deslop/SKILL.md) and its SQLite guide for schema and query changes. Cover migrations, rollback, foreign keys and search parity with synthetic fixtures in the regular test suite.

## Documentation
See [`docs/`](docs/) for verified API specifications, UI/UX architecture, and benchmarks. Keep `docs/` clean and factual: only keep lasting technical reference docs — do not leave ephemeral per-release plans or temporary specs in `docs/`.
