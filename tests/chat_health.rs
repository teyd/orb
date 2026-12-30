use orb::riot::local::{LocalError, LocalRiotClient, LockfileData};

// Exercise the lookup used by Block without changing the account's blocklist.
#[tokio::test]
#[ignore = "Requires a signed-in Riot Client on this machine"]
async fn active_riot_id_resolves_to_a_unique_account() {
    let client = LocalRiotClient::new(LockfileData::read_default().expect("Riot is not running"))
        .expect("Could not initialize the local client");
    let alias = client
        .fetch_active_alias()
        .await
        .expect("Missing active Riot ID");
    let result = client
        .lookup_puuid_by_riot_id(&alias.game_name, &alias.tag_line)
        .await;
    assert!(result.is_ok_and(|id| !id.is_empty()), "Alias lookup failed");
}

// Keep this read-only and never print the response, session data or player IDs.
#[tokio::test]
#[ignore = "Requires a signed-in Riot Client on this machine"]
async fn local_chat_endpoints_are_ready() {
    let client = LocalRiotClient::new(LockfileData::read_default().expect("Riot is not running"))
        .expect("Could not initialize the local client");
    let results = [
        ("friends", client.fetch_friends().await.map(drop)),
        ("presences", client.fetch_presences().await.map(drop)),
        ("blocklist", client.fetch_blocked_players().await.map(drop)),
    ];
    for (name, result) in &results {
        match result {
            Ok(()) => eprintln!("{name}: OK"),
            Err(LocalError::Status(code)) => eprintln!("{name}: HTTP {code}"),
            Err(LocalError::Http(e)) if e.is_decode() => eprintln!("{name}: invalid response"),
            Err(_) => eprintln!("{name}: request failed"),
        }
    }
    assert!(results.iter().all(|(_, result)| result.is_ok()));
}
