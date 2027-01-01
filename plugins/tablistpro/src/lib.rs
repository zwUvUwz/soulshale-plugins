//! `tablistpro` — production native Rust plugin inspired by `TAB`.
//!
//! Features:
//! - Direct YAML loader for `../TAB/{config.yml, groups.yml, users.yml, animations.yml,
//!   messages.yml, playerdata.yml}` (fallback `data_dir()`)
//! - Multi-design `header-footer` with `display-condition` evaluation
//! - Per-group (`groups.yml` + `_DEFAULT_`) & per-user (`users.yml`) `tabprefix`, `tabsuffix`,
//!   `customtabname`, `tagprefix`, `tagsuffix`, `customtagname`, plus scoreboard team sorting
//!   (`GROUPS:<list>`, `GROUP_PERMISSIONS:<list>`, `PLACEHOLDER_A_TO_Z`, `PLACEHOLDER_Z_TO_A`,
//!   `PLACEHOLDER_HIGH_TO_LOW`, `PLACEHOLDER_LOW_TO_HIGH`, `ALPHABETICAL`)
//! - Toggleable per-player sidebar scoreboards with `||` 1.20.3+ fixed right-hand columns and
//!   `playerdata.yml` persistence
//! - Configurable multi-bossbar engine with dynamic color/style/progress/text & toggle command
//! - Tick-driven `%animation:<name>%` frame engine (`animations.yml`)
//! - Built-in TAB placeholders + `soulshale.services` placeholder & `Groups` delegation +
//!   `corelib-api` hex/gradient color rendering (`<#rrggbb>...<#/rrggbb>`, `<#rrggbb>...</#rrggbb>`,
//!   `&#rrggbb`, `#rrggbb`, `&`, `§`)
//! - Per-player diff cache for near-zero CPU/bandwidth at 50+ players
//! - Full `/tab` command suite + `/sb` (`/scoreboard`) toggle aliases + exact `tab.*` permissions

pub mod animations;
pub mod cache;
pub mod commands;
pub mod conditions;
pub mod config;
pub mod engine;
pub mod nametag;
pub mod placeholders;
pub mod render;
pub mod sorting;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;
use soulshale_plugin::services::{self, Holder};

use crate::engine::{TabEngine, register_tab_placeholders};
use crate::nametag::{ChatBubbleManager, NameTagManager};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "tablistpro";

/// Main concurrent plugin handle for `tablistpro` (includes merged `nametagdisplay` + bubbles).
#[derive(Debug)]
pub struct TabListPro {
    pub engine: Arc<TabEngine>,
    pub nametag: Arc<NameTagManager>,
    pub bubbles: Arc<ChatBubbleManager>,
    tick_task: Mutex<Option<TaskId>>,
}

impl ConcurrentPlugin for TabListPro {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/tablistpro"));
        let engine = Arc::new(TabEngine::new(data_dir.clone()));
        let nametag = Arc::new(NameTagManager::new(data_dir));
        let nt_cfg = nametag.settings();
        let bubbles = Arc::new(ChatBubbleManager::new(nt_cfg.chat_bubbles.clone()));
        engine.set_hide_nametags_override(nametag.should_hide_vanilla_nametag());

        commands::register_permissions(load)?;
        nametag::commands::register_permissions(load, &nt_cfg)?;
        load.command(commands::build_tab_tree("tlp"))?;
        load.command(commands::build_tab_tree("tablistpro"))?;
        for alias in nametag::commands::COMMAND_ALIASES {
            load.command(nametag::commands::build_tree(alias))?;
        }
        load.command(commands::build_sb_alias_tree("sb"))?;
        let _ = load.command(commands::build_sb_alias_tree("btab"));
        if let Err(err) = load.command(commands::build_sb_alias_tree("scoreboard")) {
            soulshale_plugin::debug!(
                "{PLUGIN_ID}: /scoreboard alias skipped (already registered by host): {err}"
            );
        }

        let engine_for_nt_reload = Arc::clone(&engine);
        nametag::service::bind_on_reload(Some(Arc::new(move |hide_vanilla| {
            engine_for_nt_reload.set_hide_nametags_override(hide_vanilla);
        })));
        nametag::service::register_all(Arc::clone(&nametag));

        // Register custom `scoreboard.toggle-command` if configured to a non-default command.
        let toggle_cmd = engine
            .bundle()
            .state
            .config
            .scoreboard
            .toggle_command
            .trim()
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if !toggle_cmd.is_empty()
            && toggle_cmd != "sb"
            && toggle_cmd != "scoreboard"
            && toggle_cmd != "btab"
            && toggle_cmd != "tab"
            && toggle_cmd != "tlp"
            && toggle_cmd != "tablistpro"
            && !nametag::commands::COMMAND_ALIASES.contains(&toggle_cmd.as_str())
        {
            let _ = load.command(commands::build_sb_alias_tree(&toggle_cmd));
        }

        load.on::<event::PlayerJoin>()
            .priority(Priority::MONITOR)
            .handle(|plugin, ctx, e| {
                plugin.engine.on_player_join(e.player());
                plugin
                    .nametag
                    .on_player_join(ctx, e.player(), e.name(), e.world());
                Ok(())
            })?;

        load.on::<event::PlayerLeave>()
            .priority(Priority::MONITOR)
            .handle(|plugin, _ctx, e| {
                plugin.engine.on_player_leave(e.player(), e.name());
                plugin.bubbles.remove_viewer(e.player());
                if let Some((net_id, per_viewer)) =
                    plugin.nametag.bubble_context_for(e.player(), f64::MAX)
                {
                    plugin.bubbles.despawn_for(e.player(), net_id, &per_viewer);
                }
                plugin.nametag.set_active_bubble_id(e.player(), None);
                plugin.nametag.on_player_leave(e.player());
                Ok(())
            })?;

        load.on::<event::PlayerChangeWorld>()
            .priority(Priority::MONITOR)
            .handle(|plugin, ctx, e| {
                plugin.engine.invalidate_player(e.raw().player);
                if let Some((net_id, per_viewer)) =
                    plugin.nametag.bubble_context_for(e.player(), f64::MAX)
                {
                    plugin.bubbles.despawn_for(e.player(), net_id, &per_viewer);
                }
                plugin.nametag.set_active_bubble_id(e.player(), None);
                plugin
                    .nametag
                    .on_player_world_or_respawn(ctx, e.player(), e.to().world);
                Ok(())
            })?;

        load.on::<event::PlayerToggleSneak>()
            .handle(|plugin, _ctx, e| {
                plugin.nametag.on_toggle_sneak(e.player(), e.on());
                Ok(())
            })?;

        load.on::<event::PlayerDeath>().handle(|plugin, _ctx, e| {
            if let Some((net_id, per_viewer)) =
                plugin.nametag.bubble_context_for(e.player(), f64::MAX)
            {
                plugin.bubbles.despawn_for(e.player(), net_id, &per_viewer);
            }
            plugin.nametag.set_active_bubble_id(e.player(), None);
            plugin.nametag.on_player_death(e.player());
            Ok(())
        })?;

        load.on::<event::PlayerRespawn>().handle(|plugin, ctx, e| {
            if let Some((net_id, per_viewer)) =
                plugin.nametag.bubble_context_for(e.player(), f64::MAX)
            {
                plugin.bubbles.despawn_for(e.player(), net_id, &per_viewer);
            }
            plugin.nametag.set_active_bubble_id(e.player(), None);
            plugin
                .nametag
                .on_player_world_or_respawn(ctx, e.player(), e.to().world);
            Ok(())
        })?;

        load.on::<event::PlayerGameModeChange>()
            .priority(Priority::MONITOR)
            .ignore_cancelled()
            .handle(|plugin, _ctx, e| {
                plugin.nametag.on_gamemode_change(e.player());
                Ok(())
            })?;

        load.on::<event::PlayerTrackEntity>()
            .priority(Priority::MONITOR)
            .ignore_cancelled()
            .handle(|plugin, _ctx, e| {
                plugin
                    .nametag
                    .on_track_entity(e.player(), e.entity(), e.network_id());
                Ok(())
            })?;

        load.on::<event::PlayerUntrackEntity>()
            .priority(Priority::MONITOR)
            .handle(|plugin, _ctx, e| {
                plugin.nametag.on_untrack_entity(e.player(), e.entity());
                Ok(())
            })?;

        load.on::<event::PlayerChat>()
            .priority(Priority::MONITOR)
            .ignore_cancelled()
            .handle(|plugin, _ctx, e| {
                let bcfg = plugin.bubbles.config();
                if bcfg.enabled
                    && let Some((net_id, per_viewer)) =
                        plugin.nametag.bubble_context_for(e.player(), bcfg.max_distance)
                {
                    let new_bid = plugin.bubbles.show_bubble(
                        e.player(),
                        net_id,
                        e.text(),
                        plugin.nametag.current_tick(),
                        per_viewer,
                    );
                    plugin.nametag.set_active_bubble_id(e.player(), new_bid);
                }
                Ok(())
            })?;

        Ok(Self {
            engine,
            nametag,
            bubbles,
            tick_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        let bundle = self.engine.bundle();
        for warn in &bundle.state.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }

        let nt_cfg = self.nametag.settings();
        for warn in &nt_cfg.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID} [nametag]: {warn}");
        }
        self.nametag.bootstrap_online_players();

        // Register `%tab_*%` expansion in `soulshale.services` (ignore if unavailable).
        if let Err(err) = register_tab_placeholders(Arc::clone(&self.engine)) {
            soulshale_plugin::debug!("{PLUGIN_ID}: tab placeholder expansion not registered: {err}");
        }

        // Listen for live group/meta changes from `permcore` / LuckPerms.
        let engine_for_groups = Arc::clone(&self.engine);
        let _ = services::on_groups_changed(move |holder| match holder {
            Holder::Player(uuid) => engine_for_groups.invalidate_player(uuid),
            Holder::Group(_) => engine_for_groups.invalidate_all(),
        });

        // Unified single scheduler driving both 1-tick nametag updates and staggered TAB refreshes.
        let period_ticks = self.engine.recommended_period_ticks();
        let tab_step_ticks = if period_ticks >= 4 { 2 } else { 1 };
        let slices = usize::try_from((period_ticks / tab_step_ticks).max(1)).unwrap_or(1);
        let engine_for_tick = Arc::clone(&self.engine);
        let nametag_for_tick = Arc::clone(&self.nametag);
        let bubbles_for_tick = Arc::clone(&self.bubbles);
        let counter = AtomicU64::new(0);
        let task_id = scheduler::every(Owner::Global, 1, 1, move |_ctx| {
            let n = counter.fetch_add(1, Ordering::Relaxed);
            nametag_for_tick.tick();
            if bubbles_for_tick.config().enabled {
                let pass_map = nametag_for_tick.passenger_snapshot();
                let expired = bubbles_for_tick.tick(nametag_for_tick.current_tick(), &pass_map);
                for u in expired {
                    nametag_for_tick.set_active_bubble_id(u, None);
                }
            }
            if n.is_multiple_of(tab_step_ticks) {
                engine_for_tick.refresh_batch(slices);
            }
            Ok(())
        })?;
        *self.tick_task.lock() = Some(task_id);

        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, designs={}, groups={}, animations={}, scoreboards={}, bossbars={}, period={}t, nametag_profiles={}, glows={}, schema=v{}, throughWall={})",
            env!("CARGO_PKG_VERSION"),
            bundle.state.config_dir.display(),
            bundle.state.config.header_footer.designs.len(),
            bundle.state.groups.groups.len(),
            bundle.state.animations.len(),
            bundle.state.config.scoreboard.scoreboards.len(),
            bundle.state.config.bossbar.bars.len(),
            period_ticks,
            nt_cfg.name_tags.len(),
            nt_cfg.glow_animations.len(),
            nt_cfg.config_version,
            nt_cfg.visibility.through_wall_mode.as_str(),
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task) = self.tick_task.lock().take() {
            let _ = task.cancel();
        }
        let _ = services::unregister_placeholders("tab");
        nametag::service::withdraw_all();
        self.bubbles.shutdown();
        self.nametag.shutdown();
        self.engine.shutdown();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent TabListPro);


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("tablistpro.admin", "Quản trị toàn bộ TablistPro", "Administer TablistPro", "/tlp", 2),
        ("tablistpro.reload", "Tải lại cấu hình TablistPro", "Reload TablistPro configuration", "/tlp reload", 2),
        ("tablistpro.cpu", "Xem thông tin sử dụng CPU của TablistPro", "View TablistPro CPU usage", "/tlp cpu", 2),
        ("tablistpro.dump", "Xuất dữ liệu debug của TablistPro", "Dump TablistPro diagnostics", "/tlp dump", 2),
        ("tablistpro.parse", "Kiểm tra phân tích placeholder", "Parse and test placeholders", "/tlp parse", 2),
        ("tablistpro.change.group", "Thay đổi hiển thị theo nhóm", "Change group tab/prefix settings", "/tlp group", 2),
        ("tablistpro.change.player", "Thay đổi hiển thị cho người chơi", "Change player tab/prefix settings", "/tlp player", 2),
        ("tablistpro.debug", "Xem thông tin debug của TablistPro", "View TablistPro debug info", "/tlp debug", 2),
        ("tablistpro.scoreboard.toggle", "Bật/tắt bảng điểm cá nhân", "Toggle own scoreboard", "/sb toggle", 1),
        ("tablistpro.scoreboard.toggle.other", "Bật/tắt bảng điểm cho người khác", "Toggle another player's scoreboard", "/sb toggle", 2),
        ("tablistpro.scoreboard.show", "Hiển thị bảng điểm cụ thể", "Show a specific scoreboard", "/sb show", 2),
        ("tablistpro.bossbar.toggle", "Bật/tắt thanh bossbar cá nhân", "Toggle own bossbar", "/tlp bossbar", 1),
        ("tablistpro.bossbar.toggle.other", "Bật/tắt thanh bossbar cho người khác", "Toggle another player's bossbar", "/tlp bossbar", 2),
        ("tablistpro.staff", "Đánh dấu là nhân viên (staff) trong tablist", "Mark player as staff in tablist", "/tlp", 2),
        ("tablistpro.nametags.shownametags", "Hiển thị nametag trên đầu người chơi khác", "See nametags above other players", "/ntd", 1),
        ("tablistpro.nametags.showownnametag", "Hiển thị nametag trên đầu chính mình", "See your own nametag", "/ntd", 2),
        ("tablistpro.nametags.reload", "Tải lại cấu hình nametag", "Reload nametag configuration", "/ntd reload", 2),
        ("tablistpro.nametags.debug", "Xem thông tin gỡ lỗi nametag", "View nametag debug information", "/ntd debug", 2),
        ("tablistpro.nametags.hide", "Ẩn nametag của người chơi", "Hide player nametags", "/ntd hide", 2),
        ("tablistpro.nametags.show", "Hiện lại nametag của người chơi", "Show player nametags", "/ntd show", 2),
        ("tablistpro.nametags.refresh", "Làm mới toàn bộ nametag đang hiển thị", "Refresh all active nametags", "/ntd refresh", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use soulshale_plugin::bossbar::{BarColor, BarStyle};
    use soulshale_plugin::scoreboard::{CollisionRule, TeamColor, Visibility};

    use super::*;
    use crate::animations::AnimationEngine;
    use crate::cache::{
        CachedBossBarState, CachedScoreboardState, CachedTeamState, PlayerRenderCache,
    };
    use crate::conditions::{
        ConditionContext, evaluate_condition, evaluate_disable_condition,
        evaluate_display_condition,
    };
    use crate::config::{AnimationDef, PlayerDataStore, TabState};
    use crate::placeholders::{PlayerSnapshot, ResolveEnv, java_pattern_to_strftime};
    use crate::render::{
        normalize_tab_gradients, render_json, render_legacy, strip_colors, trailing_team_color,
    };
    use crate::sorting::{build_team_name, compute_sort_key, rank_to_list_order};

    struct MockCtx {
        vars: HashMap<String, String>,
        perms: Vec<String>,
    }

    impl ConditionContext for MockCtx {
        fn resolve(&self, text: &str) -> String {
            let mut out = text.to_owned();
            for (k, v) in &self.vars {
                out = out.replace(k, v);
            }
            out
        }

        fn has_permission(&self, node: &str) -> bool {
            self.perms.iter().any(|p| p == node)
        }
    }

    #[test]
    fn parse_real_lab_tab_configs_read_only() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\TAB");
        if !lab_dir.is_dir() {
            return;
        }
        let state = TabState::load_from_dir(lab_dir);
        assert!(
            state.warnings.is_empty(),
            "unexpected warnings loading lab TAB configs: {:?}",
            state.warnings
        );
        assert!(state.config.header_footer.enabled);
        assert!(!state.config.header_footer.designs.is_empty());
        assert_eq!(state.config.header_footer.designs[0].0, "default");
        assert!(!state.config.header_footer.designs[0].1.header.is_empty());
        assert!(!state.config.header_footer.designs[0].1.footer.is_empty());

        // Note: lab run/plugins/TAB now mirrors prod Toka_BEOS TAB config (15 groups, 7 anims,
        // 1 scoreboard `environment`, 0 bossbars). Validate loaded state generically.
        assert!(
            state.groups.get_property("_DEFAULT_", "", "tabprefix").is_some()
                || state.groups.get_property("_DEFAULT_", "", "customtabname").is_some()
                || state.groups.get_property("owner", "", "tabprefix").is_some()
        );
        assert!(!state.animations.is_empty());
        assert!(!state.config.scoreboard.scoreboards.is_empty());
    }

    #[test]
    fn parse_real_prod_tab_configs_read_only() {
        let prod_dir = Path::new(r"d:\MC\MC Toka_BEOS\plugins\TAB");
        if !prod_dir.is_dir() {
            return;
        }
        let state = TabState::load_from_dir(prod_dir);
        assert!(
            state.warnings.is_empty(),
            "unexpected warnings loading prod TAB configs: {:?}",
            state.warnings
        );
        assert!(state.config.scoreboard.enabled);
        assert!(state.config.scoreboard.remember_toggle_choice);
        assert_eq!(state.config.scoreboard.delay_on_join_ms, 3000);
        assert_eq!(state.config.scoreboard.scoreboards[0].0, "environment");
        assert!(state.config.bossbar.bars.is_empty()); // `bars: null` handled cleanly

        // Numeric animation keys (`1`, `2`, `101`, `time`, `sb_switch`)
        assert!(state.animations.contains_key("1"));
        assert!(state.animations.contains_key("101"));
        assert!(state.animations.contains_key("time"));
        assert_eq!(state.animations["1"].change_interval_ms, 2500);

        // Groups (`owner`, `mvp++`, `_DEFAULT_`)
        assert!(state.groups.get_property("owner", "", "tabprefix").is_some());
        assert!(state.groups.get_property("mvp++", "", "tabsuffix").is_some());

        // Playerdata (`scoreboard-off` list)
        let pd = PlayerDataStore::load_from_dir(prod_dir);
        assert_eq!(pd.scoreboard_off.len(), 2);
        assert!(!pd.is_scoreboard_visible("b8fd5549-25aa-30ba-819e-18fbd71b3b72", false));
        assert!(pd.is_scoreboard_visible("00000000-0000-0000-0000-000000000001", false));
    }

    #[test]
    fn condition_evaluator_handles_and_or_perms_and_comparisons() {
        let mut vars = HashMap::new();
        vars.insert("%world%".to_owned(), "world_nether".to_owned());
        vars.insert("%player-version-id%".to_owned(), "769".to_owned());
        vars.insert("%bedrock%".to_owned(), "false".to_owned());
        vars.insert("%ping%".to_owned(), "42".to_owned());
        vars.insert("%player%".to_owned(), "AdminToka".to_owned());

        let ctx = MockCtx {
            vars,
            perms: vec!["tablistpro.staff".to_owned()],
        };

        assert!(evaluate_condition("%player-version-id%>=765;%bedrock%=false", &ctx));
        assert!(!evaluate_condition("%player-version-id%>=800;%bedrock%=false", &ctx));
        assert!(evaluate_condition("%world%=test|%world%=world_nether", &ctx));
        assert!(!evaluate_condition("%world%=test|%world%=build", &ctx));
        assert!(evaluate_condition("%world%!=disabledworld", &ctx));
        assert!(evaluate_condition("permission:tablistpro.staff", &ctx));
        assert!(!evaluate_condition("!permission:tablistpro.staff", &ctx));
        assert!(evaluate_condition("!permission:tablistpro.vip", &ctx));
        assert!(evaluate_condition("%ping%<100;%ping%>10", &ctx));
        assert!(evaluate_condition("%player%|-Admin", &ctx));
        assert!(evaluate_condition("%player%-|Toka", &ctx));
        assert!(evaluate_condition("%player%<-minT", &ctx));
        assert!(evaluate_condition("%player%!<-Steve", &ctx));

        assert!(evaluate_display_condition(None, &ctx));
        assert!(!evaluate_disable_condition(None, &ctx));
        assert!(evaluate_disable_condition(Some("%world%=world_nether"), &ctx));
    }

    #[test]
    fn group_and_placeholder_sorting_key_generation() {
        let sorting_types = vec![
            "GROUPS:owner,admin,mod,vip,default".to_owned(),
            "PLACEHOLDER_HIGH_TO_LOW:%balance%".to_owned(),
            "PLACEHOLDER_A_TO_Z:%player%".to_owned(),
        ];

        let make_ctx = |name: &str, bal: &str| MockCtx {
            vars: HashMap::from([
                ("%player%".to_owned(), name.to_owned()),
                ("%balance%".to_owned(), bal.to_owned()),
            ]),
            perms: vec![],
        };

        let owner_key = compute_sort_key(&sorting_types, true, "owner", "Zara", &make_ctx("Zara", "10"));
        let admin_rich = compute_sort_key(&sorting_types, true, "admin", "Bob", &make_ctx("Bob", "5000"));
        let admin_poor = compute_sort_key(&sorting_types, true, "admin", "Alice", &make_ctx("Alice", "100"));
        let default_a = compute_sort_key(&sorting_types, true, "default", "Alice", &make_ctx("Alice", "99999"));
        let default_b = compute_sort_key(&sorting_types, true, "default", "Bob", &make_ctx("Bob", "99999"));
        let unknown = compute_sort_key(&sorting_types, true, "guest", "Aaron", &make_ctx("Aaron", "99999"));

        assert!(owner_key < admin_rich, "owner must sort before admin");
        assert!(admin_rich < admin_poor, "higher balance must sort before lower balance");
        assert!(admin_poor < default_a, "admin must sort before default");
        assert!(default_a < default_b, "Alice must sort before Bob on tie");
        assert!(default_b < unknown, "listed groups must sort before unlisted groups");

        let t1 = build_team_name(&owner_key, "uuid-1");
        let t2 = build_team_name(&admin_rich, "uuid-2");
        assert!(t1 < t2);
        assert!(rank_to_list_order(0, 10) > rank_to_list_order(1, 10));

        // ALPHABETICAL rule check
        let alpha_rules = vec!["ALPHABETICAL".to_owned()];
        let ka = compute_sort_key(&alpha_rules, false, "default", "alice", &make_ctx("alice", "0"));
        let kb = compute_sort_key(&alpha_rules, false, "default", "Bob", &make_ctx("Bob", "0"));
        assert!(ka < kb);
    }

    #[test]
    fn animation_frame_progression_and_wrapping() {
        let mut defs = HashMap::new();
        defs.insert(
            "Welcome".to_owned(),
            AnimationDef {
                change_interval_ms: 200,
                texts: vec!["W_".to_owned(), "We_".to_owned(), "Wel_".to_owned()],
            },
        );
        defs.insert(
            "nested".to_owned(),
            AnimationDef {
                change_interval_ms: 100,
                texts: vec!["[%animation:Welcome%]".to_owned()],
            },
        );

        let engine = AnimationEngine::new(defs);
        assert_eq!(engine.frame_at("Welcome", 0), Some((0, "W_")));
        assert_eq!(engine.frame_at("Welcome", 199), Some((0, "W_")));
        assert_eq!(engine.frame_at("Welcome", 200), Some((1, "We_")));
        assert_eq!(engine.frame_at("Welcome", 400), Some((2, "Wel_")));
        assert_eq!(engine.frame_at("Welcome", 600), Some((0, "W_")));
        assert_eq!(engine.expand(">> %animation:Welcome% <<", 250), ">> We_ <<");
        assert_eq!(engine.expand("%animation:nested%", 450), "[Wel_]");
    }

    #[test]
    fn diff_cache_prevents_redundant_updates() {
        let mut cache = PlayerRenderCache::default();

        // Header/Footer
        assert!(cache.diff_header_footer(r#"{"text":"H1"}"#, r#"{"text":"F1"}"#));
        assert!(!cache.diff_header_footer(r#"{"text":"H1"}"#, r#"{"text":"F1"}"#));
        assert!(cache.diff_header_footer(r#"{"text":"H2"}"#, r#"{"text":"F1"}"#));

        // List name & order
        assert!(cache.diff_list_name(r#"{"text":"[Owner] Toka"}"#));
        assert!(!cache.diff_list_name(r#"{"text":"[Owner] Toka"}"#));
        assert!(cache.diff_list_order(10));
        assert!(!cache.diff_list_order(10));

        // Team diff
        let team_a = CachedTeamState {
            team_name: "t_000_abcd".to_owned(),
            prefix_json: r#"{"text":"[Owner] "}"#.to_owned(),
            suffix_json: r#"{"text":""}"#.to_owned(),
            color: Some(TeamColor::Red),
            collision: CollisionRule::Always,
            visibility: Visibility::Always,
            see_invisibles: false,
        };
        assert_eq!(cache.diff_team(&team_a), (true, None));
        assert_eq!(cache.diff_team(&team_a), (false, None));
        let mut team_b = team_a.clone();
        team_b.team_name = "t_001_abcd".to_owned();
        assert_eq!(
            cache.diff_team(&team_b),
            (true, Some("t_000_abcd".to_owned()))
        );

        // Scoreboard diff
        let sb = CachedScoreboardState {
            active_name: Some("default".to_owned()),
            title_json: r#"{"text":"Server"}"#.to_owned(),
            lines: vec![(r#"{"text":"Online: 5"}"#.to_owned(), None)],
        };
        assert!(cache.diff_scoreboard(&sb));
        assert!(!cache.diff_scoreboard(&sb));

        // Bossbar diff
        let bb = CachedBossBarState {
            text_json: r#"{"text":"Event"}"#.to_owned(),
            progress_bits: 1.0f32.to_bits(),
            color: BarColor::Red,
            style: BarStyle::Progress,
            visible: true,
        };
        assert!(cache.diff_bossbar("ServerInfo", &bb));
        assert!(!cache.diff_bossbar("ServerInfo", &bb));
    }

    #[test]
    fn hex_and_gradient_rendering_supports_all_tab_syntaxes() {
        // Both `</#rrggbb>` (standard TAB) and `<#/rrggbb>` (prompt syntax)
        assert_eq!(
            normalize_tab_gradients("<#FFFFFF>Hello</#FFFF00>"),
            "{#FFFFFF>}Hello{#FFFF00<}"
        );
        assert_eq!(
            normalize_tab_gradients("<#FF0000>&lABC<#/0000FF>"),
            "{#FF0000>}&lABC{#0000FF<}"
        );
        assert_eq!(
            normalize_tab_gradients("<#112233>SolidOnly"),
            "{#112233}SolidOnly"
        );

        let grad_json = render_json("<#FF0000>&lABC<#/0000FF>", true);
        assert!(grad_json.contains("#ff0000"), "missing start hex: {grad_json}");
        assert!(grad_json.contains("#0000ff"), "missing end hex: {grad_json}");
        assert!(grad_json.contains("\"bold\":true"), "missing bold: {grad_json}");

        let legacy = render_legacy("&#19E5E6TPS: &a20.0");
        assert!(legacy.contains("§x§1§9§e§5§e§6"));
        assert!(legacy.contains("§a20.0"));

        assert_eq!(strip_colors("<#FFFFFF>&m---</#f1b9cb> &#d6d6d6Hi &a!"), "--- Hi !");
        assert_eq!(trailing_team_color("&c&l[Admin] &b"), Some(TeamColor::Aqua));
        assert_eq!(trailing_team_color("&#ff5555[Owner] "), Some(TeamColor::Red));
        assert_eq!(trailing_team_color("&#ff0000[Owner] "), Some(TeamColor::DarkRed));
    }

    #[test]
    fn builtin_placeholders_and_delegation_work_end_to_end() {
        let mut state = TabState::load_from_dir(Path::new("nonexistent_dir_for_defaults"));
        state.animations.insert(
            "greet".to_owned(),
            AnimationDef {
                change_interval_ms: 100,
                texts: vec!["Hello".to_owned(), "Welcome".to_owned()],
            },
        );
        let anims = AnimationEngine::new(state.animations.clone());
        let snap = PlayerSnapshot {
            name: "Toka".to_owned(),
            world: "spawn".to_owned(),
            online: 42,
            staff_online: 3,
            ping: 24,
            tps: 19.96,
            memory_used_mb: 1024,
            memory_max_mb: 4096,
            group: "owner".to_owned(),
            prefix: "&c[Owner] ".to_owned(),
            ..PlayerSnapshot::default()
        };
        let ext = |_u: Option<Uuid>, text: &str| text.replace("%custom_rank%", "VIP+");
        let perms = |_: &str| true;
        let env = ResolveEnv {
            state: &state,
            animations: &anims,
            player: &snap,
            now_ms: 150,
            date_str: "01.01.2026",
            time_str: "12:00:00",
            external_resolver: &ext,
            perm_checker: &perms,
        };

        let out = env.resolve_text(
            "%animation:greet% %player% in %world% (%online%/%staffonline%) %ping%ms %tps% %memory-used%/%memory-max% %custom_rank%",
        );
        assert_eq!(out, "Welcome Toka in spawn (42/3) 24ms 20.0 1024/4096 VIP+");
        assert_eq!(java_pattern_to_strftime("dd.MM.yyyy"), "%d.%m.%Y");
        assert_eq!(java_pattern_to_strftime("dd/MMM/YY"), "%d/%b/%y");
        assert_eq!(java_pattern_to_strftime("MMMM d 'at' HH:mm:ss"), "%B %-d at %H:%M:%S");
        assert_eq!(java_pattern_to_strftime("HH:mm:ss"), "%H:%M:%S");

        // Regression: `&#d6d6d6%server_time_dd/MMM/YY%` must resolve both hex color and date tokens.
        let sb_line = env.resolve_text("    &#d6d6d6%server_time_dd/MMM/YY%");
        assert!(!sb_line.contains("%server_time"), "unresolved server_time: {sb_line}");
        assert!(!sb_line.contains("YY"), "literal YY leaked: {sb_line}");
        assert!(!sb_line.contains("MMM"), "literal MMM leaked: {sb_line}");
        let sb_json = render_json(&sb_line, true);
        assert!(!sb_json.contains("&#d6d6d6"), "literal hex leaked: {sb_json}");
        assert!(sb_json.contains("#d6d6d6"), "missing parsed hex color: {sb_json}");

        // Regression: sidebar holder names must never leak `tab_sb_`.
        for idx in 0..15 {
            let h = engine::sidebar_holder(idx);
            assert!(!h.contains("tab_sb"), "holder leaked internal name: {h}");
        }
    }

    #[test]
    fn playerdata_toggle_persistence_round_trip() {
        let tmp = std::env::temp_dir().join(format!(
            "tablistpro_pd_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut pd = PlayerDataStore::default();
        let id = "11111111-2222-3333-4444-555555555555";
        assert!(pd.is_scoreboard_visible(id, false));
        pd.set_scoreboard_visible(id, false, false);
        assert!(!pd.is_scoreboard_visible(id, false));
        pd.set_bossbar_visible(id, true, true);
        assert!(pd.is_bossbar_visible(id, true));
        assert!(pd.save_to_dir(&tmp).is_ok());

        let reloaded = PlayerDataStore::load_from_dir(&tmp);
        assert!(!reloaded.is_scoreboard_visible(id, false));
        assert!(reloaded.is_bossbar_visible(id, true));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn bossbar_color_and_style_parsing() {
        assert_eq!(engine::parse_bar_color("RED"), BarColor::Red);
        assert_eq!(engine::parse_bar_color("blue"), BarColor::Blue);
        assert_eq!(engine::parse_bar_color("unknown"), BarColor::Purple);
        assert_eq!(engine::parse_bar_style("PROGRESS"), BarStyle::Progress);
        assert_eq!(engine::parse_bar_style("NOTCHED_10"), BarStyle::Notched10);
        assert_eq!(engine::parse_bar_style("SEGMENTED_20"), BarStyle::Notched20);
    }

    #[test]
    fn plugin_id_and_permission_constants_match() {
        assert_eq!(PLUGIN_ID, "tablistpro");
        assert_eq!(commands::PERM_ADMIN, "tablistpro.admin");
        assert_eq!(commands::PERM_RELOAD, "tablistpro.reload");
        assert_eq!(commands::PERM_CPU, "tablistpro.cpu");
        assert_eq!(commands::PERM_DUMP, "tablistpro.dump");
        assert_eq!(commands::PERM_SB_TOGGLE, "tablistpro.scoreboard.toggle");
        assert_eq!(commands::PERM_BB_TOGGLE, "tablistpro.bossbar.toggle");
    }
}
