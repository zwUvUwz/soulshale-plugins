//! AABB Portal region engine backed by `data/addon_portals.db`.

use std::collections::BTreeMap;
use std::sync::Arc;

use dashmap::DashMap;
use parking_lot::RwLock;
use uuid::Uuid as StdUuid;

use crate::addons::error::{AddonsError, AddonsResult};
use crate::addons::storage::{PortalRow, PortalsStorage, StoredLocation};

/// Normalized axis-aligned bounding box representing a BetterRTP Portal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalRegion {
    /// Unique portal name.
    pub name: String,
    /// World where the portal region is located.
    pub region_world: String,
    /// Minimum block X (inclusive).
    pub min_x: i64,
    /// Minimum block Y (inclusive).
    pub min_y: i64,
    /// Minimum block Z (inclusive).
    pub min_z: i64,
    /// Maximum block X (inclusive).
    pub max_x: i64,
    /// Maximum block Y (inclusive).
    pub max_y: i64,
    /// Maximum block Z (inclusive).
    pub max_z: i64,
    /// Optional target RTP world (empty = RTP in the player's current world).
    pub target_world: String,
}

impl PortalRegion {
    /// Constructs a normalized AABB from two corner [`StoredLocation`]s.
    pub fn from_corners(
        name: impl Into<String>,
        loc1: &StoredLocation,
        loc2: &StoredLocation,
        target_world: Option<&str>,
    ) -> AddonsResult<Self> {
        if !loc1.world.eq_ignore_ascii_case(&loc2.world) {
            return Err(AddonsError::InvalidPortalSelection(format!(
                "loc1 world '{}' and loc2 world '{}' must match",
                loc1.world, loc2.world
            )));
        }
        let (x1, y1, z1) = loc1.block_coords();
        let (x2, y2, z2) = loc2.block_coords();
        Ok(Self {
            name: name.into(),
            region_world: loc1.world.clone(),
            min_x: x1.min(x2),
            min_y: y1.min(y2),
            min_z: z1.min(z2),
            max_x: x1.max(x2),
            max_y: y1.max(y2),
            max_z: z1.max(z2),
            target_world: target_world.unwrap_or("").trim().to_owned(),
        })
    }

    /// Parses a [`PortalRegion`] from a persisted [`PortalRow`].
    pub fn from_row(row: &PortalRow) -> AddonsResult<Self> {
        let loc1 = StoredLocation::parse(&row.location_1)?;
        let loc2 = StoredLocation::parse(&row.location_2)?;
        Self::from_corners(row.name.clone(), &loc1, &loc2, Some(&row.world))
    }

    /// Serializes this region back into a [`PortalRow`] for `addon_portals.db`.
    pub fn to_row(&self) -> PortalRow {
        let loc1 = StoredLocation::block(&self.region_world, self.min_x, self.min_y, self.min_z);
        let loc2 = StoredLocation::block(&self.region_world, self.max_x, self.max_y, self.max_z);
        PortalRow {
            name: self.name.clone(),
            location_1: loc1.encode_block(),
            location_2: loc2.encode_block(),
            world: self.target_world.clone(),
        }
    }

    /// Returns `true` if the player's world and continuous `(x, y, z)` coordinates fall inside
    /// this portal's inclusive block AABB.
    pub fn contains(&self, world: &str, x: f64, y: f64, z: f64) -> bool {
        if !self.region_world.eq_ignore_ascii_case(world) {
            return false;
        }
        let bx = x.floor() as i64;
        let by = y.floor() as i64;
        let bz = z.floor() as i64;
        bx >= self.min_x
            && bx <= self.max_x
            && by >= self.min_y
            && by <= self.max_y
            && bz >= self.min_z
            && bz <= self.max_z
    }

    /// Samples up to `max_points` wireframe corner/edge coordinates for admin particle preview.
    pub fn sample_border_points(&self, max_points: usize) -> Vec<(f64, f64, f64)> {
        let cap = max_points.max(8);
        let mut pts = Vec::new();
        let x0 = self.min_x as f64;
        let x1 = (self.max_x + 1) as f64;
        let y0 = self.min_y as f64;
        let y1 = (self.max_y + 1) as f64;
        let z0 = self.min_z as f64;
        let z1 = (self.max_z + 1) as f64;

        type Point3 = (f64, f64, f64);
        let edges: [(Point3, Point3); 12] = [
            ((x0, y0, z0), (x1, y0, z0)),
            ((x0, y1, z0), (x1, y1, z0)),
            ((x0, y0, z1), (x1, y0, z1)),
            ((x0, y1, z1), (x1, y1, z1)),
            ((x0, y0, z0), (x0, y1, z0)),
            ((x1, y0, z0), (x1, y1, z0)),
            ((x0, y0, z1), (x0, y1, z1)),
            ((x1, y0, z1), (x1, y1, z1)),
            ((x0, y0, z0), (x0, y0, z1)),
            ((x1, y0, z0), (x1, y0, z1)),
            ((x0, y1, z0), (x0, y1, z1)),
            ((x1, y1, z0), (x1, y1, z1)),
        ];
        let per_edge = (cap / 12).max(2);
        for (a, b) in edges {
            for i in 0..=per_edge {
                if pts.len() >= cap {
                    return pts;
                }
                let t = (i as f64) / (per_edge as f64);
                pts.push((
                    a.0 + (b.0 - a.0) * t,
                    a.1 + (b.1 - a.1) * t,
                    a.2 + (b.2 - a.2) * t,
                ));
            }
        }
        pts
    }

    /// Human-readable summary for `/rtpa portals list`.
    pub fn summary_location(&self) -> String {
        let dest = if self.target_world.is_empty() {
            "current world"
        } else {
            self.target_world.as_str()
        };
        format!(
            "{} [{},{},{} -> {},{},{}] => {}",
            self.region_world,
            self.min_x,
            self.min_y,
            self.min_z,
            self.max_x,
            self.max_y,
            self.max_z,
            dest
        )
    }
}

/// Per-player pending two-corner selection (`loc1` / `loc2`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortalSelection {
    /// First corner set via `/rtpa portals loc1` or portal wand left-click.
    pub loc1: Option<StoredLocation>,
    /// Second corner set via `/rtpa portals loc2` or portal wand right-click.
    pub loc2: Option<StoredLocation>,
}

impl PortalSelection {
    /// Returns `true` when both corners are present and in the same world.
    pub fn is_ready(&self) -> bool {
        matches!(
            (&self.loc1, &self.loc2),
            (Some(a), Some(b)) if a.world.eq_ignore_ascii_case(&b.world)
        )
    }
}

/// Concurrent manager for portal regions, player selections, and portal trigger debounce.
#[derive(Debug)]
pub struct PortalManager {
    storage: Arc<PortalsStorage>,
    /// Keyed by lowercase portal name for case-insensitive lookup.
    portals: RwLock<BTreeMap<String, PortalRegion>>,
    selections: DashMap<StdUuid, PortalSelection>,
    last_trigger_ms: DashMap<StdUuid, i64>,
}

impl PortalManager {
    /// Creates a new [`PortalManager`] and preloads all portals from `storage`.
    pub fn new(storage: Arc<PortalsStorage>) -> AddonsResult<Self> {
        let mgr = Self {
            storage,
            portals: RwLock::new(BTreeMap::new()),
            selections: DashMap::new(),
            last_trigger_ms: DashMap::new(),
        };
        mgr.reload()?;
        Ok(mgr)
    }

    /// Reloads all portal regions from `addon_portals.db`, skipping malformed rows safely.
    pub fn reload(&self) -> AddonsResult<usize> {
        let rows = self.storage.load_all()?;
        let mut map = BTreeMap::new();
        for row in rows {
            if let Ok(region) = PortalRegion::from_row(&row) {
                map.insert(region.name.to_ascii_lowercase(), region);
            }
        }
        let count = map.len();
        *self.portals.write() = map;
        Ok(count)
    }

    /// Sets corner 1 for `player` and returns whether both corners are now ready.
    pub fn set_loc1(&self, player: StdUuid, loc: StoredLocation) -> bool {
        let mut entry = self.selections.entry(player).or_default();
        entry.loc1 = Some(loc);
        entry.is_ready()
    }

    /// Sets corner 2 for `player` and returns whether both corners are now ready.
    pub fn set_loc2(&self, player: StdUuid, loc: StoredLocation) -> bool {
        let mut entry = self.selections.entry(player).or_default();
        entry.loc2 = Some(loc);
        entry.is_ready()
    }

    /// Returns a clone of the player's current selection, if any.
    pub fn selection(&self, player: StdUuid) -> Option<PortalSelection> {
        self.selections.get(&player).map(|s| s.clone())
    }

    /// Creates and persists a portal using `player`'s current `loc1`/`loc2` selection.
    pub fn create_from_selection(
        &self,
        player: StdUuid,
        name: &str,
        target_world: Option<&str>,
    ) -> AddonsResult<PortalRegion> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AddonsError::InvalidPortalSelection(
                "portal name cannot be empty".to_owned(),
            ));
        }
        let sel = self.selection(player).ok_or_else(|| {
            AddonsError::InvalidPortalSelection("no selection set (use loc1 and loc2)".to_owned())
        })?;
        let (Some(loc1), Some(loc2)) = (sel.loc1, sel.loc2) else {
            return Err(AddonsError::InvalidPortalSelection(
                "both loc1 and loc2 must be set".to_owned(),
            ));
        };
        let region = self.create_portal(trimmed, &loc1, &loc2, target_world)?;
        self.selections.remove(&player);
        Ok(region)
    }

    /// Creates and persists a portal directly from two corner locations.
    pub fn create_portal(
        &self,
        name: &str,
        loc1: &StoredLocation,
        loc2: &StoredLocation,
        target_world: Option<&str>,
    ) -> AddonsResult<PortalRegion> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AddonsError::InvalidPortalSelection(
                "portal name cannot be empty".to_owned(),
            ));
        }
        let key = trimmed.to_ascii_lowercase();
        if self.portals.read().contains_key(&key) {
            return Err(AddonsError::PortalAlreadyExists(trimmed.to_owned()));
        }
        let region = PortalRegion::from_corners(trimmed, loc1, loc2, target_world)?;
        self.storage.insert(&region.to_row())?;
        self.portals.write().insert(key, region.clone());
        Ok(region)
    }

    /// Removes a portal by name from both SQLite and the in-memory cache.
    pub fn remove_portal(&self, name: &str) -> AddonsResult<PortalRegion> {
        let key = name.trim().to_ascii_lowercase();
        let removed_cache = self.portals.write().remove(&key);
        let removed_db = self.storage.remove(name.trim())?;
        match (removed_cache, removed_db) {
            (Some(region), _) => Ok(region),
            (None, true) => Ok(PortalRegion {
                name: name.trim().to_owned(),
                region_world: String::new(),
                min_x: 0,
                min_y: 0,
                min_z: 0,
                max_x: 0,
                max_y: 0,
                max_z: 0,
                target_world: String::new(),
            }),
            (None, false) => Err(AddonsError::PortalNotFound(name.trim().to_owned())),
        }
    }

    /// Returns all active portals sorted alphabetically by name.
    pub fn list(&self) -> Vec<PortalRegion> {
        self.portals.read().values().cloned().collect()
    }

    /// Returns the number of loaded portals.
    pub fn len(&self) -> usize {
        self.portals.read().len()
    }

    /// Returns `true` if there are no configured portals.
    pub fn is_empty(&self) -> bool {
        self.portals.read().is_empty()
    }

    /// Finds the first portal containing `(world, x, y, z)`.
    pub fn find_at(&self, world: &str, x: f64, y: f64, z: f64) -> Option<PortalRegion> {
        let guard = self.portals.read();
        guard
            .values()
            .find(|p| p.contains(world, x, y, z))
            .cloned()
    }

    /// Checks and updates the per-player portal trigger debounce timer.
    /// Returns `true` if the player may trigger a portal at `now_ms`.
    pub fn try_acquire_trigger(&self, player: StdUuid, cooldown_ms: i64, now_ms: i64) -> bool {
        let mut allowed = true;
        self.last_trigger_ms
            .entry(player)
            .and_modify(|last| {
                if now_ms.saturating_sub(*last) < cooldown_ms {
                    allowed = false;
                } else {
                    *last = now_ms;
                }
            })
            .or_insert(now_ms);
        allowed
    }

    /// Clears transient per-player selection and debounce state when a player disconnects.
    pub fn remove_player_state(&self, player: StdUuid) {
        self.selections.remove(&player);
        self.last_trigger_ms.remove(&player);
    }
}
