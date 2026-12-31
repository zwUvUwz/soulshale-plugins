//! Interactive 54-slot Fish Journal GUI (`/cfish journal` / `/cfish gui`).

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::event::{ClickEvent, MenuEvent};
use soulshale_plugin::prelude::*;
use soulshale_plugin::Menu;

use crate::CustomFishing;
use crate::config::FishItemDef;

const PAGE_SIZE: usize = 36;

/// Active journal page state.
#[derive(Clone, Debug)]
pub struct JournalScreen {
    page: usize,
}

/// Concurrent GUI tracker for `customfishing`.
#[derive(Debug, Default)]
pub struct FishGui {
    sessions: OpenMenuTracker<JournalScreen>,
}

impl FishGui {
    /// Opens the paginated Fish Journal Chest GUI for `player`.
    pub fn open_journal(
        &self,
        plugin: &CustomFishing,
        ctx: &Ctx<'_>,
        player: Uuid,
        page: usize,
    ) -> Result<()> {
        let cfg = plugin.config();
        let stats = plugin.storage.stats(player);
        let species: Vec<&FishItemDef> = cfg
            .items
            .values()
            .filter(|i| i.show_in_journal)
            .collect();
        let total_pages = species.len().div_ceil(PAGE_SIZE).max(1);
        let page = page.min(total_pages - 1);
        let title = cfg.tr(
            "gui.journal_title",
            &[
                ("page", &(page + 1).to_string()),
                ("total", &total_pages.to_string()),
            ],
        );
        let mut menu = Menu::chest(6, Text::legacy(&title));

        for (idx, fish) in species.iter().skip(page * PAGE_SIZE).take(PAGE_SIZE).enumerate() {
            let caught = stats.by_species.get(&fish.id).copied();
            let mut lore = Vec::new();
            if let Some((cnt, best)) = caught {
                lore.push(cfg.tr("gui.species_caught", &[("count", &cnt.to_string())]));
                lore.push(cfg.tr("gui.best_size", &[("size", &format!("{best:.1}"))]));
            } else {
                lore.push(cfg.tr("gui.species_locked", &[]));
            }
            lore.push(cfg.tr("gui.base_price", &[("price", &format!("{:.1}", fish.base_price))]));
            let seasons_label = if fish.seasons.is_empty() {
                "All".to_owned()
            } else {
                fish.seasons.join(", ")
            };
            lore.push(cfg.tr("gui.seasons", &[("seasons", &seasons_label)]));

            let mat = if caught.is_some() {
                fish.material.as_str()
            } else {
                "minecraft:gray_dye"
            };
            let display_name = if caught.is_some() {
                fish.display_name.clone()
            } else {
                "§8???".to_owned()
            };
            if let Ok(stack) = ItemStack::of(mat, 1) {
                let meta = ItemMeta::new()
                    .name(Text::legacy(&display_name))
                    .lore(lore.iter().map(|s| Text::legacy(s)));
                let _ = stack.apply(&meta);
                if caught.is_some()
                    && let Some(ref model) = fish.item_model
                {
                    let escaped = model.replace('"', "\\\"");
                    let _ = soulshale_plugin::raw::items::set_component(
                        stack.handle(),
                        "minecraft:item_model",
                        &format!("\"{escaped}\""),
                    );
                }
                menu = menu.set(idx as u32, stack);
            }
        }

        if page > 0
            && let Ok(prev) = ItemStack::of("minecraft:arrow", 1)
        {
            let _ = prev.apply(&ItemMeta::new().name(Text::legacy(&cfg.tr("gui.prev", &[]))));
            menu = menu.set(45, prev);
        }
        if let Ok(close) = ItemStack::of("minecraft:barrier", 1) {
            let _ = close.apply(&ItemMeta::new().name(Text::legacy(&cfg.tr("gui.close", &[]))));
            menu = menu.set(49, close);
        }
        if page + 1 < total_pages
            && let Ok(next) = ItemStack::of("minecraft:arrow", 1)
        {
            let _ = next.apply(&ItemMeta::new().name(Text::legacy(&cfg.tr("gui.next", &[]))));
            menu = menu.set(53, next);
        }

        let cid = ctx.player(player).open(&menu)?;
        self.sessions
            .open(player, cid, "cfish_journal", "minecraft:generic_9x6", JournalScreen { page });
        Ok(())
    }

    /// Handles clicks inside the Fish Journal GUI.
    pub fn on_click(&self, plugin: &CustomFishing, _ctx: &Ctx<'_>, ev: &mut ClickEvent<'_>) {
        let player = ev.player();
        let Some(sess) = self.sessions.get_cloned(player) else {
            return;
        };
        if ev.slot() >= 54 {
            return;
        }
        ev.cancel();
        let slot = ev.slot();
        if slot == 49 {
            let _ = _ctx.player(player).menu().close();
            self.sessions.close(player);
            return;
        }
        let target_page = if slot == 45 && sess.data.page > 0 {
            Some(sess.data.page - 1)
        } else if slot == 53 {
            Some(sess.data.page + 1)
        } else {
            None
        };
        if let Some(next) = target_page {
            let p_handle = plugin.clone_handle();
            let _ = scheduler::run_on(Owner::Entity(player), 0, move |ctx| {
                let _ = p_handle.gui.open_journal(&p_handle, ctx, player, next);
                Ok(())
            });
        }
    }

    /// Handles `InventoryClose` cleanly (respecting `REPLACED`).
    pub fn on_close(&self, ev: &MenuEvent<'_>) {
        if ev.flags() & menu_flag::REPLACED != 0 {
            return;
        }
        self.sessions.close(ev.player());
    }

    /// Disconnect cleanup.
    pub fn clear_player(&self, player: Uuid) {
        self.sessions.close(player);
    }

    /// Disable cleanup.
    pub fn clear_all(&self) {
        self.sessions.clear();
    }
}
