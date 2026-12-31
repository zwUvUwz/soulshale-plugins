//! Comprehensive unit tests for `econgui`.

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::service::{ServiceHeader, ServiceTable};
use chrono::Utc;
use soulshale_plugin::abi::{Str, status};
use uuid::Uuid;

use crate::PLUGIN_ID;
use crate::config::{LoadedBundle, Messages, parse_config_yaml};
use crate::economy::to_abi_uuid;
use crate::gui::paginate_total;
use crate::service::{
    ECONGUI_SERVICE_V1, EconGuiServiceV1, SERVICE_ECONGUI_V1, SERVICE_VERSION, ServiceBackend,
    clear_global_backend, set_global_backend,
};
use crate::storage::TransactionStorage;
use crate::text::{
    format_money, format_relative_time, format_signed_money, format_timestamp_ms,
    normalize_hex_for_legacy, parse_amount, strip_color_codes,
};

fn lab_econgui_dir() -> PathBuf {
    PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\EconomyGUI")
}

#[test]
fn plugin_id_matches_manifest() {
    assert_eq!(PLUGIN_ID, "econgui");
}

#[test]
fn parses_real_lab_config_and_messages_en() {
    let dir = lab_econgui_dir();
    if !dir.is_dir() {
        return;
    }
    let dummy_data = PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\econgui");
    let resolved = LoadedBundle::resolve_config_dir(&dummy_data);
    assert_eq!(resolved, dir);

    let bundle = LoadedBundle::load_from_dir(&dummy_data, &dir).expect("load real EconomyGUI");
    assert_eq!(bundle.config.config_version, "2.1.0");
    assert_eq!(bundle.config.language, "en");
    assert_eq!(bundle.config.features.transaction_retention_days, 30);
    assert!(bundle.config.features.player_selection);
    assert!(bundle.config.features.mass_operations);
    assert!(bundle.config.features.quick_actions);
    assert!(bundle.config.features.full_management);
    assert_eq!(bundle.config.features.max_amount, 0.0);
    assert!(!bundle.config.mysql.enabled);
    assert_eq!(bundle.db_path, dir.join("database.db"));

    // Verify real messages_en.yml keys
    assert!(bundle.messages.len() > 80);
    assert_eq!(
        bundle.messages.get("gui.title", ""),
        "Economy Management"
    );
    assert_eq!(
        bundle.messages.get("gui.history", ""),
        "Operations History"
    );
    assert_eq!(
        bundle.messages.format(
            "gui.player-menu-prefix",
            "",
            &[("%player%", "Alice")]
        ),
        "Player Menu: Alice"
    );
}

#[test]
fn real_lab_database_schema_matches_exact_columns() {
    let db_path = lab_econgui_dir().join("database.db");
    if !db_path.is_file() {
        return;
    }
    let storage = TransactionStorage::open_readonly(&db_path).expect("open lab db readonly");
    let cols = storage.table_columns().expect("pragma table_info");
    assert_eq!(
        cols,
        vec![
            "id",
            "uuid",
            "timestamp",
            "description",
            "amount",
            "executor"
        ]
    );
}

#[test]
fn temp_db_transaction_logging_pagination_and_pruning() {
    let tmp = std::env::temp_dir().join(format!("econgui_test_{}.db", Uuid::new_v4()));
    let storage = TransactionStorage::open(&tmp).expect("open temp db");
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    storage.remember_player(alice, "Alice");
    assert_eq!(
        storage.find_uuid_by_name("alice"),
        Some((alice, "Alice".to_owned()))
    );

    let now = Utc::now().timestamp_millis();
    // Insert 35 transactions for Alice
    for i in 0..35i64 {
        let amt = if i % 2 == 0 {
            (i + 1) as f64 * 10.0
        } else {
            -((i + 1) as f64 * 5.0)
        };
        let desc = format!("tx #{i}");
        storage
            .log_transaction_at(alice, now + i * 1000, amt, Some(&desc), Some("CONSOLE"))
            .expect("log tx");
    }
    // Insert 1 old transaction (60 days ago) for Bob
    storage
        .log_transaction_at(
            bob,
            now - 60 * 86_400_000,
            250.0,
            Some("ancient"),
            Some("SYSTEM"),
        )
        .expect("log old tx");

    assert_eq!(storage.transaction_count(), 36);
    assert_eq!(storage.count_history_for(alice).expect("count"), 35);

    // Page 0 (newest 28)
    let (p0, total_pages, off0) = paginate_total(35, 0, 28);
    assert_eq!((p0, total_pages, off0), (0, 2, 0));
    let page0 = storage.fetch_history_for(alice, 28, off0).expect("page0");
    assert_eq!(page0.len(), 28);
    assert_eq!(page0[0].description.as_deref(), Some("tx #34"));

    // Page 1 (remaining 7)
    let (p1, _, off1) = paginate_total(35, 99, 28);
    assert_eq!((p1, off1), (1, 28));
    let page1 = storage.fetch_history_for(alice, 28, off1).expect("page1");
    assert_eq!(page1.len(), 7);
    assert_eq!(page1[6].description.as_deref(), Some("tx #0"));

    // Global recent
    let recent = storage.fetch_recent_all(5, 0).expect("recent");
    assert_eq!(recent.len(), 5);

    // Prune transactions older than 30 days removes Bob's ancient entry
    let deleted = storage.prune_older_than_days(30).expect("prune");
    assert_eq!(deleted, 1);
    assert_eq!(storage.transaction_count(), 35);

    storage.flush().expect("flush");
    drop(storage);
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::remove_file(tmp.with_extension("db-wal"));
    let _ = std::fs::remove_file(tmp.with_extension("db-shm"));
}

#[test]
fn econgui_v1_service_abi_layout_and_callbacks() {
    assert_eq!(EconGuiServiceV1::NAME, SERVICE_ECONGUI_V1);
    assert_eq!(EconGuiServiceV1::VERSION, SERVICE_VERSION);
    assert_eq!(std::mem::offset_of!(EconGuiServiceV1, header), 0);
    assert_eq!(
        ECONGUI_SERVICE_V1.header.size as usize,
        std::mem::size_of::<EconGuiServiceV1>()
    );
    assert_eq!(
        ECONGUI_SERVICE_V1.header,
        ServiceHeader::for_table::<EconGuiServiceV1>(SERVICE_VERSION)
    );

    let storage = Arc::new(TransactionStorage::in_memory().expect("in-memory db"));
    set_global_backend(Arc::new(ServiceBackend {
        storage: Arc::clone(&storage),
    }));

    let mut count: u64 = 999;
    assert_eq!((ECONGUI_SERVICE_V1.transaction_count)(&raw mut count), status::OK);
    assert_eq!(count, 0);

    // Null output pointer rejected cleanly
    assert_eq!(
        (ECONGUI_SERVICE_V1.transaction_count)(std::ptr::null_mut()),
        status::INVALID_ARGUMENT
    );

    // Log a transaction via C-ABI
    let player = to_abi_uuid(Uuid::new_v4());
    let desc = "Shop purchase";
    let exec = "ShopGUI";
    let st = (ECONGUI_SERVICE_V1.log_transaction)(
        player,
        -42.5,
        Str::new(desc),
        Str::new(exec),
    );
    assert_eq!(st, status::OK);

    // Non-finite amount rejected
    assert_eq!(
        (ECONGUI_SERVICE_V1.log_transaction)(
            player,
            f64::NAN,
            Str::new(desc),
            Str::new(exec),
        ),
        status::INVALID_ARGUMENT
    );

    assert_eq!((ECONGUI_SERVICE_V1.transaction_count)(&raw mut count), status::OK);
    assert_eq!(count, 1);

    let recs = storage.fetch_recent_all(5, 0).expect("recent");
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].amount, -42.5);
    assert_eq!(recs[0].description.as_deref(), Some("Shop purchase"));
    assert_eq!(recs[0].executor.as_deref(), Some("ShopGUI"));

    clear_global_backend();
    assert_eq!(
        (ECONGUI_SERVICE_V1.transaction_count)(&raw mut count),
        status::NOT_FOUND
    );
}

#[test]
fn config_max_amount_and_messages_fallback() {
    let yaml = r#"
config-version: "2.1.0"
language: "zz"
features:
  max-amount: 50000
  transaction-retention-days: 14
"#;
    let cfg = parse_config_yaml(yaml).expect("parse");
    assert_eq!(cfg.language, "zz");
    assert_eq!(cfg.features.max_amount, 50_000.0);
    assert_eq!(cfg.features.transaction_retention_days, 14);

    let msg_yaml = "gui:\n  title: \"Custom\"\n";
    let msgs = Messages::from_yaml("en", msg_yaml).expect("parse msgs");
    assert_eq!(msgs.get("gui.title", "fallback"), "Custom");
    assert_eq!(msgs.get("missing.key", "fallback"), "fallback");
}

#[test]
fn text_formatting_and_amount_parsing() {
    assert_eq!(format_money(0.0), "0");
    assert_eq!(format_money(1234.0), "1,234");
    assert_eq!(format_money(1234.5), "1,234.50");
    assert_eq!(format_money(-9876.25), "-9,876.25");
    assert!(!format_money(1e25).contains("18446744073709551615"));
    assert_eq!(format_money(f64::NAN), "0");
    assert_eq!(format_money(f64::INFINITY), "0");
    assert_eq!(format_signed_money(500.0), "+$500");
    assert_eq!(format_signed_money(-12.5), "-$12.50");
    assert_eq!(format_signed_money(0.0), "$0");

    assert_eq!(parse_amount("1,250.50"), Some(1250.5));
    assert_eq!(parse_amount("$99"), Some(99.0));
    assert_eq!(parse_amount("NaN"), None);
    assert_eq!(parse_amount("abc"), None);
    assert_eq!(parse_amount(""), None);

    assert_eq!(normalize_hex_for_legacy("#ff00aa&lHi"), "&#ff00aa&lHi");
    assert_eq!(strip_color_codes("&aHello §6World"), "Hello World");

    let now = 1_700_000_000_000i64;
    assert_eq!(format_relative_time(now - 30_000, now), "30s ago");
    assert_eq!(format_relative_time(now - 120_000, now), "2m ago");
    assert_eq!(format_relative_time(now - 7_200_000, now), "2h ago");
    assert_eq!(format_relative_time(now - 172_800_000, now), "2d ago");
    assert!(format_timestamp_ms(now).contains("2023-11-14"));
}
