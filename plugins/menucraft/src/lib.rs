//! `menucraft` — 1:1 native Rust replacement for `DeluxeMenus`.
//!
//! Directly loads `DeluxeMenus/config.yml` and `gui_menus/**/*.yml` without edits, evaluates
//! requirements including a fast zero-overhead built-in JS expression engine, executes all 18
//! action types with `<delay=ticks>` and `<chance=N>`, and serves live menus over
//! `soulshale.inventories` + `abi_support::OpenMenuTracker`.

pub mod actions;
pub mod commands;
pub mod config;
pub mod items;
pub mod js_eval;
pub mod requirements;
pub mod runtime;
pub mod schema;

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load};

use crate::runtime::MenuState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "menucraft";

/// Main plugin state.
#[derive(Debug)]
pub struct MenuCraft {
    /// Shared runtime state (registry, meta store, open sessions, refresh tasks).
    pub state: Arc<MenuState>,
}

impl ConcurrentPlugin for MenuCraft {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir().unwrap_or_else(|_| std::path::PathBuf::from("plugins/menucraft"));
        let state = Arc::new(MenuState::new(data_dir));

        commands::register_permissions(load)?;
        commands::register_commands(load, &state)?;
        runtime::register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let reg = self.state.registry.read();
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled: loaded {} menus ({} warnings) from {}",
            reg.menu_order.len(),
            reg.warnings.len(),
            reg.config_dir.display()
        );
        for w in &reg.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let tasks: Vec<_> = self
            .state
            .update_tasks
            .write()
            .drain()
            .map(|(_, t)| t)
            .collect();
        for t in tasks {
            let _ = t.cancel();
        }
        self.state.sessions.clear();
        self.state.save_meta();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent MenuCraft);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::MenuRegistry;
    use std::path::Path;

    #[test]
    fn plugin_id_matches_manifest() {
        assert_eq!(PLUGIN_ID, "menucraft");
    }

    #[test]
    fn loads_default_lab_deluxemenus_if_present() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\DeluxeMenus");
        if !lab_dir.join("config.yml").is_file() {
            return;
        }
        let reg = MenuRegistry::load_from_dir(lab_dir).expect("lab DeluxeMenus load");
        assert!(
            reg.warnings.is_empty(),
            "unexpected lab warnings: {:?}",
            reg.warnings
        );
        assert!(
            reg.menu_order.len() >= 3,
            "expected at least 3 lab menus (got {})",
            reg.menu_order.len()
        );
    }

    #[test]
    fn loads_all_25_real_menus_and_evaluates_all_46_js_expressions_readonly() {
        // Strictly READ-ONLY validation approved by coordinator (#87). Zero writes anywhere.
        let prod_dir = Path::new(r"d:\MC\MC Toka_BEOS\plugins\DeluxeMenus");
        if !prod_dir.join("config.yml").is_file() {
            return;
        }
        let reg = MenuRegistry::load_from_dir(prod_dir).expect("prod DeluxeMenus load");
        assert!(
            reg.warnings.is_empty(),
            "unexpected warnings loading 25 real menus: {:?}",
            reg.warnings
        );
        assert_eq!(
            reg.menu_order.len(),
            25,
            "expected all 25 real menus, got {}",
            reg.menu_order.len()
        );

        let mut js_count = 0usize;
        let mut js_pass_count = 0usize;
        for menu_id in &reg.menu_order {
            let menu = reg.get(menu_id).expect("menu present");
            assert!(
                menu.size.is_multiple_of(9) && (9..=54).contains(&menu.size),
                "menu {} invalid normalized size {}",
                menu.id,
                menu.size
            );
            for item in &menu.items {
                for block in [
                    item.view_requirement.as_ref(),
                    item.click_requirement.as_ref(),
                    item.left_click_requirement.as_ref(),
                    item.right_click_requirement.as_ref(),
                    item.middle_click_requirement.as_ref(),
                    item.shift_left_click_requirement.as_ref(),
                    item.shift_right_click_requirement.as_ref(),
                ]
                .into_iter()
                .flatten()
                {
                    for req in &block.requirements {
                        if req.req_type == "javascript" {
                            let raw_expr = req.expression.as_deref().unwrap_or("");
                            let high_expr = raw_expr
                                .replace("%statistic_hours_played%", "100")
                                .replace("%statistic_days_played%", "100")
                                .replace("%playerpoints_points%", "500");
                            let low_expr = raw_expr
                                .replace("%statistic_hours_played%", "0")
                                .replace("%statistic_days_played%", "0")
                                .replace("%playerpoints_points%", "0");
                            let high = js_eval::eval_bool(&high_expr).unwrap_or_else(|e| {
                                panic!("JS eval failed (high) in {} ({raw_expr}): {e}", menu.id)
                            });
                            let low = js_eval::eval_bool(&low_expr).unwrap_or_else(|e| {
                                panic!("JS eval failed (low) in {} ({raw_expr}): {e}", menu.id)
                            });
                            assert!(
                                high,
                                "expected high placeholder value to satisfy {raw_expr} in {}",
                                menu.id
                            );
                            assert!(
                                !low,
                                "expected low placeholder value to fail {raw_expr} in {}",
                                menu.id
                            );
                            js_count += 1;
                            js_pass_count += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(js_count, 46, "expected 46 real JS expressions");
        assert_eq!(js_pass_count, 46);
    }
}
