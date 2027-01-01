//! Brigadier command trees for `/coins` (alias `/coin`) and `/withdraw`.

use std::time::Instant;

use rand::Rng;
use soulshale_plugin::abi::Vec3;
use soulshale_plugin::{
    ArgType, Command, Concurrent, Ctx, Error, Invocation, Key, Load, Player, Result, Sender, Text,
    World,
};

use crate::coin_item::{CoinKind, build_coin_stack, is_coin_handle, spawn_coin_entity};
use crate::economy;
use crate::locale::Locale;
use crate::mechanics::{WithdrawError, compute_withdraw_plan, roll_range, round_to_decimals};
use crate::{MobCoins, PLUGIN_VERSION};

/// Registers `/mcoins`, `/mobcoins`, `/coins`, `/coin`, and `/withdraw`.
pub fn register_commands(load: &mut Load<MobCoins, Concurrent>) -> Result<()> {
    load.command(build_coins_tree("mcoins"))?;
    load.command(build_coins_tree("mobcoins"))?;
    load.command(build_coins_tree("coins"))?;
    load.command(build_coins_tree("coin"))?;
    load.command(build_withdraw_tree())?;
    Ok(())
}

fn build_coins_tree(root: &str) -> Command<MobCoins, Concurrent> {
    Command::literal(root)
        .requires("mobcoins.command")
        .executes(cmd_coins_help)
        .then(
            Command::literal("reload")
                .requires("mobcoins.command.reload")
                .executes(cmd_reload),
        )
        .then(
            Command::literal("settings")
                .requires("mobcoins.command.settings")
                .executes(|this, _ctx, inv| cmd_settings(this, inv, 1))
                .then(
                    Command::argument("page", ArgType::Integer { min: Some(1), max: None })
                        .executes(|this, _ctx, inv| {
                            let page = inv.int("page").unwrap_or(1).max(1) as usize;
                            cmd_settings(this, inv, page)
                        }),
                ),
        )
        .then(
            Command::literal("version")
                .requires("mobcoins.command.version")
                .executes(cmd_version),
        )
        .then(
            Command::literal("toggle")
                .requires("mobcoins.command.toggle")
                .executes(cmd_toggle),
        )
        .then(
            Command::literal("language")
                .requires("mobcoins.command.language")
                .then(
                    Command::argument("lang", ArgType::Word)
                        .suggests(|this: &MobCoins, _ctx, _req| {
                            Ok(Locale::available_languages(this.locale_dir().as_deref()))
                        })
                        .executes(cmd_language),
                ),
        )
        .then(
            Command::literal("remove")
                .requires("mobcoins.command.remove")
                .executes(|this, ctx, inv| cmd_remove(this, ctx, inv, None))
                .then(
                    Command::argument("radius", ArgType::Double { min: Some(1.0), max: Some(512.0) })
                        .executes(|this, ctx, inv| {
                            cmd_remove(this, ctx, inv, inv.float("radius"))
                        }),
                ),
        )
        .then(
            Command::literal("drop")
                .requires("mobcoins.command.drop")
                .then(
                    Command::argument("target", ArgType::Word)
                        .executes(|this, ctx, inv| cmd_drop(this, ctx, inv, 1, 2.0, None))
                        .then(
                            Command::argument("amount", ArgType::Integer { min: Some(1), max: Some(256) })
                                .executes(|this, ctx, inv| {
                                    let amount = inv.int("amount").unwrap_or(1).clamp(1, 256) as u32;
                                    cmd_drop(this, ctx, inv, amount, 2.0, None)
                                })
                                .then(
                                    Command::argument("radius", ArgType::Double { min: Some(0.0), max: Some(64.0) })
                                        .executes(|this, ctx, inv| {
                                            let amount = inv.int("amount").unwrap_or(1).clamp(1, 256) as u32;
                                            let radius = inv.float("radius").unwrap_or(2.0).clamp(0.0, 64.0);
                                            cmd_drop(this, ctx, inv, amount, radius, None)
                                        })
                                        .then(
                                            Command::argument("value", ArgType::Double { min: Some(0.01), max: None })
                                                .executes(|this, ctx, inv| {
                                                    let amount = inv.int("amount").unwrap_or(1).clamp(1, 256) as u32;
                                                    let radius = inv.float("radius").unwrap_or(2.0).clamp(0.0, 64.0);
                                                    let value = inv.float("value");
                                                    cmd_drop(this, ctx, inv, amount, radius, value)
                                                }),
                                        ),
                                ),
                        ),
                ),
        )
}

fn build_withdraw_tree() -> Command<MobCoins, Concurrent> {
    Command::literal("withdraw")
        .requires("mobcoins.withdraw")
        .executes(|this: &MobCoins, _ctx, inv| {
            let locale = this.locale();
            inv.reply(&locale.text("command.withdraw.usage", &[]))?;
            Ok(0)
        })
        .then(
            Command::argument("worth", ArgType::Double { min: Some(0.01), max: None })
                .executes(|this, ctx, inv| cmd_withdraw(this, ctx, inv, 1))
                .then(
                    Command::argument("amount", ArgType::Integer { min: Some(1), max: Some(64) })
                        .executes(|this, ctx, inv| {
                            let amount = inv.int("amount").unwrap_or(1).clamp(1, 64) as u32;
                            cmd_withdraw(this, ctx, inv, amount)
                        }),
                ),
        )
}

fn cmd_coins_help(this: &MobCoins, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let locale = this.locale();
    inv.reply(&Text::mini(&format!(
        "<#FFC512><bold>MobCoins</bold></#FFC512> <gray>v{PLUGIN_VERSION} (Coins 1.16.4 parity) — <#7DD3FC>/coins [reload|settings|drop|remove|language|version|toggle]</#7DD3FC>"
    )))?;
    inv.reply(&locale.text("command.coins.version.current", &[("version", PLUGIN_VERSION)]))?;
    Ok(1)
}

fn cmd_reload(this: &MobCoins, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let start = Instant::now();
    let warnings = this.reload_config_and_locale();
    let elapsed_ms = start.elapsed().as_millis().to_string();
    let locale = this.locale();

    inv.reply(&locale.text("command.coins.reload.perform", &[("duration", &elapsed_ms)]))?;
    inv.reply(&locale.text("command.coins.reload.settings", &[]))?;
    if !warnings.is_empty() {
        for w in &warnings {
            soulshale_plugin::warn!("mobcoins reload warning: {w}");
        }
        let count_s = warnings.len().to_string();
        inv.reply(&locale.text("command.coins.reload.warnings", &[("amount", &count_s)]))?;
    }
    Ok(1)
}

fn cmd_settings(this: &MobCoins, inv: &Invocation<'_>, page: usize) -> Result<i32> {
    let cfg = this.config();
    let locale = this.locale();
    let lines = cfg.settings_lines();
    const PER_PAGE: usize = 8;
    let total_pages = lines.len().div_ceil(PER_PAGE).max(1);
    if page > total_pages {
        inv.reply(&locale.text("page.not_found", &[]))?;
        return Ok(0);
    }

    inv.reply(&Text::mini(&format!(
        "<#FFC512>Coins Settings</#FFC512> <gray>({page}/{total_pages})</gray>"
    )))?;
    let start = (page - 1) * PER_PAGE;
    for (k, v) in lines.iter().skip(start).take(PER_PAGE) {
        inv.reply(&Text::mini(&format!(
            "<gray>- <#7DD3FC>{k}</#7DD3FC>: <white>{v}</white>"
        )))?;
    }
    Ok(1)
}

fn cmd_version(this: &MobCoins, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let locale = this.locale();
    inv.reply(&locale.text("command.coins.version.current", &[("version", PLUGIN_VERSION)]))?;
    inv.reply(&locale.text("command.coins.version.latest", &[]))?;
    Ok(1)
}

fn cmd_toggle(this: &MobCoins, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let enabled = this.toggle_enabled();
    let locale = this.locale();
    let state_word = if enabled {
        locale.raw("word.enabled")
    } else {
        locale.raw("word.disabled")
    };
    inv.reply(&locale.text("command.coins.toggle.toggled", &[("type", state_word)]))?;
    if !enabled {
        inv.reply(&locale.text("command.coins.toggle.disabled", &[]))?;
    }
    Ok(1)
}

fn cmd_language(this: &MobCoins, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let Some(lang) = inv.string("lang") else {
        return Err(Error::msg("missing language code"));
    };
    let warnings = this.set_language(lang);
    let locale = this.locale();
    inv.reply(&Text::mini(&format!(
        "<#FFC512>Coins</#FFC512> language set to <#7DD3FC>{}</#7DD3FC> ({} keys).",
        locale.lang(),
        locale.len()
    )))?;
    for w in warnings {
        soulshale_plugin::warn!("mobcoins locale warning: {w}");
    }
    Ok(1)
}

fn cmd_drop(
    this: &MobCoins,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    amount: u32,
    radius: f64,
    explicit_value: Option<f64>,
) -> Result<i32> {
    let Some(target) = inv.string("target") else {
        return Err(Error::msg("missing target player or mob type"));
    };
    let cfg = this.config();
    let locale = this.locale();

    let radius = if radius.is_finite() {
        radius.max(0.0)
    } else {
        0.0
    };
    let explicit_value = explicit_value.filter(|v| v.is_finite() && *v > 0.0);
    // First try matching an online player; otherwise treat `target` as a mob type to spawn coins for.
    if let Ok(target_player) = Player::find(target) {
        let info = target_player.info()?;
        let pos = target_player.position()?.pos;
        let world = info.world;
        let target_name = target_player.name().unwrap_or_else(|_| target.to_owned());

        let mut rng = rand::rng();
        for _ in 0..amount {
            let worth = explicit_value
                .map(|v| round_to_decimals(v, cfg.effective_decimals()))
                .unwrap_or_else(|| {
                    round_to_decimals(roll_range(cfg.money_amount, &mut rng), cfg.effective_decimals())
                });
            if worth <= 0.0 {
                continue;
            }
            let nonce = (!cfg.effective_stack_coins()).then(|| rng.random::<i64>());
            let stack = build_coin_stack(&cfg, &locale, worth, 1, CoinKind::Dropped, nonce)?;
            let offset_x = if radius > 0.0 {
                rng.random_range(-radius..=radius)
            } else {
                0.0
            };
            let offset_z = if radius > 0.0 {
                rng.random_range(-radius..=radius)
            } else {
                0.0
            };
            let drop_pos = Vec3 {
                x: pos.x + offset_x,
                y: pos.y + 0.5,
                z: pos.z + offset_z,
            };
            let _ = spawn_coin_entity(ctx, world, drop_pos, &stack, None);
        }

        let amount_s = amount.to_string();
        let radius_s = format!("{radius:.1}");
        inv.reply(&locale.text(
            "command.coins.drop.dropping",
            &[
                ("amount", &amount_s),
                ("radius", &radius_s),
                ("target", &target_name),
            ],
        ))?;
        return Ok(amount as i32);
    }

    // Fallback: treat `target` as a mob key and drop coins multiplied by `mob-multiplier` at sender location.
    let world = match inv.world() {
        Some(w) => w,
        None => match World::all()?.first().copied() {
            Some(w) => w.0,
            None => {
                inv.reply(&locale.text("command.invalid_location", &[]))?;
                return Ok(0);
            }
        },
    };
    let pos = inv.position();
    let mult = cfg.mob_multiplier_for(target).unwrap_or(1.0);
    if mult <= 0.0 {
        inv.reply(&locale.text("command.invalid_player", &[]))?;
        return Ok(0);
    }
    let mut rng = rand::rng();
    for _ in 0..amount {
        let base = explicit_value.unwrap_or_else(|| roll_range(cfg.money_amount, &mut rng));
        let worth = round_to_decimals(base * mult, cfg.effective_decimals());
        if worth <= 0.0 {
            continue;
        }
        let nonce = (!cfg.effective_stack_coins()).then(|| rng.random::<i64>());
        let stack = build_coin_stack(&cfg, &locale, worth, 1, CoinKind::Dropped, nonce)?;
        let drop_pos = Vec3 {
            x: pos.x + rng.random_range(-radius.min(2.0)..=radius.min(2.0)),
            y: pos.y + 0.5,
            z: pos.z + rng.random_range(-radius.min(2.0)..=radius.min(2.0)),
        };
        let _ = spawn_coin_entity(ctx, world, drop_pos, &stack, None);
    }

    let amount_s = amount.to_string();
    let radius_s = format!("{radius:.1}");
    inv.reply(&locale.text(
        "command.coins.drop.dropping",
        &[("amount", &amount_s), ("radius", &radius_s), ("target", target)],
    ))?;
    Ok(amount as i32)
}

fn cmd_remove(
    this: &MobCoins,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    radius: Option<f64>,
) -> Result<i32> {
    let locale = this.locale();
    let item_key = Key::of("minecraft:item")?;
    let worlds: Vec<_> = match inv.world() {
        Some(w) => vec![w],
        None => World::all()?.into_iter().map(|w| w.0).collect(),
    };
    let center = inv.position();
    let search_radius = radius.unwrap_or(256.0);

    let mut removed = 0u32;
    for w in worlds {
        let entities = ctx.world(w).entities_near(center, search_radius, item_key)?;
        for entity_uuid in entities {
            let is_coin = ctx
                .entity(entity_uuid)
                .slot("contents")
                .or_else(|_| ctx.entity(entity_uuid).slot("weapon.mainhand"))
                .ok()
                .is_some_and(|stack| is_coin_handle(stack.handle()))
                || ctx
                    .entity(entity_uuid)
                    .nbt()
                    .ok()
                    .is_some_and(|snbt| snbt.contains("mobcoins:coin_"));
            if is_coin && ctx.entity(entity_uuid).remove().is_ok() {
                removed += 1;
            }
        }
    }

    let removed_s = removed.to_string();
    inv.reply(&locale.text("command.coins.remove.removed", &[("amount", &removed_s)]))?;
    Ok(removed as i32)
}

fn cmd_withdraw(
    this: &MobCoins,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    count: u32,
) -> Result<i32> {
    let player = match inv.sender() {
        Sender::Player(uuid) => Player::new(uuid),
        _ => return Err(Error::msg("only players can withdraw coins")),
    };
    let cfg = this.config();
    let locale = this.locale();

    if !this.is_enabled() || !cfg.enable_withdraw {
        inv.reply(&locale.text("command.withdraw.disabled", &[]))?;
        return Ok(0);
    }

    if let Some(world_name) = this.player_world_name(player)
        && cfg.is_world_disabled(&world_name)
    {
        inv.reply(&locale.text("general.disabled", &[]))?;
        return Ok(0);
    }

    let raw_worth = inv.float("worth").unwrap_or(0.0);
    let balance = economy::balance(player.uuid())
        .map_err(|e| Error::msg(format!("economy service unavailable: {e}")))?;

    let plan = match compute_withdraw_plan(
        raw_worth,
        count,
        balance,
        cfg.max_withdraw_amount,
        cfg.effective_decimals(),
    ) {
        Ok(p) => p,
        Err(WithdrawError::InvalidWorth) => {
            inv.reply(&locale.text(
                "command.invalid_number",
                &[("type", locale.raw("word.value"))],
            ))?;
            return Ok(0);
        }
        Err(WithdrawError::InvalidAmount) => {
            inv.reply(&locale.text(
                "command.invalid_range",
                &[
                    ("type", locale.raw("word.amount")),
                    ("min", "1"),
                    ("max", "64"),
                ],
            ))?;
            return Ok(0);
        }
        Err(WithdrawError::ExceedsMax { max }) => {
            let max_s = cfg.format_money(max);
            inv.reply(&locale.text(
                "command.invalid_range",
                &[
                    ("type", locale.raw("word.value")),
                    ("min", "0.01"),
                    ("max", &max_s),
                ],
            ))?;
            return Ok(0);
        }
        Err(WithdrawError::InsufficientFunds { balance, total }) => {
            let bal_s = cfg.format_money(balance);
            let tot_s = cfg.format_money(total);
            inv.reply(&Text::mini(&format!(
                "<#FF5555>Insufficient funds: need {}{tot_s}, have {}{bal_s}.",
                cfg.currency_symbol, cfg.currency_symbol
            )))?;
            return Ok(0);
        }
    };

    let outcome = economy::withdraw(player.uuid(), plan.total)?;
    if !outcome.is_done() {
        inv.reply(&Text::mini(&format!(
            "<#FF5555>Withdraw refused: {:?}",
            outcome.refused
        )))?;
        return Ok(0);
    }

    let nonce = (!cfg.effective_stack_coins()).then(|| rand::rng().random::<i64>());
    let coin_stack = build_coin_stack(
        &cfg,
        &locale,
        plan.worth_each,
        plan.count,
        CoinKind::Withdrawn,
        nonce,
    );
    let coin_stack = match coin_stack {
        Ok(s) => s,
        Err(e) => {
            // Refund on item build failure.
            let _ = economy::deposit(player.uuid(), plan.total);
            return Err(e);
        }
    };

    if let Err(give_err) = ctx.player(player.uuid()).give(&coin_stack) {
        // Refund immediately so players never lose money when inventory is full or `give()` fails.
        if let Err(refund_err) = economy::deposit(player.uuid(), plan.total) {
            soulshale_plugin::error!(
                "mobcoins: CRITICAL failed refunding {} to {:?} after give error ({give_err}): {refund_err}",
                plan.total,
                player.uuid()
            );
        }
        inv.reply(&locale.text("command.withdraw.full_inventory", &[]))?;
        return Ok(0);
    }

    let amount_s = cfg.format_money(plan.total);
    this.send_positioned_message(
        player,
        cfg.withdraw_message_position,
        &cfg.withdraw_message,
        &amount_s,
    );
    inv.reply(&locale.text(
        "command.withdraw.withdrew",
        &[("currency", &cfg.currency_symbol), ("amount", &amount_s)],
    ))?;
    Ok(1)
}
