//! Self-hosted async HTTP + WebSocket Web Editor server (`axum` + `tokio`).
//!
//! Zero dependency on `luckperms.net`: serves the embedded SPA (`web/index.html`) and
//! provides Bearer-authenticated REST + WS endpoints with 256-bit CSPRNG session tokens,
//! optimistic concurrency diff staging (`/lp applyedits <code>`), and Ed25519 signature
//! verification for direct trusted apply (`/lp trusteditor`).

use std::net::SocketAddr;
use std::sync::Arc;
use std::thread;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::engine::{Actor, ChangeSet, PermEngine};

/// Embedded single-page Web Editor frontend (zero external CDN dependencies).
const EDITOR_HTML: &[u8] = include_bytes!("../web/index.html");

/// Simple sliding-window failed-auth limiter (guards bearer tokens and signed apply).
#[derive(Debug, Default)]
struct AuthRateLimiter {
    failures: VecDeque<Instant>,
}

impl AuthRateLimiter {
    const WINDOW: Duration = Duration::from_secs(60);
    const MAX_FAILURES: usize = 30;

    fn is_limited(&mut self) -> bool {
        let now = Instant::now();
        while self
            .failures
            .front()
            .is_some_and(|t| now.duration_since(*t) > Self::WINDOW)
        {
            self.failures.pop_front();
        }
        self.failures.len() >= Self::MAX_FAILURES
    }

    fn record_failure(&mut self) {
        self.failures.push_back(Instant::now());
        if self.failures.len() > Self::MAX_FAILURES * 2 {
            self.failures.pop_front();
        }
    }
}

/// Shared Axum router state.
#[derive(Clone, Debug)]
pub struct WebEditorState {
    /// Core permissions engine.
    pub engine: Arc<PermEngine>,
    /// Shared failed-auth rate limiter.
    limiter: Arc<Mutex<AuthRateLimiter>>,
}

/// Running handle for the background HTTP/WS editor thread.
#[derive(Debug)]
pub struct WebEditorHandle {
    addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    join: Option<thread::JoinHandle<()>>,
}

impl WebEditorHandle {
    /// Bound socket address (useful when binding `127.0.0.1:0` in tests).
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Gracefully shuts down the background Tokio server.
    pub fn shutdown(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for WebEditorHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Builds the Axum [`Router`] (shared between production server and unit tests).
pub fn build_router(engine: Arc<PermEngine>) -> Router {
    let state = WebEditorState {
        engine,
        limiter: Arc::new(Mutex::new(AuthRateLimiter::default())),
    };
    Router::new()
        .route("/", get(index_handler))
        .route("/index.html", get(index_handler))
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .route("/health", get(health_handler))
        .route("/api/state", get(state_handler))
        .route("/api/users", get(users_handler))
        .route("/api/actions", get(actions_handler))
        .route("/api/stage", post(stage_handler))
        .route("/api/apply_signed", post(apply_signed_handler))
        .route("/ws", get(ws_handler))
        .with_state(state)
}

/// Spawns the Web Editor server on a dedicated background thread with its own Tokio runtime.
pub fn spawn(engine: Arc<PermEngine>, bind: &str) -> Result<WebEditorHandle, String> {
    let bind_addr: SocketAddr = bind
        .parse()
        .map_err(|e| format!("invalid web-editor.bind '{bind}': {e}"))?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("permcore-web")
        .build()
        .map_err(|e| format!("failed to build tokio runtime: {e}"))?;

    let listener = rt
        .block_on(TcpListener::bind(bind_addr))
        .map_err(|e| format!("failed to bind web editor on {bind_addr}: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("failed to read local_addr: {e}"))?;

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let router = build_router(engine);

    let join = thread::Builder::new()
        .name("permcore-web-main".to_owned())
        .spawn(move || {
            rt.block_on(async move {
                let _ = axum::serve(listener, router)
                    .with_graceful_shutdown(async move {
                        let _ = shutdown_rx.changed().await;
                    })
                    .await;
            });
        })
        .map_err(|e| format!("failed to spawn web editor thread: {e}"))?;

    Ok(WebEditorHandle {
        addr: local_addr,
        shutdown_tx,
        join: Some(join),
    })
}

async fn index_handler() -> impl IntoResponse {
    let html = std::str::from_utf8(EDITOR_HTML).unwrap_or("<html><body>UTF-8 error</body></html>");
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store, must-revalidate"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::X_FRAME_OPTIONS,
                HeaderValue::from_static("DENY"),
            ),
            (
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(
                    "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self' ws: wss:; frame-ancestors 'none'; base-uri 'self'",
                ),
            ),
        ],
        Html(html),
    )
}

async fn health_handler(State(state): State<WebEditorState>) -> impl IntoResponse {
    Json(serde_json::json!({
        "ok": true,
        "plugin": "permcore",
        "revision": state.engine.revision()
    }))
}

#[derive(Debug, Deserialize)]
struct TokenQuery {
    token: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
}

fn extract_token(headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    if let Some(auth) = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        && let Some(t) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) {
            let trimmed = t.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    if let Some(t) = query {
        let trimmed = t.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    None
}

fn err_response(status: StatusCode, msg: impl Into<String>) -> Response {
    (
        status,
        Json(serde_json::json!({ "error": msg.into() })),
    )
        .into_response()
}

fn auth_or_reject(
    state: &WebEditorState,
    headers: &HeaderMap,
    q_token: Option<&str>,
) -> Result<crate::engine::EditorSession, Response> {
    if state.limiter.lock().is_limited() {
        return Err(err_response(
            StatusCode::TOO_MANY_REQUESTS,
            "too many failed auth attempts; retry shortly",
        ));
    }
    let Some(token) = extract_token(headers, q_token) else {
        return Err(err_response(
            StatusCode::UNAUTHORIZED,
            "missing session token (run /pc editor)",
        ));
    };
    state.engine.validate_session(&token).ok_or_else(|| {
        state.limiter.lock().record_failure();
        err_response(StatusCode::UNAUTHORIZED, "invalid or expired session token")
    })
}

#[derive(Debug, Serialize)]
struct StateGroupDto {
    name: String,
    weight: i32,
    display_name: Option<String>,
    nodes: Vec<crate::model::Node>,
}

async fn state_handler(
    State(state): State<WebEditorState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if let Err(resp) = auth_or_reject(&state, &headers, query.token.as_deref()) {
        return resp;
    }
    let snap = state.engine.snapshot();
    let mut groups: Vec<StateGroupDto> = snap
        .groups_sorted_by_weight()
        .into_iter()
        .map(|g| StateGroupDto {
            name: g.name.clone(),
            weight: g.base_weight,
            display_name: snap.group_display_name(&g.name),
            nodes: snap
                .raw
                .groups
                .get(&g.name)
                .map(|r| r.nodes.clone())
                .unwrap_or_default(),
        })
        .collect();
    groups.sort_by(|a, b| b.weight.cmp(&a.weight).then_with(|| a.name.cmp(&b.name)));

    let tracks: Vec<_> = snap.raw.tracks.values().cloned().collect();
    let users: Vec<_> = snap.raw.users.values().take(200).cloned().collect();
    let registered_permissions = state.engine.registered_permissions();
    let mut suggestion_set: std::collections::BTreeSet<String> =
        snap.known_permission_keys().into_iter().collect();
    for rp in &registered_permissions {
        suggestion_set.insert(rp.key.clone());
    }
    let suggestions: Vec<String> = suggestion_set.into_iter().collect();
    let cfg = state.engine.config();
    Json(serde_json::json!({
        "revision": snap.revision,
        "server": cfg.server,
        "groups": groups,
        "tracks": tracks,
        "users": users,
        "suggestions": suggestions,
        "registered_permissions": registered_permissions,
        "trusted_keys": state.engine.trusted_keys().len()
    }))
    .into_response()
}

async fn users_handler(
    State(state): State<WebEditorState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if let Err(resp) = auth_or_reject(&state, &headers, query.token.as_deref()) {
        return resp;
    }
    let needle = query.q.unwrap_or_default().trim().to_ascii_lowercase();
    let limit = query.limit.unwrap_or(50).min(200);
    let snap = state.engine.snapshot();
    let users: Vec<_> = snap
        .raw
        .users
        .values()
        .filter(|u| {
            needle.is_empty()
                || u.username.to_ascii_lowercase().contains(&needle)
                || u.uuid.to_ascii_lowercase().contains(&needle)
        })
        .take(limit)
        .cloned()
        .collect();
    Json(serde_json::json!({ "users": users })).into_response()
}

async fn actions_handler(
    State(state): State<WebEditorState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if let Err(resp) = auth_or_reject(&state, &headers, query.token.as_deref()) {
        return resp;
    }
    let limit = query.limit.unwrap_or(50).min(200);
    match state.engine.recent_actions(limit, 1) {
        Ok(actions) => Json(serde_json::json!({ "actions": actions })).into_response(),
        Err(e) => err_response(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn stage_handler(
    State(state): State<WebEditorState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    Json(cs): Json<ChangeSet>,
) -> Response {
    // Basic CSWSH guard: if browser sent an Origin header, require host match.
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok())
    {
        let origin_host = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://"))
            .unwrap_or(origin);
        let origin_host = origin_host.split('/').next().unwrap_or(origin_host);
        if !origin_host.eq_ignore_ascii_case(host) {
            return err_response(StatusCode::FORBIDDEN, "cross-origin websocket rejected");
        }
    }
    let sess = match auth_or_reject(&state, &headers, query.token.as_deref()) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    match state.engine.stage_changeset(cs, &sess.actor_name) {
        Ok(staged) => Json(staged).into_response(),
        Err(e) if e.contains("optimistic concurrency conflict") => {
            err_response(StatusCode::CONFLICT, e)
        }
        Err(e) => err_response(StatusCode::BAD_REQUEST, e),
    }
}

/// Request payload for Ed25519-signed direct apply (`/api/apply_signed`).
#[derive(Debug, Deserialize, Serialize)]
pub struct SignedApplyRequest {
    /// Key identifier registered via `/lp trusteditor`.
    pub key_id: String,
    /// Exact UTF-8 JSON string of the [`ChangeSet`] that was signed.
    pub payload_json: String,
    /// Base64-encoded 64-byte Ed25519 signature over `payload_json`.
    pub signature_b64: String,
}

async fn apply_signed_handler(
    State(state): State<WebEditorState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    Json(req): Json<SignedApplyRequest>,
) -> Response {
    if let Err(resp) = auth_or_reject(&state, &headers, query.token.as_deref()) {
        return resp;
    }
    let key = match state.engine.verify_editor_signature(
        &req.key_id,
        req.payload_json.as_bytes(),
        &req.signature_b64,
    ) {
        Ok(k) => k,
        Err(e) => return err_response(StatusCode::FORBIDDEN, e),
    };
    let cs: ChangeSet = match serde_json::from_str(&req.payload_json) {
        Ok(c) => c,
        Err(e) => return err_response(StatusCode::BAD_REQUEST, format!("invalid payload_json: {e}")),
    };
    let actor = Actor::web_editor(&format!("key:{}", key.key_id));
    match state.engine.apply_changeset_atomic(&cs, &actor) {
        Ok(applied) => Json(serde_json::json!({
            "applied": applied,
            "revision": state.engine.revision(),
            "key_id": key.key_id
        }))
        .into_response(),
        Err(e) if e.contains("optimistic concurrency conflict") => {
            err_response(StatusCode::CONFLICT, e)
        }
        Err(e) => err_response(StatusCode::BAD_REQUEST, e),
    }
}

async fn ws_handler(
    State(state): State<WebEditorState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    // Basic CSWSH guard: if browser sent an Origin header, require host match.
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok())
    {
        let origin_host = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://"))
            .unwrap_or(origin);
        let origin_host = origin_host.split('/').next().unwrap_or(origin_host);
        if !origin_host.eq_ignore_ascii_case(host) {
            return err_response(StatusCode::FORBIDDEN, "cross-origin websocket rejected");
        }
    }
    let sess = match auth_or_reject(&state, &headers, query.token.as_deref()) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let engine = Arc::clone(&state.engine);
    ws.on_upgrade(move |socket| handle_ws(socket, engine, sess.actor_name))
}

async fn handle_ws(mut socket: WebSocket, engine: Arc<PermEngine>, actor_name: String) {
    let mut rx = engine.subscribe_events();
    let hello = serde_json::json!({
        "type": "connected",
        "revision": engine.revision(),
        "actor": actor_name
    });
    if socket.send(Message::Text(hello.to_string())).await.is_err() {
        return;
    }
    let mut ping_interval = tokio::time::interval(std::time::Duration::from_secs(30));
    ping_interval.tick().await;

    loop {
        tokio::select! {
            _ = ping_interval.tick() => {
                if socket.send(Message::Ping(Vec::new())).await.is_err() {
                    break;
                }
            }
            evt = rx.recv() => {
                match evt {
                    Ok(ev) => {
                        if let Ok(text) = serde_json::to_string(&ev)
                            && socket.send(Message::Text(text)).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        // Support signed direct-apply over WS too.
                        if let Ok(req) = serde_json::from_str::<SignedApplyRequest>(&text) {
                            let reply = match engine.verify_editor_signature(
                                &req.key_id,
                                req.payload_json.as_bytes(),
                                &req.signature_b64,
                            ) {
                                Ok(key) => match serde_json::from_str::<ChangeSet>(&req.payload_json) {
                                    Ok(cs) => {
                                        let actor = Actor::web_editor(&format!("ws-key:{}", key.key_id));
                                        match engine.apply_changeset_atomic(&cs, &actor) {
                                            Ok(applied) => serde_json::json!({
                                                "type": "applied",
                                                "applied": applied,
                                                "revision": engine.revision()
                                            }),
                                            Err(e) => serde_json::json!({ "type": "error", "error": e }),
                                        }
                                    }
                                    Err(e) => serde_json::json!({ "type": "error", "error": e.to_string() }),
                                },
                                Err(e) => serde_json::json!({ "type": "error", "error": e }),
                            };
                            let _ = socket.send(Message::Text(reply.to_string())).await;
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        let _ = socket.send(Message::Pong(p)).await;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}
