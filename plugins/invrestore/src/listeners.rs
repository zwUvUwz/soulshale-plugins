//! Event listeners capturing automatic inventory snapshots and driving chest GUIs.

use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;

use crate::InvRestore;
use crate::config::BackupReason;
use crate::snapshot::capture_and_store;

/// Registers all event listeners required for automatic backups and GUI interaction.
pub fn register_listeners(load: &mut Load<InvRestore, soulshale_plugin::Concurrent>) -> Result<()> {
    // Player death snapshot.
    load.on::<event::PlayerDeath>().handle(|plugin, ctx, e| {
        let rt = plugin.runtime();
        if !rt.config.is_reason_enabled(&BackupReason::Death) {
            return Ok(());
        }
        let _ = capture_and_store(ctx, plugin.storage(), &rt.config, e.player(), "DEATH");
        Ok(())
    })?;

    // Player join snapshot.
    load.on::<event::PlayerJoin>().handle(|plugin, ctx, e| {
        let rt = plugin.runtime();
        if !rt.config.is_reason_enabled(&BackupReason::Join) {
            return Ok(());
        }
        let _ = capture_and_store(ctx, plugin.storage(), &rt.config, e.player(), "JOIN");
        Ok(())
    })?;

    // Player quit snapshot.
    load.on::<event::PlayerLeave>().handle(|plugin, ctx, e| {
        plugin.gui().sessions.close(e.player());
        let rt = plugin.runtime();
        if !rt.config.is_reason_enabled(&BackupReason::Quit) {
            return Ok(());
        }
        let _ = capture_and_store(ctx, plugin.storage(), &rt.config, e.player(), "QUIT");
        Ok(())
    })?;

    // World change snapshot.
    load.on::<event::PlayerChangeWorld>()
        .handle(|plugin, ctx, e| {
            let rt = plugin.runtime();
            if !rt.config.is_reason_enabled(&BackupReason::WorldChange) {
                return Ok(());
            }
            let _ = capture_and_store(
                ctx,
                plugin.storage(),
                &rt.config,
                e.player(),
                "WORLD_CHANGE",
            );
            Ok(())
        })?;

    // Interactive chest GUI click handler.
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if (e.flags() & menu_flag::PLUGIN) == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin.gui().sessions.matches_menu_type(player, e.menu_type()) {
            return Ok(());
        }
        e.cancel();
        let rt = plugin.runtime();
        plugin
            .gui()
            .handle_click(ctx, plugin.storage(), &rt.config, player, e.slot())
    })?;

    // Guard drags inside tracked InvRestore GUIs.
    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if (e.flags() & menu_flag::PLUGIN) == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin.gui().sessions.matches_menu_type(player, e.menu_type()) {
            return Ok(());
        }
        if e.slots().iter().any(|&s| (0..54).contains(&s)) {
            e.cancel();
        }
        Ok(())
    })?;

    // Prevent stale/replaced close events from clobbering active menu sessions.
    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
            plugin
                .gui()
                .sessions
                .close_if_container(e.player(), e.container());
            Ok(())
        })?;

    Ok(())
}
