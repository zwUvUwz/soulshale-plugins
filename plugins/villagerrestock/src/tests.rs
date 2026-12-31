//! Unit tests for `villagerrestock`.

use std::path::Path;

use crate::config::{InstantRestockConfig, load_config, parse_config_str};
use crate::restock::{
    ENTITY_VILLAGER, ENTITY_WANDERING_TRADER, OfferState, SkipReason, apply_offer_restock,
    evaluate_eligibility, extract_profession_from_snbt, rewrite_offer_snbt,
};

#[test]
fn parses_real_lab_instantrestock_config_read_only() {
    let lab_config_path = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\InstantRestock\config.json");
    if !lab_config_path.is_file() {
        return;
    }

    let raw = match std::fs::read_to_string(lab_config_path) {
        Ok(content) => content,
        Err(err) => panic!("failed to read real lab config.json: {err}"),
    };
    let cfg = match parse_config_str(&raw) {
        Ok(parsed) => parsed,
        Err(err) => panic!("failed to parse real lab config.json: {err}"),
    };

    assert_eq!(cfg.lang, "default");
    assert_eq!(cfg.max_trades, 0);
    assert!(cfg.villager_blacklist.is_empty());
    assert!(cfg.disable_price_penalty);
    assert!(!cfg.uninstall_mode);
    assert!(cfg.allow_travelling_merchants);
    assert!(cfg.check_update);
    assert!(cfg.allow_metrics);
    assert!(
        cfg.schema.starts_with("https://"),
        "expected https schema URL, got {}",
        cfg.schema
    );
}

#[test]
fn load_config_resolves_sibling_instantrestock_folder() {
    let fake_data_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\villagerrestock");
    let loaded = load_config(fake_data_dir);
    if Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\InstantRestock\config.json").is_file() {
        assert!(loaded.path.ends_with("InstantRestock\\config.json"));
        assert!(loaded.warnings.is_empty());
        assert!(loaded.config.disable_price_penalty);
    }
}

#[test]
fn eligibility_filters_professions_worlds_and_modes() {
    let mut cfg = InstantRestockConfig {
        villager_blacklist: vec!["librarian".to_owned(), "minecraft:cleric".to_owned()],
        world_blacklist: vec!["minecraft:the_nether".to_owned()],
        ..InstantRestockConfig::default()
    };

    // Allowed villager in overworld
    assert_eq!(
        evaluate_eligibility(
            &cfg,
            ENTITY_VILLAGER,
            Some("minecraft:farmer"),
            Some("minecraft:overworld"),
        ),
        Ok(())
    );

    // Blacklisted profession (with and without namespace)
    assert_eq!(
        evaluate_eligibility(
            &cfg,
            ENTITY_VILLAGER,
            Some("minecraft:librarian"),
            Some("minecraft:overworld"),
        ),
        Err(SkipReason::BlacklistedProfession)
    );
    assert_eq!(
        evaluate_eligibility(
            &cfg,
            ENTITY_VILLAGER,
            Some("cleric"),
            Some("minecraft:overworld"),
        ),
        Err(SkipReason::BlacklistedProfession)
    );

    // Blacklisted world
    assert_eq!(
        evaluate_eligibility(
            &cfg,
            ENTITY_VILLAGER,
            Some("minecraft:farmer"),
            Some("the_nether"),
        ),
        Err(SkipReason::BlacklistedWorld)
    );

    // Non-merchant entity
    assert_eq!(
        evaluate_eligibility(&cfg, "minecraft:zombie", None, Some("minecraft:overworld")),
        Err(SkipReason::NotAMerchant)
    );

    // Travelling merchant enabled vs disabled
    assert_eq!(
        evaluate_eligibility(
            &cfg,
            ENTITY_WANDERING_TRADER,
            None,
            Some("minecraft:overworld"),
        ),
        Ok(())
    );
    cfg.allow_travelling_merchants = false;
    assert_eq!(
        evaluate_eligibility(
            &cfg,
            ENTITY_WANDERING_TRADER,
            None,
            Some("minecraft:overworld"),
        ),
        Err(SkipReason::TravellingMerchantDisabled)
    );

    // Uninstall mode disables everything
    cfg.uninstall_mode = true;
    assert_eq!(
        evaluate_eligibility(
            &cfg,
            ENTITY_VILLAGER,
            Some("minecraft:farmer"),
            Some("minecraft:overworld"),
        ),
        Err(SkipReason::UninstallMode)
    );
}

#[test]
fn apply_offer_restock_handles_unlimited_and_capped_modes() {
    let mut cfg = InstantRestockConfig::default();
    let mut offer = OfferState {
        uses: 12,
        max_uses: 12,
        demand: 5,
        special_price: -2,
    };

    assert!(apply_offer_restock(&cfg, &mut offer));
    assert_eq!(offer.uses, 0);
    assert_eq!(offer.max_uses, 12);
    assert_eq!(offer.demand, 0);

    // Re-applying is a no-op
    assert!(!apply_offer_restock(&cfg, &mut offer));

    // Capped maxTrades mode updates max_uses instead of clearing uses
    cfg.max_trades = 64;
    cfg.disable_price_penalty = false;
    offer.uses = 3;
    offer.demand = 4;
    assert!(apply_offer_restock(&cfg, &mut offer));
    assert_eq!(offer.uses, 3);
    assert_eq!(offer.max_uses, 64);
    assert_eq!(offer.demand, 4);
}

#[test]
fn snbt_profession_extraction_and_offer_rewrite() {
    let entity_snbt = r#"{VillagerData:{level:5,profession:"minecraft:librarian",type:"minecraft:plains"},Offers:{}}"#;
    assert_eq!(
        extract_profession_from_snbt(entity_snbt).as_deref(),
        Some("minecraft:librarian")
    );
    assert_eq!(extract_profession_from_snbt("{NoData:1}"), None);

    let offer_snbt = r#"{buy:{id:"minecraft:emerald",count:1},sell:{id:"minecraft:paper",count:1},uses:12,maxUses:12,demand:7,priceMultiplier:0.05f}"#;
    let cfg = InstantRestockConfig::default();
    let rewritten = rewrite_offer_snbt(&cfg, offer_snbt);
    assert_eq!(
        rewritten.as_deref(),
        Some(
            r#"{buy:{id:"minecraft:emerald",count:1},sell:{id:"minecraft:paper",count:1},uses:0,maxUses:12,demand:0,priceMultiplier:0.05f}"#
        )
    );
    assert_eq!(
        rewrite_offer_snbt(
            &cfg,
            r#"{uses:0,maxUses:12,demand:0}"#,
        ),
        None
    );

    let capped = InstantRestockConfig {
        max_trades: 32,
        disable_price_penalty: false,
        ..InstantRestockConfig::default()
    };
    assert_eq!(
        rewrite_offer_snbt(&capped, offer_snbt).as_deref(),
        Some(
            r#"{buy:{id:"minecraft:emerald",count:1},sell:{id:"minecraft:paper",count:1},uses:12,maxUses:32,demand:7,priceMultiplier:0.05f}"#
        )
    );
}
