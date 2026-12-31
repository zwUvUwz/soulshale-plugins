//! Commands and permissions for `wildrtp` (1:1 BetterRTP parity):
//! - `/rtp` (aliases `/betterrtp`, `/wild`)
//!   - bare self-RTP
//!   - `player <target> [world] [biome]`
//!   - `world <world> [biome]`
//!   - `biome <biome>`
//!   - `location <name>`
//!   - `info [worlds|world|particles|shapes|potion_effects]`
//!   - `reload`
//!   - `version`
//!   - `help`
//!   - `edit <default|customworld|world|override|world_type|blacklistedblocks> ...`
//!   - `test`
//!   - `settings`

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};
use uuid::Uuid as StdUuid;

use crate::WildRtp;
use crate::config::{BetterRtpBundle, RtpShape, RtpWorldType};
use crate::engine::{RtpRequest, start_rtp_detached, test_effects, world_name};
use crate::error::WildRtpError;
use crate::placeholders::format_price;

/// Base `/rtp` permission.
pub const PERM_USE: &str = "wildrtp.use";
/// Wildcard world RTP permission.
pub const PERM_WORLD_ALL: &str = "wildrtp.world.*";
/// Bypass cooldown timer.
pub const PERM_BYPASS_COOLDOWN: &str = "wildrtp.bypass.cooldown";
/// Bypass warmup delay timer.
pub const PERM_BYPASS_DELAY: &str = "wildrtp.bypass.delay";
/// Bypass economy cost.
pub const PERM_BYPASS_ECONOMY: &str = "wildrtp.bypass.economy";
/// Legacy BetterRTP economy bypass alias from `economy.yml`.
pub const PERM_ECO_BYPASS: &str = "wildrtp.eco.bypass";
/// Bypass hunger consumption.
pub const PERM_BYPASS_HUNGER: &str = "wildrtp.bypass.hunger";
/// Bypass same-world location restriction.
pub const PERM_BYPASS_LOCATION: &str = "wildrtp.bypass.location";
/// Reload configuration.
pub const PERM_RELOAD: &str = "wildrtp.reload";
/// RTP other players.
pub const PERM_PLAYER: &str = "wildrtp.player";
/// View `/rtp info`.
pub const PERM_INFO: &str = "wildrtp.info";
/// Administrative wildcard permission.
pub const PERM_ADMIN: &str = "wildrtp.admin";
/// Edit settings via `/rtp edit`.
pub const PERM_EDIT: &str = "wildrtp.edit";
/// Test effects via `/rtp test`.
pub const PERM_TEST: &str = "wildrtp.test";
/// View/manage `/rtp settings`.
pub const PERM_SETTINGS: &str = "wildrtp.settings";
/// Use `/rtp biome`.
pub const PERM_BIOME: &str = "wildrtp.biome";
/// Use `/rtp world`.
pub const PERM_WORLD: &str = "wildrtp.world";
/// Use `/rtp location`.
pub const PERM_LOCATION: &str = "wildrtp.location";
/// View `/rtp version`.
pub const PERM_VERSION: &str = "wildrtp.version";
/// View `/rtp help`.
pub const PERM_HELP: &str = "wildrtp.help";

/// All permission nodes registered with the Soulshale host.
pub const ALL_PERMISSIONS: [(&str, PermissionDefault); 19] = [
    (PERM_USE, PermissionDefault::True),
    (PERM_WORLD_ALL, PermissionDefault::True),
    (PERM_BYPASS_COOLDOWN, PermissionDefault::Op),
    (PERM_BYPASS_DELAY, PermissionDefault::Op),
    (PERM_BYPASS_ECONOMY, PermissionDefault::Op),
    (PERM_ECO_BYPASS, PermissionDefault::Op),
    (PERM_BYPASS_HUNGER, PermissionDefault::Op),
    (PERM_BYPASS_LOCATION, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
    (PERM_PLAYER, PermissionDefault::Op),
    (PERM_INFO, PermissionDefault::Op),
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_EDIT, PermissionDefault::Op),
    (PERM_TEST, PermissionDefault::Op),
    (PERM_SETTINGS, PermissionDefault::Op),
    (PERM_BIOME, PermissionDefault::True),
    (PERM_WORLD, PermissionDefault::True),
    (PERM_LOCATION, PermissionDefault::True),
    (PERM_VERSION, PermissionDefault::True),
];

/// Registers all `betterrtp.*` permission nodes with the Soulshale host.
pub fn register_permissions(load: &mut Load<WildRtp, soulshale_plugin::Concurrent>) -> Result<()> {
    for (node, default) in ALL_PERMISSIONS {
        load.permission(node, default)?;
    }
    load.permission(PERM_HELP, PermissionDefault::True)?;
    Ok(())
}

/// Registers `/wrtp`, `/wildrtp`, `/rtp`, `/wild`, `/randomtp`, and `/wildtp` command trees.
pub fn register_commands(load: &mut Load<WildRtp, soulshale_plugin::Concurrent>) -> Result<()> {
    type Cmd = Command<WildRtp, soulshale_plugin::Concurrent>;

    // Register /wrtp, /wildrtp, /rtp, /wild, /randomtp, /wildtp (removed legacy betterrtp/brtp aliases).
    for root_alias in ["wrtp", "wildrtp", "rtp", "wild", "randomtp", "wildtp"] {
        let tree = Cmd::literal(root_alias)
            .executes(|plugin, _ctx, inv| handle_self_rtp(plugin, inv, None, Vec::new(), None))
            .then(
                Cmd::literal("help")
                    .executes(|plugin, _ctx, inv| handle_help(plugin, inv, root_alias)),
            )
            .then(
                Cmd::literal("version")
                    .executes(|plugin, _ctx, inv| handle_version(plugin, inv)),
            )
            .then(
                Cmd::literal("reload")
                    .executes(|plugin, _ctx, inv| handle_reload(plugin, inv)),
            )
            .then(
                Cmd::literal("test")
                    .executes(|plugin, _ctx, inv| handle_test(plugin, inv)),
            )
            .then(
                Cmd::literal("settings")
                    .executes(|plugin, _ctx, inv| handle_settings(plugin, inv)),
            )
            .then(
                Cmd::literal("info")
                    .executes(|plugin, _ctx, inv| handle_info(plugin, inv, "worlds"))
                    .then(
                        Cmd::argument("topic", ArgType::Word)
                            .suggests(|_plugin, _ctx, _req| {
                                Ok(vec![
                                    "worlds".to_owned(),
                                    "particles".to_owned(),
                                    "shapes".to_owned(),
                                    "potion_effects".to_owned(),
                                ])
                            })
                            .executes(|plugin, _ctx, inv| {
                                let topic = inv.string("topic").unwrap_or("worlds");
                                handle_info(plugin, inv, topic)
                            }),
                    ),
            )
            .then(
                Cmd::literal("world")
                    .executes(move |plugin, _ctx, inv| {
                        let rt = plugin.runtime();
                        inv.reply(&rt.locale.prefixed_text("Usage.World", &[("command", root_alias)]))?;
                        Ok(0)
                    })
                    .then(
                        Cmd::argument("world", ArgType::Word)
                            .suggests(|_plugin, _ctx, _req| {
                                Ok(World::all()
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(world_name)
                                    .collect())
                            })
                            .executes(|plugin, _ctx, inv| {
                                let w = inv.string("world").map(str::to_owned);
                                handle_self_rtp(plugin, inv, w, Vec::new(), None)
                            })
                            .then(
                                Cmd::argument("biome", ArgType::GreedyString).executes(
                                    |plugin, _ctx, inv| {
                                        let w = inv.string("world").map(str::to_owned);
                                        let biomes = parse_biome_list(inv.string("biome").unwrap_or_default());
                                        handle_self_rtp(plugin, inv, w, biomes, None)
                                    },
                                ),
                            ),
                    ),
            )
            .then(
                Cmd::literal("biome")
                    .executes(move |plugin, _ctx, inv| {
                        let rt = plugin.runtime();
                        inv.reply(&rt.locale.prefixed_text("Usage.Biome", &[("command", root_alias)]))?;
                        Ok(0)
                    })
                    .then(
                        Cmd::argument("biome", ArgType::GreedyString).executes(
                            |plugin, _ctx, inv| {
                                let biomes = parse_biome_list(inv.string("biome").unwrap_or_default());
                                handle_self_rtp(plugin, inv, None, biomes, None)
                            },
                        ),
                    ),
            )
            .then(
                Cmd::literal("location")
                    .executes(move |plugin, _ctx, inv| {
                        let rt = plugin.runtime();
                        inv.reply(&rt.locale.prefixed_text("Usage.Location", &[("command", root_alias)]))?;
                        Ok(0)
                    })
                    .then(
                        Cmd::argument("name", ArgType::Word)
                            .suggests(|plugin, _ctx, _req| {
                                let rt = plugin.runtime();
                                Ok(rt
                                    .bundle
                                    .locations
                                    .locations
                                    .values()
                                    .map(|l| l.name.clone())
                                    .collect())
                            })
                            .executes(|plugin, _ctx, inv| {
                                let loc = inv.string("name").map(str::to_owned);
                                handle_self_rtp(plugin, inv, None, Vec::new(), loc)
                            }),
                    ),
            )
            .then(
                Cmd::literal("player")
                    .executes(move |plugin, _ctx, inv| {
                        let rt = plugin.runtime();
                        inv.reply(&rt.locale.prefixed_text("Usage.Player", &[("command", root_alias)]))?;
                        Ok(0)
                    })
                    .then(
                        Cmd::argument("target", ArgType::Word)
                            .suggests(|_plugin, _ctx, _req| {
                                Ok(Player::online()
                                    .unwrap_or_default()
                                    .into_iter()
                                    .filter_map(|p| p.name().ok())
                                    .collect())
                            })
                            .executes(|plugin, _ctx, inv| {
                                let target = inv.string("target").unwrap_or_default();
                                handle_player_rtp(plugin, inv, target, None, Vec::new())
                            })
                            .then(
                                Cmd::argument("world", ArgType::Word)
                                    .executes(|plugin, _ctx, inv| {
                                        let target = inv.string("target").unwrap_or_default();
                                        let w = inv.string("world").map(str::to_owned);
                                        handle_player_rtp(plugin, inv, target, w, Vec::new())
                                    })
                                    .then(
                                        Cmd::argument("biome", ArgType::GreedyString).executes(
                                            |plugin, _ctx, inv| {
                                                let target = inv.string("target").unwrap_or_default();
                                                let w = inv.string("world").map(str::to_owned);
                                                let biomes = parse_biome_list(
                                                    inv.string("biome").unwrap_or_default(),
                                                );
                                                handle_player_rtp(plugin, inv, target, w, biomes)
                                            },
                                        ),
                                    ),
                            ),
                    ),
            )
            .then(
                Cmd::literal("gui")
                    .executes(|plugin, _ctx, inv| handle_gui(plugin, inv)),
            )
            .then(
                Cmd::literal("menu")
                    .executes(|plugin, _ctx, inv| handle_gui(plugin, inv)),
            )
            .then(
                Cmd::literal("back")
                    .executes(|plugin, _ctx, inv| handle_back(plugin, inv, false))
                    .then(
                        Cmd::literal("cancel")
                            .executes(|plugin, _ctx, inv| handle_back(plugin, inv, true)),
                    ),
            )
            .then(
                Cmd::literal("party")
                    .executes(move |plugin, _ctx, inv| handle_party(plugin, inv, root_alias, "list"))
                    .then(
                        Cmd::argument("args", ArgType::GreedyString).executes(
                            move |plugin, _ctx, inv| {
                                let raw = inv.string("args").unwrap_or_default();
                                handle_party(plugin, inv, root_alias, raw)
                            },
                        ),
                    ),
            )
            .then(
                Cmd::literal("edit")
                    .executes(move |plugin, _ctx, inv| {
                        let rt = plugin.runtime();
                        inv.reply(&rt.locale.prefixed_text("Usage.Edit.Base", &[("command", root_alias)]))?;
                        Ok(0)
                    })
                    .then(
                        Cmd::argument("args", ArgType::GreedyString).executes(
                            move |plugin, _ctx, inv| {
                                let raw = inv.string("args").unwrap_or_default();
                                handle_edit(plugin, inv, root_alias, raw)
                            },
                        ),
                    ),
            );

        load.command(tree)?;
    }

    Ok(())
}

fn sender_has_perm(inv: &Invocation<'_>, perm: &str) -> bool {
    match inv.sender() {
        Sender::Player(raw) => {
            let p = Player::new(raw);
            p.has_permission(PERM_ADMIN).unwrap_or(false)
                || p.has_permission(perm).unwrap_or(false)
        }
        Sender::Console => true,
        _ => false,
    }
}

fn handle_gui(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm_or_deny(plugin, inv, PERM_USE)? {
        return Ok(0);
    }
    let Sender::Player(raw) = inv.sender() else {
        inv.reply(&Text::legacy("§cOnly online players can open /rtp gui."))?;
        return Ok(0);
    };
    plugin.gui().open(plugin, raw)?;
    Ok(1)
}

fn handle_back(plugin: &WildRtp, inv: &Invocation<'_>, cancel_only: bool) -> Result<i32> {
    let Sender::Player(raw) = inv.sender() else {
        inv.reply(&Text::legacy("§cOnly online players can use /rtp back."))?;
        return Ok(0);
    };
    let uuid = crate::addons::std_uuid(raw);
    if cancel_only {
        if plugin.addons().flashback().take(uuid).is_some() {
            inv.reply(&Text::legacy("§eĐã hủy đếm ngược Flashback. Bạn sẽ ở lại vị trí hiện tại."))?;
            return Ok(1);
        }
        inv.reply(&Text::legacy("§7Bạn không có Flashback đang chạy."))?;
        return Ok(0);
    }
    Ok(i32::from(crate::addons::commands::execute_flashback_return(plugin, raw)))
}

fn handle_party(
    plugin: &WildRtp,
    inv: &Invocation<'_>,
    alias: &str,
    raw_args: &str,
) -> Result<i32> {
    let Sender::Player(raw) = inv.sender() else {
        inv.reply(&Text::legacy("§cOnly online players can use /rtp party."))?;
        return Ok(0);
    };
    let uuid = crate::addons::std_uuid(raw);
    let now_ms = crate::addons::now_epoch_ms();
    let mut parts = raw_args.split_whitespace();
    let sub = parts.next().unwrap_or("list").to_ascii_lowercase();
    let addons = plugin.addons();
    if !addons.runtime().config.parties.enabled {
        inv.reply(&Text::legacy("§cTính năng Party RTP hiện đang tắt."))?;
        return Ok(0);
    }

    match sub.as_str() {
        "create" => match addons.create_party(uuid) {
            Ok(_) => {
                inv.reply(&Text::legacy(&format!(
                    "§a✔ Đã tạo nhóm RTP! Mời bạn bè bằng §e/{alias} party invite <tên>§a."
                )))?;
                Ok(1)
            }
            Err(_) => {
                inv.reply(&Text::legacy("§cBạn đang ở trong một nhóm RTP rồi."))?;
                Ok(0)
            }
        },
        "invite" => {
            let Some(target_name) = parts.next() else {
                inv.reply(&Text::legacy(&format!("§cDùng: /{alias} party invite <tên>")))?;
                return Ok(0);
            };
            let Ok(target) = Player::find(target_name) else {
                inv.reply(&Text::legacy(&format!("§cKhông tìm thấy người chơi {target_name}.")))?;
                return Ok(0);
            };
            let target_std = crate::addons::std_uuid(target.uuid());
            match addons.invite_to_party(uuid, target_std, now_ms) {
                Ok(()) => {
                    let me = Player::new(raw).name().unwrap_or_else(|_| "Player".to_owned());
                    let _ = target.send(Text::legacy(&format!(
                        "§b★ §e{me} §7mời bạn vào nhóm RTP! Gõ §a/{alias} party accept §7trong 60 giây."
                    )));
                    inv.reply(&Text::legacy(&format!("§a✔ Đã gửi lời mời tới §f{target_name}§a.")))?;
                    Ok(1)
                }
                Err("cannot_invite_self") => {
                    inv.reply(&Text::legacy("§cBạn không thể tự mời chính mình."))?;
                    Ok(0)
                }
                Err("not_leader") => {
                    inv.reply(&Text::legacy("§cChỉ chủ nhóm mới có thể mời thành viên."))?;
                    Ok(0)
                }
                Err(_) => {
                    inv.reply(&Text::legacy("§cNgười chơi này đã ở trong một nhóm RTP khác."))?;
                    Ok(0)
                }
            }
        }
        "accept" | "join" => match addons.accept_party_invite(uuid, now_ms) {
            Ok(party) => {
                let me = Player::new(raw).name().unwrap_or_else(|_| "Player".to_owned());
                let leader_p = Player::new(crate::addons::abi_uuid(party.leader));
                let _ = leader_p.send(Text::legacy(&format!(
                    "§a✔ §e{me} §7đã tham gia nhóm RTP của bạn (§f{}§7 thành viên).",
                    party.members.len() + 1
                )));
                inv.reply(&Text::legacy("§a✔ Đã tham gia nhóm RTP! Bạn sẽ bay cùng chủ nhóm."))?;
                Ok(1)
            }
            Err("no_invite") => {
                inv.reply(&Text::legacy("§7Bạn không có lời mời nhóm RTP nào."))?;
                Ok(0)
            }
            Err("invite_expired") => {
                inv.reply(&Text::legacy("§cLời mời đã hết hạn (60 giây)."))?;
                Ok(0)
            }
            Err(_) => {
                inv.reply(&Text::legacy("§cKhông thể tham gia nhóm (nhóm đã giải tán hoặc bạn đang trong nhóm khác)."))?;
                Ok(0)
            }
        },
        "leave" | "disband" => match addons.leave_party(uuid) {
            Some((true, members)) => {
                for m in members {
                    let _ = Player::new(crate::addons::abi_uuid(m))
                        .send(Text::legacy("§eChủ nhóm đã giải tán nhóm RTP."));
                }
                inv.reply(&Text::legacy("§a✔ Đã giải tán nhóm RTP."))?;
                Ok(1)
            }
            Some((false, leaders)) => {
                let me = Player::new(raw).name().unwrap_or_else(|_| "Player".to_owned());
                for l in leaders {
                    let _ = Player::new(crate::addons::abi_uuid(l))
                        .send(Text::legacy(&format!("§e{me} đã rời nhóm RTP.")));
                }
                inv.reply(&Text::legacy("§a✔ Đã rời nhóm RTP."))?;
                Ok(1)
            }
            None => {
                inv.reply(&Text::legacy("§7Bạn chưa ở trong nhóm RTP nào."))?;
                Ok(0)
            }
        },
        "tp" | "rtp" => {
            if !addons.is_party_leader(uuid) {
                inv.reply(&Text::legacy("§cChỉ chủ nhóm mới có thể kích hoạt Party RTP."))?;
                return Ok(0);
            }
            let target_world = parts.next().map(str::to_owned);
            handle_self_rtp(plugin, inv, target_world, Vec::new(), None)
        }
        _ => {
            if let Some(party) = addons.get_party_for_player(uuid) {
                let leader_name = Player::new(crate::addons::abi_uuid(party.leader))
                    .name()
                    .unwrap_or_else(|_| "Leader".to_owned());
                let member_names: Vec<String> = party
                    .members
                    .iter()
                    .map(|m| {
                        Player::new(crate::addons::abi_uuid(*m))
                            .name()
                            .unwrap_or_else(|_| m.to_string())
                    })
                    .collect();
                inv.reply(&Text::legacy(&format!(
                    "§b★ Nhóm RTP §7| Chủ: §e{leader_name} §7| Thành viên ({}): §f{}",
                    member_names.len(),
                    if member_names.is_empty() {
                        "chưa có".to_owned()
                    } else {
                        member_names.join(", ")
                    }
                )))?;
            } else {
                inv.reply(&Text::legacy(&format!(
                    "§7Chưa có nhóm. Dùng: §e/{alias} party <create|invite|accept|leave|tp|list>"
                )))?;
            }
            Ok(1)
        }
    }
}

fn check_perm_or_deny(plugin: &WildRtp, inv: &Invocation<'_>, perm: &str) -> Result<bool> {
    if sender_has_perm(inv, perm) {
        return Ok(true);
    }
    let rt = plugin.runtime();
    inv.reply(&rt.locale.prefixed_text("Messages.NoPermission.Basic", &[("permission", perm)]))?;
    Ok(false)
}

fn parse_biome_list(raw: &str) -> Vec<String> {
    raw.split([',', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

fn handle_self_rtp(
    plugin: &WildRtp,
    inv: &Invocation<'_>,
    target_world: Option<String>,
    biomes: Vec<String>,
    location_name: Option<String>,
) -> Result<i32> {
    if !check_perm_or_deny(plugin, inv, PERM_USE)? {
        return Ok(0);
    }
    if target_world.is_some() && !check_perm_or_deny(plugin, inv, PERM_WORLD)? {
        return Ok(0);
    }
    if !biomes.is_empty() && !check_perm_or_deny(plugin, inv, PERM_BIOME)? {
        return Ok(0);
    }
    if location_name.is_some() && !check_perm_or_deny(plugin, inv, PERM_LOCATION)? {
        return Ok(0);
    }

    let player = inv.player()?;
    let raw_uuid = player.uuid();
    let uuid = StdUuid::from_bytes(uuid_to_bytes(raw_uuid));
    let rt = plugin.runtime();

    let current_world = player
        .position()
        .ok()
        .map(|p| world_name(World(p.world)))
        .or_else(|| plugin.active().last_known_world(uuid))
        .unwrap_or_else(|| "world".to_owned());

    let effective_world = if let Some(ref loc_name) = location_name {
        let Some(loc_cfg) = rt.bundle.find_location(loc_name) else {
            inv.reply(&rt.locale.prefixed_text("Messages.NoLocations", &[]))?;
            return Ok(0);
        };
        if rt.bundle.locations.require_permission {
            let loc_perm = format!("wildrtp.location.{}", loc_cfg.name.to_ascii_lowercase());
            if !sender_has_perm(inv, &loc_perm) {
                inv.reply(&rt.locale.prefixed_text(
                    "Messages.NoPermission.Basic",
                    &[("permission", &loc_perm)],
                ))?;
                return Ok(0);
            }
        }
        loc_cfg.world.clone()
    } else {
        target_world.clone().unwrap_or_else(|| current_world.clone())
    };
    let resolved_world = rt.bundle.resolve_override_world(&effective_world);
    let world_perm = format!("wildrtp.world.{resolved_world}");

    if !sender_has_perm(inv, PERM_WORLD_ALL) && !sender_has_perm(inv, &world_perm) {
        inv.reply(&rt.locale.prefixed_text(
            "Messages.NoPermission.World",
            &[("world", &resolved_world), ("permission", &world_perm)],
        ))?;
        return Ok(0);
    }

    let bypass_cooldown = sender_has_perm(inv, PERM_BYPASS_COOLDOWN);
    let bypass_delay = sender_has_perm(inv, PERM_BYPASS_DELAY);
    let bypass_cost =
        sender_has_perm(inv, PERM_BYPASS_ECONOMY) || sender_has_perm(inv, PERM_ECO_BYPASS);

    let req = RtpRequest {
        player: uuid,
        target_world,
        biomes,
        location_name,
        bypass_cooldown,
        bypass_delay,
        bypass_cost,
        initiator: None,
        consume_stick_hand: None,
        include_party: true,
    };

    let started = start_rtp_detached(
        plugin.runtime_handle(),
        Arc::clone(plugin.storage()),
        Arc::clone(plugin.active()),
        Arc::clone(plugin.service_state()),
        Arc::clone(plugin.addons()),
        req,
    );
    Ok(i32::from(started))
}

fn handle_player_rtp(
    plugin: &WildRtp,
    inv: &Invocation<'_>,
    target_name: &str,
    target_world: Option<String>,
    biomes: Vec<String>,
) -> Result<i32> {
    if !check_perm_or_deny(plugin, inv, PERM_PLAYER)? {
        return Ok(0);
    }
    let rt = plugin.runtime();
    let Ok(target_player) = Player::find(target_name) else {
        inv.reply(&rt.locale.prefixed_text("Messages.NotOnline", &[("player", target_name)]))?;
        return Ok(0);
    };
    let target_uuid = StdUuid::from_bytes(uuid_to_bytes(target_player.uuid()));
    let initiator = match inv.sender() {
        Sender::Player(raw) => Some(StdUuid::from_bytes(uuid_to_bytes(raw))),
        _ => None,
    };

    let req = RtpRequest {
        player: target_uuid,
        target_world,
        biomes,
        location_name: None,
        bypass_cooldown: true,
        bypass_delay: true,
        bypass_cost: true,
        initiator,
        consume_stick_hand: None,
        include_party: false,
    };
    let started = start_rtp_detached(
        plugin.runtime_handle(),
        Arc::clone(plugin.storage()),
        Arc::clone(plugin.active()),
        Arc::clone(plugin.service_state()),
        Arc::clone(plugin.addons()),
        req,
    );
    Ok(i32::from(started))
}

fn handle_reload(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm_or_deny(plugin, inv, PERM_RELOAD)? {
        return Ok(0);
    }
    let fresh = plugin.reload_runtime();
    inv.reply(&fresh.locale.prefixed_text("Messages.Reload", &[]))?;
    Ok(1)
}

fn handle_version(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm_or_deny(plugin, inv, PERM_VERSION)? {
        return Ok(0);
    }
    let rt = plugin.runtime();
    let line = format!(
        "{}&eWildRtp &fv{} &7(BetterRTP 3.6.13 1:1 Native Rust Replacement)",
        rt.locale.prefix(),
        env!("CARGO_PKG_VERSION")
    );
    inv.reply(&Text::legacy(&line))?;
    Ok(1)
}

fn handle_help(plugin: &WildRtp, inv: &Invocation<'_>, cmd_alias: &str) -> Result<i32> {
    let rt = plugin.runtime();
    inv.reply(&rt.locale.plain_legacy_text("Help.Prefix", &[("command", cmd_alias)]))?;
    for key in [
        "Help.Main",
        "Help.World",
        "Help.Biome",
        "Help.Location",
        "Help.Player",
        "Help.Info",
        "Help.Edit",
        "Help.Settings",
        "Help.Test",
        "Help.Reload",
        "Help.Version",
        "Help.Help",
    ] {
        inv.reply(&rt.locale.plain_legacy_text(key, &[("command", cmd_alias)]))?;
    }
    inv.reply(&Text::legacy(&format!(
        " §7- §e/{cmd_alias} gui §7- Mở menu chọn thế giới/biome/vùng"
    )))?;
    inv.reply(&Text::legacy(&format!(
        " §7- §e/{cmd_alias} back [cancel] §7- Quay về vị trí trước khi RTP (Flashback)"
    )))?;
    inv.reply(&Text::legacy(&format!(
        " §7- §e/{cmd_alias} party <create|invite|accept|leave|tp|list> §7- RTP cả nhóm"
    )))?;
    inv.reply(&Text::legacy(" §7- §e/rtpa <list|info|portals|logger|magicstick|reload> §7- Tiện ích mở rộng"))?;
    Ok(1)
}

fn handle_test(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm_or_deny(plugin, inv, PERM_TEST)? {
        return Ok(0);
    }
    let player = inv.player()?;
    let rt = plugin.runtime();
    test_effects(player, &rt.bundle.effects);
    inv.reply(&Text::legacy(&format!(
        "{}&aTriggered RTP effects preview without teleporting.",
        rt.locale.prefix()
    )))?;
    Ok(1)
}

fn handle_settings(plugin: &WildRtp, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm_or_deny(plugin, inv, PERM_SETTINGS)? {
        return Ok(0);
    }
    let rt = plugin.runtime();
    let m = &rt.bundle.main;
    let e = &rt.bundle.economy;
    let q_total = plugin.storage().queue_count(None).unwrap_or(0);
    let lines = [
        "&e&m-----&6&l WildRtp &8| Settings &e&m-----".to_owned(),
        format!("&7Language: &f{}", rt.locale.language_file()),
        format!(
            "&7Cooldown: &f{} ({}s, per_world={}, lock_after={})",
            m.settings.cooldown.enabled,
            m.settings.cooldown.time_secs,
            m.settings.cooldown.per_world,
            m.settings.cooldown.lock_after
        ),
        format!(
            "&7Delay: &f{} ({}s, cancel_on_move={})",
            m.settings.delay.enabled, m.settings.delay.time_secs, m.settings.delay.cancel_on_move
        ),
        format!(
            "&7Queue: &f{} (queued spots: {}) | MaxAttempts: &f{}",
            m.settings.queue_enabled, q_total, m.settings.max_attempts
        ),
        format!(
            "&7Economy: &f{} (default=${}, hunger={} [{}/20])",
            e.enabled,
            format_price(e.default_price),
            e.hunger_enabled,
            e.hunger_honches
        ),
        format!(
            "&7Default Bounds: &fshape={}, radius={}..{}, center=({}, {}), y={}..{}",
            m.default_world.shape.as_str(),
            m.default_world.min_radius,
            m.default_world.max_radius,
            m.default_world.center_x,
            m.default_world.center_z,
            m.default_world.min_y,
            m.default_world.max_y
        ),
    ];
    for line in &lines {
        inv.reply(&Text::legacy(line))?;
    }
    Ok(1)
}

fn handle_info(plugin: &WildRtp, inv: &Invocation<'_>, topic: &str) -> Result<i32> {
    if !check_perm_or_deny(plugin, inv, PERM_INFO)? {
        return Ok(0);
    }
    let rt = plugin.runtime();
    match topic.to_ascii_lowercase().as_str() {
        "world" | "worlds" => {
            inv.reply(&Text::legacy("&e&m-----&6&l WildRtp &8| Worlds &e&m-----"))?;
            let loaded = World::all().unwrap_or_default();
            for w in loaded {
                let name = world_name(w);
                let enabled = rt.bundle.is_world_enabled(&name);
                let params = rt.bundle.resolve_world_params(&name, &[], None);
                let q = plugin.storage().queue_count(Some(&name)).unwrap_or(0);
                let status = if enabled { "&aEnabled" } else { "&cDisabled" };
                inv.reply(&Text::legacy(&format!(
                    "&7- &e{name} &8[{status}&8] &7type=&f{} &7shape=&f{} &7r=&f{}..{} &7price=&f${} &7queue=&f{q}",
                    params.world_type.as_str(),
                    params.shape.as_str(),
                    params.min_radius,
                    params.max_radius,
                    format_price(params.price),
                )))?;
            }
        }
        "particles" => {
            inv.reply(&Text::legacy(
                "&6Particles: &fEXPLOSION_NORMAL, CRIT, CRIT_MAGIC, PORTAL, VILLAGER_HAPPY, SPELL_WITCH, SMOKE_NORMAL, FLAME, HEART, CLOUD, END_ROD, TOTEM",
            ))?;
        }
        "shapes" => {
            inv.reply(&Text::legacy(
                "&6World Shapes: &fsquare, circle &8| &6Particle Shapes: &fEXPLODE, SCAN, TELEPORT",
            ))?;
        }
        "potion_effects" | "potions" => {
            inv.reply(&Text::legacy(
                "&6Potion Effects: &fBlindness, Invisibility, Speed, Slowness, Resistance, Regeneration, Absorption, Night_Vision, Slow_Falling",
            ))?;
        }
        _ => {
            inv.reply(&rt.locale.prefixed_text("Help.Info", &[("command", "rtp")]))?;
        }
    }
    Ok(1)
}

fn handle_edit(plugin: &WildRtp, inv: &Invocation<'_>, cmd_alias: &str, raw_args: &str) -> Result<i32> {
    if !check_perm_or_deny(plugin, inv, PERM_EDIT)? {
        return Ok(0);
    }
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    let rt = plugin.runtime();
    let mut bundle = rt.bundle.clone();

    match apply_edit_tokens(&mut bundle, &tokens) {
        Ok((edit_type, edit_value)) => {
            if let Err(e) = bundle.save_main_config(&rt.betterrtp_dir) {
                soulshale_plugin::warn!("wildrtp: failed saving edited config.yml: {e}");
            }
            plugin.replace_bundle(bundle);
            inv.reply(&rt.locale.prefixed_text(
                "Messages.Edit.Set",
                &[("type", &edit_type), ("value", &edit_value)],
            ))?;
            Ok(1)
        }
        Err(_) => {
            let usage_key = match tokens.first().copied().unwrap_or_default().to_ascii_lowercase().as_str() {
                "default" => "Usage.Edit.Default",
                "customworld" | "world" => "Usage.Edit.World",
                "world_type" => "Usage.Edit.Worldtype",
                "override" => "Usage.Edit.Override",
                "blacklistedblocks" => "Usage.Edit.BlacklistedBlocks",
                _ => "Usage.Edit.Base",
            };
            inv.reply(&rt.locale.prefixed_text("Messages.Edit.Error", &[]))?;
            inv.reply(&rt.locale.prefixed_text(usage_key, &[("command", cmd_alias)]))?;
            Ok(0)
        }
    }
}

/// Applies `/rtp edit ...` mutations to `bundle`, returning `(field_label, new_value)`.
pub fn apply_edit_tokens(
    bundle: &mut BetterRtpBundle,
    tokens: &[&str],
) -> std::result::Result<(String, String), WildRtpError> {
    let scope = tokens
        .first()
        .copied()
        .ok_or_else(|| WildRtpError::InvalidInput("missing edit scope".to_owned()))?
        .to_ascii_lowercase();

    match scope.as_str() {
        "default" => {
            if tokens.len() < 3 {
                return Err(WildRtpError::InvalidInput("missing default edit args".to_owned()));
            }
            let field = tokens[1].to_ascii_lowercase();
            let val = tokens[2];
            match field.as_str() {
                "max" | "maxradius" => {
                    let n: i32 = val.parse().map_err(|_| WildRtpError::InvalidInput(val.to_owned()))?;
                    if n <= 0 {
                        return Err(WildRtpError::InvalidInput("max must be positive".to_owned()));
                    }
                    bundle.main.default_world.max_radius = n;
                    Ok(("Default.MaxRadius".to_owned(), n.to_string()))
                }
                "min" | "minradius" => {
                    let n: i32 = val.parse().map_err(|_| WildRtpError::InvalidInput(val.to_owned()))?;
                    if n < 0 {
                        return Err(WildRtpError::InvalidInput("min must be >= 0".to_owned()));
                    }
                    bundle.main.default_world.min_radius = n;
                    Ok(("Default.MinRadius".to_owned(), n.to_string()))
                }
                "useworldborder" => {
                    let b: bool = val.parse().map_err(|_| WildRtpError::InvalidInput(val.to_owned()))?;
                    bundle.main.default_world.use_world_border = b;
                    Ok(("Default.UseWorldBorder".to_owned(), b.to_string()))
                }
                "shape" => {
                    let s = RtpShape::parse(val)
                        .ok_or_else(|| WildRtpError::InvalidInput(val.to_owned()))?;
                    bundle.main.default_world.shape = s;
                    Ok(("Default.Shape".to_owned(), s.as_str().to_owned()))
                }
                "center" => {
                    if tokens.len() < 4 {
                        return Err(WildRtpError::InvalidInput("center requires x z".to_owned()));
                    }
                    let cx: i32 = tokens[2].parse().map_err(|_| WildRtpError::InvalidInput(tokens[2].to_owned()))?;
                    let cz: i32 = tokens[3].parse().map_err(|_| WildRtpError::InvalidInput(tokens[3].to_owned()))?;
                    bundle.main.default_world.center_x = cx;
                    bundle.main.default_world.center_z = cz;
                    Ok(("Default.Center".to_owned(), format!("{cx}, {cz}")))
                }
                _ => Err(WildRtpError::InvalidInput(field)),
            }
        }
        "customworld" | "world" => {
            if tokens.len() < 4 {
                return Err(WildRtpError::InvalidInput("missing customworld edit args".to_owned()));
            }
            let world = tokens[1].to_owned();
            let field = tokens[2].to_ascii_lowercase();
            let val = tokens[3];
            let entry = bundle.main.custom_worlds.entry(world.clone()).or_default();
            match field.as_str() {
                "max" | "maxradius" => {
                    let n: i32 = val.parse().map_err(|_| WildRtpError::InvalidInput(val.to_owned()))?;
                    entry.max_radius = Some(n.max(1));
                    Ok((format!("CustomWorlds.{world}.MaxRadius"), n.to_string()))
                }
                "min" | "minradius" => {
                    let n: i32 = val.parse().map_err(|_| WildRtpError::InvalidInput(val.to_owned()))?;
                    entry.min_radius = Some(n.max(0));
                    Ok((format!("CustomWorlds.{world}.MinRadius"), n.to_string()))
                }
                "useworldborder" => {
                    let b: bool = val.parse().map_err(|_| WildRtpError::InvalidInput(val.to_owned()))?;
                    entry.use_world_border = Some(b);
                    Ok((format!("CustomWorlds.{world}.UseWorldBorder"), b.to_string()))
                }
                "shape" => {
                    let s = RtpShape::parse(val)
                        .ok_or_else(|| WildRtpError::InvalidInput(val.to_owned()))?;
                    entry.shape = Some(s);
                    Ok((format!("CustomWorlds.{world}.Shape"), s.as_str().to_owned()))
                }
                "center" => {
                    if tokens.len() < 5 {
                        return Err(WildRtpError::InvalidInput("center requires x z".to_owned()));
                    }
                    let cx: i32 = tokens[3].parse().map_err(|_| WildRtpError::InvalidInput(tokens[3].to_owned()))?;
                    let cz: i32 = tokens[4].parse().map_err(|_| WildRtpError::InvalidInput(tokens[4].to_owned()))?;
                    entry.center_x = Some(cx);
                    entry.center_z = Some(cz);
                    Ok((format!("CustomWorlds.{world}.Center"), format!("{cx}, {cz}")))
                }
                _ => Err(WildRtpError::InvalidInput(field)),
            }
        }
        "override" => {
            if tokens.len() < 3 {
                return Err(WildRtpError::InvalidInput("missing override args".to_owned()));
            }
            let from = tokens[1].to_owned();
            let to = tokens[2].to_owned();
            bundle.main.overrides.insert(from.clone(), to.clone());
            Ok((format!("Overrides.{from}"), to))
        }
        "world_type" => {
            if tokens.len() < 3 {
                return Err(WildRtpError::InvalidInput("missing world_type args".to_owned()));
            }
            let world = tokens[1].to_owned();
            let wt = RtpWorldType::parse(tokens[2])
                .ok_or_else(|| WildRtpError::InvalidInput(tokens[2].to_owned()))?;
            bundle.main.world_types.insert(world.clone(), wt);
            Ok((format!("WorldType.{world}"), wt.as_str().to_owned()))
        }
        "blacklistedblocks" => {
            if tokens.len() < 3 {
                return Err(WildRtpError::InvalidInput("missing blacklistedblocks args".to_owned()));
            }
            let op = tokens[1].to_ascii_lowercase();
            let block = tokens[2].to_ascii_lowercase();
            match op.as_str() {
                "add" => {
                    if !bundle.main.blacklisted_blocks.iter().any(|b| b == &block) {
                        bundle.main.blacklisted_blocks.push(block.clone());
                    }
                    Ok(("BlacklistedBlocks.add".to_owned(), block))
                }
                "remove" => {
                    bundle.main.blacklisted_blocks.retain(|b| b != &block);
                    Ok(("BlacklistedBlocks.remove".to_owned(), block))
                }
                _ => Err(WildRtpError::InvalidInput(op)),
            }
        }
        _ => Err(WildRtpError::InvalidInput(scope)),
    }
}
