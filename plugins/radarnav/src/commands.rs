//! `/rn` (`/radarnav`, `/radar`, `/rd`) command handler and subcommands.

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, Owner, Player, Sender, Text, scheduler};

use crate::RadarNavPlugin;
use crate::compass::{energy_percent, format_energy_mm_ss};
use crate::data::SavedLocation;
use crate::gui;
use crate::state::{
    CustomTarget, PERM_ADMIN, PERM_USE, PurchaseOutcome, RadarRuntime, collect_online_players,
    resolve_world_name,
};

/// Root command label and aliases for `radarnav`.
pub const ROOT_COMMANDS: &[&str] = &["rn", "radarnav", "radar", "rd", "rad", "radars"];

/// Registers `/rn`, `/radarnav`, `/radar`, and `/rd`.
pub fn register_commands(load: &mut Load<RadarNavPlugin, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<RadarNavPlugin, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_command(&plugin.rt, inv, "");
                Ok(1)
            })
            .then(
                Command::<RadarNavPlugin, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_args(req.remaining())))
                    .executes(|plugin, _ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        handle_command(&plugin.rt, inv, raw_args);
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("radarnav skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn suggest_args(remaining: &str) -> Vec<String> {
    let subs = [
        "clear",
        "reload",
        "debug",
        "buyfuel",
        "info",
        "status",
        "version",
        "save",
        "delwaypoint",
        "waypoints",
        "share",
        "trackloc",
        "accepttrack",
        "denytrack",
        "toggleprivacy",
        "admin",
    ];
    let needle = remaining.trim().to_ascii_lowercase();
    subs.iter()
        .filter(|s| needle.is_empty() || s.starts_with(&needle))
        .map(|s| (*s).to_owned())
        .collect()
}

/// Executes `/rn` (and aliases `radarnav`, `radar`, `rd`).
pub fn handle_command(rt: &Arc<RadarRuntime>, inv: &Invocation<'_>, raw_args: &str) {
    let args: Vec<&str> = raw_args.split_whitespace().collect();
    let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    let player_opt = match inv.sender() {
        Sender::Player(uuid) => Some(Player::new(uuid)),
        _ => None,
    };

    if let Some(ref p) = player_opt
        && !p.has_permission(PERM_USE).unwrap_or(true)
    {
        reply(inv, &rt.lang().chat("no-permission", "&cKhông có quyền.", &[]));
        return;
    }

    match sub.as_str() {
        "" => {
            if let Some(ref p) = player_opt {
                let rt_c = Arc::clone(rt);
                let uuid = p.uuid();
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let player = Player::new(uuid);
                    gui::open_main_menu(&rt_c, pctx, &player);
                    Ok(())
                });
            } else {
                reply(
                    inv,
                    &format!(
                        "{}RadarNavigator v1.0.0 — dùng /radar status | reload | version",
                        rt.lang().prefix()
                    ),
                );
            }
        }
        "version" | "ver" => {
            let cfg = rt.config();
            reply(
                inv,
                &format!(
                    "{}&aRadarNavigator &fv1.0.0 &7(native Rust Soulshale, config v{})",
                    rt.lang().prefix(),
                    cfg.config_version
                ),
            );
        }
        "reload" => {
            if let Some(ref p) = player_opt
                && !p.has_permission(PERM_ADMIN).unwrap_or(false)
            {
                reply(inv, &rt.lang().chat("no-permission", "&cKhông có quyền.", &[]));
                return;
            }
            rt.reload();
            reply(
                inv,
                &rt.lang().chat("reload-done", "&aConfig & Lang đã được reload xong.", &[]),
            );
        }
        "clear" => {
            let Some(ref p) = player_opt else {
                reply(inv, "Chỉ người chơi mới dùng được /radar clear.");
                return;
            };
            rt.ensure_player_loaded(p.uuid());
            if let Some(mut st) = rt.states.get_mut(&p.uuid().to_u128()) {
                st.clear_all_targets();
            }
            rt.save_player(p.uuid());
            reply(
                inv,
                &rt.lang().chat("clear-all-tracking", "&cĐã tắt tất cả định vị!", &[]),
            );
        }
        "info" | "status" => {
            if let Some(ref p) = player_opt {
                rt.ensure_player_loaded(p.uuid());
                let perms = rt.player_perms(p);
                let cfg = rt.config();
                if let Some(st) = rt.states.get(&p.uuid().to_u128()) {
                    let (em, es) = format_energy_mm_ss(st.data.energy_seconds);
                    let pct = energy_percent(st.data.energy_seconds, perms.max_energy_seconds);
                    let mode = st.effective_display_mode(cfg.parsed_display_mode());
                    let msg = format!(
                        "{}&ePin: &a{em}:{es} &7({pct}%) &8| &eHUD: &f{} &8| &eQuặng: &b{} &8| &ePlayer: &b{} &8| &eBán kính: &f{}m",
                        rt.lang().prefix(),
                        mode.as_str(),
                        st.data.active_ore_ids.len(),
                        st.data.target_player_uuids.len(),
                        perms.scan_radius
                    );
                    reply(inv, &msg);
                }
            } else {
                let cfg = rt.config();
                let msg = format!(
                    "{}&eLoaded: &a{} players &8| &eOres: &b{} &8| &eMode: &f{} &8| &eConfigDir: &7{}",
                    rt.lang().prefix(),
                    rt.states.len(),
                    cfg.targets.ores.len(),
                    cfg.display_mode,
                    rt.config_dir.display()
                );
                reply(inv, &msg);
            }
        }
        "debug" => {
            if let Some(ref p) = player_opt
                && !p.has_permission(PERM_ADMIN).unwrap_or(false)
            {
                reply(inv, &rt.lang().chat("no-permission", "&cKhông có quyền.", &[]));
                return;
            }
            let target_name = args.get(1).copied();
            let online = collect_online_players(&rt);
            let target_info = match target_name {
                Some(n) => online
                    .values()
                    .find(|i| i.name.eq_ignore_ascii_case(n))
                    .cloned(),
                None => player_opt.as_ref().and_then(|p| {
                    let u = crate::data::abi_uuid_string(p.uuid());
                    online.get(&u).cloned()
                }),
            };
            if let Some(info) = target_info {
                rt.ensure_player_loaded(info.uuid);
                if let Some(st) = rt.states.get(&info.uuid.to_u128()) {
                    let msg = format!(
                        "{}&e[Debug {}] &7energy=&a{:.1}s &7depleted=&f{} &7ores=&b{:?} &7veins=&f{} &7players=&b{} &7target=&e{}",
                        rt.lang().prefix(),
                        info.name,
                        st.data.energy_seconds,
                        st.data.depleted,
                        st.data.active_ore_ids,
                        st.cached_veins.len(),
                        st.data.target_player_uuids.len(),
                        st.last_target_name
                    );
                    reply(inv, &msg);
                }
            } else {
                reply(
                    inv,
                    &rt.lang()
                        .chat("player-not-found", "&cKhông tìm thấy người chơi.", &[]),
                );
            }
        }
        "buyfuel" => {
            let Some(ref p) = player_opt else {
                reply(inv, "Chỉ người chơi mới mua được pin.");
                return;
            };
            let Some(raw_idx) = args.get(1) else {
                let rt_c = Arc::clone(rt);
                let uuid = p.uuid();
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let player = Player::new(uuid);
                    gui::open_fuel_shop(&rt_c, pctx, &player);
                    Ok(())
                });
                return;
            };
            let Ok(idx_1based) = raw_idx.parse::<usize>() else {
                let rt_c = Arc::clone(rt);
                let uuid = p.uuid();
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let player = Player::new(uuid);
                    gui::open_fuel_shop(&rt_c, pctx, &player);
                    Ok(())
                });
                return;
            };
            let idx = idx_1based.saturating_sub(1);
            let cfg = rt.config();
            let lang = rt.lang();
            match rt.purchase_fuel(p, idx) {
                PurchaseOutcome::Success {
                    package_name,
                    seconds_added,
                    balance,
                } => {
                    rt.play_sound(p, &cfg.sounds.purchase_success);
                    reply(
                        inv,
                        &lang.chat(
                            "purchase-success",
                            "&aĐã mua {package}&a! +&e{seconds}s&a pin. Số dư: &e${balance}",
                            &[
                                ("package", &package_name),
                                ("seconds", &format!("{seconds_added:.0}")),
                                ("balance", &format!("{balance:.0}")),
                            ],
                        ),
                    );
                }
                PurchaseOutcome::AlreadyFull => {
                    reply(
                        inv,
                        &lang.chat("purchase-failed-full", "&ePin đã đầy rồi!", &[]),
                    );
                }
                PurchaseOutcome::InsufficientFunds { price, balance } => {
                    reply(
                        inv,
                        &lang.chat(
                            "purchase-failed-money",
                            "&cKhông đủ tiền! Cần ${price}, bạn có ${balance}",
                            &[
                                ("price", &format!("{price:.0}")),
                                ("balance", &format!("{balance:.0}")),
                            ],
                        ),
                    );
                }
                PurchaseOutcome::Disabled => {
                    reply(
                        inv,
                        &lang.get("shop-disabled", "&cTính năng mua pin chưa được bật."),
                    );
                }
                PurchaseOutcome::InvalidPackage | PurchaseOutcome::EconomyError(_) => {
                    reply(
                        inv,
                        &format!(
                            "{}&cGói pin không hợp lệ hoặc lỗi Vault economy.",
                            lang.prefix()
                        ),
                    );
                }
            }
        }
        "admin" => {
            if let Some(ref p) = player_opt {
                let rt_c = Arc::clone(rt);
                let uuid = p.uuid();
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let player = Player::new(uuid);
                    gui::open_admin_main(&rt_c, pctx, &player);
                    Ok(())
                });
            } else {
                reply(inv, "Admin GUI chỉ mở được trong game.");
            }
        }
        "toggleprivacy" => {
            let Some(ref p) = player_opt else {
                return;
            };
            rt.ensure_player_loaded(p.uuid());
            let mut is_pub = false;
            if let Some(mut st) = rt.states.get_mut(&p.uuid().to_u128()) {
                st.data.public_tracking_mode = !st.data.public_tracking_mode;
                is_pub = st.data.public_tracking_mode;
                st.dirty = true;
            }
            rt.save_player(p.uuid());
            let lang = rt.lang();
            let mode_str = if is_pub {
                lang.get("track-request.privacy-public", "Công khai")
            } else {
                lang.get("track-request.privacy-private", "Riêng tư")
            };
            reply(
                inv,
                &lang.format(
                    "track-request.privacy-toggled",
                    "&aĐã chuyển chế độ riêng tư: &e{mode}",
                    &[("mode", &mode_str)],
                ),
            );
        }
        "save" => {
            let Some(ref p) = player_opt else {
                return;
            };
            let Some(name) = args.get(1) else {
                reply(inv, &format!("{}&eDùng: /radar save <tên>", rt.lang().prefix()));
                return;
            };
            let Ok(pos) = p.position() else {
                return;
            };
            let world_name = resolve_world_name(pos.world);
            let loc = SavedLocation::new(world_name, pos.pos.x, pos.pos.y, pos.pos.z);
            rt.ensure_player_loaded(p.uuid());
            if let Some(mut st) = rt.states.get_mut(&p.uuid().to_u128()) {
                st.data
                    .personal_waypoints
                    .insert((*name).to_owned(), loc.encode());
                st.dirty = true;
            }
            rt.save_player(p.uuid());
            reply(
                inv,
                &format!(
                    "{}&aĐã lưu mốc &e{name} &7({:.0}, {:.0}, {:.0})",
                    rt.lang().prefix(),
                    loc.x,
                    loc.y,
                    loc.z
                ),
            );
        }
        "delwaypoint" => {
            let Some(ref p) = player_opt else {
                return;
            };
            let Some(name) = args.get(1) else {
                reply(
                    inv,
                    &format!("{}&eDùng: /radar delwaypoint <tên>", rt.lang().prefix()),
                );
                return;
            };
            rt.ensure_player_loaded(p.uuid());
            let removed = rt
                .states
                .get_mut(&p.uuid().to_u128())
                .and_then(|mut st| {
                    let r = st.data.personal_waypoints.remove(*name);
                    if r.is_some() {
                        st.data.waypoint_icons.remove(*name);
                        st.dirty = true;
                    }
                    r
                })
                .is_some();
            if removed {
                rt.save_player(p.uuid());
                reply(inv, &format!("{}&cĐã xóa mốc &f{name}", rt.lang().prefix()));
            } else {
                reply(
                    inv,
                    &format!("{}&cKhông tìm thấy mốc &f{name}", rt.lang().prefix()),
                );
            }
        }
        "waypoints" | "waypoint" => {
            if let Some(ref p) = player_opt {
                let rt_c = Arc::clone(rt);
                let uuid = p.uuid();
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let player = Player::new(uuid);
                    gui::open_personal_waypoints(&rt_c, pctx, &player);
                    Ok(())
                });
            }
        }
        "share" => {
            if let Some(ref p) = player_opt {
                gui::share_player_location(rt, p);
            }
        }
        "trackloc" => {
            let Some(ref p) = player_opt else {
                return;
            };
            if args.len() < 5 {
                reply(
                    inv,
                    &format!(
                        "{}&eDùng: /radar trackloc <world> <x> <y> <z> [tên]",
                        rt.lang().prefix()
                    ),
                );
                return;
            }
            let world = args[1];
            let (Ok(x), Ok(y), Ok(z)) = (
                args[2].parse::<f64>(),
                args[3].parse::<f64>(),
                args[4].parse::<f64>(),
            ) else {
                reply(inv, &format!("{}&cTọa độ không hợp lệ.", rt.lang().prefix()));
                return;
            };
            let label = if args.len() > 5 {
                args[5..].join(" ")
            } else {
                "Vị trí chia sẻ".to_owned()
            };
            rt.ensure_player_loaded(p.uuid());
            if let Some(mut st) = rt.states.get_mut(&p.uuid().to_u128()) {
                st.custom_target = Some(CustomTarget {
                    label: label.clone(),
                    location: SavedLocation::new(world, x, y, z),
                    kind: "shared".to_owned(),
                });
            }
            reply(
                inv,
                &rt.lang().chat(
                    "waypoint-set",
                    "&aĐã bật la bàn tới mốc: &e{name}",
                    &[("name", &label)],
                ),
            );
        }
        "accepttrack" | "denytrack" => {
            let Some(ref p) = player_opt else {
                return;
            };
            let Some(requester_name) = args.get(1) else {
                return;
            };
            let online = collect_online_players(&rt);
            let Some(req_info) = online
                .values()
                .find(|i| i.name.eq_ignore_ascii_case(requester_name))
            else {
                reply(
                    inv,
                    &rt.lang()
                        .chat("player-not-found", "&cKhông tìm thấy người chơi.", &[]),
                );
                return;
            };
            let accept = sub == "accepttrack";
            let is_find = rt
                .states
                .get_mut(&p.uuid().to_u128())
                .and_then(|mut st| st.pending_requests.remove(&req_info.uuid.to_u128()))
                .unwrap_or(false);
            if accept {
                if let Some(mut st) = rt.states.get_mut(&p.uuid().to_u128()) {
                    st.approved_trackers.insert(req_info.uuid.to_u128());
                }
                if let Some(mut req_st) = rt.states.get_mut(&req_info.uuid.to_u128()) {
                    if is_find {
                        req_st.find_target_uuid = Some(p.uuid());
                    } else {
                        let self_str = crate::data::abi_uuid_string(p.uuid());
                        if !req_st.data.target_player_uuids.contains(&self_str) {
                            req_st.data.target_player_uuids.push(self_str);
                            req_st.dirty = true;
                        }
                    }
                }
                let req_player = Player::new(req_info.uuid);
                let pname = p.name().unwrap_or_else(|_| "Player".to_owned());
                let msg = rt.lang().format(
                    "track-request.accepted-sender",
                    "&a✔ &e{player} &ađã ĐỒNG Ý cho phép bạn định vị!",
                    &[("player", &pname)],
                );
                rt.send_legacy(&req_player, &msg);
                reply(
                    inv,
                    &format!("{}&aĐã đồng ý cho &e{}.", rt.lang().prefix(), req_info.name),
                );
            } else {
                let req_player = Player::new(req_info.uuid);
                let pname = p.name().unwrap_or_else(|_| "Player".to_owned());
                let msg = rt.lang().format(
                    "track-request.denied-sender",
                    "&c✘ &e{player} &cđã TỪ CHỐI yêu cầu định vị của bạn.",
                    &[("player", &pname)],
                );
                rt.send_legacy(&req_player, &msg);
                reply(
                    inv,
                    &format!("{}&cĐã từ chối &f{}.", rt.lang().prefix(), req_info.name),
                );
            }
        }
        _ => {
            if let Some(ref p) = player_opt {
                let rt_c = Arc::clone(rt);
                let uuid = p.uuid();
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let player = Player::new(uuid);
                    gui::open_main_menu(&rt_c, pctx, &player);
                    Ok(())
                });
            } else {
                reply(
                    inv,
                    "Lệnh: /radar [clear|reload|debug|buyfuel|info|status|version|save|delwaypoint|waypoints|share|trackloc|toggleprivacy|admin]",
                );
            }
        }
    }
}

fn reply(inv: &Invocation<'_>, msg: &str) {
    let _ = inv.reply(&Text::legacy(msg));
}
