# SQLite storage benchmark

Reproducible synthetic, file-backed WAL SQLite benchmark comparing the exact
`v0.5.0` `src/storage.rs` with the current `orb::storage::Storage`.

All databases are temporary files created under the OS temp directory and are
removed on drop. The real Orb database (`%LOCALAPPDATA%\Orb\data.db`) is never
opened or touched. No worktree, checkout, or reset is used; the v0.5.0 source
is loaded from git into a temporary test module.

## Reproducible command

Run from the repository root in PowerShell:

```powershell
./scripts/bench-storage.ps1
```

The script reads the tagged source from Git and creates a temporary integration test.
It uses the same unoptimized ci-test profile for both implementations. Absolute
timings are diagnostic and do not represent the installed application.

## Method

- Environment: Windows `x86_64-pc-windows-msvc`, bundled SQLite 3.49.1 via
  `rusqlite 0.35`, WAL mode, `synchronous=NORMAL`, `foreign_keys=ON`,
  `busy_timeout=5000`, `temp_store=MEMORY`, `cache_size=-1000` (1 MiB), one
  connection per `Storage`.
- Two deterministic datasets:
  - **small**: 500 players, 20 dodged, 50 recorded matches, 20 cached matches.
  - **large**: 20,000 players, 200 dodged, 500 recorded matches, 200 cached
    matches.
- Synthetic players use lowercase PUUIDs matching the production
  `observe_player` invariant; 20% have one previous alias and 10% have two.
  Lookups exercise mixed-case query input (`get_player_record` lowercases the
  input). Recorded matches use realistic 10-player rosters, with 20% missing
  Riot IDs to exercise `fill_missing_roster_names`. Cached payloads are
  135,883 B of deterministic JSON compressed to 15,203 B with zstd level 3
  (11.2%).
- Each version gets its own seeded database. Every read has a preflight
  warm-up and measured iterations; median, p95, min, max and mean are printed.
  A separate preflight database warms allocator/zstd/statement caches before
  measured suites.
- Query plans come from `EXPLAIN QUERY PLAN` on SQL matching each version's
  methods at the time of the run.
- Write workloads checkpoint before and after each workload, record median/p95
  latency, DB bytes grown per operation after checkpoint, WAL bytes before
  checkpoint, and checkpoint duration.
- Cache checks compare `Storage::shrink_memory()` cold calls with warm calls,
  fresh-open cost, and a raw-connection `cache_size` sweep (`-1000`, `-8000`,
  `-20000` KiB) over a full-table aggregate. This is a SQLite page-cache test;
  OS file cache is still warm.
- Migration creates a populated v0.5.0 database, verifies the baseline
  v0.5.0 reads, opens it with current `Storage::open`, checkpoints the migrated
  WAL, and compares sampled player records, the directories, matches and settings plus
  `PRAGMA quick_check`.

## Results for 0.5.1

Median times on the large fixture. The lobby write compares ten sequential
transactions in 0.5.0 with one transaction in 0.5.1. The test verifies the
resulting records after 10 warmups and 101 timed iterations.

| Operation | 0.5.0 | 0.5.1 |
| --- | ---: | ---: |
| Read ten players | 13.567 ms | 0.114 ms |
| Write ten players | 488.4 µs | 239.0 µs |
| List 500 players | 11.46 ms | 5.95 ms |
| List 200 flagged players | 4.06 ms | 1.36 ms |
| Read 200 recorded matches | 12.19 ms | 12.83 ms |
| Update one player without rename tracking | 32.2 µs | 58.6 µs |
| Insert one match | 167.2 µs | 115.6 µs |

The recent-player index adds write cost. A partial expression index covers
legacy mixed-case keys while ordinary keys use the primary key. Seeded database
size grew by 4.52% on the small dataset and 8.41% on the large one. Upgrading
an existing large database took 16.85 ms plus a 9.22 ms checkpoint in one run.
The migration passed SQLite quick_check and the record comparisons.

Full history reads still parse roster JSON. Rank changes and Dodge List edits
now avoid those reads. The benchmark excludes rendering, network traffic,
OS cache eviction, crash recovery and concurrent writers.

## Results for 5,000 Matches / 50,000 Players (Schema v3 Scale Benchmark)

Reproducible command (temporary file-backed WAL DB, never touches `%LOCALAPPDATA%\Orb\data.db`):

```powershell
cargo test --test sqlite_scale_bench -- --nocapture
```

Dataset: 50,000 players (10,000 with alias history, 500 flagged in `dodge_list`), 5,000 finalized recorded matches (50,000 `recorded_match_players` rows). Unoptimized `test` profile on Windows `x86_64-pc-windows-msvc` (bundled SQLite 3.49.1).

### Targets vs. Measured Latencies & Query Plans

| Query | Target p95 | Measured Median | Measured p95 | Query Plan |
| --- | ---: | ---: | ---: | --- |
| Unfiltered recent (`limit 150`) | <= 50 ms | 17.07 ms | 17.35 ms | `SCAN m USING COVERING INDEX idx_recorded_matches_started` |
| Ranked wins on Haven | <= 40 ms | 22.51 ms | 23.30 ms | `SCAN m USING INDEX idx_recorded_matches_started` |
| Jett games with 20+ kills | <= 40 ms | 24.68 ms | 25.14 ms | `SCAN m USING INDEX idx_recorded_matches_started` |
| Flagged players in last 30d | <= 60 ms | 7.35 ms | 7.42 ms | `SEARCH m USING COVERING INDEX idx_recorded_matches_started (started_at>?) \| SEARCH rmp (...) \| SEARCH dl USING COVERING INDEX sqlite_autoindex_dodge_list_1 (puuid=?)` |
| Overtime Duo matches | <= 40 ms | 29.01 ms | 32.53 ms | `SCAN m USING INDEX idx_recorded_matches_started` |
| Quick text player search | <= 80 ms | 74.40 ms | 79.24 ms | `SCAN m USING INDEX idx_recorded_matches_started \| SEARCH rmp (...)` |
| `list_all_players(500)` @ 50k | <= 30 ms | 0.94 ms | 0.96 ms | `idx_players_last_seen` |
| `list_dodged_players()` @ 500 | <= 20 ms | 0.39 ms | 0.40 ms | `dodge_list JOIN players` |

### Storage, WAL, and SQLite Heap Memory

| Metric | Target | Measured |
| --- | ---: | ---: |
| Bulk seed time (50k players + 5k matches) | < 5,000 ms | 871.4 ms |
| Final DB size (14,335 x 4,096 B pages) | < 100 MiB | 56.00 MiB |
| WAL checkpoint (`TRUNCATE`) | < 25 ms | 0.49 ms (0 B remaining) |
| SQLite heap RAM (peak during queries) | < 16 MiB | 2.13 MiB |
| SQLite heap RAM (after `shrink_memory()`) | < 2 MiB | 0.09 MiB |

Removing the redundant `lower(...)` wrapper around already-normalized `dodge_list.puuid` in `compile_match_filter` turned a 500-row table scan per player into a primary-key covering index lookup, reducing the 30-day flagged-player query p95 from 671.39 ms to 7.42 ms.

## References

[SQLite partial indexes](https://www.sqlite.org/partialindex.html) ·
[Query plans](https://www.sqlite.org/eqp.html) ·
[WAL checkpoints](https://www.sqlite.org/wal.html) ·
[Connection settings](https://www.sqlite.org/pragma.html)
