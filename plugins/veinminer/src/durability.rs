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

/// Parses an integer SNBT component string such as `"12"`, `"12i"`, or `"12s"`.
pub fn parse_int_component(snbt: &str) -> Option<i32> {
    let s = snbt.trim();
    if s.is_empty() {
        return None;
    }
    let stripped = s.trim_end_matches(['i', 'I', 's', 'S', 'b', 'B', 'l', 'L']);
    stripped.parse::<i32>().ok()
}
