//! Comprehensive unit test suite for `claimcore`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::c_void;
use std::mem::{offset_of, size_of};

use abi_support::service::ServiceHeader;
use soulshale_plugin::abi::{Str, StrBuf, Uuid, status};
use soulshale_plugin::services::{Action, Protection};

use crate::bluemap;
use crate::config::{BlockSystem, ClaimCoreConfig, validate_webhook_url};
use crate::economy;
use crate::flags::{self, FlagSource};
use crate::geometry::ClaimBounds;
use crate::geometry::corridor::merge_with_corridor;
use crate::geometry::polygon::{OrthogonalPolygon, Point2D, Rect2D};
use crate::geometry::region::CellRegion;
use crate::geometry::scroll::{FaceDir, pick_box_face};
use crate::migrate;
use crate::model::index::ClaimWorldIndex;
use crate::model::{Claim, ClaimType, PlayerClaimAccount, TrustLevel};
use crate::protection::alerts::BoundaryViolationAlerts;
use crate::protection::combat_border::compute_pushback_target;
use crate::protection::evaluate_access;
use crate::service::{CLAIMCORE_SERVICE_V1, CLAIMCORE_VERSION, ClaimCoreServiceV1, clear_index_getter, install_index_getter};
use crate::state::ClaimCoreState;
use crate::storage::ClaimStorage;
use crate::visuals::BorderTracker;
use crate::visuals::fake_block::sample_border_points;

fn make_claim(id: i64, world: &str, owner: &str, bounds: ClaimBounds, ctype: ClaimType) -> Claim {
    Claim {
        id,
        world: world.to_owned(),
        parent_id: None,
        group_id: None,
        claim_type: ctype,
        owner_uuid: Some(owner.to_owned()),
        owner_name: "Owner".to_owned(),
        name: Some(format!("Claim{id}")),
        bounds,
        inherit_parent: true,
        allow_all_neighbors: false,
        trusts: BTreeMap::new(),
        denied: BTreeSet::new(),
        pvp_trusted: BTreeSet::new(),
        pve_trusted: BTreeSet::new(),
        flags: BTreeMap::new(),
        spawn: None,
        real_estate: Default::default(),
        bluemap_color: None,
        expires_at: None,
        created_at: 0,
        updated_at: 0,
    }
}

#[test]
fn config_roundtrip_and_webhook_ssrf_guard() {
    let dir = std::env::temp_dir().join(format!("claimcore_cfg_{}", uuid::Uuid::new_v4().simple()));
    let cfg = ClaimCoreConfig::default();
    cfg.save_atomic(&dir).expect("save config");
    let loaded = ClaimCoreConfig::load_or_create(&dir).expect("reload config");
    assert_eq!(loaded.general.block_system, BlockSystem::Area);
    assert!(loaded.claims.allow_3d_subdivisions);
    assert!(!loaded.modules.rent_and_sell);
    assert!(loaded.flags.custom_presets.len() >= 6);

    // Webhook SSRF checks
    assert!(validate_webhook_url("http://discord.com/api/webhooks/1/a").is_err());
    assert!(validate_webhook_url("https://127.0.0.1/hook").is_err());
    assert!(validate_webhook_url("https://localhost/hook").is_err());
    assert!(validate_webhook_url("https://192.168.1.10/hook").is_err());
    assert!(validate_webhook_url("https://10.0.0.5/hook").is_err());
    assert!(validate_webhook_url("https://172.20.0.1/hook").is_err());
    assert!(validate_webhook_url("https://discord.com/api/webhooks/123/abc").is_ok());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn geometry_rect_polygon_region_corridor_and_scroll() {
    // Inclusive rect 0..=9 => 10x10 area 100
    let r = Rect2D::new(0, 0, 9, 9);
    assert_eq!(r.width(), 10);
    assert_eq!(r.area(), 100);
    assert!(r.contains(0, 0) && r.contains(9, 9) && !r.contains(10, 0));

    // L-shaped orthogonal polygon (10x10 minus top-right 5x5 = 75 blocks)
    let l_pts = vec![
        Point2D::new(0, 0),
        Point2D::new(5, 0),
        Point2D::new(5, 5),
        Point2D::new(10, 5),
        Point2D::new(10, 10),
        Point2D::new(0, 10),
    ];
    let poly = OrthogonalPolygon::new(l_pts, 64).expect("valid L polygon");
    assert_eq!(poly.area(), 75);
    assert!(poly.contains_block(2, 2));
    assert!(poly.contains_block(7, 7));
    assert!(!poly.contains_block(7, 2)); // cutout corner

    // Reject diagonal edge
    assert!(
        OrthogonalPolygon::new(
            vec![
                Point2D::new(0, 0),
                Point2D::new(5, 2),
                Point2D::new(5, 5),
                Point2D::new(0, 5),
            ],
            64,
        )
        .is_err()
    );

    // CellRegion boolean algebra
    let ra = CellRegion::from_rect(&Rect2D::new(0, 0, 4, 4));
    let rb = CellRegion::from_rect(&Rect2D::new(3, 0, 7, 4));
    assert_eq!(ra.intersect(&rb).area(), 10); // 2 x 5
    assert_eq!(ra.union(&rb).area(), 40); // 8 x 5
    assert_eq!(ra.subtract(&rb).area(), 15); // 3 x 5

    // Merge corridor connects two disjoint claims
    let c1 = CellRegion::from_rect(&Rect2D::new(0, 0, 5, 5));
    let c2 = CellRegion::from_rect(&Rect2D::new(10, 0, 15, 5));
    let merged = merge_with_corridor(&c1, &c2, 2, 64).expect("corridor merge");
    assert!(merged.total_area > c1.area() + c2.area());
    assert!(merged.merged_polygon.contains_block(2, 2));
    assert!(merged.merged_polygon.contains_block(12, 2));
    assert!(merged.merged_polygon.contains_block(7, 2));

    // ScrollResize ray-slab face selection
    let hit = pick_box_face([-5.0, 5.0, 5.0], [1.0, 0.0, 0.0], [0, 0, 0], [10, 10, 10], 50.0);
    assert_eq!(hit.map(|(f, _)| f), Some(FaceDir::West));
    let hit_top = pick_box_face([5.0, 20.0, 5.0], [0.0, -1.0, 0.0], [0, 0, 0], [10, 10, 10], 50.0);
    assert_eq!(hit_top.map(|(f, _)| f), Some(FaceDir::Up));
}

#[test]
fn spatial_index_subclaim_precedence_and_six_tier_flags() {
    let parent = make_claim(1, "world", "owner-1", ClaimBounds::rect_2d(0, 0, 31, 31), ClaimType::Basic);
    let mut parent_mod = parent.clone();
    parent_mod.group_id = Some("g1".to_owned());
    parent_mod.flags.insert("pvp".to_owned(), "allow".to_owned());

    let mut sub = make_claim(
        2,
        "world",
        "owner-1",
        ClaimBounds::rect_3d(5, 60, 5, 15, 70, 15),
        ClaimType::Subdivision,
    );
    sub.parent_id = Some(1);
    sub.flags.insert("pvp".to_owned(), "deny".to_owned());

    let mut groups = HashMap::new();
    let mut gmap = HashMap::new();
    gmap.insert("fire-spread".to_owned(), "allow".to_owned());
    groups.insert("g1".to_owned(), gmap);

    let mut worlds = HashMap::new();
    let mut wmap = HashMap::new();
    wmap.insert("no-hunger".to_owned(), "allow".to_owned());
    worlds.insert("world".to_owned(), wmap);

    let mut types = HashMap::new();
    let mut tmap = HashMap::new();
    tmap.insert("leaf-decay".to_owned(), "deny".to_owned());
    types.insert("basic".to_owned(), tmap);

    let mut server = HashMap::new();
    server.insert("fall-damage".to_owned(), "deny".to_owned());

    let idx = ClaimWorldIndex::build(vec![parent_mod, sub], groups, worlds, types, server, 1);

    // Subclaim wins inside Y=60..70
    assert_eq!(idx.claim_at("world", 8, 65, 8).map(|c| c.id), Some(2));
    // Parent wins outside subclaim Y range!
    assert_eq!(idx.claim_at("world", 8, 90, 8).map(|c| c.id), Some(1));

    let sub_ref = idx.claims.get(&2).expect("sub");
    let par_ref = idx.claims.get(&1).expect("parent");
    assert_eq!(flags::resolve_flag(&idx, Some(sub_ref), "world", "pvp").value, "deny");
    assert_eq!(flags::resolve_flag(&idx, Some(sub_ref), "world", "pvp").source, FlagSource::Subclaim);
    assert_eq!(flags::resolve_flag(&idx, Some(par_ref), "world", "pvp").source, FlagSource::Claim);
    assert_eq!(flags::resolve_flag(&idx, Some(par_ref), "world", "fire-spread").source, FlagSource::ClaimGroup);
    assert_eq!(flags::resolve_flag(&idx, Some(par_ref), "world", "leaf-decay").source, FlagSource::TypeDefault);
    assert_eq!(flags::resolve_flag(&idx, Some(par_ref), "world", "no-hunger").source, FlagSource::World);
    assert_eq!(flags::resolve_flag(&idx, Some(par_ref), "world", "fall-damage").source, FlagSource::Server);
}

#[test]
fn protection_matrix_trust_deny_pet_and_non_player_explosion() {
    let mut c = make_claim(1, "world", "owner-a", ClaimBounds::rect_2d(0, 0, 20, 20), ClaimType::Basic);
    c.trusts.insert("friend-build".to_owned(), TrustLevel::Builder);
    c.trusts.insert("friend-chest".to_owned(), TrustLevel::Container);
    c.trusts.insert("friend-access".to_owned(), TrustLevel::Accessor);
    c.denied.insert("banned-guy".to_owned());
    let idx = ClaimWorldIndex::build(vec![c.clone()], HashMap::new(), HashMap::new(), HashMap::new(), HashMap::new(), 1);

    assert_eq!(evaluate_access(&idx, Some(&c), "world", Some("owner-a"), false, Action::Break, None, None), Protection::Allow);
    assert_eq!(evaluate_access(&idx, Some(&c), "world", Some("friend-build"), false, Action::Place, None, None), Protection::Allow);
    assert_eq!(evaluate_access(&idx, Some(&c), "world", Some("friend-chest"), false, Action::Break, None, None), Protection::Deny);
    assert_eq!(evaluate_access(&idx, Some(&c), "world", Some("friend-chest"), false, Action::Interact, None, Some("minecraft:chest")), Protection::Allow);
    assert_eq!(evaluate_access(&idx, Some(&c), "world", Some("friend-access"), false, Action::Interact, None, Some("minecraft:oak_door")), Protection::Allow);
    assert_eq!(evaluate_access(&idx, Some(&c), "world", Some("friend-access"), false, Action::Interact, None, Some("minecraft:chest")), Protection::Deny);
    assert_eq!(evaluate_access(&idx, Some(&c), "world", Some("banned-guy"), false, Action::Enter, None, None), Protection::Deny);
    // Pet owner interacts with own pet inside another player's claim
    assert_eq!(evaluate_access(&idx, Some(&c), "world", Some("visitor"), false, Action::Interact, Some("visitor"), None), Protection::Allow);
    assert_eq!(evaluate_access(&idx, Some(&c), "world", Some("stranger"), false, Action::Damage(Uuid::NIL), Some("visitor"), None), Protection::Deny);
    // Non-player explosion blocked by default
    assert_eq!(evaluate_access(&idx, Some(&c), "world", None, false, Action::Break, None, None), Protection::Deny);
}

#[test]
fn sqlite_roundtrip_atomic_transfer_blocks_and_auto_trust() {
    let storage = ClaimStorage::open_in_memory().expect("mem db");
    let mut a = PlayerClaimAccount::new("aaa".into(), "Alice".into(), 500, 1000, "vi");
    a.bonus_blocks = 100;
    storage.save_player(&a).expect("save alice");
    let b = PlayerClaimAccount::new("bbb".into(), "Bob".into(), 200, 1000, "vi");
    storage.save_player(&b).expect("save bob");

    // Atomic transfer succeeds when enough remaining blocks
    let (rem_a, tot_b) = storage
        .transfer_blocks_atomic("aaa", "bbb", 150, 100, 200)
        .expect("transfer 150");
    assert_eq!(rem_a, 450);
    assert_eq!(tot_b, 350);

    // Reject overdraft
    assert!(storage.transfer_blocks_atomic("aaa", "bbb", 10_000, 0, 200).is_err());

    // Claim create + Auto-Trust propagation
    let st = ClaimCoreState::init_in_memory().expect("state");
    let u = Uuid::from_u128(0x1111);
    let mut acc = st.ensure_account(u, "Alice");
    acc.auto_trust_defaults.insert("buddy-uuid".to_owned(), TrustLevel::Builder);
    st.update_account(u, acc).expect("update acc");
    let created = st
        .create_claim(Some((u, "Alice")), "world", None, ClaimType::Basic, ClaimBounds::rect_2d(0, 0, 9, 9), Some("Base".into()), false)
        .expect("create claim");
    assert_eq!(created.trusts.get("buddy-uuid"), Some(&TrustLevel::Builder));
    assert_eq!(st.storage.query_logs_by_claim(created.id, 10).expect("logs").len(), 1);
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[test]
fn alerts_dedup_border_tracker_combat_pushback_and_shop_math() {
    let alerts = BoundaryViolationAlerts::new();
    assert!(alerts.should_alert("world", "piston", 1, 10, 64, 10, 1000, 2000, 8, 5));
    // Within window & radius 8 of same claim => suppressed
    assert!(!alerts.should_alert("world", "piston", 1, 15, 64, 12, 1500, 2000, 8, 5));
    // After window expired => fires again
    assert!(alerts.should_alert("world", "piston", 1, 15, 64, 12, 4000, 2000, 8, 5));

    let tracker = BorderTracker::new();
    let p = Uuid::from_u128(42);
    assert_eq!(tracker.check_transition(p, 0, 64, 0, None), None);
    assert_eq!(tracker.check_transition(p, 0, 64, 0, Some(1)), None); // same block fast path
    assert_eq!(tracker.check_transition(p, 1, 64, 0, Some(1)), Some((None, Some(1))));
    assert_eq!(tracker.check_transition(p, 2, 64, 0, Some(1)), None);

    let (px, _pz) = compute_pushback_target(10.0, 0.0, 11.0, 0.0, 1.0);
    assert!(px < 10.0);

    assert_eq!(economy::buy_cost(100, 10.0).expect("cost"), 1000.0);
    assert_eq!(economy::sell_refund(100, 10.0, 0.75).expect("refund"), 750.0);
    assert!(sample_border_points(&ClaimBounds::rect_2d(0, 0, 10, 10), 64).len() >= 4);
}

#[test]
fn bluemap_xss_escaping_and_command_filter() {
    let cfg = ClaimCoreConfig::default();
    let mut c = make_claim(7, "world", "owner-x", ClaimBounds::rect_3d(0, 60, 0, 9, 80, 9), ClaimType::Subdivision);
    c.name = Some("A & B <img src=x onerror=alert(1)>".to_owned());
    let idx = ClaimWorldIndex::build(vec![c.clone()], HashMap::new(), HashMap::new(), HashMap::new(), HashMap::new(), 1);
    let json = bluemap::build_shape_json(&cfg, &idx, &c);
    assert_eq!(json["type"], "extrude");
    assert_eq!(json["minY"], 60.0);
    assert_eq!(json["maxY"], 80.0);
    // Raw UTF-8 stored for BlueMap SPA textContent rendering (no &amp; double-escape),
    // while escape_html remains available for legacy HTML consumers.
    assert_eq!(json["label"].as_str().expect("label"), "A & B <img src=x onerror=alert(1)>");
    assert!(!bluemap::escape_html(json["label"].as_str().expect("label")).contains('<'));
    assert_eq!(json["props"]["owner"], "Owner");
    assert_eq!(json["props"]["yRange"], "60..80");
    assert_eq!(json["props"]["claimId"], "7");
    // Offline bluemap.v1 returns None so caller preserves dirty flag.
    assert_eq!(bluemap::sync_all_to_bluemap(&cfg, &idx), None);

    assert!(!flags::is_command_allowed("/home spawn", "home,tpa", ""));
    assert!(flags::is_command_allowed("/spawn", "home,tpa", ""));
    assert!(!flags::is_command_allowed("/spawn", "", "home,back"));
    assert!(flags::is_command_allowed("/home", "", "home,back"));
}

#[test]
fn storage_pruning_stats_and_backup_rotation() {
    let dir = std::env::temp_dir().join(format!("claimcore_prune_{}", uuid::Uuid::new_v4().simple()));
    let st = ClaimStorage::open(dir.join("claims.db")).expect("open db");
    for i in 0..10 {
        st.log_claim_action(1, "world", i, 64, i, None, "Alice", "create", "test").expect("log");
        st.record_shop_tx("u1", "Alice", "buy", 10, "money", 100.0, 0).expect("shop");
    }
    let (_, _, _, logs_before, shop_before, _) = st.storage_stats();
    assert_eq!(logs_before, 10);
    assert_eq!(shop_before, 10);

    let (ld, sd, _) = st.prune_storage(30, 4, 2, 3, chrono::Utc::now().timestamp_millis()).expect("prune");
    assert_eq!(ld, 6);
    assert_eq!(sd, 7);
    let (_, _, _, logs_after, shop_after, _) = st.storage_stats();
    assert_eq!(logs_after, 4);
    assert_eq!(shop_after, 3);

    let b1 = st.backup_rotated(&dir, 1).expect("b1");
    assert!(b1.is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delta_bluemap_queues_single_claim_and_cascades_children() {
    let st = ClaimCoreState::init_in_memory().expect("mem state");
    let owner = Uuid::from_u128(101);
    let parent = st
        .create_claim(
            Some((owner, "Alice")),
            "world",
            None,
            ClaimType::Basic,
            ClaimBounds::rect_2d(0, 0, 11, 11),
            Some("Parent".into()),
            false,
        )
        .expect("parent");
    assert!(!st.bluemap_dirty.load(std::sync::atomic::Ordering::Acquire));
    assert!(st.bluemap_dirty_claims.contains_key(&parent.id));

    let child = st
        .create_claim(
            Some((owner, "Alice")),
            "world",
            Some(parent.id),
            ClaimType::Subdivision,
            ClaimBounds::rect_3d(2, 60, 2, 7, 80, 7),
            Some("Sub".into()),
            false,
        )
        .expect("child");
    assert!(st.bluemap_dirty_claims.contains_key(&child.id));

    let _ = st.delete_claim(parent.id, None, "Alice").expect("delete");
    assert!(st.bluemap_removed_claims.contains_key(&parent.id));
    assert!(st.bluemap_removed_claims.contains_key(&child.id));
    assert!(!st.bluemap_dirty_claims.contains_key(&parent.id));
    assert!(!st.bluemap_dirty_claims.contains_key(&child.id));
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[test]
fn migration_parsers_cover_gp_classic_gp3d_and_gd() {
    let gp_yaml = r#"
Lesser Boundary Corner: world;10;-64;20
Greater Boundary Corner: world;30;319;40
Owner: 00000000-0000-0000-0000-000000000001
Builders:
  - 00000000-0000-0000-0000-000000000002
"#;
    let c = migrate::parse_gp_yaml(gp_yaml, false).expect("gp classic");
    assert_eq!(c.world, "world");
    assert_eq!(c.bounds.area_2d(), 21 * 21);
    assert_eq!(c.trusts.get("00000000-0000-0000-0000-000000000002"), Some(&TrustLevel::Builder));

    let gp3d_yaml = r#"
Lesser Boundary Corner: world;0;60;0
Greater Boundary Corner: world;10;90;10
Owner: 00000000-0000-0000-0000-000000000001
Min Y: 60
Max Y: 90
Shape Corners:
  - "0;0"
  - "5;0"
  - "5;5"
  - "10;5"
  - "10;10"
  - "0;10"
"#;
    let c3 = migrate::parse_gp_yaml(gp3d_yaml, true).expect("gp3d shaped");
    assert!(c3.bounds.is_3d());
    assert!(c3.bounds.is_shaped());
    assert_eq!(c3.bounds.area_2d(), 75);

    let gd_json = r#"{
        "world-name": "Overworld",
        "lesser-boundary-corner": "0;60;0",
        "greater-boundary-corner": "9;75;9",
        "owner-unique-id": "abc-123",
        "type": "town",
        "cuboid": true
    }"#;
    let cg = migrate::parse_gd_json(gd_json).expect("gd json");
    assert_eq!(cg.claim_type, ClaimType::Town);
    assert!(cg.bounds.is_3d());
}

#[test]
fn claimcore_v1_service_abi_and_ffi_roundtrip() {
    assert_eq!(offset_of!(ClaimCoreServiceV1, header), 0);
    let ptr = (&raw const CLAIMCORE_SERVICE_V1).cast::<c_void>();
    // SAFETY: static valid table.
    let table = unsafe {
        abi_support::service::validate_table_header::<ClaimCoreServiceV1>(
            ptr,
            CLAIMCORE_VERSION,
            CLAIMCORE_VERSION,
        )
    }
    .expect("valid claimcore.v1");
    assert_eq!(table.header.size as usize, size_of::<ClaimCoreServiceV1>());
    assert!(table.header.is_compatible(size_of::<ServiceHeader>(), CLAIMCORE_VERSION));

    let c = make_claim(99, "world", "owner-99", ClaimBounds::rect_2d(0, 0, 10, 10), ClaimType::Basic);
    let idx = std::sync::Arc::new(ClaimWorldIndex::build(vec![c], HashMap::new(), HashMap::new(), HashMap::new(), HashMap::new(), 1));
    install_index_getter(std::sync::Arc::new(move || std::sync::Arc::clone(&idx)));

    let mut id_out = 0i64;
    assert_eq!((table.claim_id_at)(Str::new("world"), 5, 64, 5, &raw mut id_out), status::OK);
    assert_eq!(id_out, 99);
    assert_eq!((table.claim_id_at)(Str::new("world"), 99, 64, 99, &raw mut id_out), status::OK);
    assert_eq!(id_out, 0);

    let mut buf = vec![0u8; 64];
    let mut sb = StrBuf { ptr: buf.as_mut_ptr(), cap: buf.len(), len: 0 };
    assert_eq!((table.claim_name_at)(Str::new("world"), 5, 64, 5, &raw mut sb), status::OK);
    assert_eq!(std::str::from_utf8(&buf[..sb.len]).expect("utf8"), "Claim99");

    clear_index_getter();
}
