//! Unit and integration tests for `bluemap`.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::Value;

use crate::config::{
    BlueMapConfig, parse_core_conf, parse_map_conf, parse_plugin_conf, parse_webapp_conf,
    parse_webserver_conf,
};
use crate::engine::{BlueMapEngine, MapMarker, Position3D, Rotation3D};
use crate::web::WebServerHandle;

fn temp_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bluemap_test_{label}_{}_{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn parse_real_bluemap_reference_configs_read_only() {
    let root = Path::new(r"test_fixtures/plugins/BlueMap");
    if !root.is_dir() {
        return;
    }
    let cfg = BlueMapConfig::load_from_dir(root);
    assert!(cfg.webserver.enabled);
    assert_eq!(cfg.webserver.port, 25566);
    assert_eq!(cfg.core.render_thread_count, 1);
    assert!(cfg.plugin.live_player_markers);
    assert_eq!(cfg.plugin.hidden_game_modes, vec!["spectator"]);
    assert_eq!(cfg.plugin.player_render_limit, 5);
    assert!(cfg.webapp.enabled);
    assert_eq!(cfg.maps.len(), 3);
    assert_eq!(cfg.maps[0].id, "overworld");
    assert_eq!(cfg.maps[0].sorting, 0);
    assert_eq!(cfg.maps[1].id, "overworld_the_nether");
    assert_eq!(cfg.maps[1].sorting, 100);
    assert_eq!(cfg.maps[2].id, "overworld_the_end");
    assert_eq!(cfg.maps[2].sorting, 200);
}

#[test]
fn conf_parsers_handle_auto_port_and_comments() {
    let ws = parse_webserver_conf(
        r#"
        # comment
        enabled: true
        ip: "127.0.0.1"
        port: auto // inline comment
        "#,
    );
    assert_eq!(ws.port, 0);
    assert_eq!(ws.bind_addr().port(), 0);

    let ws_bind = parse_webserver_conf("bind = \"127.0.0.1:0\"\nport: 8100\n");
    assert_eq!(ws_bind.bind_addr().port(), 0);

    let core = parse_core_conf("render-thread-count: 4\nmetrics: false\n");
    assert_eq!(core.render_thread_count, 4);
    assert!(!core.metrics);

    let plugin = parse_plugin_conf(
        "live-player-markers: true\nhidden-game-modes: [\"spectator\", \"creative\"]\n",
    );
    assert_eq!(plugin.hidden_game_modes, vec!["spectator", "creative"]);

    let webapp = parse_webapp_conf("title: \"My Map\"\ndefault-to-flat-view: true\n");
    assert_eq!(webapp.title, "My Map");
    assert!(webapp.default_to_flat_view);

    let map = parse_map_conf(
        "spawn",
        "world: \"Overworld\"\nname: \"Spawn\"\nsorting: -5\nstart-pos: { x: 120, z: -45 }\nambient-light: 0.25\n",
    );
    assert_eq!(map.id, "spawn");
    assert_eq!(map.sorting, -5);
    assert_eq!(map.start_pos, [120.0, -45.0]);
    assert!((map.ambient_light - 0.25).abs() < f64::EPSILON);
}

#[test]
fn player_tracking_and_marker_crud_persistence() {
    let dir = temp_dir("engine");
    let engine = BlueMapEngine::new(dir.clone(), BlueMapConfig::default());

    engine.upsert_player_join(
        1,
        "00000000-0000-0000-0000-000000000001".to_owned(),
        "Alice".to_owned(),
        "Overworld".to_owned(),
        Position3D {
            x: 10.0,
            y: 64.0,
            z: -20.0,
        },
        Rotation3D {
            pitch: 0.0,
            yaw: 90.0,
            roll: 0.0,
        },
        "survival".to_owned(),
    );
    engine.upsert_player_join(
        2,
        "00000000-0000-0000-0000-000000000002".to_owned(),
        "Ghost".to_owned(),
        "Overworld".to_owned(),
        Position3D {
            x: 0.0,
            y: 70.0,
            z: 0.0,
        },
        Rotation3D {
            pitch: 0.0,
            yaw: 0.0,
            roll: 0.0,
        },
        "spectator".to_owned(),
    );

    let payload = engine.players_for_map("overworld");
    assert_eq!(payload.players.len(), 1);
    assert_eq!(payload.players[0].name, "Alice");
    assert!(!payload.players[0].foreign);

    // Marker CRUD + persistence across reload
    let saved = engine
        .upsert_marker(
            "overworld",
            MapMarker {
                id: "spawn_hub".to_owned(),
                set: "poi".to_owned(),
                label: "Spawn Hub".to_owned(),
                marker_type: "poi".to_owned(),
                position: Position3D {
                    x: 0.0,
                    y: 65.0,
                    z: 0.0,
                },
                detail: "Main city".to_owned(),
                color: "#38bdf8".to_owned(),
                listed: true,
                updated_at: String::new(),
            },
        )
        .expect("save marker");
    assert_eq!(saved.id, "spawn_hub");

    let reloaded = BlueMapEngine::new(dir.clone(), BlueMapConfig::default());
    let list = reloaded.list_markers("overworld");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].label, "Spawn Hub");

    assert!(reloaded.remove_marker("overworld", "spawn_hub").expect("rm"));
    assert!(reloaded.list_markers("overworld").is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn embedded_webserver_integration_endpoints() {
    let dir = temp_dir("web");
    let engine = Arc::new(BlueMapEngine::new(dir.clone(), BlueMapConfig::default()));
    engine.upsert_player_join(
        42,
        "00000000-0000-0000-0000-000000000042".to_owned(),
        "Steve".to_owned(),
        "Overworld".to_owned(),
        Position3D {
            x: 100.5,
            y: 64.0,
            z: -50.25,
        },
        Rotation3D {
            pitch: 10.0,
            yaw: 180.0,
            roll: 0.0,
        },
        "survival".to_owned(),
    );

    let handle =
        WebServerHandle::start(Arc::clone(&engine), "127.0.0.1:0".parse().expect("addr"))
            .expect("start webserver");
    let addr = handle.local_addr();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    rt.block_on(async move {
        let base = format!("http://{addr}");

        // GET /
        let (status, body) = http_get(&format!("{base}/")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.contains("Soulshale BlueMap"));
        assert!(body.contains("<canvas id=\"map\">"));

        // GET /health
        let (status, body) = http_get(&format!("{base}/health")).await;
        assert_eq!(status, StatusCode::OK);
        let json: Value = serde_json::from_str(&body).expect("health json");
        assert_eq!(json["status"], "ok");
        assert_eq!(json["online_players"], 1);

        // GET /maps/api/maps
        let (status, body) = http_get(&format!("{base}/maps/api/maps")).await;
        assert_eq!(status, StatusCode::OK);
        let json: Value = serde_json::from_str(&body).expect("maps json");
        assert_eq!(json["maps"].as_array().expect("maps arr").len(), 3);

        // GET /maps/overworld/live/players.json
        let (status, body) = http_get(&format!("{base}/maps/overworld/live/players.json")).await;
        assert_eq!(status, StatusCode::OK);
        let json: Value = serde_json::from_str(&body).expect("players json");
        assert_eq!(json["players"][0]["name"], "Steve");

        // GET /maps/overworld/live/markers.json (empty)
        let (status, body) = http_get(&format!("{base}/maps/overworld/live/markers.json")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.trim(), "{}");

        // GET /maps/overworld/tiles/index.json (empty before tiles added)
        let (status, body) = http_get(&format!("{base}/maps/overworld/tiles/index.json")).await;
        assert_eq!(status, StatusCode::OK);
        let idx: Value = serde_json::from_str(&body).expect("tiles index json");
        assert_eq!(idx["count"], 0);

        // Populate a synthetic terrain tile and verify both .json and .bin endpoints
        let tile = crate::tiles::TerrainTile {
            cx: 0,
            cz: 0,
            heights: vec![64; crate::tiles::TILE_PIXELS],
            rgb: vec![0x34a853; crate::tiles::TILE_PIXELS],
            rendered_ms: 1_700_000_000_000,
        };
        engine.tiles().put("overworld", tile);

        let (status, body) = http_get(&format!("{base}/maps/overworld/tiles/index.json")).await;
        assert_eq!(status, StatusCode::OK);
        let idx: Value = serde_json::from_str(&body).expect("tiles index json");
        assert_eq!(idx["count"], 1);
        assert_eq!(idx["chunks"][0], serde_json::json!([0, 0]));

        let (status, body) = http_get(&format!("{base}/maps/overworld/tiles/0/0.json")).await;
        assert_eq!(status, StatusCode::OK);
        let tj: Value = serde_json::from_str(&body).expect("tile json");
        assert_eq!(tj["cx"], 0);
        assert_eq!(tj["cz"], 0);
        assert_eq!(tj["colors"][0], "#34a853");

        let (status, raw_bytes) = http_get_bytes(&format!("{base}/maps/overworld/tiles/0/0.bin")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(raw_bytes.len(), crate::tiles::TILE_RGBA_LEN);
        assert_eq!(&raw_bytes[0..4], &[0x34, 0xa8, 0x53, 0xff]);

        let (status, _) = http_get(&format!("{base}/maps/overworld/tiles/9/9.bin")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    });

    handle.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

async fn http_get_bytes(url: &str) -> (StatusCode, Vec<u8>) {
    let rest = url.strip_prefix("http://").expect("http prefix");
    let (host, path) = rest.split_once('/').expect("slash");
    let mut stream = tokio::net::TcpStream::connect(host).await.expect("connect");
    let req = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    stream.write_all(req.as_bytes()).await.expect("write");
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.expect("read");
    let split = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("split http bytes");
    let head = String::from_utf8_lossy(&resp[..split]);
    let code: u16 = head
        .lines()
        .next()
        .expect("status line")
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("parse code");
    (
        StatusCode::from_u16(code).expect("valid code"),
        resp[split + 4..].to_vec(),
    )
}

#[test]
fn sanitize_id_blocks_traversal_and_auth_fails_closed() {
    use crate::engine::sanitize_id;
    use crate::web::constant_time_eq;

    assert_eq!(sanitize_id(".."), "");
    assert_eq!(sanitize_id("."), "");
    assert_eq!(sanitize_id("../secret"), "secret");
    assert_eq!(sanitize_id("overworld..nether"), "");
    assert_eq!(sanitize_id("overworld_the_nether"), "overworld_the_nether");
    assert!(constant_time_eq(b"secret-token", b"secret-token"));
    assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
    assert!(!constant_time_eq(b"short", b"longer"));
}

async fn http_get(url: &str) -> (StatusCode, String) {
    let rest = url.strip_prefix("http://").expect("http prefix");
    let (host, path) = rest.split_once('/').expect("slash");
    let mut stream = tokio::net::TcpStream::connect(host).await.expect("connect");
    let req = format!("GET /{path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    stream.write_all(req.as_bytes()).await.expect("write");
    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).await.expect("read");
    let text = String::from_utf8_lossy(&resp).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").expect("split http");
    let code: u16 = head
        .lines()
        .next()
        .expect("status line")
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("parse code");
    (StatusCode::from_u16(code).expect("valid code"), body.to_owned())
}
