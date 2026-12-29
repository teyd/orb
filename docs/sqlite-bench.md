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
  WAL, and compares every player/dodge/match/settings result plus
  `PRAGMA quick_check`.

## Results

Snapshot: `src/storage.rs` SHA-256
`9ff7ec4862092508ceffc8bc13a740fd547269aa5026e3916f50d87bc2120ae0`,
run on 2026-12-29. Concurrent schema/query work may change these numbers; rerun
the command above for the current tree. Absolute times are `opt-level = 0`
benchmark times, useful for controlled ratios, not release-build latency
predictions.

### Read medians (current vs v0.5.0)

| Operation | small v0.5.0 | small current | large v0.5.0 | large current |
|---|---:|---:|---:|---:|
| `get_player_record` (mixed-case input) | 53.9 us | 8.5 us (0.16x) | 1,228.2 us | 9.0 us (0.01x) |
| `get_player_record` x10 | 504.4 us | 85.0 us (0.17x) | 13,457.0 us | 89.6 us (0.01x) |
| `list_all_players(500)` | 2,191.8 us | 1,872.6 us (0.85x) | 11,472.7 us | 5,738.4 us (0.50x) |
| `list_dodged_players()` | 65.5 us | 28.1 us (0.43x) | 4,017.9 us | 1,340.2 us (0.33x) |
| `list_recorded_matches(50/200)` | 3,006.4 us | 2,904.5 us (0.97x) | 13,287.1 us | 13,509.7 us (1.02x) |
| `get_match_payloads_compressed_batch(20)` | 161.4 us | 157.6 us (0.98x) | 158.4 us | 159.5 us (1.01x) |
| `get_match_payload(1, zstd decode)` | 363.6 us | 343.4 us (0.94x) | 340.1 us | 340.0 us (1.00x) |
| `load_settings()` | 14.2 us | 13.3 us (0.94x) | 14.1 us | 13.5 us (0.96x) |

The main read win is the expression index `idx_players_lower_puuid` plus the
single joined `get_player_record` query: large-dataset lookup drops from a full
`SCAN players` to `SEARCH players USING INDEX idx_players_lower_puuid (<expr>=?)`
and is roughly 136x faster for one lookup. `idx_players_last_seen` removes the
temporary sort for `list_all_players` on large data. `list_recorded_matches`
remains the dominant read cost (~12-13 ms at opt-level 0 for 200 matches) due
to roster JSON parsing and missing-name filling; it is unchanged.

### Query plans (large dataset)

| Query | v0.5.0 | current |
|---|---|---|
| `get_player_record` base | `SCAN players` + separate alias/dodge lookups | `SEARCH p USING INDEX idx_players_lower_puuid (<expr>=?)`, `SEARCH h ... idx_riot_id_history_puuid`, `SEARCH d ... sqlite_autoindex_dodge_list_1` |
| `list_all_players` base | `SCAN p USING INDEX sqlite_autoindex_players_1`, `SEARCH d`, `USE TEMP B-TREE FOR ORDER BY` | `SCAN p USING INDEX idx_players_last_seen`, `SEARCH d` (no temp B-tree) |
| `list_all_players` aliases | index search + `USE TEMP B-TREE FOR ORDER BY` | index search + `json_each` bloom filter (no temp B-tree; sorted in Rust) |
| `list_dodged_players` | `SCAN p` outer, `SEARCH d` inner, temp B-tree | `SCAN d` outer, `SEARCH p` inner, temp B-tree |
| `fill_missing_roster_names` | `SEARCH players` via PK autoindex | `SEARCH players` via `idx_players_lower_puuid` |
| match payload batch | PK search with dynamic `IN (?, ?)` | PK search with `json_each` + bloom filter |

`ANALYZE` on the large current database takes ~26 ms and does not change the
`list_dodged_players` plan because `CROSS JOIN` already fixes the join order;
the remaining `USE TEMP B-TREE FOR ORDER BY` is over 200 dodge rows.

### Write medians and growth (large dataset; small in parentheses)

| Operation | v0.5.0 median | current median | DB growth v0.5.0 -> current | WAL before checkpoint v0.5.0 -> current |
|---|---:|---:|---:|---:|
| `observe_player` update, renames=true | 73.0 us (66.5) | 92.6 us (93.1) | 74 -> 186 B/op (186 -> 261) | 2.28 MB -> 3.62 MB (2.48 -> 3.79) |
| `observe_player` update, renames=false | 30.5 us (24.0) | 47.4 us (43.3) | 0 -> 112 B/op (0 -> 37) | 0.45 MB -> 1.82 MB (0.45 -> 1.84) |
| `observe_player` insert new | 67.2 us (79.4) | 78.0 us (80.3) | 332 -> 488 B/op (312 -> 468) | 4.14 MB -> 4.12 MB (4.12 -> 4.15) |
| `set_dodge` + `remove_dodge` | 74.5 us (62.0) | 54.1 us (54.5) | 0 -> 0 B/op | 0.91 MB both |
| `upsert_recorded_match` insert | 181.6 us (141.4) | 120.8 us (95.5) | 4,543 B/op both | 1.65 MB both |
| `put_match_payload` insert (zstd 3) | 904.1 us (888.8) | 895.2 us (896.2) | 16,384 B/op both | 0.63 MB both |
| `save_settings` (same value) | 17.9 us (17.7) | 17.1 us (17.0) | 0 B/op | 0 B both |

- Large `observe_player` writes are 1.27x slower with renames and 1.55x slower
  without; small writes are 1.40x/1.80x slower. Update WAL volume is ~1.5-4x
  higher because the two new player indexes are maintained on every update.
- Insert-new writes reach ~4.1 MB of WAL over 210 operations and show a
  ~4.7-5.7 ms max latency spike from automatic checkpointing at the default
  1,000-page threshold; median stays ~67-80 us. Explicit post-workload
  checkpoints cost ~6-24 ms on this machine (WAL size dependent).
- `upsert_recorded_match` and `set_dodge` are faster in current because of
  cached prepared statements / `RETURNING` / no-op `WHERE` guards; their
  logical data growth is unchanged.

### DB footprint and migration

| Metric | v0.5.0 | current |
|---|---:|---:|
| small DB | 815,104 B | 876,544 B (+61,440 B, +7.54%) |
| large DB | 13,049,856 B | 15,159,296 B (+2,109,440 B, +16.16%) |
| indexes | 2 | 4 (`idx_players_last_seen`, `idx_players_lower_puuid` added) |

Migration of a populated 20,000-player v1 database:

- v0.5.0 baseline open (no migration): 0.768 ms.
- current `Storage::open` (v1 -> v2 index creation): 21.773 ms, writing
  1,919,952 B of WAL; post-migration checkpoint 10.65 ms.
- After migration: `user_version = 2`, DB grows by 1,900,544 B (+14.56%),
  `PRAGMA quick_check = ok`, 20,000 players and 500 matches preserved, and all
  compared `get_player_record`, `list_all_players`, `list_dodged_players`,
  `list_recorded_matches`, payload and settings results match v0.5.0.

### Cache behavior

- Current large `get_player_record` after `shrink_memory`: 42.0 us cold vs
  8.8 us warm; v0.5.0 is 52.0 us cold vs 24.0 us warm.
- Current large `list_all_players(500)`: 6,328 us cold vs 5,659 us warm;
  v0.5.0 is 12,061 us cold vs 11,684 us warm.
- Fresh open of an existing large DB is ~0.9-1.0 ms for both; first
  `get_player_record` after open is 0.128 ms (current) vs 0.104 ms (v0.5.0).
- Raw full-table aggregate over 20,000 players: at `cache_size=-1000KiB`,
  warm median is ~2.62-2.61 ms; at `-8000KiB` it is ~1.74-1.77 ms (~1.48x
  faster); `-20000KiB` is not better than 8 MiB (~1.75-1.87 ms). Cold after
  `shrink_memory` is ~2.6-2.8 ms at all sizes because the OS file cache remains
  warm and the query reads the same pages once.

## Sources and practices applied

Official SQLite documentation consulted:

- Write-Ahead Logging — <https://www.sqlite.org/wal.html>: WAL commits,
  checkpointing, 1,000-page automatic checkpoint threshold, read performance
  degradation as WAL grows, checkpoint sync cost, and the write-frequency vs
  read-latency tradeoff.
- PRAGMA statements — <https://www.sqlite.org/pragma.html>: `synchronous=NORMAL`
  is corruption-safe in WAL mode but loses durability across power loss;
  `cache_size` is a per-connection memory bound; `wal_checkpoint(TRUNCATE)`;
  `shrink_memory`; `optimize`.
- EXPLAIN QUERY PLAN — <https://www.sqlite.org/eqp.html>: `SCAN` vs `SEARCH`,
  index usage, `USE TEMP B-TREE`, and the warning that plan text is for
  interactive debugging and can change between SQLite releases.
- SQLite Query Optimizer Overview —
  <https://www.sqlite.org/optoverview.html>: index prefix use, covering
  indexes, ORDER BY optimization, join order, `CROSS JOIN` ordering, and
  automatic indexes.
- ANALYZE — <https://www.sqlite.org/lang_analyze.html>: `PRAGMA optimize`
  recommended over raw `ANALYZE`, approximate analysis limits, and statistics
  after schema changes.

Applied practices: separate file-backed databases with identical logical data,
deterministic inputs, same pragmas, warm-up plus median/p95/range instead of a
single sample, equal optimization profile for both versions, explicit WAL
checkpoint accounting, plan inspection, cache cold/warm separation, migration
data-preservation and integrity checks, and cleanup of all temporary files.

## Missed issues and tradeoffs to review

1. **Expression index duplicates the primary key.** `idx_players_lower_puuid`
   fixes the full scan, but if all writes normalize PUUIDs (lowercase) then
   `WHERE puuid = ?1` can use the primary key and avoid a second copy of every
   player key. `set_dodge` still inserts a parent player row with the caller's
   original casing, so an uppercase PUUID can create a duplicate player row;
   normalizing there (and/or migrating legacy mixed-case rows) would let the
   expression index be reconsidered.
2. **Write amplification from player indexes.** The two new indexes improve
   reads substantially but make `observe_player` updates 1.27-1.80x slower,
   increase update WAL by 1.5-4x, and add 7.5-16% DB size. Frequent live-lobby
   observations should use the batched `observe_players` path where possible,
   and write latency tails from automatic checkpoints should stay off the UI
   render thread.
3. **`list_dodged_players` still sorts.** The current plan scans `dodge_list`
   then looks up `players` and uses a temporary B-tree for
   `ORDER BY d.updated_at DESC, p.puuid ASC`. An index on
   `dodge_list(updated_at DESC, puuid ASC)` could remove the sort, at the cost
   of more index maintenance and DB space; the table is small, so measure
   before adding.
4. **Recorded-match listing is now the slowest read.** `list_recorded_matches`
   spends ~12-13 ms at opt-level 0 for 200 matches, dominated by roster JSON
   parsing and `fill_missing_roster_names`, not the player indexes. Further
   storage tuning should target that path (for example, avoiding repeated full
   roster parsing or storing denormalized display fields) rather than adding
   more player indexes.
5. **No statistics after schema migration.** Migration creates two indexes but
   does not run `ANALYZE` or `PRAGMA optimize`; simple plans are fine without
   stats, while more complex joins may benefit. On this dataset `ANALYZE` costs
   ~26 ms, so a periodic `PRAGMA optimize` before closing (or after schema
   changes) is a low-frequency option, with the tradeoff of extra writes and
   sqlite_stat1 size.
6. **WAL durability and checkpoint spikes.** `synchronous=NORMAL` in WAL mode
   is consistent/corruption-safe but a power loss can roll back recent
   commits; automatic checkpoints create occasional multi-millisecond commits
   (observed ~4.7-5.7 ms max on insert bursts). That is acceptable for local
   cache/observation data, but it is a deliberate durability/latency tradeoff.
7. **Migration cost and locking.** v1 -> v2 migration runs `BEGIN IMMEDIATE`
   and creates both indexes in one transaction, producing ~1.9 MB WAL and a
   ~10-11 ms checkpoint on the large test DB; a crash before checkpoint rolls
   back cleanly to v1 and retries on next open, but startup can briefly hold
   the write lock and use extra disk space.
8. **Cache size is a small fixed 1 MiB.** It fits the small DB but not the
   large one; raising it to 8 MiB roughly halves warm full-scan cost in the
   raw sweep. This trades memory for fewer page re-reads and should be a
   deliberate choice if large directory scans become common.

## Limitations

- Synthetic data, not a real Orb database or real Riot match JSON; payload
  size and roster shape are approximations.
- Absolute timings are from the `ci-test` profile at `opt-level = 0`; use the
  ratios for comparison, not as release-build latency predictions.
- No disk-cache drop was performed (requires elevated tooling); "cold" means
  SQLite page-cache cold after `shrink_memory`, while the OS file cache stays
  warm.
- Runs share the machine with other processes; medians are stable but p95/max
  and write/checkpoint timings include scheduler and disk noise. Rerun on a
  quiet machine for tighter tails.
- The benchmark does not test concurrent readers/writers, process crash or
  power-loss recovery, `synchronous=FULL` durability, schema-version rejection,
  account/static-cache methods, or the new batched `observe_players` API.
- Query-plan SQL is mirrored in the benchmark; if the storage methods change,
  update those templates or interpret the plan section as the benchmark's
  representative SQL rather than a live trace of the method.
