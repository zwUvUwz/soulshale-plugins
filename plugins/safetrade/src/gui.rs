//! Dual 54-slot interactive Chest GUI (`abi_support::menu::OpenMenuTracker`) implementing
//! `guis.yml` layout, anti-scam countdown display, currency editor chat prompts, and safe
//! item restoration on close/quit/disable.

use std::collections::HashMap;
use std::sync::Arc;

use abi_support::menu::{OpenMenuTracker, PlayerKey};
use parking_lot::Mutex;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::event::{ClickEvent, DragEvent, Event as _, MenuEvent, PlayerTextEvent};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Ctx, ItemMeta, ItemStack, LockedSlots, Menu, Player, Uuid, Vec3};

use crate::config::{ConfigBundle, GuiButton, format_amount, format_text};
use crate::economy::CurrencyBackend;
use crate::engine::{OfferedItem, TradePhase, TradeRefund, TradeSession, TradeSettlement, uuid_eq};
use crate::state::TradeState;

#[derive(Clone, Debug)]
struct GuiSessionData {
    trade_id: u64,
    partner: Uuid,
    top_size: u32,
}

#[derive(Clone, Debug)]
struct CurrencyPrompt {
    trade_id: u64,
    currency_id: String,
}

/// Maps a raw chest menu click slot index (in the bottom player inventory area) to the
/// corresponding `container.<idx>` player inventory index (`0..=8` hotbar, `9..=35` main).
#[must_use]
pub fn menu_slot_to_player_container_idx(slot_u32: u32, top_size: u32) -> Option<u32> {
    if slot_u32 < top_size {
        return None;
    }
    let rel = slot_u32 - top_size;
    if rel < 27 {
        Some(rel + 9)
    } else if rel < 36 {
        Some(rel - 27)
    } else {
        None
    }
}

/// Counts genuinely empty slots in `player`'s `container.0..36` inventory.
/// Returns `None` if the player inventory could not be read.
#[must_use]
pub fn count_empty_inv_slots(ctx: &Ctx<'_>, player: Uuid) -> Option<usize> {
    let p = ctx.player(player);
    let mut empty = 0usize;
    for i in 0u32..36 {
        let slot_name = format!("container.{i}");
        let stack = p.slot(&slot_name).ok()?;
        if stack.is_empty() {
            empty += 1;
        }
    }
    Some(empty)
}

/// Manages open trade Chest GUIs and pending currency-amount chat prompts.
#[derive(Debug, Default)]
pub struct TradeGuiManager {
    sessions: OpenMenuTracker<GuiSessionData>,
    currency_prompts: Mutex<HashMap<PlayerKey, CurrencyPrompt>>,
}

impl TradeGuiManager {
    /// Creates an empty GUI manager.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` if `player` currently has a trade GUI open.
    #[must_use]
    pub fn has_open(&self, player: Uuid) -> bool {
        self.sessions.is_open(player)
    }

    /// Removes tracked GUI and prompt state for `player`.
    pub fn clear_player(&self, player: Uuid) {
        self.sessions.close(player);
        self.currency_prompts.lock().remove(&PlayerKey::from(player));
    }

    /// Clears all tracked GUI sessions and prompts on disable.
    pub fn clear_all(&self) {
        self.sessions.clear();
        self.currency_prompts.lock().clear();
    }

    /// Opens or refreshes the trade GUI for BOTH players in `session` via deferred owner tasks.
    pub fn open_both(&self, state: &Arc<TradeState>, _ctx: &Ctx<'_>, session: &TradeSession) {
        let a = session.side_a.player;
        let b = session.side_b.player;
        let st_a = Arc::clone(state);
        let sess_a = session.clone();
        abi_support::menu::defer_on_player(a, move |pctx| {
            let bundle = st_a.bundle.read().clone();
            let _ = st_a.gui.open_for_player(&bundle, pctx, &sess_a, a);
            Ok(())
        });
        let st_b = Arc::clone(state);
        let sess_b = session.clone();
        abi_support::menu::defer_on_player(b, move |pctx| {
            let bundle = st_b.bundle.read().clone();
            let _ = st_b.gui.open_for_player(&bundle, pctx, &sess_b, b);
            Ok(())
        });
    }

    /// Opens or refreshes the trade GUI for one player in `session`.
    pub fn open_for_player(
        &self,
        bundle: &ConfigBundle,
        ctx: &Ctx<'_>,
        session: &TradeSession,
        viewer: Uuid,
    ) -> Result<()> {
        let Some((own, partner)) = session.sides_for(viewer) else {
            return Ok(());
        };
        let rows = bundle.gui.rows.clamp(1, 6);
        let top_size = rows * 9;
        let ready_lbl = bundle.lang.get("placeholders.ready", &[]);
        let wait_lbl = bundle.lang.get("placeholders.waiting", &[]);
        let own_status = if own.ready { &ready_lbl } else { &wait_lbl };
        let partner_status = if partner.ready { &ready_lbl } else { &wait_lbl };
        let title_str = bundle
            .gui
            .title
            .replace("%player%", &partner.name)
            .replace("%own-status%", own_status)
            .replace("%partner-status%", partner_status);
        let mut menu = Menu::chest(rows, Text::legacy(&format_text(&title_str)));

        // Decorations (divider panes)
        for deco in &bundle.gui.decorations {
            for &slot in &deco.slots {
                if slot < top_size
                    && let Some(item) = build_item(&deco.material, &deco.name, &[], 1)
                {
                    menu = menu.set(slot, item);
                }
            }
        }

        // Countdown stack count (1..=64) when anti-scam countdown is active.
        let countdown_amt = match session.phase {
            TradePhase::Countdown { remaining_secs }
                if !bundle.config.static_accept_item_amount && remaining_secs > 0 =>
            {
                (remaining_secs as u32).clamp(1, 64)
            }
            _ => 1,
        };

        // Own confirm button
        let own_btn = if own.ready {
            &bundle.gui.own_confirm.cancel
        } else {
            &bundle.gui.own_confirm.accept
        };
        if let Some(item) = render_button(
            own_btn,
            &[("%own-name%", &own.name), ("%partner-name%", &partner.name)],
            countdown_amt,
        ) {
            menu = menu.set(bundle.gui.own_confirm.slot, item);
        }

        // Partner confirm status button (read-only)
        let partner_btn = if partner.ready {
            &bundle.gui.partner_confirm.cancel
        } else {
            &bundle.gui.partner_confirm.accept
        };
        if let Some(item) = render_button(
            partner_btn,
            &[("%own-name%", &own.name), ("%partner-name%", &partner.name)],
            countdown_amt,
        ) {
            menu = menu.set(bundle.gui.partner_confirm.slot, item);
        }

        // Own currency buttons (clickable)
        let fmt_mode = bundle.config.number_formatting.mode;
        for btn in &bundle.gui.own_currencies {
            let cur_id = btn.currency.as_deref().unwrap_or("Vault");
            let amt = own.currency_amount(cur_id);
            let (after_tax, fee) = bundle.currencies.apply_tax(cur_id, amt);
            let tax_pct = bundle
                .currencies
                .find(cur_id)
                .map_or(0.0, |e| e.tax_percent);
            let amt_s = format_amount(amt, fmt_mode);
            let tax_amt_s = format_amount(after_tax, fmt_mode);
            let tax_pct_s = format_amount(tax_pct, fmt_mode);
            let tax_fee_s = format_amount(fee, fmt_mode);
            if let Some(item) = render_button(
                btn,
                &[
                    ("%own-name%", &own.name),
                    ("%partner-name%", &partner.name),
                    ("%amount%", &amt_s),
                    ("%tax-amount%", &tax_amt_s),
                    ("%tax-percent%", &tax_pct_s),
                    ("%tax-fee%", &tax_fee_s),
                ],
                1,
            ) {
                menu = menu.set(btn.slot, item);
            }
        }

        // Partner currency display buttons (read-only)
        for btn in &bundle.gui.partner_currencies {
            let cur_id = btn.currency.as_deref().unwrap_or("Vault");
            let amt = partner.currency_amount(cur_id);
            let (after_tax, fee) = bundle.currencies.apply_tax(cur_id, amt);
            let tax_pct = bundle
                .currencies
                .find(cur_id)
                .map_or(0.0, |e| e.tax_percent);
            let amt_s = format_amount(amt, fmt_mode);
            let tax_amt_s = format_amount(after_tax, fmt_mode);
            let tax_pct_s = format_amount(tax_pct, fmt_mode);
            let tax_fee_s = format_amount(fee, fmt_mode);
            if let Some(item) = render_button(
                btn,
                &[
                    ("%own-name%", &own.name),
                    ("%partner-name%", &partner.name),
                    ("%amount%", &amt_s),
                    ("%tax-amount%", &tax_amt_s),
                    ("%tax-percent%", &tax_pct_s),
                    ("%tax-fee%", &tax_fee_s),
                ],
                1,
            ) {
                menu = menu.set(btn.slot, item);
            }
        }

        // Own offered items (left side)
        for (idx, &slot) in bundle.gui.own_slots.iter().enumerate() {
            if let Some(offered) = own.items.get(&idx)
                && let Some(stack) = restore_stack(offered)
            {
                menu = menu.set(slot, stack);
            }
        }

        // Partner offered items (right side, read-only)
        for (idx, &slot) in bundle.gui.partner_slots.iter().enumerate() {
            if let Some(offered) = partner.items.get(&idx)
                && let Some(stack) = restore_stack(offered)
            {
                menu = menu.set(slot, stack);
            }
        }

        let menu_type = format!("minecraft:generic_9x{rows}");
        let cid = ctx.player(viewer).open(&menu)?;
        self.sessions.open(
            viewer,
            cid,
            "safetrade",
            menu_type,
            GuiSessionData {
                trade_id: session.id,
                partner: partner.player,
                top_size,
            },
        );
        Ok(())
    }

    /// Handles `InventoryClick`. Returns `true` if handled by SafeTrade.
    pub fn on_click(
        &self,
        state: &Arc<TradeState>,
        ctx: &Ctx<'_>,
        ev: &mut ClickEvent<'_>,
    ) -> Result<bool> {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return Ok(false);
        }
        let player = ev.player();
        let Some(gui_session) = self.sessions.get_cloned(player) else {
            return Ok(false);
        };
        if gui_session.menu_type != ev.menu_type() {
            return Ok(false);
        }
        // Always cancel raw host click so items can NEVER be duped via shift-click, double-click,
        // number keys, or drag exploits. All valid transfers are performed atomically in code.
        ev.cancel();

        let slot = ev.slot();
        if slot < 0 {
            return Ok(true);
        }
        let slot_u32 = slot as u32;
        let bundle = state.bundle.read().clone();

        // Click inside player's own bottom inventory -> offer that item into the first free slot.
        if slot_u32 >= gui_session.data.top_size {
            let Some(container_idx) =
                menu_slot_to_player_container_idx(slot_u32, gui_session.data.top_size)
            else {
                return Ok(true);
            };
            let slot_name = format!("container.{container_idx}");
            // Read the live inventory slot synchronously (never trust a potentially stale event snapshot).
            let Ok(live_stack) = ctx.player(player).slot(&slot_name) else {
                return Ok(true);
            };
            if live_stack.is_empty() {
                return Ok(true);
            }
            let Some(offered) = snapshot_item(&live_stack) else {
                return Ok(true);
            };
            if bundle
                .config
                .is_item_blacklisted(&offered.material, offered.custom_model_data, &offered.display_name)
            {
                let _ = Player::new(player).send(Text::legacy(&format_text(
                    &bundle.prefixed(&bundle.lang.get("trade.blacklisted-item", &[])),
                )));
                return Ok(true);
            }

            // Refresh own empty-slot count accurately while we own this player's thread.
            let own_empty = count_empty_inv_slots(ctx, player);
            let partner_empty = count_empty_inv_slots(ctx, gui_session.data.partner);

            // Clear the player's actual inventory slot synchronously and verify BEFORE adding
            // the item to the trade offer so rapid double-clicks / shift-clicks / closes can NEVER
            // duplicate the item.
            let Ok(air) = ItemStack::of("minecraft:air", 1) else {
                return Ok(true);
            };
            if let Err(e) = ctx.player(player).set_slot(&slot_name, &air) {
                soulshale_plugin::warn!(
                    "safetrade: failed to clear {slot_name} for offer by {}: {e}",
                    crate::engine::format_uuid(player)
                );
                return Ok(true);
            }

            let offer_res = state.engine.with_session_mut(player, |ts| {
                if ts.id != gui_session.data.trade_id {
                    return Err(crate::error::TradeError::SessionNotFound);
                }
                if let Some(empty) = own_empty
                    && let Some(own_side) = ts.side_mut(player)
                {
                    own_side.free_inv_slots = empty + 1;
                }
                if let Some(empty) = partner_empty
                    && let Some(p_side) = ts.side_mut(gui_session.data.partner)
                {
                    p_side.free_inv_slots = empty;
                }
                let own_len = ts.max_slots;
                let next_idx = (0..own_len).find(|idx| {
                    ts.sides_for(player)
                        .is_some_and(|(own, _)| !own.items.contains_key(idx))
                });
                let Some(slot_idx) = next_idx else {
                    return Err(crate::error::TradeError::InvalidSlot);
                };
                ts.set_offer_item(
                    player,
                    slot_idx,
                    Some(offered.clone()),
                    bundle.config.prevent_adding_items_when_inventory_full,
                )?;
                Ok(ts.clone())
            });

            match offer_res {
                Ok(updated) => {
                    let st_a = Arc::clone(state);
                    let sess_a = updated.clone();
                    let a = updated.side_a.player;
                    let b = updated.side_b.player;
                    let other = if a == player { b } else { a };
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let bundle = st_a.bundle.read().clone();
                        let _ = st_a.gui.open_for_player(&bundle, pctx, &sess_a, player);
                        Ok(())
                    });
                    let st_b = Arc::clone(state);
                    let sess_b = updated;
                    abi_support::menu::defer_on_player(other, move |pctx| {
                        let bundle = st_b.bundle.read().clone();
                        let _ = st_b.gui.open_for_player(&bundle, pctx, &sess_b, other);
                        Ok(())
                    });
                    play_sound(player, &bundle.lang.get("sounds.cancel", &[]));
                }
                Err(err) => {
                    // Roll back the cleared slot synchronously!
                    if let Err(restore_err) = ctx.player(player).set_slot(&slot_name, &live_stack) {
                        soulshale_plugin::error!(
                            "safetrade CRITICAL: failed to restore {slot_name} ({}x {}) for {}: {restore_err}",
                            offered.count,
                            offered.material,
                            crate::engine::format_uuid(player)
                        );
                        give_item_back(ctx, player, &offered);
                    }
                    if matches!(err, crate::error::TradeError::InventoryFull) {
                        let _ = Player::new(player).send(Text::legacy(&format_text(
                            &bundle.prefixed(&bundle.lang.get("trade.inventory-full", &[])),
                        )));
                    }
                }
            }
            return Ok(true);
        }

        // Click on own confirm button
        if slot_u32 == bundle.gui.own_confirm.slot {
            let now_ms = chrono::Utc::now().timestamp_millis();
            let res = state.engine.with_session_mut(player, |ts| {
                if ts.id != gui_session.data.trade_id {
                    return Err(crate::error::TradeError::SessionNotFound);
                }
                // Enforce minimum required currency amounts before allowing ready.
                if let Some((own, _)) = ts.sides_for(player)
                    && !own.ready
                {
                    for (cur, &amt) in &own.currencies {
                        let min_req = bundle.currencies.required_amount(cur);
                        if amt > 0.0 && amt + 1e-6 < min_req {
                            return Err(crate::error::TradeError::BelowRequiredAmount);
                        }
                    }
                }
                let phase = ts.toggle_ready(player, now_ms)?;
                Ok((ts.clone(), phase))
            });
            match res {
                Ok((updated, phase)) => {
                    let sound_key = match phase {
                        TradePhase::Countdown { .. } => "sounds.countdown",
                        _ => "sounds.accept",
                    };
                    play_sound(player, &bundle.lang.get(sound_key, &[]));
                    play_sound(gui_session.data.partner, &bundle.lang.get(sound_key, &[]));
                    self.open_both(state, ctx, &updated);
                }
                Err(crate::error::TradeError::BelowRequiredAmount) => {
                    let _ = Player::new(player).send(Text::legacy(&format_text(
                        &bundle.prefixed(&bundle.lang.get("request.below-required-amount", &[])),
                    )));
                }
                Err(_) => {}
            }
            return Ok(true);
        }

        // Click on own currency button -> enter chat prompt to set amount
        if let Some(btn) = bundle.gui.own_currencies.iter().find(|b| b.slot == slot_u32) {
            let currency_id = btn.currency.clone().unwrap_or_else(|| "Vault".to_owned());
            self.currency_prompts.lock().insert(
                PlayerKey::from(player),
                CurrencyPrompt {
                    trade_id: gui_session.data.trade_id,
                    currency_id: currency_id.clone(),
                },
            );
            let _ = Player::new(player).send(Text::legacy(&format_text(&bundle.prefixed(&format!(
                "&eType the new amount for &b{currency_id}&e in chat (or '&ccancel&e')."
            )))));
            return Ok(true);
        }

        // Click on own offered item slot -> remove item & return immediately to owner
        if let Some(idx) = bundle.gui.own_slots.iter().position(|&s| s == slot_u32) {
            let res = state.engine.with_session_mut(player, |ts| {
                if ts.id != gui_session.data.trade_id {
                    return Err(crate::error::TradeError::SessionNotFound);
                }
                let removed = ts.set_offer_item(player, idx, None, false)?;
                Ok((removed, ts.clone()))
            });
            if let Ok((Some(item), updated)) = res {
                abi_support::menu::defer_on_player(player, move |pctx| {
                    give_item_back(pctx, player, &item);
                    Ok(())
                });
                play_sound(player, &bundle.lang.get("sounds.cancel", &[]));
                self.open_both(state, ctx, &updated);
            }
        }

        Ok(true)
    }

    /// Cancels any inventory drag inside a SafeTrade GUI.
    pub fn on_drag(&self, ev: &mut DragEvent<'_>) -> bool {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return false;
        }
        if let Some(session) = self.sessions.get_cloned(ev.player())
            && session.menu_type == ev.menu_type()
        {
            LockedSlots::top(session.data.top_size).guard_drag(ev);
            ev.cancel();
            return true;
        }
        false
    }

    /// Handles `InventoryClose` by safely aborting the trade and returning all items unless
    /// the close was caused by a GUI refresh (`close_if_container` guards replaced menus).
    pub fn on_close(&self, state: &Arc<TradeState>, ctx: &Ctx<'_>, ev: &MenuEvent<'_>) {
        let player = ev.player();
        let Some(_closed) = self.sessions.close_if_container(player, ev.container()) else {
            return;
        };
        if let Some(refund) = state.engine.abort_player_trade(player, "closed gui") {
            let partner = if uuid_eq(refund.player_a, player) {
                refund.player_b
            } else {
                refund.player_a
            };
            self.sessions.close(partner);
            self.currency_prompts.lock().remove(&PlayerKey::from(player));
            self.currency_prompts.lock().remove(&PlayerKey::from(partner));
            abi_support::menu::defer_close_menu(partner);
            deliver_refund(state, ctx, &refund);
        }
    }

    /// Intercepts chat messages when a player is editing a currency offer amount.
    pub fn on_chat(&self, state: &Arc<TradeState>, ctx: &Ctx<'_>, ev: &mut PlayerTextEvent<'_>) -> bool {
        let player = ev.player();
        let Some(prompt) = self.currency_prompts.lock().remove(&PlayerKey::from(player)) else {
            return false;
        };
        ev.cancel();
        let bundle = state.bundle.read().clone();
        let text = ev.text().trim();
        if text.eq_ignore_ascii_case("cancel") {
            return true;
        }
        let Ok(amount) = text.replace(',', "").parse::<f64>() else {
            let _ = Player::new(player).send(Text::legacy(&format_text(
                &bundle.prefixed(&bundle.lang.get("currency-editor.failed", &[])),
            )));
            return true;
        };
        if !amount.is_finite() || amount < 0.0 {
            let _ = Player::new(player).send(Text::legacy(&format_text(
                &bundle.prefixed(&bundle.lang.get("currency-editor.failed", &[])),
            )));
            return true;
        }
        let backend = crate::economy::LiveCurrencyBackend::new(Some(ctx));
        if amount > 0.0 && !backend.has_balance(player, &prompt.currency_id, amount) {
            let _ = Player::new(player).send(Text::legacy(&format_text(
                &bundle.prefixed(&bundle.lang.get("currency-editor.not-enough", &[])),
            )));
            return true;
        }
        let updated = state.engine.with_session_mut(player, |ts| {
            if ts.id != prompt.trade_id {
                return Err(crate::error::TradeError::SessionNotFound);
            }
            ts.set_offer_currency(player, &prompt.currency_id, amount)?;
            Ok(ts.clone())
        });
        if let Ok(ts) = updated {
            let _ = Player::new(player).send(Text::legacy(&format_text(
                &bundle.prefixed(&bundle.lang.get("currency-editor.success", &[])),
            )));
            self.open_both(state, ctx, &ts);
        }
        true
    }
}

/// Returns all offered items safely to both players and sends abort messages/sounds.
pub fn deliver_refund(state: &TradeState, _ctx: &Ctx<'_>, refund: &TradeRefund) {
    if !refund.items_a.is_empty() {
        let target = refund.player_a;
        let items = refund.items_a.clone();
        abi_support::menu::defer_on_player(target, move |pctx| {
            for item in &items {
                give_item_back(pctx, target, item);
            }
            Ok(())
        });
    }
    if !refund.items_b.is_empty() {
        let target = refund.player_b;
        let items = refund.items_b.clone();
        abi_support::menu::defer_on_player(target, move |pctx| {
            for item in &items {
                give_item_back(pctx, target, item);
            }
            Ok(())
        });
    }
    let bundle = state.bundle.read().clone();
    let sound = bundle.lang.get("sounds.aborted", &[]);
    let msg_a = bundle.prefixed(&bundle.lang.get("trade.aborted", &[("%player%", &refund.name_b)]));
    let msg_b = bundle.prefixed(&bundle.lang.get("trade.aborted", &[("%player%", &refund.name_a)]));
    let _ = Player::new(refund.player_a).send(Text::legacy(&format_text(&msg_a)));
    let _ = Player::new(refund.player_b).send(Text::legacy(&format_text(&msg_b)));
    play_sound(refund.player_a, &sound);
    play_sound(refund.player_b, &sound);
}

/// Delivers traded items to their recipients and sends optional trade summaries.
pub fn deliver_settlement(state: &TradeState, _ctx: &Ctx<'_>, s: &TradeSettlement) {
    if !s.items_from_a.is_empty() {
        let target = s.player_b;
        let items = s.items_from_a.clone();
        abi_support::menu::defer_on_player(target, move |pctx| {
            for item in &items {
                give_item_back(pctx, target, item);
            }
            Ok(())
        });
    }
    if !s.items_from_b.is_empty() {
        let target = s.player_a;
        let items = s.items_from_b.clone();
        abi_support::menu::defer_on_player(target, move |pctx| {
            for item in &items {
                give_item_back(pctx, target, item);
            }
            Ok(())
        });
    }
    abi_support::menu::defer_close_menu(s.player_a);
    abi_support::menu::defer_close_menu(s.player_b);
    state.gui.clear_player(s.player_a);
    state.gui.clear_player(s.player_b);

    let bundle = state.bundle.read().clone();
    let sound = bundle.lang.get("sounds.completed", &[]);
    let msg_a = bundle.prefixed(&bundle.lang.get("trade.completed", &[("%player%", &s.name_b)]));
    let msg_b = bundle.prefixed(&bundle.lang.get("trade.completed", &[("%player%", &s.name_a)]));
    let _ = Player::new(s.player_a).send(Text::legacy(&format_text(&msg_a)));
    let _ = Player::new(s.player_b).send(Text::legacy(&format_text(&msg_b)));
    play_sound(s.player_a, &sound);
    play_sound(s.player_b, &sound);

    if bundle.config.enable_trade_summaries {
        send_summary(&bundle, s, s.player_a, &s.items_from_b, &s.items_from_a);
        send_summary(&bundle, s, s.player_b, &s.items_from_a, &s.items_from_b);
    }
}

fn send_summary(
    bundle: &ConfigBundle,
    s: &TradeSettlement,
    viewer: Uuid,
    received: &[OfferedItem],
    given: &[OfferedItem],
) {
    let p = Player::new(viewer);
    let mode = bundle.config.number_formatting.mode;
    for item in received {
        let amt = item.count.to_string();
        let line = bundle
            .lang
            .get("summary.get.item", &[("%amount%", &amt), ("%item%", &item.label())]);
        let _ = p.send(Text::legacy(&format_text(&line)));
    }
    for item in given {
        let amt = item.count.to_string();
        let line = bundle
            .lang
            .get("summary.give.item", &[("%amount%", &amt), ("%item%", &item.label())]);
        let _ = p.send(Text::legacy(&format_text(&line)));
    }
    for (from, to, cur, gross, net, _fee) in &s.currency_transfers {
        let cur_name = bundle.currencies.display_name(cur);
        if uuid_eq(*to, viewer) {
            let amt = format_amount(*net, mode);
            let line = bundle.lang.get(
                "summary.get.currency",
                &[("%amount%", &amt), ("%currency%", &cur_name)],
            );
            let _ = p.send(Text::legacy(&format_text(&line)));
        } else if uuid_eq(*from, viewer) {
            let amt = format_amount(*gross, mode);
            let line = bundle.lang.get(
                "summary.give.currency",
                &[("%amount%", &amt), ("%currency%", &cur_name)],
            );
            let _ = p.send(Text::legacy(&format_text(&line)));
        }
    }
}

fn snapshot_item(stack: &ItemStack) -> Option<OfferedItem> {
    let key = stack.kind().ok()?;
    let material = key.name().ok()?;
    let count = stack.count().ok().unwrap_or(1).max(1);
    let snbt = stack.to_snbt().ok()?;
    let display_name = stack
        .component("minecraft:custom_name")
        .ok()
        .unwrap_or_default();
    Some(OfferedItem {
        material,
        count,
        custom_model_data: None,
        display_name,
        snbt,
    })
}

fn restore_stack(item: &OfferedItem) -> Option<ItemStack> {
    ItemStack::from_snbt(&item.snbt)
        .ok()
        .or_else(|| ItemStack::of(&item.material, item.count).ok())
}

fn give_item_back(ctx: &Ctx<'_>, player: Uuid, item: &OfferedItem) {
    let Some(stack) = restore_stack(item) else {
        soulshale_plugin::error!(
            "safetrade CRITICAL: failed to deserialize item ({}x {}) for {}: snbt={}",
            item.count,
            item.material,
            crate::engine::format_uuid(player),
            item.snbt
        );
        return;
    };
    if let Err(e) = ctx.player(player).give(&stack) {
        soulshale_plugin::error!(
            "safetrade CRITICAL: failed to return item ({}x {}) to {}: {e} | snbt={}",
            item.count,
            item.material,
            crate::engine::format_uuid(player),
            item.snbt
        );
    }
}

fn render_button(
    btn: &GuiButton,
    replacements: &[(&str, &str)],
    amount: u32,
) -> Option<ItemStack> {
    let mut name = btn.name.clone();
    let mut lore: Vec<String> = btn.lore.clone();
    for (k, v) in replacements {
        name = name.replace(k, v);
        for line in &mut lore {
            *line = line.replace(k, v);
        }
    }
    build_item(&btn.material, &name, &lore, amount)
}

fn build_item(material: &str, name: &str, lore: &[String], amount: u32) -> Option<ItemStack> {
    let mat_norm = if material.contains(':') {
        material.to_ascii_lowercase()
    } else {
        format!("minecraft:{}", material.to_ascii_lowercase())
    };
    let stack = ItemStack::of(&mat_norm, amount.clamp(1, 64)).ok()?;
    let mut meta = ItemMeta::new();
    if !name.is_empty() {
        meta = meta.name(Text::legacy(&format_text(name)));
    }
    if !lore.is_empty() {
        meta = meta.lore(lore.iter().map(|l| Text::legacy(&format_text(l))));
    }
    stack.with(&meta).ok()
}

fn play_sound(player: Uuid, sound_id: &str) {
    let trimmed = sound_id.trim();
    if trimmed.is_empty() {
        return;
    }
    let key = if trimmed.contains(':') {
        trimmed.to_owned()
    } else {
        format!("minecraft:{trimmed}")
    };
    let _ = Player::new(player).sound(
        &key,
        sound_source::MASTER,
        Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        1.0,
        1.0,
    );
}
