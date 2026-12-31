//! Non-blocking event listeners and per-player block inspector handlers.
//!
//! All logging handlers run at `Priority::MONITOR` with `.ignore_cancelled()` and perform
//! a single non-blocking `enqueue` into [`AuditConsumer`], keeping game ticks SQLite-free.
//! Inspector mode intercepts block break/place/interact at `Priority::LOWEST`, cancels the
//! mutation, and asynchronously queries SQLite to display history to the player.

use std::sync::Arc;
use std::time::{Duration, Instant};

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::abi::events::{bucket_action, interact};
use soulshale_plugin::abi::face;
use soulshale_plugin::prelude::*;
use soulshale_plugin::BlockState;

use crate::BlockAudit;
use crate::commands::PAGE_SIZE;
use crate::rollback::SenderKey;
use crate::schema::{
    ACTION_BLOCK_BREAK, ACTION_BLOCK_INTERACT, ACTION_BLOCK_PLACE, ACTION_CONTAINER_ADD,
    ACTION_CONTAINER_REMOVE, ACTION_ENTITY_KILL, ACTION_ITEM_DROP, ACTION_ITEM_PICKUP,
    ACTION_SESSION_LOGIN, ACTION_SESSION_LOGOUT, ACTION_SIGN_EDIT,
};
use crate::storage::{AuditRecord, format_audit_row_line, now_epoch_secs};

fn to_std_uuid(raw: Uuid) -> uuid::Uuid {
    uuid::Uuid::from_bytes(uuid_to_bytes(raw))
}

fn is_nil_uuid(raw: Uuid) -> bool {
    raw.hi == 0 && raw.lo == 0
}

fn offset_by_face(pos: BlockPos, clicked_face: u32) -> BlockPos {
    match clicked_face {
        face::DOWN => BlockPos {
            x: pos.x,
            y: pos.y - 1,
            z: pos.z,
        },
        face::UP => BlockPos {
            x: pos.x,
            y: pos.y + 1,
            z: pos.z,
        },
        face::NORTH => BlockPos {
            x: pos.x,
            y: pos.y,
            z: pos.z - 1,
        },
        face::SOUTH => BlockPos {
            x: pos.x,
            y: pos.y,
            z: pos.z + 1,
        },
        face::WEST => BlockPos {
            x: pos.x - 1,
            y: pos.y,
            z: pos.z,
        },
        face::EAST => BlockPos {
            x: pos.x + 1,
            y: pos.y,
            z: pos.z,
        },
        _ => pos,
    }
}

fn is_interactive_block(material: &str) -> bool {
    let short = material.strip_prefix("minecraft:").unwrap_or(material);
    short.contains("chest")
        || short.contains("barrel")
        || short.contains("shulker_box")
        || short.contains("door")
        || short.contains("gate")
        || short.contains("button")
        || short.contains("lever")
        || short.contains("furnace")
        || short.contains("smoker")
        || short.contains("hopper")
        || short.contains("dropper")
        || short.contains("dispenser")
        || short.contains("crafter")
        || short.contains("brewing_stand")
        || short.contains("anvil")
        || short.contains("lectern")
        || short.contains("jukebox")
        || short.contains("note_block")
        || short.contains("repeater")
        || short.contains("comparator")
        || short.contains("beacon")
        || short.contains("enchanting_table")
        || short.contains("crafting_table")
        || short.contains("ender_chest")
}

fn trigger_block_inspect(plugin: &BlockAudit, raw_player: Uuid, world_name: String, pos: BlockPos) {
    let std_id = to_std_uuid(raw_player);
    let now = Instant::now();
    // Debounce double-hand interaction packets within 150ms.
    if let Some(prev) = plugin.inspect_debounce.get(&std_id)
        && now.duration_since(*prev) < Duration::from_millis(150)
    {
        return;
    }
    plugin.inspect_debounce.insert(std_id, now);

    let storage = Arc::clone(plugin.storage());
    let pagination = Arc::clone(plugin.pagination());
    let sender_key = SenderKey::Player(std_id);

    let _ = scheduler::run_async(move || {
        let player = Player::new(raw_player);
        let now_sec = now_epoch_secs();
        match storage.inspect_block(&world_name, pos.x, pos.y, pos.z, 200) {
            Ok(rows) if rows.is_empty() => {
                let _ = player.send(Text::legacy(&format!(
                    "&3BlockAudit &f- No block data found at &7(x{}/y{}/z{}/{world_name})&f.",
                    pos.x, pos.y, pos.z
                )));
            }
            Ok(rows) => {
                let header = format!(
                    "&7----- &3BlockAudit &7----- &7(x{}/y{}/z{}/{world_name})",
                    pos.x, pos.y, pos.z
                );
                let lines: Vec<String> = rows
                    .iter()
                    .map(|r| format_audit_row_line(r, now_sec, false))
                    .collect();
                let total = lines.len();
                let total_pages = total.div_ceil(PAGE_SIZE).max(1);

                let _ = player.send(Text::legacy(&header));
                for line in lines.iter().take(PAGE_SIZE) {
                    let _ = player.send(Text::legacy(line));
                }
                if total_pages > 1 {
                    let _ = player.send(Text::legacy(&format!(
                        "&7----- &fPage &31/{total_pages} &7(&f/ba page <n>&7)"
                    )));
                }
                pagination.insert(
                    sender_key,
                    crate::commands::PaginatedOutput {
                        header,
                        lines,
                    },
                );
            }
            Err(err) => {
                let _ = player.send(Text::legacy(&format!(
                    "&3BlockAudit &c- Inspection query failed: {err}"
                )));
            }
        }
    });
}

fn player_block_coords(raw_player: Uuid) -> Option<(WorldHandle, BlockPos)> {
    let p = Player::new(raw_player).position().ok()?;
    #[allow(clippy::cast_possible_truncation, reason = "world block coordinates fit in i32")]
    let pos = BlockPos {
        x: p.pos.x.floor() as i32,
        y: p.pos.y.floor() as i32,
        z: p.pos.z.floor() as i32,
    };
    Some((p.world, pos))
}

/// Registers all Soulshale audit event listeners and inspector interceptors.
pub fn register_listeners(load: &mut Load<BlockAudit, soulshale_plugin::Concurrent>) -> Result<()> {
    // 1. Inspector interceptors (LOWEST priority so inspector cancels before other plugins act).
    load.on::<event::BlockBreak>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            let p = ev.player();
            if !is_nil_uuid(p) && plugin.is_inspecting(to_std_uuid(p)) {
                ev.cancel();
                let world = plugin
                    .world_name(ev.world())
                    .unwrap_or_else(|| "world".to_owned());
                trigger_block_inspect(plugin, p, world, ev.pos());
            }
            Ok(())
        })?;

    load.on::<event::BlockPlace>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            let p = ev.player();
            if !is_nil_uuid(p) && plugin.is_inspecting(to_std_uuid(p)) {
                ev.cancel();
                let world = plugin
                    .world_name(ev.world())
                    .unwrap_or_else(|| "world".to_owned());
                trigger_block_inspect(plugin, p, world, ev.pos());
            }
            Ok(())
        })?;

    load.on::<event::PlayerInteract>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            let p = ev.player();
            if is_nil_uuid(p) || !plugin.is_inspecting(to_std_uuid(p)) {
                return Ok(());
            }
            let act = ev.action();
            if act == interact::LEFT_CLICK_BLOCK || act == interact::USE_ON_BLOCK {
                ev.cancel();
                let world = plugin
                    .world_name(ev.world())
                    .unwrap_or_else(|| "world".to_owned());
                let target_pos = if act == interact::LEFT_CLICK_BLOCK {
                    ev.pos()
                } else {
                    let state_text = BlockState(ev.state()).text().unwrap_or_default();
                    let mat = state_text.split('[').next().unwrap_or("");
                    if is_interactive_block(mat) {
                        ev.pos()
                    } else {
                        offset_by_face(ev.pos(), ev.face())
                    }
                };
                trigger_block_inspect(plugin, p, world, target_pos);
            }
            Ok(())
        })?;

    // 2. BlockBreak logging (MONITOR, ignore_cancelled).
    load.on::<event::BlockBreak>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.block_break {
                return Ok(());
            }
            let p = ev.player();
            if is_nil_uuid(p) {
                return Ok(());
            }
            let std_id = to_std_uuid(p);
            let username = Player::new(p)
                .name()
                .unwrap_or_else(|_| std_id.to_string());
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let state_text = BlockState(ev.state())
                .text()
                .unwrap_or_else(|_| "minecraft:air".to_owned());
            let pos = ev.pos();
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_BREAK,
            });
            Ok(())
        })?;

    // 3. BlockPlace logging (MONITOR, ignore_cancelled).
    load.on::<event::BlockPlace>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.block_place {
                return Ok(());
            }
            let p = ev.player();
            if is_nil_uuid(p) {
                return Ok(());
            }
            let std_id = to_std_uuid(p);
            let username = Player::new(p)
                .name()
                .unwrap_or_else(|_| std_id.to_string());
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let state_text = BlockState(ev.state())
                .text()
                .unwrap_or_else(|_| "minecraft:stone".to_owned());
            let pos = ev.pos();
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_PLACE,
            });
            Ok(())
        })?;

    // 4. Block interaction logging (MONITOR, ignore_cancelled).
    load.on::<event::PlayerInteract>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.player_interactions || ev.action() != interact::USE_ON_BLOCK {
                return Ok(());
            }
            let p = ev.player();
            if is_nil_uuid(p) || plugin.is_inspecting(to_std_uuid(p)) {
                return Ok(());
            }
            let state_text = BlockState(ev.state()).text().unwrap_or_default();
            let mat = state_text.split('[').next().unwrap_or("");
            if !is_interactive_block(mat) {
                return Ok(());
            }
            let std_id = to_std_uuid(p);
            let username = Player::new(p)
                .name()
                .unwrap_or_else(|_| std_id.to_string());
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let pos = ev.pos();
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_INTERACT,
            });
            Ok(())
        })?;

    // 5. Player buckets (fluid place/break).
    load.on::<event::PlayerBucket>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.buckets {
                return Ok(());
            }
            let p = ev.player();
            if is_nil_uuid(p) {
                return Ok(());
            }
            let std_id = to_std_uuid(p);
            let username = Player::new(p)
                .name()
                .unwrap_or_else(|_| std_id.to_string());
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let item_name = ev
                .bucket()
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_else(|| "minecraft:water".to_owned());
            let fluid_mat = if item_name.contains("lava") {
                "minecraft:lava"
            } else if item_name.contains("powder_snow") {
                "minecraft:powder_snow"
            } else {
                "minecraft:water"
            };
            let action = if ev.action() == bucket_action::EMPTY {
                ACTION_BLOCK_PLACE
            } else {
                ACTION_BLOCK_BREAK
            };
            let pos = ev.pos();
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text: fluid_mat.to_owned(),
                data: 0,
                meta: None,
                action,
            });
            Ok(())
        })?;

    // 6. PlayerJoin & PlayerLeave -> co_session + inspector/container cleanup.
    load.on::<event::PlayerJoin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.player_sessions {
                return Ok(());
            }
            let p = ev.player();
            let std_id = to_std_uuid(p);
            let username = ev.name().to_owned();
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let pos = player_block_coords(p)
                .map(|(_, bp)| bp)
                .unwrap_or(BlockPos { x: 0, y: 0, z: 0 });
            plugin.consumer().enqueue(AuditRecord::Session {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                action: ACTION_SESSION_LOGIN,
            });
            Ok(())
        })?;

    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let p = ev.player();
            let std_id = to_std_uuid(p);
            plugin.inspectors.remove(&std_id);
            plugin
                .has_inspectors
                .store(!plugin.inspectors.is_empty(), std::sync::atomic::Ordering::Relaxed);
            plugin.inspect_debounce.remove(&std_id);
            plugin.open_containers.remove(&std_id);
            plugin.pagination().remove(&crate::rollback::SenderKey::Player(std_id));
            plugin.rollback().clear_sender(crate::rollback::SenderKey::Player(std_id));

            let rt = plugin.runtime();
            if !rt.config.player_sessions {
                return Ok(());
            }
            let username = ev.name().to_owned();
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let pos = player_block_coords(p)
                .map(|(_, bp)| bp)
                .unwrap_or(BlockPos { x: 0, y: 0, z: 0 });
            plugin.consumer().enqueue(AuditRecord::Session {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                action: ACTION_SESSION_LOGOUT,
            });
            Ok(())
        })?;

    // 7. PlayerChat -> co_chat.
    load.on::<event::PlayerChat>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.player_messages {
                return Ok(());
            }
            let p = ev.player();
            let std_id = to_std_uuid(p);
            let username = ev.name().to_owned();
            let (world, pos) = match player_block_coords(p) {
                Some((wh, bp)) => (
                    plugin.world_name(wh).unwrap_or_else(|| "world".to_owned()),
                    bp,
                ),
                None => ("world".to_owned(), BlockPos { x: 0, y: 0, z: 0 }),
            };
            plugin.consumer().enqueue(AuditRecord::Chat {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                message: ev.text().to_owned(),
            });
            Ok(())
        })?;

    // 8. PlayerCommand -> co_command (with leading `/` matching CoreProtect).
    load.on::<event::PlayerCommand>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.player_commands {
                return Ok(());
            }
            let p = ev.player();
            let std_id = to_std_uuid(p);
            let username = ev.name().to_owned();
            let (world, pos) = match player_block_coords(p) {
                Some((wh, bp)) => (
                    plugin.world_name(wh).unwrap_or_else(|| "world".to_owned()),
                    bp,
                ),
                None => ("world".to_owned(), BlockPos { x: 0, y: 0, z: 0 }),
            };
            let raw_cmd = ev.text();
            let message = if raw_cmd.starts_with('/') {
                raw_cmd.to_owned()
            } else {
                format!("/{raw_cmd}")
            };
            plugin.consumer().enqueue(AuditRecord::Command {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                message,
            });
            Ok(())
        })?;

    // 9. SignChange -> co_sign.
    load.on::<event::SignChange>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.sign_text {
                return Ok(());
            }
            let p = ev.player();
            let std_id = to_std_uuid(p);
            let username = Player::new(p)
                .name()
                .unwrap_or_else(|_| std_id.to_string());
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let pos = ev.pos();
            let mut lines: [String; 8] = std::array::from_fn(|_| String::new());
            let offset = if ev.front() { 0 } else { 4 };
            for (idx, line) in ev.lines().into_iter().take(4).enumerate() {
                lines[offset + idx] = line.to_owned();
            }
            plugin.consumer().enqueue(AuditRecord::Sign {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                action: ACTION_SIGN_EDIT,
                face: i32::from(!ev.front()),
                lines,
            });
            Ok(())
        })?;

    // 10. Natural block events: explosions, fire burn, leaf decay, fluid flow, growth, form,
    // spread, pistons, entity block form, sculk bloom, and entity block changes.
    load.on::<event::EntityExplode>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.explosions {
                return Ok(());
            }
            let world_handle = ev.world();
            let world = plugin
                .world_name(world_handle)
                .unwrap_or_else(|| "world".to_owned());
            let now = now_epoch_secs();
            let wmut = ctx.world(world_handle);
            let blocks = ev.blocks();
            for &pos in blocks {
                let state_text = wmut
                    .block(pos)
                    .ok()
                    .and_then(|st| st.text().ok())
                    .unwrap_or_else(|| "minecraft:stone".to_owned());
                if state_text == "minecraft:air" {
                    continue;
                }
                plugin.consumer().enqueue(AuditRecord::Block {
                    time: now,
                    user: "#explosion".to_owned(),
                    uuid: None,
                    world: world.clone(),
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    state_text,
                    data: 0,
                    meta: None,
                    action: ACTION_BLOCK_BREAK,
                });
            }
            Ok(())
        })?;

    load.on::<event::BlockBurn>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().config.block_burn {
                return Ok(());
            }
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let state_text = BlockState(ev.old_state())
                .text()
                .unwrap_or_else(|_| "minecraft:oak_planks".to_owned());
            let pos = ev.pos();
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now_epoch_secs(),
                user: "#fire".to_owned(),
                uuid: None,
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_BREAK,
            });
            Ok(())
        })?;

    load.on::<event::LeavesDecay>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().config.leaf_decay {
                return Ok(());
            }
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let state_text = BlockState(ev.old_state())
                .text()
                .unwrap_or_else(|_| "minecraft:oak_leaves".to_owned());
            let pos = ev.pos();
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now_epoch_secs(),
                user: "#decay".to_owned(),
                uuid: None,
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_BREAK,
            });
            Ok(())
        })?;

    load.on::<event::BlockFluidFlow>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.lava_flow && !rt.config.water_flow {
                return Ok(());
            }
            let new_text = BlockState(ev.new_state()).text().unwrap_or_default();
            let is_lava = new_text.contains("lava");
            if (is_lava && !rt.config.lava_flow) || (!is_lava && !rt.config.water_flow) {
                return Ok(());
            }
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let pos = ev.pos();
            let old_text = BlockState(ev.old_state()).text().unwrap_or_default();
            let cause = if is_lava { "#lava" } else { "#water" };
            let now = now_epoch_secs();
            if !old_text.is_empty() && !old_text.starts_with("minecraft:air") {
                plugin.consumer().enqueue(AuditRecord::Block {
                    time: now,
                    user: cause.to_owned(),
                    uuid: None,
                    world: world.clone(),
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    state_text: old_text,
                    data: 0,
                    meta: None,
                    action: ACTION_BLOCK_BREAK,
                });
            }
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now,
                user: cause.to_owned(),
                uuid: None,
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text: new_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_PLACE,
            });
            Ok(())
        })?;

    load.on::<event::BlockGrow>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.mushroom_growth && !rt.config.vine_growth && !rt.config.tree_growth {
                return Ok(());
            }
            let new_text = BlockState(ev.new_state())
                .text()
                .unwrap_or_else(|_| "minecraft:wheat".to_owned());
            if new_text.contains("mushroom") {
                if !rt.config.mushroom_growth {
                    return Ok(());
                }
            } else if new_text.contains("vine") || new_text.contains("kelp") || new_text.contains("bamboo") {
                if !rt.config.vine_growth {
                    return Ok(());
                }
            } else if !rt.config.tree_growth && !rt.config.vine_growth {
                return Ok(());
            }
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let old_text = BlockState(ev.old_state()).text().unwrap_or_default();
            let pos = ev.pos();
            let now = now_epoch_secs();
            if !old_text.is_empty() && !old_text.starts_with("minecraft:air") {
                plugin.consumer().enqueue(AuditRecord::Block {
                    time: now,
                    user: "#growth".to_owned(),
                    uuid: None,
                    world: world.clone(),
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    state_text: old_text,
                    data: 0,
                    meta: None,
                    action: ACTION_BLOCK_BREAK,
                });
            }
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now,
                user: "#growth".to_owned(),
                uuid: None,
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text: new_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_PLACE,
            });
            Ok(())
        })?;

    load.on::<event::BlockForm>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            if !rt.config.natural_break && !rt.config.block_place {
                return Ok(());
            }
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let new_text = BlockState(ev.new_state())
                .text()
                .unwrap_or_else(|_| "minecraft:stone".to_owned());
            let old_text = BlockState(ev.old_state()).text().unwrap_or_default();
            let pos = ev.pos();
            let now = now_epoch_secs();
            if !old_text.is_empty() && !old_text.starts_with("minecraft:air") {
                plugin.consumer().enqueue(AuditRecord::Block {
                    time: now,
                    user: "#form".to_owned(),
                    uuid: None,
                    world: world.clone(),
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    state_text: old_text,
                    data: 0,
                    meta: None,
                    action: ACTION_BLOCK_BREAK,
                });
            }
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now,
                user: "#form".to_owned(),
                uuid: None,
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text: new_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_PLACE,
            });
            Ok(())
        })?;

    load.on::<event::BlockSpread>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let rt = plugin.runtime();
            let new_text = BlockState(ev.new_state())
                .text()
                .unwrap_or_else(|_| "minecraft:grass_block".to_owned());
            let cause = if new_text.contains("sculk") {
                if !rt.config.sculk_spread {
                    return Ok(());
                }
                "#sculk"
            } else if new_text.contains("fire") {
                if !rt.config.block_ignite {
                    return Ok(());
                }
                "#fire"
            } else if new_text.contains("mushroom") {
                if !rt.config.mushroom_growth {
                    return Ok(());
                }
                "#mushroom"
            } else if new_text.contains("vine") {
                if !rt.config.vine_growth {
                    return Ok(());
                }
                "#vine"
            } else if new_text.contains("amethyst") {
                "#amethyst"
            } else {
                "#spread"
            };
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let old_text = BlockState(ev.old_state()).text().unwrap_or_default();
            let pos = ev.pos();
            let now = now_epoch_secs();
            if !old_text.is_empty() && !old_text.starts_with("minecraft:air") {
                plugin.consumer().enqueue(AuditRecord::Block {
                    time: now,
                    user: cause.to_owned(),
                    uuid: None,
                    world: world.clone(),
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    state_text: old_text,
                    data: 0,
                    meta: None,
                    action: ACTION_BLOCK_BREAK,
                });
            }
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now,
                user: cause.to_owned(),
                uuid: None,
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text: new_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_PLACE,
            });
            Ok(())
        })?;

    load.on::<event::BlockPiston>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, ctx, ev| {
            if !plugin.runtime().config.pistons {
                return Ok(());
            }
            let world_handle = ev.world();
            let world = plugin
                .world_name(world_handle)
                .unwrap_or_else(|| "world".to_owned());
            let wmut = ctx.world(world_handle);
            let now = now_epoch_secs();
            for &pos in ev.broken() {
                let state_text = wmut
                    .block(pos)
                    .ok()
                    .and_then(|st| st.text().ok())
                    .unwrap_or_else(|| "minecraft:stone".to_owned());
                if !state_text.starts_with("minecraft:air") {
                    plugin.consumer().enqueue(AuditRecord::Block {
                        time: now,
                        user: "#piston".to_owned(),
                        uuid: None,
                        world: world.clone(),
                        x: pos.x,
                        y: pos.y,
                        z: pos.z,
                        state_text,
                        data: 0,
                        meta: None,
                        action: ACTION_BLOCK_BREAK,
                    });
                }
            }
            let (dx, dy, dz) = match ev.facing() {
                face::DOWN => (0, -1, 0),
                face::UP => (0, 1, 0),
                face::NORTH => (0, 0, -1),
                face::SOUTH => (0, 0, 1),
                face::WEST => (-1, 0, 0),
                face::EAST => (1, 0, 0),
                _ => (0, 0, 0),
            };
            let dir_sign = if ev.extending() { 1 } else { -1 };
            for &pos in ev.moved() {
                let state_text = wmut
                    .block(pos)
                    .ok()
                    .and_then(|st| st.text().ok())
                    .unwrap_or_else(|| "minecraft:stone".to_owned());
                if state_text.starts_with("minecraft:air") {
                    continue;
                }
                plugin.consumer().enqueue(AuditRecord::Block {
                    time: now,
                    user: "#piston".to_owned(),
                    uuid: None,
                    world: world.clone(),
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    state_text: state_text.clone(),
                    data: 0,
                    meta: None,
                    action: ACTION_BLOCK_BREAK,
                });
                plugin.consumer().enqueue(AuditRecord::Block {
                    time: now,
                    user: "#piston".to_owned(),
                    uuid: None,
                    world: world.clone(),
                    x: pos.x + dx * dir_sign,
                    y: pos.y + dy * dir_sign,
                    z: pos.z + dz * dir_sign,
                    state_text,
                    data: 0,
                    meta: None,
                    action: ACTION_BLOCK_PLACE,
                });
            }
            Ok(())
        })?;

    load.on::<event::EntityBlockForm>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().config.entity_change {
                return Ok(());
            }
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let new_text = BlockState(ev.new_state())
                .text()
                .unwrap_or_else(|_| "minecraft:snow".to_owned());
            let ent = ev.entity();
            let (user, uuid) = if is_nil_uuid(ent) {
                ("#entity".to_owned(), None)
            } else if let Ok(name) = Player::new(ent).name() {
                (name, Some(to_std_uuid(ent).to_string()))
            } else {
                ("#entity".to_owned(), None)
            };
            let pos = ev.pos();
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now_epoch_secs(),
                user,
                uuid,
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text: new_text,
                data: 0,
                meta: None,
                action: ACTION_BLOCK_PLACE,
            });
            Ok(())
        })?;

    load.on::<event::SculkBloom>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().config.sculk_spread {
                return Ok(());
            }
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let pos = ev.pos();
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now_epoch_secs(),
                user: "#sculk".to_owned(),
                uuid: None,
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text: "minecraft:sculk_catalyst".to_owned(),
                data: ev.charge().max(0),
                meta: None,
                action: ACTION_BLOCK_PLACE,
            });
            Ok(())
        })?;

    load.on::<event::EntityChangeBlock>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, ctx, ev| {
            if !plugin.runtime().config.entity_change {
                return Ok(());
            }
            let world_handle = ev.world();
            let world = plugin
                .world_name(world_handle)
                .unwrap_or_else(|| "world".to_owned());
            let pos = ev.pos();
            let old_text = ctx
                .world(world_handle)
                .block(pos)
                .ok()
                .and_then(|st| st.text().ok())
                .unwrap_or_default();
            let new_text = BlockState(ev.state())
                .text()
                .unwrap_or_else(|_| "minecraft:air".to_owned());
            let ent = ev.entity();
            let (user, uuid) = if is_nil_uuid(ent) {
                ("#entity".to_owned(), None)
            } else if let Ok(name) = Player::new(ent).name() {
                (name, Some(to_std_uuid(ent).to_string()))
            } else {
                let kind_name = Key::from_raw(ev.kind()).name().unwrap_or_default();
                let short = kind_name
                    .rsplit(':')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("entity");
                (format!("#{short}"), None)
            };
            let now = now_epoch_secs();
            if !old_text.is_empty() && !old_text.starts_with("minecraft:air") {
                plugin.consumer().enqueue(AuditRecord::Block {
                    time: now,
                    user: user.clone(),
                    uuid: uuid.clone(),
                    world: world.clone(),
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    state_text: old_text,
                    data: 0,
                    meta: None,
                    action: ACTION_BLOCK_BREAK,
                });
            }
            if !new_text.starts_with("minecraft:air") {
                plugin.consumer().enqueue(AuditRecord::Block {
                    time: now,
                    user,
                    uuid,
                    world,
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    state_text: new_text,
                    data: 0,
                    meta: None,
                    action: ACTION_BLOCK_PLACE,
                });
            }
            Ok(())
        })?;

    // 11. EntityDeath (player kills -> co_block action=3).
    load.on::<event::EntityDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().config.entity_kills {
                return Ok(());
            }
            let killer = ev.killer();
            if is_nil_uuid(killer) {
                return Ok(());
            }
            let Ok(killer_name) = Player::new(killer).name() else {
                return Ok(());
            };
            let killer_std = to_std_uuid(killer);
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let entity_kind = Key::from_raw(ev.kind())
                .name()
                .unwrap_or_else(|_| "minecraft:mob".to_owned());
            let pos = player_block_coords(killer)
                .map(|(_, bp)| bp)
                .unwrap_or(BlockPos { x: 0, y: 0, z: 0 });
            plugin.consumer().enqueue(AuditRecord::Block {
                time: now_epoch_secs(),
                user: killer_name,
                uuid: Some(killer_std.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                state_text: entity_kind,
                data: 0,
                meta: None,
                action: ACTION_ENTITY_KILL,
            });
            Ok(())
        })?;

    // 12. Item drops & pickups -> co_item.
    load.on::<event::PlayerDropItem>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().config.item_drops {
                return Ok(());
            }
            let p = ev.player();
            if is_nil_uuid(p) || ev.item().is_empty() {
                return Ok(());
            }
            let std_id = to_std_uuid(p);
            let username = Player::new(p)
                .name()
                .unwrap_or_else(|_| std_id.to_string());
            let (world, pos) = match player_block_coords(p) {
                Some((wh, bp)) => (
                    plugin.world_name(wh).unwrap_or_else(|| "world".to_owned()),
                    bp,
                ),
                None => ("world".to_owned(), BlockPos { x: 0, y: 0, z: 0 }),
            };
            let mat = ev
                .item()
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_else(|| "minecraft:air".to_owned());
            let amount = i32::try_from(ev.item().count().unwrap_or(1)).unwrap_or(1);
            plugin.consumer().enqueue(AuditRecord::Item {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                material: mat,
                amount,
                data: None,
                action: ACTION_ITEM_DROP,
            });
            Ok(())
        })?;

    load.on::<event::EntityPickupItem>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().config.item_pickups {
                return Ok(());
            }
            let p = ev.entity();
            if is_nil_uuid(p) || ev.item().is_empty() {
                return Ok(());
            }
            let Ok(username) = Player::new(p).name() else {
                return Ok(());
            };
            let std_id = to_std_uuid(p);
            let (world, pos) = match player_block_coords(p) {
                Some((wh, bp)) => (
                    plugin.world_name(wh).unwrap_or_else(|| "world".to_owned()),
                    bp,
                ),
                None => ("world".to_owned(), BlockPos { x: 0, y: 0, z: 0 }),
            };
            let mat = ev
                .item()
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_else(|| "minecraft:air".to_owned());
            let amount = i32::try_from(ev.count()).unwrap_or(1);
            plugin.consumer().enqueue(AuditRecord::Item {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                material: mat,
                amount,
                data: None,
                action: ACTION_ITEM_PICKUP,
            });
            Ok(())
        })?;

    // 13. Container tracking: InventoryOpen / InventoryClose / InventoryClick + InventoryMoveItem (hoppers).
    load.on::<event::InventoryOpen>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !ev.has_pos() {
                return Ok(());
            }
            let p = ev.player();
            if let Some((wh, _)) = player_block_coords(p) {
                let world = plugin
                    .world_name(wh)
                    .unwrap_or_else(|| "world".to_owned());
                plugin.open_containers.insert(to_std_uuid(p), (world, ev.pos()));
            }
            Ok(())
        })?;

    load.on::<event::InventoryClose>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin.open_containers.remove(&to_std_uuid(ev.player()));
            Ok(())
        })?;

    load.on::<event::InventoryClick>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().config.item_transactions {
                return Ok(());
            }
            let p = ev.player();
            let std_id = to_std_uuid(p);
            let Some(container_entry) = plugin.open_containers.get(&std_id) else {
                return Ok(());
            };
            let (world, pos) = container_entry.clone();
            drop(container_entry);

            // Only log clicks targeting the top container inventory (ignore player inventory slots).
            let slot = ev.slot();
            let top_size = match ev.menu_type() {
                "minecraft:generic_9x6" => 54,
                "minecraft:generic_9x5" => 45,
                "minecraft:generic_9x4" => 36,
                "minecraft:generic_9x3" | "minecraft:shulker_box" => 27,
                "minecraft:generic_9x2" => 18,
                "minecraft:generic_9x1" | "minecraft:generic_3x3" => 9,
                "minecraft:hopper" | "minecraft:brewing_stand" => 5,
                "minecraft:furnace"
                | "minecraft:blast_furnace"
                | "minecraft:smoker"
                | "minecraft:anvil"
                | "minecraft:grindstone"
                | "minecraft:cartography_table"
                | "minecraft:merchant"
                | "minecraft:smithing" => 3,
                "minecraft:enchantment" | "minecraft:loom" | "minecraft:stonecutter" => 2,
                "minecraft:beacon" => 1,
                _ => return Ok(()),
            };
            if slot < 0 || slot >= top_size {
                return Ok(());
            }
            let slot_empty = ev.item().is_empty();
            let cursor_empty = ev.cursor().is_empty();
            if slot_empty && cursor_empty {
                return Ok(());
            }

            let (item_ref, action) = if !cursor_empty {
                (ev.cursor(), ACTION_CONTAINER_ADD)
            } else {
                (ev.item(), ACTION_CONTAINER_REMOVE)
            };
            let mat = item_ref
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_else(|| "minecraft:air".to_owned());
            let amount = i32::try_from(item_ref.count().unwrap_or(1)).unwrap_or(1);
            let username = Player::new(p)
                .name()
                .unwrap_or_else(|_| std_id.to_string());
            plugin.consumer().enqueue(AuditRecord::Container {
                time: now_epoch_secs(),
                user: username,
                uuid: Some(std_id.to_string()),
                world,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                material: mat,
                amount,
                metadata: None,
                action,
            });
            Ok(())
        })?;

    load.on::<event::InventoryMoveItem>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().config.hopper_transactions || ev.item().is_empty() {
                return Ok(());
            }
            let world = plugin
                .world_name(ev.world())
                .unwrap_or_else(|| "world".to_owned());
            let mat = ev
                .item()
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_else(|| "minecraft:air".to_owned());
            let amount = i32::try_from(ev.item().count().unwrap_or(1)).unwrap_or(1);
            let now = now_epoch_secs();
            let from = ev.from();
            let to = ev.to();
            #[allow(clippy::cast_possible_truncation, reason = "world block coordinates fit in i32")]
            {
                plugin.consumer().enqueue(AuditRecord::Container {
                    time: now,
                    user: "#hopper".to_owned(),
                    uuid: None,
                    world: world.clone(),
                    x: from.x.floor() as i32,
                    y: from.y.floor() as i32,
                    z: from.z.floor() as i32,
                    material: mat.clone(),
                    amount,
                    metadata: None,
                    action: ACTION_CONTAINER_REMOVE,
                });
                plugin.consumer().enqueue(AuditRecord::Container {
                    time: now,
                    user: "#hopper".to_owned(),
                    uuid: None,
                    world,
                    x: to.x.floor() as i32,
                    y: to.y.floor() as i32,
                    z: to.z.floor() as i32,
                    material: mat,
                    amount,
                    metadata: None,
                    action: ACTION_CONTAINER_ADD,
                });
            }
            Ok(())
        })?;

    Ok(())
}
