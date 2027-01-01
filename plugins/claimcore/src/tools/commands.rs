//! Unified `/claim` (`/c`, `/gp`), `/aclaim` (`/ac`), and GP/GP3D/GD compatibility aliases.
//! All subcommands use lowercase literals and `.suggests(...)` for Bedrock compatibility.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use soulshale_plugin::prelude::*;
use soulshale_plugin::Sender;

use crate::flags::{self, FlagScope};
use crate::geometry::ClaimBounds;
use crate::geometry::scroll::FaceDir;
use crate::migrate::{self, MigrateSource};
use crate::model::{ClaimSpawn, ClaimType, TrustLevel};
use crate::state::{ClaimCoreState, ConfirmKind, PendingConfirm, ToolMode};
use crate::storage::audit::format_log_entry;
use crate::{ClaimCorePlugin, PERM_ADMIN, PERM_BYPASS, PERM_SHOP, PERM_USE};

pub fn register_commands(
    load: &mut Load<ClaimCorePlugin, soulshale_plugin::Concurrent>,
    register_short_aliases: bool,
) -> Result<()> {
    for root in ["claim", "c", "gp"] {
        load.command(build_claim_tree(root))?;
    }
    load.command(build_aclaim_tree("aclaim"))?;
    if register_short_aliases {
        load.command(build_aclaim_tree("ac"))?;
    }
    register_aliases(load, register_short_aliases)?;
    Ok(())
}

fn build_claim_tree(name: &str) -> Command<ClaimCorePlugin, soulshale_plugin::Concurrent> {
    type Cmd = Command<ClaimCorePlugin, soulshale_plugin::Concurrent>;
    Cmd::literal(name)
        .requires(PERM_USE)
        .executes(|plugin, ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.gui.open_hub(&plugin.state, ctx, p)?;
            Ok(1)
        })
        .then(Cmd::literal("help").executes(|plugin, _ctx, inv| {
            inv.reply(&Text::mini(&plugin.state.tr_raw("cmd.help")))?;
            Ok(1)
        }))
        .then(Cmd::literal("gui").executes(|plugin, ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.gui.open_hub(&plugin.state, ctx, p)?;
            Ok(1)
        }))
        .then(Cmd::literal("list").executes(|plugin, ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.gui.open_claim_list(&plugin.state, ctx, p, 0)?;
            Ok(1)
        }))
        .then(Cmd::literal("info").executes(|plugin, ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            let Some(c) = current_claim(p, &plugin.state) else {
                inv.reply(&Text::mini(&plugin.state.tr_raw("common.not_in_claim")))?;
                return Ok(0);
            };
            plugin.gui.open_claim_info(&plugin.state, ctx, p, c.id)?;
            Ok(1)
        }))
        .then(Cmd::literal("auto").then(
            Cmd::argument("size", ArgType::Integer { min: Some(5), max: Some(500) })
                .suggests(|_, _, _| Ok(vec!["10".into(), "20".into(), "30".into(), "50".into()]))
                .executes(|plugin, _ctx, inv| {
                    let Some(p) = player_sender(inv, &plugin.state)? else {
                        return Ok(0);
                    };
                    let sz = inv.int("size").unwrap_or(10) as i32;
                    create_auto_claim(&plugin.state, p, sz, inv)
                }),
        ))
        .then(Cmd::literal("tool").executes(|plugin, ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            give_claim_tool(&plugin.state, ctx, p, inv)
        }))
        .then(Cmd::literal("mode").then(
            Cmd::argument("mode", ArgType::Word)
                .suggests(|_, _, _| {
                    Ok(vec![
                        "basic".into(),
                        "subdivide".into(),
                        "3dsubdivide".into(),
                        "shaped".into(),
                        "merge".into(),
                        "scrollresize".into(),
                        "admin".into(),
                    ])
                })
                .executes(|plugin, _ctx, inv| {
                    let Some(p) = player_sender(inv, &plugin.state)? else {
                        return Ok(0);
                    };
                    let raw = inv.string("mode").unwrap_or("basic");
                    let Some(m) = ToolMode::parse(raw) else {
                        inv.reply(&Text::legacy("&cUnknown mode."))?;
                        return Ok(0);
                    };
                    plugin.state.tool_modes.insert(p.to_u128(), m);
                    plugin.state.selections.remove(&p.to_u128());
                    inv.reply(&Text::mini(&plugin.state.tr("claims.tool_mode", &[("mode", m.as_str())])))?;
                    Ok(1)
                }),
        ))
        .then(Cmd::literal("visualizer").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            let mut acc = plugin.state.ensure_account(p, "");
            acc.visualizer_enabled = !acc.visualizer_enabled;
            let state_s = if acc.visualizer_enabled { "ON" } else { "OFF" };
            let _ = plugin.state.update_account(p, acc);
            inv.reply(&Text::mini(&plugin.state.tr("claims.visualizer_toggled", &[("state", state_s)])))?;
            Ok(1)
        }))
        .then(Cmd::literal("flags").executes(|plugin, ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            let scope = current_claim(p, &plugin.state)
                .map(|c| FlagScope::Claim(c.id))
                .unwrap_or(FlagScope::Server);
            plugin.gui.open_flags(&plugin.state, ctx, p, scope, None, None, 0)?;
            Ok(1)
        }))
        .then(Cmd::literal("flag").then(
            Cmd::argument("flag", ArgType::Word)
                .suggests(|_, _, _| {
                    Ok(flags::defs::FLAG_DEFS.iter().map(|d| d.id.to_owned()).collect())
                })
                .then(
                    Cmd::argument("value", ArgType::GreedyString)
                        .suggests(|_, _, _| Ok(vec!["allow".into(), "deny".into(), "clear".into()]))
                        .executes(|plugin, _ctx, inv| {
                            let Some(p) = player_sender(inv, &plugin.state)? else {
                                return Ok(0);
                            };
                            let Some(c) = current_claim(p, &plugin.state) else {
                                inv.reply(&Text::mini(&plugin.state.tr_raw("common.not_in_claim")))?;
                                return Ok(0);
                            };
                            let flag_id = inv.string("flag").unwrap_or("").to_ascii_lowercase();
                            let val = inv.string("value").unwrap_or("").trim();
                            let is_admin = Player::new(p).has_permission(PERM_ADMIN).unwrap_or(false);
                            if !plugin.state.can_manage_claim(p, &c, is_admin) {
                                inv.reply(&Text::mini(&plugin.state.tr_raw("common.no_permission")))?;
                                return Ok(0);
                            }
                            if !is_admin
                                && plugin
                                    .state
                                    .config
                                    .read()
                                    .flags
                                    .admin_only_flags
                                    .iter()
                                    .any(|f| f.eq_ignore_ascii_case(&flag_id))
                            {
                                inv.reply(&Text::mini(&plugin.state.tr("flags.admin_only", &[("flag", &flag_id)])))?;
                                return Ok(0);
                            }
                            let pname = Player::new(p).name().unwrap_or_default();
                            let pu = ClaimCoreState::uuid_str(p);
                            let _ = plugin.state.mutate_claim(
                                c.id,
                                Some(&pu),
                                &pname,
                                "flag",
                                &format!("{flag_id}={val}"),
                                |cl| {
                                    if val.eq_ignore_ascii_case("clear") || val.eq_ignore_ascii_case("inherit") {
                                        cl.flags.remove(&flag_id);
                                    } else {
                                        cl.flags.insert(flag_id.clone(), val.to_owned());
                                    }
                                },
                            );
                            inv.reply(&Text::mini(&plugin.state.tr(
                                "flags.updated",
                                &[("flag", &flag_id), ("value", val), ("scope", &format!("Claim #{}", c.id))],
                            )))?;
                            Ok(1)
                        }),
                ),
        ))
        .then(Cmd::literal("shop").requires(PERM_SHOP).executes(|plugin, ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.gui.open_shop(&plugin.state, ctx, p)?;
            Ok(1)
        }))
        .then(Cmd::literal("history").requires(PERM_SHOP).executes(|plugin, ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.gui.open_shop_history(&plugin.state, ctx, p)?;
            Ok(1)
        }))
        .then(Cmd::literal("rename").then(
            Cmd::argument("name", ArgType::GreedyString).executes(|plugin, _ctx, inv| {
                let Some(p) = player_sender(inv, &plugin.state)? else {
                    return Ok(0);
                };
                let Some(c) = current_claim(p, &plugin.state) else {
                    inv.reply(&Text::mini(&plugin.state.tr_raw("common.not_in_claim")))?;
                    return Ok(0);
                };
                let is_admin = Player::new(p).has_permission(PERM_ADMIN).unwrap_or(false);
                if !plugin.state.can_manage_claim(p, &c, is_admin) {
                    inv.reply(&Text::mini(&plugin.state.tr_raw("common.no_permission")))?;
                    return Ok(0);
                }
                let raw_name = inv.string("name").unwrap_or("").trim().to_owned();
                let pname = Player::new(p).name().unwrap_or_default();
                let pu = ClaimCoreState::uuid_str(p);
                let _ = plugin.state.mutate_claim(c.id, Some(&pu), &pname, "rename", &raw_name, |cl| {
                    cl.name = (!raw_name.is_empty()).then(|| raw_name.clone());
                });
                let id_s = c.id.to_string();
                inv.reply(&Text::mini(&plugin.state.tr("claims.renamed", &[("id", &id_s), ("name", &raw_name)])))?;
                Ok(1)
            }),
        ))
        .then(Cmd::literal("setspawn").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            set_claim_spawn(&plugin.state, p, inv)
        }))
        .then(
            Cmd::literal("tp")
                .executes(|plugin, _ctx, inv| {
                    let Some(p) = player_sender(inv, &plugin.state)? else {
                        return Ok(0);
                    };
                    let u = ClaimCoreState::uuid_str(p);
                    let first = plugin.state.index().claims_by_owner(&u).first().map(|c| c.id);
                    if let Some(id) = first {
                        teleport_to_claim(&plugin.state, p, id, inv)
                    } else {
                        inv.reply(&Text::mini(&plugin.state.tr_raw("common.not_in_claim")))?;
                        Ok(0)
                    }
                })
                .then(
                    Cmd::argument("id", ArgType::Integer { min: Some(1), max: None })
                        .executes(|plugin, _ctx, inv| {
                            let Some(p) = player_sender(inv, &plugin.state)? else {
                                return Ok(0);
                            };
                            let id = inv.int("id").unwrap_or(0);
                            teleport_to_claim(&plugin.state, p, id, inv)
                        }),
                ),
        )
        .then(Cmd::literal("resize").then(
            Cmd::argument("dir", ArgType::Word)
                .suggests(|_, _, _| {
                    Ok(vec!["north".into(), "south".into(), "east".into(), "west".into(), "up".into(), "down".into()])
                })
                .then(
                    Cmd::argument("amount", ArgType::Integer { min: Some(-200), max: Some(200) })
                        .executes(|plugin, _ctx, inv| {
                            let Some(p) = player_sender(inv, &plugin.state)? else {
                                return Ok(0);
                            };
                            let Some(c) = current_claim(p, &plugin.state) else {
                                inv.reply(&Text::mini(&plugin.state.tr_raw("common.not_in_claim")))?;
                                return Ok(0);
                            };
                            let face = match inv.string("dir").unwrap_or("").to_ascii_lowercase().as_str() {
                                "north" | "n" => FaceDir::North,
                                "south" | "s" => FaceDir::South,
                                "east" | "e" => FaceDir::East,
                                "west" | "w" => FaceDir::West,
                                "up" | "u" => FaceDir::Up,
                                "down" | "d" => FaceDir::Down,
                                _ => {
                                    inv.reply(&Text::legacy("&cInvalid direction"))?;
                                    return Ok(0);
                                }
                            };
                            let amt = inv.int("amount").unwrap_or(0) as i32;
                            let wr = plugin.state.config.read().world_rule(&c.world);
                            let next = match c.bounds.resize_face(face, amt, wr.min_y, wr.max_y) {
                                Ok(b) => b,
                                Err(e) => {
                                    inv.reply(&Text::legacy(&format!("&c{e}")))?;
                                    return Ok(0);
                                }
                            };
                            let is_admin = Player::new(p).has_permission(PERM_ADMIN).unwrap_or(false);
                            let pu = ClaimCoreState::uuid_str(p);
                            let pname = Player::new(p).name().unwrap_or_default();
                            match plugin.state.resize_claim(c.id, next, Some(&pu), &pname, is_admin) {
                                Ok((updated, delta)) => {
                                    inv.reply(&Text::mini(&plugin.state.tr(
                                        "claims.resized",
                                        &[
                                            ("id", &updated.id.to_string()),
                                            ("size", &updated.bounds.size_label()),
                                            ("delta", &delta.to_string()),
                                        ],
                                    )))?;
                                    Ok(1)
                                }
                                Err(e) => {
                                    inv.reply(&Text::legacy(&format!("&c{e}")))?;
                                    Ok(0)
                                }
                            }
                        }),
                ),
        ))
        .then(Cmd::literal("trust").then(
            Cmd::argument("target", ArgType::Word).executes(|plugin, _ctx, inv| {
                let Some(p) = player_sender(inv, &plugin.state)? else {
                    return Ok(0);
                };
                grant_trust(&plugin.state, p, inv.string("target").unwrap_or(""), TrustLevel::Builder, inv)
            }),
        ))
        .then(Cmd::literal("untrust").then(
            Cmd::argument("target", ArgType::Word).executes(|plugin, _ctx, inv| {
                let Some(p) = player_sender(inv, &plugin.state)? else {
                    return Ok(0);
                };
                revoke_trust(&plugin.state, p, inv.string("target").unwrap_or(""), inv)
            }),
        ))
        .then(Cmd::literal("deny").then(
            Cmd::argument("target", ArgType::Word).executes(|plugin, _ctx, inv| {
                let Some(p) = player_sender(inv, &plugin.state)? else {
                    return Ok(0);
                };
                deny_player(&plugin.state, p, inv.string("target").unwrap_or(""), inv)
            }),
        ))
        .then(
            Cmd::literal("trustdefault")
                .executes(|plugin, ctx, inv| {
                    let Some(p) = player_sender(inv, &plugin.state)? else {
                        return Ok(0);
                    };
                    plugin.gui.open_auto_trust(&plugin.state, ctx, p)?;
                    Ok(1)
                })
                .then(Cmd::literal("add").then(
                    Cmd::argument("target", ArgType::Word).executes(|plugin, _ctx, inv| {
                        let Some(p) = player_sender(inv, &plugin.state)? else {
                            return Ok(0);
                        };
                        let tname = inv.string("target").unwrap_or("");
                        let Some((tu, tn)) = resolve_player_uuid(&plugin.state, tname) else {
                            inv.reply(&Text::mini(&plugin.state.tr("common.player_not_found", &[("name", tname)])))?;
                            return Ok(0);
                        };
                        let mut acc = plugin.state.ensure_account(p, "");
                        acc.auto_trust_defaults.insert(tu, TrustLevel::Builder);
                        let _ = plugin.state.update_account(p, acc);
                        inv.reply(&Text::mini(&plugin.state.tr(
                            "claims.auto_trust_added",
                            &[("target", &tn), ("level", "builder")],
                        )))?;
                        Ok(1)
                    }),
                )),
        )
        .then(Cmd::literal("abandon").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            abandon_current(&plugin.state, p, inv)
        }))
        .then(Cmd::literal("transfer").then(
            Cmd::argument("target", ArgType::Word)
                .executes(|plugin, _ctx, inv| {
                    let Some(p) = player_sender(inv, &plugin.state)? else {
                        return Ok(0);
                    };
                    let tname = inv.string("target").unwrap_or("");
                    transfer_current_claim(&plugin.state, p, tname, false, inv)
                })
                .then(Cmd::literal("confirm").executes(|plugin, _ctx, inv| {
                    let Some(p) = player_sender(inv, &plugin.state)? else {
                        return Ok(0);
                    };
                    let tname = inv.string("target").unwrap_or("");
                    transfer_current_claim(&plugin.state, p, tname, true, inv)
                })),
        ))
        .then(Cmd::literal("transferblocks").then(
            Cmd::argument("target", ArgType::Word).then(
                Cmd::argument("amount", ArgType::Integer { min: Some(1), max: None }).executes(
                    |plugin, _ctx, inv| {
                        let Some(p) = player_sender(inv, &plugin.state)? else {
                            return Ok(0);
                        };
                        let tname = inv.string("target").unwrap_or("");
                        let amt = inv.int("amount").unwrap_or(0);
                        transfer_blocks(&plugin.state, p, tname, amt, inv)
                    },
                ),
            ),
        ))
        .then(Cmd::literal("log").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            show_claim_log(&plugin.state, p, inv)
        }))
        .then(Cmd::literal("trapped").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            run_trapped(&plugin.state, p, inv)
        }))
        .then(Cmd::literal("unlockdrops").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            let n = plugin.state.unlock_drops(p);
            inv.reply(&Text::mini(&plugin.state.tr("claims.unlockdrops_ok", &[("count", &n.to_string())])))?;
            Ok(1)
        }))
        .then(Cmd::literal("subdivide").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.state.tool_modes.insert(p.to_u128(), ToolMode::Subdivide2D);
            inv.reply(&Text::mini(&plugin.state.tr("claims.tool_mode", &[("mode", "subdivide")])))?;
            Ok(1)
        }))
        .then(Cmd::literal("3dsubdivide").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.state.tool_modes.insert(p.to_u128(), ToolMode::Subdivide3D);
            inv.reply(&Text::mini(&plugin.state.tr("claims.tool_mode", &[("mode", "3dsubdivide")])))?;
            Ok(1)
        }))
        .then(Cmd::literal("shaped").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.state.tool_modes.insert(p.to_u128(), ToolMode::Shaped);
            inv.reply(&Text::mini(&plugin.state.tr("claims.tool_mode", &[("mode", "shaped")])))?;
            Ok(1)
        }))
        .then(Cmd::literal("merge").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.state.tool_modes.insert(p.to_u128(), ToolMode::Merge);
            inv.reply(&Text::mini(&plugin.state.tr("claims.tool_mode", &[("mode", "merge")])))?;
            Ok(1)
        }))
        .then(Cmd::literal("scroll").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.state.tool_modes.insert(p.to_u128(), ToolMode::ScrollResize);
            inv.reply(&Text::mini(&plugin.state.tr("claims.tool_mode", &[("mode", "scrollresize")])))?;
            Ok(1)
        }))
}

fn build_aclaim_tree(name: &str) -> Command<ClaimCorePlugin, soulshale_plugin::Concurrent> {
    type Cmd = Command<ClaimCorePlugin, soulshale_plugin::Concurrent>;
    Cmd::literal(name)
        .requires(PERM_ADMIN)
        .executes(|plugin, ctx, inv| {
            if let Sender::Player(p) = inv.sender() {
                plugin.gui.open_admin_setup(&plugin.state, ctx, p)?;
                Ok(1)
            } else {
                inv.reply(&Text::mini(&plugin.state.tr_raw("cmd.help")))?;
                Ok(1)
            }
        })
        .then(Cmd::literal("setup").executes(|plugin, ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            plugin.gui.open_admin_setup(&plugin.state, ctx, p)?;
            Ok(1)
        }))
        .then(Cmd::literal("ignore").requires(PERM_BYPASS).executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            let key = p.to_u128();
            let on = if plugin.state.ignoring_claims.contains(&key) {
                plugin.state.ignoring_claims.remove(&key);
                false
            } else {
                plugin.state.ignoring_claims.insert(key);
                true
            };
            inv.reply(&Text::mini(&plugin.state.tr(
                "claims.ignore_toggled",
                &[("state", if on { "ON" } else { "OFF" })],
            )))?;
            Ok(1)
        }))
        .then(Cmd::literal("reload").executes(|plugin, _ctx, inv| {
            match plugin.state.reload() {
                Ok((claims, worlds)) => {
                    inv.reply(&Text::mini(&plugin.state.tr(
                        "admin.reloaded",
                        &[("claims", &claims.to_string()), ("worlds", &worlds.to_string())],
                    )))?;
                    Ok(1)
                }
                Err(e) => {
                    inv.reply(&Text::legacy(&format!("&cReload failed: {e}")))?;
                    Ok(0)
                }
            }
        }))
        .then(Cmd::literal("bluemap").executes(|plugin, _ctx, inv| {
            let cfg = plugin.state.config.read().clone();
            let idx = plugin.state.index();
            match crate::bluemap::sync_all_to_bluemap(&cfg, &idx) {
                Some(count) => {
                    inv.reply(&Text::mini(&plugin.state.tr("admin.bluemap_synced", &[("count", &count.to_string())])))?;
                    Ok(1)
                }
                None => {
                    inv.reply(&Text::mini(&plugin.state.tr_raw("admin.bluemap_offline")))?;
                    Ok(0)
                }
            }
        }))
        .then(Cmd::literal("backup").executes(|plugin, _ctx, inv| {
            let max_keep = plugin.state.config.read().storage.backup_max_keep;
            match plugin.state.storage.backup_rotated(&plugin.state.data_dir, max_keep) {
                Ok(dest) => {
                    let ps = dest.to_string_lossy().into_owned();
                    inv.reply(&Text::mini(&plugin.state.tr("admin.backup_ok", &[("path", &ps)])))?;
                    Ok(1)
                }
                Err(e) => {
                    inv.reply(&Text::legacy(&format!("&cBackup failed: {e}")))?;
                    Ok(0)
                }
            }
        }))
        .then(
            Cmd::literal("storage")
                .executes(|plugin, _ctx, inv| {
                    let (db_b, wal_b, claims, logs, shop, snaps) = plugin.state.storage.storage_stats();
                    let db_kb = format!("{:.1}", db_b as f64 / 1024.0);
                    let wal_kb = format!("{:.1}", wal_b as f64 / 1024.0);
                    inv.reply(&Text::mini(&plugin.state.tr(
                        "admin.storage_stats",
                        &[
                            ("db_kb", &db_kb),
                            ("wal_kb", &wal_kb),
                            ("claims", &claims.to_string()),
                            ("logs", &logs.to_string()),
                            ("shop", &shop.to_string()),
                            ("snaps", &snaps.to_string()),
                        ],
                    )))?;
                    Ok(1)
                })
                .then(Cmd::literal("prune").executes(|plugin, _ctx, inv| {
                    let cfg = plugin.state.config.read().clone();
                    match plugin.state.storage.prune_storage(
                        cfg.storage.log_retention_days,
                        cfg.storage.log_max_entries,
                        cfg.storage.snapshot_max_per_claim,
                        cfg.economy.shop_history_max_entries,
                        Utc::now().timestamp_millis(),
                    ) {
                        Ok((logs, shop, snaps)) => {
                            inv.reply(&Text::mini(&plugin.state.tr(
                                "admin.storage_pruned",
                                &[
                                    ("logs", &logs.to_string()),
                                    ("shop", &shop.to_string()),
                                    ("snaps", &snaps.to_string()),
                                ],
                            )))?;
                            Ok(1)
                        }
                        Err(e) => {
                            inv.reply(&Text::legacy(&format!("&cPrune failed: {e}")))?;
                            Ok(0)
                        }
                    }
                })),
        )
        .then(Cmd::literal("fromselection").executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            let Some(sel) = crate::compat::regionedit_selection(p) else {
                inv.reply(&Text::legacy("&cNo active RegionEdit selection found."))?;
                return Ok(0);
            };
            let Ok(loc) = Player::new(p).position() else {
                return Ok(0);
            };
            let world = plugin.state.world_name(loc.world);
            let bounds = ClaimBounds::rect_2d(sel.min_x, sel.min_z, sel.max_x, sel.max_z);
            match plugin.state.create_claim(
                None,
                &world,
                None,
                ClaimType::Admin,
                bounds,
                Some("AdminRegion".to_owned()),
                true,
            ) {
                Ok(c) => {
                    inv.reply(&Text::mini(&plugin.state.tr(
                        "claims.created",
                        &[("id", &c.id.to_string()), ("size", &c.bounds.size_label()), ("cost", "0")],
                    )))?;
                    Ok(1)
                }
                Err(e) => {
                    inv.reply(&Text::legacy(&format!("&c{e}")))?;
                    Ok(0)
                }
            }
        }))
        .then(Cmd::literal("giveblocks").then(
            Cmd::argument("target", ArgType::Word).then(
                Cmd::argument("amount", ArgType::Integer { min: Some(1), max: None }).executes(
                    |plugin, _ctx, inv| {
                        adjust_bonus_blocks(&plugin.state, inv.string("target").unwrap_or(""), inv.int("amount").unwrap_or(0), inv)
                    },
                ),
            ),
        ))
        .then(Cmd::literal("takeblocks").then(
            Cmd::argument("target", ArgType::Word).then(
                Cmd::argument("amount", ArgType::Integer { min: Some(1), max: None }).executes(
                    |plugin, _ctx, inv| {
                        adjust_bonus_blocks(&plugin.state, inv.string("target").unwrap_or(""), -inv.int("amount").unwrap_or(0), inv)
                    },
                ),
            ),
        ))
        .then(Cmd::literal("transferall").then(
            Cmd::argument("from", ArgType::Word).then(
                Cmd::argument("to", ArgType::Word).executes(|plugin, _ctx, inv| {
                    let from_s = inv.string("from").unwrap_or("");
                    let to_s = inv.string("to").unwrap_or("");
                    let Some((fu, fn_name)) = resolve_player_uuid(&plugin.state, from_s) else {
                        inv.reply(&Text::mini(&plugin.state.tr("common.player_not_found", &[("name", from_s)])))?;
                        return Ok(0);
                    };
                    let Some((tu, tn_name)) = resolve_player_uuid(&plugin.state, to_s) else {
                        inv.reply(&Text::mini(&plugin.state.tr("common.player_not_found", &[("name", to_s)])))?;
                        return Ok(0);
                    };
                    match plugin.state.storage.transfer_all_claims(&fu, &tu, &tn_name) {
                        Ok(n) => {
                            let _ = plugin.state.rebuild_index();
                            inv.reply(&Text::mini(&plugin.state.tr(
                                "admin.transferall_ok",
                                &[("count", &n.to_string()), ("from", &fn_name), ("to", &tn_name)],
                            )))?;
                            Ok(1)
                        }
                        Err(e) => {
                            inv.reply(&Text::legacy(&format!("&c{e}")))?;
                            Ok(0)
                        }
                    }
                }),
            ),
        ))
        .then(Cmd::literal("migrate").then(
            Cmd::argument("source", ArgType::Word)
                .suggests(|_, _, _| Ok(vec!["gp".into(), "gp3d".into(), "gd".into()]))
                .then(
                    Cmd::argument("mode", ArgType::Word)
                        .suggests(|_, _, _| Ok(vec!["dry".into(), "apply".into()]))
                        .then(
                            Cmd::argument("path", ArgType::GreedyString).executes(|plugin, _ctx, inv| {
                                let src_raw = inv.string("source").unwrap_or("");
                                let Some(src) = MigrateSource::parse(src_raw) else {
                                    inv.reply(&Text::legacy("&cSource must be gp | gp3d | gd"))?;
                                    return Ok(0);
                                };
                                let dry = !inv.string("mode").unwrap_or("dry").eq_ignore_ascii_case("apply");
                                let p = PathBuf::from(inv.string("path").unwrap_or(""));
                                match migrate::run_migration(src, &p, &plugin.state.storage, dry) {
                                    Ok(rep) => {
                                        if !dry {
                                            let _ = plugin.state.rebuild_index();
                                        }
                                        inv.reply(&Text::mini(&plugin.state.tr(
                                            "admin.migrate_report",
                                            &[
                                                ("source", &rep.source),
                                                ("claims", &rep.claims_parsed.to_string()),
                                                ("players", &rep.players_parsed.to_string()),
                                                ("warnings", &rep.warnings.len().to_string()),
                                                ("dry", if dry { "true" } else { "false" }),
                                            ],
                                        )))?;
                                        Ok(1)
                                    }
                                    Err(e) => {
                                        inv.reply(&Text::legacy(&format!("&cMigrate failed: {e}")))?;
                                        Ok(0)
                                    }
                                }
                            }),
                        ),
                ),
        ))
}

fn register_aliases(
    load: &mut Load<ClaimCorePlugin, soulshale_plugin::Concurrent>,
    include_short: bool,
) -> Result<()> {
    type Cmd = Command<ClaimCorePlugin, soulshale_plugin::Concurrent>;
    let mut trust_aliases = vec![
        ("trust", TrustLevel::Builder),
        ("at", TrustLevel::Accessor),
        ("mt", TrustLevel::Manager),
    ];
    if include_short {
        trust_aliases.push(("ct", TrustLevel::Container));
        trust_aliases.push(("pt", TrustLevel::Manager));
    }
    for (alias, lvl) in trust_aliases {
        load.command(
            Cmd::literal(alias).requires(PERM_USE).then(
                Cmd::argument("target", ArgType::Word).executes(move |plugin, _ctx, inv| {
                    let Some(p) = player_sender(inv, &plugin.state)? else {
                        return Ok(0);
                    };
                    grant_trust(&plugin.state, p, inv.string("target").unwrap_or(""), lvl, inv)
                }),
            ),
        )?;
    }

    load.command(
        Cmd::literal("untrust").requires(PERM_USE).then(
            Cmd::argument("target", ArgType::Word).executes(|plugin, _ctx, inv| {
                let Some(p) = player_sender(inv, &plugin.state)? else {
                    return Ok(0);
                };
                revoke_trust(&plugin.state, p, inv.string("target").unwrap_or(""), inv)
            }),
        ),
    )?;

    load.command(Cmd::literal("abandonclaim").requires(PERM_USE).executes(|plugin, _ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        abandon_current(&plugin.state, p, inv)
    }))?;
    load.command(Cmd::literal("claimslist").requires(PERM_USE).executes(|plugin, ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        plugin.gui.open_claim_list(&plugin.state, ctx, p, 0)?;
        Ok(1)
    }))?;
    load.command(Cmd::literal("claimshop").requires(PERM_SHOP).executes(|plugin, ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        plugin.gui.open_shop(&plugin.state, ctx, p)?;
        Ok(1)
    }))?;
    load.command(Cmd::literal("claimhistory").requires(PERM_SHOP).executes(|plugin, ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        plugin.gui.open_shop_history(&plugin.state, ctx, p)?;
        Ok(1)
    }))?;
    load.command(Cmd::literal("claimflags").requires(PERM_USE).executes(|plugin, ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        let scope = current_claim(p, &plugin.state)
            .map(|c| FlagScope::Claim(c.id))
            .unwrap_or(FlagScope::Server);
        plugin.gui.open_flags(&plugin.state, ctx, p, scope, None, None, 0)?;
        Ok(1)
    }))?;
    load.command(Cmd::literal("claimhelp").requires(PERM_USE).executes(|plugin, ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        plugin.gui.open_hub(&plugin.state, ctx, p)?;
        Ok(1)
    }))?;
    load.command(Cmd::literal("claimtp").requires(PERM_USE).then(
        Cmd::argument("id", ArgType::Integer { min: Some(1), max: None }).executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            teleport_to_claim(&plugin.state, p, inv.int("id").unwrap_or(0), inv)
        }),
    ))?;
    load.command(Cmd::literal("setclaimspawn").requires(PERM_USE).executes(|plugin, _ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        set_claim_spawn(&plugin.state, p, inv)
    }))?;
    load.command(Cmd::literal("claimname").requires(PERM_USE).then(
        Cmd::argument("name", ArgType::GreedyString).executes(|plugin, _ctx, inv| {
            let Some(p) = player_sender(inv, &plugin.state)? else {
                return Ok(0);
            };
            let Some(c) = current_claim(p, &plugin.state) else {
                inv.reply(&Text::mini(&plugin.state.tr_raw("common.not_in_claim")))?;
                return Ok(0);
            };
            let is_admin = Player::new(p).has_permission(PERM_ADMIN).unwrap_or(false);
            if !plugin.state.can_manage_claim(p, &c, is_admin) {
                inv.reply(&Text::mini(&plugin.state.tr_raw("common.no_permission")))?;
                return Ok(0);
            }
            let raw = inv.string("name").unwrap_or("").trim().to_owned();
            let pu = ClaimCoreState::uuid_str(p);
            let pn = Player::new(p).name().unwrap_or_default();
            let _ = plugin.state.mutate_claim(c.id, Some(&pu), &pn, "rename", &raw, |cl| {
                cl.name = (!raw.is_empty()).then(|| raw.clone());
            });
            inv.reply(&Text::mini(&plugin.state.tr("claims.renamed", &[("id", &c.id.to_string()), ("name", &raw)])))?;
            Ok(1)
        }),
    ))?;
    load.command(Cmd::literal("claimlog").requires(PERM_USE).executes(|plugin, _ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        show_claim_log(&plugin.state, p, inv)
    }))?;
    load.command(Cmd::literal("transferblocks").requires(PERM_USE).then(
        Cmd::argument("target", ArgType::Word).then(
            Cmd::argument("amount", ArgType::Integer { min: Some(1), max: None }).executes(
                |plugin, _ctx, inv| {
                    let Some(p) = player_sender(inv, &plugin.state)? else {
                        return Ok(0);
                    };
                    transfer_blocks(&plugin.state, p, inv.string("target").unwrap_or(""), inv.int("amount").unwrap_or(0), inv)
                },
            ),
        ),
    ))?;
    load.command(Cmd::literal("trapped").requires(PERM_USE).executes(|plugin, _ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        run_trapped(&plugin.state, p, inv)
    }))?;
    load.command(Cmd::literal("unlockdrops").requires(PERM_USE).executes(|plugin, _ctx, inv| {
        let Some(p) = player_sender(inv, &plugin.state)? else {
            return Ok(0);
        };
        let n = plugin.state.unlock_drops(p);
        inv.reply(&Text::mini(&plugin.state.tr("claims.unlockdrops_ok", &[("count", &n.to_string())])))?;
        Ok(1)
    }))?;
    Ok(())
}

// --- Shared command helpers ---

fn player_sender(inv: &soulshale_plugin::Invocation<'_>, st: &ClaimCoreState) -> Result<Option<Uuid>> {
    if let Sender::Player(p) = inv.sender() {
        Ok(Some(p))
    } else {
        inv.reply(&Text::mini(&st.tr_raw("common.player_only")))?;
        Ok(None)
    }
}

fn current_claim(player: Uuid, st: &ClaimCoreState) -> Option<Arc<crate::model::Claim>> {
    let loc = Player::new(player).position().ok()?;
    let world = st.world_name(loc.world);
    let idx = st.index();
    idx.claim_at(
        &world,
        loc.pos.x.floor() as i32,
        loc.pos.y.floor() as i32,
        loc.pos.z.floor() as i32,
    )
    .cloned()
}

pub fn resolve_player_uuid(st: &ClaimCoreState, input: &str) -> Option<(String, String)> {
    let t = input.trim();
    if t.eq_ignore_ascii_case("public") {
        return Some(("public".to_owned(), "public".to_owned()));
    }
    if t.starts_with("group:") || t.starts_with("perm:") {
        return Some((t.to_ascii_lowercase(), t.to_owned()));
    }
    if let Ok(u) = uuid::Uuid::parse_str(t) {
        return Some((u.hyphenated().to_string(), t.to_owned()));
    }
    if let Ok(online) = Player::find(t) {
        let name = online.name().unwrap_or_else(|_| t.to_owned());
        return Some((ClaimCoreState::uuid_str(online.uuid()), name));
    }
    st.storage.find_player_by_name(t).ok().flatten()
}

fn create_auto_claim(
    st: &ClaimCoreState,
    player: Uuid,
    size: i32,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Ok(loc) = Player::new(player).position() else {
        return Ok(0);
    };
    let world = st.world_name(loc.world);
    let cx = loc.pos.x.floor() as i32;
    let cz = loc.pos.z.floor() as i32;
    let half = size / 2;
    let bounds = ClaimBounds::rect_2d(cx - half, cz - half, cx - half + size - 1, cz - half + size - 1);
    let pname = Player::new(player).name().unwrap_or_default();
    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
    match st.create_claim(Some((player, &pname)), &world, None, ClaimType::Basic, bounds, None, is_admin) {
        Ok(c) => {
            inv.reply(&Text::mini(&st.tr(
                "claims.created",
                &[
                    ("id", &c.id.to_string()),
                    ("size", &c.bounds.size_label()),
                    ("cost", &c.bounds.area_2d().to_string()),
                ],
            )))?;
            super::visualize_claim(st, player, &c, loc.pos.y.floor() as i32);
            Ok(1)
        }
        Err(e) => {
            inv.reply(&Text::legacy(&format!("&c{e}")))?;
            Ok(0)
        }
    }
}

fn give_claim_tool(
    st: &ClaimCoreState,
    ctx: &Ctx<'_>,
    player: Uuid,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let cfg = st.config.read().tools.clone();
    if let Some(wait) = st.check_cooldown(player, "tool", cfg.tool_cooldown_secs) {
        inv.reply(&Text::legacy(&format!("&eCooldown: {wait}s")))?;
        return Ok(0);
    }
    if let Ok(stack) = ItemStack::of(&cfg.create_tool_item, 1) {
        let _ = ctx.player(player).give(&stack);
    }
    if let Ok(stick) = ItemStack::of(&cfg.inspect_tool_item, 1) {
        let _ = ctx.player(player).give(&stick);
    }
    inv.reply(&Text::mini(&st.tr("claims.tool_given", &[("tool", &cfg.create_tool_item)])))?;
    Ok(1)
}

fn grant_trust(
    st: &ClaimCoreState,
    player: Uuid,
    target: &str,
    level: TrustLevel,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Some(c) = current_claim(player, st) else {
        inv.reply(&Text::mini(&st.tr_raw("common.not_in_claim")))?;
        return Ok(0);
    };
    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
    if !st.can_manage_claim(player, &c, is_admin) {
        inv.reply(&Text::mini(&st.tr_raw("common.no_permission")))?;
        return Ok(0);
    }
    let Some((tu, tn)) = resolve_player_uuid(st, target) else {
        inv.reply(&Text::mini(&st.tr("common.player_not_found", &[("name", target)])))?;
        return Ok(0);
    };
    let pu = ClaimCoreState::uuid_str(player);
    let pn = Player::new(player).name().unwrap_or_default();
    let _ = st.mutate_claim(c.id, Some(&pu), &pn, "trust", &format!("{tn}={}", level.as_str()), |cl| {
        cl.denied.remove(&tu);
        cl.trusts.insert(tu.clone(), level);
    });
    inv.reply(&Text::mini(&st.tr(
        "claims.trusted",
        &[("level", level.as_str()), ("target", &tn), ("id", &c.id.to_string())],
    )))?;
    Ok(1)
}

fn revoke_trust(
    st: &ClaimCoreState,
    player: Uuid,
    target: &str,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Some(c) = current_claim(player, st) else {
        inv.reply(&Text::mini(&st.tr_raw("common.not_in_claim")))?;
        return Ok(0);
    };
    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
    if !st.can_manage_claim(player, &c, is_admin) {
        inv.reply(&Text::mini(&st.tr_raw("common.no_permission")))?;
        return Ok(0);
    }
    let (tu, tn) = resolve_player_uuid(st, target)
        .unwrap_or_else(|| (target.to_ascii_lowercase(), target.to_owned()));
    let pu = ClaimCoreState::uuid_str(player);
    let pn = Player::new(player).name().unwrap_or_default();
    let _ = st.mutate_claim(c.id, Some(&pu), &pn, "untrust", &tn, |cl| {
        cl.trusts.remove(&tu);
        cl.denied.remove(&tu);
    });
    inv.reply(&Text::mini(&st.tr(
        "claims.untrusted",
        &[("target", &tn), ("id", &c.id.to_string())],
    )))?;
    Ok(1)
}

fn deny_player(
    st: &ClaimCoreState,
    player: Uuid,
    target: &str,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Some(c) = current_claim(player, st) else {
        inv.reply(&Text::mini(&st.tr_raw("common.not_in_claim")))?;
        return Ok(0);
    };
    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
    if !st.can_manage_claim(player, &c, is_admin) {
        inv.reply(&Text::mini(&st.tr_raw("common.no_permission")))?;
        return Ok(0);
    }
    let Some((tu, tn)) = resolve_player_uuid(st, target) else {
        inv.reply(&Text::mini(&st.tr("common.player_not_found", &[("name", target)])))?;
        return Ok(0);
    };
    let pu = ClaimCoreState::uuid_str(player);
    let pn = Player::new(player).name().unwrap_or_default();
    let _ = st.mutate_claim(c.id, Some(&pu), &pn, "deny", &tn, |cl| {
        cl.trusts.remove(&tu);
        cl.denied.insert(tu.clone());
    });
    inv.reply(&Text::mini(&st.tr(
        "claims.denied_player",
        &[("target", &tn), ("id", &c.id.to_string())],
    )))?;
    Ok(1)
}

fn abandon_current(
    st: &ClaimCoreState,
    player: Uuid,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Some(c) = current_claim(player, st) else {
        inv.reply(&Text::mini(&st.tr_raw("common.not_in_claim")))?;
        return Ok(0);
    };
    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
    let pu = ClaimCoreState::uuid_str(player);
    if !is_admin && !c.is_owner(&pu) {
        inv.reply(&Text::mini(&st.tr_raw("common.no_permission")))?;
        return Ok(0);
    }
    let pn = Player::new(player).name().unwrap_or_default();
    let refund = st.delete_claim(c.id, Some(&pu), &pn).unwrap_or(0);
    inv.reply(&Text::mini(&st.tr(
        "claims.deleted",
        &[("id", &c.id.to_string()), ("refund", &refund.to_string())],
    )))?;
    Ok(1)
}

fn set_claim_spawn(
    st: &ClaimCoreState,
    player: Uuid,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Ok(loc) = Player::new(player).position() else {
        return Ok(0);
    };
    let world = st.world_name(loc.world);
    let idx = st.index();
    let Some(c) = idx.claim_at(
        &world,
        loc.pos.x.floor() as i32,
        loc.pos.y.floor() as i32,
        loc.pos.z.floor() as i32,
    ) else {
        inv.reply(&Text::mini(&st.tr_raw("common.not_in_claim")))?;
        return Ok(0);
    };
    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
    if !st.can_manage_claim(player, c, is_admin) {
        inv.reply(&Text::mini(&st.tr_raw("common.no_permission")))?;
        return Ok(0);
    }
    let pu = ClaimCoreState::uuid_str(player);
    let pn = Player::new(player).name().unwrap_or_default();
    let _ = st.mutate_claim(c.id, Some(&pu), &pn, "setspawn", "", |cl| {
        cl.spawn = Some(ClaimSpawn {
            x: loc.pos.x,
            y: loc.pos.y,
            z: loc.pos.z,
            yaw: loc.yaw,
            pitch: loc.pitch,
        });
    });
    inv.reply(&Text::mini(&st.tr("claims.spawn_set", &[("id", &c.id.to_string())])))?;
    Ok(1)
}

pub fn teleport_to_claim(
    st: &Arc<ClaimCoreState>,
    player: Uuid,
    id: i64,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let idx = st.index();
    let Some(c) = idx.claims.get(&id).cloned() else {
        inv.reply(&Text::mini(&st.tr("common.claim_not_found", &[("id", &id.to_string())])))?;
        return Ok(0);
    };
    let cfg = st.config.read().claims.clone();
    if let Some(wait) = st.check_cooldown(player, "claimtp", cfg.claim_tp_cooldown_secs) {
        inv.reply(&Text::legacy(&format!("&eCooldown: {wait}s")))?;
        return Ok(0);
    }
    let Ok(world) = World::find(&c.world) else {
        inv.reply(&Text::legacy("&cTarget world is not loaded."))?;
        return Ok(0);
    };
    let (tx, ty, tz, yaw, pitch) = if let Some(ref sp) = c.spawn {
        (sp.x, sp.y, sp.z, sp.yaw, sp.pitch)
    } else {
        let (cx, cz) = c.bounds.center_xz();
        let y = if c.bounds.is_3d() {
            f64::from(c.bounds.min_y() + 1)
        } else {
            80.0
        };
        (cx, y, cz, 0.0, 0.0)
    };
    let loc = Location {
        world: world.0,
        pos: Vec3 { x: tx, y: ty, z: tz },
        yaw,
        pitch,
    };
    let _ = Player::new(player).move_to(&loc);
    inv.reply(&Text::mini(&st.tr(
        "claims.teleported",
        &[("id", &id.to_string()), ("name", &c.display_name())],
    )))?;
    Ok(1)
}

fn transfer_current_claim(
    st: &ClaimCoreState,
    player: Uuid,
    target: &str,
    confirmed: bool,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Some(c) = current_claim(player, st) else {
        inv.reply(&Text::mini(&st.tr_raw("common.not_in_claim")))?;
        return Ok(0);
    };
    let pu = ClaimCoreState::uuid_str(player);
    let is_admin = Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);
    if !is_admin && !c.is_owner(&pu) {
        inv.reply(&Text::mini(&st.tr_raw("common.no_permission")))?;
        return Ok(0);
    }
    let Some((tu, tn)) = resolve_player_uuid(st, target) else {
        inv.reply(&Text::mini(&st.tr("common.player_not_found", &[("name", target)])))?;
        return Ok(0);
    };
    let secs = st.config.read().claims.transfer_claim_confirm_secs;
    if !confirmed {
        st.pending_confirms.insert(
            player.to_u128(),
            PendingConfirm {
                kind: ConfirmKind::TransferClaim {
                    claim_id: c.id,
                    to_uuid: tu,
                    to_name: tn,
                },
                expires_at_ms: Utc::now().timestamp_millis() + (secs as i64) * 1000,
            },
        );
        inv.reply(&Text::mini(&st.tr_raw("common.confirm_required")))?;
        return Ok(0);
    }
    let pn = Player::new(player).name().unwrap_or_default();
    let _ = st.mutate_claim(c.id, Some(&pu), &pn, "transfer", &format!("to {tn}"), |cl| {
        cl.owner_uuid = Some(tu.clone());
        cl.owner_name = tn.clone();
    });
    inv.reply(&Text::mini(&st.tr(
        "claims.transferred",
        &[("id", &c.id.to_string()), ("target", &tn)],
    )))?;
    Ok(1)
}

fn transfer_blocks(
    st: &ClaimCoreState,
    player: Uuid,
    target: &str,
    amount: i64,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Some((tu, tn)) = resolve_player_uuid(st, target) else {
        inv.reply(&Text::mini(&st.tr("common.player_not_found", &[("name", target)])))?;
        return Ok(0);
    };
    let pu = ClaimCoreState::uuid_str(player);
    let used = st.used_blocks(&pu);
    let init = st.config.read().claims.initial_blocks;
    match st.storage.transfer_blocks_atomic(&pu, &tu, amount, used, init) {
        Ok(_) => {
            st.player_accounts.remove(&player.to_u128());
            let _ = st.storage.record_shop_tx(&pu, &Player::new(player).name().unwrap_or_default(), "transfer_out", amount, "blocks", 0.0, st.config.read().economy.shop_history_max_entries);
            inv.reply(&Text::mini(&st.tr(
                "claims.transfer_blocks_ok",
                &[("amount", &amount.to_string()), ("target", &tn)],
            )))?;
            Ok(1)
        }
        Err(e) => {
            inv.reply(&Text::legacy(&format!("&c{e}")))?;
            Ok(0)
        }
    }
}

fn adjust_bonus_blocks(
    st: &ClaimCoreState,
    target: &str,
    delta: i64,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Some((tu, tn)) = resolve_player_uuid(st, target) else {
        inv.reply(&Text::mini(&st.tr("common.player_not_found", &[("name", target)])))?;
        return Ok(0);
    };
    let init = st.config.read().claims.initial_blocks;
    let mut acc = st
        .storage
        .load_player(&tu)
        .ok()
        .flatten()
        .unwrap_or_else(|| crate::model::PlayerClaimAccount::new(tu.clone(), tn.clone(), init, Utc::now().timestamp_millis(), "vi"));
    acc.bonus_blocks = acc.bonus_blocks.saturating_add(delta);
    let _ = st.storage.save_player(&acc);
    if let Ok(u) = uuid::Uuid::parse_str(&tu) {
        st.player_accounts.remove(&u.as_u128());
    }
    inv.reply(&Text::legacy(&format!("&aUpdated bonus blocks for {tn}: {}", acc.bonus_blocks)))?;
    Ok(1)
}

fn show_claim_log(
    st: &ClaimCoreState,
    player: Uuid,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Some(c) = current_claim(player, st) else {
        inv.reply(&Text::mini(&st.tr_raw("common.not_in_claim")))?;
        return Ok(0);
    };
    let rows = st.storage.query_logs_by_claim(c.id, 10).unwrap_or_default();
    let mut out = format!("<gold>ClaimLog #{}</gold> ({} entries)", c.id, rows.len());
    for r in rows {
        out.push('\n');
        out.push_str(&format_log_entry(&r));
    }
    inv.reply(&Text::mini(&out))?;
    Ok(1)
}

fn run_trapped(
    st: &ClaimCoreState,
    player: Uuid,
    inv: &soulshale_plugin::Invocation<'_>,
) -> Result<i32> {
    let Some(c) = current_claim(player, st) else {
        inv.reply(&Text::mini(&st.tr_raw("claims.trapped_denied")))?;
        return Ok(0);
    };
    if st.has_trust(player, &c, TrustLevel::Builder) || crate::compat::is_in_combat(player) {
        inv.reply(&Text::mini(&st.tr_raw("claims.trapped_denied")))?;
        return Ok(0);
    }
    if let Some(wait) = st.check_cooldown(player, "trapped", st.config.read().claims.trapped_cooldown_secs) {
        inv.reply(&Text::legacy(&format!("&eCooldown: {wait}s")))?;
        return Ok(0);
    }
    let bb = c.bounds.bounding_box();
    let Ok(w) = World::find(&c.world) else {
        return Ok(0);
    };
    let y = Player::new(player).position().map(|l| l.pos.y).unwrap_or(70.0);
    let _ = Player::new(player).move_to(&Location {
        world: w.0,
        pos: Vec3 {
            x: f64::from(bb.max_x) + 2.5,
            y,
            z: f64::from(bb.max_z) + 2.5,
        },
        yaw: 0.0,
        pitch: 0.0,
    });
    inv.reply(&Text::mini(&st.tr_raw("claims.trapped_ok")))?;
    Ok(1)
}
