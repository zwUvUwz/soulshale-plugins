//! Skill definitions, canonical names, aliases, categories, and mcMMO metadata.

use std::fmt;

/// All 18 primary mcMMO skills (plus `Spears` alias support for 2.3+ GUIs/configs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SkillType {
    /// Mining ores and stone; Super Breaker & Blast Mining.
    Mining,
    /// Chopping logs and wood; Tree Feller.
    Woodcutting,
    /// Harvesting crops, flowers, and plants; Green Terra.
    Herbalism,
    /// Digging dirt, sand, gravel, and clay; Giga Drill Breaker.
    Excavation,
    /// Catching fish and fishing treasures.
    Fishing,
    /// Bare-handed combat; Berserk.
    Unarmed,
    /// Bow combat.
    Archery,
    /// Sword combat; Serrated Strikes.
    Swords,
    /// Axe combat; Skull Splitter.
    Axes,
    /// Fall damage mitigation, dodge, and roll.
    Acrobatics,
    /// Repairing tools and armor on iron blocks.
    Repair,
    /// Salvaging tools and armor on gold blocks (child skill of Repair/Fishing).
    Salvage,
    /// Smelting ores and bonus drops (child skill of Mining/Repair).
    Smelting,
    /// Brewing potions with Catalysis and Concoctions.
    Alchemy,
    /// Taming and fighting with wolves/pets.
    Taming,
    /// Crossbow combat.
    Crossbows,
    /// Trident combat.
    Tridents,
    /// Mace combat.
    Maces,
}

impl SkillType {
    /// Complete ordered list of all 18 primary skills.
    pub const ALL: [SkillType; 18] = [
        SkillType::Mining,
        SkillType::Woodcutting,
        SkillType::Herbalism,
        SkillType::Excavation,
        SkillType::Fishing,
        SkillType::Unarmed,
        SkillType::Archery,
        SkillType::Swords,
        SkillType::Axes,
        SkillType::Acrobatics,
        SkillType::Repair,
        SkillType::Salvage,
        SkillType::Smelting,
        SkillType::Alchemy,
        SkillType::Taming,
        SkillType::Crossbows,
        SkillType::Tridents,
        SkillType::Maces,
    ];

    /// Total number of skills in [`SkillType::ALL`].
    pub const COUNT: usize = 18;

    /// Skills included in mcMMO power level (non-child primary skills).
    /// Salvage and Smelting are child skills in mcMMO 2.x; here we include all 16 non-child skills.
    #[must_use]
    pub const fn counts_toward_power_level(self) -> bool {
        !matches!(self, SkillType::Salvage | SkillType::Smelting)
    }

    /// Canonical display name matching mcMMO (`"Mining"`, `"Woodcutting"`, ...).
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            SkillType::Mining => "Mining",
            SkillType::Woodcutting => "Woodcutting",
            SkillType::Herbalism => "Herbalism",
            SkillType::Excavation => "Excavation",
            SkillType::Fishing => "Fishing",
            SkillType::Unarmed => "Unarmed",
            SkillType::Archery => "Archery",
            SkillType::Swords => "Swords",
            SkillType::Axes => "Axes",
            SkillType::Acrobatics => "Acrobatics",
            SkillType::Repair => "Repair",
            SkillType::Salvage => "Salvage",
            SkillType::Smelting => "Smelting",
            SkillType::Alchemy => "Alchemy",
            SkillType::Taming => "Taming",
            SkillType::Crossbows => "Crossbows",
            SkillType::Tridents => "Tridents",
            SkillType::Maces => "Maces",
        }
    }

    /// Lowercase key used in permissions, placeholders, and commands.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            SkillType::Mining => "mining",
            SkillType::Woodcutting => "woodcutting",
            SkillType::Herbalism => "herbalism",
            SkillType::Excavation => "excavation",
            SkillType::Fishing => "fishing",
            SkillType::Unarmed => "unarmed",
            SkillType::Archery => "archery",
            SkillType::Swords => "swords",
            SkillType::Axes => "axes",
            SkillType::Acrobatics => "acrobatics",
            SkillType::Repair => "repair",
            SkillType::Salvage => "salvage",
            SkillType::Smelting => "smelting",
            SkillType::Alchemy => "alchemy",
            SkillType::Taming => "taming",
            SkillType::Crossbows => "crossbows",
            SkillType::Tridents => "tridents",
            SkillType::Maces => "maces",
        }
    }

    /// Dense index into fixed-size `[i32; 18]` / `[i64; 18]` arrays.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Super ability name for this skill, if it has an active ability.
    #[must_use]
    pub const fn ability_name(self) -> Option<&'static str> {
        match self {
            SkillType::Mining => Some("Super Breaker"),
            SkillType::Woodcutting => Some("Tree Feller"),
            SkillType::Herbalism => Some("Green Terra"),
            SkillType::Excavation => Some("Giga Drill Breaker"),
            SkillType::Unarmed => Some("Berserk"),
            SkillType::Swords => Some("Serrated Strikes"),
            SkillType::Axes => Some("Skull Splitter"),
            _ => None,
        }
    }

    /// Config key for ability cooldown in `config.yml -> Abilities.Cooldowns`.
    #[must_use]
    pub const fn ability_config_key(self) -> Option<&'static str> {
        match self {
            SkillType::Mining => Some("Super_Breaker"),
            SkillType::Woodcutting => Some("Tree_Feller"),
            SkillType::Herbalism => Some("Green_Terra"),
            SkillType::Excavation => Some("Giga_Drill_Breaker"),
            SkillType::Unarmed => Some("Berserk"),
            SkillType::Swords => Some("Serrated_Strikes"),
            SkillType::Axes => Some("Skull_Splitter"),
            _ => None,
        }
    }

    /// Whether this skill supports bonus double drops.
    #[must_use]
    pub const fn has_bonus_drops(self) -> bool {
        matches!(
            self,
            SkillType::Mining
                | SkillType::Woodcutting
                | SkillType::Herbalism
                | SkillType::Excavation
                | SkillType::Smelting
        )
    }

    /// Parses a skill name case-insensitively. Includes common aliases (`spears` -> `Tridents`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mining" | "mine" => Some(SkillType::Mining),
            "woodcutting" | "wc" | "wood" => Some(SkillType::Woodcutting),
            "herbalism" | "herb" | "herbs" => Some(SkillType::Herbalism),
            "excavation" | "excav" | "digging" => Some(SkillType::Excavation),
            "fishing" | "fish" => Some(SkillType::Fishing),
            "unarmed" | "fist" | "fists" => Some(SkillType::Unarmed),
            "archery" | "bow" => Some(SkillType::Archery),
            "swords" | "sword" => Some(SkillType::Swords),
            "axes" | "axe" => Some(SkillType::Axes),
            "acrobatics" | "acro" => Some(SkillType::Acrobatics),
            "repair" => Some(SkillType::Repair),
            "salvage" => Some(SkillType::Salvage),
            "smelting" | "smelt" => Some(SkillType::Smelting),
            "alchemy" | "alch" | "brewing" => Some(SkillType::Alchemy),
            "taming" | "tame" => Some(SkillType::Taming),
            "crossbows" | "crossbow" => Some(SkillType::Crossbows),
            "tridents" | "trident" | "spears" | "spear" => Some(SkillType::Tridents),
            "maces" | "mace" => Some(SkillType::Maces),
            _ => None,
        }
    }

    /// Categorized group label matching mcMMO stats output.
    #[must_use]
    pub const fn category(self) -> &'static str {
        match self {
            SkillType::Mining
            | SkillType::Woodcutting
            | SkillType::Herbalism
            | SkillType::Excavation
            | SkillType::Fishing => "Gathering",
            SkillType::Unarmed
            | SkillType::Archery
            | SkillType::Swords
            | SkillType::Axes
            | SkillType::Taming
            | SkillType::Crossbows
            | SkillType::Tridents
            | SkillType::Maces => "Combat",
            SkillType::Acrobatics
            | SkillType::Repair
            | SkillType::Salvage
            | SkillType::Smelting
            | SkillType::Alchemy => "Misc",
        }
    }
}

impl fmt::Display for SkillType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}
