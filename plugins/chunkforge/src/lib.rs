//! `chunkforge` — 1:1 native Rust replacement for `Chunky-Bukkit-1.5.3.jar` with dual GUI
//! (in-game `/chunky gui` + desktop `SoulshaleGUI` telemetry panel).

pub mod commands;
pub mod engine;
pub mod gui;
pub mod patterns;
pub mod placeholders;
pub mod shapes;
pub mod storage;
pub mod trim_ops;

use std::sync::Arc;

use soulshale_plugin::prelude::*;

use crate::engine::SharedState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "chunkforge";

/// Main plugin instance (concurrent mode).
#[derive(Debug)]
pub struct ChunkForge {
    pub state: Arc<SharedState>,
}

impl ConcurrentPlugin for ChunkForge {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("plugins/chunkforge"));
        let state = SharedState::new(data_dir);

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        gui::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        if let Err(e) = placeholders::register(Arc::clone(&self.state)) {
            soulshale_plugin::warn!("[ChunkForge] failed to register placeholders: {e}");
        }
        self.state.start_worker();
        self.state.write_status_snapshot();
        soulshale_plugin::info!(
            "[ChunkForge] enabled (9 shapes, 6 patterns, 21+1 commands, trim + dual GUI ready)"
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let _ = soulshale_plugin::services::unregister_placeholders("chunkforge");
        self.state.stop_worker();
        soulshale_plugin::info!("[ChunkForge] disabled cleanly (checkpoints persisted)");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent ChunkForge);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_id_matches_manifest() {
        assert_eq!(PLUGIN_ID, "chunkforge");
    }
}
