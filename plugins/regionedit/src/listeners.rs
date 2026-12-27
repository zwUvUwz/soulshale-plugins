//! Wand tool (`wooden_axe` default), navigation wand (`compass` default), and session cleanup.

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::abi::events::interact;
use soulshale_plugin::abi::worlds::{ray_hit, raytrace_flag};
use soulshale_plugin::ItemRef;
use soulshale_plugin::prelude::*;

use crate::RegionEdit;
use crate::commands::{PERM_NAVIGATION_ALL, PERM_WAND, PERM_WILDCARD, look_vector};
use crate::config::normalize_id;
use crate::editor::{send_player_msg, to_vec3i};
use crate::pattern::is_air_id;

fn to_std_uuid(raw: Uuid) -> uuid::Uuid {
    uuid::Uuid::from_bytes(uuid_to_bytes(raw))
}

fn is_nil_uuid(raw: Uuid) -> bool {
    raw.hi == 0 && raw.lo == 0
}

fn matches_item_ref(item: ItemRef<'_>, expected_id: &str) -> bool {
    if item.is_empty() {
        return false;
    }
    let Ok(kind) = item.kind() else {
        return false;
    };
    let Ok(name) = kind.name() else {
        return false;
    };
    normalize_id(&name) == expected_id
}

fn matches_item_stack(item: &ItemStack, expected_id: &str) -> bool {
    if item.is_empty() {
        return false;
    }
    let Ok(kind) = item.kind() else {
        return false;
    };
    let Ok(name) = kind.name() else {
        return false;
    };
    normalize_id(&name) == expected_id
}

fn has_any_perm(player: Player, nodes: &[&str]) -> bool {
    nodes
        .iter()
        .any(|node| player.has_permission(node).unwrap_or(false))
}

/// Registers wand selection interceptors, navigation wand actions, and player leave cleanup.
pub fn register_listeners(load: &mut Load<RegionEdit, soulshale_plugin::Concurrent>) -> Result<()> {
    // 1. Wand & Navigation-wand interactions (LOWEST so we cancel before block actions).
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
                let mut session = session_arc.lock();

                if act == interact::LEFT_CLICK_BLOCK {
                    let maybe_box = session.set_pos1(&world_name, pos);
                    let suffix = maybe_box
                        .map(|b| format!(" ({} block(s))", b.volume()))
                        .unwrap_or_default();
                    send_player_msg(
                        p,
                        &format!(
                            "&dRegionEdit &f- First position set to ({}, {}, {}){suffix}.",
                            pos.x, pos.y, pos.z
                        ),
                    );
                } else {
                    let maybe_box = session.set_pos2(&world_name, pos);
                    let suffix = maybe_box
                        .map(|b| format!(" ({} block(s))", b.volume()))
                        .unwrap_or_default();
                    send_player_msg(
                        p,
                        &format!(
                            "&dRegionEdit &f- Second position set to ({}, {}, {}){suffix}.",
                            pos.x, pos.y, pos.z
                        ),
                    );
                }
                return Ok(());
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

    // 2. Cancel accidental block break when holding the selection wand.
    load.on::<event::BlockBreak>()
        .priority(Priority::LOWEST)
        .handle(|plugin, ctx, ev| {
            let p = ev.player();
            if is_nil_uuid(p) {
                return Ok(());
            }
            let rt = plugin.runtime();
            let player = Player::new(p);
            if !has_any_perm(player, &[PERM_WAND, PERM_WILDCARD]) {
                return Ok(());
            }
            if let Ok(held) = ctx.player(p).slot("weapon.mainhand")
                && matches_item_stack(&held, &rt.config.wand_item)
            {
                ev.cancel();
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
