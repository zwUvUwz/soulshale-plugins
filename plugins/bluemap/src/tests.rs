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
    let root = Path::new(r"D:\MC\MC Toka_BEOS\plugins\BlueMap");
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

#[test]
fn shape_extrude_markers_persistence_and_escape() {
    use crate::engine::{MarkerSetMeta, ShapeMarker, escape_html};
    let dir = temp_dir("shapes");
    let engine = BlueMapEngine::new(dir.clone(), BlueMapConfig::default());

    let meta = MarkerSetMeta {
        id: "claims_basic".to_owned(),
        label: "Basic Claims".to_owned(),
        toggleable: true,
        default_hidden: false,
        sorting: 10,
    };
    let shape = ShapeMarker {
        id: "c_1".to_owned(),
        set: "claims_basic".to_owned(),
        marker_type: "extrude".to_owned(),
        label: "Base".to_owned(),
        detail: escape_html("<script>alert(1)</script>"),
        link: Some("/claimtp 1".to_owned()),
        position: None,
        shape: vec![[0.0, 0.0], [16.0, 0.0], [16.0, 16.0], [0.0, 16.0]],
        holes: vec![vec![[4.0, 4.0], [8.0, 4.0], [8.0, 8.0], [4.0, 8.0]]],
        min_y: Some(60.0),
        max_y: Some(90.0),
        line_color: "javascript:alert(1)".to_owned(),
        line_width: 99.0,
        fill_color: "#22c55e".to_owned(),
        fill_opacity: 2.0,
        sorting: 0,
        listed: true,
        min_zoom: Some(0.1),
        props: Default::default(),
        updated_at: String::new(),
    };
    let saved = engine
        .upsert_shape("overworld", meta.clone(), shape)
        .expect("upsert shape");
    assert_eq!(saved.line_color, "#facc15");
    assert!((saved.line_width - 16.0).abs() < f64::EPSILON);
    assert!((saved.fill_opacity - 1.0).abs() < f64::EPSILON);
    assert!(!saved.detail.contains("<script>"));

    // Reload preserves shapes.json even without markers.json
    let reloaded = BlueMapEngine::new(dir.clone(), BlueMapConfig::default());
    let combined = reloaded.combined_markers_json_for_map("overworld");
    assert!(combined.contains_key("claims_basic"));
    let c1 = &combined["claims_basic"].markers["c_1"];
    assert_eq!(c1["type"], "extrude");
    assert_eq!(c1["minY"], 60.0);
    assert_eq!(c1["maxY"], 90.0);
    assert_eq!(c1["holes"].as_array().expect("holes").len(), 1);

    // Replace set atomically
    let n = reloaded
        .replace_shape_set("overworld", meta, Vec::new())
        .expect("replace empty");
    assert_eq!(n, 0);
    assert!(
        reloaded.shapes_json_for_map("overworld")["claims_basic"]
            .markers
            .is_empty()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bluemap_v1_service_header_and_ffi_roundtrip() {
    use crate::service::{
        BLUEMAP_SERVICE_V1, BLUEMAP_VERSION, BlueMapServiceV1, clear_global_engine,
        set_global_engine,
    };
    use abi_support::service::ServiceHeader;
    use soulshale_plugin::abi::{Str, StrBuf, status};
    use std::ffi::c_void;
    use std::mem::{offset_of, size_of};

    assert_eq!(offset_of!(BlueMapServiceV1, header), 0);
    let ptr = (&raw const BLUEMAP_SERVICE_V1).cast::<c_void>();
    // SAFETY: static valid table.
    let table = unsafe {
        abi_support::service::validate_table_header::<BlueMapServiceV1>(
            ptr,
            BLUEMAP_VERSION,
            BLUEMAP_VERSION,
        )
    }
    .expect("valid bluemap.v1");
    assert_eq!(table.header.size as usize, size_of::<BlueMapServiceV1>());
    assert!(table.header.is_compatible(size_of::<ServiceHeader>(), BLUEMAP_VERSION));

    let dir = temp_dir("svc");
    let engine = Arc::new(BlueMapEngine::new(dir.clone(), BlueMapConfig::default()));
    set_global_engine(Arc::clone(&engine));

    let mut enabled = 0u8;
    assert_eq!((table.is_enabled)(&raw mut enabled), status::OK);
    assert_eq!(enabled, 1);

    let mut buf = vec![0u8; 64];
    let mut sb = StrBuf {
        ptr: buf.as_mut_ptr(),
        cap: buf.len(),
        len: 0,
    };
    assert_eq!(
        (table.map_id_for_world)(Str::new("Overworld"), &raw mut sb),
        status::OK
    );
    let mapped = std::str::from_utf8(&buf[..sb.len]).expect("utf8");
    assert_eq!(mapped, "overworld");

    let meta = r#"{"id":"claims_admin","label":"Admin Claims","toggleable":true,"defaultHidden":false,"sorting":1}"#;
    let marker = r##"{"id":"a_1","type":"shape","label":"Spawn","shape":[[0,0],[10,0],[10,10],[0,10]],"lineColor":"#ef4444","fillColor":"#ef4444","fillOpacity":0.25}"##;
    assert_eq!(
        (table.upsert_shape_json)(Str::new("overworld"), Str::new(meta), Str::new(marker)),
        status::OK
    );
    assert_eq!(
        engine.shapes_json_for_map("overworld")["claims_admin"].markers.len(),
        1
    );
    assert_eq!(
        (table.remove_marker)(Str::new("overworld"), Str::new("claims_admin"), Str::new("a_1")),
        status::OK
    );
    assert_eq!(
        (table.remove_marker)(Str::new("overworld"), Str::new("claims_admin"), Str::new("a_1")),
        status::NOT_FOUND
    );

    clear_global_engine();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn html_shape_spa_has_layers_and_no_unescaped_detail() {
    let html = crate::web::INDEX_HTML;
    assert!(html.contains("tab-layers"));
    assert!(html.contains("pane-layers"));
    assert!(html.contains("info-card"));
    assert!(html.contains("evenodd"));
    // Detail & title are assigned via textContent (XSS-safe), never innerHTML.
    assert!(html.contains("document.getElementById(\"ic-detail\").textContent"));
    assert!(html.contains("document.getElementById(\"ic-title\").textContent"));
    assert!(html.contains("about-modal"));
    assert!(html.contains("shape-search"));
    assert!(!html.contains("https://fonts.googleapis.com"));
    assert!(!html.contains("cdn."));
}

#[test]
fn tile_store_compression_dedup_prune_and_eviction() {
    use crate::storage::TileStore;
    use crate::tiles::{TILE_PIXELS, TerrainTile, TileCache};

    let dir = temp_dir("tilestore");
    let store = Arc::new(TileStore::open(dir.join("bluemap_tiles.db"), true).expect("open"));
    let tile = TerrainTile {
        cx: 1,
        cz: -2,
        heights: vec![64; TILE_PIXELS],
        rgb: vec![0x4a9e3b; TILE_PIXELS],
        rendered_ms: 1_700_000_000_000,
    };
    assert!(store.put_if_changed("overworld", &tile).expect("first put"));
    // Identical re-render skips write via FNV-1a hash dedup.
    assert!(!store.put_if_changed("overworld", &tile).expect("dup put"));
    let st = store.stats();
    assert_eq!(st.db_tiles, 1);
    assert_eq!(st.db_writes, 1);
    assert_eq!(st.skipped_writes, 1);
    assert!(st.compression_ratio > 5.0);

    // Bounded RAM cache eviction + SQLite read-through promotion
    let cache = TileCache::new();
    cache.attach_store(Arc::clone(&store), 64);
    for i in 0..80 {
        let t = TerrainTile {
            cx: i,
            cz: 0,
            heights: vec![64 + (i % 5); TILE_PIXELS],
            rgb: vec![0x336699 + i as u32; TILE_PIXELS],
            rendered_ms: 1_700_000_000_000 + i64::from(i),
        };
        cache.put("overworld", t);
    }
    assert!(cache.len() <= 64);
    assert_eq!(cache.len_for_map("overworld"), 81);
    assert!(cache.get("overworld", 1, -2).is_some()); // fetched back from SQLite

    // Prune test: verify 8x8 region-blob packing collapses 80 chunks into few SQLite rows
    let st_after = store.stats();
    assert_eq!(st_after.storage_mode, "region-8x8");
    assert!(st_after.region_rows < st_after.db_tiles, "expected region packing (< 81 rows), got {}", st_after.region_rows);
    // Viewport query & prune (prunes oldest region blobs to <= 10 chunks)
    let view = cache.list_coords_in_bounds("overworld", 0, 5, 0, 0, 50);
    assert_eq!(view.len(), 6);
    let pruned = store.prune(10, 0, 1_700_000_001_000).expect("prune");
    assert!(pruned >= 71, "expected >= 71 pruned, got {pruned}");
    assert!(store.count_for_map("overworld") <= 10);
    let purged = store.purge(Some("overworld")).expect("purge");
    assert_eq!(purged, store.count_for_map("overworld") + purged);
    assert_eq!(store.count_for_map("overworld"), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn region_migration_and_hbin_endpoint() {
    use crate::storage::{COMPACT_TILE_LEN, TileStore, chunk_to_region};
    use crate::tiles::{TILE_PIXELS, TerrainTile};

    // Negative coordinate region mapping sanity
    assert_eq!(chunk_to_region(-1, -1), (-1, -1, 63));
    assert_eq!(chunk_to_region(0, 0), (0, 0, 0));

    // Legacy `tiles` table auto-migrates into `region_tiles` on open()
    let dir = temp_dir("migrate");
    let db = dir.join("legacy.db");
    {
        let conn = rusqlite::Connection::open(&db).expect("open");
        conn.execute_batch(
            "CREATE TABLE tiles (map_id TEXT, cx INTEGER, cz INTEGER, hash INTEGER, codec INTEGER, payload BLOB, raw_len INTEGER, updated_ms INTEGER, PRIMARY KEY (map_id, cx, cz));",
        )
        .expect("create legacy");
        let raw = crate::storage::encode_compact(&TerrainTile {
            cx: -3,
            cz: 2,
            heights: vec![72; TILE_PIXELS],
            rgb: vec![0x228833; TILE_PIXELS],
            rendered_ms: 1_700_000_000_000,
        });
        conn.execute(
            "INSERT INTO tiles VALUES ('overworld', -3, 2, 123, 0, ?1, ?2, 1700000000000)",
            rusqlite::params![raw, COMPACT_TILE_LEN as i64],
        )
        .expect("insert legacy");
    }
    let store = TileStore::open(&db, true).expect("migrate open");
    assert_eq!(store.count_for_map("overworld"), 1);
    let got = store.get("overworld", -3, 2).expect("migrated tile");
    assert_eq!(got.heights[0], 72);
    assert_eq!(got.rgb[0], 0x228833);

    // .hbin endpoint returns exact 1280-byte height + RGB payload
    let engine = Arc::new(BlueMapEngine::new(dir.clone(), BlueMapConfig::default()));
    engine.tiles().put("overworld", got);
    let handle =
        WebServerHandle::start(Arc::clone(&engine), "127.0.0.1:0".parse().expect("addr"))
            .expect("start");
    let addr = handle.local_addr();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    rt.block_on(async move {
        let (code, bytes) =
            http_get_bytes(&format!("http://{addr}/maps/overworld/tiles/-3/2.hbin")).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(bytes.len(), COMPACT_TILE_LEN);
        assert_eq!(i16::from_le_bytes([bytes[0], bytes[1]]), 72);
        assert_eq!(&bytes[512..515], &[0x22, 0x88, 0x33]);
    });
    handle.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn webserver_auth_401_before_json_and_security_headers() {
    let dir = temp_dir("auth401");
    let mut cfg = BlueMapConfig::default();
    cfg.plugin.marker_write_token = "super-secret-tok".to_owned();
    cfg.plugin.hide_player_uuids = true;
    cfg.plugin.round_player_coords = true;
    cfg.plugin.hide_gamemode = true;
    let engine = Arc::new(BlueMapEngine::new(dir.clone(), cfg));
    engine.upsert_player_join(
        7,
        "12345678-1234-1234-1234-123456789abc".to_owned(),
        "Bob".to_owned(),
        "Overworld".to_owned(),
        Position3D { x: 17.3, y: 65.8, z: -3.2 },
        Rotation3D { pitch: 0.0, yaw: 0.0, roll: 0.0 },
        "creative".to_owned(),
    );
    let pl = engine.players_for_map("overworld");
    assert_eq!(pl.players[0].uuid, "");
    assert_eq!(pl.players[0].gamemode, None);
    assert_eq!(pl.players[0].position.x, 24.0);
    assert_eq!(pl.players[0].position.z, -8.0);

    let handle =
        WebServerHandle::start(Arc::clone(&engine), "127.0.0.1:0".parse().expect("addr"))
            .expect("start");
    let addr = handle.local_addr();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
    rt.block_on(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let host = addr.to_string();
        // Unauthenticated malformed POST to /live/shapes MUST return 401 (not 422/400)
        let mut s = tokio::net::TcpStream::connect(&host).await.expect("conn");
        let body = "{}";
        let req = format!(
            "POST /maps/overworld/live/shapes HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.expect("write");
        let mut resp = String::new();
        s.read_to_string(&mut resp).await.expect("read");
        assert!(resp.starts_with("HTTP/1.1 401"), "expected 401, got: {}", resp.lines().next().unwrap_or(""));
        assert!(resp.to_ascii_lowercase().contains("content-security-policy:"));
        assert!(resp.to_ascii_lowercase().contains("x-content-type-options: nosniff"));

        // GET /api/storage
        let (code, st_body) = http_get(&format!("http://{host}/api/storage")).await;
        assert_eq!(code, StatusCode::OK);
        let j: Value = serde_json::from_str(&st_body).expect("json");
        assert_eq!(j["mojang_assets_downloaded"], false);
        assert_eq!(j["telemetry"], false);
    });
    handle.shutdown();
    let _ = fs::remove_dir_all(&dir);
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

#[test]
fn png_roundtrip_and_animation_strip_crop() {
    use crate::assets::png::{RgbaImage, decode_png, encode_png};

    let mut img = RgbaImage::filled(16, 32, [10, 120, 200, 255]);
    img.set_pixel(0, 0, [255, 0, 128, 200]);
    img.set_pixel(15, 15, [0, 255, 64, 128]);
    img.set_pixel(3, 20, [99, 88, 77, 255]); // frame 1
    let encoded = encode_png(&img);
    let decoded = decode_png(&encoded).expect("decode png");
    assert_eq!(decoded, img);

    let f0 = decoded.first_animation_frame();
    assert_eq!(f0.width, 16);
    assert_eq!(f0.height, 16);
    assert_eq!(f0.get_pixel(0, 0), [255, 0, 128, 200]);
    assert_eq!(f0.get_pixel(15, 15), [0, 255, 64, 128]);
}

#[test]
fn real_client_jar_atlas_models_greedy_and_b3m_routes() {
    let jar_path = Path::new(r"C:\Users\Windows\AppData\Roaming\.minecraft\versions\Fabric 1.21.4\Fabric 1.21.4.jar");
    if !jar_path.is_file() {
        return;
    }
    let dir = temp_dir("atlas3d");
    let mut cfg = BlueMapConfig::default();
    cfg.core.client_jar_path = jar_path.display().to_string();
    cfg.core.scan_for_mod_resources = false;
    cfg.core.enable_3d_meshes = true;

    let engine = Arc::new(BlueMapEngine::new(dir.clone(), cfg.clone()));
    let (tiles, hash, notes) = engine
        .meshes()
        .rebuild_assets(engine.data_dir(), &cfg.core)
        .expect("build atlas from real 1.21.4 jar");
    assert!(tiles > 500, "expected >500 tiles from 1.21.4 jar, got {tiles}");
    assert_eq!(hash.len(), 12);
    let assets = engine.meshes().assets().expect("assets ready");
    eprintln!(
        "ATLAS OK: tiles={tiles}, dim={}x{}, png_kb={:.1}, hash={hash}, notes={notes:?}",
        assets.atlas.width,
        assets.atlas.height,
        assets.atlas.png_bytes.len() as f64 / 1024.0
    );

    // Check critical blockstate & model compilations
    let stone = assets.compiled_block("minecraft:stone", None);
    assert!(stone.is_full_opaque_cube && stone.greedy_tiles.is_some());
    let grass = assets.compiled_block("minecraft:grass_block[snowy=false]", None);
    assert!(grass.is_full_opaque_cube && grass.greedy_tiles.is_some() && grass.quads.len() >= 4);
    let spruce_leaves = assets.compiled_block("minecraft:spruce_leaves", None);
    assert!(spruce_leaves.is_leaf && spruce_leaves.is_full_opaque_cube);
    let snow_layer = assets.compiled_block("minecraft:snow[layers=1]", None);
    assert!(snow_layer.is_snow_layer && !snow_layer.is_full_opaque_cube);
    // Verify Nether defaults to ceiling-clipped (saves ~50% mesh bloat)
    let nether = crate::config::MapConfig::default_for(
        "nether", "world", "minecraft:the_nether", "Nether", 100,
    );
    assert!(!nether.render_ceiling && nether.max_render_y == Some(118));
    let stairs = assets.compiled_block("minecraft:oak_stairs[facing=east,half=bottom,shape=straight]", None);
    assert!(!stairs.quads.is_empty() && !stairs.is_full_opaque_cube);
    let fence = assets.compiled_block("minecraft:oak_fence[north=true,east=false,south=true,west=false]", None);
    assert!(fence.quads.len() >= 6);
    let poppy = assets.compiled_block("minecraft:poppy", None);
    assert!(!poppy.quads.is_empty());
    let leaves = assets.compiled_block("minecraft:oak_leaves", None);
    assert!(leaves.is_full_opaque_cube && leaves.greedy_tiles.is_some());
    let water = assets.compiled_block("minecraft:water[level=0]", None);
    assert_eq!(water.fluid, Some(crate::assets::models::FluidKind::Water));
    let future_block = assets.compiled_block("minecraft:unknown_future_block_26_4", Some([0xAB, 0xCD, 0xEF]));
    assert!(future_block.is_full_opaque_cube && future_block.fallback_rgb == Some([0xAB, 0xCD, 0xEF]));

    // Greedy meshing test: flat 16x16 stone slab must collapse 256 top faces into <= 4 quads!
    let mut vol = crate::mesh::greedy::ChunkVolume::new_air(0, 0, 0, 16);
    let stone_idx = vol.palette.len() as u16;
    vol.palette.push(stone);
    for z in 0..16 {
        for x in 0..16 {
            vol.set_block(x, 0, z, stone_idx);
        }
    }
    let (mesh, stats) = crate::mesh::greedy::mesh_chunk_volume(&vol, &assets.atlas, -64, None);
    let top_quads = mesh.opaque.as_chunks::<4>().0.iter().filter(|q| (q[0].meta & 7) == 0).count();
    assert!(
        top_quads <= 4,
        "expected greedy top 16x16 to collapse to <=4 quads (max span 15), got {top_quads}"
    );
    assert!(stats.greedy_merged_quads > 0);

    // .b3m encode/decode exact roundtrip
    let encoded = mesh.encode();
    let decoded = crate::mesh::b3m::B3mMesh::decode(&encoded).expect("decode b3m");
    assert_eq!(decoded, mesh);

    // Persist into region_meshes, verify FNV-1a dedup skip on second write
    let store = engine.meshes().store().expect("mesh store");
    assert!(store.put_chunk_if_changed("overworld", 0, 0, &mesh, 1_700_000_000_000).expect("put 1"));
    assert!(!store.put_chunk_if_changed("overworld", 0, 0, &mesh, 1_700_000_000_001).expect("dedup"));
    assert_eq!(store.stats().skipped_writes, 1);

    // Serve atlas & .b3m HTTP routes and verify immutable caching + 304 ETag
    let handle =
        WebServerHandle::start(Arc::clone(&engine), "127.0.0.1:0".parse().expect("addr"))
            .expect("start");
    let addr = handle.local_addr();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
    rt.block_on(async move {
        let base = format!("http://{addr}");
        let (code, manifest) = http_get(&format!("{base}/assets/atlas.json")).await;
        assert_eq!(code, StatusCode::OK);
        let mj: Value = serde_json::from_str(&manifest).expect("manifest json");
        let url = mj["url"].as_str().expect("url");
        let (pcode, png) = http_get_bytes(&format!("{base}{url}")).await;
        assert_eq!(pcode, StatusCode::OK);
        assert!(png.starts_with(b"\x89PNG"));

        let (icode, idx_body) = http_get(&format!("{base}/maps/overworld/meshes/index.json")).await;
        assert_eq!(icode, StatusCode::OK);
        let ij: Value = serde_json::from_str(&idx_body).expect("mesh index");
        assert_eq!(ij["count"], 1);

        let (mcode, b3m_bytes) = http_get_bytes(&format!("{base}/maps/overworld/meshes/0/0.b3m")).await;
        assert_eq!(mcode, StatusCode::OK);
        assert!(b3m_bytes.starts_with(b"B3M1"));
    });
    handle.shutdown();

    // Verify hard max_db_mb eviction executes cleanly
    store.set_max_db_mb(1);
    assert_eq!(store.prune(0, 1_700_000_000_000).expect("prune ok"), 0);
    let _ = fs::remove_dir_all(&dir);
}
