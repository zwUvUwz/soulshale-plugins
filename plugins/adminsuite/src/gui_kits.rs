//! Interactive Kits Chest GUI + Kit Preview GUI (`Kits/Kits.yml` compliant).

use std::collections::HashMap;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::event::{ClickEvent, DragEvent, MenuEvent};
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::Economy;
use soulshale_plugin::{ItemStack, LockedSlots, Menu, Player};

use crate::config::KitDef;
use crate::model::{format_duration_ms, format_uuid, now_ms};
use crate::playerwarps::gui::build_custom_stack;
use crate::state::AdminState;

/// Active screen tracked by [`KitsGuiManager`].
#[derive(Clone, Debug)]
pub enum KitsScreen {
    /// Paginated kit selection menu.
    List {
        /// Zero-based page index.
        page: usize,
        /// Slot -> kit name mapping.
        slot_kits: HashMap<u32, String>,
    },
    /// Preview menu showing all items/lore/enchants inside a kit.
    Preview {
        /// Kit name being previewed.
        kit_name: String,
    },
}

#[derive(Clone, Debug)]
struct KitSessionData {
    top_size: u32,
    screen: KitsScreen,
}

/// Manages open Kits & Kit Preview Chest GUIs.
#[derive(Debug, Default)]
pub struct KitsGuiManager {
    sessions: OpenMenuTracker<KitSessionData>,
}

impl KitsGuiManager {
    /// Creates an empty Kits GUI manager.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears a player's GUI session on disconnect.
    pub fn clear_player(&self, player: Uuid) {
        self.sessions.close(player);
    }

    /// Clears all sessions on plugin disable.
    pub fn clear_all(&self) {
        self.sessions.clear();
    }

    /// Opens the paginated Kits Chest GUI for `player`.
    pub fn open_list(&self, state: &AdminState, ctx: &Ctx<'_>, player: Uuid, page: usize) -> Result<()> {
        let kits: Vec<KitDef> = state.config.read().kits.values().cloned().collect();
        let uuid_str = format_uuid(player);
        let cooldowns = state
            .storage
            .get_user_by_uuid(&uuid_str)
            .ok()
            .flatten()
            .map(|r| r.kit_cooldowns())
            .unwrap_or_default();
        let now = now_ms();
        let p = Player::new(player);

        let rows: u32 = 4;
        let top_size = rows * 9;
        let content_slots: Vec<u32> = (1..=2u32)
            .flat_map(|r| (1..=7u32).map(move |c| r * 9 + c))
            .collect();
        let per_page = content_slots.len();
        let total_pages = kits.len().div_ceil(per_page).max(1);
        let cur_page = page.min(total_pages - 1);

        let mut menu = Menu::chest(
            rows,
            Text::legacy(&format!("&8Kits &7({}/{})", cur_page + 1, total_pages)),
        );
        for s in 0..top_size {
            if !content_slots.contains(&s)
                && let Some(pane) =
                    build_custom_stack("BLACK_STAINED_GLASS_PANE", None, " ", &[], false)
            {
                menu = menu.set(s, pane);
            }
        }
        if let Some(close) = build_custom_stack("BARRIER", None, "&cClose", &[], false) {
            menu = menu.set(8, close);
        }

        let mut slot_kits = HashMap::new();
        for (idx, kit) in kits
            .iter()
            .skip(cur_page * per_page)
            .take(per_page)
            .enumerate()
        {
            let slot = content_slots[idx];
            let perm = format!("adminsuite.kit.{}", kit.name.to_ascii_lowercase());
            let has_perm = p.has_permission(&perm).unwrap_or(false)
                || p.has_permission("adminsuite.kit.*").unwrap_or(false)
                || p.has_permission("adminsuite.admin").unwrap_or(false);

            let wait_ms = cooldowns
                .get(&kit.name.to_ascii_lowercase())
                .map_or(0, |last| (last + kit.delay_secs * 1_000 - now).max(0));

            let mut lore: Vec<String> = kit.description.clone();
            if kit.money_cost > 0.0 {
                lore.push(format!("&7Money Cost: &6{:.2}", kit.money_cost));
            }
            if kit.exp_cost > 0 {
                lore.push(format!("&7EXP Cost: &a{} levels", kit.exp_cost));
            }
            if kit.delay_secs > 0 {
                if wait_ms > 0 {
                    lore.push(format!("&cCooldown: &e{}", format_duration_ms(wait_ms)));
                } else {
                    lore.push("&aReady to claim!".to_owned());
                }
            }
            lore.push(if has_perm {
                "&aUnlocked".to_owned()
            } else {
                "&cNo Permission".to_owned()
            });
            lore.push(String::new());
            lore.push("&eLeft-Click: &aClaim Kit".to_owned());
            lore.push("&eRight-Click: &bPreview Items".to_owned());

            let mat = kit
                .items
                .first()
                .map(|i| i.material.as_str())
                .unwrap_or("CHEST");
            let ready = has_perm && wait_ms == 0;
            if let Some(item) = build_custom_stack(
                mat,
                None,
                &format!("&6&l{}", kit.name),
                &lore,
                ready,
            ) {
                menu = menu.set(slot, item);
                slot_kits.insert(slot, kit.name.clone());
            }
        }

        let bottom_row = (rows - 1) * 9;
        if cur_page > 0
            && let Some(prev) = build_custom_stack("ARROW", None, "&ePrevious Page", &[], false)
        {
            menu = menu.set(bottom_row + 3, prev);
        }
        if cur_page + 1 < total_pages
            && let Some(next) = build_custom_stack("ARROW", None, "&eNext Page", &[], false)
        {
            menu = menu.set(bottom_row + 5, next);
        }

        let cid = ctx.player(player).open(&menu)?;
        self.sessions.open(
            player,
            cid,
            "kits_list",
            format!("minecraft:generic_9x{rows}"),
            KitSessionData {
                top_size,
                screen: KitsScreen::List {
                    page: cur_page,
                    slot_kits,
                },
            },
        );
        Ok(())
    }

    /// Opens the Kit Preview Chest GUI displaying every item, lore, and enchantment.
    pub fn open_preview(
        &self,
        state: &AdminState,
        ctx: &Ctx<'_>,
        player: Uuid,
        kit_name: &str,
    ) -> Result<()> {
        let Some(kit) = state.config.read().find_kit(kit_name).cloned() else {
            return Ok(());
        };
        let rows: u32 = 4;
        let top_size = rows * 9;
        let mut menu = Menu::chest(
            rows,
            Text::legacy(&format!("&8Kit Preview: &6{}", kit.name)),
        );
        for (idx, item) in kit.items.iter().take(27).enumerate() {
            let mut lore = item.lore.clone();
            if !item.enchants.is_empty() {
                lore.push("&7Enchants:".to_owned());
                for (ench, lvl) in &item.enchants {
                    lore.push(format!("&b  {ench} {lvl}"));
                }
            }
            let disp = item
                .display_name
                .clone()
                .unwrap_or_else(|| format!("&f{} x{}", item.material, item.amount));
            if let Some(stack) = build_custom_stack(
                &item.material,
                None,
                &disp,
                &lore,
                !item.enchants.is_empty(),
            ) {
                let _ = stack.set_count(item.amount.clamp(1, 64));
                menu = menu.set(idx as u32, stack);
            }
        }
        for s in 27..36u32 {
            if let Some(pane) =
                build_custom_stack("GRAY_STAINED_GLASS_PANE", None, " ", &[], false)
            {
                menu = menu.set(s, pane);
            }
        }
        if let Some(back) = build_custom_stack("ARROW", None, "&eBack to Kits", &[], false) {
            menu = menu.set(27, back);
        }
        if let Some(claim) = build_custom_stack(
            "LIME_CONCRETE",
            None,
            "&a&lClaim Kit",
            &[format!("&7Click to claim kit &6{}", kit.name)],
            true,
        ) {
            menu = menu.set(31, claim);
        }

        let cid = ctx.player(player).open(&menu)?;
        self.sessions.open(
            player,
            cid,
            "kits_preview",
            format!("minecraft:generic_9x{rows}"),
            KitSessionData {
                top_size,
                screen: KitsScreen::Preview {
                    kit_name: kit.name,
                },
            },
        );
        Ok(())
    }

    /// Handles `InventoryClick`. Returns `true` if the event belonged to a Kits GUI.
    pub fn on_click(
        &self,
        state: &Arc<AdminState>,
        _ctx: &Ctx<'_>,
        ev: &mut ClickEvent<'_>,
    ) -> Result<bool> {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return Ok(false);
        }
        let player = ev.player();
        let Some(session) = self.sessions.get_cloned(player) else {
            return Ok(false);
        };
        if session.menu_type != ev.menu_type() {
            return Ok(false);
        }
        ev.cancel();
        let slot = ev.slot();
        if slot < 0 || (slot as u32) >= session.data.top_size {
            return Ok(true);
        }
        let slot_u32 = slot as u32;

        match session.data.screen {
            KitsScreen::List { page, slot_kits } => {
                if slot_u32 == 8 {
                    abi_support::menu::defer_close_menu(player);
                    return Ok(true);
                }
                let bottom_row = session.data.top_size.saturating_sub(9);
                if slot_u32 == bottom_row + 3 && page > 0 {
                    let st = Arc::clone(state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let _ = st.kits_gui.open_list(&st, pctx, player, page - 1);
                        Ok(())
                    });
                    return Ok(true);
                }
                if slot_u32 == bottom_row + 5 {
                    let st = Arc::clone(state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let _ = st.kits_gui.open_list(&st, pctx, player, page + 1);
                        Ok(())
                    });
                    return Ok(true);
                }
                if let Some(kit_name) = slot_kits.get(&slot_u32) {
                    let is_right = ev.button() == 1;
                    if is_right {
                        let st = Arc::clone(state);
                        let kn = kit_name.clone();
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = st.kits_gui.open_preview(&st, pctx, player, &kn);
                            Ok(())
                        });
                    } else {
                        abi_support::menu::defer_close_menu(player);
                        let st = Arc::clone(state);
                        let kn = kit_name.clone();
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let msg = claim_kit_for_player(&st, pctx, player, &kn);
                            let _ = Player::new(player).send(Text::legacy(&msg));
                            Ok(())
                        });
                    }
                }
            }
            KitsScreen::Preview { kit_name } => match slot_u32 {
                27 => {
                    let st = Arc::clone(state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let _ = st.kits_gui.open_list(&st, pctx, player, 0);
                        Ok(())
                    });
                }
                31 => {
                    abi_support::menu::defer_close_menu(player);
                    let st = Arc::clone(state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let msg = claim_kit_for_player(&st, pctx, player, &kit_name);
                        let _ = Player::new(player).send(Text::legacy(&msg));
                        Ok(())
                    });
                }
                _ => {}
            },
        }
        Ok(true)
    }

    /// Guards inventory drag inside Kits GUI. Returns `true` if handled.
    pub fn on_drag(&self, ev: &mut DragEvent<'_>) -> bool {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return false;
        }
        if let Some(session) = self.sessions.get_cloned(ev.player())
            && session.menu_type == ev.menu_type()
        {
            LockedSlots::top(session.data.top_size).guard_drag(ev);
            return true;
        }
        false
    }

    /// Cleans up session on close.
    pub fn on_close(&self, ev: &MenuEvent<'_>) {
        self.sessions.close_if_container(ev.player(), ev.container());
    }
}

/// Shared kit-claim engine used by both `/kit <name>` and Kits Chest GUI.
pub fn claim_kit_for_player(
    state: &AdminState,
    ctx: &Ctx<'_>,
    uuid: Uuid,
    kit_name: &str,
) -> String {
    let Some(kit) = state.config.read().find_kit(kit_name).cloned() else {
        return format!("&cKit '&6{kit_name}&c' not found.");
    };
    let p = Player::new(uuid);
    let is_admin = p.has_permission("adminsuite.admin").unwrap_or(false)
        || p.has_permission("adminsuite.command.*").unwrap_or(false);
    let kit_perm = format!("adminsuite.kit.{}", kit.name.to_ascii_lowercase());
    if !is_admin
        && !p.has_permission(&kit_perm).unwrap_or(false)
        && !p.has_permission("adminsuite.kit.*").unwrap_or(false)
    {
        return "&cYou don't have permission for this kit.".to_owned();
    }
    for cond in &kit.conditions {
        if !is_admin && !p.has_permission(cond).unwrap_or(false) {
            return format!("&cMissing required permission condition: &6{cond}&c.");
        }
    }

    let now = now_ms();
    let uuid_str = format_uuid(uuid);
    if kit.delay_secs > 0
        && !is_admin
        && !p.has_permission("adminsuite.kit.bypassdelay").unwrap_or(false)
        && let Ok(Some(rec)) = state.storage.get_user_by_uuid(&uuid_str)
        && let Some(&last_ms) = rec.kit_cooldowns().get(&kit.name.to_ascii_lowercase())
    {
        let wait_ms = last_ms + kit.delay_secs * 1_000 - now;
        if wait_ms > 0 {
            return format!("&cKit on cooldown for &6{}&c.", format_duration_ms(wait_ms));
        }
    }

    let pm = ctx.player(uuid);
    if kit.exp_cost > 0 {
        let cur_lvl = pm.xp_level().unwrap_or(0);
        if cur_lvl < kit.exp_cost {
            return format!(
                "&cNot enough EXP levels (need &6{}&c, have &e{cur_lvl}&c).",
                kit.exp_cost
            );
        }
    }
    if kit.money_cost > 0.0 {
        if !kit.money_cost.is_finite() {
            return "&cInvalid kit cost configured.".to_owned();
        }
        match Economy::withdraw(uuid, "", kit.money_cost) {
            Ok(outcome) if outcome.is_done() => {}
            _ => {
                return format!("&cInsufficient funds or economy unavailable (need &6{:.2}&c).", kit.money_cost);
            }
        }
    }
    if kit.exp_cost > 0 {
        let cur_lvl = pm.xp_level().unwrap_or(0);
        let _ = pm.set_xp_level((cur_lvl - kit.exp_cost).max(0));
    }

    let username = p.name().unwrap_or_else(|_| "Player".to_owned());
    let mut given = 0usize;
    for item in &kit.items {
        let mat = format!("minecraft:{}", item.material.to_ascii_lowercase());
        if let Ok(stack) = ItemStack::of(&mat, item.amount.max(1)) {
            let mut meta = soulshale_plugin::ItemMeta::new();
            let mut has_meta = false;
            if let Some(ref dn) = item.display_name {
                meta = meta.name(Text::legacy_section(dn));
                has_meta = true;
            }
            if !item.lore.is_empty() {
                meta = meta.lore(item.lore.iter().map(|line| Text::legacy(line)));
                has_meta = true;
            }
            for (ench, lvl) in &item.enchants {
                let ench_key = normalize_enchant_key(ench);
                let level = (*lvl).clamp(1, 255) as u32;
                meta = meta.enchant(&ench_key, level);
                has_meta = true;
            }
            let final_stack = if has_meta {
                match stack.with(&meta) {
                    Ok(configured) => configured,
                    Err(e) => {
                        soulshale_plugin::warn!(
                            "adminsuite: failed to apply metadata to kit '{}' item '{}': {e}",
                            kit.name,
                            item.material
                        );
                        continue;
                    }
                }
            } else {
                stack
            };
            if pm.give(&final_stack).is_ok() {
                given += 1;
            }
        }
    }

    for raw_cmd in &kit.commands {
        let rendered = raw_cmd
            .replace("[playerName]", &username)
            .replace("{USERNAME}", &username)
            .replace("{DISPLAYNAME}", &username)
            .replace("{KITNAME}", &kit.name);
        let trimmed = rendered.trim();
        let cleaned = trimmed.strip_prefix("asConsole!").map(str::trim).unwrap_or(trimmed);
        if let Some(rest) = cleaned.strip_prefix("msg!").map(str::trim) {
            if let Some((_, msg)) = rest.split_once(char::is_whitespace) {
                let _ = p.send(Text::legacy(msg.trim()));
            }
        } else if !cleaned.is_empty() {
            let _ = soulshale_plugin::run_console(cleaned);
        }
    }

    let _ = state.storage.record_kit_claim(&uuid_str, &username, &kit.name, now);
    format!(
        "&aClaimed kit &6{}&a (&e{given}&a item stack(s)).",
        kit.name
    )
}

/// Normalizes Bukkit/CMI/Minecraft enchantment names into `minecraft:<id>` keys.
fn normalize_enchant_key(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.contains(':') {
        return trimmed;
    }
    let mapped = match trimmed.as_str() {
        "damage_all" | "sharp" => "sharpness",
        "damage_undead" => "smite",
        "damage_arthropods" => "bane_of_arthropods",
        "knockback" => "knockback",
        "fire_aspect" => "fire_aspect",
        "loot_bonus_mobs" => "looting",
        "sweeping_edge" => "sweeping_edge",
        "dig_speed" | "efficiency" => "efficiency",
        "silk_touch" => "silk_touch",
        "durability" | "unbreaking" => "unbreaking",
        "loot_bonus_blocks" | "fortune" => "fortune",
        "arrow_damage" | "power" => "power",
        "arrow_knockback" | "punch" => "punch",
        "arrow_fire" | "flame" => "flame",
        "arrow_infinite" | "infinity" => "infinity",
        "luck" | "luck_of_the_sea" => "luck_of_the_sea",
        "lure" => "lure",
        "protection_environmental" | "prot" => "protection",
        "protection_fire" => "fire_protection",
        "protection_fall" => "feather_falling",
        "protection_explosions" => "blast_protection",
        "protection_projectile" => "projectile_protection",
        "oxygen" | "respiration" => "respiration",
        "water_worker" | "aqua_affinity" => "aqua_affinity",
        "depth_strider" => "depth_strider",
        "frost_walker" => "frost_walker",
        "mending" => "mending",
        "vanishing_curse" => "vanishing_curse",
        "binding_curse" => "binding_curse",
        other => other,
    };
    format!("minecraft:{mapped}")
}
