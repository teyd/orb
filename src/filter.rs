//! Structured Match History filter AST, deterministic English query-bar lexer,
//! and parameterized SQLite Schema v3 compiler.

use std::cmp::Ordering;

use chrono::Utc;
use rusqlite::types::Value;
use serde::{Deserialize, Serialize};

use crate::models::{MatchOutcome, ParticipantRole, RecordedMatch, TeamSide};
use crate::riot::static_data::StaticCatalog;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumericMetric {
    Kd,
    Kills,
    Deaths,
    Assists,
    ScoreDiff,
    Rr,
}

impl NumericMetric {
    pub fn label(self) -> &'static str {
        match self {
            Self::Kd => "K/D",
            Self::Kills => "Kills",
            Self::Deaths => "Deaths",
            Self::Assists => "Assists",
            Self::ScoreDiff => "Score diff",
            Self::Rr => "RR",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistorySort {
    #[default]
    Newest,
    Oldest,
    Kills,
    Kd,
    Rr,
}

impl HistorySort {
    pub const ALL: [Self; 5] = [Self::Newest, Self::Oldest, Self::Kills, Self::Kd, Self::Rr];

    pub fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
            Self::Kills => "Highest Kills",
            Self::Kd => "Best K/D",
            Self::Rr => "Highest RR",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    Server {
        op: SetOp,
        servers: Vec<String>,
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
    DecidedTeamOnly,
}

impl FilterRule {
    pub fn field_label(&self) -> &'static str {
        match self {
            Self::Date(_) => "Date",
            Self::Map { .. } => "Map",
            Self::Queue { .. } => "Queue",
            Self::Server { .. } => "Server",
            Self::Agent { relation, .. } => relation.field_label(),
            Self::Player { .. } => "Player",
            Self::Outcome { .. } => "Outcome",
            Self::Account { .. } => "Account",
            Self::Dodge(_) => "Dodge",
            Self::Party { .. } => "Party",
            Self::Numeric { metric, .. } => metric.label(),
            Self::Overtime(_) => "Overtime",
            Self::DecidedTeamOnly => "Scope",
        }
    }

    pub fn op_label(&self) -> &'static str {
        match self {
            Self::Date(_) => "in",
            Self::Map { op, .. }
            | Self::Queue { op, .. }
            | Self::Server { op, .. }
            | Self::Agent { op, .. }
            | Self::Outcome { op, .. }
            | Self::Account { op, .. }
            | Self::Party { op, .. } => op.label(),
            Self::Player { relation, .. } => relation.label(),
            Self::Dodge(_) => "is",
            Self::Numeric { op, .. } => op.op_label(),
            Self::Overtime(yes) => {
                if *yes {
                    "is"
                } else {
                    "is not"
                }
            }
            Self::DecidedTeamOnly => "is",
        }
    }

    pub fn value_summary(&self) -> String {
        match self {
            Self::Date(d) => d.label(),
            Self::Map { labels, .. } | Self::Queue { labels, .. } | Self::Agent { labels, .. } => {
                join_summary(labels)
            }
            Self::Server { servers, .. } => join_summary(servers),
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
                NumericMetric::Rr => {
                    let v = op.value().round() as i64;
                    if v > 0 {
                        format!("+{v}")
                    } else {
                        format!("{v}")
                    }
                }
                NumericMetric::Kills
                | NumericMetric::Deaths
                | NumericMetric::Assists
                | NumericMetric::ScoreDiff => format!("{}", op.value() as i64),
            },
            Self::Overtime(_) => "26+ rounds".to_string(),
            Self::DecidedTeamOnly => "Decided team games".to_string(),
        }
    }

    pub fn toggle_operator(&mut self) {
        match self {
            Self::Map { op, .. }
            | Self::Queue { op, .. }
            | Self::Server { op, .. }
            | Self::Agent { op, .. }
            | Self::Outcome { op, .. }
            | Self::Account { op, .. }
            | Self::Party { op, .. } => *op = op.toggle(),
            Self::Player { relation, .. } => *relation = relation.cycle(),
            Self::Dodge(d) => *d = d.cycle(),
            Self::Numeric { op, .. } => *op = op.toggle(),
            Self::Overtime(yes) => *yes = !*yes,
            Self::DecidedTeamOnly => {}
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchFilterQuery {
    pub rules: Vec<FilterRule>,
    pub quick_text: String,
    #[serde(default)]
    pub sort: HistorySort,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Default)]
pub struct HistoryDomains {
    pub servers: std::collections::BTreeSet<String>,
    pub accounts: std::collections::BTreeSet<String>,
    pub maps: std::collections::BTreeSet<String>,
    pub queues: std::collections::BTreeSet<String>,
}

/// Probe the last few conditions, newest first. Only suggest a removal proven to restore results.
pub(crate) fn relax_history_rule(
    query: &MatchFilterQuery,
    mut exists: impl FnMut(&MatchFilterQuery) -> bool,
) -> Option<usize> {
    let mut candidate = query.clone();
    (0..query.rules.len()).rev().take(4).find(|&idx| {
        let rule = candidate.rules.remove(idx);
        let found = exists(&candidate);
        candidate.rules.insert(idx, rule);
        found
    })
}

impl Default for MatchFilterQuery {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            quick_text: String::new(),
            sort: HistorySort::default(),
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

/// Extract an optional `HistorySort` directive or natural-language sort phrase from a query-bar
/// string, returning `(sort, remaining_input)` without altering `parse_query_bar`'s signature.
///
/// Recognized forms (case-insensitive, ignored inside double quotes):
/// - `sort:newest`, `sort:oldest`, `sort:kills`, `sort:kd`, `sort:k/d`, `sort:rr` (and aliases)
/// - `sort by <...>`, `sorted by <...>`, `order by <...>`
/// - Natural phrases: `highest kills`, `most kills`, `top kills`, `best kills`, `max kills`,
///   `best kd`, `best k/d`, `highest kd`, `highest k/d`, `top kd`, `highest rr`, `most rr`,
///   `best rr`, `top rr`, `biggest rr`, `oldest first`, `oldest matches`, `oldest games`,
///   `earliest first`, `newest first`, `newest matches`, `newest games`, `latest first`,
///   `most recent`, `recent first`.
pub fn parse_history_sort(input: &str) -> (Option<HistorySort>, String) {
    struct RawToken<'a> {
        raw: &'a str,
        quoted: bool,
    }

    let mut tokens: Vec<RawToken<'_>> = Vec::new();
    let bytes = input.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() {
            break;
        }
        let start = idx;
        let mut quoted = false;
        let mut in_quotes = false;
        while idx < bytes.len() {
            let b = bytes[idx];
            if b == b'"' {
                in_quotes = !in_quotes;
                quoted = true;
                idx += 1;
            } else if b.is_ascii_whitespace() && !in_quotes {
                break;
            } else {
                idx += 1;
            }
        }
        tokens.push(RawToken {
            raw: &input[start..idx],
            quoted,
        });
    }

    fn parse_sort_key(key: &str) -> Option<HistorySort> {
        match key {
            "newest" | "new" | "recent" | "latest" | "date" => Some(HistorySort::Newest),
            "oldest" | "old" | "earliest" => Some(HistorySort::Oldest),
            "kills" | "kill" | "k" => Some(HistorySort::Kills),
            "kd" | "k/d" => Some(HistorySort::Kd),
            "rr" | "rr_delta" | "rrdelta" => Some(HistorySort::Rr),
            _ => None,
        }
    }

    let mut sort: Option<HistorySort> = None;
    let mut kept: Vec<&str> = Vec::with_capacity(tokens.len());
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok.quoted {
            kept.push(tok.raw);
            i += 1;
            continue;
        }
        let clean0 = strip_edge_punctuation(tok.raw);
        let low0 = clean0.to_ascii_lowercase();

        // 1. Explicit `sort:<key>`
        if let Some(val) = low0.strip_prefix("sort:")
            && let Some(parsed) = parse_sort_key(val)
        {
            sort = Some(parsed);
            i += 1;
            continue;
        }

        // 2. Three-word phrases: "sort by <key>", "sorted by <key>", "order by <key>",
        //    "highest rr gain", "most rr gained"
        if i + 2 < tokens.len() && !tokens[i + 1].quoted && !tokens[i + 2].quoted {
            let low1 = strip_edge_punctuation(tokens[i + 1].raw).to_ascii_lowercase();
            let low2 = strip_edge_punctuation(tokens[i + 2].raw).to_ascii_lowercase();
            if matches!(low0.as_str(), "sort" | "sorted" | "order") && low1 == "by" {
                if let Some(parsed) = parse_sort_key(&low2) {
                    sort = Some(parsed);
                    i += 3;
                    continue;
                }
                if i + 3 < tokens.len() && !tokens[i + 3].quoted {
                    let low3 = strip_edge_punctuation(tokens[i + 3].raw).to_ascii_lowercase();
                    let tail = format!("{low2} {low3}");
                    let parsed = match tail.as_str() {
                        "highest kills" | "most kills" | "top kills" | "best kills"
                        | "max kills" => Some(HistorySort::Kills),
                        "best kd" | "best k/d" | "highest kd" | "highest k/d" | "top kd"
                        | "top k/d" | "max kd" | "max k/d" => Some(HistorySort::Kd),
                        "highest rr" | "most rr" | "best rr" | "top rr" | "biggest rr"
                        | "rr gain" | "rr delta" => Some(HistorySort::Rr),
                        "oldest first" | "earliest first" => Some(HistorySort::Oldest),
                        "newest first" | "latest first" | "most recent" | "recent first" => {
                            Some(HistorySort::Newest)
                        }
                        _ => None,
                    };
                    if let Some(parsed) = parsed {
                        sort = Some(parsed);
                        i += 4;
                        continue;
                    }
                }
            }
            let triple = format!("{low0} {low1} {low2}");
            if matches!(
                triple.as_str(),
                "highest rr gain" | "most rr gained" | "best rr gain" | "highest rr delta"
            ) {
                sort = Some(HistorySort::Rr);
                i += 3;
                continue;
            }
        }

        // 3. Two-word natural phrases
        if i + 1 < tokens.len() && !tokens[i + 1].quoted {
            let low1 = strip_edge_punctuation(tokens[i + 1].raw).to_ascii_lowercase();
            let pair = format!("{low0} {low1}");
            let parsed = match pair.as_str() {
                "highest kills" | "most kills" | "top kills" | "best kills" | "max kills" => {
                    Some(HistorySort::Kills)
                }
                "best kd" | "best k/d" | "highest kd" | "highest k/d" | "top kd" | "top k/d"
                | "max kd" | "max k/d" => Some(HistorySort::Kd),
                "highest rr" | "most rr" | "best rr" | "top rr" | "biggest rr" => {
                    Some(HistorySort::Rr)
                }
                "oldest first" | "oldest matches" | "oldest games" | "earliest first" => {
                    Some(HistorySort::Oldest)
                }
                "newest first" | "newest matches" | "newest games" | "latest first"
                | "most recent" | "recent first" => Some(HistorySort::Newest),
                _ => None,
            };
            if let Some(parsed) = parsed {
                sort = Some(parsed);
                i += 2;
                continue;
            }
        }

        kept.push(tok.raw);
        i += 1;
    }

    (sort, kept.join(" "))
}

/// Offline, rule-based English-only natural-language parser for the Match History search bar.
///
/// Translates plain English phrases into structured `FilterRule`s without any AI model,
/// cloud call, or legacy `key:value` syntax.
///
/// Examples:
/// - `"ranked wins on Haven"` -> Queue(Competitive) + Outcome(Win) + Map(Haven)
/// - `"Jett games with 20+ kills"` -> My Agent(Jett) + Kills >= 20
/// - `"duo losses against Reyna in last 7 days"` -> Party(Duo) + Outcome(Loss) + Enemy Agent(Reyna) + Last 7d
/// - `"overtime matches not on Breeze with 1.5+ kd"` -> Overtime + Map(is not Breeze) + K/D >= 1.5
///
/// Unrecognized bare words (such as player Riot IDs) stay in `quick_text`.
pub fn parse_query_bar(input: &str, catalog: &StaticCatalog) -> (Vec<FilterRule>, String) {
    let raw_tokens = split_query_tokens(input);
    let mut rules: Vec<FilterRule> = Vec::new();
    let mut leftover: Vec<String> = Vec::new();

    // Pre-collect dynamic map & agent dictionaries from StaticCatalog (plus built-in fallbacks).
    let maps = build_map_dictionary(catalog);
    let agents = build_agent_dictionary(catalog);

    let mut i = 0usize;
    let mut negated = false;
    let mut relation_hint: Option<RelationHint> = None;

    while i < raw_tokens.len() {
        let raw = raw_tokens[i].trim();
        if raw.is_empty() {
            i += 1;
            continue;
        }
        let clean = strip_edge_punctuation(raw);
        let low = clean.to_ascii_lowercase();
        if low.is_empty() {
            i += 1;
            continue;
        }

        // Legacy `key:value` syntax is intentionally removed from user input by default:
        // treat colon-prefixed tokens as plain quick_text instead of parsing them as operators.
        if raw.contains(':') && !raw.contains('#') {
            leftover.push(raw.to_string());
            negated = false;
            relation_hint = None;
            i += 1;
            continue;
        }

        // 1. Negation modifiers: "not", "no", "without", "except", "excluding"
        if matches!(
            low.as_str(),
            "not" | "no" | "without" | "except" | "excluding"
        ) {
            negated = true;
            i += 1;
            continue;
        }

        // 2. Multi-word date phrases: "last 7 days", "past 30 days", "last week", "last month",
        //    "last 24h", "today", "yesterday"
        if let Some((df, consumed)) = parse_date_phrase(&raw_tokens[i..]) {
            rules.push(FilterRule::Date(df));
            negated = false;
            relation_hint = None;
            i += consumed;
            continue;
        }

        // 3. Multi-word numeric comparisons:
        //    "20+ kills", "at least 20 kills", "over 1.5 kd", "under 10 kills", "kd above 1.5",
        //    "close games", "blowouts"
        if let Some((num_rule, consumed)) = parse_numeric_phrase(&raw_tokens[i..]) {
            rules.push(num_rule);
            negated = false;
            relation_hint = None;
            i += consumed;
            continue;
        }

        // 4. Multi-word queue names: "team deathmatch", "spike rush"
        if i + 1 < raw_tokens.len() {
            let next_low = strip_edge_punctuation(&raw_tokens[i + 1]).to_ascii_lowercase();
            let pair = format!("{low} {next_low}");
            if let Some((qid, label)) = canonical_queue_nl(&pair) {
                rules.push(FilterRule::Queue {
                    op: set_op(negated),
                    queue_ids: vec![qid.to_string()],
                    labels: vec![label.to_string()],
                });
                negated = false;
                relation_hint = None;
                i += 2;
                continue;
            }
            if matches!(pair.as_str(), "5 stack" | "five stack") {
                rules.push(FilterRule::Party {
                    op: set_op(negated),
                    buckets: vec![PartyBucket::FiveStack],
                });
                negated = false;
                relation_hint = None;
                i += 2;
                continue;
            }
            if matches!(
                pair.as_str(),
                "dodge list" | "flagged player" | "flagged players"
            ) {
                rules.push(FilterRule::Dodge(if negated {
                    DodgeFilter::NoneDodged
                } else {
                    DodgeFilter::AnyDodged
                }));
                negated = false;
                relation_hint = None;
                i += 2;
                continue;
            }
            if matches!(pair.as_str(), "flagged ally" | "dodged ally") {
                rules.push(FilterRule::Dodge(DodgeFilter::AllyDodged));
                negated = false;
                relation_hint = None;
                i += 2;
                continue;
            }
            if matches!(pair.as_str(), "flagged enemy" | "dodged enemy") {
                rules.push(FilterRule::Dodge(DodgeFilter::EnemyDodged));
                negated = false;
                relation_hint = None;
                i += 2;
                continue;
            }
            // Server phrases: "server frankfurt" or "frankfurt server"
            if low == "server" && !next_low.is_empty() && !is_keyword_token(&raw_tokens[i + 1]) {
                let server_name = strip_edge_punctuation(&raw_tokens[i + 1]).trim();
                if !server_name.is_empty() {
                    rules.push(FilterRule::Server {
                        op: set_op(negated),
                        servers: vec![server_name.to_string()],
                    });
                    negated = false;
                    relation_hint = None;
                    i += 2;
                    continue;
                }
            }
            if next_low == "server"
                && !is_keyword_token(raw)
                && !matches!(
                    low.as_str(),
                    "on" | "in" | "from" | "the" | "a" | "an" | "my" | "not" | "no" | "without"
                )
            {
                let server_name = clean.trim();
                if !server_name.is_empty() {
                    rules.push(FilterRule::Server {
                        op: set_op(negated),
                        servers: vec![server_name.to_string()],
                    });
                    negated = false;
                    relation_hint = None;
                    i += 2;
                    continue;
                }
            }
        }

        // 5. Relation hints before an agent or player name
        if matches!(low.as_str(), "against" | "vs" | "versus" | "enemy") {
            relation_hint = Some(RelationHint::Enemy);
            i += 1;
            continue;
        }
        if matches!(low.as_str(), "ally" | "teammate") {
            relation_hint = Some(RelationHint::Ally);
            i += 1;
            continue;
        }
        if low == "with" {
            // "with 20+ kills" / "with flagged" / "with duo" / "with Alice#EUW" / "with Sage"
            // Peek ahead: if next token starts a numeric/dodge/party/date phrase, treat "with" as filler.
            if i + 1 < raw_tokens.len()
                && (parse_numeric_phrase(&raw_tokens[i + 1..]).is_some()
                    || parse_date_phrase(&raw_tokens[i + 1..]).is_some()
                    || is_keyword_token(&raw_tokens[i + 1]))
            {
                i += 1;
                continue;
            }
            relation_hint = Some(RelationHint::With);
            i += 1;
            continue;
        }

        // 6. Grammatical filler words (consume cleanly so they don't pollute quick_text)
        if matches!(
            low.as_str(),
            "game"
                | "games"
                | "match"
                | "matches"
                | "on"
                | "in"
                | "as"
                | "playing"
                | "played"
                | "my"
                | "the"
                | "a"
                | "an"
                | "of"
                | "from"
                | "where"
                | "and"
                | "all"
                | "only"
                | "for"
                | "had"
                | "have"
                | "having"
        ) {
            i += 1;
            continue;
        }

        // 7. Single-word queue (with typo tolerance)
        if let Some((qid, label)) = canonical_queue_nl(&low) {
            rules.push(FilterRule::Queue {
                op: set_op(negated),
                queue_ids: vec![qid.to_string()],
                labels: vec![label.to_string()],
            });
            negated = false;
            relation_hint = None;
            i += 1;
            continue;
        }

        // 8. Outcome keywords (with typo tolerance)
        if let Some(outcome) = parse_outcome_word(&low) {
            rules.push(FilterRule::Outcome {
                op: set_op(negated),
                outcomes: vec![outcome],
            });
            negated = false;
            relation_hint = None;
            i += 1;
            continue;
        }

        // 9. Overtime
        if matches!(low.as_str(), "overtime" | "ot") || fuzzy_eq(&low, "overtime", 1) {
            rules.push(FilterRule::Overtime(!negated));
            negated = false;
            relation_hint = None;
            i += 1;
            continue;
        }

        // 10. Party buckets
        if let Some(bucket) = parse_party_word(&low) {
            rules.push(FilterRule::Party {
                op: set_op(negated),
                buckets: vec![bucket],
            });
            negated = false;
            relation_hint = None;
            i += 1;
            continue;
        }

        // 11. Dodge / flagged
        if matches!(low.as_str(), "flagged" | "dodged" | "dodge") {
            let df = if negated {
                DodgeFilter::NoneDodged
            } else if relation_hint == Some(RelationHint::Ally) {
                DodgeFilter::AllyDodged
            } else if relation_hint == Some(RelationHint::Enemy) {
                DodgeFilter::EnemyDodged
            } else {
                DodgeFilter::AnyDodged
            };
            rules.push(FilterRule::Dodge(df));
            negated = false;
            relation_hint = None;
            i += 1;
            continue;
        }

        // 12. Dynamic Map match (exact or typo-tolerant) — skip if token contains `#` (Riot ID)
        if !raw.contains('#')
            && let Some((map_id, label)) = match_dictionary(&low, &maps)
        {
            rules.push(FilterRule::Map {
                op: set_op(negated),
                map_ids: vec![map_id],
                labels: vec![label],
            });
            negated = false;
            relation_hint = None;
            i += 1;
            continue;
        }

        // 13. Dynamic Agent match (exact or typo-tolerant) — skip if token contains `#` (Riot ID)
        if !raw.contains('#')
            && let Some((agent_id, label)) = match_dictionary(&low, &agents)
        {
            let relation = match relation_hint {
                Some(RelationHint::Enemy) => AgentRelation::Enemy,
                Some(RelationHint::Ally) | Some(RelationHint::With) => AgentRelation::Ally,
                None => AgentRelation::Me,
            };
            rules.push(FilterRule::Agent {
                relation,
                op: set_op(negated),
                agent_ids: vec![agent_id],
                labels: vec![label],
            });
            negated = false;
            relation_hint = None;
            i += 1;
            continue;
        }

        // 14. Player name after "with" / "against" / "vs"
        if let Some(hint) = relation_hint.take() {
            let relation = match hint {
                RelationHint::Enemy => PlayerRelation::AgainstEnemy,
                RelationHint::Ally | RelationHint::With => PlayerRelation::WithAlly,
            };
            rules.push(FilterRule::Player {
                relation,
                query: clean.to_string(),
            });
            negated = false;
            i += 1;
            continue;
        }

        // 15. Unrecognized token -> plain quick_text search (e.g. player Riot ID or tag)
        leftover.push(raw.to_string());
        negated = false;
        i += 1;
    }

    (rules, leftover.join(" "))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelationHint {
    With,
    Ally,
    Enemy,
}

fn set_op(negated: bool) -> SetOp {
    if negated {
        SetOp::IsNoneOf
    } else {
        SetOp::IsAnyOf
    }
}

fn strip_edge_punctuation(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, ',' | '.' | ';' | '?' | '!' | '(' | ')'))
}

fn is_keyword_token(raw: &str) -> bool {
    let low = strip_edge_punctuation(raw).to_ascii_lowercase();
    matches!(
        low.as_str(),
        "flagged"
            | "dodged"
            | "dodge"
            | "solo"
            | "duo"
            | "trio"
            | "stacked"
            | "party"
            | "overtime"
            | "ot"
            | "ally"
            | "enemy"
            | "teammate"
    )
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

fn parse_date_phrase(tokens: &[String]) -> Option<(DateFilter, usize)> {
    let w0 = strip_edge_punctuation(&tokens[0]).to_ascii_lowercase();
    if w0 == "today" || w0 == "24h" {
        return Some((DateFilter::LastDays(1), 1));
    }
    if w0 == "yesterday" {
        return Some((DateFilter::LastDays(2), 1));
    }
    if matches!(w0.as_str(), "last" | "past" | "this") && tokens.len() >= 2 {
        let w1 = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        if w1 == "24h" || w1 == "day" {
            return Some((DateFilter::LastDays(1), 2));
        }
        if w1 == "week" {
            return Some((DateFilter::LastDays(7), 2));
        }
        if w1 == "month" {
            return Some((DateFilter::LastDays(30), 2));
        }
        if let Some(d) = w1.strip_suffix('d').and_then(|n| n.parse::<u32>().ok()) {
            return Some((DateFilter::LastDays(d.max(1)), 2));
        }
        if let Ok(n) = w1.parse::<u32>()
            && tokens.len() >= 3
        {
            let w2 = strip_edge_punctuation(&tokens[2]).to_ascii_lowercase();
            if matches!(w2.as_str(), "d" | "day" | "days") {
                return Some((DateFilter::LastDays(n.max(1)), 3));
            }
            if matches!(w2.as_str(), "w" | "week" | "weeks") {
                return Some((DateFilter::LastDays(n.saturating_mul(7).max(1)), 3));
            }
            if matches!(w2.as_str(), "h" | "hour" | "hours") {
                return Some((DateFilter::LastDays(n.div_ceil(24).max(1)), 3));
            }
        }
    }
    None
}

fn parse_metric_word(w: &str) -> Option<NumericMetric> {
    match w {
        "kill" | "kills" | "k" => Some(NumericMetric::Kills),
        "death" | "deaths" | "d" => Some(NumericMetric::Deaths),
        "assist" | "assists" | "a" => Some(NumericMetric::Assists),
        "kd" | "k/d" => Some(NumericMetric::Kd),
        "rr" => Some(NumericMetric::Rr),
        "diff" | "round" | "rounds" => Some(NumericMetric::ScoreDiff),
        _ => None,
    }
}

fn parse_number_plus(raw: &str) -> Option<(f64, bool)> {
    let s = strip_edge_punctuation(raw);
    if let Some(num) = s.strip_suffix('+')
        && let Ok(v) = num.parse::<f64>()
    {
        return Some((v, true));
    }
    if let Ok(v) = s.parse::<f64>() {
        return Some((v, false));
    }
    None
}

fn parse_numeric_phrase(tokens: &[String]) -> Option<(FilterRule, usize)> {
    let w0 = strip_edge_punctuation(&tokens[0]).to_ascii_lowercase();

    // Qualitative shortcuts: "close games" (diff <= 3), "blowouts" (diff >= 7)
    if w0 == "blowout" || w0 == "blowouts" {
        return Some((
            FilterRule::Numeric {
                metric: NumericMetric::ScoreDiff,
                op: CmpOp::Gte(7.0),
            },
            1,
        ));
    }
    if w0 == "close" && tokens.len() >= 2 {
        let w1 = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        if matches!(w1.as_str(), "game" | "games" | "match" | "matches") {
            return Some((
                FilterRule::Numeric {
                    metric: NumericMetric::ScoreDiff,
                    op: CmpOp::Lte(3.0),
                },
                2,
            ));
        }
    }

    // Pattern A: "20+ kills", "1.5+ kd", "20 kills"
    if tokens.len() >= 2
        && let Some((val, is_plus)) = parse_number_plus(&tokens[0])
    {
        let w1 = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        if let Some(metric) = parse_metric_word(&w1)
            && (is_plus
                || matches!(
                    metric,
                    NumericMetric::Kills
                        | NumericMetric::Deaths
                        | NumericMetric::Assists
                        | NumericMetric::Kd
                        | NumericMetric::Rr
                ))
        {
            return Some((
                FilterRule::Numeric {
                    metric,
                    op: CmpOp::Gte(val),
                },
                2,
            ));
        }
    }

    // Pattern B: "over 20 kills", "above 1.5 kd", "under 10 kills", "below 1.0 kd"
    if tokens.len() >= 3
        && matches!(w0.as_str(), "over" | "above" | "under" | "below")
        && let Some((val, _)) = parse_number_plus(&tokens[1])
    {
        let w2 = strip_edge_punctuation(&tokens[2]).to_ascii_lowercase();
        if let Some(metric) = parse_metric_word(&w2) {
            let op = if matches!(w0.as_str(), "over" | "above") {
                CmpOp::Gte(val)
            } else {
                CmpOp::Lte(val)
            };
            return Some((FilterRule::Numeric { metric, op }, 3));
        }
    }

    // Pattern C: "at least 20 kills", "more than 20 kills", "at most 10 kills", "less than 1.0 kd"
    if tokens.len() >= 4 {
        let w1 = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        let pair = format!("{w0} {w1}");
        if matches!(
            pair.as_str(),
            "at least" | "more than" | "at most" | "less than"
        ) && let Some((val, _)) = parse_number_plus(&tokens[2])
        {
            let w3 = strip_edge_punctuation(&tokens[3]).to_ascii_lowercase();
            if let Some(metric) = parse_metric_word(&w3) {
                let op = if matches!(pair.as_str(), "at least" | "more than") {
                    CmpOp::Gte(val)
                } else {
                    CmpOp::Lte(val)
                };
                return Some((FilterRule::Numeric { metric, op }, 4));
            }
        }
    }

    // Pattern D: "kd over 1.5", "kills above 20", "kd under 1.0"
    if tokens.len() >= 3
        && let Some(metric) = parse_metric_word(&w0)
    {
        let w1 = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        if matches!(w1.as_str(), "over" | "above" | "under" | "below")
            && let Some((val, _)) = parse_number_plus(&tokens[2])
        {
            let op = if matches!(w1.as_str(), "over" | "above") {
                CmpOp::Gte(val)
            } else {
                CmpOp::Lte(val)
            };
            return Some((FilterRule::Numeric { metric, op }, 3));
        }
    }

    None
}

fn parse_outcome_word(w: &str) -> Option<MatchOutcome> {
    match w {
        "win" | "wins" | "won" | "victory" | "victories" => Some(MatchOutcome::Win),
        "loss" | "losses" | "lost" | "defeat" | "defeats" => Some(MatchOutcome::Loss),
        "draw" | "draws" | "tie" | "tied" => Some(MatchOutcome::Draw),
        "remake" | "remakes" => Some(MatchOutcome::Remake),
        _ => {
            if fuzzy_eq(w, "wins", 1) || fuzzy_eq(w, "victory", 1) {
                Some(MatchOutcome::Win)
            } else if fuzzy_eq(w, "losses", 1) || fuzzy_eq(w, "defeat", 1) {
                Some(MatchOutcome::Loss)
            } else if fuzzy_eq(w, "remake", 1) {
                Some(MatchOutcome::Remake)
            } else {
                None
            }
        }
    }
}

fn parse_party_word(w: &str) -> Option<PartyBucket> {
    match w {
        "solo" => Some(PartyBucket::Solo),
        "duo" => Some(PartyBucket::Duo),
        "trio" => Some(PartyBucket::Trio),
        "5-stack" | "5stack" | "fivestack" => Some(PartyBucket::FiveStack),
        "stacked" | "stack" | "party" => Some(PartyBucket::AnyStack),
        _ => None,
    }
}

fn canonical_queue_nl(input: &str) -> Option<(&'static str, &'static str)> {
    if let Some(exact) = canonical_queue(input) {
        return Some(exact);
    }
    if input == "team deathmatch" {
        return Some(("hurm", "Team Deathmatch"));
    }
    if input == "spike rush" {
        return Some(("spikerush", "Spike Rush"));
    }
    // Typo-tolerant queue lookup for longer queue names
    for (kw, qid, label) in [
        ("ranked", "competitive", "Competitive"),
        ("competitive", "competitive", "Competitive"),
        ("unrated", "unrated", "Unrated"),
        ("swiftplay", "swiftplay", "Swiftplay"),
        ("deathmatch", "deathmatch", "Deathmatch"),
        ("premier", "premier", "Premier"),
    ] {
        let max_dist = if kw.len() >= 8 { 2 } else { 1 };
        if fuzzy_eq(input, kw, max_dist) {
            return Some((qid, label));
        }
    }
    None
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

/// Damerau-Levenshtein edit distance (supports adjacent character transpositions like `Hvaen` -> `Haven`).
pub fn damerau_levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let m = a.len();
    let n = b.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let cols = n + 1;
    let mut dp = vec![0usize; (m + 1) * cols];
    for i in 0..=m {
        dp[i * cols] = i;
    }
    for (j, cell) in dp[..cols].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=m {
        for j in 1..=n {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (dp[(i - 1) * cols + j] + 1)
                .min(dp[i * cols + (j - 1)] + 1)
                .min(dp[(i - 1) * cols + (j - 1)] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(dp[(i - 2) * cols + (j - 2)] + 1);
            }
            dp[i * cols + j] = best;
        }
    }
    dp[m * cols + n]
}

fn fuzzy_eq(input: &str, target: &str, max_dist: usize) -> bool {
    if input.len() < 4 || target.len() < 4 {
        return input == target;
    }
    if input.len().abs_diff(target.len()) > max_dist {
        return false;
    }
    damerau_levenshtein(input, target) <= max_dist
}

/// Build dynamic map lookup table `(id, display_name)` from `StaticCatalog`, with built-in
/// fallbacks when the catalog has not been hydrated yet.
fn build_map_dictionary(catalog: &StaticCatalog) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = catalog
        .maps_by_url
        .iter()
        .filter(|(_, a)| !a.display_name.is_empty())
        .map(|(url, a)| (url.to_ascii_lowercase(), a.display_name.clone()))
        .collect();
    if out.is_empty() {
        for (id, name) in [
            ("/game/maps/ascent/ascent", "Ascent"),
            ("/game/maps/duality/duality", "Bind"),
            ("/game/maps/foxtrot/foxtrot", "Breeze"),
            ("/game/maps/canyon/canyon", "Fracture"),
            ("/game/maps/triad/triad", "Haven"),
            ("/game/maps/port/port", "Icebox"),
            ("/game/maps/jam/jam", "Lotus"),
            ("/game/maps/pitt/pitt", "Pearl"),
            ("/game/maps/bonsai/bonsai", "Split"),
            ("/game/maps/juliett/juliett", "Sunset"),
            ("/game/maps/infinity/infinity", "Abyss"),
            ("/game/maps/rook/rook", "Corrode"),
        ] {
            out.push((id.to_string(), name.to_string()));
        }
    }
    out
}

/// Build dynamic agent lookup table `(uuid, display_name)` from `StaticCatalog`, with built-in
/// fallbacks when the catalog has not been hydrated yet.
fn build_agent_dictionary(catalog: &StaticCatalog) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = catalog
        .agents
        .iter()
        .filter(|(_, a)| !a.display_name.is_empty())
        .map(|(uuid, a)| (uuid.to_ascii_lowercase(), a.display_name.clone()))
        .collect();
    if out.is_empty() {
        for (id, name) in [
            ("add6443a-41bd-e414-f6ad-e58d267f4e95", "Jett"),
            ("a3bfb853-43b2-7238-a4f1-ad90e9e46bcc", "Reyna"),
            ("8e253930-4c05-31dd-1b6c-968525494517", "Omen"),
            ("569fdd95-4d10-43ab-ca70-79becc718b46", "Sage"),
            ("320b2a48-4d9b-a075-30f1-1f93a9b638fa", "Sova"),
            ("117ed9e3-49f3-6512-3ccf-0cada7e3823b", "Cypher"),
            ("f94c3b30-42be-e959-889c-5aa313dba261", "Raze"),
            ("22697a3d-45bf-8dd7-4fec-84a9e28c69d7", "Chamber"),
            ("707eab51-4836-f488-046a-cda6bf494859", "Viper"),
            ("6f2a04ca-43e0-be17-7f36-b3908627744d", "Skye"),
            ("9f0d8ba9-4140-b941-57d3-a7ad57c6b417", "Brimstone"),
            ("eb93336a-449b-9c1b-0a54-a891f7921d69", "Phoenix"),
            ("5f8d3a7f-467b-97f3-062c-13acf203c006", "Breach"),
            ("1e58de9c-4950-5125-93e9-a0aee9f98746", "Killjoy"),
            ("7f94d92c-4234-0a36-9646-3a87eb8b5c89", "Yoru"),
            ("41fb69c1-4189-7b37-f117-bcaf1e96f1bf", "Astra"),
            ("601dbbe7-43ce-be57-2a40-4abd24953621", "KAY/O"),
            ("bb2a4828-46eb-8cd1-e765-15848195d751", "Neon"),
            ("dade69b4-4f5a-8528-247b-219e5a1facd6", "Fade"),
            ("95b78ed7-4637-86d9-7e41-71ba8c293152", "Harbor"),
            ("e370fa57-4757-3604-3648-499e1f642d3f", "Gekko"),
            ("cc8b64c8-4b25-4ff9-6e7f-37b4da43d235", "Deadlock"),
            ("0e38b510-41a8-5780-5e8f-568b2a4f2d6c", "Iso"),
            ("1dbf2edd-4729-0984-3115-daa5eed44993", "Clove"),
            ("efba5359-4016-a1e5-7626-b1ae76895940", "Vyse"),
            ("b444168c-4e35-8076-db47-ef9bf368f384", "Tejo"),
            ("df1cb487-4902-002e-5c17-d28e83e78588", "Waylay"),
        ] {
            out.push((id.to_string(), name.to_string()));
        }
    }
    out
}

fn match_dictionary(token_low: &str, entries: &[(String, String)]) -> Option<(String, String)> {
    // Pass 1: exact normalized match (also handles "kayo" -> "KAY/O")
    let norm_in: String = token_low
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if norm_in.len() < 3 {
        return None;
    }
    for (id, label) in entries {
        let norm_label: String = label
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if norm_in == norm_label {
            return Some((id.clone(), label.clone()));
        }
    }
    // Pass 2: typo-tolerant Damerau-Levenshtein match (min 4 chars)
    if norm_in.len() < 4 {
        return None;
    }
    let mut best: Option<(usize, &str, &str)> = None;
    for (id, label) in entries {
        let norm_label: String = label
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if norm_label.len() < 4 {
            continue;
        }
        let max_dist = if norm_label.len() >= 6 { 2 } else { 1 };
        if norm_in.len().abs_diff(norm_label.len()) > max_dist {
            continue;
        }
        let d = damerau_levenshtein(&norm_in, &norm_label);
        if d <= max_dist && best.is_none_or(|(bd, _, _)| d < bd) {
            best = Some((d, id.as_str(), label.as_str()));
        }
    }
    best.map(|(_, id, label)| (id.to_string(), label.to_string()))
}

/// An autocomplete or history-derived search suggestion shown below the Match History search bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSuggestion {
    pub label: String,
    pub query: String,
    pub category: &'static str,
}

/// Generate English-only autocomplete & personalized suggestions from the user's own Match History
/// and dynamic `StaticCatalog` (maps & agents), strictly respecting `streamer_mode`.
pub fn suggest_history_queries(
    input: &str,
    matches: &[RecordedMatch],
    catalog: &StaticCatalog,
    streamer_mode: bool,
) -> Vec<SearchSuggestion> {
    let trimmed = input.trim();
    let maps = build_map_dictionary(catalog);
    let agents = build_agent_dictionary(catalog);
    let mut out = Vec::new();

    if trimmed.is_empty() {
        // Personalized suggestions derived from the user's own recorded match history.
        let mut map_counts: std::collections::HashMap<&str, usize> = Default::default();
        let mut agent_counts: std::collections::HashMap<&str, usize> = Default::default();
        let mut ally_counts: std::collections::HashMap<&str, usize> = Default::default();

        for m in matches {
            if let Some((_, name)) = maps
                .iter()
                .find(|(id, _)| id.eq_ignore_ascii_case(&m.map_id))
            {
                *map_counts.entry(name.as_str()).or_insert(0) += 1;
            }
            if let Some((_, name)) = agents
                .iter()
                .find(|(id, _)| id.eq_ignore_ascii_case(&m.self_agent_id))
            {
                *agent_counts.entry(name.as_str()).or_insert(0) += 1;
            }
            for p in &m.players {
                if p.is_self || !team_is_ally(p.team, m.self_team, m.is_ffa) {
                    continue;
                }
                if streamer_mode && p.incognito.unwrap_or(true) {
                    continue;
                }
                if let Some(rid) = p.riot_id.as_deref().filter(|s| !s.is_empty()) {
                    *ally_counts.entry(rid).or_insert(0) += 1;
                }
            }
        }

        if let Some((top_map, _)) = map_counts.into_iter().max_by_key(|(_, c)| *c) {
            out.push(SearchSuggestion {
                label: format!("ranked wins on {top_map}"),
                query: format!("ranked wins on {top_map}"),
                category: "From your history",
            });
        }
        if let Some((top_agent, _)) = agent_counts.into_iter().max_by_key(|(_, c)| *c) {
            out.push(SearchSuggestion {
                label: format!("{top_agent} games with 20+ kills"),
                query: format!("{top_agent} games with 20+ kills"),
                category: "From your history",
            });
        }
        if let Some((top_ally, _)) = ally_counts
            .into_iter()
            .filter(|(_, c)| *c >= 2)
            .max_by_key(|(_, c)| *c)
        {
            out.push(SearchSuggestion {
                label: format!("with {top_ally}"),
                query: format!("with {top_ally}"),
                category: "Frequent teammate",
            });
        }

        // Fill remaining slots up to 5 with curated English examples.
        for example in [
            "ranked wins on Haven",
            "Jett games with 20+ kills",
            "overtime matches",
            "last 7 days",
            "duo wins",
        ] {
            if out.len() >= 5 {
                break;
            }
            if !out.iter().any(|s| s.query.eq_ignore_ascii_case(example)) {
                out.push(SearchSuggestion {
                    label: example.to_string(),
                    query: example.to_string(),
                    category: "Example",
                });
            }
        }
        return out;
    }

    // Live prefix / typo-tolerant autocomplete for the trailing word.
    let (prefix, last_word) = match trimmed.rfind(char::is_whitespace) {
        Some(idx) => (&trimmed[..=idx], trimmed[idx + 1..].trim()),
        None => ("", trimmed),
    };
    let last_low = last_word.to_ascii_lowercase();
    if last_low.is_empty() {
        return out;
    }

    let push_completion = |out: &mut Vec<SearchSuggestion>, word: &str, cat: &'static str| {
        let candidate = format!("{prefix}{word}");
        if !out.iter().any(|s| s.query.eq_ignore_ascii_case(&candidate)) && out.len() < 6 {
            out.push(SearchSuggestion {
                label: candidate.clone(),
                query: candidate,
                category: cat,
            });
        }
    };

    for (_, name) in &maps {
        let n_low = name.to_ascii_lowercase();
        if n_low.starts_with(&last_low) || (last_low.len() >= 4 && fuzzy_eq(&last_low, &n_low, 1)) {
            push_completion(&mut out, name, "Map");
        }
    }
    for (_, name) in &agents {
        let n_low = name.to_ascii_lowercase();
        if n_low.starts_with(&last_low) || (last_low.len() >= 4 && fuzzy_eq(&last_low, &n_low, 1)) {
            push_completion(&mut out, name, "Agent");
        }
    }
    for kw in [
        "ranked",
        "unrated",
        "swiftplay",
        "deathmatch",
        "wins",
        "losses",
        "overtime",
        "remake",
        "solo",
        "duo",
        "trio",
        "5-stack",
        "flagged",
        "20+ kills",
        "1.5+ kd",
        "10+ assists",
        "under 10 deaths",
        "20+ rr",
        "highest kills",
        "best kd",
        "highest rr",
        "oldest first",
        "last 7 days",
        "last 30 days",
    ] {
        if kw.starts_with(&last_low) {
            push_completion(&mut out, kw, "Filter");
        }
    }

    out
}

pub struct CompiledSql {
    pub where_sql: String,
    pub params: Vec<Value>,
}

/// Compile a `HistorySort` into a deterministic SQLite `ORDER BY` expression (applied before
/// `LIMIT`/`OFFSET`) with `NULL` values sorted last and stable tie-breaking matching
/// [`sort_recorded_matches`].
pub fn compile_history_order_by(sort: HistorySort) -> &'static str {
    match sort {
        HistorySort::Newest => "m.started_at DESC, m.match_id ASC, m.self_puuid ASC",
        HistorySort::Oldest => "m.started_at ASC, m.match_id ASC, m.self_puuid ASC",
        HistorySort::Kills => {
            "m.self_kills IS NULL ASC, m.self_kills DESC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
        HistorySort::Kd => {
            "(m.self_kills IS NULL OR m.self_deaths IS NULL) ASC, (CAST(m.self_kills AS REAL) / MAX(1, m.self_deaths)) DESC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
        HistorySort::Rr => {
            "m.self_rr_delta IS NULL ASC, m.self_rr_delta DESC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
    }
}

/// Sort recorded matches in memory using the exact same ordering, `None`-last semantics, and
/// stable tie-breakers as [`compile_history_order_by`].
pub fn sort_recorded_matches(matches: &mut [&RecordedMatch], sort: HistorySort) {
    matches.sort_by(|a, b| compare_recorded_matches(a, b, sort));
}

fn compare_recorded_matches(a: &RecordedMatch, b: &RecordedMatch, sort: HistorySort) -> Ordering {
    let tie = || {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.match_id.cmp(&b.match_id))
            .then_with(|| {
                a.self_puuid
                    .to_ascii_lowercase()
                    .cmp(&b.self_puuid.to_ascii_lowercase())
            })
    };
    match sort {
        HistorySort::Newest => tie(),
        HistorySort::Oldest => a
            .started_at
            .cmp(&b.started_at)
            .then_with(|| a.match_id.cmp(&b.match_id))
            .then_with(|| {
                a.self_puuid
                    .to_ascii_lowercase()
                    .cmp(&b.self_puuid.to_ascii_lowercase())
            }),
        HistorySort::Kills => a
            .self_kills
            .is_none()
            .cmp(&b.self_kills.is_none())
            .then_with(|| b.self_kills.cmp(&a.self_kills))
            .then_with(tie),
        HistorySort::Kd => {
            let kd = |m: &RecordedMatch| match (m.self_kills, m.self_deaths) {
                (Some(k), Some(d)) => Some(k as f64 / d.max(1) as f64),
                _ => None,
            };
            let ka = kd(a);
            let kb = kd(b);
            ka.is_none()
                .cmp(&kb.is_none())
                .then_with(|| match (ka, kb) {
                    (Some(va), Some(vb)) => vb.total_cmp(&va),
                    _ => Ordering::Equal,
                })
                .then_with(tie)
        }
        HistorySort::Rr => a
            .self_rr_delta
            .is_none()
            .cmp(&b.self_rr_delta.is_none())
            .then_with(|| b.self_rr_delta.cmp(&a.self_rr_delta))
            .then_with(tie),
    }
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
                let lowered: Vec<String> =
                    queue_ids.iter().map(|s| s.to_ascii_lowercase()).collect();
                let list = b.bind_in(&lowered);
                match op {
                    // Resolve mixed-case legacy keys once so the outer query can seek the queue index.
                    SetOp::IsAnyOf => b.push(format!("m.queue_id IN (SELECT DISTINCT queue_id FROM recorded_matches WHERE lower(queue_id) IN {list})")),
                    SetOp::IsNoneOf => b.push(format!("lower(m.queue_id) NOT IN {list}")),
                }
            }
            FilterRule::Server { op, servers } => {
                let lowered: Vec<String> = servers
                    .iter()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !lowered.is_empty() {
                    let list = b.bind_in(&lowered);
                    match op {
                        SetOp::IsAnyOf => b.push(format!("lower(trim(m.server_label)) IN {list}")),
                        SetOp::IsNoneOf => b.push(format!(
                            "(trim(m.server_label) != '' AND lower(trim(m.server_label)) NOT IN {list})"
                        )),
                    }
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
                    SetOp::IsNoneOf => {
                        b.push(format!("(m.finalized = 1 AND m.outcome NOT IN {list})"))
                    }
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
                let lowered: Vec<String> =
                    agent_ids.iter().map(|s| s.to_ascii_lowercase()).collect();
                let list = b.bind_in(&lowered);
                if *relation == AgentRelation::Me {
                    match op {
                        SetOp::IsAnyOf => b.push(format!("lower(m.self_agent_id) IN {list}")),
                        SetOp::IsNoneOf => b.push(format!("lower(m.self_agent_id) NOT IN {list}")),
                    }
                } else {
                    let rel_cond = match relation {
                        AgentRelation::Ally => "AND rmp.is_ally = 1 AND rmp.is_self = 0",
                        AgentRelation::Enemy => {
                            "AND rmp.is_ally = 0 AND rmp.is_self = 0 AND m.is_ffa = 0"
                        }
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
                    PlayerRelation::WithAlly => {
                        "AND rmp.is_ally = 1 AND rmp.is_self = 0 AND m.is_ffa = 0"
                    }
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
                       AND (rmp.riot_id LIKE {pat} ESCAPE '\\' \
                            OR rmp.player_puuid LIKE {pat} ESCAPE '\\' \
                            OR rmp.player_puuid IN (
                                SELECT lower(puuid) FROM players WHERE game_name || '#' || tag_line LIKE {pat} ESCAPE '\\'
                                UNION ALL
                                SELECT lower(puuid) FROM riot_id_history WHERE game_name || '#' || tag_line LIKE {pat} ESCAPE '\\')))"
                ));
            }
            FilterRule::Dodge(df) => {
                let (op, rel) = match df {
                    DodgeFilter::AnyDodged => ("IN", ""),
                    DodgeFilter::AllyDodged => ("IN", "AND rmp.is_ally = 1"),
                    DodgeFilter::EnemyDodged => ("IN", "AND rmp.is_ally = 0"),
                    DodgeFilter::NoneDodged => ("NOT IN", ""),
                };
                if !rel.is_empty() {
                    b.push("m.is_ffa = 0");
                }
                // Walk the small Dodge List once, using idx_rmp_player_match for each ID.
                b.push(format!(
                    "(m.match_id,m.self_puuid) {op} (SELECT rmp.match_id,rmp.self_puuid
                     FROM dodge_list dl CROSS JOIN recorded_match_players rmp
                     WHERE rmp.player_puuid = lower(dl.puuid)
                       AND rmp.role = 'Player' AND rmp.is_self = 0 {rel})"
                ));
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
                    SetOp::IsAnyOf => {
                        b.push(format!("(m.self_party_size IS NOT NULL AND ({joined}))"))
                    }
                    SetOp::IsNoneOf => b.push(format!(
                        "(m.self_party_size IS NOT NULL AND NOT ({joined}))"
                    )),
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
                    NumericMetric::Deaths => b.push(format!(
                        "(m.self_deaths IS NOT NULL AND m.self_deaths {cmp} {p})"
                    )),
                    NumericMetric::Assists => b.push(format!(
                        "(m.self_assists IS NOT NULL AND m.self_assists {cmp} {p})"
                    )),
                    NumericMetric::ScoreDiff => b.push(format!(
                        "(m.is_ffa = 0 AND m.ally_rounds IS NOT NULL AND m.enemy_rounds IS NOT NULL \
                          AND ABS(m.ally_rounds - m.enemy_rounds) {cmp} {p})"
                    )),
                    NumericMetric::Rr => b.push(format!(
                        "(m.self_rr_delta IS NOT NULL AND m.self_rr_delta {cmp} {p})"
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
            FilterRule::DecidedTeamOnly => {
                b.push("(m.finalized = 1 AND m.is_ffa = 0 AND m.outcome IN ('Win', 'Loss') AND m.self_team IN ('Blue', 'Red') AND NOT EXISTS (SELECT 1 FROM recorded_match_players rs WHERE rs.match_id = m.match_id AND rs.self_puuid = m.self_puuid AND rs.is_self = 1 AND rs.role != 'Player'))");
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
              OR lower(m.server_label) LIKE {pat} ESCAPE '\\' \
              OR (m.match_id,m.self_puuid) IN (SELECT rmp.match_id,rmp.self_puuid FROM recorded_match_players rmp
                         WHERE rmp.role = 'Player' {privacy_cond}
                           AND (rmp.riot_id LIKE {pat} ESCAPE '\\'
                                OR lower(rmp.player_puuid) LIKE {pat} ESCAPE '\\'
                                OR rmp.player_puuid IN (
                                    SELECT h.puuid FROM riot_id_history h
                                    WHERE lower(h.game_name || '#' || h.tag_line) LIKE {pat} ESCAPE '\\'
                                       OR lower(h.game_name) LIKE {pat} ESCAPE '\\'
                                ))))"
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
    filter_matches_in_memory_at(
        matches,
        query,
        catalog,
        streamer_mode,
        Utc::now().timestamp(),
    )
}

/// Deterministic timestamp variant of [`filter_matches_in_memory`] with exact SQL parity
/// (aggregate stats across all matching rows, sorted by `query.sort` before `offset`/`limit`).
pub fn filter_matches_in_memory_at<'a>(
    matches: &'a [RecordedMatch],
    query: &MatchFilterQuery,
    catalog: &StaticCatalog,
    streamer_mode: bool,
    now_ts: i64,
) -> (HistoryAggregateStats, Vec<&'a RecordedMatch>) {
    let mut out = Vec::new();
    let mut stats = HistoryAggregateStats::default();

    for rec in matches {
        if !matches_in_memory(rec, query, catalog, streamer_mode, now_ts) {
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

    sort_recorded_matches(&mut out, query.sort);
    let start = query.offset.min(out.len());
    let end = start.saturating_add(query.limit.max(1)).min(out.len());
    let page = out[start..end].to_vec();

    (stats, page)
}

/// In-memory equivalent of `Storage::query_history_insights` for headless fixture scenes.
pub fn compute_insights_in_memory(
    matches: &[RecordedMatch],
    query: &MatchFilterQuery,
    catalog: &StaticCatalog,
    streamer_mode: bool,
) -> crate::models::HistoryInsights {
    use crate::models::{
        AgentInsight, HistoryInsights, MapInsight, ParticipantRole, TeammateInsight,
    };
    use std::collections::HashMap;

    let mut unpaged = query.clone();
    unpaged.offset = 0;
    unpaged.limit = usize::MAX;
    let (_, filtered) = filter_matches_in_memory(matches, &unpaged, catalog, streamer_mode);
    let eligible: Vec<&RecordedMatch> = filtered
        .into_iter()
        .filter(|m| {
            let self_non_player = m
                .players
                .iter()
                .any(|p| p.is_self && p.role != ParticipantRole::Player);
            m.finalized
                && !m.is_ffa
                && matches!(m.outcome, MatchOutcome::Win | MatchOutcome::Loss)
                && matches!(m.self_team, TeamSide::Blue | TeamSide::Red)
                && !self_non_player
        })
        .collect();

    if eligible.is_empty() {
        return HistoryInsights::default();
    }

    #[derive(Default)]
    struct MapAcc {
        games: usize,
        wins: usize,
        losses: usize,
        kd_sum: f64,
        kd_cnt: usize,
    }
    #[derive(Default)]
    struct AgentAcc {
        games: usize,
        wins: usize,
        losses: usize,
        kills_sum: f64,
        kills_cnt: usize,
        deaths_sum: f64,
        deaths_cnt: usize,
        assists_sum: f64,
        assists_cnt: usize,
        kd_sum: f64,
        kd_cnt: usize,
    }
    let mut map_acc: HashMap<String, MapAcc> = HashMap::new();
    let mut agent_acc: HashMap<String, AgentAcc> = HashMap::new();
    struct MateAcc {
        latest_ts: i64,
        name: String,
        any_masked: bool,
        games: usize,
        wins: usize,
        losses: usize,
        duo_games: usize,
        party_games: usize,
        kd_sum: f64,
        kd_cnt: usize,
    }
    let mut mate_acc: HashMap<String, MateAcc> = HashMap::new();

    for m in &eligible {
        let is_win = m.outcome == MatchOutcome::Win;
        let kd = match (m.self_kills, m.self_deaths) {
            (Some(k), Some(d)) => Some(k as f64 / d.max(1) as f64),
            _ => None,
        };
        if !m.map_id.is_empty() {
            let e = map_acc.entry(m.map_id.clone()).or_default();
            e.games += 1;
            if is_win {
                e.wins += 1;
            } else {
                e.losses += 1;
            }
            if let Some(v) = kd {
                e.kd_sum += v;
                e.kd_cnt += 1;
            }
        }
        if !m.self_agent_id.is_empty() {
            let e = agent_acc.entry(m.self_agent_id.clone()).or_default();
            e.games += 1;
            if is_win {
                e.wins += 1;
            } else {
                e.losses += 1;
            }
            if let Some(k) = m.self_kills {
                e.kills_sum += k as f64;
                e.kills_cnt += 1;
            }
            if let Some(d) = m.self_deaths {
                e.deaths_sum += d as f64;
                e.deaths_cnt += 1;
            }
            if let Some(a) = m.self_assists {
                e.assists_sum += a as f64;
                e.assists_cnt += 1;
            }
            if let Some(v) = kd {
                e.kd_sum += v;
                e.kd_cnt += 1;
            }
        }
        let self_pid = m
            .players
            .iter()
            .find(|p| p.is_self)
            .and_then(|p| p.party_id.as_deref());
        let self_party_sz = self_pid.map(|pid| {
            m.players
                .iter()
                .filter(|p| p.role == ParticipantRole::Player && p.party_id.as_deref() == Some(pid))
                .count()
        });
        for p in &m.players {
            if p.is_self
                || p.role != ParticipantRole::Player
                || p.team != m.self_team
                || p.puuid.is_empty()
            {
                continue;
            }
            let key = p.puuid.to_ascii_lowercase();
            let riot_id = p.riot_id.as_deref().unwrap_or("").trim();
            let masked = riot_id.is_empty() || p.incognito != Some(false);
            let e = mate_acc.entry(key).or_insert_with(|| MateAcc {
                latest_ts: i64::MIN,
                name: String::new(),
                any_masked: false,
                games: 0,
                wins: 0,
                losses: 0,
                duo_games: 0,
                party_games: 0,
                kd_sum: 0.0,
                kd_cnt: 0,
            });
            if masked {
                e.any_masked = true;
            }
            if !riot_id.is_empty() && m.started_at >= e.latest_ts {
                e.latest_ts = m.started_at;
                e.name = riot_id.to_string();
            }
            e.games += 1;
            if is_win {
                e.wins += 1;
            } else {
                e.losses += 1;
            }
            if let Some(v) = kd {
                e.kd_sum += v;
                e.kd_cnt += 1;
            }
            if let (Some(spid), Some(apid)) = (self_pid, p.party_id.as_deref())
                && !spid.is_empty()
                && spid == apid
            {
                if self_party_sz == Some(2) {
                    e.duo_games += 1;
                } else if self_party_sz.is_some_and(|sz| sz > 2) {
                    e.party_games += 1;
                }
            }
        }
    }

    let mut maps: Vec<MapInsight> = map_acc
        .into_iter()
        .map(|(map_id, acc)| MapInsight {
            map_id,
            games: acc.games,
            wins: acc.wins,
            losses: acc.losses,
            avg_kd: (acc.kd_cnt > 0).then_some(acc.kd_sum / acc.kd_cnt as f64),
        })
        .collect();
    maps.sort_by(|a, b| {
        (b.games >= 3)
            .cmp(&(a.games >= 3))
            .then_with(|| {
                (b.wins as f64 / b.games.max(1) as f64)
                    .total_cmp(&(a.wins as f64 / a.games.max(1) as f64))
            })
            .then_with(|| b.games.cmp(&a.games))
            .then_with(|| a.map_id.cmp(&b.map_id))
    });

    let mut agents: Vec<AgentInsight> = agent_acc
        .into_iter()
        .map(|(agent_id, acc)| AgentInsight {
            agent_id,
            games: acc.games,
            wins: acc.wins,
            losses: acc.losses,
            avg_kills: (acc.kills_cnt > 0).then_some(acc.kills_sum / acc.kills_cnt as f64),
            avg_deaths: (acc.deaths_cnt > 0).then_some(acc.deaths_sum / acc.deaths_cnt as f64),
            avg_assists: (acc.assists_cnt > 0).then_some(acc.assists_sum / acc.assists_cnt as f64),
            avg_kd: (acc.kd_cnt > 0).then_some(acc.kd_sum / acc.kd_cnt as f64),
        })
        .collect();
    agents.sort_by(|a, b| {
        (b.games >= 3)
            .cmp(&(a.games >= 3))
            .then_with(|| b.games.cmp(&a.games))
            .then_with(|| {
                (b.wins as f64 / b.games.max(1) as f64)
                    .total_cmp(&(a.wins as f64 / a.games.max(1) as f64))
            })
            .then_with(|| a.agent_id.cmp(&b.agent_id))
    });

    let mut teammates: Vec<TeammateInsight> = mate_acc
        .into_iter()
        .filter_map(|(puuid, acc)| {
            if acc.name.is_empty() || (streamer_mode && acc.any_masked) {
                return None;
            }
            Some(TeammateInsight {
                puuid,
                display_name: acc.name,
                games: acc.games,
                wins: acc.wins,
                losses: acc.losses,
                duo_games: acc.duo_games,
                party_games: acc.party_games,
                avg_kd: (acc.kd_cnt > 0).then_some(acc.kd_sum / acc.kd_cnt as f64),
            })
        })
        .collect();
    teammates.sort_by(|a, b| {
        (b.games >= 3)
            .cmp(&(a.games >= 3))
            .then_with(|| b.games.cmp(&a.games))
            .then_with(|| {
                (b.wins as f64 / b.games.max(1) as f64)
                    .total_cmp(&(a.wins as f64 / a.games.max(1) as f64))
            })
            .then_with(|| a.display_name.cmp(&b.display_name))
            .then_with(|| a.puuid.cmp(&b.puuid))
    });

    HistoryInsights {
        decided_games: eligible.len(),
        maps,
        agents,
        teammates,
    }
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
                if map_ids.is_empty() {
                    true
                } else {
                    let m = rec.map_id.to_ascii_lowercase();
                    let hit = map_ids.iter().any(|id| m == id.to_ascii_lowercase());
                    if *op == SetOp::IsAnyOf { hit } else { !hit }
                }
            }
            FilterRule::Queue { op, queue_ids, .. } => {
                if queue_ids.is_empty() {
                    true
                } else {
                    let q = rec.queue_id.to_ascii_lowercase();
                    let hit = queue_ids.iter().any(|id| q == id.to_ascii_lowercase());
                    if *op == SetOp::IsAnyOf { hit } else { !hit }
                }
            }
            FilterRule::Server { op, servers } => {
                let cleaned: Vec<String> = servers
                    .iter()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                if cleaned.is_empty() {
                    true
                } else {
                    let srv = rec.server_label.trim().to_ascii_lowercase();
                    if srv.is_empty() {
                        false
                    } else {
                        let hit = cleaned.iter().any(|s| s == &srv);
                        if *op == SetOp::IsAnyOf { hit } else { !hit }
                    }
                }
            }
            FilterRule::Outcome { op, outcomes } => {
                if outcomes.is_empty() {
                    true
                } else {
                    let hit = rec.finalized && outcomes.contains(&rec.outcome);
                    if *op == SetOp::IsAnyOf {
                        hit
                    } else {
                        rec.finalized && !hit
                    }
                }
            }
            FilterRule::Account { op, accounts } => {
                if accounts.is_empty() {
                    true
                } else {
                    let a = rec.self_riot_id.to_ascii_lowercase();
                    let hit = accounts.iter().any(|x| a.contains(&x.to_ascii_lowercase()));
                    if *op == SetOp::IsAnyOf { hit } else { !hit }
                }
            }
            FilterRule::Agent {
                relation,
                op,
                agent_ids,
                ..
            } => {
                if agent_ids.is_empty() {
                    true
                } else {
                    let hit = match relation {
                        AgentRelation::Me => agent_ids
                            .iter()
                            .any(|a| rec.self_agent_id.eq_ignore_ascii_case(a)),
                        AgentRelation::Ally => rec.players.iter().any(|p| {
                            p.role == ParticipantRole::Player
                                && !p.is_self
                                && team_is_ally(p.team, rec.self_team, rec.is_ffa)
                                && agent_ids
                                    .iter()
                                    .any(|a| p.character_id.eq_ignore_ascii_case(a))
                        }),
                        AgentRelation::Enemy => {
                            !rec.is_ffa
                                && rec.players.iter().any(|p| {
                                    p.role == ParticipantRole::Player
                                        && !p.is_self
                                        && !team_is_ally(p.team, rec.self_team, rec.is_ffa)
                                        && agent_ids
                                            .iter()
                                            .any(|a| p.character_id.eq_ignore_ascii_case(a))
                                })
                        }
                        AgentRelation::Any => rec.players.iter().any(|p| {
                            p.role == ParticipantRole::Player
                                && agent_ids
                                    .iter()
                                    .any(|a| p.character_id.eq_ignore_ascii_case(a))
                        }),
                    };
                    if *op == SetOp::IsAnyOf { hit } else { !hit }
                }
            }
            FilterRule::Player { relation, query } => {
                let q = query.trim().to_ascii_lowercase();
                if q.is_empty() {
                    true
                } else {
                    rec.players.iter().any(|p| {
                        if p.is_self || p.role != ParticipantRole::Player {
                            return false;
                        }
                        if streamer_mode && p.incognito != Some(false) {
                            return false;
                        }
                        let is_ally = team_is_ally(p.team, rec.self_team, rec.is_ffa);
                        let rel_ok = match relation {
                            PlayerRelation::WithAlly => !rec.is_ffa && is_ally,
                            PlayerRelation::AgainstEnemy => !is_ally,
                            PlayerRelation::Any => true,
                        };
                        rel_ok
                            && (p
                                .riot_id
                                .as_deref()
                                .unwrap_or("")
                                .to_ascii_lowercase()
                                .contains(&q)
                                || p.puuid.to_ascii_lowercase().contains(&q))
                    })
                }
            }
            FilterRule::Numeric { metric, op } => {
                let val_opt = match metric {
                    NumericMetric::Kd => match (rec.self_kills, rec.self_deaths) {
                        (Some(k), Some(d)) => Some(k as f64 / d.max(1) as f64),
                        _ => None,
                    },
                    NumericMetric::Kills => rec.self_kills.map(|k| k as f64),
                    NumericMetric::Deaths => rec.self_deaths.map(|d| d as f64),
                    NumericMetric::Assists => rec.self_assists.map(|a| a as f64),
                    NumericMetric::ScoreDiff => {
                        match (rec.is_ffa, rec.ally_rounds, rec.enemy_rounds) {
                            (false, Some(a), Some(e)) => Some((a as i64 - e as i64).abs() as f64),
                            _ => None,
                        }
                    }
                    NumericMetric::Rr => rec.self_rr_delta.map(|r| r as f64),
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
            FilterRule::DecidedTeamOnly => {
                let self_is_non_player = rec
                    .players
                    .iter()
                    .any(|p| p.is_self && p.role != ParticipantRole::Player);
                rec.finalized
                    && !rec.is_ffa
                    && matches!(rec.outcome, MatchOutcome::Win | MatchOutcome::Loss)
                    && matches!(rec.self_team, TeamSide::Blue | TeamSide::Red)
                    && !self_is_non_player
            }
            FilterRule::Party { op, buckets } => {
                if buckets.is_empty() {
                    true
                } else {
                    let size = compute_self_party_size(rec);
                    let hit = size.is_some_and(|sz| {
                        buckets.iter().any(|b| match b {
                            PartyBucket::Solo => sz == 1,
                            PartyBucket::Duo => sz == 2,
                            PartyBucket::Trio => sz == 3,
                            PartyBucket::FiveStack => sz == 5,
                            PartyBucket::AnyStack => sz >= 2,
                        })
                    });
                    if *op == SetOp::IsAnyOf {
                        hit
                    } else {
                        size.is_some() && !hit
                    }
                }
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
        let hit = rec.map_id.to_ascii_lowercase().contains(&q)
            || map_name.contains(&q)
            || rec.self_riot_id.to_ascii_lowercase().contains(&q)
            || rec.server_label.to_ascii_lowercase().contains(&q)
            || rec.players.iter().any(|p| {
                p.role == ParticipantRole::Player
                    && !(streamer_mode && p.incognito != Some(false))
                    && (p
                        .riot_id
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&q)
                        || p.puuid.to_ascii_lowercase().contains(&q))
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
    fn parses_natural_language_english_queries_and_rejects_legacy_colon_syntax() {
        let catalog = StaticCatalog::default();

        // Example 1: "ranked wins on Haven"
        let (rules1, quick1) = parse_query_bar("ranked wins on Haven", &catalog);
        assert!(quick1.is_empty());
        assert_eq!(rules1.len(), 3);
        assert!(
            matches!(&rules1[0], FilterRule::Queue { op: SetOp::IsAnyOf, queue_ids, .. } if queue_ids == &["competitive"])
        );
        assert!(
            matches!(&rules1[1], FilterRule::Outcome { op: SetOp::IsAnyOf, outcomes } if outcomes == &[MatchOutcome::Win])
        );
        assert!(
            matches!(&rules1[2], FilterRule::Map { op: SetOp::IsAnyOf, labels, .. } if labels == &["Haven"])
        );

        // Example 2: "Jett games with 20+ kills"
        let (rules2, quick2) = parse_query_bar("Jett games with 20+ kills", &catalog);
        assert!(quick2.is_empty());
        assert_eq!(rules2.len(), 2);
        assert!(
            matches!(&rules2[0], FilterRule::Agent { relation: AgentRelation::Me, labels, .. } if labels == &["Jett"])
        );
        assert!(
            matches!(&rules2[1], FilterRule::Numeric { metric: NumericMetric::Kills, op: CmpOp::Gte(v) } if (*v - 20.0).abs() < 1e-6)
        );

        // Typo tolerance: "rnaked wnis on Hvaen playing Jtet"
        let (rules3, quick3) = parse_query_bar("rnaked wnis on Hvaen playing Jtet", &catalog);
        assert!(quick3.is_empty());
        assert_eq!(rules3.len(), 4);

        // Negation, date, party, overtime, against player, K/D
        let (rules4, quick4) = parse_query_bar(
            "duo overtime losses not Breeze against Alice over 1.5 kd last 7 days",
            &catalog,
        );
        assert!(quick4.is_empty());
        assert_eq!(rules4.len(), 7);

        // Legacy `key:value` syntax is NOT parsed as structured rules by default.
        let (legacy_rules, legacy_quick) = parse_query_bar("map:ascent q:ranked", &catalog);
        assert!(legacy_rules.is_empty());
        assert_eq!(legacy_quick, "map:ascent q:ranked");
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
            sort: HistorySort::default(),
            limit: 50,
            offset: 0,
        };
        let compiled = compile_match_filter(&query, true, 1_700_000_000);
        assert!(!compiled.where_sql.contains("DROP TABLE"));
        assert!(compiled.where_sql.contains("AND rmp.incognito = 0"));
        assert_eq!(compiled.params.len(), 2);
    }
}
