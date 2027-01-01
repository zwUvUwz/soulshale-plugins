//! Admin Setup Studio GUI (`/aclaim setup`): all 9 live configuration sections with atomic
//! save to `config.toml`, hot-reload, BlueMap force sync, backup, and dry-run migration wizard.

use std::collections::HashMap;
use std::sync::Arc;

use abi_support::menu::defer_on_player;
use chrono::Utc;
use soulshale_plugin::prelude::*;

use crate::config::BlockSystem;
use crate::flags::FlagScope;
use crate::gui::{GuiManager, Screen, s_open};
use crate::model::ClaimType;
use crate::state::{ChatPrompt, ClaimCoreState, ConfirmKind};
use crate::tools::build_gui_item;

impl GuiManager {
    pub fn open_admin_setup(&self, st: &ClaimCoreState, ctx: &Ctx<'_>, player: Uuid) -> Result<()> {
        self.open_admin_section(st, ctx, player, 0)
    }

    pub fn open_admin_section(
        &self,
        st: &ClaimCoreState,
        ctx: &Ctx<'_>,
        player: Uuid,
        section: u8,
    ) -> Result<()> {
        let cfg = st.config.read().clone();
        let g = cfg.integrations.nieko_glyphs_enabled;
        let mut menu = Menu::chest(6, Text::legacy(&st.tr_raw("gui.admin_title")));
        Self::fill_border(&mut menu, 6, g);
        let mut slot_keys = HashMap::new();

        // Top row: 9 section tabs
        let tabs = [
            (0, "minecraft:grass_block", "&a1. General"),
            (1, "minecraft:lever", "&e2. Modules"),
            (2, "minecraft:filled_map", "&b3. Worlds"),
            (3, "minecraft:comparator", "&d4. Default Flags"),
            (4, "minecraft:golden_shovel", "&65. Tools & Visuals"),
            (5, "minecraft:gold_ingot", "&a6. Economy"),
            (6, "minecraft:redstone_torch", "&b7. Integrations"),
            (7, "minecraft:compass", "&98. BlueMap"),
            (8, "minecraft:command_block", "&c9. Admin Tools"),
        ];
        for (i, mat, label) in tabs {
            if let Some(it) = build_gui_item(mat, label, &[], section == i, g) {
                menu = menu.set(u32::from(i), it);
            }
        }

        let mut add = |slot: u32, mat: &str, name: &str, lore: Vec<String>, key: &str| {
            if let Some(it) = build_gui_item(mat, name, &lore, false, g) {
                let taken = std::mem::replace(&mut menu, Menu::chest(6, Text::plain("")));
                menu = taken.set(slot, it);
                slot_keys.insert(slot, key.to_owned());
            }
        };

        match section {
            0 => {
                add(19, "minecraft:iron_block", &format!("&eBlock System: {:?}", cfg.general.block_system), vec!["&7Click to toggle Area / Volume".into()], "toggle:block_system");
                add(20, "minecraft:diamond", &format!("&eInitial Blocks: {}", cfg.claims.initial_blocks), vec!["&7Click to edit".into()], "edit:initial_blocks");
                add(21, "minecraft:clock", &format!("&eAccrued/hr: {}", cfg.claims.accrued_per_hour), vec!["&7Click to edit".into()], "edit:accrued_per_hour");
                add(22, "minecraft:gold_block", &format!("&eMax Accrued: {}", cfg.claims.max_accrued_blocks), vec!["&7Click to edit".into()], "edit:max_accrued_blocks");
                add(23, "minecraft:chest", &format!("&eMax Claims: {}", cfg.claims.max_claims_per_player), vec!["&7Click to edit".into()], "edit:max_claims_per_player");
                add(24, "minecraft:oak_fence", &format!("&eMin Gap: {}", cfg.claims.min_distance_between_claims), vec!["&7Click to edit".into()], "edit:min_gap");
            }
            1 => {
                add(19, "minecraft:glass", &format!("&e3D Subdivisions: {}", cfg.claims.allow_3d_subdivisions), vec![], "toggle:allow_3d_subdivisions");
                add(20, "minecraft:emerald", &format!("&eShaped Claims: {}", cfg.claims.allow_shaped_claims), vec![], "toggle:allow_shaped_claims");
                add(21, "minecraft:slime_ball", &format!("&eMerge Corridor: {}", cfg.claims.allow_merge_corridor), vec![], "toggle:allow_merge_corridor");
                add(22, "minecraft:chest", &format!("&eAuto-Chest Claim: {}", cfg.claims.auto_chest_claim_enabled), vec![], "toggle:auto_chest_claim_enabled");
                add(23, "minecraft:campfire", &format!("&eTemp Campfire Claim: {}", cfg.modules.temporary_campfire_claim), vec![], "toggle:temporary_campfire_claim");
                add(24, "minecraft:oak_sign", &format!("&eRent & Sell: {}", cfg.modules.rent_and_sell), vec![], "toggle:rent_and_sell");
                add(25, "minecraft:bell", &format!("&eTowns & Plots: {}", cfg.modules.towns_and_plots), vec![], "toggle:towns_and_plots");
                add(28, "minecraft:shield", &format!("&eCombat Border: {}", cfg.combat_border.enabled), vec![], "toggle:combat_border");
            }
            2 => {
                let mut s = 19u32;
                for w in World::all().unwrap_or_default() {
                    let wn = st.world_name(w.0);
                    let wr = cfg.world_rule(&wn);
                    add(s, "minecraft:grass_block", &format!("&a{wn}"), vec![format!("&7Enabled: {} | Mode: {:?}", wr.enabled, wr.mode), format!("&7Surface Y: {}", wr.surface_block_level), "&eClick to edit world flags".into()], &format!("world_flags:{wn}"));
                    s += 1;
                    if s >= 44 { break; }
                }
            }
            3 => {
                add(20, "minecraft:grass_block", "&aWilderness Default Flags", vec!["&7Open Flag GUI Studio".into()], "open_flags:wilderness");
                add(22, "minecraft:gold_block", "&eBasic Claim Defaults", vec!["&7Open Flag GUI Studio".into()], "open_flags:basic");
                add(24, "minecraft:red_concrete", "&cAdmin Claim Defaults", vec!["&7Open Flag GUI Studio".into()], "open_flags:admin");
                add(31, "minecraft:command_block", "&dGlobal Server Flags", vec!["&7Open Flag GUI Studio".into()], "open_flags:server");
            }
            4 => {
                add(19, "minecraft:golden_shovel", &format!("&eCreate Tool: {}", cfg.tools.create_tool_item), vec!["&7Click to edit".into()], "edit:create_tool_item");
                add(20, "minecraft:stick", &format!("&eInspect Tool: {}", cfg.tools.inspect_tool_item), vec!["&7Click to edit".into()], "edit:inspect_tool_item");
                add(21, "minecraft:end_rod", &format!("&eParticle Type: {}", cfg.visuals.particle_type), vec!["&7Click to edit".into()], "edit:particle_type");
                add(22, "minecraft:lantern", &format!("&eVisual Radius: {}", cfg.visuals.radius), vec!["&7Click to edit".into()], "edit:visual_radius");
                add(23, "minecraft:glowstone_dust", &format!("&eMax Particles: {}", cfg.visuals.max_particles), vec!["&7Click to edit".into()], "edit:max_particles");
            }
            5 => {
                add(19, "minecraft:gold_ingot", &format!("&eEconomy Mode: {}", cfg.economy.economy_mode), vec![], "toggle:economy_mode");
                add(20, "minecraft:emerald", &format!("&eBuy Price/Block: {}", cfg.economy.buy_price_per_block), vec!["&7Click to edit".into()], "edit:buy_price_per_block");
                add(21, "minecraft:gold_nugget", &format!("&eSell Refund Ratio: {}", cfg.economy.sell_refund_ratio), vec!["&70.0..=1.0".into()], "edit:sell_refund_ratio");
                add(22, "minecraft:clock", &format!("&eClaim Expiry: {}", cfg.expiration.enabled), vec![], "toggle:expiration_enabled");
                add(23, "minecraft:paper", &format!("&eDiscord Webhook: {}", cfg.webhook.enabled), vec!["&7Click to toggle".into()], "toggle:webhook_enabled");
            }
            6 => {
                for (s, (name, online)) in (19u32..).zip(crate::compat::integration_status()) {
                    add(
                        s,
                        if online { "minecraft:lime_dye" } else { "minecraft:gray_dye" },
                        &format!("{}{name}", if online { "&a" } else { "&7" }),
                        vec![format!("&7Status: {}", if online { "CONNECTED" } else { "NOT FOUND" })],
                        "noop",
                    );
                }
            }
            7 => {
                add(19, "minecraft:map", &format!("&eBlueMap Enabled: {}", cfg.bluemap.enabled), vec![], "toggle:bluemap_enabled");
                add(20, "minecraft:quartz_block", &format!("&e3D Extrude Regions: {}", cfg.bluemap.use_3d_regions), vec![], "toggle:bluemap_3d");
                add(21, "minecraft:glass_pane", &format!("&eHide Subdivisions: {}", cfg.bluemap.hide_subdivisions), vec![], "toggle:bluemap_hide_sub");
                add(23, "minecraft:emerald_block", "&a&lForce Sync BlueMap Now", vec!["&7Push all claims to bluemap.v1".into()], "action:bluemap_sync");
            }
            _ => {
                add(19, "minecraft:emerald", "&aHot-Reload Config", vec!["&7Re-read config.toml & lang/*.yml".into()], "action:reload");
                add(20, "minecraft:chest", "&bExport SQLite Backup", vec!["&7Atomic VACUUM INTO".into()], "action:backup");
                add(21, "minecraft:book", "&eMigrate Wizard: GP Classic", vec!["&7Dry-run import report".into()], "migrate:gp");
                add(22, "minecraft:writable_book", "&eMigrate Wizard: GP3D v20", vec!["&7Dry-run import report".into()], "migrate:gp3d");
                add(23, "minecraft:enchanted_book", "&eMigrate Wizard: GriefDefender", vec!["&7Dry-run import report".into()], "migrate:gd");
                add(25, "minecraft:tnt", "&cReset Config to Defaults", vec!["&72-step confirmation".into()], "action:reset_confirm");
            }
        }

        if let Some(back) = build_gui_item("minecraft:arrow", "&eBack to Hub", &[], false, g) {
            menu = menu.set(49, back);
        }
        self.open_menu(ctx, player, &menu, "admin_setup", 6, Screen::AdminSetup { section, slot_keys })
    }
}

pub fn handle_click(
    gui: &GuiManager,
    st: &Arc<ClaimCoreState>,
    player: Uuid,
    section: u8,
    slot_keys: &HashMap<u32, String>,
    su: u32,
) {
    let s = Arc::clone(st);
    if su < 9 {
        let next = su as u8;
        defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_admin_section(&s, c, player, next)); Ok(()) });
        return;
    }
    if su == 49 {
        defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_hub(&s, c, player)); Ok(()) });
        return;
    }
    let Some(key) = slot_keys.get(&su) else { return };

    if let Some(k) = key.strip_prefix("toggle:") {
        {
            let mut cfg = st.config.write();
            match k {
                "block_system" => {
                    cfg.general.block_system = match cfg.general.block_system {
                        BlockSystem::Area => BlockSystem::Volume,
                        BlockSystem::Volume => BlockSystem::Area,
                    };
                }
                "allow_3d_subdivisions" => cfg.claims.allow_3d_subdivisions = !cfg.claims.allow_3d_subdivisions,
                "allow_shaped_claims" => cfg.claims.allow_shaped_claims = !cfg.claims.allow_shaped_claims,
                "allow_merge_corridor" => cfg.claims.allow_merge_corridor = !cfg.claims.allow_merge_corridor,
                "auto_chest_claim_enabled" => cfg.claims.auto_chest_claim_enabled = !cfg.claims.auto_chest_claim_enabled,
                "temporary_campfire_claim" => cfg.modules.temporary_campfire_claim = !cfg.modules.temporary_campfire_claim,
                "rent_and_sell" => cfg.modules.rent_and_sell = !cfg.modules.rent_and_sell,
                "towns_and_plots" => cfg.modules.towns_and_plots = !cfg.modules.towns_and_plots,
                "combat_border" => cfg.combat_border.enabled = !cfg.combat_border.enabled,
                "economy_mode" => cfg.economy.economy_mode = !cfg.economy.economy_mode,
                "expiration_enabled" => cfg.expiration.enabled = !cfg.expiration.enabled,
                "webhook_enabled" => cfg.webhook.enabled = !cfg.webhook.enabled,
                "bluemap_enabled" => cfg.bluemap.enabled = !cfg.bluemap.enabled,
                "bluemap_3d" => cfg.bluemap.use_3d_regions = !cfg.bluemap.use_3d_regions,
                "bluemap_hide_sub" => cfg.bluemap.hide_subdivisions = !cfg.bluemap.hide_subdivisions,
                _ => {}
            }
            let _ = cfg.save_atomic(&st.data_dir);
        }
        let _ = st.rebuild_index();
        defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_admin_section(&s, c, player, section)); Ok(()) });
    } else if let Some(k) = key.strip_prefix("edit:") {
        gui.prompt_chat(st, player, ChatPrompt::AdminConfigValue { key: k.to_owned() }, &st.tr("admin.prompt_value", &[("key", k)]));
    } else if let Some(wn) = key.strip_prefix("world_flags:") {
        let w = wn.to_owned();
        defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags(&s, c, player, FlagScope::World(w), None, None, 0)); Ok(()) });
    } else if let Some(scope_s) = key.strip_prefix("open_flags:") {
        let scope = match scope_s {
            "wilderness" => FlagScope::ClaimTypeDefault(ClaimType::Wilderness),
            "basic" => FlagScope::ClaimTypeDefault(ClaimType::Basic),
            "admin" => FlagScope::ClaimTypeDefault(ClaimType::Admin),
            _ => FlagScope::Server,
        };
        defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags(&s, c, player, scope, None, None, 0)); Ok(()) });
    } else if let Some(src) = key.strip_prefix("migrate:") {
        gui.prompt_chat(st, player, ChatPrompt::MigratePath { source: src.to_owned() }, &format!("&eType path to {src} data directory for DRY-RUN report:"));
    } else {
        match key.as_str() {
            "action:bluemap_sync" => {
                let cfg = st.config.read().clone();
                match crate::bluemap::sync_all_to_bluemap(&cfg, &st.index()) {
                    Some(n) => {
                        let _ = Player::new(player).send(Text::mini(&st.tr("admin.bluemap_synced", &[("count", &n.to_string())])));
                    }
                    None => {
                        let _ = Player::new(player).send(Text::mini(&st.tr_raw("admin.bluemap_offline")));
                    }
                }
            }
            "action:reload" => {
                if let Ok((cl, w)) = st.reload() {
                    let _ = Player::new(player).send(Text::mini(&st.tr("admin.reloaded", &[("claims", &cl.to_string()), ("worlds", &w.to_string())])));
                }
            }
            "action:backup" => {
                let dest = st.data_dir.join(format!("backup_{}.db", Utc::now().timestamp()));
                if st.storage.backup_to(&dest).is_ok() {
                    let ps = dest.to_string_lossy().into_owned();
                    let _ = Player::new(player).send(Text::mini(&st.tr("admin.backup_ok", &[("path", &ps)])));
                }
            }
            "action:reset_confirm" => {
                defer_on_player(player, move |c| {
                    let _ = s_open(&s, |g| g.open_confirm(&s, c, player, ConfirmKind::ResetConfig, "Reset config.toml to defaults".to_owned()));
                    Ok(())
                });
            }
            _ => {}
        }
    }
}

pub fn apply_config_kv(st: &ClaimCoreState, player: Uuid, key: &str, raw_val: &str) {
    let ok = {
        let mut cfg = st.config.write();
        let parsed = match key {
            "initial_blocks" => raw_val.parse::<i64>().ok().map(|v| cfg.claims.initial_blocks = v.max(0)),
            "accrued_per_hour" => raw_val.parse::<i64>().ok().map(|v| cfg.claims.accrued_per_hour = v.max(0)),
            "max_accrued_blocks" => raw_val.parse::<i64>().ok().map(|v| cfg.claims.max_accrued_blocks = v.max(0)),
            "max_claims_per_player" => raw_val.parse::<u32>().ok().map(|v| cfg.claims.max_claims_per_player = v.max(1)),
            "min_gap" => raw_val.parse::<i32>().ok().map(|v| cfg.claims.min_distance_between_claims = v.max(0)),
            "create_tool_item" => {
                cfg.tools.create_tool_item = raw_val.to_owned();
                Some(())
            }
            "inspect_tool_item" => {
                cfg.tools.inspect_tool_item = raw_val.to_owned();
                Some(())
            }
            "particle_type" => {
                cfg.visuals.particle_type = raw_val.to_owned();
                Some(())
            }
            "visual_radius" => raw_val.parse::<i32>().ok().map(|v| cfg.visuals.radius = v.clamp(8, 256)),
            "max_particles" => raw_val.parse::<usize>().ok().map(|v| cfg.visuals.max_particles = v.clamp(16, 5000)),
            "buy_price_per_block" => raw_val.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).map(|v| cfg.economy.buy_price_per_block = v),
            "sell_refund_ratio" => raw_val.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)).map(|v| cfg.economy.sell_refund_ratio = v),
            _ => None,
        };
        if parsed.is_some() && cfg.validate().is_ok() {
            cfg.save_atomic(&st.data_dir).is_ok()
        } else {
            false
        }
    };
    if ok {
        let _ = st.rebuild_index();
        let _ = Player::new(player).send(Text::mini(&st.tr("admin.config_saved", &[("key", key), ("value", raw_val)])));
    } else {
        let _ = Player::new(player).send(Text::mini(&st.tr("common.invalid_number", &[("value", raw_val)])));
    }
}
