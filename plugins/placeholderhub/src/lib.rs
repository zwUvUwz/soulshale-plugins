//! `placeholderhub` — 1:1 native Rust replacement for `PlaceholderAPI 2.12.3`
//! with 25 built-in native expansions and the relational `placeholderhub.v1` C-ABI service.

pub mod abi_service;
pub mod commands;
pub mod config;
pub mod expansions;
pub mod host_env;
pub mod parser;
pub mod registry;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::i18n::I18n;
use abi_support::service;
use parking_lot::RwLock;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");
use soulshale_plugin::Concurrent;
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, ServicePriority};
use uuid::Uuid;

use crate::abi_service::{SERVICE_V1, ServiceRuntime};
use crate::config::HubConfig;
use crate::expansions::{BUILTIN_EXPANSION_IDS, DELEGATED_LOW_PRIORITY_IDS};
use crate::host_env::HostEnv;
use crate::registry::ExpansionRegistry;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "placeholderhub";

/// Main plugin state shared across concurrent Soulshale callbacks.
#[derive(Debug)]
pub struct PlaceholderHub {
    pub registry: Arc<ExpansionRegistry>,
    pub host_env: Arc<HostEnv>,
    pub config: Arc<RwLock<HubConfig>>,
    pub i18n: Arc<I18n>,
}

impl PlaceholderHub {
    /// Creates a new `PlaceholderHub` with all 25 built-in expansions registered.
    pub fn new(cfg: HubConfig) -> Self {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| PathBuf::from("plugins/placeholderhub"));
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));
        let registry = Arc::new(ExpansionRegistry::new());
        expansions::register_all(&registry);
        Self {
            registry,
            host_env: Arc::new(HostEnv::new()),
            config: Arc::new(RwLock::new(cfg)),
            i18n,
        }
    }

    /// Reloads `PlaceholderAPI/config.yml` (fallback `plugins/placeholderhub/config.yml`).
    pub fn reload_config(&self) -> HubConfig {
        let cfg = soulshale_plugin::data_dir()
            .map(|dir| HubConfig::load_from_data_dir(&dir))
            .unwrap_or_default();
        *self.config.write() = cfg.clone();
        self.i18n.reload();
        cfg
    }

    /// Resolves `%id_params%` placeholders (including nested `{id_params}`).
    pub fn parse_percent(&self, player: Option<Uuid>, text: &str) -> String {
        let cfg = self.config.read().clone();
        parser::resolve_percent(&self.registry, self.host_env.as_ref(), &cfg, player, text)
    }

    /// Resolves relational `%rel_id_params%` placeholders between two players.
    pub fn parse_relational(
        &self,
        one: Option<Uuid>,
        two: Option<Uuid>,
        text: &str,
    ) -> String {
        let cfg = self.config.read().clone();
        parser::resolve_relational(&self.registry, self.host_env.as_ref(), &cfg, one, two, text)
    }

    fn register_soulshale_services(&self) -> Result<()> {
        for &id in &BUILTIN_EXPANSION_IDS {
            let priority = if DELEGATED_LOW_PRIORITY_IDS.contains(&id) {
                ServicePriority::Low
            } else {
                ServicePriority::Highest
            };
            let registry = Arc::clone(&self.registry);
            let env = Arc::clone(&self.host_env);
            let config = Arc::clone(&self.config);
            let ns = id.to_owned();
            services::register_placeholders(id, priority, move |player, params| {
                let cfg = config.read().clone();
                let u = player.map(|p| Uuid::from_u128(p.to_u128()));
                parser::resolve_single(&registry, env.as_ref(), &cfg, u, &ns, params)
            })?;
        }
        Ok(())
    }
}

impl ConcurrentPlugin for PlaceholderHub {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let cfg = soulshale_plugin::data_dir()
            .map(|dir| HubConfig::load_from_data_dir(&dir))
            .unwrap_or_default();
        let plugin = Self::new(cfg);

        // Register permissions & `/papi` (`/placeholderapi`) commands.
        commands::register_permissions(load)?;
        commands::register_commands(load)?;

        // Subscribe to player lifecycle events to maintain live player snapshots.
        load.on::<event::PlayerJoin>().handle(|this, ctx, ev| {
            this.host_env.refresh_player(ctx, ev.player());
            Ok(())
        })?;
        load.on::<event::PlayerRespawn>().handle(|this, ctx, ev| {
            this.host_env.refresh_player(ctx, ev.player());
            Ok(())
        })?;
        load.on::<event::PlayerDeath>().handle(|this, ctx, ev| {
            this.host_env.refresh_player(ctx, ev.player());
            Ok(())
        })?;
        load.on::<event::PlayerAdvancementDone>()
            .handle(|this, ctx, ev| {
                let key = ev.advancement();
                if !key.is_empty() {
                    this.host_env.mark_advancement_done(ev.player(), key);
                }
                this.host_env.refresh_player(ctx, ev.player());
                Ok(())
            })?;
        load.on::<event::PlayerGameModeChange>()
            .handle(|this, ctx, ev| {
                this.host_env.refresh_player(ctx, ev.player());
                Ok(())
            })?;
        load.on::<event::PlayerLeave>().handle(|this, _ctx, ev| {
            let uuid = Uuid::from_u128(ev.player().to_u128());
            this.host_env.remove_player(uuid);
            Ok(())
        })?;

        // Initialize and provide versioned C-ABI `placeholderhub.v1` service table.
        let env_dyn: Arc<dyn registry::ResolveEnv> = plugin.host_env.clone();
        abi_service::init_runtime(Arc::new(ServiceRuntime {
            registry: Arc::clone(&plugin.registry),
            env: env_dyn,
            config: Arc::clone(&plugin.config),
        }));
        service::provide(&SERVICE_V1)?;

        // Register all 25 expansion namespaces on `soulshale.services::PLACEHOLDERS`.
        plugin.register_soulshale_services()?;

        Ok(plugin)
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("placeholderapi.*", "Toàn bộ quyền quản trị PlaceholderHub", "All PlaceholderHub permissions", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.admin", "Quyền quản trị PlaceholderHub", "Administer PlaceholderHub", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.help", "Xem hướng dẫn lệnh PlaceholderHub", "View PlaceholderHub command help", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.info", "Xem thông tin chi tiết expansion", "View expansion details", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.list", "Liệt kê các expansion đã đăng ký", "List registered expansions", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.parse", "Thử phân giải placeholder cho người chơi", "Parse placeholders for a player", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.reload", "Tải lại cấu hình PlaceholderHub", "Reload PlaceholderHub configuration", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.version", "Xem phiên bản PlaceholderHub", "View PlaceholderHub version", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.register", "Đăng ký expansion mới", "Register an expansion", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.unregister", "Hủy đăng ký expansion", "Unregister an expansion", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.ecloud", "Truy cập lệnh eCloud PlaceholderHub", "Access PlaceholderHub eCloud commands", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.ecloud.list", "Xem danh sách expansion trên eCloud", "List available eCloud expansions", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.ecloud.info", "Xem thông tin expansion trên eCloud", "View eCloud expansion info", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.ecloud.download", "Tải expansion từ eCloud", "Download expansions from eCloud", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.ecloud.status", "Xem trạng thái eCloud PlaceholderHub", "View eCloud expansion status", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.ecloud.clear", "Xóa cache eCloud PlaceholderHub", "Clear local eCloud cache", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.ecloud.refresh", "Làm mới cache eCloud PlaceholderHub", "Refresh local eCloud cache", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.ecloud.update", "Cập nhật expansion eCloud", "Update registered eCloud expansions", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.ecloud.placeholders", "Xem danh sách placeholder của expansion", "List placeholders of an expansion", "/ph", 2);
        abi_support::perms::register_perm_meta("placeholderapi.updatenotify", "Nhận thông báo cập nhật PlaceholderHub", "Receive PlaceholderHub update notifications", "/ph", 2);
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled — {} built-in expansions registered (placeholderhub.v1 active)",
            self.registry.enabled_count()
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let _ = service::withdraw::<abi_service::PlaceholderHubServiceV1>();
        for &id in &BUILTIN_EXPANSION_IDS {
            let _ = services::unregister_placeholders(id);
        }
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent PlaceholderHub);

#[cfg(test)]
mod tests;
