//! Interactive Chest GUIs matching Java `RadarNavigator` 1:1 slots, icons, and Vietnamese
//! `lang.yml` titles/lore.
//!
//! Uses `abi_support::menu::OpenMenuTracker` + `LockedSlots::top(size)` so items cannot be
//! taken out of menus.

use std::collections::HashMap;
use std::sync::Arc;

use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::{Ctx, ItemMeta, ItemStack, LockedSlots, Menu, Player, Text, Uuid, event};

use crate::compass::{energy_percent, format_energy_mm_ss};
use crate::config::{DisplayMode, LangConfig, OreTarget};
use crate::data::{SavedLocation, abi_uuid_string};
use crate::permissions::is_color_unlocked;
use crate::state::{
    CustomTarget, PERM_ADMIN, PurchaseOutcome, RadarMenuSession, RadarRuntime,
    collect_online_players, resolve_world_name,
};
use crate::stealth;

/// Fuel package slots in `FuelShopGUI` (27 slots).
const FUEL_PKG_SLOTS: [u32; 7] = [10, 11, 12, 13, 14, 15, 16];

/// Color selection entries `(slot, color_key, material, lang_key)`.
const COLOR_SLOTS: [(u32, &str, &str, &str); 8] = [
    (10, "WHITE", "QUARTZ", "color-gui.white"),
    (12, "GREEN", "EMERALD", "color-gui.green"),
    (14, "AQUA", "DIAMOND", "color-gui.aqua"),
    (16, "RED", "REDSTONE", "color-gui.red"),
    (19, "GOLD", "GOLD_INGOT", "color-gui.gold"),
    (21, "PURPLE", "AMETHYST_SHARD", "color-gui.purple"),
    (23, "PINK", "PINK_DYE", "color-gui.pink"),
    (25, "RAINBOW", "NETHER_STAR", "color-gui.rainbow"),
];

/// Active GUI view kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    /// 36-slot main menu.
    Main,
    /// 54-slot paginated ore selector.
    OreSelect {
        /// 0-based page index.
        page: usize,
    },
    /// 36-slot paginated player tracker selector.
    PlayerSelect {
        /// 0-based page index.
        page: usize,
    },
    /// 27-slot Vault fuel shop.
    FuelShop,
    /// 36-slot personal settings menu.
    Settings,
    /// 36-slot trail color selector.
    ColorSelect,
    /// 36-slot waypoints & warps menu.
    WaypointSelect,
    /// 36-slot personal waypoint list.
    PersonalWaypoints,
    /// 36-slot realtime player finder.
    FindPlayer {
        /// 0-based page index.
        page: usize,
    },
    /// 27-slot admin control panel.
    AdminMain,
    /// 54-slot admin ore list editor.
    AdminOreEdit,
    /// 54-slot admin system settings.
    AdminSettings,
}

/// Click action bound to a slot inside a tracked GUI session.
#[derive(Clone, Debug)]
pub enum SlotAction {
    OpenMain,
    OpenOreSelect(usize),
    OpenPlayerSelect(usize),
    OpenFuelShop,
    OpenSettings,
    OpenColorSelect,
    OpenWaypoints,
    OpenPersonalWaypoints,
    OpenFindPlayer(usize),
    OpenAdminMain,
    OpenAdminOreEdit,
    OpenAdminSettings,
    ToggleOre {
        ore_id: String,
        focus: bool,
        page: usize,
    },
    SelectPlayer {
        target_uuid: String,
        target_name: String,
        focus: bool,
        page: usize,
    },
    SelectFindPlayer {
        target_uuid: String,
        target_name: String,
        page: usize,
    },
    BuyFuel(usize),
    ToggleSound,
    CycleHudMode,
    CycleParticle,
    TogglePrivacy,
    CycleHoloStyle,
    CycleOreYOffset,
    CyclePlayerHoloMode,
    ToggleWaypointHolo,
    SelectColor(String),
    ToggleDeathTrack,
    TrackWaypoint(String),
    ShareLocation,
    ClearAll,
    AdminRechargeAll,
    AdminReload,
    AdminRemoveOre(String),
    AdminAddHandOre,
    AdminStepRadius(i32),
    AdminStepScanInterval(i64),
    AdminStepMaxEnergy(f64),
    AdminStepDrain(f64),
    AdminRechargeRate(f64),
    AdminToggleRechargeHold,
    AdminToggleGlow,
    AdminToggleBeacon,
    AdminToggleDust,
    Close,
}

fn mat_key(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "minecraft:stone".to_owned();
    }
    if let Some(rest) = trimmed.strip_prefix("minecraft:") {
        format!("minecraft:{}", rest.to_ascii_lowercase())
    } else {
        format!("minecraft:{}", trimmed.to_ascii_lowercase())
    }
}

fn build_item(material: &str, name: &str, lore: &[String]) -> Option<ItemStack> {
    let key = mat_key(material);
    let item = ItemStack::of(&key, 1)
        .or_else(|_| ItemStack::of("minecraft:paper", 1))
        .ok()?;
    let mut meta = ItemMeta::new().name(Text::legacy(name));
    if !lore.is_empty() {
        let lines: Vec<Text> = lore.iter().map(|s| Text::legacy(s)).collect();
        meta = meta.lore(lines);
    }
    for (k, v) in meta.components() {
        let _ = item.set_component(&k, &v);
    }
    Some(item)
}

fn fill_menu(mut menu: Menu, size: u32, pane_mat: &str) -> Menu {
    if let Some(proto) = build_item(pane_mat, " ", &[]) {
        for slot in 0..size {
            if let Ok(copy) = proto.try_clone() {
                menu = menu.set(slot, copy);
            }
        }
    }
    menu
}

fn set_slot(menu: Menu, slot: u32, item: Option<ItemStack>) -> Menu {
    if let Some(it) = item {
        menu.set(slot, it)
    } else {
        menu
    }
}

fn pin_item(energy: f64, max_e: f64, lang: &LangConfig) -> Option<ItemStack> {
    let (m, s) = format_energy_mm_ss(energy);
    let pct = energy_percent(energy, max_e).to_string();
    let name = lang.format(
        "gui-items.pin-display",
        "&e&lPIN &a{m}:{s} &7| &e{pct}% ⚡",
        &[("m", &m), ("s", &s), ("pct", &pct)],
    );
    let lore = lang.indexed_lines(
        "gui-items.pin-lore",
        &[
            "&7Pin tự sạc khi không dò tìm",
            "&7Sạc tự động khi cất la bàn",
            "&eClick → &7Mua pin nhanh",
        ],
    );
    build_item("REDSTONE_TORCH", &name, &lore)
}

fn open_session(
    rt: &RadarRuntime,
    ctx: &Ctx<'_>,
    player: &Player,
    kind: MenuKind,
    size: u32,
    menu: Menu,
    actions: HashMap<u32, SlotAction>,
) {
    let uuid = player.uuid();
    let container_id = ctx.player(uuid).open(&menu);
    if let Ok(cid) = container_id {
        let menu_type = match size {
            27 => "minecraft:generic_9x3",
            36 => "minecraft:generic_9x4",
            _ => "minecraft:generic_9x6",
        };
        rt.menus.open(
            uuid,
            cid,
            "radarnav",
            menu_type,
            RadarMenuSession {
                kind,
                size,
                actions,
            },
        );
    }
}

/// Opens the 36-slot Main Radar Menu.
pub fn open_main_menu(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player) {
    let uuid = player.uuid();
    rt.ensure_player_loaded(uuid);
    let lang = rt.lang();
    let perms = rt.player_perms(player);
    let is_admin = player.has_permission(PERM_ADMIN).unwrap_or(false);

    let (energy, ore_count, player_count, death_loc) = rt
        .states
        .get(&uuid.to_u128())
        .map_or((0.0, 0, 0, None), |s| {
            (
                s.data.energy_seconds,
                s.data.active_ore_ids.len(),
                s.data.target_player_uuids.len(),
                s.data.parsed_death_loc(),
            )
        });

    let title = lang.get("gui.main-title", "&8[ Radar Navigator — Menu Chính ]");
    let mut menu = fill_menu(Menu::chest(4, Text::legacy(&title)), 36, "BLACK_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    if let Some(it) = pin_item(energy, perms.max_energy_seconds, &lang) {
        menu = menu.set(4, it);
        actions.insert(4, SlotAction::OpenFuelShop);
    }

    let p_status = if player_count > 0 {
        lang.format(
            "gui-items.player-btn-active",
            "&7Đang theo dõi: &a{count} người",
            &[("count", &player_count.to_string())],
        )
    } else {
        lang.get("gui-items.player-btn-empty", "&7Chưa chọn người chơi nào")
    };
    menu = set_slot(
        menu,
        10,
        build_item(
            "PLAYER_HEAD",
            &lang.get("gui-items.player-btn-name", "&b&lTHEO DÕI NGƯỜI CHƠI"),
            &[
                p_status,
                lang.get("main-menu.click-to-manage", "&eClick để xem & quản lý"),
            ],
        ),
    );
    actions.insert(10, SlotAction::OpenPlayerSelect(0));

    let death_status = if let Some(loc) = death_loc {
        lang.format(
            "main-menu.death-status-has",
            "&a✔ Đã ghi nhớ tọa độ ({x}, {y}, {z})",
            &[
                ("x", &format!("{:.0}", loc.x)),
                ("y", &format!("{:.0}", loc.y)),
                ("z", &format!("{:.0}", loc.z)),
            ],
        )
    } else {
        lang.get("main-menu.death-status-none", "&c✘ Chưa có dữ liệu điểm chết")
    };
    menu = set_slot(
        menu,
        12,
        build_item(
            "SKELETON_SKULL",
            &lang.get("main-menu.death-btn-name", "&c&l💀 VỊ TRÍ CHẾT GẦN NHẤT"),
            &[
                death_status,
                lang.get("main-menu.click-to-track", "&eClick để định vị ngay"),
            ],
        ),
    );
    actions.insert(12, SlotAction::ToggleDeathTrack);

    let o_status = if ore_count > 0 {
        lang.format(
            "gui-items.ore-btn-active",
            "&7Đang dò: &a{count} loại",
            &[("count", &ore_count.to_string())],
        )
    } else {
        lang.get("gui-items.ore-btn-empty", "&7Chưa chọn quặng nào")
    };
    menu = set_slot(
        menu,
        14,
        build_item(
            "DIAMOND_ORE",
            &lang.get("gui-items.ore-btn-name", "&6&lDÒ QUẶNG & KHỐI HIẾM"),
            &[
                o_status,
                lang.get("main-menu.click-to-manage", "&eClick để xem & quản lý"),
            ],
        ),
    );
    actions.insert(14, SlotAction::OpenOreSelect(0));

    menu = set_slot(
        menu,
        16,
        build_item(
            "COMPASS",
            &lang.get("main-menu.waypoint-btn-name", "&a&l📍 MỐC TỌA ĐỘ & WARPS"),
            &[
                lang.get(
                    "main-menu.waypoint-btn-lore-1",
                    "&7Giường ngủ, Điểm chết, Mốc cá nhân & Warps",
                ),
                lang.get("main-menu.click-to-open", "&eClick để mở"),
            ],
        ),
    );
    actions.insert(16, SlotAction::OpenWaypoints);

    menu = set_slot(
        menu,
        20,
        build_item(
            "COMPARATOR",
            &lang.get("main-menu.settings-btn-name", "&e&l⚙️ CÀI ĐẶT CÁ NHÂN"),
            &[
                lang.get(
                    "main-menu.settings-btn-lore-1",
                    "&7Tùy chỉnh HUD, Vệt hạt & Quyền riêng tư",
                ),
                lang.get("main-menu.click-to-open", "&eClick để mở"),
            ],
        ),
    );
    actions.insert(20, SlotAction::OpenSettings);

    menu = set_slot(
        menu,
        22,
        build_item(
            "GLOWSTONE",
            &lang.get("main-menu.fuel-btn-name", "&6&lMua Pin Năng Lượng"),
            &[
                lang.get("main-menu.fuel-btn-lore-1", "&7Mua pin bằng tiền in-game"),
                lang.get("main-menu.fuel-btn-lore-2", "&eClick để mở cửa hàng"),
            ],
        ),
    );
    actions.insert(22, SlotAction::OpenFuelShop);

    if is_admin {
        menu = set_slot(
            menu,
            24,
            build_item(
                "NETHER_STAR",
                &lang.get("admin-gui.btn-admin-main", "&e&l⚙ BẢNG ĐIỀU KHIỂN ADMIN"),
                &[
                    lang.get(
                        "admin-gui.admin-btn-lore-1",
                        "&7Cấu hình hệ thống & Quản lý quặng",
                    ),
                    lang.get("admin-gui.admin-btn-lore-2", "&eClick để mở Admin GUI"),
                ],
            ),
        );
        actions.insert(24, SlotAction::OpenAdminMain);
    }

    menu = set_slot(
        menu,
        31,
        build_item(
            "TNT",
            &lang.get("main-menu.clear-all-btn", "&c&l🛑 TẮT TẤT CẢ ĐỊNH VỊ"),
            &[
                lang.get(
                    "main-menu.clear-all-lore-1",
                    "&7Xóa tất cả dò quặng, tracking player, mốc & vệt hạt",
                ),
                lang.get(
                    "main-menu.clear-all-click",
                    "&eClick → &cTắt toàn bộ định vị ngay",
                ),
            ],
        ),
    );
    actions.insert(31, SlotAction::ClearAll);

    menu = set_slot(
        menu,
        35,
        build_item("BARRIER", &lang.get("gui-items.close-btn", "&c✖ ĐÓNG MENU"), &[]),
    );
    actions.insert(35, SlotAction::Close);

    open_session(rt, ctx, player, MenuKind::Main, 36, menu, actions);
}

/// Opens the 54-slot paginated Ore Selector (18 ores per page, toggle panes underneath).
pub fn open_ore_select(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player, page: usize) {
    let uuid = player.uuid();
    rt.ensure_player_loaded(uuid);
    let cfg = rt.config();
    let lang = rt.lang();
    let perms = rt.player_perms(player);
    let per_page = 18usize;
    let total_pages = cfg.targets.ores.len().div_ceil(per_page).max(1);
    let page = page.min(total_pages - 1);

    let title = lang.format(
        "gui.ore-title",
        "&8[ Radar — Dò Quặng (Tr.{page}) ]",
        &[("page", &(page + 1).to_string())],
    );
    let mut menu = fill_menu(Menu::chest(6, Text::legacy(&title)), 54, "GRAY_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    let (energy, active_ids, focused) = rt
        .states
        .get(&uuid.to_u128())
        .map_or((0.0, Vec::new(), None), |s| {
            (
                s.data.energy_seconds,
                s.data.active_ore_ids.clone(),
                s.data.focused_target.clone(),
            )
        });

    let hint = lang.indexed_lines(
        "gui-items.click-hint-ore",
        &[
            "&eChuột trái: &fBật/Tắt theo dõi",
            "&eChuột phải: &fKhóa 360° vào loại này",
        ],
    );

    for (idx, ore) in cfg
        .targets
        .ores
        .iter()
        .skip(page * per_page)
        .take(per_page)
        .enumerate()
    {
        let item_slot = if idx < 9 { idx as u32 } else { (idx + 9) as u32 };
        let pane_slot = item_slot + 9;
        let is_on = active_ids.iter().any(|id| id == &ore.id);
        let is_focus = focused.as_deref() == Some(ore.id.as_str());

        let mut lore = Vec::with_capacity(4);
        lore.push(if is_on {
            lang.get("gui-items.tracking-on", "&a✔ ĐANG THEO DÕI")
        } else {
            lang.get("gui-items.tracking-off", "&c✘ CHƯA THEO DÕI")
        });
        if is_focus {
            lore.push(lang.get("gui-items.focus-lock", "&e🎯 ĐANG KHÓA MỤC TIÊU"));
        }
        lore.extend(hint.iter().cloned());

        let display_name = lang.ore_name(&ore.id);
        let mat = if ore.gui_item.is_empty() {
            &ore.id
        } else {
            &ore.gui_item
        };
        menu = set_slot(menu, item_slot, build_item(mat, &display_name, &lore));
        actions.insert(
            item_slot,
            SlotAction::ToggleOre {
                ore_id: ore.id.clone(),
                focus: false,
                page,
            },
        );

        let pane_mat = if is_on {
            "LIME_STAINED_GLASS_PANE"
        } else {
            "RED_STAINED_GLASS_PANE"
        };
        let pane_name = if is_on {
            lang.get("gui-items.tracking-on", "&a✔ ĐANG THEO DÕI")
        } else {
            lang.get("gui-items.tracking-off", "&c✘ CHƯA THEO DÕI")
        };
        menu = set_slot(menu, pane_slot, build_item(pane_mat, &pane_name, &lore));
        actions.insert(
            pane_slot,
            SlotAction::ToggleOre {
                ore_id: ore.id.clone(),
                focus: false,
                page,
            },
        );
    }

    menu = set_slot(
        menu,
        44,
        build_item("BARRIER", &lang.get("gui-items.back-btn", "&c◄ QUAY LẠI"), &[]),
    );
    actions.insert(44, SlotAction::OpenMain);

    if page > 0 {
        menu = set_slot(
            menu,
            45,
            build_item(
                "ARROW",
                &lang.format(
                    "gui-items.prev-btn",
                    "&c◄ TRANG TRƯỚC ({n})",
                    &[("n", &page.to_string())],
                ),
                &[],
            ),
        );
        actions.insert(45, SlotAction::OpenOreSelect(page - 1));
    }
    if page + 1 < total_pages {
        menu = set_slot(
            menu,
            52,
            build_item(
                "ARROW",
                &lang.format(
                    "gui-items.next-btn",
                    "&aTRANG TIẾP ► ({n})",
                    &[("n", &(page + 2).to_string())],
                ),
                &[],
            ),
        );
        actions.insert(52, SlotAction::OpenOreSelect(page + 1));
    }
    if let Some(it) = pin_item(energy, perms.max_energy_seconds, &lang) {
        menu = menu.set(53, it);
        actions.insert(53, SlotAction::OpenFuelShop);
    }

    open_session(
        rt,
        ctx,
        player,
        MenuKind::OreSelect { page },
        54,
        menu,
        actions,
    );
}

/// Opens the 36-slot paginated Player Tracking Selector (respects `stealthfilter.v1`).
pub fn open_player_select(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player, page: usize) {
    let uuid = player.uuid();
    rt.ensure_player_loaded(uuid);
    let lang = rt.lang();
    let online = collect_online_players(rt);
    let viewer_world = player
        .position()
        .map_or_else(|_| "world".to_owned(), |p| resolve_world_name(p.world));

    let visible: Vec<_> = online
        .values()
        .filter(|info| info.uuid.to_u128() != uuid.to_u128() && stealth::can_see(uuid, info.uuid))
        .cloned()
        .collect();

    let per_page = 18usize;
    let total_pages = visible.len().div_ceil(per_page).max(1);
    let page = page.min(total_pages - 1);

    let title = lang.format(
        "gui.player-title",
        "&8[ Radar — Định Vị Player (Tr.{page}) ]",
        &[("page", &(page + 1).to_string())],
    );
    let mut menu = fill_menu(Menu::chest(4, Text::legacy(&title)), 36, "BLACK_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    let (tracked, focused, viewer_public) = rt
        .states
        .get(&uuid.to_u128())
        .map_or((Vec::new(), None, false), |s| {
            (
                s.data.target_player_uuids.clone(),
                s.data.focused_target.clone(),
                s.data.public_tracking_mode,
            )
        });

    for (slot, info) in visible
        .iter()
        .skip(page * per_page)
        .take(per_page)
        .enumerate()
    {
        let t_str = abi_uuid_string(info.uuid);
        let is_on = tracked.iter().any(|u| u == &t_str);
        let is_focus = focused.as_deref() == Some(t_str.as_str());
        let world_line = if info.location.world == viewer_world {
            lang.format(
                "player-gui.same-world",
                "&a✔ Cùng thế giới &7({world})",
                &[("world", &info.location.world)],
            )
        } else {
            lang.format(
                "player-gui.other-world",
                "&c⚠ Khác thế giới &7({world})",
                &[("world", &info.location.world)],
            )
        };
        let mut lore = vec![world_line];
        if is_on {
            lore.push(lang.get(
                "player-gui.tracking-active",
                "&b📡 Đang theo dõi HUD + Hologram 3D",
            ));
            if is_focus {
                lore.push(lang.get(
                    "player-gui.tracking-focused",
                    "&e★ Đang khóa tập trung vào đây",
                ));
            }
        } else {
            lore.push(lang.get("player-gui.not-tracking", "&c✘ Chưa theo dõi"));
            lore.push(lang.get("player-gui.click-track", "&eClick → &aBật Theo Dõi"));
        }
        let name = lang.format(
            "player-gui.player-head-name",
            "&b👤 {name}",
            &[("name", &info.name)],
        );
        menu = set_slot(menu, slot as u32, build_item("PLAYER_HEAD", &name, &lore));
        actions.insert(
            slot as u32,
            SlotAction::SelectPlayer {
                target_uuid: t_str,
                target_name: info.name.clone(),
                focus: false,
                page,
            },
        );
    }

    if page > 0 {
        menu = set_slot(
            menu,
            18,
            build_item(
                "ARROW",
                &lang.format(
                    "gui-items.prev-btn",
                    "&c◄ TRANG TRƯỚC ({n})",
                    &[("n", &page.to_string())],
                ),
                &[],
            ),
        );
        actions.insert(18, SlotAction::OpenPlayerSelect(page - 1));
    }
    if page + 1 < total_pages {
        menu = set_slot(
            menu,
            26,
            build_item(
                "ARROW",
                &lang.format(
                    "gui-items.next-btn",
                    "&aTRANG TIẾP ► ({n})",
                    &[("n", &(page + 2).to_string())],
                ),
                &[],
            ),
        );
        actions.insert(26, SlotAction::OpenPlayerSelect(page + 1));
    }
    menu = set_slot(
        menu,
        27,
        build_item("BARRIER", &lang.get("gui-items.back-btn", "&c◄ QUAY LẠI"), &[]),
    );
    actions.insert(27, SlotAction::OpenMain);

    let priv_mat = if viewer_public { "LIME_DYE" } else { "RED_DYE" };
    let priv_lore = if viewer_public {
        lang.get(
            "player-gui.privacy-public-lore",
            "&aCÔNG KHAI &7(Ai cũng có thể định vị bạn)",
        )
    } else {
        lang.get(
            "player-gui.privacy-private-lore",
            "&cCẦN CẤP QUYỀN &7(Phải gửi yêu cầu hỏi ý kiến)",
        )
    };
    menu = set_slot(
        menu,
        31,
        build_item(
            priv_mat,
            &lang.get("player-gui.privacy-btn-name", "&e&l🔒 QUYỀN RIÊNG TƯ CÁ NHÂN"),
            &[
                priv_lore,
                lang.get(
                    "player-gui.click-toggle-privacy",
                    "&eClick → &aĐổi chế độ quyền riêng tư",
                ),
            ],
        ),
    );
    actions.insert(31, SlotAction::TogglePrivacy);

    open_session(
        rt,
        ctx,
        player,
        MenuKind::PlayerSelect { page },
        36,
        menu,
        actions,
    );
}

/// Opens the 27-slot Vault Fuel Shop.
pub fn open_fuel_shop(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player) {
    let uuid = player.uuid();
    rt.ensure_player_loaded(uuid);
    let cfg = rt.config();
    let lang = rt.lang();
    let perms = rt.player_perms(player);
    let energy = rt
        .states
        .get(&uuid.to_u128())
        .map_or(0.0, |s| s.data.energy_seconds);

    let title = lang.get("gui.fuel-title", "&8[ Radar — Mua Pin Năng Lượng ]");
    let mut menu = fill_menu(Menu::chest(3, Text::legacy(&title)), 27, "GRAY_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    menu = set_slot(menu, 4, pin_item(energy, perms.max_energy_seconds, &lang));

    for (idx, pkg) in cfg.energy.shop.packages.iter().enumerate() {
        let Some(&slot) = FUEL_PKG_SLOTS.get(idx) else {
            break;
        };
        menu = set_slot(menu, slot, build_item(&pkg.icon, &pkg.name, &pkg.lore));
        actions.insert(slot, SlotAction::BuyFuel(idx));
    }

    menu = set_slot(
        menu,
        22,
        build_item("BARRIER", &lang.get("gui-items.back-btn", "&c◄ QUAY LẠI"), &[]),
    );
    actions.insert(22, SlotAction::OpenMain);

    open_session(rt, ctx, player, MenuKind::FuelShop, 27, menu, actions);
}

/// Opens the 36-slot Personal Settings Menu.
pub fn open_settings(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player) {
    let uuid = player.uuid();
    rt.ensure_player_loaded(uuid);
    let lang = rt.lang();
    let perms = rt.player_perms(player);
    let Some(data) = rt.states.get(&uuid.to_u128()).map(|s| s.data.clone()) else {
        return;
    };

    let title = lang.get("gui.settings-title", "&8[ Radar ] Cài Đặt Cá Nhân");
    let mut menu = fill_menu(Menu::chest(4, Text::legacy(&title)), 36, "BLACK_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    let on_str = lang.get("chat.status-on", "BẬT");
    let off_str = lang.get("chat.status-off", "TẮT");

    menu = set_slot(
        menu,
        4,
        build_item(
            "NOTE_BLOCK",
            &lang.get("settings-gui.sound-btn-name", "&6&l🔔 ÂM THANH PHẢN HỒI"),
            &[
                lang.format(
                    "settings-gui.sound-status",
                    "&7Âm thanh phản hồi: {state}",
                    &[("state", if data.sound_enabled { &on_str } else { &off_str })],
                ),
                lang.get(
                    "settings-gui.sound-click",
                    "&eClick → &aĐổi bật/tắt âm thanh thông báo",
                ),
            ],
        ),
    );
    actions.insert(4, SlotAction::ToggleSound);

    menu = set_slot(
        menu,
        10,
        build_item(
            "BEACON",
            &lang.get("settings-gui.hud-btn-name", "&b&l📱 CHẾ ĐỘ HIỂN THỊ HUD"),
            &[
                lang.format(
                    "settings-gui.hud-current",
                    "&7Chế độ hiện tại: &e{mode}",
                    &[("mode", &data.personal_display_mode)],
                ),
                lang.get("settings-gui.hud-bossbar", "&7• BOSSBAR: Hiển thị đỉnh màn hình"),
                lang.get("settings-gui.hud-actionbar", "&7• ACTIONBAR: Hiển thị trên thanh máu"),
                lang.get("settings-gui.hud-both", "&7• BOTH: Hiển thị cả hai"),
                lang.get("settings-gui.hud-click", "&eClick → &aXoay vòng chế độ hiển thị"),
            ],
        ),
    );
    actions.insert(10, SlotAction::CycleHudMode);

    let group_label = perms.group_name.as_deref().map_or_else(
        || lang.get("settings-gui.particle-group-default", "THƯỜNG"),
        str::to_uppercase,
    );
    menu = set_slot(
        menu,
        12,
        build_item(
            "BLAZE_POWDER",
            &lang.get("settings-gui.particle-btn-name", "&e&l✨ HIỆU ỨNG VỆT HẠT DẪN ĐƯỜNG"),
            &[
                lang.format(
                    "settings-gui.particle-current",
                    "&7Loại hạt hiện tại: &a{type}",
                    &[("type", &data.trail_particle_type)],
                ),
                lang.format(
                    "settings-gui.particle-group",
                    "&7Đặc quyền nhóm: &6{group}",
                    &[("group", &group_label)],
                ),
                lang.get(
                    "settings-gui.particle-click",
                    "&eClick → &aĐổi hiệu ứng hạt dẫn đường",
                ),
            ],
        ),
    );
    actions.insert(12, SlotAction::CycleParticle);

    menu = set_slot(
        menu,
        14,
        build_item(
            "REDSTONE",
            &lang.get("settings-gui.color-btn-name", "&c&l🎨 MÀU SẮC HẠT LA BÀN"),
            &[
                lang.format(
                    "settings-gui.color-current",
                    "&7Màu sắc hiện tại: &e{color}",
                    &[("color", &data.trail_color)],
                ),
                lang.format(
                    "settings-gui.color-count",
                    "&7Số màu đã mở: &b{count} màu",
                    &[("count", &perms.unlocked_colors.len().to_string())],
                ),
                lang.get("settings-gui.color-click", "&eClick → &aMở menu chọn màu sắc"),
            ],
        ),
    );
    actions.insert(14, SlotAction::OpenColorSelect);

    let priv_state = if data.public_tracking_mode {
        lang.get("settings-gui.privacy-public", "&aCÔNG KHAI")
    } else {
        lang.get("settings-gui.privacy-private", "&cCẦN CẤP QUYỀN (HỎI Ý KIẾN)")
    };
    menu = set_slot(
        menu,
        16,
        build_item(
            "SHIELD",
            &lang.get("settings-gui.privacy-btn-name", "&a&l🛡️ QUYỀN RIÊNG TƯ TRACKING"),
            &[
                lang.format(
                    "settings-gui.privacy-status",
                    "&7Trạng thái: {state}",
                    &[("state", &priv_state)],
                ),
                lang.get(
                    "settings-gui.privacy-click",
                    "&eClick → &aBật/Tắt chế độ riêng tư",
                ),
            ],
        ),
    );
    actions.insert(16, SlotAction::TogglePrivacy);

    menu = set_slot(
        menu,
        19,
        build_item(
            "DIAMOND_ORE",
            &lang.get("settings-gui.holo-style-btn-name", "&d&l🔮 KIỂU HIỂN THỊ HOLOGRAM"),
            &[
                lang.format(
                    "settings-gui.holo-style-current",
                    "&7Kiểu hiển thị: &d{style}",
                    &[("style", &data.holo_display_style)],
                ),
                lang.get(
                    "settings-gui.holo-style-click",
                    "&eClick → &aXoay vòng kiểu Hologram",
                ),
            ],
        ),
    );
    actions.insert(19, SlotAction::CycleHoloStyle);

    menu = set_slot(
        menu,
        21,
        build_item(
            "FEATHER",
            &lang.get("settings-gui.holo-y-btn-name", "&f&l☁️ ĐỘ CAO HOLOGRAM QUẶNG"),
            &[
                lang.format(
                    "settings-gui.holo-y-current",
                    "&7Độ cao Hologram: &b+{val}m",
                    &[("val", &format!("{:.1}", data.ore_holo_y_offset))],
                ),
                lang.get(
                    "settings-gui.holo-y-click",
                    "&eClick → &aĐổi độ cao (+0.6m / +1.0m / +1.5m / +2.0m)",
                ),
            ],
        ),
    );
    actions.insert(21, SlotAction::CycleOreYOffset);

    menu = set_slot(
        menu,
        23,
        build_item(
            "ARMOR_STAND",
            &lang.get(
                "settings-gui.player-holo-btn-name",
                "&c&l👤 HOLOGRAM PLAYER (VĂN BẢN 3D)",
            ),
            &[
                lang.format(
                    "settings-gui.player-holo-current",
                    "&7Chế độ hiện tại: &b{mode}",
                    &[("mode", &data.player_holo_mode)],
                ),
                lang.get(
                    "settings-gui.player-holo-click",
                    "&eClick → &aXoay vòng chế độ Hologram Player",
                ),
            ],
        ),
    );
    actions.insert(23, SlotAction::CyclePlayerHoloMode);

    let wp_holo_state = if data.waypoint_holo_enabled {
        lang.get("settings-gui.wp-holo-on", "&aBẬT (3D NỔI)")
    } else {
        lang.get("settings-gui.wp-holo-off", "&cTẮT")
    };
    menu = set_slot(
        menu,
        25,
        build_item(
            "NAME_TAG",
            &lang.get("settings-gui.wp-holo-btn-name", "&a&l📍 HOLOGRAM MỐC TỌA ĐỘ"),
            &[
                lang.format(
                    "settings-gui.wp-holo-status",
                    "&7Trạng thái: {state}",
                    &[("state", &wp_holo_state)],
                ),
                lang.get(
                    "settings-gui.wp-holo-click",
                    "&eClick → &aBật/Tắt Hologram Mốc Tọa Độ",
                ),
            ],
        ),
    );
    actions.insert(25, SlotAction::ToggleWaypointHolo);

    menu = set_slot(
        menu,
        31,
        build_item(
            "ARROW",
            &lang.get("gui.btn-back", "&c◄ QUAY LẠI MENU CHÍNH"),
            &[],
        ),
    );
    actions.insert(31, SlotAction::OpenMain);

    open_session(rt, ctx, player, MenuKind::Settings, 36, menu, actions);
}

/// Opens the 36-slot Trail Color Selector.
pub fn open_color_select(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player) {
    let uuid = player.uuid();
    rt.ensure_player_loaded(uuid);
    let lang = rt.lang();
    let perms = rt.player_perms(player);
    let current = rt
        .states
        .get(&uuid.to_u128())
        .map_or_else(|| "WHITE".to_owned(), |s| s.data.trail_color.clone());

    let title = lang.get("gui.color-title", "&8[ Radar ] Chọn Màu Hạt Dẫn Đường");
    let mut menu = fill_menu(Menu::chest(4, Text::legacy(&title)), 36, "BLACK_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    for (slot, color_key, mat, lang_key) in COLOR_SLOTS {
        let unlocked = is_color_unlocked(&perms, color_key);
        let active = current.eq_ignore_ascii_case(color_key);
        let mut lore = Vec::new();
        if active {
            lore.push(lang.get("color-gui.active", "&a✔ ĐANG SỬ DỤNG MÀU NÀY"));
        } else if unlocked {
            lore.push(lang.get("color-gui.unlocked", "&e✔ Đã mở khóa"));
            lore.push(lang.get("color-gui.click-select", "&eClick → &aĐổi sang màu này"));
        } else {
            lore.push(lang.get("color-gui.locked", "&c🔒 ĐANG KHÓA"));
            lore.push(lang.format(
                "color-gui.locked-note",
                "&7Yêu cầu nhóm VIP hoặc quyền &eradar.color.{key}",
                &[("key", &color_key.to_ascii_lowercase())],
            ));
        }
        let icon = if unlocked { mat } else { "GRAY_DYE" };
        menu = set_slot(menu, slot, build_item(icon, &lang.get(lang_key, color_key), &lore));
        actions.insert(slot, SlotAction::SelectColor(color_key.to_owned()));
    }

    menu = set_slot(
        menu,
        31,
        build_item(
            "ARROW",
            &lang.get("color-gui.btn-back", "&c◄ QUAY LẠI CÀI ĐẶT"),
            &[],
        ),
    );
    actions.insert(31, SlotAction::OpenSettings);

    open_session(rt, ctx, player, MenuKind::ColorSelect, 36, menu, actions);
}

/// Opens the 36-slot Waypoints & Warps Menu.
pub fn open_waypoints(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player) {
    let uuid = player.uuid();
    rt.ensure_player_loaded(uuid);
    let lang = rt.lang();
    let (death_loc, wp_count) = rt
        .states
        .get(&uuid.to_u128())
        .map_or((None, 0), |s| {
            (s.data.parsed_death_loc(), s.data.personal_waypoints.len())
        });

    let title = lang.get("waypoint-gui.title", "&8[ RADAR ] TÌM VỊ TRÍ & WARPS");
    let mut menu = fill_menu(Menu::chest(4, Text::legacy(&title)), 36, "BLACK_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    menu = set_slot(
        menu,
        4,
        build_item(
            "PAPER",
            &lang.get(
                "waypoint-gui.share-btn-name",
                "&e&l💬 CHIA SẺ TỌA ĐỘ CHO ĐỒNG ĐỘI",
            ),
            &[
                lang.get("waypoint-gui.share-lore-1", "&7Gửi tọa độ đứng hiện tại vào Chat"),
                lang.get(
                    "waypoint-gui.share-click",
                    "&eClick → &aChia sẻ tọa độ cho toàn Server",
                ),
            ],
        ),
    );
    actions.insert(4, SlotAction::ShareLocation);

    let death_lore = if let Some(loc) = death_loc {
        vec![
            lang.format(
                "waypoint-gui.death-coords",
                "&7Tọa độ: &f{x}, {y}, {z} &8({world})",
                &[
                    ("x", &format!("{:.0}", loc.x)),
                    ("y", &format!("{:.0}", loc.y)),
                    ("z", &format!("{:.0}", loc.z)),
                    ("world", &loc.world),
                ],
            ),
            lang.get(
                "waypoint-gui.death-click-start",
                "&eClick → &aĐịnh vị vị trí chết nhặt đồ",
            ),
        ]
    } else {
        vec![lang.get(
            "waypoint-gui.death-none",
            "&7Chưa ghi nhận điểm chết nào gần đây!",
        )]
    };
    menu = set_slot(
        menu,
        10,
        build_item(
            "SKELETON_SKULL",
            &lang.get("waypoint-gui.death-btn-name", "&c&l💀 VỊ TRÍ CHẾT GẦN NHẤT"),
            &death_lore,
        ),
    );
    actions.insert(10, SlotAction::ToggleDeathTrack);

    menu = set_slot(
        menu,
        12,
        build_item(
            "RED_BED",
            &lang.get("waypoint-gui.bed-btn-name", "&e&l🛏️ GIƯỜNG NGỦ / CMI HOME"),
            &[lang.get(
                "waypoint-gui.bed-none",
                "&7Chưa tìm thấy vị trí giường ngủ!",
            )],
        ),
    );

    menu = set_slot(
        menu,
        14,
        build_item(
            "COMPASS",
            &lang.get("waypoint-gui.wp-btn-name", "&a&l📍 MỐC TỌA ĐỘ CÁ NHÂN"),
            &[
                lang.format(
                    "waypoint-gui.wp-saved",
                    "&7Đã lưu: &a{count} &7mốc cá nhân",
                    &[("count", &wp_count.to_string())],
                ),
                lang.get(
                    "waypoint-gui.wp-hint",
                    "&7Dùng lệnh &f/radar save <tên> &7để thêm mốc",
                ),
                lang.get(
                    "waypoint-gui.wp-click",
                    "&eClick → &aChọn mốc cá nhân để định vị",
                ),
            ],
        ),
    );
    actions.insert(14, SlotAction::OpenPersonalWaypoints);

    menu = set_slot(
        menu,
        16,
        build_item(
            "NETHER_STAR",
            &lang.get(
                "waypoint-gui.warp-btn-name",
                "&d&l🌀 PLAYER WARPS & SERVER WARPS",
            ),
            &[lang.get(
                "waypoint-gui.warp-none",
                "&7Chưa có Warp công cộng nào!",
            )],
        ),
    );

    menu = set_slot(
        menu,
        22,
        build_item(
            "PLAYER_HEAD",
            &lang.get("waypoint-gui.find-btn-name", "&b&l👤 DÒ TÌM NGƯỜI CHƠI"),
            &[
                lang.get(
                    "waypoint-gui.find-lore-1",
                    "&7Theo dõi realtime + Vệt hạt chạy theo",
                ),
                lang.get(
                    "waypoint-gui.find-click",
                    "&eClick → &aChọn người chơi để dò tìm",
                ),
            ],
        ),
    );
    actions.insert(22, SlotAction::OpenFindPlayer(0));

    menu = set_slot(
        menu,
        31,
        build_item(
            "ARROW",
            &lang.get("gui.btn-back", "&c◄ QUAY LẠI MENU CHÍNH"),
            &[],
        ),
    );
    actions.insert(31, SlotAction::OpenMain);

    open_session(
        rt,
        ctx,
        player,
        MenuKind::WaypointSelect,
        36,
        menu,
        actions,
    );
}

/// Opens the 36-slot Personal Waypoints picker.
pub fn open_personal_waypoints(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player) {
    let uuid = player.uuid();
    rt.ensure_player_loaded(uuid);
    let lang = rt.lang();
    let (wps, icons) = rt
        .states
        .get(&uuid.to_u128())
        .map_or((Default::default(), Default::default()), |s| {
            (
                s.data.personal_waypoints.clone(),
                s.data.waypoint_icons.clone(),
            )
        });

    let title = lang.get("waypoint-gui.wp-btn-name", "&8[ Radar ] Mốc Cá Nhân");
    let mut menu = fill_menu(Menu::chest(4, Text::legacy(&title)), 36, "BLACK_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    for (slot, (name, raw_loc)) in wps.iter().take(27).enumerate() {
        let mat = icons.get(name).map_or("COMPASS", String::as_str);
        let lore = if let Some(loc) = SavedLocation::parse(raw_loc) {
            vec![
                format!("&7{} ({:.0}, {:.0}, {:.0})", loc.world, loc.x, loc.y, loc.z),
                "&eClick → &aBật la bàn tới mốc này".to_owned(),
            ]
        } else {
            vec!["&cTọa độ không hợp lệ".to_owned()]
        };
        menu = set_slot(menu, slot as u32, build_item(mat, &format!("&a&l{name}"), &lore));
        actions.insert(slot as u32, SlotAction::TrackWaypoint(name.clone()));
    }

    menu = set_slot(
        menu,
        31,
        build_item(
            "ARROW",
            &lang.get("gui.btn-back-waypoint", "&c◄ Quay lại Mốc Tọa Độ"),
            &[],
        ),
    );
    actions.insert(31, SlotAction::OpenWaypoints);

    open_session(
        rt,
        ctx,
        player,
        MenuKind::PersonalWaypoints,
        36,
        menu,
        actions,
    );
}

/// Opens the 36-slot Realtime Find Player GUI (respects `stealthfilter.v1`).
pub fn open_find_player(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player, page: usize) {
    let uuid = player.uuid();
    rt.ensure_player_loaded(uuid);
    let lang = rt.lang();
    let online = collect_online_players(rt);
    let visible: Vec<_> = online
        .values()
        .filter(|info| info.uuid.to_u128() != uuid.to_u128() && stealth::can_see(uuid, info.uuid))
        .cloned()
        .collect();
    let per_page = 18usize;
    let total_pages = visible.len().div_ceil(per_page).max(1);
    let page = page.min(total_pages - 1);

    let title = lang.get("gui.find-player-title", "&8[ Radar ] &bDò Tìm Người Chơi");
    let mut menu = fill_menu(Menu::chest(4, Text::legacy(&title)), 36, "BLACK_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    let current_find = rt
        .states
        .get(&uuid.to_u128())
        .and_then(|s| s.find_target_uuid);
    for (slot, info) in visible
        .iter()
        .skip(page * per_page)
        .take(per_page)
        .enumerate()
    {
        let is_active = current_find.is_some_and(|u| u.to_u128() == info.uuid.to_u128());
        let lore = if is_active {
            vec![
                lang.get("find-player-gui.active", "&a✔ ĐANG DÒ TÌM"),
                lang.get("find-player-gui.click-cancel", "&eClick → &cHủy dò tìm"),
            ]
        } else {
            vec![
                lang.get("find-player-gui.trail-note", "&6⚡ Dò tìm realtime"),
                lang.get("find-player-gui.click-start", "&eClick → &aBắt đầu dò tìm"),
            ]
        };
        menu = set_slot(
            menu,
            slot as u32,
            build_item("PLAYER_HEAD", &format!("&b👤 {}", info.name), &lore),
        );
        actions.insert(
            slot as u32,
            SlotAction::SelectFindPlayer {
                target_uuid: abi_uuid_string(info.uuid),
                target_name: info.name.clone(),
                page,
            },
        );
    }

    menu = set_slot(
        menu,
        27,
        build_item("BARRIER", &lang.get("find-player-gui.btn-back", "&c◄ Quay lại"), &[]),
    );
    actions.insert(27, SlotAction::OpenWaypoints);

    menu = set_slot(
        menu,
        31,
        build_item(
            "COMPASS",
            &lang.get("find-player-gui.info-btn-name", "&b&l📍 CHẾ ĐỘ DÒ TÌM NGƯỜI CHƠI"),
            &[lang.get(
                "find-player-gui.info-lore-3",
                "&7Chạm mặt trong 3.5m → Tự kết thúc hoàn toàn!",
            )],
        ),
    );

    open_session(
        rt,
        ctx,
        player,
        MenuKind::FindPlayer { page },
        36,
        menu,
        actions,
    );
}

/// Opens the 27-slot Admin Control Panel.
pub fn open_admin_main(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player) {
    if !player.has_permission(PERM_ADMIN).unwrap_or(false) {
        rt.send_legacy(
            player,
            &rt.lang().chat("no-permission", "&cKhông có quyền.", &[]),
        );
        return;
    }
    let lang = rt.lang();
    let title = lang.get("admin-gui.main-title", "&8[ Radar Navigator — Bảng Admin ]");
    let mut menu = fill_menu(Menu::chest(3, Text::legacy(&title)), 27, "BLACK_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    menu = set_slot(
        menu,
        11,
        build_item(
            "DIAMOND_ORE",
            &lang.get("admin-gui.btn-ores", "&6&lQUẢN LÝ DANH SÁCH QUẶNG"),
            &[],
        ),
    );
    actions.insert(11, SlotAction::OpenAdminOreEdit);

    menu = set_slot(
        menu,
        13,
        build_item(
            "REDSTONE_TORCH",
            &lang.get("admin-gui.btn-settings", "&e&lCÀI ĐẶT HỆ THỐNG RADAR"),
            &[],
        ),
    );
    actions.insert(13, SlotAction::OpenAdminSettings);

    menu = set_slot(
        menu,
        16,
        build_item(
            "GLOWSTONE",
            &lang.get("admin-gui.btn-recharge", "&a&lSẠC ĐẦY PIN TOÀN SERVER"),
            &[],
        ),
    );
    actions.insert(16, SlotAction::AdminRechargeAll);

    menu = set_slot(
        menu,
        23,
        build_item(
            "PAPER",
            &lang.get("admin-gui.btn-reload", "&b&lHOT-RELOAD CONFIG & LANG"),
            &[],
        ),
    );
    actions.insert(23, SlotAction::AdminReload);

    menu = set_slot(
        menu,
        26,
        build_item(
            "ARROW",
            &lang.get("admin-gui.btn-back-main", "&c◄ QUAY LẠI MENU CHÍNH"),
            &[],
        ),
    );
    actions.insert(26, SlotAction::OpenMain);

    open_session(rt, ctx, player, MenuKind::AdminMain, 27, menu, actions);
}

/// Opens the 54-slot Admin Ore Editor.
pub fn open_admin_ore_edit(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player) {
    if !player.has_permission(PERM_ADMIN).unwrap_or(false) {
        return;
    }
    let cfg = rt.config();
    let lang = rt.lang();
    let title = lang.get(
        "admin-gui.ore-edit-title",
        "&8[ Radar Admin — Quản Lý Khối Dò ]",
    );
    let mut menu = fill_menu(Menu::chest(6, Text::legacy(&title)), 54, "GRAY_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    for (slot, ore) in cfg.targets.ores.iter().take(45).enumerate() {
        let mat = if ore.gui_item.is_empty() {
            &ore.id
        } else {
            &ore.gui_item
        };
        let lore = vec![
            format!("&7ID: &f{}", ore.id),
            format!("&7Group: &f{}", ore.group),
            "&cClick → &fXóa khỏi danh sách".to_owned(),
        ];
        menu = set_slot(menu, slot as u32, build_item(mat, &lang.ore_name(&ore.id), &lore));
        actions.insert(slot as u32, SlotAction::AdminRemoveOre(ore.id.clone()));
    }

    menu = set_slot(
        menu,
        45,
        build_item(
            "ARROW",
            &lang.get("admin-gui.btn-back-admin", "&c◄ QUAY LẠI ADMIN MENU"),
            &[],
        ),
    );
    actions.insert(45, SlotAction::OpenAdminMain);

    menu = set_slot(
        menu,
        49,
        build_item(
            "EMERALD",
            &lang.get("admin-gui.btn-add-hand", "&a&l➕ THÊM KHỐI ĐANG CẦM TRÊN TAY"),
            &[],
        ),
    );
    actions.insert(49, SlotAction::AdminAddHandOre);

    open_session(rt, ctx, player, MenuKind::AdminOreEdit, 54, menu, actions);
}

/// Opens the 54-slot Admin System Settings Menu.
pub fn open_admin_settings(rt: &RadarRuntime, ctx: &Ctx<'_>, player: &Player) {
    if !player.has_permission(PERM_ADMIN).unwrap_or(false) {
        return;
    }
    let cfg = rt.config();
    let lang = rt.lang();
    let title = lang.get(
        "admin-gui.settings-title",
        "&8[ Radar Admin — Cài Đặt Hệ Thống ]",
    );
    let mut menu = fill_menu(Menu::chest(6, Text::legacy(&title)), 54, "GRAY_STAINED_GLASS_PANE");
    let mut actions = HashMap::new();

    menu = set_slot(
        menu,
        10,
        build_item(
            "COMPASS",
            &lang.format(
                "admin-settings.change-radius",
                "&a✔ Bán kính quét: &e{val}m",
                &[("val", &cfg.scanner.radius.to_string())],
            ),
            &["&eTrái +8 / Phải -8".to_owned()],
        ),
    );
    actions.insert(10, SlotAction::AdminStepRadius(8));

    menu = set_slot(
        menu,
        12,
        build_item(
            "CLOCK",
            &lang.format(
                "admin-settings.change-async-speed",
                "&a✔ Tốc độ quét async: &e{val} ticks",
                &[("val", &cfg.scanner.scan_interval_ticks.to_string())],
            ),
            &["&eTrái +5 / Phải -5".to_owned()],
        ),
    );
    actions.insert(12, SlotAction::AdminStepScanInterval(5));

    menu = set_slot(
        menu,
        19,
        build_item(
            "REDSTONE",
            &lang.format(
                "admin-settings.change-drain-rate",
                "&a✔ Tốc độ tiêu pin: &e{val}s/giây",
                &[("val", &format!("{:.1}", cfg.energy.drain.ore_scan))],
            ),
            &["&eTrái +0.5 / Phải -0.5".to_owned()],
        ),
    );
    actions.insert(19, SlotAction::AdminStepDrain(0.5));

    menu = set_slot(
        menu,
        21,
        build_item(
            "GLOWSTONE",
            &lang.format(
                "admin-settings.change-max-capacity",
                "&a✔ Dung lượng pin tối đa: &e{val}s ({min} phút)",
                &[
                    ("val", &format!("{:.0}", cfg.energy.max_seconds)),
                    ("min", &format!("{:.0}", cfg.energy.max_seconds / 60.0)),
                ],
            ),
            &["&eTrái +60 / Phải -60".to_owned()],
        ),
    );
    actions.insert(21, SlotAction::AdminStepMaxEnergy(60.0));

    menu = set_slot(
        menu,
        23,
        build_item(
            "SUGAR",
            &lang.format(
                "admin-settings.change-recharge-rate",
                "&a✔ Tốc độ sạc tự động: &e{val}s/giây",
                &[("val", &format!("{:.2}", cfg.energy.recharge.rate_per_second))],
            ),
            &["&eTrái +0.2 / Phải -0.2".to_owned()],
        ),
    );
    actions.insert(23, SlotAction::AdminRechargeRate(0.2));

    let on = lang.get("admin-settings.status-on", "BẬT");
    let off = lang.get("admin-settings.status-off", "TẮT");

    menu = set_slot(
        menu,
        25,
        build_item(
            "LEVER",
            &lang.format(
                "admin-settings.change-recharge-hold",
                "&a✔ Sạc khi cầm la bàn: &e{val}",
                &[(
                    "val",
                    if cfg.energy.recharge.recharge_while_holding {
                        &on
                    } else {
                        &off
                    },
                )],
            ),
            &[],
        ),
    );
    actions.insert(25, SlotAction::AdminToggleRechargeHold);

    menu = set_slot(
        menu,
        37,
        build_item(
            "ENCHANTED_BOOK",
            &lang.format(
                "admin-settings.change-glow",
                "&a✔ Glow Particles: &e{val}",
                &[("val", if cfg.particles.glow.enabled { &on } else { &off })],
            ),
            &[],
        ),
    );
    actions.insert(37, SlotAction::AdminToggleGlow);

    menu = set_slot(
        menu,
        39,
        build_item(
            "BEACON",
            &lang.format(
                "admin-settings.change-beacon",
                "&a✔ Beacon Beam: &e{val}",
                &[("val", if cfg.particles.beacon.enabled { &on } else { &off })],
            ),
            &[],
        ),
    );
    actions.insert(39, SlotAction::AdminToggleBeacon);

    menu = set_slot(
        menu,
        41,
        build_item(
            "GLOWSTONE_DUST",
            &lang.format(
                "admin-settings.change-dust",
                "&a✔ Dust Colors: &e{val}",
                &[("val", if cfg.particles.dust.enabled { &on } else { &off })],
            ),
            &[],
        ),
    );
    actions.insert(41, SlotAction::AdminToggleDust);

    menu = set_slot(
        menu,
        45,
        build_item(
            "ARROW",
            &lang.get("admin-gui.btn-back-admin", "&c◄ QUAY LẠI ADMIN MENU"),
            &[],
        ),
    );
    actions.insert(45, SlotAction::OpenAdminMain);

    open_session(rt, ctx, player, MenuKind::AdminSettings, 54, menu, actions);
}

/// Handles `InventoryClick` for open Radar GUIs.
pub fn handle_click(rt: &Arc<RadarRuntime>, ctx: &Ctx<'_>, e: &mut event::ClickEvent<'_>) {
    if e.flags() & menu_flag::PLUGIN == 0 {
        return;
    }
    let viewer = e.player();
    if !rt.menus.matches_menu_type(viewer, e.menu_type()) {
        return;
    }
    let Some(session) = rt.menus.get_cloned(viewer) else {
        return;
    };
    LockedSlots::top(session.data.size).guard_click(e);
    if e.slot() < 0 || (e.slot() as u32) >= session.data.size {
        return;
    }
    let slot = e.slot() as u32;
    let Some(action) = session.data.actions.get(&slot).cloned() else {
        return;
    };
    let is_right_click = e.button() == 1;
    let player = Player::new(viewer);
    let cfg = rt.config();
    let lang = rt.lang();
    rt.play_sound(&player, &cfg.sounds.gui_click);

    match action {
        SlotAction::OpenMain => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_main_menu(&rt_c, pctx, &p); Ok(()) }); },
        SlotAction::OpenOreSelect(p) => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let pl = Player::new(viewer); open_ore_select(&rt_c, pctx, &pl, p); Ok(()) }); },
        SlotAction::OpenPlayerSelect(p) => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let pl = Player::new(viewer); open_player_select(&rt_c, pctx, &pl, p); Ok(()) }); },
        SlotAction::OpenFuelShop => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_fuel_shop(&rt_c, pctx, &p); Ok(()) }); },
        SlotAction::OpenSettings => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_settings(&rt_c, pctx, &p); Ok(()) }); },
        SlotAction::OpenColorSelect => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_color_select(&rt_c, pctx, &p); Ok(()) }); },
        SlotAction::OpenWaypoints => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_waypoints(&rt_c, pctx, &p); Ok(()) }); },
        SlotAction::OpenPersonalWaypoints => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_personal_waypoints(&rt_c, pctx, &p); Ok(()) }); },
        SlotAction::OpenFindPlayer(p) => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let pl = Player::new(viewer); open_find_player(&rt_c, pctx, &pl, p); Ok(()) }); },
        SlotAction::OpenAdminMain => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_main(&rt_c, pctx, &p); Ok(()) }); },
        SlotAction::OpenAdminOreEdit => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_ore_edit(&rt_c, pctx, &p); Ok(()) }); },
        SlotAction::OpenAdminSettings => { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); },
        SlotAction::ToggleOre {
            ore_id,
            focus,
            page,
        } => {
            let want_focus = focus || is_right_click;
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                if want_focus {
                    if st.data.focused_target.as_deref() == Some(ore_id.as_str()) {
                        st.data.focused_target = None;
                        let msg = lang.chat(
                            "unlock-target",
                            "&eBỏ khóa: {name}",
                            &[("name", &lang.ore_name(&ore_id))],
                        );
                        drop(st);
                        rt.send_legacy(&player, &msg);
                    } else {
                        if !st.data.active_ore_ids.iter().any(|x| x == &ore_id) {
                            st.data.active_ore_ids.push(ore_id.clone());
                        }
                        st.data.focused_target = Some(ore_id.clone());
                        let msg = lang.chat(
                            "lock-target",
                            "&6Khóa mục tiêu: {name}",
                            &[("name", &lang.ore_name(&ore_id))],
                        );
                        drop(st);
                        rt.send_legacy(&player, &msg);
                    }
                } else if let Some(pos) = st.data.active_ore_ids.iter().position(|x| x == &ore_id) {
                    st.data.active_ore_ids.remove(pos);
                    if st.data.focused_target.as_deref() == Some(ore_id.as_str()) {
                        st.data.focused_target = None;
                    }
                    st.dirty = true;
                    drop(st);
                    rt.play_sound(&player, &cfg.sounds.tracking_off);
                } else {
                    st.data.active_ore_ids.push(ore_id);
                    st.dirty = true;
                    drop(st);
                    rt.play_sound(&player, &cfg.sounds.tracking_on);
                }
            }
            rt.save_player(viewer);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_ore_select(&rt_c, pctx, &p, page); Ok(()) }); };
        }
        SlotAction::SelectPlayer {
            target_uuid,
            target_name,
            focus,
            page,
        } => {
            let want_focus = focus || is_right_click;
            let max_targets = cfg.targets.max_player_targets;
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                if want_focus {
                    st.data.focused_target =
                        if st.data.focused_target.as_deref() == Some(target_uuid.as_str()) {
                            None
                        } else {
                            Some(target_uuid.clone())
                        };
                    st.dirty = true;
                } else if let Some(pos) = st
                    .data
                    .target_player_uuids
                    .iter()
                    .position(|u| u == &target_uuid)
                {
                    st.data.target_player_uuids.remove(pos);
                    if st.data.focused_target.as_deref() == Some(target_uuid.as_str()) {
                        st.data.focused_target = None;
                    }
                    st.dirty = true;
                    drop(st);
                    rt.send_legacy(
                        &player,
                        &lang.chat(
                            "untrack-player",
                            "&cĐã bỏ theo dõi {name}",
                            &[("name", &target_name)],
                        ),
                    );
                } else if st.data.target_player_uuids.len() >= max_targets {
                    drop(st);
                    rt.send_legacy(
                        &player,
                        &lang.chat(
                            "max-players-reached",
                            "&cĐã đạt giới hạn {max} người!",
                            &[("max", &max_targets.to_string())],
                        ),
                    );
                } else {
                    st.data.target_player_uuids.push(target_uuid);
                    st.dirty = true;
                    drop(st);
                    rt.play_sound(&player, &cfg.sounds.tracking_on);
                    rt.send_legacy(
                        &player,
                        &lang.chat(
                            "track-player-same",
                            "&aĐang theo dõi {name}",
                            &[("name", &target_name)],
                        ),
                    );
                }
            }
            rt.save_player(viewer);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_player_select(&rt_c, pctx, &p, page); Ok(()) }); };
        }
        SlotAction::SelectFindPlayer {
            target_uuid,
            target_name,
            page,
        } => {
            if let Ok(parsed) = uuid::Uuid::parse_str(&target_uuid) {
                let target_abi = Uuid::from_u128(parsed.as_u128());
                if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                    if st.find_target_uuid.is_some_and(|u| u.to_u128() == target_abi.to_u128()) {
                        st.find_target_uuid = None;
                        drop(st);
                        rt.send_legacy(
                            &player,
                            &lang.chat(
                                "cancel-find",
                                "&cĐã hủy dò tìm {name}",
                                &[("name", &target_name)],
                            ),
                        );
                    } else {
                        st.find_target_uuid = Some(target_abi);
                        drop(st);
                        rt.send_legacy(
                            &player,
                            &lang.chat(
                                "find-started",
                                "&aBắt đầu dò tìm {name}",
                                &[("name", &target_name)],
                            ),
                        );
                    }
                }
            }
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_find_player(&rt_c, pctx, &p, page); Ok(()) }); };
        }
        SlotAction::BuyFuel(idx) => {
            match rt.purchase_fuel(&player, idx) {
                PurchaseOutcome::Success {
                    package_name,
                    seconds_added,
                    balance,
                } => {
                    rt.play_sound(&player, &cfg.sounds.purchase_success);
                    rt.send_legacy(
                        &player,
                        &lang.chat(
                            "purchase-success",
                            "&aĐã mua {package}&a! +&e{seconds}s&a pin. Số dư: &e${balance}",
                            &[
                                ("package", &package_name),
                                ("seconds", &format!("{seconds_added:.0}")),
                                ("balance", &format!("{balance:.0}")),
                            ],
                        ),
                    );
                }
                PurchaseOutcome::AlreadyFull => {
                    rt.play_sound(&player, &cfg.sounds.purchase_failed);
                    rt.send_legacy(
                        &player,
                        &lang.chat("purchase-failed-full", "&ePin đã đầy rồi!", &[]),
                    );
                }
                PurchaseOutcome::InsufficientFunds { price, balance } => {
                    rt.play_sound(&player, &cfg.sounds.purchase_failed);
                    rt.send_legacy(
                        &player,
                        &lang.chat(
                            "purchase-failed-money",
                            "&cKhông đủ tiền! Cần ${price}, bạn có ${balance}",
                            &[
                                ("price", &format!("{price:.0}")),
                                ("balance", &format!("{balance:.0}")),
                            ],
                        ),
                    );
                }
                PurchaseOutcome::Disabled => {
                    rt.send_legacy(
                        &player,
                        &lang.get("shop-disabled", "&cTính năng mua pin chưa được bật."),
                    );
                }
                PurchaseOutcome::InvalidPackage | PurchaseOutcome::EconomyError(_) => {
                    rt.play_sound(&player, &cfg.sounds.purchase_failed);
                    rt.send_legacy(
                        &player,
                        &lang.chat("purchase-failed-money", "&cKhông thể mua gói pin này.", &[]),
                    );
                }
            }
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_fuel_shop(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::ToggleSound => {
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                st.data.sound_enabled = !st.data.sound_enabled;
                st.dirty = true;
            }
            rt.save_player(viewer);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::CycleHudMode => {
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                let next = DisplayMode::parse(&st.data.personal_display_mode).next();
                st.data.personal_display_mode = next.as_str().to_owned();
                st.dirty = true;
            }
            rt.save_player(viewer);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::CycleParticle => {
            let perms = rt.player_perms(&player);
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128())
                && !perms.unlocked_particles.is_empty()
            {
                let cur = st.data.trail_particle_type.to_ascii_uppercase();
                let next_idx = perms
                    .unlocked_particles
                    .iter()
                    .position(|p| p == &cur)
                    .map_or(0, |i| (i + 1) % perms.unlocked_particles.len());
                st.data.trail_particle_type = perms.unlocked_particles[next_idx].clone();
                st.dirty = true;
            }
            rt.save_player(viewer);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::TogglePrivacy => {
            let mut is_pub = false;
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                st.data.public_tracking_mode = !st.data.public_tracking_mode;
                is_pub = st.data.public_tracking_mode;
                st.dirty = true;
            }
            rt.save_player(viewer);
            let mode_str = if is_pub {
                lang.get("track-request.privacy-public", "Công khai")
            } else {
                lang.get("track-request.privacy-private", "Riêng tư")
            };
            rt.send_legacy(
                &player,
                &lang.format(
                    "track-request.privacy-toggled",
                    "&aĐã chuyển chế độ riêng tư: &e{mode}",
                    &[("mode", &mode_str)],
                ),
            );
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::CycleHoloStyle => {
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                st.data.holo_display_style = match st.data.holo_display_style.as_str() {
                    "BOTH" => "TEXT",
                    "TEXT" => "BLOCK_3D",
                    _ => "BOTH",
                }
                .to_owned();
                st.dirty = true;
            }
            rt.save_player(viewer);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::CycleOreYOffset => {
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                st.data.ore_holo_y_offset = match st.data.ore_holo_y_offset {
                    v if v < 0.8 => 1.0,
                    v if v < 1.3 => 1.5,
                    v if v < 1.8 => 2.0,
                    _ => 0.6,
                };
                st.dirty = true;
            }
            rt.save_player(viewer);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::CyclePlayerHoloMode => {
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                st.data.player_holo_mode = match st.data.player_holo_mode.as_str() {
                    "FLOATING" => "NEARBY_ONLY",
                    "NEARBY_ONLY" => "OFF",
                    _ => "FLOATING",
                }
                .to_owned();
                st.dirty = true;
            }
            rt.save_player(viewer);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::ToggleWaypointHolo => {
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                st.data.waypoint_holo_enabled = !st.data.waypoint_holo_enabled;
                st.dirty = true;
            }
            rt.save_player(viewer);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::SelectColor(color_key) => {
            let perms = rt.player_perms(&player);
            if is_color_unlocked(&perms, &color_key) {
                if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                    st.data.trail_color = color_key.clone();
                    st.dirty = true;
                }
                rt.save_player(viewer);
                rt.send_legacy(
                    &player,
                    &lang.chat("color-selected", "&aĐã chọn màu: {color}", &[("color", &color_key)]),
                );
            } else {
                rt.play_sound(&player, &cfg.sounds.purchase_failed);
                rt.send_legacy(
                    &player,
                    &lang.chat(
                        "color-locked",
                        "&cChưa mở khóa màu {color}!",
                        &[
                            ("color", &color_key),
                            ("key", &color_key.to_ascii_lowercase()),
                        ],
                    ),
                );
            }
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_color_select(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::ToggleDeathTrack => {
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                if st.custom_target.as_ref().is_some_and(|c| c.kind == "death") {
                    st.custom_target = None;
                    drop(st);
                    rt.send_legacy(
                        &player,
                        &lang.chat("death-unlocked", "&cĐã hủy định vị điểm chết.", &[]),
                    );
                } else if let Some(loc) = st.data.parsed_death_loc() {
                    st.custom_target = Some(CustomTarget {
                        label: "💀 Điểm chết".to_owned(),
                        location: loc,
                        kind: "death".to_owned(),
                    });
                    drop(st);
                    rt.send_legacy(
                        &player,
                        &lang.chat(
                            "death-locked",
                            "&aĐã bật la bàn định vị vị trí vừa chết!",
                            &[],
                        ),
                    );
                } else {
                    drop(st);
                    rt.send_legacy(
                        &player,
                        &lang.chat(
                            "death-no-location",
                            "&cChưa ghi nhận vị trí chết nào gần đây!",
                            &[],
                        ),
                    );
                }
            }
            rt.menus.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
        }
        SlotAction::TrackWaypoint(name) => {
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128())
                && let Some(raw_loc) = st.data.personal_waypoints.get(&name).cloned()
                && let Some(loc) = SavedLocation::parse(&raw_loc)
            {
                st.custom_target = Some(CustomTarget {
                    label: name.clone(),
                    location: loc,
                    kind: "waypoint".to_owned(),
                });
                drop(st);
                rt.send_legacy(
                    &player,
                    &lang.chat(
                        "waypoint-set",
                        "&aĐã bật la bàn tới mốc: &e{name}",
                        &[("name", &name)],
                    ),
                );
            }
            rt.menus.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
        }
        SlotAction::ShareLocation => {
            rt.menus.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
            share_player_location(rt, &player);
        }
        SlotAction::ClearAll => {
            if let Some(mut st) = rt.states.get_mut(&viewer.to_u128()) {
                st.clear_all_targets();
            }
            rt.save_player(viewer);
            rt.send_legacy(
                &player,
                &lang.chat("clear-all-tracking", "&cĐã tắt tất cả định vị!", &[]),
            );
            rt.menus.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
        }
        SlotAction::AdminRechargeAll => {
            if player.has_permission(PERM_ADMIN).unwrap_or(false) {
                let _ = rt.recharge_all_online();
                rt.send_legacy(
                    &player,
                    &lang.chat("admin-recharged-all", "&aĐã sạc đầy 100% pin!", &[]),
                );
            }
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_main(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminReload => {
            if player.has_permission(PERM_ADMIN).unwrap_or(false) {
                rt.reload();
                rt.send_legacy(
                    &player,
                    &lang.chat("admin-reloaded", "&aHot-Reload thành công!", &[]),
                );
            }
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_main(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminRemoveOre(ore_id) => {
            if player.has_permission(PERM_ADMIN).unwrap_or(false) {
                let _ = rt.mutate_config(|c| c.targets.ores.retain(|o| o.id != ore_id));
                rt.send_legacy(
                    &player,
                    &lang.chat(
                        "admin-remove-block",
                        "&cĐã xóa khối {block}",
                        &[("block", &ore_id)],
                    ),
                );
            }
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_ore_edit(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminAddHandOre => {
            if player.has_permission(PERM_ADMIN).unwrap_or(false) {
                if let Ok(item) = ctx.player(viewer).slot("weapon.mainhand")
                    && let Ok(key) = item.kind()
                    && let Ok(full) = key.name()
                {
                    let short = full
                        .strip_prefix("minecraft:")
                        .unwrap_or(&full)
                        .to_ascii_lowercase();
                    let exists = rt.config().targets.ores.iter().any(|o| o.id == short);
                    if exists {
                        rt.send_legacy(
                            &player,
                            &lang.chat(
                                "admin-add-block-exist",
                                "&eKhối {block} đã có!",
                                &[("block", &short)],
                            ),
                        );
                    } else {
                        let _ = rt.mutate_config(|c| {
                            c.targets.ores.push(OreTarget {
                                id: short.clone(),
                                group: "default".to_owned(),
                                gui_item: short.to_ascii_uppercase(),
                            });
                        });
                        rt.send_legacy(
                            &player,
                            &lang.chat(
                                "admin-add-block-hand",
                                "&aĐã thêm khối {block}",
                                &[("block", &short)],
                            ),
                        );
                    }
                } else {
                    rt.send_legacy(
                        &player,
                        &lang.chat(
                            "admin-hand-not-block",
                            "&cVui lòng cầm một Khối trên tay chính!",
                            &[],
                        ),
                    );
                }
            }
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_ore_edit(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminStepRadius(step) => {
            let delta = if is_right_click { -step } else { step };
            let _ = rt.mutate_config(|c| c.scanner.radius = (c.scanner.radius + delta).clamp(8, 96));
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminStepScanInterval(step) => {
            let delta = if is_right_click { -step } else { step };
            let _ = rt.mutate_config(|c| {
                let next = i64::try_from(c.scanner.scan_interval_ticks).unwrap_or(10) + delta;
                c.scanner.scan_interval_ticks = next.clamp(2, 60) as u64;
            });
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminStepMaxEnergy(step) => {
            let delta = if is_right_click { -step } else { step };
            let _ = rt.mutate_config(|c| {
                c.energy.max_seconds = (c.energy.max_seconds + delta).clamp(60.0, 3600.0);
            });
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminStepDrain(step) => {
            let delta = if is_right_click { -step } else { step };
            let _ = rt.mutate_config(|c| {
                c.energy.drain.ore_scan = (c.energy.drain.ore_scan + delta).clamp(0.1, 10.0);
            });
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminRechargeRate(step) => {
            let delta = if is_right_click { -step } else { step };
            let _ = rt.mutate_config(|c| {
                c.energy.recharge.rate_per_second =
                    (c.energy.recharge.rate_per_second + delta).clamp(0.1, 5.0);
            });
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminToggleRechargeHold => {
            let _ = rt.mutate_config(|c| {
                c.energy.recharge.recharge_while_holding = !c.energy.recharge.recharge_while_holding;
            });
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminToggleGlow => {
            let _ = rt.mutate_config(|c| c.particles.glow.enabled = !c.particles.glow.enabled);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminToggleBeacon => {
            let _ = rt.mutate_config(|c| c.particles.beacon.enabled = !c.particles.beacon.enabled);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::AdminToggleDust => {
            let _ = rt.mutate_config(|c| c.particles.dust.enabled = !c.particles.dust.enabled);
            { let rt_c = Arc::clone(rt); abi_support::menu::defer_on_player(viewer, move |pctx| { let p = Player::new(viewer); open_admin_settings(&rt_c, pctx, &p); Ok(()) }); };
        }
        SlotAction::Close => {
            rt.menus.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
        }
    }
}

/// Broadcasts the player's current coordinates to all online players.
pub fn share_player_location(rt: &RadarRuntime, player: &Player) {
    let Ok(name) = player.name() else {
        return;
    };
    let Ok(pos) = player.position() else {
        return;
    };
    let world_name = resolve_world_name(pos.world);
    let msg = format!(
        "{}&e{name} &fchia sẻ tọa độ: &b{world_name} &a{:.0}, {:.0}, {:.0} &7(/radar trackloc {world_name} {:.0} {:.0} {:.0} {name})",
        rt.lang().prefix(),
        pos.pos.x,
        pos.pos.y,
        pos.pos.z,
        pos.pos.x,
        pos.pos.y,
        pos.pos.z
    );
    let txt = Text::legacy(&msg);
    if let Ok(online) = Player::online() {
        for p in online {
            let _ = p.send(txt.clone());
        }
    }
}

/// Handles `InventoryDrag` for open Radar GUIs.
pub fn handle_drag(rt: &RadarRuntime, e: &mut event::DragEvent<'_>) {
    if e.flags() & menu_flag::PLUGIN == 0 {
        return;
    }
    let viewer = e.player();
    if let Some(session) = rt.menus.get_cloned(viewer)
        && session.menu_type == e.menu_type()
    {
        LockedSlots::top(session.data.size).guard_drag(e);
    }
}

/// Handles `InventoryClose` clearing the tracked session.
pub fn handle_close(rt: &RadarRuntime, e: &mut event::MenuEvent<'_>) {
    let _ = rt.menus.close_if_container(e.player(), e.container());
}
