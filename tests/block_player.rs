//! Offline replay of the two Riot Client requests used to block a player.
use orb::riot::local::{BlockPlayerError, LocalRiotClient, LockfileData};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

async fn respond(listener: &TcpListener, expected: &str, status: &str, response: &str) {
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
