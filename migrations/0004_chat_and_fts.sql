ALTER TABLE recorded_matches ADD COLUMN self_acs REAL;
ALTER TABLE recorded_matches ADD COLUMN self_hs_pct REAL;
ALTER TABLE recorded_matches ADD COLUMN self_adr REAL;
ALTER TABLE recorded_matches ADD COLUMN self_first_bloods INTEGER;
ALTER TABLE recorded_matches ADD COLUMN self_aces INTEGER;
ALTER TABLE recorded_matches ADD COLUMN duration_secs INTEGER;
ALTER TABLE recorded_matches ADD COLUMN surrendered INTEGER NOT NULL DEFAULT 0;
ALTER TABLE recorded_matches ADD COLUMN season_id TEXT NOT NULL DEFAULT '';

CREATE TABLE IF NOT EXISTS chat_messages (
    id               TEXT NOT NULL,
    cid              TEXT NOT NULL,
    channel          TEXT NOT NULL,
    self_puuid       TEXT NOT NULL,
    match_id         TEXT,
    sender_puuid     TEXT NOT NULL DEFAULT '',
    sender_game_name TEXT NOT NULL DEFAULT '',
    sender_game_tag  TEXT NOT NULL DEFAULT '',
    sender_riot_id   TEXT NOT NULL DEFAULT '',
    body             TEXT NOT NULL,
    sent_at_ms       INTEGER NOT NULL,
    is_self          INTEGER NOT NULL DEFAULT 0,
    sender_incognito INTEGER,
    PRIMARY KEY (id, cid)
);

CREATE INDEX IF NOT EXISTS idx_chat_sent_at
    ON chat_messages(sent_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_chat_channel_sent_at
    ON chat_messages(channel, sent_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_chat_match_sent_at
    ON chat_messages(match_id, sent_at_ms ASC) WHERE match_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_chat_sender_sent_at
    ON chat_messages(sender_puuid, sent_at_ms DESC) WHERE sender_puuid != '';

CREATE VIRTUAL TABLE IF NOT EXISTS chat_messages_fts USING fts5(
    body,
    sender_riot_id,
    content='chat_messages',
    content_rowid='rowid',
    tokenize='unicode61 remove_diacritics 1'
);

CREATE TRIGGER IF NOT EXISTS trg_chat_messages_ai AFTER INSERT ON chat_messages BEGIN
    INSERT INTO chat_messages_fts(rowid, body, sender_riot_id)
    VALUES (new.rowid, new.body, new.sender_riot_id);
END;
CREATE TRIGGER IF NOT EXISTS trg_chat_messages_ad AFTER DELETE ON chat_messages BEGIN
    INSERT INTO chat_messages_fts(chat_messages_fts, rowid, body, sender_riot_id)
    VALUES ('delete', old.rowid, old.body, old.sender_riot_id);
END;
CREATE TRIGGER IF NOT EXISTS trg_chat_messages_au AFTER UPDATE ON chat_messages BEGIN
    INSERT INTO chat_messages_fts(chat_messages_fts, rowid, body, sender_riot_id)
    VALUES ('delete', old.rowid, old.body, old.sender_riot_id);
    INSERT INTO chat_messages_fts(rowid, body, sender_riot_id)
    VALUES (new.rowid, new.body, new.sender_riot_id);
END;

CREATE VIRTUAL TABLE IF NOT EXISTS dodge_fts USING fts5(
    note,
    reason,
    content='dodge_list',
    content_rowid='rowid',
    tokenize='unicode61 remove_diacritics 1'
);
INSERT INTO dodge_fts(rowid, note, reason)
    SELECT rowid, note, reason FROM dodge_list;

CREATE TRIGGER IF NOT EXISTS trg_dodge_list_ai AFTER INSERT ON dodge_list BEGIN
    INSERT INTO dodge_fts(rowid, note, reason) VALUES (new.rowid, new.note, new.reason);
END;
CREATE TRIGGER IF NOT EXISTS trg_dodge_list_ad AFTER DELETE ON dodge_list BEGIN
    INSERT INTO dodge_fts(dodge_fts, rowid, note, reason)
    VALUES ('delete', old.rowid, old.note, old.reason);
END;
CREATE TRIGGER IF NOT EXISTS trg_dodge_list_au AFTER UPDATE ON dodge_list BEGIN
    INSERT INTO dodge_fts(dodge_fts, rowid, note, reason)
    VALUES ('delete', old.rowid, old.note, old.reason);
    INSERT INTO dodge_fts(rowid, note, reason) VALUES (new.rowid, new.note, new.reason);
END;

CREATE INDEX IF NOT EXISTS idx_rm_stats_cover
    ON recorded_matches(
        started_at DESC, match_id, self_puuid,
        finalized, outcome, is_ffa, self_team,
        self_agent_id, self_kills, self_deaths, self_assists,
        self_party_size, ally_rounds, enemy_rounds, map_id, queue_id
    );
CREATE INDEX IF NOT EXISTS idx_rmp_non_player_self
    ON recorded_match_players(match_id, self_puuid)
    WHERE is_self = 1 AND role != 'Player';
CREATE INDEX IF NOT EXISTS idx_rmp_teammate_cover
    ON recorded_match_players(
        match_id, self_puuid, is_self, is_ally, team,
        player_puuid, riot_id, incognito, party_id
    )
    WHERE role = 'Player';
