//! Tool durability and `repairFriendly` guard calculations.

/// Parsed durability state of a Minecraft tool item stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolDurability {
    pub damage: i32,
    pub max_damage: i32,
    pub unbreakable: bool,
}

impl ToolDurability {
    /// Returns the remaining uses before the tool breaks (0 if already depleted or unbreakable N/A).
    pub fn remaining(self) -> i32 {
        (self.max_damage - self.damage).max(0)
    }

    /// Returns the maximum number of extra blocks this tool is allowed to veinmine.
    pub fn max_blocks_allowed(
        self,
        requested: usize,
        decrease_durability: bool,
        repair_friendly: bool,
    ) -> usize {
        if !decrease_durability || self.unbreakable || self.max_damage <= 0 {
            return requested;
        }
        let reserve = i32::from(repair_friendly);
        let usable = (self.remaining() - reserve).max(0) as usize;
        requested.min(usable)
    }
}

/// Computes durability damage for `mined` blocks factoring in vanilla Unbreaking.
pub fn compute_unbreaking_damage(mined: u64, unbreaking_level: i32, rng: &mut impl FnMut() -> f64) -> i32 {
    if mined == 0 {
        return 0;
    }
    if unbreaking_level <= 0 {
        return mined.min(i32::MAX as u64) as i32;
    }
    let chance = 1.0 / (f64::from(unbreaking_level) + 1.0);
    let mut dmg = 0i32;
    for _ in 0..mined.min(10_000) {
        if rng() < chance {
            dmg = dmg.saturating_add(1);
        }
    }
    dmg
}

/// Parses an integer SNBT component string such as `"12"`, `"12i"`, or `"12s"`.
pub fn parse_int_component(snbt: &str) -> Option<i32> {
    let s = snbt.trim();
    if s.is_empty() {
        return None;
    }
    let stripped = s.trim_end_matches(['i', 'I', 's', 'S', 'b', 'B', 'l', 'L']);
    stripped.parse::<i32>().ok()
}

/// Extracts the vanilla Unbreaking enchantment level from a `minecraft:enchantments` SNBT component.
pub fn parse_unbreaking_level(snbt: &str) -> i32 {
    let lower = snbt.to_ascii_lowercase();
    for pat in ["\"minecraft:unbreaking\":", "'minecraft:unbreaking':", "minecraft:unbreaking:", "\"unbreaking\":", "'unbreaking':", "unbreaking:"] {
        if let Some(pos) = lower.find(pat) {
            let after = &lower[pos + pat.len()..];
            let digits: String = after
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(lvl) = digits.parse::<i32>() {
                return lvl.clamp(0, 100);
            }
        }
    }
    0
}
