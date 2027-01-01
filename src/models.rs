use serde::{Deserialize, Serialize};
use url::Url;

/// Active game lifecycle phase.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum GamePhase {
    #[default]
    WaitingForRiot,
    WaitingForValorant {
        local_alias: Option<String>,
    },
    Menu,
    InQueue {
        queue_id: String,
        party_size: Option<(u32, u32)>,
    },
    PreGame,
    InGame,
    PostGame,
}

impl GamePhase {
    pub fn label(&self) -> &'static str {
        match self {
            Self::WaitingForRiot => "Waiting for Riot Client",
            Self::WaitingForValorant { .. } => "Waiting for VALORANT",
            Self::Menu => "Connected · Menu",
            Self::InQueue { .. } => "In Queue",
            Self::PreGame => "Agent Select",
            Self::InGame => "In-Game",
            Self::PostGame => "Post-Game",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum TeamSide {
    Blue,
    Red,
    #[default]
    Unknown,
}

impl TeamSide {
    pub fn label(self) -> &'static str {
        match self {
            Self::Blue => "Blue",
            Self::Red => "Red",
            Self::Unknown => "Team",
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Blue => "Blue",
            Self::Red => "Red",
            Self::Unknown => "Unknown",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "Blue" => Self::Blue,
            "Red" => Self::Red,
            _ => Self::Unknown,
        }
    }
}

/// Format a Riot ID (`name#tag`, or `name` if tag is empty, or `""` if name is empty).
pub fn format_riot_id(game_name: &str, tag_line: &str) -> String {
    if game_name.is_empty() {
        String::new()
    } else if tag_line.is_empty() {
        game_name.to_string()
    } else {
        format!("{game_name}#{tag_line}")
    }
}

fn pct_rounded(num: usize, den: usize) -> u32 {
    if den == 0 {
        0
    } else {
        ((num as f64 / den as f64) * 100.0).round() as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionState {
    #[default]
    Choosing,
    Selected,
    Locked,
}

impl SelectionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Choosing => "Choosing",
            Self::Selected => "Selected",
            Self::Locked => "Locked",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RankInfo {
    /// Normalized competitive tier (Episode 5+ scale: 0..=27).
    pub tier: u32,
    pub rr: Option<i32>,
    pub leaderboard_rank: Option<u32>,
    pub season_id: Option<String>,
    pub season_name: Option<String>,
    #[serde(default)]
    pub act_wins: Option<u32>,
    #[serde(default)]
    pub act_games: Option<u32>,
}

impl RankInfo {
    /// Current Act competitive winrate percentage (0..=100) when games > 0.
    pub fn act_winrate_pct(&self) -> Option<u32> {
        let games = self.act_games.filter(|&g| g > 0)?;
        let wins = self.act_wins.unwrap_or(0).min(games);
        Some(((wins as f64 / games as f64) * 100.0).round() as u32)
    }
    /// Human-readable full rank name for Episode 5+ normalized tiers.
    pub fn tier_name(&self) -> &'static str {
        tier_full_name(self.tier)
    }

    /// Compact abbreviation (e.g., "D2", "A1", "I3", "Rad").
    pub fn short_name(&self) -> &'static str {
        tier_short_name(self.tier)
    }

    pub fn is_unranked(&self) -> bool {
        self.tier <= 2
    }
}

pub fn tier_full_name(tier: u32) -> &'static str {
    match tier {
        0..=2 => "Unranked",
        3 => "Iron 1",
        4 => "Iron 2",
        5 => "Iron 3",
        6 => "Bronze 1",
        7 => "Bronze 2",
        8 => "Bronze 3",
        9 => "Silver 1",
        10 => "Silver 2",
        11 => "Silver 3",
        12 => "Gold 1",
        13 => "Gold 2",
        14 => "Gold 3",
        15 => "Platinum 1",
        16 => "Platinum 2",
        17 => "Platinum 3",
        18 => "Diamond 1",
        19 => "Diamond 2",
        20 => "Diamond 3",
        21 => "Ascendant 1",
        22 => "Ascendant 2",
        23 => "Ascendant 3",
        24 => "Immortal 1",
        25 => "Immortal 2",
        26 => "Immortal 3",
        27 => "Radiant",
        _ => "Unknown",
    }
}

pub fn tier_short_name(tier: u32) -> &'static str {
    match tier {
        0..=2 => "Unranked",
        3 => "I1",
        4 => "I2",
        5 => "I3",
        6 => "B1",
        7 => "B2",
        8 => "B3",
        9 => "S1",
        10 => "S2",
        11 => "S3",
        12 => "G1",
        13 => "G2",
        14 => "G3",
        15 => "P1",
        16 => "P2",
        17 => "P3",
        18 => "D1",
        19 => "D2",
        20 => "D3",
        21 => "A1",
        22 => "A2",
        23 => "A3",
        24 => "Im1",
        25 => "Im2",
        26 => "Im3",
        27 => "Rad",
        _ => "—",
    }
}

/// Normalize historical Episode 1–4 competitive tiers (> 20) to Episode 5+ scale (+3).
pub fn normalize_tier(raw_tier: u32, is_pre_episode_5: bool) -> u32 {
    if is_pre_episode_5 && raw_tier > 20 && raw_tier <= 24 {
        raw_tier + 3
    } else {
        raw_tier
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DodgeEntry {
    pub puuid: String,
    pub note: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AliasObservation {
    pub game_name: String,
    pub tag_line: String,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
}

impl AliasObservation {
    pub fn riot_id(&self) -> String {
        format_riot_id(&self.game_name, &self.tag_line)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerRecord {
    pub puuid: String,
    pub game_name: String,
    pub tag_line: String,
    pub last_incognito: bool,
    pub last_seen_at: i64,
    pub previous_aliases: Vec<AliasObservation>,
    pub dodge: Option<DodgeEntry>,
}

impl PlayerRecord {
    pub fn riot_id(&self) -> String {
        format_riot_id(&self.game_name, &self.tag_line)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MatchOutcome {
    Win,
    Loss,
    Draw,
    Remake,
    #[default]
    Unknown,
}

impl MatchOutcome {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Win => "Win",
            Self::Loss => "Loss",
            Self::Draw => "Draw",
            Self::Remake => "Remake",
            Self::Unknown => "Unknown",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s {
            "Win" => Self::Win,
            "Loss" => Self::Loss,
            "Draw" => Self::Draw,
            "Remake" => Self::Remake,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RoundStats {
    pub rounds: u32,
    pub kast: u32,
    pub first_bloods: u32,
    pub first_deaths: u32,
    pub damage_delta: i64,
    pub damage_rounds: u32,
}

impl RoundStats {
    pub fn kast_pct(self) -> Option<f64> {
        (self.rounds > 0).then_some(100.0 * self.kast as f64 / self.rounds as f64)
    }

    pub fn opening_pct(self) -> Option<f64> {
        let attempts = self.first_bloods + self.first_deaths;
        (attempts > 0).then_some(100.0 * self.first_bloods as f64 / attempts as f64)
    }

    pub fn dd_per_round(self) -> Option<f64> {
        (self.damage_rounds > 0).then_some(self.damage_delta as f64 / self.damage_rounds as f64)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchSummary {
    pub match_id: String,
    pub map_id: String,
    pub queue_id: String,
    pub agent_id: String,
    pub started_at: i64,
    pub outcome: MatchOutcome,
    pub surrendered: bool,
    pub ally_rounds: Option<u32>,
    pub enemy_rounds: Option<u32>,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub score: u32,
    pub rounds_played: u32,
    pub damage: Option<u32>,
    pub headshots: Option<u32>,
    pub bodyshots: Option<u32>,
    pub legshots: Option<u32>,
    #[serde(default)]
    pub combat: RoundStats,
    pub rr_delta: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AggregateStats {
    pub combat: RoundStats,
    pub sample_count: usize,
    pub wins: usize,
    pub losses: usize,
    pub draws: usize,
    pub kd: Option<f64>,
    pub acs: Option<f64>,
    pub adr: Option<f64>,
    pub hs_pct: Option<f64>,
    pub win_rate: Option<f64>,
}

impl AggregateStats {
    /// Compute aggregate stats over a competitive match window following the verified spec.
    pub fn from_matches(matches: &[MatchSummary]) -> Self {
        Self::from_refs(matches)
    }

    pub fn from_refs<'a>(matches: impl IntoIterator<Item = &'a MatchSummary>) -> Self {
        let mut agg = Self::default();

        let mut total_kills: u64 = 0;
        let mut total_deaths: u64 = 0;
        let mut total_score: u64 = 0;
        let mut total_rounds_for_acs: u64 = 0;
        let mut total_damage: u64 = 0;
        let mut total_rounds_for_adr: u64 = 0;
        let mut total_headshots: u64 = 0;
        let mut total_shots: u64 = 0;

        for m in matches
            .into_iter()
            .filter(|m| m.outcome != MatchOutcome::Remake)
        {
            agg.sample_count += 1;
            agg.combat.rounds += m.combat.rounds;
            agg.combat.kast += m.combat.kast;
            agg.combat.first_bloods += m.combat.first_bloods;
            agg.combat.first_deaths += m.combat.first_deaths;
            agg.combat.damage_delta += m.combat.damage_delta;
            agg.combat.damage_rounds += m.combat.damage_rounds;
            match m.outcome {
                MatchOutcome::Win => agg.wins += 1,
                MatchOutcome::Loss => agg.losses += 1,
                MatchOutcome::Draw => agg.draws += 1,
                MatchOutcome::Unknown | MatchOutcome::Remake => {}
            }
            total_kills += u64::from(m.kills);
            total_deaths += u64::from(m.deaths);
            if m.rounds_played > 0 {
                total_score += u64::from(m.score);
                total_rounds_for_acs += u64::from(m.rounds_played);
                if let Some(dmg) = m.damage {
                    total_damage += u64::from(dmg);
                    total_rounds_for_adr += u64::from(m.rounds_played);
                }
            }
            if let (Some(hs), Some(bs), Some(ls)) = (m.headshots, m.bodyshots, m.legshots) {
                total_headshots += u64::from(hs);
                total_shots += u64::from(hs) + u64::from(bs) + u64::from(ls);
            }
        }

        if agg.sample_count == 0 {
            return agg;
        }
        agg.kd = Some(total_kills as f64 / total_deaths.max(1) as f64);
        if total_rounds_for_acs > 0 {
            agg.acs = Some(total_score as f64 / total_rounds_for_acs as f64);
        }
        if total_rounds_for_adr > 0 {
            agg.adr = Some(total_damage as f64 / total_rounds_for_adr as f64);
        }
        if total_shots > 0 {
            agg.hs_pct = Some((total_headshots as f64 / total_shots as f64) * 100.0);
        }
        let decided = agg.wins + agg.losses + agg.draws;
        if decided > 0 {
            agg.win_rate = Some((agg.wins as f64 / decided as f64) * 100.0);
        }

        agg
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WindowMaterial {
    #[default]
    SolidDark,
    Mica,
}

impl WindowMaterial {
    pub fn label(self) -> &'static str {
        match self {
            Self::SolidDark => "Solid Dark",
            Self::Mica => "Mica (Windows 11)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum UiFont {
    #[default]
    Inter,
    #[serde(rename = "Segoe UI")]
    SegoeUi,
    Calibri,
}

impl UiFont {
    pub const ALL: [Self; 3] = [Self::Inter, Self::SegoeUi, Self::Calibri];

    pub fn label(self) -> &'static str {
        match self {
            Self::Inter => "Inter",
            Self::SegoeUi => "Segoe UI",
            Self::Calibri => "Calibri",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum UiDensity {
    #[default]
    Compact,
    Comfortable,
}

impl UiDensity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Comfortable => "Comfortable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalTool {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub url_template: String,
    // None marks pre-match-link configurations. An explicit empty string disables matches.
    #[serde(default)]
    pub match_url_template: Option<String>,
    pub enabled: bool,
    pub is_builtin: bool,
}

impl ExternalTool {
    const TRACKER_PROFILE: &'static str =
        "https://tracker.gg/valorant/profile/riot/{name_url}%23{tag_url}/overview";
    const TRACKER_MATCH: &'static str = "https://tracker.gg/valorant/match/{match_id}";
    const VTL_PROFILE: &'static str = "https://vtl.lol/id/{puuid}";
    const VTL_MATCH: &'static str = "https://vtl.lol/match/{match_id}";

    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                id: "tracker_gg".to_string(),
                name: "Tracker.gg".to_string(),
                url_template: Self::TRACKER_PROFILE.into(),
                match_url_template: Some(Self::TRACKER_MATCH.into()),
                enabled: true,
                is_builtin: true,
            },
            Self {
                id: "vtl_lol".to_string(),
                name: "vtl.lol".to_string(),
                url_template: Self::VTL_PROFILE.into(),
                match_url_template: Some(Self::VTL_MATCH.into()),
                enabled: true,
                is_builtin: true,
            },
        ]
    }

    pub fn profile_enabled(&self) -> bool {
        self.enabled && !self.url_template.trim().is_empty()
    }

    pub fn match_template(&self) -> &str {
        if let Some(template) = self.match_url_template.as_deref() {
            return template;
        }
        // Never attach a built-in destination to a user-repurposed preset.
        match (
            self.is_builtin,
            self.id.as_str(),
            self.url_template.as_str(),
        ) {
            (true, "tracker_gg", Self::TRACKER_PROFILE) => Self::TRACKER_MATCH,
            (true, "vtl_lol", Self::VTL_PROFILE) => Self::VTL_MATCH,
            _ => "",
        }
    }

    pub fn match_url(&self, id: &str, puuid: &str) -> Option<String> {
        if !self.enabled {
            return None;
        }
        expand_match_template(self.match_template(), id, puuid).ok()
    }
}

pub fn expand_match_template(template: &str, id: &str, puuid: &str) -> Result<String, String> {
    let template = template.trim();
    let valid_id = id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
    if !valid_id {
        return Err("Invalid match ID".into());
    }
    let authority = template
        .strip_prefix("https://")
        .unwrap_or_default()
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if authority.is_empty() || authority.contains(['{', '}', '@', '\\']) {
        return Err("Use a fixed HTTPS host without credentials.".into());
    }
    if !template.contains("{match_id}") {
        return Err("Include {match_id} in the match URL.".into());
    }
    let expanded = template.replace("{match_id}", id);
    if expanded.replace("{puuid}", "").contains(['{', '}']) {
        return Err("Match URLs support only {match_id} and {puuid}.".into());
    }
    expand_template(&expanded, puuid, "", "")
}

const ALLOWED_TEMPLATE_VARS: &[&str] =
    &["puuid", "name", "tag", "name_url", "tag_url", "name_plus"];

const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

fn percent_encode(input: &str, space_as_plus: bool) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for &b in input.as_bytes() {
        if space_as_plus && b == b' ' {
            out.push('+');
        } else if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX_UPPER[(b >> 4) as usize] as char);
            out.push(HEX_UPPER[(b & 0x0F) as usize] as char);
        }
    }
    out
}

/// RFC 3986 percent-encoding for UTF-8 bytes (spaces -> %20, # -> %23).
pub fn percent_encode_rfc3986(input: &str) -> String {
    percent_encode(input, false)
}

/// Same as RFC 3986 percent-encoding, except spaces become `+` and literal `+` stays `%2B`.
pub fn percent_encode_plus(input: &str) -> String {
    percent_encode(input, true)
}

/// Validate an external tool URL template (HTTPS only, fixed host, only known variables).
pub fn validate_url_template(template: &str) -> Result<String, String> {
    let trimmed = template.trim();
    if trimmed.is_empty() {
        return Err("URL template cannot be empty".to_string());
    }
    if trimmed.bytes().any(|b| b.is_ascii_control()) {
        return Err("URL template contains control characters".to_string());
    }
    if !trimmed.starts_with("https://") {
        return Err("Only absolute https:// URLs are allowed".to_string());
    }

    // Ensure host portion has no template substitution and no embedded credentials.
    let after_scheme = &trimmed["https://".len()..];
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if authority.is_empty() {
        return Err("URL must include a fixed host".to_string());
    }
    if authority.contains('@') {
        return Err("Embedded credentials in URL are not allowed".to_string());
    }
    if authority.contains('{') || authority.contains('}') {
        return Err("Host cannot contain template variables".to_string());
    }

    // Parse & validate all `{var}` placeholders.
    let mut rest = trimmed;
    while let Some(open) = rest.find('{') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            return Err("Unclosed template brace `{`".to_string());
        };
        let var_name = &after_open[..close];
        if !ALLOWED_TEMPLATE_VARS.contains(&var_name) {
            return Err(format!("Unknown template variable `{{{var_name}}}`"));
        }
        rest = &after_open[close + 1..];
    }
    if rest.contains('}') {
        return Err("Unmatched closing brace `}`".to_string());
    }

    // Expand with synthetic values and verify the final URL & unchanged authority.
    let sample = expand_template(
        trimmed,
        "863115f1-f068-51cd-a43e-1a5caf649f09",
        "Blue Sky",
        "EUW",
    )?;
    let parsed = Url::parse(&sample).map_err(|e| format!("Invalid URL: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("Only https:// URLs are allowed".to_string());
    }
    let Some(host) = parsed.host_str() else {
        return Err("URL must have a valid host".to_string());
    };
    if host.is_empty() {
        return Err("URL must have a valid host".to_string());
    }
    Ok(sample)
}

/// Expand a validated URL template for a specific player.
pub fn expand_template(
    template: &str,
    puuid: &str,
    game_name: &str,
    tag_line: &str,
) -> Result<String, String> {
    let trimmed = template.trim();
    if !trimmed.starts_with("https://") {
        return Err("Only https:// URLs are allowed".to_string());
    }
    let expected_authority = trimmed["https://".len()..]
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();

    let mut out = String::with_capacity(trimmed.len() + 64);
    let mut rest = trimmed;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            return Err("Unclosed template brace".to_string());
        };
        let var_name = &after_open[..close];
        match var_name {
            "puuid" => {
                if puuid.is_empty() {
                    return Err("Missing PUUID".to_string());
                }
                out.push_str(&percent_encode_rfc3986(puuid));
            }
            "name" => {
                if game_name.is_empty() {
                    return Err("Missing Riot ID name".to_string());
                }
                if game_name.contains(['/', '?', '#', '@', '\\']) {
                    return Err(
                        "Raw {name} cannot contain URL delimiters; use {name_url}".to_string()
                    );
                }
                out.push_str(game_name);
            }
            "tag" => {
                if tag_line.is_empty() {
                    return Err("Missing Riot ID tag".to_string());
                }
                if tag_line.contains(['/', '?', '#', '@', '\\']) {
                    return Err(
                        "Raw {tag} cannot contain URL delimiters; use {tag_url}".to_string()
                    );
                }
                out.push_str(tag_line);
            }
            "name_url" => {
                if game_name.is_empty() {
                    return Err("Missing Riot ID name".to_string());
                }
                out.push_str(&percent_encode_rfc3986(game_name));
            }
            "tag_url" => {
                if tag_line.is_empty() {
                    return Err("Missing Riot ID tag".to_string());
                }
                out.push_str(&percent_encode_rfc3986(tag_line));
            }
            "name_plus" => {
                if game_name.is_empty() {
                    return Err("Missing Riot ID name".to_string());
                }
                out.push_str(&percent_encode_plus(game_name));
            }
            _ => return Err(format!("Unknown variable `{{{var_name}}}`")),
        }
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);

    if out.bytes().any(|b| b.is_ascii_control()) {
        return Err("Expanded URL contains control characters".to_string());
    }
    let parsed = Url::parse(&out).map_err(|e| format!("Invalid expanded URL: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("Expanded URL is not https".to_string());
    }
    let actual_host = parsed.host_str().unwrap_or_default();
    let expected_host = expected_authority.split(':').next().unwrap_or_default();
    if !actual_host.eq_ignore_ascii_case(expected_host) {
        return Err("Expanded URL altered the target host".to_string());
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryView {
    pub name: String,
    pub rules: Vec<crate::filter::FilterRule>,
    pub search: String,
    pub sort: crate::filter::HistorySort,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveMatchColumns {
    pub peak_rank: bool,
    pub act_wr: bool,
    pub seen: bool,
    pub level: bool,
    pub party: bool,
}

impl Default for LiveMatchColumns {
    fn default() -> Self {
        Self {
            peak_rank: true,
            act_wr: true,
            seen: true,
            level: true,
            party: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub history_views: Vec<HistoryView>,
    pub account_manager_enabled: bool,
    pub autostart: bool,
    pub start_minimized: bool,
    pub close_to_tray: bool,
    pub auto_updates: bool,
    pub diagnostic_logging: Option<bool>,
    pub dev_capture_enabled: bool,
    pub streamer_mode: bool,
    pub respect_hidden_levels: Option<bool>,
    pub window_material: WindowMaterial,
    pub ui_density: UiDensity,
    pub ui_font: UiFont,
    pub live_columns: LiveMatchColumns,
    pub dodge_list_enabled: bool,
    pub rename_history_enabled: bool,
    pub dodge_toast_enabled: bool,
    pub match_found_toast_enabled: bool,
    pub party_detection_enabled: bool,
    pub twitch_live_enabled: bool,
    pub players_enabled: bool,
    pub shop_enabled: bool,
    pub friends_enabled: bool,
    pub blocklist_enabled: bool,
    pub chat_enabled: bool,
    pub bulk_open_ignore_self: bool,
    pub bulk_open_ignore_party: bool,
    pub external_tools: Vec<ExternalTool>,
}

impl AppSettings {
    pub fn logging_enabled(&self) -> bool {
        self.diagnostic_logging.unwrap_or(cfg!(debug_assertions))
    }

    pub fn respect_hidden_levels(&self) -> bool {
        self.respect_hidden_levels.unwrap_or(self.streamer_mode)
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            history_views: Vec::new(),
            account_manager_enabled: true,
            autostart: false,
            start_minimized: false,
            close_to_tray: false,
            auto_updates: true,
            diagnostic_logging: None,
            dev_capture_enabled: false,
            streamer_mode: true, // Default ON per user requirement
            respect_hidden_levels: None,
            window_material: WindowMaterial::SolidDark,
            ui_density: UiDensity::Compact,
            ui_font: UiFont::default(),
            live_columns: LiveMatchColumns::default(),
            dodge_list_enabled: true,
            rename_history_enabled: true,
            dodge_toast_enabled: false,
            match_found_toast_enabled: false,
            party_detection_enabled: true,
            twitch_live_enabled: false,
            players_enabled: true,
            shop_enabled: true,
            friends_enabled: true,
            blocklist_enabled: true,
            chat_enabled: true,
            bulk_open_ignore_self: true,
            bulk_open_ignore_party: true,
            external_tools: ExternalTool::defaults(),
        }
    }
}

/// Single privacy projection derived before rendering any row, search index, tooltip, or action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedIdentity {
    pub display_name: String,
    pub is_masked: bool,
    pub visible_level: Option<u32>,
    pub level_hidden: bool,
    pub can_copy_id: bool,
    pub can_open_external: bool,
    pub can_show_note: bool,
    pub can_show_aliases: bool,
}

impl ProjectedIdentity {
    pub fn project(
        riot_id: Option<&str>,
        agent_name: Option<&str>,
        incognito: Option<bool>,
        account_level: Option<u32>,
        hide_account_level: Option<bool>,
        streamer_mode: bool,
    ) -> Self {
        Self::project_with_level_privacy(
            riot_id,
            agent_name,
            incognito,
            account_level,
            hide_account_level,
            streamer_mode,
            streamer_mode,
        )
    }

    pub fn project_with_level_privacy(
        riot_id: Option<&str>,
        agent_name: Option<&str>,
        incognito: Option<bool>,
        account_level: Option<u32>,
        hide_account_level: Option<bool>,
        streamer_mode: bool,
        respect_hidden_levels: bool,
    ) -> Self {
        // Unresolved privacy is treated as masked while Streamer Mode is ON.
        let riot_id = riot_id.map(str::trim).filter(|id| !id.is_empty());
        let has_real_id = riot_id.is_some();
        let is_masked = streamer_mode && incognito.unwrap_or(true);
        let display_name = if is_masked {
            agent_name
                .filter(|s| !s.is_empty())
                .unwrap_or("Hidden")
                .to_string()
        } else {
            riot_id
                .filter(|s| !s.is_empty())
                .or_else(|| agent_name.filter(|s| !s.is_empty()))
                .unwrap_or("Player")
                .to_string()
        };

        // Respect HideAccountLevel independently of name masking.
        let level_hidden = respect_hidden_levels && hide_account_level.unwrap_or(true);
        let visible_level = if level_hidden {
            None
        } else {
            account_level.filter(|&lvl| lvl > 0)
        };

        Self {
            display_name,
            is_masked,
            visible_level,
            level_hidden,
            can_copy_id: !is_masked && has_real_id,
            can_open_external: !is_masked && has_real_id,
            can_show_note: !is_masked,
            can_show_aliases: !is_masked,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ParticipantRole {
    #[default]
    Player,
    Coach,
    Observer,
}

impl ParticipantRole {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Player => "Player",
            Self::Coach => "Coach",
            Self::Observer => "Observer",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedAccount {
    pub puuid: String,
    pub game_name: String,
    pub tag_line: String,
    pub region: String,
    pub shard: String,
    pub account_level: Option<u32>,
    pub current_tier: Option<u32>,
    pub current_rr: Option<i32>,
    pub peak_tier: Option<u32>,
    pub has_session: bool,
    pub session_saved_at: Option<i64>,
    pub rank_updated_at: Option<i64>,
    pub last_used_at: i64,
}

impl SavedAccount {
    pub fn riot_id(&self) -> String {
        format_riot_id(&self.game_name, &self.tag_line)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletBalances {
    pub vp: i64,
    pub radianite: i64,
    pub kingdom_credits: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShopOfferItem {
    pub offer_id: String,
    pub display_name: String,
    pub tier_name: String,
    /// Hex RGB (e.g., 0xF5955B) from `valorant-api.com/v1/contenttiers`.
    pub tier_color_rgb: u32,
    pub cost_vp: i64,
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NightMarketOffer {
    pub offer_id: String,
    pub display_name: String,
    pub tier_name: String,
    pub tier_color_rgb: u32,
    pub base_vp: i64,
    pub discount_vp: i64,
    pub discount_percent: i64,
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShopBundle {
    pub bundle_uuid: String,
    pub display_name: String,
    pub remaining_secs: i64,
    pub total_vp: Option<i64>,
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShopSnapshot {
    pub wallet: WalletBalances,
    pub daily_remaining_secs: i64,
    pub daily_offers: Vec<ShopOfferItem>,
    pub featured_bundle: Option<ShopBundle>,
    pub night_market_remaining_secs: Option<i64>,
    pub night_market: Vec<NightMarketOffer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FriendStatus {
    InGame,
    AgentSelect,
    InMenus,
    Away,
    OtherGame,
    Offline,
}

impl FriendStatus {
    pub fn group_label(self) -> &'static str {
        match self {
            Self::InGame | Self::AgentSelect => "In-Game",
            Self::InMenus | Self::OtherGame => "Online",
            Self::Away => "Away",
            Self::Offline => "Offline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendEntry {
    pub puuid: String,
    pub pid: String,
    pub game_name: String,
    pub tag_line: String,
    pub status: FriendStatus,
    pub activity_detail: String,
    pub party_info: Option<(u32, u32)>,
}

impl FriendEntry {
    pub fn riot_id(&self) -> String {
        format_riot_id(&self.game_name, &self.tag_line)
    }
}

/// A 1-on-1 Riot Client whisper message (`/chat/v6/messages`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperMessage {
    pub id: String,
    pub cid: String,
    pub sender_puuid: String,
    pub sender_name: String,
    pub body: String,
    pub time_ms: i64,
    pub is_self: bool,
}

/// An entry on the local Riot account blocklist (`/chat/v4/blocked`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedPlayer {
    pub puuid: String,
    pub pid: String,
    pub game_name: String,
    pub tag_line: String,
}

impl BlockedPlayer {
    pub fn riot_id(&self) -> String {
        format_riot_id(&self.game_name, &self.tag_line)
    }
}

/// Live Twitch stream metadata verified against Twitch GQL (`game.id == "516575"` / VALORANT).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwitchStreamInfo {
    pub login: String,
    pub display_name: String,
    pub title: String,
    pub viewers_count: u32,
    pub high_confidence: bool,
}

impl TwitchStreamInfo {
    pub fn url(&self) -> String {
        format!("https://www.twitch.tv/{}", self.login)
    }
}

/// A player entry captured inside a locally recorded match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedMatchPlayer {
    pub puuid: String,
    pub riot_id: Option<String>,
    pub incognito: Option<bool>,
    pub hide_account_level: Option<bool>,
    pub account_level: Option<u32>,
    pub team: TeamSide,
    pub role: ParticipantRole,
    pub is_self: bool,
    pub character_id: String,
    pub recorded_tier: Option<u32>,
    pub recorded_rr: Option<i32>,
    pub kills: Option<u32>,
    pub deaths: Option<u32>,
    pub assists: Option<u32>,
    #[serde(default)]
    pub party_id: Option<String>,
}

/// Group players who share a non-empty `party_id` (size >= 2) into deterministic
/// 1-based party numbers `(group_number, party_size)` keyed by lowercase PUUID.
pub fn compute_party_groups<'a>(
    players: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> std::collections::HashMap<String, (u8, usize)> {
    let entries: Vec<(String, String)> = players
        .into_iter()
        .filter_map(|(puuid, pid)| {
            let pid = pid?.trim();
            if pid.is_empty() {
                None
            } else {
                Some((puuid.to_ascii_lowercase(), pid.to_ascii_lowercase()))
            }
        })
        .collect();
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (_, pid) in &entries {
        *counts.entry(pid.as_str()).or_insert(0) += 1;
    }
    let mut party_index: std::collections::HashMap<&str, u8> = std::collections::HashMap::new();
    let mut next_idx: u8 = 1;
    let mut out = std::collections::HashMap::new();
    for (puuid, pid) in &entries {
        let size = counts.get(pid.as_str()).copied().unwrap_or(0);
        if size >= 2 {
            let idx = *party_index.entry(pid.as_str()).or_insert_with(|| {
                let assigned = next_idx;
                next_idx = next_idx.saturating_add(1);
                assigned
            });
            out.insert(puuid.clone(), (idx, size));
        }
    }
    out
}

/// A match observed while Orb was running, persisted cross-account in `data.db`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChatChannel {
    PreGame,
    Team,
    All,
    Party,
    Whisper,
}

impl ChatChannel {
    pub const ALL: [Self; 5] = [
        Self::Team,
        Self::All,
        Self::PreGame,
        Self::Party,
        Self::Whisper,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreGame => "pregame",
            Self::Team => "team",
            Self::All => "all",
            Self::Party => "party",
            Self::Whisper => "whisper",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw.to_ascii_lowercase().as_str() {
            "pregame" | "pre-game" | "agent_select" => Self::PreGame,
            "team" => Self::Team,
            "all" => Self::All,
            "party" => Self::Party,
            _ => Self::Whisper,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PreGame => "Agent Select",
            Self::Team => "Team",
            Self::All => "All",
            Self::Party => "Party",
            Self::Whisper => "Whisper",
        }
    }
}

/// Persisted chat message archived locally in SQLite (Team, All, Pre-Game, Party, Whisper).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessageRecord {
    pub id: String,
    pub cid: String,
    pub channel: ChatChannel,
    pub self_puuid: String,
    pub match_id: Option<String>,
    pub sender_puuid: String,
    pub sender_game_name: String,
    pub sender_game_tag: String,
    pub body: String,
    pub sent_at_ms: i64,
    pub is_self: bool,
    #[serde(default)]
    pub sender_incognito: Option<bool>,
}

impl ChatMessageRecord {
    pub fn sender_riot_id(&self) -> String {
        format_riot_id(&self.sender_game_name, &self.sender_game_tag)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordedMatch {
    pub match_id: String,
    pub self_puuid: String,
    pub self_riot_id: String,
    pub map_id: String,
    pub queue_id: String,
    pub server_label: String,
    pub is_ffa: bool,
    pub self_team: TeamSide,
    pub self_agent_id: String,
    pub outcome: MatchOutcome,
    pub ally_rounds: Option<u32>,
    pub enemy_rounds: Option<u32>,
    pub self_kills: Option<u32>,
    pub self_deaths: Option<u32>,
    pub self_assists: Option<u32>,
    #[serde(default)]
    pub self_rr_delta: Option<i32>,
    #[serde(default)]
    pub self_acs: Option<f64>,
    #[serde(default)]
    pub self_hs_pct: Option<f64>,
    #[serde(default)]
    pub self_adr: Option<f64>,
    #[serde(default)]
    pub self_first_bloods: Option<u32>,
    #[serde(default)]
    pub self_aces: Option<u32>,
    #[serde(default)]
    pub duration_secs: Option<u32>,
    #[serde(default)]
    pub surrendered: bool,
    #[serde(default)]
    pub season_id: String,
    pub started_at: i64,
    pub finalized: bool,
    pub players: Vec<RecordedMatchPlayer>,
}

/// Active account restriction or queue penalty from `GET /restrictions/v3/penalties`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPenalty {
    pub id: String,
    pub reason: String,
    pub label: String,
    pub is_queue_restriction: bool,
    pub is_indefinite: bool,
    /// Unix epoch seconds when the restriction expires (`None` if indefinite or unavailable).
    pub expires_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FriendRequestDirection {
    Incoming,
    Outgoing,
}

/// Local Riot Client friend request from `/chat/v4/friendrequests`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequest {
    pub pid: String,
    pub puuid: String,
    pub game_name: String,
    pub tag_line: String,
    pub direction: FriendRequestDirection,
}

impl FriendRequest {
    pub fn riot_id(&self) -> String {
        format_riot_id(&self.game_name, &self.tag_line)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartyAccessibility {
    Open,
    Closed,
}

impl PartyAccessibility {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Closed => "Closed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyMember {
    pub puuid: String,
    pub riot_id: Option<String>,
    pub is_self: bool,
    pub is_leader: bool,
    pub is_ready: Option<bool>,
    pub incognito: Option<bool>,
}

/// Live party snapshot from `/parties/v1/parties/{party_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyState {
    pub party_id: String,
    pub accessibility: Option<PartyAccessibility>,
    pub queue_id: String,
    pub max_size: Option<usize>,
    pub invite_code: Option<String>,
    pub can_manage: bool,
    pub members: Vec<PartyMember>,
}

impl PartyState {
    pub fn ready_count(&self) -> usize {
        self.members
            .iter()
            .filter(|m| m.is_ready == Some(true))
            .count()
    }

    pub fn is_full(&self) -> bool {
        self.max_size.is_some_and(|max| self.members.len() >= max)
    }
}

/// Local SQLite aggregated map insight row.
#[derive(Debug, Clone, PartialEq)]
pub struct MapInsight {
    pub map_id: String,
    pub games: usize,
    pub wins: usize,
    pub losses: usize,
    pub avg_kd: Option<f64>,
}

impl MapInsight {
    pub fn win_rate_frac(&self) -> f32 {
        if self.games == 0 {
            0.0
        } else {
            (self.wins as f64 / self.games as f64).clamp(0.0, 1.0) as f32
        }
    }

    pub fn win_rate_pct(&self) -> u32 {
        pct_rounded(self.wins, self.games)
    }
}

/// Local SQLite aggregated agent insight row.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentInsight {
    pub agent_id: String,
    pub games: usize,
    pub wins: usize,
    pub losses: usize,
    pub avg_kills: Option<f64>,
    pub avg_deaths: Option<f64>,
    pub avg_assists: Option<f64>,
    pub avg_kd: Option<f64>,
}

impl AgentInsight {
    pub fn win_rate_pct(&self) -> u32 {
        pct_rounded(self.wins, self.games)
    }
}

/// Local SQLite aggregated teammate ("Played together") insight row.
#[derive(Debug, Clone, PartialEq)]
pub struct TeammateInsight {
    pub puuid: String,
    pub display_name: String,
    pub games: usize,
    pub wins: usize,
    pub losses: usize,
    pub duo_games: usize,
    pub party_games: usize,
    pub avg_kd: Option<f64>,
}

impl TeammateInsight {
    pub fn win_rate_pct(&self) -> u32 {
        pct_rounded(self.wins, self.games)
    }

    pub fn context_label(&self) -> String {
        if self.duo_games > 0 {
            if self.duo_games == 1 {
                "1 duo game".to_string()
            } else {
                format!("{} duo games", self.duo_games)
            }
        } else if self.party_games > 0 {
            format!("{} in party", self.party_games)
        } else {
            "Ally".to_string()
        }
    }
}

/// Full local SQLite insights snapshot for the active Match History filter predicate.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HistoryInsights {
    pub decided_games: usize,
    pub maps: Vec<MapInsight>,
    pub agents: Vec<AgentInsight>,
    pub teammates: Vec<TeammateInsight>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_rank_normalization_handles_pre_episode_5() {
        assert_eq!(normalize_tier(20, true), 20); // Diamond 3 stays 20
        assert_eq!(normalize_tier(21, true), 24); // Ep 1-4 Immortal 1 -> 24
        assert_eq!(normalize_tier(24, true), 27); // Ep 1-4 Radiant -> 27
        assert_eq!(normalize_tier(21, false), 21); // Ep 5+ Ascendant 1 stays 21
        assert_eq!(normalize_tier(27, false), 27); // Ep 5+ Radiant stays 27
    }

    #[test]
    fn external_url_templates_validate_and_encode() {
        let tracker = "https://tracker.gg/valorant/profile/riot/{name_url}%23{tag_url}/overview";
        let preview = validate_url_template(tracker).expect("valid tracker.gg template");
        assert_eq!(
            preview,
            "https://tracker.gg/valorant/profile/riot/Blue%20Sky%23EUW/overview"
        );

        let vtl = "https://vtl.lol/id/{puuid}";
        let vtl_preview = validate_url_template(vtl).expect("valid vtl.lol template");
        assert_eq!(
            vtl_preview,
            "https://vtl.lol/id/863115f1-f068-51cd-a43e-1a5caf649f09"
        );

        assert!(validate_url_template("http://tracker.gg/x").is_err());
        assert!(validate_url_template("https://{name}.evil.com/x").is_err());
        assert!(validate_url_template("https://user:pass@tracker.gg/x").is_err());
        assert!(validate_url_template("https://tracker.gg/{unknown}").is_err());
    }

    #[test]
    fn aggregate_stats_handles_zero_deaths_and_partial_hit_zones() {
        let matches = vec![
            MatchSummary {
                match_id: "m1".into(),
                map_id: "ascent".into(),
                queue_id: "competitive".into(),
                agent_id: "sova".into(),
                started_at: 100,
                outcome: MatchOutcome::Win,
                surrendered: false,
                ally_rounds: Some(13),
                enemy_rounds: Some(9),
                kills: 20,
                deaths: 0,
                assists: 5,
                score: 4400,
                rounds_played: 22,
                damage: Some(3300),
                headshots: Some(10),
                bodyshots: Some(25),
                legshots: Some(5),
                combat: RoundStats::default(),
                rr_delta: Some(22),
            },
            MatchSummary {
                match_id: "m2".into(),
                map_id: "haven".into(),
                queue_id: "competitive".into(),
                agent_id: "sage".into(),
                started_at: 90,
                outcome: MatchOutcome::Draw,
                surrendered: false,
                ally_rounds: Some(14),
                enemy_rounds: Some(14),
                kills: 10,
                deaths: 0,
                assists: 4,
                score: 2800,
                rounds_played: 28,
                damage: None,
                headshots: None,
                bodyshots: None,
                legshots: None,
                combat: RoundStats::default(),
                rr_delta: Some(0),
            },
        ];

        let stats = AggregateStats::from_matches(&matches);
        assert_eq!(stats.kd, Some(30.0));
        assert_eq!(stats.acs, Some(7200.0 / 50.0));
        assert_eq!(stats.adr, Some(3300.0 / 22.0));
        assert_eq!(stats.hs_pct, Some(25.0));
        assert_eq!(stats.win_rate, Some(50.0));
    }

    #[test]
    fn missing_ids_use_agents_without_enabling_id_actions() {
        for id in [None, Some(""), Some("  ")] {
            for privacy in [None, Some(false), Some(true)] {
                let p = ProjectedIdentity::project(id, Some("Omen"), privacy, None, None, false);
                assert_eq!(p.display_name, "Omen");
                assert!(!p.is_masked);
                assert!(!p.can_copy_id && !p.can_open_external);
            }
        }
        let p = ProjectedIdentity::project(None, None, None, None, None, false);
        assert_eq!(p.display_name, "Player");
    }

    #[test]
    fn privacy_projection_enforces_streamer_mode_and_hide_level() {
        let masked = ProjectedIdentity::project(
            Some("Secret#EUW"),
            Some("Omen"),
            Some(true),
            Some(150),
            Some(false),
            true,
        );
        assert!(masked.is_masked);
        assert_eq!(masked.display_name, "Omen");
        assert!(!masked.can_copy_id);
        assert!(!masked.can_open_external);
        assert!(!masked.can_show_note);
        assert_eq!(masked.visible_level, Some(150));

        // With Streamer Mode ON, HideAccountLevel hides the level.
        let masked_hidden_lvl = ProjectedIdentity::project(
            Some("Secret#EUW"),
            Some("Omen"),
            Some(true),
            Some(150),
            Some(true),
            true,
        );
        assert!(masked_hidden_lvl.is_masked);
        assert!(masked_hidden_lvl.level_hidden);
        assert_eq!(masked_hidden_lvl.visible_level, None);

        // With Streamer Mode OFF, real (> 0) account levels are shown even when HideAccountLevel is true.
        let unmasked_hidden_lvl = ProjectedIdentity::project(
            Some("Secret#EUW"),
            Some("Omen"),
            Some(true),
            Some(150),
            Some(true),
            false,
        );
        assert!(!unmasked_hidden_lvl.is_masked);
        assert!(!unmasked_hidden_lvl.level_hidden);
        assert_eq!(unmasked_hidden_lvl.display_name, "Secret#EUW");
        assert!(unmasked_hidden_lvl.can_copy_id);
        assert_eq!(unmasked_hidden_lvl.visible_level, Some(150));

        // Zero / unknown account levels stay hidden as None.
        let zero_lvl = ProjectedIdentity::project(
            Some("Secret#EUW"),
            Some("Omen"),
            Some(false),
            Some(0),
            Some(false),
            false,
        );
        assert_eq!(zero_lvl.visible_level, None);
    }
}
