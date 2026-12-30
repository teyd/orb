//! Offline replay of the Riot Client requests used to block and unblock players.
use orb::riot::local::{BlockPlayerError, LocalError, LocalRiotClient, LockfileData};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

async fn respond(listener: &TcpListener, expected: &str, status: &str, response: &str) -> Vec<u8> {
    let (stream, _) = listener.accept().await.unwrap();
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    assert_eq!(line, format!("{expected} HTTP/1.1\r\n"));
    let mut size = 0;
    loop {
        line.clear();
        assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((header, value)) = line.split_once(':')
            && header.eq_ignore_ascii_case("content-length")
        {
            size = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; size];
    stream.read_exact(&mut body).await.unwrap();
    if expected.starts_with("POST") {
        assert_eq!(body, br#"{"puuid":"target"}"#);
    }
    let reply = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",
        response.len()
    );
    stream.write_all(reply.as_bytes()).await.unwrap();
    body
}

#[tokio::test]
async fn blocklist_prefers_riot_name_and_accepts_legacy_entries() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = LocalRiotClient::new(LockfileData {
        name: "test".into(),
        pid: 1,
        port: listener.local_addr().unwrap().port(),
        password: "mock".into(),
        protocol: "http".into(),
    })
    .unwrap();
    let server = respond(
        &listener,
        "GET /chat/v4/blocked",
        "200 OK",
        r#"{"blocked":[
            {"puuid":"target","pid":"target@chat","name":"Old","game_name":"Current","game_tag":"EUW"},
            {"name":"Legacy"},
            {"game_name":"Only"},
            {"game_name":"","name":"Fallback"}
        ]}"#,
    );
    let (_, list) = tokio::join!(server, client.fetch_blocked_players());
    let list = list.unwrap();
    assert_eq!(list.len(), 4);
    assert_eq!(list[0].puuid, "target");
    assert_eq!(list[0].pid, "target@chat");
    assert_eq!(list[0].game_tag, "EUW");
    assert_eq!(list[0].game_name, "Current");
    assert_eq!(list[1].game_name, "Legacy");
    assert_eq!(list[2].game_name, "Only");
    assert_eq!(list[3].game_name, "Fallback");
}

#[tokio::test]
async fn block_resolves_the_full_id_before_a_single_puuid_post() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = LocalRiotClient::new(LockfileData {
        name: "test".into(),
        pid: 1,
        port: listener.local_addr().unwrap().port(),
        password: "mock".into(),
        protocol: "http".into(),
    })
    .unwrap();
    let server = async {
        let lookup = "GET /player-account/aliases/v1/lookup?gameName=A+%26+B&tagLine=EU%2B1";
        respond(&listener, lookup, "503 Unavailable", "{}").await;
        respond(&listener, lookup, "200 OK", "invalid").await;
        respond(&listener, lookup, "200 OK", "[]").await;
        let aliases = r#"[
            {"alias":{"game_name":"A & B","tag_line":"NA1"},"puuid":"wrong"},
            {"alias":{"game_name":"a & b","tag_line":"eu+1"},"puuid":"target"}
        ]"#;
        for status in ["400 Bad Request", "204 No Content"] {
            respond(&listener, lookup, "200 OK", aliases).await;
            respond(&listener, "POST /chat/v4/blocked", status, "").await;
        }
    };
    let requests = async {
        let block = || client.block_player_by_riot_id("A & B", "EU+1");
        assert_eq!(block().await, Err(BlockPlayerError::LookupStatus(503)));
        assert_eq!(block().await, Err(BlockPlayerError::LookupDecode));
        assert_eq!(block().await, Err(BlockPlayerError::LookupNotFound));
        assert_eq!(block().await, Err(BlockPlayerError::BlockStatus(400)));
        assert_eq!(block().await, Ok(()));
    };
    tokio::join!(server, requests);
}

#[tokio::test]
async fn direct_puuid_block_and_unblock_use_existing_endpoints() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = LocalRiotClient::new(LockfileData {
        name: "test".into(),
        pid: 1,
        port: listener.local_addr().unwrap().port(),
        password: "mock".into(),
        protocol: "http".into(),
    })
    .unwrap();

    let server = async {
        // Direct PUUID block: 400 error then 204 success (no alias lookup).
        respond(&listener, "POST /chat/v4/blocked", "400 Bad Request", "").await;
        respond(&listener, "POST /chat/v4/blocked", "204 No Content", "").await;

        // Unblock primary DELETE with {puuid, pid} body -> 204 success.
        let body = respond(&listener, "DELETE /chat/v4/blocked", "204 No Content", "").await;
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({ "puuid": "target", "pid": "target@eu1.pvp.net" })
        );

        // Unblock fallback: primary DELETE -> 404, fallback DELETE /chat/v4/blocked/{puuid} -> 204.
        let body = respond(&listener, "DELETE /chat/v4/blocked", "404 Not Found", "").await;
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({ "puuid": "target", "pid": "target@eu1.pvp.net" })
        );
        let fallback_body = respond(
            &listener,
            "DELETE /chat/v4/blocked/target",
            "204 No Content",
            "",
        )
        .await;
        assert!(fallback_body.is_empty());

        // Unblock error: primary -> 404, fallback -> 500.
        respond(&listener, "DELETE /chat/v4/blocked", "404 Not Found", "").await;
        respond(
            &listener,
            "DELETE /chat/v4/blocked/target",
            "500 Internal Server Error",
            "",
        )
        .await;
    };

    let requests = async {
        assert_eq!(
            client.block_player_by_puuid("   ").await,
            Err(BlockPlayerError::LookupMissingPuuid)
        );
        assert_eq!(
            client.block_player_by_puuid("target").await,
            Err(BlockPlayerError::BlockStatus(400))
        );
        assert_eq!(client.block_player_by_puuid("target").await, Ok(()));
        assert!(
            client
                .unblock_player("target", "target@eu1.pvp.net")
                .await
                .is_ok()
        );
        assert!(
            client
                .unblock_player("target", "target@eu1.pvp.net")
                .await
                .is_ok()
        );
        assert!(matches!(
            client.unblock_player("target", "target@eu1.pvp.net").await,
            Err(LocalError::Status(500))
        ));
    };

    tokio::join!(server, requests);
}
