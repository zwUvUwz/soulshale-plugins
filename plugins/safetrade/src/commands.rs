//! Commands and permissions for `/trade` (`/tradeadmin`, `/st`, `/safetrade`).

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender, World};

use crate::SafeTrade;
use crate::config::format_text;
use crate::engine::PlayerCheckCtx;
use crate::error::TradeError;
use crate::state::TradeState;

/// Registers `axtrade.*` permission nodes.
pub fn register_permissions(load: &mut Load<SafeTrade, Concurrent>) -> Result<()> {
    load.permission("safetrade.trade", PermissionDefault::True)?;
    load.permission("safetrade.toggle", PermissionDefault::True)?;
    load.permission("safetrade.admin", PermissionDefault::Op)?;
    load.permission("safetrade.reload", PermissionDefault::Op)?;
    Ok(())
}

/// Registers `/trade`, `/tradeadmin`, `/st`, and `/safetrade` (plus any extra non-legacy aliases in `config.yml`).
pub fn register_commands(load: &mut Load<SafeTrade, Concurrent>, state: &Arc<TradeState>) -> Result<()> {
    let mut aliases: Vec<String> = state
        .bundle
        .read()
        .config
        .command_aliases
        .iter()
        .filter(|a| {
            !a.eq_ignore_ascii_case("axtrade") && !a.eq_ignore_ascii_case("axtradeadmin")
        })
        .cloned()
        .collect();
    for req in ["trade", "tradeadmin", "st", "safetrade"] {
        if !aliases.iter().any(|a| a.eq_ignore_ascii_case(req)) {
            aliases.push(req.to_owned());
        }
    }
    for alias in aliases {
        let cmd = Command::<SafeTrade, Concurrent>::literal(&alias)
            .executes(|plugin, _ctx, inv| {
                send_help(&plugin.state, inv);
                Ok(1)
            })
            .then(
                Command::<SafeTrade, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_args(req.remaining())))
                    .executes(|plugin, ctx, inv| {
                        let raw = inv.string("args").unwrap_or("");
                        dispatch(&plugin.state, ctx, inv, raw);
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("safetrade: skipped command alias '/{alias}': {e}");
        }
    }
    Ok(())
}

fn suggest_args(remaining: &str) -> Vec<String> {
    let tokens: Vec<&str> = remaining.split_whitespace().collect();
    if tokens.is_empty() || (tokens.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = tokens.first().copied().unwrap_or("").to_ascii_lowercase();
        let mut out: Vec<String> = ["accept", "deny", "toggle", "reload", "status", "version", "force"]
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
        if let Ok(online) = Player::online() {
            for p in online {
                if let Ok(name) = p.name()
                    && name.to_ascii_lowercase().starts_with(&prefix)
                {
                    out.push(name);
                }
            }
        }
        return out;
    }
    Vec::new()
}

fn reply_legacy(inv: &Invocation<'_>, msg: &str) {
    let _ = inv.reply(&Text::legacy(&format_text(msg)));
}

fn send_help(state: &TradeState, inv: &Invocation<'_>) {
    let bundle = state.bundle.read().clone();
    let lines = if has_perm(inv, "safetrade.admin") {
        &bundle.lang.admin_help
    } else {
        &bundle.lang.player_help
    };
    for line in lines {
        reply_legacy(inv, line);
    }
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => Player::new(uuid).has_permission(node).unwrap_or(false),
        _ => true,
    }
}

fn build_check_ctx(ctx: &Ctx<'_>, player: Uuid) -> Option<PlayerCheckCtx> {
    let p = Player::new(player);
    let name = p.name().ok()?;
    let pos = p.position().ok()?;
    let mut world = String::from("world");
    let _ = World(pos.world).info(|info| {
        // SAFETY: Host string slice is valid for the callback duration.
        if let Ok(folder) = unsafe { abi_support::ffi::read_str(info.folder) }
            && !folder.is_empty()
        {
            world = folder.to_owned();
        }
    });
    let free_inv_slots = crate::gui::count_empty_inv_slots(ctx, player).unwrap_or(0);
    Some(PlayerCheckCtx {
        uuid: player,
        name,
        world,
        pos: (pos.pos.x, pos.pos.y, pos.pos.z),
        gamemode: "SURVIVAL".to_owned(),
        ip: None,
        free_inv_slots,
    })
}

fn schedule_open_both(state: &Arc<TradeState>, session: &crate::engine::TradeSession) {
    for viewer in [session.side_a.player, session.side_b.player] {
        let st = Arc::clone(state);
        let sess = session.clone();
        let _ = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
            if let Some(empty) = crate::gui::count_empty_inv_slots(pctx, viewer) {
                let _ = st.engine.with_session_mut(viewer, |ts| {
                    if let Some(s) = ts.side_mut(viewer) {
                        s.free_inv_slots = empty;
                    }
                    Ok(())
                });
            }
            let bundle = st.bundle.read().clone();
            let _ = st.gui.open_for_player(&bundle, pctx, &sess, viewer);
            Ok(())
        });
    }
}

fn dispatch(state: &Arc<TradeState>, ctx: &Ctx<'_>, inv: &Invocation<'_>, raw: &str) {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    let Some(first) = parts.first().copied() else {
        send_help(state, inv);
        return;
    };
    let lower = first.to_ascii_lowercase();
    let bundle = state.bundle.read().clone();

    match lower.as_str() {
        "reload" => {
            if !has_perm(inv, "safetrade.reload") && !has_perm(inv, "safetrade.admin") {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
                return;
            }
            match state.reload() {
                Ok(warnings) => {
                    let b = state.bundle.read().clone();
                    reply_legacy(inv, &b.prefixed(&b.lang.get("reload.success", &[])));
                    if !warnings.is_empty() {
                        reply_legacy(inv, &format!("&eWarnings: {}", warnings.join("; ")));
                    }
                }
                Err(e) => {
                    reply_legacy(inv, &format!("&cReload failed: {e}"));
                }
            }
        }
        "version" => {
            reply_legacy(inv, &bundle.prefixed(&format!(
                "&fSafeTrade &bv{} &7(native Rust Soulshale plugin)",
                env!("CARGO_PKG_VERSION")
            )));
        }
        "status" => {
            if !has_perm(inv, "safetrade.admin") {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
                return;
            }
            reply_legacy(inv, &bundle.prefixed(&format!(
                "&fActive trades: &b{} &7| Source: &f{}",
                state.engine.active_trades(),
                bundle.source_dir.display()
            )));
        }
        "toggle" => {
            let Sender::Player(uuid) = inv.sender() else {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
                return;
            };
            if !has_perm(inv, "safetrade.toggle") {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
                return;
            }
            match state.engine.toggle_player(uuid) {
                Ok(enabled) => {
                    let key = if enabled {
                        "toggle.enabled"
                    } else {
                        "toggle.disabled"
                    };
                    reply_legacy(inv, &bundle.prefixed(&bundle.lang.get(key, &[])));
                }
                Err(e) => {
                    reply_legacy(inv, &format!("&cFailed to save toggle state: {e}"));
                }
            }
        }
        "force" => {
            if !has_perm(inv, "safetrade.admin") {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
                return;
            }
            let (Some(n1), Some(n2)) = (parts.get(1).copied(), parts.get(2).copied()) else {
                reply_legacy(inv, &bundle.prefixed("&cUsage: /trade force <p1> <p2>"));
                return;
            };
            let (Ok(p1), Ok(p2)) = (Player::find(n1), Player::find(n2)) else {
                reply_legacy(
                    inv,
                    &bundle.prefixed(&bundle.lang.get("commands.invalid-player", &[("%player%", n1)])),
                );
                return;
            };
            let (Some(c1), Some(c2)) = (
                build_check_ctx(ctx, p1.uuid()),
                build_check_ctx(ctx, p2.uuid()),
            ) else {
                return;
            };
            let now_ms = chrono::Utc::now().timestamp_millis();
            match state.engine.force_start(&bundle, &c1, &c2, now_ms) {
                Ok(session) => {
                    let _ = p1.send(Text::legacy(&format_text(
                        &bundle.prefixed(&bundle.lang.get("trade.started", &[("%player%", &c2.name)])),
                    )));
                    let _ = p2.send(Text::legacy(&format_text(
                        &bundle.prefixed(&bundle.lang.get("trade.started", &[("%player%", &c1.name)])),
                    )));
                    schedule_open_both(state, &session);
                }
                Err(e) => send_trade_error(&bundle, inv, &c2.name, e),
            }
        }
        "accept" => {
            let Sender::Player(receiver) = inv.sender() else {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
                return;
            };
            if !has_perm(inv, "safetrade.trade") {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
                return;
            }
            let Some(target_name) = parts.get(1).copied() else {
                reply_legacy(
                    inv,
                    &bundle.prefixed(&bundle.lang.get("commands.missing-argument", &[("%value%", "player")])),
                );
                return;
            };
            let Ok(sender_p) = Player::find(target_name) else {
                reply_legacy(
                    inv,
                    &bundle.prefixed(&bundle.lang.get("commands.invalid-player", &[("%player%", target_name)])),
                );
                return;
            };
            let (Some(sc), Some(rc)) = (
                build_check_ctx(ctx, sender_p.uuid()),
                build_check_ctx(ctx, receiver),
            ) else {
                return;
            };
            let now_ms = chrono::Utc::now().timestamp_millis();
            match state.engine.accept_request(&bundle, &sc, &rc, now_ms) {
                Ok(session) => {
                    let _ = Player::new(sc.uuid).send(Text::legacy(&format_text(
                        &bundle.prefixed(&bundle.lang.get("trade.started", &[("%player%", &rc.name)])),
                    )));
                    let _ = Player::new(rc.uuid).send(Text::legacy(&format_text(
                        &bundle.prefixed(&bundle.lang.get("trade.started", &[("%player%", &sc.name)])),
                    )));
                    schedule_open_both(state, &session);
                }
                Err(e) => send_trade_error(&bundle, inv, &sc.name, e),
            }
        }
        "deny" => {
            let Sender::Player(receiver) = inv.sender() else {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
                return;
            };
            let Some(target_name) = parts.get(1).copied() else {
                reply_legacy(
                    inv,
                    &bundle.prefixed(&bundle.lang.get("commands.missing-argument", &[("%value%", "player")])),
                );
                return;
            };
            let Ok(sender_p) = Player::find(target_name) else {
                reply_legacy(
                    inv,
                    &bundle.prefixed(&bundle.lang.get("commands.invalid-player", &[("%player%", target_name)])),
                );
                return;
            };
            let now_ms = chrono::Utc::now().timestamp_millis();
            match state.engine.deny_request(receiver, sender_p.uuid(), now_ms) {
                Ok(req) => {
                    reply_legacy(
                        inv,
                        &bundle.prefixed(
                            &bundle.lang.get("request.deny-receiver", &[("%player%", &req.sender_name)]),
                        ),
                    );
                    let _ = Player::new(req.sender).send(Text::legacy(&format_text(
                        &bundle.prefixed(&bundle.lang.get("request.deny-sender", &[("%player%", &req.receiver_name)])),
                    )));
                }
                Err(e) => send_trade_error(&bundle, inv, target_name, e),
            }
        }
        target_name => {
            let Sender::Player(sender) = inv.sender() else {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.player-only", &[])));
                return;
            };
            if !has_perm(inv, "safetrade.trade") {
                reply_legacy(inv, &bundle.prefixed(&bundle.lang.get("commands.no-permission", &[])));
                return;
            }
            let Ok(receiver_p) = Player::find(target_name) else {
                reply_legacy(
                    inv,
                    &bundle.prefixed(&bundle.lang.get("commands.invalid-player", &[("%player%", target_name)])),
                );
                return;
            };
            let (Some(sc), Some(rc)) = (
                build_check_ctx(ctx, sender),
                build_check_ctx(ctx, receiver_p.uuid()),
            ) else {
                return;
            };
            let now_ms = chrono::Utc::now().timestamp_millis();
            match state.engine.send_request(&bundle.config, &sc, &rc, now_ms) {
                Ok(req) => {
                    reply_legacy(
                        inv,
                        &bundle.prefixed(
                            &bundle.lang.get("request.sent-sender", &[("%player%", &req.receiver_name)]),
                        ),
                    );
                    let p_recv = Player::new(req.receiver);
                    let _ = p_recv.send(Text::legacy(&format_text(&bundle.prefixed(
                        &bundle.lang.get("request.sent-receiver.info", &[("%player%", &req.sender_name)]),
                    ))));
                    let _ = p_recv.send(Text::legacy(&format_text(&bundle.lang.get(
                        "request.sent-receiver.accept.message",
                        &[("%player%", &req.sender_name)],
                    ))));
                    let _ = p_recv.send(Text::legacy(&format_text(&bundle.lang.get(
                        "request.sent-receiver.deny.message",
                        &[("%player%", &req.sender_name)],
                    ))));
                }
                Err(e) => send_trade_error(&bundle, inv, &rc.name, e),
            }
        }
    }
}

fn send_trade_error(
    bundle: &crate::config::ConfigBundle,
    inv: &Invocation<'_>,
    player_name: &str,
    err: TradeError,
) {
    let key = match err {
        TradeError::SelfTrade => "request.cant-trade-self",
        TradeError::AlreadyInTrade => "request.already-in-trade",
        TradeError::AlreadySent => "request.already-sent",
        TradeError::NoPendingRequest => "request.no-request",
        TradeError::TooFar => "request.too-far",
        TradeError::BlacklistedWorld => "request.blacklisted-world",
        TradeError::DisallowedGamemode => "request.disallowed-gamemode",
        TradeError::NotAccepting => "request.not-accepting",
        TradeError::SelfDisabled => "request.disabled-trading",
        TradeError::SameIp => "request.same-ip",
        TradeError::BlacklistedItem => "trade.blacklisted-item",
        TradeError::InventoryFull => "trade.inventory-full",
        TradeError::BelowRequiredAmount => "request.below-required-amount",
        _ => "commands.invalid-command",
    };
    let msg = bundle.prefixed(&bundle.lang.get(key, &[("%player%", player_name)]));
    reply_legacy(inv, &msg);
}
