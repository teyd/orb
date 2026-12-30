//! Native Rust Deceive-style local Riot Client Config & XMPP Presence Proxy.
//!
//! Works with zero memory injection and zero Vanguard interaction:
//! 1. Local HTTP `ConfigProxy` forwards `clientconfig.rpg.riotgames.com` and redirects
//!    `chat.host` / `chat.port` / `chat.affinities` to our local `XmppProxy` on distinct loopback addresses.
//! 2. Local `XmppProxy` auto-detects plaintext vs TLS from Riot Client (first byte `0x16`),
//!    connects upstream to Riot's real XMPP server over verified TLS, and rewrites ONLY
//!    global `<presence>` stanzas (without `to="..."` and not `type="unavailable"`), leaving
//!    MUC party/team/agent-select chats and roster `<iq>` stanzas 100% untouched.
//! 3. Supports live mode switching (`Online` / `Offline` / `Mobile`) without restarting
//!    Riot Client by caching the last unmodified global `<presence>` stanza and injecting
//!    the rewritten stanza immediately into the active upstream XMPP stream.
//! 4. Uses stable preferred loopback ports and persists active affinity routes so Orb restarts
//!    and updates can rebind the same local endpoints and avoid orphaned Riot chat connections.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tracing::{debug, info, warn};

use crate::models::PresenceMode;

const UPSTREAM_CONFIG_HOST: &str = "https://clientconfig.rpg.riotgames.com";
const DEFAULT_CONFIG_PORT: u16 = 52230;
const DEFAULT_XMPP_PORT: u16 = 52231;
const MAX_PENDING_XMPP_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct UpstreamTarget {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedRoute {
    slot: u8,
    host: String,
    port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedRoutesFile {
    xmpp_port: u16,
    routes: Vec<PersistedRoute>,
}

/// Configuration for starting the local presence proxy.
#[derive(Debug, Clone)]
pub struct PresenceProxyConfig {
    pub preferred_config_port: Option<u16>,
    pub preferred_xmpp_port: Option<u16>,
    pub routes_state_path: Option<PathBuf>,
}

impl Default for PresenceProxyConfig {
    fn default() -> Self {
        Self {
            preferred_config_port: Some(DEFAULT_CONFIG_PORT),
            preferred_xmpp_port: Some(DEFAULT_XMPP_PORT),
            routes_state_path: Some(default_routes_state_path()),
        }
    }
}

impl PresenceProxyConfig {
    /// Ephemeral configuration for isolated offline tests.
    pub fn ephemeral(routes_state_path: Option<PathBuf>) -> Self {
        Self {
            preferred_config_port: None,
            preferred_xmpp_port: None,
            routes_state_path,
        }
    }
}

pub fn default_routes_state_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Orb").join("presence_routes.json")
}

// Riot chooses a chat affinity after fetching the configuration. Preserve that
// decision using a different loopback address per endpoint, all on chat.port.
struct Routes {
    port: u16,
    endpoints: std::collections::HashMap<UpstreamTarget, std::net::Ipv4Addr>,
    listeners: tokio::sync::mpsc::UnboundedSender<(TcpListener, UpstreamTarget)>,
    state_path: Option<PathBuf>,
}

impl Routes {
    fn address(&mut self, host: &str, port: u16) -> Result<String, String> {
        let host = host.to_ascii_lowercase();
        if host.is_empty() || host == "unconfigured.chat.si.riotgames.com" {
            return Ok("127.0.0.1".into());
        }
        validate_chat_host(&host)?;
        let endpoint = UpstreamTarget { host, port };
        if let Some(ip) = self.endpoints.get(&endpoint) {
            return Ok(ip.to_string());
        }
        let slot = self.next_free_slot()?;
        let ip = std::net::Ipv4Addr::new(127, 0, 0, slot);
        self.bind_and_register(ip, endpoint)?;
        self.persist();
        Ok(ip.to_string())
    }

    fn next_free_slot(&self) -> Result<u8, String> {
        for slot in 2u8..=254u8 {
            let candidate = std::net::Ipv4Addr::new(127, 0, 0, slot);
            if !self.endpoints.values().any(|ip| *ip == candidate) {
                return Ok(slot);
            }
        }
        Err("Too many chat routes".into())
    }

    fn bind_and_register(
        &mut self,
        ip: std::net::Ipv4Addr,
        endpoint: UpstreamTarget,
    ) -> Result<(), String> {
        let socket = std::net::TcpListener::bind((ip, self.port)).map_err(|e| e.to_string())?;
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        let listener = TcpListener::from_std(socket).map_err(|e| e.to_string())?;
        self.listeners
            .send((listener, endpoint.clone()))
            .map_err(|_| "Chat router stopped")?;
        self.endpoints.insert(endpoint, ip);
        Ok(())
    }

    fn restore_persisted(&mut self) -> usize {
        let Some(path) = self.state_path.clone() else {
            return 0;
        };
        let Ok(raw) = std::fs::read(&path) else {
            return 0;
        };
        let Ok(saved) = serde_json::from_slice::<PersistedRoutesFile>(&raw) else {
            return 0;
        };
        if saved.xmpp_port != self.port {
            return 0;
        }
        let mut restored = 0usize;
        for entry in saved.routes {
            if entry.slot < 2 || entry.slot > 254 {
                continue;
            }
            let host = entry.host.to_ascii_lowercase();
            if validate_chat_host(&host).is_err() || entry.port == 0 {
                continue;
            }
            let ip = std::net::Ipv4Addr::new(127, 0, 0, entry.slot);
            let endpoint = UpstreamTarget {
                host,
                port: entry.port,
            };
            if self.endpoints.contains_key(&endpoint)
                || self.endpoints.values().any(|existing| *existing == ip)
            {
                continue;
            }
            if self.bind_and_register(ip, endpoint).is_ok() {
                restored += 1;
            }
        }
        restored
    }

    fn persist(&self) {
        let Some(path) = &self.state_path else {
            return;
        };
        let mut routes: Vec<PersistedRoute> = self
            .endpoints
            .iter()
            .map(|(target, ip)| PersistedRoute {
                slot: ip.octets()[3],
                host: target.host.clone(),
                port: target.port,
            })
            .collect();
        routes.sort_by_key(|r| r.slot);
        let payload = PersistedRoutesFile {
            xmpp_port: self.port,
            routes,
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&payload) {
            let _ = write_atomic(path, &bytes);
        }
    }
}

fn validate_chat_host(host: &str) -> Result<(), String> {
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
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    if std::fs::rename(&tmp, path).is_err() {
        std::fs::copy(&tmp, path)?;
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProxyHealth {
    pub active_sessions: usize,
    pub local_tls_rejected: bool,
}

#[derive(Clone)]
pub struct PresenceProxyHandle {
    config_port: u16,
    xmpp_port: u16,
    mode: Arc<AtomicU8>,
    active_sessions: Arc<AtomicUsize>,
    local_tls_rejected: Arc<AtomicBool>,
    mode_tx: broadcast::Sender<PresenceMode>,
    shutdown_tx: watch::Sender<bool>,
}

impl PresenceProxyHandle {
    pub fn config_port(&self) -> u16 {
        self.config_port
    }

    pub fn xmpp_port(&self) -> u16 {
        self.xmpp_port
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

    pub fn local_tls_rejected(&self) -> bool {
        self.local_tls_rejected.load(Ordering::Relaxed)
    }

    pub fn health(&self) -> ProxyHealth {
        ProxyHealth {
            active_sessions: self.active_sessions(),
            local_tls_rejected: self.local_tls_rejected(),
        }
    }

    /// Gracefully stop accepting new proxy connections and close active bridged streams.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

/// Choose Riot Client launch arguments for the requested presence mode.
/// Online mode always launches Riot Client directly without `--client-config-url`.
pub fn launch_args_for_mode(
    mode: PresenceMode,
    proxy: Option<&PresenceProxyHandle>,
) -> Vec<String> {
    if mode == PresenceMode::Online {
        return Vec::new();
    }
    proxy
        .map(|h| h.client_config_arg())
        .into_iter()
        .collect()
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

async fn bind_preferred_loopback(preferred: Option<u16>) -> Result<TcpListener, String> {
    if let Some(port) = preferred
        && port != 0
        && let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await
    {
        return Ok(listener);
    }
    TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed to bind local loopback port: {e}"))
}

/// Start both the local HTTP ConfigProxy and local XMPP Proxy using default persistent ports.
pub async fn start_presence_proxy(
    initial_mode: PresenceMode,
    on_health_changed: Arc<dyn Fn(ProxyHealth) + Send + Sync>,
) -> Result<PresenceProxyHandle, String> {
    start_presence_proxy_with_config(
        initial_mode,
        PresenceProxyConfig::default(),
        on_health_changed,
    )
    .await
}

/// Start both the local HTTP ConfigProxy and local XMPP Proxy with explicit configuration.
pub async fn start_presence_proxy_with_config(
    initial_mode: PresenceMode,
    config: PresenceProxyConfig,
    on_health_changed: Arc<dyn Fn(ProxyHealth) + Send + Sync>,
) -> Result<PresenceProxyHandle, String> {
    let config_listener = bind_preferred_loopback(config.preferred_config_port)
        .await
        .map_err(|e| format!("Failed to bind local config proxy: {e}"))?;
    let config_port = config_listener
        .local_addr()
        .map_err(|e| format!("Failed to read config proxy port: {e}"))?
        .port();

    let xmpp_listener = bind_preferred_loopback(config.preferred_xmpp_port)
        .await
        .map_err(|e| format!("Failed to bind local XMPP proxy: {e}"))?;
    let xmpp_port = xmpp_listener
        .local_addr()
        .map_err(|e| format!("Failed to read XMPP proxy port: {e}"))?
        .port();

    let mode = Arc::new(AtomicU8::new(mode_to_u8(initial_mode)));
    let active_sessions = Arc::new(AtomicUsize::new(0));
    let local_tls_rejected = Arc::new(AtomicBool::new(false));
    let (mode_tx, _) = broadcast::channel::<PresenceMode>(16);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (listeners, mut incoming) = tokio::sync::mpsc::unbounded_channel();

    let mut initial_routes = Routes {
        port: xmpp_port,
        endpoints: Default::default(),
        listeners,
        state_path: config.routes_state_path,
    };
    let restored_count = initial_routes.restore_persisted();
    if restored_count > 0 {
        info!("Restored {restored_count} persisted XMPP affinity routes on port {xmpp_port}");
    }
    let routes = Arc::new(Mutex::new(initial_routes));

    // Build self-signed TLS acceptor for Riot Client connections that attempt TLS.
    // Note: We never modify the system trust store or weaken upstream TLS verification.
    let tls_acceptor = build_local_tls_acceptor().ok();
    let tls_connector = build_upstream_tls_connector()?;

    // Spawn HTTP ConfigProxy
    {
        let target_map = Arc::clone(&routes);
        let mut sd = shutdown_rx.clone();
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(12))
            .build()
            .map_err(|e| format!("Failed to build config proxy HTTP client: {e}"))?;
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = sd.changed() => {
                        if *sd.borrow() {
                            break;
                        }
                    }
                    accepted = config_listener.accept() => {
                        let Ok((stream, _)) = accepted else {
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
                }
            }
        });
    }

    // Reserve the placeholder address, but never forward it to a guessed region.
    {
        let mut sd = shutdown_rx.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = sd.changed() => {
                        if *sd.borrow() {
                            break;
                        }
                    }
                    accepted = xmpp_listener.accept() => {
                        let Ok((socket, _)) = accepted else {
                            break;
                        };
                        drop(socket);
                        debug!("Riot chat has not selected an affinity yet");
                    }
                }
            }
        });
    }

    let mode_c = mode.clone();
    let active_c = active_sessions.clone();
    let tls_rej_c = local_tls_rejected.clone();
    let mode_tx_c = mode_tx.clone();
    let mut sd_router = shutdown_rx.clone();
    tokio::spawn(async move {
        loop {
            let next_route = tokio::select! {
                _ = sd_router.changed() => {
                    if *sd_router.borrow() {
                        break;
                    }
                    continue;
                }
                item = incoming.recv() => item,
            };
            let Some((listener, target)) = next_route else {
                break;
            };
            let mode = mode_c.clone();
            let active = active_c.clone();
            let tls_rej = tls_rej_c.clone();
            let tx = mode_tx_c.clone();
            let acceptor = tls_acceptor.clone();
            let connector = tls_connector.clone();
            let notify = on_health_changed.clone();
            let mut sd_listener = sd_router.clone();
            tokio::spawn(async move {
                loop {
                    let accepted = tokio::select! {
                        _ = sd_listener.changed() => {
                            if *sd_listener.borrow() {
                                break;
                            }
                            continue;
                        }
                        res = listener.accept() => res,
                    };
                    let Ok((stream, _)) = accepted else {
                        break;
                    };
                    let mode = mode.clone();
                    let active = active.clone();
                    let tls_rej = tls_rej.clone();
                    let rx = tx.subscribe();
                    let target = target.clone();
                    let acceptor = acceptor.clone();
                    let connector = connector.clone();
                    let notify = notify.clone();
                    let sd_conn = sd_listener.clone();
                    tokio::spawn(async move {
                        if let Err(err) = handle_xmpp_client(
                            stream,
                            acceptor,
                            connector,
                            target,
                            mode,
                            rx,
                            sd_conn,
                            active,
                            tls_rej,
                            notify,
                        )
                        .await
                        {
                            debug!("XmppProxy session ended: {err}");
                        }
                    });
                }
            });
        }
    });

    info!(
        "Presence proxy listening (config=127.0.0.1:{config_port}, xmpp=127.0.0.1:{xmpp_port})"
    );

    Ok(PresenceProxyHandle {
        config_port,
        xmpp_port,
        mode,
        active_sessions,
        local_tls_rejected,
        mode_tx,
        shutdown_tx,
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

struct SessionGuard {
    active: Arc<AtomicUsize>,
    tls_rejected: Arc<AtomicBool>,
    notify: Arc<dyn Fn(ProxyHealth) + Send + Sync>,
}

impl SessionGuard {
    fn enter(
        active: Arc<AtomicUsize>,
        tls_rejected: Arc<AtomicBool>,
        notify: Arc<dyn Fn(ProxyHealth) + Send + Sync>,
    ) -> Self {
        tls_rejected.store(false, Ordering::Relaxed);
        let count = active.fetch_add(1, Ordering::Relaxed) + 1;
        notify(ProxyHealth {
            active_sessions: count,
            local_tls_rejected: false,
        });
        Self {
            active,
            tls_rejected,
            notify,
        }
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        let count = self.active.fetch_sub(1, Ordering::Relaxed).saturating_sub(1);
        (self.notify)(ProxyHealth {
            active_sessions: count,
            local_tls_rejected: self.tls_rejected.load(Ordering::Relaxed),
        });
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_xmpp_client(
    stream: TcpStream,
    acceptor: Option<TlsAcceptor>,
    connector: TlsConnector,
    target: UpstreamTarget,
    mode: Arc<AtomicU8>,
    mode_rx: broadcast::Receiver<PresenceMode>,
    shutdown_rx: watch::Receiver<bool>,
    active_sessions: Arc<AtomicUsize>,
    local_tls_rejected: Arc<AtomicBool>,
    notify: Arc<dyn Fn(ProxyHealth) + Send + Sync>,
) -> Result<(), String> {
    // Auto-detect TLS ClientHello (0x16) vs plaintext XML on localhost.
    let mut first = [0u8; 1];
    let peeked = stream.peek(&mut first).await.map_err(|e| e.to_string())?;
    if peeked == 0 {
        return Ok(());
    }

    if first[0] == 0x16 {
        let acc = acceptor.ok_or_else(|| "Local TLS acceptor unavailable".to_string())?;
        let client_tls = match acc.accept(stream).await {
            Ok(tls) => tls,
            Err(e) => {
                // Riot Client rejected the local self-signed certificate (e.g. CERTIFICATE_VERIFY_FAILED).
                // Record the rejection honestly and never count this as an active session.
                warn!("Local XMPP TLS handshake rejected by client: {e}");
                local_tls_rejected.store(true, Ordering::Relaxed);
                notify(ProxyHealth {
                    active_sessions: active_sessions.load(Ordering::Relaxed),
                    local_tls_rejected: true,
                });
                return Err(format!("Local XMPP TLS handshake failed: {e}"));
            }
        };
        let upstream_tls = connect_upstream_tls(&connector, &target).await?;
        let _guard = SessionGuard::enter(active_sessions, local_tls_rejected, notify);
        bridge_xmpp_streams(client_tls, upstream_tls, mode, mode_rx, shutdown_rx).await
    } else {
        let upstream_tls = connect_upstream_tls(&connector, &target).await?;
        let _guard = SessionGuard::enter(active_sessions, local_tls_rejected, notify);
        bridge_xmpp_streams(stream, upstream_tls, mode, mode_rx, shutdown_rx).await
    }
}

async fn connect_upstream_tls(
    connector: &TlsConnector,
    target: &UpstreamTarget,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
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
    connector
        .connect(server_name, upstream_tcp)
        .await
        .map_err(|e| format!("Upstream XMPP TLS handshake failed: {e}"))
}

/// Incremental UTF-8 decoder that preserves incomplete multi-byte sequences across TCP chunks
/// instead of corrupting them with `U+FFFD` replacement characters.
#[derive(Debug, Default)]
pub struct Utf8ChunkDecoder {
    carry: Vec<u8>,
}

impl Utf8ChunkDecoder {
    pub fn decode_chunk(&mut self, bytes: &[u8], out: &mut String) {
        if bytes.is_empty() {
            return;
        }
        let combined: std::borrow::Cow<'_, [u8]> = if self.carry.is_empty() {
            std::borrow::Cow::Borrowed(bytes)
        } else {
            let mut merged = Vec::with_capacity(self.carry.len() + bytes.len());
            merged.extend_from_slice(&self.carry);
            merged.extend_from_slice(bytes);
            self.carry.clear();
            std::borrow::Cow::Owned(merged)
        };

        let mut slice: &[u8] = &combined;
        while !slice.is_empty() {
            match std::str::from_utf8(slice) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        // SAFETY: `from_utf8` guarantees `..valid_up_to` is valid UTF-8.
                        let valid = unsafe { std::str::from_utf8_unchecked(&slice[..valid_up_to]) };
                        out.push_str(valid);
                    }
                    match err.error_len() {
                        Some(invalid_len) => {
                            out.push('\u{FFFD}');
                            slice = &slice[valid_up_to + invalid_len..];
                        }
                        None => {
                            // Incomplete trailing multi-byte UTF-8 sequence (1..=3 bytes);
                            // carry it over to the next TCP chunk.
                            self.carry.extend_from_slice(&slice[valid_up_to..]);
                            break;
                        }
                    }
                }
            }
        }
    }

    pub fn flush(&mut self, out: &mut String) {
        if !self.carry.is_empty() {
            out.push('\u{FFFD}');
            self.carry.clear();
        }
    }
}

/// Bridge a client XMPP stream and an upstream XMPP stream with live presence rewriting,
/// UTF-8 chunk safety, stanza-boundary-safe mode injection, untouched party/team/roster traffic,
/// and clean shutdown.
pub async fn bridge_xmpp_streams<C, U>(
    client: C,
    upstream: U,
    mode: Arc<AtomicU8>,
    mut mode_rx: broadcast::Receiver<PresenceMode>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), String>
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    U: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut client_read, mut client_write) = tokio::io::split(client);
    let (mut up_read, mut up_write) = tokio::io::split(upstream);
    let mut last_presence: Option<String> = None;
    let mut pending_mode_inject: Option<PresenceMode> = None;

    // Task 1: Upstream -> Client (raw byte-for-byte passthrough)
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

    // Task 2: Client -> Upstream (UTF-8 safe, stanza-boundary-safe mode injection,
    // intercepts global `<presence>` stanzas only)
    let mut buf = vec![0u8; 16384];
    let mut utf8 = Utf8ChunkDecoder::default();
    let mut pending = String::new();
    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            _ = &mut u2c => break,
            mode_res = mode_rx.recv() => {
                if let Ok(new_mode) = mode_res {
                    if pending.is_empty() {
                        if let Some(raw_stanza) = &last_presence {
                            let rewritten = rewrite_global_presence_stanza(raw_stanza, new_mode);
                            if up_write.write_all(rewritten.as_bytes()).await.is_err() {
                                break;
                            }
                            let _ = up_write.flush().await;
                        }
                    } else {
                        // Defer injection until the current incomplete stanza completes so we
                        // never interleave `<presence>` inside a split `<iq>` or `<message>`.
                        pending_mode_inject = Some(new_mode);
                    }
                }
            }
            res = client_read.read(&mut buf) => {
                match res {
                    Ok(0) | Err(_) => {
                        utf8.flush(&mut pending);
                        if !pending.is_empty() {
                            let _ = up_write.write_all(pending.as_bytes()).await;
                            let _ = up_write.flush().await;
                        }
                        break;
                    }
                    Ok(n) => {
                        utf8.decode_chunk(&buf[..n], &mut pending);
                        let cur_mode = u8_to_mode(mode.load(Ordering::Relaxed));
                        let (mut out, mut remainder, maybe_global) =
                            process_xmpp_client_buffer(&pending, cur_mode);
                        if remainder.len() > MAX_PENDING_XMPP_BYTES {
                            out.push_str(&remainder);
                            remainder.clear();
                        }
                        pending = remainder;
                        if let Some(raw_global) = maybe_global {
                            last_presence = Some(raw_global);
                        }
                        if !out.is_empty()
                            && up_write.write_all(out.as_bytes()).await.is_err()
                        {
                            break;
                        }
                        if pending.is_empty()
                            && let Some(new_mode) = pending_mode_inject.take()
                            && let Some(raw_stanza) = &last_presence
                        {
                            let rewritten = rewrite_global_presence_stanza(raw_stanza, new_mode);
                            if up_write.write_all(rewritten.as_bytes()).await.is_err() {
                                break;
                            }
                            let _ = up_write.flush().await;
                        }
                    }
                }
            }
        }
    }

    u2c.abort();
    let _ = up_write.shutdown().await;
    Ok(())
}

/// Find the closing `>` of an XML opening tag starting at `start`, ignoring `>` inside quotes.
fn find_xml_tag_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(i),
                _ => {}
            },
        }
        i += 1;
    }
    None
}

/// Check whether an XML opening tag contains an attribute with the given name.
fn has_xml_attr(open_tag: &str, attr_name: &str) -> bool {
    xml_attr_value(open_tag, attr_name).is_some()
}

/// Extract an attribute's value from an XML opening tag.
fn xml_attr_value<'a>(open_tag: &'a str, attr_name: &str) -> Option<&'a str> {
    let bytes = open_tag.as_bytes();
    let name_bytes = attr_name.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Attributes must be preceded by XML whitespace.
        if matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
                i += 1;
            }
            if i + name_bytes.len() < bytes.len()
                && &bytes[i..i + name_bytes.len()] == name_bytes
            {
                let mut j = i + name_bytes.len();
                while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\r' | b'\n') {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'=' {
                    j += 1;
                    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\r' | b'\n') {
                        j += 1;
                    }
                    if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                        let q = bytes[j];
                        let val_start = j + 1;
                        if let Some(rel_end) = bytes[val_start..].iter().position(|&b| b == q) {
                            return Some(&open_tag[val_start..val_start + rel_end]);
                        }
                    }
                }
            }
        }
        // Skip quoted attribute values so text inside another attribute never false-matches.
        if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
            let q = bytes[i];
            i += 1;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
        }
        i += 1;
    }
    None
}

/// Find the earliest top-level XMPP stanza (`<presence`, `<iq`, `<message`) starting at or after `from`.
fn find_next_stanza(input: &str, from: usize) -> Option<(usize, &'static str)> {
    const TAGS: [&str; 3] = ["<presence", "<iq", "<message"];
    let mut best: Option<(usize, &'static str)> = None;
    for tag in TAGS {
        let mut search = from;
        while let Some(rel) = input[search..].find(tag) {
            let start = search + rel;
            let after = start + tag.len();
            if let Some(next_ch) = input[after..].chars().next()
                && !matches!(next_ch, '>' | '/' | ' ' | '\t' | '\r' | '\n')
            {
                search = after;
                continue;
            }
            if best.is_none_or(|(b_pos, _)| start < b_pos) {
                best = Some((start, tag));
            }
            break;
        }
    }
    best
}

/// Process a client->upstream XMPP text buffer.
/// Any complete global `<presence>` stanza (without `to="..."` and not `type="unavailable"`)
/// is rewritten according to `mode`, and the last unmodified global `<presence>` stanza is
/// returned for live mode-switching.
/// Incomplete `<presence`, `<iq`, or `<message` stanzas at the tail are kept in `remainder`
/// until complete so live presence injections never interleave inside a split stanza.
pub fn process_xmpp_client_buffer(
    input: &str,
    mode: PresenceMode,
) -> (String, String, Option<String>) {
    let mut out = String::with_capacity(input.len());
    let mut last_global: Option<String> = None;
    let mut pos = 0usize;

    while let Some((start, tag)) = find_next_stanza(input, pos) {
        // Flush everything before the stanza (e.g., `<stream:stream ...>` or whitespace keepalives).
        out.push_str(&input[pos..start]);

        // Find end of opening tag `>` (respecting quoted attributes).
        let Some(open_end) = find_xml_tag_end(input, start) else {
            return (out, input[start..].to_string(), last_global);
        };
        let self_closing = input[..open_end].ends_with('/');

        let close_tag = match tag {
            "<presence" => "</presence>",
            "<iq" => "</iq>",
            "<message" => "</message>",
            _ => unreachable!(),
        };

        let stanza_end = if self_closing {
            open_end + 1
        } else if let Some(close_rel) = input[open_end + 1..].find(close_tag) {
            open_end + 1 + close_rel + close_tag.len()
        } else {
            // Incomplete stanza — wait for the next TCP chunk.
            return (out, input[start..].to_string(), last_global);
        };

        let stanza = &input[start..stanza_end];
        if tag == "<presence" {
            let open_tag = &input[start..=open_end];
            let is_muc_or_targeted = has_xml_attr(open_tag, "to");
            let is_unavailable = xml_attr_value(open_tag, "type")
                .is_some_and(|v| v.eq_ignore_ascii_case("unavailable"));
            if is_muc_or_targeted || is_unavailable {
                // Party / Agent Select / Team MUC presence or explicit unavailable — pass through untouched.
                out.push_str(stanza);
            } else {
                last_global = Some(stanza.to_string());
                out.push_str(&rewrite_global_presence_stanza(stanza, mode));
            }
        } else {
            // Roster `<iq>` and party/team/whisper `<message>` — pass through 100% untouched.
            out.push_str(stanza);
        }
        pos = stanza_end;
    }

    // Hold back a trailing partial `<pres...` / `<iq` / `<mess...` prefix if the chunk split mid-tag.
    let tail = &input[pos..];
    if let Some(lt) = tail.rfind('<') {
        let suffix = &tail[lt..];
        if "<presence".starts_with(suffix)
            || "<iq".starts_with(suffix)
            || "<message".starts_with(suffix)
        {
            out.push_str(&tail[..lt]);
            return (out, suffix.to_string(), last_global);
        }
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
        let Some(open_end) = find_xml_tag_end(&out, start) else {
            break;
        };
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
        let muc_newline = "<presence\n\tto='team-456@ares-coregame.eu1.pvp.net/self'/>";
        let unavailable = r#"<presence type="unavailable"/>"#;
        let combined = format!("{global}{muc}{muc_newline}{unavailable}");

        let (off_out, rem, cached) = process_xmpp_client_buffer(&combined, PresenceMode::Offline);
        assert!(rem.is_empty());
        assert_eq!(cached.as_deref(), Some(global));
        assert!(off_out.contains(r#"<presence id="p1"><show>offline</show></presence>"#));
        assert!(!off_out.contains("<games>"));
        assert!(!off_out.contains("<status>"));
        // MUC & unavailable stanzas must remain 100% untouched.
        assert!(off_out.contains(muc));
        assert!(off_out.contains(muc_newline));
        assert!(off_out.contains(unavailable));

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

    #[test]
    fn utf8_chunk_decoder_preserves_multibyte_sequences_across_every_split_point() {
        let payload = "<message type='groupchat' to='party@ares-parties.eu1.pvp.net'><body>Grüß Gott 🎮🔥 日本語 Привет!</body></message>";
        let bytes = payload.as_bytes();
        // Feed 1 byte at a time to exercise every possible multi-byte split boundary.
        let mut decoder = Utf8ChunkDecoder::default();
        let mut out = String::new();
        for b in bytes {
            decoder.decode_chunk(&[*b], &mut out);
        }
        decoder.flush(&mut out);
        assert_eq!(out, payload);
        assert!(!out.contains('\u{FFFD}'));
    }

    #[test]
    fn online_mode_always_launches_direct_without_proxy_arg() {
        let (mode_tx, _) = broadcast::channel(4);
        let (shutdown_tx, _) = watch::channel(false);
        let handle = PresenceProxyHandle {
            config_port: 52230,
            xmpp_port: 52231,
            mode: Arc::new(AtomicU8::new(0)),
            active_sessions: Arc::new(AtomicUsize::new(0)),
            local_tls_rejected: Arc::new(AtomicBool::new(false)),
            mode_tx,
            shutdown_tx,
        };
        assert!(launch_args_for_mode(PresenceMode::Online, Some(&handle)).is_empty());
        assert_eq!(
            launch_args_for_mode(PresenceMode::Offline, Some(&handle)),
            vec!["--client-config-url=http://127.0.0.1:52230"]
        );
        assert_eq!(
            launch_args_for_mode(PresenceMode::Mobile, Some(&handle)),
            vec!["--client-config-url=http://127.0.0.1:52230"]
        );
    }

    #[tokio::test]
    #[ignore = "Opt-in connectivity check against a real Riot chat endpoint"]
    async fn verify_chat_tls() {
        let host = std::env::var("ORB_TEST_CHAT_HOST").unwrap();
        assert!(host.ends_with(".chat.si.riotgames.com"));
        let socket = TcpStream::connect((host.as_str(), 5223)).await.unwrap();
        let name = ServerName::try_from(host).unwrap();
        let mut tls = build_upstream_tls_connector()
            .unwrap()
            .connect(name, socket)
            .await
            .unwrap();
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
            state_path: None,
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

    #[tokio::test]
    async fn persisted_routes_restore_after_proxy_restart() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "orb_proxy_routes_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let state_path = tmp_dir.join("routes.json");
        let _ = std::fs::remove_file(&state_path);

        let reservation = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = reservation.local_addr().unwrap().port();
        drop(reservation);

        // First instance allocates routes and persists them.
        let assigned_eu;
        {
            let (listeners, mut incoming) = tokio::sync::mpsc::unbounded_channel();
            let mut routes = Routes {
                port,
                endpoints: Default::default(),
                listeners,
                state_path: Some(state_path.clone()),
            };
            assigned_eu = routes.address("euw1.chat.si.riotgames.com", 5223).unwrap();
            assert!(incoming.try_recv().is_ok());
            // Drop listeners & routes to simulate Orb restart.
        }

        // Second instance restores the exact same loopback slot on the same port.
        {
            let (listeners, mut incoming) = tokio::sync::mpsc::unbounded_channel();
            let mut routes = Routes {
                port,
                endpoints: Default::default(),
                listeners,
                state_path: Some(state_path.clone()),
            };
            let restored = routes.restore_persisted();
            assert_eq!(restored, 1);
            let (listener, target) = incoming.try_recv().unwrap();
            assert_eq!(target.host, "euw1.chat.si.riotgames.com");
            assert_eq!(target.port, 5223);
            assert_eq!(listener.local_addr().unwrap().ip().to_string(), assigned_eu);
            assert_eq!(listener.local_addr().unwrap().port(), port);
            let _client = TcpStream::connect((assigned_eu.as_str(), port))
                .await
                .unwrap();
            let _ = listener.accept().await.unwrap();
        }

        let _ = std::fs::remove_file(&state_path);
        let _ = std::fs::remove_dir(&tmp_dir);
    }
}
