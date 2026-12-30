//! Offline regression and soak tests for Orb's Deceive-style presence proxy,
//! UTF-8/XML chunk framing, live Online/Invisible/Mobile switching, reconnects,
//! restart route recovery, and graceful shutdown.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use orb::models::PresenceMode;
use orb::riot::presence_proxy::{
    PresenceProxyConfig, ProxyHealth, Utf8ChunkDecoder, bridge_xmpp_streams, launch_args_for_mode,
    process_xmpp_client_buffer, start_presence_proxy_with_config,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};

fn mode_u8(m: PresenceMode) -> u8 {
    match m {
        PresenceMode::Online => 0,
        PresenceMode::Offline => 1,
        PresenceMode::Mobile => 2,
    }
}

#[tokio::test]
async fn bridge_preserves_split_utf8_party_team_chat_and_roster_while_rewriting_presence() {
    let (mut client_end, proxy_client) = tokio::io::duplex(4096);
    let (proxy_upstream, mut upstream_end) = tokio::io::duplex(4096);

    let mode = Arc::new(AtomicU8::new(mode_u8(PresenceMode::Offline)));
    let (mode_tx, mode_rx) = broadcast::channel(16);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let bridge = tokio::spawn(bridge_xmpp_streams(
        proxy_client,
        proxy_upstream,
        Arc::clone(&mode),
        mode_rx,
        shutdown_rx,
    ));

    let roster_iq = "<iq id='r1' type='get'><query xmlns='jabber:iq:roster'/></iq>";
    let party_msg = "<message type='groupchat' to='party-9@ares-parties.eu1.pvp.net'><body>Öffne A-Site 🚀🔥 日本語 Привет!</body></message>";
    let team_msg = "<message type='groupchat' to='team-7@ares-coregame.eu1.pvp.net'><body>Schöner Clutch — 100% sauber äöüß</body></message>";
    let muc_presence = "<presence to='party-9@ares-parties.eu1.pvp.net/self'><x xmlns='http://jabber.org/protocol/muc'/></presence>";
    let global_presence = "<presence id='g1'><show>chat</show><status>In Queue</status><games><valorant><st>chat</st></valorant></games></presence>";

    let combined = format!("{roster_iq}{party_msg}{team_msg}{muc_presence}{global_presence}");

    // Write in 3-byte chunks to split multi-byte UTF-8 characters AND XML tags across reads!
    let writer = tokio::spawn(async move {
        for chunk in combined.as_bytes().chunks(3) {
            client_end.write_all(chunk).await.unwrap();
            tokio::task::yield_now().await;
        }

        // Wait briefly for initial presence to be cached, then switch modes live:
        // Offline -> Mobile -> Online.
        tokio::time::sleep(Duration::from_millis(40)).await;
        mode.store(mode_u8(PresenceMode::Mobile), Ordering::Relaxed);
        let _ = mode_tx.send(PresenceMode::Mobile);
        tokio::time::sleep(Duration::from_millis(30)).await;
        mode.store(mode_u8(PresenceMode::Online), Ordering::Relaxed);
        let _ = mode_tx.send(PresenceMode::Online);
        tokio::time::sleep(Duration::from_millis(30)).await;

        // Graceful shutdown (simulates Tray Quit).
        let _ = shutdown_tx.send(true);
        drop(client_end);
    });

    let mut received = Vec::new();
    upstream_end.read_to_end(&mut received).await.unwrap();
    writer.await.unwrap();
    bridge.await.unwrap().unwrap();

    let text = String::from_utf8(received).expect("upstream stream must be valid UTF-8");
    assert!(!text.contains('\u{FFFD}'), "UTF-8 replacement char leaked: {text}");
    assert!(text.contains(roster_iq), "roster <iq> must pass untouched");
    assert!(text.contains(party_msg), "party chat UTF-8 must pass untouched");
    assert!(text.contains(team_msg), "team chat UTF-8 must pass untouched");
    assert!(text.contains(muc_presence), "MUC presence must pass untouched");
    assert!(
        text.contains("<presence id='g1'><show>offline</show></presence>"),
        "initial global presence must be rewritten to offline"
    );
    assert!(
        text.contains("<presence id='g1'><show>mobile</show></presence>"),
        "live switch to Mobile must inject mobile presence"
    );
    assert!(
        text.contains(global_presence),
        "live switch back to Online must restore original global presence"
    );
}

#[tokio::test]
async fn reconnect_and_account_switch_do_not_leak_previous_presence_or_hang_on_shutdown() {
    let mode = Arc::new(AtomicU8::new(mode_u8(PresenceMode::Offline)));
    let (mode_tx, _) = broadcast::channel(16);

    // Session 1: Account A
    {
        let (mut c1, pc1) = tokio::io::duplex(2048);
        let (pu1, mut u1) = tokio::io::duplex(2048);
        let (sd_tx, sd_rx) = watch::channel(false);
        let task = tokio::spawn(bridge_xmpp_streams(
            pc1,
            pu1,
            Arc::clone(&mode),
            mode_tx.subscribe(),
            sd_rx,
        ));

        c1.write_all(b"<presence id='acct-a'><show>chat</show><games><valorant/></games></presence>")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(25)).await;
        // Disconnect Session 1 (account switch)
        let _ = sd_tx.send(true);
        drop(c1);

        let mut buf = Vec::new();
        u1.read_to_end(&mut buf).await.unwrap();
        task.await.unwrap().unwrap();
        let s1 = String::from_utf8(buf).unwrap();
        assert!(s1.contains("<presence id='acct-a'><show>offline</show></presence>"));
    }

    // Session 2: Account B (fresh session, switching mode before presence arrives must NOT inject Account A)
    {
        let (mut c2, pc2) = tokio::io::duplex(2048);
        let (pu2, mut u2) = tokio::io::duplex(2048);
        let (sd_tx, sd_rx) = watch::channel(false);
        let task = tokio::spawn(bridge_xmpp_streams(
            pc2,
            pu2,
            Arc::clone(&mode),
            mode_tx.subscribe(),
            sd_rx,
        ));

        mode.store(mode_u8(PresenceMode::Mobile), Ordering::Relaxed);
        let _ = mode_tx.send(PresenceMode::Mobile);
        tokio::time::sleep(Duration::from_millis(20)).await;

        c2.write_all(b"<presence id='acct-b'><show>chat</show></presence>")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(25)).await;
        let _ = sd_tx.send(true);
        drop(c2);

        let mut buf = Vec::new();
        u2.read_to_end(&mut buf).await.unwrap();
        task.await.unwrap().unwrap();
        let s2 = String::from_utf8(buf).unwrap();
        assert!(!s2.contains("acct-a"), "Account A presence must never leak into Account B");
        assert!(s2.contains("<presence id='acct-b'><show>mobile</show></presence>"));
    }
}

#[tokio::test]
async fn proxy_shutdown_and_restart_recovery_rebinds_preferred_ports() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "orb_proxy_restart_recovery_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let routes_file = tmp_dir.join("routes.json");
    let _ = std::fs::remove_file(&routes_file);

    // Reserve two free ports then release them to use as deterministic preferred ports.
    let cfg_port = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    };
    let xmpp_port = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    };

    let cfg = PresenceProxyConfig {
        preferred_config_port: Some(cfg_port),
        preferred_xmpp_port: Some(xmpp_port),
        routes_state_path: Some(routes_file.clone()),
    };

    let noop = Arc::new(|_h: ProxyHealth| {});
    let h1 = start_presence_proxy_with_config(PresenceMode::Online, cfg.clone(), noop.clone())
        .await
        .unwrap();
    assert_eq!(h1.config_port(), cfg_port);
    assert_eq!(h1.xmpp_port(), xmpp_port);
    // Online mode prioritizes direct launch (no proxy arg).
    assert!(launch_args_for_mode(PresenceMode::Online, Some(&h1)).is_empty());
    // Offline mode uses config proxy arg.
    assert_eq!(
        launch_args_for_mode(PresenceMode::Offline, Some(&h1)),
        vec![format!("--client-config-url=http://127.0.0.1:{cfg_port}")]
    );

    // Simulate Tray Quit / Orb restart: graceful shutdown releases listeners.
    h1.shutdown();
    tokio::time::sleep(Duration::from_millis(60)).await;

    // Second Orb instance restarts on the exact same preferred ports.
    let h2 = start_presence_proxy_with_config(PresenceMode::Online, cfg, noop)
        .await
        .unwrap();
    assert_eq!(h2.config_port(), cfg_port);
    assert_eq!(h2.xmpp_port(), xmpp_port);
    h2.shutdown();

    let _ = std::fs::remove_file(&routes_file);
    let _ = std::fs::remove_dir(&tmp_dir);
}

#[tokio::test]
async fn soak_test_chunked_utf8_xml_and_rapid_mode_switches() {
    // Run 300 iterations across 5 sequential sessions with varied chunk sizes (1..=17 bytes),
    // mixed UTF-8 party/team messages, roster queries, MUC stanzas, and live mode switches.
    let modes = [
        PresenceMode::Online,
        PresenceMode::Offline,
        PresenceMode::Mobile,
    ];

    for session in 0..5usize {
        let (mut client_end, proxy_client) = tokio::io::duplex(65536);
        let (proxy_upstream, mut upstream_end) = tokio::io::duplex(65536);
        let mode = Arc::new(AtomicU8::new(mode_u8(modes[session % 3])));
        let (mode_tx, mode_rx) = broadcast::channel(64);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let bridge = tokio::spawn(bridge_xmpp_streams(
            proxy_client,
            proxy_upstream,
            Arc::clone(&mode),
            mode_rx,
            shutdown_rx,
        ));

        let mut expected_party_msgs = Vec::new();
        let mut expected_rosters = Vec::new();
        let mut stream_bytes = Vec::new();

        for i in 0..60usize {
            let roster = format!("<iq id='s{session}-r{i}' type='get'><query xmlns='jabber:iq:roster'/></iq>");
            let party = format!(
                "<message type='groupchat' to='party@ares-parties.eu1.pvp.net'><body>Round {i}: Grüße 🎯 日本語 äöüß</body></message>"
            );
            let muc = format!(
                "<presence to='party@ares-parties.eu1.pvp.net/p{i}'><x xmlns='http://jabber.org/protocol/muc'/></presence>"
            );
            let global = format!(
                "<presence id='s{session}-g{i}'><show>chat</show><status>Map {i}</status><games><valorant/></games></presence>"
            );
            expected_rosters.push(roster.clone());
            expected_party_msgs.push(party.clone());
            stream_bytes.extend_from_slice(roster.as_bytes());
            stream_bytes.extend_from_slice(party.as_bytes());
            stream_bytes.extend_from_slice(muc.as_bytes());
            stream_bytes.extend_from_slice(global.as_bytes());
        }

        let writer = tokio::spawn(async move {
            let mut offset = 0usize;
            let mut step = 1usize;
            while offset < stream_bytes.len() {
                let end = (offset + step).min(stream_bytes.len());
                client_end.write_all(&stream_bytes[offset..end]).await.unwrap();
                offset = end;
                step = (step % 17) + 1;
                if offset % 512 == 0 {
                    let next_mode = modes[(offset / 512) % 3];
                    mode.store(mode_u8(next_mode), Ordering::Relaxed);
                    let _ = mode_tx.send(next_mode);
                }
            }
            client_end.shutdown().await.unwrap();
            drop(client_end);
            drop(shutdown_tx);
        });

        let mut received = Vec::new();
        upstream_end.read_to_end(&mut received).await.unwrap();
        writer.await.unwrap();
        bridge.await.unwrap().unwrap();

        let text = String::from_utf8(received).expect("soak output must be valid UTF-8");
        assert!(
            !text.contains('\u{FFFD}'),
            "soak session {session} produced UTF-8 replacement character"
        );
        for roster in &expected_rosters {
            assert!(text.contains(roster), "missing roster stanza in soak session {session}");
        }
        for party in &expected_party_msgs {
            assert!(text.contains(party), "missing party chat message in soak session {session}");
        }
    }
}

#[test]
fn unit_utf8_and_partial_presence_tag_boundaries() {
    let mut dec = Utf8ChunkDecoder::default();
    let mut pending = String::new();
    let msg = "<message><body>🔥Übung</body></message><presence id='x'><show>chat</show></presence>";
    let mut collected = String::new();
    for b in msg.as_bytes() {
        dec.decode_chunk(&[*b], &mut pending);
        let (out, rem, _) = process_xmpp_client_buffer(&pending, PresenceMode::Offline);
        collected.push_str(&out);
        pending = rem;
    }
    dec.flush(&mut pending);
    collected.push_str(&pending);
    assert_eq!(
        collected,
        "<message><body>🔥Übung</body></message><presence id='x'><show>offline</show></presence>"
    );
}
