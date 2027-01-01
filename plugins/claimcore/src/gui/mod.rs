//! Full 54-slot Chest GUI Suite compatible with Java & Bedrock PE.
//!
//! Uses `abi_support::menu::OpenMenuTracker` and always schedules screen transitions via
//! `defer_on_player` / `defer_close_menu` so clicks inside `InventoryClick` never fail with
//! `WrongOwner`.

pub mod admin_setup;
pub mod flags;
pub mod resize;
pub mod shop;
pub mod trust;

use std::collections::HashMap;
use std::sync::Arc;

use abi_support::menu::{OpenMenuTracker, defer_close_menu, defer_on_player};
use chrono::Utc;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::event::{ClickEvent, DragEvent, MenuEvent, PlayerTextEvent};
use soulshale_plugin::prelude::*;

use crate::config::CurrencyKind;
use crate::flags::{FlagCategory, FlagScope};
use crate::migrate::{self, MigrateSource};
use crate::model::{ClaimId, ClaimType};
use crate::state::{ChatPrompt, ClaimCoreState, ConfirmKind, PendingConfirm, ToolMode};
use crate::storage::audit::format_log_entry;
use crate::tools::{build_gui_item, visualize_claim};
use crate::{PERM_ADMIN, PERM_SHOP};

/// Active screen displayed inside `ClaimCore`'s menu tracker.
#[derive(Clone, Debug)]
pub enum Screen {
    Hub,
    ClaimList {
        page: usize,
        slot_claims: HashMap<u32, ClaimId>,
    },
    ClaimInfo {
        claim_id: ClaimId,
    },
    Resize {
        claim_id: ClaimId,
    },
    Trust {
        claim_id: ClaimId,
        slot_subjects: HashMap<u32, (String, bool)>, // (subject, is_deny)
    },
    AutoTrust {
        slot_subjects: HashMap<u32, String>,
    },
    Flags {
        scope: FlagScope,
        category: Option<FlagCategory>,
        search: Option<String>,
        page: usize,
        show_presets: bool,
        slot_flags: HashMap<u32, String>,
        slot_presets: HashMap<u32, String>,
    },
    Shop {
        currency: CurrencyKind,
        quantity: i64,
    },
    ShopHistory,
    Settings,
    ClaimLog {
        claim_id: ClaimId,
    },
    Confirm {
        label: String,
    },
    AdminSetup {
        section: u8,
        slot_keys: HashMap<u32, String>,
    },
}

#[derive(Clone, Debug)]
pub struct GuiSession {
    pub top_size: u32,
    pub screen: Screen,
}

/// Manages all open `claimcore` Chest GUIs safely across threads.
#[derive(Debug, Default)]
pub struct GuiManager {
    sessions: OpenMenuTracker<GuiSession>,
}

impl GuiManager {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_player(&self, player: Uuid) {
        self.sessions.close(player);
    }

    pub fn clear_all(&self) {
        self.sessions.clear();
    }

    fn open_menu(
        &self,
        ctx: &Ctx<'_>,
        player: Uuid,
        menu: &Menu,
        menu_id: &str,
        rows: u32,
        screen: Screen,
    ) -> Result<()> {
        let cid = ctx.player(player).open(menu)?;
        self.sessions.open(
            player,
            cid,
            menu_id,
            format!("minecraft:generic_9x{rows}"),
            GuiSession {
                top_size: rows * 9,
                screen,
            },
        );
        Ok(())
    }

    pub fn fill_border(menu: &mut Menu, rows: u32, use_glyphs: bool) {
        let total = rows * 9;
        for s in 0..total {
            let r = s / 9;
            let c = s % 9;
            if (r == 0 || r == rows - 1 || c == 0 || c == 8)
                && let Some(item) =
                    build_gui_item("minecraft:gray_stained_glass_pane", " ", &[], false, use_glyphs)
            {
                let taken = std::mem::replace(menu, Menu::chest(rows, Text::plain("")));
                *menu = taken.set(s, item);
            }
        }
    }

    /// Opens the Player Hub Dashboard (`/claim` or `/claimhelp`).
    pub fn open_hub(&self, st: &ClaimCoreState, ctx: &Ctx<'_>, player: Uuid) -> Result<()> {
        let g = st.config.read().integrations.nieko_glyphs_enabled;
        let pname = Player::new(player).name().unwrap_or_default();
        let acc = st.ensure_account(player, &pname);
        let used = st.used_blocks(&acc.uuid);
        let rem = acc.total_blocks().saturating_sub(used);
        let claims_n = st
            .index()
            .claims_by_owner(&acc.uuid)
            .into_iter()
            .filter(|c| c.parent_id.is_none())
            .count();
        let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);

        let mut menu = Menu::chest(6, Text::legacy(&st.tr_raw("gui.hub_title")));
        Self::fill_border(&mut menu, 6, g);

        let set = |m: &mut Menu, slot: u32, mat: &str, name: &str, lore: Vec<String>, glow: bool| {
            if let Some(it) = build_gui_item(mat, name, &lore, glow, g) {
                let taken = std::mem::replace(m, Menu::chest(6, Text::plain("")));
                *m = taken.set(slot, it);
            }
        };

        set(
            &mut menu,
            4,
            "minecraft:gold_block",
            "&6&lClaimCore Account",
            vec![
                format!("&7Remaining blocks: &a{rem}"),
                format!("&7Used: &e{used} &7/ Total: &b{}", acc.total_blocks()),
                format!("&7Claims: &f{claims_n}"),
            ],
            true,
        );
        // Auto-claim presets row
        set(&mut menu, 10, "minecraft:lime_concrete", "&aAuto-Claim 10×10", vec!["&7Click to claim 10×10 here".into()], false);
        set(&mut menu, 11, "minecraft:emerald_block", "&aAuto-Claim 20×20", vec!["&7Click to claim 20×20 here".into()], false);
        set(&mut menu, 12, "minecraft:diamond_block", "&bAuto-Claim 30×30", vec!["&7Click to claim 30×30 here".into()], false);
        set(&mut menu, 13, "minecraft:oak_sign", "&eCustom Auto-Claim", vec!["&7Type side length in chat".into()], false);
        set(&mut menu, 15, "minecraft:golden_shovel", "&6Get Claim Tools", vec!["&7Shovel + Inspect Stick".into()], false);
        set(&mut menu, 16, "minecraft:stick", "&fCycle Shovel Mode", vec!["&7basic / 3dsubdivide / shaped / merge".into()], false);

        // Main management row
        set(&mut menu, 28, "minecraft:filled_map", "&aMy Claims", vec![format!("&7Owned: &f{claims_n}")], false);
        set(&mut menu, 29, "minecraft:compass", "&eManage Current Claim", vec!["&7Info / Resize / Trust / Flags".into()], false);
        set(&mut menu, 30, "minecraft:comparator", "&dFlag GUI Studio", vec!["&7Edit flags & 1-click presets".into()], false);
        set(&mut menu, 31, "minecraft:player_head", "&bDefault Auto-Trust", vec![format!("&7Defaults: &f{}", acc.auto_trust_defaults.len())], false);
        set(&mut menu, 32, "minecraft:gold_ingot", "&6Claim Block Shop", vec!["&7Buy / sell claim blocks".into()], false);
        set(&mut menu, 33, "minecraft:book", "&7Transaction History", vec!["&7View shop & transfer logs".into()], false);
        set(&mut menu, 34, "minecraft:redstone", "&fPersonal Settings", vec!["&7Visualizer, Titles, Alerts".into()], false);

        if is_admin {
            set(&mut menu, 40, "minecraft:command_block", "&c&lAdmin Setup Studio", vec!["&7Hot-reload all plugin config".into()], true);
        }
        set(&mut menu, 49, "minecraft:barrier", "&cClose", vec![], false);

        self.open_menu(ctx, player, &menu, "hub", 6, Screen::Hub)
    }

    pub fn open_claim_list(
        &self,
        st: &ClaimCoreState,
        ctx: &Ctx<'_>,
        player: Uuid,
        page: usize,
    ) -> Result<()> {
        let g = st.config.read().integrations.nieko_glyphs_enabled;
        let u = ClaimCoreState::uuid_str(player);
        let mut claims = st.index().claims_by_owner(&u);
        claims.sort_by_key(|c| c.id);
        let per_page = 28usize;
        let total_pages = claims.len().div_ceil(per_page).max(1);
        let cur = page.min(total_pages - 1);

        let mut menu = Menu::chest(6, Text::legacy(&st.tr_raw("gui.list_title")));
        Self::fill_border(&mut menu, 6, g);
        let mut slot_claims = HashMap::new();
        let slots: Vec<u32> = (1..=4u32).flat_map(|r| (1..=7u32).map(move |c| r * 9 + c)).collect();

        for (i, c) in claims.iter().skip(cur * per_page).take(per_page).enumerate() {
            let slot = slots[i];
            let (cx, cz) = c.bounds.center_xz();
            let lore = vec![
                format!("&7World: &f{}", c.world),
                format!("&7Type: &e{}", c.claim_type.as_str()),
                format!("&7Size: &b{} &7(Center: {:.0}, {:.0})", c.bounds.size_label(), cx, cz),
                format!("&7Trusted: &f{}", c.trusts.len()),
                "&eClick: Manage | Shift-Click: TP".into(),
            ];
            let mat = match c.claim_type {
                ClaimType::Admin => "minecraft:red_concrete",
                ClaimType::Subdivision => "minecraft:orange_concrete",
                ClaimType::Town => "minecraft:emerald_block",
                ClaimType::Plot => "minecraft:light_blue_concrete",
                _ => "minecraft:grass_block",
            };
            if let Some(it) = build_gui_item(mat, &format!("&6{} (#{})", c.display_name(), c.id), &lore, false, g) {
                menu = menu.set(slot, it);
                slot_claims.insert(slot, c.id);
            }
        }
        if cur > 0
            && let Some(prev) = build_gui_item("minecraft:arrow", "&ePrevious", &[], false, g)
        {
            menu = menu.set(48, prev);
        }
        if let Some(back) = build_gui_item("minecraft:oak_door", "&eBack to Hub", &[], false, g) {
            menu = menu.set(49, back);
        }
        if cur + 1 < total_pages
            && let Some(next) = build_gui_item("minecraft:arrow", "&eNext", &[], false, g)
        {
            menu = menu.set(50, next);
        }
        self.open_menu(ctx, player, &menu, "claim_list", 6, Screen::ClaimList { page: cur, slot_claims })
    }

    pub fn open_claim_info(
        &self,
        st: &ClaimCoreState,
        ctx: &Ctx<'_>,
        player: Uuid,
        claim_id: ClaimId,
    ) -> Result<()> {
        let g = st.config.read().integrations.nieko_glyphs_enabled;
        let Some(c) = st.index().claims.get(&claim_id).cloned() else {
            return Ok(());
        };
        let mut menu = Menu::chest(6, Text::legacy(&st.tr("gui.info_title", &[("id", &claim_id.to_string())])));
        Self::fill_border(&mut menu, 6, g);
        let set = |m: &mut Menu, slot: u32, mat: &str, name: &str, lore: Vec<String>| {
            if let Some(it) = build_gui_item(mat, name, &lore, false, g) {
                let taken = std::mem::replace(m, Menu::chest(6, Text::plain("")));
                *m = taken.set(slot, it);
            }
        };
        set(&mut menu, 4, "minecraft:grass_block", &format!("&6{} (#{})", c.display_name(), c.id), vec![
            format!("&7Owner: &f{}", c.owner_name),
            format!("&7World: &f{} | Type: &e{}", c.world, c.claim_type.as_str()),
            format!("&7Size: &b{}", c.bounds.size_label()),
            format!("&7Trusted: &f{} | Denied: &c{}", c.trusts.len(), c.denied.len()),
        ]);
        set(&mut menu, 19, "minecraft:ender_pearl", "&aTeleport Here", vec!["&7Go to claim spawn/center".into()]);
        set(&mut menu, 20, "minecraft:name_tag", "&eRename Claim", vec!["&7Type new name in chat".into()]);
        set(&mut menu, 21, "minecraft:red_bed", "&bSet Spawn Point", vec!["&7Uses your current position".into()]);
        set(&mut menu, 22, "minecraft:piston", "&6Resize Bounds", vec!["&74 directions + Y min/max".into()]);
        set(&mut menu, 23, "minecraft:player_head", "&aTrust Manager", vec!["&7Add / remove trusted & denied".into()]);
        set(&mut menu, 24, "minecraft:comparator", "&dFlag GUI Studio", vec!["&7Configure flags & presets".into()]);
        set(&mut menu, 25, "minecraft:beacon", "&bVisualize Border", vec!["&7Show fake blocks & particles".into()]);
        set(&mut menu, 31, "minecraft:writable_book", "&7Claim Log", vec!["&7View recent audit events".into()]);
        set(&mut menu, 33, "minecraft:tnt", "&cDelete Claim", vec!["&7Opens 2-step confirmation".into()]);
        set(&mut menu, 49, "minecraft:arrow", "&eBack", vec![]);
        self.open_menu(ctx, player, &menu, "claim_info", 6, Screen::ClaimInfo { claim_id })
    }

    pub fn open_settings(&self, st: &ClaimCoreState, ctx: &Ctx<'_>, player: Uuid) -> Result<()> {
        let g = st.config.read().integrations.nieko_glyphs_enabled;
        let acc = st.ensure_account(player, "");
        let mut menu = Menu::chest(3, Text::legacy(&st.tr_raw("gui.settings_title")));
        Self::fill_border(&mut menu, 3, g);
        let toggle = |on: bool| if on { "&aON" } else { "&cOFF" };
        if let Some(it) = build_gui_item("minecraft:beacon", &format!("&eVisualizer: {}", toggle(acc.visualizer_enabled)), &[format!("&7Mode: &b{}", acc.visualizer_mode)], acc.visualizer_enabled, g) {
            menu = menu.set(11, it);
        }
        if let Some(it) = build_gui_item("minecraft:painting", &format!("&eBorder Titles: {}", toggle(acc.border_titles_enabled)), &[], acc.border_titles_enabled, g) {
            menu = menu.set(13, it);
        }
        if let Some(it) = build_gui_item("minecraft:bell", &format!("&eEnter Alerts: {}", toggle(acc.enter_alerts_enabled)), &[], acc.enter_alerts_enabled, g) {
            menu = menu.set(15, it);
        }
        if let Some(it) = build_gui_item("minecraft:arrow", "&eBack", &[], false, g) {
            menu = menu.set(22, it);
        }
        self.open_menu(ctx, player, &menu, "settings", 3, Screen::Settings)
    }

    pub fn open_claim_log(&self, st: &ClaimCoreState, ctx: &Ctx<'_>, player: Uuid, claim_id: ClaimId) -> Result<()> {
        let g = st.config.read().integrations.nieko_glyphs_enabled;
        let mut menu = Menu::chest(6, Text::legacy(&st.tr("gui.claimlog_title", &[("id", &claim_id.to_string())])));
        Self::fill_border(&mut menu, 6, g);
        let rows = st.storage.query_logs_by_claim(claim_id, 28).unwrap_or_default();
        let slots: Vec<u32> = (1..=4u32).flat_map(|r| (1..=7u32).map(move |c| r * 9 + c)).collect();
        for (i, row) in rows.iter().enumerate() {
            let line = format_log_entry(row);
            if let Some(it) = build_gui_item("minecraft:paper", &format!("&e{} ({})", row.action, row.actor_name), &[line], false, g) {
                menu = menu.set(slots[i], it);
            }
        }
        if let Some(it) = build_gui_item("minecraft:arrow", "&eBack", &[], false, g) {
            menu = menu.set(49, it);
        }
        self.open_menu(ctx, player, &menu, "claim_log", 6, Screen::ClaimLog { claim_id })
    }

    pub fn open_confirm(&self, st: &ClaimCoreState, ctx: &Ctx<'_>, player: Uuid, kind: ConfirmKind, label: String) -> Result<()> {
        let g = st.config.read().integrations.nieko_glyphs_enabled;
        st.pending_confirms.insert(
            player.to_u128(),
            PendingConfirm {
                kind,
                expires_at_ms: Utc::now().timestamp_millis() + 30_000,
            },
        );
        let mut menu = Menu::chest(3, Text::legacy(&st.tr_raw("gui.confirm_title")));
        Self::fill_border(&mut menu, 3, g);
        if let Some(yes) = build_gui_item("minecraft:lime_concrete", "&a&lCONFIRM", &[format!("&7{label}")], true, g) {
            menu = menu.set(11, yes);
        }
        if let Some(no) = build_gui_item("minecraft:red_concrete", "&c&lCANCEL", &[], false, g) {
            menu = menu.set(15, no);
        }
        self.open_menu(ctx, player, &menu, "confirm", 3, Screen::Confirm { label })
    }

    pub fn on_click(
        &self,
        st: &Arc<ClaimCoreState>,
        _ctx: &Ctx<'_>,
        ev: &mut ClickEvent<'_>,
    ) -> Result<bool> {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return Ok(false);
        }
        let player = ev.player();
        let Some(sess) = self.sessions.get_cloned(player) else {
            return Ok(false);
        };
        if sess.menu_type != ev.menu_type() {
            return Ok(false);
        }
        ev.cancel();
        let slot = ev.slot();
        if slot < 0 || (slot as u32) >= sess.data.top_size {
            return Ok(true);
        }
        let su = slot as u32;
        let right = ev.button() == 1;
        let shift = ev.click() == soulshale_plugin::abi::events::click::QUICK_MOVE;

        match sess.data.screen {
            Screen::Hub => self.click_hub(st, player, su),
            Screen::ClaimList { page, slot_claims } => {
                if su == 48 && page > 0 {
                    let s = Arc::clone(st);
                    defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_claim_list(&s, c, player, page - 1)); Ok(()) });
                } else if su == 50 {
                    let s = Arc::clone(st);
                    defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_claim_list(&s, c, player, page + 1)); Ok(()) });
                } else if su == 49 {
                    let s = Arc::clone(st);
                    defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_hub(&s, c, player)); Ok(()) });
                } else if let Some(&cid) = slot_claims.get(&su) {
                    if shift {
                        defer_close_menu(player);
                        if let Some(cl) = st.index().claims.get(&cid)
                            && let Ok(w) = World::find(&cl.world)
                        {
                            let (cx, cz) = cl.bounds.center_xz();
                            let _ = Player::new(player).move_to(&Location {
                                world: w.0,
                                pos: Vec3 { x: cx, y: 80.0, z: cz },
                                yaw: 0.0,
                                pitch: 0.0,
                            });
                        }
                    } else {
                        let s = Arc::clone(st);
                        defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_claim_info(&s, c, player, cid)); Ok(()) });
                    }
                }
            }
            Screen::ClaimInfo { claim_id } => self.click_claim_info(st, player, claim_id, su),
            Screen::Resize { claim_id } => resize::handle_click(self, st, player, claim_id, su),
            Screen::Trust { claim_id, slot_subjects } => {
                trust::handle_click(self, st, player, claim_id, su, &slot_subjects)
            }
            Screen::AutoTrust { slot_subjects } => {
                trust::handle_auto_trust_click(self, st, player, su, &slot_subjects)
            }
            Screen::Flags {
                scope,
                category,
                search,
                page,
                show_presets,
                slot_flags,
                slot_presets,
            } => flags::handle_click(
                self,
                st,
                player,
                scope,
                category,
                search,
                page,
                show_presets,
                &slot_flags,
                &slot_presets,
                su,
                right,
                shift,
            ),
            Screen::Shop { currency, quantity } => {
                shop::handle_click(self, st, player, currency, quantity, su)
            }
            Screen::ShopHistory => {
                if su == 49 {
                    let s = Arc::clone(st);
                    defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_shop(&s, c, player)); Ok(()) });
                }
            }
            Screen::Settings => {
                let mut acc = st.ensure_account(player, "");
                match su {
                    11 => {
                        acc.visualizer_enabled = !acc.visualizer_enabled;
                        let _ = st.update_account(player, acc);
                    }
                    13 => {
                        acc.border_titles_enabled = !acc.border_titles_enabled;
                        let _ = st.update_account(player, acc);
                    }
                    15 => {
                        acc.enter_alerts_enabled = !acc.enter_alerts_enabled;
                        let _ = st.update_account(player, acc);
                    }
                    22 => {
                        let s = Arc::clone(st);
                        defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_hub(&s, c, player)); Ok(()) });
                        return Ok(true);
                    }
                    _ => return Ok(true),
                }
                let s = Arc::clone(st);
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_settings(&s, c, player)); Ok(()) });
            }
            Screen::ClaimLog { claim_id } => {
                if su == 49 {
                    let s = Arc::clone(st);
                    defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_claim_info(&s, c, player, claim_id)); Ok(()) });
                }
            }
            Screen::Confirm { .. } => {
                defer_close_menu(player);
                if su == 11
                    && let Some((_, conf)) = st.pending_confirms.remove(&player.to_u128())
                    && conf.expires_at_ms >= Utc::now().timestamp_millis()
                {
                    let pu = ClaimCoreState::uuid_str(player);
                    let pn = Player::new(player).name().unwrap_or_default();
                    match conf.kind {
                        ConfirmKind::AbandonClaim { claim_id } => {
                            let refund = st.delete_claim(claim_id, Some(&pu), &pn).unwrap_or(0);
                            let _ = Player::new(player).send(Text::mini(&st.tr(
                                "claims.deleted",
                                &[("id", &claim_id.to_string()), ("refund", &refund.to_string())],
                            )));
                        }
                        ConfirmKind::ResetConfig => {
                            let def = crate::config::ClaimCoreConfig::default();
                            let _ = def.save_atomic(&st.data_dir);
                            let _ = st.reload();
                        }
                        ConfirmKind::MigrateImport { source, path } => {
                            if let Some(ms) = MigrateSource::parse(&source) {
                                let _ = migrate::run_migration(
                                    ms,
                                    std::path::Path::new(&path),
                                    &st.storage,
                                    false,
                                );
                                let _ = st.rebuild_index();
                            }
                        }
                        ConfirmKind::TransferClaim { claim_id, to_uuid, to_name } => {
                            let detail = to_name.clone();
                            let _ = st.mutate_claim(claim_id, Some(&pu), &pn, "transfer", &detail, |cl| {
                                cl.owner_uuid = Some(to_uuid);
                                cl.owner_name = to_name;
                            });
                        }
                        ConfirmKind::DeleteAllClaims { target_uuid, .. } => {
                            for c in st.index().claims_by_owner(&target_uuid) {
                                let _ = st.delete_claim(c.id, Some(&pu), &pn);
                            }
                        }
                    }
                } else if su == 15 {
                    st.pending_confirms.remove(&player.to_u128());
                    let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.cancelled")));
                }
            }
            Screen::AdminSetup { section, slot_keys } => {
                admin_setup::handle_click(self, st, player, section, &slot_keys, su);
            }
        }
        Ok(true)
    }

    fn click_hub(&self, st: &Arc<ClaimCoreState>, player: Uuid, su: u32) {
        let s = Arc::clone(st);
        match su {
            10..=12 => {
                let sz = match su {
                    10 => 10,
                    11 => 20,
                    _ => 30,
                };
                defer_close_menu(player);
                if let Ok(loc) = Player::new(player).position() {
                    let world = st.world_name(loc.world);
                    let cx = loc.pos.x.floor() as i32;
                    let cz = loc.pos.z.floor() as i32;
                    let half = sz / 2;
                    let bounds = crate::geometry::ClaimBounds::rect_2d(
                        cx - half,
                        cz - half,
                        cx - half + sz - 1,
                        cz - half + sz - 1,
                    );
                    let pn = Player::new(player).name().unwrap_or_default();
                    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
                    match st.create_claim(Some((player, &pn)), &world, None, ClaimType::Basic, bounds, None, is_admin) {
                        Ok(c) => {
                            let _ = Player::new(player).send(Text::mini(&st.tr(
                                "claims.created",
                                &[("id", &c.id.to_string()), ("size", &c.bounds.size_label()), ("cost", &c.bounds.area_2d().to_string())],
                            )));
                            visualize_claim(st, player, &c, loc.pos.y.floor() as i32);
                        }
                        Err(e) => { let _ = Player::new(player).send(Text::legacy(&format!("&c{e}"))); }
                    }
                }
            }
            13 => {
                self.prompt_chat(st, player, ChatPrompt::AutoClaimSize, "&aType auto-claim side length (e.g. 25):");
            }
            15 => {
                let cfg = st.config.read().tools.clone();
                if st.check_cooldown(player, "tool", cfg.tool_cooldown_secs).is_none() {
                    defer_on_player(player, move |c| {
                        if let Ok(it) = ItemStack::of(&cfg.create_tool_item, 1) { let _ = c.player(player).give(&it); }
                        if let Ok(sk) = ItemStack::of(&cfg.inspect_tool_item, 1) { let _ = c.player(player).give(&sk); }
                        let _ = c.player(player).close_menu();
                        Ok(())
                    });
                }
            }
            16 => {
                let next = match st.tool_modes.get(&player.to_u128()).map_or(ToolMode::Basic, |m| *m) {
                    ToolMode::Basic => ToolMode::Subdivide2D,
                    ToolMode::Subdivide2D => ToolMode::Subdivide3D,
                    ToolMode::Subdivide3D => ToolMode::Shaped,
                    ToolMode::Shaped => ToolMode::Merge,
                    _ => ToolMode::Basic,
                };
                st.tool_modes.insert(player.to_u128(), next);
                let _ = Player::new(player).send(Text::mini(&st.tr("claims.tool_mode", &[("mode", next.as_str())])));
            }
            28 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_claim_list(&s, c, player, 0)); Ok(()) }),
            29 => {
                if let Ok(loc) = Player::new(player).position() {
                    let world = st.world_name(loc.world);
                    if let Some(cl) = st.index().claim_at(&world, loc.pos.x.floor() as i32, loc.pos.y.floor() as i32, loc.pos.z.floor() as i32) {
                        let cid = cl.id;
                        defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_claim_info(&s, c, player, cid)); Ok(()) });
                    } else {
                        let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.not_in_claim")));
                    }
                }
            }
            30 => {
                let scope = Player::new(player)
                    .position()
                    .ok()
                    .and_then(|loc| {
                        let w = st.world_name(loc.world);
                        st.index()
                            .claim_at(&w, loc.pos.x.floor() as i32, loc.pos.y.floor() as i32, loc.pos.z.floor() as i32)
                            .map(|c| FlagScope::Claim(c.id))
                    })
                    .unwrap_or(FlagScope::Server);
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags(&s, c, player, scope, None, None, 0)); Ok(()) });
            }
            31 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_auto_trust(&s, c, player)); Ok(()) }),
            32 if Player::new(player).has_permission(PERM_SHOP).unwrap_or(true) => {
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_shop(&s, c, player)); Ok(()) });
            }
            33 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_shop_history(&s, c, player)); Ok(()) }),
            34 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_settings(&s, c, player)); Ok(()) }),
            40 if Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false) => {
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_admin_setup(&s, c, player)); Ok(()) });
            }
            49 => defer_close_menu(player),
            _ => {}
        }
    }

    fn click_claim_info(&self, st: &Arc<ClaimCoreState>, player: Uuid, cid: ClaimId, su: u32) {
        let s = Arc::clone(st);
        match su {
            19 => {
                defer_close_menu(player);
                if let Some(cl) = st.index().claims.get(&cid)
                    && let Ok(w) = World::find(&cl.world)
                {
                    let (cx, cz) = cl.bounds.center_xz();
                    let (x, y, z) = cl.spawn.as_ref().map_or((cx, 80.0, cz), |sp| (sp.x, sp.y, sp.z));
                    let _ = Player::new(player).move_to(&Location { world: w.0, pos: Vec3 { x, y, z }, yaw: 0.0, pitch: 0.0 });
                }
            }
            20 => self.prompt_chat(st, player, ChatPrompt::ClaimRename { claim_id: cid }, "&eType new claim name in chat (or 'cancel'):"),
            21 => {
                if let Ok(loc) = Player::new(player).position() {
                    let pu = ClaimCoreState::uuid_str(player);
                    let pn = Player::new(player).name().unwrap_or_default();
                    let _ = st.mutate_claim(cid, Some(&pu), &pn, "setspawn", "", |cl| {
                        cl.spawn = Some(crate::model::ClaimSpawn { x: loc.pos.x, y: loc.pos.y, z: loc.pos.z, yaw: loc.yaw, pitch: loc.pitch });
                    });
                    let _ = Player::new(player).send(Text::mini(&st.tr("claims.spawn_set", &[("id", &cid.to_string())])));
                }
            }
            22 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_resize(&s, c, player, cid)); Ok(()) }),
            23 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_trust(&s, c, player, cid)); Ok(()) }),
            24 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags(&s, c, player, FlagScope::Claim(cid), None, None, 0)); Ok(()) }),
            25 => {
                defer_close_menu(player);
                if let Some(cl) = st.index().claims.get(&cid) {
                    let y = Player::new(player).position().map(|l| l.pos.y.floor() as i32).unwrap_or(64);
                    visualize_claim(st, player, cl, y);
                }
            }
            31 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_claim_log(&s, c, player, cid)); Ok(()) }),
            33 => defer_on_player(player, move |c| {
                let _ = s_open(&s, |g| g.open_confirm(&s, c, player, ConfirmKind::AbandonClaim { claim_id: cid }, format!("Delete claim #{cid}")));
                Ok(())
            }),
            49 => defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_claim_list(&s, c, player, 0)); Ok(()) }),
            _ => {}
        }
    }

    pub fn prompt_chat(&self, _st: &ClaimCoreState, player: Uuid, prompt: ChatPrompt, msg: &str) {
        _st.chat_prompts.insert(
            player.to_u128(),
            (prompt, Utc::now().timestamp_millis() + 60_000),
        );
        defer_close_menu(player);
        let _ = Player::new(player).send(Text::legacy(msg));
    }

    pub fn on_drag(&self, ev: &mut DragEvent<'_>) -> bool {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return false;
        }
        if let Some(sess) = self.sessions.get_cloned(ev.player())
            && sess.menu_type == ev.menu_type()
        {
            LockedSlots::top(sess.data.top_size).guard_drag(ev);
            return true;
        }
        false
    }

    pub fn on_close(&self, ev: &MenuEvent<'_>) {
        self.sessions.close_if_container(ev.player(), ev.container());
    }

    pub fn on_chat(&self, st: &Arc<ClaimCoreState>, ev: &mut PlayerTextEvent<'_>) -> bool {
        let player = ev.player();
        let Some((_, (prompt, exp))) = st.chat_prompts.remove(&player.to_u128()) else {
            return false;
        };
        if Utc::now().timestamp_millis() > exp {
            let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.timeout")));
            return false;
        }
        ev.cancel();
        let input = ev.text().trim();
        if input.eq_ignore_ascii_case("cancel") {
            let _ = Player::new(player).send(Text::mini(&st.tr_raw("common.cancelled")));
            return true;
        }

        let pu = ClaimCoreState::uuid_str(player);
        let pn = Player::new(player).name().unwrap_or_default();
        match prompt {
            ChatPrompt::AutoClaimSize => {
                if let Ok(sz) = input.parse::<i32>()
                    && (5..=500).contains(&sz)
                    && let Ok(loc) = Player::new(player).position()
                {
                    let world = st.world_name(loc.world);
                    let cx = loc.pos.x.floor() as i32;
                    let cz = loc.pos.z.floor() as i32;
                    let half = sz / 2;
                    let bounds = crate::geometry::ClaimBounds::rect_2d(
                        cx - half, cz - half, cx - half + sz - 1, cz - half + sz - 1,
                    );
                    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
                    match st.create_claim(Some((player, &pn)), &world, None, ClaimType::Basic, bounds, None, is_admin) {
                        Ok(c) => {
                            let _ = Player::new(player).send(Text::mini(&st.tr(
                                "claims.created",
                                &[("id", &c.id.to_string()), ("size", &c.bounds.size_label()), ("cost", &c.bounds.area_2d().to_string())],
                            )));
                        }
                        Err(e) => { let _ = Player::new(player).send(Text::legacy(&format!("&c{e}"))); }
                    }
                }
            }
            ChatPrompt::ClaimRename { claim_id } => {
                let _ = st.mutate_claim(claim_id, Some(&pu), &pn, "rename", input, |cl| {
                    cl.name = (!input.is_empty()).then(|| input.to_owned());
                });
                let _ = Player::new(player).send(Text::mini(&st.tr("claims.renamed", &[("id", &claim_id.to_string()), ("name", input)])));
            }
            ChatPrompt::FlagSearch { scope } => {
                let q = (!input.eq_ignore_ascii_case("clear") && !input.is_empty()).then(|| input.to_owned());
                let s = Arc::clone(st);
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags(&s, c, player, scope, None, q, 0)); Ok(()) });
            }
            ChatPrompt::FlagParam { scope, flag_id } => {
                flags::apply_flag_value(st, player, &scope, &flag_id, if input.eq_ignore_ascii_case("clear") { None } else { Some(input) });
                let s = Arc::clone(st);
                defer_on_player(player, move |c| { let _ = s_open(&s, |g| g.open_flags(&s, c, player, scope, None, None, 0)); Ok(()) });
            }
            ChatPrompt::TrustAddName { claim_id, level, is_deny } => {
                if let Some((tu, tn)) = crate::tools::commands::resolve_player_uuid(st, input) {
                    let _ = st.mutate_claim(claim_id, Some(&pu), &pn, if is_deny { "deny" } else { "trust" }, &tn, |cl| {
                        if is_deny {
                            cl.trusts.remove(&tu);
                            cl.denied.insert(tu);
                        } else {
                            cl.denied.remove(&tu);
                            cl.trusts.insert(tu, level);
                        }
                    });
                }
            }
            ChatPrompt::AutoTrustAddName { level } => {
                if let Some((tu, _)) = crate::tools::commands::resolve_player_uuid(st, input) {
                    let mut acc = st.ensure_account(player, &pn);
                    acc.auto_trust_defaults.insert(tu, level);
                    let _ = st.update_account(player, acc);
                }
            }
            ChatPrompt::ShopQuantity { buying } => {
                if let Ok(qty) = input.parse::<i64>()
                    && qty > 0
                {
                    let cur = st.config.read().economy.default_currency;
                    shop::execute_tx(st, player, cur, qty, buying);
                }
            }
            ChatPrompt::AdminConfigValue { key } => {
                admin_setup::apply_config_kv(st, player, &key, input);
            }
            ChatPrompt::MigratePath { source } => {
                if let Some(ms) = MigrateSource::parse(&source) {
                    match migrate::run_migration(ms, std::path::Path::new(input), &st.storage, true) {
                        Ok(rep) => {
                            let _ = Player::new(player).send(Text::mini(&st.tr(
                                "admin.migrate_report",
                                &[
                                    ("source", &rep.source),
                                    ("claims", &rep.claims_parsed.to_string()),
                                    ("players", &rep.players_parsed.to_string()),
                                    ("warnings", &rep.warnings.len().to_string()),
                                    ("dry", "true"),
                                ],
                            )));
                        }
                        Err(e) => { let _ = Player::new(player).send(Text::legacy(&format!("&c{e}"))); }
                    }
                }
            }
        }
        true
    }
}

/// Helper invoking `GuiManager` from deferred player callbacks without holding extra state arcs.
pub fn s_open<R>(st: &Arc<ClaimCoreState>, f: impl FnOnce(&GuiManager) -> R) -> Option<R> {
    let _ = st;
    GLOBAL_GUI.get().map(|gui| f(gui.as_ref()))
}

static GLOBAL_GUI: std::sync::OnceLock<Arc<GuiManager>> = std::sync::OnceLock::new();

pub fn install_global_gui(gui: Arc<GuiManager>) {
    let _ = GLOBAL_GUI.set(gui);
}
