//! Interactive chest GUIs backed by `abi_support::menu::OpenMenuTracker`.
//!
//! Three views matching AxInventoryRestore:
//! 1. **Categories GUI** (`ALL`, `DEATH`, `JOIN`, `QUIT`, `WORLD_CHANGE`, `MANUAL`).
//! 2. **Backup List GUI** (paginated timestamps, world, coords, reason, XP level).
//! 3. **Backup Preview & Restore GUI** (saved inventory + armor + offhand + action buttons).

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{ItemMeta, ItemStack, Menu, Player};

use crate::config::{AxConfig, BackupReason};
use crate::model::{BackupSnapshot, BackupSummary};
use crate::snapshot::{decode_saved_item, export_shulker_to_player, parse_abi_uuid, restore_to_player, teleport_to_snapshot};
use crate::storage::BackupStorage;

/// Active GUI view kind stored inside [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub enum GuiView {
    /// Category / reason selector menu.
    Categories {
        /// Target player UUID.
        target_uuid: String,
        /// Target player name.
        target_name: String,
        /// Displayed categories in slot order.
        categories: Vec<(u32, BackupReason)>,
    },
    /// Paginated backup list for a player & optional reason filter.
    List {
        /// Target player UUID.
        target_uuid: String,
        /// Target player name.
        target_name: String,
        /// Active reason filter (`None` or `"ALL"` shows all).
        reason_filter: Option<String>,
        /// Zero-based page index.
        page: usize,
        /// Mapping from chest slot to backup id.
        entries: Vec<(u32, i64)>,
    },
    /// Detailed preview & quick-restore screen for a single backup.
    Preview {
        /// Backup id being inspected.
        backup_id: i64,
        /// Target player UUID (for Back navigation).
        target_uuid: String,
        /// Target player name (for Back navigation).
        target_name: String,
        /// Previous reason filter.
        reason_filter: Option<String>,
        /// Previous list page.
        page: usize,
    },
}

/// Action button slots in the 6-row (54-slot) Backup Preview GUI.
pub const SLOT_BACK: u32 = 45;
/// Restore inventory + armor + offhand + XP.
pub const SLOT_RESTORE_ALL: u32 = 47;
/// Restore items only (keep current XP).
pub const SLOT_RESTORE_ITEMS: u32 = 48;
/// Teleport staff to snapshot location.
pub const SLOT_TELEPORT: u32 = 49;
/// Export items as shulker box summary item(s).
pub const SLOT_EXPORT_SHULKER: u32 = 50;
/// Delete this backup permanently.
pub const SLOT_DELETE: u32 = 52;
/// Close menu button.
pub const SLOT_CLOSE: u32 = 53;

/// Per-plugin GUI session tracker.
#[derive(Clone, Debug, Default)]
pub struct InvRestoreGui {
    /// Active open plugin menus keyed by viewer UUID.
    pub sessions: std::sync::Arc<OpenMenuTracker<GuiView>>,
}

impl InvRestoreGui {
    fn clone_sessions(&self) -> Self {
        Self {
            sessions: std::sync::Arc::clone(&self.sessions),
        }
    }
    /// Creates an empty GUI manager.
    pub fn new() -> Self {
        Self {
            sessions: std::sync::Arc::new(OpenMenuTracker::new()),
        }
    }

    /// Opens the Categories / Reason Filter GUI for `viewer`.
    pub fn open_categories(
        &self,
        ctx: &Ctx<'_>,
        viewer: soulshale_plugin::abi::Uuid,
        storage: &BackupStorage,
        cfg: &AxConfig,
        target_uuid: &str,
        target_name: &str,
    ) -> Result<()> {
        let rows = cfg.menu_rows.safe_main();
        let size = rows * 9;
        let counts = storage.count_by_reason(target_uuid).unwrap_or_default();
        let total: u64 = counts.values().sum();
        let cats = BackupReason::gui_categories(cfg.enable_all_category);

        let title = Text::plain(format!("Restore > {target_name}"));
        let mut menu = Menu::chest(rows, title);

        let mut mapped = Vec::new();
        let start_slot = 10u32;
        for (i, reason) in cats.into_iter().enumerate() {
            let slot = start_slot + (i as u32);
            if slot >= size.saturating_sub(9) {
                break;
            }
            let amount = if matches!(reason, BackupReason::All) {
                total
            } else {
                counts.get(reason.as_str()).copied().unwrap_or(0)
            };
            let stack = build_button(
                reason.default_material(),
                &format!("{} ({amount})", reason.as_str()),
                &[
                    format!("Player: {target_name}"),
                    format!("Backups: {amount}"),
                    "Click to view backups".to_owned(),
                ],
            );
            if let Some(s) = stack {
                menu = menu.set(slot, s);
            }
            mapped.push((slot, reason));
        }

        if let Some(close) = build_button("minecraft:barrier", "Close", &[]) {
            menu = menu.set(size - 5, close);
        }

        let cid = ctx.player(viewer).open(&menu)?;
        self.sessions.open(
            viewer,
            cid,
            "invrestore_categories",
            format!("minecraft:generic_9x{rows}"),
            GuiView::Categories {
                target_uuid: target_uuid.to_owned(),
                target_name: target_name.to_owned(),
                categories: mapped,
            },
        );
        Ok(())
    }

    /// Opens the paginated Backup List GUI for `viewer`.
    #[allow(clippy::too_many_arguments)]
    pub fn open_list(
        &self,
        ctx: &Ctx<'_>,
        viewer: soulshale_plugin::abi::Uuid,
        storage: &BackupStorage,
        cfg: &AxConfig,
        target_uuid: &str,
        target_name: &str,
        reason_filter: Option<&str>,
        page: usize,
    ) -> Result<()> {
        let rows = cfg.menu_rows.safe_selector().max(2);
        let size = rows * 9;
        let per_page = ((rows - 1) * 9) as usize;
        let offset = page.saturating_mul(per_page);

        let summaries: Vec<BackupSummary> = storage
            .list_backups(target_uuid, reason_filter, per_page, offset)
            .unwrap_or_default();
        let total = storage
            .count_for_player(target_uuid, reason_filter)
            .unwrap_or(0) as usize;
        let chrono_fmt = cfg.chrono_date_format();

        let filter_label = reason_filter.unwrap_or("ALL");
        let title = Text::plain(format!(
            "Restore > {target_name} [{filter_label}] #{}",
            page + 1
        ));
        let mut menu = Menu::chest(rows, title);

        let mut entries = Vec::new();
        for (idx, row) in summaries.iter().enumerate() {
            let slot = idx as u32;
            let date = chrono::DateTime::from_timestamp(row.created_at, 0)
                .map(|dt| dt.format(&chrono_fmt).to_string())
                .unwrap_or_else(|| row.created_at.to_string());
            let stack = build_button(
                "minecraft:barrel",
                &format!("#{} {date}", row.id),
                &[
                    format!("Player: {}", row.player_name),
                    format!("Reason: {}", row.reason),
                    format!("World: {} ({:.1}, {:.1}, {:.1})", row.world, row.x, row.y, row.z),
                    format!("XP Level: {}", row.level),
                    "Click to preview & restore".to_owned(),
                ],
            );
            if let Some(s) = stack {
                menu = menu.set(slot, s);
            }
            entries.push((slot, row.id));
        }

        let nav_base = size - 9;
        if let Some(back) = build_button("minecraft:barrier", "Back", &["Return to categories".to_owned()]) {
            menu = menu.set(nav_base, back);
        }
        if page > 0
            && let Some(prev) = build_button("minecraft:arrow", "Previous Page", &[])
        {
            menu = menu.set(nav_base + 3, prev);
        }
        if offset + per_page < total
            && let Some(next) = build_button("minecraft:arrow", "Next Page", &[])
        {
            menu = menu.set(nav_base + 5, next);
        }
        if let Some(close) = build_button("minecraft:iron_door", "Close", &[]) {
            menu = menu.set(nav_base + 8, close);
        }

        let cid = ctx.player(viewer).open(&menu)?;
        self.sessions.open(
            viewer,
            cid,
            "invrestore_list",
            format!("minecraft:generic_9x{rows}"),
            GuiView::List {
                target_uuid: target_uuid.to_owned(),
                target_name: target_name.to_owned(),
                reason_filter: reason_filter.map(str::to_owned),
                page,
                entries,
            },
        );
        Ok(())
    }

    /// Opens the 6-row Backup Preview & Restore GUI for a specific snapshot id.
    #[allow(clippy::too_many_arguments)]
    pub fn open_preview(
        &self,
        ctx: &Ctx<'_>,
        viewer: soulshale_plugin::abi::Uuid,
        cfg: &AxConfig,
        snap: &BackupSnapshot,
        reason_filter: Option<&str>,
        page: usize,
    ) -> Result<()> {
        let rows = 6u32;
        let title = Text::plain(format!("Backup #{} > {}", snap.id, snap.player_name));
        let mut menu = Menu::chest(rows, title);

        // Main contents: slots 0..35.
        for item in &snap.contents {
            if item.slot < 36
                && let Some(stack) = decode_saved_item(item)
            {
                menu = menu.set(item.slot, stack);
            }
        }
        // Armor: slots 36..39.
        for item in &snap.armor {
            if item.slot < 4
                && let Some(stack) = decode_saved_item(item)
            {
                menu = menu.set(36 + item.slot, stack);
            }
        }
        // Offhand: slot 40.
        for item in &snap.offhand {
            if item.slot == 0
                && let Some(stack) = decode_saved_item(item)
            {
                menu = menu.set(40, stack);
            }
        }

        let chrono_fmt = cfg.chrono_date_format();
        let date = snap.format_time(&chrono_fmt);

        // Info badge in slot 44.
        if let Some(info) = build_button(
            "minecraft:paper",
            &format!("Backup #{} Info", snap.id),
            &[
                format!("Player: {}", snap.player_name),
                format!("Reason: {}", snap.reason),
                format!("Date: {date}"),
                format!("Location: {}", snap.location_label()),
                format!("XP Level: {} ({:.0}%)", snap.level, snap.xp * 100.0),
                format!("Items: {}", snap.item_count()),
            ],
        ) {
            menu = menu.set(44, info);
        }

        // Action row (45..53).
        if let Some(b) = build_button("minecraft:arrow", "Back", &["Return to backup list".to_owned()]) {
            menu = menu.set(SLOT_BACK, b);
        }
        if let Some(b) = build_button(
            "minecraft:piston",
            "Restore All",
            &[
                "Replaces inventory, armor, offhand & XP.".to_owned(),
                "Player must be online.".to_owned(),
            ],
        ) {
            menu = menu.set(SLOT_RESTORE_ALL, b);
        }
        if let Some(b) = build_button(
            "minecraft:chest",
            "Restore Items Only",
            &[
                "Replaces inventory, armor & offhand.".to_owned(),
                "Keeps player's current XP.".to_owned(),
            ],
        ) {
            menu = menu.set(SLOT_RESTORE_ITEMS, b);
        }
        if let Some(b) = build_button(
            "minecraft:ender_pearl",
            "Teleport to Location",
            &[format!("Target: {}", snap.location_label())],
        ) {
            menu = menu.set(SLOT_TELEPORT, b);
        }
        if let Some(b) = build_button(
            "minecraft:shulker_box",
            "Export as Shulker",
            &[format!(
                "Empty slots needed: {}",
                snap.shulker_slots_needed()
            )],
        ) {
            menu = menu.set(SLOT_EXPORT_SHULKER, b);
        }
        if let Some(b) = build_button(
            "minecraft:lava_bucket",
            "Delete Backup",
            &["Permanently deletes this snapshot.".to_owned()],
        ) {
            menu = menu.set(SLOT_DELETE, b);
        }
        if let Some(b) = build_button("minecraft:barrier", "Close", &[]) {
            menu = menu.set(SLOT_CLOSE, b);
        }

        let cid = ctx.player(viewer).open(&menu)?;
        self.sessions.open(
            viewer,
            cid,
            "invrestore_preview",
            "minecraft:generic_9x6",
            GuiView::Preview {
                backup_id: snap.id,
                target_uuid: snap.player_uuid.clone(),
                target_name: snap.player_name.clone(),
                reason_filter: reason_filter.map(str::to_owned),
                page,
            },
        );
        Ok(())
    }

    /// Handles a click inside any tracked `invrestore` plugin menu.
    pub fn handle_click(
        &self,
        _ctx: &Ctx<'_>,
        storage: &std::sync::Arc<BackupStorage>,
        cfg: &AxConfig,
        viewer: soulshale_plugin::abi::Uuid,
        slot: i32,
    ) -> Result<()> {
        let Some(session) = self.sessions.get_cloned(viewer) else {
            return Ok(());
        };
        if slot < 0 {
            return Ok(());
        }
        let u_slot = slot as u32;

        match session.data {
            GuiView::Categories {
                target_uuid,
                target_name,
                categories,
            } => {
                let rows = cfg.menu_rows.safe_main();
                if u_slot == rows * 9 - 5 {
                    abi_support::menu::defer_close_menu(viewer);
                    self.sessions.close(viewer);
                    return Ok(());
                }
                if let Some((_, reason)) = categories.iter().find(|(s, _)| *s == u_slot) {
                    let filter = if matches!(reason, BackupReason::All) {
                        None
                    } else {
                        Some(reason.as_str().to_owned())
                    };
                    let st = std::sync::Arc::clone(storage);
                    let cfg_c = cfg.clone();
                    let gui_c = self.clone_sessions();
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = gui_c.open_list(pctx, viewer, &st, &cfg_c, &target_uuid, &target_name, filter.as_deref(), 0);
                        Ok(())
                    });
                }
            }
            GuiView::List {
                target_uuid,
                target_name,
                reason_filter,
                page,
                entries,
            } => {
                let rows = cfg.menu_rows.safe_selector().max(2);
                let nav_base = rows * 9 - 9;
                if u_slot == nav_base {
                    let st = std::sync::Arc::clone(storage);
                    let cfg_c = cfg.clone();
                    let gui_c = self.clone_sessions();
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = gui_c.open_categories(pctx, viewer, &st, &cfg_c, &target_uuid, &target_name);
                        Ok(())
                    });
                    return Ok(());
                }
                if u_slot == nav_base + 3 && page > 0 {
                    let st = std::sync::Arc::clone(storage);
                    let cfg_c = cfg.clone();
                    let gui_c = self.clone_sessions();
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = gui_c.open_list(pctx, viewer, &st, &cfg_c, &target_uuid, &target_name, reason_filter.as_deref(), page - 1);
                        Ok(())
                    });
                    return Ok(());
                }
                if u_slot == nav_base + 5 {
                    let st = std::sync::Arc::clone(storage);
                    let cfg_c = cfg.clone();
                    let gui_c = self.clone_sessions();
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = gui_c.open_list(pctx, viewer, &st, &cfg_c, &target_uuid, &target_name, reason_filter.as_deref(), page + 1);
                        Ok(())
                    });
                    return Ok(());
                }
                if u_slot == nav_base + 8 {
                    abi_support::menu::defer_close_menu(viewer);
                    self.sessions.close(viewer);
                    return Ok(());
                }
                if let Some((_, backup_id)) = entries.iter().find(|(s, _)| *s == u_slot)
                    && let Ok(Some(snap)) = storage.get_backup(*backup_id)
                {
                    let cfg_c = cfg.clone();
                    let gui_c = self.clone_sessions();
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = gui_c.open_preview(pctx, viewer, &cfg_c, &snap, reason_filter.as_deref(), page);
                        Ok(())
                    });
                }
            }
            GuiView::Preview {
                backup_id,
                target_uuid,
                target_name,
                reason_filter,
                page,
            } => match u_slot {
                SLOT_BACK => {
                    let st = std::sync::Arc::clone(storage);
                    let cfg_c = cfg.clone();
                    let gui_c = self.clone_sessions();
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = gui_c.open_list(pctx, viewer, &st, &cfg_c, &target_uuid, &target_name, reason_filter.as_deref(), page);
                        Ok(())
                    });
                }
                SLOT_CLOSE => {
                    abi_support::menu::defer_close_menu(viewer);
                    self.sessions.close(viewer);
                }
                SLOT_RESTORE_ALL | SLOT_RESTORE_ITEMS => {
                    if !Player::new(viewer)
                        .has_permission("axinventoryrestore.restore")
                        .unwrap_or(false)
                    {
                        let _ = Player::new(viewer)
                            .send(Text::plain("You do not have permission to restore backups."));
                        return Ok(());
                    }
                    let restore_xp = u_slot == SLOT_RESTORE_ALL;
                    match storage.get_backup(backup_id) {
                        Ok(Some(snap)) => {
                            let Some(target_id) = parse_abi_uuid(&snap.player_uuid) else {
                                let _ = Player::new(viewer)
                                    .send(Text::plain("Invalid player UUID in backup record."));
                                return Ok(());
                            };
                            let st_pre = std::sync::Arc::clone(storage);
                            let cfg_pre = cfg.clone();
                            abi_support::menu::defer_on_player(target_id, move |tctx| {
                                let _ = crate::snapshot::capture_and_store(
                                    tctx,
                                    &st_pre,
                                    &cfg_pre,
                                    target_id,
                                    "MANUAL",
                                );
                                if restore_to_player(tctx, target_id, &snap, restore_xp) {
                                    let mode = if restore_xp { "all items + XP" } else { "items only" };
                                    let _ = Player::new(viewer).send(Text::plain(format!(
                                        "Restored backup #{} ({mode}) for {} (safety snapshot saved).",
                                        snap.id, snap.player_name
                                    )));
                                } else {
                                    let _ = Player::new(viewer).send(Text::plain(
                                        "Player must be online to restore directly.",
                                    ));
                                }
                                Ok(())
                            });
                        }
                        _ => {
                            let _ = Player::new(viewer)
                                .send(Text::plain(format!("Backup #{backup_id} no longer exists.")));
                        }
                    }
                }
                SLOT_TELEPORT => {
                    let p = Player::new(viewer);
                    if !p.has_permission("axinventoryrestore.teleport").unwrap_or(false)
                        && !p.has_permission("axinventoryrestore.admin").unwrap_or(false)
                    {
                        let _ = p.send(Text::plain("You do not have permission to teleport to backups."));
                        return Ok(());
                    }
                    if let Ok(Some(snap)) = storage.get_backup(backup_id) {
                        if teleport_to_snapshot(viewer, &snap) {
                            let _ = p.send(Text::plain(format!(
                                "Teleported to backup #{} location: {}",
                                snap.id,
                                snap.location_label()
                            )));
                        } else {
                            let _ = p.send(Text::plain(
                                "The world of this backup is not loaded.",
                            ));
                        }
                    }
                }
                SLOT_EXPORT_SHULKER => {
                    let p = Player::new(viewer);
                    if !p.has_permission("axinventoryrestore.export").unwrap_or(false)
                        && !p.has_permission("axinventoryrestore.admin").unwrap_or(false)
                    {
                        let _ = p.send(Text::plain("You do not have permission to export backups."));
                        return Ok(());
                    }
                    if let Ok(Some(snap)) = storage.get_backup(backup_id) {
                        let fmt = cfg.chrono_date_format();
                        abi_support::menu::defer_on_player(viewer, move |pctx| {
                            let given = export_shulker_to_player(pctx, viewer, &snap, &fmt);
                            let _ = Player::new(viewer).send(Text::plain(format!(
                                "Exported backup #{} into {given} shulker box(es).",
                                snap.id
                            )));
                            Ok(())
                        });
                    }
                }
                SLOT_DELETE => {
                    if !Player::new(viewer)
                        .has_permission("axinventoryrestore.admin")
                        .unwrap_or(false)
                    {
                        let _ = Player::new(viewer)
                            .send(Text::plain("You do not have permission to delete backups."));
                        return Ok(());
                    }
                    let removed = storage.delete_backup(backup_id).unwrap_or(false);
                    if removed {
                        let _ = Player::new(viewer)
                            .send(Text::plain(format!("Deleted backup #{backup_id}.")));
                    }
                    let st = std::sync::Arc::clone(storage);
                    let cfg_c = cfg.clone();
                    let gui_c = self.clone_sessions();
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = gui_c.open_list(
                            pctx,
                            viewer,
                            &st,
                            &cfg_c,
                            &target_uuid,
                            &target_name,
                            reason_filter.as_deref(),
                            page,
                        );
                        Ok(())
                    });
                }
                _ => {}
            },
        }
        Ok(())
    }
}

fn build_button(material: &str, name: &str, lore: &[String]) -> Option<ItemStack> {
    let stack = ItemStack::of(material, 1).ok()?;
    let lore_texts: Vec<Text> = lore.iter().map(|line| Text::plain(line.clone())).collect();
    let meta = ItemMeta::new().name(Text::plain(name)).lore(lore_texts);
    let _ = stack.apply(&meta);
    Some(stack)
}
