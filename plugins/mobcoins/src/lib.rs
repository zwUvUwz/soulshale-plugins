//! `mobcoins` — native Rust plugin inspired by `Coins`.
//!
//! Pure `soulshale.services::Economy` consumer: never stores player balances itself.
//! Reads existing `Coins/config.yml` and `Coins/locale/<lang>.json` (sibling to `data_dir()`,
//! falling back to `plugins/mobcoins/`) and implements all 12 verified gameplay mechanics.

pub mod coin_item;
pub mod commands;
pub mod config;
pub mod economy;
pub mod locale;
pub mod mechanics;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::{Mutex, RwLock};
use rand::Rng;
use soulshale_plugin::abi::events::{interact, spawn_reason, transform_reason};
use soulshale_plugin::abi::players::{player_flag, sound_source};
use soulshale_plugin::abi::{self, Vec3, WorldHandle, status};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{BlockState, Concurrent};

use crate::coin_item::{
    CoinKind, build_coin_stack, clear_item_handle, is_coin_handle, read_coin_tags_handle,
    spawn_coin_entity,
};
use crate::config::{CoinsConfig, MessagePosition, normalize_key};
use crate::locale::{Locale, format_template};
use crate::mechanics::{
    DamageTracker, LocationKey, LocationLimiter, OriginTracker, compute_death_loss,
    compute_drop_coin, extract_enchant_level, resolve_permission_multiplier, roll_range,
    round_to_decimals, same_ip, should_mob_drop_coins,
};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "mobcoins";
/// Reported plugin version.
pub const PLUGIN_VERSION: &str = "1.16.4-rust-0.1.0";

/// Returns current UNIX time in seconds as `f64`.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Main concurrent plugin state for `mobcoins`.
#[derive(Debug)]
pub struct MobCoins {
    data_dir: RwLock<Option<PathBuf>>,
    config: RwLock<CoinsConfig>,
    locale: RwLock<Locale>,
    enabled: AtomicBool,
    damage: Mutex<DamageTracker>,
    origins: Mutex<OriginTracker>,
    location_limiter: Mutex<LocationLimiter>,
    player_ips: RwLock<HashMap<u128, String>>,
}

impl Default for MobCoins {
    fn default() -> Self {
        Self {
            data_dir: RwLock::new(None),
            config: RwLock::new(CoinsConfig::default()),
            locale: RwLock::new(Locale::default()),
            enabled: AtomicBool::new(true),
            damage: Mutex::new(DamageTracker::new()),
            origins: Mutex::new(OriginTracker::new()),
            location_limiter: Mutex::new(LocationLimiter::new()),
            player_ips: RwLock::new(HashMap::new()),
        }
    }
}

impl MobCoins {
    /// Snapshot of the active configuration.
    pub fn config(&self) -> CoinsConfig {
        self.config.read().clone()
    }

    /// Snapshot of the active locale.
    pub fn locale(&self) -> Locale {
        self.locale.read().clone()
    }

    /// Whether coin drops and `/withdraw` are globally enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    /// Toggles global enabled state and returns the new value.
    pub fn toggle_enabled(&self) -> bool {
        let prev = self.enabled.fetch_xor(true, Ordering::AcqRel);
        !prev
    }

    /// Resolves the active locale directory (`../Coins/locale` or `<data_dir>/locale`).
    pub fn locale_dir(&self) -> Option<PathBuf> {
        let dir = self.data_dir.read().clone()?;
        CoinsConfig::resolve_locale_dir(&dir)
    }

    /// Reloads `config.yml` and `locale/<lang>.json`, returning non-fatal warnings.
    pub fn reload_config_and_locale(&self) -> Vec<String> {
        let Some(dir) = self.data_dir.read().clone() else {
            return vec!["plugin data_dir unavailable; keeping current config".to_owned()];
        };
        let (cfg, path, mut warnings) = CoinsConfig::load_from_data_dir(&dir);
        let locale_dir = CoinsConfig::resolve_locale_dir(&dir);
        let (loc, loc_warnings) = Locale::load(locale_dir.as_deref(), &cfg.locale);
        warnings.extend(loc_warnings);

        if let Some(p) = path {
            soulshale_plugin::info!(
                "mobcoins loaded config from {} (locale: {}, {} blocks, {} mob multipliers)",
                p.display(),
                loc.lang(),
                cfg.block_drop_keys().len(),
                cfg.mob_multiplier.len(),
            );
        }
        *self.config.write() = cfg;
        *self.locale.write() = loc;
        warnings
    }

    /// Changes the active language without overwriting `config.yml`.
    pub fn set_language(&self, lang: &str) -> Vec<String> {
        let locale_dir = self.locale_dir();
        let (loc, warnings) = Locale::load(locale_dir.as_deref(), lang);
        *self.locale.write() = loc;
        self.config.write().locale = lang.to_owned();
        warnings
    }

    /// Returns the world folder or dimension name for a handle.
    pub fn world_name(&self, world: WorldHandle) -> Option<String> {
        let mut name = None;
        let _ = World(world).info(|info| {
            // SAFETY: host lends `info.folder` for the duration of this closure.
            let folder = unsafe { abi_support::ffi::read_str(info.folder) }.unwrap_or("");
            // SAFETY: host lends `info.dimension` for the duration of this closure.
            let dim = unsafe { abi_support::ffi::read_str(info.dimension) }.unwrap_or("");
            let chosen = if !folder.is_empty() { folder } else { dim };
            if !chosen.is_empty() {
                name = Some(chosen.to_owned());
            }
        });
        name
    }

    /// Returns the world name of an online player.
    pub fn player_world_name(&self, player: Player) -> Option<String> {
        let info = player.info().ok()?;
        self.world_name(info.world)
    }

    /// Checks whether a world is disabled in the active config.
    pub fn is_world_disabled(&self, world: WorldHandle, cfg: &CoinsConfig) -> bool {
        self.world_name(world)
            .is_some_and(|name| cfg.is_world_disabled(&name))
    }

    /// Looks up a player's current IP address (cached from join/client info).
    pub fn player_ip(&self, player_uuid: Uuid) -> Option<String> {
        let mut addr = None;
        let _ = Player::new(player_uuid).client(|info| {
            // SAFETY: host lends `info.address` for the call.
            if let Ok(s) = unsafe { abi_support::ffi::read_str(info.address) }
                && !s.is_empty()
            {
                addr = Some(s.to_owned());
            }
        });
        if let Some(ref ip) = addr {
            self.player_ips.write().insert(player_uuid.to_u128(), ip.clone());
            return addr;
        }
        self.player_ips.read().get(&player_uuid.to_u128()).cloned()
    }

    /// Sends a formatted pickup/withdraw/death message to the configured screen position.
    pub fn send_positioned_message(
        &self,
        player: Player,
        position: MessagePosition,
        template: &str,
        formatted_amount: &str,
    ) {
        let cfg = self.config();
        let text = format_template(
            template,
            &[
                ("currency", &cfg.currency_symbol),
                ("amount", formatted_amount),
            ],
        );
        match position {
            MessagePosition::ActionBar => {
                let _ = player.action_bar(text);
            }
            MessagePosition::Subtitle => {
                let _ = player.title(&Text::plain(""), &text, 5, 35, 10);
            }
            MessagePosition::Title => {
                let _ = player.title(&text, &Text::plain(""), 5, 35, 10);
            }
            MessagePosition::Chat => {
                let _ = player.send(text);
            }
        }
    }

    /// Plays the configured pickup sound at the player's location.
    pub fn play_pickup_sound(&self, player: Player, cfg: &CoinsConfig) {
        if !cfg.pickup_sound {
            return;
        }
        let pos = player.position().map(|p| p.pos).unwrap_or(Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        });
        let _ = player.sound(
            &cfg.sound_name,
            sound_source::PLAYER,
            pos,
            cfg.sound_volume,
            cfg.sound_pitch,
        );
    }

    /// Safely checks whether an online player has a permission node.
    fn has_perm(player_uuid: Uuid, node: &str) -> bool {
        Player::new(player_uuid).has_permission(node).unwrap_or(false)
    }

    /// Reads the level of `enchant_id` on a player's main-hand item.
    /// Returns `0` cleanly on any lookup failure (including cross-entity `WrongOwner`).
    fn mainhand_enchant_level(ctx: &Ctx<'_>, player_uuid: Uuid, enchant_id: &str) -> u32 {
        let Ok(stack) = ctx.player(player_uuid).slot("weapon.mainhand") else {
            return 0;
        };
        if stack.is_empty() {
            return 0;
        }
        let Ok(snbt) = stack.component("minecraft:enchantments") else {
            return 0;
        };
        extract_enchant_level(&snbt, enchant_id)
    }

    /// Checks whether a UUID belongs to an online player.
    fn is_online_player(uuid: Uuid) -> bool {
        uuid.to_u128() != 0 && Player::new(uuid).info().is_ok()
    }

    /// Checks whether a crafting/anvil inventory currently holds any coin item.
    fn menu_has_coin_input(ctx: &Ctx<'_>, player_uuid: Uuid, slot_range: std::ops::RangeInclusive<u32>) -> bool {
        for slot in slot_range {
            if let Ok(stack) = ctx.player(player_uuid).menu_slot(slot)
                && is_coin_handle(stack.handle())
            {
                return true;
            }
        }
        false
    }

    /// Deposits a pre-validated coin amount into `player`'s economy balance with feedback.
    fn deposit_coin_amount(
        &self,
        player_uuid: Uuid,
        raw_total: f64,
        cfg: &CoinsConfig,
    ) -> bool {
        let total = round_to_decimals(raw_total, cfg.effective_decimals());
        if total <= 0.0 || !total.is_finite() {
            return false;
        }
        match economy::deposit(player_uuid, total) {
            Ok(outcome) if outcome.is_done() => {
                let player = Player::new(player_uuid);
                let amount_s = cfg.format_money(total);
                self.send_positioned_message(
                    player,
                    cfg.pickup_message_position,
                    &cfg.pickup_message,
                    &amount_s,
                );
                self.play_pickup_sound(player, cfg);
                true
            }
            Ok(outcome) => {
                soulshale_plugin::warn!(
                    "mobcoins deposit refused for player {:?}: {:?}",
                    player_uuid,
                    outcome.refused
                );
                false
            }
            Err(e) => {
                soulshale_plugin::warn!("mobcoins economy deposit failed: {e}");
                false
            }
        }
    }

    /// Deposits a physical coin stack worth into `player`'s economy balance with feedback.
    #[allow(dead_code)]
    fn deposit_coin_stack(
        &self,
        player_uuid: Uuid,
        stack_handle: abi::ItemStack,
        count: u32,
        cfg: &CoinsConfig,
    ) -> bool {
        let Some(meta) = read_coin_tags_handle(stack_handle) else {
            return false;
        };
        self.deposit_coin_amount(player_uuid, meta.total_value(count), cfg)
    }

    /// Spawns coin items according to `worth_each`, `count`, and `stack-coins` settings.
    #[allow(clippy::too_many_arguments)]
    fn spawn_drop_coins(
        &self,
        ctx: &Ctx<'_>,
        world: WorldHandle,
        pos: Vec3,
        worth_each: f64,
        count: u32,
        cfg: &CoinsConfig,
        locale: &Locale,
    ) {
        if worth_each <= 0.0 || count == 0 {
            return;
        }
        let mut rng = rand::rng();
        if cfg.effective_stack_coins() {
            if let Ok(stack) = build_coin_stack(cfg, locale, worth_each, count, CoinKind::Dropped, None) {
                let _ = spawn_coin_entity(ctx, world, pos, &stack, None);
            }
        } else {
            for _ in 0..count {
                let nonce = rng.random::<i64>();
                if let Ok(stack) =
                    build_coin_stack(cfg, locale, worth_each, 1, CoinKind::Dropped, Some(nonce))
                {
                    let jitter = Vec3 {
                        x: rng.random_range(-0.08..=0.08),
                        y: rng.random_range(0.10..=0.22),
                        z: rng.random_range(-0.08..=0.08),
                    };
                    let _ = spawn_coin_entity(ctx, world, pos, &stack, Some(jitter));
                }
            }
        }
    }
}

/// Wraps a handler closure with `abi_support::ffi::catch_status_logged` so panics never escape.
fn run_guarded(scope: &str, f: impl FnOnce() -> Result<()>) -> Result<()> {
    let mut err_out: Option<Error> = None;
    let code = abi_support::ffi::catch_status_logged(scope, || match f() {
        Ok(()) => status::OK,
        Err(e) => {
            err_out = Some(e);
            status::OK
        }
    });
    if code == status::PANICKED {
        return Err(Error::msg(format!("panic contained in {scope}")));
    }
    match err_out {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn register_permissions(load: &mut Load<MobCoins, Concurrent>) -> Result<()> {
    const OP_PERMS: &[&str] = &[
        "mobcoins.command.reload",
        "mobcoins.command.settings",
        "mobcoins.command.drop",
        "mobcoins.command.remove",
        "mobcoins.command.language",
        "mobcoins.command.version",
        "mobcoins.command.toggle",
        "mobcoins.bypass.lose_on_death",
        "mobcoins.bypass.percentage_hit",
        "mobcoins.bypass.location_limit",
        "mobcoins.drop.spawner_mobs",
        "mobcoins.drop.split_mobs",
    ];
    for node in OP_PERMS {
        load.permission(node, PermissionDefault::Op)?;
    }

    const TRUE_PERMS: &[&str] = &[
        "mobcoins.command",
        "mobcoins.withdraw",
        "mobcoins.drop.hostile_mobs",
        "mobcoins.drop.passive_mobs",
        "mobcoins.drop.players",
    ];
    for node in TRUE_PERMS {
        load.permission(node, PermissionDefault::True)?;
    }

    load.permission("mobcoins.disable", PermissionDefault::False)?;
    for &lvl in mechanics::MULTIPLIER_LEVELS {
        load.permission(&format!("mobcoins.multiplier.{lvl}"), PermissionDefault::False)?;
    }
    Ok(())
}

fn subscribe_events(load: &mut Load<MobCoins, Concurrent>) -> Result<()> {
    // Cache player IPs on join and clear on leave.
    load.on::<event::PlayerJoin>().handle(|this, _ctx, e| {
        run_guarded("mobcoins::player_join", || {
            let _ = this.player_ip(e.player());
            Ok(())
        })
    })?;

    load.on::<event::PlayerLeave>().handle(|this, _ctx, e| {
        run_guarded("mobcoins::player_leave", || {
            this.player_ips.write().remove(&e.player().to_u128());
            Ok(())
        })
    })?;

    // 1. ENTITY_SPAWN: tag mobs spawned from spawners / trial spawners.
    load.on::<event::EntitySpawn>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|this, _ctx, e| {
            run_guarded("mobcoins::entity_spawn", || {
                let reason = e.reason();
                if reason == spawn_reason::SPAWNER || reason == spawn_reason::TRIAL_SPAWNER {
                    this.origins.lock().mark_spawner(e.entity().to_u128(), now_secs());
                }
                Ok(())
            })
        })?;

    // 2. ENTITY_TRANSFORM: tag slime/magma-cube split children.
    load.on::<event::EntityTransform>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|this, _ctx, e| {
            run_guarded("mobcoins::entity_transform", || {
                if e.reason() == transform_reason::SPLIT {
                    this.origins
                        .lock()
                        .mark_split(e.new_entity().to_u128(), now_secs());
                }
                Ok(())
            })
        })?;

    // 3. ENTITY_DAMAGE: track per-entity damage attribution per player.
    load.on::<event::EntityDamage>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|this, _ctx, e| {
            run_guarded("mobcoins::entity_damage", || {
                let dmg = f64::from(e.amount());
                if dmg <= 0.0 || !dmg.is_finite() {
                    return Ok(());
                }
                let attacker = e.attacker();
                let attacker_player = MobCoins::is_online_player(attacker).then(|| attacker.to_u128());
                this.damage
                    .lock()
                    .record_damage(e.entity().to_u128(), attacker_player, dmg, now_secs());
                Ok(())
            })
        })?;

    // 4. ENTITY_DEATH: compute mob coin drop (attribution, origin, multiplier, looting, location limit).
    load.on::<event::EntityDeath>()
        .priority(Priority::MONITOR)
        .handle(|this, ctx, e| {
            run_guarded("mobcoins::entity_death", || {
                let entity_id = e.entity().to_u128();
                let origin = this.origins.lock().take(entity_id);
                let damage_record = this.damage.lock().take_entity(entity_id);

                if !this.is_enabled() {
                    return Ok(());
                }
                let cfg = this.config();
                let world = e.world();
                if this.is_world_disabled(world, &cfg) {
                    return Ok(());
                }

                let kind_name = Key::from_raw(e.kind())
                    .name()
                    .unwrap_or_default();
                let normalized = normalize_key(&kind_name);

                // Player deaths (both `lose-on-death` and PvP coin drops) are handled exclusively in PLAYER_DEATH.
                if normalized == "minecraft:player" {
                    return Ok(());
                }

                let killer = e.killer();
                let has_player_killer = MobCoins::is_online_player(killer);
                if !has_player_killer && !cfg.drop_with_any_death {
                    return Ok(());
                }

                // Damage attribution check (>= percentage-player-hit).
                if has_player_killer
                    && !MobCoins::has_perm(killer, "mobcoins.bypass.percentage_hit")
                    && cfg.percentage_player_hit > 0.0
                {
                    let meets = damage_record
                        .as_ref()
                        .is_some_and(|r| r.meets_threshold(killer.to_u128(), cfg.percentage_player_hit));
                    if !meets {
                        return Ok(());
                    }
                }

                let Some(mob_mult) = should_mob_drop_coins(
                    &normalized,
                    origin,
                    cfg.hostile_drop,
                    cfg.passive_drop,
                    cfg.spawner_drop,
                    cfg.prevent_splits,
                    cfg.mob_multiplier_for(&normalized),
                    has_player_killer && MobCoins::has_perm(killer, "mobcoins.drop.spawner_mobs"),
                    has_player_killer && MobCoins::has_perm(killer, "mobcoins.drop.split_mobs"),
                    has_player_killer && MobCoins::has_perm(killer, "mobcoins.drop.hostile_mobs"),
                    has_player_killer && MobCoins::has_perm(killer, "mobcoins.drop.passive_mobs"),
                    has_player_killer && MobCoins::has_perm(killer, "mobcoins.disable"),
                ) else {
                    return Ok(());
                };

                let mut rng = rand::rng();
                if rng.random::<f64>() > cfg.drop_chance {
                    return Ok(());
                }

                let loc = ctx.entity(e.entity()).location().ok().map(|l| l.pos);
                let Some(drop_pos) = loc else {
                    return Ok(());
                };

                // Enforce rolling location rate limit unless bypassed.
                if cfg.limit_for_location > 0
                    && !(has_player_killer && MobCoins::has_perm(killer, "mobcoins.bypass.location_limit"))
                {
                    let wname = this.world_name(world).unwrap_or_else(|| "world".to_owned());
                    let key = LocationKey::from_pos(wname, drop_pos.x, drop_pos.y, drop_pos.z);
                    let window_secs = cfg.location_limit_hours * 3600.0;
                    if !this.location_limiter.lock().allow_and_record(
                        key,
                        cfg.limit_for_location,
                        window_secs,
                        now_secs(),
                    ) {
                        return Ok(());
                    }
                }

                let perm_mult = if has_player_killer {
                    resolve_permission_multiplier(|n| MobCoins::has_perm(killer, n))
                } else {
                    1.0
                };
                let looting = if has_player_killer {
                    // Only read killer's slot when the event context owns it; avoid cross-entity
                    // WrongOwner errors inside `EntityDeath` (fired on the dead mob's owner).
                    MobCoins::mainhand_enchant_level(ctx, killer, "minecraft:looting")
                } else {
                    0
                };

                let base = roll_range(cfg.money_amount, &mut rng);
                let (worth_each, count) = compute_drop_coin(
                    base,
                    mob_mult,
                    perm_mult,
                    looting,
                    cfg.enchant_increment,
                    cfg.effective_decimals(),
                    cfg.drop_each_coin,
                );
                let locale = this.locale();
                this.spawn_drop_coins(ctx, world, drop_pos, worth_each, count, &cfg, &locale);
                Ok(())
            })
        })?;

    // 5. BLOCK_DROP: ore/spawner mining drops with Silk Touch block & Fortune bonus.
    load.on::<event::BlockDrop>()
        .priority(Priority::MONITOR)
        .ignore_cancelled()
        .handle(|this, ctx, e| {
            run_guarded("mobcoins::block_drop", || {
                if !this.is_enabled() {
                    return Ok(());
                }
                let player_uuid = e.player();
                if player_uuid.to_u128() == 0 {
                    return Ok(());
                }
                let cfg = this.config();
                let world = e.world();
                if this.is_world_disabled(world, &cfg) || cfg.mine_percentage <= 0.0 {
                    return Ok(());
                }
                if MobCoins::has_perm(player_uuid, "mobcoins.disable") {
                    return Ok(());
                }

                let block_key = BlockState(e.state())
                    .kind()
                    .and_then(Key::name)
                    .unwrap_or_default();
                let normalized_block = normalize_key(&block_key);
                let Some(block_mult) = cfg.block_drop_multiplier_for(&normalized_block) else {
                    return Ok(());
                };

                // Block Silk Touch so players cannot place & re-mine ores for infinite coins.
                if MobCoins::mainhand_enchant_level(ctx, player_uuid, "minecraft:silk_touch") > 0 {
                    return Ok(());
                }

                // Coins rule: only drop when the block drops something different than itself (except spawners).
                if normalized_block != "minecraft:spawner" {
                    let drops = e.drops();
                    if !drops.is_empty()
                        && drops.iter().all(|d| {
                            d.kind()
                                .and_then(Key::name)
                                .is_ok_and(|k| normalize_key(&k) == normalized_block)
                        })
                    {
                        return Ok(());
                    }
                }

                let mut rng = rand::rng();
                if rng.random::<f64>() > cfg.mine_percentage {
                    return Ok(());
                }

                let fortune = MobCoins::mainhand_enchant_level(ctx, player_uuid, "minecraft:fortune");
                let perm_mult = resolve_permission_multiplier(|n| MobCoins::has_perm(player_uuid, n));
                let base = roll_range(cfg.money_amount, &mut rng);
                let (worth_each, count) = compute_drop_coin(
                    base,
                    block_mult,
                    perm_mult,
                    fortune,
                    cfg.enchant_increment,
                    cfg.effective_decimals(),
                    cfg.drop_each_coin,
                );
                let pos = e.pos();
                let drop_pos = Vec3 {
                    x: f64::from(pos.x) + 0.5,
                    y: f64::from(pos.y) + 0.5,
                    z: f64::from(pos.z) + 0.5,
                };
                let locale = this.locale();
                this.spawn_drop_coins(ctx, world, drop_pos, worth_each, count, &cfg, &locale);
                Ok(())
            })
        })?;

    // 6. ENTITY_PICKUP_ITEM: detect physical coin items, auto-deposit into Economy service.
    load.on::<event::EntityPickupItem>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|this, ctx, e| {
            run_guarded("mobcoins::entity_pickup_item", || {
                let stack_handle = e.item().handle();
                if !is_coin_handle(stack_handle) {
                    return Ok(());
                }
                let picker = e.entity();
                // Prevent non-player mobs from picking up physical coin items.
                if !MobCoins::is_online_player(picker) {
                    e.cancel();
                    return Ok(());
                }
                let cfg = this.config();
                let count = e.count().max(1);
                // Snapshot coin metadata BEFORE removing entity, then remove entity FIRST so a
                // failed/raced `remove()` can never pay the player while leaving the item alive.
                let Some(meta) = read_coin_tags_handle(stack_handle) else {
                    return Ok(());
                };
                let total = meta.total_value(count);
                if total <= 0.0 || !total.is_finite() {
                    return Ok(());
                }
                e.cancel();
                if let Err(err) = ctx.entity(e.item_entity()).remove() {
                    soulshale_plugin::warn!("mobcoins: pickup remove failed, skipping deposit: {err}");
                    return Ok(());
                }
                if !this.deposit_coin_amount(picker, total, &cfg) {
                    soulshale_plugin::warn!(
                        "mobcoins: deposit failed after pickup removal (player={:?}, amount={total}); dropping coin back",
                        picker
                    );
                    if let Ok(loc) = ctx.entity(picker).location()
                        && let Ok(stack) = coin_item::build_coin_stack(
                            &cfg,
                            &this.locale(),
                            meta.worth,
                            count,
                            meta.kind,
                            meta.nonce,
                        )
                    {
                        let _ = coin_item::spawn_coin_entity(ctx, loc.world, loc.pos, &stack, None);
                    }
                }
                Ok(())
            })
        })?;

    // 7. INVENTORY_PICKUP_ITEM: block hoppers/hopper-minecarts from picking up dropped coins.
    load.on::<event::InventoryPickupItem>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|this, _ctx, e| {
            run_guarded("mobcoins::inventory_pickup_item", || {
                let cfg = this.config();
                if !cfg.disable_hoppers {
                    return Ok(());
                }
                if let Some(meta) = read_coin_tags_handle(e.item().handle())
                    && meta.kind == CoinKind::Dropped
                {
                    e.cancel();
                }
                Ok(())
            })
        })?;

    // 8. ANVIL_PREPARE: block renaming/combining physical coins unless `allow-name-change`.
    load.on::<event::AnvilPrepare>()
        .priority(Priority::HIGH)
        .handle(|this, ctx, e| {
            run_guarded("mobcoins::anvil_prepare", || {
                let cfg = this.config();
                if cfg.allow_name_change {
                    return Ok(());
                }
                let is_coin = is_coin_handle(e.result().handle())
                    || MobCoins::menu_has_coin_input(ctx, e.player(), 0..=1);
                if is_coin {
                    let _ = clear_item_handle(e.result().handle());
                    e.set_cost(0);
                }
                Ok(())
            })
        })?;

    // 9. CRAFT_PREPARE: block using physical coins in crafting grids unless `allow-modification`.
    load.on::<event::CraftPrepare>()
        .priority(Priority::HIGH)
        .handle(|this, ctx, e| {
            run_guarded("mobcoins::craft_prepare", || {
                let cfg = this.config();
                if cfg.allow_modification {
                    return Ok(());
                }
                if is_coin_handle(e.result().handle())
                    || MobCoins::menu_has_coin_input(ctx, e.player(), 1..=9)
                {
                    let _ = clear_item_handle(e.result().handle());
                }
                Ok(())
            })
        })?;

    // 10. CRAFT_ITEM: safety guard canceling crafting take if coin item is involved.
    load.on::<event::CraftItem>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|this, ctx, e| {
            run_guarded("mobcoins::craft_item", || {
                let cfg = this.config();
                if cfg.allow_modification {
                    return Ok(());
                }
                if is_coin_handle(e.result().handle())
                    || MobCoins::menu_has_coin_input(ctx, e.player(), 1..=9)
                {
                    e.cancel();
                }
                Ok(())
            })
        })?;

    // 11. PLAYER_INTERACT: right-clicking a withdrawn physical coin redeems it into Economy.
    load.on::<event::PlayerInteract>()
        .priority(Priority::HIGH)
        .handle(|this, ctx, e| {
            run_guarded("mobcoins::player_interact", || {
                let action = e.action();
                if action != interact::USE_ITEM && action != interact::USE_ON_BLOCK {
                    return Ok(());
                }
                let stack_handle = e.item().handle();
                let Some(meta) = read_coin_tags_handle(stack_handle) else {
                    return Ok(());
                };
                if meta.kind != CoinKind::Withdrawn {
                    return Ok(());
                }
                let player_uuid = e.player();
                let cfg = this.config();
                let stack_count = e.item().count().unwrap_or(1).max(1);
                let sneaking = ctx
                    .player(player_uuid)
                    .state()
                    .is_ok_and(|s| (s.flags & player_flag::SNEAKING) != 0);
                let redeem_count = if sneaking { stack_count } else { 1 };

                let total = meta.total_value(redeem_count);
                if total <= 0.0 || !total.is_finite() {
                    return Ok(());
                }
                let slot_name = if e.hand() == abi::hand::OFF {
                    "weapon.offhand"
                } else {
                    "weapon.mainhand"
                };
                // Save original stack so we can restore it if economy deposit fails.
                let original_stack = e.item().to_owned().ok();
                e.cancel();
                let consume_res = if redeem_count >= stack_count {
                    let empty = ItemStack::from_handle(abi::item_stack::EMPTY);
                    ctx.player(player_uuid).set_slot(slot_name, &empty)
                } else if let Ok(updated) = e.item().to_owned() {
                    let _ = updated.set_count(stack_count - redeem_count);
                    ctx.player(player_uuid).set_slot(slot_name, &updated)
                } else {
                    Err(Error::msg("cannot clone coin stack"))
                };
                if let Err(err) = consume_res {
                    soulshale_plugin::warn!("mobcoins: redeem slot update failed, skipping deposit: {err}");
                    return Ok(());
                }
                if !this.deposit_coin_amount(player_uuid, total, &cfg)
                    && let Some(orig) = original_stack
                {
                    let _ = ctx.player(player_uuid).set_slot(slot_name, &orig);
                }
                Ok(())
            })
        })?;

    // 12. PLAYER_DEATH: handle `lose-on-death` deduction + optional drop AND PvP anti-alt reward.
    load.on::<event::PlayerDeath>()
        .priority(Priority::MONITOR)
        .handle(|this, ctx, e| {
            run_guarded("mobcoins::player_death", || {
                let victim = e.player();
                let victim_id = victim.to_u128();
                let _ = this.origins.lock().take(victim_id);
                let _ = this.damage.lock().take_entity(victim_id);

                if !this.is_enabled() {
                    return Ok(());
                }
                let cfg = this.config();
                let world = e.world();
                if this.is_world_disabled(world, &cfg) {
                    return Ok(());
                }

                let death_pos = ctx.entity(victim).location().ok().map(|l| l.pos);
                let locale = this.locale();
                let mut rng = rand::rng();

                // (a) Apply `lose-on-death` balance deduction.
                if cfg.lose_on_death && !MobCoins::has_perm(victim, "mobcoins.bypass.lose_on_death")
                    && let Ok(bal) = economy::balance(victim)
                {
                    let loss = compute_death_loss(
                        bal,
                        cfg.money_taken,
                        cfg.take_percentage,
                        cfg.effective_decimals(),
                        &mut rng,
                    );
                    if loss > 0.0
                        && economy::withdraw(victim, loss).is_ok_and(|o| o.is_done())
                    {
                        let loss_s = cfg.format_money(loss);
                        this.send_positioned_message(
                            Player::new(victim),
                            cfg.death_message_position,
                            &cfg.death_message,
                            &loss_s,
                        );
                        if cfg.drop_on_death
                            && let Some(pos) = death_pos
                        {
                            this.spawn_drop_coins(ctx, world, pos, loss, 1, &cfg, &locale);
                        }
                    }
                }

                // (b) Handle PvP coin drop with `prevent-alts` IP check.
                let killer = e.killer();
                if killer.to_u128() != 0
                    && killer.to_u128() != victim_id
                    && MobCoins::is_online_player(killer)
                    && (cfg.player_drop || MobCoins::has_perm(killer, "mobcoins.drop.players"))
                    && !MobCoins::has_perm(killer, "mobcoins.disable")
                {
                    let is_alt = cfg.prevent_alts
                        && match (this.player_ip(victim), this.player_ip(killer)) {
                            (Some(vip), Some(kip)) => same_ip(&vip, &kip),
                            _ => false,
                        };
                    if !is_alt && rng.random::<f64>() <= cfg.drop_chance
                        && let Some(pos) = death_pos
                    {
                        let mob_mult = cfg.mob_multiplier_for("minecraft:player").unwrap_or(1.0);
                        if mob_mult > 0.0 {
                            let perm_mult =
                                resolve_permission_multiplier(|n| MobCoins::has_perm(killer, n));
                            let looting =
                                MobCoins::mainhand_enchant_level(ctx, killer, "minecraft:looting");
                            let base = roll_range(cfg.money_amount, &mut rng);
                            let (worth_each, count) = compute_drop_coin(
                                base,
                                mob_mult,
                                perm_mult,
                                looting,
                                cfg.enchant_increment,
                                cfg.effective_decimals(),
                                cfg.drop_each_coin,
                            );
                            this.spawn_drop_coins(ctx, world, pos, worth_each, count, &cfg, &locale);
                        }
                    }
                }

                Ok(())
            })
        })?;

    Ok(())
}

impl ConcurrentPlugin for MobCoins {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        register_permissions(load)?;
        commands::register_commands(load)?;
        subscribe_events(load)?;
        Ok(Self::default())
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("mobcoins.disable", "Tắt nhận coin khi giết mob/người chơi", "Disable coin drops from killing mobs/players", "/mcoins", 0);
        abi_support::perms::register_perm_meta("mobcoins.command", "Sử dụng lệnh xem và quản lý coin cơ bản", "Use basic coin command", "/mcoins", 1);
        abi_support::perms::register_perm_meta("mobcoins.command.reload", "Tải lại cấu hình và ngôn ngữ MobCoins", "Reload MobCoins config and locale", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.command.settings", "Xem và chỉnh cài đặt MobCoins", "View and edit MobCoins settings", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.command.drop", "Thả coin thủ công xuống thế giới", "Manually drop coins into the world", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.command.remove", "Xóa coin đang rơi trên thế giới", "Remove dropped coins from the world", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.command.language", "Đổi ngôn ngữ hiển thị MobCoins", "Change MobCoins display language", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.command.version", "Xem phiên bản plugin MobCoins", "View MobCoins plugin version", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.command.toggle", "Bật/tắt hệ thống rơi coin toàn máy chủ", "Toggle global coin drop system", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.withdraw", "Rút coin thành vật phẩm trong túi đồ", "Withdraw coins as inventory items", "/withdraw", 1);
        abi_support::perms::register_perm_meta("mobcoins.bypass.lose_on_death", "Không bị mất coin khi chết", "Bypass losing coins on death", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.bypass.percentage_hit", "Bỏ qua trừ phần trăm coin khi trúng đòn", "Bypass coin percentage loss on hit", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.bypass.location_limit", "Bỏ qua giới hạn rơi coin theo khu vực", "Bypass location-based coin drop limit", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.drop.hostile_mobs", "Cho phép mob thù địch rơi coin", "Allow hostile mobs to drop coins", "/mcoins", 1);
        abi_support::perms::register_perm_meta("mobcoins.drop.passive_mobs", "Cho phép mob hiền lành rơi coin", "Allow passive mobs to drop coins", "/mcoins", 1);
        abi_support::perms::register_perm_meta("mobcoins.drop.players", "Cho phép người chơi rơi coin khi bị hạ", "Allow players to drop coins on death", "/mcoins", 1);
        abi_support::perms::register_perm_meta("mobcoins.drop.spawner_mobs", "Cho phép mob từ lồng spawn rơi coin", "Allow spawner mobs to drop coins", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.drop.split_mobs", "Cho phép mob tách đôi (Slime/Magma) rơi coin", "Allow split mobs (Slime/Magma) to drop coins", "/mcoins", 2);
        abi_support::perms::register_perm_meta("mobcoins.multiplier.*", "Hệ số nhân coin nhận được (mức động)", "Coin drop multiplier level (dynamic pattern)", "/mcoins", 0);
        if let Ok(dir) = soulshale_plugin::data_dir() {
            *self.data_dir.write() = Some(dir);
        }
        let warnings = self.reload_config_and_locale();
        for w in warnings {
            soulshale_plugin::warn!("mobcoins startup warning: {w}");
        }
        let econ_state = if economy::is_available() {
            "connected"
        } else {
            "pending (no Economy provider yet)"
        };
        soulshale_plugin::info!("{PLUGIN_ID} v{PLUGIN_VERSION} enabled (economy: {econ_state})");
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.damage.lock().prune(f64::MAX, 0.0);
        self.location_limiter.lock().clear();
        *self.origins.lock() = OriginTracker::new();
        self.player_ips.write().clear();
        soulshale_plugin::info!("{PLUGIN_ID} disabled");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent MobCoins);

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rand::SeedableRng;
    use rand::rngs::StdRng;

    use super::*;
    use crate::coin_item::{CoinKind, CoinMetadata};
    use crate::config::{CoinsConfig, RangeF64, default_block_drops};
    use crate::locale::{Locale, expand_coins_tags};
    use crate::mechanics::{
        DamageTracker, LocationKey, LocationLimiter, MobOrigin, WithdrawError,
        compute_death_loss, compute_drop_coin, compute_withdraw_plan, extract_enchant_level,
        resolve_permission_multiplier, same_ip, should_mob_drop_coins,
    };

    #[test]
    fn plugin_id_matches_manifest() {
        assert_eq!(PLUGIN_ID, "mobcoins");
    }

    #[test]
    fn live_parse_real_coins_config_and_vi_vn_locale() {
        let coins_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\Coins");
        let cfg_path = coins_dir.join("config.yml");
        let vi_path = coins_dir.join("locale").join("vi-VN.json");
        let en_path = coins_dir.join("locale").join("en-US.json");
        assert!(cfg_path.is_file(), "expected real Coins/config.yml at {}", cfg_path.display());
        assert!(vi_path.is_file(), "expected real Coins/locale/vi-VN.json at {}", vi_path.display());

        let yaml = std::fs::read_to_string(&cfg_path).expect("read Coins/config.yml");
        let (cfg, warnings) = CoinsConfig::from_yaml_str(&yaml).expect("parse Coins/config.yml");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

        assert_eq!(cfg.coin_item, "minecraft:sunflower");
        assert!(
            cfg.money_amount.from >= 0.0 && cfg.money_amount.to >= cfg.money_amount.from,
            "invalid money_amount range: {:?}",
            cfg.money_amount
        );
        assert!((cfg.percentage_player_hit - 0.80).abs() < 1e-9);
        assert_eq!(cfg.limit_for_location, 1);
        assert!((cfg.location_limit_hours - 1.0).abs() < 1e-9);
        assert!(cfg.prevent_alts);
        assert!((cfg.enchant_increment - 0.05).abs() < 1e-9);
        assert!((cfg.drop_chance - 0.90).abs() < 1e-9);
        assert!((cfg.mine_percentage - 0.20).abs() < 1e-9);
        assert_eq!(cfg.mob_multiplier_for("ender_dragon"), Some(20.0));
        assert_eq!(cfg.mob_multiplier_for("minecraft:wither"), Some(10.0));
        assert_eq!(cfg.block_drop_keys().len(), 19);
        assert_eq!(cfg.block_drop_multiplier_for("deepslate_diamond_ore"), Some(3.0));
        assert_eq!(cfg.block_drop_multiplier_for("spawner"), Some(5.0));
        assert!(cfg.lose_on_death);
        assert_eq!(cfg.money_taken, RangeF64::new(10.0, 30.0));

        // Check vi-VN + en-US locales load cleanly with real files.
        let (loc_vi, vi_warnings) = Locale::load(Some(&coins_dir.join("locale")), "vi-VN");
        assert!(vi_warnings.is_empty(), "unexpected vi-VN warnings: {vi_warnings:?}");
        assert_eq!(loc_vi.lang(), "vi-VN");
        assert_eq!(loc_vi.len(), 36);
        assert!(loc_vi.raw("command.coins.reload.perform").contains("tải lại"));

        let expanded = expand_coins_tags("<up>↑ <money>$5.00</money></up> <coins>Xu</coins> <var>/coins</var> <down>↓</down>");
        assert!(expanded.contains("<#69FF59>"));
        assert!(expanded.contains("<#FDE047>"));
        assert!(expanded.contains("<#FFC512>"));
        assert!(expanded.contains("<#7DD3FC>"));
        assert!(expanded.contains("<#FF6666>"));

        assert!(en_path.is_file());
        let (loc_fallback, _) = Locale::load(Some(&coins_dir.join("locale")), "nonexistent-XX");
        assert!(loc_fallback.raw("command.withdraw.disabled").contains("disabled"));
    }

    #[test]
    fn range_syntax_supports_dotdot_and_map_and_malformed_never_panics() {
        let yaml = "money-amount: '2.5..9.5'\nmoney-taken: 15\ndrop-chance: 99\n";
        let (cfg, warnings) = CoinsConfig::from_yaml_str(yaml).expect("valid shorthand yaml");
        assert_eq!(cfg.money_amount, RangeF64::new(2.5, 9.5));
        assert_eq!(cfg.money_taken, RangeF64::new(15.0, 15.0));
        assert!((cfg.drop_chance - 1.0).abs() < 1e-9);
        assert!(!warnings.is_empty());

        // Malformed YAML returns Err instead of panicking.
        assert!(CoinsConfig::from_yaml_str("money-amount: [unclosed").is_err());
        assert_eq!(default_block_drops().len(), 19);
    }

    #[test]
    fn damage_attribution_enforces_80_percent_threshold() {
        let mut tracker = DamageTracker::new();
        let mob = 1001;
        let p1 = 1;
        let p2 = 2;

        // Mob took 4.0 fall damage + 16.0 player1 damage -> 80% exactly => allowed.
        tracker.record_damage(mob, None, 4.0, 10.0);
        tracker.record_damage(mob, Some(p1), 16.0, 11.0);
        assert!(tracker.meets_hit_threshold(mob, p1, 0.80));
        assert!(!tracker.meets_hit_threshold(mob, p2, 0.80));

        // 15.0 / 20.0 = 75% => rejected at 80% threshold.
        let mob2 = 1002;
        tracker.record_damage(mob2, None, 5.0, 10.0);
        tracker.record_damage(mob2, Some(p1), 15.0, 11.0);
        assert!(!tracker.meets_hit_threshold(mob2, p1, 0.80));

        // Cleanup on death removes entry.
        assert!(tracker.take_entity(mob).is_some());
        assert!(tracker.take_entity(mob).is_none());
    }

    #[test]
    fn spawner_and_split_mob_filtering_respects_config_and_perms() {
        // Spawner mob blocked by default, allowed with `mobcoins.drop.spawner_mobs`.
        let spawner = MobOrigin {
            spawner: true,
            split: false,
        };
        assert_eq!(
            should_mob_drop_coins(
                "minecraft:zombie", spawner, true, false, false, true, None,
                false, false, false, false, false
            ),
            None
        );
        assert_eq!(
            should_mob_drop_coins(
                "minecraft:zombie", spawner, true, false, false, true, None,
                true, false, false, false, false
            ),
            Some(1.0)
        );

        // Split slime blocked when `prevent-splits=true`, allowed with `mobcoins.drop.split_mobs`.
        let split = MobOrigin {
            spawner: false,
            split: true,
        };
        assert_eq!(
            should_mob_drop_coins(
                "minecraft:slime", split, true, false, false, true, None,
                false, false, false, false, false
            ),
            None
        );
        assert_eq!(
            should_mob_drop_coins(
                "minecraft:slime", split, true, false, false, true, None,
                false, true, false, false, false
            ),
            Some(1.0)
        );

        // Explicit multiplier of 0 disables mob; `mobcoins.disable` disables everything.
        assert_eq!(
            should_mob_drop_coins(
                "minecraft:bat", MobOrigin::default(), true, true, true, false, Some(0.0),
                true, true, true, true, false
            ),
            None
        );
        assert_eq!(
            should_mob_drop_coins(
                "minecraft:ender_dragon", MobOrigin::default(), true, true, true, false, Some(20.0),
                true, true, true, true, true
            ),
            None
        );
    }

    #[test]
    fn silk_touch_and_fortune_snbt_extraction() {
        // Modern 1.21.5+/26.4 flat format.
        let flat = r#"{"minecraft:silk_touch":1,"minecraft:unbreaking":3}"#;
        assert_eq!(extract_enchant_level(flat, "minecraft:silk_touch"), 1);
        assert_eq!(extract_enchant_level(flat, "fortune"), 0);

        // Legacy `{levels:{...}}` format with unquoted short keys and byte/short suffixes.
        let legacy = "{levels:{fortune:3s,looting:2s}}";
        assert_eq!(extract_enchant_level(legacy, "minecraft:fortune"), 3);
        assert_eq!(extract_enchant_level(legacy, "minecraft:looting"), 2);
        assert_eq!(extract_enchant_level(legacy, "silk_touch"), 0);

        // Fortune/looting increment math (+5%/level).
        let (worth, count) = compute_drop_coin(5.0, 2.0, 1.0, 3, 0.05, 2, false);
        assert_eq!(count, 1);
        assert!((worth - 11.5).abs() < 1e-9);

        // `drop-each-coin` converts worth into separate $1 coins.
        let (each_worth, each_count) = compute_drop_coin(5.0, 1.0, 1.0, 0, 0.05, 2, true);
        assert!((each_worth - 1.0).abs() < 1e-9);
        assert_eq!(each_count, 5);
    }

    #[test]
    fn location_rate_limiter_enforces_limit_per_window() {
        let mut limiter = LocationLimiter::new();
        let loc = LocationKey::from_pos("world", 10.4, 64.0, -3.2);

        // Limit 1 per 3600s.
        assert!(limiter.allow_and_record(loc.clone(), 1, 3600.0, 1000.0));
        assert!(!limiter.allow_and_record(loc.clone(), 1, 3600.0, 1005.0));
        assert!(!limiter.allow_and_record(loc.clone(), 1, 3600.0, 4599.0));
        // After 1 hour elapses, allowed again.
        assert!(limiter.allow_and_record(loc.clone(), 1, 3600.0, 4600.0));

        // Limit 0 disables limiter.
        assert!(limiter.allow_and_record(loc, 0, 3600.0, 4600.0));
    }

    #[test]
    fn alt_ip_guard_handles_ipv4_and_ipv6_with_ports() {
        assert!(same_ip("192.168.1.10:50123", "192.168.1.10:54321"));
        assert!(!same_ip("192.168.1.10:50123", "192.168.1.11:50123"));
        assert!(same_ip("[2001:db8::1]:12345", "[2001:DB8::1]:54321"));
        assert!(same_ip("[::1]:25565", "::1"));
        assert!(!same_ip("", "127.0.0.1:25565"));
    }

    #[test]
    fn withdraw_math_and_permission_multiplier() {
        let plan = compute_withdraw_plan(25.555, 4, 500.0, 10_000.0, 2).expect("valid withdraw");
        assert!((plan.worth_each - 25.56).abs() < 1e-9);
        assert_eq!(plan.count, 4);
        assert!((plan.total - 102.24).abs() < 1e-9);

        assert_eq!(
            compute_withdraw_plan(0.0, 1, 500.0, 10_000.0, 2),
            Err(WithdrawError::InvalidWorth)
        );
        assert_eq!(
            compute_withdraw_plan(10.0, 65, 5000.0, 10_000.0, 2),
            Err(WithdrawError::InvalidAmount)
        );
        assert_eq!(
            compute_withdraw_plan(500.0, 25, 20_000.0, 10_000.0, 2),
            Err(WithdrawError::ExceedsMax { max: 10_000.0 })
        );
        assert_eq!(
            compute_withdraw_plan(100.0, 2, 150.0, 10_000.0, 2),
            Err(WithdrawError::InsufficientFunds {
                balance: 150.0,
                total: 200.0,
            })
        );

        let mult = resolve_permission_multiplier(|n| n == "mobcoins.multiplier.3" || n == "mobcoins.multiplier.5");
        assert!((mult - 5.0).abs() < 1e-9);
        assert!((resolve_permission_multiplier(|_| false) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn coin_nbt_tag_roundtrip_dropped_and_withdrawn() {
        let dropped = CoinMetadata::new(7.25, CoinKind::Dropped, Some(42_999));
        let encoded = dropped.encode_bytes();
        let decoded = CoinMetadata::decode_bytes(&encoded).expect("decode dropped");
        assert_eq!(decoded, dropped);
        assert!((decoded.total_value(3) - 21.75).abs() < 1e-9);

        let withdrawn = CoinMetadata::new(100.0, CoinKind::Withdrawn, None);
        let decoded_w = CoinMetadata::decode_bytes(&withdrawn.encode_bytes()).expect("decode withdrawn");
        assert_eq!(decoded_w, withdrawn);

        assert!(CoinMetadata::decode_bytes(b"INVALID").is_none());
    }

    #[test]
    fn lose_on_death_math_flat_percentage_and_clamp() {
        let mut rng = StdRng::seed_from_u64(42);
        // Flat range 10..30 capped at player balance.
        let loss_small = compute_death_loss(5.0, RangeF64::new(10.0, 30.0), false, 2, &mut rng);
        assert!((loss_small - 5.0).abs() < 1e-9);

        let loss_flat = compute_death_loss(1000.0, RangeF64::new(10.0, 30.0), false, 2, &mut rng);
        assert!((10.0..=30.0).contains(&loss_flat));

        // Percentage range 10%..30% of 200 = 20..60.
        let loss_pct = compute_death_loss(200.0, RangeF64::new(10.0, 30.0), true, 2, &mut rng);
        assert!((20.0..=60.0).contains(&loss_pct));

        // Zero balance loses nothing.
        assert_eq!(
            compute_death_loss(0.0, RangeF64::new(10.0, 30.0), false, 2, &mut rng),
            0.0
        );
    }

    #[test]
    fn config_money_formatting_handles_separators_and_decimals() {
        let mut cfg = CoinsConfig::default();
        assert_eq!(cfg.format_money(1234567.89), "1,234,567.89");
        cfg.digit_group_separator = ".".to_owned();
        cfg.digit_decimal_separator = ",".to_owned();
        assert_eq!(cfg.format_money(1234.5), "1.234,50");
        cfg.drop_each_coin = true;
        assert_eq!(cfg.format_money(1234.5), "1.234");
    }

    #[test]
    fn validate_and_clamp_sanitizes_nan_and_inf_config_values() {
        let mut cfg = CoinsConfig::default();
        cfg.drop_chance = f64::NAN;
        cfg.mine_percentage = f64::INFINITY;
        cfg.percentage_player_hit = f64::NEG_INFINITY;
        cfg.max_withdraw_amount = f64::NAN;
        cfg.sound_pitch = f32::INFINITY;
        cfg.sound_volume = f32::NAN;
        let warnings = cfg.validate_and_clamp();
        assert!(warnings.len() >= 6);
        assert!(cfg.drop_chance.is_finite() && (0.0..=1.0).contains(&cfg.drop_chance));
        assert!(cfg.mine_percentage.is_finite() && (0.0..=1.0).contains(&cfg.mine_percentage));
        assert!(cfg.percentage_player_hit.is_finite() && (0.0..=1.0).contains(&cfg.percentage_player_hit));
        assert!(cfg.max_withdraw_amount.is_finite() && cfg.max_withdraw_amount >= 0.0);
        assert!(cfg.sound_pitch.is_finite() && cfg.sound_pitch > 0.0);
        assert!(cfg.sound_volume.is_finite() && cfg.sound_volume >= 0.0);
    }
}
