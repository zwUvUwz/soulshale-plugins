//! All 17 `playerpoints.*` permissions and full `commands/points.yml`-driven command tree.

use abi_support::ffi::{uuid_from_bytes, uuid_to_bytes};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, OfflinePlayer, Sender, SuggestRequest};
use uuid::Uuid as StdUuid;

use crate::PointLedger;
use crate::config::CommandsConfig;
use crate::error::PointLedgerError;
use crate::migrate::{export_storage_yml, import_storage_yml, validate_converter};

/// All 17 canonical `playerpoints.*` permission nodes.
pub const PERM_ME: &str = "playerpoints.me";
pub const PERM_GIVE: &str = "playerpoints.give";
pub const PERM_GIVEALL: &str = "playerpoints.giveall";
pub const PERM_TAKE: &str = "playerpoints.take";
pub const PERM_SET: &str = "playerpoints.set";
pub const PERM_RESET: &str = "playerpoints.reset";
pub const PERM_LOOK: &str = "playerpoints.look";
pub const PERM_PAY: &str = "playerpoints.pay";
pub const PERM_LEAD: &str = "playerpoints.lead";
pub const PERM_BROADCAST: &str = "playerpoints.broadcast";
pub const PERM_RELOAD: &str = "playerpoints.reload";
pub const PERM_VERSION: &str = "playerpoints.version";
pub const PERM_EXPORT: &str = "playerpoints.export";
pub const PERM_IMPORT: &str = "playerpoints.import";
pub const PERM_CONVERT: &str = "playerpoints.convert";
pub const PERM_ACCOUNT: &str = "playerpoints.account";
pub const PERM_HELP: &str = "playerpoints.help";

/// Complete list of all 17 permissions for registration & test verification.
pub const ALL_PERMISSIONS: [(&str, PermissionDefault); 17] = [
    (PERM_ME, PermissionDefault::True),
    (PERM_GIVE, PermissionDefault::Op),
    (PERM_GIVEALL, PermissionDefault::Op),
    (PERM_TAKE, PermissionDefault::Op),
    (PERM_SET, PermissionDefault::Op),
    (PERM_RESET, PermissionDefault::Op),
    (PERM_LOOK, PermissionDefault::Op),
    (PERM_PAY, PermissionDefault::True),
    (PERM_LEAD, PermissionDefault::True),
    (PERM_BROADCAST, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
    (PERM_VERSION, PermissionDefault::True),
    (PERM_EXPORT, PermissionDefault::Op),
    (PERM_IMPORT, PermissionDefault::Op),
    (PERM_CONVERT, PermissionDefault::Op),
    (PERM_ACCOUNT, PermissionDefault::Op),
    (PERM_HELP, PermissionDefault::True),
];

/// Registers all 17 `playerpoints.*` permission nodes with the host.
pub fn register_permissions(load: &mut Load<PointLedger, soulshale_plugin::Concurrent>) -> Result<()> {
    for (node, default) in ALL_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Builds a command tree rooted at `label` using customized names/aliases from `commands/points.yml`.
pub fn build_tree(
    label: &str,
    cmds: &CommandsConfig,
) -> Command<PointLedger, soulshale_plugin::Concurrent> {
    type Cmd = Command<PointLedger, soulshale_plugin::Concurrent>;

    let mut root = Cmd::literal(label).executes(|plugin, _ctx, inv| {
        let redirect = plugin.runtime().config.base_command_redirect.to_ascii_lowercase();
        match redirect.as_str() {
            "help" => {
                if !sender_has_perm(inv, PERM_HELP) {
                    reply_locale(inv, &plugin.runtime().locale, "no-permission", &[])?;
                    return Ok(0);
                }
                cmd_help(plugin, inv)
            }
            "lead" => {
                if !sender_has_perm(inv, PERM_LEAD) {
                    reply_locale(inv, &plugin.runtime().locale, "no-permission", &[])?;
                    return Ok(0);
                }
                cmd_lead(plugin, inv, 1)
            }
            "version" => {
                if !sender_has_perm(inv, PERM_VERSION) {
                    reply_locale(inv, &plugin.runtime().locale, "no-permission", &[])?;
                    return Ok(0);
                }
                cmd_version(plugin, inv)
            }
            _ => {
                if !sender_has_perm(inv, PERM_ME) {
                    reply_locale(inv, &plugin.runtime().locale, "no-permission", &[])?;
                    return Ok(0);
                }
                cmd_me(plugin, inv)
            }
        }
    });

    // me
    for sub in sub_labels(cmds, "me", "me") {
        root = root.then(
            Cmd::literal(&sub)
                .requires(PERM_ME)
                .executes(cmd_me_handler),
        );
    }

    // give <player> <amount>
    for sub in sub_labels(cmds, "give", "give") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_GIVE).then(
                Cmd::argument("player", ArgType::Word)
                    .suggests(suggest_players)
                    .then(
                        Cmd::argument("amount", ArgType::Word)
                            .executes(|plugin, _ctx, inv| {
                                let target = inv.string("player").unwrap_or("");
                                let amount_str = inv.string("amount").unwrap_or("");
                                cmd_give(plugin, inv, target, amount_str)
                            }),
                    ),
            ),
        );
    }

    // giveall <amount> [*]
    for sub in sub_labels(cmds, "giveall", "giveall") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_GIVEALL).then(
                Cmd::argument("amount", ArgType::Word)
                    .executes(|plugin, _ctx, inv| {
                        let amount_str = inv.string("amount").unwrap_or("");
                        cmd_giveall(plugin, inv, amount_str, false)
                    })
                    .then(
                        Cmd::argument("scope", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let amount_str = inv.string("amount").unwrap_or("");
                            let scope = inv.string("scope").unwrap_or("");
                            cmd_giveall(plugin, inv, amount_str, scope == "*")
                        }),
                    ),
            ),
        );
    }

    // take <player> <amount>
    for sub in sub_labels(cmds, "take", "take") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_TAKE).then(
                Cmd::argument("player", ArgType::Word)
                    .suggests(suggest_players)
                    .then(
                        Cmd::argument("amount", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let target = inv.string("player").unwrap_or("");
                            let amount_str = inv.string("amount").unwrap_or("");
                            cmd_take(plugin, inv, target, amount_str)
                        }),
                    ),
            ),
        );
    }

    // set <player> <amount>
    for sub in sub_labels(cmds, "set", "set") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_SET).then(
                Cmd::argument("player", ArgType::Word)
                    .suggests(suggest_players)
                    .then(
                        Cmd::argument("amount", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let target = inv.string("player").unwrap_or("");
                            let amount_str = inv.string("amount").unwrap_or("");
                            cmd_set(plugin, inv, target, amount_str)
                        }),
                    ),
            ),
        );
    }

    // reset <player>
    for sub in sub_labels(cmds, "reset", "reset") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_RESET).then(
                Cmd::argument("player", ArgType::Word)
                    .suggests(suggest_players)
                    .executes(|plugin, _ctx, inv| {
                        let target = inv.string("player").unwrap_or("");
                        cmd_reset(plugin, inv, target)
                    }),
            ),
        );
    }

    // look <player>
    for sub in sub_labels(cmds, "look", "look") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_LOOK).then(
                Cmd::argument("player", ArgType::Word)
                    .suggests(suggest_players)
                    .executes(|plugin, _ctx, inv| {
                        let target = inv.string("player").unwrap_or("");
                        cmd_look(plugin, inv, target)
                    }),
            ),
        );
    }

    // pay <player> <amount>
    for sub in sub_labels(cmds, "pay", "pay") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_PAY).then(
                Cmd::argument("player", ArgType::Word)
                    .suggests(suggest_players)
                    .then(
                        Cmd::argument("amount", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let target = inv.string("player").unwrap_or("");
                            let amount_str = inv.string("amount").unwrap_or("");
                            cmd_pay(plugin, inv, target, amount_str)
                        }),
                    ),
            ),
        );
    }

    // lead [page]
    for sub in sub_labels(cmds, "lead", "lead") {
        root = root.then(
            Cmd::literal(&sub)
                .requires(PERM_LEAD)
                .executes(|plugin, _ctx, inv| cmd_lead(plugin, inv, 1))
                .then(
                    Cmd::argument("page", ArgType::Integer {
                        min: Some(1),
                        max: Some(100_000),
                    })
                    .executes(|plugin, _ctx, inv| {
                        let page = inv.int("page").unwrap_or(1).max(1) as usize;
                        cmd_lead(plugin, inv, page)
                    }),
                ),
        );
    }

    // broadcast <player>
    for sub in sub_labels(cmds, "broadcast", "broadcast") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_BROADCAST).then(
                Cmd::argument("player", ArgType::Word)
                    .suggests(suggest_players)
                    .executes(|plugin, _ctx, inv| {
                        let target = inv.string("player").unwrap_or("");
                        cmd_broadcast(plugin, inv, target)
                    }),
            ),
        );
    }

    // reload
    for sub in sub_labels(cmds, "reload", "reload") {
        root = root.then(
            Cmd::literal(&sub)
                .requires(PERM_RELOAD)
                .executes(|plugin, _ctx, inv| {
                    let rt = plugin.reload_runtime();
                    if let Some(msg) = rt.locale.message("command-reload-reloaded", &[]) {
                        inv.reply(&msg)?;
                    }
                    if let Some(warn) = &rt.load_warning {
                        inv.reply(&Text::legacy(&format!("&e[PointLedger] Warning: {warn}")))?;
                    }
                    Ok(1)
                }),
        );
    }

    // version
    for sub in sub_labels(cmds, "version", "version") {
        root = root.then(
            Cmd::literal(&sub)
                .requires(PERM_VERSION)
                .executes(|plugin, _ctx, inv| cmd_version(plugin, inv)),
        );
    }

    // export [confirm]
    for sub in sub_labels(cmds, "export", "export") {
        root = root.then(
            Cmd::literal(&sub)
                .requires(PERM_EXPORT)
                .executes(|plugin, _ctx, inv| cmd_export(plugin, inv, false))
                .then(
                    Cmd::argument("confirm", ArgType::Word).executes(|plugin, _ctx, inv| {
                        let c = inv.string("confirm").unwrap_or("");
                        cmd_export(plugin, inv, c.eq_ignore_ascii_case("confirm"))
                    }),
                ),
        );
    }

    // import [confirm|dry-run]
    for sub in sub_labels(cmds, "import", "import") {
        root = root.then(
            Cmd::literal(&sub)
                .requires(PERM_IMPORT)
                .executes(|plugin, _ctx, inv| cmd_import(plugin, inv, None))
                .then(
                    Cmd::argument("mode", ArgType::Word).executes(|plugin, _ctx, inv| {
                        let mode = inv.string("mode");
                        cmd_import(plugin, inv, mode)
                    }),
                ),
        );
    }

    // importlegacy <table> [dry-run]
    for sub in sub_labels(cmds, "importlegacy", "importlegacy") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_IMPORT).then(
                Cmd::argument("table", ArgType::Word)
                    .executes(|plugin, _ctx, inv| {
                        let table = inv.string("table").unwrap_or("");
                        cmd_importlegacy(plugin, inv, table, false)
                    })
                    .then(
                        Cmd::argument("mode", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let table = inv.string("table").unwrap_or("");
                            let dry = inv
                                .string("mode")
                                .is_some_and(|m| m.eq_ignore_ascii_case("dry-run") || m == "--dry-run");
                            cmd_importlegacy(plugin, inv, table, dry)
                        }),
                    ),
            ),
        );
    }

    // convert <plugin> [currency] [confirm]
    for sub in sub_labels(cmds, "convert", "convert") {
        root = root.then(
            Cmd::literal(&sub).requires(PERM_CONVERT).then(
                Cmd::argument("plugin", ArgType::Word)
                    .executes(|plugin, _ctx, inv| {
                        let src = inv.string("plugin").unwrap_or("");
                        cmd_convert(plugin, inv, src, None)
                    })
                    .then(
                        Cmd::argument("arg1", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let src = inv.string("plugin").unwrap_or("");
                            let arg1 = inv.string("arg1");
                            cmd_convert(plugin, inv, src, arg1)
                        }),
                    ),
            ),
        );
    }

    // account create|delete <name> [confirm]
    let create_name = cmds.nested_subcommand_name("account", "create", "create");
    let delete_name = cmds.nested_subcommand_name("account", "delete", "delete");
    for sub in sub_labels(cmds, "account", "account") {
        root = root.then(
            Cmd::literal(&sub)
                .requires(PERM_ACCOUNT)
                .then(
                    Cmd::literal(&create_name).then(
                        Cmd::argument("name", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let name = inv.string("name").unwrap_or("");
                            cmd_account_create(plugin, inv, name)
                        }),
                    ),
                )
                .then(
                    Cmd::literal(&delete_name).then(
                        Cmd::argument("name", ArgType::Word)
                            .executes(|plugin, _ctx, inv| {
                                let name = inv.string("name").unwrap_or("");
                                cmd_account_delete(plugin, inv, name, false)
                            })
                            .then(
                                Cmd::argument("confirm", ArgType::Word).executes(
                                    |plugin, _ctx, inv| {
                                        let name = inv.string("name").unwrap_or("");
                                        let confirm = inv
                                            .string("confirm")
                                            .is_some_and(|c| c.eq_ignore_ascii_case("confirm"));
                                        cmd_account_delete(plugin, inv, name, confirm)
                                    },
                                ),
                            ),
                    ),
                ),
        );
    }

    // help
    for sub in sub_labels(cmds, "help", "help") {
        root = root.then(
            Cmd::literal(&sub)
                .requires(PERM_HELP)
                .executes(|plugin, _ctx, inv| cmd_help(plugin, inv)),
        );
    }

    root
}

fn sub_labels(cmds: &CommandsConfig, key: &str, default_name: &str) -> Vec<String> {
    let mut out = vec![cmds.subcommand_name(key, default_name)];
    for alias in cmds.subcommand_aliases(key) {
        if !out.contains(&alias) {
            out.push(alias);
        }
    }
    out
}

fn suggest_players(
    plugin: &PointLedger,
    _ctx: &Ctx<'_>,
    _req: &SuggestRequest<'_>,
) -> Result<Vec<String>> {
    let mut names = Vec::new();
    if let Ok(online) = Player::online() {
        for p in online {
            if let Ok(name) = p.name() {
                names.push(name);
            }
        }
    }
    if plugin.runtime().config.tab_complete_show_all_players
        && let Ok(cached) = plugin.storage().cached_usernames()
    {
        for name in cached {
            if !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                names.push(name);
            }
        }
    }
    Ok(names)
}

fn cmd_me_handler(plugin: &PointLedger, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    cmd_me(plugin, inv)
}

fn cmd_me(plugin: &PointLedger, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let Sender::Player(abi_uuid) = inv.sender() else {
        if let Some(msg) = rt.locale.message("only-player", &[]) {
            inv.reply(&msg)?;
        }
        return Ok(0);
    };
    let uuid = std_uuid(abi_uuid);
    let balance = plugin.storage().get_points(uuid).unwrap_or(0);
    let formatted = rt.locale.format_points(balance);
    let currency = rt.locale.currency_name(balance);
    if let Some(msg) = rt
        .locale
        .message("command-me-success", &[("amount", &formatted), ("currency", &currency)])
    {
        inv.reply(&msg)?;
    }
    Ok(1)
}

fn cmd_give(plugin: &PointLedger, inv: &Invocation<'_>, target: &str, amount_str: &str) -> Result<i32> {
    let rt = plugin.runtime();
    let Some(amount) = parse_positive_amount(amount_str) else {
        reply_locale(inv, &rt.locale, "invalid-amount", &[])?;
        return Ok(0);
    };
    let Some((uuid, name)) = resolve_target(plugin, target) else {
        reply_locale(inv, &rt.locale, "unknown-player", &[("player", target)])?;
        return Ok(0);
    };
    let source = sender_uuid(inv);
    match plugin
        .storage()
        .give(uuid, Some(&name), amount, source, &format!("give {name} {amount}"))
    {
        Ok(_) => {
            let formatted = rt.locale.format_points(amount);
            let currency = rt.locale.currency_name(amount);
            reply_locale(
                inv,
                &rt.locale,
                "command-give-success",
                &[("player", &name), ("amount", &formatted), ("currency", &currency)],
            )?;
            notify_player(
                uuid,
                &rt.locale,
                "command-give-received",
                &[("amount", &formatted), ("currency", &currency)],
            );
            Ok(1)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_giveall(
    plugin: &PointLedger,
    inv: &Invocation<'_>,
    amount_str: &str,
    include_offline: bool,
) -> Result<i32> {
    let rt = plugin.runtime();
    let Some(amount) = parse_positive_amount(amount_str) else {
        reply_locale(inv, &rt.locale, "invalid-amount", &[])?;
        return Ok(0);
    };
    let mut targets: Vec<(StdUuid, Option<String>)> = Vec::new();
    if include_offline {
        if let Ok(all) = plugin.storage().all_accounts() {
            for (uuid, name, _) in all {
                // Exclude synthetic non-player/bank accounts from `giveall *`.
                if crate::storage::is_non_player_account(uuid) {
                    continue;
                }
                targets.push((uuid, name));
            }
        }
    } else if let Ok(online) = Player::online() {
        for p in online {
            targets.push((std_uuid(p.uuid()), p.name().ok()));
        }
    }

    let source = sender_uuid(inv);
    let desc = if include_offline {
        format!("giveall * {amount}")
    } else {
        format!("giveall online {amount}")
    };
    match plugin.storage().give_all(&targets, amount, source, &desc) {
        Ok(updated) => {
            let formatted = rt.locale.format_points(amount);
            let currency = rt.locale.currency_name(amount);
            reply_locale(
                inv,
                &rt.locale,
                "command-giveall-success",
                &[("amount", &formatted), ("currency", &currency)],
            )?;
            for (uuid, _) in updated {
                notify_player(
                    uuid,
                    &rt.locale,
                    "command-give-received",
                    &[("amount", &formatted), ("currency", &currency)],
                );
            }
            Ok(1)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_take(plugin: &PointLedger, inv: &Invocation<'_>, target: &str, amount_str: &str) -> Result<i32> {
    let rt = plugin.runtime();
    let Some(amount) = parse_positive_amount(amount_str) else {
        reply_locale(inv, &rt.locale, "invalid-amount", &[])?;
        return Ok(0);
    };
    let Some((uuid, name)) = resolve_target(plugin, target) else {
        reply_locale(inv, &rt.locale, "unknown-player", &[("player", target)])?;
        return Ok(0);
    };
    let source = sender_uuid(inv);
    match plugin
        .storage()
        .take(uuid, Some(&name), amount, source, &format!("take {name} {amount}"))
    {
        Ok(_) => {
            let formatted = rt.locale.format_points(amount);
            let currency = rt.locale.currency_name(amount);
            reply_locale(
                inv,
                &rt.locale,
                "command-take-success",
                &[("player", &name), ("amount", &formatted), ("currency", &currency)],
            )?;
            notify_player(
                uuid,
                &rt.locale,
                "command-take-taken",
                &[("amount", &formatted), ("currency", &currency)],
            );
            Ok(1)
        }
        Err(PointLedgerError::InsufficientFunds { .. }) => {
            let currency = rt.locale.currency_name(amount);
            reply_locale(
                inv,
                &rt.locale,
                "command-take-not-enough",
                &[("player", &name), ("currency", &currency)],
            )?;
            Ok(0)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_set(plugin: &PointLedger, inv: &Invocation<'_>, target: &str, amount_str: &str) -> Result<i32> {
    let rt = plugin.runtime();
    let Some(amount) = parse_non_negative_amount(amount_str) else {
        reply_locale(inv, &rt.locale, "invalid-amount", &[])?;
        return Ok(0);
    };
    let Some((uuid, name)) = resolve_target(plugin, target) else {
        reply_locale(inv, &rt.locale, "unknown-player", &[("player", target)])?;
        return Ok(0);
    };
    let source = sender_uuid(inv);
    match plugin
        .storage()
        .set(uuid, Some(&name), amount, source, &format!("set {name} {amount}"))
    {
        Ok(_) => {
            let formatted = rt.locale.format_points(amount);
            let currency = rt.locale.currency_name(amount);
            reply_locale(
                inv,
                &rt.locale,
                "command-set-success",
                &[("player", &name), ("amount", &formatted), ("currency", &currency)],
            )?;
            Ok(1)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_reset(plugin: &PointLedger, inv: &Invocation<'_>, target: &str) -> Result<i32> {
    let rt = plugin.runtime();
    let Some((uuid, name)) = resolve_target(plugin, target) else {
        reply_locale(inv, &rt.locale, "unknown-player", &[("player", target)])?;
        return Ok(0);
    };
    let source = sender_uuid(inv);
    match plugin
        .storage()
        .reset(uuid, Some(&name), source, &format!("reset {name}"))
    {
        Ok(_) => {
            let currency = rt.locale.currency_name(0);
            reply_locale(
                inv,
                &rt.locale,
                "command-reset-success",
                &[("player", &name), ("currency", &currency)],
            )?;
            Ok(1)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_look(plugin: &PointLedger, inv: &Invocation<'_>, target: &str) -> Result<i32> {
    let rt = plugin.runtime();
    let Some((uuid, name)) = resolve_target(plugin, target) else {
        reply_locale(inv, &rt.locale, "unknown-player", &[("player", target)])?;
        return Ok(0);
    };
    let balance = plugin.storage().get_points(uuid).unwrap_or(0);
    let formatted = rt.locale.format_points(balance);
    let currency = rt.locale.currency_name(balance);
    reply_locale(
        inv,
        &rt.locale,
        "command-look-success",
        &[("player", &name), ("amount", &formatted), ("currency", &currency)],
    )?;
    Ok(1)
}

fn cmd_pay(plugin: &PointLedger, inv: &Invocation<'_>, target: &str, amount_str: &str) -> Result<i32> {
    let rt = plugin.runtime();
    let Sender::Player(abi_from) = inv.sender() else {
        reply_locale(inv, &rt.locale, "only-player", &[])?;
        return Ok(0);
    };
    let from = std_uuid(abi_from);
    let from_name = Player::new(abi_from).name().ok();
    let Some(amount) = parse_positive_amount(amount_str) else {
        reply_locale(inv, &rt.locale, "invalid-amount", &[])?;
        return Ok(0);
    };
    let Some((to, to_name)) = resolve_target(plugin, target) else {
        reply_locale(inv, &rt.locale, "unknown-player", &[("player", target)])?;
        return Ok(0);
    };
    match plugin
        .storage()
        .pay(from, from_name.as_deref(), to, Some(&to_name), amount)
    {
        Ok(_) => {
            let formatted = rt.locale.format_points(amount);
            let currency = rt.locale.currency_name(amount);
            reply_locale(
                inv,
                &rt.locale,
                "command-pay-sent",
                &[("player", &to_name), ("amount", &formatted), ("currency", &currency)],
            )?;
            let sender_display = from_name.as_deref().unwrap_or("Unknown");
            notify_player(
                to,
                &rt.locale,
                "command-pay-received",
                &[
                    ("player", sender_display),
                    ("amount", &formatted),
                    ("currency", &currency),
                ],
            );
            Ok(1)
        }
        Err(PointLedgerError::SelfPay) => {
            reply_locale(inv, &rt.locale, "command-pay-self", &[])?;
            Ok(0)
        }
        Err(PointLedgerError::InsufficientFunds { .. }) => {
            let currency = rt.locale.currency_name(amount);
            reply_locale(inv, &rt.locale, "command-pay-lacking-funds", &[("currency", &currency)])?;
            Ok(0)
        }
        Err(PointLedgerError::BelowMinimumPay { minimum }) => {
            let min_fmt = rt.locale.format_points(minimum);
            let currency = rt.locale.currency_name(minimum);
            reply_locale(
                inv,
                &rt.locale,
                "command-pay-minimum-amount",
                &[("amount", &min_fmt), ("currency", &currency)],
            )?;
            Ok(0)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_lead(plugin: &PointLedger, inv: &Invocation<'_>, page: usize) -> Result<i32> {
    let rt = plugin.runtime();
    let per_page = rt.config.leaderboard_per_page;
    let Ok((entries, total_pages)) = plugin.storage().leaderboard_page(page, per_page) else {
        reply_locale(inv, &rt.locale, "command-lead-usage", &[])?;
        return Ok(0);
    };
    if page == 0 || page > total_pages {
        reply_locale(inv, &rt.locale, "command-lead-usage", &[])?;
        return Ok(0);
    }
    let page_s = page.to_string();
    let pages_s = total_pages.to_string();
    reply_locale(
        inv,
        &rt.locale,
        "command-lead-title",
        &[("page", &page_s), ("pages", &pages_s)],
    )?;
    for (position, entry) in entries {
        let pos_s = position.to_string();
        let amount_s = rt.locale.format_points(entry.points);
        let currency = rt.locale.currency_name(entry.points);
        inv.reply(&rt.locale.line(
            "command-lead-entry",
            &[
                ("position", &pos_s),
                ("player", &entry.username),
                ("amount", &amount_s),
                ("currency", &currency),
            ],
        ))?;
    }
    Ok(1)
}

fn cmd_broadcast(plugin: &PointLedger, inv: &Invocation<'_>, target: &str) -> Result<i32> {
    let rt = plugin.runtime();
    let Some((uuid, name)) = resolve_target(plugin, target) else {
        reply_locale(inv, &rt.locale, "unknown-player", &[("player", target)])?;
        return Ok(0);
    };
    let balance = plugin.storage().get_points(uuid).unwrap_or(0);
    let formatted = rt.locale.format_points(balance);
    let currency = rt.locale.currency_name(balance);
    if let Some(msg) = rt.locale.message(
        "command-broadcast-message",
        &[("player", &name), ("amount", &formatted), ("currency", &currency)],
    ) {
        let _ = soulshale_plugin::server::broadcast(msg);
    }
    Ok(1)
}

fn cmd_version(plugin: &PointLedger, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let accounts = plugin.storage().account_count().unwrap_or(0);
    let prefix = rt.locale.prefix();
    let msg = format!(
        "{prefix}&ePointLedger &bv{} &7(service &fpointledger.v1&7, locale=&b{}&7, accounts=&b{}&7)",
        env!("CARGO_PKG_VERSION"),
        rt.locale.locale_name(),
        accounts
    );
    inv.reply(&crate::locale::render_legacy_and_gradient(&msg))?;
    Ok(1)
}

fn cmd_export(plugin: &PointLedger, inv: &Invocation<'_>, confirmed: bool) -> Result<i32> {
    let rt = plugin.runtime();
    let out_path = rt.playerpoints_dir.join("storage.yml");
    if out_path.is_file() && !confirmed {
        reply_locale(inv, &rt.locale, "command-export-warning", &[])?;
        return Ok(0);
    }
    match export_storage_yml(plugin.storage(), &out_path) {
        Ok(report) => {
            reply_locale(inv, &rt.locale, "command-export-success", &[])?;
            inv.reply(&Text::legacy(&format!(
                "&7accounts=&b{} &7usernames=&b{} &7checksum=&b{}",
                report.account_count, report.username_count, report.total_points
            )))?;
            Ok(1)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_import(plugin: &PointLedger, inv: &Invocation<'_>, mode: Option<&str>) -> Result<i32> {
    let rt = plugin.runtime();
    let path = rt.playerpoints_dir.join("storage.yml");
    if !path.is_file() {
        reply_locale(inv, &rt.locale, "command-import-no-backup", &[])?;
        return Ok(0);
    }
    let dry_run = mode.is_some_and(|m| m.eq_ignore_ascii_case("dry-run") || m == "--dry-run");
    let confirmed = mode.is_some_and(|m| m.eq_ignore_ascii_case("confirm"));
    if !dry_run && !confirmed {
        reply_locale(inv, &rt.locale, "command-import-warning", &[("type", "SQLite")])?;
        return Ok(0);
    }
    match import_storage_yml(plugin.storage(), &path, dry_run) {
        Ok(report) => {
            if dry_run {
                inv.reply(&Text::legacy(&format!(
                    "&a[Dry-Run] Validated storage.yml: accounts=&b{} &ausernames=&b{} &achecksum=&b{}",
                    report.account_count, report.username_count, report.total_points
                )))?;
            } else {
                reply_locale(inv, &rt.locale, "command-import-success", &[])?;
                inv.reply(&Text::legacy(&format!(
                    "&7accounts=&b{} &7usernames=&b{} &7checksum=&b{}",
                    report.account_count, report.username_count, report.total_points
                )))?;
            }
            Ok(1)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_importlegacy(
    plugin: &PointLedger,
    inv: &Invocation<'_>,
    table: &str,
    dry_run: bool,
) -> Result<i32> {
    let rt = plugin.runtime();
    match plugin.storage().import_legacy_table(table, dry_run) {
        Ok((count, total)) => {
            if dry_run {
                inv.reply(&Text::legacy(&format!(
                    "&a[Dry-Run] Legacy table &b{table}&a valid: rows=&b{count} &achecksum=&b{total}"
                )))?;
            } else {
                reply_locale(inv, &rt.locale, "command-importlegacy-success", &[("table", table)])?;
            }
            Ok(1)
        }
        Err(_) => {
            reply_locale(inv, &rt.locale, "command-importlegacy-failure", &[("table", table)])?;
            Ok(0)
        }
    }
}

fn cmd_convert(
    plugin: &PointLedger,
    inv: &Invocation<'_>,
    source_plugin: &str,
    _arg1: Option<&str>,
) -> Result<i32> {
    let rt = plugin.runtime();
    match validate_converter(source_plugin) {
        Ok(canonical) => {
            inv.reply(&Text::legacy(&format!(
                "&eUse &b/points export&e / &b/points import&e to migrate {canonical} storage.yml data."
            )))?;
            Ok(1)
        }
        Err(_) => {
            reply_locale(
                inv,
                &rt.locale,
                "command-convert-invalid",
                &[("plugin", source_plugin)],
            )?;
            Ok(0)
        }
    }
}

fn cmd_account_create(plugin: &PointLedger, inv: &Invocation<'_>, name: &str) -> Result<i32> {
    let rt = plugin.runtime();
    match plugin.storage().create_account(name) {
        Ok(_) => {
            reply_locale(
                inv,
                &rt.locale,
                "command-account-create-success",
                &[("account", name)],
            )?;
            Ok(1)
        }
        Err(PointLedgerError::AccountExists(_)) => {
            reply_locale(
                inv,
                &rt.locale,
                "command-account-create-exists",
                &[("account", name)],
            )?;
            Ok(0)
        }
        Err(PointLedgerError::InvalidAccountName(_)) => {
            reply_locale(inv, &rt.locale, "command-account-create-name-invalid", &[])?;
            Ok(0)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_account_delete(
    plugin: &PointLedger,
    inv: &Invocation<'_>,
    name: &str,
    confirmed: bool,
) -> Result<i32> {
    let rt = plugin.runtime();
    if !confirmed {
        reply_locale(
            inv,
            &rt.locale,
            "command-account-delete-warning",
            &[("account", name)],
        )?;
        return Ok(0);
    }
    match plugin.storage().delete_account(name) {
        Ok(deleted) => {
            reply_locale(
                inv,
                &rt.locale,
                "command-account-delete-success",
                &[("account", &deleted)],
            )?;
            Ok(1)
        }
        Err(PointLedgerError::AccountNotFound(_)) => {
            reply_locale(
                inv,
                &rt.locale,
                "command-account-delete-does-not-exist",
                &[("account", name)],
            )?;
            Ok(0)
        }
        Err(err) => {
            reply_err(inv, &rt.locale, err)?;
            Ok(0)
        }
    }
}

fn cmd_help(plugin: &PointLedger, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let root = rt.commands.name.as_str();
    reply_locale(inv, &rt.locale, "command-help-title", &[])?;
    let rows = [
        ("me", "", "command-me-description"),
        ("look", "<player>", "command-look-description"),
        ("pay", "<player> <amount>", "command-pay-description"),
        ("lead", "[page]", "command-lead-description"),
        ("give", "<player> <amount>", "command-give-description"),
        ("giveall", "<amount> [*]", "command-giveall-description"),
        ("take", "<player> <amount>", "command-take-description"),
        ("set", "<player> <amount>", "command-set-description"),
        ("reset", "<player>", "command-reset-description"),
        ("broadcast", "<player>", "command-broadcast-description"),
        ("account", "create|delete <name>", "command-account-description"),
        ("export", "[confirm]", "command-export-description"),
        ("import", "[confirm|dry-run]", "command-import-description"),
        ("importlegacy", "<table>", "command-importlegacy-description"),
        ("convert", "<plugin>", "command-convert-description"),
        ("reload", "", "command-reload-description"),
        ("version", "", "command-version-description"),
        ("help", "", "command-help-description"),
    ];
    for (sub, args, desc_key) in rows {
        let desc = rt.locale.get_raw(desc_key);
        let line = if args.is_empty() {
            rt.locale.line(
                "command-help-list-description-no-args",
                &[("cmd", root), ("subcmd", sub), ("desc", &desc)],
            )
        } else {
            rt.locale.line(
                "command-help-list-description",
                &[
                    ("cmd", root),
                    ("subcmd", sub),
                    ("args", args),
                    ("desc", &desc),
                ],
            )
        };
        inv.reply(&line)?;
    }
    Ok(1)
}

fn parse_positive_amount(raw: &str) -> Option<i64> {
    let val: i64 = raw.trim().parse().ok()?;
    (val > 0).then_some(val)
}

fn parse_non_negative_amount(raw: &str) -> Option<i64> {
    let val: i64 = raw.trim().parse().ok()?;
    (val >= 0).then_some(val)
}

fn std_uuid(raw: soulshale_plugin::abi::Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(raw))
}

fn sender_has_perm(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Player(u) => soulshale_plugin::raw::commands::has_permission(u, perm).unwrap_or(false),
        Sender::Console => true,
        _ => false,
    }
}

fn sender_uuid(inv: &Invocation<'_>) -> Option<StdUuid> {
    match inv.sender() {
        Sender::Player(u) => Some(std_uuid(u)),
        _ => None,
    }
}

fn resolve_target(plugin: &PointLedger, target: &str) -> Option<(StdUuid, String)> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(uuid) = StdUuid::parse_str(trimmed) {
        let name = plugin
            .storage()
            .lookup_name_by_uuid(uuid)
            .ok()
            .flatten()
            .unwrap_or_else(|| trimmed.to_owned());
        return Some((uuid, name));
    }
    if let Ok(player) = Player::find(trimmed) {
        let uuid = std_uuid(player.uuid());
        let name = player.name().unwrap_or_else(|_| trimmed.to_owned());
        let _ = plugin.storage().update_username_cache(uuid, &name);
        return Some((uuid, name));
    }
    if let Ok(Some((uuid, name))) = plugin.storage().lookup_uuid_by_name(trimmed) {
        return Some((uuid, name));
    }
    if let Ok((offline, name)) = OfflinePlayer::find(trimmed) {
        let uuid = std_uuid(offline.uuid);
        let _ = plugin.storage().update_username_cache(uuid, &name);
        return Some((uuid, name));
    }
    None
}

fn reply_locale(
    inv: &Invocation<'_>,
    locale: &crate::locale::LocaleRegistry,
    key: &str,
    vars: &[(&str, &str)],
) -> Result<()> {
    if let Some(msg) = locale.message(key, vars) {
        inv.reply(&msg)?;
    }
    Ok(())
}

fn notify_player(
    uuid: StdUuid,
    locale: &crate::locale::LocaleRegistry,
    key: &str,
    vars: &[(&str, &str)],
) {
    if let Some(msg) = locale.message(key, vars) {
        let abi_uuid = uuid_from_bytes(*uuid.as_bytes());
        let _ = Player::new(abi_uuid).send(msg);
    }
}

fn reply_err(
    inv: &Invocation<'_>,
    locale: &crate::locale::LocaleRegistry,
    err: PointLedgerError,
) -> Result<()> {
    let prefix = locale.prefix();
    inv.reply(&crate::locale::render_legacy_and_gradient(&format!("{prefix}&c{err}")))?;
    Ok(())
}
