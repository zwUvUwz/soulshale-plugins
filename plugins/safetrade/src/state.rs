//! Shared concurrent runtime state for `safetrade`.

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::config::ConfigBundle;
use crate::engine::TradeEngine;
use crate::error::TradeResult;
use crate::gui::TradeGuiManager;

/// Top-level concurrent state shared across commands, events, scheduler, and `safetrade.v1`.
#[derive(Debug)]
pub struct TradeState {
    /// Plugin data directory (`plugins/safetrade`).
    pub data_dir: PathBuf,
    /// Reloadable YAML config bundle (`config.yml`, `currencies.yml`, `guis.yml`, `lang.yml`).
    pub bundle: RwLock<ConfigBundle>,
    /// Atomic trade state machine, request queue, toggle store, and history logger.
    pub engine: Arc<TradeEngine>,
    /// Open Chest GUI tracker and currency prompt state.
    pub gui: TradeGuiManager,
}

impl TradeState {
    /// Initializes state loading configs from sibling `../AxTrade/` when present.
    pub fn init(data_dir: PathBuf) -> TradeResult<Self> {
        let _ = std::fs::create_dir_all(&data_dir);
        let cfg_dir = ConfigBundle::resolve_config_dir(&data_dir);
        let bundle = ConfigBundle::load_from_dir(&cfg_dir)?;
        let toggled_path = cfg_dir.join("toggled.yml");
        let history_path = data_dir.join("trade-history.log");
        Ok(Self {
            data_dir,
            bundle: RwLock::new(bundle),
            engine: Arc::new(TradeEngine::new(toggled_path, history_path)),
            gui: TradeGuiManager::new(),
        })
    }

    /// Reloads all YAML configs from disk without interrupting active trades.
    pub fn reload(&self) -> TradeResult<Vec<String>> {
        let cfg_dir = ConfigBundle::resolve_config_dir(&self.data_dir);
        let reloaded = ConfigBundle::load_from_dir(&cfg_dir)?;
        let warnings = reloaded.warnings.clone();
        *self.bundle.write() = reloaded;
        Ok(warnings)
    }
}
