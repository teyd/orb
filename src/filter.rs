//! Structured Match History filter AST, deterministic English query-bar lexer,
//! and parameterized SQLite Schema v3 compiler.

use chrono::Utc;
use rusqlite::types::Value;

use crate::models::{MatchOutcome, RecordedMatch, TeamSide};
use crate::riot::static_data::StaticCatalog;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetOp {
    IsAnyOf,
    IsNoneOf,
}

impl SetOp {
    pub fn label(self) -> &'static str {
        match self {
            Self::IsAnyOf => "is",
            Self::IsNoneOf => "is not",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::IsAnyOf => Self::IsNoneOf,
            Self::IsNoneOf => Self::IsAnyOf,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentRelation {
    Me,
    Ally,
    Enemy,
    Any,
}

impl AgentRelation {
    pub fn field_label(self) -> &'static str {
        match self {
            Self::Me => "My Agent",
            Self::Ally => "Ally Agent",
            Self::Enemy => "Enemy Agent",
            Self::Any => "Any Agent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerRelation {
    WithAlly,
    AgainstEnemy,
    Any,
}

impl PlayerRelation {
    pub fn label(self) -> &'static str {
        match self {
            Self::WithAlly => "with",
            Self::AgainstEnemy => "against",
            Self::Any => "any",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::WithAlly => Self::AgainstEnemy,
            Self::AgainstEnemy => Self::Any,
            Self::Any => Self::WithAlly,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DodgeFilter {
    AnyDodged,
    AllyDodged,
    EnemyDodged,
    NoneDodged,
}

impl DodgeFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::AnyDodged => "Has flagged player",
            Self::AllyDodged => "Flagged ally",
            Self::EnemyDodged => "Flagged enemy",
            Self::NoneDodged => "No flagged players",
        }
    }

    pub fn cycle(self) -> Self {
        match self {
            Self::AnyDodged => Self::AllyDodged,
            Self::AllyDodged => Self::EnemyDodged,
            Self::EnemyDodged => Self::NoneDodged,
            Self::NoneDodged => Self::AnyDodged,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyBucket {
    Solo,
    Duo,
    Trio,
    FiveStack,
    AnyStack,
}

impl PartyBucket {
    pub fn label(self) -> &'static str {
        match self {
            Self::Solo => "Solo",
            Self::Duo => "Duo",
            Self::Trio => "Trio",
            Self::FiveStack => "5-Stack",
            Self::AnyStack => "Any stack (2+)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericMetric {
    Kd,
    Kills,
    ScoreDiff,
}

impl NumericMetric {
    pub fn label(self) -> &'static str {
        match self {
            Self::Kd => "K/D",
            Self::Kills => "Kills",
            Self::ScoreDiff => "Score diff",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CmpOp {
    Gte(f64),
    Lte(f64),
}

impl CmpOp {
    pub fn op_label(self) -> &'static str {
        match self {
            Self::Gte(_) => ">=",
            Self::Lte(_) => "<=",
        }
    }

    pub fn value(self) -> f64 {
        match self {
            Self::Gte(v) | Self::Lte(v) => v,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Gte(v) => Self::Lte(v),
            Self::Lte(v) => Self::Gte(v),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DateFilter {
    LastDays(u32),
    After(i64),
    Before(i64),
}

impl DateFilter {
    pub fn label(&self) -> String {
        match self {
            Self::LastDays(1) => "Last 24h".to_string(),
            Self::LastDays(d) => format!("Last {d}d"),
            Self::After(ts) => format!("After {ts}"),
            Self::Before(ts) => format!("Before {ts}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum FilterRule {
    Date(DateFilter),
    Map {
        op: SetOp,
        map_ids: Vec<String>,
        labels: Vec<String>,
    },
    Queue {
        op: SetOp,
        queue_ids: Vec<String>,
        labels: Vec<String>,
    },
    Agent {
        relation: AgentRelation,
        op: SetOp,
        agent_ids: Vec<String>,
        labels: Vec<String>,
    },
    Player {
        relation: PlayerRelation,
        query: String,
    },
    Outcome {
        op: SetOp,
        outcomes: Vec<MatchOutcome>,
    },
    Account {
        op: SetOp,
        accounts: Vec<String>,
    },
    Dodge(DodgeFilter),
    Party {
        op: SetOp,
        buckets: Vec<PartyBucket>,
    },
    Numeric {
        metric: NumericMetric,
        op: CmpOp,
    },
    Overtime(bool),
}

impl FilterRule {
    pub fn field_label(&self) -> &'static str {
        match self {
            Self::Date(_) => "Date",
            Self::Map { .. } => "Map",
            Self::Queue { .. } => "Queue",
            Self::Agent { relation, .. } => relation.field_label(),
            Self::Player { .. } => "Player",
            Self::Outcome { .. } => "Outcome",
            Self::Account { .. } => "Account",
            Self::Dodge(_) => "Dodge",
            Self::Party { .. } => "Party",
            Self::Numeric { metric, .. } => metric.label(),
            Self::Overtime(_) => "Overtime",
        }
    }

    pub fn op_label(&self) -> &'static str {
        match self {
            Self::Date(_) => "in",
            Self::Map { op, .. }
            | Self::Queue { op, .. }
            | Self::Agent { op, .. }
            | Self::Outcome { op, .. }
            | Self::Account { op, .. }
            | Self::Party { op, .. } => op.label(),
            Self::Player { relation, .. } => relation.label(),
            Self::Dodge(_) => "is",
            Self::Numeric { op, .. } => op.op_label(),
            Self::Overtime(yes) => if *yes { "is" } else { "is not" },
        }
    }

    pub fn value_summary(&self) -> String {
        match self {
            Self::Date(d) => d.label(),
            Self::Map { labels, .. }
            | Self::Queue { labels, .. }
            | Self::Agent { labels, .. } => join_summary(labels),
            Self::Player { query, .. } => query.clone(),
            Self::Outcome { outcomes, .. } => {
                let names: Vec<String> = outcomes
                    .iter()
                    .map(|o| match o {
                        MatchOutcome::Win => "Win".to_string(),
                        MatchOutcome::Loss => "Loss".to_string(),
                        MatchOutcome::Draw => "Draw".to_string(),
                        MatchOutcome::Remake => "Remake".to_string(),
                        MatchOutcome::Unknown => "Other".to_string(),
                    })
                    .collect();
                join_summary(&names)
            }
            Self::Account { accounts, .. } => join_summary(accounts),
            Self::Dodge(d) => d.label().to_string(),
            Self::Party { buckets, .. } => {
                let names: Vec<String> = buckets.iter().map(|b| b.label().to_string()).collect();
                join_summary(&names)
            }
            Self::Numeric { metric, op } => match metric {
                NumericMetric::Kd => format!("{:.1}", op.value()),
                NumericMetric::Kills | NumericMetric::ScoreDiff => format!("{}", op.value() as i64),
            },
            Self::Overtime(_) => "26+ rounds".to_string(),
        }
    }

    pub fn toggle_operator(&mut self) {
        match self {
            Self::Map { op, .. }
            | Self::Queue { op, .. }
            | Self::Agent { op, .. }
            | Self::Outcome { op, .. }
            | Self::Account { op, .. }
            | Self::Party { op, .. } => *op = op.toggle(),
            Self::Player { relation, .. } => *relation = relation.cycle(),
            Self::Dodge(d) => *d = d.cycle(),
            Self::Numeric { op, .. } => *op = op.toggle(),
            Self::Overtime(yes) => *yes = !*yes,
            Self::Date(d) => {
                *d = match d {
                    DateFilter::LastDays(1) => DateFilter::LastDays(7),
                    DateFilter::LastDays(7) => DateFilter::LastDays(30),
                    DateFilter::LastDays(30) => DateFilter::LastDays(90),
                    _ => DateFilter::LastDays(1),
                };
            }
        }
    }
}

fn join_summary(items: &[String]) -> String {
    match items.len() {
        0 => "—".to_string(),
        1 => items[0].clone(),
        2 => format!("{}, {}", items[0], items[1]),
        n => format!("{}, {} +{}", items[0], items[1], n - 2),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchFilterQuery {
    pub rules: Vec<FilterRule>,
    pub quick_text: String,
    pub limit: usize,
    pub offset: usize,
}

impl Default for MatchFilterQuery {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            quick_text: String::new(),
            limit: 100,
            offset: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistoryAggregateStats {
    pub total_matches: usize,
    pub wins: usize,
    pub losses: usize,
    pub draws: usize,
    pub total_kills: u64,
    pub total_deaths: u64,
}

impl HistoryAggregateStats {
    pub fn decided(&self) -> usize {
        self.wins + self.losses + self.draws
    }

    pub fn winrate_pct(&self) -> Option<u32> {
        let d = self.decided();
        (d > 0).then(|| ((self.wins as f64 / d as f64) * 100.0).round() as u32)
    }

    pub fn kd(&self) -> Option<f64> {
        if self.total_kills == 0 && self.total_deaths == 0 {
            return None;
        }
        Some(self.total_kills as f64 / self.total_deaths.max(1) as f64)
    }

    pub fn format_summary(&self) -> String {
        if self.total_matches == 0 {
            return "0 matches".to_string();
        }
        let mut parts = vec![if self.total_matches == 1 {
            "1 match".to_string()
        } else {
            format!("{} matches", self.total_matches)
        }];
        if self.decided() > 0 {
            if self.draws > 0 {
                parts.push(format!("{}W {}L {}D", self.wins, self.losses, self.draws));
            } else {
                parts.push(format!("{}W {}L", self.wins, self.losses));
            }
            if let Some(wr) = self.winrate_pct() {
                parts.push(format!("{wr}% WR"));
            }
        }
        if let Some(kd) = self.kd() {
            parts.push(format!("{kd:.2} K/D"));
        }
        parts.join(" · ")
    }
}

/// Deterministic English token parser for the unified Match History search bar.
/// Recognizes tokens like `map:ascent,haven`, `-map:breeze`, `q:ranked`, `me:jett`,
/// `ally:sage`, `enemy:reyna`, `with:alice`, `vs:bob`, `is:win`, `is:ot`, `has:dodge`,
/// `party:duo`, `last:30d`, `kd>=1.5`, `kills>=20`, `diff>=5`.
/// Unrecognized bare words stay in `quick_text`.
pub fn parse_query_bar(input: &str, catalog: &StaticCatalog) -> (Vec<FilterRule>, String) {
    let mut rules = Vec::new();
    let mut leftover = Vec::new();

    for raw in split_query_tokens(input) {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        if let Some(rule) = parse_single_token(token, catalog) {
            rules.push(rule);
        } else {
            leftover.push(token.to_string());
        }
    }

    (rules, leftover.join(" "))
}

fn split_query_tokens(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in input.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_single_token(token: &str, catalog: &StaticCatalog) -> Option<FilterRule> {
    // Numeric comparisons: `kd>=1.5`, `kills>=20`, `diff<=2`
    for (prefix, metric) in [
        ("kd", NumericMetric::Kd),
        ("kills", NumericMetric::Kills),
        ("diff", NumericMetric::ScoreDiff),
    ] {
        let lower = token.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix(prefix) {
            if let Some(v) = rest.strip_prefix(">=").and_then(|s| s.parse::<f64>().ok()) {
                return Some(FilterRule::Numeric {
                    metric,
                    op: CmpOp::Gte(v),
                });
            }
            if let Some(v) = rest.strip_prefix("<=").and_then(|s| s.parse::<f64>().ok()) {
                return Some(FilterRule::Numeric {
                    metric,
                    op: CmpOp::Lte(v),
                });
            }
            if let Some(v) = rest.strip_prefix('>').and_then(|s| s.parse::<f64>().ok()) {
                return Some(FilterRule::Numeric {
                    metric,
                    op: CmpOp::Gte(v),
                });
            }
            if let Some(v) = rest.strip_prefix('<').and_then(|s| s.parse::<f64>().ok()) {
                return Some(FilterRule::Numeric {
                    metric,
                    op: CmpOp::Lte(v),
                });
            }
        }
    }

    let (negated, body) = match token.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    let (key, val) = body.split_once(':')?;
    if val.is_empty() {
        return None;
    }
    let op = if negated {
        SetOp::IsNoneOf
    } else {
        SetOp::IsAnyOf
    };

    match key.to_ascii_lowercase().as_str() {
        "map" => {
            let mut ids = Vec::new();
            let mut labels = Vec::new();
            for item in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let low = item.to_ascii_lowercase();
                if let Some((url, asset)) = catalog
                    .maps_by_url
                    .iter()
                    .find(|(_, a)| a.display_name.to_ascii_lowercase() == low || a.display_name.to_ascii_lowercase().starts_with(&low))
                {
                    ids.push(url.to_ascii_lowercase());
                    labels.push(asset.display_name.clone());
                } else {
                    ids.push(low);
                    labels.push(item.to_string());
                }
            }
            (!ids.is_empty()).then_some(FilterRule::Map {
                op,
                map_ids: ids,
                labels,
            })
        }
        "q" | "queue" => {
            let mut ids = Vec::new();
            let mut labels = Vec::new();
            for item in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if let Some((qid, label)) = canonical_queue(item) {
                    ids.push(qid.to_string());
                    labels.push(label.to_string());
                }
            }
            (!ids.is_empty()).then_some(FilterRule::Queue {
                op,
                queue_ids: ids,
                labels,
            })
        }
        "me" | "ally" | "enemy" | "agent" => {
            let relation = match key.to_ascii_lowercase().as_str() {
                "me" => AgentRelation::Me,
                "ally" => AgentRelation::Ally,
                "enemy" => AgentRelation::Enemy,
                _ => AgentRelation::Any,
            };
            let mut ids = Vec::new();
            let mut labels = Vec::new();
            for item in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let low = item.to_ascii_lowercase();
                if let Some((uuid, asset)) = catalog
                    .agents
                    .iter()
                    .find(|(_, a)| a.display_name.to_ascii_lowercase() == low || a.display_name.to_ascii_lowercase().starts_with(&low))
                {
                    ids.push(uuid.to_ascii_lowercase());
                    labels.push(asset.display_name.clone());
                } else {
                    ids.push(low);
                    labels.push(item.to_string());
                }
            }
            (!ids.is_empty()).then_some(FilterRule::Agent {
                relation,
                op,
                agent_ids: ids,
                labels,
            })
        }
        "with" => Some(FilterRule::Player {
            relation: PlayerRelation::WithAlly,
            query: val.to_string(),
        }),
        "vs" | "against" => Some(FilterRule::Player {
            relation: PlayerRelation::AgainstEnemy,
            query: val.to_string(),
        }),
        "player" => Some(FilterRule::Player {
            relation: PlayerRelation::Any,
            query: val.to_string(),
        }),
        "is" => match val.to_ascii_lowercase().as_str() {
            "win" | "w" => Some(FilterRule::Outcome {
                op,
                outcomes: vec![MatchOutcome::Win],
            }),
            "loss" | "lose" | "l" => Some(FilterRule::Outcome {
                op,
                outcomes: vec![MatchOutcome::Loss],
            }),
            "draw" | "d" => Some(FilterRule::Outcome {
                op,
                outcomes: vec![MatchOutcome::Draw],
            }),
            "remake" | "rmk" => Some(FilterRule::Outcome {
                op,
                outcomes: vec![MatchOutcome::Remake],
            }),
            "ot" | "overtime" => Some(FilterRule::Overtime(!negated)),
            _ => None,
        },
        "has" => match val.to_ascii_lowercase().as_str() {
            "dodge" | "flagged" => Some(FilterRule::Dodge(if negated {
                DodgeFilter::NoneDodged
            } else {
                DodgeFilter::AnyDodged
            })),
            _ => None,
        },
        "party" => {
            let mut buckets = Vec::new();
            for item in val.split(',').map(str::trim) {
                match item.to_ascii_lowercase().as_str() {
                    "solo" | "1" => buckets.push(PartyBucket::Solo),
                    "duo" | "2" => buckets.push(PartyBucket::Duo),
                    "trio" | "3" => buckets.push(PartyBucket::Trio),
                    "5" | "5stack" | "five" => buckets.push(PartyBucket::FiveStack),
                    "stack" | "any" | "party" => buckets.push(PartyBucket::AnyStack),
                    _ => {}
                }
            }
            (!buckets.is_empty()).then_some(FilterRule::Party { op, buckets })
        }
        "acc" | "account" => Some(FilterRule::Account {
            op,
            accounts: val.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        }),
        "last" => {
            let low = val.to_ascii_lowercase();
            let days = low
                .strip_suffix('d')
                .and_then(|n| n.parse::<u32>().ok())
                .or_else(|| (low == "24h").then_some(1))?;
            Some(FilterRule::Date(DateFilter::LastDays(days.max(1))))
        }
        _ => None,
    }
}

pub fn canonical_queue(input: &str) -> Option<(&'static str, &'static str)> {
    match input.to_ascii_lowercase().as_str() {
        "comp" | "competitive" | "ranked" => Some(("competitive", "Competitive")),
        "unrated" | "unranked" => Some(("unrated", "Unrated")),
        "swift" | "swiftplay" => Some(("swiftplay", "Swiftplay")),
        "sr" | "spikerush" | "spike" => Some(("spikerush", "Spike Rush")),
        "dm" | "deathmatch" | "ffa" => Some(("deathmatch", "Deathmatch")),
        "tdm" | "hurm" | "teamdeathmatch" => Some(("hurm", "Team Deathmatch")),
        "premier" => Some(("premier", "Premier")),
        _ => None,
    }
}

pub struct CompiledSql {
    pub where_sql: String,
    pub params: Vec<Value>,
}

struct SqlBuilder {
    clauses: Vec<String>,
    params: Vec<Value>,
}

impl SqlBuilder {
    fn new() -> Self {
        Self {
            clauses: vec!["1 = 1".to_string()],
            params: Vec::new(),
        }
    }

    fn bind(&mut self, v: impl Into<Value>) -> String {
        self.params.push(v.into());
        format!("?{}", self.params.len())
    }

    fn bind_in(&mut self, values: &[String]) -> String {
        let ph: Vec<String> = values.iter().map(|s| self.bind(s.clone())).collect();
        format!("({})", ph.join(", "))
    }

    fn push(&mut self, clause: impl Into<String>) {
        self.clauses.push(clause.into());
    }
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('%');
    for ch in s.to_ascii_lowercase().chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

/// Compile a `MatchFilterQuery` into a 100% parameterized SQLite `WHERE` clause
/// targeting `recorded_matches AS m` and `recorded_match_players AS rmp`.
pub fn compile_match_filter(
    query: &MatchFilterQuery,
    streamer_mode: bool,
    now_ts: i64,
) -> CompiledSql {
    let mut b = SqlBuilder::new();

    for rule in &query.rules {
        match rule {
            FilterRule::Date(df) => match df {
                DateFilter::LastDays(days) => {
                    let cutoff = now_ts.saturating_sub((*days as i64) * 86_400);
                    let p = b.bind(cutoff);
                    b.push(format!("m.started_at >= {p}"));
                }
                DateFilter::After(ts) => {
                    let p = b.bind(*ts);
                    b.push(format!("m.started_at >= {p}"));
                }
                DateFilter::Before(ts) => {
                    let p = b.bind(*ts);
                    b.push(format!("m.started_at <= {p}"));
                }
            },
            FilterRule::Map { op, map_ids, .. } if !map_ids.is_empty() => {
                let lowered: Vec<String> = map_ids.iter().map(|s| s.to_ascii_lowercase()).collect();
                let list = b.bind_in(&lowered);
                match op {
                    SetOp::IsAnyOf => b.push(format!("lower(m.map_id) IN {list}")),
                    SetOp::IsNoneOf => b.push(format!("lower(m.map_id) NOT IN {list}")),
                }
            }
            FilterRule::Queue { op, queue_ids, .. } if !queue_ids.is_empty() => {
                let lowered: Vec<String> = queue_ids.iter().map(|s| s.to_ascii_lowercase()).collect();
                let list = b.bind_in(&lowered);
                match op {
                    SetOp::IsAnyOf => b.push(format!("lower(m.queue_id) IN {list}")),
                    SetOp::IsNoneOf => b.push(format!("lower(m.queue_id) NOT IN {list}")),
                }
            }
            FilterRule::Outcome { op, outcomes } if !outcomes.is_empty() => {
                let vals: Vec<String> = outcomes
                    .iter()
                    .map(|o| match o {
                        MatchOutcome::Win => "Win".to_string(),
                        MatchOutcome::Loss => "Loss".to_string(),
                        MatchOutcome::Draw => "Draw".to_string(),
                        MatchOutcome::Remake => "Remake".to_string(),
                        MatchOutcome::Unknown => "Unknown".to_string(),
                    })
                    .collect();
                let list = b.bind_in(&vals);
                match op {
                    SetOp::IsAnyOf => b.push(format!("(m.finalized = 1 AND m.outcome IN {list})")),
                    SetOp::IsNoneOf => b.push(format!("(m.finalized = 1 AND m.outcome NOT IN {list})")),
                }
            }
            FilterRule::Account { op, accounts } if !accounts.is_empty() => {
                let mut sub = Vec::new();
                for acc in accounts {
                    let pat = b.bind(escape_like(acc));
                    sub.push(format!("lower(m.self_riot_id) LIKE {pat} ESCAPE '\\'"));
                }
                let joined = sub.join(" OR ");
                match op {
                    SetOp::IsAnyOf => b.push(format!("({joined})")),
                    SetOp::IsNoneOf => b.push(format!("NOT ({joined})")),
                }
            }
            FilterRule::Agent {
                relation,
                op,
                agent_ids,
                ..
            } if !agent_ids.is_empty() => {
                let lowered: Vec<String> = agent_ids.iter().map(|s| s.to_ascii_lowercase()).collect();
                let list = b.bind_in(&lowered);
                if *relation == AgentRelation::Me {
                    match op {
                        SetOp::IsAnyOf => b.push(format!("lower(m.self_agent_id) IN {list}")),
                        SetOp::IsNoneOf => b.push(format!("lower(m.self_agent_id) NOT IN {list}")),
                    }
                } else {
                    let rel_cond = match relation {
                        AgentRelation::Ally => "AND rmp.is_ally = 1 AND rmp.is_self = 0",
                        AgentRelation::Enemy => "AND rmp.is_ally = 0 AND rmp.is_self = 0 AND m.is_ffa = 0",
                        AgentRelation::Any => "",
                        AgentRelation::Me => unreachable!(),
                    };
                    let exists = format!(
                        "EXISTS (SELECT 1 FROM recorded_match_players rmp \
                         WHERE rmp.match_id = m.match_id AND rmp.self_puuid = m.self_puuid \
                           AND rmp.role = 'Player' {rel_cond} \
                           AND rmp.character_id IN {list})"
                    );
                    match op {
                        SetOp::IsAnyOf => b.push(exists),
                        SetOp::IsNoneOf => b.push(format!("NOT {exists}")),
                    }
                }
            }
            FilterRule::Player { relation, query } if !query.trim().is_empty() => {
                let pat = b.bind(escape_like(query.trim()));
                let rel_cond = match relation {
                    PlayerRelation::WithAlly => "AND rmp.is_ally = 1 AND rmp.is_self = 0 AND m.is_ffa = 0",
                    PlayerRelation::AgainstEnemy => "AND rmp.is_ally = 0 AND rmp.is_self = 0",
                    PlayerRelation::Any => "AND rmp.is_self = 0",
                };
                let privacy_cond = if streamer_mode {
                    "AND rmp.incognito = 0"
                } else {
                    ""
                };
                b.push(format!(
                    "EXISTS (SELECT 1 FROM recorded_match_players rmp \
                     WHERE rmp.match_id = m.match_id AND rmp.self_puuid = m.self_puuid \
                       AND rmp.role = 'Player' {rel_cond} {privacy_cond} \
                       AND (lower(rmp.riot_id) LIKE {pat} ESCAPE '\\' \
                            OR EXISTS (SELECT 1 FROM riot_id_history h \
                                       WHERE lower(h.puuid) = rmp.player_puuid \
                                         AND lower(h.game_name || '#' || h.tag_line) LIKE {pat} ESCAPE '\\')))"
                ));
            }
            FilterRule::Dodge(df) => {
                let (neg, rel) = match df {
                    DodgeFilter::AnyDodged => (false, ""),
                    DodgeFilter::AllyDodged => (false, "AND rmp.is_ally = 1 AND m.is_ffa = 0"),
                    DodgeFilter::EnemyDodged => (false, "AND rmp.is_ally = 0 AND m.is_ffa = 0"),
                    DodgeFilter::NoneDodged => (true, ""),
                };
                let exists = format!(
                    "EXISTS (SELECT 1 FROM recorded_match_players rmp \
                     INNER JOIN dodge_list dl ON lower(dl.puuid) = rmp.player_puuid \
                     WHERE rmp.match_id = m.match_id AND rmp.self_puuid = m.self_puuid \
                       AND rmp.role = 'Player' AND rmp.is_self = 0 {rel})"
                );
                if neg {
                    b.push(format!("NOT {exists}"));
                } else {
                    b.push(exists);
                }
            }
            FilterRule::Party { op, buckets } if !buckets.is_empty() => {
                let mut conds = Vec::new();
                for bucket in buckets {
                    match bucket {
                        PartyBucket::Solo => conds.push("m.self_party_size = 1"),
                        PartyBucket::Duo => conds.push("m.self_party_size = 2"),
                        PartyBucket::Trio => conds.push("m.self_party_size = 3"),
                        PartyBucket::FiveStack => conds.push("m.self_party_size = 5"),
                        PartyBucket::AnyStack => conds.push("m.self_party_size >= 2"),
                    }
                }
                let joined = conds.join(" OR ");
                match op {
                    SetOp::IsAnyOf => b.push(format!("(m.self_party_size IS NOT NULL AND ({joined}))")),
                    SetOp::IsNoneOf => b.push(format!("(m.self_party_size IS NOT NULL AND NOT ({joined}))")),
                }
            }
            FilterRule::Numeric { metric, op } => {
                let cmp = match op {
                    CmpOp::Gte(_) => ">=",
                    CmpOp::Lte(_) => "<=",
                };
                let p = b.bind(op.value());
                match metric {
                    NumericMetric::Kd => b.push(format!(
                        "(m.self_kills IS NOT NULL AND m.self_deaths IS NOT NULL \
                          AND (CAST(m.self_kills AS REAL) / MAX(1, m.self_deaths)) {cmp} {p})"
                    )),
                    NumericMetric::Kills => {
                        b.push(format!("(m.self_kills IS NOT NULL AND m.self_kills {cmp} {p})"))
                    }
                    NumericMetric::ScoreDiff => b.push(format!(
                        "(m.is_ffa = 0 AND m.ally_rounds IS NOT NULL AND m.enemy_rounds IS NOT NULL \
                          AND ABS(m.ally_rounds - m.enemy_rounds) {cmp} {p})"
                    )),
                }
            }
            FilterRule::Overtime(yes) => {
                if *yes {
                    b.push("(m.is_ffa = 0 AND m.ally_rounds IS NOT NULL AND m.enemy_rounds IS NOT NULL AND (m.ally_rounds + m.enemy_rounds) >= 26)");
                } else {
                    b.push("(m.is_ffa = 0 AND m.ally_rounds IS NOT NULL AND m.enemy_rounds IS NOT NULL AND (m.ally_rounds + m.enemy_rounds) < 26)");
                }
            }
            _ => {}
        }
    }

    if !query.quick_text.trim().is_empty() {
        let pat = b.bind(escape_like(query.quick_text.trim()));
        let privacy_cond = if streamer_mode {
            "AND rmp.incognito = 0"
        } else {
            ""
        };
        b.push(format!(
            "(lower(m.map_id) LIKE {pat} ESCAPE '\\' \
              OR lower(m.self_riot_id) LIKE {pat} ESCAPE '\\' \
              OR EXISTS (SELECT 1 FROM recorded_match_players rmp \
                         WHERE rmp.match_id = m.match_id AND rmp.self_puuid = m.self_puuid \
                           AND rmp.role = 'Player' {privacy_cond} AND lower(rmp.riot_id) LIKE {pat} ESCAPE '\\'))"
        ));
    }

    CompiledSql {
        where_sql: b.clauses.join(" AND "),
        params: b.params,
    }
}

/// In-memory matcher used exclusively for fixture scenes (`is_fixture_scene == true`)
/// where there is no live SQLite connection.
pub fn filter_matches_in_memory<'a>(
    matches: &'a [RecordedMatch],
    query: &MatchFilterQuery,
    catalog: &StaticCatalog,
    streamer_mode: bool,
) -> (HistoryAggregateStats, Vec<&'a RecordedMatch>) {
    let now = Utc::now().timestamp();
    let mut out = Vec::new();
    let mut stats = HistoryAggregateStats::default();

    for rec in matches {
        if !matches_in_memory(rec, query, catalog, streamer_mode, now) {
            continue;
        }
        stats.total_matches += 1;
        if rec.finalized {
            match rec.outcome {
                MatchOutcome::Win => stats.wins += 1,
                MatchOutcome::Loss => stats.losses += 1,
                MatchOutcome::Draw => stats.draws += 1,
                MatchOutcome::Remake | MatchOutcome::Unknown => {}
            }
        }
        stats.total_kills += u64::from(rec.self_kills.unwrap_or(0));
        stats.total_deaths += u64::from(rec.self_deaths.unwrap_or(0));
        out.push(rec);
    }

    (stats, out)
}

fn matches_in_memory(
    rec: &RecordedMatch,
    query: &MatchFilterQuery,
    catalog: &StaticCatalog,
    streamer_mode: bool,
    now_ts: i64,
) -> bool {
    for rule in &query.rules {
        let pass = match rule {
            FilterRule::Date(DateFilter::LastDays(d)) => {
                rec.started_at >= now_ts.saturating_sub((*d as i64) * 86_400)
            }
            FilterRule::Date(DateFilter::After(ts)) => rec.started_at >= *ts,
            FilterRule::Date(DateFilter::Before(ts)) => rec.started_at <= *ts,
            FilterRule::Map { op, map_ids, .. } => {
                let m = rec.map_id.to_ascii_lowercase();
                let hit = map_ids.iter().any(|id| m == id.to_ascii_lowercase() || m.contains(&id.to_ascii_lowercase()));
                if *op == SetOp::IsAnyOf { hit } else { !hit }
            }
            FilterRule::Queue { op, queue_ids, .. } => {
                let q = rec.queue_id.to_ascii_lowercase();
                let hit = queue_ids.iter().any(|id| q == id.to_ascii_lowercase());
                if *op == SetOp::IsAnyOf { hit } else { !hit }
            }
            FilterRule::Outcome { op, outcomes } => {
                let hit = rec.finalized && outcomes.contains(&rec.outcome);
                if *op == SetOp::IsAnyOf { hit } else { rec.finalized && !hit }
            }
            FilterRule::Account { op, accounts } => {
                let a = rec.self_riot_id.to_ascii_lowercase();
                let hit = accounts.iter().any(|x| a.contains(&x.to_ascii_lowercase()));
                if *op == SetOp::IsAnyOf { hit } else { !hit }
            }
            FilterRule::Agent { relation, op, agent_ids, .. } => {
                let hit = match relation {
                    AgentRelation::Me => agent_ids.iter().any(|a| rec.self_agent_id.eq_ignore_ascii_case(a)),
                    AgentRelation::Ally => rec.players.iter().any(|p| !p.is_self && p.team == rec.self_team && agent_ids.iter().any(|a| p.character_id.eq_ignore_ascii_case(a))),
                    AgentRelation::Enemy => !rec.is_ffa && rec.players.iter().any(|p| p.team != rec.self_team && agent_ids.iter().any(|a| p.character_id.eq_ignore_ascii_case(a))),
                    AgentRelation::Any => rec.players.iter().any(|p| agent_ids.iter().any(|a| p.character_id.eq_ignore_ascii_case(a))),
                };
                if *op == SetOp::IsAnyOf { hit } else { !hit }
            }
            FilterRule::Player { relation, query } => {
                let q = query.trim().to_ascii_lowercase();
                rec.players.iter().any(|p| {
                    if p.is_self { return false; }
                    if streamer_mode && p.incognito != Some(false) { return false; }
                    let rel_ok = match relation {
                        PlayerRelation::WithAlly => !rec.is_ffa && p.team == rec.self_team,
                        PlayerRelation::AgainstEnemy => rec.is_ffa || p.team != rec.self_team,
                        PlayerRelation::Any => true,
                    };
                    rel_ok && p.riot_id.as_deref().unwrap_or("").to_ascii_lowercase().contains(&q)
                })
            }
            FilterRule::Numeric { metric, op } => {
                let val_opt = match metric {
                    NumericMetric::Kd => match (rec.self_kills, rec.self_deaths) {
                        (Some(k), Some(d)) => Some(k as f64 / d.max(1) as f64),
                        _ => None,
                    },
                    NumericMetric::Kills => rec.self_kills.map(|k| k as f64),
                    NumericMetric::ScoreDiff => match (rec.is_ffa, rec.ally_rounds, rec.enemy_rounds) {
                        (false, Some(a), Some(e)) => Some((a as i64 - e as i64).abs() as f64),
                        _ => None,
                    },
                };
                match (val_opt, op) {
                    (Some(v), CmpOp::Gte(t)) => v >= *t,
                    (Some(v), CmpOp::Lte(t)) => v <= *t,
                    _ => false,
                }
            }
            FilterRule::Overtime(yes) => match (rec.is_ffa, rec.ally_rounds, rec.enemy_rounds) {
                (false, Some(a), Some(e)) => (a + e >= 26) == *yes,
                _ => false,
            },
            FilterRule::Party { op, buckets } => {
                let self_pid = rec.players.iter().find(|p| p.is_self).and_then(|p| p.party_id.as_deref());
                let size = self_pid.map(|pid| rec.players.iter().filter(|p| p.party_id.as_deref() == Some(pid)).count());
                let hit = size.is_some_and(|sz| {
                    buckets.iter().any(|b| match b {
                        PartyBucket::Solo => sz == 1,
                        PartyBucket::Duo => sz == 2,
                        PartyBucket::Trio => sz == 3,
                        PartyBucket::FiveStack => sz == 5,
                        PartyBucket::AnyStack => sz >= 2,
                    })
                });
                if *op == SetOp::IsAnyOf { hit } else { size.is_some() && !hit }
            }
            FilterRule::Dodge(_) => true,
        };
        if !pass {
            return false;
        }
    }

    if !query.quick_text.trim().is_empty() {
        let q = query.quick_text.trim().to_ascii_lowercase();
        let map_name = catalog
            .maps_by_url
            .get(&rec.map_id.to_ascii_lowercase())
            .map(|a| a.display_name.to_ascii_lowercase())
            .unwrap_or_else(|| rec.map_id.to_ascii_lowercase());
        let hit = map_name.contains(&q)
            || rec.self_riot_id.to_ascii_lowercase().contains(&q)
            || rec.players.iter().any(|p| {
                !(streamer_mode && p.incognito != Some(false))
                    && p.riot_id.as_deref().unwrap_or("").to_ascii_lowercase().contains(&q)
            });
        if !hit {
            return false;
        }
    }

    true
}

/// Compute `self_party_size` (1..=5) from a recorded match's players if `party_id` is known.
pub fn compute_self_party_size(rec: &RecordedMatch) -> Option<u32> {
    let self_pid = rec
        .players
        .iter()
        .find(|p| p.is_self || p.puuid.eq_ignore_ascii_case(&rec.self_puuid))
        .and_then(|p| p.party_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let count = rec
        .players
        .iter()
        .filter(|p| {
            p.party_id
                .as_deref()
                .is_some_and(|pid| pid.trim().eq_ignore_ascii_case(self_pid))
        })
        .count();
    (count > 0).then_some(count as u32)
}

pub fn team_is_ally(player_team: TeamSide, self_team: TeamSide, is_ffa: bool) -> bool {
    !is_ffa && self_team != TeamSide::Unknown && player_team == self_team
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_complex_english_tokens_and_leftover_text() {
        let catalog = StaticCatalog::default();
        let (rules, quick) = parse_query_bar(
            "map:ascent,haven -map:breeze q:ranked,swift vs:Alice kd>=1.5 last:30d is:win party:duo has:dodge soloq",
            &catalog,
        );
        assert_eq!(quick, "soloq");
        assert_eq!(rules.len(), 9);
        assert!(matches!(&rules[0], FilterRule::Map { op: SetOp::IsAnyOf, map_ids, .. } if map_ids.len() == 2));
        assert!(matches!(&rules[1], FilterRule::Map { op: SetOp::IsNoneOf, map_ids, .. } if map_ids == &["breeze"]));
        assert!(matches!(&rules[2], FilterRule::Queue { op: SetOp::IsAnyOf, queue_ids, .. } if queue_ids == &["competitive", "swiftplay"]));
        assert!(matches!(&rules[3], FilterRule::Player { relation: PlayerRelation::AgainstEnemy, query } if query == "Alice"));
        assert!(matches!(&rules[4], FilterRule::Numeric { metric: NumericMetric::Kd, op: CmpOp::Gte(v) } if (*v - 1.5).abs() < 1e-6));
        assert!(matches!(&rules[5], FilterRule::Date(DateFilter::LastDays(30))));
        assert!(matches!(&rules[6], FilterRule::Outcome { op: SetOp::IsAnyOf, outcomes } if outcomes == &[MatchOutcome::Win]));
        assert!(matches!(&rules[7], FilterRule::Party { op: SetOp::IsAnyOf, buckets } if buckets == &[PartyBucket::Duo]));
        assert!(matches!(&rules[8], FilterRule::Dodge(DodgeFilter::AnyDodged)));
    }

    #[test]
    fn compiles_parameterized_sql_without_injection() {
        let query = MatchFilterQuery {
            rules: vec![
                FilterRule::Player {
                    relation: PlayerRelation::AgainstEnemy,
                    query: "'; DROP TABLE players; --".into(),
                },
                FilterRule::Numeric {
                    metric: NumericMetric::Kd,
                    op: CmpOp::Gte(1.5),
                },
            ],
            quick_text: String::new(),
            limit: 50,
            offset: 0,
        };
        let compiled = compile_match_filter(&query, true, 1_700_000_000);
        assert!(!compiled.where_sql.contains("DROP TABLE"));
        assert!(compiled.where_sql.contains("AND rmp.incognito = 0"));
        assert_eq!(compiled.params.len(), 2);
    }
}
