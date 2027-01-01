//! Structured Match History filter AST, deterministic English query-bar lexer,
//! and parameterized SQLite Schema v3 compiler.

use std::borrow::Cow;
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
    Acs,
    HsPct,
    Adr,
    FirstBloods,
    Aces,
    DurationMins,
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
            Self::Acs => "ACS",
            Self::HsPct => "HS%",
            Self::Adr => "ADR",
            Self::FirstBloods => "First bloods",
            Self::Aces => "Aces",
            Self::DurationMins => "Duration (min)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum CmpOp {
    Gte(f64),
    Gt(f64),
    Lte(f64),
    Lt(f64),
    Eq(f64),
    Between(f64, f64),
}

impl CmpOp {
    pub fn op_label(self) -> &'static str {
        match self {
            Self::Gte(_) => ">=",
            Self::Gt(_) => ">",
            Self::Lte(_) => "<=",
            Self::Lt(_) => "<",
            Self::Eq(_) => "=",
            Self::Between(_, _) => "between",
        }
    }

    pub fn value(self) -> f64 {
        match self {
            Self::Gte(v) | Self::Gt(v) | Self::Lte(v) | Self::Lt(v) | Self::Eq(v) => v,
            Self::Between(lo, _) => lo,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Gte(v) => Self::Lte(v),
            Self::Gt(v) => Self::Lt(v),
            Self::Lte(v) => Self::Gte(v),
            Self::Lt(v) => Self::Gt(v),
            Self::Eq(v) => Self::Gte(v),
            Self::Between(lo, hi) => Self::Between(lo, hi),
        }
    }

    pub fn format_value(self, is_float: bool) -> String {
        let fmt = |v: f64| {
            if is_float {
                format!("{v:.1}")
            } else {
                format!("{v:.0}")
            }
        };
        match self {
            Self::Between(lo, hi) => format!("{}–{}", fmt(lo), fmt(hi)),
            other => fmt(other.value()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DateFilter {
    LastDays(u32),
    After(i64),
    Before(i64),
    Range { start: i64, end: i64, label: String },
}

impl DateFilter {
    pub fn label(&self) -> String {
        match self {
            Self::LastDays(1) => "Last 24h".to_string(),
            Self::LastDays(d) => format!("Last {d}d"),
            Self::After(ts) => format!("After {ts}"),
            Self::Before(ts) => format!("Before {ts}"),
            Self::Range { label, .. } => label.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistorySort {
    #[default]
    Newest,
    Oldest,
    Kills,
    LowestKills,
    Kd,
    WorstKd,
    Rr,
    LowestRr,
    HighestAcs,
    HighestHs,
}

impl HistorySort {
    pub const ALL: [Self; 10] = [
        Self::Newest,
        Self::Oldest,
        Self::Kills,
        Self::LowestKills,
        Self::Kd,
        Self::WorstKd,
        Self::Rr,
        Self::LowestRr,
        Self::HighestAcs,
        Self::HighestHs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
            Self::Kills => "Highest Kills",
            Self::LowestKills => "Lowest Kills",
            Self::Kd => "Best K/D",
            Self::WorstKd => "Worst K/D",
            Self::Rr => "Highest RR",
            Self::LowestRr => "Lowest RR",
            Self::HighestAcs => "Highest ACS",
            Self::HighestHs => "Highest HS%",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FilterRule {
    Date(DateFilter),
    Season {
        op: SetOp,
        season_ids: Vec<String>,
        labels: Vec<String>,
    },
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
            Self::Season { .. } => "Act",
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
            Self::Season { op, .. }
            | Self::Map { op, .. }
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
            Self::Season { labels, .. }
            | Self::Map { labels, .. }
            | Self::Queue { labels, .. }
            | Self::Agent { labels, .. } => join_summary(labels),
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
                NumericMetric::Kd => op.format_value(true),
                NumericMetric::HsPct => format!("{}%", op.format_value(false)),
                NumericMetric::Rr => match op {
                    CmpOp::Between(lo, hi) => format!("{:+.0}–{:+.0}", lo, hi),
                    _ => {
                        let v = op.value().round() as i64;
                        if v > 0 {
                            format!("+{v}")
                        } else {
                            format!("{v}")
                        }
                    }
                },
                NumericMetric::Kills
                | NumericMetric::Deaths
                | NumericMetric::Assists
                | NumericMetric::ScoreDiff
                | NumericMetric::Acs
                | NumericMetric::Adr
                | NumericMetric::FirstBloods
                | NumericMetric::Aces
                | NumericMetric::DurationMins => op.format_value(false),
            },
            Self::Overtime(_) => "26+ rounds".to_string(),
            Self::DecidedTeamOnly => "Decided team games".to_string(),
        }
    }

    pub fn toggle_operator(&mut self) {
        match self {
            Self::Season { op, .. }
            | Self::Map { op, .. }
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
    /// Runtime context only. Saved views must never retain a live match ID.
    #[serde(skip)]
    pub active_match_id: Option<String>,
    pub rules: Vec<FilterRule>,
    pub quick_text: String,
    #[serde(default)]
    pub sort: HistorySort,
    pub limit: usize,
    pub offset: usize,
}

fn toggle_ci_str(items: &mut Vec<String>, val: String) -> bool {
    if let Some(i) = items.iter().position(|x| x.eq_ignore_ascii_case(&val)) {
        items.remove(i);
    } else {
        items.push(val);
    }
    items.is_empty()
}

fn toggle_ci_pair(
    ids: &mut Vec<String>,
    labels: &mut Vec<String>,
    id: String,
    lbl: String,
) -> bool {
    if let Some(i) = ids.iter().position(|x| x.eq_ignore_ascii_case(&id)) {
        ids.remove(i);
        if i < labels.len() {
            labels.remove(i);
        }
    } else {
        ids.push(id);
        labels.push(lbl);
    }
    ids.is_empty()
}

fn toggle_eq<T: PartialEq>(items: &mut Vec<T>, val: T) -> bool {
    if let Some(i) = items.iter().position(|x| *x == val) {
        items.remove(i);
    } else {
        items.push(val);
    }
    items.is_empty()
}

impl FilterRule {
    /// Whether `self` already contains the single-value candidate rule (case-insensitive for IDs).
    pub fn contains_single(&self, candidate: &Self) -> bool {
        match (self, candidate) {
            (Self::Season { season_ids: a, .. }, Self::Season { season_ids: b, .. }) => b
                .first()
                .is_some_and(|id| a.iter().any(|x| x.eq_ignore_ascii_case(id))),
            (Self::Map { map_ids: a, .. }, Self::Map { map_ids: b, .. }) => b
                .first()
                .is_some_and(|id| a.iter().any(|x| x.eq_ignore_ascii_case(id))),
            (Self::Queue { queue_ids: a, .. }, Self::Queue { queue_ids: b, .. }) => b
                .first()
                .is_some_and(|id| a.iter().any(|x| x.eq_ignore_ascii_case(id))),
            (Self::Server { servers: a, .. }, Self::Server { servers: b, .. }) => b
                .first()
                .is_some_and(|s| a.iter().any(|x| x.eq_ignore_ascii_case(s))),
            (Self::Account { accounts: a, .. }, Self::Account { accounts: b, .. }) => b
                .first()
                .is_some_and(|acc| a.iter().any(|x| x.eq_ignore_ascii_case(acc))),
            (
                Self::Agent {
                    relation: ra,
                    agent_ids: a,
                    ..
                },
                Self::Agent {
                    relation: rb,
                    agent_ids: b,
                    ..
                },
            ) => {
                ra == rb
                    && b.first()
                        .is_some_and(|id| a.iter().any(|x| x.eq_ignore_ascii_case(id)))
            }
            (Self::Outcome { outcomes: a, .. }, Self::Outcome { outcomes: b, .. }) => {
                b.first().is_some_and(|o| a.contains(o))
            }
            (Self::Party { buckets: a, .. }, Self::Party { buckets: b, .. }) => {
                b.first().is_some_and(|p| a.contains(p))
            }
            _ => self == candidate,
        }
    }

    /// Whether `self` and `other` belong to the same multi-select filter bucket.
    pub fn same_bucket(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Season { .. }, Self::Season { .. })
            | (Self::Map { .. }, Self::Map { .. })
            | (Self::Queue { .. }, Self::Queue { .. })
            | (Self::Server { .. }, Self::Server { .. })
            | (Self::Account { .. }, Self::Account { .. })
            | (Self::Outcome { .. }, Self::Outcome { .. })
            | (Self::Party { .. }, Self::Party { .. }) => true,
            (Self::Agent { relation: a, .. }, Self::Agent { relation: b, .. }) => a == b,
            _ => false,
        }
    }

    pub fn is_multi_select(&self) -> bool {
        matches!(
            self,
            Self::Season { .. }
                | Self::Map { .. }
                | Self::Queue { .. }
                | Self::Server { .. }
                | Self::Account { .. }
                | Self::Agent { .. }
                | Self::Outcome { .. }
                | Self::Party { .. }
        )
    }

    /// Toggle a single-element value from `incoming` into `self` when both share a multi-select
    /// bucket. Returns `Ok(became_empty)` on toggle, or `Err(incoming)` if buckets do not match.
    pub fn toggle_single(&mut self, incoming: Self) -> Result<bool, Self> {
        match (self, incoming) {
            (
                Self::Season {
                    season_ids, labels, ..
                },
                Self::Season {
                    season_ids: next_ids,
                    labels: next_labels,
                    ..
                },
            ) => Ok(
                if let (Some(id), Some(lbl)) =
                    (next_ids.into_iter().next(), next_labels.into_iter().next())
                {
                    toggle_ci_pair(season_ids, labels, id, lbl)
                } else {
                    false
                },
            ),
            (
                Self::Map {
                    map_ids, labels, ..
                },
                Self::Map {
                    map_ids: next_ids,
                    labels: next_labels,
                    ..
                },
            ) => Ok(
                if let (Some(id), Some(lbl)) =
                    (next_ids.into_iter().next(), next_labels.into_iter().next())
                {
                    toggle_ci_pair(map_ids, labels, id, lbl)
                } else {
                    false
                },
            ),
            (
                Self::Queue {
                    queue_ids, labels, ..
                },
                Self::Queue {
                    queue_ids: next_ids,
                    labels: next_labels,
                    ..
                },
            ) => Ok(
                if let (Some(id), Some(lbl)) =
                    (next_ids.into_iter().next(), next_labels.into_iter().next())
                {
                    toggle_ci_pair(queue_ids, labels, id, lbl)
                } else {
                    false
                },
            ),
            (
                Self::Server { servers, .. },
                Self::Server {
                    servers: next_servers,
                    ..
                },
            ) => Ok(next_servers
                .into_iter()
                .next()
                .is_some_and(|s| toggle_ci_str(servers, s))),
            (
                Self::Account { accounts, .. },
                Self::Account {
                    accounts: next_accounts,
                    ..
                },
            ) => Ok(next_accounts
                .into_iter()
                .next()
                .is_some_and(|a| toggle_ci_str(accounts, a))),
            (
                Self::Agent {
                    relation,
                    agent_ids,
                    labels,
                    ..
                },
                Self::Agent {
                    relation: next_rel,
                    agent_ids: next_ids,
                    labels: next_labels,
                    ..
                },
            ) if *relation == next_rel => Ok(
                if let (Some(id), Some(lbl)) =
                    (next_ids.into_iter().next(), next_labels.into_iter().next())
                {
                    toggle_ci_pair(agent_ids, labels, id, lbl)
                } else {
                    false
                },
            ),
            (
                Self::Outcome { outcomes, .. },
                Self::Outcome {
                    outcomes: next_outcomes,
                    ..
                },
            ) => Ok(next_outcomes
                .into_iter()
                .next()
                .is_some_and(|o| toggle_eq(outcomes, o))),
            (
                Self::Party { buckets, .. },
                Self::Party {
                    buckets: next_buckets,
                    ..
                },
            ) => Ok(next_buckets
                .into_iter()
                .next()
                .is_some_and(|b| toggle_eq(buckets, b))),
            (_, other) => Err(other),
        }
    }

    /// Preserve the `SetOp` from `prev` when replacing a rule of the same multi-select kind.
    pub fn copy_op_from(&mut self, prev: &Self) {
        match (prev, self) {
            (Self::Season { op, .. }, Self::Season { op: next, .. })
            | (Self::Map { op, .. }, Self::Map { op: next, .. })
            | (Self::Queue { op, .. }, Self::Queue { op: next, .. })
            | (Self::Server { op, .. }, Self::Server { op: next, .. })
            | (Self::Account { op, .. }, Self::Account { op: next, .. })
            | (Self::Agent { op, .. }, Self::Agent { op: next, .. })
            | (Self::Outcome { op, .. }, Self::Outcome { op: next, .. })
            | (Self::Party { op, .. }, Self::Party { op: next, .. }) => *next = *op,
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HistoryDomains {
    pub servers: std::collections::BTreeSet<String>,
    pub accounts: std::collections::BTreeSet<String>,
    pub maps: std::collections::BTreeSet<String>,
    pub queues: std::collections::BTreeSet<String>,
    pub seasons: std::collections::BTreeSet<String>,
    pub map_counts: std::collections::BTreeMap<String, usize>,
    pub queue_counts: std::collections::BTreeMap<String, usize>,
    pub agent_counts: std::collections::BTreeMap<String, usize>,
    pub server_counts: std::collections::BTreeMap<String, usize>,
    pub account_counts: std::collections::BTreeMap<String, usize>,
    pub season_counts: std::collections::BTreeMap<String, usize>,
    /// `[wins, losses, draws]`
    pub outcome_counts: [usize; 3],
    pub total_matches: usize,
}

pub struct HistoryDomainBucket<'a> {
    pub server: &'a str,
    pub account: &'a str,
    pub map_id: &'a str,
    pub queue_id: &'a str,
    pub agent_id: &'a str,
    pub season_id: &'a str,
    pub outcome: &'a str,
    pub count: usize,
}

impl HistoryDomains {
    pub fn record_bucket(&mut self, b: HistoryDomainBucket<'_>) {
        if b.count == 0 {
            return;
        }
        self.total_matches += b.count;
        let server = b.server.trim();
        if !server.is_empty() {
            self.servers.insert(server.to_string());
            *self
                .server_counts
                .entry(server.to_ascii_lowercase())
                .or_insert(0) += b.count;
        }
        let account = b.account.trim();
        if !account.is_empty() {
            self.accounts.insert(account.to_string());
            *self
                .account_counts
                .entry(account.to_ascii_lowercase())
                .or_insert(0) += b.count;
        }
        let map_id = b.map_id.trim();
        if !map_id.is_empty() {
            self.maps.insert(map_id.to_string());
            *self
                .map_counts
                .entry(map_id.to_ascii_lowercase())
                .or_insert(0) += b.count;
        }
        let queue_id = b.queue_id.trim();
        if !queue_id.is_empty() {
            self.queues.insert(queue_id.to_string());
            *self
                .queue_counts
                .entry(queue_id.to_ascii_lowercase())
                .or_insert(0) += b.count;
        }
        let agent_id = b.agent_id.trim();
        if !agent_id.is_empty() {
            *self
                .agent_counts
                .entry(agent_id.to_ascii_lowercase())
                .or_insert(0) += b.count;
        }
        let season_id = b.season_id.trim();
        if !season_id.is_empty() {
            self.seasons.insert(season_id.to_string());
            *self
                .season_counts
                .entry(season_id.to_ascii_lowercase())
                .or_insert(0) += b.count;
        }
        match b.outcome.trim().to_ascii_lowercase().as_str() {
            "win" => self.outcome_counts[0] += b.count,
            "loss" => self.outcome_counts[1] += b.count,
            "draw" => self.outcome_counts[2] += b.count,
            _ => {}
        }
    }

    pub fn from_matches(matches: &[RecordedMatch]) -> Self {
        let mut out = Self::default();
        for m in matches {
            out.record_bucket(HistoryDomainBucket {
                server: &m.server_label,
                account: &m.self_riot_id,
                map_id: &m.map_id,
                queue_id: &m.queue_id,
                agent_id: &m.self_agent_id,
                season_id: &m.season_id,
                outcome: m.outcome.as_db_str(),
                count: 1,
            });
        }
        out
    }

    /// Return the live recorded-match count for a single-value facet rule when available.
    pub fn count_for_rule(&self, rule: &FilterRule) -> Option<usize> {
        if self.total_matches == 0 {
            return None;
        }
        match rule {
            FilterRule::Season { season_ids, .. } => self
                .season_counts
                .get(&season_ids.first()?.to_ascii_lowercase())
                .copied(),
            FilterRule::Map {
                map_ids, labels, ..
            } => {
                let id = map_ids.first()?;
                self.map_counts
                    .get(&id.to_ascii_lowercase())
                    .or_else(|| {
                        labels
                            .first()
                            .and_then(|l| self.map_counts.get(&l.to_ascii_lowercase()))
                    })
                    .copied()
            }
            FilterRule::Queue { queue_ids, .. } => self
                .queue_counts
                .get(&queue_ids.first()?.to_ascii_lowercase())
                .copied(),
            FilterRule::Agent {
                relation: AgentRelation::Me,
                agent_ids,
                labels,
                ..
            } => {
                let id = agent_ids.first()?;
                self.agent_counts
                    .get(&id.to_ascii_lowercase())
                    .or_else(|| {
                        labels
                            .first()
                            .and_then(|l| self.agent_counts.get(&l.to_ascii_lowercase()))
                    })
                    .copied()
            }
            FilterRule::Outcome { outcomes, .. } => match outcomes.first()? {
                MatchOutcome::Win => Some(self.outcome_counts[0]),
                MatchOutcome::Loss => Some(self.outcome_counts[1]),
                MatchOutcome::Draw => Some(self.outcome_counts[2]),
                _ => None,
            },
            FilterRule::Server { servers, .. } => self
                .server_counts
                .get(&servers.first()?.to_ascii_lowercase())
                .copied(),
            FilterRule::Account { accounts, .. } => self
                .account_counts
                .get(&accounts.first()?.to_ascii_lowercase())
                .copied(),
            _ => None,
        }
    }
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

impl MatchFilterQuery {
    pub fn masks_match(&self, enabled: bool, id: &str) -> bool {
        enabled
            && self
                .active_match_id
                .as_deref()
                .is_none_or(|active| active == id)
    }
}

impl Default for MatchFilterQuery {
    fn default() -> Self {
        Self {
            active_match_id: None,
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
fn parse_sort_pair(pair: &str) -> Option<HistorySort> {
    match pair {
        "highest kills" | "most kills" | "top kills" | "best kills" | "max kills" => {
            Some(HistorySort::Kills)
        }
        "lowest kills" | "fewest kills" | "least kills" | "worst kills" | "min kills" => {
            Some(HistorySort::LowestKills)
        }
        "best kd" | "best k/d" | "highest kd" | "highest k/d" | "top kd" | "top k/d" | "max kd"
        | "max k/d" => Some(HistorySort::Kd),
        "worst kd" | "worst k/d" | "lowest kd" | "lowest k/d" | "min kd" | "min k/d" => {
            Some(HistorySort::WorstKd)
        }
        "highest rr" | "most rr" | "best rr" | "top rr" | "biggest rr" => Some(HistorySort::Rr),
        "lowest rr" | "worst rr" | "biggest loss" | "most lost" => Some(HistorySort::LowestRr),
        "highest acs" | "best acs" | "top acs" | "most acs" => Some(HistorySort::HighestAcs),
        "highest hs" | "best hs" | "top hs" | "highest hs%" | "best hs%" => {
            Some(HistorySort::HighestHs)
        }
        "oldest first" | "oldest matches" | "oldest games" | "earliest first" => {
            Some(HistorySort::Oldest)
        }
        "newest first" | "newest matches" | "newest games" | "latest first" | "most recent"
        | "recent first" => Some(HistorySort::Newest),
        _ => None,
    }
}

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
                    let parsed = parse_sort_pair(tail.as_str()).or_else(|| {
                        matches!(tail.as_str(), "rr gain" | "rr delta").then_some(HistorySort::Rr)
                    });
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
            if let Some(parsed) = parse_sort_pair(pair.as_str()) {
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
    let maps = build_map_dictionary(catalog);
    let agents = build_agent_dictionary(catalog);
    parse_query_bar_with_dicts(input, &maps, &agents)
}

fn parse_query_bar_with_dicts(
    input: &str,
    maps: &DictSlice,
    agents: &DictSlice,
) -> (Vec<FilterRule>, String) {
    let raw_tokens = split_query_tokens(input);
    let mut rules: Vec<FilterRule> = Vec::new();
    let mut leftover: Vec<String> = Vec::new();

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
                | "play"
                | "i"
                | "me"
                | "my"
                | "the"
                | "a"
                | "an"
                | "of"
                | "from"
                | "where"
                | "and"
                | "or"
                | "all"
                | "only"
                | "for"
                | "had"
                | "have"
                | "having"
                | "got"
                | "dropped"
                | "did"
                | "who"
                | "player"
                | "players"
                | "someone"
                | "about"
                | "show"
                | "find"
                | "list"
                | "get"
                | "was"
                | "were"
                | "just"
                | "really"
                | "very"
                | "please"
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
            && let Some((map_id, label)) = match_dictionary(&low, maps)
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
            && let Some((agent_id, label)) = match_dictionary(&low, agents)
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

        // 14. Player name after "with" / "against" / "vs" (ignore punctuation/numbers/operators)
        if let Some(hint) = relation_hint.take() {
            let looks_like_player = clean.chars().any(|c| c.is_alphabetic())
                && !clean.starts_with(['>', '<', '=', '!'])
                && !clean.ends_with('%');
            if looks_like_player {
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
        }

        // 15. Unrecognized token -> plain quick_text search (e.g. player Riot ID or tag)
        leftover.push(raw.to_string());
        negated = false;
        i += 1;
    }

    let rules = coalesce_parsed_rules(rules);
    (rules, leftover.join(" "))
}

fn coalesce_parsed_rules(input: Vec<FilterRule>) -> Vec<FilterRule> {
    let mut out: Vec<FilterRule> = Vec::with_capacity(input.len());
    for rule in input {
        match rule {
            FilterRule::Season {
                op,
                season_ids,
                labels,
            } => {
                if let Some(FilterRule::Season {
                    season_ids: existing_ids,
                    labels: existing_labels,
                    ..
                }) = out
                    .iter_mut()
                    .find(|r| matches!(r, FilterRule::Season { op: eo, .. } if *eo == op))
                {
                    for (id, lbl) in season_ids.into_iter().zip(labels) {
                        if !existing_ids.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
                            existing_ids.push(id);
                            existing_labels.push(lbl);
                        }
                    }
                } else {
                    out.push(FilterRule::Season {
                        op,
                        season_ids,
                        labels,
                    });
                }
            }
            FilterRule::Map {
                op,
                map_ids,
                labels,
            } => {
                if let Some(FilterRule::Map {
                    map_ids: existing_ids,
                    labels: existing_labels,
                    ..
                }) = out
                    .iter_mut()
                    .find(|r| matches!(r, FilterRule::Map { op: eo, .. } if *eo == op))
                {
                    for (id, lbl) in map_ids.into_iter().zip(labels) {
                        if !existing_ids.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
                            existing_ids.push(id);
                            existing_labels.push(lbl);
                        }
                    }
                } else {
                    out.push(FilterRule::Map {
                        op,
                        map_ids,
                        labels,
                    });
                }
            }
            FilterRule::Agent {
                relation,
                op,
                agent_ids,
                labels,
            } => {
                if let Some(FilterRule::Agent {
                    agent_ids: existing_ids,
                    labels: existing_labels,
                    ..
                }) = out.iter_mut().find(|r| {
                    matches!(r, FilterRule::Agent { relation: er, op: eo, .. } if *er == relation && *eo == op)
                }) {
                    for (id, lbl) in agent_ids.into_iter().zip(labels) {
                        if !existing_ids.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
                            existing_ids.push(id);
                            existing_labels.push(lbl);
                        }
                    }
                } else {
                    out.push(FilterRule::Agent {
                        relation,
                        op,
                        agent_ids,
                        labels,
                    });
                }
            }
            FilterRule::Outcome { op, outcomes } => {
                if let Some(FilterRule::Outcome {
                    outcomes: existing, ..
                }) = out
                    .iter_mut()
                    .find(|r| matches!(r, FilterRule::Outcome { op: eo, .. } if *eo == op))
                {
                    for o in outcomes {
                        if !existing.contains(&o) {
                            existing.push(o);
                        }
                    }
                } else {
                    out.push(FilterRule::Outcome { op, outcomes });
                }
            }
            FilterRule::Queue {
                op,
                queue_ids,
                labels,
            } => {
                if let Some(FilterRule::Queue {
                    queue_ids: existing_ids,
                    labels: existing_labels,
                    ..
                }) = out
                    .iter_mut()
                    .find(|r| matches!(r, FilterRule::Queue { op: eo, .. } if *eo == op))
                {
                    for (id, lbl) in queue_ids.into_iter().zip(labels) {
                        if !existing_ids.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
                            existing_ids.push(id);
                            existing_labels.push(lbl);
                        }
                    }
                } else {
                    out.push(FilterRule::Queue {
                        op,
                        queue_ids,
                        labels,
                    });
                }
            }
            FilterRule::Server { op, servers } => {
                if let Some(FilterRule::Server {
                    servers: existing, ..
                }) = out
                    .iter_mut()
                    .find(|r| matches!(r, FilterRule::Server { op: eo, .. } if *eo == op))
                {
                    for s in servers {
                        if !existing.iter().any(|x| x.eq_ignore_ascii_case(&s)) {
                            existing.push(s);
                        }
                    }
                } else {
                    out.push(FilterRule::Server { op, servers });
                }
            }
            FilterRule::Party { op, buckets } => {
                if let Some(FilterRule::Party {
                    buckets: existing, ..
                }) = out
                    .iter_mut()
                    .find(|r| matches!(r, FilterRule::Party { op: eo, .. } if *eo == op))
                {
                    for b in buckets {
                        if !existing.contains(&b) {
                            existing.push(b);
                        }
                    }
                } else {
                    out.push(FilterRule::Party { op, buckets });
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn is_history_neg_word(raw: &str) -> bool {
    matches!(
        strip_edge_punctuation(raw).to_ascii_lowercase().as_str(),
        "not" | "no" | "without" | "except" | "excluding"
    )
}

fn is_dangling_filler(raw: &str) -> bool {
    matches!(
        strip_edge_punctuation(raw).to_ascii_lowercase().as_str(),
        "on" | "in" | "at" | "as" | "and" | "or" | "of" | "the" | "for"
    )
}

fn history_query_parts_with_dicts(
    text: &str,
    maps: &DictSlice,
    agents: &DictSlice,
) -> (Option<HistorySort>, Vec<FilterRule>, String) {
    let (sort, remainder) = parse_history_sort(text);
    let (rules, quick) = parse_query_bar_with_dicts(&remainder, maps, agents);
    (sort, rules, quick)
}

/// Drop orphan negation/connective words (e.g. `"on with"`, `"on on"`, trailing `"on"`) left behind
/// after removing a clause, but only when the parsed query stays identical.
fn trim_dangling_tail(
    tokens: &mut Vec<String>,
    expected: &(Option<HistorySort>, Vec<FilterRule>, String),
    maps: &DictSlice,
    agents: &DictSlice,
) {
    while let Some(last) = tokens.last() {
        if !(is_dangling_filler(last) || is_history_neg_word(last)) {
            break;
        }
        let mut trial = tokens.clone();
        trial.pop();
        if history_query_parts_with_dicts(&trial.join(" "), maps, agents) == *expected {
            *tokens = trial;
        } else {
            break;
        }
    }

    let next_connective = |t: &String| {
        is_dangling_filler(t)
            || is_history_neg_word(t)
            || matches!(
                strip_edge_punctuation(t).to_ascii_lowercase().as_str(),
                "with" | "against" | "vs" | "versus"
            )
    };
    for i in (0..tokens.len().saturating_sub(1)).rev() {
        if !is_dangling_filler(&tokens[i]) || !next_connective(&tokens[i + 1]) {
            continue;
        }
        let mut trial = tokens.clone();
        trial.remove(i);
        if history_query_parts_with_dicts(&trial.join(" "), maps, agents) == *expected {
            *tokens = trial;
        }
    }
}

/// Remove unrecognized leftover (`quick_text`) words from a Match History search-bar query
/// while keeping every structured rule and sort directive intact.
pub fn strip_history_quick_text(input: &str, catalog: &StaticCatalog) -> String {
    let mut tokens = split_query_tokens(input);
    if tokens.is_empty() {
        return String::new();
    }
    let maps = build_map_dictionary(catalog);
    let agents = build_agent_dictionary(catalog);
    let expected = history_query_parts_with_dicts(input, &maps, &agents);
    if expected.2.trim().is_empty() {
        return input.trim().to_string();
    }

    let mut cur_quick = expected.2.clone();
    for _ in 0..tokens.len().max(1) {
        if cur_quick.trim().is_empty() {
            break;
        }
        let mut changed = false;
        'outer: for len in 1..=tokens.len() {
            for start in 0..=(tokens.len() - len) {
                let end = start + len;
                let mut trial = Vec::with_capacity(tokens.len() - len);
                trial.extend_from_slice(&tokens[..start]);
                trial.extend_from_slice(&tokens[end..]);
                let (s, r, q) = history_query_parts_with_dicts(&trial.join(" "), &maps, &agents);
                if s == expected.0 && r == expected.1 && q != cur_quick {
                    tokens = trial;
                    cur_quick = q;
                    changed = true;
                    break 'outer;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Drop orphan negation words that used to modify now-removed leftover text.
    for i in (0..tokens.len()).rev() {
        if !is_history_neg_word(&tokens[i]) {
            continue;
        }
        let mut trial = tokens.clone();
        trial.remove(i);
        let parsed = history_query_parts_with_dicts(&trial.join(" "), &maps, &agents);
        if parsed.0 == expected.0 && parsed.1 == expected.1 && parsed.2.trim().is_empty() {
            tokens = trial;
        }
    }

    let clean_expected = (expected.0, expected.1, String::new());
    trim_dangling_tail(&mut tokens, &clean_expected, &maps, &agents);
    tokens.join(" ")
}

/// Remove one structured rule (by live-parse index) from a Match History search-bar query,
/// keeping the sort directive and any leftover plain-text words intact. Returns `None` if the
/// rule's tokens cannot be cleanly separated from other active clauses.
pub fn strip_history_rule(
    input: &str,
    target_idx: usize,
    catalog: &StaticCatalog,
) -> Option<String> {
    let tokens = split_query_tokens(input);
    let maps = build_map_dictionary(catalog);
    let agents = build_agent_dictionary(catalog);
    let (base_sort, base_rules, base_quick) = history_query_parts_with_dicts(input, &maps, &agents);
    if target_idx >= base_rules.len() {
        return None;
    }
    let mut expected_rules = base_rules;
    expected_rules.remove(target_idx);

    for len in 1..=tokens.len() {
        for start in 0..=(tokens.len() - len) {
            let end = start + len;
            let mut trial = Vec::with_capacity(tokens.len() - len);
            trial.extend_from_slice(&tokens[..start]);
            trial.extend_from_slice(&tokens[end..]);
            let (ts, tr, tq) = history_query_parts_with_dicts(&trial.join(" "), &maps, &agents);
            if ts == base_sort && tr == expected_rules && tq == base_quick {
                let clean_expected = (base_sort, expected_rules, base_quick);
                trim_dangling_tail(&mut trial, &clean_expected, &maps, &agents);
                return Some(trial.join(" "));
            }
        }
    }
    None
}

/// Offline natural-language parser for the Chat Archive search bar.
///
/// Examples:
/// - `"all chat gg"` -> channels=[All], text="gg"
/// - `"whispers from Alex yesterday"` -> channels=[Whisper], sender="Alex", yesterday range
/// - `"my messages in team chat"` -> only_self=true, channels=[Team]
enum ChatClauseKind<'a> {
    Negation,
    Date(DateFilter),
    Sort(crate::storage::ChatSort),
    OnlySelf,
    Sender(&'a str),
    Channel {
        ch: crate::models::ChatChannel,
        excluded: bool,
    },
    Filler {
        low: String,
    },
    Text(&'a str),
}

struct ChatClause<'a> {
    start: usize,
    end: usize,
    kind: ChatClauseKind<'a>,
}

fn scan_chat_clauses(raw_tokens: &[String]) -> Vec<ChatClause<'_>> {
    use crate::storage::ChatSort;

    let mut clauses = Vec::with_capacity(raw_tokens.len());
    let mut negated = false;
    let mut i = 0usize;

    while i < raw_tokens.len() {
        let clean = strip_edge_punctuation(&raw_tokens[i]);
        let low = clean.to_ascii_lowercase();
        if low.is_empty() {
            i += 1;
            continue;
        }
        if matches!(
            low.as_str(),
            "not" | "no" | "without" | "except" | "exclude"
        ) {
            clauses.push(ChatClause {
                start: i,
                end: i + 1,
                kind: ChatClauseKind::Negation,
            });
            negated = true;
            i += 1;
            continue;
        }
        if let Some((df, consumed)) = parse_date_phrase(&raw_tokens[i..]) {
            clauses.push(ChatClause {
                start: i,
                end: i + consumed,
                kind: ChatClauseKind::Date(df),
            });
            negated = false;
            i += consumed;
            continue;
        }
        if matches!(low.as_str(), "oldest" | "earliest") {
            clauses.push(ChatClause {
                start: i,
                end: i + 1,
                kind: ChatClauseKind::Sort(ChatSort::Oldest),
            });
            i += 1;
            continue;
        }
        if matches!(low.as_str(), "newest" | "latest") {
            clauses.push(ChatClause {
                start: i,
                end: i + 1,
                kind: ChatClauseKind::Sort(ChatSort::Newest),
            });
            i += 1;
            continue;
        }
        if i + 1 < raw_tokens.len() {
            let next_clean = strip_edge_punctuation(&raw_tokens[i + 1]);
            let next = next_clean.to_ascii_lowercase();
            let pair = format!("{low} {next}");
            if matches!(pair.as_str(), "my messages" | "by me" | "from me") {
                clauses.push(ChatClause {
                    start: i,
                    end: i + 2,
                    kind: ChatClauseKind::OnlySelf,
                });
                negated = false;
                i += 2;
                continue;
            }
            if matches!(low.as_str(), "from" | "by" | "sender") && !next.is_empty() {
                let kind = if next == "me" {
                    ChatClauseKind::OnlySelf
                } else {
                    ChatClauseKind::Sender(next_clean)
                };
                clauses.push(ChatClause {
                    start: i,
                    end: i + 2,
                    kind,
                });
                negated = false;
                i += 2;
                continue;
            }
        }
        if let Some((ch, consumed)) = chat_channel_at(&raw_tokens[i..]) {
            clauses.push(ChatClause {
                start: i,
                end: i + consumed,
                kind: ChatClauseKind::Channel {
                    ch,
                    excluded: negated,
                },
            });
            negated = false;
            i += consumed;
            continue;
        }
        if matches!(
            low.as_str(),
            "in" | "about"
                | "saying"
                | "said"
                | "messages"
                | "message"
                | "chat"
                | "where"
                | "someone"
        ) {
            clauses.push(ChatClause {
                start: i,
                end: i + 1,
                kind: ChatClauseKind::Filler { low },
            });
            i += 1;
            continue;
        }
        clauses.push(ChatClause {
            start: i,
            end: i + 1,
            kind: ChatClauseKind::Text(clean),
        });
        negated = false;
        i += 1;
    }

    clauses
}

/// - `"not whisper scrims"` -> excluded_channels=[Whisper], text="scrims"
pub fn parse_chat_query_bar(input: &str) -> crate::storage::ChatSearchQuery {
    let raw_tokens = split_query_tokens(input);
    let mut query = crate::storage::ChatSearchQuery {
        limit: 200,
        ..Default::default()
    };
    let mut text_parts: Vec<&str> = Vec::new();
    let now_ts = Utc::now().timestamp();

    for clause in scan_chat_clauses(&raw_tokens) {
        match clause.kind {
            ChatClauseKind::Negation | ChatClauseKind::Filler { .. } => {}
            ChatClauseKind::Date(df) => match df {
                DateFilter::LastDays(d) => {
                    query.after_ms = Some((now_ts - i64::from(d) * 86_400) * 1000);
                }
                DateFilter::After(ts) => query.after_ms = Some(ts * 1000),
                DateFilter::Before(ts) => query.before_ms = Some(ts * 1000),
                DateFilter::Range { start, end, .. } => {
                    query.after_ms = Some(start * 1000);
                    query.before_ms = Some(end * 1000);
                }
            },
            ChatClauseKind::Sort(s) => query.sort = s,
            ChatClauseKind::OnlySelf => query.only_self = true,
            ChatClauseKind::Sender(s) => query.sender = Some(s.to_string()),
            ChatClauseKind::Channel { ch, excluded } => {
                let list = if excluded {
                    &mut query.excluded_channels
                } else {
                    &mut query.channels
                };
                if !list.contains(&ch) {
                    list.push(ch);
                }
            }
            ChatClauseKind::Text(t) => text_parts.push(t),
        }
    }

    query.text = text_parts.join(" ");
    query
}

fn chat_channel_pair(pair: &str) -> Option<crate::models::ChatChannel> {
    use crate::models::ChatChannel;
    match pair {
        "all chat" => Some(ChatChannel::All),
        "team chat" => Some(ChatChannel::Team),
        "party chat" => Some(ChatChannel::Party),
        "agent select" | "pregame chat" | "pre-game chat" => Some(ChatChannel::PreGame),
        _ => None,
    }
}

fn chat_channel_single(low: &str) -> Option<crate::models::ChatChannel> {
    use crate::models::ChatChannel;
    match low {
        "all-chat" => Some(ChatChannel::All),
        "team-chat" => Some(ChatChannel::Team),
        "party-chat" => Some(ChatChannel::Party),
        "whisper" | "whispers" | "dm" | "dms" => Some(ChatChannel::Whisper),
        "pregame" | "pre-game" => Some(ChatChannel::PreGame),
        "party" => Some(ChatChannel::Party),
        _ => None,
    }
}

/// Match a channel phrase at the start of `tokens`, returning the channel and token count.
fn chat_channel_at(tokens: &[String]) -> Option<(crate::models::ChatChannel, usize)> {
    if tokens.len() >= 2 {
        let low = strip_edge_punctuation(&tokens[0]).to_ascii_lowercase();
        let next = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        if let Some(ch) = chat_channel_pair(&format!("{low} {next}")) {
            return Some((ch, 2));
        }
    }
    let low = strip_edge_punctuation(&tokens[0]).to_ascii_lowercase();
    chat_channel_single(&low).map(|ch| (ch, 1))
}

/// A single removable filter (or the free-text portion) in a chat query string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatFilterPart {
    Channel(crate::models::ChatChannel),
    ExcludedChannel(crate::models::ChatChannel),
    Sender,
    OnlySelf,
    DateRange,
    Text,
}

/// Remove one filter component from a chat search string while keeping every other
/// filter phrase and keyword intact. Used by removable chips in the Chat Archive preview.
pub fn strip_chat_filter_part(input: &str, target: ChatFilterPart) -> String {
    let raw_tokens = split_query_tokens(input);
    let clauses = scan_chat_clauses(&raw_tokens);
    let mut kept: Vec<&str> = Vec::with_capacity(raw_tokens.len());

    for (ci, clause) in clauses.iter().enumerate() {
        let drop = match &clause.kind {
            ChatClauseKind::Negation => {
                let next = (ci + 1..clauses.len())
                    .find(|&j| !matches!(clauses[j].kind, ChatClauseKind::Negation));
                matches!(
                    (target, next.map(|j| &clauses[j].kind)),
                    (
                        ChatFilterPart::ExcludedChannel(ch),
                        Some(ChatClauseKind::Channel {
                            ch: found,
                            excluded: true
                        })
                    ) if *found == ch
                )
            }
            ChatClauseKind::Date(_) => target == ChatFilterPart::DateRange,
            ChatClauseKind::Sort(_) => false,
            ChatClauseKind::OnlySelf => target == ChatFilterPart::OnlySelf,
            ChatClauseKind::Sender(_) => target == ChatFilterPart::Sender,
            ChatClauseKind::Channel { ch, excluded } => {
                if *excluded {
                    target == ChatFilterPart::ExcludedChannel(*ch)
                } else {
                    target == ChatFilterPart::Channel(*ch)
                }
            }
            ChatClauseKind::Filler { low } => {
                target == ChatFilterPart::Text || matches!(low.as_str(), "in" | "about" | "where")
            }
            ChatClauseKind::Text(_) => target == ChatFilterPart::Text,
        };
        if !drop {
            kept.extend(
                raw_tokens[clause.start..clause.end]
                    .iter()
                    .map(String::as_str),
            );
        }
    }

    kept.join(" ")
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

fn parse_single_calendar_date(raw: &str) -> Option<(i32, u32, u32)> {
    use chrono::{Datelike, Local, NaiveDate};
    let s = raw
        .trim()
        .trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')'));
    if s.is_empty() {
        return None;
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(s, "%Y/%m/%d"))
    {
        return Some((d.year(), d.month(), d.day()));
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%d.%m.%Y") {
        return Some((d.year(), d.month(), d.day()));
    }
    let parts: Vec<&str> = s.split_whitespace().collect();
    let parse_month = |w: &str| -> Option<u32> {
        match w.to_ascii_lowercase().as_str() {
            "jan" | "january" => Some(1),
            "feb" | "february" => Some(2),
            "mar" | "march" => Some(3),
            "apr" | "april" => Some(4),
            "may" => Some(5),
            "jun" | "june" => Some(6),
            "jul" | "july" => Some(7),
            "aug" | "august" => Some(8),
            "sep" | "sept" | "september" => Some(9),
            "oct" | "october" => Some(10),
            "nov" | "november" => Some(11),
            "dec" | "december" => Some(12),
            _ => None,
        }
    };
    let cur_year = Local::now().year();
    match parts.as_slice() {
        [m, d] => {
            if let (Some(mo), Ok(day)) = (parse_month(m), d.parse::<u32>()) {
                return NaiveDate::from_ymd_opt(cur_year, mo, day)
                    .map(|nd| (nd.year(), nd.month(), nd.day()));
            }
            if let (Ok(day), Some(mo)) = (m.parse::<u32>(), parse_month(d)) {
                return NaiveDate::from_ymd_opt(cur_year, mo, day)
                    .map(|nd| (nd.year(), nd.month(), nd.day()));
            }
            None
        }
        [m, d, y] => {
            let year = y.parse::<i32>().ok()?;
            if let (Some(mo), Ok(day)) = (parse_month(m), d.parse::<u32>()) {
                return NaiveDate::from_ymd_opt(year, mo, day)
                    .map(|nd| (nd.year(), nd.month(), nd.day()));
            }
            if let (Ok(day), Some(mo)) = (m.parse::<u32>(), parse_month(d)) {
                return NaiveDate::from_ymd_opt(year, mo, day)
                    .map(|nd| (nd.year(), nd.month(), nd.day()));
            }
            None
        }
        _ => None,
    }
}

fn local_day_bounds(year: i32, month: u32, day: u32) -> Option<(i64, i64)> {
    use chrono::{Duration, Local, TimeZone};
    let start = Local
        .with_ymd_and_hms(year, month, day, 0, 0, 0)
        .earliest()?;
    let end = start + Duration::days(1) - Duration::seconds(1);
    Some((start.timestamp(), end.timestamp()))
}

fn parse_calendar_month(raw: &str) -> Option<(i32, u32)> {
    let s = raw.trim();
    if let Some((y, m)) = s.split_once('-')
        && y.len() == 4
        && let (Ok(year), Ok(month)) = (y.parse::<i32>(), m.parse::<u32>())
        && (1..=12).contains(&month)
    {
        return Some((year, month));
    }
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() == 2
        && let Ok(year) = parts[1].parse::<i32>()
        && (2020..=2100).contains(&year)
    {
        let mo = match parts[0].to_ascii_lowercase().as_str() {
            "jan" | "january" => Some(1),
            "feb" | "february" => Some(2),
            "mar" | "march" => Some(3),
            "apr" | "april" => Some(4),
            "may" => Some(5),
            "jun" | "june" => Some(6),
            "jul" | "july" => Some(7),
            "aug" | "august" => Some(8),
            "sep" | "sept" | "september" => Some(9),
            "oct" | "october" => Some(10),
            "nov" | "november" => Some(11),
            "dec" | "december" => Some(12),
            _ => None,
        }?;
        return Some((year, mo));
    }
    None
}

/// Parse user-typed custom dates or date ranges:
/// - Single day: `2026-12-15`, `15.12.2026`, `Dec 15`
/// - Range: `2026-12-01..2026-12-15`, `2026-12-01 to 2026-12-15`, `1.12.2026 - 15.12.2026`
/// - Open-ended: `since 2026-12-01`, `after 2026-12-01`, `before 2026-12-15`, `until 2026-12-15`
/// - Whole month: `2026-12`, `Dec 2026`
pub fn parse_custom_date_input(raw: &str) -> Option<DateFilter> {
    use chrono::{Duration, Local, TimeZone};
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let low = trimmed.to_ascii_lowercase();
    if let Some(cal) = match low.as_str() {
        "today" => calendar_date_range("today"),
        "yesterday" => calendar_date_range("yesterday"),
        "this week" => calendar_date_range("this_week"),
        "last weekend" => calendar_date_range("last_weekend"),
        "this month" => calendar_date_range("this_month"),
        _ => None,
    } {
        return Some(cal);
    }

    for prefix in ["since ", "after ", "from ", ">=", ">"] {
        if let Some(rest) = low.strip_prefix(prefix)
            && !rest.contains(" to ")
            && !rest.contains("..")
            && let Some((y, m, d)) = parse_single_calendar_date(rest)
            && let Some((start, _)) = local_day_bounds(y, m, d)
        {
            return Some(DateFilter::Range {
                start,
                end: Local::now().timestamp() + 86_400,
                label: format!("Since {y:04}-{m:02}-{d:02}"),
            });
        }
    }
    for prefix in ["before ", "until ", "<=", "<"] {
        if let Some(rest) = low.strip_prefix(prefix)
            && let Some((y, m, d)) = parse_single_calendar_date(rest)
            && let Some((_, end)) = local_day_bounds(y, m, d)
        {
            return Some(DateFilter::Range {
                start: 0,
                end,
                label: format!("Until {y:04}-{m:02}-{d:02}"),
            });
        }
    }

    let range_pair = trimmed
        .split_once("..")
        .or_else(|| {
            let idx = low.find(" to ")?;
            Some((&trimmed[..idx], &trimmed[idx + 4..]))
        })
        .or_else(|| trimmed.split_once(" - "));
    if let Some((a_raw, b_raw)) = range_pair {
        let a_clean = a_raw
            .trim()
            .strip_prefix("from ")
            .or_else(|| a_raw.trim().strip_prefix("FROM "))
            .unwrap_or(a_raw.trim());
        if let (Some((y1, m1, d1)), Some((y2, m2, d2))) = (
            parse_single_calendar_date(a_clean),
            parse_single_calendar_date(b_raw),
        ) && let (Some((s1, e1)), Some((s2, e2))) =
            (local_day_bounds(y1, m1, d1), local_day_bounds(y2, m2, d2))
        {
            let (start, end, l1, l2) = if s1 <= s2 {
                (
                    s1,
                    e2,
                    format!("{y1:04}-{m1:02}-{d1:02}"),
                    format!("{y2:04}-{m2:02}-{d2:02}"),
                )
            } else {
                (
                    s2,
                    e1,
                    format!("{y2:04}-{m2:02}-{d2:02}"),
                    format!("{y1:04}-{m1:02}-{d1:02}"),
                )
            };
            return Some(DateFilter::Range {
                start,
                end,
                label: format!("{l1} – {l2}"),
            });
        }
    }

    if let Some((y, m)) = parse_calendar_month(trimmed) {
        let start = Local.with_ymd_and_hms(y, m, 1, 0, 0, 0).earliest()?;
        let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
        let next_start = Local.with_ymd_and_hms(ny, nm, 1, 0, 0, 0).earliest()?;
        return Some(DateFilter::Range {
            start: start.timestamp(),
            end: (next_start - Duration::seconds(1)).timestamp(),
            label: format!("{y:04}-{m:02}"),
        });
    }

    if let Some((y, m, d)) = parse_single_calendar_date(trimmed)
        && let Some((start, end)) = local_day_bounds(y, m, d)
    {
        return Some(DateFilter::Range {
            start,
            end,
            label: format!("{y:04}-{m:02}-{d:02}"),
        });
    }

    None
}

fn calendar_date_range(kind: &str) -> Option<DateFilter> {
    use chrono::{Datelike, Duration, Local, TimeZone};
    let now = Local::now();
    let today_start = Local
        .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
        .single()?;
    match kind {
        "today" => Some(DateFilter::Range {
            start: today_start.timestamp(),
            end: now.timestamp() + 60,
            label: "Today".to_string(),
        }),
        "yesterday" => {
            let y_start = today_start - Duration::days(1);
            Some(DateFilter::Range {
                start: y_start.timestamp(),
                end: today_start.timestamp() - 1,
                label: "Yesterday".to_string(),
            })
        }
        "this_week" => {
            let days_from_mon = now.weekday().num_days_from_monday() as i64;
            let start = today_start - Duration::days(days_from_mon);
            Some(DateFilter::Range {
                start: start.timestamp(),
                end: now.timestamp() + 60,
                label: "This week".to_string(),
            })
        }
        "last_weekend" => {
            let days_from_mon = now.weekday().num_days_from_monday() as i64;
            // Previous Saturday 00:00 through Sunday 23:59:59
            let this_mon = today_start - Duration::days(days_from_mon);
            let sat = this_mon - Duration::days(2);
            let end = this_mon - Duration::seconds(1);
            Some(DateFilter::Range {
                start: sat.timestamp(),
                end: end.timestamp(),
                label: "Last weekend".to_string(),
            })
        }
        "this_month" => {
            let start = Local
                .with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
                .single()?;
            Some(DateFilter::Range {
                start: start.timestamp(),
                end: now.timestamp() + 60,
                label: "This month".to_string(),
            })
        }
        _ => None,
    }
}

fn parse_date_phrase(tokens: &[String]) -> Option<(DateFilter, usize)> {
    let w0 = strip_edge_punctuation(&tokens[0]).to_ascii_lowercase();
    if w0 == "today" {
        return Some((
            calendar_date_range("today").unwrap_or(DateFilter::LastDays(1)),
            1,
        ));
    }
    if w0 == "24h" {
        return Some((DateFilter::LastDays(1), 1));
    }
    if w0 == "yesterday" {
        return Some((
            calendar_date_range("yesterday").unwrap_or(DateFilter::LastDays(2)),
            1,
        ));
    }
    if matches!(w0.as_str(), "last" | "past" | "this") && tokens.len() >= 2 {
        let w1 = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        if w1 == "weekend" {
            return Some((
                calendar_date_range("last_weekend").unwrap_or(DateFilter::LastDays(7)),
                2,
            ));
        }
        if w1 == "24h" || w1 == "day" {
            return Some((DateFilter::LastDays(1), 2));
        }
        if w1 == "week" {
            if w0 == "this" {
                return Some((
                    calendar_date_range("this_week").unwrap_or(DateFilter::LastDays(7)),
                    2,
                ));
            }
            return Some((DateFilter::LastDays(7), 2));
        }
        if w1 == "month" {
            if w0 == "this" {
                return Some((
                    calendar_date_range("this_month").unwrap_or(DateFilter::LastDays(30)),
                    2,
                ));
            }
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
            if matches!(w2.as_str(), "m" | "month" | "months") {
                return Some((DateFilter::LastDays(n.saturating_mul(30).max(1)), 3));
            }
            if matches!(w2.as_str(), "h" | "hour" | "hours") {
                return Some((DateFilter::LastDays(n.div_ceil(24).max(1)), 3));
            }
        }
    }
    if tokens.len() >= 2 && matches!(w0.as_str(), "since" | "after" | "before" | "until") {
        let two = format!("{} {}", tokens[0], tokens[1]);
        if let Some(df) = parse_custom_date_input(&two) {
            return Some((df, 2));
        }
    }
    if tokens.len() >= 3 && strip_edge_punctuation(&tokens[1]).eq_ignore_ascii_case("to") {
        let three = format!("{} to {}", tokens[0], tokens[2]);
        if let Some(df) = parse_custom_date_input(&three) {
            return Some((df, 3));
        }
    }
    if let Some(df) = parse_custom_date_input(&tokens[0]) {
        return Some((df, 1));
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
        "acs" => Some(NumericMetric::Acs),
        "hs" | "hs%" | "headshot" | "headshots" => Some(NumericMetric::HsPct),
        "adr" => Some(NumericMetric::Adr),
        "fb" | "fbs" => Some(NumericMetric::FirstBloods),
        "ace" | "aces" => Some(NumericMetric::Aces),
        "min" | "mins" | "minute" | "minutes" => Some(NumericMetric::DurationMins),
        "diff" | "round" | "rounds" => Some(NumericMetric::ScoreDiff),
        _ => None,
    }
}

fn parse_symbolic_cmp(raw: &str) -> Option<CmpOp> {
    let s = raw.trim().trim_end_matches('%');
    if let Some(rest) = s.strip_prefix(">=")
        && let Ok(v) = rest.parse::<f64>()
    {
        return Some(CmpOp::Gte(v));
    }
    if let Some(rest) = s.strip_prefix("<=")
        && let Ok(v) = rest.parse::<f64>()
    {
        return Some(CmpOp::Lte(v));
    }
    if let Some(rest) = s.strip_prefix('>')
        && let Ok(v) = rest.parse::<f64>()
    {
        return Some(CmpOp::Gt(v));
    }
    if let Some(rest) = s.strip_prefix('<')
        && let Ok(v) = rest.parse::<f64>()
    {
        return Some(CmpOp::Lt(v));
    }
    if let Some(rest) = s.strip_prefix('=')
        && let Ok(v) = rest.parse::<f64>()
    {
        return Some(CmpOp::Eq(v));
    }
    if let Some((a, b)) = s.split_once('-')
        && !a.is_empty()
        && let (Ok(lo), Ok(hi)) = (a.parse::<f64>(), b.parse::<f64>())
    {
        return Some(CmpOp::Between(lo.min(hi), lo.max(hi)));
    }
    None
}

fn parse_number_plus(raw: &str) -> Option<(f64, bool)> {
    let s = strip_edge_punctuation(raw).trim_end_matches('%');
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

    // Qualitative RR shortcuts: "positive rr", "negative rr"
    if tokens.len() >= 2 {
        let w1 = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        if w1 == "rr" {
            if matches!(w0.as_str(), "positive" | "gained" | "gain") {
                return Some((
                    FilterRule::Numeric {
                        metric: NumericMetric::Rr,
                        op: CmpOp::Gt(0.0),
                    },
                    2,
                ));
            }
            if matches!(w0.as_str(), "negative" | "lost" | "loss") {
                return Some((
                    FilterRule::Numeric {
                        metric: NumericMetric::Rr,
                        op: CmpOp::Lt(0.0),
                    },
                    2,
                ));
            }
        }
    }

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

    // Pattern 0: Symbolic ">30% hs", ">=25 kills", "<10 deaths", "15-25 kills"
    if tokens.len() >= 2
        && let Some(op) = parse_symbolic_cmp(&tokens[0])
    {
        let w1 = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        if let Some(metric) = parse_metric_word(&w1) {
            return Some((FilterRule::Numeric { metric, op }, 2));
        }
    }

    // Pattern 0b: "between 15 and 25 kills"
    if tokens.len() >= 5 && w0 == "between" {
        let w2 = strip_edge_punctuation(&tokens[2]).to_ascii_lowercase();
        let w4 = strip_edge_punctuation(&tokens[4]).to_ascii_lowercase();
        if matches!(w2.as_str(), "and" | "to")
            && let (Some((lo, _)), Some((hi, _)), Some(metric)) = (
                parse_number_plus(&tokens[1]),
                parse_number_plus(&tokens[3]),
                parse_metric_word(&w4),
            )
        {
            return Some((
                FilterRule::Numeric {
                    metric,
                    op: CmpOp::Between(lo.min(hi), lo.max(hi)),
                },
                5,
            ));
        }
    }

    // Pattern A: "20+ kills", "1.5+ kd", "0 deaths", "20 kills"
    if tokens.len() >= 2
        && let Some((val, is_plus)) = parse_number_plus(&tokens[0])
    {
        let w1 = strip_edge_punctuation(&tokens[1]).to_ascii_lowercase();
        if let Some(metric) = parse_metric_word(&w1) {
            let op = if !is_plus && val == 0.0 && metric == NumericMetric::Deaths {
                CmpOp::Eq(0.0)
            } else {
                CmpOp::Gte(val)
            };
            return Some((FilterRule::Numeric { metric, op }, 2));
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
    if a.is_ascii() && b.is_ascii() && a.len() <= 32 && b.len() <= 32 {
        let ab = a.as_bytes();
        let bb = b.as_bytes();
        let m = ab.len();
        let n = bb.len();
        if m == 0 {
            return n;
        }
        if n == 0 {
            return m;
        }
        let mut prev2 = [0usize; 33];
        let mut prev1 = [0usize; 33];
        let mut curr = [0usize; 33];
        for (j, cell) in prev1.iter_mut().take(n + 1).enumerate() {
            *cell = j;
        }
        for i in 1..=m {
            curr[0] = i;
            for j in 1..=n {
                let cost = usize::from(ab[i - 1] != bb[j - 1]);
                let mut best = (prev1[j] + 1).min(curr[j - 1] + 1).min(prev1[j - 1] + cost);
                if i > 1 && j > 1 && ab[i - 1] == bb[j - 2] && ab[i - 2] == bb[j - 1] {
                    best = best.min(prev2[j - 2] + 1);
                }
                curr[j] = best;
            }
            prev2[..=n].copy_from_slice(&prev1[..=n]);
            prev1[..=n].copy_from_slice(&curr[..=n]);
        }
        return prev1[n];
    }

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

enum DictSlice {
    Static(&'static [(&'static str, &'static str, &'static str)]),
    Dynamic(Vec<(String, String, String)>),
}

impl DictSlice {
    fn iter(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        let (s, d) = match self {
            Self::Static(slice) => (*slice, [].as_slice()),
            Self::Dynamic(vec) => ([].as_slice(), vec.as_slice()),
        };
        s.iter().copied().chain(
            d.iter()
                .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str())),
        )
    }
}

fn normalize_alnum_lower(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

const FALLBACK_MAPS: &[(&str, &str, &str)] = &[
    ("/game/maps/ascent/ascent", "Ascent", "ascent"),
    ("/game/maps/duality/duality", "Bind", "bind"),
    ("/game/maps/foxtrot/foxtrot", "Breeze", "breeze"),
    ("/game/maps/canyon/canyon", "Fracture", "fracture"),
    ("/game/maps/triad/triad", "Haven", "haven"),
    ("/game/maps/port/port", "Icebox", "icebox"),
    ("/game/maps/jam/jam", "Lotus", "lotus"),
    ("/game/maps/pitt/pitt", "Pearl", "pearl"),
    ("/game/maps/bonsai/bonsai", "Split", "split"),
    ("/game/maps/juliett/juliett", "Sunset", "sunset"),
    ("/game/maps/infinity/infinity", "Abyss", "abyss"),
    ("/game/maps/rook/rook", "Corrode", "corrode"),
];

const FALLBACK_AGENTS: &[(&str, &str, &str)] = &[
    ("add6443a-41bd-e414-f6ad-e58d267f4e95", "Jett", "jett"),
    ("a3bfb853-43b2-7238-a4f1-ad90e9e46bcc", "Reyna", "reyna"),
    ("8e253930-4c05-31dd-1b6c-968525494517", "Omen", "omen"),
    ("569fdd95-4d10-43ab-ca70-79becc718b46", "Sage", "sage"),
    ("320b2a48-4d9b-a075-30f1-1f93a9b638fa", "Sova", "sova"),
    ("117ed9e3-49f3-6512-3ccf-0cada7e3823b", "Cypher", "cypher"),
    ("f94c3b30-42be-e959-889c-5aa313dba261", "Raze", "raze"),
    ("22697a3d-45bf-8dd7-4fec-84a9e28c69d7", "Chamber", "chamber"),
    ("707eab51-4836-f488-046a-cda6bf494859", "Viper", "viper"),
    ("6f2a04ca-43e0-be17-7f36-b3908627744d", "Skye", "skye"),
    (
        "9f0d8ba9-4140-b941-57d3-a7ad57c6b417",
        "Brimstone",
        "brimstone",
    ),
    ("eb93336a-449b-9c1b-0a54-a891f7921d69", "Phoenix", "phoenix"),
    ("5f8d3a7f-467b-97f3-062c-13acf203c006", "Breach", "breach"),
    ("1e58de9c-4950-5125-93e9-a0aee9f98746", "Killjoy", "killjoy"),
    ("7f94d92c-4234-0a36-9646-3a87eb8b5c89", "Yoru", "yoru"),
    ("41fb69c1-4189-7b37-f117-bcaf1e96f1bf", "Astra", "astra"),
    ("601dbbe7-43ce-be57-2a40-4abd24953621", "KAY/O", "kayo"),
    ("bb2a4828-46eb-8cd1-e765-15848195d751", "Neon", "neon"),
    ("dade69b4-4f5a-8528-247b-219e5a1facd6", "Fade", "fade"),
    ("95b78ed7-4637-86d9-7e41-71ba8c293152", "Harbor", "harbor"),
    ("e370fa57-4757-3604-3648-499e1f642d3f", "Gekko", "gekko"),
    (
        "cc8b64c8-4b25-4ff9-6e7f-37b4da43d235",
        "Deadlock",
        "deadlock",
    ),
    ("0e38b510-41a8-5780-5e8f-568b2a4f2d6c", "Iso", "iso"),
    ("1dbf2edd-4729-0984-3115-daa5eed44993", "Clove", "clove"),
    ("efba5359-4016-a1e5-7626-b1ae76895940", "Vyse", "vyse"),
    ("b444168c-4e35-8076-db47-ef9bf368f384", "Tejo", "tejo"),
    ("df1cb487-4902-002e-5c17-d28e83e78588", "Waylay", "waylay"),
];

fn build_name_dictionary<'a>(
    entries: impl Iterator<Item = (&'a String, &'a str)>,
    fallback: &'static [(&'static str, &'static str, &'static str)],
) -> DictSlice {
    let out: Vec<(String, String, String)> = entries
        .filter(|(_, name)| !name.is_empty())
        .map(|(id, name)| {
            (
                id.to_ascii_lowercase(),
                name.to_string(),
                normalize_alnum_lower(name),
            )
        })
        .collect();
    if out.is_empty() {
        DictSlice::Static(fallback)
    } else {
        DictSlice::Dynamic(out)
    }
}

/// Build dynamic map lookup table `(id, display_name, norm)` from `StaticCatalog`, with zero-alloc
/// built-in fallbacks when the catalog has not been hydrated yet.
fn build_map_dictionary(catalog: &StaticCatalog) -> DictSlice {
    build_name_dictionary(
        catalog
            .maps_by_url
            .iter()
            .map(|(url, a)| (url, a.display_name.as_str())),
        FALLBACK_MAPS,
    )
}

/// Build dynamic agent lookup table `(uuid, display_name, norm)` from `StaticCatalog`, with
/// zero-alloc built-in fallbacks when the catalog has not been hydrated yet.
fn build_agent_dictionary(catalog: &StaticCatalog) -> DictSlice {
    build_name_dictionary(
        catalog
            .agents
            .iter()
            .map(|(uuid, a)| (uuid, a.display_name.as_str())),
        FALLBACK_AGENTS,
    )
}

fn match_dictionary(token_low: &str, entries: &DictSlice) -> Option<(String, String)> {
    // Pass 1: exact normalized match (also handles "kayo" -> "KAY/O")
    let norm_in: Cow<'_, str> = if token_low.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Cow::Borrowed(token_low)
    } else {
        Cow::Owned(
            token_low
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect(),
        )
    };
    if norm_in.len() < 3 {
        return None;
    }
    for (id, label, norm_label) in entries.iter() {
        if norm_in.as_ref() == norm_label {
            return Some((id.to_owned(), label.to_owned()));
        }
    }
    // Pass 2: typo-tolerant Damerau-Levenshtein match (min 4 chars)
    if norm_in.len() < 4 {
        return None;
    }
    let mut best: Option<(usize, &str, &str)> = None;
    for (id, label, norm_label) in entries.iter() {
        if norm_label.len() < 4 {
            continue;
        }
        let max_dist = if norm_label.len() >= 6 { 2 } else { 1 };
        if norm_in.len().abs_diff(norm_label.len()) > max_dist {
            continue;
        }
        let d = damerau_levenshtein(&norm_in, norm_label);
        if d <= max_dist && best.is_none_or(|(bd, _, _)| d < bd) {
            best = Some((d, id, label));
        }
    }
    best.map(|(_, id, label)| (id.to_owned(), label.to_owned()))
}

/// A zero-typing 1-click preset filter lens shown in Match History when no filters are active.
#[derive(Debug, Clone, PartialEq)]
pub struct SmartLens {
    pub id: &'static str,
    pub label: &'static str,
    pub rule: FilterRule,
}

/// Curated 1-click lenses covering ~90% of everyday VALORANT match history workflows with zero typing.
pub fn smart_history_lenses() -> Vec<SmartLens> {
    vec![
        SmartLens {
            id: "today",
            label: "Today",
            rule: FilterRule::Date(DateFilter::LastDays(1)),
        },
        SmartLens {
            id: "ranked",
            label: "Ranked",
            rule: FilterRule::Queue {
                op: SetOp::IsAnyOf,
                queue_ids: vec!["competitive".into()],
                labels: vec!["Competitive".into()],
            },
        },
        SmartLens {
            id: "wins",
            label: "Wins",
            rule: FilterRule::Outcome {
                op: SetOp::IsAnyOf,
                outcomes: vec![MatchOutcome::Win],
            },
        },
        SmartLens {
            id: "stack",
            label: "With Stack",
            rule: FilterRule::Party {
                op: SetOp::IsAnyOf,
                buckets: vec![PartyBucket::AnyStack],
            },
        },
        SmartLens {
            id: "close",
            label: "Close Games",
            rule: FilterRule::Numeric {
                metric: NumericMetric::ScoreDiff,
                op: CmpOp::Lte(2.0),
            },
        },
        SmartLens {
            id: "flagged",
            label: "Flagged",
            rule: FilterRule::Dodge(DodgeFilter::AnyDodged),
        },
    ]
}

/// A Linear/Raycast-style "Type-to-Snap" structured completion that turns a partial word in the
/// search bar directly into a typed `FilterRule` chip (or `HistorySort`) with an optional live count.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedCompletion {
    pub key: String,
    pub prefix: &'static str,
    pub label: String,
    pub count: Option<usize>,
    pub rule: Option<FilterRule>,
    pub sort: Option<HistorySort>,
}

/// Remove the trailing word being completed from `input` after snapping a `TypedCompletion` into
/// structured chips, cleaning up any trailing dangling preposition (`on`, `with`, `against`, …).
pub fn strip_trailing_query_token(input: &str) -> String {
    let mut tokens = split_query_tokens(input);
    tokens.pop();
    while let Some(last) = tokens.last() {
        let low = strip_edge_punctuation(last).to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "on" | "in" | "at" | "as" | "with" | "against" | "vs" | "versus" | "and" | "or"
        ) {
            tokens.pop();
        } else {
            break;
        }
    }
    tokens.join(" ")
}

/// Produce schema-driven, typed pill completions for the trailing token the user is typing
/// (e.g. `"asc"` -> `[Map: Ascent · 14]`, `"jet"` -> `[My Agent: Jett · 11]` / `[Enemy: Jett]`,
/// `"20"` -> `[Kills >= 20]` / `[Deaths <= 20]` / `[RR >= +20]`), respecting live match privacy.
pub fn suggest_typed_completions(
    input: &str,
    domains: &HistoryDomains,
    catalog: &StaticCatalog,
    matches: &[RecordedMatch],
    masks_match: impl Fn(&str) -> bool,
) -> Vec<TypedCompletion> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let tokens = split_query_tokens(trimmed);
    let Some(last_raw) = tokens.last() else {
        return Vec::new();
    };
    let last_clean = strip_edge_punctuation(last_raw);
    let low = crate::fold_search(last_clean);
    if low.len() < 2 && !low.chars().all(|c| c.is_ascii_digit()) {
        return Vec::new();
    }

    let mut out: Vec<TypedCompletion> = Vec::new();
    let maps = build_map_dictionary(catalog);
    let agents = build_agent_dictionary(catalog);

    // 1. Numeric token ("20", "25+", "1.5", "30%"): propose typed metric pills immediately.
    let num_str = low
        .trim_start_matches(['>', '<', '=', '+'])
        .trim_end_matches(['+', '%']);
    if !num_str.is_empty()
        && let Ok(val) = num_str.parse::<f64>()
        && val.is_finite()
        && val >= 0.0
    {
        if low.ends_with('%') {
            out.push(TypedCompletion {
                key: format!("snap-hs-{val}"),
                prefix: "HS%",
                label: format!(">= {val:.0}%"),
                count: None,
                rule: Some(FilterRule::Numeric {
                    metric: NumericMetric::HsPct,
                    op: CmpOp::Gte(val),
                }),
                sort: None,
            });
        } else if num_str.contains('.') || val <= 5.0 {
            out.push(TypedCompletion {
                key: format!("snap-kd-{val}"),
                prefix: "K/D",
                label: format!(">= {val:.2}"),
                count: None,
                rule: Some(FilterRule::Numeric {
                    metric: NumericMetric::Kd,
                    op: CmpOp::Gte(val),
                }),
                sort: None,
            });
        }
        if (1.0..=60.0).contains(&val) && val.fract() == 0.0 {
            out.push(TypedCompletion {
                key: format!("snap-kills-{val}"),
                prefix: "Kills",
                label: format!(">= {val:.0}"),
                count: None,
                rule: Some(FilterRule::Numeric {
                    metric: NumericMetric::Kills,
                    op: CmpOp::Gte(val),
                }),
                sort: None,
            });
            out.push(TypedCompletion {
                key: format!("snap-deaths-{val}"),
                prefix: "Deaths",
                label: format!("<= {val:.0}"),
                count: None,
                rule: Some(FilterRule::Numeric {
                    metric: NumericMetric::Deaths,
                    op: CmpOp::Lte(val),
                }),
                sort: None,
            });
            out.push(TypedCompletion {
                key: format!("snap-rr-{val}"),
                prefix: "RR",
                label: format!(">= +{val:.0}"),
                count: None,
                rule: Some(FilterRule::Numeric {
                    metric: NumericMetric::Rr,
                    op: CmpOp::Gte(val),
                }),
                sort: None,
            });
        }
        if (100.0..=600.0).contains(&val) && val.fract() == 0.0 {
            out.push(TypedCompletion {
                key: format!("snap-acs-{val}"),
                prefix: "ACS",
                label: format!(">= {val:.0}"),
                count: None,
                rule: Some(FilterRule::Numeric {
                    metric: NumericMetric::Acs,
                    op: CmpOp::Gte(val),
                }),
                sort: None,
            });
        }
        out.truncate(5);
        return out;
    }

    // 2. Maps (prefix match, ordered by live match count desc)
    let mut map_hits: Vec<(&str, &str, Option<usize>)> = maps
        .iter()
        .filter(|(_, _, low_label)| low_label.starts_with(&low))
        .map(|(id, label, _)| {
            let rule = FilterRule::Map {
                op: SetOp::IsAnyOf,
                map_ids: vec![id.to_string()],
                labels: vec![label.to_string()],
            };
            (id, label, domains.count_for_rule(&rule))
        })
        .collect();
    map_hits.sort_by_key(|a| std::cmp::Reverse(a.2.unwrap_or(0)));
    for (id, label, count) in map_hits.into_iter().take(2) {
        out.push(TypedCompletion {
            key: format!("snap-map-{label}"),
            prefix: "Map",
            label: label.to_string(),
            count,
            rule: Some(FilterRule::Map {
                op: SetOp::IsAnyOf,
                map_ids: vec![id.to_string()],
                labels: vec![label.to_string()],
            }),
            sort: None,
        });
    }

    // 3. Agents (explicit disambiguation: My Agent vs Enemy Agent)
    let mut agent_hits: Vec<(&str, &str, Option<usize>)> = agents
        .iter()
        .filter(|(_, _, low_label)| low_label.starts_with(&low))
        .map(|(id, label, _)| {
            let rule = FilterRule::Agent {
                relation: AgentRelation::Me,
                op: SetOp::IsAnyOf,
                agent_ids: vec![id.to_string()],
                labels: vec![label.to_string()],
            };
            (id, label, domains.count_for_rule(&rule))
        })
        .collect();
    agent_hits.sort_by_key(|a| std::cmp::Reverse(a.2.unwrap_or(0)));
    if let Some((id, label, count)) = agent_hits.into_iter().next() {
        out.push(TypedCompletion {
            key: format!("snap-agent-me-{label}"),
            prefix: "My Agent",
            label: label.to_string(),
            count,
            rule: Some(FilterRule::Agent {
                relation: AgentRelation::Me,
                op: SetOp::IsAnyOf,
                agent_ids: vec![id.to_string()],
                labels: vec![label.to_string()],
            }),
            sort: None,
        });
        out.push(TypedCompletion {
            key: format!("snap-agent-enemy-{label}"),
            prefix: "Enemy",
            label: label.to_string(),
            count: None,
            rule: Some(FilterRule::Agent {
                relation: AgentRelation::Enemy,
                op: SetOp::IsAnyOf,
                agent_ids: vec![id.to_string()],
                labels: vec![label.to_string()],
            }),
            sort: None,
        });
    }

    // 4. Queues, Outcomes, Parties, Dates, Dodge, Overtime, Sorts
    for (kw, qid, label) in [
        ("ranked", "competitive", "Competitive"),
        ("competitive", "competitive", "Competitive"),
        ("unrated", "unrated", "Unrated"),
        ("swiftplay", "swiftplay", "Swiftplay"),
        ("deathmatch", "deathmatch", "Deathmatch"),
        ("premier", "premier", "Premier"),
    ] {
        if kw.starts_with(&low) && !out.iter().any(|c| c.prefix == "Queue" && c.label == label) {
            let rule = FilterRule::Queue {
                op: SetOp::IsAnyOf,
                queue_ids: vec![qid.to_string()],
                labels: vec![label.to_string()],
            };
            out.push(TypedCompletion {
                key: format!("snap-queue-{qid}"),
                prefix: "Queue",
                label: label.to_string(),
                count: domains.count_for_rule(&rule),
                rule: Some(rule),
                sort: None,
            });
        }
    }

    for (kw, outcome, label) in [
        ("wins", MatchOutcome::Win, "Win"),
        ("losses", MatchOutcome::Loss, "Loss"),
        ("draws", MatchOutcome::Draw, "Draw"),
    ] {
        if kw.starts_with(&low) {
            let rule = FilterRule::Outcome {
                op: SetOp::IsAnyOf,
                outcomes: vec![outcome],
            };
            out.push(TypedCompletion {
                key: format!("snap-outcome-{label}"),
                prefix: "Outcome",
                label: label.to_string(),
                count: domains.count_for_rule(&rule),
                rule: Some(rule),
                sort: None,
            });
        }
    }

    for (kw, bucket) in [
        ("solo", PartyBucket::Solo),
        ("duo", PartyBucket::Duo),
        ("trio", PartyBucket::Trio),
        ("stack", PartyBucket::AnyStack),
        ("5stack", PartyBucket::FiveStack),
    ] {
        if kw.starts_with(&low) {
            out.push(TypedCompletion {
                key: format!("snap-party-{kw}"),
                prefix: "Party",
                label: bucket.label().to_string(),
                count: None,
                rule: Some(FilterRule::Party {
                    op: SetOp::IsAnyOf,
                    buckets: vec![bucket],
                }),
                sort: None,
            });
        }
    }

    for (kw, days, label) in [
        ("today", 1u32, "Last 24h"),
        ("last", 7u32, "Last 7 days"),
        ("week", 7u32, "Last 7 days"),
        ("month", 30u32, "Last 30 days"),
    ] {
        if kw.starts_with(&low) && !out.iter().any(|c| c.prefix == "Date" && c.label == label) {
            out.push(TypedCompletion {
                key: format!("snap-date-{days}"),
                prefix: "Date",
                label: label.to_string(),
                count: None,
                rule: Some(FilterRule::Date(DateFilter::LastDays(days))),
                sort: None,
            });
        }
    }

    if "overtime".starts_with(&low) || low == "ot" {
        out.push(TypedCompletion {
            key: "snap-ot".into(),
            prefix: "Match",
            label: "Overtime".into(),
            count: None,
            rule: Some(FilterRule::Overtime(true)),
            sort: None,
        });
    }

    if "flagged".starts_with(&low) || "dodged".starts_with(&low) {
        out.push(TypedCompletion {
            key: "snap-dodge".into(),
            prefix: "Dodge List",
            label: "Flagged player".into(),
            count: None,
            rule: Some(FilterRule::Dodge(DodgeFilter::AnyDodged)),
            sort: None,
        });
    }

    for (kw, sort) in [
        ("best", HistorySort::Kd),
        ("worst", HistorySort::WorstKd),
        ("highest", HistorySort::Kills),
        ("lowest", HistorySort::LowestRr),
        ("oldest", HistorySort::Oldest),
    ] {
        if kw.starts_with(&low) {
            out.push(TypedCompletion {
                key: format!("snap-sort-{sort:?}"),
                prefix: "Sort",
                label: sort.label().to_string(),
                count: None,
                rule: None,
                sort: Some(sort),
            });
        }
    }

    // 5. Acts / Seasons from live domains
    for season_id in &domains.seasons {
        let label = catalog.season_name(season_id).unwrap_or(season_id.as_str());
        if label.to_ascii_lowercase().contains(&low)
            || season_id.to_ascii_lowercase().starts_with(&low)
            || "act".starts_with(&low)
            || "season".starts_with(&low)
        {
            let rule = FilterRule::Season {
                op: SetOp::IsAnyOf,
                season_ids: vec![season_id.clone()],
                labels: vec![label.to_string()],
            };
            out.push(TypedCompletion {
                key: format!("snap-season-{season_id}"),
                prefix: "Act",
                label: label.to_string(),
                count: domains.count_for_rule(&rule),
                rule: Some(rule),
                sort: None,
            });
            if out.iter().filter(|c| c.prefix == "Act").count() >= 3 {
                break;
            }
        }
    }

    // 5b. Custom date token (e.g. "2026-12-15", "2026-12", "15.12.2026", "2026-12-01..2026-12-15")
    if let Some(df) = parse_custom_date_input(last_raw) {
        out.push(TypedCompletion {
            key: format!("snap-custom-date-{}", df.label()),
            prefix: "Date",
            label: df.label(),
            count: None,
            rule: Some(FilterRule::Date(df)),
            sort: None,
        });
    }

    // 6. Servers from live domains
    for server in &domains.servers {
        if server.to_ascii_lowercase().starts_with(&low) {
            let rule = FilterRule::Server {
                op: SetOp::IsAnyOf,
                servers: vec![server.clone()],
            };
            out.push(TypedCompletion {
                key: format!("snap-server-{server}"),
                prefix: "Server",
                label: server.clone(),
                count: domains.count_for_rule(&rule),
                rule: Some(rule),
                sort: None,
            });
            break;
        }
    }

    // 6. Players from recorded matches (strictly respecting Streamer Mode!)
    let mut seen_players = std::collections::HashSet::new();
    for m in matches {
        for p in &m.players {
            if p.is_self || (masks_match(&m.match_id) && p.incognito != Some(false)) {
                continue;
            }
            let Some(rid) = p.riot_id.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let rid_low = crate::fold_search(rid);
            if rid_low.starts_with(&low) && seen_players.insert(rid_low) {
                out.push(TypedCompletion {
                    key: format!("snap-player-{rid}"),
                    prefix: "Player",
                    label: rid.to_string(),
                    count: None,
                    rule: Some(FilterRule::Player {
                        relation: PlayerRelation::Any,
                        query: rid.to_string(),
                    }),
                    sort: None,
                });
                if seen_players.len() >= 2 {
                    break;
                }
            }
        }
        if seen_players.len() >= 2 {
            break;
        }
    }

    out.truncate(6);
    out
}

/// An autocomplete or history-derived search suggestion shown below the Match History search bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSuggestion {
    pub label: String,
    pub query: String,
    pub category: &'static str,
}

/// Generate English-only autocomplete & personalized suggestions from the user's own Match History
/// and dynamic `StaticCatalog` (maps & agents), respecting live match privacy.
pub fn suggest_history_queries(
    input: &str,
    matches: &[RecordedMatch],
    catalog: &StaticCatalog,
    masks_match: impl Fn(&str) -> bool,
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
            if let Some((_, name, _)) = maps.iter().find(|(id, label, _)| {
                id.eq_ignore_ascii_case(&m.map_id) || label.eq_ignore_ascii_case(&m.map_id)
            }) {
                *map_counts.entry(name).or_insert(0) += 1;
            }
            if let Some((_, name, _)) = agents.iter().find(|(id, label, _)| {
                id.eq_ignore_ascii_case(&m.self_agent_id)
                    || label.eq_ignore_ascii_case(&m.self_agent_id)
            }) {
                *agent_counts.entry(name).or_insert(0) += 1;
            }
            for p in &m.players {
                if p.is_self || !team_is_ally(p.team, m.self_team, m.is_ffa) {
                    continue;
                }
                if masks_match(&m.match_id) && p.incognito.unwrap_or(true) {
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

        // Fill remaining slots up to 5 with diverse English examples. Skip any example whose
        // two-word lead-in already appears (so we never show two "ranked wins on ..." chips).
        let family = |q: &str| {
            q.to_ascii_lowercase()
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        };
        for example in [
            "my best kd this month",
            "duo games with 1.5+ kd",
            "overtime matches",
            "ranked wins on Haven with 20+ kills",
            "worst kd in the last 7 days",
        ] {
            if out.len() >= 5 {
                break;
            }
            let ex_low = example.to_ascii_lowercase();
            let ex_family = family(example);
            let overlaps = out.iter().any(|s| {
                let q_low = s.query.to_ascii_lowercase();
                q_low == ex_low
                    || q_low.starts_with(&format!("{ex_low} "))
                    || ex_low.starts_with(&format!("{q_low} "))
                    || family(&s.query) == ex_family
            });
            if !overlaps {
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

    for (_, name, n_low) in maps.iter() {
        if n_low.starts_with(&last_low) || (last_low.len() >= 4 && fuzzy_eq(&last_low, n_low, 1)) {
            push_completion(&mut out, name, "Map");
        }
    }
    for (_, name, n_low) in agents.iter() {
        if n_low.starts_with(&last_low) || (last_low.len() >= 4 && fuzzy_eq(&last_low, n_low, 1)) {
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
        "worst kd",
        "this month",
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
        HistorySort::LowestKills => {
            "m.self_kills IS NULL ASC, m.self_kills ASC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
        HistorySort::Kd => {
            "(m.self_kills IS NULL OR m.self_deaths IS NULL) ASC, (CAST(m.self_kills AS REAL) / MAX(1, m.self_deaths)) DESC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
        HistorySort::WorstKd => {
            "(m.self_kills IS NULL OR m.self_deaths IS NULL) ASC, (CAST(m.self_kills AS REAL) / MAX(1, m.self_deaths)) ASC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
        HistorySort::Rr => {
            "m.self_rr_delta IS NULL ASC, m.self_rr_delta DESC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
        HistorySort::LowestRr => {
            "m.self_rr_delta IS NULL ASC, m.self_rr_delta ASC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
        HistorySort::HighestAcs => {
            "m.self_acs IS NULL ASC, m.self_acs DESC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
        HistorySort::HighestHs => {
            "m.self_hs_pct IS NULL ASC, m.self_hs_pct DESC, m.started_at DESC, m.match_id ASC, m.self_puuid ASC"
        }
    }
}

/// Sort recorded matches in memory using the exact same ordering, `None`-last semantics, and
/// stable tie-breakers as [`compile_history_order_by`].
pub fn sort_recorded_matches(matches: &mut [&RecordedMatch], sort: HistorySort) {
    matches.sort_by(|a, b| compare_recorded_matches(a, b, sort));
}

fn cmp_opt<T: Ord>(a: Option<T>, b: Option<T>, desc: bool) -> Ordering {
    a.is_none()
        .cmp(&b.is_none())
        .then_with(|| if desc { b.cmp(&a) } else { a.cmp(&b) })
}

fn cmp_opt_f64(a: Option<f64>, b: Option<f64>, desc: bool) -> Ordering {
    a.is_none().cmp(&b.is_none()).then_with(|| match (a, b) {
        (Some(va), Some(vb)) => {
            if desc {
                vb.total_cmp(&va)
            } else {
                va.total_cmp(&vb)
            }
        }
        _ => Ordering::Equal,
    })
}

fn compare_recorded_matches(a: &RecordedMatch, b: &RecordedMatch, sort: HistorySort) -> Ordering {
    let tie_id = || {
        a.match_id.cmp(&b.match_id).then_with(|| {
            a.self_puuid
                .to_ascii_lowercase()
                .cmp(&b.self_puuid.to_ascii_lowercase())
        })
    };
    let tie = || b.started_at.cmp(&a.started_at).then_with(tie_id);
    let kd = |m: &RecordedMatch| match (m.self_kills, m.self_deaths) {
        (Some(k), Some(d)) => Some(k as f64 / d.max(1) as f64),
        _ => None,
    };
    match sort {
        HistorySort::Newest => tie(),
        HistorySort::Oldest => a.started_at.cmp(&b.started_at).then_with(tie_id),
        HistorySort::Kills => cmp_opt(a.self_kills, b.self_kills, true).then_with(tie),
        HistorySort::LowestKills => cmp_opt(a.self_kills, b.self_kills, false).then_with(tie),
        HistorySort::Kd => cmp_opt_f64(kd(a), kd(b), true).then_with(tie),
        HistorySort::WorstKd => cmp_opt_f64(kd(a), kd(b), false).then_with(tie),
        HistorySort::Rr => cmp_opt(a.self_rr_delta, b.self_rr_delta, true).then_with(tie),
        HistorySort::LowestRr => cmp_opt(a.self_rr_delta, b.self_rr_delta, false).then_with(tie),
        HistorySort::HighestAcs => cmp_opt_f64(a.self_acs, b.self_acs, true).then_with(tie),
        HistorySort::HighestHs => cmp_opt_f64(a.self_hs_pct, b.self_hs_pct, true).then_with(tie),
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
    for ch in crate::fold_search(s).chars() {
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
    let privacy_clause = |b: &mut SqlBuilder| {
        if !streamer_mode {
            return String::new();
        }
        if let Some(id) = &query.active_match_id {
            let param = b.bind(id.clone());
            format!("AND (rmp.match_id <> {param} OR rmp.incognito = 0)")
        } else {
            "AND rmp.incognito = 0".into()
        }
    };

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
                DateFilter::Range { start, end, .. } => {
                    let p1 = b.bind(*start);
                    let p2 = b.bind(*end);
                    b.push(format!("(m.started_at >= {p1} AND m.started_at <= {p2})"));
                }
            },
            FilterRule::Season { op, season_ids, .. } if !season_ids.is_empty() => {
                let lowered: Vec<String> = season_ids
                    .iter()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !lowered.is_empty() {
                    let list = b.bind_in(&lowered);
                    match op {
                        SetOp::IsAnyOf => b.push(format!("lower(trim(m.season_id)) IN {list}")),
                        SetOp::IsNoneOf => b.push(format!(
                            "(trim(m.season_id) != '' AND lower(trim(m.season_id)) NOT IN {list})"
                        )),
                    }
                }
            }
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
                    sub.push(format!("orb_fold(m.self_riot_id) LIKE {pat} ESCAPE '\\'"));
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
                        b.push("m.is_ffa = 0");
                        "AND rmp.is_ally = 1 AND rmp.is_self = 0"
                    }
                    PlayerRelation::AgainstEnemy => "AND rmp.is_ally = 0 AND rmp.is_self = 0",
                    PlayerRelation::Any => "AND rmp.is_self = 0",
                };
                let privacy_cond = privacy_clause(&mut b);
                b.push(format!(
                    "(m.match_id, m.self_puuid) IN (
                        SELECT rmp.match_id, rmp.self_puuid FROM recorded_match_players rmp
                        WHERE rmp.role = 'Player' {rel_cond} {privacy_cond}
                          AND (orb_fold(rmp.riot_id) LIKE {pat} ESCAPE '\\' OR rmp.player_puuid LIKE {pat} ESCAPE '\\')
                        UNION
                        SELECT rmp.match_id, rmp.self_puuid FROM recorded_match_players rmp
                        WHERE rmp.role = 'Player' {rel_cond} {privacy_cond}
                          AND rmp.player_puuid IN (
                              SELECT lower(puuid) FROM players WHERE orb_fold(game_name || '#' || tag_line) LIKE {pat} ESCAPE '\\'
                              UNION ALL
                              SELECT lower(puuid) FROM riot_id_history WHERE orb_fold(game_name || '#' || tag_line) LIKE {pat} ESCAPE '\\'
                          )
                    )"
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
                let (expr, guard) = match metric {
                    NumericMetric::Kd => (
                        "(CAST(m.self_kills AS REAL) / MAX(1, m.self_deaths))",
                        "m.self_kills IS NOT NULL AND m.self_deaths IS NOT NULL",
                    ),
                    NumericMetric::Kills => ("m.self_kills", "m.self_kills IS NOT NULL"),
                    NumericMetric::Deaths => ("m.self_deaths", "m.self_deaths IS NOT NULL"),
                    NumericMetric::Assists => ("m.self_assists", "m.self_assists IS NOT NULL"),
                    NumericMetric::ScoreDiff => (
                        "ABS(m.ally_rounds - m.enemy_rounds)",
                        "m.is_ffa = 0 AND m.ally_rounds IS NOT NULL AND m.enemy_rounds IS NOT NULL",
                    ),
                    NumericMetric::Rr => ("m.self_rr_delta", "m.self_rr_delta IS NOT NULL"),
                    NumericMetric::Acs => ("m.self_acs", "m.self_acs IS NOT NULL"),
                    NumericMetric::HsPct => ("m.self_hs_pct", "m.self_hs_pct IS NOT NULL"),
                    NumericMetric::Adr => ("m.self_adr", "m.self_adr IS NOT NULL"),
                    NumericMetric::FirstBloods => {
                        ("m.self_first_bloods", "m.self_first_bloods IS NOT NULL")
                    }
                    NumericMetric::Aces => ("m.self_aces", "m.self_aces IS NOT NULL"),
                    NumericMetric::DurationMins => (
                        "(CAST(m.duration_secs AS REAL) / 60.0)",
                        "m.duration_secs IS NOT NULL",
                    ),
                };
                match *op {
                    CmpOp::Between(lo, hi) => {
                        let p1 = b.bind(lo);
                        let p2 = b.bind(hi);
                        b.push(format!("({guard} AND {expr} BETWEEN {p1} AND {p2})"));
                    }
                    other => {
                        let cmp = match other {
                            CmpOp::Gte(_) => ">=",
                            CmpOp::Gt(_) => ">",
                            CmpOp::Lte(_) => "<=",
                            CmpOp::Lt(_) => "<",
                            CmpOp::Eq(_) => "=",
                            CmpOp::Between(_, _) => unreachable!(),
                        };
                        let p = b.bind(other.value());
                        b.push(format!("({guard} AND {expr} {cmp} {p})"));
                    }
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
        let privacy_cond = privacy_clause(&mut b);
        b.push(format!(
            "(lower(m.map_id) LIKE {pat} ESCAPE '\\' \
              OR orb_fold(m.self_riot_id) LIKE {pat} ESCAPE '\\' \
              OR lower(m.server_label) LIKE {pat} ESCAPE '\\' \
              OR (m.match_id,m.self_puuid) IN (
                  SELECT rmp.match_id, rmp.self_puuid FROM recorded_match_players rmp
                  WHERE rmp.role = 'Player' {privacy_cond}
                    AND (orb_fold(rmp.riot_id) LIKE {pat} ESCAPE '\\'
                         OR rmp.player_puuid LIKE {pat} ESCAPE '\\')
                  UNION
                  SELECT rmp.match_id, rmp.self_puuid FROM recorded_match_players rmp
                  WHERE rmp.role = 'Player' {privacy_cond}
                    AND rmp.player_puuid IN (
                        SELECT lower(puuid) FROM players
                        WHERE orb_fold(game_name || '#' || tag_line) LIKE {pat} ESCAPE '\\'
                        UNION ALL
                        SELECT lower(h.puuid) FROM riot_id_history h
                        WHERE orb_fold(h.game_name || '#' || h.tag_line) LIKE {pat} ESCAPE '\\'
                    )
              ))"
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
    struct WinLossKdAcc {
        games: usize,
        wins: usize,
        losses: usize,
        kd_sum: f64,
        kd_cnt: usize,
    }
    impl WinLossKdAcc {
        fn record(&mut self, is_win: bool, kd: Option<f64>) {
            self.games += 1;
            if is_win {
                self.wins += 1;
            } else {
                self.losses += 1;
            }
            if let Some(v) = kd {
                self.kd_sum += v;
                self.kd_cnt += 1;
            }
        }
        fn avg_kd(&self) -> Option<f64> {
            (self.kd_cnt > 0).then_some(self.kd_sum / self.kd_cnt as f64)
        }
    }
    #[derive(Default)]
    struct AgentAcc {
        base: WinLossKdAcc,
        kills_sum: f64,
        kills_cnt: usize,
        deaths_sum: f64,
        deaths_cnt: usize,
        assists_sum: f64,
        assists_cnt: usize,
    }
    let mut map_acc: HashMap<String, WinLossKdAcc> = HashMap::new();
    let mut agent_acc: HashMap<String, AgentAcc> = HashMap::new();
    struct MateAcc {
        latest_ts: i64,
        name: String,
        any_masked: bool,
        base: WinLossKdAcc,
        duo_games: usize,
        party_games: usize,
    }
    let mut mate_acc: HashMap<String, MateAcc> = HashMap::new();

    for m in &eligible {
        let is_win = m.outcome == MatchOutcome::Win;
        let kd = match (m.self_kills, m.self_deaths) {
            (Some(k), Some(d)) => Some(k as f64 / d.max(1) as f64),
            _ => None,
        };
        if !m.map_id.is_empty() {
            map_acc
                .entry(m.map_id.clone())
                .or_default()
                .record(is_win, kd);
        }
        if !m.self_agent_id.is_empty() {
            let e = agent_acc.entry(m.self_agent_id.clone()).or_default();
            e.base.record(is_win, kd);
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
            let masked = query.masks_match(streamer_mode, &m.match_id)
                && (riot_id.is_empty() || p.incognito != Some(false));
            if masked && query.active_match_id.is_some() {
                continue;
            }
            let e = mate_acc.entry(key).or_insert_with(|| MateAcc {
                latest_ts: i64::MIN,
                name: String::new(),
                any_masked: false,
                base: WinLossKdAcc::default(),
                duo_games: 0,
                party_games: 0,
            });
            if masked {
                e.any_masked = true;
            }
            if !riot_id.is_empty() && m.started_at >= e.latest_ts {
                e.latest_ts = m.started_at;
                e.name = riot_id.to_string();
            }
            e.base.record(is_win, kd);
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
            avg_kd: acc.avg_kd(),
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
            games: acc.base.games,
            wins: acc.base.wins,
            losses: acc.base.losses,
            avg_kills: (acc.kills_cnt > 0).then_some(acc.kills_sum / acc.kills_cnt as f64),
            avg_deaths: (acc.deaths_cnt > 0).then_some(acc.deaths_sum / acc.deaths_cnt as f64),
            avg_assists: (acc.assists_cnt > 0).then_some(acc.assists_sum / acc.assists_cnt as f64),
            avg_kd: acc.base.avg_kd(),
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
                games: acc.base.games,
                wins: acc.base.wins,
                losses: acc.base.losses,
                duo_games: acc.duo_games,
                party_games: acc.party_games,
                avg_kd: acc.base.avg_kd(),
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
    let mask_names = query.masks_match(streamer_mode, &rec.match_id);
    for rule in &query.rules {
        let pass = match rule {
            FilterRule::Date(DateFilter::LastDays(d)) => {
                rec.started_at >= now_ts.saturating_sub((*d as i64) * 86_400)
            }
            FilterRule::Date(DateFilter::After(ts)) => rec.started_at >= *ts,
            FilterRule::Date(DateFilter::Before(ts)) => rec.started_at <= *ts,
            FilterRule::Date(DateFilter::Range { start, end, .. }) => {
                rec.started_at >= *start && rec.started_at <= *end
            }
            FilterRule::Season { op, season_ids, .. } => {
                if season_ids.is_empty() {
                    true
                } else {
                    let s = rec.season_id.trim().to_ascii_lowercase();
                    if s.is_empty() {
                        false
                    } else {
                        let hit = season_ids
                            .iter()
                            .any(|id| s == id.trim().to_ascii_lowercase());
                        if *op == SetOp::IsAnyOf { hit } else { !hit }
                    }
                }
            }
            FilterRule::Map {
                op,
                map_ids,
                labels,
            } => {
                if map_ids.is_empty() {
                    true
                } else {
                    let m = rec.map_id.to_ascii_lowercase();
                    let hit = map_ids.iter().any(|id| m == id.to_ascii_lowercase())
                        || labels.iter().any(|l| m == l.to_ascii_lowercase());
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
                    let a = crate::fold_search(&rec.self_riot_id);
                    let hit = accounts.iter().any(|x| a.contains(&crate::fold_search(x)));
                    if *op == SetOp::IsAnyOf { hit } else { !hit }
                }
            }
            FilterRule::Agent {
                relation,
                op,
                agent_ids,
                labels,
            } => {
                if agent_ids.is_empty() {
                    true
                } else {
                    let matches_agent = |cid: &str| {
                        agent_ids.iter().any(|a| cid.eq_ignore_ascii_case(a))
                            || labels.iter().any(|l| cid.eq_ignore_ascii_case(l))
                    };
                    let hit = match relation {
                        AgentRelation::Me => matches_agent(&rec.self_agent_id),
                        AgentRelation::Ally => rec.players.iter().any(|p| {
                            p.role == ParticipantRole::Player
                                && !p.is_self
                                && team_is_ally(p.team, rec.self_team, rec.is_ffa)
                                && matches_agent(&p.character_id)
                        }),
                        AgentRelation::Enemy => {
                            !rec.is_ffa
                                && rec.players.iter().any(|p| {
                                    p.role == ParticipantRole::Player
                                        && !p.is_self
                                        && !team_is_ally(p.team, rec.self_team, rec.is_ffa)
                                        && matches_agent(&p.character_id)
                                })
                        }
                        AgentRelation::Any => rec.players.iter().any(|p| {
                            p.role == ParticipantRole::Player && matches_agent(&p.character_id)
                        }),
                    };
                    if *op == SetOp::IsAnyOf { hit } else { !hit }
                }
            }
            FilterRule::Player { relation, query } => {
                let q = crate::fold_search(query.trim());
                if q.is_empty() {
                    true
                } else {
                    rec.players.iter().any(|p| {
                        if p.is_self || p.role != ParticipantRole::Player {
                            return false;
                        }
                        if mask_names && p.incognito != Some(false) {
                            return false;
                        }
                        let is_ally = team_is_ally(p.team, rec.self_team, rec.is_ffa);
                        let rel_ok = match relation {
                            PlayerRelation::WithAlly => !rec.is_ffa && is_ally,
                            PlayerRelation::AgainstEnemy => !is_ally,
                            PlayerRelation::Any => true,
                        };
                        rel_ok
                            && (crate::fold_search(p.riot_id.as_deref().unwrap_or("")).contains(&q)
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
                    NumericMetric::Acs => rec.self_acs,
                    NumericMetric::HsPct => rec.self_hs_pct,
                    NumericMetric::Adr => rec.self_adr,
                    NumericMetric::FirstBloods => rec.self_first_bloods.map(|v| v as f64),
                    NumericMetric::Aces => rec.self_aces.map(|v| v as f64),
                    NumericMetric::DurationMins => rec.duration_secs.map(|v| v as f64 / 60.0),
                };
                match (val_opt, op) {
                    (Some(v), CmpOp::Gte(t)) => v >= *t,
                    (Some(v), CmpOp::Gt(t)) => v > *t,
                    (Some(v), CmpOp::Lte(t)) => v <= *t,
                    (Some(v), CmpOp::Lt(t)) => v < *t,
                    (Some(v), CmpOp::Eq(t)) => (v - *t).abs() < 1e-6,
                    (Some(v), CmpOp::Between(lo, hi)) => v >= *lo && v <= *hi,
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
        let q = crate::fold_search(query.quick_text.trim());
        let map_name = catalog
            .maps_by_url
            .get(&rec.map_id.to_ascii_lowercase())
            .map(|a| a.display_name.to_ascii_lowercase())
            .unwrap_or_else(|| rec.map_id.to_ascii_lowercase());
        let hit = rec.map_id.to_ascii_lowercase().contains(&q)
            || map_name.contains(&q)
            || crate::fold_search(&rec.self_riot_id).contains(&q)
            || rec.server_label.to_ascii_lowercase().contains(&q)
            || rec.players.iter().any(|p| {
                p.role == ParticipantRole::Player
                    && !(mask_names && p.incognito != Some(false))
                    && (crate::fold_search(p.riot_id.as_deref().unwrap_or("")).contains(&q)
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
            active_match_id: None,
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

    #[test]
    fn parses_v3_human_language_queries_symbols_ranges_or_and_sorts() {
        let catalog = StaticCatalog::default();

        // Conversational fillers + symbolic threshold: "games on ascent where i dropped 25+ kills"
        let (sort, rest) = parse_history_sort("games on ascent where i dropped 25+ kills");
        let (rules, quick) = parse_query_bar(&rest, &catalog);
        assert!(
            quick.is_empty(),
            "expected no leftover quick_text, got: {quick:?}"
        );
        assert_eq!(sort, None);
        assert_eq!(rules.len(), 2);
        assert!(matches!(
            &rules[0],
            FilterRule::Map { op: SetOp::IsAnyOf, labels, .. } if labels == &["Ascent"]
        ));
        assert!(matches!(
            &rules[1],
            FilterRule::Numeric { metric: NumericMetric::Kills, op: CmpOp::Gte(v) } if (v - 25.0).abs() < 1e-6
        ));

        // Symbolic operator + HS% + positive RR
        let (_, rest) = parse_history_sort("ranked games with >30% hs and positive rr");
        let (rules, quick) = parse_query_bar(&rest, &catalog);
        assert!(quick.is_empty(), "unexpected quick_text: {quick:?}");
        assert!(rules.iter().any(|r| matches!(
            r,
            FilterRule::Numeric { metric: NumericMetric::HsPct, op: CmpOp::Gt(v) } if (v - 30.0).abs() < 1e-6
        )));
        assert!(rules.iter().any(|r| matches!(
            r,
            FilterRule::Numeric { metric: NumericMetric::Rr, op: CmpOp::Gt(v) } if (v - 0.0).abs() < 1e-6
        )));

        // OR coalescing: "Ascent or Bind"
        let (rules, quick) = parse_query_bar("Ascent or Bind", &catalog);
        assert!(quick.is_empty(), "unexpected quick_text: {quick:?}");
        assert_eq!(rules.len(), 1);
        assert!(matches!(
            &rules[0],
            FilterRule::Map { op: SetOp::IsAnyOf, labels, .. } if labels == &["Ascent", "Bind"]
        ));

        // Worst sort + calendar date: "my worst kd games this month"
        let (sort, rest) = parse_history_sort("my worst kd games this month");
        let (rules, quick) = parse_query_bar(&rest, &catalog);
        assert!(quick.is_empty(), "unexpected quick_text: {quick:?}");
        assert_eq!(sort, Some(HistorySort::WorstKd));
        assert!(
            rules
                .iter()
                .any(|r| matches!(r, FilterRule::Date(DateFilter::Range { .. })))
        );

        // Range operator: "15-25 kills"
        let (rules, quick) = parse_query_bar("15-25 kills", &catalog);
        assert!(quick.is_empty(), "unexpected quick_text: {quick:?}");
        assert!(matches!(
            &rules[0],
            FilterRule::Numeric { metric: NumericMetric::Kills, op: CmpOp::Between(a, b) }
                if (a - 15.0).abs() < 1e-6 && (b - 25.0).abs() < 1e-6
        ));

        // Chat query bar parser
        let chat = parse_chat_query_bar("whispers from Alex about scrims");
        assert_eq!(chat.channels, vec![crate::models::ChatChannel::Whisper]);
        assert_eq!(chat.sender.as_deref(), Some("Alex"));
        assert_eq!(chat.text, "scrims");
    }

    #[test]
    fn suggests_typed_completions_with_live_counts_and_strips_trailing_token() {
        let catalog = StaticCatalog::default();
        let mut domains = HistoryDomains::default();
        domains.record_bucket(HistoryDomainBucket {
            server: "Frankfurt",
            account: "Nova#EUW",
            map_id: "/game/maps/ascent/ascent",
            queue_id: "competitive",
            agent_id: "add6443a-41bd-e414-f6ad-e58d267f4e95",
            season_id: "V26 Act 1",
            outcome: "win",
            count: 14,
        });

        let map_snaps = suggest_typed_completions("asc", &domains, &catalog, &[], |_| true);
        assert!(
            map_snaps
                .iter()
                .any(|c| c.prefix == "Map" && c.label == "Ascent" && c.count == Some(14))
        );

        let act_snaps = suggest_typed_completions("act", &domains, &catalog, &[], |_| true);
        assert!(
            act_snaps
                .iter()
                .any(|c| c.prefix == "Act" && c.label == "V26 Act 1" && c.count == Some(14))
        );

        assert!(matches!(
            parse_custom_date_input("2026-12-15"),
            Some(DateFilter::Range { label, .. }) if label == "2026-12-15"
        ));
        assert!(matches!(
            parse_custom_date_input("2026-12-01..2026-12-15"),
            Some(DateFilter::Range { label, .. }) if label == "2026-12-01 – 2026-12-15"
        ));
        assert!(matches!(
            parse_custom_date_input("since 2026-12-01"),
            Some(DateFilter::Range { label, .. }) if label == "Since 2026-12-01"
        ));
        assert!(matches!(
            parse_custom_date_input("2026-12"),
            Some(DateFilter::Range { label, .. }) if label == "2026-12"
        ));

        let agent_snaps = suggest_typed_completions("jet", &domains, &catalog, &[], |_| true);
        assert!(
            agent_snaps
                .iter()
                .any(|c| c.prefix == "My Agent" && c.label == "Jett" && c.count == Some(14))
        );
        assert!(
            agent_snaps
                .iter()
                .any(|c| c.prefix == "Enemy" && c.label == "Jett")
        );

        let num_snaps = suggest_typed_completions("20", &domains, &catalog, &[], |_| true);
        assert!(
            num_snaps
                .iter()
                .any(|c| c.prefix == "Kills" && c.label == ">= 20")
        );
        assert!(
            num_snaps
                .iter()
                .any(|c| c.prefix == "Deaths" && c.label == "<= 20")
        );
        assert!(
            num_snaps
                .iter()
                .any(|c| c.prefix == "RR" && c.label == ">= +20")
        );

        assert_eq!(strip_trailing_query_token("ranked on asc"), "ranked");
        assert_eq!(strip_trailing_query_token("jet"), "");
    }

    #[test]
    fn strip_chat_filter_part_removes_only_target_component() {
        use crate::models::ChatChannel as C;
        let s1 = strip_chat_filter_part("all chat gg", ChatFilterPart::Channel(C::All));
        assert_eq!(s1, "gg");
        assert_eq!(parse_chat_query_bar(&s1).text, "gg");

        let s2 = strip_chat_filter_part("all chat gg", ChatFilterPart::Text);
        assert_eq!(s2, "all chat");
        let q2 = parse_chat_query_bar(&s2);
        assert_eq!(q2.channels, vec![C::All]);
        assert!(q2.text.is_empty());

        let s3 = strip_chat_filter_part("whispers from Alex yesterday", ChatFilterPart::Sender);
        assert_eq!(s3, "whispers yesterday");
        let q3 = parse_chat_query_bar(&s3);
        assert!(q3.sender.is_none());
        assert!(q3.after_ms.is_some());

        let s4 = strip_chat_filter_part("whispers from Alex yesterday", ChatFilterPart::DateRange);
        assert_eq!(s4, "whispers from Alex");
        assert!(parse_chat_query_bar(&s4).after_ms.is_none());

        let s5 = strip_chat_filter_part("my messages in team chat", ChatFilterPart::OnlySelf);
        assert_eq!(s5, "team chat");
        assert!(!parse_chat_query_bar(&s5).only_self);

        let s6 = strip_chat_filter_part(
            "not whisper scrims",
            ChatFilterPart::ExcludedChannel(C::Whisper),
        );
        assert_eq!(s6, "scrims");
        assert!(parse_chat_query_bar(&s6).excluded_channels.is_empty());
    }

    #[test]
    fn strip_history_quick_text_keeps_structured_rules_and_sort() {
        let catalog = StaticCatalog::default();

        let out = strip_history_quick_text("ranked wins on ascent with 15+ kills clutch", &catalog);
        let (sort, rem) = parse_history_sort(&out);
        let (rules, quick) = parse_query_bar(&rem, &catalog);
        assert_eq!(sort, None);
        assert!(quick.is_empty(), "expected no leftover text, got {quick:?}");
        assert_eq!(rules.len(), 4);

        let out2 = strip_history_quick_text("ranked wins on ascent clutch best kd", &catalog);
        let (sort2, rem2) = parse_history_sort(&out2);
        let (rules2, quick2) = parse_query_bar(&rem2, &catalog);
        assert_eq!(sort2, Some(HistorySort::Kd));
        assert!(quick2.is_empty());
        assert_eq!(rules2.len(), 3);

        // A leading negation attached to leftover text must not leak onto structured filters.
        let out3 = strip_history_quick_text("not clutch on ascent", &catalog);
        let (_, quick3) = parse_query_bar(&out3, &catalog);
        let (rules3, _) = parse_query_bar(&out3, &catalog);
        assert!(quick3.is_empty());
        assert!(matches!(
            &rules3[0],
            FilterRule::Map {
                op: SetOp::IsAnyOf,
                ..
            }
        ));
    }

    #[test]
    fn strip_history_rule_removes_only_target_rule() {
        let catalog = StaticCatalog::default();
        let input = "ranked wins on ascent with 15+ kills best kd";

        let without_queue = strip_history_rule(input, 0, &catalog).unwrap();
        let (sort, rem) = parse_history_sort(&without_queue);
        let (rules, quick) = parse_query_bar(&rem, &catalog);
        assert_eq!(sort, Some(HistorySort::Kd));
        assert!(quick.is_empty());
        assert_eq!(rules.len(), 3);
        assert!(rules.iter().all(|r| !matches!(r, FilterRule::Queue { .. })));

        let without_map = strip_history_rule(input, 2, &catalog).unwrap();
        let (_, rem_map) = parse_history_sort(&without_map);
        let (rules_map, quick_map) = parse_query_bar(&rem_map, &catalog);
        assert!(quick_map.is_empty());
        assert_eq!(rules_map.len(), 3);
        assert!(
            rules_map
                .iter()
                .all(|r| !matches!(r, FilterRule::Map { .. }))
        );

        let with_leftover =
            strip_history_rule("ranked wins on ascent clutch", 0, &catalog).unwrap();
        let (_, quick_leftover) = parse_query_bar(&with_leftover, &catalog);
        assert_eq!(quick_leftover, "clutch");
    }

    #[test]
    fn personalized_suggestions_avoid_duplicate_lead_ins() {
        let catalog = StaticCatalog::default();
        let matches = vec![
            RecordedMatch {
                map_id: "Bind".into(),
                queue_id: "competitive".into(),
                outcome: MatchOutcome::Win,
                ..Default::default()
            },
            RecordedMatch {
                map_id: "Bind".into(),
                queue_id: "competitive".into(),
                outcome: MatchOutcome::Win,
                ..Default::default()
            },
        ];
        let sugs = suggest_history_queries("", &matches, &catalog, |_| true);
        assert!(sugs.iter().any(|s| s.query == "ranked wins on Bind"));
        let ranked_count = sugs
            .iter()
            .filter(|s| s.query.starts_with("ranked wins"))
            .count();
        assert_eq!(ranked_count, 1, "expected diverse lead-ins, got {sugs:?}");
    }
}
