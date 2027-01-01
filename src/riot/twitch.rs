use std::collections::{HashMap, HashSet};

use reqwest::Client;
use serde_json::{Map, Value, json};

use crate::models::TwitchStreamInfo;

const TWITCH_GQL_URL: &str = "https://gql.twitch.tv/gql";
const TWITCH_WEB_CLIENT_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
const VALORANT_GAME_ID: &str = "516575";
const MAX_ALIASES_PER_OP: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TwitchCandidate {
    pub login: String,
    pub high_confidence: bool,
}

/// Extract prioritized Twitch login candidates from a Riot ID (`game_name`, `tag_line`).
/// Tier 1 (`high_confidence = true`): explicit TTV/Twitch/TV/LIVE tags or prefixes/suffixes.
/// Tier 2 (`high_confidence = false`): plain normalized `game_name` (length >= 4, not purely numeric).
pub fn extract_twitch_candidates(game_name: &str, tag_line: &str) -> Vec<TwitchCandidate> {
    let mut out: Vec<TwitchCandidate> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push = |raw: &str, high: bool| {
        let login = normalize_login(raw);
        if login.len() < 3 || login.len() > 25 {
            return;
        }
        if !high && (login.len() < 4 || login.chars().all(|c| c.is_ascii_digit())) {
            return;
        }
        if seen.insert(login.clone()) {
            out.push(TwitchCandidate {
                login,
                high_confidence: high,
            });
        }
    };

    let lower_name = game_name.trim().to_ascii_lowercase();
    let lower_tag = tag_line.trim().to_ascii_lowercase();

    // 1) Explicit URL/domain in name (e.g. "twitch.tv/foo", "ttv/foo").
    for prefix in ["twitch.tv/", "www.twitch.tv/", "twitch/", "ttv/"] {
        if let Some(rest) = lower_name.strip_prefix(prefix) {
            push(rest, true);
        }
    }

    // 2) Explicit tag indicators (e.g. "Nikyo#TTV", "Player#TWITCH", "Player#TV", "Player#LIVE").
    let tag_is_twitch = matches!(lower_tag.as_str(), "ttv" | "twitch" | "tv" | "live");
    if tag_is_twitch {
        push(&lower_name, true);
        let stripped = strip_twitch_affixes(&lower_name);
        if stripped != lower_name {
            push(&stripped, true);
        }
    }

    // 3) Explicit prefix/suffix in game_name (e.g. "TTV Foo", "Foo_TTV", "FooTV").
    let stripped = strip_twitch_affixes(&lower_name);
    if stripped != lower_name {
        push(&stripped, true);
        push(&lower_name, true);
    }

    // 4) Tier 2 fallback: plain normalized game_name (compact and underscore variants).
    let compact: String = lower_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    push(&compact, false);

    if lower_name.contains(' ') {
        let underscored = lower_name.replace(' ', "_");
        push(&underscored, false);
    }

    out.truncate(3);
    out
}

fn strip_twitch_affixes(s: &str) -> String {
    let mut cur = s.trim().to_string();
    for pref in ["ttv ", "ttv_", "ttv.", "twitch ", "twitch_", "twitch."] {
        if let Some(rest) = cur.strip_prefix(pref) {
            cur = rest.trim().to_string();
        }
    }
    for suf in [
        " ttv", "_ttv", ".ttv", "ttv", " twitch", "_twitch", "_tv", " tv",
    ] {
        if let Some(rest) = cur.strip_suffix(suf)
            && rest.trim().len() >= 3
        {
            cur = rest.trim().to_string();
        }
    }
    cur
}

fn normalize_login(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

/// Check live VALORANT streams for `(puuid, game_name, tag_line)` players in ONE batched HTTP/2 POST
/// to Twitch's public web GraphQL endpoint (`https://gql.twitch.tv/gql`).
pub async fn check_live_valorant_streams(
    http: &Client,
    players: &[(String, String, String)],
) -> HashMap<String, TwitchStreamInfo> {
    if players.is_empty() {
        return HashMap::new();
    }

    let mut player_candidates: Vec<(String, Vec<TwitchCandidate>)> = Vec::new();
    let mut unique_logins: Vec<String> = Vec::new();
    let mut seen_logins: HashSet<String> = HashSet::new();

    for (puuid, game_name, tag_line) in players {
        let cands = extract_twitch_candidates(game_name, tag_line);
        if cands.is_empty() {
            continue;
        }
        for c in &cands {
            if seen_logins.insert(c.login.clone()) {
                unique_logins.push(c.login.clone());
            }
        }
        player_candidates.push((puuid.to_ascii_lowercase(), cands));
    }

    if unique_logins.is_empty() {
        return HashMap::new();
    }

    // Build chunked GraphQL operations (max 15 aliases per op; sent in 1 JSON array POST).
    let mut ops: Vec<Value> = Vec::new();
    for chunk in unique_logins.chunks(MAX_ALIASES_PER_OP).take(4) {
        ops.push(build_gql_op(chunk));
    }

    let mut ops_iter = ops.into_iter();
    let body = match (ops_iter.next(), ops_iter.next()) {
        (Some(first), None) => first,
        (Some(first), Some(second)) => {
            let mut all = vec![first, second];
            all.extend(ops_iter);
            Value::Array(all)
        }
        _ => return HashMap::new(),
    };

    let resp = match http
        .post(TWITCH_GQL_URL)
        .header("Client-Id", TWITCH_WEB_CLIENT_ID)
        .json(&body)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r,
        _ => return HashMap::new(),
    };

    let json_val: Value = match resp.json().await {
        Ok(v) => v,
        Err(_) => return HashMap::new(),
    };

    let live_by_login = parse_gql_live_valorant(&json_val);
    if live_by_login.is_empty() {
        return HashMap::new();
    }

    let mut result = HashMap::new();
    for (puuid, cands) in player_candidates {
        // Prefer Tier 1 high-confidence match over Tier 2.
        if let Some((cand, info)) = cands
            .iter()
            .filter_map(|c| live_by_login.get(&c.login).map(|i| (c, i)))
            .max_by_key(|(c, _)| c.high_confidence)
        {
            let mut resolved = info.clone();
            resolved.high_confidence = cand.high_confidence;
            result.insert(puuid, resolved);
        }
    }
    result
}

fn build_gql_op(logins: &[String]) -> Value {
    let mut var_decls = Vec::with_capacity(logins.len());
    let mut fields = Vec::with_capacity(logins.len());
    let mut vars = Map::new();

    for (idx, login) in logins.iter().enumerate() {
        let var = format!("u{idx}");
        var_decls.push(format!("${var}: String!"));
        // Identical inline selection sets on every alias (no fragments, no game.displayName).
        fields.push(format!(
            "{var}: user(login: ${var}) {{ id login displayName stream {{ id title type viewersCount game {{ id name }} }} }}"
        ));
        vars.insert(var, Value::String(login.clone()));
    }

    let query = format!(
        "query CheckLogins({}) {{ {} }}",
        var_decls.join(", "),
        fields.join(" ")
    );
    json!({
        "query": query,
        "variables": Value::Object(vars),
    })
}

pub fn parse_gql_live_valorant(val: &Value) -> HashMap<String, TwitchStreamInfo> {
    let mut out = HashMap::new();
    let entries: Vec<&Value> = match val {
        Value::Array(arr) => arr.iter().collect(),
        obj @ Value::Object(_) => vec![obj],
        _ => return out,
    };

    for entry in entries {
        let Some(data) = entry.get("data").and_then(|d| d.as_object()) else {
            continue;
        };
        for user in data.values() {
            let Some(u) = user.as_object() else { continue };
            let Some(stream) = u.get("stream").and_then(|s| s.as_object()) else {
                continue;
            };
            let is_live = stream
                .get("type")
                .and_then(|t| t.as_str())
                .is_some_and(|t| t.eq_ignore_ascii_case("live"));
            if !is_live {
                continue;
            }
            let Some(game) = stream.get("game").and_then(|g| g.as_object()) else {
                continue;
            };
            let game_id = game.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let game_name = game.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if game_id != VALORANT_GAME_ID && !game_name.eq_ignore_ascii_case("VALORANT") {
                continue;
            }

            let login = u
                .get("login")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if login.is_empty() {
                continue;
            }
            let display_name = u
                .get("displayName")
                .and_then(|v| v.as_str())
                .unwrap_or(&login)
                .to_string();
            let title = stream
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let viewers_count = stream
                .get("viewersCount")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;

            out.insert(
                login.clone(),
                TwitchStreamInfo {
                    login,
                    display_name,
                    title,
                    viewers_count,
                    high_confidence: false,
                },
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_tier1_and_tier2_candidates_cleanly() {
        let cands = extract_twitch_candidates("Nikyo", "TTV");
        assert!(
            cands
                .iter()
                .any(|c| c.login == "nikyo" && c.high_confidence)
        );

        let cands2 = extract_twitch_candidates("ttv Cloudey", "EUW");
        assert!(
            cands2
                .iter()
                .any(|c| c.login == "cloudey" && c.high_confidence)
        );

        let cands3 = extract_twitch_candidates("1234", "EUW");
        assert!(cands3.is_empty());
    }

    #[test]
    fn parses_live_valorant_and_rejects_other_games() {
        let sample = json!({
            "data": {
                "u0": {
                    "id": "1",
                    "login": "cloudey",
                    "displayName": "Cloudey",
                    "stream": {
                        "id": "10",
                        "title": "Radiant Ranked",
                        "type": "live",
                        "viewersCount": 420,
                        "game": { "id": "516575", "name": "VALORANT" }
                    }
                },
                "u1": {
                    "id": "2",
                    "login": "justchat",
                    "displayName": "JustChat",
                    "stream": {
                        "id": "11",
                        "title": "Talking",
                        "type": "live",
                        "viewersCount": 999,
                        "game": { "id": "509658", "name": "Just Chatting" }
                    }
                },
                "u2": null
            }
        });
        let map = parse_gql_live_valorant(&sample);
        assert_eq!(map.len(), 1);
        let st = map.get("cloudey").unwrap();
        assert_eq!(st.viewers_count, 420);
        assert_eq!(st.title, "Radiant Ranked");
    }
}
