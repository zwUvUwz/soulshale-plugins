//! Comprehensive tests for `pointledger` parity, safety, migration, FFI, and placeholders.

use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::time::Duration;

use abi_support::ffi::{uuid_from_bytes, uuid_to_bytes};
use abi_support::service::validate_table_header;
use soulshale_plugin::abi::{StrBuf, Uuid as AbiUuid, status};
use uuid::Uuid;

use crate::commands::ALL_PERMISSIONS;
use crate::config::{CommandsConfig, PointsConfig};
use crate::error::PointLedgerError;
use crate::locale::{LocaleRegistry, convert_rose_gradients, format_shorthand_value, format_with_separator};
use crate::migrate::{export_storage_yml, import_storage_yml, import_storage_yml_str, migrate_sqlite_db};
use crate::placeholders;
use crate::service::{POINTLEDGER_SERVICE_V1, PointLedgerServiceV1, set_global_storage};
use crate::storage::{
    MIGRATION_VERSION, PointsStorage, REQUIRED_INDEXES, REQUIRED_TABLES, StorageOptions,
    is_non_player_account, is_valid_account_name, non_player_account_uuid, open_read_only,
    tx_type, verify_schema,
};

fn temp_path(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pointledger_test_{}_{}_{}",
        std::process::id(),
        name,
        Uuid::new_v4().simple()
    ));
    let _ = fs::create_dir_all(&dir);
    dir
}

#[test]
fn plugin_id_and_all_17_permissions_declared() {
    assert_eq!(crate::PLUGIN_ID, "pointledger");
    assert_eq!(ALL_PERMISSIONS.len(), 17);
    let expected = [
        "playerpoints.me",
        "playerpoints.give",
        "playerpoints.giveall",
        "playerpoints.take",
        "playerpoints.set",
        "playerpoints.reset",
        "playerpoints.look",
        "playerpoints.pay",
        "playerpoints.lead",
        "playerpoints.broadcast",
        "playerpoints.reload",
        "playerpoints.version",
        "playerpoints.export",
        "playerpoints.import",
        "playerpoints.convert",
        "playerpoints.account",
        "playerpoints.help",
    ];
    for perm in expected {
        assert!(
            ALL_PERMISSIONS.iter().any(|(p, _)| *p == perm),
            "missing permission {perm}"
        );
    }
}

#[test]
fn verifies_real_playerpoints_files_and_sqlite_schema_read_only() {
    let pp_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\PlayerPoints");
    if !pp_dir.is_dir() {
        return;
    }

    // Read-only config.yml & commands/points.yml
    let (cfg, src, warn) = PointsConfig::load_with_fallback(pp_dir, pp_dir);
    assert!(src.is_some());
    assert!(warn.is_none(), "config warning: {warn:?}");
    assert_eq!(cfg.leaderboard_per_page, 10);
    assert_eq!(cfg.leaderboard_placeholder_refresh_interval, 15);
    assert!(cfg.log_transactions);
    assert_eq!(cfg.base_command_redirect, "me");

    let cmds = CommandsConfig::load_with_fallback(pp_dir, pp_dir);
    assert!(cmds.enabled);
    assert_eq!(cmds.root_labels(), vec!["points", "p"]);
    assert_eq!(cmds.subcommand_name("giveall", "fallback"), "giveall");

    // Read-only vi_VN.yml with en_US.yml fallback
    let vi = LocaleRegistry::load(pp_dir, pp_dir, "vi_VN");
    assert!(vi.has_primary_file());
    assert!(vi.has_en_fallback());
    assert!(vi.get_raw("command-me-success").contains("Bạn có"));
    // Missing key in real vi_VN.yml must fall back to en_US.yml seamlessly
    assert!(vi.get_raw("command-help-list-description").contains("%desc%"));

    // Read-only real playerpoints.db schema verification
    let db_path = pp_dir.join("playerpoints.db");
    if db_path.is_file() {
        let conn = open_read_only(&db_path).expect("open real db read-only");
        let report = verify_schema(&conn).expect("real schema must match 1:1");
        for t in REQUIRED_TABLES {
            assert!(report.tables.contains(t), "missing table {t}");
        }
        for i in REQUIRED_INDEXES {
            assert!(report.indexes.contains(i), "missing index {i}");
        }
        assert_eq!(report.migration_version, Some(MIGRATION_VERSION));

        // Direct read-only migration dry-run against real DB
        let target = PointsStorage::open_in_memory(StorageOptions::default()).expect("target mem");
        let dry = migrate_sqlite_db(&db_path, &target, true).expect("dry-run migrate real db");
        assert!(dry.dry_run);
        assert_eq!(target.account_count().expect("count"), 0);
    }
}

#[test]
fn four_table_crud_transaction_log_and_username_cache() {
    let storage = PointsStorage::open_in_memory(StorageOptions {
        starting_balance: 50,
        log_transactions: true,
        ..Default::default()
    })
    .expect("open");

    let report = storage.verify_schema().expect("schema");
    assert_eq!(report.migration_version, Some(MIGRATION_VERSION));
    for t in REQUIRED_TABLES {
        assert!(report.tables.contains(t));
    }

    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    storage.record_player_join(alice, "Alice").expect("join alice");
    assert_eq!(storage.get_points(alice).expect("get"), 50);
    assert!(storage.has_account(alice).expect("has"));
    assert!(!storage.has_account(bob).expect("bob absent"));
    assert_eq!(storage.get_points(bob).expect("default bal"), 50);

    // Case-insensitive username cache lookup
    let found = storage.lookup_uuid_by_name("aLiCe").expect("lookup").expect("some");
    assert_eq!(found, (alice, "Alice".to_owned()));

    // Give, take, set, reset
    assert_eq!(
        storage
            .give(alice, Some("Alice"), 150, None, "quest reward")
            .expect("give"),
        200
    );
    assert_eq!(
        storage
            .take(alice, Some("Alice"), 75, None, "shop buy")
            .expect("take"),
        125
    );
    assert_eq!(
        storage
            .set(bob, Some("Bob"), 500, Some(alice), "admin set")
            .expect("set"),
        500
    );
    assert_eq!(
        storage
            .reset(bob, Some("Bob"), Some(alice), "admin reset")
            .expect("reset"),
        0
    );

    // Giveall atomic across both
    let gave = storage
        .give_all(
            &[(alice, Some("Alice".into())), (bob, Some("Bob".into()))],
            25,
            None,
            "event bonus",
        )
        .expect("giveall");
    assert_eq!(gave, vec![(alice, 150), (bob, 25)]);

    let logs = storage.recent_transactions(10).expect("logs");
    assert_eq!(logs.len(), 6);
    assert_eq!(logs[0].transaction_type, tx_type::GIVE_ALL);
    assert_eq!(logs[2].transaction_type, tx_type::RESET);
    assert_eq!(logs[3].transaction_type, tx_type::SET);
    assert_eq!(logs[4].transaction_type, tx_type::TAKE);
    assert_eq!(logs[5].transaction_type, tx_type::GIVE);
}

#[test]
fn atomic_pay_and_overflow_underflow_guards() {
    let storage = PointsStorage::open_in_memory(StorageOptions {
        starting_balance: 0,
        minimum_pay_amount: 10,
        ..Default::default()
    })
    .expect("open");

    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    storage.set(a, Some("Alice"), 100, None, "seed").expect("seed a");
    storage.set(b, Some("Bob"), 50, None, "seed").expect("seed b");

    // Self-pay rejected
    assert!(matches!(
        storage.pay(a, Some("Alice"), a, Some("Alice"), 20),
        Err(PointLedgerError::SelfPay)
    ));
    // Negative / zero rejected
    assert!(matches!(
        storage.pay(a, Some("Alice"), b, Some("Bob"), 0),
        Err(PointLedgerError::InvalidAmount)
    ));
    assert!(matches!(
        storage.give(a, Some("Alice"), -5, None, "bad"),
        Err(PointLedgerError::InvalidAmount)
    ));
    assert!(matches!(
        storage.set(a, Some("Alice"), -1, None, "bad"),
        Err(PointLedgerError::NegativeAmount)
    ));
    // Below minimum pay rejected
    assert!(matches!(
        storage.pay(a, Some("Alice"), b, Some("Bob"), 5),
        Err(PointLedgerError::BelowMinimumPay { minimum: 10 })
    ));
    // Insufficient funds rejected without mutating balances
    assert!(matches!(
        storage.pay(a, Some("Alice"), b, Some("Bob"), 101),
        Err(PointLedgerError::InsufficientFunds {
            balance: 100,
            requested: 101
        })
    ));
    assert_eq!(storage.get_points(a).expect("a"), 100);
    assert_eq!(storage.get_points(b).expect("b"), 50);

    // Valid atomic pay
    let (new_a, new_b) = storage.pay(a, Some("Alice"), b, Some("Bob"), 40).expect("pay");
    assert_eq!((new_a, new_b), (60, 90));

    // Overflow guard on give & pay (neither balance changes!)
    storage.set(b, Some("Bob"), i64::MAX - 5, None, "max").expect("max b");
    assert!(matches!(
        storage.give(b, Some("Bob"), 10, None, "overflow"),
        Err(PointLedgerError::Overflow)
    ));
    assert!(matches!(
        storage.pay(a, Some("Alice"), b, Some("Bob"), 10),
        Err(PointLedgerError::Overflow)
    ));
    assert_eq!(storage.get_points(a).expect("a unchanged"), 60);
    assert_eq!(storage.get_points(b).expect("b unchanged"), i64::MAX - 5);
}

#[test]
fn non_player_accounts_and_leaderboard_cache_pagination() {
    assert!(is_valid_account_name("Guild_Bank1"));
    assert!(!is_valid_account_name("ab"));
    assert!(!is_valid_account_name("bad-name"));
    assert!(!is_valid_account_name("way_too_long_account_name"));

    let np_uuid = non_player_account_uuid("ServerBank");
    assert!(is_non_player_account(np_uuid));
    assert!(!is_non_player_account(Uuid::new_v4()));

    let storage = PointsStorage::open_in_memory(StorageOptions {
        show_non_player_accounts: false,
        leaderboard_refresh_interval: Duration::from_secs(15),
        ..Default::default()
    })
    .expect("open");

    let bank_id = storage.create_account("ServerBank").expect("create bank");
    assert!(matches!(
        storage.create_account("serverbank"),
        Err(PointLedgerError::AccountExists(_))
    ));
    storage.set(bank_id, Some("ServerBank"), 999_999, None, "bank").expect("bank bal");

    for i in 1..=12 {
        let u = Uuid::new_v4();
        storage
            .set(u, Some(&format!("P{i:02}")), i * 100, None, "seed")
            .expect("seed");
    }

    // Hidden when show_non_player_accounts == false
    let (page1, pages) = storage.leaderboard_page(1, 10).expect("page1");
    assert_eq!(pages, 2);
    assert_eq!(page1.len(), 10);
    assert_eq!(page1[0].0, 1);
    assert_eq!(page1[0].1.username, "P12");
    assert_eq!(page1[0].1.points, 1200);

    let (page2, _) = storage.leaderboard_page(2, 10).expect("page2");
    assert_eq!(page2.len(), 2);
    assert_eq!(page2[0].0, 11);
    assert_eq!(page2[1].1.username, "P01");

    // Flip visibility -> non-player bank appears at #1
    let mut opts = storage.options();
    opts.show_non_player_accounts = true;
    storage.update_options(opts);
    let top = storage.leaderboard_rank(1).expect("rank1").expect("some");
    assert_eq!(top.username, "ServerBank");
    assert_eq!(top.points, 999_999);

    // Delete removes cleanly from both tables
    let deleted = storage.delete_account("ServerBank").expect("delete");
    assert_eq!(deleted, "ServerBank");
    assert!(!storage.has_account(bank_id).expect("gone"));
    assert!(storage.lookup_uuid_by_name("ServerBank").expect("gone").is_none());

    // Disabled leaderboard returns empty
    let mut opts = storage.options();
    opts.leaderboard_disabled = true;
    storage.update_options(opts);
    assert!(storage.leaderboard().expect("disabled").is_empty());
}

#[test]
fn locale_formatting_and_rose_gradients() {
    assert_eq!(format_with_separator(0, ","), "0");
    assert_eq!(format_with_separator(999, ","), "999");
    assert_eq!(format_with_separator(1_234_567, ","), "1,234,567");
    assert_eq!(format_with_separator(-1_234_567, "."), "-1.234.567");
    assert_eq!(format_shorthand_value(950, ".", "k", "m", "b"), "950");
    assert_eq!(format_shorthand_value(1_500, ".", "k", "m", "b"), "1.5k");
    assert_eq!(format_shorthand_value(2_000_000, ".", "k", "m", "b"), "2m");
    assert_eq!(format_shorthand_value(3_400_000_000, ",", "k", "m", "b"), "3,4b");

    let g = convert_rose_gradients("&7[<g:#E8A230:#ECD32D>PlayerPoints&7] ");
    assert!(g.contains("&#e8a230P"));
    assert!(g.contains("&#ecd32ds"));
    assert!(!g.contains("<g:"));
}

#[test]
fn storage_yml_export_import_and_direct_db_migration_checksum_parity() {
    let dir = temp_path("migrate");
    let src_db = dir.join("source.db");
    let yml_path = dir.join("storage.yml");

    let src = PointsStorage::open(&src_db, StorageOptions::default()).expect("src");
    let u1 = Uuid::new_v4();
    let u2 = Uuid::new_v4();
    src.set(u1, Some("Alice"), 12_345, None, "seed").expect("u1");
    src.set(u2, Some("Bob"), 87_655, None, "seed").expect("u2");
    let expected_sum: i128 = 100_000;
    assert_eq!(src.total_points().expect("sum"), expected_sum);

    // Export storage.yml
    let exported = export_storage_yml(&src, &yml_path).expect("export");
    assert_eq!(exported.account_count, 2);
    assert_eq!(exported.username_count, 2);
    assert_eq!(exported.total_points, expected_sum);

    // Import dry-run does not mutate target
    let dst = PointsStorage::open_in_memory(StorageOptions::default()).expect("dst");
    let dry = import_storage_yml(&dst, &yml_path, true).expect("dry import");
    assert!(dry.dry_run);
    assert_eq!(dry.total_points, expected_sum);
    assert_eq!(dst.account_count().expect("empty"), 0);

    // Real import restores exact rows and checksum
    let imported = import_storage_yml(&dst, &yml_path, false).expect("real import");
    assert_eq!(imported.total_points, expected_sum);
    assert_eq!(dst.get_points(u1).expect("u1"), 12_345);
    assert_eq!(dst.lookup_name_by_uuid(u2).expect("u2").as_deref(), Some("Bob"));

    // Negative value rejected cleanly
    assert!(matches!(
        import_storage_yml_str(&dst, "Points:\n  00000000-0000-0000-0000-000000000001: -5\n", true),
        Err(PointLedgerError::NegativeAmount)
    ));

    // Direct SQLite migration from source.db (read-only) -> fresh target
    let dst2 = PointsStorage::open_in_memory(StorageOptions::default()).expect("dst2");
    let mig = migrate_sqlite_db(&src_db, &dst2, false).expect("migrate db");
    assert_eq!(mig.account_count, 2);
    assert_eq!(mig.total_points, expected_sum);
    assert_eq!(dst2.total_points().expect("sum2"), expected_sum);

    // Legacy table import
    dst2.with_conn(|c| {
        c.execute("CREATE TABLE old_pp (playername VARCHAR(36), points INT)", [])?;
        c.execute(
            "INSERT INTO old_pp (playername, points) VALUES (?1, ?2)",
            rusqlite::params![u1.to_string(), 777],
        )?;
        Ok(())
    })
    .expect("create legacy");
    let (legacy_rows, legacy_sum) = dst2.import_legacy_table("old_pp", false).expect("legacy");
    assert_eq!((legacy_rows, legacy_sum), (1, 777));
    assert_eq!(dst2.get_points(u1).expect("legacy u1"), 777);

    // SQL injection rejected on legacy table name
    assert!(matches!(
        dst2.import_legacy_table("old_pp; DROP TABLE playerpoints_points", true),
        Err(PointLedgerError::InvalidTableName(_))
    ));

    drop(src);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pointledger_v1_ffi_service_round_trip_and_placeholders() {
    let storage = Arc::new(PointsStorage::open_in_memory(StorageOptions::default()).expect("open"));
    let u1 = Uuid::new_v4();
    let u2 = Uuid::new_v4();
    storage.update_username_cache(u1, "Alpha").expect("cache1");
    storage.update_username_cache(u2, "Beta").expect("cache2");
    set_global_storage(Arc::clone(&storage));

    let ptr = (&raw const POINTLEDGER_SERVICE_V1).cast::<c_void>();
    // SAFETY: static `POINTLEDGER_SERVICE_V1` is a valid `#[repr(C)]` table with `ServiceHeader` at offset 0.
    let svc = unsafe { validate_table_header::<PointLedgerServiceV1>(ptr, 1, 1) }
        .expect("valid v1 table");

    let abi_u1 = uuid_from_bytes(*u1.as_bytes());
    let abi_u2 = uuid_from_bytes(*u2.as_bytes());

    // Null output rejected
    assert_eq!((svc.get_points)(abi_u1, ptr::null_mut()), status::INVALID_ARGUMENT);
    assert_eq!((svc.leaderboard_len)(ptr::null_mut()), status::INVALID_ARGUMENT);

    // Give / get / take / set / reset round-trip
    let mut bal: i64 = -1;
    assert_eq!((svc.give_points)(abi_u1, 1500, &raw mut bal), status::OK);
    assert_eq!(bal, 1500);
    assert_eq!((svc.get_points)(abi_u1, &raw mut bal), status::OK);
    assert_eq!(bal, 1500);
    assert_eq!((svc.take_points)(abi_u1, 2000, &raw mut bal), status::DENIED);
    assert_eq!((svc.take_points)(abi_u1, 250, &raw mut bal), status::OK);
    assert_eq!(bal, 1250);
    assert_eq!((svc.set_points)(abi_u2, 5000, &raw mut bal), status::OK);
    assert_eq!(bal, 5000);

    // Leaderboard length & entry (Beta #1, Alpha #2)
    let mut len: u32 = 0;
    assert_eq!((svc.leaderboard_len)(&raw mut len), status::OK);
    assert_eq!(len, 2);

    let mut small = [0u8; 2];
    let mut small_buf = StrBuf {
        ptr: small.as_mut_ptr(),
        cap: small.len(),
        len: 0,
    };
    let mut out_uuid = AbiUuid::from_u128(0);
    let mut out_pts: i64 = 0;
    assert_eq!(
        (svc.leaderboard_entry)(0, &raw mut out_uuid, &raw mut small_buf, &raw mut out_pts),
        status::BUFFER_TOO_SMALL
    );
    assert_eq!(small_buf.len, 4);

    let mut name_buf_arr = [0u8; 32];
    let mut name_buf = StrBuf {
        ptr: name_buf_arr.as_mut_ptr(),
        cap: name_buf_arr.len(),
        len: 0,
    };
    assert_eq!(
        (svc.leaderboard_entry)(0, &raw mut out_uuid, &raw mut name_buf, &raw mut out_pts),
        status::OK
    );
    assert_eq!(Uuid::from_bytes(uuid_to_bytes(out_uuid)), u2);
    assert_eq!(&name_buf_arr[..name_buf.len], b"Beta");
    assert_eq!(out_pts, 5000);
    assert_eq!(
        (svc.leaderboard_entry)(9, ptr::null_mut(), ptr::null_mut(), ptr::null_mut()),
        status::NOT_FOUND
    );

    // All 9 placeholder patterns (verified for both namespaces' resolver)
    let locale = LocaleRegistry::default();
    assert_eq!(placeholders::resolve(&storage, &locale, Some(u1), "points").as_deref(), Some("1250"));
    assert_eq!(
        placeholders::resolve(&storage, &locale, Some(u1), "points_formatted").as_deref(),
        Some("1,250")
    );
    assert_eq!(
        placeholders::resolve(&storage, &locale, Some(u1), "points_shorthand").as_deref(),
        Some("1.2k")
    );
    assert_eq!(
        placeholders::resolve(&storage, &locale, Some(u1), "leaderboard_position").as_deref(),
        Some("2")
    );
    assert_eq!(
        placeholders::resolve(&storage, &locale, None, "leaderboard_1").as_deref(),
        Some("Beta - 5,000")
    );
    assert_eq!(
        placeholders::resolve(&storage, &locale, None, "leaderboard_1_name").as_deref(),
        Some("Beta")
    );
    assert_eq!(
        placeholders::resolve(&storage, &locale, None, "leaderboard_1_amount").as_deref(),
        Some("5000")
    );
    assert_eq!(
        placeholders::resolve(&storage, &locale, None, "leaderboard_1_amount_formatted").as_deref(),
        Some("5,000")
    );
    assert_eq!(
        placeholders::resolve(&storage, &locale, None, "leaderboard_1_amount_shorthand").as_deref(),
        Some("5k")
    );
    assert_eq!(
        placeholders::resolve(&storage, &locale, None, "leaderboard_3_name").as_deref(),
        Some("This could be you!")
    );
    assert_eq!(
        placeholders::resolve(&storage, &locale, None, "leaderboard_0"),
        None
    );

    // Reset via FFI
    assert_eq!((svc.reset_points)(abi_u2, &raw mut bal), status::OK);
    assert_eq!(bal, 0);
}
