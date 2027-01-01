//! Deterministic development mock data seeder for Orb Dev.
//!
//! Seeds 100 realistic matches, 60 players (with rename history and Dodge List notes),
//! 180 chat archive messages across all channels, and live-merged mock Friends / Whispers
//! inside the isolated `OrbDev` profile so real Riot data and mock data can be tested side-by-side.
//!
//! Every synthetic record uses the `dev-mock-` ID prefix so it never collides with real Riot
//! UUIDs, never triggers real Riot API mutations, and can be cleanly removed in one click.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::storage::Result;

use crate::models::{
    ChatChannel, ChatMessageRecord, FriendEntry, FriendRequest, FriendRequestDirection,
    FriendStatus, MatchOutcome, ParticipantRole, RecordedMatch, RecordedMatchPlayer, TeamSide,
    WhisperMessage,
};
use crate::storage::{PlayerObservation, Storage};

pub const MOCK_PREFIX: &str = "dev-mock-";
pub const MOCK_MATCH_COUNT: usize = 100;

/// Returns true if an ID (`match_id`, `puuid`, `pid`, `cid`, or message `id`) belongs to Dev mock data.
pub fn is_mock_id(id: &str) -> bool {
    id.trim().to_ascii_lowercase().starts_with(MOCK_PREFIX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DevSeedSummary {
    pub matches: usize,
    pub players: usize,
    pub dodge_entries: usize,
    pub chat_messages: usize,
}

const MAPS: &[(&str, &str)] = &[
    ("/game/maps/ascent/ascent", "Ascent"),
    ("/game/maps/triad/triad", "Haven"),
    ("/game/maps/duality/duality", "Bind"),
    ("/game/maps/bonsai/bonsai", "Split"),
    ("/game/maps/jam/jam", "Lotus"),
    ("/game/maps/juliett/juliett", "Sunset"),
    ("/game/maps/pitt/pitt", "Pearl"),
    ("/game/maps/port/port", "Icebox"),
    ("/game/maps/foxtrot/foxtrot", "Breeze"),
    ("/game/maps/canyon/canyon", "Fracture"),
    ("/game/maps/infinity/infinity", "Abyss"),
    ("/game/maps/rook/rook", "Corrode"),
];

const AGENTS: &[(&str, &str)] = &[
    ("add6443a-41bd-e414-f6ad-e58d267f4e95", "Jett"),
    ("a3bfb853-43b2-7238-a4f1-ad90e9e46bcc", "Reyna"),
    ("8e253930-4c05-31dd-1b6c-968525494517", "Omen"),
    ("320b2a48-4d9b-a075-30f1-1f93a9b638fa", "Sova"),
    ("117ed9e3-49f3-6512-3ccf-0cada7e3823b", "Cypher"),
    ("f94c3b30-42be-e959-889c-5aa313dba261", "Raze"),
    ("1dbf2edd-4729-0984-3115-daa5eed44993", "Clove"),
    ("dade69b4-4f5a-8528-247b-219e5a1facd6", "Fade"),
    ("1e58de9c-4950-5125-93e9-a0aee9f98746", "Killjoy"),
    ("707eab51-4836-f488-046a-cda6bf494859", "Viper"),
    ("6f2a04ca-43e0-be17-7f36-b3908627744d", "Skye"),
    ("bb2a4828-46eb-8cd1-e765-15848195d751", "Neon"),
    ("0e38b510-41a8-5780-5e8f-568b2a4f2d6c", "Iso"),
    ("efba5359-4016-a1e5-7626-b1ae76895940", "Vyse"),
];

const SERVERS: &[&str] = &["Frankfurt", "Paris", "London", "Stockholm", "Warsaw"];

type MockPlayerRow = (
    &'static str,
    &'static str,
    Option<(&'static str, &'static str)>,
    bool,
    Option<&'static str>,
);

const MOCK_PLAYERS: &[MockPlayerRow] = &[
    // (game_name, tag_line, old_alias, incognito, dodge_note)
    ("Rain", "EU", Some(("Drizzle", "EUW")), false, None),
    ("Ash", "AIR", None, false, None),
    ("Moss", "FOX", Some(("Fern", "FOX")), false, None),
    ("Rin", "JP", None, false, None),
    ("Kite", "NA", None, false, None),
    (
        "Vex",
        "1337",
        Some(("TiltKing", "999")),
        false,
        Some("Insta-locked Reyna and went AFK round 4"),
    ),
    ("Luma", "VAL", None, false, None),
    ("Sora", "EUW", Some(("SkySora", "EUW")), false, None),
    (
        "Mako",
        "GG",
        None,
        false,
        Some("Toxic in voice chat after pistol round"),
    ),
    ("Nyx", "007", None, true, None),
    ("Kairo", "ACE", Some(("KairoFPS", "EU")), false, None),
    (
        "Zed",
        "MID",
        None,
        false,
        Some("Refused to play with team, lurking every round"),
    ),
    ("Taro", "TEA", None, false, None),
    ("Yuki", "ICE", None, true, None),
    ("Bram", "DE", Some(("Brammer", "DE")), false, None),
    ("Cinder", "PYR", None, false, None),
    (
        "Drifter",
        "404",
        Some(("GhostPeak", "404")),
        false,
        Some("Suspicious 38-kill Jett smurf on Ascent"),
    ),
    ("Echo", "SYN", None, false, None),
    ("Flint", "PRO", None, false, None),
    ("Gale", "WND", None, true, None),
    ("Haze", "SMK", Some(("SmokeyHaze", "EU")), false, None),
    ("Iris", "OPT", None, false, None),
    (
        "Jinx",
        "ARC",
        None,
        false,
        Some("Threw spike to enemies on purpose"),
    ),
    ("Kova", "AIM", Some(("KovaK", "AIM")), false, None),
    ("Lyra", "STR", None, false, None),
    ("Miro", "EU", None, false, None),
    ("Nori", "SUS", None, true, None),
    ("Orin", "HEX", Some(("OrinPlays", "HEX")), false, None),
    ("Pika", "ZAP", None, false, None),
    ("Quill", "INK", None, false, None),
    (
        "Riven",
        "TOP",
        None,
        false,
        Some("Tilted in Agent Select, threatened to dodge"),
    ),
    ("SageMain", "HEAL", None, false, None),
    ("Toby", "UK", Some(("Tobias", "UK")), false, None),
    ("Uma", "SUN", None, false, None),
    ("Volt", "HZ", None, true, None),
    ("Wren", "FLY", None, false, None),
    ("Xeno", "LAB", Some(("XenoAim", "EU")), false, None),
    ("Yara", "SOL", None, false, None),
    ("Zara", "LUX", None, false, None),
    (
        "Aiden",
        "FPS",
        None,
        false,
        Some("No comms and kept buying Sheriff every round"),
    ),
    ("Bela", "FR", None, false, None),
    ("Cade", "WIN", Some(("CadeGG", "WIN")), false, None),
    ("Dax", "RUN", None, true, None),
    ("Eli", "OPS", None, false, None),
    ("Faye", "SKY", None, false, None),
    ("Gabe", "PL", None, false, None),
    ("Hana", "KR", Some(("HanaVal", "KR")), false, None),
    ("Ivan", "SE", None, false, None),
    ("Juno", "ORB", None, false, None),
    ("Kael", "ICE", None, true, None),
    ("Leo", "MAX", None, false, None),
    ("Maya", "EUW", Some(("MayaFPS", "EUW")), false, None),
    (
        "Nico",
        "NL",
        None,
        false,
        Some("Spamming surrender vote from round 5"),
    ),
    ("Otis", "GG", None, false, None),
    ("Pia", "AT", None, false, None),
    ("Quinn", "CH", None, true, None),
    ("Rory", "IE", Some(("RoryAim", "IE")), false, None),
    ("Sami", "FI", None, false, None),
    ("Tess", "NO", None, false, None),
    ("Vik", "CZ", None, false, None),
];

const CHAT_LINES_ALL: &[&str] = &[
    "gg wp nice clutch on B site",
    "ns how did you hit that through smoke",
    "gg close one",
    "nt everyone, fun match",
    "what a flick on A main",
    "gg team, great holds",
    "glhf everyone",
    "wp Jett diff",
    "1v4 clutch was insane",
    "rematch? gg wp",
];

const CHAT_LINES_TEAM: &[&str] = &[
    "eco this round, play together mid",
    "smoke heaven and flash out A main",
    "can someone drop vandal?",
    "one tagging mid, rotating B",
    "nice try, we win next buy",
    "let's default and wait for their push",
    "ult ready for retake on B",
    "watch flank from market",
    "great comms this half",
    "play spike, don't peek",
];

const CHAT_LINES_PREGAME: &[&str] = &[
    "i can flex omen or kj, who else?",
    "anyone play initiator on Ascent?",
    "glhf team, let's get this RR",
    "i'll smoke if someone plays sentinel",
    "hovering Jett, happy to entry",
];

const CHAT_LINES_PARTY: &[&str] = &[
    "inviting Rain in a sec",
    "one more ranked after this?",
    "grabbing water brb 1 min",
    "queue Frankfurt + Paris only",
    "nice duo game, +24 RR!",
];

const CHAT_LINES_WHISPER: &[&str] = &[
    "down for duo queue after this?",
    "are we running scrims tonight?",
    "yo nice clutch in that Haven game",
    "ping me when your match finishes",
    "we need a 5th for Premier tonight",
];

/// Simple deterministic PRNG (xorshift64*) so seeded Dev data is reproducible across runs.
fn next_u64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_700_000_000)
}

fn mock_player_puuid(idx: usize) -> String {
    format!("{MOCK_PREFIX}player-{:03}", idx + 1)
}

/// Seed 100 realistic matches, 60 players (with aliases & dodge entries), and 180 chat messages
/// into `storage`. Safe to call multiple times (idempotent upsert by `dev-mock-*` IDs).
pub fn seed_dev_mock_data(
    storage: &mut Storage,
    self_puuid: &str,
    self_riot_id: &str,
) -> Result<DevSeedSummary> {
    let now = now_unix_secs();
    let self_id = if self_puuid.trim().is_empty() {
        format!("{MOCK_PREFIX}self")
    } else {
        self_puuid.trim().to_ascii_lowercase()
    };
    let (self_name, self_tag) = self_riot_id
        .split_once('#')
        .map(|(n, t)| (n.trim(), t.trim()))
        .filter(|(n, _)| !n.is_empty())
        .unwrap_or(("OrbDev", "DEV"));
    let self_display = format!("{self_name}#{self_tag}");

    // 1. Seed 60 players (with rename history + 8 Dodge List notes).
    let mut dodge_count = 0usize;
    for (idx, (name, tag, old_alias, incognito, dodge_note)) in MOCK_PLAYERS.iter().enumerate() {
        let puuid = mock_player_puuid(idx);
        let seen_recent = now - ((idx as i64) * 3_600 + 600);
        if let Some((old_name, old_tag)) = old_alias {
            storage.observe_player(
                &puuid,
                old_name,
                old_tag,
                *incognito,
                seen_recent - 14 * 86_400,
                true,
            )?;
        }
        storage.observe_player(&puuid, name, tag, *incognito, seen_recent, true)?;
        if let Some(note) = dodge_note {
            storage.set_dodge(&puuid, note, seen_recent)?;
            dodge_count += 1;
        }
    }

    // 2. Seed 100 realistic matches spanning the last 45 days.
    let mut rng = 0x0EB0_2027_0097_u64;
    let mut chat_records: Vec<ChatMessageRecord> = Vec::with_capacity(180);
    let mut chat_seq = 0usize;

    for m_idx in 0..MOCK_MATCH_COUNT {
        let match_id = format!("{MOCK_PREFIX}match-{:03}", m_idx + 1);
        // Spread matches realistically over ~45 days (newest ~25 min ago).
        let age_secs = 1_500 + (m_idx as i64) * 38_400 + (next_u64(&mut rng) % 10_800) as i64;
        let started_at = now - age_secs;

        let (map_id, _) = MAPS[(next_u64(&mut rng) as usize) % MAPS.len()];
        let (self_agent_id, _) = AGENTS[(next_u64(&mut rng) as usize) % AGENTS.len()];
        let server_label = SERVERS[(next_u64(&mut rng) as usize) % SERVERS.len()];

        // Queue mix: ~68% competitive, 12% unrated, 10% swiftplay, 6% deathmatch, 4% premier
        let q_roll = next_u64(&mut rng) % 100;
        let (queue_id, is_ffa) = if q_roll < 68 {
            ("competitive", false)
        } else if q_roll < 80 {
            ("unrated", false)
        } else if q_roll < 90 {
            ("swiftplay", false)
        } else if q_roll < 96 {
            ("deathmatch", true)
        } else {
            ("premier", false)
        };

        let self_team = if next_u64(&mut rng) % 2 == 0 {
            TeamSide::Blue
        } else {
            TeamSide::Red
        };
        let enemy_team = if self_team == TeamSide::Blue {
            TeamSide::Red
        } else {
            TeamSide::Blue
        };

        let out_roll = next_u64(&mut rng) % 100;
        let (outcome, ally_rounds, enemy_rounds, surrendered) = if is_ffa {
            (MatchOutcome::Unknown, None, None, false)
        } else if queue_id == "swiftplay" {
            if out_roll < 55 {
                (
                    MatchOutcome::Win,
                    Some(5),
                    Some((next_u64(&mut rng) % 5) as u32),
                    false,
                )
            } else {
                (
                    MatchOutcome::Loss,
                    Some((next_u64(&mut rng) % 5) as u32),
                    Some(5),
                    false,
                )
            }
        } else if out_roll < 50 {
            // Win (12% overtime)
            if next_u64(&mut rng) % 8 == 0 {
                let ot = 14 + (next_u64(&mut rng) % 3) as u32;
                (MatchOutcome::Win, Some(ot), Some(ot - 2), false)
            } else {
                let opp = 4 + (next_u64(&mut rng) % 8) as u32;
                (MatchOutcome::Win, Some(13), Some(opp), false)
            }
        } else if out_roll < 94 {
            // Loss (some surrenders, some overtime)
            let ff = next_u64(&mut rng) % 12 == 0;
            if ff {
                (MatchOutcome::Loss, Some(5), Some(13), true)
            } else if next_u64(&mut rng) % 8 == 0 {
                let ot = 14 + (next_u64(&mut rng) % 3) as u32;
                (MatchOutcome::Loss, Some(ot - 2), Some(ot), false)
            } else {
                let mine = 4 + (next_u64(&mut rng) % 8) as u32;
                (MatchOutcome::Loss, Some(mine), Some(13), false)
            }
        } else {
            (MatchOutcome::Draw, Some(14), Some(14), false)
        };

        let kills = 8 + (next_u64(&mut rng) % 24) as u32; // 8..=31
        let deaths = 6 + (next_u64(&mut rng) % 18) as u32; // 6..=23
        let assists = 2 + (next_u64(&mut rng) % 12) as u32; // 2..=13
        let self_rr_delta = if queue_id == "competitive" {
            match outcome {
                MatchOutcome::Win => Some(14 + (next_u64(&mut rng) % 15) as i32),
                MatchOutcome::Loss => Some(-(12 + (next_u64(&mut rng) % 14) as i32)),
                MatchOutcome::Draw => Some((next_u64(&mut rng) % 5) as i32),
                _ => None,
            }
        } else {
            None
        };
        let total_rounds = ally_rounds.unwrap_or(10) + enemy_rounds.unwrap_or(10);
        let duration_secs = if is_ffa {
            420 + (next_u64(&mut rng) % 120) as u32
        } else {
            total_rounds * 95 + (next_u64(&mut rng) % 180) as u32
        };
        let self_acs = 145.0 + (kills as f64) * 8.5 + (next_u64(&mut rng) % 35) as f64;
        let self_hs_pct = 14.0 + (next_u64(&mut rng) % 30) as f64;
        let self_adr = 105.0 + (kills as f64) * 5.2 + (next_u64(&mut rng) % 25) as f64;
        let self_first_bloods = (next_u64(&mut rng) % 6) as u32;
        let self_aces = u32::from(kills >= 26 && next_u64(&mut rng) % 4 == 0);

        // Party size: 45% solo, 35% duo (with Rain#EU or Ash#AIR), 12% trio, 8% 5-stack
        let party_roll = next_u64(&mut rng) % 100;
        let party_size: usize = if is_ffa || party_roll < 45 {
            1
        } else if party_roll < 80 {
            2
        } else if party_roll < 92 {
            3
        } else {
            5
        };
        let self_party_id = format!("{MOCK_PREFIX}party-{:03}", m_idx + 1);

        let mut players: Vec<RecordedMatchPlayer> = Vec::with_capacity(10);
        players.push(RecordedMatchPlayer {
            puuid: self_id.clone(),
            riot_id: Some(self_display.clone()),
            incognito: Some(false),
            hide_account_level: Some(false),
            account_level: Some(146),
            team: self_team,
            role: ParticipantRole::Player,
            is_self: true,
            character_id: self_agent_id.to_string(),
            recorded_tier: Some(21), // Ascendant 1
            recorded_rr: Some(54),
            kills: Some(kills),
            deaths: Some(deaths),
            assists: Some(assists),
            party_id: Some(self_party_id.clone()),
        });

        let mut used_indices = Vec::with_capacity(9);
        for slot in 0..9 {
            let mut p_idx = if slot < party_size.saturating_sub(1) {
                // Keep Rain#EU / Ash#AIR / Moss#FOX as regular party teammates for realistic search
                slot
            } else {
                (next_u64(&mut rng) as usize) % MOCK_PLAYERS.len()
            };
            while used_indices.contains(&p_idx) {
                p_idx = (p_idx + 1) % MOCK_PLAYERS.len();
            }
            used_indices.push(p_idx);
            let (pname, ptag, _, pincognito, _) = MOCK_PLAYERS[p_idx];
            let is_ally = slot < 4;
            let team = if is_ally { self_team } else { enemy_team };
            let (agent_id, _) = AGENTS[(p_idx + m_idx + slot) % AGENTS.len()];
            let p_party = if is_ally && slot < party_size.saturating_sub(1) {
                Some(self_party_id.clone())
            } else {
                Some(format!("{MOCK_PREFIX}solo-{m_idx}-{slot}"))
            };
            players.push(RecordedMatchPlayer {
                puuid: mock_player_puuid(p_idx),
                riot_id: Some(format!("{pname}#{ptag}")),
                incognito: Some(pincognito),
                hide_account_level: Some(pincognito),
                account_level: Some(35 + ((p_idx * 17 + m_idx) % 280) as u32),
                team,
                role: ParticipantRole::Player,
                is_self: false,
                character_id: agent_id.to_string(),
                recorded_tier: Some(15 + ((p_idx + m_idx) % 10) as u32),
                recorded_rr: Some(((p_idx * 13) % 99) as i32),
                kills: Some(6 + ((next_u64(&mut rng)) % 22) as u32),
                deaths: Some(7 + ((next_u64(&mut rng)) % 17) as u32),
                assists: Some(1 + ((next_u64(&mut rng)) % 11) as u32),
                party_id: p_party,
            });
        }

        let record = RecordedMatch {
            match_id: match_id.clone(),
            self_puuid: self_id.clone(),
            self_riot_id: self_display.clone(),
            map_id: map_id.to_string(),
            queue_id: queue_id.to_string(),
            server_label: server_label.to_string(),
            is_ffa,
            self_team,
            self_agent_id: self_agent_id.to_string(),
            outcome,
            ally_rounds,
            enemy_rounds,
            self_kills: Some(kills),
            self_deaths: Some(deaths),
            self_assists: Some(assists),
            self_rr_delta,
            self_acs: Some(self_acs),
            self_hs_pct: Some(self_hs_pct),
            self_adr: Some(self_adr),
            self_first_bloods: Some(self_first_bloods),
            self_aces: Some(self_aces),
            duration_secs: Some(duration_secs),
            surrendered,
            season_id: "dev-act-2026".to_string(),
            started_at,
            finalized: true,
            players,
        };
        storage.upsert_recorded_match(&record)?;

        // Seed 1-2 chat messages for the most recent 70 matches + whispers/party messages (~180 total).
        if m_idx < 70 {
            let ally_idx = used_indices[0];
            let enemy_idx = used_indices[5];
            let (aname, atag, _, aincog, _) = MOCK_PLAYERS[ally_idx];
            let (ename, etag, _, eincog, _) = MOCK_PLAYERS[enemy_idx];

            // Team chat message
            chat_seq += 1;
            let is_self_msg = m_idx % 3 == 0;
            chat_records.push(ChatMessageRecord {
                id: format!("{MOCK_PREFIX}chat-{chat_seq:04}"),
                cid: format!("{MOCK_PREFIX}team-{m_idx}@ares-coregame.eu1.pvp.net"),
                channel: ChatChannel::Team,
                self_puuid: self_id.clone(),
                match_id: Some(match_id.clone()),
                sender_puuid: if is_self_msg {
                    self_id.clone()
                } else {
                    mock_player_puuid(ally_idx)
                },
                sender_game_name: if is_self_msg {
                    self_name.to_string()
                } else {
                    aname.to_string()
                },
                sender_game_tag: if is_self_msg {
                    self_tag.to_string()
                } else {
                    atag.to_string()
                },
                body: CHAT_LINES_TEAM[m_idx % CHAT_LINES_TEAM.len()].to_string(),
                sent_at_ms: (started_at + 420) * 1_000,
                is_self: is_self_msg,
                sender_incognito: if is_self_msg {
                    Some(false)
                } else {
                    Some(aincog)
                },
            });

            // All chat message
            chat_seq += 1;
            let all_self = m_idx % 5 == 0;
            chat_records.push(ChatMessageRecord {
                id: format!("{MOCK_PREFIX}chat-{chat_seq:04}"),
                cid: format!("{MOCK_PREFIX}all-{m_idx}@ares-coregame.eu1.pvp.net"),
                channel: ChatChannel::All,
                self_puuid: self_id.clone(),
                match_id: Some(match_id.clone()),
                sender_puuid: if all_self {
                    self_id.clone()
                } else {
                    mock_player_puuid(enemy_idx)
                },
                sender_game_name: if all_self {
                    self_name.to_string()
                } else {
                    ename.to_string()
                },
                sender_game_tag: if all_self {
                    self_tag.to_string()
                } else {
                    etag.to_string()
                },
                body: CHAT_LINES_ALL[m_idx % CHAT_LINES_ALL.len()].to_string(),
                sent_at_ms: (started_at + duration_secs as i64 - 15) * 1_000,
                is_self: all_self,
                sender_incognito: if all_self { Some(false) } else { Some(eincog) },
            });

            // Pre-game message on every 3rd match
            if m_idx % 3 == 0 {
                chat_seq += 1;
                chat_records.push(ChatMessageRecord {
                    id: format!("{MOCK_PREFIX}chat-{chat_seq:04}"),
                    cid: format!("{MOCK_PREFIX}pregame-{m_idx}@ares-pregame.eu1.pvp.net"),
                    channel: ChatChannel::PreGame,
                    self_puuid: self_id.clone(),
                    match_id: Some(match_id.clone()),
                    sender_puuid: mock_player_puuid(ally_idx),
                    sender_game_name: aname.to_string(),
                    sender_game_tag: atag.to_string(),
                    body: CHAT_LINES_PREGAME[m_idx % CHAT_LINES_PREGAME.len()].to_string(),
                    sent_at_ms: (started_at - 45) * 1_000,
                    is_self: false,
                    sender_incognito: Some(aincog),
                });
            }
        }
    }

    // Add 16 Party & Whisper archived messages so every channel filter has rich results.
    for idx in 0..8 {
        let (fname, ftag, _, _, _) = MOCK_PLAYERS[idx];
        let fpuuid = mock_player_puuid(idx);
        let ts_ms = (now - (idx as i64) * 5_400 - 900) * 1_000;

        chat_seq += 1;
        chat_records.push(ChatMessageRecord {
            id: format!("{MOCK_PREFIX}chat-{chat_seq:04}"),
            cid: format!("{MOCK_PREFIX}party@ares-parties.eu1.pvp.net"),
            channel: ChatChannel::Party,
            self_puuid: self_id.clone(),
            match_id: None,
            sender_puuid: if idx % 2 == 0 {
                self_id.clone()
            } else {
                fpuuid.clone()
            },
            sender_game_name: if idx % 2 == 0 {
                self_name.to_string()
            } else {
                fname.to_string()
            },
            sender_game_tag: if idx % 2 == 0 {
                self_tag.to_string()
            } else {
                ftag.to_string()
            },
            body: CHAT_LINES_PARTY[idx % CHAT_LINES_PARTY.len()].to_string(),
            sent_at_ms: ts_ms,
            is_self: idx % 2 == 0,
            sender_incognito: Some(false),
        });

        chat_seq += 1;
        chat_records.push(ChatMessageRecord {
            id: format!("{MOCK_PREFIX}chat-{chat_seq:04}"),
            cid: format!("{fpuuid}@eu1.pvp.net"),
            channel: ChatChannel::Whisper,
            self_puuid: self_id.clone(),
            match_id: None,
            sender_puuid: fpuuid,
            sender_game_name: fname.to_string(),
            sender_game_tag: ftag.to_string(),
            body: CHAT_LINES_WHISPER[idx % CHAT_LINES_WHISPER.len()].to_string(),
            sent_at_ms: ts_ms + 30_000,
            is_self: false,
            sender_incognito: Some(false),
        });
    }

    let _ = storage.observe_players(
        &[PlayerObservation {
            puuid: &self_id,
            game_name: self_name,
            tag_line: self_tag,
            incognito: Some(false),
            seen_at: now,
        }],
        false,
    );
    storage.upsert_chat_messages(&chat_records)?;

    Ok(DevSeedSummary {
        matches: MOCK_MATCH_COUNT,
        players: MOCK_PLAYERS.len(),
        dodge_entries: dodge_count,
        chat_messages: chat_records.len(),
    })
}

/// Remove every `dev-mock-*` record from SQLite while preserving 100% of real Riot data.
pub fn clear_dev_mock_data(storage: &mut Storage) -> Result<usize> {
    storage.clear_dev_mock_rows(MOCK_PREFIX)
}

/// Live-merged mock Friends list for Orb Dev so real Riot friends and mock friends appear side-by-side.
pub fn mock_friends() -> Vec<FriendEntry> {
    type MockFriendRow = (
        &'static str,
        &'static str,
        FriendStatus,
        &'static str,
        Option<(u32, u32)>,
    );
    let entries: &[MockFriendRow] = &[
        (
            "Rain",
            "EU",
            FriendStatus::InGame,
            "Competitive · Ascent (9–7)",
            Some((2, 5)),
        ),
        (
            "Ash",
            "AIR",
            FriendStatus::AgentSelect,
            "Competitive · Agent Select",
            Some((1, 5)),
        ),
        (
            "Moss",
            "FOX",
            FriendStatus::InMenus,
            "In Lobby · Open Party",
            Some((2, 5)),
        ),
        (
            "Rin",
            "JP",
            FriendStatus::InMenus,
            "In Queue · Competitive",
            Some((1, 5)),
        ),
        (
            "Kite",
            "NA",
            FriendStatus::InGame,
            "Swiftplay · Haven (3–2)",
            None,
        ),
        (
            "Luma",
            "VAL",
            FriendStatus::InMenus,
            "In Menus",
            Some((1, 5)),
        ),
        (
            "Sora",
            "EUW",
            FriendStatus::OtherGame,
            "League of Legends",
            None,
        ),
        ("Kairo", "ACE", FriendStatus::Away, "Away · VALORANT", None),
        ("Taro", "TEA", FriendStatus::Offline, "Offline", None),
        ("Bram", "DE", FriendStatus::Offline, "Offline", None),
    ];
    entries
        .iter()
        .enumerate()
        .map(|(idx, (name, tag, status, detail, party))| {
            let puuid = mock_player_puuid(idx);
            FriendEntry {
                pid: format!("{puuid}@eu1.pvp.net"),
                puuid,
                game_name: (*name).to_string(),
                tag_line: (*tag).to_string(),
                status: *status,
                activity_detail: (*detail).to_string(),
                party_info: *party,
            }
        })
        .collect()
}

/// Live-merged mock Friend Requests for Orb Dev.
pub fn mock_friend_requests() -> Vec<FriendRequest> {
    vec![
        FriendRequest {
            pid: format!("{MOCK_PREFIX}player-020@eu1.pvp.net"),
            puuid: format!("{MOCK_PREFIX}player-020"),
            game_name: "Haze".into(),
            tag_line: "SMK".into(),
            direction: FriendRequestDirection::Incoming,
        },
        FriendRequest {
            pid: format!("{MOCK_PREFIX}player-024@eu1.pvp.net"),
            puuid: format!("{MOCK_PREFIX}player-024"),
            game_name: "Kova".into(),
            tag_line: "AIM".into(),
            direction: FriendRequestDirection::Outgoing,
        },
    ]
}

/// Deterministic local whisper history for a `dev-mock-*` friend so whispers work live in Orb Dev.
pub fn mock_whispers(
    friend_puuid: &str,
    friend_name: &str,
    self_puuid: &str,
    self_name: &str,
) -> Vec<WhisperMessage> {
    let now_ms = now_unix_secs() * 1_000;
    let cid = format!("{friend_puuid}@eu1.pvp.net");
    vec![
        WhisperMessage {
            id: format!("{MOCK_PREFIX}whisper-{friend_puuid}-1"),
            cid: cid.clone(),
            sender_puuid: friend_puuid.to_string(),
            sender_name: friend_name.to_string(),
            body: "yo, down for duo ranked after this game?".into(),
            time_ms: now_ms - 420_000,
            is_self: false,
        },
        WhisperMessage {
            id: format!("{MOCK_PREFIX}whisper-{friend_puuid}-2"),
            cid: cid.clone(),
            sender_puuid: self_puuid.to_string(),
            sender_name: self_name.to_string(),
            body: "yeah for sure, finishing up now".into(),
            time_ms: now_ms - 300_000,
            is_self: true,
        },
        WhisperMessage {
            id: format!("{MOCK_PREFIX}whisper-{friend_puuid}-3"),
            cid,
            sender_puuid: friend_puuid.to_string(),
            sender_name: friend_name.to_string(),
            body: "nice, invite me whenever you're in lobby!".into(),
            time_ms: now_ms - 180_000,
            is_self: false,
        },
    ]
}
