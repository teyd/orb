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

Dataset: 50,000 players (10,000 with alias history, 500 flagged in `dodge_list`), 5,000 finalized recorded matches (50,000 `recorded_match_players` rows). Unoptimized `test` profile on Windows `x86_64-pc-windows-msvc` (bundled SQLite 3.49.1, WAL mode, `mmap_size = 0`, `journal_size_limit = 8 MiB`, `wal_autocheckpoint = 1000`, `cache_size = -1000`).

### Filter System v2 results

Run `cargo test-scale` on Windows. The standard test profile optimizes dependencies. The separate `ci-test` profile builds dependencies without optimization for faster compilation. Timings are local observations and vary with machine load.

| Operation | Target p95 | Median | p95 |
| --- | ---: | ---: | ---: |
| Recent matches (150) | 50 ms | 19.32 ms | 23.80 ms |
| Ranked wins on Haven | 40 ms | 9.31 ms | 10.73 ms |
| Jett with 20+ kills | 40 ms | 25.33 ms | 27.24 ms |
| Flagged players in the last 30 days | 60 ms | 15.68 ms | 16.09 ms |
| Overtime duo matches | 40 ms | 29.65 ms | 31.83 ms |
| Quick text player search | 80 ms | 49.37 ms | 64.95 ms |
| Ally and rename history | 120 ms | 84.63 ms | 103.57 ms |
| Insights across 5,000 matches | 120 ms | 107.51 ms | 112.33 ms |
| Latest 500 players | 30 ms | 0.98 ms | 1.30 ms |
| Dodge List | 20 ms | 0.40 ms | 0.63 ms |

In the same checkout, the unoptimized CI run measured 156.25 ms p95 for Insights and 109.12 ms for ally and rename history. The test verifies correctness and reports performance without enforcing timing thresholds.

The database occupied 56 MiB after checkpointing. SQLite heap usage peaked at 2.13 MiB and fell to 0.09 MiB after shrinking.

### Query plans

- Queue filters resolve case variants once and use `idx_rm_queue_map_started` to find matching games.
- Dodge List filters start from flagged PUUIDs and use `idx_rmp_player_match` to build matching game and account pairs.
- Player filters collect matching current and previous IDs once per statement. Privacy checks still apply to each recorded player.
- Insights looks up the current account’s party before iterating teammates. The SQL join order avoids repeating that lookup for each teammate.

## References

[SQLite partial indexes](https://www.sqlite.org/partialindex.html) ·
[Query plans](https://www.sqlite.org/eqp.html) ·
[WAL checkpoints](https://www.sqlite.org/wal.html) ·
[Connection settings](https://www.sqlite.org/pragma.html)
