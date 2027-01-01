ALTER TABLE recorded_matches ADD COLUMN self_party_size INTEGER;

CREATE INDEX IF NOT EXISTS idx_rm_started_outcome
    ON recorded_matches(started_at DESC, outcome, queue_id, map_id);
CREATE INDEX IF NOT EXISTS idx_rm_account_started
    ON recorded_matches(self_puuid, started_at DESC);
CREATE INDEX IF NOT EXISTS idx_rm_queue_map_started
    ON recorded_matches(queue_id, map_id, started_at DESC);

CREATE TABLE IF NOT EXISTS recorded_match_players (
    match_id           TEXT NOT NULL,
    self_puuid         TEXT NOT NULL,
    player_puuid       TEXT NOT NULL,
    riot_id            TEXT NOT NULL DEFAULT '',
    incognito          INTEGER,
    hide_account_level INTEGER,
    account_level      INTEGER,
    team               TEXT NOT NULL DEFAULT 'Unknown',
    is_ally            INTEGER NOT NULL DEFAULT 0,
    role               TEXT NOT NULL DEFAULT 'Player',
    is_self            INTEGER NOT NULL DEFAULT 0,
    character_id       TEXT NOT NULL DEFAULT '',
    party_id           TEXT NOT NULL DEFAULT '',
    recorded_tier      INTEGER,
    recorded_rr        INTEGER,
    kills              INTEGER,
    deaths             INTEGER,
    assists            INTEGER,
    PRIMARY KEY (match_id, self_puuid, player_puuid),
    FOREIGN KEY (match_id, self_puuid)
        REFERENCES recorded_matches(match_id, self_puuid) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_rmp_player_match
    ON recorded_match_players(player_puuid, is_ally, match_id, self_puuid);
CREATE INDEX IF NOT EXISTS idx_rmp_agent_match
    ON recorded_match_players(character_id, is_ally, is_self, match_id, self_puuid);
CREATE INDEX IF NOT EXISTS idx_rmp_match_party
    ON recorded_match_players(match_id, self_puuid, party_id) WHERE party_id != '';
