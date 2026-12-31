//! Comprehensive test suite for `blockaudit` covering real CoreProtect DB read-only parity,
//! temp-DB batch writes, parameter grammar, lookup/inspect, rollback/restore/undo, purge, and C-ABI.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use abi_support::ffi::uuid_from_bytes;
use dashmap::DashSet;
use soulshale_plugin::abi::{Str, StrBuf, status};
use uuid::Uuid as StdUuid;

use crate::config::{CoreProtectConfig, LanguagePack, PluginConfig};
use crate::consumer::AuditConsumer;
use crate::query::{
    ActionFilter, RadiusSpec, TimeRange, decode_blockdata_blob, encode_blockdata_blob,
    format_time_ago, parse_duration_secs, parse_params, reconstruct_block_state_text,
    split_block_state_text,
};
use crate::rollback::{
    PendingPreview, RollbackManager, RollbackMode, SenderKey, build_mutation_plan,
    compute_target_state, count_distinct_chunks,
};
use crate::schema::{
    ACTION_BLOCK_BREAK, ACTION_BLOCK_INTERACT, ACTION_BLOCK_PLACE, ACTION_CONTAINER_ADD,
    ACTION_CONTAINER_REMOVE, ACTION_ENTITY_KILL, ACTION_ITEM_DROP, ACTION_ITEM_PICKUP,
    ACTION_SESSION_LOGIN, ACTION_SESSION_LOGOUT, ACTION_SIGN_EDIT, ROLLED_BACK_NO, ROLLED_BACK_YES,
};
use crate::service::{
    AuditServiceState, BLOCKAUDIT_SERVICE_V1, clear_global_state, set_global_state,
};
use crate::storage::{
    AuditRecord, AuditRow, AuditStorage, LookupQuery, SpatialFilter, format_audit_row_line,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("blockaudit_{prefix}_{}", StdUuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn test_real_coreprotect_database_readonly() {
    let real_db = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\CoreProtect\database.db");
    if !real_db.is_file() {
        // Gracefully skip if running in an environment without the lab CoreProtect DB.
        return;
    }

    let storage = AuditStorage::open_readonly(real_db).expect("open real CoreProtect DB read-only");
    assert!(storage.is_read_only());

    let stats = storage.stats().expect("read real DB stats");
    assert!(
        stats.block_rows >= 60_605,
        "expected at least 60,605 real co_block rows, found {}",
        stats.block_rows
    );
    assert!(stats.user_rows >= 30, "expected >= 30 co_user rows");
    assert!(stats.world_rows >= 3, "expected >= 3 co_world rows");
    assert!(
        stats.material_rows >= 44,
        "expected >= 44 co_material_map rows"
    );
    assert!(
        stats.blockdata_rows >= 46,
        "expected >= 46 co_blockdata_map rows"
    );
    assert_eq!(stats.schema_version, "2.23.3");

    // Verify cached mappings from real database.
    assert_eq!(storage.lookup_world_id("world"), Some(1));
    assert_eq!(storage.lookup_world_id("world_nether"), Some(2));
    assert_eq!(storage.lookup_world_id("world_the_end"), Some(3));
    assert_eq!(storage.lookup_user_id("FDxMinh"), Some(1));
    assert_eq!(storage.lookup_user_id("fdxminh"), Some(1));
    assert_eq!(storage.lookup_user_id("#water"), Some(2));
    assert_eq!(storage.lookup_material_id("air"), Some(1));
    assert_eq!(storage.lookup_material_id("minecraft:amethyst_cluster"), Some(4));

    // Inspect a real coordinate with blockdata BLOB (`b"1,2"` -> `facing=east,waterlogged=false`).
    let inspected = storage
        .inspect_block("world", 110, -27, 152, 20)
        .expect("inspect real block");
    assert!(!inspected.is_empty(), "expected real block row at 110,-27,152");
    assert_eq!(inspected[0].user, "#amethyst");
    assert_eq!(inspected[0].target, "minecraft:small_amethyst_bud");
    assert_eq!(
        inspected[0].blockdata.as_deref(),
        Some("facing=east,waterlogged=false")
    );

    // Lookup real command & session history for FDxMinh.
    let cmd_res = storage
        .lookup(&LookupQuery {
            users: vec!["FDxMinh".to_owned()],
            action: Some(ActionFilter::Command),
            limit: 50,
            ..LookupQuery::default()
        })
        .expect("lookup real commands");
    assert!(cmd_res.total_count >= 1);
    assert!(cmd_res.rows.iter().any(|r| r.target.starts_with('/')));

    let sess_res = storage
        .lookup(&LookupQuery {
            users: vec!["FDxMinh".to_owned()],
            action: Some(ActionFilter::Session),
            limit: 50,
            ..LookupQuery::default()
        })
        .expect("lookup real sessions");
    assert!(sess_res.total_count >= 1);

    // Count-only lookup across all co_block rows.
    let count_res = storage
        .lookup(&LookupQuery {
            count_only: true,
            ..LookupQuery::default()
        })
        .expect("count real blocks");
    assert_eq!(
        count_res.total_count,
        usize::try_from(stats.block_rows).expect("positive block count")
    );
    assert!(count_res.rows.is_empty());

    // Read-only guard prevents accidental writes.
    assert!(storage.write_batch(&[AuditRecord::Chat {
        time: 1,
        user: "test".to_owned(),
        uuid: None,
        world: "world".to_owned(),
        x: 0,
        y: 0,
        z: 0,
        message: "nope".to_owned(),
    }]).is_err());
}

#[test]
fn test_real_coreprotect_config_and_language_parsing() {
    let cp_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\CoreProtect");
    if !cp_dir.is_dir() {
        return;
    }

    let (cfg, src, warn) = CoreProtectConfig::load_with_fallback(cp_dir, cp_dir);
    assert!(warn.is_none(), "unexpected warning: {warn:?}");
    assert!(src.is_some());
    assert!(!cfg.language.trim().is_empty(), "language must be non-empty");
    assert!(cfg.default_radius > 0);
    assert!(cfg.max_radius >= cfg.default_radius);
    assert!(cfg.block_place);
    assert!(cfg.block_break);
    assert!(cfg.player_sessions);
    assert!(cfg.player_commands);

    let lang = LanguagePack::load(cp_dir, cp_dir);
    assert!(lang.source().is_some());
    assert!(!lang.format_variant("INSPECTOR_TOGGLED", "", 0, &[]).is_empty());
    assert!(!lang.format_variant("INSPECTOR_TOGGLED", "", 1, &[]).is_empty());
    assert_ne!(
        lang.format_variant("INSPECTOR_TOGGLED", "", 0, &[]),
        lang.format_variant("INSPECTOR_TOGGLED", "", 1, &[])
    );
    assert!(lang.format_variant("AMOUNT_BLOCK", "", 1, &["42"]).contains("42"));
}

#[test]
fn test_path_resolution_prefers_sibling_coreprotect() {
    let tmp = TempDirGuard::new("paths");
    let plugins = tmp.path().join("plugins");
    let cp_dir = plugins.join("CoreProtect");
    let ba_dir = plugins.join("blockaudit");
    std::fs::create_dir_all(&cp_dir).expect("mkdir CoreProtect");
    std::fs::create_dir_all(&ba_dir).expect("mkdir blockaudit");

    let cfg = PluginConfig::default();
    let resolved_dir = cfg.resolve_coreprotect_dir(&ba_dir);
    assert_eq!(resolved_dir, cp_dir);
    let resolved_db = cfg.resolve_db_path(&resolved_dir, &ba_dir);
    assert_eq!(resolved_db, cp_dir.join("database.db"));
}

#[test]
fn test_duration_and_param_grammar_parsing() {
    // Compound & comma-separated & fractional durations.
    assert_eq!(parse_duration_secs("1w2d3h4m5s").expect("compound"), 604_800 + 2 * 86_400 + 3 * 3_600 + 4 * 60 + 5);
    assert_eq!(parse_duration_secs("2w,5d,7h,2m,10s").expect("commas"), 2 * 604_800 + 5 * 86_400 + 7 * 3_600 + 2 * 60 + 10);
    assert_eq!(parse_duration_secs("2.5h").expect("decimal"), 9_000);
    assert_eq!(parse_duration_secs("45s").expect("seconds"), 45);
    assert!(parse_duration_secs("0s").is_err());
    assert!(parse_duration_secs("10z").is_err());
    assert!(parse_duration_secs("").is_err());

    let now = 1_800_000_000;
    let parsed = parse_params(
        &[
            "u:Alice,Bob,#tnt",
            "t:2h",
            "r:25",
            "a:+block",
            "i:stone,minecraft:oak_log",
            "e:dirt,Charlie",
            "#preview",
            "#verbose",
            "#count",
        ],
        now,
    )
    .expect("parse full query");

    assert_eq!(parsed.users, vec!["Alice", "Bob", "#tnt"]);
    assert_eq!(
        parsed.time,
        Some(TimeRange {
            min_time: now - 7_200,
            max_time: None,
            duration_secs: 7_200
        })
    );
    assert_eq!(parsed.radius, Some(RadiusSpec::Blocks(25)));
    assert_eq!(parsed.action, Some(ActionFilter::BlockPlace));
    assert_eq!(parsed.includes, vec!["minecraft:stone", "minecraft:oak_log"]);
    assert_eq!(parsed.excludes, vec!["dirt", "Charlie"]);
    assert!(parsed.preview);
    assert!(parsed.verbose);
    assert!(parsed.count_only);
    assert!(!parsed.silent);

    // Time range `t:1h-2h` + `#global` + `#world` + `#silent`.
    let ranged = parse_params(&["t:1h-2h", "r:#global", "a:container", "#silent"], now)
        .expect("parse range");
    assert_eq!(
        ranged.time,
        Some(TimeRange {
            min_time: now - 7_200,
            max_time: Some(now - 3_600),
            duration_secs: 7_200,
        })
    );
    assert_eq!(ranged.radius, Some(RadiusSpec::Global));
    assert_eq!(ranged.action, Some(ActionFilter::Container));
    assert!(ranged.silent);

    let world_r = parse_params(&["r:#world", "a:-block"], now).expect("world scope");
    assert_eq!(world_r.radius, Some(RadiusSpec::CurrentWorld));
    assert_eq!(world_r.action, Some(ActionFilter::BlockBreak));

    // All action variants parse cleanly.
    for tok in [
        "block", "+block", "-block", "click", "container", "+container", "-container", "chat",
        "command", "session", "+session", "-session", "kill", "item", "+item", "-item", "sign",
        "username",
    ] {
        assert!(ActionFilter::parse(tok).is_ok(), "action {tok} should parse");
    }

    // Invalid inputs rejected.
    assert!(parse_params(&["a:nonsense"], now).is_err());
    assert!(parse_params(&["r:-5"], now).is_err());
    assert!(parse_params(&["#unknownflag"], now).is_err());
    assert!(parse_params(&["bareword"], now).is_err());
}

#[test]
fn test_blockstate_and_blob_encoding_roundtrip() {
    let (mat, props) = split_block_state_text("minecraft:oak_stairs[facing=east,half=bottom,waterlogged=false]");
    assert_eq!(mat, "minecraft:oak_stairs");
    assert_eq!(props, vec!["facing=east", "half=bottom", "waterlogged=false"]);
    assert_eq!(
        reconstruct_block_state_text(&mat, &props),
        "minecraft:oak_stairs[facing=east,half=bottom,waterlogged=false]"
    );

    let blob = encode_blockdata_blob(&[1, 2, 15]).expect("non-empty blob");
    assert_eq!(blob, b"1,2,15");
    assert_eq!(decode_blockdata_blob(&blob), vec![1, 2, 15]);
    assert!(encode_blockdata_blob(&[]).is_none());

    assert_eq!(format_time_ago(30), "30s ago");
    assert_eq!(format_time_ago(90), "1.50/m ago");
    assert_eq!(format_time_ago(5_400), "1.50/h ago");
    assert_eq!(format_time_ago(129_600), "1.50/d ago");
}

#[test]
fn test_async_batch_consumer_writes_all_record_types_and_flushes_cleanly() {
    let tmp = TempDirGuard::new("consumer");
    let db_path = tmp.path().join("database.db");
    let storage = Arc::new(AuditStorage::open(&db_path).expect("open temp DB"));
    let consumer = AuditConsumer::start(
        Arc::clone(&storage),
        4096,
        100,
        Duration::from_millis(200),
    )
    .expect("start consumer");

    let t = 1_800_000_100;
    let alice_uuid = StdUuid::new_v4().to_string();

    // Enqueue 120 block placements + mixed container/item/chat/command/session/sign/kill records.
    for i in 0..120i32 {
        assert!(consumer.enqueue(AuditRecord::Block {
            time: t + i64::from(i),
            user: "Alice".to_owned(),
            uuid: Some(alice_uuid.clone()),
            world: "world".to_owned(),
            x: i,
            y: 64,
            z: 0,
            state_text: "minecraft:oak_log[axis=y]".to_owned(),
            data: 0,
            meta: None,
            action: ACTION_BLOCK_PLACE,
        }));
    }
    assert!(consumer.enqueue(AuditRecord::Block {
        time: t + 130,
        user: "Alice".to_owned(),
        uuid: Some(alice_uuid.clone()),
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        state_text: "minecraft:chest[facing=north]".to_owned(),
        data: 0,
        meta: None,
        action: ACTION_BLOCK_INTERACT,
    }));
    assert!(consumer.enqueue(AuditRecord::Block {
        time: t + 131,
        user: "Alice".to_owned(),
        uuid: Some(alice_uuid.clone()),
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        state_text: "minecraft:zombie".to_owned(),
        data: 0,
        meta: None,
        action: ACTION_ENTITY_KILL,
    }));
    assert!(consumer.enqueue(AuditRecord::Container {
        time: t + 132,
        user: "Alice".to_owned(),
        uuid: Some(alice_uuid.clone()),
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        material: "minecraft:diamond".to_owned(),
        amount: 16,
        metadata: None,
        action: ACTION_CONTAINER_REMOVE,
    }));
    assert!(consumer.enqueue(AuditRecord::Container {
        time: t + 133,
        user: "#hopper".to_owned(),
        uuid: None,
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        material: "minecraft:iron_ingot".to_owned(),
        amount: 4,
        metadata: None,
        action: ACTION_CONTAINER_ADD,
    }));
    assert!(consumer.enqueue(AuditRecord::Item {
        time: t + 134,
        user: "Alice".to_owned(),
        uuid: Some(alice_uuid.clone()),
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        material: "minecraft:emerald".to_owned(),
        amount: 3,
        data: None,
        action: ACTION_ITEM_DROP,
    }));
    assert!(consumer.enqueue(AuditRecord::Item {
        time: t + 135,
        user: "Bob".to_owned(),
        uuid: None,
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        material: "minecraft:emerald".to_owned(),
        amount: 3,
        data: None,
        action: ACTION_ITEM_PICKUP,
    }));
    assert!(consumer.enqueue(AuditRecord::Chat {
        time: t + 136,
        user: "Alice".to_owned(),
        uuid: Some(alice_uuid.clone()),
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        message: "hello soulshale!".to_owned(),
    }));
    assert!(consumer.enqueue(AuditRecord::Command {
        time: t + 137,
        user: "Alice".to_owned(),
        uuid: Some(alice_uuid.clone()),
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        message: "/co status".to_owned(),
    }));
    assert!(consumer.enqueue(AuditRecord::Session {
        time: t + 138,
        user: "Alice".to_owned(),
        uuid: Some(alice_uuid.clone()),
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        action: ACTION_SESSION_LOGIN,
    }));
    assert!(consumer.enqueue(AuditRecord::Session {
        time: t + 139,
        user: "Alice".to_owned(),
        uuid: Some(alice_uuid.clone()),
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        action: ACTION_SESSION_LOGOUT,
    }));
    assert!(consumer.enqueue(AuditRecord::Sign {
        time: t + 140,
        user: "Alice".to_owned(),
        uuid: Some(alice_uuid.clone()),
        world: "world".to_owned(),
        x: 5,
        y: 64,
        z: 0,
        action: ACTION_SIGN_EDIT,
        face: 0,
        lines: [
            "Welcome".to_owned(),
            "Shop".to_owned(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ],
    }));

    consumer
        .flush_sync(Duration::from_secs(5))
        .expect("flush consumer");

    // Pause / resume test.
    assert!(!consumer.set_paused(true));
    assert!(consumer.is_paused());
    assert!(consumer.set_paused(false));
    assert!(!consumer.is_paused());

    let metrics = consumer.metrics();
    assert_eq!(metrics.written, 131);
    assert_eq!(metrics.dropped, 0);
    assert_eq!(metrics.queued, 0);

    // Shutdown cleanly and verify persistence by reopening DB.
    consumer.shutdown();
    drop(storage);

    let reopened = AuditStorage::open(&db_path).expect("reopen DB");
    let stats = reopened.stats().expect("stats");
    assert_eq!(stats.block_rows, 122);
    assert_eq!(stats.container_rows, 2);
    assert_eq!(stats.item_rows, 2);
    assert_eq!(stats.chat_rows, 1);
    assert_eq!(stats.command_rows, 1);
    assert_eq!(stats.session_rows, 2);
    assert_eq!(stats.sign_rows, 1);

    // Inspector query at (5, 64, 0) merges block + container + sign sorted newest first.
    let inspect = reopened
        .inspect_block("world", 5, 64, 0, 20)
        .expect("inspect");
    assert_eq!(inspect.len(), 6);
    assert_eq!(inspect[0].category, "sign");
    assert_eq!(inspect[0].target, "Welcome | Shop");
    assert!(inspect.iter().any(|r| r.category == "container" && r.target == "minecraft:diamond"));
    assert!(inspect.iter().any(|r| r.category == "block" && r.action == ACTION_ENTITY_KILL && r.target == "minecraft:zombie"));
}

#[test]
fn test_lookup_filtering_rollback_restore_preview_undo_and_purge() {
    let tmp = TempDirGuard::new("rollback");
    let db_path = tmp.path().join("database.db");
    let storage = AuditStorage::open(&db_path).expect("open DB");

    let base = 1_800_000_000;
    let records = vec![
        // Old record in world_nether (should be purged later).
        AuditRecord::Block {
            time: base - 100_000,
            user: "Griefer".to_owned(),
            uuid: None,
            world: "world_nether".to_owned(),
            x: 10,
            y: 70,
            z: 10,
            state_text: "minecraft:netherrack".to_owned(),
            data: 0,
            meta: None,
            action: ACTION_BLOCK_BREAK,
        },
        // Griefer breaks stone at (10, 64, 10)
        AuditRecord::Block {
            time: base - 300,
            user: "Griefer".to_owned(),
            uuid: None,
            world: "world".to_owned(),
            x: 10,
            y: 64,
            z: 10,
            state_text: "minecraft:stone".to_owned(),
            data: 0,
            meta: None,
            action: ACTION_BLOCK_BREAK,
        },
        // Griefer places tnt at (10, 64, 10)
        AuditRecord::Block {
            time: base - 250,
            user: "Griefer".to_owned(),
            uuid: None,
            world: "world".to_owned(),
            x: 10,
            y: 64,
            z: 10,
            state_text: "minecraft:tnt".to_owned(),
            data: 0,
            meta: None,
            action: ACTION_BLOCK_PLACE,
        },
        // Griefer places oak_stairs with properties at (12, 64, 10)
        AuditRecord::Block {
            time: base - 200,
            user: "Griefer".to_owned(),
            uuid: None,
            world: "world".to_owned(),
            x: 12,
            y: 64,
            z: 10,
            state_text: "minecraft:oak_stairs[facing=west,half=top]".to_owned(),
            data: 0,
            meta: None,
            action: ACTION_BLOCK_PLACE,
        },
        // Builder places diamond_block far away at (500, 64, 500)
        AuditRecord::Block {
            time: base - 100,
            user: "Builder".to_owned(),
            uuid: None,
            world: "world".to_owned(),
            x: 500,
            y: 64,
            z: 500,
            state_text: "minecraft:diamond_block".to_owned(),
            data: 0,
            meta: None,
            action: ACTION_BLOCK_PLACE,
        },
    ];
    storage.write_batch(&records).expect("write test records");

    // 1. Spatial + user + exclude lookup.
    let (exc_users, exc_mats) = storage.classify_excludes(&["tnt".to_owned(), "Builder".to_owned()]);
    assert_eq!(exc_users, vec!["Builder"]);
    assert_eq!(exc_mats, vec!["minecraft:tnt"]);

    let lookup = storage
        .lookup(&LookupQuery {
            users: vec!["Griefer".to_owned()],
            excluded_materials: exc_mats,
            spatial: Some(SpatialFilter {
                world: Some("world".to_owned()),
                center_radius: Some((10, 64, 10, 5)),
            }),
            time: Some(TimeRange {
                min_time: base - 1_000,
                max_time: None,
                duration_secs: 1_000,
            }),
            action: Some(ActionFilter::Block),
            limit: 50,
            count_only: false,
            ..LookupQuery::default()
        })
        .expect("lookup");
    assert_eq!(lookup.total_count, 2);

    // 2. Rollback query returns newest-first (oak_stairs place -> tnt place -> stone break).
    let rb_query = LookupQuery {
        users: vec!["Griefer".to_owned()],
        spatial: Some(SpatialFilter {
            world: Some("world".to_owned()),
            center_radius: Some((10, 64, 10, 5)),
        }),
        time: Some(TimeRange {
            min_time: base - 1_000,
            max_time: None,
            duration_secs: 1_000,
        }),
        limit: 1000,
        ..LookupQuery::default()
    };

    let rb_entries = storage
        .query_rollback_blocks(&rb_query, false)
        .expect("query rollback");
    assert_eq!(rb_entries.len(), 3);
    // Rollback order: newest first!
    assert_eq!(rb_entries[0].material, "minecraft:oak_stairs");
    assert_eq!(rb_entries[1].material, "minecraft:tnt");
    assert_eq!(rb_entries[2].material, "minecraft:stone");

    // Verify target state computation for rollback:
    // placing oak_stairs -> air; placing tnt -> air; breaking stone -> stone!
    assert_eq!(
        compute_target_state(&rb_entries[0], RollbackMode::Rollback),
        "minecraft:air"
    );
    assert_eq!(
        compute_target_state(&rb_entries[1], RollbackMode::Rollback),
        "minecraft:air"
    );
    assert_eq!(
        compute_target_state(&rb_entries[2], RollbackMode::Rollback),
        "minecraft:stone"
    );

    let plan = build_mutation_plan(&rb_entries, RollbackMode::Rollback);
    assert_eq!(plan.len(), 3);
    assert_eq!(count_distinct_chunks(&plan), 1);

    // Preview stage -> cancel -> re-stage -> apply -> undo.
    let mgr = RollbackManager::new();
    let sender = SenderKey::Console;
    mgr.set_preview(
        sender,
        PendingPreview {
            mode: RollbackMode::Rollback,
            label: "Griefer".to_owned(),
            query: rb_query.clone(),
            plan,
            verbose: true,
            silent: false,
        },
    );
    assert!(mgr.take_preview(sender).is_some());
    assert!(mgr.take_preview(sender).is_none());

    // Apply rollback in DB: marks all 3 rows `rolled_back = 1`.
    let rolled = mgr
        .apply_db_only(
            &storage,
            sender,
            RollbackMode::Rollback,
            "Griefer".to_owned(),
            rb_entries,
        )
        .expect("apply rollback");
    assert_eq!(rolled, 3);

    // Rollback query now yields 0 (already rolled back); Restore query yields 3 oldest-first!
    assert!(
        storage
            .query_rollback_blocks(&rb_query, false)
            .expect("post-rb query")
            .is_empty()
    );
    let rs_entries = storage
        .query_rollback_blocks(&rb_query, true)
        .expect("restore query");
    assert_eq!(rs_entries.len(), 3);
    assert_eq!(rs_entries[0].material, "minecraft:stone");
    assert_eq!(rs_entries[0].rolled_back, ROLLED_BACK_YES);
    assert_eq!(
        compute_target_state(&rs_entries[0], RollbackMode::Restore),
        "minecraft:air"
    );
    assert_eq!(
        compute_target_state(&rs_entries[2], RollbackMode::Restore),
        "minecraft:oak_stairs[facing=west,half=top]"
    );

    // Undo (restores `rolled_back = 0`).
    let completed = mgr.take_last_completed(sender).expect("undo entry");
    let mut undo_entries = std::sync::Arc::try_unwrap(completed.entries)
        .unwrap_or_else(|arc| (*arc).clone());
    undo_entries.reverse();
    let restored = mgr
        .apply_db_only(
            &storage,
            sender,
            completed.mode.inverse(),
            completed.label,
            undo_entries,
        )
        .expect("apply undo restore");
    assert_eq!(restored, 3);
    let back_to_active = storage
        .query_rollback_blocks(&rb_query, false)
        .expect("back to active");
    assert_eq!(back_to_active.len(), 3);
    assert_eq!(back_to_active[0].rolled_back, ROLLED_BACK_NO);

    // Formatted row line contains strikethrough when rolled back.
    let line_active = format_audit_row_line(
        &AuditRow {
            category: "block".to_owned(),
            time: base - 60,
            user: "Griefer".to_owned(),
            world: "world".to_owned(),
            x: 10,
            y: 64,
            z: 10,
            target: "minecraft:tnt".to_owned(),
            blockdata: None,
            action: ACTION_BLOCK_PLACE,
            action_verb: "placed".to_owned(),
            amount: 1,
            rolled_back: false,
        },
        base,
        true,
    );
    assert!(line_active.contains("#tnt"));
    assert!(!line_active.contains("&m"));

    // Purge older than `base - 50_000` deletes only the old world_nether record.
    let purge_stats = storage
        .purge_older_than(base - 50_000, None)
        .expect("purge old data");
    assert_eq!(purge_stats.block_deleted, 1);
    assert_eq!(purge_stats.total_deleted, 1);
    assert_eq!(storage.stats().expect("post-purge stats").block_rows, 4);
}

#[test]
fn test_username_change_tracking() {
    let tmp = TempDirGuard::new("username");
    let storage = AuditStorage::open(&tmp.path().join("database.db")).expect("open DB");
    let pid = StdUuid::new_v4().to_string();

    storage
        .write_batch(&[
            AuditRecord::Session {
                time: 1000,
                user: "OldName".to_owned(),
                uuid: Some(pid.clone()),
                world: "world".to_owned(),
                x: 0,
                y: 64,
                z: 0,
                action: ACTION_SESSION_LOGIN,
            },
            AuditRecord::Session {
                time: 2000,
                user: "NewName".to_owned(),
                uuid: Some(pid),
                world: "world".to_owned(),
                x: 0,
                y: 64,
                z: 0,
                action: ACTION_SESSION_LOGIN,
            },
        ])
        .expect("write rename sessions");

    assert_eq!(storage.lookup_user_id("NewName"), Some(1));
    assert_eq!(storage.user_name(1), "NewName");

    let hist = storage
        .lookup(&LookupQuery {
            action: Some(ActionFilter::Username),
            limit: 10,
            ..LookupQuery::default()
        })
        .expect("username log");
    assert_eq!(hist.total_count, 2);
}

#[test]
fn test_c_abi_blockaudit_v1_service_roundtrip() {
    let tmp = TempDirGuard::new("ffi");
    let storage = Arc::new(AuditStorage::open(&tmp.path().join("database.db")).expect("open DB"));
    let consumer = Arc::new(
        AuditConsumer::start(Arc::clone(&storage), 1024, 100, Duration::from_millis(500))
            .expect("start consumer"),
    );
    let inspectors = Arc::new(DashSet::new());
    let player_std = StdUuid::new_v4();
    inspectors.insert(player_std);

    set_global_state(Arc::new(AuditServiceState {
        storage: Arc::clone(&storage),
        consumer: Arc::clone(&consumer),
        inspectors: Arc::clone(&inspectors),
    }));

    // 1. Log block via C-ABI.
    let st = (BLOCKAUDIT_SERVICE_V1.log_block)(
        Str::new("world"),
        42,
        65,
        -12,
        Str::new("#api_plugin"),
        Str::new("minecraft:oak_log"),
        Str::new("axis=x"),
        ACTION_BLOCK_PLACE,
    );
    assert_eq!(st, status::OK);

    // 2. Flush consumer via C-ABI.
    assert_eq!((BLOCKAUDIT_SERVICE_V1.flush_consumer)(), status::OK);

    // 3. Query queue_size == 0 and is_inspecting == 1.
    let mut q_size = 999u64;
    assert_eq!((BLOCKAUDIT_SERVICE_V1.queue_size)(&raw mut q_size), status::OK);
    assert_eq!(q_size, 0);

    let mut inspecting = 0u8;
    let raw_uuid = uuid_from_bytes(*player_std.as_bytes());
    assert_eq!(
        (BLOCKAUDIT_SERVICE_V1.is_inspecting)(raw_uuid, &raw mut inspecting),
        status::OK
    );
    assert_eq!(inspecting, 1);

    // 4. Lookup JSON: first with tiny buffer -> BUFFER_TOO_SMALL, then exact buffer -> OK.
    let mut tiny = [0u8; 4];
    let mut buf = StrBuf {
        ptr: tiny.as_mut_ptr(),
        cap: tiny.len(),
        len: 0,
    };
    assert_eq!(
        (BLOCKAUDIT_SERVICE_V1.lookup_block_json)(
            Str::new("world"),
            42,
            65,
            -12,
            10,
            &raw mut buf
        ),
        status::BUFFER_TOO_SMALL
    );
    let needed = buf.len;
    assert!(needed > 10);

    let mut exact = vec![0u8; needed];
    let mut full_buf = StrBuf {
        ptr: exact.as_mut_ptr(),
        cap: exact.len(),
        len: 0,
    };
    assert_eq!(
        (BLOCKAUDIT_SERVICE_V1.lookup_block_json)(
            Str::new("world"),
            42,
            65,
            -12,
            10,
            &raw mut full_buf
        ),
        status::OK
    );
    let json_str = std::str::from_utf8(&exact[..full_buf.len]).expect("valid utf8 json");
    let rows: Vec<AuditRow> = serde_json::from_str(json_str).expect("parse AuditRow json");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].user, "#api_plugin");
    assert_eq!(rows[0].target, "minecraft:oak_log");
    assert_eq!(rows[0].blockdata.as_deref(), Some("axis=x"));

    // 5. Null pointer safety checks.
    assert_eq!(
        (BLOCKAUDIT_SERVICE_V1.queue_size)(std::ptr::null_mut()),
        status::INVALID_ARGUMENT
    );
    assert_eq!(
        (BLOCKAUDIT_SERVICE_V1.is_inspecting)(raw_uuid, std::ptr::null_mut()),
        status::INVALID_ARGUMENT
    );
    assert_eq!(
        (BLOCKAUDIT_SERVICE_V1.lookup_block_json)(
            Str::new("world"),
            0,
            0,
            0,
            10,
            std::ptr::null_mut()
        ),
        status::INVALID_ARGUMENT
    );

    clear_global_state();
    consumer.shutdown();
}
