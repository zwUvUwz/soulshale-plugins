//! Soulshale ABI integration:
//! 1. `Slots::permissions` & `permissions_with_location`
//! 2. `soulshale.services::GroupsSpec` (`list`, `value`, `groups_changed`)
//! 3. `soulshale.services` `luckperms` placeholders (`%luckperms_*%`)
//! 4. Versioned C-ABI service `permcore.v1` via `abi_support::service::provide`

use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status, read_opt_str, read_str, write_out, write_str_buf};
use abi_support::perms::PermCoreMetaServiceV1;
use abi_support::service::{SERVICE_PERMCORE_V1, ServiceHeader, ServiceTable};
use soulshale_plugin::abi::{self, Location, Status, Str, StrBuf, Uuid, status};
use soulshale_plugin::services::{self, GroupValue, GroupsProvider, Holder, ServicePriority};
use soulshale_plugin::slots::Permission;
use soulshale_plugin::{Player, World};

use crate::engine::{Actor, ChangeNotify, HolderKind, PermEngine, format_abi_uuid};
use crate::eval::Tristate;
use crate::model::{ContextSet, Node, format_duration_secs, now_epoch_secs};

/// Global static engine reference shared with `extern "C"` callbacks in `permcore.v1`.
static ENGINE_REF: OnceLock<Arc<PermEngine>> = OnceLock::new();

/// Versioned `#[repr(C)]` service table registered under `"permcore.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct PermCoreServiceV1 {
    /// Leading version/size header (offset 0).
    pub header: ServiceHeader,
    /// Evaluates a permission node for `player` with optional JSON `contexts`.
    /// Writes `0=DENY`, `1=ALLOW`, `2=UNDEFINED` to `out_result`.
    pub check_permission: unsafe extern "C" fn(
        player: Uuid,
        node: Str,
        contexts_json: Str,
        out_result: *mut u32,
    ) -> Status,
    /// Writes the player's primary group name into `out_buf`.
    pub get_primary_group:
        unsafe extern "C" fn(player: Uuid, contexts_json: Str, out_buf: *mut StrBuf) -> Status,
    /// Writes the player's highest-priority prefix into `out_buf`.
    pub get_prefix:
        unsafe extern "C" fn(player: Uuid, contexts_json: Str, out_buf: *mut StrBuf) -> Status,
    /// Writes the player's highest-priority suffix into `out_buf`.
    pub get_suffix:
        unsafe extern "C" fn(player: Uuid, contexts_json: Str, out_buf: *mut StrBuf) -> Status,
    /// Writes a meta value by `key` into `out_buf`.
    pub get_meta: unsafe extern "C" fn(
        player: Uuid,
        key: Str,
        contexts_json: Str,
        out_buf: *mut StrBuf,
    ) -> Status,
    /// Writes comma-separated effective group names into `out_buf`.
    pub list_groups:
        unsafe extern "C" fn(player: Uuid, contexts_json: Str, out_buf: *mut StrBuf) -> Status,
    /// Sets/replaces a node on a user (`target_kind=0`) or group (`target_kind=1`).
    pub set_node: unsafe extern "C" fn(
        target_kind: u32,
        target_id: Str,
        node_key: Str,
        value: u32,
        expiry_epoch: i64,
        contexts_json: Str,
        actor_name: Str,
    ) -> Status,
    /// Unsets a node on a user (`target_kind=0`) or group (`target_kind=1`).
    pub unset_node: unsafe extern "C" fn(
        target_kind: u32,
        target_id: Str,
        node_key: Str,
        contexts_json: Str,
        actor_name: Str,
    ) -> Status,
    /// Returns the current monotonic database revision.
    pub revision: extern "C" fn() -> u64,
}

// SAFETY: `#[repr(C)]`, `ServiceHeader` at offset 0, version=1, all fields are ABI-safe fn ptrs.
unsafe impl ServiceTable for PermCoreServiceV1 {
    const NAME: &'static str = SERVICE_PERMCORE_V1;
    const VERSION: u32 = 1;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static SERVICE_V1: PermCoreServiceV1 = PermCoreServiceV1 {
    header: ServiceHeader::for_table::<PermCoreServiceV1>(1),
    check_permission: svc_check_permission,
    get_primary_group: svc_get_primary_group,
    get_prefix: svc_get_prefix,
    get_suffix: svc_get_suffix,
    get_meta: svc_get_meta,
    list_groups: svc_list_groups,
    set_node: svc_set_node,
    unset_node: svc_unset_node,
    revision: svc_revision,
};

static META_SERVICE_V1: PermCoreMetaServiceV1 = PermCoreMetaServiceV1 {
    header: ServiceHeader::for_table::<PermCoreMetaServiceV1>(1),
    register_node: svc_register_perm_meta,
};

unsafe extern "C" fn svc_register_perm_meta(
    node: Str,
    desc_vi: Str,
    desc_en: Str,
    command: Str,
    default_val: u32,
) -> Status {
    catch_status(|| {
        let Some(engine) = ENGINE_REF.get() else {
            return status::DISABLED;
        };
        // SAFETY: Caller passes valid ABI Str slices for this call.
        let (Ok(node_s), Ok(vi_opt), Ok(en_opt), Ok(cmd_opt)) = (
            unsafe { read_str(node) },
            unsafe { read_opt_str(desc_vi) },
            unsafe { read_opt_str(desc_en) },
            unsafe { read_opt_str(command) },
        ) else {
            return status::INVALID_ARGUMENT;
        };
        engine.register_perm_meta(
            node_s,
            vi_opt.unwrap_or(""),
            en_opt.unwrap_or(""),
            cmd_opt.unwrap_or(""),
            default_val,
        );
        status::OK
    })
}

fn parse_contexts_json(raw: &str) -> ContextSet {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return ContextSet::global();
    }
    ContextSet::from_sql("global", "global", trimmed)
}

unsafe extern "C" fn svc_check_permission(
    player: Uuid,
    node: Str,
    contexts_json: Str,
    out_result: *mut u32,
) -> Status {
    catch_status(|| {
        let Some(engine) = ENGINE_REF.get() else {
            return status::DISABLED;
        };
        // SAFETY: Caller passes valid ABI Str slices for this call.
        let Ok(node_s) = (unsafe { read_str(node) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Caller passes valid optional Str slice for this call.
        let Ok(ctx_opt) = (unsafe { read_opt_str(contexts_json) }) else {
            return status::INVALID_ARGUMENT;
        };
        let ctx = ctx_opt.map(parse_contexts_json).unwrap_or_default();
        let res = engine.check_permission(player, node_s, &ctx);
        // SAFETY: Checked null inside `write_out`.
        unsafe { write_out(out_result, res.to_abi_code()) }
    })
}

unsafe extern "C" fn svc_get_primary_group(
    player: Uuid,
    contexts_json: Str,
    out_buf: *mut StrBuf,
) -> Status {
    catch_status(|| {
        let Some(engine) = ENGINE_REF.get() else {
            return status::DISABLED;
        };
        // SAFETY: Valid ABI Str for the call.
        let ctx = unsafe { read_opt_str(contexts_json) }
            .ok()
            .flatten()
            .map(parse_contexts_json)
            .unwrap_or_default();
        let pg = engine
            .snapshot()
            .user_primary_group(&format_abi_uuid(player), &ctx, now_epoch_secs());
        // SAFETY: Checked null inside `write_str_buf`.
        unsafe { write_str_buf(&pg, out_buf) }
    })
}

unsafe extern "C" fn svc_get_prefix(
    player: Uuid,
    contexts_json: Str,
    out_buf: *mut StrBuf,
) -> Status {
    catch_status(|| {
        let Some(engine) = ENGINE_REF.get() else {
            return status::DISABLED;
        };
        // SAFETY: Valid ABI Str for the call.
        let ctx = unsafe { read_opt_str(contexts_json) }
            .ok()
            .flatten()
            .map(parse_contexts_json)
            .unwrap_or_default();
        match engine
            .snapshot()
            .user_prefix(&format_abi_uuid(player), &ctx, now_epoch_secs())
        {
            // SAFETY: Checked null inside `write_str_buf`.
            Some(v) => unsafe { write_str_buf(&v, out_buf) },
            None => status::NOT_FOUND,
        }
    })
}

unsafe extern "C" fn svc_get_suffix(
    player: Uuid,
    contexts_json: Str,
    out_buf: *mut StrBuf,
) -> Status {
    catch_status(|| {
        let Some(engine) = ENGINE_REF.get() else {
            return status::DISABLED;
        };
        // SAFETY: Valid ABI Str for the call.
        let ctx = unsafe { read_opt_str(contexts_json) }
            .ok()
            .flatten()
            .map(parse_contexts_json)
            .unwrap_or_default();
        match engine
            .snapshot()
            .user_suffix(&format_abi_uuid(player), &ctx, now_epoch_secs())
        {
            // SAFETY: Checked null inside `write_str_buf`.
            Some(v) => unsafe { write_str_buf(&v, out_buf) },
            None => status::NOT_FOUND,
        }
    })
}

unsafe extern "C" fn svc_get_meta(
    player: Uuid,
    key: Str,
    contexts_json: Str,
    out_buf: *mut StrBuf,
) -> Status {
    catch_status(|| {
        let Some(engine) = ENGINE_REF.get() else {
            return status::DISABLED;
        };
        // SAFETY: Valid ABI Str for the call.
        let Ok(key_s) = (unsafe { read_str(key) }) else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: Valid ABI Str for the call.
        let ctx = unsafe { read_opt_str(contexts_json) }
            .ok()
            .flatten()
            .map(parse_contexts_json)
            .unwrap_or_default();
        match engine
            .snapshot()
            .user_meta(&format_abi_uuid(player), key_s, &ctx, now_epoch_secs())
        {
            // SAFETY: Checked null inside `write_str_buf`.
            Some(v) => unsafe { write_str_buf(&v, out_buf) },
            None => status::NOT_FOUND,
        }
    })
}

unsafe extern "C" fn svc_list_groups(
    player: Uuid,
    contexts_json: Str,
    out_buf: *mut StrBuf,
) -> Status {
    catch_status(|| {
        let Some(engine) = ENGINE_REF.get() else {
            return status::DISABLED;
        };
        // SAFETY: Valid ABI Str for the call.
        let ctx = unsafe { read_opt_str(contexts_json) }
            .ok()
            .flatten()
            .map(parse_contexts_json)
            .unwrap_or_default();
        let groups = engine
            .snapshot()
            .user_groups(&format_abi_uuid(player), &ctx, now_epoch_secs());
        let joined = groups.join(",");
        // SAFETY: Checked null inside `write_str_buf`.
        unsafe { write_str_buf(&joined, out_buf) }
    })
}

unsafe extern "C" fn svc_set_node(
    target_kind: u32,
    target_id: Str,
    node_key: Str,
    value: u32,
    expiry_epoch: i64,
    contexts_json: Str,
    actor_name: Str,
) -> Status {
    catch_status(|| {
        let Some(engine) = ENGINE_REF.get() else {
            return status::DISABLED;
        };
        let kind = match target_kind {
            0 => HolderKind::User,
            1 => HolderKind::Group,
            _ => return status::INVALID_ARGUMENT,
        };
        // SAFETY: Valid ABI Str slices for this call.
        let (Ok(id_s), Ok(key_s), Ok(ctx_opt), Ok(actor_opt)) = (
            unsafe { read_str(target_id) },
            unsafe { read_str(node_key) },
            unsafe { read_opt_str(contexts_json) },
            unsafe { read_opt_str(actor_name) },
        ) else {
            return status::INVALID_ARGUMENT;
        };
        let ctx = ctx_opt.map(parse_contexts_json).unwrap_or_default();
        let node = Node::with_meta(
            key_s,
            value != 0,
            (expiry_epoch > 0).then_some(expiry_epoch),
            ctx,
        );
        let actor = Actor {
            uuid: "00000000-0000-0000-0000-000000000000".to_owned(),
            name: actor_opt.unwrap_or("service").to_owned(),
        };
        match engine.set_node(kind, id_s, node, &actor) {
            Ok(()) => status::OK,
            Err(_) => status::ERROR,
        }
    })
}

unsafe extern "C" fn svc_unset_node(
    target_kind: u32,
    target_id: Str,
    node_key: Str,
    contexts_json: Str,
    actor_name: Str,
) -> Status {
    catch_status(|| {
        let Some(engine) = ENGINE_REF.get() else {
            return status::DISABLED;
        };
        let kind = match target_kind {
            0 => HolderKind::User,
            1 => HolderKind::Group,
            _ => return status::INVALID_ARGUMENT,
        };
        // SAFETY: Valid ABI Str slices for this call.
        let (Ok(id_s), Ok(key_s), Ok(ctx_opt), Ok(actor_opt)) = (
            unsafe { read_str(target_id) },
            unsafe { read_str(node_key) },
            unsafe { read_opt_str(contexts_json) },
            unsafe { read_opt_str(actor_name) },
        ) else {
            return status::INVALID_ARGUMENT;
        };
        let ctx = ctx_opt.map(parse_contexts_json).unwrap_or_default();
        let actor = Actor {
            uuid: "00000000-0000-0000-0000-000000000000".to_owned(),
            name: actor_opt.unwrap_or("service").to_owned(),
        };
        match engine.unset_node(kind, id_s, key_s, &ctx, &actor) {
            Ok(true) => status::OK,
            Ok(false) => status::NOT_FOUND,
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn svc_revision() -> u64 {
    ENGINE_REF.get().map_or(0, |e| e.revision())
}

/// Registers `permcore.v1`, permission slot, `GroupsSpec`, and `luckperms` placeholders.
pub fn register_all(engine: Arc<PermEngine>) {
    let _ = ENGINE_REF.set(Arc::clone(&engine));

    // 1. Custom versioned C-ABI services `permcore.v1` and `permcore.meta.v1`
    if let Err(e) = abi_support::service::provide(&SERVICE_V1) {
        soulshale_plugin::warn!("permcore: failed to provide permcore.v1: {e}");
    }
    if let Err(e) = abi_support::service::provide(&META_SERVICE_V1) {
        soulshale_plugin::warn!("permcore: failed to provide permcore.meta.v1: {e}");
    }

    // Seed metadata for permcore's own nodes so Web Editor TreeView/autocomplete show them.
    for &(node, vi, en, cmd, def) in OWN_PERMISSION_META {
        engine.register_perm_meta(node, vi, en, cmd, def);
    }

    // 2. Permission slot (location-aware first; fallback to plain `permission_provider`)
    if engine.config().claim_permission_slot {
        let slot_engine = Arc::clone(&engine);
        let registered_loc = register_permission_with_location(slot_engine.clone());
        if let Err(e) = registered_loc {
            soulshale_plugin::warn!(
                "permcore: permissions_with_location unavailable ({e}), trying permissions slot"
            );
            if let Err(e2) =
                soulshale_plugin::slots::permission_provider(move |player, node| {
                    let usage = slot_engine.context_usage();
                    let res = if usage.any_dynamic() {
                        let ctx = live_player_contexts_filtered(player, None, usage);
                        slot_engine.check_permission(player, node, &ctx)
                    } else {
                        slot_engine.check_permission(player, node, &EMPTY_CONTEXT)
                    };
                    match res {
                        Tristate::True => Permission::Allow,
                        Tristate::False => Permission::Deny,
                        Tristate::Undefined => Permission::Undefined,
                    }
                })
            {
                soulshale_plugin::warn!(
                    "permcore: failed to claim soulshale.slots::permissions ({e2}) — another plugin may already own it"
                );
            }
        }
    }

    // 3. Standard `soulshale.services::GroupsSpec`
    if let Err(e) =
        services::register_groups(ServicePriority::Highest, PermGroupsProvider(Arc::clone(&engine)))
    {
        soulshale_plugin::warn!("permcore: failed to register GroupsSpec: {e}");
    } else {
        engine.set_change_callback(|notify| match notify {
            ChangeNotify::Player(u) => {
                let _ = services::groups_changed(Holder::Player(u));
            }
            ChangeNotify::Group(g) => {
                let _ = services::groups_changed(Holder::Group(&g));
            }
        });
    }

    // 4. `luckperms` placeholder expansion (`%luckperms_*%`)
    let ph_engine = Arc::clone(&engine);
    if let Err(e) = services::register_placeholders(
        "luckperms",
        ServicePriority::Highest,
        move |player, params| resolve_placeholder(&ph_engine, player, params),
    ) {
        soulshale_plugin::warn!("permcore: failed to register luckperms placeholders: {e}");
    }
}

/// Own permission nodes registered by `permcore` (`node`, `desc_vi`, `desc_en`, `cmd`, `default_val`).
/// `default_val`: `0 = false`, `1 = true`, `2 = op`, `3 = not_op`.
pub const OWN_PERMISSION_META: &[(&str, &str, &str, &str, u32)] = &[
    ("permcore.admin", "Toàn quyền quản trị PermCore", "Full PermCore admin access", "/pc", 2),
    ("permcore.admin", "Quyền quản trị dự phòng tương thích LuckPerms", "Fallback LuckPerms-compatible admin permission", "/pc", 2),
    ("permcore.editor", "Mở phiên trình sửa web PermCore", "Open PermCore web editor session", "/pc editor", 2),
    ("permcore.verbose", "Bật/tắt luồng kiểm tra quyền trực tiếp", "Toggle live permission verbose checks", "/pc verbose", 2),
    ("permcore.tree", "Xuất cây quyền của toàn bộ plugin", "Export registered permission tree", "/pc tree", 2),
    ("permcore.gui", "Mở giao diện GUI phân quyền trong game", "Open in-game permissions GUI", "/pc gui", 2),
];

/// Withdraws `permcore.v1`, `permcore.meta.v1`, and unregisters service contracts on disable.
pub fn withdraw_all() {
    let _ = abi_support::service::withdraw::<PermCoreServiceV1>();
    let _ = abi_support::service::withdraw::<PermCoreMetaServiceV1>();
    let _ = services::unregister_groups();
    let _ = services::unregister_placeholders("luckperms");
}

/// Registers the location-aware `slots::permissions_with_location` callback.
fn register_permission_with_location(engine: Arc<PermEngine>) -> soulshale_plugin::Result<()> {
    unsafe extern "C" fn provide_loc(
        user: *mut c_void,
        player: Uuid,
        node: Str,
        location: *const Location,
        out: *mut u32,
    ) -> Status {
        catch_status(|| {
            // SAFETY: `user` is our leaked `Arc<PermEngine>` box kept alive for process lifetime.
            let engine = unsafe { &*user.cast::<Arc<PermEngine>>() };
            // SAFETY: `node` is guaranteed valid for the duration of the host call.
            let Ok(node_s) = (unsafe { read_str(node) }) else {
                return status::INVALID_ARGUMENT;
            };
            let usage = engine.context_usage();
            let res = if usage.any_dynamic() {
                // SAFETY: `location` may be null outside a player command source.
                let loc_opt = unsafe { location.as_ref() };
                let ctx = live_player_contexts_filtered(player, loc_opt, usage);
                engine.check_permission(player, node_s, &ctx)
            } else {
                engine.check_permission(player, node_s, &EMPTY_CONTEXT)
            };
            // SAFETY: Null-checked inside `write_out`.
            unsafe { write_out(out, res.to_abi_code()) }
        })
    }

    let user = Box::into_raw(Box::new(engine));
    // SAFETY: Leaked provider box lives as long as the process, matching SDK `permission_provider`.
    let raw_ptr = unsafe { soulshale_plugin::raw::RawPtr::new(user.cast_const().cast()) };
    // SAFETY: `provide_loc` matches the C-ABI callback signature and `raw_ptr` stays valid for process lifetime.
    unsafe { soulshale_plugin::raw::slots::permissions_with_location(provide_loc, raw_ptr) }
}

static EMPTY_CONTEXT: ContextSet = ContextSet(std::collections::BTreeMap::new());

/// Resolves live contexts (`world`, `gamemode`, `dimension`) for an online player.
pub fn live_player_contexts(player: Uuid, location: Option<&Location>) -> ContextSet {
    live_player_contexts_filtered(
        player,
        location,
        crate::eval::ContextKeyUsage {
            world: true,
            dimension: true,
            gamemode: true,
        },
    )
}

/// Resolves only the live player contexts referenced by the compiled snapshot.
fn live_player_contexts_filtered(
    player: Uuid,
    location: Option<&Location>,
    usage: crate::eval::ContextKeyUsage,
) -> ContextSet {
    let mut ctx = ContextSet::global();
    if !usage.any_dynamic() {
        return ctx;
    }
    let need_world_info = usage.world || usage.dimension;
    if let Ok(info) = Player::new(player).info() {
        if need_world_info {
            let world_handle = location.map_or(info.world, |l| l.world);
            let _ = World(world_handle).info(|wi| {
                if usage.world {
                    // SAFETY: Host `folder` string is valid during the `info` callback.
                    let folder = unsafe { read_str(wi.folder) }.unwrap_or("");
                    if !folder.is_empty() {
                        ctx.insert("world", folder);
                    }
                }
                if usage.dimension {
                    // SAFETY: Host `dimension` string is valid during the `info` callback.
                    let dim = unsafe { read_str(wi.dimension) }.unwrap_or("");
                    if !dim.is_empty() {
                        ctx.insert("dimension", dim);
                    }
                }
            });
        }
        if usage.gamemode {
            let gm = match info.game_mode {
                0 => "survival",
                1 => "creative",
                2 => "adventure",
                3 => "spectator",
                _ => "",
            };
            if !gm.is_empty() {
                ctx.insert("gamemode", gm);
            }
        }
    } else if usage.world
        && let Some(loc) = location
    {
        let _ = World(loc.world).info(|wi| {
            // SAFETY: Host strings are valid during the `info` callback.
            let folder = unsafe { read_str(wi.folder) }.unwrap_or("");
            if !folder.is_empty() {
                ctx.insert("world", folder);
            }
        });
    }
    ctx
}

struct PermGroupsProvider(Arc<PermEngine>);

impl GroupsProvider for PermGroupsProvider {
    fn groups(&self, player: Uuid, world: &str) -> Vec<String> {
        let mut ctx = ContextSet::global();
        if !world.is_empty() {
            ctx.insert("world", world);
        }
        self.0
            .snapshot()
            .user_groups(&format_abi_uuid(player), &ctx, now_epoch_secs())
    }

    fn all_groups(&self) -> Vec<String> {
        self.0
            .snapshot()
            .groups_sorted_by_weight()
            .into_iter()
            .map(|g| g.name.clone())
            .collect()
    }

    fn value(&self, holder: Holder<'_>, world: &str, value: GroupValue<'_>) -> Option<String> {
        let mut ctx = ContextSet::global();
        if !world.is_empty() {
            ctx.insert("world", world);
        }
        let now = now_epoch_secs();
        let snap = self.0.snapshot();
        match holder {
            Holder::Player(uuid) => {
                let u = format_abi_uuid(uuid);
                match value {
                    GroupValue::PrimaryGroup => Some(snap.user_primary_group(&u, &ctx, now)),
                    GroupValue::Prefix => snap.user_prefix(&u, &ctx, now),
                    GroupValue::Suffix => snap.user_suffix(&u, &ctx, now),
                    GroupValue::Meta(k) => snap.user_meta(&u, k, &ctx, now),
                    _ => None,
                }
            }
            Holder::Group(group) => match value {
                GroupValue::PrimaryGroup => Some(group.to_ascii_lowercase()),
                GroupValue::Prefix => snap.group_prefix(group, &ctx, now),
                GroupValue::Suffix => snap.group_suffix(group, &ctx, now),
                GroupValue::Meta(k) => snap.group_meta(group, k, &ctx, now),
                _ => None,
            },
        }
    }
}

/// Evaluates all standard `%luckperms_*%` placeholders.
pub fn resolve_placeholder(
    engine: &PermEngine,
    player: Option<Uuid>,
    params: &str,
) -> Option<String> {
    let player = player?;
    let u = format_abi_uuid(player);
    let ctx = live_player_contexts(player, None);
    let now = now_epoch_secs();
    let snap = engine.snapshot();

    if params.eq_ignore_ascii_case("prefix") {
        return Some(snap.user_prefix(&u, &ctx, now).unwrap_or_default());
    }
    if params.eq_ignore_ascii_case("suffix") {
        return Some(snap.user_suffix(&u, &ctx, now).unwrap_or_default());
    }
    if params.eq_ignore_ascii_case("primary_group_name") {
        return Some(snap.user_primary_group(&u, &ctx, now));
    }
    if params.eq_ignore_ascii_case("groups") || params.eq_ignore_ascii_case("inherited_groups") {
        return Some(snap.user_groups(&u, &ctx, now).join(", "));
    }
    if params.eq_ignore_ascii_case("highest_group_by_weight") {
        return Some(snap.user_highest_group(&u, &ctx, now));
    }
    if let Some(key) = params.strip_prefix("meta_") {
        return Some(snap.user_meta(&u, key, &ctx, now).unwrap_or_default());
    }
    if let Some(node) = params
        .strip_prefix("has_permission_")
        .or_else(|| params.strip_prefix("check_permission_inherited_"))
    {
        return Some(snap.check_user(&u, node, &ctx, now).as_bool().to_string());
    }
    if let Some(group) = params.strip_prefix("in_group_") {
        let in_g = snap
            .user_groups(&u, &ctx, now)
            .iter()
            .any(|g| g.eq_ignore_ascii_case(group));
        return Some(in_g.to_string());
    }
    if let Some(node) = params.strip_prefix("expiry_time_") {
        return Some(
            snap.node_expiry(&u, node, &ctx, now)
                .map(|exp| format_duration_secs(exp - now))
                .unwrap_or_default(),
        );
    }
    if let Some(track_name) = params.strip_prefix("first_group_on_tracks_") {
        let groups = snap.user_groups(&u, &ctx, now);
        if let Some(track) = snap.tracks.get(&track_name.to_ascii_lowercase()) {
            return track
                .groups
                .iter()
                .find(|g| groups.iter().any(|ug| ug == *g))
                .cloned()
                .or_else(|| Some(String::new()));
        }
        return Some(String::new());
    }
    if let Some(track_name) = params.strip_prefix("last_group_on_tracks_") {
        let groups = snap.user_groups(&u, &ctx, now);
        if let Some(track) = snap.tracks.get(&track_name.to_ascii_lowercase()) {
            return track
                .groups
                .iter()
                .rev()
                .find(|g| groups.iter().any(|ug| ug == *g))
                .cloned()
                .or_else(|| Some(String::new()));
        }
        return Some(String::new());
    }
    let _ = abi::status::OK;
    None
}
