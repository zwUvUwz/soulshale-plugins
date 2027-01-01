//! Complete flag definitions synthesizing GPFlags 5.14.1, GD 3.2.1, GP3D v20, Mobs/Pets, and Nieko.

use crate::flags::{FlagCategory, FlagDef, FlagParamKind};

/// Static catalog of all built-in claim flags (Phase 1 core + Phase 3 advanced).
pub const FLAG_DEFS: &[FlagDef] = &[
    // --- Protection & Blocks ---
    def_bool("build", FlagCategory::Protection, "minecraft:bricks", "Xây / phá tổng quát", "General build/break access", "deny", false),
    def_bool("block-break", FlagCategory::Protection, "minecraft:iron_pickaxe", "Phá khối", "Allow block breaking", "deny", false),
    def_bool("block-place", FlagCategory::Protection, "minecraft:oak_planks", "Đặt khối", "Allow block placing", "deny", false),
    def_bool("interact-block", FlagCategory::Protection, "minecraft:lever", "Tương tác khối", "Allow general block interaction", "deny", false),
    def_bool("chest-access", FlagCategory::Protection, "minecraft:chest", "Mở rương / kho", "Allow container access", "deny", false),
    def_bool("open-doors", FlagCategory::Protection, "minecraft:oak_door", "Mở cửa & cổng", "Allow doors, trapdoors, gates", "deny", false),
    def_bool("use-vehicles", FlagCategory::Protection, "minecraft:oak_boat", "Dùng xe / thuyền", "Allow riding/placing vehicles", "deny", false),
    def_bool("armorstand-use", FlagCategory::Protection, "minecraft:armor_stand", "Tương tác giá giáp", "Allow armor stand interaction", "deny", false),
    def_bool("itemframe-contents", FlagCategory::Protection, "minecraft:item_frame", "Khung vật phẩm", "Allow editing item frames", "deny", false),
    def_bool("sign-edit", FlagCategory::Protection, "minecraft:oak_sign", "Sửa biển báo", "Allow editing signs", "deny", false),
    def_bool("read-lecterns", FlagCategory::Protection, "minecraft:lectern", "Đọc sách bục giảng", "Allow reading lecterns", "allow", false),
    def_bool("view-containers", FlagCategory::Protection, "minecraft:barrel", "Chỉ xem rương", "Allow read-only container view", "deny", false),
    def_bool("piston-cross-border", FlagCategory::Protection, "minecraft:piston", "Piston xuyên biên", "Allow pistons across borders", "deny", false),
    def_bool("fluid-flow", FlagCategory::Protection, "minecraft:water_bucket", "Chất lỏng tràn biên", "Allow fluids flowing into claim", "deny", false),
    def_bool("fire-spread", FlagCategory::Protection, "minecraft:flint_and_steel", "Cháy lan", "Allow fire spreading", "deny", false),
    def_bool("fire-block-damage", FlagCategory::Protection, "minecraft:blaze_powder", "Lửa cháy khối", "Allow fire destroying blocks", "deny", false),
    def_bool("explosions", FlagCategory::Protection, "minecraft:tnt", "Nổ tổng quát", "Allow explosions damaging blocks", "deny", false),
    def_bool("creeper-explosion", FlagCategory::Protection, "minecraft:creeper_head", "Creeper nổ", "Allow creeper block damage", "deny", false),
    def_bool("tnt-explosion", FlagCategory::Protection, "minecraft:tnt_minecart", "TNT nổ", "Allow TNT block damage", "deny", false),
    def_bool("wither-damage", FlagCategory::Protection, "minecraft:wither_rose", "Wither phá khối", "Allow Wither block damage", "deny", false),
    def_bool("enderman-grief", FlagCategory::Protection, "minecraft:ender_eye", "Enderman bê khối", "Allow Enderman griefing", "deny", false),
    def_bool("ravager-break", FlagCategory::Protection, "minecraft:saddle", "Ravager phá cây", "Allow Ravager breaking blocks", "deny", false),
    def_bool("block-infest", FlagCategory::Protection, "minecraft:silverfish_spawn_egg", "Bọ bạc xâm nhập", "Allow silverfish infestation", "deny", false),

    // --- PvP & Combat ---
    def_bool("pvp", FlagCategory::Combat, "minecraft:diamond_sword", "PvP trong claim", "Allow player vs player combat", "deny", false),
    def_bool("player-damage", FlagCategory::Combat, "minecraft:iron_sword", "Sát thương người chơi", "Allow players taking damage", "allow", false),
    def_bool("player-damage-by-monster", FlagCategory::Combat, "minecraft:zombie_head", "Quái đánh người chơi", "Allow monsters hurting players", "allow", false),
    def_bool("fall-damage", FlagCategory::Combat, "minecraft:feather", "Sát thương rơi", "Allow fall damage", "allow", false),
    def_bool("fire-damage", FlagCategory::Combat, "minecraft:magma_cream", "Sát thương lửa", "Allow fire/lava damage", "allow", false),
    def_bool("keep-inventory", FlagCategory::Combat, "minecraft:totem_of_undying", "Giữ đồ khi chết", "Keep inventory on death", "deny", false),
    def_bool("keep-level", FlagCategory::Combat, "minecraft:experience_bottle", "Giữ cấp XP", "Keep XP levels on death", "deny", false),
    def_bool("combat-border", FlagCategory::Combat, "minecraft:shield", "Tường biên PvP", "Block fleeing into claim in PvP", "allow", false),

    // --- Mobs & Pets (MCPets / MythicMobs / MobPickup / Villagers) ---
    def_bool("protect-pets", FlagCategory::MobsPets, "minecraft:bone", "Bảo vệ thú cưng", "Protect tamed pets & MCPets", "allow", false),
    def_bool("no-pet-damage", FlagCategory::MobsPets, "minecraft:wolf_spawn_egg", "Cấm đánh thú cưng", "Block all damage to owned pets", "allow", false),
    def_bool("pet-enter", FlagCategory::MobsPets, "minecraft:lead", "Cho pet đi vào", "Allow visitor pets entering", "allow", false),
    def_bool("pet-interact-own", FlagCategory::MobsPets, "minecraft:cooked_beef", "Chủ pet tương tác", "Owners can feed/mount own pets", "allow", false),
    def_bool("pet-mount-visitors", FlagCategory::MobsPets, "minecraft:diamond_horse_armor", "Khách cưỡi pet", "Allow visitors riding owner pets", "deny", false),
    def_bool("pet-helper-work", FlagCategory::MobsPets, "minecraft:iron_hoe", "Pet phụ việc", "Allow helper pets working here", "deny", false),
    def_bool("no-mob-spawns", FlagCategory::MobsPets, "minecraft:barrier", "Cấm mọi quái/thú spawn", "Block all mob spawning", "deny", false),
    def_bool("no-monster-spawns", FlagCategory::MobsPets, "minecraft:rotten_flesh", "Cấm quái thù địch spawn", "Block hostile mob spawning", "deny", false),
    def_bool("no-monsters", FlagCategory::MobsPets, "minecraft:golden_apple", "Cấm quái đi vào", "Prevent monsters entering", "deny", false),
    def_param("no-mob-spawns-type", FlagCategory::MobsPets, "minecraft:spawner", "Cấm loại mob cụ thể", "Blocked mob type list (csv)", FlagParamKind::List, "", false),
    def_bool("mythic-mob-spawns", FlagCategory::MobsPets, "minecraft:nether_star", "MythicMob spawn", "Allow MythicMob spawns", "deny", false),
    def_bool("mythic-boss-spawns", FlagCategory::MobsPets, "minecraft:dragon_head", "Boss Mythic spawn", "Allow Mythic Boss spawns", "deny", false),
    def_bool("mythic-mob-grief", FlagCategory::MobsPets, "minecraft:fire_charge", "MythicMob phá khối", "Allow MythicMob block grief", "deny", false),
    def_bool("mob-pickup-capture", FlagCategory::MobsPets, "minecraft:egg", "Bắt mob (MobPickup)", "Allow capturing mobs in claim", "deny", false),
    def_bool("mob-pickup-release", FlagCategory::MobsPets, "minecraft:spawn_egg", "Thả mob (MobPickup)", "Allow releasing mobs in claim", "deny", false),
    def_bool("no-villager-damage", FlagCategory::MobsPets, "minecraft:emerald", "Bảo vệ dân làng", "Protect villagers from damage", "allow", false),
    def_bool("allow-villager-trading", FlagCategory::MobsPets, "minecraft:emerald_block", "Giao dịch dân làng", "Allow trading with villagers", "allow", false),
    def_bool("raid-member-only", FlagCategory::MobsPets, "minecraft:ominous_bottle", "Raid chỉ thành viên", "Limit raids to trusted members", "allow", false),

    // --- Farming, Nature & Nieko / Apiculture ---
    def_bool("crop-trampling", FlagCategory::FarmingNieko, "minecraft:farmland", "Giẫm nát nông trại", "Allow trampling farmland", "deny", false),
    def_bool("block-growth", FlagCategory::FarmingNieko, "minecraft:wheat", "Cây trồng lớn", "Allow crops/plants growing", "allow", false),
    def_bool("structure-growth", FlagCategory::FarmingNieko, "minecraft:oak_sapling", "Cây gỗ mọc lớn", "Allow saplings growing", "allow", false),
    def_bool("leaf-decay", FlagCategory::FarmingNieko, "minecraft:oak_leaves", "Lá cây rụng tự nhiên", "Allow natural leaf decay", "allow", false),
    def_bool("block-spread", FlagCategory::FarmingNieko, "minecraft:vine", "Thực vật lan", "Allow grass/vines/sculk spread", "allow", false),
    def_bool("block-fade", FlagCategory::FarmingNieko, "minecraft:packed_ice", "Khối tan chảy/phai", "Allow snow/ice melt & coral fade", "allow", false),
    def_bool("ice-form", FlagCategory::FarmingNieko, "minecraft:ice", "Đóng băng mùa đông", "Allow ice formation (seasons)", "allow", false),
    def_bool("snow-form", FlagCategory::FarmingNieko, "minecraft:snowball", "Tuyết rơi đọng lớp", "Allow snow accumulation (seasons)", "allow", false),
    def_bool("soil-dry", FlagCategory::FarmingNieko, "minecraft:dirt", "Đất trồng bị khô", "Allow farmland drying out", "allow", false),
    def_bool("nieko-crops-harvest", FlagCategory::FarmingNieko, "minecraft:golden_carrot", "Khách hái cây Nieko", "Allow visitors harvesting Nieko crops", "deny", false),
    def_bool("nieko-crops-trample", FlagCategory::FarmingNieko, "minecraft:coarse_dirt", "Giẫm cây Nieko", "Allow trampling Nieko crops", "deny", false),
    def_bool("nieko-furniture-use", FlagCategory::FarmingNieko, "minecraft:oak_stairs", "Dùng nội thất 3D Nieko", "Allow using Nieko 3D furniture", "allow", false),
    def_bool("nieko-furniture-edit", FlagCategory::FarmingNieko, "minecraft:wrench", "Phá/sửa nội thất Nieko", "Allow editing Nieko furniture", "deny", false),
    def_bool("nieko-traps-use", FlagCategory::FarmingNieko, "minecraft:fishing_rod", "Dùng bẫy cá Nieko", "Allow checking Nieko traps", "deny", false),
    def_bool("nieko-tools-aoe", FlagCategory::FarmingNieko, "minecraft:netherite_pickaxe", "Công cụ AoE Nieko", "Allow AoE hammers/scythes inside", "deny", false),
    def_bool("apiculture-interact", FlagCategory::FarmingNieko, "minecraft:honeycomb", "Thu mật ong (Apiculture)", "Allow harvesting honey", "deny", false),
    def_bool("apiculture-break", FlagCategory::FarmingNieko, "minecraft:beehive", "Phá tổ/thùng ong", "Allow breaking hives/apiaries", "deny", false),

    // --- Movement, Messages & Experience ---
    def_bool("no-enter", FlagCategory::Movement, "minecraft:iron_door", "Cấm người lạ vào", "Deny untrusted player entry", "deny", false),
    def_param("no-enter-player", FlagCategory::Movement, "minecraft:player_head", "Cấm tên người vào", "Blocked player list (csv)", FlagParamKind::List, "", false),
    def_bool("no-exit", FlagCategory::Movement, "minecraft:obsidian", "Cấm rời khỏi claim", "Prevent exiting claim", "deny", false),
    def_bool("no-enderpearl", FlagCategory::Movement, "minecraft:ender_pearl", "Cấm Ngọc Ender", "Block ender pearl teleport", "deny", false),
    def_bool("no-chorus-fruit", FlagCategory::Movement, "minecraft:chorus_fruit", "Cấm Trái Chorus", "Block chorus fruit teleport", "deny", false),
    def_bool("no-item-drop", FlagCategory::Movement, "minecraft:dropper", "Cấm vứt đồ", "Block dropping items", "deny", false),
    def_bool("no-item-pickup", FlagCategory::Movement, "minecraft:hopper", "Cấm nhặt đồ", "Block picking up items", "deny", false),
    def_bool("no-hunger", FlagCategory::Movement, "minecraft:bread", "Không tụt đói", "Prevent hunger loss", "deny", false),
    def_bool("health-regen", FlagCategory::Movement, "minecraft:glistering_melon_slice", "Tự hồi máu", "Allow natural health regen", "allow", false),
    def_param("command-blacklist", FlagCategory::Movement, "minecraft:command_block", "Cấm lệnh (csv)", "Blocked commands list", FlagParamKind::List, "", false),
    def_param("command-whitelist", FlagCategory::Movement, "minecraft:repeating_command_block", "Chỉ cho lệnh (csv)", "Allowed commands whitelist", FlagParamKind::List, "", false),
    def_param("enter-message", FlagCategory::Movement, "minecraft:paper", "Tin nhắn vào", "Chat message on enter", FlagParamKind::Text, "", false),
    def_param("exit-message", FlagCategory::Movement, "minecraft:map", "Tin nhắn ra", "Chat message on exit", FlagParamKind::Text, "", false),
    def_param("enter-actionbar", FlagCategory::Movement, "minecraft:name_tag", "Actionbar khi vào", "Actionbar text on enter", FlagParamKind::Text, "", false),
    def_param("exit-actionbar", FlagCategory::Movement, "minecraft:oak_sign", "Actionbar khi ra", "Actionbar text on exit", FlagParamKind::Text, "", false),
    def_param("enter-title", FlagCategory::Movement, "minecraft:bell", "Tiêu đề khi vào", "Title shown on enter", FlagParamKind::Text, "", false),
    def_param("exit-title", FlagCategory::Movement, "minecraft:note_block", "Tiêu đề khi ra", "Title shown on exit", FlagParamKind::Text, "", false),
    def_bool("notify-enter", FlagCategory::Movement, "minecraft:sculk_sensor", "Báo chủ khi có người vào", "Notify owner on entry", "deny", false),
    def_bool("notify-exit", FlagCategory::Movement, "minecraft:calibrated_sculk_sensor", "Báo chủ khi rời đi", "Notify owner on exit", "deny", false),
    def_bool("alerts", FlagCategory::Movement, "minecraft:redstone_torch", "Cảnh báo xâm phạm biên", "Boundary violation alerts", "allow", false),

    // --- Phase 3 Advanced (admin/toggleable) ---
    def_bool("no-elytra", FlagCategory::Advanced, "minecraft:elytra", "Cấm bay Elytra", "Disable elytra gliding", "deny", true),
    def_bool("no-flight", FlagCategory::Advanced, "minecraft:phantom_membrane", "Cấm bay tổng quát", "Disable flight (note: host SDK limited)", "deny", true),
    def_bool("owner-fly", FlagCategory::Advanced, "minecraft:feather", "Chủ được bay", "Owner flight (Phase 3)", "deny", true),
    def_bool("keep-loaded", FlagCategory::Advanced, "minecraft:lodestone", "Giữ chunk luôn tải", "Hold claim chunks loaded", "deny", true),
    def_param("change-biome", FlagCategory::Advanced, "minecraft:grass_block", "Đổi biome vùng", "Override biome id", FlagParamKind::Biome, "", true),
    def_bool("no-expiration", FlagCategory::Advanced, "minecraft:clock", "Không bao giờ hết hạn", "Exempt claim from expiry", "deny", true),
    def_bool("allow-managers-set-flags", FlagCategory::Advanced, "minecraft:comparator", "Manager được sửa cờ", "Allow managers editing flags", "deny", true),
    def_bool("allow-managers-manage-subclaims", FlagCategory::Advanced, "minecraft:repeater", "Manager quản lý subclaim", "Allow managers editing subclaims", "deny", true),
    def_param("enter-command", FlagCategory::Advanced, "minecraft:chain_command_block", "Lệnh khi vào", "Console/player cmd on enter", FlagParamKind::Text, "", true),
    def_param("exit-command", FlagCategory::Advanced, "minecraft:command_block_minecart", "Lệnh khi ra", "Console/player cmd on exit", FlagParamKind::Text, "", true),
    def_bool("spleef-arena", FlagCategory::Advanced, "minecraft:snow_block", "Sân Spleef", "Spleef arena mode", "deny", true),
];

const fn def_bool(
    id: &'static str,
    category: FlagCategory,
    icon: &'static str,
    name_vi: &'static str,
    desc_en: &'static str,
    default_value: &'static str,
    phase3: bool,
) -> FlagDef {
    FlagDef {
        id,
        category,
        icon,
        name_vi,
        desc_en,
        param_kind: FlagParamKind::Bool,
        default_value,
        phase3,
    }
}

#[allow(clippy::too_many_arguments)]
const fn def_param(
    id: &'static str,
    category: FlagCategory,
    icon: &'static str,
    name_vi: &'static str,
    desc_en: &'static str,
    param_kind: FlagParamKind,
    default_value: &'static str,
    phase3: bool,
) -> FlagDef {
    FlagDef {
        id,
        category,
        icon,
        name_vi,
        desc_en,
        param_kind,
        default_value,
        phase3,
    }
}

/// Finds a flag definition by exact lowercase id.
pub fn find_flag(id: &str) -> Option<&'static FlagDef> {
    let lower = id.trim().to_ascii_lowercase();
    FLAG_DEFS.iter().find(|f| f.id == lower)
}

/// Returns all flags in a category (or all non-empty if `None`).
pub fn flags_in_category(cat: Option<FlagCategory>) -> Vec<&'static FlagDef> {
    match cat {
        None => FLAG_DEFS.iter().collect(),
        Some(c) => FLAG_DEFS.iter().filter(|f| f.category == c).collect(),
    }
}
