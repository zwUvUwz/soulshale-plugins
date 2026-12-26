//! `noteblocklib` — 1:1 native Rust replacement for `NoteBlockAPI-1.7.0.jar`.

pub mod commands;
pub mod engine;
pub mod instrument;
pub mod nbs;
pub mod service;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::i18n::I18n;
use parking_lot::Mutex;
use soulshale_plugin::event::PlayerLeave;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;

use crate::engine::PlaybackEngine;
use crate::service::NoteBlockServiceV1;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "noteblocklib";

/// Main plugin state for `noteblocklib`.
#[derive(Debug)]
pub struct NoteBlockLib {
    songs_dir: PathBuf,
    pub engine: Arc<PlaybackEngine>,
    pub i18n: Arc<I18n>,
    tick_task: Mutex<Option<TaskId>>,
}

impl NoteBlockLib {
    /// Returns the directory used to resolve relative `.nbs` filenames for `/nbs play`.
    pub fn songs_dir(&self) -> &PathBuf {
        &self.songs_dir
    }
}

impl ConcurrentPlugin for NoteBlockLib {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/noteblocklib"));
        let songs_dir = data_dir.join("songs");
        let _ = std::fs::create_dir_all(&songs_dir);
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));

        let engine = Arc::new(PlaybackEngine::new());
        service::set_global_engine(Arc::clone(&engine));

        abi_support::service::provide(&service::NOTEBLOCK_SERVICE_V1)?;
        commands::register_permissions(load)?;
        commands::register_commands(load)?;

        // Clean up active playback when a player disconnects.
        load.on::<PlayerLeave>().handle(|plugin, _ctx, ev| {
            let uuid = uuid::Uuid::from_bytes(abi_support::ffi::uuid_to_bytes(ev.player()));
            plugin.engine.stop(&uuid);
            Ok(())
        })?;

        Ok(Self {
            songs_dir,
            engine,
            i18n,
            tick_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("noteblocklib.admin", "Quản trị và phát nhạc NoteBlockLib", "Administer and control NoteBlockLib playback", "/nbl", 2);
        let engine = Arc::clone(&self.engine);
        let task = scheduler::every(Owner::Global, 1, 1, move |_| {
            engine.tick_dispatch();
            Ok(())
        })?;
        *self.tick_task.lock() = Some(task);

        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (service={} v{}, songs_dir={})",
            env!("CARGO_PKG_VERSION"),
            service::SERVICE_NAME,
            service::SERVICE_VERSION,
            self.songs_dir.display(),
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task) = self.tick_task.lock().take() {
            let _ = task.cancel();
        }
        self.engine.stop_all();
        service::clear_global_engine();
        let _ = abi_support::service::withdraw::<NoteBlockServiceV1>();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent NoteBlockLib);
