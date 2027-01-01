//! Central thread-safe `PermEngine` orchestrating lock-free `Arc<CompiledSnapshot>`,
//! SQLite WAL persistence, atomic ChangeSet apply with optimistic concurrency,
//! Web Editor session tokens, Ed25519 trusted keys, and audit/change notifications.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use dashmap::DashMap;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use parking_lot::{Mutex, RwLock};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use soulshale_plugin::abi::Uuid;
use tokio::sync::broadcast;

use crate::config::{PermCoreConfig, TempAddBehaviour};
use crate::eval::{CheckTrace, CompiledSnapshot, Tristate};
use crate::migrate::{self, ParityReport};
use crate::model::{
    ActionEntry, ContextSet, EditorKeyEntry, GroupRecord, Node, SnapshotData, TrackRecord,
    UserRecord, now_epoch_secs,
};
use crate::storage::Storage;

/// Actor metadata recorded in `luckperms_actions`.
#[derive(Clone, Debug)]
pub struct Actor {
    /// UUID string (`00000000-0000-0000-0000-000000000000` for console/system).
    pub uuid: String,
    /// Display name.
    pub name: String,
}

impl Actor {
    /// Console actor.
    pub fn console() -> Self {
        Self {
            uuid: "00000000-0000-0000-0000-000000000000".to_owned(),
            name: "Console".to_owned(),
        }
    }

    /// Web editor actor.
    pub fn web_editor(label: &str) -> Self {
        Self {
            uuid: "00000000-0000-0000-0000-000000000000".to_owned(),
            name: format!("WebEditor({label})"),
        }
    }

    /// Player actor.
    pub fn player(uuid: Uuid, name: impl Into<String>) -> Self {
        Self {
            uuid: format_abi_uuid(uuid),
            name: name.into(),
        }
    }
}

/// Target holder kind for mutations and service calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HolderKind {
    /// Player user (UUID or username).
    User,
    /// Group name.
    Group,
}

/// A single mutation operation submitted by the Web Editor or `/lp applyedits`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOperation {
    /// Add or replace a node on a user or group.
    SetNode {
        /// `"user"` or `"group"`.
        holder_type: HolderKind,
        /// UUID (for user) or lowercase group name.
        holder_id: String,
        /// Node to add/replace.
        node: Node,
    },
    /// Remove a matching node (key + contexts) from a user or group.
    RemoveNode {
        /// `"user"` or `"group"`.
        holder_type: HolderKind,
        /// UUID or group name.
        holder_id: String,
        /// Node key.
        key: String,
        /// Context set identifying the node.
        #[serde(default)]
        contexts: ContextSet,
    },
    /// Create an empty group if it doesn't exist.
    CreateGroup {
        /// Lowercase group name.
        name: String,
    },
    /// Delete a group and all its nodes.
    DeleteGroup {
        /// Lowercase group name.
        name: String,
    },
    /// Replace a track's ordered group list.
    SetTrack {
        /// Lowercase track name.
        name: String,
        /// Ordered groups.
        groups: Vec<String>,
    },
    /// Delete a track.
    DeleteTrack {
        /// Lowercase track name.
        name: String,
    },
    /// Update a user's stored primary group.
    SetPrimaryGroup {
        /// Player UUID.
        uuid: String,
        /// Primary group name.
        group: String,
    },
}

/// A batch of edits anchored to a specific database revision for optimistic concurrency.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChangeSet {
    /// Revision the editor loaded when crafting these edits.
    pub base_revision: u64,
    /// Ordered list of edit operations.
    pub operations: Vec<EditOperation>,
}

/// One human-readable diff row computed before applying a [`ChangeSet`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffEntry {
    /// `"add"`, `"remove"`, or `"modify"`.
    pub kind: String,
    /// Holder label (`"group:admin"`, `"user:<uuid>"`, `"track:staff"`).
    pub holder: String,
    /// Concise summary text.
    pub summary: String,
    /// Optional previous value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// Optional new value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// A staged Web Editor edit waiting for `/lp applyedits <code>`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StagedEdit {
    /// Short one-time apply code (e.g. `"A1B2-C3D4"`).
    pub code: String,
    /// Revision at stage time.
    pub base_revision: u64,
    /// Operations to apply.
    pub operations: Vec<EditOperation>,
    /// Precomputed diff rows.
    pub diff: Vec<DiffEntry>,
    /// Actor who opened the editor session.
    pub actor_name: String,
    /// Expiry Unix epoch seconds.
    pub expires_at: i64,
}

/// Active Web Editor session bound to a 256-bit CSPRNG token.
#[derive(Clone, Debug)]
pub struct EditorSession {
    /// Hex-encoded 32-byte (256-bit) CSPRNG secret token.
    pub token: String,
    /// Actor UUID string who minted the token.
    pub actor_uuid: String,
    /// Actor display name.
    pub actor_name: String,
    /// Optional filter passed to `/lp editor [filter]`.
    pub filter: Option<String>,
    /// Snapshot revision when the session was minted.
    pub base_revision: u64,
    /// Expiry Unix epoch seconds.
    pub expires_at: i64,
}

/// Broadcast event pushed to WebSocket subscribers and `groups_changed` listeners.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EngineEvent {
    /// Database revision advanced after a committed change.
    RevisionUpdated {
        /// New revision number.
        revision: u64,
        /// Optional holder label.
        holder: Option<String>,
        /// Optional audit summary.
        summary: String,
    },
    /// New action entry written to `luckperms_actions`.
    ActionLogged(ActionEntry),
    /// Live permission check event streamed to Web Editor Verbose subscribers.
    Verbose {
        /// Check timestamp in Unix epoch milliseconds.
        ts: i64,
        /// Subject username or UUID.
        target: String,
        /// Subject type (`"user"` or `"group"`).
        target_type: String,
        /// Permission node queried.
        node: String,
        /// Result (`"TRUE"`, `"FALSE"`, or `"UNDEFINED"`).
        result: String,
        /// Matched source holder (e.g. `"group:admin"` or `"user:..."`).
        origin: String,
        /// Matching processor label.
        processor: String,
        /// Multi-line inheritance trace text.
        trace: String,
    },
}

/// Callback invoked when groups/meta change so `soulshale.services::groups_changed` fires.
#[derive(Clone, Debug)]
pub enum ChangeNotify {
    /// A specific player's groups or meta changed.
    Player(Uuid),
    /// A specific group changed (empty string = global rebuild).
    Group(String),
}

type ChangeCallback = Arc<dyn Fn(ChangeNotify) + Send + Sync>;

/// Result of a bulkupdate command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BulkUpdateReport {
    /// Holders inspected.
    pub holders_modified: usize,
    /// Nodes modified or deleted.
    pub nodes_affected: usize,
}

/// Metadata registered by plugins via the `permcore.meta.v1` C-ABI service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredPermMeta {
    /// Permission node key (normalized lowercase).
    pub key: String,
    /// Vietnamese description.
    pub desc_vi: String,
    /// English description.
    pub desc_en: String,
    /// Associated command badge (e.g. `"/pc editor"`).
    pub command: String,
    /// Default value code (`0 = false`, `1 = true`, `2 = op`, `3 = not_op`).
    pub default_val: u32,
}

/// Central PermCore engine.
pub struct PermEngine {
    data_dir: PathBuf,
    config: RwLock<PermCoreConfig>,
    storage: Mutex<Storage>,
    /// Serializes all state mutations (`read snapshot -> validate -> DB write -> swap_snapshot -> rev bump`).
    write_lock: Mutex<()>,
    snapshot: RwLock<Arc<CompiledSnapshot>>,
    revision: AtomicU64,
    verbose_watchers: DashMap<String, Option<String>>,
    log_notify_muted: DashMap<String, bool>,
    online_players: DashMap<String, String>,
    registered_perms: DashMap<String, RegisteredPermMeta>,
    sessions: DashMap<String, EditorSession>,
    staged_edits: DashMap<String, StagedEdit>,
    trusted_keys: RwLock<Vec<EditorKeyEntry>>,
    events_tx: broadcast::Sender<EngineEvent>,
    change_cb: RwLock<Option<ChangeCallback>>,
    active_web_url: RwLock<Option<String>>,
}

impl std::fmt::Debug for PermEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PermEngine")
            .field("data_dir", &self.data_dir)
            .field("revision", &self.revision.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl PermEngine {
    /// Opens or initializes PermCore inside `data_dir`.
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        let cfg = PermCoreConfig::load_from_dir(data_dir)?;
        let db_path = data_dir.join("permcore.db");
        let storage = Storage::open(&db_path, cfg.auto_create_default_group)?;
        let raw = storage.load_snapshot()?;
        let initial_rev = storage.load_revision().unwrap_or(1);
        let compiled = Arc::new(CompiledSnapshot::compile(raw, &cfg, initial_rev));
        let keys = load_keystore(&data_dir.join(&cfg.web_editor.keystore_path))?;
        let (events_tx, _) = broadcast::channel(128);

        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            config: RwLock::new(cfg),
            storage: Mutex::new(storage),
            write_lock: Mutex::new(()),
            snapshot: RwLock::new(compiled),
            revision: AtomicU64::new(initial_rev),
            verbose_watchers: DashMap::new(),
            log_notify_muted: DashMap::new(),
            online_players: DashMap::new(),
            registered_perms: DashMap::new(),
            sessions: DashMap::new(),
            staged_edits: DashMap::new(),
            trusted_keys: RwLock::new(keys),
            events_tx,
            change_cb: RwLock::new(None),
            active_web_url: RwLock::new(None),
        })
    }

    /// Creates an in-memory engine (for unit & HTTP integration tests).
    #[cfg(test)]
    pub fn open_in_memory(data_dir: &Path, cfg: PermCoreConfig) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir).map_err(|e| format!("mkdir temp failed: {e}"))?;
        let storage = Storage::open_in_memory()?;
        let raw = storage.load_snapshot()?;
        let compiled = Arc::new(CompiledSnapshot::compile(raw, &cfg, 1));
        let (events_tx, _) = broadcast::channel(128);
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            config: RwLock::new(cfg),
            storage: Mutex::new(storage),
            write_lock: Mutex::new(()),
            snapshot: RwLock::new(compiled),
            revision: AtomicU64::new(1),
            verbose_watchers: DashMap::new(),
            log_notify_muted: DashMap::new(),
            online_players: DashMap::new(),
            registered_perms: DashMap::new(),
            sessions: DashMap::new(),
            staged_edits: DashMap::new(),
            trusted_keys: RwLock::new(Vec::new()),
            events_tx,
            change_cb: RwLock::new(None),
            active_web_url: RwLock::new(None),
        })
    }

    /// Records the live advertised Web Editor base URL after binding (e.g. `http://127.0.0.1:54321`).
    pub fn set_active_web_url(&self, url: String) {
        *self.active_web_url.write() = Some(url);
    }

    /// Returns the active advertised Web Editor base URL, falling back to `config.web_editor.public_url`.
    pub fn active_web_url(&self) -> String {
        if let Some(url) = self.active_web_url.read().clone() {
            return url;
        }
        let configured = self
            .config
            .read()
            .web_editor
            .public_url
            .trim()
            .trim_end_matches('/')
            .to_owned();
        if configured.is_empty() || configured.eq_ignore_ascii_case("auto") {
            "http://127.0.0.1:0".to_owned()
        } else {
            configured
        }
    }

    /// Returns the plugin data directory.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Returns a cloned copy of the active config.
    pub fn config(&self) -> PermCoreConfig {
        self.config.read().clone()
    }

    /// Returns the current immutable compiled snapshot (zero DB hits!).
    #[inline]
    pub fn snapshot(&self) -> Arc<CompiledSnapshot> {
        Arc::clone(&self.snapshot.read())
    }

    /// Current monotonic database revision.
    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Registers a callback invoked whenever groups/meta change.
    pub fn set_change_callback(&self, cb: impl Fn(ChangeNotify) + Send + Sync + 'static) {
        *self.change_cb.write() = Some(Arc::new(cb));
    }

    /// Subscribes to live engine events (used by Web Editor WebSockets).
    pub fn subscribe_events(&self) -> broadcast::Receiver<EngineEvent> {
        self.events_tx.subscribe()
    }

    /// Reloads `config.toml` and `contexts.json` from disk and recompiles snapshot.
    pub fn reload_config(&self) -> Result<(), String> {
        let cfg = PermCoreConfig::load_from_dir(&self.data_dir)?;
        let keys = load_keystore(&self.data_dir.join(&cfg.web_editor.keystore_path))?;
        let raw = self.snapshot().raw.clone();
        let rev = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        let compiled = Arc::new(CompiledSnapshot::compile(raw, &cfg, rev));
        *self.config.write() = cfg;
        *self.trusted_keys.write() = keys;
        *self.snapshot.write() = compiled;
        self.emit_change(ChangeNotify::Group(String::new()), rev, None, "reloadconfig");
        Ok(())
    }

    /// Re-reads the entire snapshot from SQLite WAL storage (`permcore.db`).
    pub fn sync_from_db(&self) -> Result<u64, String> {
        let _wguard = self.write_lock.lock();
        let raw = self.storage.lock().load_snapshot()?;
        let rev = self.swap_snapshot(raw);
        drop(_wguard);
        self.emit_change(ChangeNotify::Group(String::new()), rev, None, "sync");
        Ok(rev)
    }

    fn swap_snapshot(&self, raw: SnapshotData) -> u64 {
        let cfg = self.config.read().clone();
        let rev = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        if let Err(err) = self.storage.lock().save_revision(rev) {
            soulshale_plugin::warn!("permcore: failed to persist revision {rev}: {err}");
        }
        let compiled = Arc::new(CompiledSnapshot::compile(raw, &cfg, rev));
        *self.snapshot.write() = compiled;
        rev
    }

    fn emit_change(
        &self,
        notify: ChangeNotify,
        rev: u64,
        holder: Option<String>,
        summary: &str,
    ) {
        if let Some(cb) = self.change_cb.read().clone() {
            cb(notify);
        }
        let _ = self.events_tx.send(EngineEvent::RevisionUpdated {
            revision: rev,
            holder,
            summary: summary.to_owned(),
        });
    }

    fn log_action(
        &self,
        actor: &Actor,
        action_type: char,
        acted_uuid: &str,
        acted_name: &str,
        action: &str,
    ) {
        let entry = self.storage.lock().append_action(
            &actor.uuid,
            &actor.name,
            action_type,
            acted_uuid,
            acted_name,
            action,
        );
        if let Ok(entry) = entry {
            let _ = self.events_tx.send(EngineEvent::ActionLogged(entry));
        }
    }

    /// Records a player joining (updates online cache & `luckperms_players` table).
    pub fn on_player_join(&self, uuid: Uuid, username: &str) {
        let uuid_s = format_abi_uuid(uuid);
        let name_l = username.to_ascii_lowercase();
        self.online_players.insert(uuid_s.clone(), username.to_owned());

        let needs_rebuild = {
            let snap = self.snapshot();
            !snap
                .users
                .get(&uuid_s)
                .is_some_and(|u| u.username.eq_ignore_ascii_case(&name_l))
        };

        if let Err(e) = self.storage.lock().touch_player(&uuid_s, &name_l) {
            soulshale_plugin::warn!("permcore: failed to touch player {username}: {e}");
            return;
        }
        if needs_rebuild {
            let _wguard = self.write_lock.lock();
            let mut raw = self.snapshot().raw.clone();
            let entry = raw.users.entry(uuid_s.clone()).or_insert_with(|| UserRecord {
                uuid: uuid_s,
                username: name_l.clone(),
                primary_group: "default".to_owned(),
                nodes: Vec::new(),
            });
            if !entry.username.eq_ignore_ascii_case(&name_l) {
                entry.username = name_l;
                self.swap_snapshot(raw);
            }
        }
    }

    /// Records a player leaving.
    pub fn on_player_leave(&self, uuid: Uuid) {
        let uuid_s = format_abi_uuid(uuid);
        self.online_players.remove(&uuid_s);
        self.verbose_watchers.remove(&uuid_s);
        self.log_notify_muted.remove(&uuid_s);
    }

    /// Lists currently online players `(uuid, username)`.
    pub fn online_players(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .online_players
            .iter()
            .map(|e| (e.key().clone(), e.value().clone()))
            .collect();
        out.sort_by_key(|a| a.1.to_ascii_lowercase());
        out
    }

    /// Registers or updates dynamic permission metadata submitted via `permcore.meta.v1`.
    pub fn register_perm_meta(
        &self,
        key: &str,
        desc_vi: &str,
        desc_en: &str,
        command: &str,
        default_val: u32,
    ) {
        let norm = key.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return;
        }
        self.registered_perms.insert(
            norm.clone(),
            RegisteredPermMeta {
                key: norm,
                desc_vi: desc_vi.to_owned(),
                desc_en: desc_en.to_owned(),
                command: command.to_owned(),
                default_val,
            },
        );
    }

    /// Returns all dynamically registered permission metadata entries sorted by key.
    pub fn registered_permissions(&self) -> Vec<RegisteredPermMeta> {
        let mut out: Vec<RegisteredPermMeta> = self
            .registered_perms
            .iter()
            .map(|e| e.value().clone())
            .collect();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }

    /// Resolves a username or UUID string to `(uuid_lower, display_name)`.
    pub fn resolve_user(&self, name_or_uuid: &str) -> Option<(String, String)> {
        let trimmed = name_or_uuid.trim();
        let lower = trimmed.to_ascii_lowercase();
        let snap = self.snapshot();
        if let Some(uuid) = snap.resolve_user_uuid(&lower) {
            let name = snap
                .users
                .get(&uuid)
                .map(|u| u.username.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| uuid.clone());
            return Some((uuid, name));
        }
        // Check online players map
        for entry in &self.online_players {
            if entry.key().eq_ignore_ascii_case(&lower)
                || entry.value().eq_ignore_ascii_case(&lower)
            {
                return Some((entry.key().clone(), entry.value().clone()));
            }
        }
        // Accept raw valid UUID even if unseen yet
        if let Ok(parsed) = uuid::Uuid::parse_str(&lower) {
            let u = parsed.hyphenated().to_string();
            return Some((u.clone(), u));
        }
        None
    }

    /// Fast hot-path permission check with verbose dispatch.
    #[inline]
    pub fn check_permission(&self, uuid: Uuid, node: &str, ctx: &ContextSet) -> Tristate {
        let now = now_epoch_secs();
        let snap = self.snapshot();
        if self.verbose_watchers.is_empty() {
            return snap.check_user_abi_fast(uuid.hi, uuid.lo, node, ctx, now);
        }
        let uuid_s = format_abi_uuid(uuid);
        let trace = snap.check_user_verbose(&uuid_s, node, ctx, now);
        self.dispatch_verbose(&uuid_s, &trace);
        trace.result
    }

    /// Checks a permission while reading `context_usage` from the exact same `Arc<CompiledSnapshot>`.
    #[inline]
    pub fn check_permission_with_live_ctx(
        &self,
        uuid: Uuid,
        node: &str,
        build_ctx: impl FnOnce(crate::eval::ContextKeyUsage) -> ContextSet,
    ) -> Tristate {
        let now = now_epoch_secs();
        let snap = self.snapshot();
        let ctx = if snap.context_usage.any_dynamic() {
            build_ctx(snap.context_usage)
        } else {
            ContextSet(BTreeMap::new())
        };
        if self.verbose_watchers.is_empty() {
            return snap.check_user_abi_fast(uuid.hi, uuid.lo, node, &ctx, now);
        }
        let uuid_s = format_abi_uuid(uuid);
        let trace = snap.check_user_verbose(&uuid_s, node, &ctx, now);
        self.dispatch_verbose(&uuid_s, &trace);
        trace.result
    }

    /// Returns whether any rule in the active snapshot constrains `world`, `dimension`, or `gamemode`.
    #[inline]
    pub fn context_usage(&self) -> crate::eval::ContextKeyUsage {
        self.snapshot.read().context_usage
    }

    /// Verbose permission check returning full trace.
    pub fn check_permission_verbose(
        &self,
        uuid_str: &str,
        node: &str,
        ctx: &ContextSet,
    ) -> CheckTrace {
        self.snapshot()
            .check_user_verbose(uuid_str, node, ctx, now_epoch_secs())
    }

    fn dispatch_verbose(&self, subject_uuid: &str, trace: &CheckTrace) {
        if self.events_tx.receiver_count() > 0 {
            let target_name = self
                .online_players
                .get(&subject_uuid.to_ascii_lowercase())
                .map(|r| r.value().clone())
                .unwrap_or_else(|| short_uuid(subject_uuid).to_owned());
            let result = match trace.result {
                Tristate::True => "TRUE",
                Tristate::False => "FALSE",
                Tristate::Undefined => "UNDEFINED",
            }
            .to_owned();
            let origin = if trace.source.is_empty() {
                "server".to_owned()
            } else {
                trace.source.clone()
            };
            let processor = trace.matched_node.clone().unwrap_or_else(|| "check".to_owned());
            let trace_text = match &trace.matched_node {
                Some(m) => format!(
                    "{target_name} ({}) -> {m} = {result} [{origin}] ({}us)",
                    trace.queried_node, trace.duration_us
                ),
                None => format!(
                    "{target_name} ({}) -> {result} ({}us)",
                    trace.queried_node, trace.duration_us
                ),
            };
            let _ = self.events_tx.send(EngineEvent::Verbose {
                ts: now_epoch_secs() * 1000,
                target: target_name,
                target_type: "user".to_owned(),
                node: trace.queried_node.clone(),
                result,
                origin,
                processor,
                trace: trace_text,
            });
        }
        for watcher in &self.verbose_watchers {
            if let Some(filter) = watcher.value() {
                let f = filter.to_ascii_lowercase();
                if !trace.queried_node.contains(&f) && !subject_uuid.contains(&f) {
                    continue;
                }
            }
            if let Ok(watcher_uuid) = parse_abi_uuid(watcher.key()) {
                let color = match trace.result {
                    Tristate::True => "green",
                    Tristate::False => "red",
                    Tristate::Undefined => "gray",
                };
                let via = trace
                    .matched_node
                    .as_deref()
                    .map(|m| format!(" via {m} ({})", trace.source))
                    .unwrap_or_default();
                let msg = format!(
                    "<gray>[LP] <white>{}</white> check <aqua>{}</aqua> = <{color}>{:?}</{color}>{via} <dark_gray>({}us)</dark_gray>",
                    short_uuid(subject_uuid),
                    trace.queried_node,
                    trace.result,
                    trace.duration_us
                );
                let _ = soulshale_plugin::Player::new(watcher_uuid)
                    .send(soulshale_plugin::Text::mini(&msg));
            }
        }
    }

    /// Toggles verbose watching for an actor UUID string.
    pub fn set_verbose(&self, watcher_uuid: &str, enabled: bool, filter: Option<String>) {
        let key = watcher_uuid.to_ascii_lowercase();
        if enabled {
            self.verbose_watchers.insert(key, filter);
        } else {
            self.verbose_watchers.remove(&key);
        }
    }

    /// Toggles log notify mute for a player.
    pub fn set_log_notify(&self, player_uuid: &str, enabled: bool) {
        let key = player_uuid.to_ascii_lowercase();
        if enabled {
            self.log_notify_muted.remove(&key);
        } else {
            self.log_notify_muted.insert(key, true);
        }
    }

    /// Returns whether log notify is enabled for a player.
    pub fn log_notify_enabled(&self, player_uuid: &str) -> bool {
        !self
            .log_notify_muted
            .contains_key(&player_uuid.to_ascii_lowercase())
    }

    // ---- Holder mutations ----

    /// Adds/inspired by a node on a user or group atomically.
    pub fn set_node(
        &self,
        kind: HolderKind,
        holder_id: &str,
        node: Node,
        actor: &Actor,
    ) -> Result<(), String> {
        let id_l = holder_id.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let temp_mode = self.config.read().temporary_add_behaviour;
        let mut raw = self.snapshot().raw.clone();

        let (action_type, acted_uuid, acted_name, notify) = match kind {
            HolderKind::User => {
                let user = raw.users.entry(id_l.clone()).or_insert_with(|| UserRecord {
                    uuid: id_l.clone(),
                    username: String::new(),
                    primary_group: "default".to_owned(),
                    nodes: Vec::new(),
                });
                apply_node_insert(&mut user.nodes, node.clone(), temp_mode)?;
                self.storage.lock().save_user(user)?;
                let uname = if user.username.is_empty() {
                    id_l.clone()
                } else {
                    user.username.clone()
                };
                let cb = parse_abi_uuid(&id_l)
                    .map(ChangeNotify::Player)
                    .unwrap_or_else(|_| ChangeNotify::Group(String::new()));
                ('U', id_l.clone(), uname, cb)
            }
            HolderKind::Group => {
                let group = raw.groups.entry(id_l.clone()).or_insert_with(|| GroupRecord {
                    name: id_l.clone(),
                    nodes: Vec::new(),
                });
                apply_node_insert(&mut group.nodes, node.clone(), temp_mode)?;
                self.storage.lock().save_group(group)?;
                ('G', "null".to_owned(), id_l.clone(), ChangeNotify::Group(id_l.clone()))
            }
        };

        let rev = self.swap_snapshot(raw);
        let desc = format!(
            "permission set {} {} {}",
            node.key,
            node.value,
            node.contexts.display()
        );
        self.log_action(actor, action_type, &acted_uuid, &acted_name, &desc);
        self.emit_change(notify, rev, Some(format!("{kind:?}:{id_l}")), &desc);
        Ok(())
    }

    /// Removes a matching node (key + contexts) from a user or group. Returns whether removed.
    pub fn unset_node(
        &self,
        kind: HolderKind,
        holder_id: &str,
        key: &str,
        contexts: &ContextSet,
        actor: &Actor,
    ) -> Result<bool, String> {
        let id_l = holder_id.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();

        let (removed, action_type, acted_uuid, acted_name, notify) = match kind {
            HolderKind::User => {
                let Some(user) = raw.users.get_mut(&id_l) else {
                    return Ok(false);
                };
                if self.config.read().prevent_primary_group_removal
                    && let Some(g) = key.strip_prefix("group.")
                    && g.eq_ignore_ascii_case(&user.primary_group)
                {
                    return Err(format!(
                        "cannot remove user's primary group '{g}' (prevent-primary-group-removal = true)"
                    ));
                }
                let before = user.nodes.len();
                user.nodes.retain(|n| !n.matches_identity(key, contexts));
                let changed = user.nodes.len() != before;
                if changed {
                    self.storage.lock().save_user(user)?;
                }
                let uname = if user.username.is_empty() {
                    id_l.clone()
                } else {
                    user.username.clone()
                };
                let cb = parse_abi_uuid(&id_l)
                    .map(ChangeNotify::Player)
                    .unwrap_or_else(|_| ChangeNotify::Group(String::new()));
                (changed, 'U', id_l.clone(), uname, cb)
            }
            HolderKind::Group => {
                let Some(group) = raw.groups.get_mut(&id_l) else {
                    return Ok(false);
                };
                let before = group.nodes.len();
                group.nodes.retain(|n| !n.matches_identity(key, contexts));
                let changed = group.nodes.len() != before;
                if changed {
                    self.storage.lock().save_group(group)?;
                }
                (changed, 'G', "null".to_owned(), id_l.clone(), ChangeNotify::Group(id_l.clone()))
            }
        };

        if removed {
            let rev = self.swap_snapshot(raw);
            let desc = format!("permission unset {key} {}", contexts.display());
            self.log_action(actor, action_type, &acted_uuid, &acted_name, &desc);
            self.emit_change(notify, rev, Some(format!("{kind:?}:{id_l}")), &desc);
        }
        Ok(removed)
    }

    /// Clears all nodes (optionally filtered by context) on a user or group.
    pub fn clear_holder(
        &self,
        kind: HolderKind,
        holder_id: &str,
        ctx_filter: Option<&ContextSet>,
        actor: &Actor,
    ) -> Result<usize, String> {
        let id_l = holder_id.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        let (count, action_type, acted_uuid, acted_name, notify) = match kind {
            HolderKind::User => {
                let Some(user) = raw.users.get_mut(&id_l) else {
                    return Ok(0);
                };
                let before = user.nodes.len();
                if let Some(f) = ctx_filter {
                    user.nodes.retain(|n| &n.contexts != f);
                } else {
                    user.nodes.clear();
                }
                let removed = before - user.nodes.len();
                self.storage.lock().save_user(user)?;
                let uname = if user.username.is_empty() {
                    id_l.clone()
                } else {
                    user.username.clone()
                };
                let cb = parse_abi_uuid(&id_l)
                    .map(ChangeNotify::Player)
                    .unwrap_or_else(|_| ChangeNotify::Group(String::new()));
                (removed, 'U', id_l.clone(), uname, cb)
            }
            HolderKind::Group => {
                let Some(group) = raw.groups.get_mut(&id_l) else {
                    return Ok(0);
                };
                let before = group.nodes.len();
                if let Some(f) = ctx_filter {
                    group.nodes.retain(|n| &n.contexts != f);
                } else {
                    group.nodes.clear();
                }
                let removed = before - group.nodes.len();
                self.storage.lock().save_group(group)?;
                (removed, 'G', "null".to_owned(), id_l.clone(), ChangeNotify::Group(id_l.clone()))
            }
        };
        let rev = self.swap_snapshot(raw);
        let desc = format!("clear ({count} nodes)");
        self.log_action(actor, action_type, &acted_uuid, &acted_name, &desc);
        self.emit_change(notify, rev, Some(format!("{kind:?}:{id_l}")), &desc);
        Ok(count)
    }

    /// inspired by all parent groups of a user/group with a single parent (`parent set`).
    pub fn set_parent(
        &self,
        kind: HolderKind,
        holder_id: &str,
        group_name: &str,
        contexts: ContextSet,
        actor: &Actor,
    ) -> Result<(), String> {
        let id_l = holder_id.trim().to_ascii_lowercase();
        let g_l = group_name.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        let node = Node::with_meta(format!("group.{g_l}"), true, None, contexts.clone());

        let (action_type, acted_uuid, acted_name, notify) = match kind {
            HolderKind::User => {
                let user = raw.users.entry(id_l.clone()).or_insert_with(|| UserRecord {
                    uuid: id_l.clone(),
                    username: String::new(),
                    primary_group: g_l.clone(),
                    nodes: Vec::new(),
                });
                user.nodes
                    .retain(|n| !(n.key.starts_with("group.") && n.contexts == contexts));
                user.nodes.push(node);
                if contexts.is_empty() {
                    user.primary_group = g_l.clone();
                }
                self.storage.lock().save_user(user)?;
                let uname = if user.username.is_empty() {
                    id_l.clone()
                } else {
                    user.username.clone()
                };
                let cb = parse_abi_uuid(&id_l)
                    .map(ChangeNotify::Player)
                    .unwrap_or_else(|_| ChangeNotify::Group(String::new()));
                ('U', id_l.clone(), uname, cb)
            }
            HolderKind::Group => {
                let group = raw.groups.entry(id_l.clone()).or_insert_with(|| GroupRecord {
                    name: id_l.clone(),
                    nodes: Vec::new(),
                });
                group
                    .nodes
                    .retain(|n| !(n.key.starts_with("group.") && n.contexts == contexts));
                group.nodes.push(node);
                self.storage.lock().save_group(group)?;
                ('G', "null".to_owned(), id_l.clone(), ChangeNotify::Group(id_l.clone()))
            }
        };
        let rev = self.swap_snapshot(raw);
        let desc = format!("parent set {g_l} {}", contexts.display());
        self.log_action(actor, action_type, &acted_uuid, &acted_name, &desc);
        self.emit_change(notify, rev, Some(format!("{kind:?}:{id_l}")), &desc);
        Ok(())
    }

    /// Sets a user's stored primary group.
    pub fn set_user_primary_group(
        &self,
        uuid_str: &str,
        group_name: &str,
        actor: &Actor,
    ) -> Result<(), String> {
        let u_l = uuid_str.trim().to_ascii_lowercase();
        let g_l = group_name.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        let user = raw.users.entry(u_l.clone()).or_insert_with(|| UserRecord {
            uuid: u_l.clone(),
            username: String::new(),
            primary_group: g_l.clone(),
            nodes: Vec::new(),
        });
        user.primary_group = g_l.clone();
        if !user
            .nodes
            .iter()
            .any(|n| n.value && n.key == format!("group.{g_l}") && n.contexts.is_empty())
        {
            user.nodes.push(Node::new(format!("group.{g_l}"), true));
        }
        self.storage.lock().save_user(user)?;
        let uname = if user.username.is_empty() {
            u_l.clone()
        } else {
            user.username.clone()
        };
        let rev = self.swap_snapshot(raw);
        let desc = format!("parent setprimarygroup {g_l}");
        self.log_action(actor, 'U', &u_l, &uname, &desc);
        let cb = parse_abi_uuid(&u_l)
            .map(ChangeNotify::Player)
            .unwrap_or_else(|_| ChangeNotify::Group(String::new()));
        self.emit_change(cb, rev, Some(format!("user:{u_l}")), &desc);
        Ok(())
    }

    /// Clones all nodes from one holder to another of the same kind.
    pub fn clone_holder(
        &self,
        kind: HolderKind,
        from_id: &str,
        to_id: &str,
        actor: &Actor,
    ) -> Result<usize, String> {
        let from_l = from_id.trim().to_ascii_lowercase();
        let to_l = to_id.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        let count = match kind {
            HolderKind::User => {
                let nodes = raw
                    .users
                    .get(&from_l)
                    .ok_or_else(|| format!("source user '{from_l}' not found"))?
                    .nodes
                    .clone();
                let count = nodes.len();
                let target = raw.users.entry(to_l.clone()).or_insert_with(|| UserRecord {
                    uuid: to_l.clone(),
                    username: String::new(),
                    primary_group: "default".to_owned(),
                    nodes: Vec::new(),
                });
                target.nodes = nodes;
                self.storage.lock().save_user(target)?;
                self.log_action(actor, 'U', &to_l, &to_l, &format!("clone from {from_l}"));
                count
            }
            HolderKind::Group => {
                let nodes = raw
                    .groups
                    .get(&from_l)
                    .ok_or_else(|| format!("source group '{from_l}' not found"))?
                    .nodes
                    .clone();
                let count = nodes.len();
                let target = raw.groups.entry(to_l.clone()).or_insert_with(|| GroupRecord {
                    name: to_l.clone(),
                    nodes: Vec::new(),
                });
                target.nodes = nodes;
                self.storage.lock().save_group(target)?;
                self.log_action(actor, 'G', "null", &to_l, &format!("clone from {from_l}"));
                count
            }
        };
        let rev = self.swap_snapshot(raw);
        self.emit_change(
            ChangeNotify::Group(String::new()),
            rev,
            Some(format!("{kind:?}:{to_l}")),
            "clone",
        );
        Ok(count)
    }

    // ---- Groups ----

    /// Creates an empty group.
    pub fn create_group(&self, name: &str, actor: &Actor) -> Result<(), String> {
        let name_l = name.trim().to_ascii_lowercase();
        if name_l.is_empty() {
            return Err("group name cannot be empty".to_owned());
        }
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        if raw.groups.contains_key(&name_l) {
            return Err(format!("group '{name_l}' already exists"));
        }
        let g = GroupRecord {
            name: name_l.clone(),
            nodes: Vec::new(),
        };
        self.storage.lock().save_group(&g)?;
        raw.groups.insert(name_l.clone(), g);
        let rev = self.swap_snapshot(raw);
        self.log_action(actor, 'G', "null", &name_l, "creategroup");
        self.emit_change(ChangeNotify::Group(name_l), rev, None, "creategroup");
        Ok(())
    }

    /// Deletes a group.
    pub fn delete_group(&self, name: &str, actor: &Actor) -> Result<(), String> {
        let name_l = name.trim().to_ascii_lowercase();
        if name_l == "default" {
            return Err("cannot delete the 'default' group".to_owned());
        }
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        if raw.groups.remove(&name_l).is_none() {
            return Err(format!("group '{name_l}' does not exist"));
        }
        self.storage.lock().delete_group(&name_l)?;
        let rev = self.swap_snapshot(raw);
        self.log_action(actor, 'G', "null", &name_l, "deletegroup");
        self.emit_change(ChangeNotify::Group(name_l), rev, None, "deletegroup");
        Ok(())
    }

    /// Renames a group.
    pub fn rename_group(&self, old: &str, new: &str, actor: &Actor) -> Result<(), String> {
        let old_l = old.trim().to_ascii_lowercase();
        let new_l = new.trim().to_ascii_lowercase();
        if old_l == "default" {
            return Err("cannot rename the 'default' group".to_owned());
        }
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        if raw.groups.contains_key(&new_l) {
            return Err(format!("group '{new_l}' already exists"));
        }
        let mut g = raw
            .groups
            .remove(&old_l)
            .ok_or_else(|| format!("group '{old_l}' does not exist"))?;
        g.name = new_l.clone();
        raw.groups.insert(new_l.clone(), g);
        // Atomically replace snapshot in SQLite so a failure cannot delete the group.
        self.storage.lock().replace_snapshot(&raw)?;
        let rev = self.swap_snapshot(raw);
        drop(_wguard);
        self.log_action(actor, 'G', "null", &old_l, &format!("rename {new_l}"));
        self.emit_change(ChangeNotify::Group(String::new()), rev, None, "renamegroup");
        Ok(())
    }

    // ---- Tracks ----

    /// Creates an empty track.
    pub fn create_track(&self, name: &str, actor: &Actor) -> Result<(), String> {
        let name_l = name.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        if raw.tracks.contains_key(&name_l) {
            return Err(format!("track '{name_l}' already exists"));
        }
        let t = TrackRecord {
            name: name_l.clone(),
            groups: Vec::new(),
        };
        self.storage.lock().save_track(&t)?;
        raw.tracks.insert(name_l.clone(), t);
        let rev = self.swap_snapshot(raw);
        self.log_action(actor, 'T', "null", &name_l, "createtrack");
        self.emit_change(ChangeNotify::Group(String::new()), rev, None, "createtrack");
        Ok(())
    }

    /// Deletes a track.
    pub fn delete_track(&self, name: &str, actor: &Actor) -> Result<(), String> {
        let name_l = name.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        if raw.tracks.remove(&name_l).is_none() {
            return Err(format!("track '{name_l}' does not exist"));
        }
        self.storage.lock().delete_track(&name_l)?;
        let rev = self.swap_snapshot(raw);
        self.log_action(actor, 'T', "null", &name_l, "deletetrack");
        self.emit_change(ChangeNotify::Group(String::new()), rev, None, "deletetrack");
        Ok(())
    }

    /// Saves a modified track.
    pub fn save_track(&self, track: TrackRecord, actor: &Actor, desc: &str) -> Result<(), String> {
        let name_l = track.name.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        let normalized = TrackRecord {
            name: name_l.clone(),
            groups: track
                .groups
                .into_iter()
                .map(|g| g.to_ascii_lowercase())
                .collect(),
        };
        self.storage.lock().save_track(&normalized)?;
        raw.tracks.insert(name_l.clone(), normalized);
        let rev = self.swap_snapshot(raw);
        self.log_action(actor, 'T', "null", &name_l, desc);
        self.emit_change(ChangeNotify::Group(String::new()), rev, None, desc);
        Ok(())
    }

    /// Promotes a user along a track. Returns `(from_group, to_group)`.
    pub fn promote_user(
        &self,
        uuid_str: &str,
        track_name: &str,
        contexts: ContextSet,
        actor: &Actor,
    ) -> Result<(Option<String>, String), String> {
        let track_l = track_name.trim().to_ascii_lowercase();
        let u_l = uuid_str.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let snap = self.snapshot();
        let track = snap
            .tracks
            .get(&track_l)
            .ok_or_else(|| format!("track '{track_l}' not found"))?;
        if track.groups.is_empty() {
            return Err(format!("track '{track_l}' is empty"));
        }
        let user_groups: Vec<String> = snap
            .users
            .get(&u_l)
            .map(|_| snap.user_direct_groups(&u_l, &contexts, now_epoch_secs()))
            .unwrap_or_default();
        let current_idx = track
            .groups
            .iter()
            .rposition(|g| user_groups.iter().any(|ug| ug == g));
        let (from, next_idx) = match current_idx {
            None => (None, 0),
            Some(i) if i + 1 < track.groups.len() => (Some(track.groups[i].clone()), i + 1),
            Some(i) => {
                return Err(format!(
                    "user is already at the top of track '{track_l}' ({})",
                    track.groups[i]
                ));
            }
        };
        let to = track.groups[next_idx].clone();
        let temp_mode = self.config.read().temporary_add_behaviour;
        let mut raw = snap.raw.clone();
        let user = raw.users.entry(u_l.clone()).or_insert_with(|| UserRecord {
            uuid: u_l.clone(),
            username: String::new(),
            primary_group: "default".to_owned(),
            nodes: Vec::new(),
        });
        if let Some(ref f) = from {
            let rm_key = format!("group.{f}");
            user.nodes.retain(|n| !n.matches_identity(&rm_key, &contexts));
        }
        apply_node_insert(
            &mut user.nodes,
            Node::with_meta(format!("group.{to}"), true, None, contexts),
            temp_mode,
        )?;
        self.storage.lock().save_user(user)?;
        let uname = if user.username.is_empty() {
            u_l.clone()
        } else {
            user.username.clone()
        };
        let rev = self.swap_snapshot(raw);
        drop(_wguard);
        let desc = format!("promote {track_l} -> {to}");
        self.log_action(actor, 'U', &u_l, &uname, &desc);
        let cb = parse_abi_uuid(&u_l)
            .map(ChangeNotify::Player)
            .unwrap_or_else(|_| ChangeNotify::Group(String::new()));
        self.emit_change(cb, rev, Some(format!("user:{u_l}")), &desc);
        Ok((from, to))
    }

    /// Demotes a user along a track. Returns `(from_group, Option<to_group>)`.
    pub fn demote_user(
        &self,
        uuid_str: &str,
        track_name: &str,
        contexts: ContextSet,
        actor: &Actor,
    ) -> Result<(String, Option<String>), String> {
        let track_l = track_name.trim().to_ascii_lowercase();
        let u_l = uuid_str.trim().to_ascii_lowercase();
        let _wguard = self.write_lock.lock();
        let snap = self.snapshot();
        let track = snap
            .tracks
            .get(&track_l)
            .ok_or_else(|| format!("track '{track_l}' not found"))?;
        if track.groups.is_empty() {
            return Err(format!("track '{track_l}' is empty"));
        }
        let user_groups: Vec<String> = snap
            .users
            .get(&u_l)
            .map(|_| snap.user_direct_groups(&u_l, &contexts, now_epoch_secs()))
            .unwrap_or_default();
        let current_idx = track
            .groups
            .iter()
            .rposition(|g| user_groups.iter().any(|ug| ug == g))
            .ok_or_else(|| format!("user is not on any group of track '{track_l}'"))?;
        let from = track.groups[current_idx].clone();
        let to = (current_idx > 0).then(|| track.groups[current_idx - 1].clone());
        let temp_mode = self.config.read().temporary_add_behaviour;
        let mut raw = snap.raw.clone();
        let user = raw.users.entry(u_l.clone()).or_insert_with(|| UserRecord {
            uuid: u_l.clone(),
            username: String::new(),
            primary_group: "default".to_owned(),
            nodes: Vec::new(),
        });
        let rm_key = format!("group.{from}");
        user.nodes.retain(|n| !n.matches_identity(&rm_key, &contexts));
        if let Some(ref tg) = to {
            apply_node_insert(
                &mut user.nodes,
                Node::with_meta(format!("group.{tg}"), true, None, contexts),
                temp_mode,
            )?;
        }
        self.storage.lock().save_user(user)?;
        let uname = if user.username.is_empty() {
            u_l.clone()
        } else {
            user.username.clone()
        };
        let rev = self.swap_snapshot(raw);
        drop(_wguard);
        let desc = format!("demote {track_l} {} -> {}", from, to.as_deref().unwrap_or("none"));
        self.log_action(actor, 'U', &u_l, &uname, &desc);
        let cb = parse_abi_uuid(&u_l)
            .map(ChangeNotify::Player)
            .unwrap_or_else(|_| ChangeNotify::Group(String::new()));
        self.emit_change(cb, rev, Some(format!("user:{u_l}")), &desc);
        Ok((from, to))
    }

    // ---- Audit Log & Info ----

    /// Queries recent audit log entries.
    pub fn recent_actions(&self, limit: usize, page: usize) -> Result<Vec<ActionEntry>, String> {
        let offset = page.saturating_sub(1).saturating_mul(limit);
        self.storage.lock().recent_actions(limit, offset)
    }

    /// Queries audit log entries for a specific user/group/track.
    pub fn actions_for(
        &self,
        action_type: char,
        target: &str,
        limit: usize,
    ) -> Result<Vec<ActionEntry>, String> {
        self.storage.lock().actions_for(action_type, target, limit)
    }

    /// Returns `(players, user_perms, groups, group_perms, tracks, actions)` counts.
    pub fn table_counts(&self) -> Result<(usize, usize, usize, usize, usize, usize), String> {
        self.storage.lock().table_counts()
    }

    // ---- Bulk Update ----

    /// Executes a bulk update across users/groups/all matching exact `field_key`.
    pub fn bulk_update(
        &self,
        scope: &str,
        operation: &str,
        field_key: &str,
        value_arg: Option<&str>,
        actor: &Actor,
    ) -> Result<BulkUpdateReport, String> {
        let scope_l = scope.to_ascii_lowercase();
        let op_l = operation.to_ascii_lowercase();
        let key_l = field_key.to_ascii_lowercase();
        if op_l != "delete" && op_l != "update" {
            return Err(format!("unknown bulkupdate operation '{operation}' (use delete|update)"));
        }
        let _wguard = self.write_lock.lock();
        let mut raw = self.snapshot().raw.clone();
        let mut holders_modified = 0usize;
        let mut nodes_affected = 0usize;

        let apply_to_nodes = |nodes: &mut Vec<Node>, affected: &mut usize| -> bool {
            let mut changed = false;
            match op_l.as_str() {
                "delete" => {
                    let before = nodes.len();
                    if key_l.ends_with('*') {
                        let prefix = key_l.trim_end_matches('*');
                        nodes.retain(|n| !n.key.to_ascii_lowercase().starts_with(prefix));
                    } else {
                        nodes.retain(|n| !n.key.eq_ignore_ascii_case(&key_l));
                    }
                    let diff = before - nodes.len();
                    if diff > 0 {
                        *affected += diff;
                        changed = true;
                    }
                }
                "update" => {
                    let val = value_arg.unwrap_or("true");
                    let as_bool = match val.to_ascii_lowercase().as_str() {
                        "true" | "1" | "yes" => Some(true),
                        "false" | "0" | "no" => Some(false),
                        _ => None,
                    };
                    for n in nodes.iter_mut() {
                        if n.key.eq_ignore_ascii_case(&key_l) {
                            if let Some(b) = as_bool {
                                if n.value != b {
                                    n.value = b;
                                    *affected += 1;
                                    changed = true;
                                }
                            } else {
                                n.key = val.to_ascii_lowercase();
                                *affected += 1;
                                changed = true;
                            }
                        }
                    }
                }
                _ => {}
            }
            changed
        };

        if op_l != "delete" && op_l != "update" {
            return Err(format!("unknown bulkupdate operation '{operation}' (use delete|update)"));
        }

        if scope_l == "all" || scope_l == "users" {
            for user in raw.users.values_mut() {
                if apply_to_nodes(&mut user.nodes, &mut nodes_affected) {
                    holders_modified += 1;
                }
            }
        }
        if scope_l == "all" || scope_l == "groups" {
            for group in raw.groups.values_mut() {
                if apply_to_nodes(&mut group.nodes, &mut nodes_affected) {
                    holders_modified += 1;
                }
            }
        }

        if holders_modified > 0 {
            self.storage.lock().replace_snapshot(&raw)?;
            let rev = self.swap_snapshot(raw);
            let desc = format!(
                "bulkupdate {scope_l} {op_l} {key_l} ({holders_modified} holders, {nodes_affected} nodes)"
            );
            self.log_action(actor, 'G', "null", "bulkupdate", &desc);
            self.emit_change(ChangeNotify::Group(String::new()), rev, None, &desc);
        }
        Ok(BulkUpdateReport {
            holders_modified,
            nodes_affected,
        })
    }

    // ---- Import / Export ----

    /// Resolves a backup/export path and verifies it stays strictly inside `self.data_dir`.
    fn resolve_contained_path(&self, raw_spec: &str, must_exist: bool) -> Result<PathBuf, String> {
        let trimmed = raw_spec.trim();
        if trimmed.is_empty() {
            return Err("path cannot be empty".to_owned());
        }
        let base = self
            .data_dir
            .canonicalize()
            .unwrap_or_else(|_| self.data_dir.clone());
        let p = Path::new(trimmed);
        let candidate = if p.is_absolute() {
            p.to_path_buf()
        } else {
            base.join(p)
        };
        if must_exist {
            let canon = candidate
                .canonicalize()
                .map_err(|e| format!("source not found '{}': {e}", candidate.display()))?;
            if !canon.starts_with(&base) {
                return Err(format!(
                    "path traversal blocked: '{}' is outside '{}'",
                    canon.display(),
                    base.display()
                ));
            }
            return Ok(canon);
        }
        // Reject explicit parent traversals for non-existent target files/dirs.
        if candidate
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err("path traversal blocked: '..' is not permitted in export paths".to_owned());
        }
        let parent = candidate
            .parent()
            .ok_or_else(|| "invalid export path".to_owned())?;
        fs::create_dir_all(parent).map_err(|e| format!("mkdir export parent failed: {e}"))?;
        let canon_parent = parent
            .canonicalize()
            .map_err(|e| format!("canonicalize export parent failed: {e}"))?;
        if !canon_parent.starts_with(&base) {
            return Err(format!(
                "path traversal blocked: export target outside '{}'",
                base.display()
            ));
        }
        let fname = candidate
            .file_name()
            .ok_or_else(|| "invalid export filename".to_owned())?;
        Ok(canon_parent.join(fname))
    }

    /// Exports current snapshot to `.json.gz`, `.json`, or YAML directory (`yaml:<dir>`).
    pub fn export_to(&self, spec: &str, generated_by: &str) -> Result<ParityReport, String> {
        let snap = self.snapshot().raw.clone();
        if let Some(dir) = spec.strip_prefix("yaml:") {
            let target = self.resolve_contained_path(dir, false)?;
            migrate::export_yaml_dir(&snap, &target)
        } else {
            let target = self.resolve_contained_path(spec, false)?;
            migrate::export_json_file(&snap, &target, generated_by)
        }
    }

    /// Imports from `.json.gz`, `.json`, `.db`, or YAML directory with optional `dry_run`.
    pub fn import_from(
        &self,
        spec: &str,
        dry_run: bool,
        actor: &Actor,
    ) -> Result<ParityReport, String> {
        let source = self.resolve_contained_path(spec, true)?;
        let (fmt, imported) = migrate::load_from_path(&source)?;
        let report = ParityReport::from_snapshot(&fmt, dry_run, &imported);
        if !dry_run {
            let _wguard = self.write_lock.lock();
            self.storage.lock().replace_snapshot(&imported)?;
            let rev = self.swap_snapshot(imported);
            drop(_wguard);
            let desc = format!(
                "import {fmt} u={} g={} t={} n={} sha={}",
                report.users,
                report.groups,
                report.tracks,
                report.nodes,
                &report.sha256[..12.min(report.sha256.len())]
            );
            self.log_action(actor, 'G', "null", "import", &desc);
            self.emit_change(ChangeNotify::Group(String::new()), rev, None, &desc);
        }
        Ok(report)
    }

    // ---- Web Editor Sessions, Diff Staging & Ed25519 Trust ----

    /// Mints a 256-bit CSPRNG Web Editor session token bound to `actor` and current revision.
    pub fn create_editor_session(&self, actor: &Actor, filter: Option<String>) -> EditorSession {
        self.prune_expired_editor_state();
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let token = hex::encode(bytes);
        let ttl = self.config.read().web_editor.token_ttl_seconds as i64;
        let session = EditorSession {
            token: token.clone(),
            actor_uuid: actor.uuid.clone(),
            actor_name: actor.name.clone(),
            filter,
            base_revision: self.revision(),
            expires_at: now_epoch_secs() + ttl.max(60),
        };
        self.sessions.insert(token, session.clone());
        session
    }

    /// Validates an editor session token (checks existence and TTL).
    pub fn validate_session(&self, token: &str) -> Option<EditorSession> {
        let now = now_epoch_secs();
        let sess = self.sessions.get(token)?.clone();
        if now >= sess.expires_at {
            self.sessions.remove(token);
            return None;
        }
        Some(sess)
    }

    /// Computes structured diff entries for a [`ChangeSet`] against the current snapshot.
    pub fn compute_diff(&self, operations: &[EditOperation]) -> Vec<DiffEntry> {
        let snap = self.snapshot();
        let raw = &snap.raw;
        let mut diffs = Vec::new();
        for op in operations {
            match op {
                EditOperation::SetNode {
                    holder_type,
                    holder_id,
                    node,
                } => {
                    let id_l = holder_id.to_ascii_lowercase();
                    let label = format!("{holder_type:?}:{id_l}").to_ascii_lowercase();
                    let existing = match holder_type {
                        HolderKind::User => raw
                            .users
                            .get(&id_l)
                            .and_then(|u| u.nodes.iter().find(|n| n.matches_identity(&node.key, &node.contexts))),
                        HolderKind::Group => raw
                            .groups
                            .get(&id_l)
                            .and_then(|g| g.nodes.iter().find(|n| n.matches_identity(&node.key, &node.contexts))),
                    };
                    let after_s = format_node_brief(node);
                    if let Some(prev) = existing {
                        diffs.push(DiffEntry {
                            kind: "modify".to_owned(),
                            holder: label,
                            summary: node.key.clone(),
                            before: Some(format_node_brief(prev)),
                            after: Some(after_s),
                        });
                    } else {
                        diffs.push(DiffEntry {
                            kind: "add".to_owned(),
                            holder: label,
                            summary: node.key.clone(),
                            before: None,
                            after: Some(after_s),
                        });
                    }
                }
                EditOperation::RemoveNode {
                    holder_type,
                    holder_id,
                    key,
                    contexts,
                } => {
                    let id_l = holder_id.to_ascii_lowercase();
                    diffs.push(DiffEntry {
                        kind: "remove".to_owned(),
                        holder: format!("{holder_type:?}:{id_l}").to_ascii_lowercase(),
                        summary: key.clone(),
                        before: Some(format!("{key} ({})", contexts.display())),
                        after: None,
                    });
                }
                EditOperation::CreateGroup { name } => diffs.push(DiffEntry {
                    kind: "add".to_owned(),
                    holder: format!("group:{}", name.to_ascii_lowercase()),
                    summary: "create group".to_owned(),
                    before: None,
                    after: Some(name.to_ascii_lowercase()),
                }),
                EditOperation::DeleteGroup { name } => diffs.push(DiffEntry {
                    kind: "remove".to_owned(),
                    holder: format!("group:{}", name.to_ascii_lowercase()),
                    summary: "delete group".to_owned(),
                    before: Some(name.to_ascii_lowercase()),
                    after: None,
                }),
                EditOperation::SetTrack { name, groups } => diffs.push(DiffEntry {
                    kind: "modify".to_owned(),
                    holder: format!("track:{}", name.to_ascii_lowercase()),
                    summary: "update track".to_owned(),
                    before: raw
                        .tracks
                        .get(&name.to_ascii_lowercase())
                        .map(|t| t.groups.join(" -> ")),
                    after: Some(groups.join(" -> ")),
                }),
                EditOperation::DeleteTrack { name } => diffs.push(DiffEntry {
                    kind: "remove".to_owned(),
                    holder: format!("track:{}", name.to_ascii_lowercase()),
                    summary: "delete track".to_owned(),
                    before: Some(name.to_ascii_lowercase()),
                    after: None,
                }),
                EditOperation::SetPrimaryGroup { uuid, group } => diffs.push(DiffEntry {
                    kind: "modify".to_owned(),
                    holder: format!("user:{}", uuid.to_ascii_lowercase()),
                    summary: "primary-group".to_owned(),
                    before: raw
                        .users
                        .get(&uuid.to_ascii_lowercase())
                        .map(|u| u.primary_group.clone()),
                    after: Some(group.to_ascii_lowercase()),
                }),
            }
        }
        diffs
    }

    /// Stages a [`ChangeSet`] from the Web Editor and returns a one-time `/lp applyedits <code>`.
    pub fn stage_changeset(&self, cs: ChangeSet, actor_name: &str) -> Result<StagedEdit, String> {
        self.prune_expired_editor_state();
        let current_rev = self.revision();
        if cs.base_revision != current_rev {
            return Err(format!(
                "optimistic concurrency conflict: editor base_revision={} but server revision={current_rev}; reload editor before saving",
                cs.base_revision
            ));
        }
        if cs.operations.is_empty() {
            return Err("no edits to stage".to_owned());
        }
        let diff = self.compute_diff(&cs.operations);
        let code = generate_apply_code();
        let ttl = self.config.read().web_editor.token_ttl_seconds as i64;
        let staged = StagedEdit {
            code: code.clone(),
            base_revision: cs.base_revision,
            operations: cs.operations,
            diff,
            actor_name: actor_name.to_owned(),
            expires_at: now_epoch_secs() + ttl.max(60),
        };
        self.staged_edits.insert(code, staged.clone());
        Ok(staged)
    }

    /// Applies a staged edit code atomically inside a SQLite transaction.
    pub fn apply_staged_edit(&self, code: &str, actor: &Actor) -> Result<usize, String> {
        let key = code.trim().to_ascii_uppercase();
        let (_, staged) = self
            .staged_edits
            .remove(&key)
            .ok_or_else(|| format!("apply code '{key}' not found or already used"))?;
        if now_epoch_secs() >= staged.expires_at {
            return Err(format!("apply code '{key}' has expired"));
        }
        self.apply_changeset_atomic(
            &ChangeSet {
                base_revision: staged.base_revision,
                operations: staged.operations,
            },
            actor,
        )
    }

    /// Applies a [`ChangeSet`] atomically with strict optimistic concurrency checking.
    pub fn apply_changeset_atomic(&self, cs: &ChangeSet, actor: &Actor) -> Result<usize, String> {
        let _wguard = self.write_lock.lock();
        let current_rev = self.revision();
        if cs.base_revision != current_rev {
            return Err(format!(
                "optimistic concurrency conflict: base_revision={} != server revision={current_rev}",
                cs.base_revision
            ));
        }
        let mut raw = self.snapshot().raw.clone();
        let temp_mode = self.config.read().temporary_add_behaviour;
        let mut applied = 0usize;

        for op in &cs.operations {
            match op {
                EditOperation::SetNode {
                    holder_type,
                    holder_id,
                    node,
                } => {
                    let id_l = holder_id.trim().to_ascii_lowercase();
                    match holder_type {
                        HolderKind::User => {
                            let u = raw.users.entry(id_l.clone()).or_insert_with(|| UserRecord {
                                uuid: id_l,
                                username: String::new(),
                                primary_group: "default".to_owned(),
                                nodes: Vec::new(),
                            });
                            apply_node_insert(&mut u.nodes, node.clone(), temp_mode)?;
                        }
                        HolderKind::Group => {
                            let g = raw.groups.entry(id_l.clone()).or_insert_with(|| GroupRecord {
                                name: id_l,
                                nodes: Vec::new(),
                            });
                            apply_node_insert(&mut g.nodes, node.clone(), temp_mode)?;
                        }
                    }
                    applied += 1;
                }
                EditOperation::RemoveNode {
                    holder_type,
                    holder_id,
                    key,
                    contexts,
                } => {
                    let id_l = holder_id.trim().to_ascii_lowercase();
                    match holder_type {
                        HolderKind::User => {
                            if let Some(u) = raw.users.get_mut(&id_l) {
                                u.nodes.retain(|n| !n.matches_identity(key, contexts));
                            }
                        }
                        HolderKind::Group => {
                            if let Some(g) = raw.groups.get_mut(&id_l) {
                                g.nodes.retain(|n| !n.matches_identity(key, contexts));
                            }
                        }
                    }
                    applied += 1;
                }
                EditOperation::CreateGroup { name } => {
                    let n = name.trim().to_ascii_lowercase();
                    raw.groups.entry(n.clone()).or_insert_with(|| GroupRecord {
                        name: n,
                        nodes: Vec::new(),
                    });
                    applied += 1;
                }
                EditOperation::DeleteGroup { name } => {
                    let n = name.trim().to_ascii_lowercase();
                    if n == "default" {
                        return Err("cannot delete 'default' group".to_owned());
                    }
                    raw.groups.remove(&n);
                    applied += 1;
                }
                EditOperation::SetTrack { name, groups } => {
                    let n = name.trim().to_ascii_lowercase();
                    raw.tracks.insert(
                        n.clone(),
                        TrackRecord {
                            name: n,
                            groups: groups.iter().map(|g| g.to_ascii_lowercase()).collect(),
                        },
                    );
                    applied += 1;
                }
                EditOperation::DeleteTrack { name } => {
                    raw.tracks.remove(&name.trim().to_ascii_lowercase());
                    applied += 1;
                }
                EditOperation::SetPrimaryGroup { uuid, group } => {
                    let u_l = uuid.trim().to_ascii_lowercase();
                    let g_l = group.trim().to_ascii_lowercase();
                    let u = raw.users.entry(u_l.clone()).or_insert_with(|| UserRecord {
                        uuid: u_l,
                        username: String::new(),
                        primary_group: g_l.clone(),
                        nodes: Vec::new(),
                    });
                    u.primary_group = g_l;
                    applied += 1;
                }
            }
        }

        // Persist full snapshot atomically inside a single SQLite WAL transaction.
        {
            let mut st = self.storage.lock();
            st.replace_snapshot(&raw)?;
            let _ = st.append_action(
                &actor.uuid,
                &actor.name,
                'G',
                "null",
                "webeditor",
                &format!("applyedits ({applied} operations)"),
            );
        }
        let rev = self.swap_snapshot(raw);
        self.emit_change(
            ChangeNotify::Group(String::new()),
            rev,
            None,
            &format!("applyedits ({applied} ops)"),
        );
        Ok(applied)
    }

    /// Registers a trusted Ed25519 public key in `editor-keystore.json` (`/lp trusteditor`).
    pub fn trust_editor_key(
        &self,
        key_id: &str,
        public_key_b64: &str,
        label: &str,
    ) -> Result<EditorKeyEntry, String> {
        let key_bytes = BASE64_STD
            .decode(public_key_b64.trim())
            .map_err(|e| format!("invalid base64 public key: {e}"))?;
        let arr: [u8; 32] = key_bytes
            .try_into()
            .map_err(|_| "Ed25519 public key must be exactly 32 bytes".to_owned())?;
        VerifyingKey::from_bytes(&arr)
            .map_err(|e| format!("invalid Ed25519 public key: {e}"))?;

        let entry = EditorKeyEntry {
            key_id: key_id.trim().to_owned(),
            public_key_b64: public_key_b64.trim().to_owned(),
            label: label.trim().to_owned(),
            added_at: now_epoch_secs(),
        };
        let mut keys = self.trusted_keys.write();
        keys.retain(|k| k.key_id != entry.key_id);
        keys.push(entry.clone());
        let path = self
            .data_dir
            .join(&self.config.read().web_editor.keystore_path);
        save_keystore(&path, &keys)?;
        Ok(entry)
    }

    /// Returns trusted Ed25519 key entries.
    pub fn trusted_keys(&self) -> Vec<EditorKeyEntry> {
        self.trusted_keys.read().clone()
    }

    /// Verifies an Ed25519 signature over `payload_bytes` using a trusted `key_id`.
    pub fn verify_editor_signature(
        &self,
        key_id: &str,
        payload_bytes: &[u8],
        signature_b64: &str,
    ) -> Result<EditorKeyEntry, String> {
        let entry = self
            .trusted_keys
            .read()
            .iter()
            .find(|k| k.key_id == key_id)
            .cloned()
            .ok_or_else(|| format!("untrusted editor key id '{key_id}'"))?;
        let pk_bytes: [u8; 32] = BASE64_STD
            .decode(&entry.public_key_b64)
            .map_err(|e| format!("corrupt stored public key: {e}"))?
            .try_into()
            .map_err(|_| "corrupt stored public key length".to_owned())?;
        let vk = VerifyingKey::from_bytes(&pk_bytes)
            .map_err(|e| format!("invalid stored verifying key: {e}"))?;
        let sig_bytes: [u8; 64] = BASE64_STD
            .decode(signature_b64.trim())
            .map_err(|e| format!("invalid base64 signature: {e}"))?
            .try_into()
            .map_err(|_| "Ed25519 signature must be exactly 64 bytes".to_owned())?;
        let sig = Signature::from_bytes(&sig_bytes);
        vk.verify(payload_bytes, &sig)
            .map_err(|_| "Ed25519 signature verification failed".to_owned())?;
        Ok(entry)
    }

    fn prune_expired_editor_state(&self) {
        let now = now_epoch_secs();
        self.sessions.retain(|_, s| s.expires_at > now);
        self.staged_edits.retain(|_, s| s.expires_at > now);
    }
}

/// Inserts a node honoring `temporary-add-behaviour`.
fn apply_node_insert(
    nodes: &mut Vec<Node>,
    incoming: Node,
    temp_mode: TempAddBehaviour,
) -> Result<(), String> {
    if let Some(existing) = nodes
        .iter_mut()
        .find(|n| n.matches_identity(&incoming.key, &incoming.contexts))
    {
        if incoming.expiry.is_some() && existing.expiry.is_some() {
            match temp_mode {
                TempAddBehaviour::Deny => {
                    return Err(format!(
                        "node '{}' already exists temporarily (temporary-add-behaviour = deny)",
                        incoming.key
                    ));
                }
                TempAddBehaviour::Accumulate => {
                    let now = now_epoch_secs();
                    let cur_exp = existing.expiry.unwrap_or(now).max(now);
                    let add_secs = incoming.expiry.unwrap_or(now).saturating_sub(now);
                    existing.expiry = Some(cur_exp.saturating_add(add_secs));
                    existing.value = incoming.value;
                    return Ok(());
                }
                TempAddBehaviour::Replace => {
                    *existing = incoming;
                    return Ok(());
                }
            }
        }
        *existing = incoming;
    } else {
        nodes.push(incoming);
    }
    Ok(())
}

fn format_node_brief(n: &Node) -> String {
    let exp = n.expiry.map(|e| format!(" exp={e}")).unwrap_or_default();
    let ctx = if n.contexts.is_empty() {
        String::new()
    } else {
        format!(" [{}]", n.contexts.display())
    };
    format!("{}={}{exp}{ctx}", n.key, n.value)
}

fn generate_apply_code() -> String {
    let mut b = [0u8; 4];
    rand::rng().fill_bytes(&mut b);
    let h = hex::encode_upper(b);
    format!("{}-{}", &h[0..4], &h[4..8])
}

/// Formats a Soulshale ABI UUID into lowercase hyphenated RFC 4122 form.
pub fn format_abi_uuid(u: Uuid) -> String {
    let bytes = abi_support::ffi::uuid_to_bytes(u);
    uuid::Uuid::from_bytes(bytes).hyphenated().to_string()
}

/// Parses a hyphenated or simple UUID string into a Soulshale ABI UUID.
pub fn parse_abi_uuid(s: &str) -> Result<Uuid, String> {
    let parsed = uuid::Uuid::parse_str(s.trim()).map_err(|e| format!("invalid UUID '{s}': {e}"))?;
    Ok(abi_support::ffi::uuid_from_bytes(*parsed.as_bytes()))
}

fn short_uuid(s: &str) -> &str {
    if s.len() > 8 { &s[..8] } else { s }
}

fn load_keystore(path: &Path) -> Result<Vec<EditorKeyEntry>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read keystore {}: {e}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("invalid keystore {}: {e}", path.display()))
}

fn save_keystore(path: &Path, keys: &[EditorKeyEntry]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(keys)
        .map_err(|e| format!("serialize keystore failed: {e}"))?;
    abi_support::write_atomic_str(path, &json)
        .map_err(|e| format!("write keystore failed: {e}"))
}

// Unused helper kept out of public API warning path.
#[allow(dead_code)]
fn _assert_map_used(_: BTreeMap<String, String>) {}
