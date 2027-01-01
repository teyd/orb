-- v5: Rebuild core tables as STRICT with practical CHECK constraints on enums,
-- boolean/nullable flags, non-negative counters, and roster JSON while
-- preserving all existing data, indexes, foreign keys, and external-content FTS5 tables.

-- 1. players
CREATE TABLE players_v5 (
    puuid           TEXT PRIMARY KEY CHECK (length(puuid) > 0),
    game_name       TEXT NOT NULL,
    tag_line        TEXT NOT NULL,
    last_incognito  INTEGER NOT NULL DEFAULT 0 CHECK (last_incognito IN (0, 1)),
    last_seen_at    INTEGER NOT NULL
) STRICT;

INSERT INTO players_v5 (puuid, game_name, tag_line, last_incognito, last_seen_at)
SELECT
    CAST(puuid AS TEXT),
    CAST(COALESCE(game_name, '') AS TEXT),
    CAST(COALESCE(tag_line, '') AS TEXT),
    CASE WHEN COALESCE(last_incognito, 0) != 0 THEN 1 ELSE 0 END,
    CAST(COALESCE(last_seen_at, 0) AS INTEGER)
FROM players;

DROP TABLE players;
ALTER TABLE players_v5 RENAME TO players;

CREATE INDEX idx_players_last_seen
    ON players(last_seen_at DESC, puuid ASC);
CREATE INDEX idx_players_lower_puuid
    ON players(lower(puuid)) WHERE puuid != lower(puuid);

-- 2. riot_id_history
CREATE TABLE riot_id_history_v5 (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    puuid           TEXT NOT NULL REFERENCES players(puuid) ON DELETE CASCADE,
    game_name       TEXT NOT NULL,
    tag_line        TEXT NOT NULL,
    first_seen_at   INTEGER NOT NULL,
    last_seen_at    INTEGER NOT NULL,
    UNIQUE(puuid, game_name, tag_line),
    CHECK (last_seen_at >= first_seen_at)
) STRICT;

INSERT INTO riot_id_history_v5 (id, puuid, game_name, tag_line, first_seen_at, last_seen_at)
SELECT
    CAST(id AS INTEGER),
    CAST(puuid AS TEXT),
    CAST(COALESCE(game_name, '') AS TEXT),
    CAST(COALESCE(tag_line, '') AS TEXT),
    CAST(COALESCE(first_seen_at, 0) AS INTEGER),
    MAX(CAST(COALESCE(first_seen_at, 0) AS INTEGER), CAST(COALESCE(last_seen_at, 0) AS INTEGER))
FROM riot_id_history;

DROP TABLE riot_id_history;
ALTER TABLE riot_id_history_v5 RENAME TO riot_id_history;

CREATE INDEX idx_riot_id_history_puuid
    ON riot_id_history(puuid, last_seen_at DESC);

-- 3. recorded_matches
CREATE TABLE recorded_matches_v5 (
    match_id          TEXT NOT NULL CHECK (length(match_id) > 0),
    self_puuid        TEXT NOT NULL CHECK (length(self_puuid) > 0),
    self_riot_id      TEXT NOT NULL DEFAULT '',
    map_id            TEXT NOT NULL DEFAULT '',
    queue_id          TEXT NOT NULL DEFAULT '',
    server_label      TEXT NOT NULL DEFAULT '',
    is_ffa            INTEGER NOT NULL DEFAULT 0 CHECK (is_ffa IN (0, 1)),
    self_team         TEXT NOT NULL DEFAULT 'Unknown' CHECK (self_team IN ('Blue', 'Red', 'Unknown')),
    self_agent_id     TEXT NOT NULL DEFAULT '',
    outcome           TEXT NOT NULL DEFAULT 'Unknown' CHECK (outcome IN ('Win', 'Loss', 'Draw', 'Remake', 'Unknown')),
    ally_rounds       INTEGER CHECK (ally_rounds IS NULL OR ally_rounds >= 0),
    enemy_rounds      INTEGER CHECK (enemy_rounds IS NULL OR enemy_rounds >= 0),
    self_kills        INTEGER CHECK (self_kills IS NULL OR self_kills >= 0),
    self_deaths       INTEGER CHECK (self_deaths IS NULL OR self_deaths >= 0),
    self_assists      INTEGER CHECK (self_assists IS NULL OR self_assists >= 0),
    self_rr_delta     INTEGER,
    started_at        INTEGER NOT NULL,
    finalized         INTEGER NOT NULL DEFAULT 0 CHECK (finalized IN (0, 1)),
    roster_json       TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(roster_json) AND json_type(roster_json) = 'array'),
    self_party_size   INTEGER CHECK (self_party_size IS NULL OR self_party_size >= 1),
    self_acs          REAL CHECK (self_acs IS NULL OR self_acs >= 0.0),
    self_hs_pct       REAL CHECK (self_hs_pct IS NULL OR (self_hs_pct >= 0.0 AND self_hs_pct <= 100.0)),
    self_adr          REAL CHECK (self_adr IS NULL OR self_adr >= 0.0),
    self_first_bloods INTEGER CHECK (self_first_bloods IS NULL OR self_first_bloods >= 0),
    self_aces         INTEGER CHECK (self_aces IS NULL OR self_aces >= 0),
    duration_secs     INTEGER CHECK (duration_secs IS NULL OR duration_secs >= 0),
    surrendered       INTEGER NOT NULL DEFAULT 0 CHECK (surrendered IN (0, 1)),
    season_id         TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (match_id, self_puuid)
) STRICT;

INSERT INTO recorded_matches_v5 (
    match_id, self_puuid, self_riot_id, map_id, queue_id, server_label,
    is_ffa, self_team, self_agent_id, outcome, ally_rounds, enemy_rounds,
    self_kills, self_deaths, self_assists, self_rr_delta, started_at, finalized,
    roster_json, self_party_size, self_acs, self_hs_pct, self_adr,
    self_first_bloods, self_aces, duration_secs, surrendered, season_id
)
SELECT
    CAST(match_id AS TEXT),
    CAST(self_puuid AS TEXT),
    CAST(COALESCE(self_riot_id, '') AS TEXT),
    CAST(COALESCE(map_id, '') AS TEXT),
    CAST(COALESCE(queue_id, '') AS TEXT),
    CAST(COALESCE(server_label, '') AS TEXT),
    CASE WHEN COALESCE(is_ffa, 0) != 0 THEN 1 ELSE 0 END,
    CASE WHEN self_team IN ('Blue', 'Red', 'Unknown') THEN self_team ELSE 'Unknown' END,
    CAST(COALESCE(self_agent_id, '') AS TEXT),
    CASE WHEN outcome IN ('Win', 'Loss', 'Draw', 'Remake', 'Unknown') THEN outcome ELSE 'Unknown' END,
    CASE WHEN ally_rounds IS NOT NULL AND CAST(ally_rounds AS INTEGER) >= 0 THEN CAST(ally_rounds AS INTEGER) ELSE NULL END,
    CASE WHEN enemy_rounds IS NOT NULL AND CAST(enemy_rounds AS INTEGER) >= 0 THEN CAST(enemy_rounds AS INTEGER) ELSE NULL END,
    CASE WHEN self_kills IS NOT NULL AND CAST(self_kills AS INTEGER) >= 0 THEN CAST(self_kills AS INTEGER) ELSE NULL END,
    CASE WHEN self_deaths IS NOT NULL AND CAST(self_deaths AS INTEGER) >= 0 THEN CAST(self_deaths AS INTEGER) ELSE NULL END,
    CASE WHEN self_assists IS NOT NULL AND CAST(self_assists AS INTEGER) >= 0 THEN CAST(self_assists AS INTEGER) ELSE NULL END,
    CASE WHEN self_rr_delta IS NOT NULL THEN CAST(self_rr_delta AS INTEGER) ELSE NULL END,
    CAST(COALESCE(started_at, 0) AS INTEGER),
    CASE WHEN COALESCE(finalized, 0) != 0 THEN 1 ELSE 0 END,
    CASE
        WHEN json_valid(CAST(roster_json AS TEXT)) AND json_type(CAST(roster_json AS TEXT)) = 'array'
            THEN CAST(roster_json AS TEXT)
        ELSE '[]'
    END,
    CASE WHEN self_party_size IS NOT NULL AND CAST(self_party_size AS INTEGER) >= 1 THEN CAST(self_party_size AS INTEGER) ELSE NULL END,
    CASE WHEN self_acs IS NOT NULL AND CAST(self_acs AS REAL) >= 0.0 THEN CAST(self_acs AS REAL) ELSE NULL END,
    CASE WHEN self_hs_pct IS NOT NULL AND CAST(self_hs_pct AS REAL) >= 0.0 AND CAST(self_hs_pct AS REAL) <= 100.0 THEN CAST(self_hs_pct AS REAL) ELSE NULL END,
    CASE WHEN self_adr IS NOT NULL AND CAST(self_adr AS REAL) >= 0.0 THEN CAST(self_adr AS REAL) ELSE NULL END,
    CASE WHEN self_first_bloods IS NOT NULL AND CAST(self_first_bloods AS INTEGER) >= 0 THEN CAST(self_first_bloods AS INTEGER) ELSE NULL END,
    CASE WHEN self_aces IS NOT NULL AND CAST(self_aces AS INTEGER) >= 0 THEN CAST(self_aces AS INTEGER) ELSE NULL END,
    CASE WHEN duration_secs IS NOT NULL AND CAST(duration_secs AS INTEGER) >= 0 THEN CAST(duration_secs AS INTEGER) ELSE NULL END,
    CASE WHEN COALESCE(surrendered, 0) != 0 THEN 1 ELSE 0 END,
    CAST(COALESCE(season_id, '') AS TEXT)
FROM recorded_matches;

DROP TABLE recorded_matches;
ALTER TABLE recorded_matches_v5 RENAME TO recorded_matches;

CREATE INDEX idx_recorded_matches_started
    ON recorded_matches(started_at DESC, match_id, self_puuid);
CREATE INDEX idx_rm_started_outcome
    ON recorded_matches(started_at DESC, outcome, queue_id, map_id);
CREATE INDEX idx_rm_account_started
    ON recorded_matches(self_puuid, started_at DESC);
CREATE INDEX idx_rm_queue_map_started
    ON recorded_matches(queue_id, map_id, started_at DESC);
CREATE INDEX idx_rm_stats_cover
    ON recorded_matches(
        started_at DESC, match_id, self_puuid,
        finalized, outcome, is_ffa, self_team,
        self_agent_id, self_kills, self_deaths, self_assists,
        self_party_size, ally_rounds, enemy_rounds, map_id, queue_id
    );

-- 4. recorded_match_players
CREATE TABLE recorded_match_players_v5 (
    match_id           TEXT NOT NULL CHECK (length(match_id) > 0),
    self_puuid         TEXT NOT NULL CHECK (length(self_puuid) > 0),
    player_puuid       TEXT NOT NULL,
    riot_id            TEXT NOT NULL DEFAULT '',
    incognito          INTEGER CHECK (incognito IS NULL OR incognito IN (0, 1)),
    hide_account_level INTEGER CHECK (hide_account_level IS NULL OR hide_account_level IN (0, 1)),
    account_level      INTEGER CHECK (account_level IS NULL OR account_level >= 0),
    team               TEXT NOT NULL DEFAULT 'Unknown' CHECK (team IN ('Blue', 'Red', 'Unknown')),
    is_ally            INTEGER NOT NULL DEFAULT 0 CHECK (is_ally IN (0, 1)),
    role               TEXT NOT NULL DEFAULT 'Player' CHECK (role IN ('Player', 'Coach', 'Observer')),
    is_self            INTEGER NOT NULL DEFAULT 0 CHECK (is_self IN (0, 1)),
    character_id       TEXT NOT NULL DEFAULT '',
    party_id           TEXT NOT NULL DEFAULT '',
    recorded_tier      INTEGER CHECK (recorded_tier IS NULL OR recorded_tier >= 0),
    recorded_rr        INTEGER,
    kills              INTEGER CHECK (kills IS NULL OR kills >= 0),
    deaths             INTEGER CHECK (deaths IS NULL OR deaths >= 0),
    assists            INTEGER CHECK (assists IS NULL OR assists >= 0),
    PRIMARY KEY (match_id, self_puuid, player_puuid),
    FOREIGN KEY (match_id, self_puuid)
        REFERENCES recorded_matches(match_id, self_puuid) ON DELETE CASCADE
) STRICT;

INSERT INTO recorded_match_players_v5 (
    match_id, self_puuid, player_puuid, riot_id, incognito, hide_account_level,
    account_level, team, is_ally, role, is_self, character_id, party_id,
    recorded_tier, recorded_rr, kills, deaths, assists
)
SELECT
    CAST(match_id AS TEXT),
    CAST(self_puuid AS TEXT),
    CAST(COALESCE(player_puuid, '') AS TEXT),
    CAST(COALESCE(riot_id, '') AS TEXT),
    CASE WHEN incognito IS NULL THEN NULL WHEN incognito != 0 THEN 1 ELSE 0 END,
    CASE WHEN hide_account_level IS NULL THEN NULL WHEN hide_account_level != 0 THEN 1 ELSE 0 END,
    CASE WHEN account_level IS NOT NULL AND CAST(account_level AS INTEGER) >= 0 THEN CAST(account_level AS INTEGER) ELSE NULL END,
    CASE WHEN team IN ('Blue', 'Red', 'Unknown') THEN team ELSE 'Unknown' END,
    CASE WHEN COALESCE(is_ally, 0) != 0 THEN 1 ELSE 0 END,
    CASE WHEN role IN ('Player', 'Coach', 'Observer') THEN role ELSE 'Player' END,
    CASE WHEN COALESCE(is_self, 0) != 0 THEN 1 ELSE 0 END,
    CAST(COALESCE(character_id, '') AS TEXT),
    CAST(COALESCE(party_id, '') AS TEXT),
    CASE WHEN recorded_tier IS NOT NULL AND CAST(recorded_tier AS INTEGER) >= 0 THEN CAST(recorded_tier AS INTEGER) ELSE NULL END,
    CASE WHEN recorded_rr IS NOT NULL THEN CAST(recorded_rr AS INTEGER) ELSE NULL END,
    CASE WHEN kills IS NOT NULL AND CAST(kills AS INTEGER) >= 0 THEN CAST(kills AS INTEGER) ELSE NULL END,
    CASE WHEN deaths IS NOT NULL AND CAST(deaths AS INTEGER) >= 0 THEN CAST(deaths AS INTEGER) ELSE NULL END,
    CASE WHEN assists IS NOT NULL AND CAST(assists AS INTEGER) >= 0 THEN CAST(assists AS INTEGER) ELSE NULL END
FROM recorded_match_players;

DROP TABLE recorded_match_players;
ALTER TABLE recorded_match_players_v5 RENAME TO recorded_match_players;

CREATE INDEX idx_rmp_player_match
    ON recorded_match_players(player_puuid, is_ally, match_id, self_puuid);
CREATE INDEX idx_rmp_agent_match
    ON recorded_match_players(character_id, is_ally, is_self, match_id, self_puuid);
CREATE INDEX idx_rmp_match_party
    ON recorded_match_players(match_id, self_puuid, party_id) WHERE party_id != '';
CREATE INDEX idx_rmp_non_player_self
    ON recorded_match_players(match_id, self_puuid)
    WHERE is_self = 1 AND role != 'Player';
CREATE INDEX idx_rmp_teammate_cover
    ON recorded_match_players(
        match_id, self_puuid, is_self, is_ally, team,
        player_puuid, riot_id, incognito, party_id
    )
    WHERE role = 'Player';

-- 5. chat_messages (preserve rowids and rebuild chat_messages_fts)
CREATE TABLE chat_messages_v5 (
    id               TEXT NOT NULL CHECK (length(id) > 0),
    cid              TEXT NOT NULL CHECK (length(cid) > 0),
    channel          TEXT NOT NULL CHECK (channel IN ('pregame', 'team', 'all', 'party', 'whisper')),
    self_puuid       TEXT NOT NULL,
    match_id         TEXT,
    sender_puuid     TEXT NOT NULL DEFAULT '',
    sender_game_name TEXT NOT NULL DEFAULT '',
    sender_game_tag  TEXT NOT NULL DEFAULT '',
    sender_riot_id   TEXT NOT NULL DEFAULT '',
    body             TEXT NOT NULL,
    sent_at_ms       INTEGER NOT NULL,
    is_self          INTEGER NOT NULL DEFAULT 0 CHECK (is_self IN (0, 1)),
    sender_incognito INTEGER CHECK (sender_incognito IS NULL OR sender_incognito IN (0, 1)),
    PRIMARY KEY (id, cid)
) STRICT;

INSERT INTO chat_messages_v5 (
    rowid, id, cid, channel, self_puuid, match_id, sender_puuid,
    sender_game_name, sender_game_tag, sender_riot_id, body,
    sent_at_ms, is_self, sender_incognito
)
SELECT
    rowid,
    CASE WHEN id = 'gen-' || sent_at_ms || '-' || lower(sender_puuid) || '-' || length(CAST(body AS BLOB))
         THEN orb_v5_message_id(sent_at_ms, cid, sender_puuid, body)
         ELSE CAST(id AS TEXT)
    END,
    CAST(cid AS TEXT),
    CASE lower(COALESCE(channel, ''))
        WHEN 'pregame' THEN 'pregame'
        WHEN 'pre-game' THEN 'pregame'
        WHEN 'agent_select' THEN 'pregame'
        WHEN 'team' THEN 'team'
        WHEN 'all' THEN 'all'
        WHEN 'party' THEN 'party'
        ELSE 'whisper'
    END,
    CAST(COALESCE(self_puuid, '') AS TEXT),
    CASE WHEN match_id IS NOT NULL THEN CAST(match_id AS TEXT) ELSE NULL END,
    CAST(COALESCE(sender_puuid, '') AS TEXT),
    CAST(COALESCE(sender_game_name, '') AS TEXT),
    CAST(COALESCE(sender_game_tag, '') AS TEXT),
    CAST(COALESCE(sender_riot_id, '') AS TEXT),
    CAST(COALESCE(body, '') AS TEXT),
    CAST(COALESCE(sent_at_ms, 0) AS INTEGER),
    CASE WHEN COALESCE(is_self, 0) != 0 THEN 1 ELSE 0 END,
    CASE WHEN sender_incognito IS NULL THEN NULL WHEN sender_incognito != 0 THEN 1 ELSE 0 END
FROM chat_messages;

DROP TABLE chat_messages;
ALTER TABLE chat_messages_v5 RENAME TO chat_messages;

CREATE INDEX idx_chat_sent_at
    ON chat_messages(sent_at_ms DESC, id DESC, cid DESC);
-- FTS unicode61 cannot match all Unicode case expansions or late sender names.
CREATE INDEX idx_chat_fold_fallback ON chat_messages(sent_at_ms)
    WHERE sender_riot_id = '' OR body GLOB '*[^ -~]*' OR sender_riot_id GLOB '*[^ -~]*';
CREATE INDEX idx_chat_channel_sent_at
    ON chat_messages(channel, sent_at_ms DESC, id DESC, cid DESC);
CREATE INDEX idx_chat_match_sent_at
    ON chat_messages(match_id, sent_at_ms ASC) WHERE match_id IS NOT NULL;
CREATE INDEX idx_chat_sender_sent_at
    ON chat_messages(sender_puuid, sent_at_ms DESC) WHERE sender_puuid != '';

CREATE TRIGGER trg_chat_messages_ai AFTER INSERT ON chat_messages BEGIN
    INSERT INTO chat_messages_fts(rowid, body, sender_riot_id)
    VALUES (new.rowid, new.body, new.sender_riot_id);
END;
CREATE TRIGGER trg_chat_messages_ad AFTER DELETE ON chat_messages BEGIN
    INSERT INTO chat_messages_fts(chat_messages_fts, rowid, body, sender_riot_id)
    VALUES ('delete', old.rowid, old.body, old.sender_riot_id);
END;
CREATE TRIGGER trg_chat_messages_au AFTER UPDATE ON chat_messages BEGIN
    INSERT INTO chat_messages_fts(chat_messages_fts, rowid, body, sender_riot_id)
    VALUES ('delete', old.rowid, old.body, old.sender_riot_id);
    INSERT INTO chat_messages_fts(rowid, body, sender_riot_id)
    VALUES (new.rowid, new.body, new.sender_riot_id);
END;
INSERT INTO chat_messages_fts(chat_messages_fts) VALUES('rebuild');
