//! Unit tests for `shopgui` including read-only verification against real lab
//! `EconomyShopGUI-Premium` files (`config.yml`, `sections/*.yml`, `shops/*.yml`, `database.db`).

use std::mem::{offset_of, size_of};
use std::path::Path;
use std::sync::Arc;

use abi_support::service::ServiceHeader;
use rusqlite::Connection;
use soulshale_plugin::abi::{Str, status};

use crate::config::{CurrencyKind, DynamicPricingConfig, ShopBundle};
use crate::placeholders::resolve_placeholder;
use crate::service::{self, SHOPGUI_SERVICE_V1, ShopGuiServiceV1};
use crate::storage::{ALL_TABLES, ShopStorage, compute_dynamic_price};
use crate::text::{format_price, normalize_item_id, pretty_material_name, strip_color_codes};

const LAB_ESGUI_DIR: &str = r"d:\MC\MC_Soulshale_Test\run\plugins\EconomyShopGUI-Premium";

#[test]
fn real_lab_esgui_configs_and_shops_parse_completely() {
    let dir = Path::new(LAB_ESGUI_DIR);
    if !dir.is_dir() {
        eprintln!("skipping lab test: {} not found", dir.display());
        return;
    }
    let bundle = ShopBundle::load_from_dir(dir).expect("load real ESGUI bundle");
    assert!(
        bundle.sections.len() >= 19,
        "expected >= 19 sections, got {}",
        bundle.sections.len()
    );
    assert!(
        bundle.total_items > 0,
        "expected non-empty shop items, got {}",
        bundle.total_items
    );
    assert!(
        bundle.warnings.is_empty(),
        "unexpected parse warnings: {:?}",
        bundle.warnings
    );

    // Language file loaded
    assert!(bundle.config.messages.contains_key("inventory-main-shop-title"));
    assert_eq!(bundle.config.default_currency, CurrencyKind::Vault);

    // Check visible sections (SpawnEggs and Z_EverythingElse are disabled)
    let visible = bundle.visible_sections();
    assert!(!visible.is_empty());

    // Check special items parsed properly
    let blocks = bundle.find_section("blocks").expect("Blocks section");
    assert!(!blocks.items.is_empty());
    assert!(bundle.best_sell_item("CALCITE").is_some());
    assert!(bundle.best_sell_item("minecraft:calcite").is_some());

    let ench = bundle.find_section("Enchanting").expect("Enchanting section");
    assert!(!ench.items.is_empty());
    assert!(!ench.items[0].enchantments.is_empty());

    let spawners = bundle.find_section("Spawners").expect("Spawners section");
    assert!(!spawners.items.is_empty());
    assert_eq!(spawners.items[0].spawner_type.as_deref(), Some("ALLAY"));

    let cmds = bundle.find_section("Commands").expect("Commands section");
    assert!(!cmds.items.is_empty());
    assert!(!cmds.items[0].buy_commands.is_empty());

    let nbt = bundle.find_section("NBTItems").expect("NBTItems section");
    assert!(!nbt.items.is_empty());
    assert!(nbt.items[0].components.is_some());

    // Placeholders
    assert_eq!(
        resolve_placeholder(&bundle, "shop_sections").as_deref(),
        Some(visible.len().to_string().as_str())
    );
    assert_eq!(
        resolve_placeholder(&bundle, "shop_items").as_deref(),
        Some(bundle.total_items.to_string().as_str())
    );
    assert_eq!(resolve_placeholder(&bundle, "unknown"), None);

    // Custom NBT/component items must NEVER pollute vanilla material sell_index.
    if let Some((_, item)) = bundle.best_sell_item("ELYTRA") {
        assert!(
            item.nbt_data.is_none() && item.components.is_none(),
            "best_sell_item(ELYTRA) must not match a custom NBT item"
        );
    }
    if let Some((_, item)) = bundle.best_sell_item("BREAD") {
        assert!(
            item.nbt_data.is_none() && item.components.is_none(),
            "best_sell_item(BREAD) must not match a custom NBT item"
        );
    }
    // Potion / spawner variants must not collide on shared vanilla material sell lookup.
    for risky in ["POTION", "SPLASH_POTION", "LINGERING_POTION", "TIPPED_ARROW", "SPAWNER"] {
        assert!(
            bundle.best_sell_item(risky).is_none(),
            "shared variant material {risky} must not allow generic sell arbitrage"
        );
    }
    assert!(bundle.find_section("NiekoMarket").is_some(), "NiekoMarket section loaded");
}

#[test]
fn real_lab_database_preserves_all_11_tables() {
    let db_path = Path::new(LAB_ESGUI_DIR).join("database.db");
    if !db_path.is_file() {
        return;
    }
    let conn = Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open lab database read-only");
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .expect("prepare table query");
    let actual: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .expect("query tables")
        .map(|r| r.expect("row"))
        .collect();
    let expected: Vec<String> = ALL_TABLES.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(actual, expected, "all 11 ESGUI tables must match exactly");
}

#[test]
fn storage_in_memory_schema_and_round_trips() {
    let storage = ShopStorage::open_in_memory().expect("open in-memory storage");
    let tables = storage.table_names().expect("list tables");
    let expected: Vec<String> = ALL_TABLES.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(tables, expected);

    // Dynamic stock
    let dp = DynamicPricingConfig {
        enabled: true,
        sell_price_scaling: 25.0,
        buy_price_scaling: 35.0,
        max_stock: 250,
        min_stock: 10,
    };
    assert_eq!(storage.get_dynamic_stock("Blocks:page1:1", 125).expect("get"), 125);
    let after_buy = storage
        .adjust_dynamic_stock("Blocks:page1:1", -25, &dp)
        .expect("buy adjust");
    assert_eq!(after_buy, 100);
    let after_sell = storage
        .adjust_dynamic_stock("Blocks:page1:1", 40, &dp)
        .expect("sell adjust");
    assert_eq!(after_sell, 140);
    assert_eq!(storage.dynamic_stock_count().expect("count"), 1);

    // Global & player stock limits
    storage
        .set_item_stock("Ores:page1:1", 50, Some("2026-12-31"))
        .expect("set item stock");
    assert_eq!(storage.get_item_stock("Ores:page1:1").expect("get"), Some(50));
    storage
        .set_player_stock("Ores:page1:1", "uuid-1", 12, None)
        .expect("set player stock");
    assert_eq!(
        storage.get_player_stock("Ores:page1:1", "uuid-1").expect("get"),
        Some(12)
    );

    // Sell limits
    storage
        .set_sell_limit("Farming:page1:1", 100, None)
        .expect("set sell limit");
    assert_eq!(storage.get_sell_limit("Farming:page1:1").expect("get"), Some(100));
    storage
        .set_player_sell_limit("Farming:page1:1", "uuid-1", 20, None)
        .expect("set player sell limit");
    assert_eq!(
        storage
            .get_player_sell_limit("Farming:page1:1", "uuid-1")
            .expect("get"),
        Some(20)
    );

    // Reset clears all stock/limit tables
    let cleared = storage.reset_all_stock().expect("reset");
    assert_eq!(cleared, 5);
    assert_eq!(storage.dynamic_stock_count().expect("count"), 0);
}

#[test]
fn dynamic_price_scaling_behaves_correctly() {
    let dp = DynamicPricingConfig {
        enabled: true,
        sell_price_scaling: 25.0,
        buy_price_scaling: 35.0,
        max_stock: 200,
        min_stock: 10,
    };
    // Midpoint (100) => exact base price
    assert!((compute_dynamic_price(100.0, 100, 25.0, &dp) - 100.0).abs() < 1e-6);
    // Empty stock (0) => max price (+25%)
    assert!((compute_dynamic_price(100.0, 0, 25.0, &dp) - 125.0).abs() < 1e-6);
    // Full stock (200) => min price (-25%)
    assert!((compute_dynamic_price(100.0, 200, 25.0, &dp) - 75.0).abs() < 1e-6);
    // Disabled / negative price untouched
    assert_eq!(compute_dynamic_price(-1.0, 0, 25.0, &dp), -1.0);
}

#[test]
fn shopgui_v1_service_abi_layout_and_calls() {
    assert_eq!(offset_of!(ShopGuiServiceV1, header), 0);
    assert!(SHOPGUI_SERVICE_V1.header.is_compatible(size_of::<ShopGuiServiceV1>(), 1));

    let dir = Path::new(LAB_ESGUI_DIR);
    if !dir.is_dir() {
        return;
    }
    let bundle = Arc::new(ShopBundle::load_from_dir(dir).expect("load bundle"));
    let expected_items = bundle.total_items;
    service::set_global_bundle(bundle);

    let mut sections = 0u32;
    assert_eq!((SHOPGUI_SERVICE_V1.section_count)(&raw mut sections), status::OK);
    assert!(sections >= 19, "expected >= 19 sections, got {sections}");

    let mut items = 0u32;
    assert_eq!((SHOPGUI_SERVICE_V1.item_count)(&raw mut items), status::OK);
    assert_eq!(items as usize, expected_items);
    assert!(items > 0);

    let mat = "CALCITE";
    let mat_str = Str {
        ptr: mat.as_ptr(),
        len: mat.len(),
    };
    let mut price = 0.0f64;
    assert_eq!(
        (SHOPGUI_SERVICE_V1.get_sell_price)(mat_str, &raw mut price),
        status::OK
    );
    assert!(price > 0.0 && price.is_finite(), "expected positive sell price for CALCITE, got {price}");

    service::clear_global_bundle();
    assert_eq!(
        (SHOPGUI_SERVICE_V1.section_count)(&raw mut sections),
        status::NOT_FOUND
    );
    assert_eq!(
        (SHOPGUI_SERVICE_V1.section_count)(std::ptr::null_mut()),
        status::INVALID_ARGUMENT
    );
    let _ = size_of::<ServiceHeader>();
}

#[test]
fn text_helpers_format_and_normalize() {
    assert_eq!(format_price(1234.5), "1,234.50");
    assert_eq!(format_price(0.0), "0.00");
    assert_eq!(pretty_material_name("GRASS_BLOCK"), "Grass Block");
    assert_eq!(normalize_item_id("DIAMOND"), "minecraft:diamond");
    assert_eq!(normalize_item_id("minecraft:emerald"), "minecraft:emerald");
    assert_eq!(strip_color_codes("&a&lHello &#ff0000World"), "Hello World");
}

#[test]
fn economy_rejects_non_finite_and_checks_xp_balance() {
    use crate::economy::{TxOutcome, check_xp_deduction, is_safe_player_name, is_valid_amount};
    assert!(is_valid_amount(0.0));
    assert!(is_valid_amount(100.5));
    assert!(!is_valid_amount(-1.0));
    assert!(!is_valid_amount(f64::NAN));
    assert!(!is_valid_amount(f64::INFINITY));
    assert!(!is_valid_amount(f64::NEG_INFINITY));

    assert_eq!(check_xp_deduction(10.0, 25.0), Err(TxOutcome::InsufficientFunds));
    assert_eq!(check_xp_deduction(50.0, 20.0), Ok(30));
    assert_eq!(check_xp_deduction(50.0, f64::INFINITY), Err(TxOutcome::Unavailable));
    assert_eq!(check_xp_deduction(50.0, f64::NAN), Err(TxOutcome::Unavailable));

    assert!(is_safe_player_name("Alice_123"));
    assert!(!is_safe_player_name("Alice; op Alice"));
    assert!(!is_safe_player_name(""));
}

#[test]
fn atomic_stock_and_sell_limits_prevent_overconsume() {
    let storage = ShopStorage::open_in_memory().expect("open in-memory storage");
    assert_eq!(storage.try_consume_item_stock("Ores:page1:1", 10, 6).expect("consume 1"), None);
    assert_eq!(storage.try_consume_item_stock("Ores:page1:1", 10, 6).expect("consume 2"), Some(4));
    storage.refund_item_stock("Ores:page1:1", 10, 6).expect("refund");
    assert_eq!(storage.try_consume_item_stock("Ores:page1:1", 10, 8).expect("consume 3"), None);

    assert_eq!(storage.try_consume_sell_limit("Blocks:page1:1", 5, 3).expect("sell 1"), None);
    assert_eq!(storage.try_consume_sell_limit("Blocks:page1:1", 5, 3).expect("sell 2"), Some(2));
    storage.refund_sell_limit("Blocks:page1:1", 5, 3).expect("refund sell");
    assert_eq!(storage.get_sell_limit("Blocks:page1:1").expect("get"), Some(5));
}
