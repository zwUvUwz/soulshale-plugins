//! Interactive `/rtp gui` selector menu displaying enabled worlds, configured locations,
//! popular biomes, live economy costs, cooldown remaining, and ready queue counts.

use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::event::{ClickEvent, DragEvent, MenuEvent};
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::Economy;
use soulshale_plugin::{Menu, Owner, Player, Text, scheduler};

use crate::WildRtp;
use crate::engine::{RtpRequest, find_world_by_name, start_rtp_detached, world_name};
use crate::locale::format_duration;
use crate::placeholders::format_price;
use crate::storage::{CooldownStatus, now_epoch_ms};

/// Inventory menu type used by `/rtp gui` (6 rows × 9 columns = 54 slots).
pub const GUI_MENU_TYPE: &str = "minecraft:generic_9x6";
const GUI_SIZE: usize = 54;

/// Action bound to a clickable slot inside an open `/rtp gui` session.
#[derive(Clone, Debug)]
pub enum GuiAction {
    /// RTP into the specified world (optional biome filter).
    WorldRtp { world: String, biomes: Vec<String> },
    /// RTP to a named `locations.yml` region.
    LocationRtp { name: String },
    /// Trigger `/rtp back` (immediate Flashback return).
    FlashbackReturn,
    /// Trigger party RTP if leading a party.
    PartyRtp,
    /// Close the menu.
    Close,
}

/// Active GUI session metadata per player.
#[derive(Clone, Debug)]
pub struct GuiSession {
    /// Slot index → action binding.
    pub bindings: Vec<Option<GuiAction>>,
}

/// Tracks open `/rtp gui` menus with safe `container_id` + `menu_type()` validation.
#[derive(Debug, Default)]
pub struct RtpGuiManager {
    sessions: Arc<OpenMenuTracker<GuiSession>>,
}

impl RtpGuiManager {
    /// Creates an empty GUI session tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Removes a player's tracked GUI session.
    pub fn remove(&self, raw_uuid: Uuid) {
        self.sessions.close(raw_uuid);
    }

    /// Clears all tracked GUI sessions (called on disable).
    pub fn clear_all(&self) {
        self.sessions.clear();
    }

    /// Builds and opens the 54-slot `/rtp gui` selector for `raw_uuid`.
    pub fn open(&self, plugin: &WildRtp, raw_uuid: Uuid) -> Result<()> {
        let std_id = crate::addons::std_uuid(raw_uuid);
        let rt = plugin.runtime();
        let now_ms = now_epoch_ms();
        let player = Player::new(raw_uuid);
        let bypass_cd = player.has_permission("wildrtp.bypass.cooldown").unwrap_or(false);
        let bypass_cost = player.has_permission("wildrtp.bypass.economy").unwrap_or(false)
            || player.has_permission("wildrtp.eco.bypass").unwrap_or(false);
        let econ_ok = Economy::available();
        let cd_cfg = &rt.bundle.main.settings.cooldown;
        let tf = &rt.bundle.placeholders.time_format;

        let mut bindings: Vec<Option<GuiAction>> = vec![None; GUI_SIZE];
        let mut menu = Menu::chest(6, Text::legacy("§6§l✦ §e§lWildRTP §8— §7Chọn điểm dịch chuyển"));

        // Background filler glass panes on border slots.
        for slot in 0..GUI_SIZE {
            let row = slot / 9;
            let col = slot % 9;
            if (row == 0 || row == 5 || col == 0 || col == 8)
                && let Ok(filler) = make_item("minecraft:gray_stained_glass_pane", "§8 ", &[], false)
            {
                menu = menu.set(slot as u32, filler);
            }
        }

        // Row 1 (slots 10..=16): Enabled worlds.
        let mut world_names: Vec<String> = World::all()
            .unwrap_or_default()
            .into_iter()
            .map(world_name)
            .filter(|w| rt.bundle.is_world_enabled(w))
            .collect();
        world_names.sort();
        world_names.dedup();
        if world_names.is_empty() {
            for w in ["world", "world_nether", "world_the_end"] {
                if rt.bundle.is_world_enabled(w) && find_world_by_name(w).is_ok() {
                    world_names.push(w.to_owned());
                }
            }
        }

        for (idx, wname) in world_names.into_iter().take(7).enumerate() {
            let slot = 10 + idx;
            let params = rt.bundle.resolve_world_params(&wname, &[], None);
            let queued = plugin.storage().queue_count(Some(&params.world)).unwrap_or(0);
            let cd_line = if bypass_cd {
                "§aSẵn sàng (bypass)".to_owned()
            } else {
                match plugin.storage().check_cooldown(
                    std_id,
                    &params.world,
                    cd_cfg.enabled,
                    params.cooldown_secs,
                    cd_cfg.per_world,
                    cd_cfg.lock_after,
                    now_ms,
                ) {
                    Ok(CooldownStatus::Ready) => "§aSẵn sàng".to_owned(),
                    Ok(CooldownStatus::CoolingDown(s)) => {
                        format!("§cChờ {}", format_duration(s, tf))
                    }
                    Ok(CooldownStatus::Locked) => "§4Đã khóa lượt".to_owned(),
                    Err(_) => "§7Không rõ".to_owned(),
                }
            };
            let price_line = if bypass_cost || !econ_ok || params.price <= 0.0 {
                "§aMiễn phí".to_owned()
            } else {
                format!("§6${}", format_price(params.price))
            };
            let (mat, label) = world_icon(&wname);
            let lore = vec![
                format!("§7Thế giới: §f{}", params.world),
                format!(
                    "§7Bán kính: §b{}–{}m §8({})",
                    params.min_radius,
                    params.max_radius,
                    format!("{:?}", params.shape).to_lowercase()
                ),
                format!("§7Phí: {price_line}"),
                format!("§7Trạng thái: {cd_line}"),
                format!("§7Hàng đợi sẵn sàng: §e{queued} điểm"),
                String::new(),
                "§a▶ Click để dịch chuyển ngẫu nhiên!".to_owned(),
            ];
            if let Ok(item) = make_item(mat, label, &lore, queued > 0) {
                menu = menu.set(slot as u32, item);
                bindings[slot] = Some(GuiAction::WorldRtp {
                    world: wname,
                    biomes: Vec::new(),
                });
            }
        }

        // Row 2 (slots 19..=25): Named locations from `locations.yml`.
        let mut locs: Vec<_> = rt.bundle.locations.locations.values().cloned().collect();
        locs.sort_by(|a, b| a.name.cmp(&b.name));
        for (idx, loc) in locs.into_iter().take(7).enumerate() {
            let slot = 19 + idx;
            let lore = vec![
                format!("§7Thế giới: §f{}", loc.world),
                format!("§7Bán kính: §b{}–{}m", loc.min_radius, loc.max_radius),
                if loc.biomes.is_empty() {
                    "§7Biome: §fTất cả".to_owned()
                } else {
                    format!("§7Biome: §a{}", loc.biomes.join(", "))
                },
                String::new(),
                "§a▶ Click để tới vùng này!".to_owned(),
            ];
            if let Ok(item) = make_item(
                "minecraft:compass",
                &format!("§bVùng: §f{}", loc.name),
                &lore,
                false,
            ) {
                menu = menu.set(slot as u32, item);
                bindings[slot] = Some(GuiAction::LocationRtp { name: loc.name });
            }
        }

        // Row 3 (slots 28..=34): Quick popular biomes in Overworld/current world.
        const BIOMES: &[(&str, &str, &str)] = &[
            ("plains", "minecraft:grass_block", "§aĐồng bằng (Plains)"),
            ("forest", "minecraft:oak_sapling", "§2Rừng sồi (Forest)"),
            ("cherry_grove", "minecraft:cherry_sapling", "§dRừng anh đào"),
            ("desert", "minecraft:sand", "§eSa mạc (Desert)"),
            ("snowy_plains", "minecraft:snow_block", "§fTuyết nguyên"),
            ("jungle", "minecraft:jungle_sapling", "§2Rừng rậm (Jungle)"),
            ("ocean", "minecraft:heart_of_the_sea", "§9Đại dương (Ocean)"),
        ];
        for (idx, &(biome_id, mat, label)) in BIOMES.iter().enumerate() {
            let slot = 28 + idx;
            let lore = vec![
                format!("§7Biome mục tiêu: §f{biome_id}"),
                String::new(),
                "§a▶ Click để tìm đúng biome này!".to_owned(),
            ];
            if let Ok(item) = make_item(mat, label, &lore, false) {
                menu = menu.set(slot as u32, item);
                bindings[slot] = Some(GuiAction::WorldRtp {
                    world: String::new(),
                    biomes: vec![biome_id.to_owned()],
                });
            }
        }

        // Row 4 / Bottom controls: Flashback (slot 39), Party RTP (slot 41), Close (slot 49).
        if let Some(rem) = plugin.addons().flashback().remaining_secs(std_id, now_ms) {
            let lore = vec![
                format!("§7Thời gian còn lại: §e{rem}s"),
                "§a▶ Click để quay về chỗ cũ ngay (/rtp back)".to_owned(),
            ];
            if let Ok(item) = make_item("minecraft:ender_pearl", "§e⏪ Flashback Quay Về", &lore, true) {
                menu = menu.set(39, item);
                bindings[39] = Some(GuiAction::FlashbackReturn);
            }
        }
        if let Some(party) = plugin.addons().get_party_for_player(std_id) {
            let lore = vec![
                format!("§7Thành viên: §f{}", party.members.len() + 1),
                "§a▶ Click để cả nhóm cùng RTP (/rtp party tp)".to_owned(),
            ];
            if let Ok(item) = make_item("minecraft:beacon", "§b★ Party RTP", &lore, true) {
                menu = menu.set(41, item);
                bindings[41] = Some(GuiAction::PartyRtp);
            }
        }
        if let Ok(close_item) = make_item("minecraft:barrier", "§cĐóng Menu", &[], false) {
            menu = menu.set(49, close_item);
            bindings[49] = Some(GuiAction::Close);
        }

        let sessions = Arc::clone(&self.sessions);
        let _ = scheduler::run_on(Owner::of_entity(raw_uuid), 0, move |ctx| {
            let cid = ctx.player(raw_uuid).open(&menu)?;
            sessions.open(
                raw_uuid,
                cid,
                "wildrtp_gui",
                GUI_MENU_TYPE,
                GuiSession { bindings },
            );
            Ok(())
        });
        Ok(())
    }

    /// Handles `InventoryClick` safely, verifying exact `menu_type()` and plugin flag.
    pub fn on_click(&self, plugin: &WildRtp, ev: &mut ClickEvent<'_>) {
        let raw_uuid = ev.player();
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return;
        }
        let Some(sess) = self.sessions.get_cloned(raw_uuid) else {
            return;
        };
        if ev.menu_type() != sess.menu_type {
            return;
        }
        ev.cancel();
        let slot = ev.slot() as usize;
        if slot >= GUI_SIZE {
            return;
        }
        let Some(action) = sess.data.bindings.get(slot).and_then(Clone::clone) else {
            return;
        };
        self.sessions.close(raw_uuid);
        let std_id = crate::addons::std_uuid(raw_uuid);

        let _ = scheduler::run_on(Owner::of_entity(raw_uuid), 0, move |ctx| {
            let _ = ctx.player(raw_uuid).close_menu();
            Ok(())
        });

        let player = Player::new(raw_uuid);
        let bypass_cd = player.has_permission("wildrtp.bypass.cooldown").unwrap_or(false);
        let bypass_delay = player.has_permission("wildrtp.bypass.delay").unwrap_or(false);
        let bypass_cost = player.has_permission("wildrtp.bypass.economy").unwrap_or(false)
            || player.has_permission("wildrtp.eco.bypass").unwrap_or(false);

        match action {
            GuiAction::Close => {}
            GuiAction::FlashbackReturn => {
                crate::addons::commands::execute_flashback_return(plugin, raw_uuid);
            }
            GuiAction::PartyRtp => {
                let req = RtpRequest {
                    player: std_id,
                    target_world: None,
                    biomes: Vec::new(),
                    location_name: None,
                    bypass_cooldown: bypass_cd,
                    bypass_delay,
                    bypass_cost,
                    initiator: None,
                    consume_stick_hand: None,
                    include_party: true,
                };
                start_rtp_detached(
                    plugin.runtime_handle(),
                    Arc::clone(plugin.storage()),
                    Arc::clone(plugin.active()),
                    Arc::clone(plugin.service_state()),
                    Arc::clone(plugin.addons()),
                    req,
                );
            }
            GuiAction::WorldRtp { world, biomes } => {
                let target_world = (!world.is_empty()).then_some(world);
                let req = RtpRequest {
                    player: std_id,
                    target_world,
                    biomes,
                    location_name: None,
                    bypass_cooldown: bypass_cd,
                    bypass_delay,
                    bypass_cost,
                    initiator: None,
                    consume_stick_hand: None,
                    include_party: true,
                };
                start_rtp_detached(
                    plugin.runtime_handle(),
                    Arc::clone(plugin.storage()),
                    Arc::clone(plugin.active()),
                    Arc::clone(plugin.service_state()),
                    Arc::clone(plugin.addons()),
                    req,
                );
            }
            GuiAction::LocationRtp { name } => {
                let req = RtpRequest {
                    player: std_id,
                    target_world: None,
                    biomes: Vec::new(),
                    location_name: Some(name),
                    bypass_cooldown: bypass_cd,
                    bypass_delay,
                    bypass_cost,
                    initiator: None,
                    consume_stick_hand: None,
                    include_party: true,
                };
                start_rtp_detached(
                    plugin.runtime_handle(),
                    Arc::clone(plugin.storage()),
                    Arc::clone(plugin.active()),
                    Arc::clone(plugin.service_state()),
                    Arc::clone(plugin.addons()),
                    req,
                );
            }
        }
    }

    /// Blocks dragging items inside `/rtp gui`.
    pub fn on_drag(&self, ev: &mut DragEvent<'_>) {
        let raw_uuid = ev.player();
        if let Some(sess) = self.sessions.get_cloned(raw_uuid)
            && ev.menu_type() == sess.menu_type
        {
            ev.cancel();
        }
    }

    /// Removes session tracking when the player closes `/rtp gui`.
    pub fn on_close(&self, ev: &MenuEvent<'_>) {
        if ev.flags() & menu_flag::REPLACED != 0 {
            return;
        }
        self.sessions.close(ev.player());
    }
}

fn world_icon(wname: &str) -> (&'static str, &'static str) {
    let lower = wname.to_ascii_lowercase();
    if lower.contains("nether") {
        ("minecraft:netherrack", "§c§lĐịa Ngục (Nether)")
    } else if lower.contains("end") {
        ("minecraft:end_stone", "§5§lThế Giới End")
    } else if lower.contains("resource") || lower.contains("farm") || lower.contains("mine") {
        ("minecraft:diamond_pickaxe", "§b§lThế Giới Tài Nguyên")
    } else {
        ("minecraft:grass_block", "§a§lThế Giới Chính")
    }
}

fn make_item(mat: &str, name: &str, lore: &[String], glint: bool) -> Result<ItemStack> {
    let stack = ItemStack::of(mat, 1)?;
    let meta = ItemMeta::new()
        .name(Text::legacy(name))
        .lore(lore.iter().map(|l| Text::legacy(l)))
        .glint(glint);
    stack.apply(&meta)?;
    Ok(stack)
}
