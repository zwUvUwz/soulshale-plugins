//! Non-blocking Soulshale event listeners feeding [`StatsService`].

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::BlockState;
use soulshale_plugin::prelude::*;

use crate::StatBoard;
use crate::model::{BlockAction, ItemAction};

fn to_std_uuid(raw: Uuid) -> uuid::Uuid {
    uuid::Uuid::from_bytes(uuid_to_bytes(raw))
}

fn is_nil_uuid(raw: Uuid) -> bool {
    raw.hi == 0 && raw.lo == 0
}

/// Registers all tracking and GUI event handlers.
pub fn register_listeners(load: &mut Load<StatBoard, soulshale_plugin::Concurrent>) -> Result<()> {
    // Player join & leave
    load.on::<event::PlayerJoin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let uuid = to_std_uuid(ev.player());
            plugin.stats().on_join(uuid, ev.name());
            Ok(())
        })?;

    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let raw = ev.player();
            plugin.gui().close(raw);
            let uuid = to_std_uuid(raw);
            plugin.stats().on_leave(uuid);
            Ok(())
        })?;

    // Sprint / Sneak toggles
    load.on::<event::PlayerToggleSprint>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if plugin.runtime().settings.tracking.movement {
                plugin.stats().set_sprinting(to_std_uuid(ev.player()), ev.on());
            }
            Ok(())
        })?;

    load.on::<event::PlayerToggleSneak>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if plugin.runtime().settings.tracking.movement {
                plugin.stats().set_sneaking(to_std_uuid(ev.player()), ev.on());
            }
            Ok(())
        })?;

    // Movement tracking
    load.on::<event::PlayerMove>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().settings.tracking.movement {
                return Ok(());
            }
            let from = ev.from();
            let to = ev.to();
            // Skip pure head rotations / negligible jitter.
            let dx = to.pos.x - from.pos.x;
            let dy = to.pos.y - from.pos.y;
            let dz = to.pos.z - from.pos.z;
            if dx * dx + dy * dy + dz * dz < 1e-4 {
                return Ok(());
            }
            plugin.stats().record_move(
                to_std_uuid(ev.player()),
                from.pos.x,
                from.pos.y,
                from.pos.z,
                to.pos.x,
                to.pos.y,
                to.pos.z,
            );
            Ok(())
        })?;

    // Block break & place
    load.on::<event::BlockBreak>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().settings.tracking.block_events {
                return Ok(());
            }
            let raw_id = ev.state();
            let mat = BlockState(raw_id)
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_else(|| format!("block_{raw_id}"));
            plugin
                .stats()
                .record_block(to_std_uuid(ev.player()), BlockAction::Broken, &mat);
            Ok(())
        })?;

    load.on::<event::BlockPlace>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().settings.tracking.block_events {
                return Ok(());
            }
            let raw_id = ev.state();
            let mat = BlockState(raw_id)
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_else(|| format!("block_{raw_id}"));
            plugin
                .stats()
                .record_block(to_std_uuid(ev.player()), BlockAction::Placed, &mat);
            Ok(())
        })?;

    // Interactions
    load.on::<event::PlayerInteract>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().settings.tracking.interactions {
                return Ok(());
            }
            let raw_id = ev.state();
            let key = if raw_id != 0 {
                let name = BlockState(raw_id)
                    .kind()
                    .ok()
                    .and_then(|k| k.name().ok())
                    .unwrap_or_else(|| format!("block_{raw_id}"));
                let short = name.strip_prefix("minecraft:").unwrap_or(&name);
                format!("block:{short}")
            } else {
                let item = ev.item().kind().ok().and_then(|k| k.name().ok()).unwrap_or_default();
                let short = item.strip_prefix("minecraft:").unwrap_or(&item);
                if short.is_empty() {
                    return Ok(());
                }
                format!("item:{short}")
            };
            plugin
                .stats()
                .record_interaction(to_std_uuid(ev.player()), &key);
            Ok(())
        })?;

    // Combat: deaths and entity kills
    load.on::<event::PlayerDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            if plugin.runtime().settings.tracking.combat {
                plugin.stats().record_death(to_std_uuid(ev.player()));
            }
            Ok(())
        })?;

    load.on::<event::EntityDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().settings.tracking.combat {
                return Ok(());
            }
            let killer = ev.killer();
            if is_nil_uuid(killer) {
                return Ok(());
            }
            let kind = Key::from_raw(ev.kind())
                .name()
                .unwrap_or_else(|_| "unknown".to_owned());
            plugin
                .stats()
                .record_entity_kill(to_std_uuid(killer), &kind);
            Ok(())
        })?;

    // Crafting
    load.on::<event::CraftItem>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().settings.tracking.crafting {
                return Ok(());
            }
            let item = ev.result();
            let id = item.kind().ok().and_then(|k| k.name().ok()).unwrap_or_default();
            if id.is_empty() {
                return Ok(());
            }
            let count = i64::from(item.count().unwrap_or(1).max(1));
            plugin
                .stats()
                .record_item(to_std_uuid(ev.player()), ItemAction::Crafted, &id, count);
            Ok(())
        })?;

    // Item drops & pickups
    load.on::<event::PlayerDropItem>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().settings.tracking.items {
                return Ok(());
            }
            let item = ev.item();
            let id = item.kind().ok().and_then(|k| k.name().ok()).unwrap_or_default();
            if id.is_empty() {
                return Ok(());
            }
            let count = i64::from(item.count().unwrap_or(1).max(1));
            plugin
                .stats()
                .record_item(to_std_uuid(ev.player()), ItemAction::Dropped, &id, count);
            Ok(())
        })?;

    load.on::<event::InventoryPickupItem>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            if !plugin.runtime().settings.tracking.items {
                return Ok(());
            }
            let item = ev.item();
            let id = item.kind().ok().and_then(|k| k.name().ok()).unwrap_or_default();
            if id.is_empty() {
                return Ok(());
            }
            let count = i64::from(item.count().unwrap_or(1).max(1));
            let ent = ev.entity();
            let is_player = Player::online()
                .ok()
                .is_some_and(|list| list.iter().any(|p| p.uuid().to_u128() == ent.to_u128()));
            if !is_player {
                return Ok(());
            }
            plugin
                .stats()
                .record_item(to_std_uuid(ent), ItemAction::PickedUp, &id, count);
            Ok(())
        })?;

    // Chest GUI events
    load.on::<event::InventoryClick>()
        .priority(Priority::HIGH)
        .handle(|plugin, ctx, ev| {
            plugin.gui().handle_click(plugin, ctx, ev);
            Ok(())
        })?;

    load.on::<event::InventoryDrag>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, ev| {
            plugin.gui().handle_drag(ev);
            Ok(())
        })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin.gui().handle_close(ev);
            Ok(())
        })?;

    Ok(())
}
