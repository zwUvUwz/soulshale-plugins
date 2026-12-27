//! Command registrations matching Vault 2.0 1:1:
//! - `/balance [player]` (`vault.balance`)
//! - `/pay [player] [amount]` + alias `/pagar` (`vault.pay`, `vault.pay.bypass_min`/`bypass_max`)
//! - `/vaultop [page]` (`vault.top`)
//! - `/vault [reload|update|loan|import [--dry-run]]` (`vault.admin`)
//! - `/eco give|take|set|reset <player> [amount]` (`vault.eco.*`)
//! - `/loan [request|accept|repay|status|list]` + alias `/prestamo` (`vault.loan`)

use std::path::PathBuf;

use sha2::{Digest, Sha256};
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, OfflinePlayer, Sender};

use crate::VaultCore;
use crate::gui::{execute_direct_pay, send_loan_status};
use crate::ledger::{LedgerError, parse_amount_micros};
use crate::migrate::import_vault_dir;

/// Resolves a player target by online player, known offline player, ledger cache,
/// or deterministic offline UUID fallback if enabled in config.
fn resolve_player(plugin: &VaultCore, name: &str) -> Option<(Uuid, String)> {
    if let Ok(p) = Player::find(name) {
        let real_name = p.name().unwrap_or_else(|_| name.to_owned());
        return Some((p.uuid(), real_name));
    }
    if let Ok((op, real_name)) = OfflinePlayer::find(name) {
        return Some((op.uuid, real_name));
    }
    if let Some(u) = plugin.ledger.find_uuid_by_name(name) {
        let real_name = plugin.ledger.name_of(u).unwrap_or_else(|| name.to_owned());
        return Some((u, real_name));
    }
    if plugin.config.read().offline_uuid_fallback {
        let mut hasher = Sha256::new();
        hasher.update(format!("OfflinePlayer:{name}").as_bytes());
        let hash = hasher.finalize();
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&hash[..16]);
        // Set UUID version 3 + RFC 4122 variant bits.
        bytes[6] = (bytes[6] & 0x0f) | 0x30;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let uuid = Uuid::from_u128(u128::from_be_bytes(bytes));
        return Some((uuid, name.to_owned()));
    }
    None
}

fn sender_has(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Console => true,
        Sender::Player(uuid) => Player::new(uuid).has_permission(perm).unwrap_or(false),
        _ => false,
    }
}

fn suggest_online_names(plugin: &VaultCore) -> Vec<String> {
    let mut names: Vec<String> = Player::online()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.name().ok().or_else(|| plugin.ledger.name_of(p.uuid())))
        .collect();
    names.sort_by_key(|a| a.to_ascii_lowercase());
    names.dedup();
    names
}

/// Registers all Vault 2.0 commands and permissions.
pub fn register_all(load: &mut Load<VaultCore, Concurrent>) -> Result<()> {
    // Permissions
    load.permission("vault.balance", PermissionDefault::True)?;
    load.permission("vault.pay", PermissionDefault::True)?;
    load.permission("vault.pay.bypass_min", PermissionDefault::Op)?;
    load.permission("vault.pay.bypass_max", PermissionDefault::Op)?;
    load.permission("vault.top", PermissionDefault::True)?;
    load.permission("vault.loan", PermissionDefault::True)?;
    load.permission("vault.admin", PermissionDefault::Op)?;
    load.permission("vault.eco", PermissionDefault::Op)?;
    load.permission("vault.eco.give", PermissionDefault::Op)?;
    load.permission("vault.eco.take", PermissionDefault::Op)?;
    load.permission("vault.eco.set", PermissionDefault::Op)?;
    load.permission("vault.eco.reset", PermissionDefault::Op)?;

    // /balance [player]
    load.command(
        Command::<VaultCore, Concurrent>::literal("balance")
            .requires("vault.balance")
            .executes(|plugin, _ctx, inv| {
                let Sender::Player(uuid) = inv.sender() else {
                    let msg = plugin.messages.read().text("balance.only_players", &[]);
                    let _ = inv.reply(&msg);
                    return Ok(0);
                };
                let bal = plugin.ledger.balance_micros(uuid, "").unwrap_or(0);
                let formatted = plugin.ledger.format_amount(bal);
                let msg = plugin
                    .messages
                    .read()
                    .text("balance.your_balance", &[("amount", &formatted)]);
                let _ = inv.reply(&msg);
                Ok(1)
            })
            .then(
                Command::<VaultCore, Concurrent>::argument("player", ArgType::Word)
                    .suggests(|plugin, _, _| Ok(suggest_online_names(plugin)))
                    .executes(|plugin, _ctx, inv| {
                        let Some(target_name) = inv.string("player") else {
                            return Ok(0);
                        };
                        let Some((target_uuid, real_name)) = resolve_player(plugin, target_name)
                        else {
                            let msg = plugin
                                .messages
                                .read()
                                .text("pay.error.player_not_found", &[("player", target_name)]);
                            let _ = inv.reply(&msg);
                            return Ok(0);
                        };
                        let bal = plugin.ledger.balance_micros(target_uuid, "").unwrap_or(0);
                        let formatted = plugin.ledger.format_amount(bal);
                        let msg = plugin.messages.read().text(
                            "pay.view.balance",
                            &[("player", &real_name), ("amount", &formatted)],
                        );
                        let _ = inv.reply(&msg);
                        Ok(1)
                    }),
            ),
    )?;

    // /pay [player] [amount] and alias /pagar
    for alias in ["pay", "pagar"] {
        load.command(build_pay_command(alias))?;
    }

    // /vaultop [page]
    load.command(
        Command::<VaultCore, Concurrent>::literal("vaultop")
            .requires("vault.top")
            .executes(|plugin, _ctx, inv| {
                send_top_page(plugin, inv, 1);
                Ok(1)
            })
            .then(
                Command::<VaultCore, Concurrent>::argument(
                    "page",
                    ArgType::Integer {
                        min: Some(1),
                        max: Some(10_000),
                    },
                )
                .executes(|plugin, _ctx, inv| {
                    let page = inv.int("page").unwrap_or(1).max(1) as usize;
                    send_top_page(plugin, inv, page);
                    Ok(1)
                }),
            ),
    )?;

    // /vc | /vaultcore [reload|update|loan|import [--dry-run]]
    for root in ["vc", "vaultcore"] {
        load.command(build_vault_command(root))?;
    }

    // /eco give|take|set|reset <player> [amount]
    load.command(
        Command::<VaultCore, Concurrent>::literal("eco")
            .requires("vault.eco")
            .executes(|plugin, _, inv| {
                let msg = plugin.messages.read().text("economy.eco.usage", &[]);
                let _ = inv.reply(&msg);
                Ok(0)
            })
            .then(build_eco_amount_sub("give", "vault.eco.give"))
            .then(build_eco_amount_sub("take", "vault.eco.take"))
            .then(build_eco_amount_sub("set", "vault.eco.set"))
            .then(
                Command::<VaultCore, Concurrent>::literal("reset")
                    .requires("vault.eco.reset")
                    .then(
                        Command::<VaultCore, Concurrent>::argument("player", ArgType::Word)
                            .suggests(|plugin, _, _| Ok(suggest_online_names(plugin)))
                            .executes(|plugin, _, inv| {
                                if !sender_has(inv, "vault.eco.reset")
                                    && !sender_has(inv, "vault.eco")
                                {
                                    let msg = plugin
                                        .messages
                                        .read()
                                        .text("economy.eco.no_permission", &[]);
                                    let _ = inv.reply(&msg);
                                    return Ok(0);
                                }
                                let Some(target_name) = inv.string("player") else {
                                    return Ok(0);
                                };
                                let Some((target_uuid, real_name)) =
                                    resolve_player(plugin, target_name)
                                else {
                                    let msg = plugin.messages.read().text(
                                        "economy.eco.player_not_found",
                                        &[("player", target_name)],
                                    );
                                    let _ = inv.reply(&msg);
                                    return Ok(0);
                                };
                                match plugin.ledger.set_balance_micros(
                                    target_uuid,
                                    &real_name,
                                    "",
                                    0,
                                    "eco:reset",
                                ) {
                                    Ok(_) => {
                                        let msg = plugin.messages.read().text(
                                            "economy.eco.reset_ok",
                                            &[("player", &real_name)],
                                        );
                                        let _ = inv.reply(&msg);
                                        Ok(1)
                                    }
                                    Err(e) => {
                                        let _ = inv.reply(&Text::legacy(&format!("&c{e}")));
                                        Ok(0)
                                    }
                                }
                            }),
                    ),
            ),
    )?;

    // /loan + alias /prestamo
    for alias in ["loan", "prestamo"] {
        load.command(build_loan_command(alias))?;
    }

    Ok(())
}

fn build_vault_command(name: &str) -> Command<VaultCore, Concurrent> {
    Command::<VaultCore, Concurrent>::literal(name)
        .requires("vault.admin")
        .executes(|plugin, _ctx, inv| {
            if let Sender::Player(uuid) = inv.sender() {
                let msgs = plugin.messages.read().clone();
                let gui = std::sync::Arc::clone(&plugin.gui);
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let _ = crate::gui::open_vault_main_with(&msgs, &gui, pctx, uuid);
                    Ok(())
                });
            } else {
                let _ = inv.reply(&Text::legacy(
                    "&bVaultCore &7— /vc reload | update | loan | import [--dry-run]",
                ));
            }
            Ok(1)
        })
        .then(
            Command::<VaultCore, Concurrent>::literal("reload").executes(|plugin, _, inv| {
                let lang = plugin.reload_config();
                let msg = plugin
                    .messages
                    .read()
                    .text("plugin.reloaded", &[("lang", &lang)]);
                let _ = inv.reply(&msg);
                Ok(1)
            }),
        )
        .then(
            Command::<VaultCore, Concurrent>::literal("update").executes(|_plugin, _, inv| {
                let _ = inv.reply(&Text::legacy(&format!(
                    "&bVaultCore &7{} (native Rust) — up to date.",
                    env!("CARGO_PKG_VERSION")
                )));
                Ok(1)
            }),
        )
        .then(
            Command::<VaultCore, Concurrent>::literal("loan").executes(|plugin, _ctx, inv| {
                if let Sender::Player(uuid) = inv.sender() {
                    let msgs = plugin.messages.read().clone();
                    let gui = std::sync::Arc::clone(&plugin.gui);
                    let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                        let _ = crate::gui::open_loan_main_with(&msgs, &gui, pctx, uuid);
                        Ok(())
                    });
                } else {
                    let loans = plugin.loans.all_loans().unwrap_or_default();
                    let _ = inv.reply(&Text::legacy(&format!(
                        "&eLoans tracked: &f{}",
                        loans.len()
                    )));
                }
                Ok(1)
            }),
        )
        .then(
            Command::<VaultCore, Concurrent>::literal("import")
                .executes(|plugin, _, inv| {
                    run_import_cmd(plugin, inv, false, None);
                    Ok(1)
                })
                .then(
                    Command::<VaultCore, Concurrent>::literal("--dry-run").executes(
                        |plugin, _, inv| {
                            run_import_cmd(plugin, inv, true, None);
                            Ok(1)
                        },
                    ),
                )
                .then(
                    Command::<VaultCore, Concurrent>::literal("dry-run").executes(
                        |plugin, _, inv| {
                            run_import_cmd(plugin, inv, true, None);
                            Ok(1)
                        },
                    ),
                ),
        )
}

fn build_pay_command(name: &str) -> Command<VaultCore, Concurrent> {
    Command::<VaultCore, Concurrent>::literal(name)
        .requires("vault.pay")
        .executes(|plugin, _ctx, inv| {
            let Sender::Player(uuid) = inv.sender() else {
                let msg = plugin.messages.read().text("pay.only_players", &[]);
                let _ = inv.reply(&msg);
                return Ok(0);
            };
            let ledger = std::sync::Arc::clone(&plugin.ledger);
            let cfg = std::sync::Arc::clone(&plugin.config);
            let msgs = plugin.messages.read().clone();
            let gui = std::sync::Arc::clone(&plugin.gui);
            let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                let _ = crate::gui::open_pay_main_with(&ledger, &cfg, &msgs, &gui, pctx, uuid, 0);
                Ok(())
            });
            Ok(1)
        })
        .then(
            Command::<VaultCore, Concurrent>::argument("player", ArgType::Word)
                .suggests(|plugin, _, _| Ok(suggest_online_names(plugin)))
                .executes(|plugin, _ctx, inv| {
                    let Sender::Player(sender_uuid) = inv.sender() else {
                        let msg = plugin.messages.read().text("pay.only_players", &[]);
                        let _ = inv.reply(&msg);
                        return Ok(0);
                    };
                    let Some(target_name) = inv.string("player") else {
                        return Ok(0);
                    };
                    let Some((target_uuid, real_name)) = resolve_player(plugin, target_name) else {
                        let msg = plugin
                            .messages
                            .read()
                            .text("pay.error.player_not_found", &[("player", target_name)]);
                        let _ = inv.reply(&msg);
                        return Ok(0);
                    };
                    let ledger = std::sync::Arc::clone(&plugin.ledger);
                    let msgs = plugin.messages.read().clone();
                    let gui = std::sync::Arc::clone(&plugin.gui);
                    let _ = scheduler::run_on(Owner::of_entity(sender_uuid), 0, move |pctx| {
                        let _ = crate::gui::open_pay_player_with(
                            &ledger,
                            &msgs,
                            &gui,
                            pctx,
                            sender_uuid,
                            target_uuid,
                            real_name,
                        );
                        Ok(())
                    });
                    Ok(1)
                })
                .then(
                    Command::<VaultCore, Concurrent>::argument("amount", ArgType::Word).executes(
                        |plugin, _, inv| {
                            let Sender::Player(sender_uuid) = inv.sender() else {
                                let msg = plugin.messages.read().text("pay.only_players", &[]);
                                let _ = inv.reply(&msg);
                                return Ok(0);
                            };
                            let (Some(target_name), Some(amt_str)) =
                                (inv.string("player"), inv.string("amount"))
                            else {
                                return Ok(0);
                            };
                            let Some((target_uuid, real_name)) =
                                resolve_player(plugin, target_name)
                            else {
                                let msg = plugin.messages.read().text(
                                    "pay.error.player_not_found",
                                    &[("player", target_name)],
                                );
                                let _ = inv.reply(&msg);
                                return Ok(0);
                            };
                            let Ok(amount_micros) = parse_amount_micros(amt_str) else {
                                let msg = plugin.messages.read().text("pay.invalid_amount", &[]);
                                let _ = inv.reply(&msg);
                                return Ok(0);
                            };
                            if amount_micros <= 0 {
                                let msg =
                                    plugin.messages.read().text("pay.error.positive_only", &[]);
                                let _ = inv.reply(&msg);
                                return Ok(0);
                            }
                            execute_direct_pay(
                                plugin,
                                sender_uuid,
                                target_uuid,
                                &real_name,
                                amount_micros,
                            );
                            Ok(1)
                        },
                    ),
                ),
        )
}

fn build_eco_amount_sub(sub: &'static str, perm: &'static str) -> Command<VaultCore, Concurrent> {
    Command::<VaultCore, Concurrent>::literal(sub)
        .requires(perm)
        .then(
            Command::<VaultCore, Concurrent>::argument("player", ArgType::Word)
                .suggests(|plugin, _, _| Ok(suggest_online_names(plugin)))
                .then(
                    Command::<VaultCore, Concurrent>::argument("amount", ArgType::Word).executes(
                        move |plugin, _, inv| {
                            if !sender_has(inv, perm) && !sender_has(inv, "vault.eco") {
                                let msg = plugin
                                    .messages
                                    .read()
                                    .text("economy.eco.no_permission", &[]);
                                let _ = inv.reply(&msg);
                                return Ok(0);
                            }
                            let (Some(target_name), Some(amt_str)) =
                                (inv.string("player"), inv.string("amount"))
                            else {
                                return Ok(0);
                            };
                            let Some((target_uuid, real_name)) =
                                resolve_player(plugin, target_name)
                            else {
                                let msg = plugin.messages.read().text(
                                    "economy.eco.player_not_found",
                                    &[("player", target_name)],
                                );
                                let _ = inv.reply(&msg);
                                return Ok(0);
                            };
                            let Ok(amount_micros) = parse_amount_micros(amt_str) else {
                                let msg = plugin
                                    .messages
                                    .read()
                                    .text("economy.eco.invalid_amount", &[("amount", amt_str)]);
                                let _ = inv.reply(&msg);
                                return Ok(0);
                            };
                            if sub != "set" && amount_micros <= 0 {
                                let msg = plugin
                                    .messages
                                    .read()
                                    .text("economy.eco.positive_only", &[]);
                                let _ = inv.reply(&msg);
                                return Ok(0);
                            }
                            let _ = plugin.ledger.create_account(target_uuid, &real_name, "");
                            let formatted = plugin.ledger.format_amount(amount_micros);
                            match sub {
                                "give" => match plugin.ledger.deposit_micros(
                                    target_uuid,
                                    "",
                                    amount_micros,
                                    "eco:give",
                                ) {
                                    Ok(_) => {
                                        let msg = plugin.messages.read().text(
                                            "economy.eco.deposit_ok",
                                            &[("amount", &formatted), ("player", &real_name)],
                                        );
                                        let _ = inv.reply(&msg);
                                        Ok(1)
                                    }
                                    Err(e) => {
                                        let msg = plugin.messages.read().text(
                                            "economy.eco.deposit_error",
                                            &[("error", &e.to_string())],
                                        );
                                        let _ = inv.reply(&msg);
                                        Ok(0)
                                    }
                                },
                                "take" => match plugin.ledger.withdraw_micros(
                                    target_uuid,
                                    "",
                                    amount_micros,
                                    "eco:take",
                                ) {
                                    Ok(_) => {
                                        let msg = plugin.messages.read().text(
                                            "economy.eco.withdraw_ok",
                                            &[("amount", &formatted), ("player", &real_name)],
                                        );
                                        let _ = inv.reply(&msg);
                                        Ok(1)
                                    }
                                    Err(LedgerError::InsufficientFunds) => {
                                        let msg = plugin.messages.read().text(
                                            "economy.eco.withdraw_error",
                                            &[("error", "insufficient funds")],
                                        );
                                        let _ = inv.reply(&msg);
                                        Ok(0)
                                    }
                                    Err(e) => {
                                        let msg = plugin.messages.read().text(
                                            "economy.eco.withdraw_error",
                                            &[("error", &e.to_string())],
                                        );
                                        let _ = inv.reply(&msg);
                                        Ok(0)
                                    }
                                },
                                _ => match plugin.ledger.set_balance_micros(
                                    target_uuid,
                                    &real_name,
                                    "",
                                    amount_micros,
                                    "eco:set",
                                ) {
                                    Ok(_) => {
                                        let msg = plugin.messages.read().text(
                                            "economy.eco.set_ok",
                                            &[("amount", &formatted), ("player", &real_name)],
                                        );
                                        let _ = inv.reply(&msg);
                                        Ok(1)
                                    }
                                    Err(e) => {
                                        let _ = inv.reply(&Text::legacy(&format!("&c{e}")));
                                        Ok(0)
                                    }
                                },
                            }
                        },
                    ),
                ),
        )
}

fn build_loan_command(name: &str) -> Command<VaultCore, Concurrent> {
    Command::<VaultCore, Concurrent>::literal(name)
        .requires("vault.loan")
        .executes(|plugin, _ctx, inv| {
            if let Sender::Player(uuid) = inv.sender() {
                let msgs = plugin.messages.read().clone();
                let gui = std::sync::Arc::clone(&plugin.gui);
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let _ = crate::gui::open_loan_main_with(&msgs, &gui, pctx, uuid);
                    Ok(())
                });
            } else {
                let _ = inv.reply(&Text::legacy(
                    "&eUsage: /loan request <amount> [installments] [hours] | accept | repay <amount|all> | status | list",
                ));
            }
            Ok(1)
        })
        .then(
            Command::<VaultCore, Concurrent>::literal("status").executes(|plugin, _, inv| {
                let Sender::Player(uuid) = inv.sender() else {
                    return Ok(0);
                };
                send_loan_status(plugin, uuid);
                Ok(1)
            }),
        )
        .then(
            Command::<VaultCore, Concurrent>::literal("list").executes(|plugin, _, inv| {
                let loans = match inv.sender() {
                    Sender::Player(uuid)
                        if !Player::new(uuid).has_permission("vault.admin").unwrap_or(false) =>
                    {
                        plugin.loans.loans_for(uuid).unwrap_or_default()
                    }
                    _ => plugin.loans.all_loans().unwrap_or_default(),
                };
                if loans.is_empty() {
                    let msg = plugin.messages.read().text("loan.none", &[]);
                    let _ = inv.reply(&msg);
                    return Ok(1);
                }
                let _ = inv.reply(&Text::legacy(&format!("&eLoans ({}):", loans.len())));
                for l in loans.iter().take(15) {
                    let rem = plugin.ledger.format_amount(l.remaining_micros);
                    let prin = plugin.ledger.format_amount(l.principal_micros);
                    let who = if l.borrower_name.is_empty() {
                        "Player"
                    } else {
                        &l.borrower_name
                    };
                    let _ = inv.reply(&Text::legacy(&format!(
                        "&7#{} &f{} &7[&e{}&7] &6{}/{} &7(missed {}/{})",
                        l.id, who, l.status, rem, prin, l.missed_payments, l.max_missed_payments
                    )));
                }
                Ok(1)
            }),
        )
        .then(
            Command::<VaultCore, Concurrent>::literal("request").then(
                Command::<VaultCore, Concurrent>::argument("amount", ArgType::Word)
                    .executes(|plugin, _, inv| {
                        handle_loan_request(plugin, inv, None, None);
                        Ok(1)
                    })
                    .then(
                        Command::<VaultCore, Concurrent>::argument(
                            "installments",
                            ArgType::Integer {
                                min: Some(1),
                                max: Some(365),
                            },
                        )
                        .executes(|plugin, _, inv| {
                            let inst = inv.int("installments").map(|v| v.max(1) as u32);
                            handle_loan_request(plugin, inv, inst, None);
                            Ok(1)
                        })
                        .then(
                            Command::<VaultCore, Concurrent>::argument(
                                "interval_hours",
                                ArgType::Integer {
                                    min: Some(1),
                                    max: Some(720),
                                },
                            )
                            .executes(|plugin, _, inv| {
                                let inst = inv.int("installments").map(|v| v.max(1) as u32);
                                let hrs = inv.int("interval_hours").map(|v| v.max(1) as u64);
                                handle_loan_request(plugin, inv, inst, hrs);
                                Ok(1)
                            }),
                        ),
                    ),
            ),
        )
        .then(
            Command::<VaultCore, Concurrent>::literal("accept").executes(|plugin, _, inv| {
                let Sender::Player(uuid) = inv.sender() else {
                    return Ok(0);
                };
                send_loan_status(plugin, uuid);
                Ok(1)
            }),
        )
        .then(
            Command::<VaultCore, Concurrent>::literal("repay").then(
                Command::<VaultCore, Concurrent>::argument("amount", ArgType::Word).executes(
                    |plugin, _, inv| {
                        let Sender::Player(uuid) = inv.sender() else {
                            return Ok(0);
                        };
                        let Some(arg) = inv.string("amount") else {
                            return Ok(0);
                        };
                        let is_all =
                            arg.eq_ignore_ascii_case("all") || arg.eq_ignore_ascii_case("todo");
                        let amount_micros = if is_all {
                            0
                        } else {
                            match parse_amount_micros(arg) {
                                Ok(v) if v > 0 => v,
                                _ => {
                                    let msg = plugin
                                        .messages
                                        .read()
                                        .text("loan.error.invalid_number", &[]);
                                    let _ = inv.reply(&msg);
                                    return Ok(0);
                                }
                            }
                        };
                        match plugin.loans.repay_loan(uuid, amount_micros, is_all) {
                            Ok((paid, rem, _)) => {
                                let p_str = plugin.ledger.format_amount(paid);
                                let r_str = plugin.ledger.format_amount(rem);
                                let msg = if rem == 0 {
                                    plugin.messages.read().text("loan.paid", &[])
                                } else {
                                    plugin.messages.read().text(
                                        "loan.pay.success",
                                        &[("amount", &p_str), ("remaining", &r_str)],
                                    )
                                };
                                let _ = inv.reply(&msg);
                                Ok(1)
                            }
                            Err(e) => {
                                let _ = inv.reply(&Text::legacy(&format!("&c{e}")));
                                Ok(0)
                            }
                        }
                    },
                ),
            ),
        )
}

fn handle_loan_request(
    plugin: &VaultCore,
    inv: &Invocation<'_>,
    installments: Option<u32>,
    interval_hours: Option<u64>,
) {
    let Sender::Player(uuid) = inv.sender() else {
        return;
    };
    let Some(amt_str) = inv.string("amount") else {
        return;
    };
    let Ok(amount_micros) = parse_amount_micros(amt_str) else {
        let msg = plugin
            .messages
            .read()
            .text("loan.error.invalid_number", &[]);
        let _ = inv.reply(&msg);
        return;
    };
    let name = Player::new(uuid)
        .name()
        .ok()
        .or_else(|| plugin.ledger.name_of(uuid))
        .unwrap_or_else(|| "Player".to_owned());
    let inst = installments.unwrap_or_else(|| plugin.config.read().loans.max_installments.clamp(1, 10));
    match plugin
        .loans
        .create_loan(uuid, &name, amount_micros, inst, interval_hours)
    {
        Ok(loan) => {
            let amt = plugin.ledger.format_amount(loan.principal_micros);
            let inst_amt = plugin.ledger.format_amount(loan.installment_micros);
            let hrs = (loan.interval_seconds / 3600).to_string();
            let msg = plugin.messages.read().text(
                "loan.created",
                &[
                    ("amount", &amt),
                    ("installments", &inst.to_string()),
                    ("installment_amount", &inst_amt),
                    ("interval_hours", &hrs),
                ],
            );
            let _ = inv.reply(&msg);
        }
        Err(e) => {
            let _ = inv.reply(&Text::legacy(&format!("&c{e}")));
        }
    }
}

fn send_top_page(plugin: &VaultCore, inv: &Invocation<'_>, page: usize) {
    let entries = plugin.ledger.top_snapshot();
    if entries.is_empty() {
        let msg = plugin.messages.read().text("vaultop.no_data", &[]);
        let _ = inv.reply(&msg);
        return;
    }
    const PER_PAGE: usize = 10;
    let total_pages = entries.len().div_ceil(PER_PAGE).max(1);
    let page = page.min(total_pages);
    let header = plugin.messages.read().text(
        "vaultop.top_header",
        &[
            ("page", &page.to_string()),
            ("pages", &total_pages.to_string()),
        ],
    );
    let _ = inv.reply(&header);
    let start = (page - 1) * PER_PAGE;
    for (idx, entry) in entries.iter().skip(start).take(PER_PAGE).enumerate() {
        let formatted = plugin.ledger.format_amount(entry.balance_micros);
        let rank = start + idx + 1;
        let _ = inv.reply(&Text::legacy(&format!(
            "&e#{rank} &f{} &7— &6{formatted}",
            entry.name
        )));
    }
}

fn run_import_cmd(
    plugin: &VaultCore,
    inv: &Invocation<'_>,
    dry_run: bool,
    override_dir: Option<PathBuf>,
) {
    let Some(vault_dir) = override_dir.or_else(|| plugin.vault_dir.read().clone()) else {
        let _ = inv.reply(&Text::legacy(
            "&cNo legacy Vault directory found (expected plugins/Vault).",
        ));
        return;
    };
    match import_vault_dir(&vault_dir, plugin.ledger.storage(), &plugin.ledger, dry_run) {
        Ok(report) => {
            let mode = if report.dry_run { "DRY-RUN" } else { "LIVE" };
            let total_fmt = plugin.ledger.format_amount(report.total_balance_micros);
            let _ = inv.reply(&Text::legacy(&format!(
                "&a[VaultCore Import {mode}] accounts={} (imported={}) total={} loans={} (imported={}) sha256={}",
                report.accounts_parsed,
                report.accounts_imported,
                total_fmt,
                report.loans_parsed,
                report.loans_imported,
                &report.checksum_sha256[..16.min(report.checksum_sha256.len())]
            )));
            for w in report.warnings.iter().take(5) {
                let _ = inv.reply(&Text::legacy(&format!("&e  warn: {w}")));
            }
        }
        Err(e) => {
            let _ = inv.reply(&Text::legacy(&format!("&cImport failed: {e}")));
        }
    }
}
