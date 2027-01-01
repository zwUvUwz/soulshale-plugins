//! Interactive chest GUIs for `rpgskills-gui` powered by `abi_support::menu::OpenMenuTracker`.
//!
//! Views:
//! 1. **Skill Overview** (`SkillOverview.yml`): shows all configured skills with live level/XP
//!    from `rpgskills.v1`, player summary head, party status, and leaderboard shortcut.
//! 2. **Per-Skill Abilities** (`gui/abilities/<Skill>.yml`): displays abilities, types, and
//!    localized descriptions for the chosen skill.
//! 3. **Player Ranking / Leaderboard** (`PlayerRanking.yml`): paginated leaderboard populated via
//!    `rpgskills.v1::get_top_json`, with skill category cycling.
//! 4. **Fishing Treasure** (`FishingTreasure.yml`): paginated curated fishing treasure showcase.
//! 5. **Language Selector** (`LanguageSelector.yml`): switches per-player GUI locale and persists
//!    to `data.yml`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    Concurrent, ItemMeta, ItemStack, Load, LockedSlots, Menu, Player, Profile, Uuid, event, raw,
};
use uuid::Uuid as StdUuid;

use crate::config::{DataFile, GuiButtonDef, LoadedBundle};
use crate::error::RpgSkillsGuiResult;
use crate::service;
use crate::text::{
    normalize_material_id, render_progress_bar, skill_display_name, to_text,
};

/// Permission nodes registered by `rpgskills-gui`.
pub const PERM_USE: &str = "rpgskills-gui.use";
/// Permission node for opening player rankings / leaderboards.
pub const PERM_RANKING: &str = "rpgskills-gui.ranking";
/// Permission node for administrative actions.
pub const PERM_ADMIN: &str = "rpgskills-gui.admin";
/// Permission node for reloading plugin configuration.
pub const PERM_RELOAD: &str = "rpgskills-gui.reload";

/// Built-in fishing treasure catalog entries shown in the Fishing Treasure GUI.
#[derive(Clone, Copy, Debug)]
pub struct FishingTreasureEntry {
    /// Minecraft item id.
    pub item_id: &'static str,
    /// Display name.
    pub name: &'static str,
    /// Rarity tier key.
    pub rarity: &'static str,
    /// Amount label.
    pub amount: &'static str,
    /// Bonus XP value.
    pub xp: u32,
}

/// Default fishing treasure showcase entries.
pub const FISHING_TREASURES: &[FishingTreasureEntry] = &[
    FishingTreasureEntry { item_id: "minecraft:iron_nugget", name: "Iron Nugget", rarity: "COMMON", amount: "1-3", xp: 10 },
    FishingTreasureEntry { item_id: "minecraft:gold_nugget", name: "Gold Nugget", rarity: "COMMON", amount: "1-3", xp: 15 },
    FishingTreasureEntry { item_id: "minecraft:leather", name: "Leather", rarity: "COMMON", amount: "1-2", xp: 10 },
    FishingTreasureEntry { item_id: "minecraft:glowstone_dust", name: "Glowstone Dust", rarity: "UNCOMMON", amount: "1-4", xp: 25 },
    FishingTreasureEntry { item_id: "minecraft:name_tag", name: "Name Tag", rarity: "UNCOMMON", amount: "1", xp: 40 },
    FishingTreasureEntry { item_id: "minecraft:saddle", name: "Saddle", rarity: "UNCOMMON", amount: "1", xp: 40 },
    FishingTreasureEntry { item_id: "minecraft:prismarine_shard", name: "Prismarine Shard", rarity: "UNCOMMON", amount: "1-3", xp: 30 },
    FishingTreasureEntry { item_id: "minecraft:nautilus_shell", name: "Nautilus Shell", rarity: "RARE", amount: "1", xp: 75 },
    FishingTreasureEntry { item_id: "minecraft:diamond", name: "Diamond", rarity: "RARE", amount: "1", xp: 120 },
    FishingTreasureEntry { item_id: "minecraft:emerald", name: "Emerald", rarity: "RARE", amount: "1-2", xp: 100 },
    FishingTreasureEntry { item_id: "minecraft:enchanted_book", name: "Enchanted Book", rarity: "RARE", amount: "1", xp: 150 },
    FishingTreasureEntry { item_id: "minecraft:golden_apple", name: "Golden Apple", rarity: "EPIC", amount: "1", xp: 200 },
    FishingTreasureEntry { item_id: "minecraft:heart_of_the_sea", name: "Heart of the Sea", rarity: "EPIC", amount: "1", xp: 300 },
    FishingTreasureEntry { item_id: "minecraft:trident", name: "Trident", rarity: "LEGENDARY", amount: "1", xp: 500 },
    FishingTreasureEntry { item_id: "minecraft:netherite_scrap", name: "Netherite Scrap", rarity: "LEGENDARY", amount: "1", xp: 600 },
    FishingTreasureEntry { item_id: "minecraft:enchanted_golden_apple", name: "Enchanted Golden Apple", rarity: "MYTHIC", amount: "1", xp: 1000 },
];

/// Active GUI view kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuKind {
    /// Skill overview (`SkillOverview.yml`).
    Overview,
    /// Per-skill ability breakdown (`gui/abilities/<Skill>.yml`).
    Abilities(String),
    /// Paginated player ranking leaderboard (`PlayerRanking.yml`).
    Ranking {
        /// Active skill/category (e.g. `"OVERALL"`, `"MINING"`).
        skill: String,
        /// 0-based page index.
        page: usize,
    },
    /// Paginated fishing treasures showcase (`FishingTreasure.yml`).
    FishingTreasure {
        /// 0-based page index.
        page: usize,
    },
    /// Language selector (`LanguageSelector.yml`).
    LanguageSelector,
}

/// Action attached to a clickable GUI slot.
#[derive(Clone, Debug)]
pub enum SlotAction {
    /// Return to Skill Overview.
    OpenOverview,
    /// Open ability menu for `skill`.
    OpenSkill(String),
    /// Open leaderboard for `skill` at `page`.
    OpenRanking {
        /// Skill or `"OVERALL"`.
        skill: String,
        /// 0-based page index.
        page: usize,
    },
    /// Open fishing treasure GUI at `page`.
    OpenFishing(usize),
    /// Open language selector GUI.
    OpenLanguageSelector,
    /// Set the viewer's preferred language and persist to `data.yml`.
    SetLanguage(String),
    /// Close the menu.
    Close,
}

/// Per-player tracked GUI session state.
#[derive(Clone, Debug)]
pub struct RpgMenuSession {
    /// Active view kind.
    pub kind: MenuKind,
    /// Total chest slot count (`rows * 9`).
    pub menu_size: u32,
    /// Slot -> click action mapping.
    pub slot_actions: HashMap<u32, SlotAction>,
}

/// Shared concurrent runtime state owned by [`crate::RpgSkillsGui`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory (`plugins/rpgskills-gui`).
    pub data_dir: PathBuf,
    /// Hot-reloadable config & language bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Persisted per-player preferences (`data.yml`).
    pub data: RwLock<DataFile>,
    /// Tracked open GUI sessions.
    pub sessions: OpenMenuTracker<RpgMenuSession>,
}

impl RuntimeState {
    /// Returns a snapshot of the currently loaded [`LoadedBundle`].
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Returns the effective locale code for `player`.
    #[must_use]
    pub fn player_locale(&self, player: Uuid) -> String {
        let std_u = to_std_uuid(player);
        let bundle = self.bundle();
        if let Some(loc) = self.data.read().language_for(std_u)
            && bundle.langs.contains_key(&loc.to_ascii_lowercase())
        {
            return loc.to_ascii_lowercase();
        }
        bundle.default_locale().to_ascii_lowercase()
    }

    /// Persists a player's language preference to `data.yml` (drops write lock before disk IO).
    pub fn set_player_locale(&self, player: Uuid, locale: &str) -> RpgSkillsGuiResult<()> {
        let loc = locale.to_ascii_lowercase();
        let data_path = self.bundle().data_path.clone();
        let snapshot = {
            let mut guard = self.data.write();
            guard.set_language(to_std_uuid(player), &loc);
            guard.clone()
        };
        snapshot.save(&data_path)
    }

    /// Hot-reloads all YAML files and `data.yml`.
    pub fn reload(&self) -> RpgSkillsGuiResult<Arc<LoadedBundle>> {
        let config_dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(LoadedBundle::load_from_dir(&self.data_dir, &config_dir)?);
        let data = DataFile::load(&fresh.data_path)?;
        *self.data.write() = data;
        *self.bundle.write() = Arc::clone(&fresh);
        Ok(fresh)
    }
}

/// Converts a Soulshale [`Uuid`] into `uuid::Uuid`.
#[inline]
#[must_use]
pub fn to_std_uuid(u: Uuid) -> StdUuid {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&u.hi.to_be_bytes());
    bytes[8..].copy_from_slice(&u.lo.to_be_bytes());
    StdUuid::from_bytes(bytes)
}

/// Pure pagination helper returning `(clamped_page, total_pages, offset)`.
#[must_use]
pub fn paginate_total(total_items: usize, page: usize, per_page: usize) -> (usize, usize, usize) {
    let per = per_page.max(1);
    let total_pages = total_items.div_ceil(per).max(1);
    let clamped = page.min(total_pages - 1);
    (clamped, total_pages, clamped * per)
}

fn has_perm(player: Uuid, node: &str) -> bool {
    raw::commands::has_permission(player, node).unwrap_or(false)
        || raw::commands::has_permission(player, PERM_ADMIN).unwrap_or(false)
}

fn make_item(
    item_id: &str,
    display: &str,
    lore: &[String],
    profile: Option<&Profile>,
    glow: bool,
) -> Option<ItemStack> {
    let stack = ItemStack::of(item_id, 1)
        .or_else(|_| ItemStack::of("minecraft:paper", 1))
        .ok()?;
    let mut meta = ItemMeta::new();
    if let Some(p) = profile {
        meta = meta.profile(p);
    }
    if !display.is_empty() {
        meta = meta.name(to_text(display));
    }
    if !lore.is_empty() {
        let lines: Vec<_> = lore.iter().map(|l| to_text(l)).collect();
        meta = meta.lore(lines);
    }
    if glow {
        meta = meta.glint(true);
    }
    for (k, v) in meta.components() {
        let _ = stack.set_component(&k, &v);
    }
    Some(stack)
}

fn place_button(
    menu: &mut Menu,
    rows: u32,
    btn: &GuiButtonDef,
    display: &str,
    lore: &[String],
    profile: Option<&Profile>,
) {
    let size = rows * 9;
    let mat = normalize_material_id(&btn.material);
    let Some(proto) = make_item(&mat, display, lore, profile, btn.glow) else {
        return;
    };
    for &slot in &btn.slots {
        if slot >= 0 && (slot as u32) < size
            && let Ok(copy) = proto.try_clone()
        {
            *menu = std::mem::replace(menu, Menu::chest(rows, to_text(""))).set(slot as u32, copy);
        }
    }
}

fn place_decorations(
    menu: &mut Menu,
    rows: u32,
    decorations: &std::collections::BTreeMap<String, GuiButtonDef>,
    slot_actions: &mut HashMap<u32, SlotAction>,
    back_action: SlotAction,
) {
    let size = rows * 9;
    for (key, btn) in decorations {
        let lower = key.to_ascii_lowercase();
        let (label, action) = match lower.as_str() {
            "back" => ("&eBack to Overview", Some(back_action.clone())),
            "close" => ("&cClose", Some(SlotAction::Close)),
            _ if btn.hide_tooltip => (" ", None),
            _ => (" ", None),
        };
        if matches!(lower.as_str(), "prev" | "next" | "rewards") {
            continue;
        }
        place_button(menu, rows, btn, label, &[], None);
        if let Some(act) = action {
            for &slot in &btn.slots {
                if slot >= 0 && (slot as u32) < size {
                    slot_actions.insert(slot as u32, act.clone());
                }
            }
        }
    }
}

fn menu_type_for_rows(rows: u32) -> &'static str {
    match rows.clamp(1, 6) {
        1 => "minecraft:generic_9x1",
        2 => "minecraft:generic_9x2",
        3 => "minecraft:generic_9x3",
        4 => "minecraft:generic_9x4",
        5 => "minecraft:generic_9x5",
        _ => "minecraft:generic_9x6",
    }
}

fn required_xp_estimate(level: i32) -> i64 {
    1020 + (level.max(0) as i64) * 20
}

/// Opens the Skill Overview GUI (`SkillOverview.yml`) for `viewer`.
pub fn open_overview_gui(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, viewer: Uuid) -> Result<()> {
    let bundle = state.bundle();
    let locale = state.player_locale(viewer);
    let lang = bundle.lang(Some(&locale));
    let layout = &bundle.skill_overview.gui;
    let rows = layout.rows.clamp(1, 6);
    let size = rows * 9;

    let title = lang
        .map(|l| l.gui_title("SkillOverview", "Skill Overview"))
        .unwrap_or_else(|| "Skill Overview".to_owned());
    let mut menu = Menu::chest(rows, to_text(&title));
    let mut slot_actions = HashMap::new();

    place_decorations(
        &mut menu,
        rows,
        &layout.decoration_buttons,
        &mut slot_actions,
        SlotAction::Close,
    );

    let viewer_name = Player::new(viewer).name().unwrap_or_else(|_| "Player".to_owned());
    let power_level = service::get_power_level(viewer);
    let party_name = service::get_party_name(viewer);
    let service_online = service::is_available();

    for (key, btn) in &layout.feature_buttons {
        match key.as_str() {
            "PlayerTop" => {
                let lore = vec![
                    format!("&7Player: &f{viewer_name}"),
                    format!("&7Power Level: &6{power_level}"),
                    if service_online {
                        "&eClick to open Player Ranking.".to_owned()
                    } else {
                        "&cSkill engine (rpgskills) is offline.".to_owned()
                    },
                ];
                place_button(&mut menu, rows, btn, "&f&lSkills Leaderboard", &lore, None);
                for &slot in &btn.slots {
                    if slot >= 0 && (slot as u32) < size {
                        slot_actions.insert(
                            slot as u32,
                            SlotAction::OpenRanking {
                                skill: "OVERALL".to_owned(),
                                page: 0,
                            },
                        );
                    }
                }
            }
            "Player" => {
                let prof = Profile::named(&viewer_name);
                let lore = vec![
                    format!("&7Player: &#ff793f{viewer_name}"),
                    format!("&7Power Level: &#ff793f{power_level}"),
                    format!(
                        "&7Party: &f{}",
                        party_name.as_deref().unwrap_or("None")
                    ),
                    format!("&7Language: &f{locale}"),
                    "&eClick to switch GUI language.".to_owned(),
                ];
                place_button(&mut menu, rows, btn, "&f&lPlayer Information", &lore, Some(&prof));
                for &slot in &btn.slots {
                    if slot >= 0 && (slot as u32) < size {
                        slot_actions.insert(slot as u32, SlotAction::OpenLanguageSelector);
                    }
                }
            }
            "HasParty" => {
                if let Some(ref party) = party_name {
                    let lore = vec![format!("&7Party: &a{party}")];
                    place_button(&mut menu, rows, btn, "&f&lParty Information", &lore, None);
                }
            }
            "NoParty" => {
                if party_name.is_none() {
                    let lore = vec!["&7You are not in a party.".to_owned()];
                    place_button(&mut menu, rows, btn, "&cNo Party", &lore, None);
                }
            }
            "LanguageSelector" => {
                let lore = vec![
                    format!("&7Current: &#ff793f{locale}"),
                    "&eClick to change language.".to_owned(),
                ];
                place_button(&mut menu, rows, btn, "&f&lLanguage Selector", &lore, None);
                for &slot in &btn.slots {
                    if slot >= 0 && (slot as u32) < size {
                        slot_actions.insert(slot as u32, SlotAction::OpenLanguageSelector);
                    }
                }
            }
            skill_key => {
                let upper = skill_key.to_ascii_uppercase();
                let level = service::get_skill_level(viewer, &upper);
                let xp = service::get_skill_xp(viewer, &upper);
                let req_xp = required_xp_estimate(level);
                let display_name = lang
                    .map(|l| l.skill_name(&upper))
                    .unwrap_or_else(|| skill_display_name(skill_key));
                let skill_type = lang
                    .map(|l| l.skill_type(&upper))
                    .unwrap_or_else(|| "Skill".to_owned());
                let mut lore = vec![format!("&8{skill_type}"), String::new()];
                if let Some(l) = lang {
                    for line in l.skill_description(&upper).into_iter().take(4) {
                        lore.push(line);
                    }
                }
                lore.push(String::new());
                lore.push(format!("&8[Progression] &7({xp}/{req_xp} XP)"));
                lore.push(render_progress_bar(xp, req_xp, 18));
                lore.push(String::new());
                lore.push("&8→ Click to view all abilities".to_owned());

                let item_name = format!("&#ff793f&l{display_name} &8- &7Lv.&f{level}");
                place_button(&mut menu, rows, btn, &item_name, &lore, None);
                for &slot in &btn.slots {
                    if slot >= 0 && (slot as u32) < size {
                        slot_actions.insert(slot as u32, SlotAction::OpenSkill(upper.clone()));
                    }
                }
            }
        }
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "rpgskills_overview",
        menu_type_for_rows(rows),
        RpgMenuSession {
            kind: MenuKind::Overview,
            menu_size: size,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the per-skill Abilities GUI (`gui/abilities/<Skill>.yml`).
pub fn open_skill_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    skill: &str,
) -> Result<()> {
    let bundle = state.bundle();
    let upper = skill.to_ascii_uppercase();
    let Some(tpl) = bundle.abilities.get(&upper) else {
        return Err(Error::msg(format!("unknown skill template: {skill}")));
    };
    let locale = state.player_locale(viewer);
    let lang = bundle.lang(Some(&locale));
    let layout = &tpl.gui;
    let rows = layout.rows.clamp(1, 6);
    let size = rows * 9;

    let gui_key = skill_display_name(&upper);
    let fallback_title = format!("{gui_key} Abilities");
    let title = lang
        .map(|l| l.gui_title(&gui_key, &fallback_title))
        .unwrap_or(fallback_title);
    let mut menu = Menu::chest(rows, to_text(&title));
    let mut slot_actions = HashMap::new();

    place_decorations(
        &mut menu,
        rows,
        &layout.decoration_buttons,
        &mut slot_actions,
        SlotAction::OpenOverview,
    );

    let level = service::get_skill_level(viewer, &upper);
    let xp = service::get_skill_xp(viewer, &upper);

    // Skill summary slot
    if let Some(info_item) = make_item(
        "minecraft:book",
        &format!("&#ff793f&l{gui_key} &7Lv.&f{level}"),
        &[
            format!("&7XP: &a{xp}"),
            "&7Click Back arrow to return.".to_owned(),
        ],
        None,
        false,
    ) {
        let mut iter = layout.skill_detail_slots.iter().copied();
        if let Some(slot) = iter.next()
            && slot >= 0
            && (slot as u32) < size
        {
            menu = menu.set(slot as u32, info_item);
        }
    }

    // Player top shortcut
    if let Some(top_item) = make_item(
        "minecraft:gold_ingot",
        &format!("&e&l{gui_key} Leaderboard"),
        &["&7Click to view top players.".to_owned()],
        None,
        false,
    ) && let Some(&slot) = layout.player_top_slots.first()
        && slot >= 0
        && (slot as u32) < size
    {
        menu = menu.set(slot as u32, top_item);
        slot_actions.insert(
            slot as u32,
            SlotAction::OpenRanking {
                skill: upper.clone(),
                page: 0,
            },
        );
    }

    for (ab_key, btn) in &layout.feature_buttons {
        let ab_name = lang
            .map(|l| l.ability_name(&upper, ab_key))
            .unwrap_or_else(|| skill_display_name(ab_key));
        let ab_type = lang
            .map(|l| l.ability_type(&upper, ab_key))
            .unwrap_or_else(|| "Passive".to_owned());
        let mut lore = vec![format!("&8{ab_type}"), String::new()];
        if let Some(l) = lang {
            for line in l.ability_description(&upper, ab_key).into_iter().take(6) {
                lore.push(line);
            }
        }
        place_button(
            &mut menu,
            rows,
            btn,
            &format!("&#dff9fb{ab_name} &8({gui_key})"),
            &lore,
            None,
        );
    }

    // Extra shortcut on Fishing menu to open Fishing Treasure GUI
    if upper == "FISHING"
        && let Some(treasure_item) = make_item(
            "minecraft:chest",
            "&b&lFishing Treasures",
            &["&7Click to inspect treasure drops.".to_owned()],
            None,
            false,
        )
    {
        menu = menu.set(49, treasure_item);
        slot_actions.insert(49, SlotAction::OpenFishing(0));
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        format!("rpgskills_ability_{upper}"),
        menu_type_for_rows(rows),
        RpgMenuSession {
            kind: MenuKind::Abilities(upper),
            menu_size: size,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the paginated Player Ranking / Leaderboard GUI (`PlayerRanking.yml`).
pub fn open_ranking_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    skill: &str,
    page: usize,
) -> Result<()> {
    let bundle = state.bundle();
    let locale = state.player_locale(viewer);
    let lang = bundle.lang(Some(&locale));
    let layout = &bundle.player_ranking.gui;
    let rows = layout.rows.clamp(1, 6);
    let size = rows * 9;

    let categories = bundle.ranking_categories();
    let active_skill = skill.to_ascii_uppercase();
    let cat_idx = categories
        .iter()
        .position(|c| c.eq_ignore_ascii_case(&active_skill))
        .unwrap_or(0);
    let next_skill = categories
        .get((cat_idx + 1) % categories.len().max(1))
        .cloned()
        .unwrap_or_else(|| "OVERALL".to_owned());

    // Collect ordered rank slots from Top1..Top24
    let mut rank_slots: Vec<(u32, u32)> = layout
        .feature_buttons
        .iter()
        .filter_map(|(k, b)| {
            if k.starts_with("Top") {
                let pos = b.position?;
                let slot = *b.slots.first()?;
                if slot >= 0 && (slot as u32) < size {
                    return Some((pos, slot as u32));
                }
            }
            None
        })
        .collect();
    rank_slots.sort_by_key(|&(pos, _)| pos);

    let per_page = rank_slots.len().max(1);
    let all_entries = service::get_top(&active_skill, 96);
    let (clamped, total_pages, offset) = paginate_total(all_entries.len(), page, per_page);

    let base_title = lang
        .map(|l| l.gui_title("PlayerRanking", "Player Ranking"))
        .unwrap_or_else(|| "Player Ranking".to_owned());
    let title = format!(
        "{base_title} &8- &6{} &7({}/{})",
        skill_display_name(&active_skill),
        clamped + 1,
        total_pages
    );
    let mut menu = Menu::chest(rows, to_text(&title));
    let mut slot_actions = HashMap::new();

    place_decorations(
        &mut menu,
        rows,
        &layout.decoration_buttons,
        &mut slot_actions,
        SlotAction::OpenOverview,
    );

    let empty_btn = layout.feature_buttons.get("EmptyTop");
    for (idx, &(_, slot)) in rank_slots.iter().enumerate() {
        let global_idx = offset + idx;
        if let Some(entry) = all_entries.get(global_idx) {
            let rank = global_idx + 1;
            let name = if entry.name.is_empty() {
                "Unknown"
            } else {
                entry.name.as_str()
            };
            let prof = Profile::named(name);
            let mut lore = vec![format!("&7Level: &f{}", entry.level)];
            if entry.xp > 0 {
                lore.push(format!("&7XP: &a{}", entry.xp));
            }
            if let Some(item) = make_item(
                "minecraft:player_head",
                &format!("&e#{rank}. &#ff793f&l{name}"),
                &lore,
                Some(&prof),
                rank <= 3,
            ) {
                menu = menu.set(slot, item);
            }
        } else if let Some(eb) = empty_btn {
            let mat = normalize_material_id(&eb.material);
            if let Some(item) = make_item(&mat, "&8Empty", &[], None, false) {
                menu = menu.set(slot, item);
            }
        }
    }

    // ChangeSkill button cycles leaderboard category
    if let Some(change_btn) = layout.feature_buttons.get("ChangeSkill") {
        let mut lore = vec![
            String::new(),
            "&8⇄ Click to switch leaderboard.".to_owned(),
            String::new(),
        ];
        for cat in &categories {
            if cat.eq_ignore_ascii_case(&active_skill) {
                lore.push(format!(" &e◎ {}", skill_display_name(cat)));
            } else {
                lore.push(format!(" &7⭘ {}", skill_display_name(cat)));
            }
        }
        place_button(&mut menu, rows, change_btn, "&f&lChange Leaderboard", &lore, None);
        for &slot in &change_btn.slots {
            if slot >= 0 && (slot as u32) < size {
                slot_actions.insert(
                    slot as u32,
                    SlotAction::OpenRanking {
                        skill: next_skill.clone(),
                        page: 0,
                    },
                );
            }
        }
    }

    // Pagination controls
    if clamped > 0
        && let Some(prev) = make_item("minecraft:paper", "&ePrevious Page", &[], None, false)
    {
        menu = menu.set(48, prev);
        slot_actions.insert(
            48,
            SlotAction::OpenRanking {
                skill: active_skill.clone(),
                page: clamped - 1,
            },
        );
    }
    if clamped + 1 < total_pages
        && let Some(next) = make_item("minecraft:paper", "&eNext Page", &[], None, false)
    {
        menu = menu.set(50, next);
        slot_actions.insert(
            50,
            SlotAction::OpenRanking {
                skill: active_skill.clone(),
                page: clamped + 1,
            },
        );
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "rpgskills_ranking",
        menu_type_for_rows(rows),
        RpgMenuSession {
            kind: MenuKind::Ranking {
                skill: active_skill,
                page: clamped,
            },
            menu_size: size,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the paginated Fishing Treasure GUI (`FishingTreasure.yml`).
pub fn open_fishing_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    page: usize,
) -> Result<()> {
    let bundle = state.bundle();
    let locale = state.player_locale(viewer);
    let lang = bundle.lang(Some(&locale));
    let layout = &bundle.fishing_treasure.gui;
    let rows = layout.rows.clamp(1, 6);
    let size = rows * 9;

    let slots: Vec<u32> = layout
        .treasure_button
        .as_ref()
        .map(|s| {
            s.slots
                .iter()
                .filter_map(|&v| if v >= 0 && (v as u32) < size { Some(v as u32) } else { None })
                .collect()
        })
        .unwrap_or_default();
    let per_page = slots.len().max(1);
    let (clamped, total_pages, offset) =
        paginate_total(FISHING_TREASURES.len(), page, per_page);
    let slice = &FISHING_TREASURES[offset..(offset + per_page).min(FISHING_TREASURES.len())];

    let base_title = lang
        .map(|l| l.gui_title("FishingTreasure", "Fishing Treasures"))
        .unwrap_or_else(|| "Fishing Treasures".to_owned());
    let title = format!("{base_title} &7({}/{})", clamped + 1, total_pages);
    let mut menu = Menu::chest(rows, to_text(&title));
    let mut slot_actions = HashMap::new();

    place_decorations(
        &mut menu,
        rows,
        &layout.decoration_buttons,
        &mut slot_actions,
        SlotAction::OpenOverview,
    );

    for (&slot, entry) in slots.iter().zip(slice.iter()) {
        let rarity_label = lang
            .and_then(|l| l.get_str(&format!("Placeholders.FishingTreasureRarity.{}", entry.rarity)))
            .unwrap_or(entry.rarity);
        let lore = vec![
            String::new(),
            format!("&7Rarity: {rarity_label}"),
            format!("&7Amount: &a{}", entry.amount),
            format!("&7XP: &a{}", entry.xp),
        ];
        if let Some(item) = make_item(entry.item_id, &format!("&f{}", entry.name), &lore, None, false)
        {
            menu = menu.set(slot, item);
        }
    }

    if clamped > 0
        && let Some(prev_btn) = layout.decoration_buttons.get("Prev")
    {
        place_button(&mut menu, rows, prev_btn, "&ePrevious Page", &[], None);
        for &slot in &prev_btn.slots {
            if slot >= 0 && (slot as u32) < size {
                slot_actions.insert(slot as u32, SlotAction::OpenFishing(clamped - 1));
            }
        }
    }
    if clamped + 1 < total_pages
        && let Some(next_btn) = layout.decoration_buttons.get("Next")
    {
        place_button(&mut menu, rows, next_btn, "&eNext Page", &[], None);
        for &slot in &next_btn.slots {
            if slot >= 0 && (slot as u32) < size {
                slot_actions.insert(slot as u32, SlotAction::OpenFishing(clamped + 1));
            }
        }
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "rpgskills_fishing",
        menu_type_for_rows(rows),
        RpgMenuSession {
            kind: MenuKind::FishingTreasure { page: clamped },
            menu_size: size,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the Language Selector GUI (`LanguageSelector.yml`).
pub fn open_language_gui(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, viewer: Uuid) -> Result<()> {
    let bundle = state.bundle();
    let current = state.player_locale(viewer);
    let lang = bundle.lang(Some(&current));
    let layout = &bundle.language_selector.gui;
    let rows = layout.rows.clamp(1, 6);
    let size = rows * 9;

    let title = lang
        .map(|l| l.gui_title("LanguageSelector", "Language Selector"))
        .unwrap_or_else(|| "Language Selector".to_owned());
    let mut menu = Menu::chest(rows, to_text(&title));
    let mut slot_actions = HashMap::new();

    place_decorations(
        &mut menu,
        rows,
        &layout.decoration_buttons,
        &mut slot_actions,
        SlotAction::OpenOverview,
    );

    for (key, btn) in &layout.feature_buttons {
        if key == "LanguageSelector" {
            let current_name = lang
                .map(|l| l.locale_display(&current))
                .unwrap_or_else(|| current.clone());
            let lore = vec![
                "&fThis only changes the GUI language.".to_owned(),
                String::new(),
                format!("&8⚑ &fCurrent: &#ff793f{current_name}"),
            ];
            place_button(&mut menu, rows, btn, "&cNotice", &lore, None);
            continue;
        }
        let Some(ref btn_locale) = btn.locale else {
            continue;
        };
        let loc_lower = btn_locale.to_ascii_lowercase();
        let display = lang
            .map(|l| l.locale_display(&loc_lower))
            .unwrap_or_else(|| loc_lower.clone());
        let selected = loc_lower == current;
        let lore = if selected {
            vec!["&a✓ Currently selected".to_owned()]
        } else {
            vec!["&8→ Click to change".to_owned()]
        };
        place_button(
            &mut menu,
            rows,
            btn,
            &format!("&fLanguage: &#ff793f{display}"),
            &lore,
            None,
        );
        for &slot in &btn.slots {
            if slot >= 0 && (slot as u32) < size {
                slot_actions.insert(slot as u32, SlotAction::SetLanguage(loc_lower.clone()));
            }
        }
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "rpgskills_lang",
        menu_type_for_rows(rows),
        RpgMenuSession {
            kind: MenuKind::LanguageSelector,
            menu_size: size,
            slot_actions,
        },
    );
    Ok(())
}

/// Registers inventory click/drag/close and player leave event handlers.
pub fn register_events(load: &mut Load<crate::RpgSkillsGui, Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = e.player();
        if !plugin.state.sessions.matches_menu_type(viewer, e.menu_type()) {
            return Ok(());
        }
        let Some(session) = plugin.state.sessions.get_cloned(viewer) else {
            return Ok(());
        };
        LockedSlots::top(session.data.menu_size).guard_click(e);
        if e.slot() < 0 || (e.slot() as u32) >= session.data.menu_size {
            return Ok(());
        }
        let slot = e.slot() as u32;
        let Some(action) = session.data.slot_actions.get(&slot).cloned() else {
            return Ok(());
        };
        handle_slot_click(&plugin.state, ctx, viewer, action);
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = e.player();
        if let Some(session) = plugin.state.sessions.get_cloned(viewer)
            && session.menu_type == e.menu_type()
        {
            LockedSlots::top(session.data.menu_size).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
        let _ = plugin
            .state
            .sessions
            .close_if_container(e.player(), e.container());
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        plugin.state.sessions.close(e.player());
        Ok(())
    })?;

    Ok(())
}

fn handle_slot_click(
    state: &Arc<RuntimeState>,
    _ctx: &Ctx<'_>,
    viewer: Uuid,
    action: SlotAction,
) {
    match action {
        SlotAction::OpenOverview => {
            if !has_perm(viewer, PERM_USE) {
                return;
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_overview_gui(&st, pctx, viewer);
                Ok(())
            });
        }
        SlotAction::OpenSkill(skill) => {
            if !has_perm(viewer, PERM_USE) {
                return;
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_skill_gui(&st, pctx, viewer, &skill);
                Ok(())
            });
        }
        SlotAction::OpenRanking { skill, page } => {
            if !has_perm(viewer, PERM_RANKING) {
                let _ = Player::new(viewer).send(to_text("&cYou don't have permission to view rankings."));
                return;
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_ranking_gui(&st, pctx, viewer, &skill, page);
                Ok(())
            });
        }
        SlotAction::OpenFishing(page) => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_fishing_gui(&st, pctx, viewer, page);
                Ok(())
            });
        }
        SlotAction::OpenLanguageSelector => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_language_gui(&st, pctx, viewer);
                Ok(())
            });
        }
        SlotAction::SetLanguage(loc) => {
            let bundle = state.bundle();
            if !bundle.langs.contains_key(&loc) {
                let _ = Player::new(viewer).send(to_text(&format!("&cLanguage '{loc}' does not exist.")));
                return;
            }
            match state.set_player_locale(viewer, &loc) {
                Ok(()) => {
                    let display = bundle
                        .lang(Some(&loc))
                        .map(|l| l.locale_display(&loc))
                        .unwrap_or_else(|| loc.clone());
                    let _ = Player::new(viewer).send(to_text(&format!(
                        "&aGUI language changed to &e{display}&a."
                    )));
                    let st = Arc::clone(state);
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = open_language_gui(&st, pctx, viewer);
                        Ok(())
                    });
                }
                Err(e) => {
                    let _ = Player::new(viewer).send(to_text(&format!("&cFailed to save language: {e}")));
                }
            }
        }
        SlotAction::Close => {
            state.sessions.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
        }
    }
}
