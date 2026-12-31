//! WorldEdit-compatible command suite (`//set`, `//replace`, `//copy`, `//paste`, `//undo`,
//! `//schem`, navigation commands, wand/selection tools) and permission registry.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use abi_support::i18n::I18n;
use rand::rng;
use soulshale_plugin::abi::worlds::{ray_hit, raytrace_flag};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{BlockBox, BlockState, Invocation, Sender};

use crate::RegionEdit;
use crate::clipboard::Clipboard;
use crate::config::base_block_id;
use crate::editor::{
    PlannedEdit, check_block_limit, check_disallowed_blocks, dispatch_edits,
    dispatch_history_replay, send_player_msg, to_block_pos, to_vec3i,
};
use crate::geometry::{
    Cuboid, Direction, SelectionMode, Vec3i, cylinder_positions, line_positions,
    pyramid_positions, sphere_positions,
};
use crate::pattern::{Mask, Pattern, is_air_id, is_solid_id};
use crate::schematic::{delete_schematic, list_schematics, load_schematic, save_schematic};
use crate::tools::{
    BrushBinding, parse_brush_args, parse_super_pickaxe_args, send_cui_cuboid,
};

/// Permission: selection wand (`//wand`, left/right click).
pub const PERM_WAND: &str = "regionedit.wand";
/// Permission: selection tools (`//pos1`, `//pos2`, `//expand`, `//size`, etc.).
pub const PERM_SELECTION_ALL: &str = "regionedit.selection.*";
/// Permission: region editing (`//set`, `//replace`, `//walls`, `//move`, `//smooth`, etc.).
pub const PERM_REGION_ALL: &str = "regionedit.region.*";
/// Permission: clipboard operations (`//copy`, `//cut`, `//paste`, `//rotate`, `//flip`).
pub const PERM_CLIPBOARD_ALL: &str = "regionedit.clipboard.*";
/// Permission: history operations (`//undo`, `//redo`, `//clearhistory`).
pub const PERM_HISTORY_ALL: &str = "regionedit.history.*";
/// Permission: schematic management (`//schem`).
pub const PERM_SCHEMATIC_ALL: &str = "regionedit.schematic.*";
/// Permission: procedural shapes (`//cyl`, `//sphere`, `//pyramid`).
pub const PERM_GENERATION_ALL: &str = "regionedit.generation.*";
/// Permission: navigation commands (`/thru`, `/jumpto`, `/up`, `/ascend`, `/descend`, `/ceil`).
pub const PERM_NAVIGATION_ALL: &str = "regionedit.navigation.*";
/// Permission: admin & config reload (`/re reload`, bypasses limits).
pub const PERM_ADMIN: &str = "regionedit.admin";
/// Permission: wildcard granting every RegionEdit capability.
pub const PERM_WILDCARD: &str = "regionedit.*";

/// All canonical permission nodes registered by `regionedit`.
pub const ALL_PERMISSIONS: [(&str, PermissionDefault); 10] = [
    (PERM_WAND, PermissionDefault::Op),
    (PERM_SELECTION_ALL, PermissionDefault::Op),
    (PERM_REGION_ALL, PermissionDefault::Op),
    (PERM_CLIPBOARD_ALL, PermissionDefault::Op),
    (PERM_HISTORY_ALL, PermissionDefault::Op),
    (PERM_SCHEMATIC_ALL, PermissionDefault::Op),
    (PERM_GENERATION_ALL, PermissionDefault::Op),
    (PERM_NAVIGATION_ALL, PermissionDefault::Op),
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_WILDCARD, PermissionDefault::Op),
];

/// Registers all WorldEdit permission nodes with Soulshale.
pub fn register_permissions(
    load: &mut Load<RegionEdit, soulshale_plugin::Concurrent>,
) -> Result<()> {
    for (node, default) in ALL_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers every `//` WorldEdit command and `/` navigation/admin command.
pub fn register_commands(load: &mut Load<RegionEdit, soulshale_plugin::Concurrent>) -> Result<()> {
    // Double-slash WorldEdit commands (registered as literal "/<name>" because Soulshale
    // strips the first leading `/` from player command input).
    register_opt_args(load, "/wand", PERM_WAND, cmd_wand)?;
    register_opt_args(load, "/pos1", PERM_SELECTION_ALL, |p, c, i, a| {
        cmd_pos(p, c, i, a, true)
    })?;
    register_opt_args(load, "/pos2", PERM_SELECTION_ALL, |p, c, i, a| {
        cmd_pos(p, c, i, a, false)
    })?;
    register_opt_args(load, "/hpos1", PERM_SELECTION_ALL, |p, c, i, _| {
        cmd_hpos(p, c, i, true)
    })?;
    register_opt_args(load, "/hpos2", PERM_SELECTION_ALL, |p, c, i, _| {
        cmd_hpos(p, c, i, false)
    })?;
    register_opt_args(load, "/sel", PERM_SELECTION_ALL, cmd_sel)?;
    register_opt_args(load, "/desel", PERM_SELECTION_ALL, cmd_desel)?;
    register_opt_args(load, "/fast", PERM_REGION_ALL, cmd_fast)?;
    register_opt_args(load, "/setbiome", PERM_REGION_ALL, cmd_setbiome)?;
    register_opt_args(load, "/br", PERM_REGION_ALL, cmd_brush)?;
    register_opt_args(load, "/brush", PERM_REGION_ALL, cmd_brush)?;
    register_opt_args(load, "/mask", PERM_REGION_ALL, cmd_mask)?;
    register_opt_args(load, "/mat", PERM_REGION_ALL, cmd_mat)?;
    register_opt_args(load, "/material", PERM_REGION_ALL, cmd_mat)?;
    register_opt_args(load, "/size", PERM_SELECTION_ALL, cmd_size_or_brush)?;
    register_opt_args(load, "/sp", PERM_REGION_ALL, cmd_super_pickaxe)?;
    register_opt_args(load, "/superpickaxe", PERM_REGION_ALL, cmd_super_pickaxe)?;
    register_opt_args(load, "/regen", PERM_REGION_ALL, cmd_regen)?;
    register_opt_args(load, "/cui", PERM_SELECTION_ALL, cmd_cui)?;
    register_opt_args(load, "/expand", PERM_SELECTION_ALL, cmd_expand)?;
    register_opt_args(load, "/contract", PERM_SELECTION_ALL, cmd_contract)?;
    register_opt_args(load, "/shift", PERM_SELECTION_ALL, cmd_shift)?;
    register_opt_args(load, "/outset", PERM_SELECTION_ALL, cmd_outset)?;
    register_opt_args(load, "/inset", PERM_SELECTION_ALL, cmd_inset)?;
    register_opt_args(load, "/count", PERM_SELECTION_ALL, cmd_count)?;
    register_opt_args(load, "/distr", PERM_SELECTION_ALL, cmd_distr)?;

    // Region operations.
    register_opt_args(load, "/set", PERM_REGION_ALL, cmd_set)?;
    register_opt_args(load, "/replace", PERM_REGION_ALL, cmd_replace)?;
    register_opt_args(load, "/walls", PERM_REGION_ALL, cmd_walls)?;
    register_opt_args(load, "/faces", PERM_REGION_ALL, cmd_faces)?;
    register_opt_args(load, "/outline", PERM_REGION_ALL, cmd_faces)?;
    register_opt_args(load, "/hollow", PERM_REGION_ALL, cmd_hollow)?;
    register_opt_args(load, "/center", PERM_REGION_ALL, cmd_center)?;
    register_opt_args(load, "/move", PERM_REGION_ALL, cmd_move)?;
    register_opt_args(load, "/stack", PERM_REGION_ALL, cmd_stack)?;
    register_opt_args(load, "/smooth", PERM_REGION_ALL, cmd_smooth)?;
    register_opt_args(load, "/line", PERM_REGION_ALL, cmd_line)?;
    register_opt_args(load, "/drain", PERM_REGION_ALL, cmd_drain)?;
    register_opt_args(load, "/extinguish", PERM_REGION_ALL, cmd_extinguish)?;
    register_opt_args(load, "/ex", PERM_REGION_ALL, cmd_extinguish)?;
    register_opt_args(load, "/fixlava", PERM_REGION_ALL, |p, c, i, a| {
        cmd_fix_liquid(p, c, i, a, "minecraft:lava")
    })?;
    register_opt_args(load, "/fixwater", PERM_REGION_ALL, |p, c, i, a| {
        cmd_fix_liquid(p, c, i, a, "minecraft:water")
    })?;
    register_opt_args(load, "/naturalize", PERM_REGION_ALL, cmd_naturalize)?;
    register_opt_args(load, "/overlay", PERM_REGION_ALL, cmd_overlay)?;

    // Procedural shapes.
    register_opt_args(load, "/cyl", PERM_GENERATION_ALL, |p, c, i, a| {
        cmd_cyl(p, c, i, a, false)
    })?;
    register_opt_args(load, "/hcyl", PERM_GENERATION_ALL, |p, c, i, a| {
        cmd_cyl(p, c, i, a, true)
    })?;
    register_opt_args(load, "/sphere", PERM_GENERATION_ALL, |p, c, i, a| {
        cmd_sphere(p, c, i, a, false)
    })?;
    register_opt_args(load, "/hsphere", PERM_GENERATION_ALL, |p, c, i, a| {
        cmd_sphere(p, c, i, a, true)
    })?;
    register_opt_args(load, "/pyramid", PERM_GENERATION_ALL, |p, c, i, a| {
        cmd_pyramid(p, c, i, a, false)
    })?;
    register_opt_args(load, "/hpyramid", PERM_GENERATION_ALL, |p, c, i, a| {
        cmd_pyramid(p, c, i, a, true)
    })?;

    // Clipboard.
    register_opt_args(load, "/copy", PERM_CLIPBOARD_ALL, |p, c, i, _| {
        cmd_copy_or_cut(p, c, i, false, None)
    })?;
    register_opt_args(load, "/cut", PERM_CLIPBOARD_ALL, |p, c, i, a| {
        let leave = a.split_whitespace().next().map(str::to_owned);
        cmd_copy_or_cut(p, c, i, true, leave)
    })?;
    register_opt_args(load, "/paste", PERM_CLIPBOARD_ALL, cmd_paste)?;
    register_opt_args(load, "/rotate", PERM_CLIPBOARD_ALL, cmd_rotate)?;
    register_opt_args(load, "/flip", PERM_CLIPBOARD_ALL, cmd_flip)?;
    register_opt_args(load, "/clearclipboard", PERM_CLIPBOARD_ALL, cmd_clear_clipboard)?;

    // History.
    register_opt_args(load, "/undo", PERM_HISTORY_ALL, |p, c, i, a| {
        cmd_undo_redo(p, c, i, a, true)
    })?;
    register_opt_args(load, "/redo", PERM_HISTORY_ALL, |p, c, i, a| {
        cmd_undo_redo(p, c, i, a, false)
    })?;
    register_opt_args(load, "/clearhistory", PERM_HISTORY_ALL, cmd_clear_history)?;

    // Schematics.
    register_opt_args(load, "/schem", PERM_SCHEMATIC_ALL, cmd_schem)?;
    register_opt_args(load, "/schematic", PERM_SCHEMATIC_ALL, cmd_schem)?;

    // Navigation (single slash).
    register_opt_args(load, "thru", PERM_NAVIGATION_ALL, cmd_thru)?;
    register_opt_args(load, "jumpto", PERM_NAVIGATION_ALL, cmd_jumpto)?;
    register_opt_args(load, "j", PERM_NAVIGATION_ALL, cmd_jumpto)?;
    register_opt_args(load, "up", PERM_NAVIGATION_ALL, cmd_up)?;
    register_opt_args(load, "ascend", PERM_NAVIGATION_ALL, |p, c, i, a| {
        cmd_ascend_descend(p, c, i, a, true)
    })?;
    register_opt_args(load, "asc", PERM_NAVIGATION_ALL, |p, c, i, a| {
        cmd_ascend_descend(p, c, i, a, true)
    })?;
    register_opt_args(load, "descend", PERM_NAVIGATION_ALL, |p, c, i, a| {
        cmd_ascend_descend(p, c, i, a, false)
    })?;
    register_opt_args(load, "desc", PERM_NAVIGATION_ALL, |p, c, i, a| {
        cmd_ascend_descend(p, c, i, a, false)
    })?;
    register_opt_args(load, "ceil", PERM_NAVIGATION_ALL, cmd_ceil)?;

    // Admin / meta commands.
    register_opt_args(load, "re", PERM_ADMIN, cmd_worldedit)?;
    register_opt_args(load, "regionedit", PERM_ADMIN, cmd_worldedit)?;

    Ok(())
}

fn register_opt_args<F>(
    load: &mut Load<RegionEdit, soulshale_plugin::Concurrent>,
    literal: &str,
    perm: &'static str,
    handler: F,
) -> Result<()>
where
    F: Fn(&RegionEdit, &Ctx<'_>, &Invocation<'_>, &str) -> Result<i32>
        + Send
        + Sync
        + Clone
        + 'static,
{
    type Cmd = Command<RegionEdit, soulshale_plugin::Concurrent>;
    let h1 = handler.clone();
    let h2 = handler;
    load.command(
        Cmd::literal(literal)
            .executes(move |plugin, ctx, inv| {
                if !check_perm(inv, perm) {
                    reply(inv, &plugin.i18n.raw("errors.no_perm"))?;
                    return Ok(0);
                }
                h1(plugin, ctx, inv, "")
            })
            .then(
                Cmd::argument("args", ArgType::GreedyString).executes(move |plugin, ctx, inv| {
                    if !check_perm(inv, perm) {
                        reply(inv, &plugin.i18n.raw("errors.no_perm"))?;
                        return Ok(0);
                    }
                    let raw = inv.string("args").unwrap_or("");
                    h2(plugin, ctx, inv, raw)
                }),
            ),
    )
}

fn check_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(raw) => {
            let p = Player::new(raw);
            p.has_permission(node).unwrap_or(false)
                || p.has_permission(PERM_WILDCARD).unwrap_or(false)
                || p.has_permission(PERM_ADMIN).unwrap_or(false)
        }
        _ => true,
    }
}

fn has_admin_bypass(inv: &Invocation<'_>) -> bool {
    match inv.sender() {
        Sender::Player(raw) => {
            let p = Player::new(raw);
            p.has_permission(PERM_ADMIN).unwrap_or(false)
                || p.has_permission(PERM_WILDCARD).unwrap_or(false)
        }
        _ => true,
    }
}

fn reply(inv: &Invocation<'_>, msg: &str) -> Result<()> {
    inv.reply(&Text::legacy(msg))
}

struct PlayerContext {
    raw: Uuid,
    std_id: uuid::Uuid,
    world_handle: WorldHandle,
    world_name: String,
    block_pos: Vec3i,
    eye: Vec3,
    yaw: f32,
    pitch: f32,
}

fn require_player(plugin: &RegionEdit, inv: &Invocation<'_>) -> Option<PlayerContext> {
    let Sender::Player(raw) = inv.sender() else {
        let _ = reply(inv, &plugin.i18n.raw("errors.players_only"));
        return None;
    };
    let p = Player::new(raw);
    let Ok(pos) = p.position() else {
        let _ = reply(inv, &plugin.i18n.raw("errors.no_location"));
        return None;
    };
    let world_name = plugin
        .world_name(pos.world)
        .unwrap_or_else(|| "world".to_owned());
    #[allow(clippy::cast_possible_truncation, reason = "Minecraft block coordinates fit in i32")]
    let block_pos = Vec3i::new(
        pos.pos.x.floor() as i32,
        pos.pos.y.floor() as i32,
        pos.pos.z.floor() as i32,
    );
    Some(PlayerContext {
        raw,
        std_id: uuid::Uuid::from_bytes(uuid_to_bytes(raw)),
        world_handle: pos.world,
        world_name,
        block_pos,
        eye: pos.eye,
        yaw: pos.yaw,
        pitch: pos.pitch,
    })
}

fn require_selection(
    plugin: &RegionEdit,
    inv: &Invocation<'_>,
    pc: &PlayerContext,
) -> Option<(String, Cuboid)> {
    let session = plugin.session(pc.std_id);
    let guard = session.lock();
    let Some(cuboid) = guard.cuboid() else {
        let _ = reply(inv, &plugin.i18n.raw("errors.no_selection"));
        return None;
    };
    let world_name = guard
        .world
        .clone()
        .unwrap_or_else(|| pc.world_name.clone());
    Some((world_name, cuboid))
}

fn require_selection_positions(
    plugin: &RegionEdit,
    inv: &Invocation<'_>,
    pc: &PlayerContext,
) -> Option<(String, Vec<Vec3i>)> {
    let session = plugin.session(pc.std_id);
    let guard = session.lock();
    let Some(positions) = guard.selected_positions() else {
        let _ = reply(inv, &plugin.i18n.raw("errors.no_selection"));
        return None;
    };
    let world_name = guard
        .world
        .clone()
        .unwrap_or_else(|| pc.world_name.clone());
    Some((world_name, positions))
}

/// Computes unit forward look vector from Minecraft yaw/pitch degrees.
pub fn look_vector(yaw_deg: f32, pitch_deg: f32) -> Vec3 {
    let yaw = f64::from(yaw_deg).to_radians();
    let pitch = f64::from(pitch_deg).to_radians();
    let xz = pitch.cos();
    Vec3 {
        x: -xz * yaw.sin(),
        y: -pitch.sin(),
        z: xz * yaw.cos(),
    }
}

fn parse_coords_arg(raw: &str) -> Option<Vec3i> {
    let parts: Vec<&str> = raw.split([',', ' ']).filter(|s| !s.is_empty()).collect();
    if parts.len() != 3 {
        return None;
    }
    Some(Vec3i::new(
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    ))
}

fn read_box_states(
    w: &soulshale_plugin::WorldMut<'_>,
    cuboid: Cuboid,
) -> Result<Vec<String>> {
    let area = BlockBox {
        min: to_block_pos(cuboid.min),
        max: to_block_pos(cuboid.max),
    };
    let raw_states = w.blocks(area)?;
    let mut cache: HashMap<u32, String> = HashMap::new();
    let mut out = Vec::with_capacity(raw_states.len());
    for st in raw_states {
        let text = if let Some(cached) = cache.get(&st) {
            cached.clone()
        } else {
            let resolved = BlockState(st)
                .text()
                .unwrap_or_else(|_| "minecraft:air".to_owned());
            cache.insert(st, resolved.clone());
            resolved
        };
        out.push(text);
    }
    Ok(out)
}

// ============================================================================
// Selection Commands
// ============================================================================

fn cmd_wand(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let rt = plugin.runtime();
    let wand_id = &rt.config.wand_item;
    match ItemStack::of(wand_id, 1) {
        Ok(stack) => {
            if let Err(err) = ctx.player(pc.raw).give(&stack) {
                let err_s = err.to_string();
                reply(
                    inv,
                    &plugin.i18n.get("errors.wand_give_failed", &[("err", &err_s)]),
                )?;
                return Ok(0);
            }
            reply(
                inv,
                &plugin.i18n.get("cmd.wand.given", &[("wand", wand_id)]),
            )?;
            Ok(1)
        }
        Err(err) => {
            let err_s = err.to_string();
            reply(
                inv,
                &plugin
                    .i18n
                    .get("errors.invalid_wand", &[("wand", wand_id), ("err", &err_s)]),
            )?;
            Ok(0)
        }
    }
}

fn cmd_pos(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
    first: bool,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let target = if args.trim().is_empty() {
        pc.block_pos
    } else if let Some(parsed) = parse_coords_arg(args.trim()) {
        parsed
    } else {
        reply(inv, &plugin.i18n.raw("cmd.pos.usage"))?;
        return Ok(0);
    };

    let session = plugin.session(pc.std_id);
    let (maybe_box, cui_on, p1, p2) = {
        let mut guard = session.lock();
        let b = if first {
            guard.set_pos1(&pc.world_name, target)
        } else {
            guard.set_pos2(&pc.world_name, target)
        };
        (b, guard.cui_enabled, guard.pos1, guard.pos2)
    };
    send_cui_cuboid(pc.raw, cui_on, p1, p2);
    let label = plugin
        .i18n
        .raw(if first { "cmd.pos.first" } else { "cmd.pos.second" });
    let suffix = maybe_box
        .map(|b| {
            let vol = b.volume().to_string();
            plugin.i18n.get("cmd.pos.volume_suffix", &[("vol", &vol)])
        })
        .unwrap_or_default();
    let (xs, ys, zs) = (
        target.x.to_string(),
        target.y.to_string(),
        target.z.to_string(),
    );
    reply(
        inv,
        &plugin.i18n.get(
            "cmd.pos.set",
            &[
                ("label", &label),
                ("x", &xs),
                ("y", &ys),
                ("z", &zs),
                ("suffix", &suffix),
            ],
        ),
    )?;
    Ok(1)
}

fn cmd_hpos(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    first: bool,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let dir = look_vector(pc.yaw, pc.pitch);
    let end = Vec3 {
        x: pc.eye.x + dir.x * 200.0,
        y: pc.eye.y + dir.y * 200.0,
        z: pc.eye.z + dir.z * 200.0,
    };
    let w = ctx.world(pc.world_handle);
    let Ok(hit) = w.raytrace(pc.eye, end, raytrace_flag::BLOCKS, pc.raw) else {
        reply(inv, &plugin.i18n.raw("errors.raycast_failed"))?;
        return Ok(0);
    };
    if hit.kind != ray_hit::BLOCK {
        reply(inv, &plugin.i18n.raw("errors.no_block_in_sight"))?;
        return Ok(0);
    }
    let pos = to_vec3i(hit.block);
    let session = plugin.session(pc.std_id);
    let (maybe_box, cui_on, p1, p2) = {
        let mut guard = session.lock();
        let b = if first {
            guard.set_pos1(&pc.world_name, pos)
        } else {
            guard.set_pos2(&pc.world_name, pos)
        };
        (b, guard.cui_enabled, guard.pos1, guard.pos2)
    };
    send_cui_cuboid(pc.raw, cui_on, p1, p2);
    let label = plugin
        .i18n
        .raw(if first { "cmd.pos.first" } else { "cmd.pos.second" });
    let suffix = maybe_box
        .map(|b| {
            let vol = b.volume().to_string();
            plugin.i18n.get("cmd.pos.volume_suffix", &[("vol", &vol)])
        })
        .unwrap_or_default();
    let (xs, ys, zs) = (pos.x.to_string(), pos.y.to_string(), pos.z.to_string());
    reply(
        inv,
        &plugin.i18n.get(
            "cmd.pos.set",
            &[
                ("label", &label),
                ("x", &xs),
                ("y", &ys),
                ("z", &zs),
                ("suffix", &suffix),
            ],
        ),
    )?;
    Ok(1)
}

fn cmd_desel(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    plugin.session(pc.std_id).lock().clear_selection();
    reply(inv, &plugin.i18n.raw("cmd.desel.done"))?;
    Ok(1)
}

fn cmd_expand(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    if tokens.is_empty() {
        reply(inv, &plugin.i18n.raw("cmd.expand.usage"))?;
        return Ok(0);
    }

    let next = if tokens[0].eq_ignore_ascii_case("vert") {
        let mut min_y = -64i32;
        let mut max_y = 319i32;
        let _ = World(pc.world_handle).info(|info| {
            min_y = info.min_y;
            max_y = info.min_y + i32::try_from(info.height).unwrap_or(384) - 1;
        });
        Cuboid {
            min: Vec3i::new(cuboid.min.x, min_y, cuboid.min.z),
            max: Vec3i::new(cuboid.max.x, max_y, cuboid.max.z),
        }
    } else {
        let Ok(amount) = tokens[0].parse::<i32>() else {
            reply(inv, &plugin.i18n.raw("errors.expected_int_or_vert"))?;
            return Ok(0);
        };
        let (reverse, dir_tok) = match tokens.get(1) {
            Some(tok) if tok.parse::<i32>().is_ok() => {
                (tok.parse::<i32>().unwrap_or(0), tokens.get(2).copied())
            }
            other => (0, other.copied()),
        };
        let dir = match Direction::parse(dir_tok, pc.yaw, pc.pitch) {
            Ok(d) => d,
            Err(e) => {
                let err_s = e.to_string();
                reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
                return Ok(0);
            }
        };
        cuboid.expand(dir, amount, reverse)
    };

    let delta = next.volume().saturating_sub(cuboid.volume()).to_string();
    let total = next.volume().to_string();
    plugin.session(pc.std_id).lock().set_cuboid(&world_name, next);
    reply(
        inv,
        &plugin
            .i18n
            .get("cmd.expand.done", &[("delta", &delta), ("total", &total)]),
    )?;
    Ok(1)
}

fn cmd_contract(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let Some(Ok(amount)) = tokens.first().map(|s| s.parse::<i32>()) else {
        reply(inv, &plugin.i18n.raw("cmd.contract.usage"))?;
        return Ok(0);
    };
    let (reverse, dir_tok) = match tokens.get(1) {
        Some(tok) if tok.parse::<i32>().is_ok() => {
            (tok.parse::<i32>().unwrap_or(0), tokens.get(2).copied())
        }
        other => (0, other.copied()),
    };
    let dir = match Direction::parse(dir_tok, pc.yaw, pc.pitch) {
        Ok(d) => d,
        Err(e) => {
            let err_s = e.to_string();
            reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };
    let next = cuboid.contract(dir, amount, reverse);
    let total = next.volume().to_string();
    plugin.session(pc.std_id).lock().set_cuboid(&world_name, next);
    reply(
        inv,
        &plugin.i18n.get("cmd.contract.done", &[("total", &total)]),
    )?;
    Ok(1)
}

fn cmd_shift(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let Some(Ok(amount)) = tokens.first().map(|s| s.parse::<i32>()) else {
        reply(inv, &plugin.i18n.raw("cmd.shift.usage"))?;
        return Ok(0);
    };
    let dir = match Direction::parse(tokens.get(1).copied(), pc.yaw, pc.pitch) {
        Ok(d) => d,
        Err(e) => {
            let err_s = e.to_string();
            reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };
    let next = cuboid.shift(dir, amount);
    let amt_s = amount.to_string();
    let dir_s = format!("{dir:?}");
    plugin.session(pc.std_id).lock().set_cuboid(&world_name, next);
    reply(
        inv,
        &plugin
            .i18n
            .get("cmd.shift.done", &[("amount", &amt_s), ("dir", &dir_s)]),
    )?;
    Ok(1)
}

fn cmd_outset(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let mut horiz = false;
    let mut amount = None;
    for tok in args.split_whitespace() {
        if tok == "-h" {
            horiz = true;
        } else if let Ok(v) = tok.parse::<i32>() {
            amount = Some(v);
        }
    }
    let Some(amount) = amount else {
        reply(inv, &plugin.i18n.raw("cmd.outset.usage"))?;
        return Ok(0);
    };
    let next = cuboid.outset(amount, horiz);
    let total = next.volume().to_string();
    plugin.session(pc.std_id).lock().set_cuboid(&world_name, next);
    reply(
        inv,
        &plugin.i18n.get("cmd.outset.done", &[("total", &total)]),
    )?;
    Ok(1)
}

fn cmd_inset(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let mut horiz = false;
    let mut amount = None;
    for tok in args.split_whitespace() {
        if tok == "-h" {
            horiz = true;
        } else if let Ok(v) = tok.parse::<i32>() {
            amount = Some(v);
        }
    }
    let Some(amount) = amount else {
        reply(inv, &plugin.i18n.raw("cmd.inset.usage"))?;
        return Ok(0);
    };
    let next = cuboid.inset(amount, horiz);
    let total = next.volume().to_string();
    plugin.session(pc.std_id).lock().set_cuboid(&world_name, next);
    reply(
        inv,
        &plugin.i18n.get("cmd.inset.done", &[("total", &total)]),
    )?;
    Ok(1)
}

fn cmd_size(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((_, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let (dx, dy, dz) = cuboid.dimensions();
    let (x1, y1, z1) = (cuboid.min.x.to_string(), cuboid.min.y.to_string(), cuboid.min.z.to_string());
    let (x2, y2, z2) = (cuboid.max.x.to_string(), cuboid.max.y.to_string(), cuboid.max.z.to_string());
    let (dxs, dys, dzs) = (dx.to_string(), dy.to_string(), dz.to_string());
    let vol = cuboid.volume().to_string();
    reply(
        inv,
        &plugin.i18n.get(
            "cmd.size.body",
            &[
                ("x1", &x1), ("y1", &y1), ("z1", &z1),
                ("x2", &x2), ("y2", &y2), ("z2", &z2),
                ("dx", &dxs), ("dy", &dys), ("dz", &dzs),
                ("vol", &vol),
            ],
        ),
    )?;
    Ok(1)
}

fn cmd_count(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((_, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let mask = match Mask::parse(args) {
        Ok(m) => m,
        Err(e) => {
            let err_s = e.to_string();
            reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };
    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let session_arc = plugin.session(pc.std_id);
    let session = session_arc.lock();
    let matched = cuboid
        .iter_blocks()
        .zip(states.iter())
        .filter(|(pos, s)| session.selection_contains(*pos) && mask.matches(s))
        .count()
        .to_string();
    drop(session);
    reply(
        inv,
        &plugin.i18n.get("cmd.count.done", &[("count", &matched)]),
    )?;
    Ok(1)
}

fn cmd_distr(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((_, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let session_arc = plugin.session(pc.std_id);
    let session = session_arc.lock();
    let mut selected_total = 0usize;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (pos, st) in cuboid.iter_blocks().zip(states.iter()) {
        if session.selection_contains(pos) {
            selected_total += 1;
            *counts.entry(base_block_id(st).to_owned()).or_insert(0) += 1;
        }
    }
    drop(session);
    let total = selected_total.max(1);
    let mut sorted: Vec<(String, usize)> = counts.into_iter().collect();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.1));

    let total_s = selected_total.to_string();
    reply(
        inv,
        &plugin.i18n.get("cmd.distr.header", &[("total", &total_s)]),
    )?;
    for (mat, cnt) in sorted.into_iter().take(12) {
        let pct = (cnt as f64) * 100.0 / (total as f64);
        reply(inv, &format!("&7  {pct:5.2}% &f{mat} &7({cnt})"))?;
    }
    Ok(1)
}

// ============================================================================
// Region Operations
// ============================================================================

fn apply_pattern_positions(
    plugin: &RegionEdit,
    inv: &Invocation<'_>,
    pc: &PlayerContext,
    world_name: String,
    positions: Vec<Vec3i>,
    pattern_str: &str,
    label: &str,
) -> Result<i32> {
    let pattern = match Pattern::parse(pattern_str) {
        Ok(p) => p,
        Err(e) => {
            let err_s = e.to_string();
            reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };
    let rt = plugin.runtime();
    let bypass = has_admin_bypass(inv);
    if let Err(e) = check_block_limit(&rt.config, positions.len(), bypass) {
        let err_s = e.to_string();
        reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }
    if let Err(e) = check_disallowed_blocks(&rt.config, &pattern.explicit_blocks(), bypass) {
        let err_s = e.to_string();
        reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }

    let cb_snapshot = if pattern.uses_clipboard() {
        plugin.session(pc.std_id).lock().clipboard.clone()
    } else {
        None
    };

    let mut r = rng();
    let mut edits = Vec::with_capacity(positions.len());
    for pos in positions {
        let state = match pattern.sample(pos, cb_snapshot.as_ref(), &mut r) {
            Ok(s) => s,
            Err(e) => {
                let err_s = e.to_string();
                reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
                return Ok(0);
            }
        };
        edits.push(PlannedEdit { pos, state });
    }

    if let Err(e) = dispatch_edits(
        world_name,
        World(pc.world_handle),
        Some(pc.raw),
        pc.std_id,
        Arc::clone(plugin.sessions()),
        label.to_owned(),
        edits,
        rt.plugin_cfg.blocks_per_tick,
        rt.config.history.size,
        true,
        None,
    ) {
        let err_s = e.to_string();
        reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }
    Ok(1)
}

fn cmd_set(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, positions)) = require_selection_positions(plugin, inv, &pc) else {
        return Ok(0);
    };
    if args.trim().is_empty() {
        reply(inv, &plugin.i18n.raw("cmd.set.usage"))?;
        return Ok(0);
    }
    apply_pattern_positions(plugin, inv, &pc, world_name, positions, args.trim(), "//set")
}

fn cmd_replace(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let (mask_str, pattern_str) = match tokens.as_slice() {
        [to] => ("!air", *to),
        [from, to, ..] => (*from, *to),
        [] => {
            reply(inv, &plugin.i18n.raw("cmd.replace.usage"))?;
            return Ok(0);
        }
    };
    let mask = match Mask::parse(mask_str) {
        Ok(m) => m,
        Err(e) => {
            let err_s = e.to_string();
            reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };
    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let session_arc = plugin.session(pc.std_id);
    let session = session_arc.lock();
    let positions: Vec<Vec3i> = cuboid
        .iter_blocks()
        .zip(states.iter())
        .filter_map(|(pos, st)| {
            (session.selection_contains(pos) && mask.matches(st)).then_some(pos)
        })
        .collect();
    drop(session);
    apply_pattern_positions(plugin, inv, &pc, world_name, positions, pattern_str, "//replace")
}

fn cmd_walls(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    if args.trim().is_empty() {
        reply(inv, &plugin.i18n.raw("cmd.walls.usage"))?;
        return Ok(0);
    }
    apply_pattern_positions(
        plugin,
        inv,
        &pc,
        world_name,
        cuboid.wall_positions(),
        args.trim(),
        "//walls",
    )
}

fn cmd_faces(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    if args.trim().is_empty() {
        reply(inv, &plugin.i18n.raw("cmd.faces.usage"))?;
        return Ok(0);
    }
    apply_pattern_positions(
        plugin,
        inv,
        &pc,
        world_name,
        cuboid.face_positions(),
        args.trim(),
        "//faces",
    )
}

fn cmd_hollow(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let thickness = tokens
        .first()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(1)
        .max(1);
    let fill_pat = tokens.get(1).copied().unwrap_or("minecraft:air");

    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let (dx, dy, dz) = cuboid.dimensions();
    let sx = dx as usize;
    let sy = dy as usize;
    let sz = dz as usize;
    let idx = |x: usize, y: usize, z: usize| (y * sz + z) * sx + x;

    let mut interior = Vec::new();
    for y in 0..sy {
        for z in 0..sz {
            for x in 0..sx {
                let st = &states[idx(x, y, z)];
                if is_air_id(st) {
                    continue;
                }
                let mut exposed = false;
                let t = thickness as usize;
                if x < t || y < t || z < t || x + t >= sx || y + t >= sy || z + t >= sz {
                    exposed = true;
                } else {
                    for d in 1..=t {
                        let neighbors = [
                            &states[idx(x - d, y, z)],
                            &states[idx(x + d, y, z)],
                            &states[idx(x, y - d, z)],
                            &states[idx(x, y + d, z)],
                            &states[idx(x, y, z - d)],
                            &states[idx(x, y, z + d)],
                        ];
                        if neighbors.iter().any(|n| is_air_id(n)) {
                            exposed = true;
                            break;
                        }
                    }
                }
                if !exposed {
                    interior.push(Vec3i::new(
                        cuboid.min.x + x as i32,
                        cuboid.min.y + y as i32,
                        cuboid.min.z + z as i32,
                    ));
                }
            }
        }
    }

    apply_pattern_positions(plugin, inv, &pc, world_name, interior, fill_pat, "//hollow")
}

fn cmd_center(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    if args.trim().is_empty() {
        reply(inv, &plugin.i18n.raw("cmd.center.usage"))?;
        return Ok(0);
    }
    apply_pattern_positions(
        plugin,
        inv,
        &pc,
        world_name,
        vec![cuboid.center()],
        args.trim(),
        "//center",
    )
}

fn cmd_move(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let count = tokens
        .first()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(1);
    let dir = match Direction::parse(tokens.get(1).copied(), pc.yaw, pc.pitch) {
        Ok(d) => d,
        Err(e) => {
            let err_s = e.to_string();
            reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };
    let leave_pat = match Pattern::parse(tokens.get(2).copied().unwrap_or("minecraft:air")) {
        Ok(p) => p,
        Err(e) => {
            let err_s = e.to_string();
            reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };

    let rt = plugin.runtime();
    let bypass = has_admin_bypass(inv);
    let est_edits = (cuboid.volume() as usize).saturating_mul(2);
    if let Err(e) = check_block_limit(&rt.config, est_edits, bypass) {
        let err_s = e.to_string();
        reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }
    if let Err(e) = check_disallowed_blocks(&rt.config, &leave_pat.explicit_blocks(), bypass) {
        let err_s = e.to_string();
        reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }

    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let shifted = cuboid.shift(dir, count);
    let delta = shifted.min.sub(cuboid.min);

    let mut edits = Vec::with_capacity(states.len() * 2);
    let mut r = rng();
    // Clear old positions not overlapped by destination.
    for pos in cuboid.iter_blocks() {
        if !shifted.contains(pos) {
            let st = leave_pat
                .sample(pos, None, &mut r)
                .unwrap_or_else(|_| "minecraft:air".to_owned());
            edits.push(PlannedEdit { pos, state: st });
        }
    }
    // Write moved blocks at destination.
    for (pos, state) in cuboid.iter_blocks().zip(states) {
        edits.push(PlannedEdit {
            pos: pos.add(delta),
            state,
        });
    }

    if let Err(e) = check_block_limit(&rt.config, edits.len(), bypass) {
        let err_s = e.to_string();
        reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }

    let _ = dispatch_edits(
        world_name,
        World(pc.world_handle),
        Some(pc.raw),
        pc.std_id,
        Arc::clone(plugin.sessions()),
        "//move".to_owned(),
        edits,
        rt.plugin_cfg.blocks_per_tick,
        rt.config.history.size,
        true,
        None,
    );
    Ok(1)
}

fn cmd_stack(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let count = tokens
        .first()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(1)
        .clamp(1, 256);
    let dir = match Direction::parse(tokens.get(1).copied(), pc.yaw, pc.pitch) {
        Ok(d) => d,
        Err(e) => {
            reply(inv, &format!("&dRegionEdit &c- {e}"))?;
            return Ok(0);
        }
    };

    let (dx, dy, dz) = cuboid.dimensions();
    let u = dir.unit();
    let step = Vec3i::new(u.x * (dx as i32), u.y * (dy as i32), u.z * (dz as i32));

    let rt = plugin.runtime();
    let bypass = has_admin_bypass(inv);
    let total = (cuboid.volume() as usize).saturating_mul(count as usize);
    if let Err(e) = check_block_limit(&rt.config, total, bypass) {
        reply(inv, &format!("&dRegionEdit &c- {e}"))?;
        return Ok(0);
    }

    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let coords: Vec<Vec3i> = cuboid.iter_blocks().collect();
    let mut edits = Vec::with_capacity(total);
    for copy_i in 1..=count {
        let offset = Vec3i::new(step.x * copy_i, step.y * copy_i, step.z * copy_i);
        for (&pos, state) in coords.iter().zip(states.iter()) {
            edits.push(PlannedEdit {
                pos: pos.add(offset),
                state: state.clone(),
            });
        }
    }

    let _ = dispatch_edits(
        world_name,
        World(pc.world_handle),
        Some(pc.raw),
        pc.std_id,
        Arc::clone(plugin.sessions()),
        "//stack".to_owned(),
        edits,
        rt.plugin_cfg.blocks_per_tick,
        rt.config.history.size,
        true,
        None,
    );
    Ok(1)
}

fn cmd_smooth(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let iterations = args
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 10);

    let rt = plugin.runtime();
    let bypass = has_admin_bypass(inv);
    if let Err(e) = check_block_limit(&rt.config, cuboid.volume() as usize, bypass) {
        reply(inv, &format!("&dRegionEdit &c- {e}"))?;
        return Ok(0);
    }

    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let (dx, dy, dz) = cuboid.dimensions();
    let sx = dx as usize;
    let sy = dy as usize;
    let sz = dz as usize;
    let idx = |x: usize, y: usize, z: usize| (y * sz + z) * sx + x;

    // Build column heightmap & top surface material.
    let mut heights = vec![0i32; sx * sz];
    let mut surface = vec!["minecraft:stone".to_owned(); sx * sz];
    for z in 0..sz {
        for x in 0..sx {
            let mut h = 0i32;
            let mut mat = "minecraft:stone".to_owned();
            for y in (0..sy).rev() {
                let st = &states[idx(x, y, z)];
                if !is_air_id(st) {
                    h = (y as i32) + 1;
                    mat = st.clone();
                    break;
                }
            }
            heights[z * sx + x] = h;
            surface[z * sx + x] = mat;
        }
    }

    // 3x3 box-blur heightmap smoothing.
    for _ in 0..iterations {
        let prev = heights.clone();
        for z in 0..sz {
            for x in 0..sx {
                let mut sum = 0i64;
                let mut cnt = 0i64;
                for oz in -1isize..=1 {
                    for ox in -1isize..=1 {
                        let nx = x as isize + ox;
                        let nz = z as isize + oz;
                        if nx >= 0 && nx < sx as isize && nz >= 0 && nz < sz as isize {
                            sum += i64::from(prev[(nz as usize) * sx + (nx as usize)]);
                            cnt += 1;
                        }
                    }
                }
                if cnt > 0 {
                    heights[z * sx + x] = ((sum as f64) / (cnt as f64)).round() as i32;
                }
            }
        }
    }

    let mut edits = Vec::new();
    for z in 0..sz {
        for x in 0..sx {
            let target_h = heights[z * sx + x].clamp(0, sy as i32) as usize;
            let top_mat = &surface[z * sx + x];
            for y in 0..sy {
                let pos = Vec3i::new(
                    cuboid.min.x + x as i32,
                    cuboid.min.y + y as i32,
                    cuboid.min.z + z as i32,
                );
                let cur = &states[idx(x, y, z)];
                if y < target_h {
                    if is_air_id(cur) {
                        edits.push(PlannedEdit {
                            pos,
                            state: top_mat.clone(),
                        });
                    }
                } else if !is_air_id(cur) {
                    edits.push(PlannedEdit {
                        pos,
                        state: "minecraft:air".to_owned(),
                    });
                }
            }
        }
    }

    let _ = dispatch_edits(
        world_name,
        World(pc.world_handle),
        Some(pc.raw),
        pc.std_id,
        Arc::clone(plugin.sessions()),
        "//smooth".to_owned(),
        edits,
        rt.plugin_cfg.blocks_per_tick,
        rt.config.history.size,
        true,
        None,
    );
    Ok(1)
}

fn cmd_line(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let session = plugin.session(pc.std_id);
    let (world_name, p1, p2) = {
        let g = session.lock();
        let (Some(a), Some(b)) = (g.pos1, g.pos2) else {
            reply(inv, &plugin.i18n.raw("errors.set_both_pos"))?;
            return Ok(0);
        };
        (
            g.world.clone().unwrap_or_else(|| pc.world_name.clone()),
            a,
            b,
        )
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let Some(&pattern_str) = tokens.first() else {
        reply(inv, &plugin.i18n.raw("cmd.line.usage"))?;
        return Ok(0);
    };
    let thickness = tokens
        .get(1)
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0)
        .clamp(0, 16);
    let positions = line_positions(p1, p2, thickness);
    apply_pattern_positions(plugin, inv, &pc, world_name, positions, pattern_str, "//line")
}

// ============================================================================
// Procedural Generation Commands
// ============================================================================

fn parse_radii_2(raw: &str) -> Option<(f64, f64)> {
    if let Some((a, b)) = raw.split_once(',') {
        Some((a.parse().ok()?, b.parse().ok()?))
    } else {
        let r = raw.parse().ok()?;
        Some((r, r))
    }
}

fn parse_radii_3(raw: &str) -> Option<(f64, f64, f64)> {
    let parts: Vec<&str> = raw.split(',').collect();
    match parts.as_slice() {
        [a] => {
            let r = a.parse().ok()?;
            Some((r, r, r))
        }
        [a, b, c] => Some((a.parse().ok()?, b.parse().ok()?, c.parse().ok()?)),
        _ => None,
    }
}

fn cmd_cyl(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
    hollow: bool,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    if tokens.len() < 2 {
        let cmd = if hollow { "//hcyl" } else { "//cyl" };
        reply(inv, &plugin.i18n.get("cmd.cyl.usage", &[("cmd", cmd)]))?;
        return Ok(0);
    }
    let Some((rx, rz)) = parse_radii_2(tokens[1]) else {
        reply(inv, &plugin.i18n.raw("errors.invalid_radius"))?;
        return Ok(0);
    };
    let height = tokens
        .get(2)
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(1);
    let rt = plugin.runtime();
    if !has_admin_bypass(inv)
        && rt.config.limits.max_radius > 0
        && (rx > f64::from(rt.config.limits.max_radius)
            || rz > f64::from(rt.config.limits.max_radius))
    {
        let max_s = rt.config.limits.max_radius.to_string();
        reply(
            inv,
            &plugin.i18n.get("errors.radius_exceeded", &[("max", &max_s)]),
        )?;
        return Ok(0);
    }
    let positions = cylinder_positions(pc.block_pos, rx, rz, height, hollow);
    let label = if hollow { "//hcyl" } else { "//cyl" };
    apply_pattern_positions(
        plugin,
        inv,
        &pc,
        pc.world_name.clone(),
        positions,
        tokens[0],
        label,
    )
}

fn cmd_sphere(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
    hollow: bool,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    if tokens.len() < 2 {
        let cmd = if hollow { "//hsphere" } else { "//sphere" };
        reply(inv, &plugin.i18n.get("cmd.sphere.usage", &[("cmd", cmd)]))?;
        return Ok(0);
    }
    let Some((rx, ry, rz)) = parse_radii_3(tokens[1]) else {
        reply(inv, &plugin.i18n.raw("errors.invalid_radius"))?;
        return Ok(0);
    };
    let rt = plugin.runtime();
    if !has_admin_bypass(inv)
        && rt.config.limits.max_radius > 0
        && rx.max(ry).max(rz) > f64::from(rt.config.limits.max_radius)
    {
        let max_s = rt.config.limits.max_radius.to_string();
        reply(
            inv,
            &plugin.i18n.get("errors.radius_exceeded", &[("max", &max_s)]),
        )?;
        return Ok(0);
    }
    let positions = sphere_positions(pc.block_pos, rx, ry, rz, hollow);
    let label = if hollow { "//hsphere" } else { "//sphere" };
    apply_pattern_positions(
        plugin,
        inv,
        &pc,
        pc.world_name.clone(),
        positions,
        tokens[0],
        label,
    )
}

fn cmd_pyramid(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
    hollow: bool,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let tokens: Vec<&str> = args.split_whitespace().collect();
    if tokens.len() < 2 {
        let cmd = if hollow { "//hpyramid" } else { "//pyramid" };
        reply(inv, &plugin.i18n.get("cmd.pyramid.usage", &[("cmd", cmd)]))?;
        return Ok(0);
    }
    let Ok(size) = tokens[1].parse::<i32>() else {
        reply(inv, &plugin.i18n.raw("errors.invalid_pyramid_size"))?;
        return Ok(0);
    };
    if size <= 0 {
        reply(inv, &plugin.i18n.raw("errors.pyramid_positive"))?;
        return Ok(0);
    }
    let positions = pyramid_positions(pc.block_pos, size, hollow);
    let label = if hollow { "//hpyramid" } else { "//pyramid" };
    apply_pattern_positions(
        plugin,
        inv,
        &pc,
        pc.world_name.clone(),
        positions,
        tokens[0],
        label,
    )
}

// ============================================================================
// Clipboard Commands
// ============================================================================

fn cmd_copy_or_cut(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    is_cut: bool,
    leave_pattern: Option<String>,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let rt = plugin.runtime();
    let bypass = has_admin_bypass(inv);
    if let Err(e) = check_block_limit(&rt.config, cuboid.volume() as usize, bypass) {
        reply(inv, &format!("&dRegionEdit &c- {e}"))?;
        return Ok(0);
    }

    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let (dx, dy, dz) = cuboid.dimensions();
    let cb = Clipboard::from_states(
        cuboid.min,
        dx as i32,
        dy as i32,
        dz as i32,
        pc.block_pos,
        &states,
    );
    let vol = cb.volume();
    plugin.session(pc.std_id).lock().clipboard = Some(cb);

    let vol_s = vol.to_string();
    if is_cut {
        let pat_str = leave_pattern.as_deref().unwrap_or("minecraft:air");
        let positions = plugin
            .session(pc.std_id)
            .lock()
            .selected_positions()
            .unwrap_or_else(|| cuboid.iter_blocks().collect());
        apply_pattern_positions(plugin, inv, &pc, world_name, positions, pat_str, "//cut")?;
        reply(inv, &plugin.i18n.get("cmd.cut.done", &[("vol", &vol_s)]))?;
    } else {
        reply(inv, &plugin.i18n.get("cmd.copy.done", &[("vol", &vol_s)]))?;
    }
    Ok(1)
}

fn cmd_paste(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let skip_air = args.split_whitespace().any(|t| t == "-a");
    let Some(cb) = plugin.session(pc.std_id).lock().clipboard.clone() else {
        reply(inv, &plugin.i18n.raw("errors.empty_clipboard"))?;
        return Ok(0);
    };
    let entries = cb.paste_entries(pc.block_pos, skip_air);
    let rt = plugin.runtime();
    let bypass = has_admin_bypass(inv);
    if let Err(e) = check_block_limit(&rt.config, entries.len(), bypass) {
        let err_s = e.to_string();
        reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }
    let palette_refs: Vec<&str> = cb.palette.iter().map(String::as_str).collect();
    if let Err(e) = check_disallowed_blocks(&rt.config, &palette_refs, bypass) {
        let err_s = e.to_string();
        reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }

    let edits: Vec<PlannedEdit> = entries
        .into_iter()
        .map(|(pos, state)| PlannedEdit { pos, state })
        .collect();
    let _ = dispatch_edits(
        pc.world_name.clone(),
        World(pc.world_handle),
        Some(pc.raw),
        pc.std_id,
        Arc::clone(plugin.sessions()),
        "//paste".to_owned(),
        edits,
        rt.plugin_cfg.blocks_per_tick,
        rt.config.history.size,
        true,
        None,
    );
    Ok(1)
}

fn cmd_rotate(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some(Ok(deg)) = args.split_whitespace().next().map(str::parse::<i32>) else {
        reply(inv, &plugin.i18n.raw("cmd.rotate.usage"))?;
        return Ok(0);
    };
    if deg % 90 != 0 {
        reply(inv, &plugin.i18n.raw("errors.rotate_multiple_90"))?;
        return Ok(0);
    }
    let session = plugin.session(pc.std_id);
    let mut guard = session.lock();
    let Some(cb) = guard.clipboard.as_ref() else {
        reply(inv, &plugin.i18n.raw("errors.empty_clipboard_short"))?;
        return Ok(0);
    };
    let rotated = cb.rotated(deg);
    guard.clipboard = Some(rotated);
    let deg_s = deg.to_string();
    reply(
        inv,
        &plugin.i18n.get("cmd.rotate.done", &[("deg", &deg_s)]),
    )?;
    Ok(1)
}

fn cmd_flip(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let dir = match Direction::parse(args.split_whitespace().next(), pc.yaw, pc.pitch) {
        Ok(d) => d,
        Err(e) => {
            let err_s = e.to_string();
            reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
            return Ok(0);
        }
    };
    let session = plugin.session(pc.std_id);
    let mut guard = session.lock();
    let Some(cb) = guard.clipboard.as_ref() else {
        reply(inv, &plugin.i18n.raw("errors.empty_clipboard_short"))?;
        return Ok(0);
    };
    let flipped = cb.flipped(dir);
    guard.clipboard = Some(flipped);
    let dir_s = format!("{dir:?}");
    reply(
        inv,
        &plugin.i18n.get("cmd.flip.done", &[("dir", &dir_s)]),
    )?;
    Ok(1)
}

fn cmd_clear_clipboard(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    plugin.session(pc.std_id).lock().clipboard = None;
    reply(inv, &plugin.i18n.raw("cmd.clearclipboard.done"))?;
    Ok(1)
}

// ============================================================================
// History Commands
// ============================================================================

fn cmd_undo_redo(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
    is_undo: bool,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let count = args
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 50);

    let rt = plugin.runtime();
    let max_history = rt.config.history.size;
    let entries = {
        let session = plugin.session(pc.std_id);
        let mut guard = session.lock();
        if is_undo {
            guard.pop_undo(count)
        } else {
            guard.pop_redo(count)
        }
    };

    if entries.is_empty() {
        let key = if is_undo {
            "errors.nothing_to_undo"
        } else {
            "errors.nothing_to_redo"
        };
        reply(inv, &plugin.i18n.raw(key))?;
        return Ok(0);
    }

    for entry in entries {
        let world = World::find(&entry.world).unwrap_or(World(pc.world_handle));
        let replay_entry = entry.clone();
        let fast_mode = {
            let session = plugin.session(pc.std_id);
            let mut guard = session.lock();
            if is_undo {
                guard.push_redo(entry, max_history);
            } else {
                guard.restore_undo(entry, max_history);
            }
            guard.fast_mode
        };

        let _ = dispatch_history_replay(
            world,
            Some(pc.raw),
            replay_entry,
            is_undo,
            rt.plugin_cfg.blocks_per_tick,
            fast_mode,
        );
    }
    Ok(1)
}

fn cmd_clear_history(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    plugin.session(pc.std_id).lock().clear_history();
    reply(inv, &plugin.i18n.raw("cmd.clearhistory.done"))?;
    Ok(1)
}

// ============================================================================
// Schematic Commands
// ============================================================================

fn cmd_schem(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let Some((sub, rest)) = tokens.split_first() else {
        reply(inv, &plugin.i18n.raw("cmd.schem.usage"))?;
        return Ok(0);
    };

    let rt = plugin.runtime();
    let schem_dir = rt.schematics_dir.clone();
    let i18n = Arc::clone(&plugin.i18n);

    match sub.to_ascii_lowercase().as_str() {
        "list" | "ls" => {
            let reply_player = match inv.sender() {
                Sender::Player(p) => Some(p),
                _ => None,
            };
            let _ = scheduler::run_async(move || match list_schematics(&schem_dir) {
                Ok(names) if names.is_empty() => {
                    let msg = i18n.raw("cmd.schem.list_empty");
                    if let Some(p) = reply_player {
                        send_player_msg(p, &msg);
                    } else {
                        soulshale_plugin::info!("{msg}");
                    }
                }
                Ok(names) => {
                    let count = names.len().to_string();
                    let joined = names.join(", ");
                    let msg = i18n.get("cmd.schem.list", &[("count", &count), ("names", &joined)]);
                    if let Some(p) = reply_player {
                        send_player_msg(p, &msg);
                    } else {
                        soulshale_plugin::info!("{msg}");
                    }
                }
                Err(e) => {
                    if let Some(p) = reply_player {
                        let err_s = e.to_string();
                        send_player_msg(p, &i18n.get("errors.generic", &[("err", &err_s)]));
                    }
                }
            });
            Ok(1)
        }
        "save" => {
            let Some(pc) = require_player(plugin, inv) else {
                return Ok(0);
            };
            let Some(&name) = rest.first() else {
                reply(inv, &i18n.raw("cmd.schem.save_usage"))?;
                return Ok(0);
            };
            let Some(cb) = plugin.session(pc.std_id).lock().clipboard.clone() else {
                reply(inv, &i18n.raw("errors.empty_clipboard"))?;
                return Ok(0);
            };
            let name = name.to_owned();
            let raw_p = pc.raw;
            let _ = scheduler::run_async(move || match save_schematic(&schem_dir, &name, &cb) {
                Ok(path) => {
                    let vol = cb.volume().to_string();
                    let file = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("schematic.schem");
                    send_player_msg(
                        raw_p,
                        &i18n.get(
                            "cmd.schem.saved",
                            &[("name", &name), ("vol", &vol), ("file", file)],
                        ),
                    );
                }
                Err(e) => {
                    let err_s = e.to_string();
                    send_player_msg(raw_p, &i18n.get("errors.generic", &[("err", &err_s)]));
                }
            });
            Ok(1)
        }
        "load" => {
            let Some(pc) = require_player(plugin, inv) else {
                return Ok(0);
            };
            let Some(&name) = rest.first() else {
                reply(inv, &i18n.raw("cmd.schem.load_usage"))?;
                return Ok(0);
            };
            let name = name.to_owned();
            let raw_p = pc.raw;
            let std_id = pc.std_id;
            let sessions = Arc::clone(plugin.sessions());
            let _ = scheduler::run_async(move || match load_schematic(&schem_dir, &name) {
                Ok(cb) => {
                    let (w, h, l, vol) = (
                        cb.width.to_string(),
                        cb.height.to_string(),
                        cb.length.to_string(),
                        cb.volume().to_string(),
                    );
                    let entry = sessions
                        .entry(std_id)
                        .or_insert_with(|| Arc::new(parking_lot::Mutex::new(crate::session::EditSession::new())))
                        .clone();
                    entry.lock().clipboard = Some(cb);
                    send_player_msg(
                        raw_p,
                        &i18n.get(
                            "cmd.schem.loaded",
                            &[("name", &name), ("w", &w), ("h", &h), ("l", &l), ("vol", &vol)],
                        ),
                    );
                }
                Err(e) => {
                    let err_s = e.to_string();
                    send_player_msg(raw_p, &i18n.get("errors.generic", &[("err", &err_s)]));
                }
            });
            Ok(1)
        }
        "delete" | "del" | "rm" => {
            let Some(&name) = rest.first() else {
                reply(inv, &i18n.raw("cmd.schem.delete_usage"))?;
                return Ok(0);
            };
            let name = name.to_owned();
            let reply_player = match inv.sender() {
                Sender::Player(p) => Some(p),
                _ => None,
            };
            let _ = scheduler::run_async(move || match delete_schematic(&schem_dir, &name) {
                Ok(_) => {
                    let msg = i18n.get("cmd.schem.deleted", &[("name", &name)]);
                    if let Some(p) = reply_player {
                        send_player_msg(p, &msg);
                    } else {
                        soulshale_plugin::info!("{msg}");
                    }
                }
                Err(e) => {
                    if let Some(p) = reply_player {
                        let err_s = e.to_string();
                        send_player_msg(p, &i18n.get("errors.generic", &[("err", &err_s)]));
                    }
                }
            });
            Ok(1)
        }
        other => {
            reply(
                inv,
                &i18n.get("errors.unknown_schem_sub", &[("sub", other)]),
            )?;
            Ok(0)
        }
    }
}

// ============================================================================
// Navigation Commands (/thru, /jumpto, /up, /ascend, /descend, /ceil)
// ============================================================================

fn is_passable(w: &soulshale_plugin::WorldMut<'_>, pos: BlockPos) -> bool {
    w.block(pos)
        .ok()
        .and_then(|s| s.text().ok())
        .is_some_and(|t| !is_solid_id(&t))
}

fn cmd_jumpto(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let rt = plugin.runtime();
    let max_dist = f64::from(rt.config.navigation_wand.max_distance.max(100));
    let dir = look_vector(pc.yaw, pc.pitch);
    let end = Vec3 {
        x: pc.eye.x + dir.x * max_dist,
        y: pc.eye.y + dir.y * max_dist,
        z: pc.eye.z + dir.z * max_dist,
    };
    let w = ctx.world(pc.world_handle);
    let Ok(hit) = w.raytrace(pc.eye, end, raytrace_flag::BLOCKS, pc.raw) else {
        reply(inv, &plugin.i18n.raw("errors.raycast_failed"))?;
        return Ok(0);
    };
    if hit.kind != ray_hit::BLOCK {
        reply(inv, &plugin.i18n.raw("errors.no_block_in_sight"))?;
        return Ok(0);
    }
    let mut y = hit.block.y + 1;
    while !is_passable(&w, BlockPos { x: hit.block.x, y, z: hit.block.z })
        || !is_passable(&w, BlockPos { x: hit.block.x, y: y + 1, z: hit.block.z })
    {
        y += 1;
        if y > hit.block.y + 64 {
            break;
        }
    }
    let dest = Location {
        world: pc.world_handle,
        pos: Vec3 {
            x: f64::from(hit.block.x) + 0.5,
            y: f64::from(y),
            z: f64::from(hit.block.z) + 0.5,
        },
        yaw: pc.yaw,
        pitch: pc.pitch,
    };
    let _ = Player::new(pc.raw).move_to(&dest);
    reply(inv, &plugin.i18n.raw("cmd.nav.poof"))?;
    Ok(1)
}

fn cmd_thru(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let max_dist = f64::from(plugin.runtime().config.navigation_wand.max_distance.max(64));
    let dir = look_vector(pc.yaw, pc.pitch);
    let end = Vec3 {
        x: pc.eye.x + dir.x * max_dist,
        y: pc.eye.y + dir.y * max_dist,
        z: pc.eye.z + dir.z * max_dist,
    };
    let w = ctx.world(pc.world_handle);
    let Ok(hit) = w.raytrace(pc.eye, end, raytrace_flag::BLOCKS, pc.raw) else {
        reply(inv, &plugin.i18n.raw("errors.raycast_failed"))?;
        return Ok(0);
    };
    if hit.kind != ray_hit::BLOCK {
        reply(inv, &plugin.i18n.raw("errors.no_wall"))?;
        return Ok(0);
    }

    let mut step = 1.0_f64;
    while step <= max_dist {
        let cx = (hit.pos.x + dir.x * step).floor() as i32;
        let cy = (hit.pos.y + dir.y * step).floor() as i32;
        let cz = (hit.pos.z + dir.z * step).floor() as i32;
        if is_passable(&w, BlockPos { x: cx, y: cy, z: cz })
            && is_passable(&w, BlockPos { x: cx, y: cy + 1, z: cz })
        {
            let dest = Location {
                world: pc.world_handle,
                pos: Vec3 {
                    x: f64::from(cx) + 0.5,
                    y: f64::from(cy),
                    z: f64::from(cz) + 0.5,
                },
                yaw: pc.yaw,
                pitch: pc.pitch,
            };
            let _ = Player::new(pc.raw).move_to(&dest);
            reply(inv, &plugin.i18n.raw("cmd.nav.whoosh"))?;
            return Ok(1);
        }
        step += 1.0;
    }
    reply(inv, &plugin.i18n.raw("errors.no_space_past_wall"))?;
    Ok(0)
}

fn cmd_up(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some(Ok(height)) = args.split_whitespace().next().map(str::parse::<i32>) else {
        reply(inv, &plugin.i18n.raw("cmd.up.usage"))?;
        return Ok(0);
    };
    if height == 0 {
        reply(inv, &plugin.i18n.raw("errors.height_nonzero"))?;
        return Ok(0);
    }
    let target_y = pc.block_pos.y + height;
    let support = BlockPos {
        x: pc.block_pos.x,
        y: target_y - 1,
        z: pc.block_pos.z,
    };
    let w = ctx.world(pc.world_handle);
    if is_passable(&w, support)
        && let Ok(glass) = BlockState::parse("minecraft:glass")
    {
        let _ = w.set_block_quietly(support, glass);
    }
    let dest = Location {
        world: pc.world_handle,
        pos: Vec3 {
            x: f64::from(pc.block_pos.x) + 0.5,
            y: f64::from(target_y),
            z: f64::from(pc.block_pos.z) + 0.5,
        },
        yaw: pc.yaw,
        pitch: pc.pitch,
    };
    let _ = Player::new(pc.raw).move_to(&dest);
    reply(inv, &plugin.i18n.raw("cmd.nav.whoosh"))?;
    Ok(1)
}

fn cmd_ascend_descend(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
    ascend: bool,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let levels = args
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 32);

    let mut min_y = -64i32;
    let mut max_y = 319i32;
    let _ = World(pc.world_handle).info(|info| {
        min_y = info.min_y;
        max_y = info.min_y + i32::try_from(info.height).unwrap_or(384) - 1;
    });

    let w = ctx.world(pc.world_handle);
    let mut cur_y = pc.block_pos.y;
    let mut moved = 0usize;

    for _ in 0..levels {
        let mut found = None;
        if ascend {
            let mut saw_solid = false;
            for y in (cur_y + 1)..=(max_y - 2) {
                let floor_solid = !is_passable(&w, BlockPos { x: pc.block_pos.x, y, z: pc.block_pos.z });
                if floor_solid {
                    saw_solid = true;
                }
                if saw_solid
                    && floor_solid
                    && is_passable(&w, BlockPos { x: pc.block_pos.x, y: y + 1, z: pc.block_pos.z })
                    && is_passable(&w, BlockPos { x: pc.block_pos.x, y: y + 2, z: pc.block_pos.z })
                {
                    found = Some(y + 1);
                    break;
                }
            }
        } else {
            let mut saw_air_below = false;
            for y in (min_y..=(cur_y - 2)).rev() {
                let solid = !is_passable(&w, BlockPos { x: pc.block_pos.x, y, z: pc.block_pos.z });
                if !solid {
                    saw_air_below = true;
                } else if saw_air_below
                    && is_passable(&w, BlockPos { x: pc.block_pos.x, y: y + 1, z: pc.block_pos.z })
                    && is_passable(&w, BlockPos { x: pc.block_pos.x, y: y + 2, z: pc.block_pos.z })
                {
                    found = Some(y + 1);
                    break;
                }
            }
        }
        if let Some(ny) = found {
            cur_y = ny;
            moved += 1;
        } else {
            break;
        }
    }

    if moved == 0 {
        reply(inv, &plugin.i18n.raw("errors.no_floor"))?;
        return Ok(0);
    }
    let dest = Location {
        world: pc.world_handle,
        pos: Vec3 {
            x: f64::from(pc.block_pos.x) + 0.5,
            y: f64::from(cur_y),
            z: f64::from(pc.block_pos.z) + 0.5,
        },
        yaw: pc.yaw,
        pitch: pc.pitch,
    };
    let _ = Player::new(pc.raw).move_to(&dest);
    let key = if ascend {
        "cmd.nav.ascended"
    } else {
        "cmd.nav.descended"
    };
    let count_s = moved.to_string();
    reply(inv, &plugin.i18n.get(key, &[("count", &count_s)]))?;
    Ok(1)
}

fn cmd_ceil(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let clearance = args
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0)
        .clamp(0, 64);

    let mut max_y = 319i32;
    let _ = World(pc.world_handle).info(|info| {
        max_y = info.min_y + i32::try_from(info.height).unwrap_or(384) - 1;
    });

    let w = ctx.world(pc.world_handle);
    let mut ceiling_y = None;
    for y in (pc.block_pos.y + 2)..=max_y {
        if !is_passable(&w, BlockPos { x: pc.block_pos.x, y, z: pc.block_pos.z }) {
            ceiling_y = Some(y);
            break;
        }
    }
    let Some(ceil_y) = ceiling_y else {
        reply(inv, &plugin.i18n.raw("errors.no_ceiling"))?;
        return Ok(0);
    };
    let target_y = (ceil_y - 2 - clearance).max(pc.block_pos.y);
    let support = BlockPos {
        x: pc.block_pos.x,
        y: target_y - 1,
        z: pc.block_pos.z,
    };
    if is_passable(&w, support)
        && let Ok(glass) = BlockState::parse("minecraft:glass")
    {
        let _ = w.set_block_quietly(support, glass);
    }
    let dest = Location {
        world: pc.world_handle,
        pos: Vec3 {
            x: f64::from(pc.block_pos.x) + 0.5,
            y: f64::from(target_y),
            z: f64::from(pc.block_pos.z) + 0.5,
        },
        yaw: pc.yaw,
        pitch: pc.pitch,
    };
    let _ = Player::new(pc.raw).move_to(&dest);
    reply(inv, &plugin.i18n.raw("cmd.nav.whoosh"))?;
    Ok(1)
}

// ============================================================================
// Admin / Info Commands (/we, /worldedit)
// ============================================================================

fn cmd_worldedit(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let i18n: &I18n = &plugin.i18n;
    let sub = args.split_whitespace().next().unwrap_or("help");
    match sub.to_ascii_lowercase().as_str() {
        "reload" => {
            let fresh = plugin.reload_runtime();
            if let Some(ref warn) = fresh.load_warning {
                reply(inv, &i18n.get("cmd.admin.warn", &[("warn", warn)]))?;
            }
            let hist = fresh.config.history.size.to_string();
            let dis = fresh.config.limits.disallowed_blocks.len().to_string();
            reply(
                inv,
                &i18n.get(
                    "cmd.admin.reloaded",
                    &[
                        ("wand", &fresh.config.wand_item),
                        ("history", &hist),
                        ("disallowed", &dis),
                    ],
                ),
            )?;
            Ok(1)
        }
        "version" | "ver" => {
            let rt = plugin.runtime();
            let dir = rt.schematics_dir.display().to_string();
            reply(
                inv,
                &i18n.get(
                    "cmd.admin.version",
                    &[("version", env!("CARGO_PKG_VERSION")), ("dir", &dir)],
                ),
            )?;
            Ok(1)
        }
        _ => {
            for key in ["help.selection", "help.region", "help.shapes", "help.nav"] {
                reply(inv, &i18n.raw(key))?;
            }
            Ok(1)
        }
    }
}

fn parse_radius_arg(args: &str, default: i32, max_allowed: i32) -> i32 {
    let raw = args
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(default);
    let cap = if max_allowed > 0 { max_allowed } else { 128 };
    raw.clamp(1, cap)
}

fn nearby_box(center: Vec3i, radius: i32) -> Cuboid {
    Cuboid::from_corners(
        Vec3i::new(center.x - radius, center.y - radius, center.z - radius),
        Vec3i::new(center.x + radius, center.y + radius, center.z + radius),
    )
}

fn cmd_drain(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let rt = plugin.runtime();
    let radius = parse_radius_arg(args, 10, rt.config.limits.max_radius);
    let area = nearby_box(pc.block_pos, radius);
    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, area)?;
    let positions: Vec<Vec3i> = area
        .iter_blocks()
        .zip(states.iter())
        .filter_map(|(pos, st)| {
            let base = base_block_id(st);
            (base == "minecraft:water"
                || base == "minecraft:lava"
                || base == "minecraft:bubble_column"
                || base == "minecraft:kelp"
                || base == "minecraft:kelp_plant"
                || base == "minecraft:seagrass"
                || base == "minecraft:tall_seagrass")
                .then_some(pos)
        })
        .collect();
    apply_pattern_positions(
        plugin,
        inv,
        &pc,
        pc.world_name.clone(),
        positions,
        "minecraft:air",
        "//drain",
    )
}

fn cmd_extinguish(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let rt = plugin.runtime();
    let radius = parse_radius_arg(args, 40, rt.config.limits.max_radius);
    let area = nearby_box(pc.block_pos, radius);
    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, area)?;
    let positions: Vec<Vec3i> = area
        .iter_blocks()
        .zip(states.iter())
        .filter_map(|(pos, st)| {
            let base = base_block_id(st);
            (base == "minecraft:fire" || base == "minecraft:soul_fire").then_some(pos)
        })
        .collect();
    apply_pattern_positions(
        plugin,
        inv,
        &pc,
        pc.world_name.clone(),
        positions,
        "minecraft:air",
        "//extinguish",
    )
}

fn cmd_fix_liquid(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
    liquid_id: &'static str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let rt = plugin.runtime();
    let radius = parse_radius_arg(args, 15, rt.config.limits.max_radius);
    let area = nearby_box(pc.block_pos, radius);
    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, area)?;
    let positions: Vec<Vec3i> = area
        .iter_blocks()
        .zip(states.iter())
        .filter_map(|(pos, st)| {
            (base_block_id(st) == liquid_id && !st.contains("[level=0")).then_some(pos)
        })
        .collect();
    let label = if liquid_id.contains("lava") {
        "//fixlava"
    } else {
        "//fixwater"
    };
    apply_pattern_positions(
        plugin,
        inv,
        &pc,
        pc.world_name.clone(),
        positions,
        liquid_id,
        label,
    )
}

fn cmd_naturalize(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let rt = plugin.runtime();
    let bypass = has_admin_bypass(inv);
    if let Err(e) = check_block_limit(&rt.config, cuboid.volume() as usize, bypass) {
        let err_s = e.to_string();
        reply(inv, &plugin.i18n.get("errors.generic", &[("err", &err_s)]))?;
        return Ok(0);
    }
    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let (dx, dy, dz) = cuboid.dimensions();
    let (sx, sy, sz) = (dx as usize, dy as usize, dz as usize);
    let idx = |x: usize, y: usize, z: usize| (y * sz + z) * sx + x;
    let mut edits = Vec::new();
    for z in 0..sz {
        for x in 0..sx {
            let mut depth = 0usize;
            for y in (0..sy).rev() {
                let st = &states[idx(x, y, z)];
                if is_air_id(st) {
                    depth = 0;
                    continue;
                }
                let target = if depth == 0 {
                    "minecraft:grass_block"
                } else if depth <= 3 {
                    "minecraft:dirt"
                } else {
                    "minecraft:stone"
                };
                depth += 1;
                if base_block_id(st) != target {
                    edits.push(PlannedEdit {
                        pos: Vec3i::new(
                            cuboid.min.x + x as i32,
                            cuboid.min.y + y as i32,
                            cuboid.min.z + z as i32,
                        ),
                        state: target.to_owned(),
                    });
                }
            }
        }
    }
    let _ = dispatch_edits(
        world_name,
        World(pc.world_handle),
        Some(pc.raw),
        pc.std_id,
        Arc::clone(plugin.sessions()),
        "//naturalize".to_owned(),
        edits,
        rt.plugin_cfg.blocks_per_tick,
        rt.config.history.size,
        true,
        None,
    );
    Ok(1)
}

fn cmd_overlay(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((world_name, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let pat = args.trim();
    if pat.is_empty() {
        reply(inv, &plugin.i18n.raw("cmd.overlay.usage"))?;
        return Ok(0);
    }
    let w = ctx.world(pc.world_handle);
    let states = read_box_states(&w, cuboid)?;
    let (dx, dy, dz) = cuboid.dimensions();
    let (sx, sy, sz) = (dx as usize, dy as usize, dz as usize);
    let idx = |x: usize, y: usize, z: usize| (y * sz + z) * sx + x;
    let mut positions = Vec::new();
    for z in 0..sz {
        for x in 0..sx {
            for y in (0..sy).rev() {
                if !is_air_id(&states[idx(x, y, z)]) {
                    if y + 1 < sy && is_air_id(&states[idx(x, y + 1, z)]) {
                        positions.push(Vec3i::new(
                            cuboid.min.x + x as i32,
                            cuboid.min.y + (y + 1) as i32,
                            cuboid.min.z + z as i32,
                        ));
                    }
                    break;
                }
            }
        }
    }
    apply_pattern_positions(plugin, inv, &pc, world_name, positions, pat, "//overlay")
}

// ============================================================================
// Selection Modes, Fast Mode, Biomes, Brushes, Super-Pickaxe, Regen & CUI
// ============================================================================

fn cmd_sel(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let trimmed = args.trim();
    if trimmed.is_empty() {
        plugin.session(pc.std_id).lock().clear_selection();
        reply(inv, &plugin.i18n.raw("cmd.desel.done"))?;
        return Ok(1);
    }
    let Some(mode) = SelectionMode::parse(trimmed) else {
        reply(
            inv,
            &format!(
                "&dRegionEdit &c- Unknown selection mode '{trimmed}' (cuboid|extend|poly|ellipsoid|sphere|cyl|convex)."
            ),
        )?;
        return Ok(0);
    };
    let session = plugin.session(pc.std_id);
    session.lock().set_selection_mode(mode);
    reply(
        inv,
        &format!("&dRegionEdit &f- Selection mode set to &a{}&f.", mode.name()),
    )?;
    Ok(1)
}

fn cmd_fast(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let session = plugin.session(pc.std_id);
    let mut g = session.lock();
    let next = match args.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" => true,
        "off" | "false" | "0" => false,
        _ => !g.fast_mode,
    };
    g.fast_mode = next;
    let label = if next {
        "&aON (FAWE section batch, no neighbour updates)"
    } else {
        "&eOFF (Vanilla block updates enabled)"
    };
    reply(inv, &format!("&dRegionEdit &f- Fast mode: {label}&f."))?;
    Ok(1)
}

fn cmd_setbiome(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some((_, cuboid)) = require_selection(plugin, inv, &pc) else {
        return Ok(0);
    };
    let raw_biome = args.trim();
    if raw_biome.is_empty() {
        reply(inv, "&dRegionEdit &c- Usage: //setbiome <biome>")?;
        return Ok(0);
    }
    let biome_key = if raw_biome.contains(':') {
        raw_biome.to_ascii_lowercase()
    } else {
        format!("minecraft:{}", raw_biome.to_ascii_lowercase())
    };
    let key = match Key::of(&biome_key) {
        Ok(k) => k,
        Err(e) => {
            reply(
                inv,
                &format!("&dRegionEdit &c- Invalid biome key '{biome_key}': {e}"),
            )?;
            return Ok(0);
        }
    };
    let area = BlockBox {
        min: to_block_pos(cuboid.min),
        max: to_block_pos(cuboid.max),
    };
    let world_h = pc.world_handle;
    let p_raw = pc.raw;
    let biome_name = biome_key.clone();
    let _ = scheduler::run_on(Owner::World(world_h), 0, move |wctx| {
        let w = wctx.world(world_h);
        let min_cx = area.min.x.div_euclid(16);
        let max_cx = area.max.x.div_euclid(16);
        let min_cz = area.min.z.div_euclid(16);
        let max_cz = area.max.z.div_euclid(16);
        for cx in min_cx..=max_cx {
            for cz in min_cz..=max_cz {
                let _ = soulshale_plugin::raw::chunks::load(wctx, world_h, cx, cz);
            }
        }
        match w.set_biome(area, key) {
            Ok(()) => send_player_msg(
                p_raw,
                &format!("&dRegionEdit &f- Biome set to &a{biome_name}&f."),
            ),
            Err(e) => send_player_msg(
                p_raw,
                &format!("&dRegionEdit &c- Failed to set biome '{biome_name}': {e}"),
            ),
        }
        Ok(())
    });
    Ok(1)
}

fn held_item_id(ctx: &Ctx<'_>, player: Uuid) -> Option<String> {
    let stack = ctx.player(player).slot("weapon.mainhand").ok()?;
    if stack.is_empty() {
        return None;
    }
    let name = stack.kind().ok()?.name().ok()?;
    Some(crate::config::normalize_id(&name))
}

fn cmd_brush(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some(item_id) = held_item_id(ctx, pc.raw) else {
        reply(inv, "&dRegionEdit &c- Hold a tool item in your main hand to bind a brush.")?;
        return Ok(0);
    };
    let rt = plugin.runtime();
    let max_r = if has_admin_bypass(inv) {
        32
    } else {
        rt.config.limits.max_brush_radius
    };
    match parse_brush_args(args, max_r) {
        Ok(None) => {
            plugin.session(pc.std_id).lock().brushes.remove(&item_id);
            reply(inv, &format!("&dRegionEdit &f- Unbound brush from &7{item_id}&f."))?;
            Ok(1)
        }
        Ok(Some(kind)) => {
            let desc = format!("{kind:?}");
            plugin
                .session(pc.std_id)
                .lock()
                .brushes
                .insert(item_id.clone(), BrushBinding { kind, mask: None });
            reply(
                inv,
                &format!("&dRegionEdit &f- Bound brush &a{desc}&f to &7{item_id}&f."),
            )?;
            Ok(1)
        }
        Err(e) => {
            reply(inv, &format!("&dRegionEdit &c- {e}"))?;
            Ok(0)
        }
    }
}

fn cmd_mask(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Some(item_id) = held_item_id(ctx, pc.raw) else {
        reply(inv, "&dRegionEdit &c- Hold your brush item to set a mask.")?;
        return Ok(0);
    };
    let trimmed = args.trim();
    let session = plugin.session(pc.std_id);
    let mut g = session.lock();
    let Some(binding) = g.brushes.get_mut(&item_id) else {
        reply(inv, "&dRegionEdit &c- No brush bound to the held item (use //br first).")?;
        return Ok(0);
    };
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("clear") || trimmed.eq_ignore_ascii_case("none") {
        binding.mask = None;
        reply(inv, "&dRegionEdit &f- Brush mask cleared.")?;
        return Ok(1);
    }
    if let Err(e) = Mask::parse(trimmed) {
        reply(inv, &format!("&dRegionEdit &c- {e}"))?;
        return Ok(0);
    }
    binding.mask = Some(trimmed.to_owned());
    reply(inv, &format!("&dRegionEdit &f- Brush mask set to &a{trimmed}&f."))?;
    Ok(1)
}

fn cmd_mat(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let trimmed = args.trim();
    if trimmed.is_empty() {
        reply(inv, "&dRegionEdit &c- Usage: //mat <pattern>")?;
        return Ok(0);
    }
    if let Err(e) = Pattern::parse(trimmed) {
        reply(inv, &format!("&dRegionEdit &c- {e}"))?;
        return Ok(0);
    }
    let Some(item_id) = held_item_id(ctx, pc.raw) else {
        reply(inv, "&dRegionEdit &c- Hold your brush item.")?;
        return Ok(0);
    };
    let session = plugin.session(pc.std_id);
    let mut g = session.lock();
    let Some(binding) = g.brushes.get_mut(&item_id) else {
        reply(inv, "&dRegionEdit &c- No brush bound to the held item.")?;
        return Ok(0);
    };
    if binding.set_pattern(trimmed.to_owned()) {
        reply(inv, &format!("&dRegionEdit &f- Brush pattern set to &a{trimmed}&f."))?;
        Ok(1)
    } else {
        reply(inv, "&dRegionEdit &c- This brush does not take a block pattern.")?;
        Ok(0)
    }
}

fn cmd_size_or_brush(
    plugin: &RegionEdit,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return cmd_size(plugin, ctx, inv, args);
    }
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let Ok(next_r) = trimmed.parse::<i32>() else {
        return cmd_size(plugin, ctx, inv, args);
    };
    let rt = plugin.runtime();
    let max_r = if has_admin_bypass(inv) {
        32
    } else {
        rt.config.limits.max_brush_radius
    };
    let clamped = next_r.clamp(1, max_r.max(1));
    let Some(item_id) = held_item_id(ctx, pc.raw) else {
        return cmd_size(plugin, ctx, inv, args);
    };
    let session = plugin.session(pc.std_id);
    let mut g = session.lock();
    if let Some(binding) = g.brushes.get_mut(&item_id)
        && binding.set_radius(clamped)
    {
        reply(inv, &format!("&dRegionEdit &f- Brush radius set to &a{clamped}&f."))?;
        return Ok(1);
    }
    drop(g);
    cmd_size(plugin, ctx, inv, args)
}

fn cmd_super_pickaxe(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let rt = plugin.runtime();
    let max_sz = if has_admin_bypass(inv) {
        16
    } else {
        rt.config.limits.max_super_pickaxe_size
    };
    match parse_super_pickaxe_args(args, max_sz) {
        Ok(mode) => {
            plugin.session(pc.std_id).lock().super_pickaxe = mode;
            reply(inv, &format!("&dRegionEdit &f- Super-pickaxe mode: &a{mode:?}&f."))?;
            Ok(1)
        }
        Err(e) => {
            reply(inv, &format!("&dRegionEdit &c- {e}"))?;
            Ok(0)
        }
    }
}

fn cmd_regen(
    _plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    _args: &str,
) -> Result<i32> {
    // Honest ABI check: `soulshale.chunks` (v1.13) exposes read/write/capture/request/unload/refresh,
    // but has NO chunk re-generation API from world seed (cannot wipe+regen an existing chunk).
    reply(
        inv,
        "&dRegionEdit &e- //regen is not supported yet: Soulshale ABI `soulshale.chunks` (1.13) does not expose chunk regeneration from seed.",
    )?;
    Ok(0)
}

fn cmd_cui(
    plugin: &RegionEdit,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &str,
) -> Result<i32> {
    let Some(pc) = require_player(plugin, inv) else {
        return Ok(0);
    };
    let session = plugin.session(pc.std_id);
    let (enabled, p1, p2) = {
        let mut g = session.lock();
        g.cui_enabled = match args.trim().to_ascii_lowercase().as_str() {
            "on" | "true" => true,
            "off" | "false" => false,
            _ => !g.cui_enabled,
        };
        (g.cui_enabled, g.pos1, g.pos2)
    };
    if enabled {
        let _ = Player::new(pc.raw).plugin_message("minecraft:register", b"worldedit:cui");
        send_cui_cuboid(pc.raw, true, p1, p2);
        reply(inv, "&dRegionEdit &f- WorldEdit CUI (&7worldedit:cui&f): &aON&f.")?;
    } else {
        reply(inv, "&dRegionEdit &f- WorldEdit CUI: &cOFF&f.")?;
    }
    Ok(1)
}
