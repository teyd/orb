use orb::models::{ExternalTool, expand_match_template};

const ID: &str = "00000000-0000-4000-8000-000000000001";

#[test]
fn legacy_presets_keep_order_and_disabled_state() {
    let mut tools = ExternalTool::defaults();
    for tool in &mut tools {
        tool.match_url_template = None;
    }
    tools[0].enabled = false;
    let saved = toml::to_string(&tools[1]).unwrap();
    let vtl: ExternalTool = toml::from_str(&saved).unwrap();
    assert_eq!(
        vtl.match_url(ID, "self").unwrap(),
        format!("https://vtl.lol/match/{ID}")
    );
    assert_eq!(
        tools.iter().filter_map(|t| t.match_url(ID, "self")).count(),
        1
    );
    assert!(!tools[0].profile_enabled());
    tools[0].enabled = true;
    assert_eq!(
        tools[0].match_url(ID, "self").unwrap(),
        format!("https://tracker.gg/valorant/match/{ID}")
    );
    tools[0].url_template = "https://example.org/u/{puuid}".into();
    assert!(tools[0].match_url(ID, "self").is_none());
}

#[test]
fn explicit_profile_only_and_match_only_sites_survive_round_trip() {
    let mut site = ExternalTool::defaults().remove(0);
    site.match_url_template = Some(String::new());
    let mut site: ExternalTool = toml::from_str(&toml::to_string(&site).unwrap()).unwrap();
    assert!(site.profile_enabled());
    assert!(site.match_url(ID, "self").is_none());
    site.is_builtin = false;
    site.url_template.clear();
    site.match_url_template = Some("https://example.org/{match_id}?highlight={puuid}".into());
    assert!(!site.profile_enabled());
    assert_eq!(
        site.match_url(ID, "a&b").unwrap(),
        format!("https://example.org/{ID}?highlight=a%26b")
    );
    site.enabled = false;
    assert!(site.match_url(ID, "self").is_none());
}

#[test]
fn invalid_match_destinations_are_rejected() {
    for bad in [
        "http://example.org/{match_id}",
        "https://{match_id}.example.org/",
        "https://user@example.org/{match_id}",
        "https://example.org/{puuid}",
        "https://example.org/{match_id}/{name}",
        "https://example.org/{match_id}/}",
    ] {
        assert!(expand_match_template(bad, ID, "self").is_err());
    }
    assert!(
        expand_match_template(
            "https://example.org/{match_id}",
            &format!("{ID}:self"),
            "self"
        )
        .is_err()
    );
}
