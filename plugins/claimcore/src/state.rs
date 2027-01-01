//! Central thread-safe runtime state shared across `claimcore` handlers, GUIs, and services.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

use abi_support::i18n::I18n;
use chrono::Utc;
use dashmap::{DashMap, DashSet};
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::abi::Uuid;

use crate::config::ClaimCoreConfig;
use crate::error::{ClaimError, ClaimResult};
use crate::flags::FlagScope;
use crate::flags::runtime::KeepLoadedTracker;
use crate::geometry::ClaimBounds;
use crate::geometry::polygon::Point2D;
use crate::model::index::ClaimWorldIndex;
use crate::model::{Claim, ClaimId, ClaimType, PendingDropCluster, PlayerClaimAccount, TrustLevel};
use crate::protection::alerts::BoundaryViolationAlerts;
use crate::protection::combat_border::CombatBorderTracker;
use crate::storage::ClaimStorage;
use crate::visuals::BorderTracker;
use crate::visuals::fake_block::FakeBlockVisualizer;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Active golden-shovel tool mode per player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolMode {
    #[default]
    Basic,
    Subdivide2D,
    Subdivide3D,
    Admin,
    Admin3D,
    Shaped,
    Merge,
    ScrollResize,
}

impl ToolMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::Subdivide2D => "subdivide",
            Self::Subdivide3D => "3dsubdivide",
            Self::Admin => "admin",
            Self::Admin3D => "admin3d",
            Self::Shaped => "shaped",
            Self::Merge => "merge",
            Self::ScrollResize => "scrollresize",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "basic" | "normal" => Some(Self::Basic),
            "subdivide" | "subdivide2d" | "sub" => Some(Self::Subdivide2D),
            "3dsubdivide" | "subdivide3d" | "sub3d" | "3d" => Some(Self::Subdivide3D),
            "admin" => Some(Self::Admin),
            "admin3d" => Some(Self::Admin3D),
            "shaped" | "poly" | "polygon" => Some(Self::Shaped),
            "merge" => Some(Self::Merge),
            "scroll" | "scrollresize" => Some(Self::ScrollResize),
            _ => None,
        }
    }
}

/// Multi-step shovel selection state for a player.
#[derive(Clone, Debug)]
pub struct ShovelSelection {
    pub world: String,
    pub corner1: (i32, i32, i32),
    pub polygon_pts: Vec<Point2D>,
    pub merge_first_id: Option<ClaimId>,
}

/// Pending chat-input prompt intercepted in `PlayerChat`.
#[derive(Clone, Debug)]
pub enum ChatPrompt {
    FlagSearch {
        scope: FlagScope,
    },
    FlagParam {
        scope: FlagScope,
        flag_id: String,
    },
    ShopQuantity {
        buying: bool,
    },
    AutoClaimSize,
    ClaimRename {
        claim_id: ClaimId,
    },
    TrustAddName {
        claim_id: ClaimId,
        level: TrustLevel,
        is_deny: bool,
    },
    AutoTrustAddName {
        level: TrustLevel,
    },
    AdminConfigValue {
        key: String,
    },
    MigratePath {
        source: String,
    },
}

/// Pending 2-step confirmation action (e.g. `/transferclaim` or GUI destructive ops).
#[derive(Clone, Debug)]
pub struct PendingConfirm {
    pub kind: ConfirmKind,
    pub expires_at_ms: i64,
}

#[derive(Clone, Debug)]
pub enum ConfirmKind {
    TransferClaim {
        claim_id: ClaimId,
        to_uuid: String,
        to_name: String,
    },
    AbandonClaim {
        claim_id: ClaimId,
    },
    DeleteAllClaims {
        target_uuid: String,
        target_name: String,
    },
    ResetConfig,
    MigrateImport {
        source: String,
        path: String,
    },
}

/// Central shared state for `ClaimCorePlugin`.
#[derive(Debug)]
pub struct ClaimCoreState {
    pub data_dir: PathBuf,
    pub config: RwLock<ClaimCoreConfig>,
    pub i18n: Arc<I18n>,
    pub storage: Arc<ClaimStorage>,
    index: RwLock<Arc<ClaimWorldIndex>>,
    index_version: AtomicU64,
    pub world_names: DashMap<(u32, u32), String>,
    pub player_accounts: DashMap<u128, PlayerClaimAccount>,
    pub last_move_pos: DashMap<u128, (f64, f64, f64, i64)>,
    pub ignoring_claims: DashSet<u128>,
    pub tool_modes: DashMap<u128, ToolMode>,
    pub selections: DashMap<u128, ShovelSelection>,
    pub chat_prompts: DashMap<u128, (ChatPrompt, i64)>,
    pub pending_confirms: DashMap<u128, PendingConfirm>,
    pub tool_cooldowns: DashMap<(u128, &'static str), i64>,
    pub tp_cooldowns: DashMap<u128, i64>,
    pub border_tracker: BorderTracker,
    pub combat_border: CombatBorderTracker,
    pub alerts: BoundaryViolationAlerts,
    pub fake_blocks: FakeBlockVisualizer,
    pub keep_loaded: KeepLoadedTracker,
    pub pending_drops: Mutex<Vec<PendingDropCluster>>,
    pub bluemap_dirty: AtomicBool,
    pub bluemap_dirty_claims: DashMap<ClaimId, Option<(String, String)>>,
    pub bluemap_removed_claims: DashMap<ClaimId, (String, String)>,
    pub last_bluemap_sync_ms: AtomicI64,
}

impl ClaimCoreState {
    /// Initializes storage, config, i18n, and spatial index snapshot from `data_dir`.
    pub fn init(data_dir: PathBuf) -> ClaimResult<Self> {
        let cfg = ClaimCoreConfig::load_or_create(&data_dir)?;
        let default_lang = if cfg.general.language.eq_ignore_ascii_case("en") {
            "en"
        } else {
            "vi"
        };
        let i18n = Arc::new(I18n::load(
            &data_dir,
            default_lang,
            &[("en", EN_YML), ("vi", VI_YML)],
        ));
        let db_path = data_dir.join(&cfg.general.db_filename);
        let storage = Arc::new(ClaimStorage::open(db_path)?);
        let initial_index = build_index_from_storage(&storage, &cfg, 1)?;

        Ok(Self {
            data_dir,
            config: RwLock::new(cfg),
            i18n,
            storage,
            index: RwLock::new(Arc::new(initial_index)),
            index_version: AtomicU64::new(1),
            world_names: DashMap::new(),
            player_accounts: DashMap::new(),
            last_move_pos: DashMap::new(),
            ignoring_claims: DashSet::new(),
            tool_modes: DashMap::new(),
            selections: DashMap::new(),
            chat_prompts: DashMap::new(),
            pending_confirms: DashMap::new(),
            tool_cooldowns: DashMap::new(),
            tp_cooldowns: DashMap::new(),
            border_tracker: BorderTracker::new(),
            combat_border: CombatBorderTracker::new(),
            alerts: BoundaryViolationAlerts::new(),
            fake_blocks: FakeBlockVisualizer::new(),
            keep_loaded: KeepLoadedTracker::new(),
            pending_drops: Mutex::new(Vec::new()),
            bluemap_dirty: AtomicBool::new(true),
            bluemap_dirty_claims: DashMap::new(),
            bluemap_removed_claims: DashMap::new(),
            last_bluemap_sync_ms: AtomicI64::new(0),
        })
    }

    /// Creates an isolated in-memory state for unit tests.
    #[cfg(test)]
    pub fn init_in_memory() -> ClaimResult<Self> {
        let dir = std::env::temp_dir().join(format!(
            "claimcore_unit_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = ClaimCoreConfig::default();
        let i18n = Arc::new(I18n::load(&dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));
        let storage = Arc::new(ClaimStorage::open_in_memory()?);
        let initial_index = build_index_from_storage(&storage, &cfg, 1)?;
        Ok(Self {
            data_dir: dir,
            config: RwLock::new(cfg),
            i18n,
            storage,
            index: RwLock::new(Arc::new(initial_index)),
            index_version: AtomicU64::new(1),
            world_names: DashMap::new(),
            player_accounts: DashMap::new(),
            last_move_pos: DashMap::new(),
            ignoring_claims: DashSet::new(),
            tool_modes: DashMap::new(),
            selections: DashMap::new(),
            chat_prompts: DashMap::new(),
            pending_confirms: DashMap::new(),
            tool_cooldowns: DashMap::new(),
            tp_cooldowns: DashMap::new(),
            border_tracker: BorderTracker::new(),
            combat_border: CombatBorderTracker::new(),
            alerts: BoundaryViolationAlerts::new(),
            fake_blocks: FakeBlockVisualizer::new(),
            keep_loaded: KeepLoadedTracker::new(),
            pending_drops: Mutex::new(Vec::new()),
            bluemap_dirty: AtomicBool::new(false),
            bluemap_dirty_claims: DashMap::new(),
            bluemap_removed_claims: DashMap::new(),
            last_bluemap_sync_ms: AtomicI64::new(0),
        })
    }

    /// Returns a lock-free cloned `Arc` snapshot of the current spatial claim index.
    #[inline]
    pub fn index(&self) -> Arc<ClaimWorldIndex> {
        Arc::clone(&self.index.read())
    }

    /// Rebuilds the immutable spatial index from SQLite and schedules a full BlueMap sync.
    pub fn rebuild_index(&self) -> ClaimResult<()> {
        self.rebuild_index_inner(true)
    }

    fn rebuild_index_inner(&self, mark_full_bluemap: bool) -> ClaimResult<()> {
        let ver = self.index_version.fetch_add(1, Ordering::Relaxed) + 1;
        let cfg = self.config.read().clone();
        let next = build_index_from_storage(&self.storage, &cfg, ver)?;
        *self.index.write() = Arc::new(next);
        if mark_full_bluemap {
            self.bluemap_dirty.store(true, Ordering::Release);
            self.bluemap_dirty_claims.clear();
            self.bluemap_removed_claims.clear();
        }
        Ok(())
    }

    fn queue_bluemap_upsert(&self, claim_id: ClaimId, prev: Option<(String, String)>) {
        self.bluemap_removed_claims.remove(&claim_id);
        self.bluemap_dirty_claims
            .entry(claim_id)
            .and_modify(|existing| {
                if existing.is_none() {
                    *existing = prev.clone();
                }
            })
            .or_insert(prev);
    }

    fn queue_bluemap_remove(&self, claim_id: ClaimId, world: String, set_id: String) {
        self.bluemap_dirty_claims.remove(&claim_id);
        self.bluemap_removed_claims.insert(claim_id, (world, set_id));
    }

    /// Hot-reloads `config.toml`, language files, and rebuilds the spatial index.
    pub fn reload(&self) -> ClaimResult<(usize, usize)> {
        let cfg = ClaimCoreConfig::load_or_create(&self.data_dir)?;
        let worlds_n = cfg.worlds.len();
        *self.config.write() = cfg;
        self.i18n.reload();
        self.rebuild_index()?;
        let claims_n = self.index().claims.len();
        Ok((claims_n, worlds_n))
    }

    /// Formats a UUID matching canonical hyphenated lowercase form.
    pub fn uuid_str(u: Uuid) -> String {
        uuid::Uuid::from_u128(u.to_u128()).hyphenated().to_string()
    }

    /// Returns or creates a cached player account, hydrating from SQLite if needed.
    pub fn ensure_account(&self, player: Uuid, fallback_name: &str) -> PlayerClaimAccount {
        let key = player.to_u128();
        if let Some(acc) = self.player_accounts.get(&key) {
            return acc.clone();
        }
        let u_str = Self::uuid_str(player);
        let cfg = self.config.read().clone();
        let now = Utc::now().timestamp_millis();
        let acc = self
            .storage
            .load_player(&u_str)
            .ok()
            .flatten()
            .unwrap_or_else(|| {
                PlayerClaimAccount::new(
                    u_str,
                    fallback_name.to_owned(),
                    cfg.claims.initial_blocks,
                    now,
                    &cfg.general.language,
                )
            });
        let _ = self.storage.save_player(&acc);
        self.player_accounts.insert(key, acc.clone());
        acc
    }

    /// Saves a player account to both cache and SQLite.
    pub fn update_account(&self, player: Uuid, acc: PlayerClaimAccount) -> ClaimResult<()> {
        self.storage.save_player(&acc)?;
        self.player_accounts.insert(player.to_u128(), acc);
        Ok(())
    }

    /// Computes total claim blocks currently used by `owner_uuid`'s root claims.
    pub fn used_blocks(&self, owner_uuid: &str) -> i64 {
        let cfg = self.config.read();
        let idx = self.index();
        idx.claims_by_owner(owner_uuid)
            .into_iter()
            .filter(|c| c.parent_id.is_none() && c.claim_type != ClaimType::Admin)
            .map(|c| {
                let wr = cfg.world_rule(&c.world);
                c.bounds.block_cost(cfg.general.block_system, wr.min_y, wr.max_y)
            })
            .fold(0i64, |acc, v| acc.saturating_add(v))
    }

    /// Computes remaining claim blocks available for `player`.
    pub fn remaining_blocks(&self, player: Uuid, name: &str) -> i64 {
        let acc = self.ensure_account(player, name);
        let used = self.used_blocks(&acc.uuid);
        acc.total_blocks().saturating_sub(used)
    }

    /// Creates and validates a new claim (root or subdivision), applying Auto-Trust defaults and
    /// logging the creation in `claim_logs`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_claim(
        &self,
        owner: Option<(Uuid, &str)>,
        world: &str,
        parent_id: Option<ClaimId>,
        claim_type: ClaimType,
        bounds: ClaimBounds,
        name: Option<String>,
        ignore_limits: bool,
    ) -> ClaimResult<Claim> {
        let cfg = self.config.read().clone();
        let wr = cfg.world_rule(world);
        if !wr.enabled && !ignore_limits {
            return Err(ClaimError::Denied(format!("claiming disabled in {world}")));
        }

        // Validate min dimensions
        let bb = bounds.bounding_box();
        let min_side = bb.min_side();
        let area = bounds.area_2d();
        if !ignore_limits && claim_type != ClaimType::Admin {
            if min_side < i64::from(cfg.claims.min_width) || area < cfg.claims.min_area {
                return Err(ClaimError::TooSmall {
                    min_w: cfg.claims.min_width,
                    min_a: cfg.claims.min_area,
                });
            }
            if area > cfg.claims.max_area {
                return Err(ClaimError::TooLarge(cfg.claims.max_area));
            }
        }

        let idx = self.index();
        if let Some(pid) = parent_id {
            let parent = idx.claims.get(&pid).ok_or(ClaimError::NotFound(pid))?;
            if !parent.bounds.contains_bounds(&bounds) {
                return Err(ClaimError::InvalidGeometry(
                    "subdivision must lie completely inside parent claim".to_owned(),
                ));
            }
            for sib in idx.children_of(pid) {
                if sib.bounds.overlaps(&bounds, 0) {
                    return Err(ClaimError::Overlap(0));
                }
            }
        } else {
            let gap = if ignore_limits {
                0
            } else {
                cfg.claims.min_distance_between_claims
            };
            let candidates = idx.claims_in_box(world, &bb, bounds.min_y(), bounds.max_y(), gap);
            let owner_u_s = owner.map(|(u, _)| Self::uuid_str(u));
            for existing in candidates {
                if existing.parent_id.is_some() {
                    continue;
                }
                let effective_gap = if existing.bounds.overlaps(&bounds, 0) {
                    return Err(ClaimError::Overlap(0));
                } else if existing.allow_all_neighbors
                    || owner_u_s
                        .as_deref()
                        .is_some_and(|u| {
                            existing.is_owner(u)
                                || existing
                                    .direct_trust(u, &[])
                                    .is_some_and(|t| t >= TrustLevel::Neighbor)
                        })
                {
                    0
                } else {
                    gap
                };
                if effective_gap > 0 && existing.bounds.overlaps(&bounds, effective_gap) {
                    return Err(ClaimError::Overlap(effective_gap));
                }
            }
        }

        let cost = if parent_id.is_some() || claim_type == ClaimType::Admin || ignore_limits {
            0
        } else {
            bounds.block_cost(cfg.general.block_system, wr.min_y, wr.max_y)
        };

        let mut trusts = BTreeMap::new();
        let (owner_uuid, owner_name) = if let Some((u, n)) = owner {
            if claim_type == ClaimType::Admin {
                (None, "Admin".to_owned())
            } else {
                let acc = self.ensure_account(u, n);
                if !ignore_limits && parent_id.is_none() {
                    let owned_roots = idx
                        .claims_by_owner(&acc.uuid)
                        .into_iter()
                        .filter(|c| c.parent_id.is_none() && c.claim_type != ClaimType::Admin)
                        .count() as u32;
                    if owned_roots >= cfg.claims.max_claims_per_player {
                        return Err(ClaimError::LimitReached(cfg.claims.max_claims_per_player));
                    }
                    let have = acc.total_blocks().saturating_sub(self.used_blocks(&acc.uuid));
                    if have < cost {
                        return Err(ClaimError::InsufficientBlocks { need: cost, have });
                    }
                }
                if acc.auto_trust_enabled && parent_id.is_none() {
                    for (subj, lvl) in &acc.auto_trust_defaults {
                        trusts.insert(subj.clone(), *lvl);
                    }
                }
                (Some(acc.uuid), n.to_owned())
            }
        } else {
            (None, "Admin".to_owned())
        };

        let now = Utc::now().timestamp_millis();
        let expires_at = if claim_type == ClaimType::Temporary {
            Some(now + (cfg.modules.temporary_claim_days as i64) * 86_400_000)
        } else {
            None
        };
        let mut claim = Claim {
            id: 0,
            world: world.to_owned(),
            parent_id,
            group_id: None,
            claim_type,
            owner_uuid: owner_uuid.clone(),
            owner_name: owner_name.clone(),
            name,
            bounds,
            inherit_parent: true,
            allow_all_neighbors: cfg.claims.allow_all_neighbors_default,
            trusts,
            denied: Default::default(),
            pvp_trusted: Default::default(),
            pve_trusted: Default::default(),
            flags: BTreeMap::new(),
            spawn: None,
            real_estate: Default::default(),
            bluemap_color: None,
            expires_at,
            created_at: now,
            updated_at: now,
        };
        let id = self.storage.insert_claim(&claim)?;
        claim.id = id;

        let (cx, cz) = claim.bounds.center_xz();
        let _ = self.storage.log_claim_action(
            id,
            world,
            cx.floor() as i32,
            64,
            cz.floor() as i32,
            owner_uuid.as_deref(),
            &owner_name,
            "create",
            &format!("type={} size={} cost={cost}", claim_type.as_str(), claim.bounds.size_label()),
        );
        self.rebuild_index_inner(false)?;
        self.queue_bluemap_upsert(id, None);
        Ok(claim)
    }

    /// Resizes an existing claim and checks overlaps + remaining blocks.
    pub fn resize_claim(
        &self,
        claim_id: ClaimId,
        new_bounds: ClaimBounds,
        actor_uuid: Option<&str>,
        actor_name: &str,
        ignore_limits: bool,
    ) -> ClaimResult<(Claim, i64)> {
        let cfg = self.config.read().clone();
        let idx = self.index();
        let old = idx.claims.get(&claim_id).ok_or(ClaimError::NotFound(claim_id))?;
        let wr = cfg.world_rule(&old.world);

        if !ignore_limits && !old.is_admin() {
            let bb = new_bounds.bounding_box();
            if bb.min_side() < i64::from(cfg.claims.min_width) || new_bounds.area_2d() < cfg.claims.min_area {
                return Err(ClaimError::TooSmall {
                    min_w: cfg.claims.min_width,
                    min_a: cfg.claims.min_area,
                });
            }
            if new_bounds.area_2d() > cfg.claims.max_area {
                return Err(ClaimError::TooLarge(cfg.claims.max_area));
            }
        }

        if let Some(pid) = old.parent_id {
            let parent = idx.claims.get(&pid).ok_or(ClaimError::NotFound(pid))?;
            if !parent.bounds.contains_bounds(&new_bounds) {
                return Err(ClaimError::InvalidGeometry(
                    "subdivision must stay inside parent claim".to_owned(),
                ));
            }
            for sib in idx.children_of(pid) {
                if sib.id != claim_id && sib.bounds.overlaps(&new_bounds, 0) {
                    return Err(ClaimError::Overlap(0));
                }
            }
        } else {
            // Ensure all children remain inside resized parent
            for child in idx.children_of(claim_id) {
                if !new_bounds.contains_bounds(&child.bounds) {
                    return Err(ClaimError::InvalidGeometry(format!(
                        "cannot shrink past subdivision #{}",
                        child.id
                    )));
                }
            }
            let bb = new_bounds.bounding_box();
            let gap = if ignore_limits {
                0
            } else {
                cfg.claims.min_distance_between_claims
            };
            for other in idx.claims_in_box(&old.world, &bb, new_bounds.min_y(), new_bounds.max_y(), gap) {
                if other.id == claim_id || other.parent_id.is_some() {
                    continue;
                }
                if other.bounds.overlaps(&new_bounds, 0) {
                    return Err(ClaimError::Overlap(0));
                }
                if gap > 0
                    && !other.allow_all_neighbors
                    && other.bounds.overlaps(&new_bounds, gap)
                {
                    return Err(ClaimError::Overlap(gap));
                }
            }
        }

        let old_cost = if old.parent_id.is_some() || old.is_admin() {
            0
        } else {
            old.bounds.block_cost(cfg.general.block_system, wr.min_y, wr.max_y)
        };
        let new_cost = if old.parent_id.is_some() || old.is_admin() {
            0
        } else {
            new_bounds.block_cost(cfg.general.block_system, wr.min_y, wr.max_y)
        };
        let delta = new_cost - old_cost;

        if delta > 0
            && !ignore_limits
            && !old.is_admin()
            && let Some(ref owner_u) = old.owner_uuid
        {
            let acc = self
                .storage
                .load_player(owner_u)?
                .unwrap_or_else(|| {
                    PlayerClaimAccount::new(
                        owner_u.clone(),
                        old.owner_name.clone(),
                        cfg.claims.initial_blocks,
                        Utc::now().timestamp_millis(),
                        &cfg.general.language,
                    )
                });
            let have = acc.total_blocks().saturating_sub(self.used_blocks(owner_u));
            if have < delta {
                return Err(ClaimError::InsufficientBlocks { need: delta, have });
            }
        }

        let prev_loc = Some((
            old.world.clone(),
            crate::bluemap::layer_for_claim(old).0.to_owned(),
        ));
        let mut updated = (**old).clone();
        updated.bounds = new_bounds;
        self.storage.update_claim(&updated)?;
        let (cx, cz) = updated.bounds.center_xz();
        let _ = self.storage.log_claim_action(
            claim_id,
            &updated.world,
            cx.floor() as i32,
            64,
            cz.floor() as i32,
            actor_uuid,
            actor_name,
            "resize",
            &format!("size={} delta={delta}", updated.bounds.size_label()),
        );
        self.rebuild_index_inner(false)?;
        self.queue_bluemap_upsert(claim_id, prev_loc);
        Ok((updated, delta))
    }

    /// Updates and saves a claim mutation, rebuilds the spatial index, and logs it.
    pub fn mutate_claim(
        &self,
        claim_id: ClaimId,
        actor_uuid: Option<&str>,
        actor_name: &str,
        action: &str,
        detail: &str,
        f: impl FnOnce(&mut Claim),
    ) -> ClaimResult<Claim> {
        let idx = self.index();
        let old = idx.claims.get(&claim_id).ok_or(ClaimError::NotFound(claim_id))?;
        let prev_loc = Some((
            old.world.clone(),
            crate::bluemap::layer_for_claim(old).0.to_owned(),
        ));
        let mut updated = (**old).clone();
        f(&mut updated);
        self.storage.update_claim(&updated)?;
        let (cx, cz) = updated.bounds.center_xz();
        let _ = self.storage.log_claim_action(
            claim_id,
            &updated.world,
            cx.floor() as i32,
            64,
            cz.floor() as i32,
            actor_uuid,
            actor_name,
            action,
            detail,
        );
        self.rebuild_index_inner(false)?;
        self.queue_bluemap_upsert(claim_id, prev_loc);
        Ok(updated)
    }

    /// Deletes a claim and returns refunded block count.
    pub fn delete_claim(
        &self,
        claim_id: ClaimId,
        actor_uuid: Option<&str>,
        actor_name: &str,
    ) -> ClaimResult<i64> {
        let cfg = self.config.read().clone();
        let idx = self.index();
        let old = idx.claims.get(&claim_id).ok_or(ClaimError::NotFound(claim_id))?;
        let wr = cfg.world_rule(&old.world);
        let refund = if old.parent_id.is_some() || old.is_admin() {
            0
        } else {
            old.bounds.block_cost(cfg.general.block_system, wr.min_y, wr.max_y)
        };
        let (cx, cz) = old.bounds.center_xz();
        let world = old.world.clone();
        let old_set = crate::bluemap::layer_for_claim(old).0.to_owned();
        let child_removals: Vec<(ClaimId, String, String)> = idx
            .children_of(claim_id)
            .into_iter()
            .map(|ch| (ch.id, ch.world.clone(), crate::bluemap::layer_for_claim(&ch).0.to_owned()))
            .collect();
        self.storage.delete_claim(claim_id)?;
        self.keep_loaded.release_claim(claim_id);
        let _ = self.storage.log_claim_action(
            claim_id,
            &world,
            cx.floor() as i32,
            64,
            cz.floor() as i32,
            actor_uuid,
            actor_name,
            "delete",
            &format!("refund={refund}"),
        );
        self.rebuild_index_inner(false)?;
        self.queue_bluemap_remove(claim_id, world, old_set);
        for (cid, cw, cset) in child_removals {
            self.queue_bluemap_remove(cid, cw, cset);
        }
        Ok(refund)
    }

    /// Checks whether `player` can manage flags / trust on `claim`.
    pub fn can_manage_claim(&self, player: Uuid, claim: &Claim, is_admin_perm: bool) -> bool {
        if is_admin_perm || self.ignoring_claims.contains(&player.to_u128()) {
            return true;
        }
        let u = Self::uuid_str(player);
        if claim.is_owner(&u) {
            return true;
        }
        if claim.is_denied(&u) {
            return false;
        }
        claim
            .direct_trust(&u, &[])
            .is_some_and(|t| t >= TrustLevel::Manager)
    }

    /// Checks whether `player` has a given `TrustLevel` on `claim` (respecting parent inheritance).
    pub fn has_trust(&self, player: Uuid, claim: &Claim, required: TrustLevel) -> bool {
        if self.ignoring_claims.contains(&player.to_u128()) {
            return true;
        }
        let u = Self::uuid_str(player);
        if claim.is_owner(&u) {
            return true;
        }
        if claim.is_denied(&u) {
            return false;
        }
        if let Some(lvl) = claim.direct_trust(&u, &[])
            && lvl.satisfies(required)
        {
            return true;
        }
        if claim.inherit_parent
            && let Some(pid) = claim.parent_id
        {
            let idx = self.index();
            if let Some(parent) = idx.claims.get(&pid) {
                return self.has_trust(player, parent, required);
            }
        }
        false
    }

    /// Evaluates claim expiration candidates according to configured rules.
    pub fn expired_claim_ids(&self, now_ms: i64) -> Vec<ClaimId> {
        let cfg = self.config.read().clone();
        let idx = self.index();
        let mut expired = Vec::new();
        for claim in idx.claims.values() {
            if claim.is_admin() || claim.parent_id.is_some() {
                continue;
            }
            if let Some(exp) = claim.expires_at
                && now_ms >= exp
            {
                expired.push(claim.id);
                continue;
            }
            if !cfg.expiration.enabled {
                continue;
            }
            if crate::flags::resolve_flag(&idx, Some(claim), &claim.world, "no-expiration")
                .as_bool()
            {
                continue;
            }
            let Some(ref owner_u) = claim.owner_uuid else {
                continue;
            };
            let Ok(Some(acc)) = self.storage.load_player(owner_u) else {
                continue;
            };
            if acc.bonus_blocks >= cfg.expiration.exempt_min_bonus_blocks
                || acc.total_blocks() >= cfg.expiration.exempt_min_total_blocks
            {
                continue;
            }
            let inactive_days = now_ms.saturating_sub(acc.last_seen_ms) / 86_400_000;
            let all_expired = cfg.expiration.inactive_all_claims_days > 0
                && inactive_days >= cfg.expiration.inactive_all_claims_days as i64;
            let small_expired = cfg.expiration.unused_small_claim_days > 0
                && claim.bounds.area_2d() <= cfg.expiration.unused_max_area
                && inactive_days >= cfg.expiration.unused_small_claim_days as i64;
            if all_expired || small_expired {
                expired.push(claim.id);
            }
        }
        expired
    }

    /// Formats a translated string applying `nieko.v1::replace_glyphs` if enabled.
    pub fn tr(&self, key: &str, args: &[(&str, &str)]) -> String {
        let raw = self.i18n.get(key, args);
        let glyphs = self.config.read().integrations.nieko_glyphs_enabled;
        crate::compat::nieko_bridge::replace_glyphs(&raw, glyphs)
    }

    /// Formats a translated raw string applying `nieko.v1::replace_glyphs` if enabled.
    pub fn tr_raw(&self, key: &str) -> String {
        let raw = self.i18n.raw(key);
        let glyphs = self.config.read().integrations.nieko_glyphs_enabled;
        crate::compat::nieko_bridge::replace_glyphs(&raw, glyphs)
    }

    /// Resolves world folder name with cache.
    pub fn world_name(&self, handle: soulshale_plugin::WorldHandle) -> String {
        let key = (handle.index, handle.generation);
        if let Some(cached) = self.world_names.get(&key) {
            return cached.clone();
        }
        let mut out = String::from("world");
        let _ = soulshale_plugin::World(handle).info(|info| {
            // SAFETY: Host string slice is valid for callback duration.
            if let Ok(folder) = unsafe { abi_support::ffi::read_str(info.folder) }
                && !folder.is_empty()
            {
                out = folder.to_owned();
            }
        });
        self.world_names.insert(key, out.clone());
        out
    }

    /// Checks whether `player` is on cooldown for a tool key. Returns remaining seconds if active.
    pub fn check_cooldown(&self, player: Uuid, key: &'static str, cooldown_secs: u64) -> Option<u64> {
        let now = Utc::now().timestamp_millis();
        let map_key = (player.to_u128(), key);
        if let Some(prev) = self.tool_cooldowns.get(&map_key) {
            let elapsed_ms = now.saturating_sub(*prev);
            let cd_ms = (cooldown_secs as i64) * 1000;
            if elapsed_ms < cd_ms {
                return Some(((cd_ms - elapsed_ms) as u64).div_ceil(1000));
            }
        }
        self.tool_cooldowns.insert(map_key, now);
        None
    }

    /// Records a death-drop protection cluster for `owner`.
    pub fn add_pending_drop(&self, world: &str, x: i32, y: i32, z: i32, owner: Uuid) {
        let cfg = self.config.read();
        if !cfg.claims.death_drop_protection {
            return;
        }
        let exp = Utc::now().timestamp_millis() + (cfg.claims.death_drop_timeout_secs as i64) * 1000;
        let mut drops = self.pending_drops.lock();
        drops.retain(|d| d.expires_at_ms > Utc::now().timestamp_millis());
        drops.push(PendingDropCluster {
            world: world.to_owned(),
            x,
            y,
            z,
            owner_uuid: Self::uuid_str(owner),
            expires_at_ms: exp,
        });
    }

    /// Unlocks all death-drop clusters owned by `owner`. Returns number unlocked.
    pub fn unlock_drops(&self, owner: Uuid) -> usize {
        let u = Self::uuid_str(owner);
        let mut drops = self.pending_drops.lock();
        let before = drops.len();
        drops.retain(|d| !d.owner_uuid.eq_ignore_ascii_case(&u));
        before - drops.len()
    }
}

fn build_index_from_storage(
    storage: &ClaimStorage,
    cfg: &ClaimCoreConfig,
    version: u64,
) -> ClaimResult<ClaimWorldIndex> {
    let claims = storage.load_all_claims()?;
    let (groups, worlds, mut types, mut server) = storage.load_scoped_flags()?;
    // Merge config.toml defaults underneath DB scoped flags so GUI edits always win cleanly.
    for (k, v) in &cfg.flags.server_defaults {
        server.entry(k.to_ascii_lowercase()).or_insert_with(|| v.clone());
    }
    for (t_key, map) in &cfg.flags.type_defaults {
        let entry = types.entry(t_key.to_ascii_lowercase()).or_default();
        for (k, v) in map {
            entry.entry(k.to_ascii_lowercase()).or_insert_with(|| v.clone());
        }
    }
    Ok(ClaimWorldIndex::build(claims, groups, worlds, types, server, version))
}
