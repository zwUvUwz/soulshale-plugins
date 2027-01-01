//! SQLite WAL persistence layer for `claimcore` with atomic transactions, checked block
//! transfers, hot backups (`VACUUM INTO`), and full claim/player/flag/log/shop CRUD.

pub mod audit;
pub mod schema;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{ClaimError, ClaimResult};
use crate::geometry::ClaimBounds;
use crate::model::{
    Claim, ClaimId, ClaimLogEntry, ClaimSpawn, ClaimType, PlayerClaimAccount, RealEstateState,
    ShopTxEntry, TrustLevel,
};

/// Thread-safe SQLite WAL repository.
#[derive(Debug)]
pub struct ClaimStorage {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl ClaimStorage {
    /// Opens (or creates) `claims.db` at `path` and initializes WAL schema.
    pub fn open(path: impl AsRef<Path>) -> ClaimResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(&path)?;
        schema::init_schema(&conn)?;
        Ok(Self {
            path,
            conn: Mutex::new(conn),
        })
    }

    /// Opens an isolated in-memory SQLite database (for pure unit tests).
    pub fn open_in_memory() -> ClaimResult<Self> {
        let conn = Connection::open_in_memory()?;
        schema::init_schema(&conn)?;
        Ok(Self {
            path: PathBuf::from(":memory:"),
            conn: Mutex::new(conn),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Creates a consistent point-in-time SQLite backup using `VACUUM INTO`.
    pub fn backup_to(&self, dest: &Path) -> ClaimResult<()> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        if dest.exists() {
            let _ = fs::remove_file(dest);
        }
        let dest_str = dest.to_string_lossy().replace('\'', "''");
        let conn = self.conn.lock();
        conn.execute_batch(&format!("VACUUM INTO '{dest_str}';"))?;
        Ok(())
    }

    /// Creates a timestamped backup and rotates older `backup_*.db` files beyond `max_keep`.
    pub fn backup_rotated(&self, dir: &Path, max_keep: usize) -> ClaimResult<PathBuf> {
        let dest = dir.join(format!("backup_{}.db", Utc::now().timestamp()));
        self.backup_to(&dest)?;
        if max_keep > 0
            && let Ok(entries) = fs::read_dir(dir)
        {
            let mut backups: Vec<(std::time::SystemTime, PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    let name = p.file_name()?.to_str()?;
                    if name.starts_with("backup_") && name.ends_with(".db") {
                        let mtime = e.metadata().ok()?.modified().ok()?;
                        Some((mtime, p))
                    } else {
                        None
                    }
                })
                .collect();
            backups.sort_by_key(|a| std::cmp::Reverse(a.0));
            for (_, old_path) in backups.into_iter().skip(max_keep) {
                let _ = fs::remove_file(old_path);
            }
        }
        Ok(dest)
    }

    /// Prunes expired/excess logs, shop history, and snapshots, then checkpoints WAL and runs
    /// incremental vacuum to keep `claims.db` lean without blocking gameplay.
    pub fn prune_storage(
        &self,
        log_retention_days: u32,
        log_max_entries: usize,
        snapshot_max_per_claim: usize,
        shop_max_entries: usize,
        now_ms: i64,
    ) -> ClaimResult<(u64, u64, u64)> {
        let conn = self.conn.lock();
        let mut logs_deleted = 0u64;
        if log_retention_days > 0 {
            let cutoff = now_ms.saturating_sub(i64::from(log_retention_days) * 86_400_000);
            logs_deleted = logs_deleted.saturating_add(
                conn.execute("DELETE FROM claim_logs WHERE created_at < ?1", [cutoff])? as u64,
            );
        }
        if log_max_entries > 0 {
            logs_deleted = logs_deleted.saturating_add(conn.execute(
                "DELETE FROM claim_logs WHERE id NOT IN (SELECT id FROM claim_logs ORDER BY id DESC LIMIT ?1)",
                [log_max_entries as i64],
            )? as u64);
        }
        let mut shop_deleted = 0u64;
        if shop_max_entries > 0 {
            shop_deleted = conn.execute(
                "DELETE FROM shop_tx WHERE id NOT IN (SELECT id FROM shop_tx ORDER BY id DESC LIMIT ?1)",
                [shop_max_entries as i64],
            )? as u64;
        }
        let mut snaps_deleted = 0u64;
        if snapshot_max_per_claim > 0 {
            let cids: Vec<ClaimId> = {
                let mut s = conn.prepare("SELECT DISTINCT claim_id FROM snapshots")?;
                let rows = s.query_map([], |r| r.get::<_, ClaimId>(0))?;
                rows.filter_map(Result::ok).collect()
            };
            for cid in cids {
                snaps_deleted = snaps_deleted.saturating_add(conn.execute(
                    "DELETE FROM snapshots WHERE claim_id=?1 AND id NOT IN \
                     (SELECT id FROM snapshots WHERE claim_id=?1 ORDER BY id DESC LIMIT ?2)",
                    params![cid, snapshot_max_per_claim as i64],
                )? as u64);
            }
        }
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
        if logs_deleted + shop_deleted + snaps_deleted > 0 {
            let _ = conn.execute_batch("PRAGMA incremental_vacuum(128);");
        }
        Ok((logs_deleted, shop_deleted, snaps_deleted))
    }

    /// Checkpoints SQLite WAL (`TRUNCATE` when shutting down).
    pub fn checkpoint(&self, truncate: bool) {
        let mode = if truncate { "TRUNCATE" } else { "PASSIVE" };
        let conn = self.conn.lock();
        let _ = conn.execute_batch(&format!("PRAGMA wal_checkpoint({mode});"));
    }

    /// Returns DB file size, WAL file size, and row counts per table for `/aclaim storage`.
    pub fn storage_stats(&self) -> (u64, u64, i64, i64, i64, i64) {
        let db_bytes = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        let wal_bytes = fs::metadata(format!("{}-wal", self.path.display()))
            .map(|m| m.len())
            .unwrap_or(0);
        let conn = self.conn.lock();
        let claims = conn
            .query_row("SELECT COUNT(*) FROM claims", [], |r| r.get(0))
            .unwrap_or(0);
        let logs = conn
            .query_row("SELECT COUNT(*) FROM claim_logs", [], |r| r.get(0))
            .unwrap_or(0);
        let shop = conn
            .query_row("SELECT COUNT(*) FROM shop_tx", [], |r| r.get(0))
            .unwrap_or(0);
        let snaps = conn
            .query_row("SELECT COUNT(*) FROM snapshots", [], |r| r.get(0))
            .unwrap_or(0);
        (db_bytes, wal_bytes, claims, logs, shop, snaps)
    }

    /// Inserts a new claim and returns its assigned [`ClaimId`].
    pub fn insert_claim(&self, claim: &Claim) -> ClaimResult<ClaimId> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let bounds_json = serde_json::to_string(&claim.bounds)?;
        let spawn_json = claim
            .spawn
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let re_json = serde_json::to_string(&claim.real_estate)?;

        tx.execute(
            r#"
            INSERT INTO claims (
                world, parent_id, group_id, claim_type, owner_uuid, owner_name, name,
                bounds_json, inherit_parent, allow_all_neighbors, spawn_json,
                real_estate_json, bluemap_color, expires_at, created_at, updated_at
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
            "#,
            params![
                claim.world,
                claim.parent_id,
                claim.group_id,
                claim.claim_type.as_str(),
                claim.owner_uuid,
                claim.owner_name,
                claim.name,
                bounds_json,
                i64::from(claim.inherit_parent),
                i64::from(claim.allow_all_neighbors),
                spawn_json,
                re_json,
                claim.bluemap_color,
                claim.expires_at,
                claim.created_at,
                claim.updated_at,
            ],
        )?;
        let id = tx.last_insert_rowid();
        write_claim_children(&tx, id, claim)?;
        tx.commit()?;
        Ok(id)
    }

    /// Updates an existing claim and inspired by its trust/denied/flag rows atomically.
    pub fn update_claim(&self, claim: &Claim) -> ClaimResult<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let bounds_json = serde_json::to_string(&claim.bounds)?;
        let spawn_json = claim
            .spawn
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let re_json = serde_json::to_string(&claim.real_estate)?;

        let changed = tx.execute(
            r#"
            UPDATE claims SET
                world=?2, parent_id=?3, group_id=?4, claim_type=?5, owner_uuid=?6, owner_name=?7,
                name=?8, bounds_json=?9, inherit_parent=?10, allow_all_neighbors=?11,
                spawn_json=?12, real_estate_json=?13, bluemap_color=?14, expires_at=?15,
                updated_at=?16
            WHERE id=?1
            "#,
            params![
                claim.id,
                claim.world,
                claim.parent_id,
                claim.group_id,
                claim.claim_type.as_str(),
                claim.owner_uuid,
                claim.owner_name,
                claim.name,
                bounds_json,
                i64::from(claim.inherit_parent),
                i64::from(claim.allow_all_neighbors),
                spawn_json,
                re_json,
                claim.bluemap_color,
                claim.expires_at,
                Utc::now().timestamp_millis(),
            ],
        )?;
        if changed == 0 {
            return Err(ClaimError::NotFound(claim.id));
        }
        tx.execute("DELETE FROM claim_trusts WHERE claim_id=?1", [claim.id])?;
        tx.execute("DELETE FROM claim_denied WHERE claim_id=?1", [claim.id])?;
        tx.execute("DELETE FROM claim_combat_trust WHERE claim_id=?1", [claim.id])?;
        tx.execute("DELETE FROM claim_flags WHERE claim_id=?1", [claim.id])?;
        write_claim_children(&tx, claim.id, claim)?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes a claim (cascading subdivisions, trusts, denied, and flags).
    pub fn delete_claim(&self, id: ClaimId) -> ClaimResult<bool> {
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM claims WHERE id=?1", [id])?;
        Ok(n > 0)
    }

    /// Loads every claim with its trusts, denied list, combat trusts, and flags.
    pub fn load_all_claims(&self) -> ClaimResult<Vec<Claim>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            r#"
            SELECT id, world, parent_id, group_id, claim_type, owner_uuid, owner_name, name,
                   bounds_json, inherit_parent, allow_all_neighbors, spawn_json,
                   real_estate_json, bluemap_color, expires_at, created_at, updated_at
            FROM claims
            ORDER BY id ASC
            "#,
        )?;
        let rows = stmt.query_map([], |r| {
            let bounds_json: String = r.get(8)?;
            let spawn_json: Option<String> = r.get(11)?;
            let re_json: String = r.get(12)?;
            let claim_type_s: String = r.get(4)?;
            Ok(Claim {
                id: r.get(0)?,
                world: r.get(1)?,
                parent_id: r.get(2)?,
                group_id: r.get(3)?,
                claim_type: ClaimType::from_db(&claim_type_s),
                owner_uuid: r.get(5)?,
                owner_name: r.get(6)?,
                name: r.get(7)?,
                bounds: serde_json::from_str::<ClaimBounds>(&bounds_json)
                    .unwrap_or_else(|_| ClaimBounds::rect_2d(0, 0, 0, 0)),
                inherit_parent: r.get::<_, i64>(9)? != 0,
                allow_all_neighbors: r.get::<_, i64>(10)? != 0,
                trusts: BTreeMap::new(),
                denied: BTreeSet::new(),
                pvp_trusted: BTreeSet::new(),
                pve_trusted: BTreeSet::new(),
                flags: BTreeMap::new(),
                spawn: spawn_json.and_then(|s| serde_json::from_str::<ClaimSpawn>(&s).ok()),
                real_estate: serde_json::from_str::<RealEstateState>(&re_json).unwrap_or_default(),
                bluemap_color: r.get(13)?,
                expires_at: r.get(14)?,
                created_at: r.get(15)?,
                updated_at: r.get(16)?,
            })
        })?;
        let mut by_id: BTreeMap<ClaimId, Claim> = BTreeMap::new();
        for row in rows {
            let c = row?;
            by_id.insert(c.id, c);
        }

        // Load trusts
        {
            let mut s = conn.prepare("SELECT claim_id, subject, level FROM claim_trusts")?;
            let iter = s.query_map([], |r| {
                Ok((
                    r.get::<_, ClaimId>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for item in iter {
                let (cid, subj, lvl_s) = item?;
                if let (Some(c), Some(lvl)) = (by_id.get_mut(&cid), TrustLevel::parse(&lvl_s)) {
                    c.trusts.insert(subj, lvl);
                }
            }
        }
        // Load denied
        {
            let mut s = conn.prepare("SELECT claim_id, subject FROM claim_denied")?;
            let iter = s.query_map([], |r| Ok((r.get::<_, ClaimId>(0)?, r.get::<_, String>(1)?)))?;
            for item in iter {
                let (cid, subj) = item?;
                if let Some(c) = by_id.get_mut(&cid) {
                    c.denied.insert(subj);
                }
            }
        }
        // Load combat trust
        {
            let mut s =
                conn.prepare("SELECT claim_id, kind, subject FROM claim_combat_trust")?;
            let iter = s.query_map([], |r| {
                Ok((
                    r.get::<_, ClaimId>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for item in iter {
                let (cid, kind, subj) = item?;
                if let Some(c) = by_id.get_mut(&cid) {
                    if kind == "pvp" {
                        c.pvp_trusted.insert(subj);
                    } else if kind == "pve" {
                        c.pve_trusted.insert(subj);
                    }
                }
            }
        }
        // Load flags
        {
            let mut s = conn.prepare("SELECT claim_id, flag, value FROM claim_flags")?;
            let iter = s.query_map([], |r| {
                Ok((
                    r.get::<_, ClaimId>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for item in iter {
                let (cid, flag, val) = item?;
                if let Some(c) = by_id.get_mut(&cid) {
                    c.flags.insert(flag, val);
                }
            }
        }
        Ok(by_id.into_values().collect())
    }

    /// Loads scoped flags (`server`, `world`, `type`, `group`).
    #[allow(clippy::type_complexity)]
    pub fn load_scoped_flags(
        &self,
    ) -> ClaimResult<(
        HashMap<String, HashMap<String, String>>,
        HashMap<String, HashMap<String, String>>,
        HashMap<String, HashMap<String, String>>,
        HashMap<String, String>,
    )> {
        let conn = self.conn.lock();
        let mut s =
            conn.prepare("SELECT scope_kind, scope_key, flag, value FROM scoped_flags")?;
        let mut groups: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut worlds: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut types: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut server: HashMap<String, String> = HashMap::new();
        let iter = s.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in iter {
            let (kind, key, flag, val) = row?;
            match kind.as_str() {
                "group" => {
                    groups.entry(key).or_default().insert(flag, val);
                }
                "world" => {
                    worlds
                        .entry(key.to_ascii_lowercase())
                        .or_default()
                        .insert(flag, val);
                }
                "type" => {
                    types
                        .entry(key.to_ascii_lowercase())
                        .or_default()
                        .insert(flag, val);
                }
                "server" => {
                    server.insert(flag, val);
                }
                _ => {}
            }
        }
        Ok((groups, worlds, types, server))
    }

    /// Sets or removes (`value == None`) a scoped flag (`server|world|type|group`).
    pub fn set_scoped_flag(
        &self,
        scope_kind: &str,
        scope_key: &str,
        flag: &str,
        value: Option<&str>,
    ) -> ClaimResult<()> {
        let conn = self.conn.lock();
        let key_norm = if scope_kind == "server" {
            "global".to_owned()
        } else {
            scope_key.to_ascii_lowercase()
        };
        match value {
            Some(v) => {
                conn.execute(
                    "INSERT OR REPLACE INTO scoped_flags(scope_kind, scope_key, flag, value) VALUES (?1,?2,?3,?4)",
                    params![scope_kind, key_norm, flag, v],
                )?;
            }
            None => {
                conn.execute(
                    "DELETE FROM scoped_flags WHERE scope_kind=?1 AND scope_key=?2 AND flag=?3",
                    params![scope_kind, key_norm, flag],
                )?;
            }
        }
        Ok(())
    }

    /// Bulk transfers all root claims belonging to `from_uuid` to `(to_uuid, to_name)`.
    pub fn transfer_all_claims(
        &self,
        from_uuid: &str,
        to_uuid: &str,
        to_name: &str,
    ) -> ClaimResult<usize> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp_millis();
        let n = conn.execute(
            "UPDATE claims SET owner_uuid=?2, owner_name=?3, updated_at=?4 WHERE LOWER(owner_uuid)=LOWER(?1) AND claim_type != 'admin'",
            params![from_uuid, to_uuid.to_ascii_lowercase(), to_name, now],
        )?;
        Ok(n)
    }

    /// Loads or initializes a player account.
    pub fn load_player(&self, uuid: &str) -> ClaimResult<Option<PlayerClaimAccount>> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                r#"
                SELECT uuid, last_name, accrued_blocks, bonus_blocks, last_seen_ms,
                       onboarding_seen, visualizer_enabled, visualizer_mode,
                       border_titles_enabled, enter_alerts_enabled, language,
                       auto_trust_enabled, auto_trust_json
                FROM player_accounts WHERE LOWER(uuid)=LOWER(?1)
                "#,
                [uuid],
                |r| {
                    let at_json: String = r.get(12)?;
                    let defaults: BTreeMap<String, TrustLevel> =
                        serde_json::from_str(&at_json).unwrap_or_default();
                    Ok(PlayerClaimAccount {
                        uuid: r.get(0)?,
                        last_name: r.get(1)?,
                        accrued_blocks: r.get(2)?,
                        bonus_blocks: r.get(3)?,
                        last_seen_ms: r.get(4)?,
                        onboarding_seen: r.get::<_, i64>(5)? != 0,
                        visualizer_enabled: r.get::<_, i64>(6)? != 0,
                        visualizer_mode: r.get(7)?,
                        border_titles_enabled: r.get::<_, i64>(8)? != 0,
                        enter_alerts_enabled: r.get::<_, i64>(9)? != 0,
                        language: r.get(10)?,
                        auto_trust_enabled: r.get::<_, i64>(11)? != 0,
                        auto_trust_defaults: defaults,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Finds a player UUID & canonical name by last known username (case-insensitive).
    pub fn find_player_by_name(&self, name: &str) -> ClaimResult<Option<(String, String)>> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT uuid, last_name FROM player_accounts WHERE last_name=?1 COLLATE NOCASE LIMIT 1",
                [name.trim()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(row)
    }

    /// Inserts or updates a player account.
    pub fn save_player(&self, acc: &PlayerClaimAccount) -> ClaimResult<()> {
        let conn = self.conn.lock();
        let at_json = serde_json::to_string(&acc.auto_trust_defaults)?;
        conn.execute(
            r#"
            INSERT OR REPLACE INTO player_accounts (
                uuid, last_name, accrued_blocks, bonus_blocks, last_seen_ms,
                onboarding_seen, visualizer_enabled, visualizer_mode,
                border_titles_enabled, enter_alerts_enabled, language,
                auto_trust_enabled, auto_trust_json
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
            "#,
            params![
                acc.uuid.to_ascii_lowercase(),
                acc.last_name,
                acc.accrued_blocks,
                acc.bonus_blocks,
                acc.last_seen_ms,
                i64::from(acc.onboarding_seen),
                i64::from(acc.visualizer_enabled),
                acc.visualizer_mode,
                i64::from(acc.border_titles_enabled),
                i64::from(acc.enter_alerts_enabled),
                acc.language,
                i64::from(acc.auto_trust_enabled),
                at_json,
            ],
        )?;
        Ok(())
    }

    /// Atomically transfers `amount` bonus/remaining claim blocks from `from_uuid` to `to_uuid`
    /// using checked arithmetic (`checked_sub` / `checked_add`) inside a single SQLite transaction.
    pub fn transfer_blocks_atomic(
        &self,
        from_uuid: &str,
        to_uuid: &str,
        amount: i64,
        from_used_blocks: i64,
        initial_blocks_default: i64,
    ) -> ClaimResult<(i64, i64)> {
        if amount <= 0 {
            return Err(ClaimError::InvalidGeometry("amount must be > 0".to_owned()));
        }
        let f_key = from_uuid.to_ascii_lowercase();
        let t_key = to_uuid.to_ascii_lowercase();
        if f_key == t_key {
            return Err(ClaimError::Denied("cannot transfer blocks to self".to_owned()));
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        let (f_acc, f_bon): (i64, i64) = tx
            .query_row(
                "SELECT accrued_blocks, bonus_blocks FROM player_accounts WHERE LOWER(uuid)=?1",
                [&f_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((initial_blocks_default, 0));
        let f_total = f_acc.checked_add(f_bon).ok_or(ClaimError::Overflow)?;
        let f_remaining = f_total.saturating_sub(from_used_blocks.max(0));
        if f_remaining < amount {
            return Err(ClaimError::InsufficientBlocks {
                need: amount,
                have: f_remaining,
            });
        }
        // Deduct from bonus first, then accrued.
        let (new_f_acc, new_f_bon) = if f_bon >= amount {
            (f_acc, f_bon.checked_sub(amount).ok_or(ClaimError::Overflow)?)
        } else {
            let rem = amount - f_bon;
            (f_acc.checked_sub(rem).ok_or(ClaimError::Overflow)?, 0)
        };

        let (t_acc, t_bon): (i64, i64) = tx
            .query_row(
                "SELECT accrued_blocks, bonus_blocks FROM player_accounts WHERE LOWER(uuid)=?1",
                [&t_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .unwrap_or((initial_blocks_default, 0));
        let new_t_bon = t_bon.checked_add(amount).ok_or(ClaimError::Overflow)?;

        tx.execute(
            "INSERT INTO player_accounts(uuid, accrued_blocks, bonus_blocks) VALUES (?1,?2,?3) \
             ON CONFLICT(uuid) DO UPDATE SET accrued_blocks=excluded.accrued_blocks, bonus_blocks=excluded.bonus_blocks",
            params![f_key, new_f_acc, new_f_bon],
        )?;
        tx.execute(
            "INSERT INTO player_accounts(uuid, accrued_blocks, bonus_blocks) VALUES (?1,?2,?3) \
             ON CONFLICT(uuid) DO UPDATE SET bonus_blocks=excluded.bonus_blocks",
            params![t_key, t_acc, new_t_bon],
        )?;
        tx.commit()?;
        Ok((new_f_acc + new_f_bon, t_acc + new_t_bon))
    }

    /// Appends a claim lifecycle audit record (`ClaimLog`).
    #[allow(clippy::too_many_arguments)]
    pub fn log_claim_action(
        &self,
        claim_id: ClaimId,
        world: &str,
        x: i32,
        y: i32,
        z: i32,
        actor_uuid: Option<&str>,
        actor_name: &str,
        action: &str,
        detail: &str,
    ) -> ClaimResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO claim_logs(claim_id, world, x, y, z, actor_uuid, actor_name, action, detail, created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                claim_id,
                world,
                x,
                y,
                z,
                actor_uuid,
                actor_name,
                action,
                detail,
                Utc::now().timestamp_millis()
            ],
        )?;
        Ok(())
    }

    /// Reads recent audit log rows for a claim id.
    pub fn query_logs_by_claim(&self, claim_id: ClaimId, limit: usize) -> ClaimResult<Vec<ClaimLogEntry>> {
        let conn = self.conn.lock();
        let mut s = conn.prepare(
            "SELECT id, claim_id, world, x, y, z, actor_uuid, actor_name, action, detail, created_at \
             FROM claim_logs WHERE claim_id=?1 ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = s.query_map(params![claim_id, limit as i64], map_log_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Reads recent audit log rows performed by a player name.
    pub fn query_logs_by_actor(&self, actor_name: &str, limit: usize) -> ClaimResult<Vec<ClaimLogEntry>> {
        let conn = self.conn.lock();
        let mut s = conn.prepare(
            "SELECT id, claim_id, world, x, y, z, actor_uuid, actor_name, action, detail, created_at \
             FROM claim_logs WHERE actor_name=?1 COLLATE NOCASE ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = s.query_map(params![actor_name, limit as i64], map_log_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Appends a shop transaction and prunes oldest rows beyond `max_entries`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_shop_tx(
        &self,
        player_uuid: &str,
        player_name: &str,
        tx_type: &str,
        quantity: i64,
        currency: &str,
        price: f64,
        max_entries: usize,
    ) -> ClaimResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO shop_tx(player_uuid, player_name, tx_type, quantity, currency, price, created_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                player_uuid.to_ascii_lowercase(),
                player_name,
                tx_type,
                quantity,
                currency,
                price,
                Utc::now().timestamp_millis()
            ],
        )?;
        if max_entries > 0 {
            conn.execute(
                "DELETE FROM shop_tx WHERE id NOT IN (SELECT id FROM shop_tx ORDER BY id DESC LIMIT ?1)",
                [max_entries as i64],
            )?;
        }
        Ok(())
    }

    /// Returns recent shop transaction rows for a player (or all if `player_uuid == None`).
    pub fn query_shop_tx(&self, player_uuid: Option<&str>, limit: usize) -> ClaimResult<Vec<ShopTxEntry>> {
        let conn = self.conn.lock();
        if let Some(u) = player_uuid {
            let mut s = conn.prepare(
                "SELECT id, player_uuid, player_name, tx_type, quantity, currency, price, created_at \
                 FROM shop_tx WHERE LOWER(player_uuid)=LOWER(?1) ORDER BY created_at DESC LIMIT ?2",
            )?;
            let rows = s.query_map(params![u, limit as i64], map_shop_row)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        } else {
            let mut s = conn.prepare(
                "SELECT id, player_uuid, player_name, tx_type, quantity, currency, price, created_at \
                 FROM shop_tx ORDER BY created_at DESC LIMIT ?1",
            )?;
            let rows = s.query_map(params![limit as i64], map_shop_row)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
        }
    }
}

fn write_claim_children(tx: &rusqlite::Transaction<'_>, claim_id: ClaimId, claim: &Claim) -> ClaimResult<()> {
    for (subj, lvl) in &claim.trusts {
        tx.execute(
            "INSERT INTO claim_trusts(claim_id, subject, level) VALUES (?1,?2,?3)",
            params![claim_id, subj.to_ascii_lowercase(), lvl.as_str()],
        )?;
    }
    for subj in &claim.denied {
        tx.execute(
            "INSERT INTO claim_denied(claim_id, subject) VALUES (?1,?2)",
            params![claim_id, subj.to_ascii_lowercase()],
        )?;
    }
    for subj in &claim.pvp_trusted {
        tx.execute(
            "INSERT INTO claim_combat_trust(claim_id, kind, subject) VALUES (?1,'pvp',?2)",
            params![claim_id, subj.to_ascii_lowercase()],
        )?;
    }
    for subj in &claim.pve_trusted {
        tx.execute(
            "INSERT INTO claim_combat_trust(claim_id, kind, subject) VALUES (?1,'pve',?2)",
            params![claim_id, subj.to_ascii_lowercase()],
        )?;
    }
    for (flag, val) in &claim.flags {
        tx.execute(
            "INSERT INTO claim_flags(claim_id, flag, value) VALUES (?1,?2,?3)",
            params![claim_id, flag.to_ascii_lowercase(), val],
        )?;
    }
    Ok(())
}

fn map_log_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ClaimLogEntry> {
    Ok(ClaimLogEntry {
        id: r.get(0)?,
        claim_id: r.get(1)?,
        world: r.get(2)?,
        x: r.get(3)?,
        y: r.get(4)?,
        z: r.get(5)?,
        actor_uuid: r.get(6)?,
        actor_name: r.get(7)?,
        action: r.get(8)?,
        detail: r.get(9)?,
        created_at: r.get(10)?,
    })
}

fn map_shop_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ShopTxEntry> {
    Ok(ShopTxEntry {
        id: r.get(0)?,
        player_uuid: r.get(1)?,
        player_name: r.get(2)?,
        tx_type: r.get(3)?,
        quantity: r.get(4)?,
        currency: r.get(5)?,
        price: r.get(6)?,
        created_at: r.get(7)?,
    })
}
