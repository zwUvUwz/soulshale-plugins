//! Wand tool (`wooden_axe` default), navigation wand (`compass` default), brushes (`//br`),
//! super-pickaxe (`//sp`), and session cleanup.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use rand::rng;
use soulshale_plugin::abi::events::interact;
use soulshale_plugin::abi::worlds::{ray_hit, raytrace_flag};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{BlockState, ItemRef};

use crate::RegionEdit;
use crate::commands::{PERM_NAVIGATION_ALL, PERM_REGION_ALL, PERM_WAND, PERM_WILDCARD, look_vector};
use crate::config::{base_block_id, normalize_id};
use crate::editor::{
    PlannedEdit, check_block_limit, check_disallowed_blocks, dispatch_edits, send_player_msg,
    to_vec3i,
};
use crate::geometry::{Vec3i, cylinder_positions, sphere_positions};
use crate::pattern::{Mask, Pattern, is_air_id};
use crate::tools::{BrushKind, SuperPickaxeMode, send_cui_cuboid};

fn to_std_uuid(raw: Uuid) -> uuid::Uuid {
    uuid::Uuid::from_bytes(uuid_to_bytes(raw))
}

fn is_nil_uuid(raw: Uuid) -> bool {
    raw.hi == 0 && raw.lo == 0
}

fn matches_item_ref(item: ItemRef<'_>, expected_id: &str) -> bool {
    item_ref_id(item).is_some_and(|id| id == expected_id)
}

fn item_ref_id(item: ItemRef<'_>) -> Option<String> {
    if item.is_empty() {
        return None;
    }
    let kind = item.kind().ok()?;
    let name = kind.name().ok()?;
    Some(normalize_id(&name))
}

fn item_stack_id(item: &ItemStack) -> Option<String> {
    if item.is_empty() {
        return None;
    }
    let kind = item.kind().ok()?;
    let name = kind.name().ok()?;
    Some(normalize_id(&name))
}

fn matches_item_stack(item: &ItemStack, expected_id: &str) -> bool {
    item_stack_id(item).is_some_and(|id| id == expected_id)
}

fn is_pickaxe(item_id: &str) -> bool {
    item_id.ends_with("_pickaxe")
}

fn has_any_perm(player: Player, nodes: &[&str]) -> bool {
    nodes
        .iter()
        .any(|node| player.has_permission(node).unwrap_or(false))
}

/// Registers wand selection interceptors, navigation wand actions, brushes, super-pickaxe,
/// and player leave cleanup.
pub fn register_listeners(load: &mut Load<RegionEdit, soulshale_plugin::Concurrent>) -> Result<()> {
    // 1. Wand, Navigation-wand, and Brush interactions (LOWEST so we cancel before block actions).
    load.on::<event::PlayerInteract>()
        .priority(Priority::LOWEST)
        .handle(|plugin, ctx, ev| {
            let p = ev.player();
            if is_nil_uuid(p) {
                return Ok(());
            }
            let act = ev.action();
            let rt = plugin.runtime();
            let player = Player::new(p);

            // Selection wand (left-click = pos1, right-click = pos2).
            if (act == interact::LEFT_CLICK_BLOCK || act == interact::USE_ON_BLOCK)
                && matches_item_ref(ev.item(), &rt.config.wand_item)
                && has_any_perm(player, &[PERM_WAND, PERM_WILDCARD])
            {
                ev.cancel();
                let world_name = plugin
                    .world_name(ev.world())
                    .unwrap_or_else(|| "world".to_owned());
                let pos = to_vec3i(ev.pos());
                let std_id = to_std_uuid(p);
                let session_arc = plugin.session(std_id);
                let (maybe_box, cui_on, p1, p2, mode_name) = {
                    let mut session = session_arc.lock();
                    let b = if act == interact::LEFT_CLICK_BLOCK {
                        session.set_pos1(&world_name, pos)
                    } else {
                        session.set_pos2(&world_name, pos)
                    };
                    (
                        b,
                        session.cui_enabled,
                        session.pos1,
                        session.pos2,
                        session.selection_mode.name(),
                    )
                };
                send_cui_cuboid(p, cui_on, p1, p2);
                let label = if act == interact::LEFT_CLICK_BLOCK {
                    "First"
                } else {
                    "Second"
                };
                let suffix = maybe_box
                    .map(|b| format!(" ({} block(s), {mode_name})", b.volume()))
                    .unwrap_or_default();
                send_player_msg(
                    p,
                    &format!(
                        "&dRegionEdit &f- {label} position set to ({}, {}, {}){suffix}.",
                        pos.x, pos.y, pos.z
                    ),
                );
                return Ok(());
            }

            // Brush right-click tool (`//br sphere|cyl|smooth|clipboard`).
            if (act == interact::USE_ITEM || act == interact::USE_ON_BLOCK)
                && has_any_perm(player, &[PERM_REGION_ALL, PERM_WILDCARD])
                && let Some(held_id) = item_ref_id(ev.item())
            {
                let std_id = to_std_uuid(p);
                let (binding_opt, cb_opt) = {
                    let s_arc = plugin.session(std_id);
                    let g = s_arc.lock();
                    (g.brushes.get(&held_id).cloned(), g.clipboard.clone())
                };
                if let Some(binding) = binding_opt {
                    let Ok(ppos) = player.position() else {
                        return Ok(());
                    };
                    let dir = look_vector(ppos.yaw, ppos.pitch);
                    let end = Vec3 {
                        x: ppos.eye.x + dir.x * 160.0,
                        y: ppos.eye.y + dir.y * 160.0,
                        z: ppos.eye.z + dir.z * 160.0,
                    };
                    let w = ctx.world(ev.world());
                    let Ok(hit) = w.raytrace(ppos.eye, end, raytrace_flag::BLOCKS, p) else {
                        return Ok(());
                    };
                    if hit.kind != ray_hit::BLOCK {
                        return Ok(());
                    }
                    ev.cancel();
                    let center = to_vec3i(hit.block);
                    let world_name = plugin
                        .world_name(ev.world())
                        .unwrap_or_else(|| "world".to_owned());
                    let mask = binding.mask.as_deref().and_then(|m| Mask::parse(m).ok());
                    let bypass = player.has_permission(PERM_WILDCARD).unwrap_or(false)
                        || player.has_permission("regionedit.admin").unwrap_or(false);
                    apply_brush_stroke(
                        plugin,
                        &w,
                        ev.world(),
                        world_name,
                        p,
                        std_id,
                        center,
                        &binding.kind,
                        mask.as_ref(),
                        cb_opt.as_ref(),
                        bypass,
                    );
                    return Ok(());
                }
            }

            // Navigation wand (compass default): left-click = jumpto, right-click = thru.
            if (act == interact::LEFT_CLICK_AIR
                || act == interact::LEFT_CLICK_BLOCK
                || act == interact::USE_ITEM
                || act == interact::USE_ON_BLOCK)
                && matches_item_ref(ev.item(), &rt.config.navigation_wand.item)
                && has_any_perm(player, &[PERM_NAVIGATION_ALL, PERM_WILDCARD])
            {
                let Ok(ppos) = player.position() else {
                    return Ok(());
                };
                let max_dist = f64::from(rt.config.navigation_wand.max_distance);
                let dir = look_vector(ppos.yaw, ppos.pitch);
                let end = Vec3 {
                    x: ppos.eye.x + dir.x * max_dist,
                    y: ppos.eye.y + dir.y * max_dist,
                    z: ppos.eye.z + dir.z * max_dist,
                };
                let w = ctx.world(ev.world());
                let Ok(hit) = w.raytrace(ppos.eye, end, raytrace_flag::BLOCKS, p) else {
                    return Ok(());
                };
                if hit.kind != ray_hit::BLOCK {
                    return Ok(());
                }

                ev.cancel();
                let is_left =
                    act == interact::LEFT_CLICK_AIR || act == interact::LEFT_CLICK_BLOCK;
                if is_left {
                    // Jump on top of hit block.
                    let dest = Location {
                        world: ev.world(),
                        pos: Vec3 {
                            x: f64::from(hit.block.x) + 0.5,
                            y: f64::from(hit.block.y) + 1.0,
                            z: f64::from(hit.block.z) + 0.5,
                        },
                        yaw: ppos.yaw,
                        pitch: ppos.pitch,
                    };
                    let _ = player.move_to(&dest);
                } else {
                    // Thru: step past the solid wall along look ray until 2 air blocks found.
                    let mut step = 1.0_f64;
                    while step <= max_dist {
                        let cx = (hit.pos.x + dir.x * step).floor() as i32;
                        let cy = (hit.pos.y + dir.y * step).floor() as i32;
                        let cz = (hit.pos.z + dir.z * step).floor() as i32;
                        let feet_air = w
                            .block(BlockPos {
                                x: cx,
                                y: cy,
                                z: cz,
                            })
                            .ok()
                            .and_then(|s| s.text().ok())
                            .is_some_and(|t| is_air_id(&t));
                        let head_air = w
                            .block(BlockPos {
                                x: cx,
                                y: cy + 1,
                                z: cz,
                            })
                            .ok()
                            .and_then(|s| s.text().ok())
                            .is_some_and(|t| is_air_id(&t));
                        if feet_air && head_air {
                            let dest = Location {
                                world: ev.world(),
                                pos: Vec3 {
                                    x: f64::from(cx) + 0.5,
                                    y: f64::from(cy),
                                    z: f64::from(cz) + 0.5,
                                },
                                yaw: ppos.yaw,
                                pitch: ppos.pitch,
                            };
                            let _ = player.move_to(&dest);
                            break;
                        }
                        step += 1.0;
                    }
                }
            }

            Ok(())
        })?;

    // 2. Cancel accidental block break when holding the selection wand; run super-pickaxe (`//sp`).
    load.on::<event::BlockBreak>()
        .priority(Priority::LOWEST)
        .handle(|plugin, ctx, ev| {
            let p = ev.player();
            if is_nil_uuid(p) {
                return Ok(());
            }
            let rt = plugin.runtime();
            let player = Player::new(p);
            let Ok(held) = ctx.player(p).slot("weapon.mainhand") else {
                return Ok(());
            };
            if has_any_perm(player, &[PERM_WAND, PERM_WILDCARD])
                && matches_item_stack(&held, &rt.config.wand_item)
            {
                ev.cancel();
                return Ok(());
            }

            // Super-pickaxe (`//sp single|area|recursive`).
            if let Some(held_id) = item_stack_id(&held)
                && is_pickaxe(&held_id)
                && has_any_perm(player, &[PERM_REGION_ALL, PERM_WILDCARD])
            {
                let std_id = to_std_uuid(p);
                let sp_mode = plugin.session(std_id).lock().super_pickaxe;
                if sp_mode != SuperPickaxeMode::Off {
                    let origin = to_vec3i(ev.pos());
                    let w = ctx.world(ev.world());
                    let world_name = plugin
                        .world_name(ev.world())
                        .unwrap_or_else(|| "world".to_owned());
                    let positions = collect_super_pickaxe_positions(&w, origin, sp_mode);
                    if !positions.is_empty() {
                        ev.cancel();
                        let edits: Vec<PlannedEdit> = positions
                            .into_iter()
                            .map(|pos| PlannedEdit {
                                pos,
                                state: "minecraft:air".to_owned(),
                            })
                            .collect();
                        let _ = dispatch_edits(
                            world_name,
                            World(ev.world()),
                            None,
                            std_id,
                            Arc::clone(plugin.sessions()),
                            "//sp".to_owned(),
                            edits,
                            rt.plugin_cfg.blocks_per_tick,
                            rt.config.history.size,
                            true,
                            None,
                        );
                    }
                }
            }
            Ok(())
        })?;

    // 3. Cancel accidental block place when holding the selection wand.
    load.on::<event::BlockPlace>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            let p = ev.player();
            if is_nil_uuid(p) {
                return Ok(());
            }
            let rt = plugin.runtime();
            let player = Player::new(p);
            if !has_any_perm(player, &[PERM_WAND, PERM_WILDCARD]) {
                return Ok(());
            }
            if matches_item_ref(ev.item(), &rt.config.wand_item) {
                ev.cancel();
            }
            Ok(())
        })?;

    // 4. Prune completely empty sessions on disconnect.
    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let std_id = to_std_uuid(ev.player());
            let should_drop = plugin
                .sessions()
                .get(&std_id)
                .map(|s| {
                    let g = s.lock();
                    g.clipboard.is_none()
                        && g.brushes.is_empty()
                        && g.super_pickaxe == SuperPickaxeMode::Off
                        && g.undo_stack.is_empty()
                        && g.redo_stack.is_empty()
                        && g.pos1.is_none()
                        && g.pos2.is_none()
                })
                .unwrap_or(false);
            if should_drop {
                plugin.sessions().remove(&std_id);
            }
            Ok(())
        })?;

    Ok(())
}

#[allow(clippy::too_many_arguments, reason = "brush execution helper passing player/world/mask context")]
fn apply_brush_stroke(
    plugin: &RegionEdit,
    w: &soulshale_plugin::WorldMut<'_>,
    world_handle: WorldHandle,
    world_name: String,
    player_raw: Uuid,
    std_id: uuid::Uuid,
    center: Vec3i,
    kind: &BrushKind,
    mask: Option<&Mask>,
    clipboard: Option<&crate::clipboard::Clipboard>,
    bypass: bool,
) {
    let rt = plugin.runtime();
    let mut r = rng();
    let mut edits: Vec<PlannedEdit> = Vec::new();

    match kind {
        BrushKind::Sphere {
            pattern,
            radius,
            hollow,
        } => {
            let Ok(pat) = Pattern::parse(pattern) else {
                return;
            };
            if check_disallowed_blocks(&rt.config, &pat.explicit_blocks(), bypass).is_err() {
                send_player_msg(player_raw, "&dRegionEdit &c- Brush pattern contains disallowed block.");
                return;
            }
            let r_f = f64::from(*radius);
            let positions = sphere_positions(center, r_f, r_f, r_f, *hollow);
            for pos in positions {
                if let Some(m) = mask {
                    let st = w
                        .block(BlockPos {
                            x: pos.x,
                            y: pos.y,
                            z: pos.z,
                        })
                        .ok()
                        .and_then(|s| s.text().ok())
                        .unwrap_or_else(|| "minecraft:air".to_owned());
                    if !m.matches(&st) {
                        continue;
                    }
                }
                if let Ok(state) = pat.sample(pos, clipboard, &mut r) {
                    edits.push(PlannedEdit { pos, state });
                }
            }
        }
        BrushKind::Cylinder {
            pattern,
            radius,
            height,
            hollow,
        } => {
            let Ok(pat) = Pattern::parse(pattern) else {
                return;
            };
            if check_disallowed_blocks(&rt.config, &pat.explicit_blocks(), bypass).is_err() {
                send_player_msg(player_raw, "&dRegionEdit &c- Brush pattern contains disallowed block.");
                return;
            }
            let r_f = f64::from(*radius);
            let positions = cylinder_positions(center, r_f, r_f, *height, *hollow);
            for pos in positions {
                if let Some(m) = mask {
                    let st = w
                        .block(BlockPos {
                            x: pos.x,
                            y: pos.y,
                            z: pos.z,
                        })
                        .ok()
                        .and_then(|s| s.text().ok())
                        .unwrap_or_else(|| "minecraft:air".to_owned());
                    if !m.matches(&st) {
                        continue;
                    }
                }
                if let Ok(state) = pat.sample(pos, clipboard, &mut r) {
                    edits.push(PlannedEdit { pos, state });
                }
            }
        }
        BrushKind::Smooth { radius, iterations } => {
            let rad = (*radius).clamp(1, 16);
            let span = (rad * 2 + 1) as usize;
            let mut heights = vec![center.y; span * span];
            let mut top_mat = vec!["minecraft:stone".to_owned(); span * span];
            for oz in -rad..=rad {
                for ox in -rad..=rad {
                    let idx = ((oz + rad) as usize) * span + ((ox + rad) as usize);
                    let x = center.x + ox;
                    let z = center.z + oz;
                    let mut h = center.y - rad - 1;
                    for y in ((center.y - rad)..=(center.y + rad)).rev() {
                        if let Ok(st) = w.block(BlockPos { x, y, z }).and_then(|s| s.text())
                            && !is_air_id(&st)
                        {
                            h = y;
                            top_mat[idx] = st;
                            break;
                        }
                    }
                    heights[idx] = h;
                }
            }
            let mut smoothed = heights.clone();
            for _ in 0..*iterations {
                let prev = smoothed.clone();
                for oz in 1..(span - 1) {
                    for ox in 1..(span - 1) {
                        let mut sum = 0i32;
                        for dz in -1isize..=1 {
                            for dx in -1isize..=1 {
                                let nx = (ox as isize + dx) as usize;
                                let nz = (oz as isize + dz) as usize;
                                sum += prev[nz * span + nx];
                            }
                        }
                        smoothed[oz * span + ox] = (f64::from(sum) / 9.0).round() as i32;
                    }
                }
            }
            for oz in -rad..=rad {
                for ox in -rad..=rad {
                    if ox * ox + oz * oz > rad * rad {
                        continue;
                    }
                    let idx = ((oz + rad) as usize) * span + ((ox + rad) as usize);
                    let x = center.x + ox;
                    let z = center.z + oz;
                    let old_h = heights[idx];
                    let new_h = smoothed[idx];
                    if new_h > old_h {
                        for y in (old_h + 1)..=new_h {
                            edits.push(PlannedEdit {
                                pos: Vec3i::new(x, y, z),
                                state: top_mat[idx].clone(),
                            });
                        }
                    } else if new_h < old_h {
                        for y in (new_h + 1)..=old_h {
                            edits.push(PlannedEdit {
                                pos: Vec3i::new(x, y, z),
                                state: "minecraft:air".to_owned(),
                            });
                        }
                    }
                }
            }
        }
        BrushKind::Clipboard { skip_air } => {
            let Some(cb) = clipboard else {
                send_player_msg(player_raw, "&dRegionEdit &c- Clipboard is empty.");
                return;
            };
            for (pos, state) in cb.paste_entries(center, *skip_air) {
                edits.push(PlannedEdit { pos, state });
            }
        }
    }

    if edits.is_empty() {
        return;
    }
    if check_block_limit(&rt.config, edits.len(), bypass).is_err() {
        send_player_msg(player_raw, "&dRegionEdit &c- Brush stroke exceeds max-blocks-changed.");
        return;
    }
    let _ = dispatch_edits(
        world_name,
        World(world_handle),
        None,
        std_id,
        Arc::clone(plugin.sessions()),
        "//br".to_owned(),
        edits,
        rt.plugin_cfg.blocks_per_tick,
        rt.config.history.size,
        true,
        None,
    );
}

fn collect_super_pickaxe_positions(
    w: &soulshale_plugin::WorldMut<'_>,
    origin: Vec3i,
    mode: SuperPickaxeMode,
) -> Vec<Vec3i> {
    match mode {
        SuperPickaxeMode::Off => Vec::new(),
        SuperPickaxeMode::Single => vec![origin],
        SuperPickaxeMode::Area(r) => {
            let mut out = Vec::new();
            for y in (origin.y - r)..=(origin.y + r) {
                for z in (origin.z - r)..=(origin.z + r) {
                    for x in (origin.x - r)..=(origin.x + r) {
                        let st = w
                            .block(BlockPos { x, y, z })
                            .ok()
                            .and_then(|s| s.text().ok())
                            .unwrap_or_else(|| "minecraft:air".to_owned());
                        if !is_air_id(&st) {
                            out.push(Vec3i::new(x, y, z));
                        }
                    }
                }
            }
            out
        }
        SuperPickaxeMode::Recursive(r) => {
            let Ok(target_state) = w
                .block(BlockPos {
                    x: origin.x,
                    y: origin.y,
                    z: origin.z,
                })
                .and_then(BlockState::text)
            else {
                return Vec::new();
            };
            let target_id = base_block_id(&target_state).to_owned();
            if is_air_id(&target_id) {
                return Vec::new();
            }
            let r2 = i64::from(r) * i64::from(r);
            let mut visited = HashSet::new();
            let mut queue = VecDeque::new();
            let mut out = Vec::new();
            visited.insert(origin);
            queue.push_back(origin);
            while let Some(cur) = queue.pop_front() {
                out.push(cur);
                if out.len() >= 1024 {
                    break;
                }
                for (dx, dy, dz) in [
                    (1, 0, 0),
                    (-1, 0, 0),
                    (0, 1, 0),
                    (0, -1, 0),
                    (0, 0, 1),
                    (0, 0, -1),
                ] {
                    let next = Vec3i::new(cur.x + dx, cur.y + dy, cur.z + dz);
                    let d2 = i64::from(next.x - origin.x).pow(2)
                        + i64::from(next.y - origin.y).pow(2)
                        + i64::from(next.z - origin.z).pow(2);
                    if d2 > r2 || !visited.insert(next) {
                        continue;
                    }
                    let ok = w
                        .block(BlockPos {
                            x: next.x,
                            y: next.y,
                            z: next.z,
                        })
                        .ok()
                        .and_then(|s| s.text().ok())
                        .is_some_and(|st| base_block_id(&st) == target_id);
                    if ok {
                        queue.push_back(next);
                    }
                }
            }
            out
        }
    }
}
