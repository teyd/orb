//! Native Rust Deceive-style local Riot Client Config & XMPP Presence Proxy.
//!
//! Works with zero memory injection and zero Vanguard interaction:
//! 1. Local HTTP `ConfigProxy` forwards `clientconfig.rpg.riotgames.com` and redirects
//!    `chat.host` / `chat.port` / `chat.affinities` to our local `XmppProxy` on `127.0.0.1`.
//! 2. Local `XmppProxy` auto-detects plaintext vs TLS from Riot Client (first byte `0x16`),
//!    connects upstream to Riot's real XMPP server over verified TLS, and rewrites ONLY
//!    global `<presence>` stanzas (without `to="..."`), leaving MUC party/team/agent-select
//!    chats 100% untouched.
//! 3. Supports live mode switching (`Online` / `Offline` / `Mobile`) without restarting
//!    Riot Client by caching the last unmodified global `<presence>` stanza and injecting
//!    the rewritten stanza immediately into the active upstream XMPP stream.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::{debug, info};

use crate::models::PresenceMode;

const UPSTREAM_CONFIG_HOST: &str = "https://clientconfig.rpg.riotgames.com";

#[derive(Debug, Clone)]
struct UpstreamTarget {
    host: String,
    port: u16,
}

#[derive(Clone)]
pub struct PresenceProxyHandle {
    config_port: u16,
    mode: Arc<AtomicU8>,
    active_sessions: Arc<AtomicUsize>,
    mode_tx: broadcast::Sender<PresenceMode>,
}

impl PresenceProxyHandle {
    pub fn config_port(&self) -> u16 {
        self.config_port
    }

    pub fn client_config_arg(&self) -> String {
        format!("--client-config-url=http://127.0.0.1:{}", self.config_port)
    }

    pub fn mode(&self) -> PresenceMode {
        u8_to_mode(self.mode.load(Ordering::Relaxed))
    }

    pub fn set_mode(&self, mode: PresenceMode) {
        self.mode.store(mode_to_u8(mode), Ordering::Relaxed);
        let _ = self.mode_tx.send(mode);
    }

    pub fn active_sessions(&self) -> usize {
        self.active_sessions.load(Ordering::Relaxed)
    }
}

fn mode_to_u8(m: PresenceMode) -> u8 {
    match m {
        PresenceMode::Online => 0,
        PresenceMode::Offline => 1,
        PresenceMode::Mobile => 2,
    }
}

fn u8_to_mode(v: u8) -> PresenceMode {
    match v {
        1 => PresenceMode::Offline,
        2 => PresenceMode::Mobile,
        _ => PresenceMode::Online,
    }
}

/// Start both the local HTTP ConfigProxy and local XMPP Proxy on ephemeral loopback ports.
pub async fn start_presence_proxy(
    initial_mode: PresenceMode,
    on_sessions_changed: Arc<dyn Fn(usize) + Send + Sync>,
) -> Result<PresenceProxyHandle, String> {
    let config_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed to bind local config proxy: {e}"))?;
    let config_port = config_listener
        .local_addr()
        .map_err(|e| format!("Failed to read config proxy port: {e}"))?
        .port();

    let xmpp_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed to bind local XMPP proxy: {e}"))?;
    let xmpp_port = xmpp_listener
        .local_addr()
        .map_err(|e| format!("Failed to read XMPP proxy port: {e}"))?
        .port();

    let mode = Arc::new(AtomicU8::new(mode_to_u8(initial_mode)));
    let active_sessions = Arc::new(AtomicUsize::new(0));
    let (mode_tx, _) = broadcast::channel::<PresenceMode>(16);
    let upstream_target: Arc<Mutex<Option<UpstreamTarget>>> = Arc::new(Mutex::new(None));

    // Build self-signed TLS acceptor for Riot Client connections that insist on TLS.
    let tls_acceptor = build_local_tls_acceptor().ok();
    let tls_connector = build_upstream_tls_connector()?;

    // Spawn HTTP ConfigProxy
    {
        let target_map = Arc::clone(&upstream_target);
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(12))
            .build()
            .map_err(|e| format!("Failed to build config proxy HTTP client: {e}"))?;
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = config_listener.accept().await else {
                    break;
                };
                let http_c = http.clone();
                let target_c = Arc::clone(&target_map);
                tokio::spawn(async move {
                    if let Err(err) = handle_config_http(stream, &http_c, xmpp_port, &target_c).await {
                        debug!("ConfigProxy connection ended: {err}");
                    }
                });
            }
        });
    }

    // Spawn XMPP Proxy
    {
        let mode_c = Arc::clone(&mode);
        let active_c = Arc::clone(&active_sessions);
        let mode_tx_c = mode_tx.clone();
        let target_c = Arc::clone(&upstream_target);
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = xmpp_listener.accept().await else {
                    break;
                };
                let mode_i = Arc::clone(&mode_c);
                let active_i = Arc::clone(&active_c);
                let mode_rx = mode_tx_c.subscribe();
                let target_i = Arc::clone(&target_c);
                let acceptor_i = tls_acceptor.clone();
                let connector_i = tls_connector.clone();
                let cb = Arc::clone(&on_sessions_changed);
                tokio::spawn(async move {
                    let count = active_i.fetch_add(1, Ordering::Relaxed) + 1;
                    cb(count);
                    if let Err(err) = handle_xmpp_client(
                        stream,
                        acceptor_i,
                        connector_i,
                        target_i,
                        mode_i,
                        mode_rx,
                    )
                    .await
                    {
                        debug!("XmppProxy session ended: {err}");
                    }
                    let count = active_i.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
                    cb(count);
                });
            }
        });
    }

    info!(
        "Presence proxy listening (config=127.0.0.1:{config_port}, xmpp=127.0.0.1:{xmpp_port})"
    );

    Ok(PresenceProxyHandle {
        config_port,
        mode,
        active_sessions,
        mode_tx,
    })
}

fn build_local_tls_acceptor() -> Result<TlsAcceptor, String> {
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string(), "localhost".to_string()])
        .map_err(|e| format!("rcgen failed: {e}"))?;
    let cert_der = cert.cert.der().clone();
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.key_pair.serialize_der().into());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("rustls protocol versions failed: {e}"))?
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .map_err(|e| format!("rustls ServerConfig failed: {e}"))?;
    Ok(TlsAcceptor::from(Arc::new(cfg)))
}

fn build_upstream_tls_connector() -> Result<TlsConnector, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("rustls protocol versions failed: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(cfg)))
}

async fn handle_config_http(
    mut stream: TcpStream,
    http: &reqwest::Client,
    xmpp_port: u16,
    upstream_target: &Arc<Mutex<Option<UpstreamTarget>>>,
) -> Result<(), String> {
    let mut buf = vec![0u8; 16384];
    let mut total = 0usize;
    let header_end = loop {
        let n = stream.read(&mut buf[total..]).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        total += n;
        if let Some(pos) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if total >= buf.len() {
            return Err("HTTP request headers too large".to_string());
        }
    };

    let req_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = req_str.split("\r\n");
    let first_line = lines.next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");
    if !path.starts_with('/') {
        return Err("Invalid request path".to_string());
    }

    let url = format!("{UPSTREAM_CONFIG_HOST}{path}");
    let req_method = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut req = http.request(req_method, &url);
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            let n = name.trim();
            if n.eq_ignore_ascii_case("host")
                || n.eq_ignore_ascii_case("accept-encoding")
                || n.eq_ignore_ascii_case("connection")
                || n.eq_ignore_ascii_case("content-length")
            {
                continue;
            }
            req = req.header(n, val.trim());
        }
    }

    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let raw_body = resp.bytes().await.map_err(|e| e.to_string())?;

    let final_body = if content_type.contains("json") {
        rewrite_client_config_json(&raw_body, xmpp_port, upstream_target).unwrap_or_else(|| raw_body.to_vec())
    } else {
        raw_body.to_vec()
    };

    let resp_header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or("OK"),
        content_type,
        final_body.len()
    );
    stream.write_all(resp_header.as_bytes()).await.map_err(|e| e.to_string())?;
    stream.write_all(&final_body).await.map_err(|e| e.to_string())?;
    let _ = stream.shutdown().await;
    Ok(())
}

/// Rewrite Riot Client config JSON so chat connects to `127.0.0.1:{xmpp_port}` while capturing
/// the real upstream chat host and port.
fn rewrite_client_config_json(
    raw: &[u8],
    xmpp_port: u16,
    upstream_target: &Arc<Mutex<Option<UpstreamTarget>>>,
) -> Option<Vec<u8>> {
    let mut val: serde_json::Value = serde_json::from_slice(raw).ok()?;
    let obj = val.as_object_mut()?;

    let mut discovered_host: Option<String> = None;
    let discovered_port: u16 = obj
        .get("chat.port")
        .and_then(|v| v.as_u64())
        .map(|p| p as u16)
        .unwrap_or(5223);

    if let Some(h) = obj.get("chat.host").and_then(|v| v.as_str())
        && !h.is_empty()
        && h != "127.0.0.1"
    {
        discovered_host = Some(h.to_string());
    }

    if let Some(affinities) = obj.get_mut("chat.affinities").and_then(|v| v.as_object_mut()) {
        for (_region, host_val) in affinities.iter_mut() {
            if let Some(h) = host_val.as_str()
                && !h.is_empty()
                && h != "127.0.0.1"
            {
                if discovered_host.is_none() {
                    discovered_host = Some(h.to_string());
                }
                *host_val = serde_json::Value::String("127.0.0.1".to_string());
            }
        }
    }

    if let Some(host) = discovered_host {
        if let Ok(mut lock) = upstream_target.lock() {
            *lock = Some(UpstreamTarget {
                host,
                port: discovered_port,
            });
        }
        obj.insert("chat.host".to_string(), serde_json::Value::String("127.0.0.1".to_string()));
        obj.insert("chat.port".to_string(), serde_json::Value::Number(xmpp_port.into()));
        obj.insert("chat.allow_bad_cert.enabled".to_string(), serde_json::Value::Bool(true));
        obj.insert("chat.use_tls.enabled".to_string(), serde_json::Value::Bool(false));
        return serde_json::to_vec(&val).ok();
    }

    None
}

async fn handle_xmpp_client(
    stream: TcpStream,
    acceptor: Option<TlsAcceptor>,
    connector: TlsConnector,
    upstream_target: Arc<Mutex<Option<UpstreamTarget>>>,
    mode: Arc<AtomicU8>,
    mode_rx: broadcast::Receiver<PresenceMode>,
) -> Result<(), String> {
    let target = upstream_target
        .lock()
        .ok()
        .and_then(|t| t.clone())
        .ok_or_else(|| "No upstream Riot chat host discovered yet".to_string())?;

    // Auto-detect TLS ClientHello (0x16) vs plaintext XML on localhost.
    let mut first = [0u8; 1];
    stream.peek(&mut first).await.map_err(|e| e.to_string())?;

    let upstream_tcp = TcpStream::connect((target.host.as_str(), target.port))
        .await
        .map_err(|e| format!("Upstream XMPP connect failed ({}:{}): {e}", target.host, target.port))?;
    let server_name = ServerName::try_from(target.host.clone())
        .map_err(|e| format!("Invalid upstream SNI {}: {e}", target.host))?;
    let upstream_tls = connector
        .connect(server_name, upstream_tcp)
        .await
        .map_err(|e| format!("Upstream XMPP TLS handshake failed: {e}"))?;

    if first[0] == 0x16 {
        let acc = acceptor.ok_or_else(|| "Local TLS acceptor unavailable".to_string())?;
        let client_tls = acc
            .accept(stream)
            .await
            .map_err(|e| format!("Local XMPP TLS handshake failed: {e}"))?;
        bridge_xmpp_streams(client_tls, upstream_tls, mode, mode_rx).await
    } else {
        bridge_xmpp_streams(stream, upstream_tls, mode, mode_rx).await
    }
}

async fn bridge_xmpp_streams<C, U>(
    client: C,
    upstream: U,
    mode: Arc<AtomicU8>,
    mut mode_rx: broadcast::Receiver<PresenceMode>,
) -> Result<(), String>
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    U: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut client_read, mut client_write) = tokio::io::split(client);
    let (mut up_read, up_write) = tokio::io::split(upstream);
    let up_write = Arc::new(tokio::sync::Mutex::new(up_write));
    let last_presence: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    // Task 1: Upstream -> Client (passthrough)
    let u2c = tokio::spawn(async move {
        let mut buf = vec![0u8; 16384];
        loop {
            match up_read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if client_write.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    // Task 2: Live mode-switch injector (writes rewritten cached presence immediately to upstream)
    let up_write_switch = Arc::clone(&up_write);
    let last_presence_switch = Arc::clone(&last_presence);
    let switch_task = tokio::spawn(async move {
        while let Ok(new_mode) = mode_rx.recv().await {
            let cached = last_presence_switch.lock().ok().and_then(|g| g.clone());
            if let Some(raw_stanza) = cached {
                let rewritten = rewrite_global_presence_stanza(&raw_stanza, new_mode);
                let mut w = up_write_switch.lock().await;
                if w.write_all(rewritten.as_bytes()).await.is_err() {
                    break;
                }
                let _ = w.flush().await;
            }
        }
    });

    // Task 3: Client -> Upstream (intercepts global `<presence>` stanzas only)
    let mut buf = vec![0u8; 16384];
    let mut pending = String::new();
    loop {
        match client_read.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let chunk = String::from_utf8_lossy(&buf[..n]);
                pending.push_str(&chunk);
                let cur_mode = u8_to_mode(mode.load(Ordering::Relaxed));
                let (out, remainder, maybe_global) = process_xmpp_client_buffer(&pending, cur_mode);
                pending = remainder;
                if let Some(raw_global) = maybe_global
                    && let Ok(mut guard) = last_presence.lock()
                {
                    *guard = Some(raw_global);
                }
                if !out.is_empty() {
                    let mut w = up_write.lock().await;
                    if w.write_all(out.as_bytes()).await.is_err() {
                        break;
                    }
                }
            }
        }
    }

    u2c.abort();
    switch_task.abort();
    Ok(())
}

/// Process a client->upstream XMPP text buffer.
/// Any complete global `<presence>` stanza (without `to="..."`) is rewritten according to `mode`,
/// and the last unmodified global `<presence>` stanza is returned for live mode-switching.
/// Incomplete `<presence` fragments at the tail are kept in `remainder` until the next chunk.
pub fn process_xmpp_client_buffer(
    input: &str,
    mode: PresenceMode,
) -> (String, String, Option<String>) {
    let mut out = String::with_capacity(input.len());
    let mut last_global: Option<String> = None;
    let mut pos = 0usize;

    while let Some(rel_start) = input[pos..].find("<presence") {
        let start = pos + rel_start;
        // Verify tag boundary (`<presence>`, `<presence `, `<presence/`).
        let after_tag = start + "<presence".len();
        if let Some(next_ch) = input[after_tag..].chars().next()
            && !matches!(next_ch, '>' | '/' | ' ' | '\t' | '\r' | '\n')
        {
            out.push_str(&input[pos..after_tag]);
            pos = after_tag;
            continue;
        }

        // Flush everything before `<presence`.
        out.push_str(&input[pos..start]);

        // Find end of opening tag `>`.
        let Some(open_end_rel) = input[start..].find('>') else {
            return (out, input[start..].to_string(), last_global);
        };
        let open_end = start + open_end_rel;
        let self_closing = input[..open_end].ends_with('/');

        let stanza_end = if self_closing {
            open_end + 1
        } else if let Some(close_rel) = input[open_end + 1..].find("</presence>") {
            open_end + 1 + close_rel + "</presence>".len()
        } else {
            // Incomplete stanza — wait for the next TCP chunk.
            return (out, input[start..].to_string(), last_global);
        };

        let stanza = &input[start..stanza_end];
        let open_tag = &input[start..=open_end];
        let is_muc_or_targeted = open_tag.contains(" to=\"") || open_tag.contains(" to='");
        if is_muc_or_targeted {
            // Party / Agent Select / Team MUC presence — pass through 100% untouched.
            out.push_str(stanza);
        } else {
            last_global = Some(stanza.to_string());
            out.push_str(&rewrite_global_presence_stanza(stanza, mode));
        }
        pos = stanza_end;
    }

    // Hold back a trailing partial `<pres...` prefix if the chunk split mid-tag.
    let tail = &input[pos..];
    if let Some(lt) = tail.rfind('<')
        && "<presence".starts_with(&tail[lt..])
    {
        out.push_str(&tail[..lt]);
        return (out, tail[lt..].to_string(), last_global);
    }

    out.push_str(tail);
    (out, String::new(), last_global)
}

/// Rewrite a single global `<presence>...</presence>` stanza according to `PresenceMode`.
pub fn rewrite_global_presence_stanza(stanza: &str, mode: PresenceMode) -> String {
    if mode == PresenceMode::Online {
        return stanza.to_string();
    }

    let show_val = match mode {
        PresenceMode::Offline => "offline",
        PresenceMode::Mobile => "mobile",
        PresenceMode::Online => unreachable!(),
    };

    // Expand self-closing `<presence .../>` into `<presence ...><show>...</show></presence>`.
    if let Some(stripped) = stanza.strip_suffix("/>") {
        return format!("{stripped}><show>{show_val}</show></presence>");
    }

    let mut s = stanza.to_string();
    s = strip_xml_element(&s, "show");
    s = strip_xml_element(&s, "status");
    s = strip_xml_element(&s, "games");

    if let Some(close_idx) = s.rfind("</presence>") {
        s.insert_str(close_idx, &format!("<show>{show_val}</show>"));
    }
    s
}

fn strip_xml_element(xml: &str, tag: &str) -> String {
    let open_prefix = format!("<{tag}");
    let close_tag = format!("</{tag}>");
    let mut out = xml.to_string();
    while let Some(start) = out.find(&open_prefix) {
        let after = start + open_prefix.len();
        if let Some(ch) = out[after..].chars().next()
            && !matches!(ch, '>' | '/' | ' ' | '\t' | '\r' | '\n')
        {
            break;
        }
        let Some(open_end_rel) = out[start..].find('>') else {
            break;
        };
        let open_end = start + open_end_rel;
        if out[..open_end].ends_with('/') {
            out.replace_range(start..=open_end, "");
        } else if let Some(close_rel) = out[open_end + 1..].find(&close_tag) {
            let end = open_end + 1 + close_rel + close_tag.len();
            out.replace_range(start..end, "");
        } else {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_global_presence_to_offline_and_mobile_while_preserving_muc() {
        let global = r#"<presence id="p1"><show>chat</show><status>In Queue</status><games><valorant><st>chat</st></valorant></games></presence>"#;
        let muc = r#"<presence to="party-123@ares-parties.eu1.pvp.net/self"><x xmlns="http://jabber.org/protocol/muc"/></presence>"#;
        let combined = format!("{global}{muc}");

        let (off_out, rem, cached) = process_xmpp_client_buffer(&combined, PresenceMode::Offline);
        assert!(rem.is_empty());
        assert_eq!(cached.as_deref(), Some(global));
        assert!(off_out.contains(r#"<presence id="p1"><show>offline</show></presence>"#));
        assert!(!off_out.contains("<games>"));
        assert!(!off_out.contains("<status>"));
        // MUC stanza must remain 100% untouched.
        assert!(off_out.contains(muc));

        let mobile_out = rewrite_global_presence_stanza(global, PresenceMode::Mobile);
        assert_eq!(mobile_out, r#"<presence id="p1"><show>mobile</show></presence>"#);

        let online_out = rewrite_global_presence_stanza(global, PresenceMode::Online);
        assert_eq!(online_out, global);
    }

    #[test]
    fn buffers_split_presence_chunks_cleanly() {
        let part1 = "<iq id='1'/><presence id='p2'><show>chat</show>";
        let part2 = "<games><valorant/></games></presence><message/>";
        let (out1, rem1, cached1) = process_xmpp_client_buffer(part1, PresenceMode::Offline);
        assert_eq!(out1, "<iq id='1'/>");
        assert!(cached1.is_none());
        assert_eq!(rem1, "<presence id='p2'><show>chat</show>");

        let mut next = rem1;
        next.push_str(part2);
        let (out2, rem2, cached2) = process_xmpp_client_buffer(&next, PresenceMode::Offline);
        assert!(rem2.is_empty());
        assert!(cached2.is_some());
        assert_eq!(out2, "<presence id='p2'><show>offline</show></presence><message/>");
    }

    #[test]
    fn rewrites_client_config_json_and_captures_upstream_host() {
        let raw = serde_json::json!({
            "chat.host": "eu1.chat.si.riotgames.com",
            "chat.port": 5223,
            "chat.affinities": {
                "eu1": "eu1.chat.si.riotgames.com",
                "eu2": "eu2.chat.si.riotgames.com"
            },
            "chat.use_tls.enabled": true
        });
        let target = Arc::new(Mutex::new(None));
        let rewritten = rewrite_client_config_json(raw.to_string().as_bytes(), 54321, &target)
            .expect("config rewritten");
        let parsed: serde_json::Value = serde_json::from_slice(&rewritten).unwrap();
        assert_eq!(parsed["chat.host"], "127.0.0.1");
        assert_eq!(parsed["chat.port"], 54321);
        assert_eq!(parsed["chat.affinities"]["eu1"], "127.0.0.1");
        assert_eq!(parsed["chat.use_tls.enabled"], false);
        assert_eq!(parsed["chat.allow_bad_cert.enabled"], true);

        let captured = target.lock().unwrap().clone().unwrap();
        assert_eq!(captured.host, "eu1.chat.si.riotgames.com");
        assert_eq!(captured.port, 5223);
    }
}
