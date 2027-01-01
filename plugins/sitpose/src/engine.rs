//! Thread-safe sit, pose, player-stack, and crawl session engine.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_plugin::abi::{BlockPos, Location, Uuid, Vec3};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Key, World};

use crate::config::{LangBundle, SeatOffset, SitPoseConfig, load_from_disk, resolve_db_path};
use crate::storage::{SitStore, ToggleKind};

/// Pose variants matching GSit's commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PoseKind {
    /// `/lay` — sleeping/lying flat on the ground.
    Lay,
    /// `/layback` — lying flat facing upward.
    LayBack,
    /// `/bellyflop` — swimming/prone flat pose.
    Bellyflop,
    /// `/spin` — spinning animation pose.
    Spin,
}

impl PoseKind {
    /// Canonical lowercase name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lay => "lay",
            Self::LayBack => "layback",
            Self::Bellyflop => "bellyflop",
            Self::Spin => "spin",
        }
    }

    /// Minecraft protocol pose ordinal for `prop::POSE`.
    /// 0 standing, 1 fall flying, 2 sleeping, 3 swimming, 5 crouching.
    #[must_use]
    pub const fn protocol_pose_id(self) -> i64 {
        match self {
            Self::Lay | Self::LayBack => 2,
            Self::Bellyflop => 3,
            Self::Spin => 3,
        }
    }
}

/// Active session kind for a player.
#[derive(Clone, Debug)]
pub enum SessionKind {
    /// Sitting on a block or ground seat.
    Sit {
        /// Optional block coordinates when sitting on a block (`None` for free ground sit).
        block: Option<BlockPos>,
        /// Optional seat entity UUID spawned for the player to ride.
        seat_entity: Option<Uuid>,
    },
    /// Sitting on another player (or NPC).
    PlayerSit {
        /// UUID of the target player/NPC being ridden.
        host: Uuid,
    },
    /// Performing a pose (`/lay`, `/bellyflop`, `/spin`).
    Pose {
        /// Pose variant.
        pose: PoseKind,
        /// Optional block coordinates.
        block: Option<BlockPos>,
        /// Optional seat entity UUID.
        seat_entity: Option<Uuid>,
    },
    /// Crawling (`/crawl` or double-sneak).
    Crawl {
        /// Optional barrier/block marker placed above the player.
        marker_block: Option<BlockPos>,
    },
}

/// Active per-player session record.
#[derive(Clone, Debug)]
pub struct ActiveSession {
    /// Player UUID.
    pub player: Uuid,
    /// World name where the session started.
    pub world_name: String,
    /// Active session mode and metadata.
    pub kind: SessionKind,
    /// Original player location before starting (for `get-up-return`).
    pub origin: Option<Location>,
    /// Timestamp when the session began.
    pub started_at: Instant,
}

impl ActiveSession {
    /// Returns `true` if this is a sit or player-sit session.
    #[must_use]
    pub fn is_sitting(&self) -> bool {
        matches!(
            self.kind,
            SessionKind::Sit { .. } | SessionKind::PlayerSit { .. }
        )
    }

    /// Returns `true` if this is a crawl session.
    #[must_use]
    pub fn is_crawling(&self) -> bool {
        matches!(self.kind, SessionKind::Crawl { .. })
    }

    /// Returns `true` if this is a pose session.
    #[must_use]
    pub fn is_posing(&self) -> bool {
        matches!(self.kind, SessionKind::Pose { .. })
    }

    /// Returns the associated seat entity UUID, if any.
    #[must_use]
    pub fn seat_entity(&self) -> Option<Uuid> {
        match self.kind {
            SessionKind::Sit { seat_entity, .. } | SessionKind::Pose { seat_entity, .. } => {
                seat_entity
            }
            _ => None,
        }
    }

    /// Returns the occupied block position, if any.
    #[must_use]
    pub fn block_pos(&self) -> Option<BlockPos> {
        match self.kind {
            SessionKind::Sit { block, .. } | SessionKind::Pose { block, .. } => block,
            _ => None,
        }
    }
}

/// Outcome of attempting to start a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartOutcome {
    /// Session started cleanly.
    Started,
    /// Previous session was ended (toggle behavior).
    EndedPrevious,
    /// World is blocked by blacklist/whitelist.
    WorldBlocked,
    /// Another player already occupies that block (`same-block-rest: true`).
    BlockOccupied,
    /// Player stack exceeds `max-stack`.
    StackLimitReached,
}

/// Summary counts returned by `/gsit status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineStats {
    /// Total active sessions.
    pub total: usize,
    /// Active sit + player-sit sessions.
    pub sitting: usize,
    /// Active pose sessions.
    pub posing: usize,
    /// Active crawl sessions.
    pub crawling: usize,
}

/// Thread-safe core engine for `sitpose`.
#[derive(Debug)]
pub struct SitPoseEngine {
    data_dir: PathBuf,
    config_dir: RwLock<PathBuf>,
    config: RwLock<SitPoseConfig>,
    lang: RwLock<LangBundle>,
    warnings: RwLock<Vec<String>>,
    store: Arc<SitStore>,
    /// Active sessions keyed by player UUID (`u128`).
    sessions: DashMap<u128, ActiveSession>,
    /// Seat entity UUID (`u128`) -> passenger player UUID (`u128`) lookup.
    seat_index: DashMap<u128, Uuid>,
    /// Seat entity UUID (`u128`) -> owning `WorldHandle` for safe cross-world/shutdown removal.
    seat_worlds: DashMap<u128, soulshale_plugin::abi::WorldHandle>,
    /// Occupied block positions (world, x, y, z) -> player UUID when `same-block-rest` is true.
    block_index: DashMap<(String, i32, i32, i32), Uuid>,
    /// Players whose UUID is present in `gsit_sit_toggle`.
    sit_toggle_rows: RwLock<HashSet<u128>>,
    /// Players whose UUID is present in `gsit_player_toggle`.
    player_toggle_rows: RwLock<HashSet<u128>>,
    /// Players whose UUID is present in `gsit_crawl_toggle`.
    crawl_toggle_rows: RwLock<HashSet<u128>>,
    /// Last sneak-start timestamp per player for double-sneak crawl detection.
    last_sneak: DashMap<u128, Instant>,
}

impl SitPoseEngine {
    /// Initializes the engine, loading sibling `../GSit/` config/lang and SQLite DB when available.
    pub fn new(data_dir: PathBuf) -> Result<Self> {
        let loaded = load_from_disk(&data_dir);
        let db_path = resolve_db_path(&data_dir);
        let mut warnings = loaded.warnings;

        let store = match SitStore::open(&db_path) {
            Ok(s) => s,
            Err(err) => {
                warnings.push(format!(
                    "failed to open SQLite store at {}: {err}; falling back to in-memory",
                    db_path.display()
                ));
                SitStore::open_in_memory().map_err(|e| {
                    soulshale_plugin::Error::new(
                        soulshale_plugin::ErrorCode::InvalidArgument,
                        format!("sqlite init failed: {e}"),
                    )
                })?
            }
        };

        let sit_rows = store.load_all(ToggleKind::Sit).unwrap_or_default();
        let player_rows = store.load_all(ToggleKind::PlayerSit).unwrap_or_default();
        let crawl_rows = store.load_all(ToggleKind::Crawl).unwrap_or_default();

        Ok(Self {
            data_dir,
            config_dir: RwLock::new(loaded.config_dir),
            config: RwLock::new(loaded.config),
            lang: RwLock::new(loaded.lang),
            warnings: RwLock::new(warnings),
            store: Arc::new(store),
            sessions: DashMap::new(),
            seat_index: DashMap::new(),
            seat_worlds: DashMap::new(),
            block_index: DashMap::new(),
            sit_toggle_rows: RwLock::new(sit_rows),
            player_toggle_rows: RwLock::new(player_rows),
            crawl_toggle_rows: RwLock::new(crawl_rows),
            last_sneak: DashMap::new(),
        })
    }

    /// Constructs an engine from explicit parts (used by unit tests).
    #[must_use]
    pub fn from_parts(
        data_dir: PathBuf,
        config_dir: PathBuf,
        config: SitPoseConfig,
        lang: LangBundle,
        store: SitStore,
    ) -> Self {
        let sit_rows = store.load_all(ToggleKind::Sit).unwrap_or_default();
        let player_rows = store.load_all(ToggleKind::PlayerSit).unwrap_or_default();
        let crawl_rows = store.load_all(ToggleKind::Crawl).unwrap_or_default();
        Self {
            data_dir,
            config_dir: RwLock::new(config_dir),
            config: RwLock::new(config),
            lang: RwLock::new(lang),
            warnings: RwLock::new(Vec::new()),
            store: Arc::new(store),
            sessions: DashMap::new(),
            seat_index: DashMap::new(),
            seat_worlds: DashMap::new(),
            block_index: DashMap::new(),
            sit_toggle_rows: RwLock::new(sit_rows),
            player_toggle_rows: RwLock::new(player_rows),
            crawl_toggle_rows: RwLock::new(crawl_rows),
            last_sneak: DashMap::new(),
        }
    }

    /// Reloads `config.yml` and `lang/*.yml` from disk.
    pub fn reload(&self) -> Vec<String> {
        let loaded = load_from_disk(&self.data_dir);
        *self.config_dir.write() = loaded.config_dir;
        *self.config.write() = loaded.config;
        *self.lang.write() = loaded.lang;
        *self.warnings.write() = loaded.warnings.clone();
        loaded.warnings
    }

    /// Snapshot of current configuration.
    #[must_use]
    pub fn config(&self) -> SitPoseConfig {
        self.config.read().clone()
    }

    /// Snapshot of resolved config directory.
    #[must_use]
    pub fn config_dir(&self) -> PathBuf {
        self.config_dir.read().clone()
    }

    /// Snapshot of startup warnings.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        self.warnings.read().clone()
    }

    /// Renders a localized message key with `[P]` expansion.
    #[must_use]
    pub fn msg(&self, key: &str) -> String {
        self.lang.read().get(key)
    }

    /// Returns whether a player currently has a toggle enabled.
    ///
    /// GSit stores inverted-from-default UUID rows in `gsit_*_toggle` (presence in the table
    /// flips the configured `default-*-mode`).
    #[must_use]
    pub fn is_toggle_enabled(&self, kind: ToggleKind, player: Uuid) -> bool {
        let key = player.to_u128();
        let cfg = self.config.read();
        let default_on = match kind {
            ToggleKind::Sit => cfg.sit.default_sit_mode,
            ToggleKind::PlayerSit => cfg.player_sit.default_sit_mode,
            ToggleKind::Crawl => cfg.crawl.default_crawl_mode,
        };
        let in_table = match kind {
            ToggleKind::Sit => self.sit_toggle_rows.read().contains(&key),
            ToggleKind::PlayerSit => self.player_toggle_rows.read().contains(&key),
            ToggleKind::Crawl => self.crawl_toggle_rows.read().contains(&key),
        };
        if default_on { !in_table } else { in_table }
    }

    /// Flips a player's toggle state, persists it in SQLite, and returns the new enabled state.
    pub fn flip_toggle(&self, kind: ToggleKind, player: Uuid) -> bool {
        let next = !self.is_toggle_enabled(kind, player);
        self.set_toggle(kind, player, next);
        next
    }

    /// Explicitly sets a player's toggle state and persists it in SQLite.
    pub fn set_toggle(&self, kind: ToggleKind, player: Uuid, enabled: bool) {
        let key = player.to_u128();
        let default_on = {
            let cfg = self.config.read();
            match kind {
                ToggleKind::Sit => cfg.sit.default_sit_mode,
                ToggleKind::PlayerSit => cfg.player_sit.default_sit_mode,
                ToggleKind::Crawl => cfg.crawl.default_crawl_mode,
            }
        };
        let should_store_row = if default_on { !enabled } else { enabled };
        match kind {
            ToggleKind::Sit => {
                let mut set = self.sit_toggle_rows.write();
                if should_store_row {
                    set.insert(key);
                } else {
                    set.remove(&key);
                }
            }
            ToggleKind::PlayerSit => {
                let mut set = self.player_toggle_rows.write();
                if should_store_row {
                    set.insert(key);
                } else {
                    set.remove(&key);
                }
            }
            ToggleKind::Crawl => {
                let mut set = self.crawl_toggle_rows.write();
                if should_store_row {
                    set.insert(key);
                } else {
                    set.remove(&key);
                }
            }
        }
        if let Err(err) = self.store.set_present(kind, player, should_store_row) {
            soulshale_plugin::warn!("sitpose: failed to persist toggle {kind:?}: {err}");
        }
    }

    /// Returns a snapshot of the player's active session, if any.
    #[must_use]
    pub fn get_session(&self, player: Uuid) -> Option<ActiveSession> {
        self.sessions.get(&player.to_u128()).map(|e| e.value().clone())
    }

    /// Returns `true` if `player` is currently sitting (block, ground, or player-sit).
    #[must_use]
    pub fn is_sitting(&self, player: Uuid) -> bool {
        self.sessions
            .get(&player.to_u128())
            .is_some_and(|s| s.value().is_sitting())
    }

    /// Returns `true` if `player` is currently crawling.
    #[must_use]
    pub fn is_crawling(&self, player: Uuid) -> bool {
        self.sessions
            .get(&player.to_u128())
            .is_some_and(|s| s.value().is_crawling())
    }

    /// Returns `true` if `player` is currently posing (`/lay`, `/bellyflop`, `/spin`).
    #[must_use]
    pub fn is_posing(&self, player: Uuid) -> bool {
        self.sessions
            .get(&player.to_u128())
            .is_some_and(|s| s.value().is_posing())
    }

    /// Returns the active session statistics.
    #[must_use]
    pub fn stats(&self) -> EngineStats {
        let mut sitting = 0usize;
        let mut posing = 0usize;
        let mut crawling = 0usize;
        for entry in self.sessions.iter() {
            let s = entry.value();
            if s.is_sitting() {
                sitting += 1;
            } else if s.is_posing() {
                posing += 1;
            } else if s.is_crawling() {
                crawling += 1;
            }
        }
        EngineStats {
            total: sitting + posing + crawling,
            sitting,
            posing,
            crawling,
        }
    }

    /// Registers a new in-memory session (inspired by any previous session for `player`).
    pub fn start_session(
        &self,
        player: Uuid,
        world_name: &str,
        kind: SessionKind,
        origin: Option<Location>,
    ) -> StartOutcome {
        let cfg = self.config.read().clone();
        if !cfg.is_world_allowed(world_name) {
            return StartOutcome::WorldBlocked;
        }

        if cfg.same_block_rest
            && let Some(bp) = match &kind {
                SessionKind::Sit { block: Some(b), .. }
                | SessionKind::Pose { block: Some(b), .. } => Some(*b),
                _ => None,
            }
        {
            let bkey = (world_name.to_ascii_lowercase(), bp.x, bp.y, bp.z);
            if let Some(existing_owner) = self.block_index.get(&bkey)
                && existing_owner.value().to_u128() != player.to_u128()
            {
                return StartOutcome::BlockOccupied;
            }
        }

        if let SessionKind::PlayerSit { host } = &kind
            && cfg.player_sit.max_stack > 0
        {
            let depth = self.stack_depth(*host) + 1;
            if depth > cfg.player_sit.max_stack {
                return StartOutcome::StackLimitReached;
            }
        }

        // Remove any prior session first.
        let _ = self.end_session_in_memory(player);

        if let Some(seat) = match &kind {
            SessionKind::Sit { seat_entity, .. } | SessionKind::Pose { seat_entity, .. } => {
                *seat_entity
            }
            _ => None,
        } {
            self.seat_index.insert(seat.to_u128(), player);
        }

        if let Some(bp) = match &kind {
            SessionKind::Sit { block: Some(b), .. } | SessionKind::Pose { block: Some(b), .. } => {
                Some(*b)
            }
            _ => None,
        } {
            let bkey = (world_name.to_ascii_lowercase(), bp.x, bp.y, bp.z);
            self.block_index.insert(bkey, player);
        }

        self.sessions.insert(
            player.to_u128(),
            ActiveSession {
                player,
                world_name: world_name.to_owned(),
                kind,
                origin,
                started_at: Instant::now(),
            },
        );
        StartOutcome::Started
    }

    /// Removes a player's active session from memory and cleans up secondary indexes.
    pub fn end_session_in_memory(&self, player: Uuid) -> Option<ActiveSession> {
        let key = player.to_u128();
        let (_, session) = self.sessions.remove(&key)?;
        if let Some(seat) = session.seat_entity() {
            self.seat_index.remove(&seat.to_u128());
        }
        if let Some(bp) = session.block_pos() {
            let bkey = (session.world_name.to_ascii_lowercase(), bp.x, bp.y, bp.z);
            self.block_index
                .remove_if(&bkey, |_, v| v.to_u128() == key);
        }
        Some(session)
    }

    /// Looks up the passenger player owning `seat_entity`.
    #[must_use]
    pub fn player_by_seat(&self, seat_entity: Uuid) -> Option<Uuid> {
        self.seat_index
            .get(&seat_entity.to_u128())
            .map(|v| *v.value())
    }

    /// Finds any player currently sitting/posing on the given block coordinates.
    #[must_use]
    pub fn player_at_block(&self, world_name: &str, pos: BlockPos) -> Option<Uuid> {
        let bkey = (world_name.to_ascii_lowercase(), pos.x, pos.y, pos.z);
        self.block_index.get(&bkey).map(|v| *v.value())
    }

    /// Computes how many players are stacked below/including `host`.
    #[must_use]
    pub fn stack_depth(&self, mut host: Uuid) -> u32 {
        let mut depth = 1u32;
        let mut seen = HashSet::new();
        while seen.insert(host.to_u128()) {
            let next = self.sessions.get(&host.to_u128()).and_then(|s| match s.kind {
                SessionKind::PlayerSit { host: h } => Some(h),
                _ => None,
            });
            match next {
                Some(h) => {
                    depth = depth.saturating_add(1);
                    host = h;
                }
                None => break,
            }
        }
        depth
    }

    /// Returns UUIDs of all players directly sitting on `host`.
    #[must_use]
    pub fn passengers_of(&self, host: Uuid) -> Vec<Uuid> {
        let host_key = host.to_u128();
        self.sessions
            .iter()
            .filter_map(|e| match e.value().kind {
                SessionKind::PlayerSit { host: h } if h.to_u128() == host_key => {
                    Some(e.value().player)
                }
                _ => None,
            })
            .collect()
    }

    /// Records a sneak start and returns `true` when it qualifies as a double-sneak.
    pub fn record_sneak_and_check_double(&self, player: Uuid) -> bool {
        let now = Instant::now();
        let prev = self.last_sneak.insert(player.to_u128(), now);
        if let Some(p) = prev {
            now.duration_since(p).as_millis() <= 500
        } else {
            false
        }
    }

    /// Ends a player's session and cleans up any live seat entity / fixed pose / position restore.
    pub fn end_session_live(&self, ctx: &Ctx<'_>, player: Uuid) -> Option<ActiveSession> {
        self.end_session_live_inner(ctx, player, true)
    }

    /// Ends a player's session during `VehicleExit` without queuing a redundant `dismount` write.
    pub fn end_session_on_vehicle_exit(
        &self,
        ctx: &Ctx<'_>,
        player: Uuid,
    ) -> Option<ActiveSession> {
        self.end_session_live_inner(ctx, player, false)
    }

    fn end_session_live_inner(
        &self,
        ctx: &Ctx<'_>,
        player: Uuid,
        call_dismount: bool,
    ) -> Option<ActiveSession> {
        let session = self.end_session_in_memory(player)?;
        let cfg = self.config.read().clone();

        if matches!(session.kind, SessionKind::Pose { .. } | SessionKind::Crawl { .. }) {
            let ent = ctx.entity(player);
            // Soulshale rejects `prop::POSE` writes unless `POSE_FIXED` is active; guard the reset
            // so session teardown after teleports (e.g. RTP) never logs `invalid argument`.
            let is_fixed = matches!(
                ent.get(soulshale_abi::entities::prop::POSE_FIXED),
                Ok(Value::Bool(true)) | Ok(Value::Int(1))
            );
            if is_fixed {
                let _ = ent.set(soulshale_abi::entities::prop::POSE, &Value::Int(0));
                let _ = ent.set(soulshale_abi::entities::prop::POSE_FIXED, &Value::Bool(false));
            }
        }

        if let Some(seat) = session.seat_entity() {
            if call_dismount {
                let ent = ctx.entity(player);
                if ent.vehicle().ok().flatten().is_some() {
                    let _ = ent.dismount();
                }
            }
            if let Some((_, world)) = self.seat_worlds.remove(&seat.to_u128()) {
                let _ = scheduler::run_on(Owner::World(world), 0, move |wctx| {
                    let _ = wctx.entity(seat).remove();
                    Ok(())
                });
            } else {
                let _ = ctx.entity(seat).remove();
            }
        } else if call_dismount && matches!(session.kind, SessionKind::PlayerSit { .. }) {
            let ent = ctx.entity(player);
            if ent.vehicle().ok().flatten().is_some() {
                let _ = ent.dismount();
            }
        }

        if cfg.get_up_return
            && let Some(origin) = &session.origin
        {
            let _ = ctx.entity(player).teleport(origin);
        }

        Some(session)
    }

    /// Applies a fixed Minecraft entity pose (`prop::POSE_FIXED` + `prop::POSE`) to `player`.
    pub fn apply_player_pose(&self, ctx: &Ctx<'_>, player: Uuid, pose_id: i64) {
        let ent = ctx.entity(player);
        let _ = ent.set(soulshale_abi::entities::prop::POSE_FIXED, &Value::Bool(true));
        let _ = ent.set(soulshale_abi::entities::prop::POSE, &Value::Int(pose_id));
    }

    /// Spawns an invisible seat marker entity and mounts `player` on it when possible.
    pub fn try_spawn_and_mount_seat(
        &self,
        ctx: &Ctx<'_>,
        world_handle: soulshale_plugin::abi::WorldHandle,
        player: Uuid,
        pos: SeatOffset,
        yaw: f32,
    ) -> Option<Uuid> {
        let at = Vec3 {
            x: pos.x,
            y: pos.y - 0.25,
            z: pos.z,
        };
        let nbt = "{Invisible:1b,NoGravity:1b,Silent:1b,Invulnerable:1b,Marker:1b,Small:1b}";
        let key = Key::of("minecraft:armor_stand").ok()?;
        let seat = ctx.world(world_handle).spawn(key, at, yaw, 0.0, nbt).ok()?;
        if ctx.entity(player).mount(seat).is_err() {
            let _ = ctx.entity(seat).remove();
            return None;
        }
        self.seat_worlds.insert(seat.to_u128(), world_handle);
        Some(seat)
    }

    /// Ejects any players sitting on `host`.
    pub fn eject_passengers_live(&self, ctx: &Ctx<'_>, host: Uuid) {
        let passengers = self.passengers_of(host);
        for p in passengers {
            let _ = self.end_session_live(ctx, p);
        }
    }

    /// Evicts cached sneak timestamp for a departing player.
    pub fn evict_player_transient(&self, player: Uuid) {
        self.last_sneak.remove(&player.to_u128());
    }

    /// Returns cached `last_sneak` entry count (for tests/diagnostics).
    #[cfg(test)]
    #[must_use]
    pub fn last_sneak_count(&self) -> usize {
        self.last_sneak.len()
    }

    /// Clears all sessions and schedules removal of all live seat entities on plugin disable.
    pub fn shutdown(&self) {
        let keys: Vec<Uuid> = self.sessions.iter().map(|e| e.value().player).collect();
        for player in keys {
            if let Some(session) = self.end_session_in_memory(player) {
                let is_pose = matches!(
                    session.kind,
                    SessionKind::Pose { .. } | SessionKind::Crawl { .. }
                );
                let seat_opt = session.seat_entity();
                let seat_world = seat_opt
                    .and_then(|s| self.seat_worlds.remove(&s.to_u128()).map(|(_, w)| w));
                let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                    let ent = pctx.entity(player);
                    if is_pose {
                        let is_fixed = matches!(
                            ent.get(soulshale_abi::entities::prop::POSE_FIXED),
                            Ok(Value::Bool(true)) | Ok(Value::Int(1))
                        );
                        if is_fixed {
                            let _ = ent.set(soulshale_abi::entities::prop::POSE, &Value::Int(0));
                            let _ = ent.set(
                                soulshale_abi::entities::prop::POSE_FIXED,
                                &Value::Bool(false),
                            );
                        }
                    }
                    if ent.vehicle().ok().flatten().is_some() {
                        let _ = ent.dismount();
                    }
                    Ok(())
                });
                if let Some(seat) = seat_opt
                    && let Some(world) = seat_world
                {
                    let _ = scheduler::run_on(Owner::World(world), 0, move |wctx| {
                        let _ = wctx.entity(seat).remove();
                        Ok(())
                    });
                }
            }
        }
        // Clean up any orphaned seats still tracked in `seat_worlds`.
        let orphans: Vec<(u128, soulshale_plugin::abi::WorldHandle)> = self
            .seat_worlds
            .iter()
            .map(|e| (*e.key(), *e.value()))
            .collect();
        self.seat_worlds.clear();
        for (seat_id, world) in orphans {
            let seat = Uuid::from_u128(seat_id);
            let _ = scheduler::run_on(Owner::World(world), 0, move |wctx| {
                let _ = wctx.entity(seat).remove();
                Ok(())
            });
        }
        self.seat_index.clear();
        self.block_index.clear();
        self.last_sneak.clear();
    }
}

/// Resolves an online player's current world folder name (empty string if unavailable).
#[must_use]
pub fn player_world_name(player: Uuid) -> String {
    Player::new(player)
        .info()
        .ok()
        .map(|info| resolve_world_name(info.world))
        .unwrap_or_default()
}

/// Resolves a `WorldHandle` to its folder name string.
#[must_use]
pub fn resolve_world_name(handle: soulshale_plugin::abi::WorldHandle) -> String {
    let mut name = String::new();
    let _ = World(handle).info(|info| {
        if !info.folder.ptr.is_null() && info.folder.len > 0 {
            // SAFETY: Host guarantees `info.folder` bytes are valid for the duration of this closure.
            let bytes = unsafe { std::slice::from_raw_parts(info.folder.ptr, info.folder.len) };
            if let Ok(s) = std::str::from_utf8(bytes) {
                name = s.to_owned();
            }
        }
    });
    name
}
