//! `motdping` — 1:1 production native Rust replacement for `MiniMOTD 2.2.4`.
//!
//! Features:
//! - Direct HOCON-compatible parser for `../MiniMOTD/main.conf` & `plugin_settings.conf` (fallback `data_dir()`)
//! - Strict PNG 64x64 IHDR validation & pre-encoded base64 favicon cache (`icons/*.png`)
//! - Full MiniMessage (`<rainbow>`, `<gradient>`, `<#rrggbb>`, decorations, `<reset>`) + legacy `&`/`§` rendering
//! - `<online_players>`, `<max_players>`, and optional `soulshale.services` placeholder resolution
//! - Zero-allocation hot path on Soulshale's `SERVER_LIST_PING` event for static MOTDs & favicons
//! - Full player count customization (`max-players`, `just-x-more`, `fake-players`, `allow-exceeding-maximum`,
//!   `disable-player-list-hover`, `hide-player-count`)
//! - `/mp` (`/motdping`, `/motd`) `[reload|about|help]` gated by `minimotd.admin`

pub mod commands;
pub mod config;
pub mod hocon;
pub mod icons;
pub mod player_count;
pub mod render;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use abi_support::i18n::I18n;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;

use crate::config::MotdState;
use crate::player_count::compute_player_count;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "motdping";

/// Main concurrent plugin state for `motdping`.
#[derive(Debug)]
pub struct MotdPing {
    data_dir: PathBuf,
    pub i18n: Arc<I18n>,
    state: RwLock<Arc<MotdState>>,
    rng_state: AtomicU64,
}

impl MotdPing {
    /// Returns a cheap `Arc` snapshot of the active configuration and icon cache.
    pub fn state(&self) -> Arc<MotdState> {
        Arc::clone(&*self.state.read())
    }

    /// Reloads all HOCON configs, locale files, and 64x64 PNG favicons atomically from disk.
    pub fn reload_state(&self) -> Arc<MotdState> {
        self.i18n.reload();
        let fresh = Arc::new(MotdState::load_from_disk(&self.data_dir));
        *self.state.write() = Arc::clone(&fresh);
        fresh
    }

    /// Lock-free, zero-allocation fast PRNG (SplitMix64) for hot server-list pings.
    #[inline]
    fn next_rand_u64(&self) -> u64 {
        let z = self
            .rng_state
            .fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed)
            .wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Applies MOTD, player-count settings, hover visibility, and favicon to a live ping event.
    fn handle_ping(&self, e: &mut event::ServerListPingEvent<'_>) {
        // Clone the Arc snapshot before calling external placeholder services so no
        // RwLockReadGuard is held across cross-plugin IPC.
        let st = self.state();

        let hostname = e.hostname();
        if st.plugin_settings.proxy_settings.virtual_host_test_mode {
            soulshale_plugin::info!(
                "{PLUGIN_ID}: virtual-host ping from {} -> hostname='{}' handshake='{}'",
                e.address(),
                hostname,
                e.handshake_host(),
            );
        }

        let cfg = st.config_for_host(hostname);
        let rng_players = self.next_rand_u64();
        let counts = compute_player_count(
            e.online(),
            e.max(),
            &cfg.raw.player_count_settings,
            rng_players,
        );

        e.set_online(counts.online);
        e.set_max(counts.max);
        if counts.hide_players {
            e.set_hide_players(true);
        } else if counts.disable_hover {
            e.set_sample(&st.empty_sample);
        }

        if cfg.entries.is_empty() {
            return;
        }

        let rng_pick = self.next_rand_u64();
        let entry_idx = (rng_pick as usize) % cfg.entries.len();
        let Some(entry) = cfg.entries.get(entry_idx) else {
            return;
        };

        if cfg.raw.motd_enabled {
            if let Some(static_motd) = &entry.motd.static_text {
                e.set_motd(static_motd);
            } else {
                let dynamic = entry.motd.render_dynamic(
                    counts.online,
                    counts.max,
                    render::resolve_host_placeholders,
                );
                e.set_motd(&dynamic);
            }
        }

        if cfg.raw.icon_enabled {
            let rng_icon = self.next_rand_u64();
            if let Some(favicon) = entry.icon.resolve(&st.icons, rng_icon) {
                e.set_favicon(favicon);
            }
        }
    }
}

impl ConcurrentPlugin for MotdPing {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/motdping"));
        let initial = Arc::new(MotdState::load_from_disk(&data_dir));

        commands::register_permissions(load)?;
        for alias in ["mp", "motdping", "motd"] {
            load.command(commands::build_tree(alias))?;
        }

        load.on::<event::ServerListPing>()
            .priority(Priority::NORMAL)
            .ignore_cancelled()
            .handle(|plugin, _ctx, e| {
                plugin.handle_ping(e);
                Ok(())
            })?;

        let i18n = Arc::new(I18n::load(
            &data_dir,
            "vi",
            &[("en", EN_YML), ("vi", VI_YML)],
        ));
        let seed = rand::random::<u64>() | 1;
        Ok(Self {
            data_dir,
            i18n,
            state: RwLock::new(initial),
            rng_state: AtomicU64::new(seed),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("minimotd.admin", "Quản trị và tải lại cấu hình MOTD máy chủ", "Administer and reload server MOTD config", "/mp", 2);
        let st = self.state();
        for warn in &st.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, motds={}, icons={}, motd_enabled={}, icon_enabled={}, max_players={} [enabled={}])",
            env!("CARGO_PKG_VERSION"),
            st.config_dir.display(),
            st.main.entries.len(),
            st.icons.len(),
            st.main.raw.motd_enabled,
            st.main.raw.icon_enabled,
            st.main.raw.player_count_settings.max_players,
            st.main.raw.player_count_settings.max_players_enabled,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent MotdPing);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_id_and_permission_constants_match() {
        assert_eq!(PLUGIN_ID, "motdping");
        assert_eq!(commands::PERM_ADMIN, "minimotd.admin");
    }
}
