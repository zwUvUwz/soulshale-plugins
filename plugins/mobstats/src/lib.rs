//! `mobstats` — 1:1 native Rust Soulshale replacement for `custom-mob-attributes-26.1-1.0.0-paper.jar`.
//!
//! Features:
//! - Direct read compatibility with sibling `../custom-mob-attributes/{config.yml,lang.yml}`.
//! - `ENTITY_SPAWN` attribute modifier application honoring `adultsAlsoAffectBabies`,
//!   `all_mobs`, `all_baby_mobs`, per-mob adult/baby overrides, and optional world/biome/reason
//!   filters.
//! - Commands: `/cma` and `/custommobattributes` (`reload`, `status`, `list`, `info <mob>`, `version`).
//! - Permissions: `custommobattributes.admin`, `custommobattributes.reload`.

pub mod config;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::RwLock;
use soulshale_plugin::abi::entities::attribute_op;
use soulshale_plugin::abi::events::spawn_reason;
use soulshale_plugin::abi::{BlockPos, Uuid};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::config::{
    EffectiveStats, LangBundle, MobAttribute, MobStatsConfig, SpawnContext, load_from_disk,
};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "mobstats";

/// Admin wildcard permission (`default: op`).
pub const PERM_ADMIN: &str = "custommobattributes.admin";
/// Reload permission (`default: op`).
pub const PERM_RELOAD: &str = "custommobattributes.reload";

/// Runtime state shared across concurrent entity spawn handlers and commands.
#[derive(Debug)]
pub struct MobStatsState {
    data_dir: PathBuf,
    source_dir: RwLock<PathBuf>,
    config: RwLock<Arc<MobStatsConfig>>,
    lang: RwLock<Arc<LangBundle>>,
    warnings: RwLock<Vec<String>>,
    spawns_seen: AtomicU64,
    mobs_modified: AtomicU64,
    modifiers_applied: AtomicU64,
}

impl MobStatsState {
    /// Create state by loading `config.yml` and `lang.yml` from disk.
    #[must_use]
    pub fn load(data_dir: PathBuf) -> Self {
        let bundle = load_from_disk(&data_dir);
        Self {
            data_dir,
            source_dir: RwLock::new(bundle.source_dir),
            config: RwLock::new(Arc::new(bundle.config)),
            lang: RwLock::new(Arc::new(bundle.lang)),
            warnings: RwLock::new(bundle.warnings),
            spawns_seen: AtomicU64::new(0),
            mobs_modified: AtomicU64::new(0),
            modifiers_applied: AtomicU64::new(0),
        }
    }

    /// Reload configuration and language files from disk atomically.
    pub fn reload(&self) -> (usize, usize, Vec<String>) {
        let bundle = load_from_disk(&self.data_dir);
        let mob_count = bundle.config.mobs.len();
        let active_count = bundle.config.active_rule_count();
        let warns = bundle.warnings.clone();
        *self.source_dir.write() = bundle.source_dir;
        *self.config.write() = Arc::new(bundle.config);
        *self.lang.write() = Arc::new(bundle.lang);
        *self.warnings.write() = bundle.warnings;
        (mob_count, active_count, warns)
    }

    /// Updates `adultsAlsoAffectBabies` live in memory.
    pub fn set_adults_also_affect_babies(&self, val: bool) {
        let mut guard = self.config.write();
        let mut next = (**guard).clone();
        next.adults_also_affect_babies = val;
        *guard = Arc::new(next);
    }

    /// Snapshot current config.
    #[must_use]
    pub fn config(&self) -> Arc<MobStatsConfig> {
        Arc::clone(&self.config.read())
    }

    /// Snapshot current language bundle.
    #[must_use]
    pub fn lang(&self) -> Arc<LangBundle> {
        Arc::clone(&self.lang.read())
    }

    /// Snapshot source directory.
    #[must_use]
    pub fn source_dir(&self) -> PathBuf {
        self.source_dir.read().clone()
    }

    /// Snapshot startup/reload warnings.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        self.warnings.read().clone()
    }

    /// Record a spawn evaluation result.
    pub fn record_spawn(&self, applied_count: u64) {
        self.spawns_seen.fetch_add(1, Ordering::Relaxed);
        if applied_count > 0 {
            self.mobs_modified.fetch_add(1, Ordering::Relaxed);
            self.modifiers_applied
                .fetch_add(applied_count, Ordering::Relaxed);
        }
    }

    /// Returns `(spawns_seen, mobs_modified, modifiers_applied)`.
    #[must_use]
    pub fn counters(&self) -> (u64, u64, u64) {
        (
            self.spawns_seen.load(Ordering::Relaxed),
            self.mobs_modified.load(Ordering::Relaxed),
            self.modifiers_applied.load(Ordering::Relaxed),
        )
    }
}

/// Main concurrent plugin handle for `mobstats`.
#[derive(Debug)]
pub struct MobStats {
    /// Shared runtime state.
    pub state: Arc<MobStatsState>,
}

impl ConcurrentPlugin for MobStats {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/mobstats"));
        let state = Arc::new(MobStatsState::load(data_dir));

        load.permission(PERM_ADMIN, PermissionDefault::Op)?;
        load.permission(PERM_RELOAD, PermissionDefault::Op)?;

        register_commands(load)?;
        register_events(load)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("custommobattributes.admin", "Quyền quản trị chỉ số mob tùy chỉnh", "Administer custom mob attributes", "/ms", 2);
        abi_support::perms::register_perm_meta("custommobattributes.reload", "Tải lại cấu hình MobStats", "Reload MobStats configuration", "/ms", 2);
        for warn in self.state.warnings() {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        let cfg = self.state.config();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, mobs={}, active_rules={})",
            env!("CARGO_PKG_VERSION"),
            self.state.source_dir().display(),
            cfg.mobs.len(),
            cfg.active_rule_count(),
        );
        Ok(())
    }
}

type Cmd = Command<MobStats, soulshale_plugin::Concurrent>;

fn register_commands(load: &mut Load<MobStats, soulshale_plugin::Concurrent>) -> Result<()> {
    for label in ["ms", "mobstats"] {
        load.command(
            Cmd::literal(label)
                .executes(|plugin, _ctx, inv| cmd_status(plugin, inv))
                .then(Cmd::literal("reload").executes(|plugin, _ctx, inv| cmd_reload(plugin, inv)))
                .then(Cmd::literal("status").executes(|plugin, _ctx, inv| cmd_status(plugin, inv)))
                .then(Cmd::literal("list").executes(|plugin, _ctx, inv| cmd_list(plugin, inv)))
                .then(
                    Cmd::literal("info").then(Cmd::argument("mob", ArgType::Word).executes(
                        |plugin, _ctx, inv| {
                            let mob = inv.string("mob").unwrap_or_default();
                            cmd_info(plugin, inv, mob)
                        },
                    )),
                )
                .then(
                    Cmd::literal("version").executes(|plugin, _ctx, inv| cmd_version(plugin, inv)),
                ),
        )?;
    }
    for label in ["getmultiplier", "getmult"] {
        load.command(
            Cmd::literal(label)
                .executes(move |_plugin, _ctx, inv| {
                    inv.reply(&Text::plain(format!("Usage: /{label} <mob>")))?;
                    Ok(0)
                })
                .then(Cmd::argument("mob", ArgType::Word).executes(
                    |plugin, _ctx, inv| {
                        let mob = inv.string("mob").unwrap_or_default();
                        cmd_info(plugin, inv, mob)
                    },
                )),
        )?;
    }
    for label in ["adultsalsoaffectbabies", "adultsaffectbabies"] {
        load.command(
            Cmd::literal(label)
                .executes(|plugin, _ctx, inv| {
                    if !has_perm(inv.sender(), PERM_ADMIN) {
                        let lang = plugin.state.lang();
                        reply_plain(inv, &lang.prefixed("generell.noPermission", &[]))?;
                        return Ok(0);
                    }
                    let cur = plugin.state.config().adults_also_affect_babies;
                    inv.reply(&Text::plain(format!("adultsAlsoAffectBabies = {cur}")))?;
                    Ok(1)
                })
                .then(Cmd::argument("value", ArgType::Bool).executes(|plugin, _ctx, inv| {
                    if !has_perm(inv.sender(), PERM_ADMIN) {
                        let lang = plugin.state.lang();
                        reply_plain(inv, &lang.prefixed("generell.noPermission", &[]))?;
                        return Ok(0);
                    }
                    let val = inv.bool("value").unwrap_or(true);
                    plugin.state.set_adults_also_affect_babies(val);
                    inv.reply(&Text::plain(format!("adultsAlsoAffectBabies set to {val}")))?;
                    Ok(1)
                })),
        )?;
    }
    Ok(())
}

fn has_perm(sender: Sender, node: &str) -> bool {
    match sender {
        Sender::Player(uuid) => {
            let p = Player::new(uuid);
            p.has_permission(PERM_ADMIN).unwrap_or(false)
                || p.has_permission(node).unwrap_or(false)
        }
        _ => true,
    }
}

fn reply_plain(inv: &Invocation<'_>, mini: &str) -> Result<()> {
    inv.reply(&Text::plain(LangBundle::to_plain(mini)))
}

fn cmd_reload(plugin: &MobStats, inv: &Invocation<'_>) -> Result<i32> {
    let lang = plugin.state.lang();
    if !has_perm(inv.sender(), PERM_RELOAD) {
        reply_plain(inv, &lang.prefixed("generell.noPermission", &[]))?;
        return Ok(0);
    }
    let (mob_count, active_count, warns) = plugin.state.reload();
    let new_lang = plugin.state.lang();
    reply_plain(
        inv,
        &format!(
            "{} (mobs={mob_count}, active={active_count}, warnings={})",
            new_lang.prefixed("reloadCustomMobAttributes.reloaded", &[]),
            warns.len()
        ),
    )?;
    for w in warns {
        soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
    }
    Ok(1)
}

fn cmd_status(plugin: &MobStats, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_ADMIN) {
        let lang = plugin.state.lang();
        reply_plain(inv, &lang.prefixed("generell.noPermission", &[]))?;
        return Ok(0);
    }
    let cfg = plugin.state.config();
    let (seen, modified, applied) = plugin.state.counters();
    inv.reply(&Text::plain(format!(
        "MobStats v{} | dir={} | mobs={} (active={}) | adultsAlsoAffectBabies={} | spawns={} modified={} modifiers={}",
        env!("CARGO_PKG_VERSION"),
        plugin.state.source_dir().display(),
        cfg.mobs.len(),
        cfg.active_rule_count(),
        cfg.adults_also_affect_babies,
        seen,
        modified,
        applied,
    )))?;
    Ok(1)
}

fn cmd_list(plugin: &MobStats, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_ADMIN) {
        let lang = plugin.state.lang();
        reply_plain(inv, &lang.prefixed("generell.noPermission", &[]))?;
        return Ok(0);
    }
    let cfg = plugin.state.config();
    let active: Vec<&str> = cfg
        .mobs
        .iter()
        .filter(|(_, r)| {
            r.adult.has_effective_change()
                || r.baby
                    .as_ref()
                    .is_some_and(config::AttributeProfile::has_effective_change)
        })
        .map(|(k, _)| k.as_str())
        .collect();
    if active.is_empty() {
        inv.reply(&Text::plain(format!(
            "MobStats: {} mobs configured, 0 with non-1.0 multipliers.",
            cfg.mobs.len()
        )))?;
    } else {
        inv.reply(&Text::plain(format!(
            "MobStats: {} active overrides (of {} mobs): {}",
            active.len(),
            cfg.mobs.len(),
            active.join(", ")
        )))?;
    }
    Ok(1)
}

fn cmd_info(plugin: &MobStats, inv: &Invocation<'_>, raw_mob: &str) -> Result<i32> {
    let lang = plugin.state.lang();
    if !has_perm(inv.sender(), PERM_ADMIN) {
        reply_plain(inv, &lang.prefixed("generell.noPermission", &[]))?;
        return Ok(0);
    }
    let cfg = plugin.state.config();
    let Some(rule) = cfg.mob_rule(raw_mob) else {
        reply_plain(
            inv,
            &lang.prefixed("getMultiplier.usage.mob.notValid", &[raw_mob]),
        )?;
        return Ok(0);
    };
    let mob_name = config::normalize_mob_key(raw_mob);
    let h = rule.adult.health_multiplier.unwrap_or(1.0);
    let d = rule.adult.damage_multiplier.unwrap_or(1.0);
    let s = rule.adult.speed_multiplier.unwrap_or(1.0);
    let sc = rule.adult.scale_multiplier.unwrap_or(1.0);

    let h_str = format!("{h:.2}");
    let d_str = format!("{d:.2}");
    let s_str = format!("{s:.2}");
    let sc_str = format!("{sc:.2}");

    let h_line = lang.format("getMultiplier.worked.health_multiplier", &[&h_str]);
    let d_line = lang.format("getMultiplier.worked.damage_multiplier", &[&d_str]);
    let s_line = lang.format("getMultiplier.worked.speed_multiplier", &[&s_str]);
    let sc_line = lang.format("getMultiplier.worked.scale_multiplier", &[&sc_str]);

    let mut msg = lang.prefixed(
        "getMultiplier.worked.header",
        &[&mob_name, &h_line, &d_line, &s_line, &sc_line],
    );
    if let Some(baby) = &rule.baby {
        msg.push_str(&format!(
            "\nBaby: health={:.2} damage={:.2} speed={:.2} scale={:.2}",
            baby.health_multiplier.unwrap_or(1.0),
            baby.damage_multiplier.unwrap_or(1.0),
            baby.speed_multiplier.unwrap_or(1.0),
            baby.scale_multiplier.unwrap_or(1.0),
        ));
    }
    reply_plain(inv, &msg)?;
    Ok(1)
}

fn cmd_version(plugin: &MobStats, inv: &Invocation<'_>) -> Result<i32> {
    if !has_perm(inv.sender(), PERM_ADMIN) {
        let lang = plugin.state.lang();
        reply_plain(inv, &lang.prefixed("generell.noPermission", &[]))?;
        return Ok(0);
    }
    inv.reply(&Text::plain(format!(
        "MobStats v{} (native Rust Soulshale ABI 1.3)",
        env!("CARGO_PKG_VERSION")
    )))?;
    Ok(1)
}

fn register_events(load: &mut Load<MobStats, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::EntitySpawn>()
        .priority(Priority::HIGH)
        .handle(|plugin, ctx, e| {
            let entity_id: Uuid = e.entity();
            let mob_key = match Key::from_raw(e.kind()).name() {
                Ok(name) => name,
                Err(_) => return Ok(()),
            };
            if mob_key == "minecraft:player" {
                return Ok(());
            }

            let at = e.at();
            let world_name = resolve_world_name(at.world);
            let biome = ctx
                .world(at.world)
                .biome(BlockPos {
                    x: at.pos.x.floor() as i32,
                    y: at.pos.y.floor() as i32,
                    z: at.pos.z.floor() as i32,
                })
                .ok()
                .and_then(|k| k.name().ok());
            let reason = spawn_reason_name(e.reason());

            let ent = ctx.entity(entity_id);
            // Only living mobs carry health/combat attributes; skip items, projectiles, XP orbs, etc.
            if ent.max_health().is_err() {
                return Ok(());
            }
            let is_baby = ent.age().map(|a| a < 0).unwrap_or(false);

            let cfg = plugin.state.config();
            let stats = cfg.resolve(&SpawnContext {
                mob_key: &mob_key,
                is_baby,
                world: &world_name,
                biome: biome.as_deref(),
                reason,
            });

            if !stats.has_changes() {
                plugin.state.record_spawn(0);
                return Ok(());
            }

            let applied = apply_effective_stats(&ent, &stats);
            plugin.state.record_spawn(applied);
            Ok(())
        })?;
    Ok(())
}

fn apply_effective_stats(ent: &soulshale_plugin::EntityMut<'_>, stats: &EffectiveStats) -> u64 {
    let mut applied = 0u64;
    let prev_hp = ent.health().ok();
    let prev_max = ent.max_health().ok();
    for attr in MobAttribute::ALL {
        let Ok(attr_key) = Key::of(attr.mc_key()) else {
            continue;
        };
        // Skip attributes this entity type does not possess (e.g. attack_damage on passive mobs)
        // so deferred event writes never fail with `not found` at the end of the tick step.
        if ent.attribute(attr_key).is_err() {
            continue;
        }
        if let Some(base) = stats.base_override(attr)
            && ent.set_attribute_base(attr_key, base).is_ok()
        {
            applied += 1;
        }
        let mult = stats.multiplier(attr);
        if (mult - 1.0).abs() > f64::EPSILON {
            let amount = mult - 1.0;
            if ent
                .add_modifier(
                    attr_key,
                    attr.modifier_id(),
                    amount,
                    attribute_op::ADD_MULTIPLIED_BASE,
                )
                .is_ok()
            {
                applied += 1;
            }
        }
    }
    // Keep entity health synced proportionally to updated max_health on spawn (never heal damaged mobs).
    if ((stats.multiplier(MobAttribute::Health) - 1.0).abs() > f64::EPSILON
        || stats.base_override(MobAttribute::Health).is_some())
        && let Ok(new_max) = ent.max_health()
        && new_max > 0.0
    {
        let target_hp = match (prev_hp, prev_max) {
            (Some(hp), Some(old_max)) if old_max > 0.0 && hp < old_max => {
                ((hp / old_max) * new_max).clamp(1.0, new_max)
            }
            _ => new_max,
        };
        let _ = ent.set_health(target_hp);
    }
    applied
}

fn resolve_world_name(handle: soulshale_plugin::abi::WorldHandle) -> String {
    let mut name = String::new();
    let _ = World(handle).info(|info| {
        if !info.folder.ptr.is_null() && info.folder.len > 0 {
            // SAFETY: Host guarantees `info.folder` bytes are valid for the duration of this closure.
            let bytes = unsafe { std::slice::from_raw_parts(info.folder.ptr, info.folder.len) };
            if let Ok(s) = std::str::from_utf8(bytes) {
                name = s.to_owned();
            }
        }
    });
    if name.is_empty() {
        "world".to_owned()
    } else {
        name
    }
}

fn spawn_reason_name(reason: u32) -> &'static str {
    match reason {
        spawn_reason::NATURAL => "NATURAL",
        spawn_reason::CHUNK_GENERATION => "CHUNK_GENERATION",
        spawn_reason::SPAWNER => "SPAWNER",
        spawn_reason::STRUCTURE => "STRUCTURE",
        spawn_reason::BREEDING => "BREEDING",
        spawn_reason::MOB_SUMMONED => "MOB_SUMMONED",
        spawn_reason::JOCKEY => "JOCKEY",
        spawn_reason::EVENT => "EVENT",
        spawn_reason::CONVERSION => "CONVERSION",
        spawn_reason::REINFORCEMENT => "REINFORCEMENT",
        spawn_reason::TRIGGERED => "TRIGGERED",
        spawn_reason::BUCKET => "BUCKET",
        spawn_reason::SPAWN_ITEM_USE => "SPAWN_ITEM_USE",
        spawn_reason::COMMAND => "COMMAND",
        spawn_reason::DISPENSER => "DISPENSER",
        spawn_reason::PATROL => "PATROL",
        spawn_reason::TRIAL_SPAWNER => "TRIAL_SPAWNER",
        spawn_reason::DIMENSION_TRAVEL => "DIMENSION_TRAVEL",
        spawn_reason::PLUGIN => "PLUGIN",
        _ => "DEFAULT",
    }
}

soulshale_plugin::export_plugin!(concurrent MobStats);

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::{LangBundle, MobAttribute, MobStatsConfig, SpawnContext, load_from_dir};

    #[test]
    fn parse_real_lab_custom_mob_attributes_readonly() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\custom-mob-attributes");
        if !lab_dir.join("config.yml").is_file() {
            return;
        }
        let loaded = load_from_dir(lab_dir);
        assert!(
            loaded.warnings.is_empty(),
            "unexpected warnings: {:?}",
            loaded.warnings
        );
        let cfg = &loaded.config;
        assert!(cfg.adults_also_affect_babies);
        assert!(cfg.mobs.contains_key("ZOMBIE"));
        assert!(cfg.mobs.contains_key("CREEPER"));
        assert!(cfg.mobs.contains_key("ENDER_DRAGON"));
        assert!(cfg.mobs.len() >= 70, "expected >=70 mobs, got {}", cfg.mobs.len());
        let _ = cfg.active_rule_count();

        // Language bundle parity.
        assert!(loaded.lang.prefix.contains("Custom Mob Attributes"));
        assert_eq!(loaded.lang.health_color, "#fa3939");
        assert_eq!(loaded.lang.damage_color, "#fab639");
        assert_eq!(loaded.lang.speed_color, "#39d7fa");
        assert_eq!(loaded.lang.scale_color, "#66fa39");
        let reloaded = loaded.lang.prefixed("reloadCustomMobAttributes.reloaded", &[]);
        assert!(LangBundle::to_plain(&reloaded).contains("Successfully reloaded"));
    }

    #[test]
    fn rule_matching_multipliers_and_baby_inheritance() {
        let yaml = r#"
adultsAlsoAffectBabies: true
all_mobs:
  health_multiplier: 1.5
  damage_multiplier: 2.0
all_baby_mobs:
  speed_multiplier: 1.25
mobs:
  ZOMBIE:
    health_multiplier: 2.0
    armor_multiplier: 1.5
    knockback_resistance: 0.4
    worlds: ["world", "world_nether"]
    biomes: ["plains"]
    reasons: ["NATURAL", "SPAWNER"]
    baby:
      scale_multiplier: 0.5
"#;
        let cfg = MobStatsConfig::parse_yaml(yaml).expect("valid yaml");

        // Adult zombie in matching world/biome/reason.
        let adult = cfg.resolve(&SpawnContext {
            mob_key: "minecraft:zombie",
            is_baby: false,
            world: "world",
            biome: Some("minecraft:plains"),
            reason: "NATURAL",
        });
        assert!((adult.multiplier(MobAttribute::Health) - 3.0).abs() < 1e-6);
        assert!((adult.multiplier(MobAttribute::Damage) - 2.0).abs() < 1e-6);
        assert!((adult.multiplier(MobAttribute::Speed) - 1.0).abs() < 1e-6);
        assert!((adult.multiplier(MobAttribute::Armor) - 1.5).abs() < 1e-6);
        assert_eq!(adult.base_override(MobAttribute::KnockbackResistance), Some(0.4));

        // Baby zombie inherits adult multipliers + baby overrides.
        let baby = cfg.resolve(&SpawnContext {
            mob_key: "ZOMBIE",
            is_baby: true,
            world: "world",
            biome: Some("plains"),
            reason: "SPAWNER",
        });
        assert!((baby.multiplier(MobAttribute::Health) - 3.0).abs() < 1e-6);
        assert!((baby.multiplier(MobAttribute::Speed) - 1.25).abs() < 1e-6);
        assert!((baby.multiplier(MobAttribute::Scale) - 0.5).abs() < 1e-6);

        // Non-matching biome skips zombie-specific rule, keeps all_mobs.
        let wrong_biome = cfg.resolve(&SpawnContext {
            mob_key: "ZOMBIE",
            is_baby: false,
            world: "world",
            biome: Some("minecraft:desert"),
            reason: "NATURAL",
        });
        assert!((wrong_biome.multiplier(MobAttribute::Health) - 1.5).abs() < 1e-6);
        assert!((wrong_biome.multiplier(MobAttribute::Armor) - 1.0).abs() < 1e-6);
        assert_eq!(wrong_biome.base_override(MobAttribute::KnockbackResistance), None);
    }

    #[test]
    fn adults_also_affect_babies_false() {
        let yaml = r#"
adultsAlsoAffectBabies: false
all_mobs:
  health_multiplier: 3.0
all_baby_mobs:
  health_multiplier: 1.5
mobs:
  COW:
    health_multiplier: 5.0
    baby:
      scale_multiplier: 2.0
"#;
        let cfg = MobStatsConfig::parse_yaml(yaml).expect("valid yaml");
        let baby = cfg.resolve(&SpawnContext {
            mob_key: "COW",
            is_baby: true,
            world: "world",
            biome: None,
            reason: "BREEDING",
        });
        assert!((baby.multiplier(MobAttribute::Health) - 1.5).abs() < 1e-6);
        assert!((baby.multiplier(MobAttribute::Scale) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn lang_formatting_and_attribute_parsing() {
        let lang = LangBundle::default();
        let line = lang.format("getMultiplier.worked.health_multiplier", &["2.50"]);
        assert!(line.contains("<#fa3939>"));
        assert!(line.contains("2.50"));
        assert_eq!(
            LangBundle::to_plain("<gray>Hello <#ff0000>World"),
            "Hello World"
        );
        assert_eq!(MobAttribute::parse("health_multiplier"), Some(MobAttribute::Health));
        assert_eq!(MobAttribute::parse("attack_damage"), Some(MobAttribute::Damage));
        assert_eq!(MobAttribute::parse("movement_speed"), Some(MobAttribute::Speed));
        assert_eq!(MobAttribute::parse("kb"), Some(MobAttribute::KnockbackResistance));
        assert_eq!(MobAttribute::parse("unknown"), None);
    }
}
