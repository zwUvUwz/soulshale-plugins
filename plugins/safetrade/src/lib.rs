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
                            let fa = gui::count_free_inventory_slots(ctx, s.side_a.player);
                            let fb = gui::count_free_inventory_slots(ctx, s.side_b.player);
                            (a_on && b_on, fa, fb)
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
    load.on::<event::InventoryClose>().handle(|plugin, ctx, ev| {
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
        plugin.state.gui.clear_player(player);
        if let Some(refund) = plugin.state.engine.abort_player_trade(player, "player quit") {
            let partner = if uuid_eq(refund.player_a, player) {
                refund.player_b
            } else {
                refund.player_a
            };
            plugin.state.gui.clear_player(partner);
            abi_support::menu::defer_close_menu(partner);
            gui::deliver_refund(&plugin.state, ctx, &refund);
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

soulshale_plugin::export_plugin!(concurrent SafeTrade);
