//! Loopback HTTP + WebSocket server.
//!
//! Any web page the user visits can open `ws://127.0.0.1:<port>`, and the stream carries the
//! process list and the connection table. So: bind to loopback only, require a per-launch token
//! in the WebSocket URL, and reject cross-origin upgrades. The HTTP endpoints that return
//! machine data (`/history`, `/info`, `/icon`) take the same token as `?t=`.

use crate::model::DxKind;
use axum::{
    Router,
    extract::{
        Path, Query, State,
        ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU8, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

/// Host visibility, as reported by the desktop host (wallpaper mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
// only the Windows host reports Locked; Occluded comes from the Windows and X11 hosts
#[cfg_attr(not(all(windows, feature = "desktop")), allow(dead_code))]
pub enum Visibility {
    Visible = 0,
    Occluded = 1,
    Locked = 2,
}

impl Visibility {
    #[cfg_attr(
        not(all(any(windows, target_os = "linux"), feature = "desktop")),
        allow(dead_code)
    )]
    pub fn as_str(self) -> &'static str {
        match self {
            Visibility::Visible => "visible",
            Visibility::Occluded => "occluded",
            Visibility::Locked => "locked",
        }
    }
}

#[derive(Default)]
struct Latest {
    hello: Option<Utf8Bytes>,
    procs: Option<Utf8Bytes>,
    conns: Option<Utf8Bytes>,
    tick: Option<Utf8Bytes>,
}

pub enum Slot {
    Hello,
    Procs,
    Conns,
    Tick,
    Transient,
}

/// One sampling round as the page saw it, kept for the rewind timeline.
pub struct Frame {
    /// Milliseconds since the daemon started, the same clock as every message's `t`.
    pub t: f64,
    pub cpu: f32,
    pub mem: f32,
    /// Diagnoses that started in this round: (kind, process name).
    pub marks: Vec<(DxKind, String)>,
    /// `{"t":..,"tick":<msg>,"procs":<msg>,"conns":<msg>,"ev":<msg or null>}`
    pub json: String,
}

/// How far back the rewind goes, and the memory it may use.
pub const HISTORY_MS: f64 = 10.0 * 60.0 * 1000.0;
pub const HISTORY_BYTES: usize = 32 << 20;

#[derive(Default)]
struct History {
    frames: VecDeque<Frame>,
    bytes: usize,
}

type IconCache = HashMap<String, Option<Arc<crate::procinfo::Icon>>>;

pub struct Hub {
    tx: broadcast::Sender<Utf8Bytes>,
    history: Mutex<History>,
    icons: Mutex<IconCache>,
    latest: Mutex<Latest>,
    clients: AtomicUsize,
    visible_clients: AtomicUsize,
    host_vis: AtomicU8,
    port: AtomicU16,
    pub token: String,
}

impl Hub {
    pub fn new(token: String) -> Self {
        let (tx, _) = broadcast::channel(64);
        Hub {
            tx,
            history: Mutex::new(History::default()),
            icons: Mutex::new(HashMap::new()),
            latest: Mutex::new(Latest::default()),
            clients: AtomicUsize::new(0),
            visible_clients: AtomicUsize::new(0),
            host_vis: AtomicU8::new(0),
            port: AtomicU16::new(0),
            token,
        }
    }

    pub fn publish(&self, slot: Slot, json: String) {
        let msg = Utf8Bytes::from(json);
        {
            let mut l = self.latest.lock().unwrap();
            match slot {
                Slot::Hello => l.hello = Some(msg.clone()),
                Slot::Procs => l.procs = Some(msg.clone()),
                Slot::Conns => l.conns = Some(msg.clone()),
                Slot::Tick => l.tick = Some(msg.clone()),
                Slot::Transient => {}
            }
        }
        let _ = self.tx.send(msg); // no receivers is fine
    }

    /// Appends a frame and drops frames older than `HISTORY_MS` or beyond `HISTORY_BYTES`.
    pub fn record(&self, f: Frame) {
        let mut h = self.history.lock().unwrap();
        h.bytes += f.json.len();
        let newest = f.t;
        h.frames.push_back(f);
        while let Some(old) = h.frames.front() {
            if newest - old.t <= HISTORY_MS && h.bytes <= HISTORY_BYTES {
                break;
            }
            h.bytes -= old.json.len();
            h.frames.pop_front();
        }
    }

    /// The timeline: `{"frames":[[t, cpu, mem, [[kind, name], ...]], ...], "bytes": n}`.
    pub fn history_summary(&self) -> String {
        let h = self.history.lock().unwrap();
        let frames: Vec<_> = h
            .frames
            .iter()
            .map(|f| (f.t, f.cpu, f.mem, &f.marks))
            .collect();
        serde_json::json!({ "frames": frames, "bytes": h.bytes }).to_string()
    }

    /// The full frames with `from <= t <= to`, as a JSON array.
    pub fn history_frames(&self, from: f64, to: f64) -> String {
        let h = self.history.lock().unwrap();
        let mut out = String::from("[");
        for f in h.frames.iter().filter(|f| f.t >= from && f.t <= to) {
            if out.len() > 1 {
                out.push(',');
            }
            out.push_str(&f.json);
        }
        out.push(']');
        out
    }

    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::Relaxed)
    }

    /// Sample at full rate only when someone can actually see the result.
    pub fn wants_live(&self) -> bool {
        self.visible_clients.load(Ordering::Relaxed) > 0
            && self.host_vis.load(Ordering::Relaxed) == Visibility::Visible as u8
    }

    // called by the desktop hosts
    #[cfg_attr(
        not(all(any(windows, target_os = "linux"), feature = "desktop")),
        allow(dead_code)
    )]
    pub fn set_host_visibility(&self, v: Visibility) {
        self.host_vis.store(v as u8, Ordering::Relaxed);
    }

    fn origin_ok(&self, origin: &str) -> bool {
        let port = self.port.load(Ordering::Relaxed);
        origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}")
    }

    fn snapshot(&self) -> Vec<Utf8Bytes> {
        let l = self.latest.lock().unwrap();
        [&l.hello, &l.procs, &l.conns, &l.tick]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }
}

/// 128 bits from the std hasher's per-process random keys. Only guards a loopback socket
/// against other local web pages, so no crypto crate.
pub fn random_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut s = String::new();
    for i in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
        );
        h.write_u32(std::process::id());
        s.push_str(&format!("{:016x}", h.finish()));
    }
    s
}

// ---------------------------------------------------------------- static assets

const ASSETS: &[(&str, &str, &str)] = &[
    (
        "index.html",
        "text/html; charset=utf-8",
        include_str!("../web/index.html"),
    ),
    (
        "main.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/main.js"),
    ),
    (
        "gl.js",
        "text/javascript; charset=utf-8",
        include_str!("../web/gl.js"),
    ),
];

fn asset(name: &str) -> Response {
    let Some((_, mime, embedded)) = ASSETS.iter().find(|(n, _, _)| *n == name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // OSMOSIS_WEB_DIR serves the frontend from disk, for editing without a rebuild.
    let body = std::env::var("OSMOSIS_WEB_DIR")
        .ok()
        .and_then(|dir| std::fs::read_to_string(std::path::Path::new(&dir).join(name)).ok())
        .unwrap_or_else(|| embedded.to_string());
    (
        [
            (header::CONTENT_TYPE, *mime),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
        .into_response()
}

async fn index() -> Response {
    asset("index.html")
}

async fn file(Path(name): Path<String>) -> Response {
    asset(&name)
}

fn authorized(hub: &Hub, q: &HashMap<String, String>) -> bool {
    q.get("t") == Some(&hub.token)
}

fn json(body: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

async fn history(
    Query(q): Query<HashMap<String, String>>,
    State(hub): State<Arc<Hub>>,
) -> Response {
    if !authorized(&hub, &q) {
        return StatusCode::FORBIDDEN.into_response();
    }
    json(hub.history_summary())
}

async fn history_frames(
    Query(q): Query<HashMap<String, String>>,
    State(hub): State<Arc<Hub>>,
) -> Response {
    if !authorized(&hub, &q) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let num = |k: &str| q.get(k).and_then(|v| v.parse::<f64>().ok());
    let (Some(from), Some(to)) = (num("from"), num("to")) else {
        return (StatusCode::BAD_REQUEST, "from and to (ms) required").into_response();
    };
    json(hub.history_frames(from, to))
}

async fn proc_info(
    Path(pid): Path<u32>,
    Query(q): Query<HashMap<String, String>>,
    State(hub): State<Arc<Hub>>,
) -> Response {
    if !authorized(&hub, &q) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match tokio::task::spawn_blocking(move || crate::procinfo::info(pid)).await {
        Ok(Some(info)) => json(serde_json::to_string(&info).unwrap()),
        // 204, not 404: "this process has no readable path" is an answer, not an error
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

/// The process's icon as raw RGBA, side x side pixels (side in `x-icon-side`), or 204 when it has
/// none or its image cannot be opened. Cached by path.
async fn proc_icon(
    Path(pid): Path<u32>,
    Query(q): Query<HashMap<String, String>>,
    State(hub): State<Arc<Hub>>,
) -> Response {
    if !authorized(&hub, &q) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let hub2 = hub.clone();
    let px = tokio::task::spawn_blocking(move || {
        let path = crate::procinfo::info(pid)?.path;
        if let Some(hit) = hub2.icons.lock().unwrap().get(&path) {
            return hit.clone();
        }
        let icon = crate::procinfo::icon(&path).map(Arc::new);
        let mut cache = hub2.icons.lock().unwrap();
        if cache.len() > 1024 {
            cache.clear();
        }
        cache.insert(path, icon.clone());
        icon
    })
    .await
    .ok()
    .flatten();
    match px {
        Some(icon) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (header::CACHE_CONTROL, "max-age=3600".to_string()),
                (
                    header::HeaderName::from_static("x-icon-side"),
                    icon.side.to_string(),
                ),
            ],
            icon.rgba.clone(),
        )
            .into_response(),
        None => StatusCode::NO_CONTENT.into_response(), // no icon (or no access): an answer, not an error
    }
}

async fn ws_upgrade(
    ws: WebSocketUpgrade,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
    State(hub): State<Arc<Hub>>,
) -> Response {
    if !authorized(&hub, &q) {
        return (StatusCode::FORBIDDEN, "bad token").into_response();
    }
    if let Some(origin) = headers.get(header::ORIGIN)
        && !hub.origin_ok(origin.to_str().unwrap_or(""))
    {
        return (StatusCode::FORBIDDEN, "cross-origin").into_response();
    }
    ws.on_upgrade(move |socket| client(socket, hub))
}

async fn client(mut socket: WebSocket, hub: Arc<Hub>) {
    hub.clients.fetch_add(1, Ordering::Relaxed);
    hub.visible_clients.fetch_add(1, Ordering::Relaxed);
    let mut visible = true;
    let mut rx = hub.tx.subscribe();
    let mut snapshot_sent = true;
    for m in hub.snapshot() {
        if socket.send(Message::Text(m)).await.is_err() {
            snapshot_sent = false;
            break;
        }
    }
    if snapshot_sent {
        loop {
            tokio::select! {
                msg = rx.recv() => match msg {
                    Ok(m) => if socket.send(Message::Text(m)).await.is_err() { break },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                inc = socket.recv() => match inc {
                    Some(Ok(Message::Text(t))) => {
                        // {"type":"vis","visible":bool}: the page reports whether it is rendering.
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(t.as_str())
                            && v["type"] == "vis"
                        {
                            let now = v["visible"].as_bool().unwrap_or(true);
                            if now != visible {
                                if now { hub.visible_clients.fetch_add(1, Ordering::Relaxed); }
                                else { hub.visible_clients.fetch_sub(1, Ordering::Relaxed); }
                                visible = now;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
    if visible {
        hub.visible_clients.fetch_sub(1, Ordering::Relaxed);
    }
    hub.clients.fetch_sub(1, Ordering::Relaxed);
}

/// Binds 127.0.0.1:`port` (0 = any free port) and serves on a background runtime.
/// Returns the bound port.
pub fn start(hub: Arc<Hub>, port: u16) -> std::io::Result<u16> {
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
    std_listener.set_nonblocking(true)?;
    let port = std_listener.local_addr()?.port();
    hub.port.store(port, Ordering::Relaxed);
    let app = Router::new()
        .route("/", get(index))
        .route("/ws", get(ws_upgrade))
        .route("/history", get(history))
        .route("/history/frames", get(history_frames))
        .route("/info/{pid}", get(proc_info))
        .route("/icon/{pid}", get(proc_icon))
        .route("/{file}", get(file))
        .with_state(hub);
    std::thread::Builder::new()
        .name("osmosis-server".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(std_listener).expect("listener");
                axum::serve(listener, app).await.expect("server");
            });
        })?;
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_check_accepts_only_our_own_loopback_origin() {
        let hub = Hub::new("t".into());
        hub.port.store(8765, Ordering::Relaxed);
        assert!(hub.origin_ok("http://127.0.0.1:8765"));
        assert!(hub.origin_ok("http://localhost:8765"));
        assert!(!hub.origin_ok("http://127.0.0.1:9999"));
        assert!(!hub.origin_ok("https://evil.example"));
        assert!(!hub.origin_ok("null"));
    }

    #[test]
    fn history_keeps_ten_minutes_and_serves_ranges() {
        let hub = Hub::new("x".repeat(32));
        let frame = |t: f64| Frame {
            t,
            cpu: 0.5,
            mem: 0.25,
            marks: vec![],
            json: format!("{{\"t\":{t}}}"),
        };
        for s in 0..700 {
            hub.record(frame(s as f64 * 1000.0));
        }
        let summary: serde_json::Value = serde_json::from_str(&hub.history_summary()).unwrap();
        let frames = summary["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 601, "frames from 99 s to 699 s");
        assert_eq!(frames[0][0], 99_000.0);
        assert_eq!(
            hub.history_frames(650_000.0, 652_000.0),
            r#"[{"t":650000},{"t":651000},{"t":652000}]"#
        );
        assert_eq!(hub.history_frames(1.0, 2.0), "[]");
    }

    #[test]
    fn history_is_capped_by_bytes() {
        let hub = Hub::new("x".repeat(32));
        let big = "x".repeat(HISTORY_BYTES / 4);
        for s in 0..10 {
            hub.record(Frame {
                t: s as f64,
                cpu: 0.0,
                mem: 0.0,
                marks: vec![],
                json: big.clone(),
            });
        }
        let summary: serde_json::Value = serde_json::from_str(&hub.history_summary()).unwrap();
        assert_eq!(summary["frames"].as_array().unwrap().len(), 4);
        assert!(summary["bytes"].as_u64().unwrap() as usize <= HISTORY_BYTES);
    }

    #[test]
    fn tokens_are_32_hex_chars_and_differ() {
        let (a, b) = (random_token(), random_token());
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn sampling_is_live_only_with_a_visible_client_and_a_visible_host() {
        let hub = Hub::new("t".into());
        assert!(!hub.wants_live());
        hub.visible_clients.store(1, Ordering::Relaxed);
        assert!(hub.wants_live());
        hub.set_host_visibility(Visibility::Occluded);
        assert!(!hub.wants_live());
    }
}
