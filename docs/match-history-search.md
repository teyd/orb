# Match History Natural-Language Search

## Scope & Language Policy

Match History search in Orb is **permanently English-only** (`English only` badge displayed beside the search field).

- **100% local & offline:** Implemented as a deterministic, rule-based Rust parser in [`src/filter.rs`](../src/filter.rs).
- **Zero AI / cloud / extra downloads:** No LLM, no remote API calls, and no bundled ML weights.
- **No legacy `key:value` syntax in user input:** Colon/operator syntax (`map:ascent`, `q:ranked`, `kd>=1.5`, `vs:alice`) is removed from user-facing search input by default. The underlying `FilterRule` AST, parameterized SQLite Schema v3 compiler, and removable filter chips are reused directly.

## Supported Natural-Language Phrases

| Category | Example Phrases | Compiled Filter |
| --- | --- | --- |
| Queue | `ranked`, `competitive`, `unrated`, `swiftplay`, `deathmatch`, `spike rush`, `premier` | `FilterRule::Queue` |
| Outcome | `wins`, `won`, `losses`, `lost`, `draws`, `remakes` | `FilterRule::Outcome` |
| Map (dynamic catalog) | `on Haven`, `Ascent`, `not Breeze`, `Hvaen` (typo-tolerant) | `FilterRule::Map` |
| Agent (dynamic catalog) | `Jett games`, `playing Jett`, `ally Sage`, `against Reyna`, `Jtet` (typo-tolerant) | `FilterRule::Agent` |
| Player | `with Alice#EUW`, `against Bob`, `Nova#EUW` | `FilterRule::Player` / `quick_text` |
| Kills / K/D / Score diff | `20+ kills`, `over 1.5 kd`, `at least 20 kills`, `under 10 kills`, `close games`, `blowouts` | `FilterRule::Numeric` |
| Overtime | `overtime`, `ot`, `no overtime` | `FilterRule::Overtime` |
| Party | `solo`, `duo`, `trio`, `5-stack`, `five stack`, `stacked` | `FilterRule::Party` |
| Dodge List | `flagged`, `dodged`, `flagged ally`, `flagged enemy`, `no flagged` | `FilterRule::Dodge` |
| Date | `today`, `last 24h`, `last 7 days`, `last week`, `last 30 days`, `last month` | `FilterRule::Date` |

## Dynamic Catalog, Typo Tolerance & Suggestions

- **Dynamic Maps & Agents:** Loaded directly from Orb's `StaticCatalog` (`valorant-api.com` cache), so newly released maps and agents work automatically without code changes.
- **Typo Tolerance:** Damerau-Levenshtein matching handles single-character typos and adjacent transpositions (`Hvaen` -> `Haven`, `Jtet` -> `Jett`, `rnaked` -> `ranked`).
- **Autocomplete & History Suggestions:** `suggest_history_queries` generates clickable suggestions from the user's own recorded Match History (most-played map, most-played agent, frequent non-incognito teammates respecting Streamer Mode) and live prefix/fuzzy completions while typing.
- **Removable Filter Chips:** Pressing Enter or clicking a suggestion converts parsed clauses into interactive chips whose operators can be toggled or removed with one click.
