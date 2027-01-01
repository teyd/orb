-- `players(last_seen_at DESC, puuid ASC)` serves `list_all_players` ordering without a
-- sort. `lower(puuid)` matches the exact expression in `get_player_record`; SQLite's
-- built-in `lower()` folds ASCII, the same domain as `to_ascii_lowercase()` for PUUIDs.
CREATE INDEX IF NOT EXISTS idx_players_last_seen
    ON players(last_seen_at DESC, puuid ASC);
CREATE INDEX IF NOT EXISTS idx_players_lower_puuid
    ON players(lower(puuid)) WHERE puuid != lower(puuid);
