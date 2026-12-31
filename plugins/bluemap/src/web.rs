//! Embedded Axum + Tokio HTTP/WebSocket server for BlueMap.
//!
//! Routes:
//! - `GET /` — embedded interactive HTML5 Canvas map SPA (`web/index.html`)
//! - `GET /health` — JSON server health & render status
//! - `GET /maps/api/maps` — map definitions & live counts
//! - `GET /maps/:map/live/players.json` — BlueMap-compatible live players JSON
//! - `GET /maps/:map/live/markers.json` — BlueMap-compatible markers JSON
//! - `GET /maps/:map/tiles/index.json` — list of cached `[cx, cz]` terrain tiles
//! - `GET /maps/:map/tiles/:cx/:cz` — raw `16×16` RGBA bytes (`.bin`) or JSON (`.json`)
//! - `POST /maps/:map/live/markers` — add/update marker (token or local only)
//! - `DELETE /maps/:map/live/markers/:id` — remove marker (token or local only)
//! - `GET /ws` — WebSocket live player/marker/render event stream

use std::net::SocketAddr;
use std::sync::Arc;
use std::thread::JoinHandle;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{delete, get};
use axum::Router;
use parking_lot::Mutex;
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::engine::{BlueMapEngine, MapMarker, Position3D};

/// Embedded single-page interactive map application (zero external CDN).
pub const INDEX_HTML: &str = include_str!("../web/index.html");

/// Shared Axum router state.
#[derive(Debug, Clone)]
pub struct WebState {
    pub engine: Arc<BlueMapEngine>,
}

/// Builds the Axum [`Router`] for both live serving and unit/integration tests.
pub fn build_router(engine: Arc<BlueMapEngine>) -> Router {
    let state = WebState { engine };
    Router::new()
        .route("/", get(index_handler))
        .route("/health", get(health_handler))
        .route("/maps/api/maps", get(maps_api_handler))
        .route("/maps/:map/live/players.json", get(players_handler))
        .route(
            "/maps/:map/live/markers.json",
            get(markers_get_handler),
        )
        .route(
            "/maps/:map/live/markers",
            axum::routing::post(markers_post_handler),
        )
        .route(
            "/maps/:map/live/markers/:id",
            delete(markers_delete_handler),
        )
        .route("/maps/:map/tiles/index.json", get(tiles_index_handler))
        .route("/maps/:map/tiles/:cx/:file", get(tile_get_handler))
        .route("/ws", get(ws_handler))
        .with_state(state)
}

async fn index_handler() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn health_handler(State(state): State<WebState>) -> Json<serde_json::Value> {
    let cfg = state.engine.config();
    Json(serde_json::json!({
        "status": "ok",
        "plugin": "bluemap",
        "version": env!("CARGO_PKG_VERSION"),
        "url": state.engine.server_url(),
        "started_at": state.engine.started_at(),
        "online_players": state.engine.player_count(),
        "maps": cfg.maps.len(),
        "render": state.engine.render_status(),
    }))
}

async fn maps_api_handler(State(state): State<WebState>) -> Json<serde_json::Value> {
    let cfg = state.engine.config();
    let maps = state.engine.maps_api_payload();
    Json(serde_json::json!({
        "title": cfg.webapp.title,
        "defaultToFlatView": cfg.webapp.default_to_flat_view,
        "minZoomDistance": cfg.webapp.min_zoom_distance,
        "maxZoomDistance": cfg.webapp.max_zoom_distance,
        "maps": maps,
    }))
}

async fn players_handler(
    State(state): State<WebState>,
    Path(map): Path<String>,
) -> Json<crate::engine::PlayersPayload> {
    Json(state.engine.players_for_map(&map))
}

async fn markers_get_handler(
    State(state): State<WebState>,
    Path(map): Path<String>,
) -> Json<std::collections::BTreeMap<String, crate::engine::MarkerSetJson>> {
    Json(state.engine.markers_json_for_map(&map))
}

async fn tiles_index_handler(
    State(state): State<WebState>,
    Path(map): Path<String>,
) -> Json<serde_json::Value> {
    let coords = state.engine.tiles().list_coords(&map);
    let count = coords.len();
    Json(serde_json::json!({
        "map": map,
        "tileSize": crate::tiles::TILE_SIZE,
        "count": count,
        "chunks": coords,
    }))
}

async fn tile_get_handler(
    State(state): State<WebState>,
    Path((map, cx_str, file)): Path<(String, String, String)>,
) -> Response {
    let Ok(cx) = cx_str.parse::<i32>() else {
        return (StatusCode::BAD_REQUEST, "invalid chunk x").into_response();
    };
    let (cz_str, is_json) = if let Some(s) = file.strip_suffix(".json") {
        (s, true)
    } else if let Some(s) = file.strip_suffix(".bin") {
        (s, false)
    } else {
        return (StatusCode::BAD_REQUEST, "expected <cz>.bin or <cz>.json").into_response();
    };
    let Ok(cz) = cz_str.parse::<i32>() else {
        return (StatusCode::BAD_REQUEST, "invalid chunk z").into_response();
    };
    let Some(tile) = state.engine.tiles().get(&map, cx, cz) else {
        return (StatusCode::NOT_FOUND, "tile not cached").into_response();
    };
    if is_json {
        return (
            StatusCode::OK,
            [(axum::http::header::CACHE_CONTROL, "public, max-age=15")],
            Json(serde_json::json!({
                "cx": tile.cx,
                "cz": tile.cz,
                "heights": tile.heights,
                "colors": tile.to_hex_palette(),
                "rendered_ms": tile.rendered_ms,
            })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        [
            (axum::http::header::CONTENT_TYPE, "application/octet-stream"),
            (axum::http::header::CACHE_CONTROL, "public, max-age=15"),
        ],
        tile.to_rgba_bytes(),
    )
        .into_response()
}

/// Request payload accepted by `POST /maps/:map/live/markers`.
#[derive(Debug, Deserialize)]
pub struct MarkerPostBody {
    pub id: String,
    #[serde(default)]
    pub set: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub marker_type: String,
    pub position: Position3D,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub color: String,
    #[serde(default = "default_true")]
    pub listed: bool,
}

fn default_true() -> bool {
    true
}

const MAX_WS_CLIENTS: usize = 64;
static ACTIVE_WS_CLIENTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Constant-time byte comparison to prevent timing side channels on auth tokens.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_authorized(
    engine: &BlueMapEngine,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> bool {
    let token = engine.config().plugin.marker_write_token;
    if !token.trim().is_empty() {
        let Some(header_tok) = headers
            .get("x-auth-token")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
        else {
            return false;
        };
        return constant_time_eq(header_tok.as_bytes(), token.trim().as_bytes());
    }
    // Fail-closed: if ConnectInfo is absent (e.g., proxy/test without peer address), deny writes.
    matches!(peer, Some(addr) if addr.ip().is_loopback())
}

async fn markers_post_handler(
    State(state): State<WebState>,
    Path(map): Path<String>,
    headers: HeaderMap,
    connect: Option<ConnectInfo<SocketAddr>>,
    Json(body): Json<MarkerPostBody>,
) -> Response {
    if !is_authorized(&state.engine, &headers, connect.map(|c| c.0)) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    let marker = MapMarker {
        id: body.id.clone(),
        set: body.set,
        label: if body.label.trim().is_empty() {
            body.id
        } else {
            body.label
        },
        marker_type: body.marker_type,
        position: body.position,
        detail: body.detail,
        color: body.color,
        listed: body.listed,
        updated_at: String::new(),
    };
    match state.engine.upsert_marker(&map, marker) {
        Ok(saved) => (StatusCode::OK, Json(saved)).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": err })),
        )
            .into_response(),
    }
}

async fn markers_delete_handler(
    State(state): State<WebState>,
    Path((map, id)): Path<(String, String)>,
    headers: HeaderMap,
    connect: Option<ConnectInfo<SocketAddr>>,
) -> Response {
    if !is_authorized(&state.engine, &headers, connect.map(|c| c.0)) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    match state.engine.remove_marker(&map, &id) {
        Ok(true) => (
            StatusCode::OK,
            Json(serde_json::json!({ "deleted": true, "id": id })),
        )
            .into_response(),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "deleted": false, "id": id })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err })),
        )
            .into_response(),
    }
}

async fn ws_handler(State(state): State<WebState>, ws: WebSocketUpgrade) -> Response {
    let ok = ACTIVE_WS_CLIENTS
        .try_update(
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Relaxed,
            |n| (n < MAX_WS_CLIENTS).then_some(n + 1),
        )
        .is_ok();
    if !ok {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "too many websocket clients" })),
        )
            .into_response();
    }
    ws.on_upgrade(move |socket| async move {
        struct WsGuard;
        impl Drop for WsGuard {
            fn drop(&mut self) {
                ACTIVE_WS_CLIENTS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            }
        }
        let _guard = WsGuard;
        handle_ws_client(state.engine, socket).await;
    })
    .into_response()
}

async fn handle_ws_client(engine: Arc<BlueMapEngine>, mut socket: WebSocket) {
    let mut rx = engine.subscribe();
    // Send initial render status snapshot on connect.
    let init = crate::engine::LiveEvent::Render {
        status: engine.render_status(),
    };
    if let Ok(json) = serde_json::to_string(&init)
        && socket.send(Message::Text(json)).await.is_err()
    {
        return;
    }

    loop {
        tokio::select! {
            ev = rx.recv() => {
                match ev {
                    Ok(event) => {
                        if let Ok(json) = serde_json::to_string(&event)
                            && socket.send(Message::Text(json)).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Ping(p))) => {
                        if socket.send(Message::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

/// Handle managing the background Tokio runtime thread running the Axum server.
#[derive(Debug)]
pub struct WebServerHandle {
    shutdown: Mutex<Option<oneshot::Sender<()>>>,
    join: Mutex<Option<JoinHandle<()>>>,
    bound_addr: SocketAddr,
}

impl WebServerHandle {
    /// Spawns the embedded Axum server on a dedicated background OS thread.
    pub fn start(engine: Arc<BlueMapEngine>, bind_addr: SocketAddr) -> std::io::Result<Self> {
        let std_listener = std::net::TcpListener::bind(bind_addr)?;
        std_listener.set_nonblocking(true)?;
        let actual_addr = std_listener.local_addr()?;

        let url = format!("http://{actual_addr}");
        engine.set_server_url(Some(url));

        let (tx, rx) = oneshot::channel::<()>();
        let router = build_router(Arc::clone(&engine));

        let join = std::thread::Builder::new()
            .name("bluemap-web".to_owned())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                else {
                    engine.set_server_url(None);
                    return;
                };
                rt.block_on(async move {
                    let Ok(listener) = TcpListener::from_std(std_listener) else {
                        engine.set_server_url(None);
                        return;
                    };
                    let serve = axum::serve(
                        listener,
                        router.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .with_graceful_shutdown(async move {
                        let _ = rx.await;
                    });
                    let _ = serve.await;
                    engine.set_server_url(None);
                });
            })?;

        Ok(Self {
            shutdown: Mutex::new(Some(tx)),
            join: Mutex::new(Some(join)),
            bound_addr: actual_addr,
        })
    }

    /// Returns the actual bound socket address (resolved when configured with port `0`).
    pub fn local_addr(&self) -> SocketAddr {
        self.bound_addr
    }

    /// Signals graceful shutdown and waits for the server thread to exit.
    pub fn shutdown(&self) {
        if let Some(tx) = self.shutdown.lock().take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.join.lock().take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WebServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}
