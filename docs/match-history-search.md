# Match History Natural-Language Search

Search runs locally using the [English parser](../src/filter.rs) and parameterized SQLite queries. The result count and Insights cover the full matching history. Matches displays the first 150 rows after sorting.

## Using filters and saved views

- Type **ranked wins best kd** and press Enter. Orb turns the queue and outcome into chips and orders the matching games by K/D. Use **Views** to change the order or name and save the current filters, search text and order. The × beside a saved view deletes it.
- Select a chip value to replace it, its operator to change the comparison, or × to remove the condition. Use **+ Filter** for multiple selections. For a numeric filter, type a threshold in the picker to see both comparison directions.
- When a combination has no results, Orb checks up to four of the most recent rules individually. If dropping a rule restores results, the action removes only that rule.
- Saved views live in the local profile’s config.toml. Their names and search terms are stored as entered. Streamer Mode applies to matches when the view runs.
- Player filters also check PUUIDs and known aliases. With Streamer Mode on, only the active match hides Incognito players and players with unknown privacy. Prior encounters stay searchable. Name searches use Unicode case folding and canonical normalization.

## Supported Natural-Language Phrases

| Category | Example Phrases | Compiled Filter |
| --- | --- | --- |
| Queue | `ranked`, `competitive`, `unrated`, `swiftplay`, `deathmatch`, `spike rush`, `premier` | `FilterRule::Queue` |
| Outcome | `wins`, `won`, `losses`, `lost`, `draws`, `remakes` | `FilterRule::Outcome` |
| Map (dynamic catalog) | `on Haven`, `Ascent`, `not Breeze`, `Hvaen` (typo-tolerant) | `FilterRule::Map` |
| Agent (dynamic catalog) | `Jett games`, `playing Jett`, `ally Sage`, `against Reyna`, `Jtet` (typo-tolerant) | `FilterRule::Agent` |
| Player | `with Alice#EUW`, `against Bob`, `Nova#EUW` | `FilterRule::Player` / `quick_text` |
| Kills / K/D / Score diff | `20+ kills`, `over 1.5 kd`, `at least 20 kills`, `under 10 kills`, `close games`, `blowouts` | `FilterRule::Numeric` |
| Server | `server Frankfurt` | `FilterRule::Server` |
| Performance | `10+ assists`, `under 15 deaths`, `20+ rr` | `FilterRule::Numeric` |
| Order | `oldest first`, `newest first`, `highest kills`, `best kd`, `highest rr`, `sort:kd` | `HistorySort` |
| Overtime | `overtime`, `ot`, `no overtime` | `FilterRule::Overtime` |
| Party | `solo`, `duo`, `trio`, `5-stack`, `five stack`, `stacked` | `FilterRule::Party` |
| Dodge List | `flagged`, `dodged`, `flagged ally`, `flagged enemy`, `no flagged` | `FilterRule::Dodge` |
| Date | `today`, `last 24h`, `last 7 days`, `last week`, `last 30 days`, `last month` | `FilterRule::Date` |

## Dynamic Catalog, Typo Tolerance & Suggestions

- **Dynamic Maps & Agents:** Loaded directly from Orb's `StaticCatalog` (`valorant-api.com` cache), so newly released maps and agents work automatically without code changes.
- **Typo Tolerance:** Damerau-Levenshtein matching handles single-character typos and adjacent transpositions (`Hvaen` -> `Haven`, `Jtet` -> `Jett`, `rnaked` -> `ranked`).
- **Autocomplete & History Suggestions:** `suggest_history_queries` generates clickable suggestions from the user's own recorded Match History (most-played map, most-played agent, frequent teammates respecting live match privacy) and live prefix/fuzzy completions while typing.
- **Removable Filter Chips:** Pressing Enter or clicking a suggestion converts parsed clauses into interactive chips whose operators can be toggled or removed with one click.
