//! Native Rust Deceive-style local Riot Client Config & XMPP Presence Proxy.
//!
//! Works with zero memory injection and zero Vanguard interaction:
//! 1. Local HTTP `ConfigProxy` forwards `clientconfig.rpg.riotgames.com` and redirects
//!    `chat.host` / `chat.port` / `chat.affinities` to our local `XmppProxy` on distinct loopback addresses.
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct UpstreamTarget {
    host: String,
    port: u16,
}

// Riot chooses a chat affinity after fetching the configuration. Preserve that
// decision using a different loopback address per endpoint, all on chat.port.
struct Routes {
    port: u16,
    endpoints: std::collections::HashMap<UpstreamTarget, std::net::Ipv4Addr>,
    listeners: tokio::sync::mpsc::UnboundedSender<(TcpListener, UpstreamTarget)>,
}

impl Routes {
    fn address(&mut self, host: &str, port: u16) -> Result<String, String> {
        let host = host.to_ascii_lowercase();
        if host.is_empty() || host == "unconfigured.chat.si.riotgames.com" {
            return Ok("127.0.0.1".into());
        }
        let region = host
            .strip_suffix(".chat.si.riotgames.com")
            .ok_or("Unexpected chat domain")?;
        if region.is_empty()
            || !region
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err("Invalid chat region".into());
        }
        let endpoint = UpstreamTarget { host, port };
        if let Some(ip) = self.endpoints.get(&endpoint) {
            return Ok(ip.to_string());
        }
        let slot = u8::try_from(self.endpoints.len() + 2).map_err(|_| "Too many chat routes")?;
        let ip = std::net::Ipv4Addr::new(127, 0, 0, slot);
        let socket = std::net::TcpListener::bind((ip, self.port)).map_err(|e| e.to_string())?;
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        let listener = TcpListener::from_std(socket).map_err(|e| e.to_string())?;
        self.listeners
            .send((listener, endpoint.clone()))
            .map_err(|_| "Chat router stopped")?;
        self.endpoints.insert(endpoint, ip);
        Ok(ip.to_string())
    }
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
    let (listeners, mut incoming) = tokio::sync::mpsc::unbounded_channel();
    let routes = Arc::new(Mutex::new(Routes {
        port: xmpp_port,
        endpoints: Default::default(),
        listeners,
    }));

    // Build self-signed TLS acceptor for Riot Client connections that insist on TLS.
    let tls_acceptor = build_local_tls_acceptor().ok();
    let tls_connector = build_upstream_tls_connector()?;

    // Spawn HTTP ConfigProxy
    {
        let target_map = routes;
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
                    if let Err(err) = handle_config_http(stream, &http_c, &target_c).await {
                        debug!("ConfigProxy connection ended: {err}");
                    }
                });
            }
        });
    }

    // Reserve the placeholder address, but never forward it to a guessed region.
    tokio::spawn(async move {
        while let Ok((socket, _)) = xmpp_listener.accept().await {
            drop(socket);
            debug!("Riot chat has not selected an affinity yet");
        }
    });
    let mode_c = mode.clone();
    let active_c = active_sessions.clone();
    let mode_tx_c = mode_tx.clone();
    tokio::spawn(async move {
        while let Some((listener, target)) = incoming.recv().await {
            let mode = mode_c.clone();
            let active = active_c.clone();
            let tx = mode_tx_c.clone();
            let acceptor = tls_acceptor.clone();
            let connector = tls_connector.clone();
            let notify = on_sessions_changed.clone();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let mode = mode.clone();
                    let active = active.clone();
                    let rx = tx.subscribe();
                    let target = target.clone();
                    let acceptor = acceptor.clone();
                    let connector = connector.clone();
                    let notify = notify.clone();
                    tokio::spawn(async move {
                        notify(active.fetch_add(1, Ordering::Relaxed) + 1);
                        if let Err(err) =
                            handle_xmpp_client(stream, acceptor, connector, target, mode, rx).await
                        {
                            debug!("XmppProxy session ended: {err}");
                        }
                        notify(active.fetch_sub(1, Ordering::Relaxed) - 1);
                    });
                }
            });
        }
    });

    info!("Presence proxy listening (config=127.0.0.1:{config_port}, xmpp=127.0.0.1:{xmpp_port})");

    Ok(PresenceProxyHandle {
        config_port,
        mode,
        active_sessions,
        mode_tx,
    })
}

fn build_local_tls_acceptor() -> Result<TlsAcceptor, String> {
    let cert =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string(), "localhost".to_string()])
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
    routes: &Arc<Mutex<Routes>>,
) -> Result<(), String> {
    let mut buf = vec![0u8; 16384];
    let mut total = 0usize;
    let header_end = loop {
        let n = stream
            .read(&mut buf[total..])
            .await
            .map_err(|e| e.to_string())?;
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
        let mut routes = routes.lock().map_err(|_| "Chat routes unavailable")?;
        rewrite_client_config_json(&raw_body, &mut routes)?.unwrap_or_else(|| raw_body.to_vec())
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
    stream
        .write_all(resp_header.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stream
        .write_all(&final_body)
        .await
        .map_err(|e| e.to_string())?;
    let _ = stream.shutdown().await;
    Ok(())
}

fn rewrite_client_config_json(raw: &[u8], routes: &mut Routes) -> Result<Option<Vec<u8>>, String> {
    let Ok(mut val) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return Ok(None);
    };
    let Some(obj) = val.as_object_mut() else {
        return Ok(None);
    };
    if !obj.contains_key("chat.host") && !obj.contains_key("chat.affinities") {
        return Ok(None);
    }
    let port = obj
        .get("chat.port")
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
        .unwrap_or(5223);
    if let Some(host) = obj
        .get_mut("chat.host")
        .and_then(|v| v.as_str().map(str::to_owned))
    {
        obj.insert("chat.host".into(), routes.address(&host, port)?.into());
    }
    if let Some(map) = obj
        .get_mut("chat.affinities")
        .and_then(|v| v.as_object_mut())
    {
        for value in map.values_mut() {
            if let Some(host) = value.as_str() {
                *value = routes.address(host, port)?.into();
            }
        }
    }
    obj.insert("chat.port".into(), routes.port.into());
    obj.insert("chat.allow_bad_cert.enabled".into(), true.into());
    obj.insert("chat.use_tls.enabled".into(), false.into());
    serde_json::to_vec(&val)
        .map(Some)
        .map_err(|e| e.to_string())
}

async fn handle_xmpp_client(
    stream: TcpStream,
    acceptor: Option<TlsAcceptor>,
    connector: TlsConnector,
    target: UpstreamTarget,
    mode: Arc<AtomicU8>,
    mode_rx: broadcast::Receiver<PresenceMode>,
) -> Result<(), String> {
    // Auto-detect TLS ClientHello (0x16) vs plaintext XML on localhost.
    let mut first = [0u8; 1];
    let peeked = stream.peek(&mut first).await.map_err(|e| e.to_string())?;
    if peeked == 0 {
        return Ok(());
    }

    let upstream_tcp = TcpStream::connect((target.host.as_str(), target.port))
        .await
        .map_err(|e| {
            format!(
                "Upstream XMPP connect failed ({}:{}): {e}",
                target.host, target.port
            )
        })?;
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
    let mut u2c = tokio::spawn(async move {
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
        let _ = client_write.shutdown().await;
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
        tokio::select! {
            _ = &mut u2c => break,
            res = client_read.read(&mut buf) => {
                match res {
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
    let mut search_from = 0usize;
    while let Some(rel) = out[search_from..].find(&open_prefix) {
        let start = search_from + rel;
        let after = start + open_prefix.len();
        if let Some(ch) = out[after..].chars().next()
            && !matches!(ch, '>' | '/' | ' ' | '\t' | '\r' | '\n')
        {
            search_from = after;
            continue;
        }
        let Some(open_end_rel) = out[start..].find('>') else {
            break;
        };
        let open_end = start + open_end_rel;
        if out[..open_end].ends_with('/') {
            out.replace_range(start..=open_end, "");
            search_from = start;
        } else if let Some(close_rel) = out[open_end + 1..].find(&close_tag) {
            let end = open_end + 1 + close_rel + close_tag.len();
            out.replace_range(start..end, "");
            search_from = start;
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
        assert_eq!(
            mobile_out,
            r#"<presence id="p1"><show>mobile</show></presence>"#
        );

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
        assert_eq!(
            out2,
            "<presence id='p2'><show>offline</show></presence><message/>"
        );
    }

    #[tokio::test]
    #[ignore = "Opt-in connectivity check against a real Riot chat endpoint"]
    async fn verify_chat_tls() {
        let host = std::env::var("ORB_TEST_CHAT_HOST").unwrap();
        assert!(host.ends_with(".chat.si.riotgames.com"));
        let socket = TcpStream::connect((host.as_str(), 5223)).await.unwrap();
        let name = ServerName::try_from(host).unwrap();
        let mut tls = build_upstream_tls_connector().unwrap().connect(name, socket).await.unwrap();
        tls.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn riot_selects_the_correct_region_even_after_config_refresh() {
        let reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = reservation.local_addr().unwrap().port();
        let (listeners, mut incoming) = tokio::sync::mpsc::unbounded_channel();
        let mut routes = Routes {
            port,
            endpoints: Default::default(),
            listeners,
        };
        let raw = serde_json::json!({
            "chat.host":"unconfigured.chat.si.riotgames.com",
            "chat.port":5223,
            "chat.affinities":{"asia":"jp1.chat.si.riotgames.com","eu":"euw1.chat.si.riotgames.com","euw1":"euw1.chat.si.riotgames.com"},
            "chat.affinity_domains":{"asia":"jp1","eu":"eu1"}
        });
        let config = |value: serde_json::Value, routes: &mut Routes| -> serde_json::Value {
            serde_json::from_slice(
                &rewrite_client_config_json(value.to_string().as_bytes(), routes)
                    .unwrap()
                    .unwrap(),
            )
            .unwrap()
        };
        let parsed = config(raw.clone(), &mut routes);
        assert_eq!(parsed["chat.port"], port);
        assert_eq!(
            parsed["chat.affinity_domains"],
            raw["chat.affinity_domains"]
        );
        let map = &parsed["chat.affinities"];
        assert_ne!(map["eu"], map["asia"]);
        assert_eq!(map["eu"], map["euw1"]);
        assert_eq!(config(raw, &mut routes), parsed);
        let other = config(
            serde_json::json!({"chat.host":"na2.chat.si.riotgames.com"}),
            &mut routes,
        );
        assert_ne!(other["chat.host"], map["eu"]);
        assert_eq!(routes.endpoints.len(), 3);
        for _ in 0..3 {
            let (listener, target) = incoming.try_recv().unwrap();
            let addr = listener.local_addr().unwrap();
            assert!(addr.ip().is_loopback());
            let ip = match target.host.as_str() {
                "jp1.chat.si.riotgames.com" => &map["asia"],
                "euw1.chat.si.riotgames.com" => &map["eu"],
                "na2.chat.si.riotgames.com" => &other["chat.host"],
                _ => panic!("unexpected destination"),
            };
            assert_eq!(target.port, 5223);
            let client = TcpStream::connect((ip.as_str().unwrap(), port))
                .await
                .unwrap();
            assert_eq!(client.peer_addr().unwrap(), addr);
            let _ = listener.accept().await.unwrap();
        }
        assert!(routes.address("example.org", 5223).is_err());
    }
}
