use orb::riot::local::{LocalError, LocalRiotClient, LockfileData};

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
