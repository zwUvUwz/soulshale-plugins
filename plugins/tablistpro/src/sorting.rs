//! TAB 6.3.0 scoreboard team sorting engine (`sorting-types`).
//!
//! Generates lexicographically ordered Minecraft scoreboard team names (and 1.21.2+ `list_order`
//! ranks) for:
//! - `GROUPS:<g1,g2,...>`
//! - `GROUP_PERMISSIONS:<g1,g2,...>`
//! - `PLACEHOLDER_A_TO_Z:<placeholder>`
//! - `PLACEHOLDER_Z_TO_A:<placeholder>`
//! - `PLACEHOLDER_HIGH_TO_LOW:<placeholder>`
//! - `PLACEHOLDER_LOW_TO_HIGH:<placeholder>`
//! - `ALPHABETICAL`

use crate::conditions::ConditionContext;

/// Prefix marking teams managed by `tablistpro` so cleanup only touches our own teams.
pub const TEAM_PREFIX: &str = "t_";

/// Maximum numeric value mapped into fixed-width sortable keys.
const NUMERIC_OFFSET: i64 = 1_000_000_000;
const NUMERIC_MAX: i64 = 1_999_999_999;

/// Parsed sorting rule from `scoreboard-teams.sorting-types`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SortRule {
    /// `GROUPS:owner,admin,mod,default`
    Groups(Vec<String>),
    /// `GROUP_PERMISSIONS:owner,admin,mod` (checks `tab.sort.<group>`)
    GroupPermissions(Vec<String>),
    /// `PLACEHOLDER_A_TO_Z:%player%`
    PlaceholderAToZ(String),
    /// `PLACEHOLDER_Z_TO_A:%player%`
    PlaceholderZToA(String),
    /// `PLACEHOLDER_HIGH_TO_LOW:%vault_eco_balance%`
    PlaceholderHighToLow(String),
    /// `PLACEHOLDER_LOW_TO_HIGH:%ping%`
    PlaceholderLowToHigh(String),
    /// `ALPHABETICAL` (by player name)
    Alphabetical,
}

impl SortRule {
    /// Parses one entry from `scoreboard-teams.sorting-types`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (kind, arg) = match trimmed.split_once(':') {
            Some((k, a)) => (k.trim(), a.trim()),
            None => (trimmed, ""),
        };
        match kind.to_ascii_uppercase().as_str() {
            "GROUPS" => {
                let list = arg
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                Some(Self::Groups(list))
            }
            "GROUP_PERMISSIONS" => {
                let list = arg
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
                Some(Self::GroupPermissions(list))
            }
            "PLACEHOLDER_A_TO_Z" => Some(Self::PlaceholderAToZ(arg.to_owned())),
            "PLACEHOLDER_Z_TO_A" => Some(Self::PlaceholderZToA(arg.to_owned())),
            "PLACEHOLDER_HIGH_TO_LOW" => Some(Self::PlaceholderHighToLow(arg.to_owned())),
            "PLACEHOLDER_LOW_TO_HIGH" => Some(Self::PlaceholderLowToHigh(arg.to_owned())),
            "ALPHABETICAL" => Some(Self::Alphabetical),
            _ => None,
        }
    }
}

/// Computes a full sortable key string (lexicographically ordered: smaller = higher in tablist)
/// from `sorting_types`, player's primary `group`, `player_name`, and `ctx`.
pub fn compute_sort_key<C: ConditionContext>(
    sorting_types: &[String],
    case_sensitive: bool,
    primary_group: &str,
    player_name: &str,
    ctx: &C,
) -> String {
    let mut key = String::with_capacity(32);

    for raw_rule in sorting_types {
        let Some(rule) = SortRule::parse(raw_rule) else {
            continue;
        };
        if !key.is_empty() {
            key.push('_');
        }
        match rule {
            SortRule::Groups(list) => {
                let group_lc = primary_group.to_ascii_lowercase();
                let idx = list
                    .iter()
                    .position(|g| g == &group_lc)
                    .unwrap_or(list.len());
                // 3-digit base-10 rank supports up to 999 groups in strict ASCII order.
                key.push_str(&format!("{:03}", idx.min(999)));
            }
            SortRule::GroupPermissions(list) => {
                let idx = list
                    .iter()
                    .position(|g| ctx.has_permission(&format!("tablistpro.sort.{g}")))
                    .unwrap_or(list.len());
                key.push_str(&format!("{:03}", idx.min(999)));
            }
            SortRule::PlaceholderAToZ(ph) => {
                let val = ctx.resolve(&ph);
                key.push_str(&sanitize_lex(&val, case_sensitive, false, 12));
            }
            SortRule::PlaceholderZToA(ph) => {
                let val = ctx.resolve(&ph);
                key.push_str(&sanitize_lex(&val, case_sensitive, true, 12));
            }
            SortRule::PlaceholderHighToLow(ph) => {
                let val = ctx.resolve(&ph);
                key.push_str(&encode_numeric(&val, true));
            }
            SortRule::PlaceholderLowToHigh(ph) => {
                let val = ctx.resolve(&ph);
                key.push_str(&encode_numeric(&val, false));
            }
            SortRule::Alphabetical => {
                key.push_str(&sanitize_lex(player_name, case_sensitive, false, 12));
            }
        }
    }

    if key.is_empty() {
        key.push_str(&sanitize_lex(player_name, case_sensitive, false, 12));
    }

    key
}

/// Produces a unique, Minecraft-safe scoreboard team name derived from a player's sort key
/// and a deterministic 4-hex disambiguator derived from their UUID/name.
///
/// Modern Minecraft 1.18+ accepts team names up to 32767 chars (and we keep them compact
/// at <= 40 ASCII chars: `t_<sort_key>_<4hex>`).
pub fn build_team_name(sort_key: &str, unique_seed: &str) -> String {
    let hash = fnv1a_16(unique_seed.as_bytes());
    let mut name = String::with_capacity(TEAM_PREFIX.len() + sort_key.len() + 5);
    name.push_str(TEAM_PREFIX);
    for ch in sort_key.chars().take(32) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            name.push(ch);
        } else {
            name.push('_');
        }
    }
    name.push('_');
    name.push_str(&format!("{hash:04x}"));
    name
}

/// Converts a sorted rank index (`0` = top of tablist, `total - 1` = bottom) into a
/// Minecraft 1.21.2+ `list_order` integer (higher values appear first).
pub fn rank_to_list_order(rank_index: usize, total: usize) -> i32 {
    let inverted = total.saturating_sub(rank_index);
    i32::try_from(inverted).unwrap_or(0)
}

fn sanitize_lex(raw: &str, case_sensitive: bool, invert: bool, max_len: usize) -> String {
    let mut out = String::with_capacity(max_len);
    for ch in raw.chars().take(max_len) {
        let mut c = if ch.is_ascii_alphanumeric() {
            ch
        } else {
            '_'
        };
        if !case_sensitive {
            c = c.to_ascii_lowercase();
        }
        if invert {
            c = invert_ascii_char(c);
        }
        out.push(c);
    }
    // Pad shorter strings so prefix-shorter names compare deterministically when inverted.
    let pad = if invert { 'z' } else { '0' };
    while out.len() < max_len.min(6) {
        out.push(pad);
    }
    out
}

fn invert_ascii_char(c: char) -> char {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklmnopqrstuvwxyz";
    if let Some(pos) = ALPHABET.iter().position(|&b| b == c as u8) {
        ALPHABET[ALPHABET.len() - 1 - pos] as char
    } else {
        '_'
    }
}

fn encode_numeric(raw: &str, high_to_low: bool) -> String {
    let cleaned = raw.trim().replace(',', "");
    let parsed = cleaned.parse::<f64>().unwrap_or(0.0);
    // Scale by 100 to preserve 2 decimal places while staying in integer range.
    let scaled = if parsed.is_finite() {
        (parsed * 100.0).round().clamp(
            -(NUMERIC_OFFSET as f64),
            (NUMERIC_MAX - NUMERIC_OFFSET) as f64,
        ) as i64
    } else {
        0
    };
    let shifted = (scaled + NUMERIC_OFFSET).clamp(0, NUMERIC_MAX);
    let ordered = if high_to_low {
        NUMERIC_MAX - shifted
    } else {
        shifted
    };
    format!("{ordered:010}")
}

fn fnv1a_16(bytes: &[u8]) -> u16 {
    let mut hash: u32 = 0x811C_9DC5;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    ((hash >> 16) ^ (hash & 0xFFFF)) as u16
}
