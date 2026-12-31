//! `anvilcolor` — 1:1 native Rust Soulshale replacement for `AnvilColors-1.0.5.jar`.
//!
//! Features:
//! - Direct `config.yml` compatibility with sibling `../AnvilColors/config.yml` (all 5 keys:
//!   `require-permissions`, `italics`, `level-cost`, `cost-per-color`, `debug`).
//! - Legacy `&` color & formatting codes, hex `&#RRGGBB` / `<#RRGGBB>` / `&x&R&R&G&G&B&B`,
//!   and MiniMessage tags & `<gradient:...>...</gradient>`.
//! - Permission enforcement matching `anvilcolors.color.*`, `anvilcolors.color.<code>`,
//!   `anvilcolors.color.hex` / `anvilcolors.hex`, `anvilcolors.format.*`,
//!   `anvilcolors.format.<code>`, and `anvilcolors.admin`.
//! - `AnvilPrepare` event hook that applies formatted `minecraft:custom_name` and optional
//!   `level-cost` (flat or per-code).
//! - Commands: `/anvilcolors` and alias `/anvilcolor` (`reload`, `status`, `version`).

pub mod config;
pub mod formatter;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::i18n::I18n;
use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::config::{AnvilColorConfig, load_from_dir, load_or_create};
use crate::formatter::{PermissionCheck, compute_extra_cost, format_anvil_name};

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "anvilcolor";

/// Admin permission node (`default: op`).
pub const PERM_ADMIN: &str = "anvilcolors.admin";
/// Reload permission node (`default: op`, matching `AnvilColors/plugin.yml`).
pub const PERM_RELOAD: &str = "anvilcolors.reload";
/// Hex color permission node (alias accepted alongside `anvilcolors.color.hex`).
pub const PERM_HEX: &str = "anvilcolors.hex";
/// Legacy/canonical hex color permission node.
pub const PERM_COLOR_HEX: &str = "anvilcolors.color.hex";
/// Wildcard color permission node.
pub const PERM_COLOR_ALL: &str = "anvilcolors.color.*";
/// Wildcard formatting permission node.
pub const PERM_FORMAT_ALL: &str = "anvilcolors.format.*";

struct PlayerPerms {
    player: Uuid,
}

impl PermissionCheck for PlayerPerms {
    fn has(&self, node: &str) -> bool {
        Player::new(self.player).has_permission(node).unwrap_or(false)
    }
}

/// Main concurrent plugin handle for `anvilcolor`.
#[derive(Debug)]
pub struct AnvilColor {
    config: RwLock<AnvilColorConfig>,
    config_dir: PathBuf,
    warnings: RwLock<Vec<String>>,
    i18n: Arc<I18n>,
}

impl AnvilColor {
    /// Returns a snapshot of the active configuration.
    pub fn config(&self) -> AnvilColorConfig {
        self.config.read().clone()
    }

    /// Reloads `config.yml` and language files from disk and logs any warnings.
    pub fn reload(&self) -> Vec<String> {
        let loaded = load_from_dir(&self.config_dir);
        let locale = loaded.config.locale.clone();
        *self.config.write() = loaded.config;
        *self.warnings.write() = loaded.warnings.clone();
        self.i18n.set_locale(&locale);
        self.i18n.reload();
        loaded.warnings
    }
}

impl ConcurrentPlugin for AnvilColor {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/anvilcolor"));
        let loaded = load_or_create(&data_dir);
        let i18n = Arc::new(I18n::load(
            &data_dir,
            &loaded.config.locale,
            &[("en", EN_YML), ("vi", VI_YML)],
        ));

        register_permissions(load)?;
        register_commands(load)?;
        register_events(load)?;

        Ok(Self {
            config: RwLock::new(loaded.config),
            config_dir: loaded.config_dir,
            warnings: RwLock::new(loaded.warnings),
            i18n,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_perm_meta();
        for warn in self.warnings.read().iter() {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        let cfg = self.config();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, require-permissions={}, italics={}, level-cost={}, cost-per-color={})",
            env!("CARGO_PKG_VERSION"),
            self.config_dir.display(),
            cfg.require_permissions,
            cfg.italics.as_str(),
            cfg.level_cost,
            cfg.cost_per_color,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        Ok(())
    }
}

fn register_permissions(load: &mut Load<AnvilColor, soulshale_plugin::Concurrent>) -> Result<()> {
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    load.permission(PERM_COLOR_ALL, PermissionDefault::True)?;
    load.permission(PERM_FORMAT_ALL, PermissionDefault::True)?;
    load.permission(PERM_COLOR_HEX, PermissionDefault::True)?;
    load.permission(PERM_HEX, PermissionDefault::True)?;
    for ch in "0123456789abcdef".chars() {
        load.permission(&format!("anvilcolors.color.{ch}"), PermissionDefault::True)?;
    }
    for ch in "klmnor".chars() {
        load.permission(&format!("anvilcolors.format.{ch}"), PermissionDefault::True)?;
    }
    Ok(())
}

fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_ADMIN, "Quản trị AnvilColor và tải lại cấu hình", "Administer AnvilColor and reload config", "/ac", 2);
    reg(PERM_RELOAD, "Tải lại cấu hình AnvilColor", "Reload AnvilColor config", "/anvilcolors", 2);
    reg(PERM_COLOR_ALL, "Dùng mọi mã màu trong đe", "Use all color codes in anvils", "/ac", 1);
    reg(PERM_FORMAT_ALL, "Dùng mọi mã định dạng trong đe", "Use all formatting codes in anvils", "/ac", 1);
    reg(PERM_COLOR_HEX, "Dùng màu HEX khi đổi tên trong đe", "Use HEX colors in anvils", "/ac", 1);
    reg(PERM_HEX, "Cho phép màu HEX rút gọn trong đe", "Allow HEX color syntax in anvils", "/ac", 1);
}

type Cmd = Command<AnvilColor, soulshale_plugin::Concurrent>;

fn register_commands(load: &mut Load<AnvilColor, soulshale_plugin::Concurrent>) -> Result<()> {
    for root in ["ac", "anvilcolor", "anvilcolors"] {
        load.command(
            Cmd::literal(root)
                .executes(|plugin, _ctx, inv| cmd_status(plugin, inv))
                .then(Cmd::literal("reload").executes(cmd_reload))
                .then(Cmd::literal("status").executes(|plugin, _ctx, inv| cmd_status(plugin, inv)))
                .then(Cmd::literal("version").executes(cmd_version)),
        )?;
    }
    Ok(())
}

fn is_admin(inv: &Invocation<'_>) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            let p = Player::new(uuid);
            p.has_permission(PERM_ADMIN).unwrap_or(false)
                || p.has_permission(PERM_RELOAD).unwrap_or(false)
        }
        _ => true,
    }
}

fn cmd_reload(plugin: &AnvilColor, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    if !is_admin(inv) {
        inv.reply(&Text::legacy(&plugin.i18n.raw("errors.no_perm")))?;
        return Ok(0);
    }
    let warnings = plugin.reload();
    let cfg = plugin.config();
    let req_perms = cfg.require_permissions.to_string();
    let level_cost = cfg.level_cost.to_string();
    let cost_per_color = cfg.cost_per_color.to_string();
    let warn_count = warnings.len().to_string();
    inv.reply(&Text::legacy(&plugin.i18n.get(
        "cmd.reload.ok",
        &[
            ("require_permissions", &req_perms),
            ("italics", cfg.italics.as_str()),
            ("level_cost", &level_cost),
            ("cost_per_color", &cost_per_color),
            ("warnings", &warn_count),
        ],
    )))?;
    Ok(1)
}

fn cmd_status(plugin: &AnvilColor, inv: &Invocation<'_>) -> Result<i32> {
    if !is_admin(inv) {
        inv.reply(&Text::legacy(&plugin.i18n.raw("errors.no_perm")))?;
        return Ok(0);
    }
    let cfg = plugin.config();
    let dir = plugin.config_dir.display().to_string();
    let req_perms = cfg.require_permissions.to_string();
    let level_cost = cfg.level_cost.to_string();
    let cost_per_color = cfg.cost_per_color.to_string();
    let debug = cfg.debug.to_string();
    inv.reply(&Text::legacy(&plugin.i18n.get(
        "cmd.status",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("dir", &dir),
            ("require_permissions", &req_perms),
            ("italics", cfg.italics.as_str()),
            ("level_cost", &level_cost),
            ("cost_per_color", &cost_per_color),
            ("debug", &debug),
        ],
    )))?;
    Ok(1)
}

fn cmd_version(plugin: &AnvilColor, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    inv.reply(&Text::legacy(&plugin.i18n.get(
        "cmd.version",
        &[("version", env!("CARGO_PKG_VERSION"))],
    )))?;
    Ok(1)
}

fn register_events(load: &mut Load<AnvilColor, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::AnvilPrepare>()
        .priority(Priority::NORMAL)
        .handle(|plugin, _ctx, e| {
            let raw_name = e.name();
            if raw_name.is_empty() || e.result().is_empty() {
                return Ok(());
            }

            let cfg = plugin.config();
            let perms = PlayerPerms { player: e.player() };
            let formatted = format_anvil_name(raw_name, cfg.italics, cfg.require_permissions, &perms);
            if !formatted.has_formatting {
                return Ok(());
            }

            let text = Text::from(formatted.component);
            // Mutate the lent anvil result item handle directly (copying via `to_owned()` discards
            // changes instead of updating the anvil output slot).
            let handle = e.result().handle();
            let meta = ItemMeta::new().name(text);
            let mut applied = false;
            for (comp_name, comp_snbt) in meta.components() {
                if soulshale_plugin::raw::items::set_component(handle, &comp_name, &comp_snbt)
                    .is_ok()
                {
                    applied = true;
                }
            }
            if applied {
                let extra =
                    compute_extra_cost(cfg.level_cost, cfg.cost_per_color, formatted.codes_used);
                if extra > 0 {
                    e.set_cost(e.cost().saturating_add(extra));
                }
                if cfg.debug {
                    soulshale_plugin::info!(
                        "{PLUGIN_ID}: renamed '{raw_name}' with {} code(s), extra_cost={extra}",
                        formatted.codes_used
                    );
                }
            } else {
                soulshale_plugin::debug!(
                    "{PLUGIN_ID}: failed to apply formatted custom_name component for '{raw_name}'"
                );
            }
            Ok(())
        })?;
    Ok(())
}

soulshale_plugin::export_plugin!(concurrent AnvilColor);

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::Path;

    use crate::config::{ItalicsMode, load_from_dir, parse_config_yaml};
    use crate::formatter::{AllowAll, compute_extra_cost, format_anvil_name};

    struct SetPerms(HashSet<&'static str>);

    impl SetPerms {
        fn of(nodes: &[&'static str]) -> Self {
            Self(nodes.iter().copied().collect())
        }
    }

    impl PermissionCheck for SetPerms {
        fn has(&self, node: &str) -> bool {
            self.0.contains(node)
        }
    }

    #[test]
    fn parse_real_lab_anvilcolors_config_readonly() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\AnvilColors");
        if !lab_dir.join("config.yml").is_file() {
            return;
        }
        let loaded = load_from_dir(lab_dir);
        assert!(
            loaded.warnings.is_empty(),
            "unexpected warnings: {:?}",
            loaded.warnings
        );
        let cfg = &loaded.config;
        assert!(!cfg.require_permissions);
        assert_eq!(cfg.italics, ItalicsMode::Force);
        assert_eq!(cfg.level_cost, 0);
        assert!(!cfg.cost_per_color);
        assert!(!cfg.debug);
    }

    #[test]
    fn config_handles_all_modes_and_warnings() {
        let (cfg, warnings) = parse_config_yaml(
            "require-permissions: true\nitalics: remove\nlevel-cost: 5\ncost-per-color: true\ndebug: true\n",
        );
        assert!(warnings.is_empty());
        assert!(cfg.require_permissions);
        assert_eq!(cfg.italics, ItalicsMode::Remove);
        assert_eq!(cfg.level_cost, 5);
        assert!(cfg.cost_per_color);
        assert!(cfg.debug);

        let (bad, bad_warnings) = parse_config_yaml("italics: bogus\nlevel-cost: -3\n");
        assert_eq!(bad.italics, ItalicsMode::Force);
        assert_eq!(bad.level_cost, 0);
        assert_eq!(bad_warnings.len(), 2);
    }

    #[test]
    fn legacy_hex_and_minimessage_formatting() {
        let res = format_anvil_name("&c&lBlade", ItalicsMode::Remove, false, &AllowAll);
        assert_eq!(res.codes_used, 2);
        let json = res.component.to_json();
        assert!(json.contains("\"color\":\"red\""), "json={json}");
        assert!(json.contains("\"bold\":true"), "json={json}");
        assert!(json.contains("\"italic\":false"), "json={json}");
        assert!(json.contains("\"text\":\"Blade\""), "json={json}");

        let hex = format_anvil_name("&#FF8800Sun", ItalicsMode::Force, false, &AllowAll);
        assert_eq!(hex.codes_used, 1);
        let hex_json = hex.component.to_json();
        assert!(hex_json.contains("#FF8800"), "json={hex_json}");
        assert!(hex_json.contains("\"italic\":true"), "json={hex_json}");

        let mini = format_anvil_name("<#00FFAA><bold>Gem</bold></#00FFAA>", ItalicsMode::None, false, &AllowAll);
        assert_eq!(mini.codes_used, 2);
        let mini_json = mini.component.to_json();
        assert!(mini_json.contains("#00FFAA"), "json={mini_json}");
        assert!(mini_json.contains("\"bold\":true"), "json={mini_json}");

        let bungee = format_anvil_name("&x&1&1&2&2&3&3Box", ItalicsMode::Remove, false, &AllowAll);
        assert_eq!(bungee.codes_used, 1);
        assert!(bungee.component.to_json().contains("#112233"));

        let grad = format_anvil_name("<gradient:#FF0000:#0000FF>Hi!</gradient>", ItalicsMode::Remove, false, &AllowAll);
        assert_eq!(grad.codes_used, 1);
        let grad_json = grad.component.to_json();
        assert!(grad_json.contains("#FF0000"), "json={grad_json}");
        assert!(grad_json.contains("#0000FF"), "json={grad_json}");
    }

    #[test]
    fn permission_filtering_and_cost_calculation() {
        let perms = SetPerms::of(&["anvilcolors.color.a", "anvilcolors.format.l"]);
        let res = format_anvil_name("&aGreen &cRed &lBold &nUnder &#123456Hex", ItalicsMode::Remove, true, &perms);
        // Allowed: &a, &l (2). Denied: &c, &n, &#123456 (kept literally).
        assert_eq!(res.codes_used, 2);
        let json = res.component.to_json();
        assert!(json.contains("\"color\":\"green\""), "json={json}");
        assert!(json.contains("&cRed "), "json={json}");
        assert!(json.contains("&nUnder "), "json={json}");
        assert!(json.contains("&#123456Hex"), "json={json}");

        let hex_perm = SetPerms::of(&["anvilcolors.hex"]);
        let hex_ok = format_anvil_name("<#ABCDEF>Glow", ItalicsMode::Remove, true, &hex_perm);
        assert_eq!(hex_ok.codes_used, 1);
        assert!(hex_ok.component.to_json().contains("#ABCDEF"));

        assert_eq!(compute_extra_cost(5, false, 3), 5);
        assert_eq!(compute_extra_cost(5, true, 3), 15);
        assert_eq!(compute_extra_cost(0, true, 3), 0);
        assert_eq!(compute_extra_cost(5, true, 0), 0);
    }

    #[test]
    fn closing_tag_mismatch_and_length_cap() {
        let res = format_anvil_name("<red><bold>Hi</red>Still</bold>", ItalicsMode::Remove, false, &AllowAll);
        let json = res.component.to_json();
        assert!(json.contains("Hi"), "json={json}");
        assert!(json.contains("Still"), "json={json}");

        let long_input = format!("<red>{}</red>", "a".repeat(2000));
        let capped = format_anvil_name(&long_input, ItalicsMode::Remove, false, &AllowAll);
        assert!(capped.component.to_json().len() < 1000);
    }
}
