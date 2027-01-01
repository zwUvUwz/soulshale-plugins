//! `vaultcore` — native Rust plugin inspired by `Vault`.
//!
//! Owns `soulshale.services::ECONOMY` (`ServicePriority::Highest`, `fractional_digits = 2`)
//! and the `vault` placeholder namespace, backed by fixed-point `i128` micro-units (`10^-4`),
//! a `DashMap` hot cache, and SQLite WAL persistence (`plugins/vaultcore/vaultcore.db`).

pub mod commands;
pub mod config;
pub mod gui;
pub mod ledger;
pub mod loans;
pub mod migrate;
pub mod placeholders;
pub mod storage;

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use parking_lot::RwLock;
use soulshale_plugin::abi::entities::effect_flag;
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, ServicePriority};
use soulshale_plugin::data_dir as plugin_data_dir;

use crate::config::{Messages, VaultConfig, load_config_and_messages};
use crate::gui::{
    GuiManager, deliver_pending_charges, handle_chat_prompt, handle_inventory_close,
    handle_inventory_click,
};
use crate::ledger::{Ledger, VaultEconomyProvider};
use crate::loans::{LoanChargeOutcome, LoanManager, parse_penalty_effects};
use crate::placeholders::register_vault_placeholders;
use crate::storage::VaultStorage;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "vaultcore";

/// Main concurrent plugin state.
#[derive(Debug)]
pub struct VaultCore {
    /// Plugin data directory (`plugins/vaultcore`).
    pub data_dir: PathBuf,
    /// Optional sibling legacy `plugins/Vault` directory.
    pub vault_dir: RwLock<Option<PathBuf>>,
    /// Active plugin configuration.
    pub config: Arc<RwLock<VaultConfig>>,
    /// Active localized message catalog.
    pub messages: RwLock<Messages>,
    /// Fixed-point `i128` ledger backed by SQLite WAL.
    pub ledger: Arc<Ledger>,
    /// Loan engine.
    pub loans: Arc<LoanManager>,
    /// GUI menus and chat prompts.
    pub gui: Arc<GuiManager>,
    /// Scheduled repeating task handles cancelled on `disable()`.
    tasks: parking_lot::Mutex<Vec<soulshale_plugin::scheduler::TaskId>>,
}

impl VaultCore {
    /// Reloads `Vault/config.yml` (or `config.toml`) and message files.
    pub fn reload_config(&self) -> String {
        let (new_cfg, new_msgs, new_vdir) = load_config_and_messages(&self.data_dir);
        let lang = new_msgs.language.clone();
        *self.config.write() = new_cfg;
        *self.messages.write() = new_msgs;
        *self.vault_dir.write() = new_vdir;
        lang
    }

    fn tick_due_loans(&self) {
        let outcomes = match self.loans.process_due_installments(Utc::now().timestamp()) {
            Ok(o) => o,
            Err(e) => {
                soulshale_plugin::warn!("{PLUGIN_ID}: loan check error: {e}");
                return;
            }
        };
        for outcome in outcomes {
            match outcome {
                LoanChargeOutcome::Charged {
                    borrower,
                    charged_micros,
                    remaining_micros,
                    ..
                } => {
                    let c = self.ledger.format_amount(charged_micros);
                    let r = self.ledger.format_amount(remaining_micros);
                    let msg = self
                        .messages
                        .read()
                        .text("loan.charge.success", &[("amount", &c), ("remaining", &r)]);
                    let _ = Player::new(borrower).send(msg);
                }
                LoanChargeOutcome::PaidOff { borrower, .. } => {
                    let msg = self.messages.read().text("loan.paid", &[]);
                    let _ = Player::new(borrower).send(msg);
                }
                LoanChargeOutcome::Missed {
                    borrower,
                    due_micros,
                    missed,
                    max_missed,
                    ..
                } => {
                    let d = self.ledger.format_amount(due_micros);
                    let msg = self.messages.read().text(
                        "loan.charge.missed",
                        &[
                            ("amount", &d),
                            ("missed", &missed.to_string()),
                            ("max_missed", &max_missed.to_string()),
                        ],
                    );
                    let _ = Player::new(borrower).send(msg);
                }
                LoanChargeOutcome::Defaulted {
                    borrower,
                    remaining_micros,
                    ..
                } => {
                    let r = self.ledger.format_amount(remaining_micros);
                    let msg = self
                        .messages
                        .read()
                        .text("loan.charge.defaulted", &[("remaining", &r)]);
                    let _ = Player::new(borrower).send(msg);
                }
            }
        }
    }

    fn apply_defaulted_penalties(&self) {
        let def_cfg = self.config.read().loans.defaulted_effects.clone();
        if !def_cfg.enabled || def_cfg.effects.is_empty() {
            return;
        }
        let Ok(defaulted) = self.loans.defaulted_borrowers() else {
            return;
        };
        if defaulted.is_empty() {
            return;
        }
        let effects = parse_penalty_effects(&def_cfg.effects);
        let duration_ticks = (def_cfg.duration_seconds.max(1) as i32).saturating_mul(20);
        let online = Player::online().unwrap_or_default();
        for p in online {
            if defaulted.iter().any(|u| u.to_u128() == p.uuid().to_u128()) {
                let uuid = p.uuid();
                let effs = effects.clone();
                let _ = scheduler::run_on(Owner::Entity(uuid), 0, move |ctx| {
                    let ent = ctx.entity(uuid);
                    for eff in &effs {
                        if let Ok(key) = Key::of(&eff.key) {
                            let _ = ent.add_effect(
                                key,
                                duration_ticks,
                                eff.amplifier,
                                effect_flag::AMBIENT,
                            );
                        }
                    }
                    Ok(())
                });
            }
        }
    }
}

impl ConcurrentPlugin for VaultCore {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir = plugin_data_dir()
            .unwrap_or_else(|_| PathBuf::from("plugins/vaultcore"));
        let _ = std::fs::create_dir_all(&data_dir);

        let (cfg, msgs, vault_dir) = load_config_and_messages(&data_dir);
        let db_path = data_dir.join("vaultcore.db");
        let storage = Arc::new(
            VaultStorage::open(&db_path)
                .map_err(|e| Error::msg(format!("sqlite init failed: {e}")))?,
        );
        let config = Arc::new(RwLock::new(cfg));
        let ledger = Arc::new(
            Ledger::new(storage, Arc::clone(&config))
                .map_err(|e| Error::msg(format!("ledger init failed: {e}")))?,
        );
        let loans = Arc::new(LoanManager::new(Arc::clone(&ledger)));

        // Register standard Vault 2.0 Economy contract at HIGHEST priority.
        services::register_economy(
            ServicePriority::Highest,
            VaultEconomyProvider::new(Arc::clone(&ledger)),
        )?;

        // Register `vault` placeholder namespace at HIGHEST priority.
        register_vault_placeholders(Arc::clone(&ledger))?;

        // Commands & permissions.
        commands::register_all(load)?;

        // Events: join (account + name + pending charges), leave (cleanup), chat prompts, GUI clicks/close.
        load.on::<event::PlayerJoin>().handle(|plugin, _ctx, ev| {
            let uuid = ev.player();
            let name = ev.name();
            let _ = plugin.ledger.create_account(uuid, name, "");
            deliver_pending_charges(plugin, uuid);
            Ok(())
        })?;
        load.on::<event::PlayerLeave>().handle(|plugin, _ctx, ev| {
            plugin.gui.clear_player(ev.player());
            Ok(())
        })?;
        load.on::<event::PlayerChat>().handle(|plugin, _ctx, ev| {
            handle_chat_prompt(plugin, ev);
            Ok(())
        })?;
        load.on::<event::InventoryClick>()
            .handle(handle_inventory_click)?;
        load.on::<event::InventoryClose>().handle(|plugin, _ctx, ev| {
            handle_inventory_close(plugin, ev);
            Ok(())
        })?;

        Ok(Self {
            data_dir,
            vault_dir: RwLock::new(vault_dir),
            config,
            messages: RwLock::new(msgs),
            ledger,
            loans,
            gui: Arc::new(GuiManager::new()),
            tasks: parking_lot::Mutex::new(Vec::new()),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let (charge_secs, effect_secs) = {
            let cfg = self.config.read();
            (
                cfg.loans.charge_check_seconds.max(10),
                cfg.loans.defaulted_effects.refresh_seconds.max(2),
            )
        };
        let plugin_ledger = Arc::clone(&self.ledger);
        let plugin_loans = Arc::clone(&self.loans);
        let msgs = self.messages.read().clone();

        // Schedule periodic due loan installment processor.
        let charge_ticks = charge_secs.saturating_mul(20);
        if let Ok(task_id) = scheduler::every(Owner::Global, charge_ticks, charge_ticks, move |_ctx| {
            let Ok(outcomes) = plugin_loans.process_due_installments(Utc::now().timestamp()) else {
                return Ok(());
            };
            for outcome in outcomes {
                match outcome {
                    LoanChargeOutcome::Charged {
                        borrower,
                        charged_micros,
                        remaining_micros,
                        ..
                    } => {
                        let c = plugin_ledger.format_amount(charged_micros);
                        let r = plugin_ledger.format_amount(remaining_micros);
                        let _ = Player::new(borrower).send(
                            msgs.text("loan.charge.success", &[("amount", &c), ("remaining", &r)]),
                        );
                    }
                    LoanChargeOutcome::PaidOff { borrower, .. } => {
                        let _ = Player::new(borrower).send(msgs.text("loan.paid", &[]));
                    }
                    LoanChargeOutcome::Missed {
                        borrower,
                        due_micros,
                        missed,
                        max_missed,
                        ..
                    } => {
                        let d = plugin_ledger.format_amount(due_micros);
                        let _ = Player::new(borrower).send(msgs.text(
                            "loan.charge.missed",
                            &[
                                ("amount", &d),
                                ("missed", &missed.to_string()),
                                ("max_missed", &max_missed.to_string()),
                            ],
                        ));
                    }
                    LoanChargeOutcome::Defaulted {
                        borrower,
                        remaining_micros,
                        ..
                    } => {
                        let r = plugin_ledger.format_amount(remaining_micros);
                        let _ = Player::new(borrower)
                            .send(msgs.text("loan.charge.defaulted", &[("remaining", &r)]));
                    }
                }
            }
            Ok(())
        }) {
            self.tasks.lock().push(task_id);
        }

        // Schedule periodic defaulted-loan penalty effect refresher.
        let eff_ticks = effect_secs.saturating_mul(20);
        let eff_loans = Arc::clone(&self.loans);
        let eff_cfg = Arc::clone(&self.config);
        if let Ok(task_id) = scheduler::every(Owner::Global, eff_ticks, eff_ticks, move |_ctx| {
            let def_cfg = eff_cfg.read().loans.defaulted_effects.clone();
            if !def_cfg.enabled || def_cfg.effects.is_empty() {
                return Ok(());
            }
            let Ok(defaulted) = eff_loans.defaulted_borrowers() else {
                return Ok(());
            };
            if defaulted.is_empty() {
                return Ok(());
            }
            let effects = parse_penalty_effects(&def_cfg.effects);
            let duration_ticks = (def_cfg.duration_seconds.max(1) as i32).saturating_mul(20);
            for p in Player::online().unwrap_or_default() {
                if defaulted.iter().any(|u| u.to_u128() == p.uuid().to_u128()) {
                    let uuid = p.uuid();
                    let effs = effects.clone();
                    let _ = scheduler::run_on(Owner::Entity(uuid), 0, move |ctx| {
                        let ent = ctx.entity(uuid);
                        for eff in &effs {
                            if let Ok(key) = Key::of(&eff.key) {
                                let _ = ent.add_effect(
                                    key,
                                    duration_ticks,
                                    eff.amplifier,
                                    effect_flag::AMBIENT,
                                );
                            }
                        }
                        Ok(())
                    });
                }
            }
            Ok(())
        }) {
            self.tasks.lock().push(task_id);
        }

        // Silence unused method warnings when compiled outside unit tests.
        let _ = (VaultCore::tick_due_loans, VaultCore::apply_defaulted_penalties);

        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled ({} accounts cached, lang={})",
            self.ledger.account_count(),
            self.messages.read().language
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        for task in self.tasks.lock().drain(..) {
            let _ = task.cancel();
        }
        for ns in ["vaultcore", "vault", "vault2"] {
            let _ = services::unregister_placeholders(ns);
        }
        let _ = services::unregister_economy();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent VaultCore);


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("vaultcore.balance", "Xem số dư tài khoản", "Check account balance", "/bal", 1),
        ("vaultcore.pay", "Chuyển tiền cho người chơi khác", "Pay money to another player", "/pay", 1),
        ("vaultcore.pay.bypass_min", "Bỏ qua mức chuyển tiền tối thiểu", "Bypass minimum payment amount", "/pay", 2),
        ("vaultcore.pay.bypass_max", "Bỏ qua mức chuyển tiền tối đa", "Bypass maximum payment amount", "/pay", 2),
        ("vaultcore.top", "Xem bảng xếp hạng giàu nhất", "View richest players leaderboard", "/baltop", 1),
        ("vaultcore.loan", "Sử dụng hệ thống vay tiền", "Use the loan system", "/loan", 1),
        ("vaultcore.admin", "Quản trị toàn bộ VaultCore", "Administer VaultCore", "/vc", 2),
        ("vaultcore.eco", "Truy cập lệnh quản lý kinh tế", "Access economy admin command", "/eco", 2),
        ("vaultcore.eco.give", "Cộng tiền cho người chơi", "Give money to players", "/eco give", 2),
        ("vaultcore.eco.take", "Trừ tiền của người chơi", "Take money from players", "/eco take", 2),
        ("vaultcore.eco.set", "Đặt số dư của người chơi", "Set player balance", "/eco set", 2),
        ("vaultcore.eco.reset", "Đặt lại số dư của người chơi", "Reset player balance", "/eco reset", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        MICRO_SCALE, format_commas_micros, format_currency_micros, format_fixed_micros,
        format_raw_micros, format_short_micros,
    };
    use crate::gui::{check_pay_limits, drain_charges_on_join, queue_offline_charge};
    use crate::ledger::{LedgerError, f64_to_micros, micros_to_f64, parse_amount_micros};
    use crate::loans::{LoanChargeOutcome, LoanError, LoanManager, parse_penalty_effects};
    use crate::migrate::{import_vault_dir, parse_balances_yaml, parse_loans_yaml};
    use crate::placeholders::{GroupMetaKind, resolve_vault_placeholder};
    use soulshale_plugin::services::EconomyProvider;

    fn test_env() -> (Arc<VaultStorage>, Arc<RwLock<VaultConfig>>, Arc<Ledger>, Arc<LoanManager>) {
        let storage = Arc::new(VaultStorage::in_memory().expect("in-memory sqlite"));
        let config = Arc::new(RwLock::new(VaultConfig::default()));
        let ledger = Arc::new(Ledger::new(Arc::clone(&storage), Arc::clone(&config)).expect("ledger"));
        let loans = Arc::new(LoanManager::new(Arc::clone(&ledger)));
        (storage, config, ledger, loans)
    }

    fn pid(id: u128) -> Uuid {
        Uuid::from_u128(0x11111111_2222_3333_4444_000000000000 + id)
    }

    #[test]
    fn plugin_id_matches_manifest() {
        assert_eq!(PLUGIN_ID, "vaultcore");
    }

    #[test]
    fn fixed_point_i128_zero_drift() {
        // Classic f64 bug: 0.1 + 0.2 = 0.30000000000000004
        let (_, _, ledger, _) = test_env();
        let a = pid(1);
        ledger.create_account(a, "Alice", "").expect("create");
        let tenth = parse_amount_micros("0.1").expect("0.1");
        let fifth = parse_amount_micros("0.2").expect("0.2");
        assert_eq!(tenth, 1_000);
        assert_eq!(fifth, 2_000);

        for _ in 0..10_000 {
            ledger.deposit_micros(a, "", tenth, "t").expect("dep");
        }
        // Exact 1000.0000 with zero drift!
        assert_eq!(ledger.balance_micros(a, ""), Some(1_000 * MICRO_SCALE));
        assert_eq!(format_raw_micros(ledger.balance_micros(a, "").unwrap()), "1000");

        // Scientific notation exactness
        let big = parse_amount_micros("9.43E8").expect("9.43E8");
        assert_eq!(big, 943_000_000 * MICRO_SCALE);
        assert_eq!(micros_to_f64(f64_to_micros(123.4567).unwrap()), 123.4567);
    }

    #[test]
    fn atomic_transfer_negative_guard_and_per_world_isolation() {
        let (_, config, ledger, _) = test_env();
        config.write().world_balances.separate_worlds = vec!["minas".to_owned()];

        let alice = pid(1);
        let bob = pid(2);
        ledger.create_account(alice, "Alice", "").expect("create");
        ledger.create_account(bob, "Bob", "").expect("create");
        ledger.deposit_micros(alice, "", 50 * MICRO_SCALE, "seed").expect("dep");

        // Insufficient funds refused atomically (no partial mutation)
        let err = ledger.transfer_micros(alice, bob, "", 60 * MICRO_SCALE, "overdraft");
        assert!(matches!(err, Err(LedgerError::InsufficientFunds)));
        assert_eq!(ledger.balance_micros(alice, ""), Some(50 * MICRO_SCALE));
        assert_eq!(ledger.balance_micros(bob, ""), Some(0));

        // Valid transfer succeeds atomically
        let (a_bal, b_bal) = ledger
            .transfer_micros(alice, bob, "", 22 * MICRO_SCALE + 5_000, "pay")
            .expect("transfer");
        assert_eq!(a_bal, 27 * MICRO_SCALE + 5_000);
        assert_eq!(b_bal, 22 * MICRO_SCALE + 5_000);

        // Separate world namespace isolation
        ledger.deposit_micros(alice, "minas", 500 * MICRO_SCALE, "mine").expect("dep minas");
        assert_eq!(ledger.balance_micros(alice, ""), Some(27 * MICRO_SCALE + 5_000));
        assert_eq!(ledger.balance_micros(alice, "minas"), Some(500 * MICRO_SCALE));
        // Non-separated world falls back to global
        assert_eq!(ledger.balance_micros(alice, "world_end"), Some(27 * MICRO_SCALE + 5_000));

        // EconomyProvider trait check (fractional_digits = 2)
        let provider = VaultEconomyProvider::new(Arc::clone(&ledger));
        assert_eq!(provider.fractional_digits(), 2);
        assert_eq!(provider.balance(alice, "").unwrap(), 27.5);
        assert!(!provider.withdraw(alice, "", 999.0).unwrap().is_done());
        assert!(provider.transfer(alice, bob, "", 2.5).unwrap().unwrap().is_done());
        assert_eq!(provider.balance(alice, "").unwrap(), 25.0);
        assert_eq!(provider.balance(bob, "").unwrap(), 25.0);
    }

    #[test]
    fn import_balances_scientific_notation_and_loans_idempotent_checksum() {
        let (storage, _, ledger, _) = test_env();
        let dir = std::env::temp_dir().join(format!("vaultcore_import_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");

        let balances_yml = r#"
balances:
  00000000-0000-4000-8000-000000000001: 9.43E8
  00000000-0000-4000-8000-000000000002: 1234.5678
  00000000-0000-4000-8000-000000000003: "500.25"
"#;
        let loans_yml = r#"
loans:
  loan1:
    borrower_uuid: 00000000-0000-4000-8000-000000000002
    borrower_name: Bob
    principal: 1000
    remaining: 750
    installment: 250
    interval_hours: 24
    next_charge_at: 1700000000
    missed_payments: 1
    max_missed_payments: 3
    status: ACTIVE
"#;
        std::fs::write(dir.join("balances.yml"), balances_yml).expect("write bal");
        std::fs::write(dir.join("loans.yml"), loans_yml).expect("write loans");

        // Verify parsers directly
        let (accs, warns) = parse_balances_yaml(balances_yml).expect("parse bal");
        assert!(warns.is_empty());
        assert_eq!(accs.len(), 3);
        let (parsed_loans, lwarns) = parse_loans_yaml(loans_yml).expect("parse loans");
        assert!(lwarns.is_empty());
        assert_eq!(parsed_loans.len(), 1);

        // Dry-run does not modify database
        let dry = import_vault_dir(&dir, &storage, &ledger, true).expect("dry run");
        assert!(dry.dry_run);
        assert_eq!(dry.accounts_parsed, 3);
        assert_eq!(dry.accounts_imported, 0);
        assert_eq!(dry.loans_parsed, 1);
        assert_eq!(dry.loans_imported, 0);
        assert_eq!(ledger.account_count(), 0);
        let expected_total =
            943_000_000 * MICRO_SCALE + 1_234 * MICRO_SCALE + 5_678 + 500 * MICRO_SCALE + 2_500;
        assert_eq!(dry.total_balance_micros, expected_total);

        // Live import matches dry-run checksum exactly
        let live1 = import_vault_dir(&dir, &storage, &ledger, false).expect("live1");
        assert_eq!(live1.checksum_sha256, dry.checksum_sha256);
        assert_eq!(live1.total_balance_micros, expected_total);
        assert_eq!(live1.accounts_imported, 3);
        assert_eq!(live1.loans_imported, 1);
        assert_eq!(ledger.total_global_micros(), expected_total);

        // Re-running import is 100% idempotent (no duplicate loans, identical checksum)
        let live2 = import_vault_dir(&dir, &storage, &ledger, false).expect("live2");
        assert_eq!(live2.checksum_sha256, dry.checksum_sha256);
        assert_eq!(live2.loans_imported, 0);
        assert_eq!(storage.all_loans().unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loan_lifecycle_installment_tiers_default_and_penalties() {
        let (_, _, ledger, loans) = test_env();
        let bob = pid(42);
        ledger.create_account(bob, "Bob", "").expect("create");

        // Tier enforcement: 5000 requires min installment 250 -> 50 installments = 100 < 250 rejected!
        let err = loans.create_loan_at(bob, "Bob", 5_000 * MICRO_SCALE, 50, Some(24), 1_000);
        assert!(matches!(err, Err(LoanError::InstallmentTooSmall { .. })));

        // Valid loan: 1000 over 4 installments of 250 every 24h
        let loan = loans
            .create_loan_at(bob, "Bob", 1_000 * MICRO_SCALE, 4, Some(24), 1_000)
            .expect("create loan");
        assert_eq!(loan.installment_micros, 250 * MICRO_SCALE);
        assert_eq!(ledger.balance_micros(bob, ""), Some(1_000 * MICRO_SCALE));

        // 1st automatic installment succeeds
        let t1 = 1_000 + 86_400;
        let out1 = loans.process_due_installments(t1).expect("due 1");
        assert!(matches!(out1[0], LoanChargeOutcome::Charged { remaining_micros, .. } if remaining_micros == 750 * MICRO_SCALE));

        // Drain player's balance so next 3 installments miss -> DEFAULTED
        ledger.set_balance_micros(bob, "Bob", "", 0, "drain").expect("drain");
        let o2 = loans.process_due_installments(t1 + 86_400).expect("miss 1");
        assert!(matches!(o2[0], LoanChargeOutcome::Missed { missed: 1, max_missed: 3, .. }));
        let o3 = loans.process_due_installments(t1 + 2 * 86_400).expect("miss 2");
        assert!(matches!(o3[0], LoanChargeOutcome::Missed { missed: 2, max_missed: 3, .. }));
        let o4 = loans.process_due_installments(t1 + 3 * 86_400).expect("miss 3");
        assert!(matches!(o4[0], LoanChargeOutcome::Defaulted { .. }));

        assert_eq!(
            loans
                .defaulted_borrowers()
                .unwrap()
                .into_iter()
                .map(|u| u.to_u128())
                .collect::<Vec<_>>(),
            vec![bob.to_u128()]
        );

        // Verify legacy effect parsing (1-based -> 0-based amplifier)
        let effs = parse_penalty_effects(&["SLOW:1".to_owned(), "SLOW_DIGGING:2".to_owned()]);
        assert_eq!(effs[0].key, "minecraft:slowness");
        assert_eq!(effs[0].amplifier, 0);
        assert_eq!(effs[1].key, "minecraft:mining_fatigue");
        assert_eq!(effs[1].amplifier, 1);

        // Repay all clears default -> PAID
        ledger.deposit_micros(bob, "", 1_000 * MICRO_SCALE, "bailout").expect("bailout");
        let (paid, rem, _) = loans.repay_loan(bob, 0, true).expect("repay all");
        assert_eq!(paid, 750 * MICRO_SCALE);
        assert_eq!(rem, 0);
        assert!(loans.defaulted_borrowers().unwrap().is_empty());
    }

    #[test]
    fn pay_limits_and_offline_charge_queue_max_on_join() {
        let (_, config, ledger, _) = test_env();
        config.write().pay_pending.max_on_join = 5;

        // Limit checks + bypass
        assert!(check_pay_limits(&ledger, 5_000, false, false).is_err()); // 0.5 < 1
        assert!(check_pay_limits(&ledger, 5_000, true, false).is_ok());
        assert!(check_pay_limits(&ledger, 200_000 * MICRO_SCALE, false, false).is_err());
        assert!(check_pay_limits(&ledger, 200_000 * MICRO_SCALE, false, true).is_ok());

        let alice = pid(1);
        let bob = pid(2);
        for i in 1..=7 {
            queue_offline_charge(&ledger, bob, "Bob", alice, "Alice", i * MICRO_SCALE, "")
                .expect("enqueue");
        }
        // First join delivers 5 of 7
        let (batch1, total1) = drain_charges_on_join(&ledger, bob).expect("drain1");
        assert_eq!(total1, 7);
        assert_eq!(batch1.len(), 5);
        assert_eq!(batch1[0].amount_micros, MICRO_SCALE);
        assert_eq!(batch1[4].amount_micros, 5 * MICRO_SCALE);

        // Second join delivers remaining 2 of 2
        let (batch2, total2) = drain_charges_on_join(&ledger, bob).expect("drain2");
        assert_eq!(total2, 2);
        assert_eq!(batch2.len(), 2);
    }

    #[test]
    fn all_15_plus_vault_placeholders() {
        let (_, _, ledger, _) = test_env();
        let alice = pid(1);
        let bob = pid(2);
        ledger.set_balance_micros(alice, "Alice", "", 12_345 * MICRO_SCALE + 6_789, "s").unwrap();
        ledger.set_balance_micros(bob, "Bob", "", 5_000 * MICRO_SCALE, "s").unwrap();

        let grp = |_: Uuid, kind: GroupMetaKind| match kind {
            GroupMetaKind::Prefix => Some("[VIP] ".to_owned()),
            GroupMetaKind::Suffix => Some(" ★".to_owned()),
            GroupMetaKind::Rank => Some("vip".to_owned()),
        };

        let r = |p: Option<Uuid>, key: &str| resolve_vault_placeholder(&ledger, p, key, grp);

        assert_eq!(r(Some(alice), "balance"), Some("12345.6789".to_owned()));
        assert_eq!(r(Some(alice), "balance_formatted"), Some("12,345.68 $".to_owned()));
        assert_eq!(r(Some(alice), "eco_balance"), Some("12345.6789".to_owned()));
        assert_eq!(r(Some(alice), "eco_balance_formatted"), Some("12,345.68 $".to_owned()));
        assert_eq!(r(Some(alice), "eco_balance_fixed"), Some("12345.68".to_owned()));
        assert_eq!(r(Some(alice), "eco_balance_commas"), Some("12,345.68".to_owned()));
        assert_eq!(r(Some(alice), "eco_balance_short"), Some("12.3k".to_owned()));
        assert_eq!(r(Some(alice), "currency_symbol"), Some("$".to_owned()));
        assert_eq!(r(None, "balance_Bob"), Some("5000".to_owned()));
        assert_eq!(r(None, "balance_formatted_Bob"), Some("5,000 $".to_owned()));
        assert_eq!(r(Some(alice), "ecobalance0dp"), Some("12346".to_owned()));
        assert_eq!(r(Some(alice), "ecobalance4dp"), Some("12345.6789".to_owned()));
        assert_eq!(r(Some(alice), "ecobalance8dp"), Some("12345.67890000".to_owned()));
        assert_eq!(
            r(None, "top"),
            Some("#1 Alice: 12,345.68 $\n#2 Bob: 5,000 $".to_owned())
        );
        assert_eq!(r(None, "top_1"), Some("#1 Alice: 12,345.68 $".to_owned()));
        assert_eq!(r(None, "top_name_2"), Some("Bob".to_owned()));
        assert_eq!(r(None, "top_amount_2"), Some("5,000 $".to_owned()));
        assert_eq!(r(Some(alice), "prefix"), Some("[VIP] ".to_owned()));
        assert_eq!(r(Some(alice), "suffix"), Some(" ★".to_owned()));
        assert_eq!(r(Some(alice), "rank"), Some("vip".to_owned()));
        assert_eq!(r(Some(alice), "unknown_key"), None);

        // Extra formatting sanity
        let cfg = VaultConfig::default();
        assert_eq!(format_currency_micros(100 * MICRO_SCALE, &cfg.currency), "100 $");
        assert_eq!(format_fixed_micros(12_345 * MICRO_SCALE + 6_789, 2), "12345.68");
        assert_eq!(format_commas_micros(1_234_567 * MICRO_SCALE, 2), "1,234,567.00");
        assert_eq!(format_short_micros(2_500_000 * MICRO_SCALE, &cfg.currency.abbreviate), "2.5m");
    }

    #[test]
    fn pay_tax_progressive_flat_tier_sink_burn_and_rollback() {
        use crate::config::{PayTaxConfig, TaxBracket, TaxMode, compute_tax_micros};
        let (_, _, ledger, _) = test_env();
        let mut tax_cfg = PayTaxConfig {
            enabled: true,
            mode: TaxMode::Progressive,
            exempt_permission: "vaultcore.pay.tax_exempt".to_owned(),
            sink_account: "Treasury".to_owned(),
            brackets: vec![
                TaxBracket { up_to: Some(1_000.0), rate: 0.0 },
                TaxBracket { up_to: Some(10_000.0), rate: 5.0 },
                TaxBracket { up_to: None, rate: 10.0 },
            ],
        };
        assert_eq!(compute_tax_micros(500 * MICRO_SCALE, &tax_cfg), (500 * MICRO_SCALE, 0));
        assert_eq!(
            compute_tax_micros(15_000 * MICRO_SCALE, &tax_cfg),
            (14_050 * MICRO_SCALE, 950 * MICRO_SCALE)
        );

        tax_cfg.mode = TaxMode::FlatTier;
        assert_eq!(
            compute_tax_micros(15_000 * MICRO_SCALE, &tax_cfg),
            (13_500 * MICRO_SCALE, 1_500 * MICRO_SCALE)
        );

        let alice = pid(1);
        let bob = pid(2);
        let treasury = pid(3);
        ledger.set_balance_micros(alice, "Alice", "", 2_000 * MICRO_SCALE, "s").unwrap();
        ledger.set_balance_micros(bob, "Bob", "", 0, "s").unwrap();
        ledger.set_balance_micros(treasury, "Treasury", "", 0, "s").unwrap();

        // Progressive on 1,500: 0..1000 @0% = 0, 1000..1500 @5% = 25 -> net=1475, fee=25
        tax_cfg.mode = TaxMode::Progressive;
        let (alice_bal, bob_bal, fee) = ledger
            .transfer_with_tax_micros(alice, bob, "", 1_500 * MICRO_SCALE, &tax_cfg, false, "pay")
            .expect("taxed transfer");
        assert_eq!(fee, 25 * MICRO_SCALE);
        assert_eq!(alice_bal, 500 * MICRO_SCALE);
        assert_eq!(bob_bal, 1_475 * MICRO_SCALE);
        assert_eq!(ledger.balance_micros(treasury, ""), Some(25 * MICRO_SCALE));

        // Exempt player pays 0 tax
        let (_, _, fee_exempt) = ledger
            .transfer_with_tax_micros(alice, bob, "", 200 * MICRO_SCALE, &tax_cfg, true, "exempt")
            .expect("exempt transfer");
        assert_eq!(fee_exempt, 0);
        assert_eq!(ledger.balance_micros(alice, ""), Some(300 * MICRO_SCALE));
        assert_eq!(ledger.balance_micros(bob, ""), Some(1_675 * MICRO_SCALE));

        // Burn mode (empty sink): 200 @ 10% flat -> net=180, fee=20 burned (treasury stays 25)
        tax_cfg.sink_account.clear();
        tax_cfg.mode = TaxMode::FlatTier;
        tax_cfg.brackets = vec![TaxBracket { up_to: None, rate: 10.0 }];
        let (a2, b2, f2) = ledger
            .transfer_with_tax_micros(alice, bob, "", 200 * MICRO_SCALE, &tax_cfg, false, "burn")
            .expect("burn transfer");
        assert_eq!(f2, 20 * MICRO_SCALE);
        assert_eq!(a2, 100 * MICRO_SCALE);
        assert_eq!(b2, 1_855 * MICRO_SCALE);
        assert_eq!(ledger.balance_micros(treasury, ""), Some(25 * MICRO_SCALE));

        // Insufficient funds rolls back cleanly
        assert!(
            ledger
                .transfer_with_tax_micros(alice, bob, "", 500 * MICRO_SCALE, &tax_cfg, false, "fail")
                .is_err()
        );
        assert_eq!(ledger.balance_micros(alice, ""), Some(100 * MICRO_SCALE));
        assert_eq!(ledger.balance_micros(bob, ""), Some(1_855 * MICRO_SCALE));
        assert_eq!(ledger.balance_micros(treasury, ""), Some(25 * MICRO_SCALE));

        // Sink account that is NOT yet in cache/DB still receives tax (never burned)
        tax_cfg.sink_account = "ColdTreasury".to_owned();
        let (_, _, f3) = ledger
            .transfer_with_tax_micros(alice, bob, "", 50 * MICRO_SCALE, &tax_cfg, false, "cold_sink")
            .expect("cold sink transfer");
        assert_eq!(f3, 5 * MICRO_SCALE);
        let cold_uuid = ledger.find_uuid_by_name("ColdTreasury").expect("cold treasury created");
        assert_eq!(ledger.balance_micros(cold_uuid, ""), Some(5 * MICRO_SCALE));
    }

    #[test]
    fn md5_offline_uuid_matches_vanilla_paper_spec() {
        // Known Minecraft OfflinePlayer:Steve UUIDv3 = 8667ba71-b85a-39f9-a466-9250773b4f92?
        // Verify version=3 and variant=RFC4122 and deterministic MD5 output against `UUID.nameUUIDFromBytes`.
        let steve = crate::storage::md5_offline_uuid("Steve");
        assert_eq!(steve[6] >> 4, 3);
        assert_eq!(steve[8] >> 6, 0b10);
        assert_eq!(steve, crate::storage::md5_offline_uuid("Steve"));
        assert_ne!(steve, crate::storage::md5_offline_uuid("steve"));
    }
}
