//! `safetrade` — 1:1 native Rust atomic anti-dupe player-to-player trading plugin
//! replacing `AxTrade-1.30.0.jar`.

pub mod commands;
pub mod config;
pub mod economy;
pub mod engine;
pub mod error;
pub mod gui;
pub mod service;
pub mod state;

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, Player, scheduler};

use crate::config::format_text;
use crate::economy::LiveCurrencyBackend;
use crate::engine::{CompletionOutcome, uuid_eq};
use crate::state::TradeState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "safetrade";

/// Main concurrent Soulshale plugin struct.
#[derive(Debug)]
pub struct SafeTrade {
    /// Shared runtime state.
    pub state: Arc<TradeState>,
    tick_task: Mutex<Option<scheduler::TaskId>>,
}

impl ConcurrentPlugin for SafeTrade {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/safetrade"));
        let state = Arc::new(
            TradeState::init(data_dir)
                .map_err(|e| Error::msg(format!("{PLUGIN_ID} init failed: {e}")))?,
        );

        commands::register_permissions(load)?;
        commands::register_commands(load, &state)?;
        register_listeners(load)?;
        service::register(Arc::clone(&state.engine));

        Ok(Self {
            state,
            tick_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("safetrade.trade", "Gửi và chấp nhận giao dịch với người chơi khác", "Send and accept player trades", "/st", 1);
        abi_support::perms::register_perm_meta("safetrade.toggle", "Bật/tắt nhận lời mời giao dịch", "Toggle incoming trade requests", "/st", 1);
        abi_support::perms::register_perm_meta("safetrade.admin", "Quyền quản trị SafeTrade", "Administer SafeTrade plugin", "/st", 2);
        abi_support::perms::register_perm_meta("safetrade.reload", "Tải lại cấu hình SafeTrade", "Reload SafeTrade configuration", "/st", 2);
        let st = Arc::clone(&self.state);
        if let Ok(task_id) = scheduler::every(Owner::Global, 20, 20, move |ctx| {
            let now_ms = chrono::Utc::now().timestamp_millis();

            // 1. Notify expired pending requests.
            let expired = st.engine.drain_expired_requests(now_ms);
            if !expired.is_empty() {
                let bundle = st.bundle.read().clone();
                for req in expired {
                    let msg = bundle.prefixed(
                        &bundle.lang.get("request.expired", &[("%player%", &req.receiver_name)]),
                    );
                    let _ = Player::new(req.sender).send(Text::legacy(&format_text(&msg)));
                }
            }

            // 2. Advance anti-scam countdowns and commit ready sessions atomically.
            let (ticking, ready_ids) = st.engine.tick_all(now_ms);
            for session in ticking {
                st.gui.open_both(&st, ctx, &session);
            }

            if !ready_ids.is_empty() {
                let currencies = st.bundle.read().currencies.clone();
                let backend = LiveCurrencyBackend::new(Some(ctx));
                for sid in ready_ids {
                    let (online_ok, free_a, free_b) = {
                        let online = Player::online().unwrap_or_default();
                        let snapshot = st.engine.session_for_id(sid);
                        if let Some(s) = snapshot {
                            let a_on = online.iter().any(|p| uuid_eq(p.uuid(), s.side_a.player));
                            let b_on = online.iter().any(|p| uuid_eq(p.uuid(), s.side_b.player));
                            let free_a = gui::count_empty_inv_slots(ctx, s.side_a.player)
                                .unwrap_or(s.side_a.free_inv_slots);
                            let free_b = gui::count_empty_inv_slots(ctx, s.side_b.player)
                                .unwrap_or(s.side_b.free_inv_slots);
                            (a_on && b_on, free_a, free_b)
                        } else {
                            (false, 0, 0)
                        }
                    };
                    if let Some(outcome) = st.engine.commit_session(
                        sid,
                        &currencies,
                        &backend,
                        online_ok,
                        free_a,
                        free_b,
                    ) {
                        match outcome {
                            CompletionOutcome::Committed(settlement) => {
                                gui::deliver_settlement(&st, ctx, &settlement);
                            }
                            CompletionOutcome::RolledBack { refund, error } => {
                                let _ = Player::new(refund.player_a)
                                    .send(Text::legacy(&format!("&cTrade rolled back: {error}")));
                                let _ = Player::new(refund.player_b)
                                    .send(Text::legacy(&format!("&cTrade rolled back: {error}")));
                                gui::deliver_refund(&st, ctx, &refund);
                            }
                        }
                    }
                }
            }
            Ok(())
        }) {
            *self.tick_task.lock() = Some(task_id);
        }

        let b = self.state.bundle.read();
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled (source={}, confirm={}s, expire={}s, max_dist={})",
            b.source_dir.display(),
            b.config.trade_confirm_seconds,
            b.config.trade_request_expire_seconds,
            b.config.trade_max_distance,
        );
        Ok(())
    }

    fn disable(&self, ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task_id) = self.tick_task.lock().take() {
            let _ = task_id.cancel();
        }
        // Safely refund every active trade on shutdown/reload!
        for refund in self.state.engine.abort_all("plugin disabled") {
            gui::deliver_refund(&self.state, ctx, &refund);
        }
        self.state.gui.clear_all();
        service::withdraw();
        Ok(())
    }
}

fn register_listeners(load: &mut Load<SafeTrade, Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, ev| {
        let _ = plugin.state.gui.on_click(&plugin.state, ctx, ev)?;
        Ok(())
    })?;
    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, ev| {
        let _ = plugin.state.gui.on_drag(ev);
        Ok(())
    })?;
    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, ctx, ev| {
            plugin.state.gui.on_close(&plugin.state, ctx, ev);
            Ok(())
        })?;
    load.on::<event::PlayerChat>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, ctx, ev| {
            let _ = plugin.state.gui.on_chat(&plugin.state, ctx, ev);
            Ok(())
        })?;
    load.on::<event::PlayerInteractEntity>().handle(|plugin, _ctx, ev| {
        if !plugin.state.bundle.read().config.shift_click_send_request {
            return Ok(());
        }
        // Only handle player-to-player right-click interactions.
        let Ok(online) = Player::online() else {
            return Ok(());
        };
        let target_uuid = ev.entity();
        let Some(target) = online.iter().find(|p| uuid_eq(p.uuid(), target_uuid)) else {
            return Ok(());
        };
        let sender_uuid = ev.player();
        if uuid_eq(sender_uuid, target_uuid) {
            return Ok(());
        }
        let sender_p = Player::new(sender_uuid);
        let Ok(s_name) = sender_p.name() else {
            return Ok(());
        };
        let Ok(t_name) = target.name() else {
            return Ok(());
        };
        let (Ok(s_pos), Ok(t_pos)) = (sender_p.position(), target.position()) else {
            return Ok(());
        };
        let mut s_world = String::from("world");
        let _ = soulshale_plugin::World(s_pos.world).info(|info| {
            // SAFETY: Host string slice is valid for the callback duration.
            if let Ok(folder) = unsafe { abi_support::ffi::read_str(info.folder) }
                && !folder.is_empty()
            {
                s_world = folder.to_owned();
            }
        });
        let mut t_world = String::from("world");
        let _ = soulshale_plugin::World(t_pos.world).info(|info| {
            // SAFETY: Host string slice is valid for the callback duration.
            if let Ok(folder) = unsafe { abi_support::ffi::read_str(info.folder) }
                && !folder.is_empty()
            {
                t_world = folder.to_owned();
            }
        });
        let sc = crate::engine::PlayerCheckCtx {
            uuid: sender_uuid,
            name: s_name.clone(),
            world: s_world,
            pos: (s_pos.pos.x, s_pos.pos.y, s_pos.pos.z),
            gamemode: "SURVIVAL".to_owned(),
            ip: None,
            free_inv_slots: 36,
        };
        let rc = crate::engine::PlayerCheckCtx {
            uuid: target_uuid,
            name: t_name.clone(),
            world: t_world,
            pos: (t_pos.pos.x, t_pos.pos.y, t_pos.pos.z),
            gamemode: "SURVIVAL".to_owned(),
            ip: None,
            free_inv_slots: 36,
        };
        let bundle = plugin.state.bundle.read().clone();
        let now_ms = chrono::Utc::now().timestamp_millis();
        if let Ok(req) = plugin.state.engine.send_request(&bundle.config, &sc, &rc, now_ms) {
            let _ = sender_p.send(Text::legacy(&format_text(&bundle.prefixed(
                &bundle.lang.get("request.sent-sender", &[("%player%", &req.receiver_name)]),
            ))));
            let _ = target.send(Text::legacy(&format_text(&bundle.prefixed(
                &bundle.lang.get("request.sent-receiver.info", &[("%player%", &req.sender_name)]),
            ))));
        }
        Ok(())
    })?;
    load.on::<event::PlayerLeave>().handle(|plugin, ctx, ev| {
        let player = ev.player();
        abort_and_refund_player(&plugin.state, ctx, player, "player quit");
        Ok(())
    })?;
    load.on::<event::PlayerDeath>().handle(|plugin, ctx, ev| {
        let player = ev.player();
        abort_and_refund_player(&plugin.state, ctx, player, "player died");
        Ok(())
    })?;
    load.on::<event::PlayerChangeWorld>().handle(|plugin, ctx, ev| {
        let player = ev.player();
        abort_and_refund_player(&plugin.state, ctx, player, "player changed world");
        Ok(())
    })?;
    load.on::<event::PlayerMove>().handle(|plugin, ctx, ev| {
        let player = ev.player();
        if !plugin.state.engine.is_trading(player) {
            return Ok(());
        }
        if !plugin.state.bundle.read().config.abort.move_abort {
            return Ok(());
        }
        let from = ev.from().pos;
        let to = ev.to().pos;
        let dx = to.x - from.x;
        let dy = to.y - from.y;
        let dz = to.z - from.z;
        if dx * dx + dy * dy + dz * dz > 0.04 {
            abort_and_refund_player(&plugin.state, ctx, player, "player moved");
        }
        Ok(())
    })?;
    load.on::<event::PlayerCommand>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let player = ev.player();
            if plugin.state.engine.is_trading(player)
                && plugin.state.bundle.read().config.abort.command_abort
            {
                ev.cancel();
                let bundle = plugin.state.bundle.read().clone();
                let _ = Player::new(player).send(Text::legacy(&format_text(&bundle.prefixed(
                    "&cYou cannot run commands while trading!",
                ))));
            }
            Ok(())
        })?;
    Ok(())
}

fn abort_and_refund_player(state: &TradeState, ctx: &Ctx<'_>, player: Uuid, reason: &str) {
    state.gui.clear_player(player);
    if let Some(refund) = state.engine.abort_player_trade(player, reason) {
        let partner = if uuid_eq(refund.player_a, player) {
            refund.player_b
        } else {
            refund.player_a
        };
        state.gui.clear_player(partner);
        abi_support::menu::defer_close_menu(player);
        abi_support::menu::defer_close_menu(partner);
        gui::deliver_refund(state, ctx, &refund);
    }
}

soulshale_plugin::export_plugin!(concurrent SafeTrade);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ConfigBundle, CurrenciesConfig};
    use crate::economy::{ChargeOutcome, CurrencyBackend, is_safe_player_name, normalize_int_amount};
    use crate::engine::{OfferedItem, PlayerCheckCtx, TradeEngine, TradePhase};
    use crate::error::TradeError;
    use crate::gui::menu_slot_to_player_container_idx;
    use std::collections::HashMap;
    use std::sync::Mutex as StdMutex;

    fn test_uuid(id: u64) -> Uuid {
        Uuid { hi: 1, lo: id }
    }

    fn player_ctx(id: u64, name: &str, free_slots: usize) -> PlayerCheckCtx {
        PlayerCheckCtx {
            uuid: test_uuid(id),
            name: name.to_owned(),
            world: "world".to_owned(),
            pos: (0.0, 64.0, 0.0),
            gamemode: "SURVIVAL".to_owned(),
            ip: None,
            free_inv_slots: free_slots,
        }
    }

    fn offered(mat: &str, count: u32) -> OfferedItem {
        OfferedItem {
            material: mat.to_owned(),
            count,
            custom_model_data: None,
            display_name: String::new(),
            snbt: format!("{{id:\"{mat}\",count:{count}b}}"),
        }
    }

    #[derive(Debug)]
    struct MockBank {
        bal: StdMutex<HashMap<(u64, String), f64>>,
        fail_deposit_once: StdMutex<Option<(u64, String)>>,
    }

    impl CurrencyBackend for MockBank {
        fn has_balance(&self, player: Uuid, currency: &str, amount: f64) -> bool {
            if !amount.is_finite() || amount < 0.0 {
                return false;
            }
            let bal = self.bal.lock().unwrap();
            bal.get(&(player.lo, currency.to_owned()))
                .copied()
                .unwrap_or(0.0)
                >= amount
        }

        fn withdraw(&self, player: Uuid, _name: &str, currency: &str, amount: f64) -> ChargeOutcome {
            let mut bal = self.bal.lock().unwrap();
            let entry = bal.entry((player.lo, currency.to_owned())).or_insert(0.0);
            if *entry < amount {
                return ChargeOutcome::InsufficientFunds;
            }
            *entry -= amount;
            ChargeOutcome::Ok
        }

        fn deposit(&self, player: Uuid, _name: &str, currency: &str, amount: f64) -> ChargeOutcome {
            {
                let mut f = self.fail_deposit_once.lock().unwrap();
                if let Some((uid, ref cur)) = *f
                    && uid == player.lo
                    && cur == currency
                {
                    *f = None;
                    return ChargeOutcome::Unavailable;
                }
            }
            let mut bal = self.bal.lock().unwrap();
            *bal.entry((player.lo, currency.to_owned())).or_insert(0.0) += amount;
            ChargeOutcome::Ok
        }
    }

    #[test]
    fn menu_slot_mapping_matches_vanilla_chest_layout() {
        assert_eq!(menu_slot_to_player_container_idx(0, 54), None);
        assert_eq!(menu_slot_to_player_container_idx(53, 54), None);
        assert_eq!(menu_slot_to_player_container_idx(54, 54), Some(9));
        assert_eq!(menu_slot_to_player_container_idx(80, 54), Some(35));
        assert_eq!(menu_slot_to_player_container_idx(81, 54), Some(0));
        assert_eq!(menu_slot_to_player_container_idx(89, 54), Some(8));
        assert_eq!(menu_slot_to_player_container_idx(90, 54), None);
    }

    #[test]
    fn economy_helpers_enforce_symmetric_rounding_and_safe_names() {
        assert_eq!(normalize_int_amount(10.9), Some(10));
        assert_eq!(normalize_int_amount(1.0), Some(1));
        assert_eq!(normalize_int_amount(0.5), None);
        assert_eq!(normalize_int_amount(-5.0), None);
        assert_eq!(normalize_int_amount(f64::NAN), None);
        assert_eq!(normalize_int_amount(f64::INFINITY), None);
        assert_eq!(normalize_int_amount(1e20), None);

        assert!(is_safe_player_name("Alice_123"));
        assert!(is_safe_player_name(".BedrockPlayer"));
        assert!(!is_safe_player_name(""));
        assert!(!is_safe_player_name("Alice; stop"));
        assert!(!is_safe_player_name("Bob\n"));
    }

    fn test_bundle() -> ConfigBundle {
        ConfigBundle::load_from_dir(std::path::Path::new("__nonexistent_safetrade_dir__"))
            .unwrap()
    }

    #[test]
    fn session_state_enforces_inv_full_and_anti_scam_reset() {
        let dir = std::env::temp_dir().join("safetrade_lib_test_state");
        let engine = TradeEngine::new(dir.join("toggled.yml"), dir.join("history.log"));
        let bundle = test_bundle();
        let a = player_ctx(1, "Alice", 0);
        let b = player_ctx(2, "Bob", 1);
        let session = engine.force_start(&bundle, &a, &b, 1_000).unwrap();

        let err = engine.with_session_mut(a.uuid, |ts| {
            ts.set_offer_item(a.uuid, 0, Some(offered("minecraft:diamond", 1)), true)?;
            ts.set_offer_item(a.uuid, 1, Some(offered("minecraft:gold_ingot", 1)), true)?;
            Ok(())
        });
        assert!(matches!(err, Err(TradeError::InventoryFull)));

        engine
            .with_session_mut(a.uuid, |ts| {
                ts.toggle_ready(a.uuid, 1_000)?;
                ts.toggle_ready(b.uuid, 1_000)?;
                assert!(matches!(ts.phase, TradePhase::Countdown { .. }));
                ts.set_offer_item(a.uuid, 0, None, false)?;
                assert_eq!(ts.phase, TradePhase::Negotiating);
                assert!(!ts.side_a.ready && !ts.side_b.ready);
                Ok(())
            })
            .unwrap();
        assert!(engine.abort_player_trade(test_uuid(session.side_a.player.lo), "done").is_some());
    }

    #[test]
    fn commit_rolls_back_balances_when_deposit_fails() {
        let dir = std::env::temp_dir().join("safetrade_lib_test_rollback");
        let engine = TradeEngine::new(dir.join("toggled.yml"), dir.join("history.log"));
        let bundle = test_bundle();
        let a = player_ctx(10, "Alice", 5);
        let b = player_ctx(20, "Bob", 5);
        let session = engine.force_start(&bundle, &a, &b, 0).unwrap();

        engine
            .with_session_mut(a.uuid, |ts| {
                ts.set_offer_currency(a.uuid, "Vault", 100.0)?;
                ts.set_offer_currency(b.uuid, "Vault", 50.0)?;
                Ok(())
            })
            .unwrap();

        let mut start = HashMap::new();
        start.insert((10u64, "Vault".to_owned()), 200.0);
        start.insert((20u64, "Vault".to_owned()), 200.0);
        let bank = MockBank {
            bal: StdMutex::new(start),
            fail_deposit_once: StdMutex::new(Some((20, "Vault".to_owned()))),
        };
        let outcome = engine
            .commit_session(session.id, &CurrenciesConfig::default(), &bank, true, 5, 5)
            .unwrap();
        assert!(matches!(outcome, CompletionOutcome::RolledBack { .. }));
        let final_bal = bank.bal.lock().unwrap();
        assert_eq!(final_bal.get(&(10, "Vault".to_owned())).copied(), Some(200.0));
        assert_eq!(final_bal.get(&(20, "Vault".to_owned())).copied(), Some(200.0));
    }
}
