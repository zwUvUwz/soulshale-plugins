//! `/rpggui` (`/rpgskillsgui`, `/skills`, `/skillgui`) commands, tab completion, and permissions.

use std::sync::Arc;
use std::time::Instant;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, Owner, PermissionDefault, Player, Sender, raw, scheduler};

use crate::RpgSkillsGui;
use crate::gui::{
    PERM_ADMIN, PERM_RANKING, PERM_RELOAD, PERM_USE, RuntimeState, open_fishing_gui,
    open_language_gui, open_overview_gui, open_ranking_gui, open_skill_gui,
};
use crate::service;
use crate::text::{skill_display_name, to_text};

/// Core permission nodes registered by `rpgskills-gui`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    (PERM_USE, PermissionDefault::True),
    (PERM_RANKING, PermissionDefault::True),
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
];

/// Root command label and aliases.
pub const ROOT_COMMANDS: &[&str] = &["rpggui", "rpgskillsgui", "skills", "skillgui"];

/// Registers all `rpgskills-gui` permission nodes.
pub fn register_permissions(load: &mut Load<RpgSkillsGui, Concurrent>) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers `/rpggui`, `/rpgskillsgui`, `/skills`, and `/skillgui`.
pub fn register_commands(load: &mut Load<RpgSkillsGui, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<RpgSkillsGui, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_bare(&plugin.state, inv);
                Ok(1)
            })
            .then(
                Command::<RpgSkillsGui, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| Ok(suggest_args(&plugin.state, req.remaining())))
                    .executes(|plugin, _ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        let reply = dispatch_command(&plugin.state, inv, raw_args);
                        if !reply.is_empty() {
                            let _ = inv.reply(&to_text(&reply));
                        }
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("rpgskills-gui skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            raw::commands::has_permission(uuid, node).unwrap_or(false)
                || raw::commands::has_permission(uuid, PERM_ADMIN).unwrap_or(false)
        }
        _ => true,
    }
}

fn handle_bare(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    match inv.sender() {
        Sender::Player(uuid) => {
            if !has_perm(inv, PERM_USE) {
                let _ = inv.reply(&to_text("&cYou don't have permission to use this command."));
                return;
            }
            let st = Arc::clone(state);
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                if let Err(e) = open_overview_gui(&st, pctx, uuid) {
                    let _ = Player::new(uuid)
                        .send(to_text(&format!("&cFailed to open Skill Overview: {e}")));
                }
                Ok(())
            });
        }
        _ => {
            let _ = inv.reply(&to_text(&format_status(state)));
        }
    }
}

fn dispatch_command(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    raw_args: &str,
) -> String {
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    if tokens.is_empty() {
        handle_bare(state, inv);
        return String::new();
    }

    match tokens[0].to_ascii_lowercase().as_str() {
        "gui" | "overview" | "menu" => {
            handle_bare(state, inv);
            String::new()
        }
        "ranking" | "top" | "leaderboard" => {
            if !has_perm(inv, PERM_RANKING) {
                return "&cYou don't have permission to view rankings.".to_owned();
            }
            let skill = tokens.get(1).copied().unwrap_or("OVERALL").to_ascii_uppercase();
            if let Sender::Player(uuid) = inv.sender() {
                let st = Arc::clone(state);
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    if let Err(e) = open_ranking_gui(&st, pctx, uuid, &skill, 0) {
                        let _ = Player::new(uuid)
                            .send(to_text(&format!("&cFailed to open ranking GUI: {e}")));
                    }
                    Ok(())
                });
                return String::new();
            }
            let entries = service::get_top(&skill, 10);
            if entries.is_empty() {
                return format!("&7No ranking entries available for &f{skill}&7.");
            }
            let mut out = format!("&6=== Top {} ===", skill_display_name(&skill));
            for (i, e) in entries.iter().enumerate() {
                out.push_str(&format!("\n&e#{:<2} &f{} &7(Lv.{})", i + 1, e.name, e.level));
            }
            out
        }
        "skill" => {
            let Some(name) = tokens.get(1) else {
                return "&cUsage: /rpggui skill <name>".to_owned();
            };
            let Sender::Player(uuid) = inv.sender() else {
                return "&cThis command is for players only.".to_owned();
            };
            if !has_perm(inv, PERM_USE) {
                return "&cYou don't have permission to use this command.".to_owned();
            }
            let st = Arc::clone(state);
            let skill_name = (*name).to_owned();
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                if let Err(e) = open_skill_gui(&st, pctx, uuid, &skill_name) {
                    let _ = Player::new(uuid)
                        .send(to_text(&format!("&cFailed to open skill menu: {e}")));
                }
                Ok(())
            });
            String::new()
        }
        "fishing" | "treasures" => {
            let Sender::Player(uuid) = inv.sender() else {
                return "&cThis command is for players only.".to_owned();
            };
            if !has_perm(inv, PERM_USE) {
                return "&cYou don't have permission to use this command.".to_owned();
            }
            let st = Arc::clone(state);
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                if let Err(e) = open_fishing_gui(&st, pctx, uuid, 0) {
                    let _ = Player::new(uuid).send(to_text(&format!(
                        "&cFailed to open Fishing Treasures GUI: {e}"
                    )));
                }
                Ok(())
            });
            String::new()
        }
        "lang" | "language" => {
            let Sender::Player(uuid) = inv.sender() else {
                return "&cThis command is for players only.".to_owned();
            };
            if !has_perm(inv, PERM_USE) {
                return "&cYou don't have permission to use this command.".to_owned();
            }
            if let Some(target_loc) = tokens.get(1) {
                let loc = target_loc.to_ascii_lowercase();
                let bundle = state.bundle();
                if !bundle.langs.contains_key(&loc) {
                    return format!("&cLanguage '{loc}' does not exist.");
                }
                return match state.set_player_locale(uuid, &loc) {
                    Ok(()) => format!("&aGUI language changed to &e{loc}&a."),
                    Err(e) => format!("&cFailed to save language: {e}"),
                };
            }
            let st = Arc::clone(state);
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                if let Err(e) = open_language_gui(&st, pctx, uuid) {
                    let _ = Player::new(uuid).send(to_text(&format!(
                        "&cFailed to open Language Selector GUI: {e}"
                    )));
                }
                Ok(())
            });
            String::new()
        }
        "reload" => {
            if !has_perm(inv, PERM_RELOAD) {
                return "&cYou don't have permission to reload.".to_owned();
            }
            let started = Instant::now();
            match state.reload() {
                Ok(b) => format!(
                    "&aReloaded RpgSkillsGui configs ({} abilities, {} langs) in {}ms.",
                    b.abilities.len(),
                    b.langs.len(),
                    started.elapsed().as_millis()
                ),
                Err(e) => format!("&cReload failed: {e}"),
            }
        }
        "status" => format_status(state),
        "version" => format!(
            "&6RpgSkillsGui &fv{} &7(rpgskills.v1: {})",
            env!("CARGO_PKG_VERSION"),
            if service::is_available() { "online" } else { "offline" }
        ),
        _ => concat!(
            "&6=== RpgSkillsGui Commands ===\n",
            "&e/rpggui &7- Open Skill Overview GUI\n",
            "&e/rpggui ranking [skill] &7- Open Leaderboard GUI\n",
            "&e/rpggui skill <name> &7- Open Skill Abilities GUI\n",
            "&e/rpggui fishing &7- Open Fishing Treasures GUI\n",
            "&e/rpggui lang [locale] &7- Change GUI language\n",
            "&e/rpggui reload &7- Reload YAML templates\n",
            "&e/rpggui status &7- Show plugin status\n",
            "&e/rpggui version &7- Show plugin version"
        )
        .to_owned(),
    }
}

fn format_status(state: &Arc<RuntimeState>) -> String {
    let b = state.bundle();
    format!(
        "&6RpgSkillsGui Status\n&7Config dir: &f{}\n&7Abilities templates: &f{}\n&7Languages: &f{}\n&7Default locale: &f{}\n&7rpgskills.v1: &f{}\n&7Open GUIs: &f{}",
        b.config_dir.display(),
        b.abilities.len(),
        b.langs.len(),
        b.default_locale(),
        if service::is_available() { "online" } else { "offline" },
        state.sessions.len(),
    )
}

fn suggest_args(state: &Arc<RuntimeState>, remaining: &str) -> Vec<String> {
    let subs = [
        "ranking", "skill", "fishing", "lang", "reload", "status", "version",
    ];
    let trimmed = remaining.trim_start();
    if !trimmed.contains(' ') {
        let lower = trimmed.to_ascii_lowercase();
        return subs
            .iter()
            .filter(|s| s.starts_with(&lower))
            .map(|s| (*s).to_owned())
            .collect();
    }
    let mut parts = trimmed.split_whitespace();
    let first = parts.next().unwrap_or("").to_ascii_lowercase();
    let prefix = parts.next().unwrap_or("").to_ascii_lowercase();
    let bundle = state.bundle();
    match first.as_str() {
        "skill" => bundle
            .abilities
            .keys()
            .map(|k| k.to_ascii_lowercase())
            .filter(|k| k.starts_with(&prefix))
            .collect(),
        "ranking" | "top" => bundle
            .ranking_categories()
            .into_iter()
            .map(|k| k.to_ascii_lowercase())
            .filter(|k| k.starts_with(&prefix))
            .collect(),
        "lang" | "language" => bundle
            .langs
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}
