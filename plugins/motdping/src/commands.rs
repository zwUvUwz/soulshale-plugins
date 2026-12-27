//! `/mp` (`/motdping`, `/motd`) `[reload|about|help]` command tree and permission registration (`minimotd.admin`).

use soulshale_plugin::prelude::*;

use crate::{MotdPing, PLUGIN_ID};

/// Admin permission node matching MiniMOTD 2.2.4.
pub const PERM_ADMIN: &str = "minimotd.admin";

/// Registers the `minimotd.admin` permission node.
pub fn register_permissions(load: &mut Load<MotdPing, soulshale_plugin::Concurrent>) -> Result<()> {
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    Ok(())
}

/// Builds the `/mp` / `/motdping` / `/motd` command tree (`reload`, `about`, `help`).
pub fn build_tree(literal: &str) -> Command<MotdPing, soulshale_plugin::Concurrent> {
    type Cmd = Command<MotdPing, soulshale_plugin::Concurrent>;
    Cmd::literal(literal)
        .requires(PERM_ADMIN)
        .executes(|plugin, _ctx, inv| send_help(plugin, inv))
        .then(
            Cmd::literal("help")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| send_help(plugin, inv)),
        )
        .then(
            Cmd::literal("about")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| send_about(plugin, inv)),
        )
        .then(
            Cmd::literal("reload")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| handle_reload(plugin, inv)),
        )
}

fn send_help(plugin: &MotdPing, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let text = [
        plugin.i18n.raw("help.header"),
        plugin.i18n.raw("help.reload"),
        plugin.i18n.raw("help.about"),
        plugin.i18n.raw("help.help"),
    ]
    .join("\n");
    inv.reply(&Text::mini(&text))?;
    Ok(1)
}

fn send_about(plugin: &MotdPing, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let st = plugin.state();
    let pcs = &st.main.raw.player_count_settings;
    let dir_s = st.config_dir.display().to_string();
    let motds_s = st.main.entries.len().to_string();
    let motd_en_s = st.main.raw.motd_enabled.to_string();
    let icons_s = st.icons.len().to_string();
    let icon_en_s = st.main.raw.icon_enabled.to_string();
    let max_s = pcs.max_players.to_string();
    let max_en_s = pcs.max_players_enabled.to_string();
    let jxm_s = pcs.just_x_more_settings.enabled.to_string();
    let jxm_x_s = pcs.just_x_more_settings.x_value.to_string();
    let fake_s = pcs.fake_players.enabled.to_string();
    let hide_s = pcs.hide_player_count.to_string();
    let no_hover_s = pcs.disable_player_list_hover.to_string();
    let msg = [
        plugin.i18n.get(
            "cmd.about.line1",
            &[("plugin", PLUGIN_ID), ("version", env!("CARGO_PKG_VERSION"))],
        ),
        plugin.i18n.get("cmd.about.line2", &[("dir", &dir_s)]),
        plugin.i18n.get(
            "cmd.about.line3",
            &[
                ("motds", &motds_s),
                ("motd_enabled", &motd_en_s),
                ("icons", &icons_s),
                ("icon_enabled", &icon_en_s),
            ],
        ),
        plugin.i18n.get(
            "cmd.about.line4",
            &[
                ("max", &max_s),
                ("max_enabled", &max_en_s),
                ("jxm", &jxm_s),
                ("jxm_x", &jxm_x_s),
                ("fake", &fake_s),
                ("hide", &hide_s),
                ("no_hover", &no_hover_s),
            ],
        ),
    ]
    .join("\n");
    inv.reply(&Text::mini(&msg))?;
    Ok(1)
}

fn handle_reload(plugin: &MotdPing, inv: &soulshale_plugin::Invocation<'_>) -> Result<i32> {
    let st = plugin.reload_state();
    let motds_s = st.main.entries.len().to_string();
    let icons_s = st.icons.len().to_string();
    let extra_s = st.extra_configs.len().to_string();
    let dir_s = st.config_dir.display().to_string();
    let msg = plugin.i18n.get(
        "cmd.reload.ok",
        &[
            ("motds", &motds_s),
            ("icons", &icons_s),
            ("extra", &extra_s),
            ("dir", &dir_s),
        ],
    );
    inv.reply(&Text::mini(&msg))?;
    for warn in &st.warnings {
        let wmsg = plugin.i18n.get("cmd.reload.warning", &[("warning", warn)]);
        inv.reply(&Text::mini(&wmsg))?;
    }
    Ok(1)
}
