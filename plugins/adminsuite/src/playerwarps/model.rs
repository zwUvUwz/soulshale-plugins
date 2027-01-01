//! Core domain models, access control, sorting, naming validation, and warp limit resolution.

use serde::{Deserialize, Serialize};
use soulshale_plugin::abi::Uuid;

/// Access mode controlling who may teleport to a warp.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessMode {
    /// Any player (unless blacklisted) may teleport.
    #[default]
    Public,
    /// Only the owner and whitelisted players (unless blacklisted) may teleport.
    Whitelisted,
    /// Only the owner (or players with `adminsuite.playerwarps.bypass-access`) may teleport.
    Private,
}

impl AccessMode {
    /// Canonical lowercase database/config string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Whitelisted => "whitelisted",
            Self::Private => "private",
        }
    }

    /// Parses a case-insensitive access mode string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "public" | "pub" => Some(Self::Public),
            "whitelisted" | "whitelist" | "wl" => Some(Self::Whitelisted),
            "private" | "priv" => Some(Self::Private),
            _ => None,
        }
    }

    /// Cycles to the next access mode (`public -> whitelisted -> private -> public`).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Public => Self::Whitelisted,
            Self::Whitelisted => Self::Private,
            Self::Private => Self::Public,
        }
    }

    /// Cycles to the previous access mode (`public -> private -> whitelisted -> public`).
    #[must_use]
    pub const fn prev(self) -> Self {
        match self {
            Self::Public => Self::Private,
            Self::Whitelisted => Self::Public,
            Self::Private => Self::Whitelisted,
        }
    }
}

/// Kind of per-warp access list entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessKind {
    /// Allowed when warp is in [`AccessMode::Whitelisted`].
    Whitelist,
    /// Always blocked from using the warp.
    Blacklist,
}

impl AccessKind {
    /// Canonical database value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Whitelist => "whitelist",
            Self::Blacklist => "blacklist",
        }
    }

    /// Parses from string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "whitelist" => Some(Self::Whitelist),
            "blacklist" => Some(Self::Blacklist),
            _ => None,
        }
    }
}

/// Persisted player warp record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Warp {
    /// Auto-increment primary key.
    pub id: i64,
    /// Display name of the warp.
    pub name: String,
    /// Owner UUID string (canonical hyphenated lowercase).
    pub owner_uuid: String,
    /// Owner's last known username.
    pub owner_name: String,
    /// Target world folder/name.
    pub world: String,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Yaw rotation.
    pub yaw: f32,
    /// Pitch rotation.
    pub pitch: f32,
    /// Newline-separated description lines.
    pub description: String,
    /// Category id (empty if unset).
    pub category: String,
    /// Material key or icon name (empty for default material).
    pub icon: String,
    /// Visibility/access mode.
    pub access_mode: AccessMode,
    /// Cost to teleport (`0.0` = free).
    pub teleport_price: f64,
    /// Currency name (e.g. `Vault`, `PlayerPoints`; empty = default currency).
    pub currency: String,
    /// Total visit counter.
    pub visits: i64,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last modification timestamp (Unix seconds).
    pub updated_at: i64,
    /// Unwithdrawn earnings stored in this warp's bank.
    pub earned: f64,
    /// `true` for official Server Warps created via `/setwarp` or imported from CMI `Warps.yml`.
    #[serde(default)]
    pub is_server_warp: bool,
}

/// Aggregated statistics for a warp (ratings, favorites, access counts).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WarpStats {
    /// Average star rating (`0.0` when unrated).
    pub rating_avg: f64,
    /// Number of ratings submitted.
    pub rating_count: u32,
    /// Number of players who favorited this warp.
    pub favorite_count: u32,
    /// Number of whitelisted players.
    pub whitelist_count: u32,
    /// Number of blacklisted players.
    pub blacklist_count: u32,
}

/// A warp bundled with its computed statistics.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WarpView {
    /// Core warp record.
    pub warp: Warp,
    /// Aggregated stats.
    pub stats: WarpStats,
}

/// Rating row for export/import and lookup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpRating {
    /// Owning warp ID.
    pub warp_id: i64,
    /// Rater UUID string.
    pub rater_uuid: String,
    /// Star value in `1..=5`.
    pub stars: u8,
}

/// Favorite row for export/import.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpFavorite {
    /// Player UUID string.
    pub player_uuid: String,
    /// Favorited warp ID.
    pub warp_id: i64,
}

/// Recent visit row for export/import.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpRecent {
    /// Player UUID string.
    pub player_uuid: String,
    /// Visited warp ID.
    pub warp_id: i64,
    /// Last visit Unix timestamp (seconds).
    pub visited_at: i64,
}

/// Access list (whitelist / blacklist) entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarpAccessEntry {
    /// Owning warp ID.
    pub warp_id: i64,
    /// Target player UUID string.
    pub target_uuid: String,
    /// Target player last known name.
    pub target_name: String,
    /// Whitelist or Blacklist.
    pub kind: AccessKind,
    /// Unix timestamp (seconds) when added.
    pub added_at: i64,
}

/// Full portable snapshot for JSON/YAML export & import (H2 migration path).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExportBundle {
    /// Schema format version (`1`).
    pub format_version: u32,
    /// Export timestamp (Unix seconds).
    pub exported_at: i64,
    /// All warps.
    pub warps: Vec<Warp>,
    /// All ratings.
    pub ratings: Vec<WarpRating>,
    /// All favorites.
    pub favorites: Vec<WarpFavorite>,
    /// All recent visits.
    pub recents: Vec<WarpRecent>,
    /// All whitelist/blacklist entries.
    pub access: Vec<WarpAccessEntry>,
}

/// Sorting criterion matching `config.yml` `sorting.*` keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    /// Lexicographical warp name.
    #[default]
    Alphabetical,
    /// Visit count.
    Visits,
    /// Average star rating.
    Rating,
    /// Total number of ratings.
    RatingCount,
    /// Number of favorites.
    Favorites,
    /// Euclidean distance from viewer.
    Distance,
    /// Creation timestamp.
    CreationDate,
}

impl SortKey {
    /// YAML key name in `config.yml`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Alphabetical => "alphabetical",
            Self::Visits => "visits",
            Self::Rating => "rating",
            Self::RatingCount => "rating_count",
            Self::Favorites => "favorites",
            Self::Distance => "distance",
            Self::CreationDate => "creation_date",
        }
    }

    /// Parses from YAML key.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "alphabetical" => Some(Self::Alphabetical),
            "visits" => Some(Self::Visits),
            "rating" => Some(Self::Rating),
            "rating_count" => Some(Self::RatingCount),
            "favorites" => Some(Self::Favorites),
            "distance" => Some(Self::Distance),
            "creation_date" => Some(Self::CreationDate),
            _ => None,
        }
    }
}

/// Sorting direction matching `config.yml` `forwards` / `backwards`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    /// Original direction (A->Z, highest visits/rating/favorites, closest, newest).
    #[default]
    Forwards,
    /// Reversed direction (Z->A, lowest visits/rating/favorites, furthest, oldest).
    Backwards,
}

/// Active sort mode (key + direction + display label).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortMode {
    /// Sort criterion.
    pub key: SortKey,
    /// Sort direction.
    pub direction: SortDirection,
    /// Display name from `config.yml`.
    pub display_name: String,
}

impl Default for SortMode {
    fn default() -> Self {
        Self {
            key: SortKey::Alphabetical,
            direction: SortDirection::Forwards,
            display_name: "A to Z".to_owned(),
        }
    }
}

/// Reason why a warp name failed validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameValidationError {
    /// Contains spaces while `allow-spaces` is false.
    ContainsSpaces,
    /// Length outside `[min, max]`.
    InvalidLength,
    /// Matches a pattern in `warp-naming.disallowed`.
    Disallowed,
    /// Contains a character not in `allowed-characters.list`.
    InvalidCharacters,
}

/// Access check outcome for a player attempting to teleport to a warp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessDecision {
    /// Teleport is permitted.
    Allowed,
    /// Player is on the warp's blacklist.
    Blacklisted,
    /// Warp is whitelisted and player is not on the whitelist.
    NotWhitelisted,
    /// Warp is private and player is not the owner.
    Private,
}

/// Evaluates warp access control for `player_uuid`.
#[must_use]
pub fn evaluate_access(
    warp: &Warp,
    player_uuid: &str,
    bypass_access: bool,
    is_whitelisted: bool,
    is_blacklisted: bool,
) -> AccessDecision {
    if bypass_access || warp.owner_uuid.eq_ignore_ascii_case(player_uuid) {
        return AccessDecision::Allowed;
    }
    if is_blacklisted {
        return AccessDecision::Blacklisted;
    }
    match warp.access_mode {
        AccessMode::Public => AccessDecision::Allowed,
        AccessMode::Whitelisted => {
            if is_whitelisted {
                AccessDecision::Allowed
            } else {
                AccessDecision::NotWhitelisted
            }
        }
        AccessMode::Private => AccessDecision::Private,
    }
}

/// Formats a Soulshale ABI [`Uuid`] into canonical lowercase hyphenated string.
#[must_use]
pub fn format_uuid(id: Uuid) -> String {
    uuid::Uuid::from_u128(id.to_u128()).hyphenated().to_string()
}

/// Parses a hyphenated or simple UUID string into a Soulshale ABI [`Uuid`].
#[must_use]
pub fn parse_uuid(raw: &str) -> Option<Uuid> {
    uuid::Uuid::parse_str(raw.trim())
        .ok()
        .map(|u| Uuid::from_u128(u.as_u128()))
}

/// Matches AxPlayerWarps wildcard patterns (`name`, `name*`, `*name`, `*name*`), case-insensitive.
#[must_use]
pub fn matches_wildcard_pattern(value: &str, pattern: &str) -> bool {
    let val = value.to_ascii_lowercase();
    let pat = pattern.trim().to_ascii_lowercase();
    if pat.is_empty() {
        return false;
    }
    if pat == "*" {
        return true;
    }
    let starts_wild = pat.starts_with('*');
    let ends_wild = pat.ends_with('*');
    let core = pat.trim_matches('*');
    if core.is_empty() {
        return true;
    }
    if starts_wild && ends_wild {
        val.contains(core)
    } else if starts_wild {
        val.ends_with(core)
    } else if ends_wild {
        val.starts_with(core)
    } else if core.contains('*') {
        wildcard_glob_match(val.as_bytes(), pat.as_bytes())
    } else {
        val == core
    }
}

fn wildcard_glob_match(text: &[u8], pattern: &[u8]) -> bool {
    let (mut ti, mut pi) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < text.len() {
        if pi < pattern.len() && pattern[pi] == text[ti] {
            ti += 1;
            pi += 1;
        } else if pi < pattern.len() && pattern[pi] == b'*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(s_idx) = star_idx {
            pi = s_idx + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == b'*' {
        pi += 1;
    }
    pi == pattern.len()
}

/// Resolves a player's maximum allowed warp count from permissions (`adminsuite.playerwarps.warps.<n>`).
///
/// Returns `None` for unlimited warps (`adminsuite.playerwarps.admin`, `adminsuite.playerwarps.warps.*`, or
/// `adminsuite.playerwarps.warps.unlimited`), or `Some(limit)` for a numeric cap.
pub fn resolve_warp_limit(has_perm: impl Fn(&str) -> bool, default_limit: u32) -> Option<u32> {
    if has_perm("adminsuite.playerwarps.admin")
        || has_perm("adminsuite.playerwarps.warps.*")
        || has_perm("adminsuite.playerwarps.warps.unlimited")
    {
        return None;
    }

    let mut highest: Option<u32> = None;
    // Probe 0..=100 sequentially plus larger common tiers up to 1000.
    for n in 0u32..=100 {
        if has_perm(&format!("adminsuite.playerwarps.warps.{n}")) {
            highest = Some(highest.map_or(n, |cur| cur.max(n)));
        }
    }
    for n in [125u32, 150, 200, 250, 300, 400, 500, 750, 1000] {
        if has_perm(&format!("adminsuite.playerwarps.warps.{n}")) {
            highest = Some(highest.map_or(n, |cur| cur.max(n)));
        }
    }
    Some(highest.unwrap_or(default_limit))
}

/// Sorts a slice of [`WarpView`] according to `mode` and optional viewer location `(world, x, y, z)`.
pub fn sort_warp_views(
    warps: &mut [WarpView],
    mode: &SortMode,
    viewer_loc: Option<(&str, f64, f64, f64)>,
) {
    warps.sort_by(|a, b| {
        let ord = match mode.key {
            SortKey::Alphabetical => a
                .warp
                .name
                .to_ascii_lowercase()
                .cmp(&b.warp.name.to_ascii_lowercase()),
            SortKey::Visits => b.warp.visits.cmp(&a.warp.visits),
            SortKey::Rating => b
                .stats
                .rating_avg
                .total_cmp(&a.stats.rating_avg)
                .then_with(|| b.stats.rating_count.cmp(&a.stats.rating_count)),
            SortKey::RatingCount => b.stats.rating_count.cmp(&a.stats.rating_count),
            SortKey::Favorites => b.stats.favorite_count.cmp(&a.stats.favorite_count),
            SortKey::Distance => {
                let da = distance_sq(&a.warp, viewer_loc);
                let db = distance_sq(&b.warp, viewer_loc);
                da.total_cmp(&db)
            }
            SortKey::CreationDate => b.warp.created_at.cmp(&a.warp.created_at),
        };
        let directed = match mode.direction {
            SortDirection::Forwards => ord,
            SortDirection::Backwards => ord.reverse(),
        };
        directed.then_with(|| a.warp.id.cmp(&b.warp.id))
    });
}

fn distance_sq(warp: &Warp, viewer: Option<(&str, f64, f64, f64)>) -> f64 {
    let Some((world, vx, vy, vz)) = viewer else {
        return f64::INFINITY;
    };
    if !warp.world.eq_ignore_ascii_case(world) {
        return f64::INFINITY;
    }
    let dx = warp.x - vx;
    let dy = warp.y - vy;
    let dz = warp.z - vz;
    dx * dx + dy * dy + dz * dz
}
