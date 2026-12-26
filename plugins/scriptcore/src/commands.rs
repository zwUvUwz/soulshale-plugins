//! Admin management commands (`/scriptcore`, `/sc`, `/rs`) matching Skript's `/sk` workflow.

use abi_support::i18n::I18n;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault};

use crate::ScriptCore;
use crate::manager::{ReloadReport, ScriptStatus};
use crate::util::translate_color;

/// Full admin permission for `/scriptcore`.
pub const PERM_ADMIN: &str = "scriptcore.admin";
/// Permission for `/scriptcore reload`.
pub const PERM_RELOAD: &str = "scriptcore.reload";

/// Registers `scriptcore.*` permissions.
pub fn register_permissions(load: &mut Load<ScriptCore, Concurrent>) -> Result<()> {
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    Ok(())
}

/// Registers `/scriptcore` and aliases `/sc`, `/rs`.
pub fn register_commands(load: &mut Load<ScriptCore, Concurrent>) -> Result<()> {
    for root in ["scriptcore", "sc", "rs"] {
        load.command(build_tree(root))?;
    }
    Ok(())
}

fn reply_legacy(inv: &Invocation<'_>, msg: &str) -> Result<()> {
    inv.reply(&Text::legacy(&translate_color(msg)))
}

fn format_reload_report(i18n: &I18n, report: &ReloadReport, target: &str) -> String {
    let ms = format!("{:.2}", report.elapsed_us as f64 / 1000.0);
    let active = report.active.to_string();
    let disabled = report.disabled.to_string();
    let errors = report.errors.len().to_string();
    let mut lines = vec![i18n.get(
        "cmd.reload.summary",
        &[
            ("target", target),
            ("ms", &ms),
            ("active", &active),
            ("disabled", &disabled),
            ("errors", &errors),
        ],
    )];
    for (name, err) in &report.errors {
        lines.push(i18n.get("cmd.reload.error_item", &[("name", name), ("err", err)]));
    }
    lines.join("\n")
}

fn build_tree(root: &'static str) -> Command<ScriptCore, Concurrent> {
    type Cmd = Command<ScriptCore, Concurrent>;

    Cmd::literal(root)
        .requires(PERM_ADMIN)
        .executes(move |plugin, _ctx, inv| {
            let (active, disabled, errored) = plugin.manager.counts();
            let vars = plugin.manager.vars().count();
            let (a, d, e, v) = (
                active.to_string(),
                disabled.to_string(),
                errored.to_string(),
                vars.to_string(),
            );
            reply_legacy(
                inv,
                &plugin.i18n.get(
                    "cmd.root.summary",
                    &[
                        ("version", env!("CARGO_PKG_VERSION")),
                        ("active", &a),
                        ("disabled", &d),
                        ("errored", &e),
                        ("vars", &v),
                        ("root", root),
                    ],
                ),
            )?;
            Ok(1)
        })
        // /sc list
        .then(Cmd::literal("list").executes(|plugin, _ctx, inv| {
            let i18n = &plugin.i18n;
            let scripts = plugin.manager.list_scripts();
            if scripts.is_empty() {
                reply_legacy(inv, &i18n.raw("cmd.list.empty"))?;
                return Ok(0);
            }
            let count = scripts.len().to_string();
            let mut lines = vec![i18n.get("cmd.list.header", &[("count", &count)])];
            for s in &scripts {
                let badge = match &s.status {
                    ScriptStatus::Active => "&a●",
                    ScriptStatus::Disabled => "&7○",
                    ScriptStatus::Error(_) => "&c✖",
                };
                let status_txt = match &s.status {
                    ScriptStatus::Active => {
                        let ev = s.events.len().to_string();
                        let cm = s.commands.len().to_string();
                        let tm = s.timers.len().to_string();
                        let cl = s.call_count.to_string();
                        i18n.get(
                            "cmd.list.item_active",
                            &[("events", &ev), ("cmds", &cm), ("timers", &tm), ("calls", &cl)],
                        )
                    }
                    ScriptStatus::Disabled => i18n.raw("cmd.list.item_disabled"),
                    ScriptStatus::Error(e) => i18n.get("cmd.list.item_error", &[("err", e)]),
                };
                lines.push(format!("  {badge} &f{} &8— {status_txt}", s.file_name));
            }
            reply_legacy(inv, &lines.join("\n"))?;
            Ok(i32::try_from(scripts.len()).unwrap_or(1))
        }))
        // /sc reload [all|<name>]
        .then(
            Cmd::literal("reload")
                .requires(PERM_RELOAD)
                .executes(|plugin, _ctx, inv| {
                    plugin.i18n.reload();
                    let report = plugin.manager.reload_all();
                    reply_legacy(inv, &format_reload_report(&plugin.i18n, &report, "all"))?;
                    Ok(i32::try_from(report.active).unwrap_or(0))
                })
                .then(
                    Cmd::argument("target", ArgType::Word).executes(|plugin, _ctx, inv| {
                        plugin.i18n.reload();
                        let target = inv.string("target").unwrap_or("all");
                        match plugin.manager.reload_one(target) {
                            Ok(report) => {
                                reply_legacy(
                                    inv,
                                    &format_reload_report(&plugin.i18n, &report, target),
                                )?;
                                Ok(i32::try_from(report.active).unwrap_or(0))
                            }
                            Err(e) => {
                                reply_legacy(
                                    inv,
                                    &plugin.i18n.get("errors.generic", &[("err", &e)]),
                                )?;
                                Ok(0)
                            }
                        }
                    }),
                ),
        )
        // /sc enable <name>
        .then(
            Cmd::literal("enable").then(
                Cmd::argument("name", ArgType::Word).executes(|plugin, _ctx, inv| {
                    let name = inv.string("name").unwrap_or_default();
                    match plugin.manager.enable_script(name) {
                        Ok(report) => {
                            let rep = format_reload_report(&plugin.i18n, &report, name);
                            reply_legacy(
                                inv,
                                &plugin
                                    .i18n
                                    .get("cmd.enable.done", &[("name", name), ("report", &rep)]),
                            )?;
                            Ok(1)
                        }
                        Err(e) => {
                            reply_legacy(
                                inv,
                                &plugin.i18n.get("errors.generic", &[("err", &e)]),
                            )?;
                            Ok(0)
                        }
                    }
                }),
            ),
        )
        // /sc disable <name>
        .then(
            Cmd::literal("disable").then(
                Cmd::argument("name", ArgType::Word).executes(|plugin, _ctx, inv| {
                    let name = inv.string("name").unwrap_or_default();
                    match plugin.manager.disable_script(name) {
                        Ok(()) => {
                            reply_legacy(
                                inv,
                                &plugin.i18n.get("cmd.disable.done", &[("name", name)]),
                            )?;
                            Ok(1)
                        }
                        Err(e) => {
                            reply_legacy(
                                inv,
                                &plugin.i18n.get("errors.generic", &[("err", &e)]),
                            )?;
                            Ok(0)
                        }
                    }
                }),
            ),
        )
        // /sc info <name>
        .then(
            Cmd::literal("info").then(
                Cmd::argument("name", ArgType::Word).executes(|plugin, _ctx, inv| {
                    let i18n = &plugin.i18n;
                    let name = inv.string("name").unwrap_or_default();
                    let Some(s) = plugin.manager.script_info(name) else {
                        reply_legacy(inv, &i18n.get("errors.script_not_found", &[("name", name)]))?;
                        return Ok(0);
                    };
                    let status_line = match &s.status {
                        ScriptStatus::Active => i18n.raw("cmd.info.status_active"),
                        ScriptStatus::Disabled => i18n.raw("cmd.info.status_disabled"),
                        ScriptStatus::Error(e) => i18n.get("cmd.info.status_error", &[("err", e)]),
                    };
                    let none = i18n.raw("cmd.info.none");
                    let events = if s.events.is_empty() {
                        none.clone()
                    } else {
                        s.events
                            .iter()
                            .map(|(ev, f)| format!("{ev}->{f}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    let cmds = if s.commands.is_empty() {
                        none.clone()
                    } else {
                        s.commands
                            .iter()
                            .map(|(c, _, f)| format!("/{c}->{f}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    let timers = if s.timers.is_empty() {
                        none.clone()
                    } else {
                        s.timers
                            .iter()
                            .map(|(t, f)| format!("{t}t->{f}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    let last_err = s.last_error.as_deref().unwrap_or("none");
                    let ms = format!("{:.2}", s.compile_us as f64 / 1000.0);
                    let calls = s.call_count.to_string();
                    reply_legacy(
                        inv,
                        &i18n.get(
                            "cmd.info.body",
                            &[
                                ("name", &s.name),
                                ("file", &s.file_name),
                                ("status", &status_line),
                                ("ms", &ms),
                                ("calls", &calls),
                                ("events", &events),
                                ("commands", &cmds),
                                ("timers", &timers),
                                ("last_error", last_err),
                            ],
                        ),
                    )?;
                    Ok(1)
                }),
            ),
        )
        // /sc vars [prefix]
        .then(
            Cmd::literal("vars")
                .executes(|plugin, _ctx, inv| {
                    let entries = plugin.manager.vars().list_prefix("");
                    reply_legacy(inv, &format_vars_list(&plugin.i18n, &entries, ""))?;
                    Ok(i32::try_from(entries.len()).unwrap_or(0))
                })
                .then(
                    Cmd::argument("prefix", ArgType::Word).executes(|plugin, _ctx, inv| {
                        let prefix = inv.string("prefix").unwrap_or_default();
                        let entries = plugin.manager.vars().list_prefix(prefix);
                        reply_legacy(inv, &format_vars_list(&plugin.i18n, &entries, prefix))?;
                        Ok(i32::try_from(entries.len()).unwrap_or(0))
                    }),
                ),
        )
        // /sc varset <k> <v>
        .then(
            Cmd::literal("varset").then(
                Cmd::argument("key", ArgType::Word).then(
                    Cmd::argument("value", ArgType::GreedyString).executes(
                        |plugin, _ctx, inv| {
                            let key = inv.string("key").unwrap_or_default();
                            let value = inv.string("value").unwrap_or_default();
                            match plugin.manager.vars().set(key, value) {
                                Ok(()) => {
                                    reply_legacy(
                                        inv,
                                        &plugin.i18n.get(
                                            "cmd.varset.done",
                                            &[("key", key), ("value", value)],
                                        ),
                                    )?;
                                    Ok(1)
                                }
                                Err(e) => {
                                    reply_legacy(
                                        inv,
                                        &plugin.i18n.get("errors.generic", &[("err", &e)]),
                                    )?;
                                    Ok(0)
                                }
                            }
                        },
                    ),
                ),
            ),
        )
        // /sc vardel <k>
        .then(
            Cmd::literal("vardel").then(
                Cmd::argument("key", ArgType::Word).executes(|plugin, _ctx, inv| {
                    let key = inv.string("key").unwrap_or_default();
                    let removed = plugin.manager.vars().delete(key);
                    if removed {
                        reply_legacy(inv, &plugin.i18n.get("cmd.vardel.done", &[("key", key)]))?;
                        Ok(1)
                    } else {
                        reply_legacy(
                            inv,
                            &plugin.i18n.get("errors.var_not_found", &[("key", key)]),
                        )?;
                        Ok(0)
                    }
                }),
            ),
        )
        // /sc status
        .then(Cmd::literal("status").executes(|plugin, _ctx, inv| {
            let (active, disabled, errored) = plugin.manager.counts();
            let cmds = plugin.manager.registered_commands().len();
            let vars = plugin.manager.vars().count();
            let (a, d, e, c, v) = (
                active.to_string(),
                disabled.to_string(),
                errored.to_string(),
                cmds.to_string(),
                vars.to_string(),
            );
            let dir = plugin.manager.scripts_dir().display().to_string();
            reply_legacy(
                inv,
                &plugin.i18n.get(
                    "cmd.status.body",
                    &[
                        ("active", &a),
                        ("disabled", &d),
                        ("errored", &e),
                        ("cmds", &c),
                        ("vars", &v),
                        ("dir", &dir),
                    ],
                ),
            )?;
            Ok(1)
        }))
        // /sc version
        .then(Cmd::literal("version").executes(|plugin, _ctx, inv| {
            reply_legacy(
                inv,
                &plugin.i18n.get(
                    "cmd.version.body",
                    &[("version", env!("CARGO_PKG_VERSION"))],
                ),
            )?;
            Ok(1)
        }))
}

fn format_vars_list(i18n: &I18n, entries: &[crate::storage::VarEntry], prefix: &str) -> String {
    if entries.is_empty() {
        return i18n.get("cmd.vars.empty", &[("prefix", prefix)]);
    }
    let shown = entries.len().min(30);
    let count = entries.len().to_string();
    let mut lines = vec![i18n.get("cmd.vars.header", &[("prefix", prefix), ("count", &count)])];
    for e in entries.iter().take(shown) {
        lines.push(format!("  &b{} &7= &f{}", e.key, e.value));
    }
    if entries.len() > shown {
        let more = (entries.len() - shown).to_string();
        lines.push(i18n.get("cmd.vars.more", &[("count", &more)]));
    }
    lines.join("\n")
}
