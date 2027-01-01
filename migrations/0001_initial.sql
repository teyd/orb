CREATE TABLE IF NOT EXISTS players (
    puuid           TEXT PRIMARY KEY,
    game_name       TEXT NOT NULL,
    tag_line        TEXT NOT NULL,
    last_incognito  INTEGER NOT NULL DEFAULT 0,
    last_seen_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS riot_id_history (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    puuid           TEXT NOT NULL REFERENCES players(puuid) ON DELETE CASCADE,
    game_name       TEXT NOT NULL,
    tag_line        TEXT NOT NULL,
    first_seen_at   INTEGER NOT NULL,
    last_seen_at    INTEGER NOT NULL,
    UNIQUE(puuid, game_name, tag_line)
);
CREATE INDEX IF NOT EXISTS idx_riot_id_history_puuid
    ON riot_id_history(puuid, last_seen_at DESC);

CREATE TABLE IF NOT EXISTS dodge_list (
    puuid           TEXT PRIMARY KEY REFERENCES players(puuid) ON DELETE CASCADE,
    reason          TEXT NOT NULL DEFAULT 'None',
    note            TEXT NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS match_cache (
    match_id        TEXT PRIMARY KEY,
    queue_id        TEXT NOT NULL DEFAULT '',
    started_at      INTEGER NOT NULL DEFAULT 0,
    payload_zstd    BLOB NOT NULL,
    cached_at       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS static_cache (
    cache_key       TEXT PRIMARY KEY,
    manifest_id     TEXT NOT NULL,
    payload_json    TEXT NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key             TEXT PRIMARY KEY,
    value_json      TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS accounts (
    puuid               TEXT PRIMARY KEY,
    game_name           TEXT NOT NULL,
    tag_line            TEXT NOT NULL,
    region              TEXT NOT NULL DEFAULT '',
    shard               TEXT NOT NULL DEFAULT '',
    account_level       INTEGER,
    current_tier        INTEGER,
    current_rr          INTEGER,
    peak_tier           INTEGER,
    session_blob_dpapi  BLOB,
    session_saved_at    INTEGER,
    rank_updated_at     INTEGER,
    last_used_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS recorded_matches (
    match_id        TEXT NOT NULL,
    self_puuid      TEXT NOT NULL,
    self_riot_id    TEXT NOT NULL DEFAULT '',
    map_id          TEXT NOT NULL DEFAULT '',
    queue_id        TEXT NOT NULL DEFAULT '',
    server_label    TEXT NOT NULL DEFAULT '',
    is_ffa          INTEGER NOT NULL DEFAULT 0,
    self_team       TEXT NOT NULL DEFAULT 'Unknown',
    self_agent_id   TEXT NOT NULL DEFAULT '',
    outcome         TEXT NOT NULL DEFAULT 'Unknown',
    ally_rounds     INTEGER,
    enemy_rounds    INTEGER,
    self_kills      INTEGER,
    self_deaths     INTEGER,
    self_assists    INTEGER,
    self_rr_delta   INTEGER,
    started_at      INTEGER NOT NULL,
    finalized       INTEGER NOT NULL DEFAULT 0,
    roster_json     TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (match_id, self_puuid)
);
CREATE INDEX IF NOT EXISTS idx_recorded_matches_started
    ON recorded_matches(started_at DESC, match_id, self_puuid);
