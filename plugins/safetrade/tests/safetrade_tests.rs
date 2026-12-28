//! Comprehensive integration & unit tests for `safetrade`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use abi_support::service::{ServiceHeader, ServiceTable};
use safetrade::config::{ConfigBundle, format_amount, wildcard_match_ci};
use safetrade::economy::{ChargeOutcome, CurrencyBackend};
use safetrade::engine::{
    CompletionOutcome, OfferedItem, PlayerCheckCtx, TradeEngine, TradePhase,
};
use safetrade::error::TradeError;
use safetrade::service::{SAFETRADE_SERVICE_V1, SERVICE_SAFETRADE_V1, SafeTradeServiceV1};
use soulshale_plugin::abi::Uuid;

fn u(id: u64) -> Uuid {
    Uuid { hi: 10, lo: id }
}

fn pctx(id: u64, name: &str, world: &str, x: f64, gamemode: &str) -> PlayerCheckCtx {
    PlayerCheckCtx {
        uuid: u(id),
        name: name.to_owned(),
        world: world.to_owned(),
        pos: (x, 64.0, 0.0),
        gamemode: gamemode.to_owned(),
        ip: Some(format!("127.0.0.{id}")),
        free_inv_slots: 36,
    }
}

fn item(mat: &str, count: u32, name: &str) -> OfferedItem {
    OfferedItem {
        material: mat.to_owned(),
        count,
        custom_model_data: None,
        display_name: name.to_owned(),
        snbt: format!("{{id:\"{mat}\",count:{count}}}"),
    }
}

#[derive(Debug)]
struct MockBank {
    balances: Mutex<HashMap<(u64, String), f64>>,
    fail_deposit_for: Option<(u64, String)>,
}

impl MockBank {
    fn new(entries: &[(u64, &str, f64)]) -> Self {
        let mut map = HashMap::new();
        for &(id, cur, bal) in entries {
            map.insert((id, cur.to_ascii_lowercase()), bal);
        }
        Self {
            balances: Mutex::new(map),
            fail_deposit_for: None,
        }
    }

    fn with_fail_deposit(mut self, id: u64, cur: &str) -> Self {
        self.fail_deposit_for = Some((id, cur.to_ascii_lowercase()));
        self
    }

    fn balance(&self, id: u64, cur: &str) -> f64 {
        self.balances
            .lock()
            .unwrap()
            .get(&(id, cur.to_ascii_lowercase()))
            .copied()
            .unwrap_or(0.0)
    }
}

impl CurrencyBackend for MockBank {
    fn has_balance(&self, player: Uuid, currency: &str, amount: f64) -> bool {
        self.balance(player.lo, currency) + 1e-6 >= amount
    }

    fn withdraw(
        &self,
        player: Uuid,
        _player_name: &str,
        currency: &str,
        amount: f64,
    ) -> ChargeOutcome {
        let mut g = self.balances.lock().unwrap();
        let key = (player.lo, currency.to_ascii_lowercase());
        let bal = g.get(&key).copied().unwrap_or(0.0);
        if bal + 1e-6 < amount {
            return ChargeOutcome::InsufficientFunds;
        }
        g.insert(key, bal - amount);
        ChargeOutcome::Ok
    }

    fn deposit(
        &self,
        player: Uuid,
        _player_name: &str,
        currency: &str,
        amount: f64,
    ) -> ChargeOutcome {
        let key = (player.lo, currency.to_ascii_lowercase());
        if self.fail_deposit_for.as_ref() == Some(&key) {
            return ChargeOutcome::Unavailable;
        }
        let mut g = self.balances.lock().unwrap();
        let bal = g.get(&key).copied().unwrap_or(0.0);
        g.insert(key, bal + amount);
        ChargeOutcome::Ok
    }
}

fn temp_paths(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("safetrade_test_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    (dir.join("toggled.yml"), dir.join("trade-history.log"))
}

fn lab_bundle() -> ConfigBundle {
    let lab_dir = PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\AxTrade");
    ConfigBundle::load_from_dir(&lab_dir).expect("load real lab AxTrade configs")
}

#[test]
fn parses_real_lab_axtrade_configs() {
    let bundle = lab_bundle();
    assert!(bundle.warnings.is_empty(), "warnings: {:?}", bundle.warnings);
    assert_eq!(bundle.config.trade_confirm_seconds, 5);
    assert_eq!(bundle.config.trade_request_expire_seconds, 60);
    assert_eq!(bundle.config.trade_max_distance, 10.0);
    assert!(bundle.config.shift_click_send_request);
    assert!(bundle.config.is_world_blacklisted("example_world"));
    assert!(bundle.config.is_gamemode_disallowed("SPECTATOR"));
    assert!(bundle.config.is_item_blacklisted("BARRIER", Some(100), "prefix Some custom item suffix"));
    assert!(!bundle.config.is_item_blacklisted("DIAMOND", None, "Shiny Gem"));
    assert_eq!(bundle.gui.rows, 6);
    assert_eq!(bundle.gui.own_slots.len(), 20);
    assert_eq!(bundle.gui.partner_slots.len(), 20);
    assert_eq!(bundle.gui.own_slots[0], 9);
    assert_eq!(bundle.gui.partner_slots[0], 14);
    assert!(bundle.currencies.find("Vault").is_some_and(|c| c.register));
    assert!(bundle.currencies.find("PlayerPoints").is_some_and(|c| c.register));
    assert!(bundle.currencies.find("Experience").is_some_and(|c| c.register));
    assert!(bundle.lang.get("trade.completed", &[("%player%", "Steve")]).contains("Steve"));
    assert!(wildcard_match_ci("*custom*", "My Custom Sword"));
    assert_eq!(format_amount(1500.0, 0), "1,500");
    assert_eq!(format_amount(2500.0, 1), "2.50K");
}

#[test]
fn anti_scam_countdown_resets_on_item_or_currency_change() {
    let bundle = lab_bundle();
    let (tog, hist) = temp_paths("anti_scam");
    let engine = TradeEngine::new(tog, hist);
    let a = pctx(1, "Alice", "world", 0.0, "SURVIVAL");
    let b = pctx(2, "Bob", "world", 3.0, "SURVIVAL");

    engine.send_request(&bundle.config, &a, &b, 1_000).unwrap();
    let session = engine.accept_request(&bundle, &a, &b, 2_000).unwrap();
    assert_eq!(session.phase, TradePhase::Negotiating);

    // Both players click ready -> starts 5s countdown.
    engine
        .with_session_mut(u(1), |s| {
            s.toggle_ready(u(1), 3_000)?;
            Ok(())
        })
        .unwrap();
    let phase = engine
        .with_session_mut(u(2), |s| s.toggle_ready(u(2), 4_000))
        .unwrap();
    assert_eq!(phase, TradePhase::Countdown { remaining_secs: 5 });

    // Advance 3 seconds -> remaining should be 2s.
    let (ticking, ready) = engine.tick_all(7_000);
    assert!(ready.is_empty());
    assert_eq!(ticking[0].phase, TradePhase::Countdown { remaining_secs: 2 });

    // Anti-scam: Alice modifies her offered item -> countdown immediately resets & both unreadied!
    engine
        .with_session_mut(u(1), |s| {
            s.set_offer_item(u(1), 0, Some(item("minecraft:diamond", 1, "")), true)?;
            Ok(())
        })
        .unwrap();
    let after_item = engine.session_for(u(1)).unwrap();
    assert_eq!(after_item.phase, TradePhase::Negotiating);
    assert!(!after_item.side_a.ready);
    assert!(!after_item.side_b.ready);

    // Both ready again, then Bob changes currency -> must reset again!
    engine
        .with_session_mut(u(1), |s| s.toggle_ready(u(1), 10_000))
        .unwrap();
    engine
        .with_session_mut(u(2), |s| s.toggle_ready(u(2), 10_000))
        .unwrap();
    engine
        .with_session_mut(u(2), |s| s.set_offer_currency(u(2), "Vault", 500.0))
        .unwrap();
    let after_cur = engine.session_for(u(2)).unwrap();
    assert_eq!(after_cur.phase, TradePhase::Negotiating);
    assert!(!after_cur.side_a.ready);
    assert!(!after_cur.side_b.ready);
}

#[test]
fn atomic_commit_transfers_items_currencies_and_logs_history() {
    let bundle = lab_bundle();
    let (tog, hist) = temp_paths("commit_ok");
    let engine = TradeEngine::new(tog, hist.clone());
    let a = pctx(1, "Alice", "world", 0.0, "SURVIVAL");
    let b = pctx(2, "Bob", "world", 2.0, "SURVIVAL");

    engine.send_request(&bundle.config, &a, &b, 1_000).unwrap();
    let s = engine.accept_request(&bundle, &a, &b, 1_000).unwrap();
    engine
        .with_session_mut(u(1), |ts| {
            ts.set_offer_item(u(1), 0, Some(item("minecraft:diamond", 4, "")), true)?;
            ts.set_offer_currency(u(1), "Vault", 100.0)?;
            Ok(())
        })
        .unwrap();
    engine
        .with_session_mut(u(2), |ts| {
            ts.set_offer_item(u(2), 0, Some(item("minecraft:emerald", 8, "")), true)?;
            ts.set_offer_currency(u(2), "PlayerPoints", 25.0)?;
            Ok(())
        })
        .unwrap();
    // Both players confirm after all offers are finalized -> starts 5s countdown.
    engine
        .with_session_mut(u(1), |ts| ts.toggle_ready(u(1), 2_000))
        .unwrap();
    engine
        .with_session_mut(u(2), |ts| ts.toggle_ready(u(2), 2_000))
        .unwrap();

    let (_ticking, ready) = engine.tick_all(7_000);
    assert_eq!(ready, vec![s.id]);

    let bank = MockBank::new(&[
        (1, "Vault", 250.0),
        (2, "Vault", 50.0),
        (1, "PlayerPoints", 0.0),
        (2, "PlayerPoints", 100.0),
    ]);
    let outcome = engine
        .commit_session(s.id, &bundle.currencies, &bank, true, 36, 36)
        .expect("outcome");
    match outcome {
        CompletionOutcome::Committed(settled) => {
            assert_eq!(settled.items_from_a.len(), 1);
            assert_eq!(settled.items_from_b.len(), 1);
            assert_eq!(bank.balance(1, "Vault"), 150.0);
            assert_eq!(bank.balance(2, "Vault"), 150.0);
            assert_eq!(bank.balance(1, "PlayerPoints"), 25.0);
            assert_eq!(bank.balance(2, "PlayerPoints"), 75.0);
        }
        CompletionOutcome::RolledBack { error, .. } => panic!("unexpected rollback: {error}"),
    }
    assert_eq!(engine.active_trades(), 0);
    let log = std::fs::read_to_string(&hist).expect("history log written");
    assert!(log.contains("Alice"));
    assert!(log.contains("Bob"));
    assert!(log.contains("4x diamond"));
    assert!(log.contains("8x emerald"));
}

#[test]
fn rollback_on_insufficient_funds_and_deposit_failure_preserves_balances() {
    let bundle = lab_bundle();
    let (tog, hist) = temp_paths("rollback");
    let engine = TradeEngine::new(tog, hist);
    let a = pctx(1, "Alice", "world", 0.0, "SURVIVAL");
    let b = pctx(2, "Bob", "world", 2.0, "SURVIVAL");

    // Case 1: insufficient funds
    let s1 = engine.force_start(&bundle, &a, &b, 1_000).unwrap();
    engine
        .with_session_mut(u(1), |ts| {
            ts.set_offer_item(u(1), 0, Some(item("minecraft:gold_ingot", 2, "")), true)?;
            ts.set_offer_currency(u(1), "Vault", 500.0)?;
            Ok(())
        })
        .unwrap();
    let poor_bank = MockBank::new(&[(1, "Vault", 100.0)]);
    match engine.commit_session(s1.id, &bundle.currencies, &poor_bank, true, 36, 36) {
        Some(CompletionOutcome::RolledBack { refund, .. }) => {
            assert_eq!(refund.items_a.len(), 1);
            assert_eq!(poor_bank.balance(1, "Vault"), 100.0);
        }
        other => panic!("expected rollback, got {other:?}"),
    }

    // Case 2: deposit failure triggers full rollback of withdrawals
    let s2 = engine.force_start(&bundle, &a, &b, 2_000).unwrap();
    engine
        .with_session_mut(u(1), |ts| {
            ts.set_offer_currency(u(1), "Vault", 200.0)?;
            Ok(())
        })
        .unwrap();
    engine
        .with_session_mut(u(2), |ts| {
            ts.set_offer_currency(u(2), "PlayerPoints", 50.0)?;
            Ok(())
        })
        .unwrap();
    let failing_bank = MockBank::new(&[(1, "Vault", 300.0), (2, "PlayerPoints", 80.0)])
        .with_fail_deposit(1, "PlayerPoints");
    match engine.commit_session(s2.id, &bundle.currencies, &failing_bank, true, 36, 36) {
        Some(CompletionOutcome::RolledBack { .. }) => {
            assert_eq!(failing_bank.balance(1, "Vault"), 300.0);
            assert_eq!(failing_bank.balance(2, "PlayerPoints"), 80.0);
        }
        other => panic!("expected rollback, got {other:?}"),
    }
}

#[test]
fn distance_world_gamemode_toggle_and_abort_checks() {
    let bundle = lab_bundle();
    let (tog, hist) = temp_paths("checks");
    let engine = TradeEngine::new(tog.clone(), hist);
    let a = pctx(1, "Alice", "world", 0.0, "SURVIVAL");
    let far = pctx(2, "Bob", "world", 50.0, "SURVIVAL");
    let spec = pctx(2, "Bob", "world", 1.0, "SPECTATOR");
    let bad_world = pctx(2, "Bob", "example_world", 1.0, "SURVIVAL");
    let ok = pctx(2, "Bob", "world", 5.0, "SURVIVAL");

    assert!(matches!(
        engine.send_request(&bundle.config, &a, &a, 0),
        Err(TradeError::SelfTrade)
    ));
    assert!(matches!(
        engine.send_request(&bundle.config, &a, &far, 0),
        Err(TradeError::TooFar)
    ));
    assert!(matches!(
        engine.send_request(&bundle.config, &a, &spec, 0),
        Err(TradeError::DisallowedGamemode)
    ));
    assert!(matches!(
        engine.send_request(&bundle.config, &a, &bad_world, 0),
        Err(TradeError::BlacklistedWorld)
    ));

    // Toggle off & persist to toggled.yml
    let enabled = engine.toggle_player(u(2)).unwrap();
    assert!(!enabled);
    assert!(engine.is_toggled_off(u(2)));
    assert!(matches!(
        engine.send_request(&bundle.config, &a, &ok, 0),
        Err(TradeError::NotAccepting)
    ));
    let reloaded = std::fs::read_to_string(&tog).unwrap();
    assert!(reloaded.contains("toggled:"));

    // Toggle back on, start, and abort returning items safely
    assert!(engine.toggle_player(u(2)).unwrap());
    engine.send_request(&bundle.config, &a, &ok, 1_000).unwrap();
    engine.accept_request(&bundle, &a, &ok, 1_000).unwrap();
    engine
        .with_session_mut(u(1), |s| {
            s.set_offer_item(u(1), 0, Some(item("minecraft:netherite_ingot", 1, "")), true)?;
            Ok(())
        })
        .unwrap();
    let refund = engine.abort_player_trade(u(2), "quit").expect("refund");
    assert_eq!(refund.items_a.len(), 1);
    assert!(!engine.is_trading(u(1)));
    assert!(!engine.is_trading(u(2)));
}

#[test]
fn safetrade_v1_abi_service_layout() {
    assert_eq!(SERVICE_SAFETRADE_V1, "safetrade.v1");
    assert_eq!(<SafeTradeServiceV1 as ServiceTable>::NAME, "safetrade.v1");
    assert_eq!(<SafeTradeServiceV1 as ServiceTable>::VERSION, 1);
    assert_eq!(std::mem::offset_of!(SafeTradeServiceV1, header), 0);
    assert!(SAFETRADE_SERVICE_V1
        .header
        .is_compatible(std::mem::size_of::<SafeTradeServiceV1>(), 1));
    assert_eq!(std::mem::size_of::<ServiceHeader>(), 16);
}

#[test]
fn request_expiry_and_deny_and_inventory_full_guard() {
    let bundle = lab_bundle();
    let (tog, hist) = temp_paths("expiry_inv");
    let engine = TradeEngine::new(tog, hist);
    let a = pctx(1, "Alice", "world", 0.0, "SURVIVAL");
    let mut b = pctx(2, "Bob", "world", 2.0, "SURVIVAL");
    b.free_inv_slots = 1;

    // Duplicate send rejected, expiry drains cleanly
    let req = engine.send_request(&bundle.config, &a, &b, 1_000).unwrap();
    assert!(matches!(
        engine.send_request(&bundle.config, &a, &b, 2_000),
        Err(TradeError::AlreadySent)
    ));
    let drained = engine.drain_expired_requests(req.expires_at_ms);
    assert_eq!(drained.len(), 1);
    assert!(matches!(
        engine.accept_request(&bundle, &a, &b, req.expires_at_ms + 1),
        Err(TradeError::NoPendingRequest)
    ));

    // Deny removes request
    engine.send_request(&bundle.config, &a, &b, 100_000).unwrap();
    let denied = engine.deny_request(u(2), u(1), 101_000).unwrap();
    assert_eq!(denied.sender_name, "Alice");

    // Inventory-full guard prevents adding 2nd item when partner only has 1 free slot
    engine.force_start(&bundle, &a, &b, 102_000).unwrap();
    engine
        .with_session_mut(u(1), |ts| {
            ts.set_offer_item(u(1), 0, Some(item("minecraft:apple", 1, "")), true)?;
            Ok(())
        })
        .unwrap();
    let overflow = engine.with_session_mut(u(1), |ts| {
        ts.set_offer_item(u(1), 1, Some(item("minecraft:bread", 1, "")), true)
    });
    assert!(matches!(overflow, Err(TradeError::InventoryFull)));

    // Plugin disable abort_all refunds every session
    let refunds = engine.abort_all("plugin disabled");
    assert_eq!(refunds.len(), 1);
    assert_eq!(refunds[0].items_a.len(), 1);
}

#[test]
fn currency_tax_and_offline_rollback_safety() {
    let mut bundle = lab_bundle();
    bundle.currencies.entries.insert(
        "vault".to_owned(),
        safetrade::config::CurrencyEntry {
            id: "Vault".to_owned(),
            name: "money".to_owned(),
            register: true,
            tax_percent: 10.0,
            tax_mode: safetrade::config::TaxMode::Progressive,
            tax_brackets: Vec::new(),
            required_amount: 50.0,
        },
    );
    assert_eq!(bundle.currencies.apply_tax("Vault", 200.0), (180.0, 20.0));

    // Tiered progressive & flat-tier per-currency tax brackets
    let tiered_yaml = r#"
currencies:
  Vault:
    register: true
    name: "$"
    tax_mode: progressive
    tax_brackets:
      - { up_to: 100, rate: 0 }
      - { up_to: 1000, rate: 2 }
      - { up_to: null, rate: 5 }
  PlayerPoints:
    register: true
    name: "Points"
    tax_mode: flat_tier
    tax_brackets:
      - { up_to: 50, rate: 0 }
      - { up_to: 500, rate: 4 }
      - { up_to: null, rate: 10 }
"#;
    let tc = safetrade::config::CurrenciesConfig::from_yaml(tiered_yaml).unwrap();
    // 50 Vault -> 0% tax
    assert_eq!(tc.apply_tax("Vault", 50.0), (50.0, 0.0));
    // 2000 Vault -> 100*0% + 900*2% (18) + 1000*5% (50) = 68 fee, 1932 net
    assert_eq!(tc.apply_tax("Vault", 2000.0), (1932.0, 68.0));
    // 50 Points -> 0% flat tier
    assert_eq!(tc.apply_tax("PlayerPoints", 50.0), (50.0, 0.0));
    // 200 Points -> 4% flat tier = 8 fee, 192 net
    assert_eq!(tc.apply_tax("PlayerPoints", 200.0), (192.0, 8.0));
    // 1000 Points -> 10% flat tier = 100 fee, 900 net
    assert_eq!(tc.apply_tax("PlayerPoints", 1000.0), (900.0, 100.0));

    let (tog, hist) = temp_paths("tax_offline");
    let engine = TradeEngine::new(tog, hist);
    let a = pctx(1, "Alice", "world", 0.0, "SURVIVAL");
    let b = pctx(2, "Bob", "world", 2.0, "SURVIVAL");
    let s = engine.force_start(&bundle, &a, &b, 1_000).unwrap();
    engine
        .with_session_mut(u(1), |ts| {
            ts.set_offer_currency(u(1), "Vault", 200.0)?;
            ts.set_offer_item(u(1), 0, Some(item("minecraft:diamond_sword", 1, "Excalibur")), true)?;
            Ok(())
        })
        .unwrap();

    let bank = MockBank::new(&[(1, "Vault", 500.0), (2, "Vault", 0.0)]);
    // Partner went offline right at commit tick -> rolled back without touching bank!
    match engine.commit_session(s.id, &bundle.currencies, &bank, false, 36, 36) {
        Some(CompletionOutcome::RolledBack { refund, .. }) => {
            assert_eq!(refund.items_a.len(), 1);
            assert_eq!(bank.balance(1, "Vault"), 500.0);
        }
        other => panic!("expected offline rollback, got {other:?}"),
    }

    // Taxed commit credits 180.0 after 10% fee
    let s2 = engine.force_start(&bundle, &a, &b, 2_000).unwrap();
    engine
        .with_session_mut(u(1), |ts| ts.set_offer_currency(u(1), "Vault", 200.0))
        .unwrap();
    match engine.commit_session(s2.id, &bundle.currencies, &bank, true, 36, 36) {
        Some(CompletionOutcome::Committed(_)) => {
            assert_eq!(bank.balance(1, "Vault"), 300.0);
            assert_eq!(bank.balance(2, "Vault"), 180.0);
        }
        other => panic!("expected taxed commit, got {other:?}"),
    }
}
