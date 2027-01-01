//! In-game `generic_9x6` chest GUI (`/lp gui`) backed by `abi_support::menu::OpenMenuTracker`.
//!
//! Views:
//! - Groups overview (sorted by weight descending)
//! - Group details (parents, permissions summary, weight +/-)
//! - Online players quick-assign group picker
//! - Recent audit log (`luckperms_actions`)

use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::event::{ClickEvent, Event as _, MenuEvent};
use soulshale_plugin::{Ctx, ItemMeta, ItemStack, Menu, Text};

use crate::engine::{Actor, HolderKind, PermEngine, format_abi_uuid};
use crate::model::{ContextSet, Node, now_epoch_secs};

const MENU_TYPE_9X6: &str = "minecraft:generic_9x6";
const SLOT_TAB_GROUPS: u32 = 0;
const SLOT_TAB_PLAYERS: u32 = 1;
const SLOT_TAB_AUDIT: u32 = 2;
const SLOT_CLOSE: u32 = 8;

/// Current screen open in a player's `/lp gui` session.
#[derive(Clone, Debug)]
pub enum GuiPage {
    /// List all groups sorted by weight descending.
    Groups,
    /// Inspect/modify a single group.
    GroupDetail {
        /// Group name.
        group: String,
    },
    /// List online players for quick group assignment.
    Players,
    /// Assign/toggle groups for a selected player.
    PlayerGroups {
        /// Target player UUID.
        target_uuid: String,
        /// Target display name.
        target_name: String,
    },
    /// Recent audit log entries.
    AuditLog,
}

/// Active per-player GUI state tracked via [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct GuiSessionData {
    /// Current view.
    pub page: GuiPage,
    /// Slot -> action payload mapping for the currently rendered screen.
    pub slot_items: Vec<(u32, String)>,
}

/// GUI manager holding active sessions.
#[derive(Debug, Default)]
pub struct GuiManager {
    tracker: OpenMenuTracker<GuiSessionData>,
}

impl GuiManager {
    /// Creates an empty GUI manager.
    pub fn new() -> Self {
        Self {
            tracker: OpenMenuTracker::new(),
        }
    }

    /// Opens the root Groups overview GUI for `player`.
    pub fn open_main(&self, ctx: &Ctx<'_>, engine: &PermEngine, player: Uuid) -> soulshale_plugin::Result<()> {
        self.render_page(ctx, engine, player, GuiPage::Groups)
    }

    /// Renders and opens a page for `player`, inspired by any previous session cleanly.
    pub fn render_page(
        &self,
        ctx: &Ctx<'_>,
        engine: &PermEngine,
        player: Uuid,
        page: GuiPage,
    ) -> soulshale_plugin::Result<()> {
        let mut slot_items = Vec::new();
        let (title, mut menu) = match &page {
            GuiPage::Groups => (
                Text::mini("<green><bold>PermCore</bold></green> <dark_gray>• Groups"),
                Menu::chest(6, Text::mini("<green><bold>PermCore</bold></green> <dark_gray>• Groups")),
            ),
            GuiPage::GroupDetail { group } => {
                let t = Text::mini(&format!(
                    "<green><bold>PermCore</bold></green> <dark_gray>• Group: <aqua>{group}</aqua>"
                ));
                (t.clone(), Menu::chest(6, t))
            }
            GuiPage::Players => {
                let t = Text::mini("<green><bold>PermCore</bold></green> <dark_gray>• Players");
                (t.clone(), Menu::chest(6, t))
            }
            GuiPage::PlayerGroups { target_name, .. } => {
                let t = Text::mini(&format!(
                    "<green><bold>PermCore</bold></green> <dark_gray>• <yellow>{target_name}</yellow>"
                ));
                (t.clone(), Menu::chest(6, t))
            }
            GuiPage::AuditLog => {
                let t = Text::mini("<green><bold>PermCore</bold></green> <dark_gray>• Audit Log");
                (t.clone(), Menu::chest(6, t))
            }
        };
        let _ = title;

        // Top nav bar (row 0)
        menu = add_item(menu, SLOT_TAB_GROUPS, "minecraft:emerald", "<green>Groups", vec!["<gray>View & edit all groups".to_owned()]);
        menu = add_item(menu, SLOT_TAB_PLAYERS, "minecraft:player_head", "<yellow>Online Players", vec!["<gray>Quick-assign player groups".to_owned()]);
        menu = add_item(menu, SLOT_TAB_AUDIT, "minecraft:writable_book", "<aqua>Audit Log", vec!["<gray>Recent permission changes".to_owned()]);
        menu = add_item(menu, SLOT_CLOSE, "minecraft:barrier", "<red>Close", vec!["<gray>Close this menu".to_owned()]);
        for slot in [3u32, 4, 5, 6, 7] {
            menu = add_item(menu, slot, "minecraft:gray_stained_glass_pane", "<dark_gray> ", vec![]);
        }

        let snap = engine.snapshot();
        let now = now_epoch_secs();
        let global = ContextSet::global();

        match &page {
            GuiPage::Groups => {
                for (i, group) in snap.groups_sorted_by_weight().into_iter().take(45).enumerate() {
                    let slot = 9 + i as u32;
                    let prefix = snap.group_prefix(&group.name, &global, now).unwrap_or_default();
                    let lore = vec![
                        format!("<gray>Weight: <white>{}</white>", group.base_weight),
                        format!("<gray>Nodes: <white>{}</white>", group.holder.node_count),
                        format!("<gray>Prefix: <white>{prefix}</white>"),
                        "<green>Click to manage".to_owned(),
                    ];
                    let mat = if group.base_weight >= 100 {
                        "minecraft:nether_star"
                    } else if group.base_weight >= 50 {
                        "minecraft:diamond"
                    } else if group.name == "default" {
                        "minecraft:paper"
                    } else {
                        "minecraft:gold_ingot"
                    };
                    menu = add_item(menu, slot, mat, &format!("<aqua>{}</aqua>", group.name), lore);
                    slot_items.push((slot, format!("group:{}", group.name)));
                }
            }
            GuiPage::GroupDetail { group } => {
                let g_raw = snap.raw.groups.get(group);
                let weight = snap
                    .groups
                    .get(group)
                    .map_or(0, |g| g.base_weight);
                let node_count = g_raw.map_or(0, |g| g.nodes.len());
                let parents: Vec<String> = g_raw
                    .map(|g| {
                        g.nodes
                            .iter()
                            .filter(|n| n.value)
                            .filter_map(|n| n.as_inheritance_group().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let prefix = snap.group_prefix(group, &global, now).unwrap_or_else(|| "(none)".to_owned());

                menu = add_item(
                    menu,
                    13,
                    "minecraft:book",
                    &format!("<aqua><bold>{group}</bold></aqua>"),
                    vec![
                        format!("<gray>Weight: <yellow>{weight}</yellow>"),
                        format!("<gray>Total nodes: <white>{node_count}</white>"),
                        format!("<gray>Prefix: <white>{prefix}</white>"),
                        format!("<gray>Parents: <white>{}</white>", if parents.is_empty() { "none".to_owned() } else { parents.join(", ") }),
                    ],
                );
                menu = add_item(menu, 19, "minecraft:red_concrete", "<red>Weight -10", vec!["<gray>Decrease weight by 10".to_owned()]);
                slot_items.push((19, format!("weight:{group}:-10")));
                menu = add_item(menu, 20, "minecraft:orange_concrete", "<gold>Weight -1", vec!["<gray>Decrease weight by 1".to_owned()]);
                slot_items.push((20, format!("weight:{group}:-1")));
                menu = add_item(menu, 24, "minecraft:lime_concrete", "<green>Weight +1", vec!["<gray>Increase weight by 1".to_owned()]);
                slot_items.push((24, format!("weight:{group}:1")));
                menu = add_item(menu, 25, "minecraft:green_concrete", "<dark_green>Weight +10", vec!["<gray>Increase weight by 10".to_owned()]);
                slot_items.push((25, format!("weight:{group}:10")));

                // List up to 27 nodes in rows 3..5
                if let Some(gr) = g_raw {
                    for (idx, n) in gr.nodes.iter().take(27).enumerate() {
                        let slot = 27 + idx as u32;
                        let mat = if n.value {
                            "minecraft:lime_dye"
                        } else {
                            "minecraft:red_dye"
                        };
                        let name = format!(
                            "{}{}",
                            if n.value { "<green>" } else { "<red>" },
                            n.key
                        );
                        menu = add_item(
                            menu,
                            slot,
                            mat,
                            &name,
                            vec![
                                format!("<gray>Value: <white>{}</white>", n.value),
                                format!("<gray>Ctx: <white>{}</white>", n.contexts.display()),
                            ],
                        );
                    }
                }
            }
            GuiPage::Players => {
                for (i, (uuid, name)) in engine.online_players().into_iter().take(45).enumerate() {
                    let slot = 9 + i as u32;
                    let pg = snap.user_primary_group(&uuid, &global, now);
                    let prefix = snap.user_prefix(&uuid, &global, now).unwrap_or_default();
                    menu = add_item(
                        menu,
                        slot,
                        "minecraft:player_head",
                        &format!("<yellow>{name}</yellow>"),
                        vec![
                            format!("<gray>Primary: <aqua>{pg}</aqua>"),
                            format!("<gray>Prefix: <white>{prefix}</white>"),
                            "<green>Click to edit groups".to_owned(),
                        ],
                    );
                    slot_items.push((slot, format!("player:{uuid}:{name}")));
                }
            }
            GuiPage::PlayerGroups {
                target_uuid,
                target_name,
            } => {
                let direct = snap.user_direct_groups(target_uuid, &global, now);
                for (i, group) in snap.groups_sorted_by_weight().into_iter().take(45).enumerate() {
                    let slot = 9 + i as u32;
                    let has = direct.iter().any(|g| g == &group.name);
                    let mat = if has {
                        "minecraft:lime_stained_glass_pane"
                    } else {
                        "minecraft:red_stained_glass_pane"
                    };
                    let title = if has {
                        format!("<green>✔ {}", group.name)
                    } else {
                        format!("<red>✖ {}", group.name)
                    };
                    menu = add_item(
                        menu,
                        slot,
                        mat,
                        &title,
                        vec![
                            format!("<gray>Player: <yellow>{target_name}</yellow>"),
                            format!("<gray>Weight: <white>{}</white>", group.base_weight),
                            if has {
                                "<red>Click to remove".to_owned()
                            } else {
                                "<green>Click to assign".to_owned()
                            },
                        ],
                    );
                    slot_items.push((slot, format!("toggle:{target_uuid}:{target_name}:{}", group.name)));
                }
            }
            GuiPage::AuditLog => {
                let entries = engine.recent_actions(45, 1).unwrap_or_default();
                for (i, entry) in entries.into_iter().enumerate() {
                    let slot = 9 + i as u32;
                    let mat = match entry.action_type {
                        'U' => "minecraft:player_head",
                        'G' => "minecraft:emerald",
                        'T' => "minecraft:ladder",
                        _ => "minecraft:paper",
                    };
                    menu = add_item(
                        menu,
                        slot,
                        mat,
                        &format!("<aqua>#{} {}</aqua>", entry.id, entry.acted_name),
                        vec![
                            format!("<gray>Actor: <white>{}</white>", entry.actor_name),
                            format!("<gray>Type: <white>{}</white>", entry.action_type),
                            format!("<yellow>{}</yellow>", entry.action),
                        ],
                    );
                }
            }
        }

        let container_id = ctx.player(player).open(&menu)?;
        self.tracker.open(
            player,
            container_id,
            "permcore_gui",
            MENU_TYPE_9X6,
            GuiSessionData { page, slot_items },
        );
        Ok(())
    }

    /// Handles `INVENTORY_CLICK` for open `/pc gui` menus.
    pub fn on_click(
        &self,
        _ctx: &Ctx<'_>,
        gui: &Arc<GuiManager>,
        engine: &Arc<PermEngine>,
        event: &mut ClickEvent<'_>,
    ) -> soulshale_plugin::Result<()> {
        if (event.flags() & menu_flag::PLUGIN) == 0 {
            return Ok(());
        }
        let player = event.player();
        if !self.tracker.matches_menu_type(player, MENU_TYPE_9X6) {
            return Ok(());
        }
        let Some(session) = self.tracker.get_cloned(player) else {
            return Ok(());
        };
        event.cancel();
        let slot = event.slot();
        if slot < 0 {
            return Ok(());
        }
        let slot_u = slot as u32;

        let defer_page = |page: GuiPage| {
            let g = Arc::clone(gui);
            let eng = Arc::clone(engine);
            abi_support::menu::defer_on_player(player, move |pctx| {
                g.render_page(pctx, &eng, player, page)
            });
        };

        match slot_u {
            SLOT_TAB_GROUPS => {
                defer_page(GuiPage::Groups);
                return Ok(());
            }
            SLOT_TAB_PLAYERS => {
                defer_page(GuiPage::Players);
                return Ok(());
            }
            SLOT_TAB_AUDIT => {
                defer_page(GuiPage::AuditLog);
                return Ok(());
            }
            SLOT_CLOSE => {
                self.tracker.close(player);
                abi_support::menu::defer_close_menu(player);
                return Ok(());
            }
            _ => {}
        }

        let Some((_, action)) = session.data.slot_items.iter().find(|(s, _)| *s == slot_u) else {
            return Ok(());
        };

        let actor = Actor::player(player, format_abi_uuid(player));

        if let Some(group) = action.strip_prefix("group:") {
            defer_page(GuiPage::GroupDetail {
                group: group.to_owned(),
            });
            return Ok(());
        }
        if let Some(rest) = action.strip_prefix("weight:")
            && let Some((group, delta_s)) = rest.split_once(':')
            && let Ok(delta) = delta_s.parse::<i32>()
        {
            let snap = engine.snapshot();
            let cur = snap.groups.get(group).map_or(0, |g| g.base_weight);
            let next = cur.saturating_add(delta);
            // Replace existing weight node(s)
            if let Some(g) = snap.raw.groups.get(group) {
                for n in &g.nodes {
                    if n.key.starts_with("weight.") && n.contexts.is_empty() {
                        let _ = engine.unset_node(HolderKind::Group, group, &n.key, &ContextSet::global(), &actor);
                    }
                }
            }
            let _ = engine.set_node(
                HolderKind::Group,
                group,
                Node::new(format!("weight.{next}"), true),
                &actor,
            );
            defer_page(GuiPage::GroupDetail {
                group: group.to_owned(),
            });
            return Ok(());
        }
        if let Some(rest) = action.strip_prefix("player:")
            && let Some((uuid, name)) = rest.split_once(':')
        {
            defer_page(GuiPage::PlayerGroups {
                target_uuid: uuid.to_owned(),
                target_name: name.to_owned(),
            });
            return Ok(());
        }
        if let Some(rest) = action.strip_prefix("toggle:") {
            let mut parts = rest.splitn(3, ':');
            if let (Some(t_uuid), Some(t_name), Some(group)) =
                (parts.next(), parts.next(), parts.next())
            {
                let direct = engine
                    .snapshot()
                    .user_direct_groups(t_uuid, &ContextSet::global(), now_epoch_secs());
                let key = format!("group.{group}");
                if direct.iter().any(|g| g == group) {
                    let _ = engine.unset_node(HolderKind::User, t_uuid, &key, &ContextSet::global(), &actor);
                } else {
                    let _ = engine.set_node(
                        HolderKind::User,
                        t_uuid,
                        Node::new(key, true),
                        &actor,
                    );
                }
                defer_page(GuiPage::PlayerGroups {
                    target_uuid: t_uuid.to_owned(),
                    target_name: t_name.to_owned(),
                });
                return Ok(());
            }
        }
        Ok(())
    }

    /// Handles `INVENTORY_CLOSE` safely via `close_if_container` to avoid `REPLACED` races.
    pub fn on_close(&self, event: &MenuEvent<'_>) {
        self.tracker.close_if_container(event.player(), event.container());
    }
}

fn add_item(menu: Menu, slot: u32, material: &str, name: &str, lore: Vec<String>) -> Menu {
    let mut meta = ItemMeta::new().name(Text::mini(name));
    if !lore.is_empty() {
        let lines: Vec<Text> = lore.iter().map(|l| Text::mini(l)).collect();
        meta = meta.lore(lines);
    }
    match ItemStack::of(material, 1).and_then(|s| s.with(&meta)) {
        Ok(stack) => menu.set(slot, stack),
        Err(_) => menu,
    }
}
