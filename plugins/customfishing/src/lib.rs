//! `customfishing` — native Rust custom fishing plugin for Soulshale integrated with `nieko`
//! seasons (`%nieko_season%`), `vaultcore` economy (`Economy::deposit`), SQLite WAL stats &
//! fish journal, BossBar/ActionBar competitions, and interactive minigame feedback.

pub mod competition;
pub mod config;
pub mod gui;
pub mod minigame;
pub mod storage;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::abi::events::fish_state;
use soulshale_plugin::abi::worlds::weather;
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, Economy, ServicePriority};
use soulshale_plugin::{Particles, Sender, Sound};

use crate::competition::CompetitionManager;
use crate::config::{FishConfigBundle, FishItemDef};
use crate::gui::FishGui;
use crate::minigame::{MinigameManager, MinigameSession, ReelResult};
use crate::storage::FishStorage;

/// Plugin ID matching `plugin.toml`.
pub const PLUGIN_ID: &str = "customfishing";
/// Admin permission.
pub const PERM_ADMIN: &str = "customfishing.admin";
/// Player base permission.
pub const PERM_USE: &str = "customfishing.use";

/// Concurrent plugin state.
#[derive(Debug)]
pub struct CustomFishing {
    data_dir: PathBuf,
    cfg: Arc<RwLock<Arc<FishConfigBundle>>>,
    /// Persistent SQLite WAL journal & catch statistics.
    pub storage: Arc<FishStorage>,
    /// Live fishing competition coordinator.
    pub comps: Arc<CompetitionManager>,
    /// Interactive 54-slot Fish Journal GUI.
    pub gui: Arc<FishGui>,
    /// Interactive ActionBar timing minigame coordinator.
    pub minigame: Arc<MinigameManager>,
    enabled: Arc<AtomicBool>,
}

impl CustomFishing {
    /// Cheap snapshot of loaded config bundle.
    #[must_use]
    pub fn config(&self) -> Arc<FishConfigBundle> {
        Arc::clone(&*self.cfg.read())
    }

    /// Cheap clone of internal `Arc` handles.
    #[must_use]
    pub fn clone_handle(&self) -> Self {
        Self {
            data_dir: self.data_dir.clone(),
            cfg: Arc::clone(&self.cfg),
            storage: Arc::clone(&self.storage),
            comps: Arc::clone(&self.comps),
            gui: Arc::clone(&self.gui),
            minigame: Arc::clone(&self.minigame),
            enabled: Arc::clone(&self.enabled),
        }
    }

    /// Reloads YAML definitions & translations from disk.
    pub fn reload(&self) -> Arc<FishConfigBundle> {
        let fresh = Arc::new(FishConfigBundle::load(&self.data_dir));
        *self.cfg.write() = Arc::clone(&fresh);
        fresh
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Reads the live season from `nieko` via PlaceholderHub/Soulshale placeholder service (fallback: `"spring"`).
#[must_use]
pub fn current_season_tag() -> String {
    services::resolve_placeholders(None, "%nieko_season%")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && !s.contains('%'))
        .unwrap_or_else(|| "spring".to_owned())
}

/// Computes `(weather_size_multiplier, is_rainy_bonus)` for `player`.
fn weather_bonus(player: Uuid) -> (f64, bool) {
    let Ok(info) = Player::new(player).info() else {
        return (1.0, false);
    };
    let Ok(w) = World(info.world).weather() else {
        return (1.0, false);
    };
    if w.weather == weather::THUNDER {
        (1.20, true)
    } else if w.weather == weather::RAIN {
        (1.12, true)
    } else {
        (1.0, false)
    }
}

/// Awards a caught fish, applies weather/minigame bonuses, updates journal & competition.
fn award_catch(
    plugin: &CustomFishing,
    ctx: &Ctx<'_>,
    player: Uuid,
    fish: &FishItemDef,
    size_cm: f64,
    season: &str,
    rainy_bonus: bool,
    weather_mult: f64,
    perfect_bonus: bool,
) {
    let mult = if perfect_bonus { 1.15 } else { 1.0 };
    let final_size = ((size_cm * mult) * 10.0).round() / 10.0;
    let price = ((fish.price_for_size(final_size) * mult) * 100.0).round() / 100.0;
    let cfg = plugin.config();
    if let Ok(stack) = build_fish_stack(fish, final_size, season) {
        let _ = ctx.player(player).give(&stack);
    }
    let is_record = plugin.storage.record_catch(player, &fish.id, final_size);
    let pname = Player::new(player)
        .name()
        .unwrap_or_else(|_| "Player".to_owned());
    plugin.comps.record_catch(player, &pname, final_size, price);

    let p = Player::new(player);
    if perfect_bonus {
        let _ = p.send(Text::legacy(&cfg.tr("catch.minigame_perfect", &[])));
    }
    if rainy_bonus {
        let pct = (((weather_mult - 1.0) * 100.0).round() as i32).to_string();
        let _ = p.send(Text::legacy(&cfg.tr("catch.weather_bonus", &[("pct", &pct)])));
    }
    let _ = p.send(Text::legacy(&cfg.tr(
        "catch.caught",
        &[
            ("name", &fish.display_name),
            ("size", &format!("{final_size:.1}")),
            ("price", &format!("{price:.2}")),
            ("season", season),
        ],
    )));
    if is_record {
        let _ = p.send(Text::legacy(&cfg.tr(
            "catch.new_record",
            &[("name", &fish.display_name), ("size", &format!("{final_size:.1}"))],
        )));
    }
    if let Ok(pos) = p.position() {
        let pitch = if perfect_bonus { 1.7 } else { 1.4 };
        let _ = p.play_sound(&Sound::new("minecraft:entity.player.levelup").pitch(pitch).volume(0.6), pos.pos);
        let _ = p.show_particles(
            &Particles::new("minecraft:splash").count(14).spread(Vec3 { x: 0.4, y: 0.4, z: 0.4 }),
            pos.pos,
        );
    }
}

/// Selects a weighted fish loot matching `season` (year-round entries always eligible).
#[must_use]
pub fn roll_fish<'a>(cfg: &'a FishConfigBundle, season: &str, seed: u64) -> Option<&'a FishItemDef> {
    let eligible: Vec<&FishItemDef> = cfg
        .items
        .values()
        .filter(|i| i.show_in_journal)
        .filter(|i| i.seasons.is_empty() || i.seasons.iter().any(|s| s.eq_ignore_ascii_case(season)))
        .collect();
    if eligible.is_empty() {
        return None;
    }
    let total_w: f64 = eligible.iter().map(|i| i.weight).sum();
    let mut rng = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let mut target = (((rng >> 11) as f64) / ((1u64 << 53) as f64)) * total_w;
    for fish in &eligible {
        if target <= fish.weight {
            return Some(fish);
        }
        target -= fish.weight;
    }
    rng ^= 0x9E37_79B9_7F4A_7C15;
    let _ = rng;
    eligible.last().copied()
}

/// Builds a custom fish `ItemStack` tagged with `customfishing:id` & `customfishing:price` in lore/model.
pub fn build_fish_stack(fish: &FishItemDef, size_cm: f64, season: &str) -> Result<ItemStack> {
    let price = fish.price_for_size(size_cm);
    let stack = ItemStack::of(&fish.material, 1)?;
    let mut lore: Vec<Text> = fish.lore.iter().map(|l| Text::legacy(l)).collect();
    lore.push(Text::legacy(&format!("§7Size: §e{size_cm:.1}cm §8| §7Season: §a{season}")));
    lore.push(Text::legacy(&format!("§7Sell Value: §6${price:.2}")));
    lore.push(Text::legacy(&format!("§8[CF:{}|{price:.2}|{size_cm:.1}]", fish.id)));
    let meta = ItemMeta::new()
        .name(Text::legacy(&fish.display_name))
        .lore(lore);
    stack.apply(&meta)?;
    if let Some(ref model) = fish.item_model {
        let escaped = model.replace('"', "\\\"");
        let _ = soulshale_plugin::raw::items::set_component(
            stack.handle(),
            "minecraft:item_model",
            &format!("\"{escaped}\""),
        );
    }
    Ok(stack)
}

/// Extracts `(id, price, size_cm)` from a caught fish stack's `[CF:...]` metadata tag.
#[must_use]
pub fn parse_fish_tag(stack: &ItemStack) -> Option<(String, f64, f64)> {
    let snbt = soulshale_plugin::raw::items::to_snbt(stack.handle()).ok()?;
    let start = snbt.find("[CF:")?;
    let rest = &snbt[start + 4..];
    let end = rest.find(']')?;
    let parts: Vec<&str> = rest[..end].split('|').collect();
    if parts.len() != 3 {
        return None;
    }
    let id = parts[0].to_owned();
    let price = parts[1].parse::<f64>().ok()?;
    let size = parts[2].parse::<f64>().ok()?;
    Some((id, price, size))
}

impl ConcurrentPlugin for CustomFishing {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/customfishing"));
        let cfg = Arc::new(RwLock::new(Arc::new(FishConfigBundle::load(&data_dir))));
        let storage = Arc::new(FishStorage::open(&data_dir).unwrap_or_else(|_| {
            FishStorage::in_memory().unwrap_or_else(|_| unreachable!())
        }));
        let comps = Arc::new(CompetitionManager::default());
        let gui = Arc::new(FishGui::default());
        let minigame = Arc::new(MinigameManager::default());

        load.permission(PERM_ADMIN, PermissionDefault::Op)?;
        load.permission(PERM_USE, PermissionDefault::True)?;

        // Register `%customfishing_*%` placeholders
        let ph_storage = Arc::clone(&storage);
        let ph_cfg = Arc::clone(&cfg);
        let _ = services::register_placeholders(
            "customfishing",
            ServicePriority::Normal,
            move |player, params| {
                let c = ph_cfg.read();
                match params {
                    "species_total" => Some(c.items.len().to_string()),
                    "rods_total" => Some(c.rods.len().to_string()),
                    "baits_total" => Some(c.baits.len().to_string()),
                    "season" => Some(current_season_tag()),
                    "caught_total" => Some(
                        player
                            .map(|u| ph_storage.stats(u).total_caught)
                            .unwrap_or(0)
                            .to_string(),
                    ),
                    "max_size" => Some(format!(
                        "{:.1}",
                        player.map(|u| ph_storage.stats(u).max_size).unwrap_or(0.0)
                    )),
                    _ => None,
                }
            },
        );

        // Register commands `/cfish` and `/customfishing` (`/fishing` belongs to `rpgskills`).
        for alias in ["customfishing", "cfish"] {
            load.command(build_command(alias))?;
        }

        // Intercept caught fish -> launch interactive minigame OR award seasonal fish directly!
        load.on::<event::PlayerFish>().handle(|plugin, ctx, ev| {
            let player = ev.player();
            if plugin.minigame.has_active(player) {
                ev.cancel();
                if let Some((sess, res)) = plugin.minigame.reel(player) {
                    match res {
                        ReelResult::Perfect => {
                            award_catch(
                                plugin,
                                ctx,
                                player,
                                &sess.fish,
                                sess.base_size_cm,
                                &sess.season,
                                sess.rainy_bonus,
                                sess.weather_mult,
                                true,
                            );
                        }
                        ReelResult::Good => {
                            let _ = Player::new(player)
                                .send(Text::legacy(&plugin.config().tr("catch.minigame_good", &[])));
                            award_catch(
                                plugin,
                                ctx,
                                player,
                                &sess.fish,
                                sess.base_size_cm,
                                &sess.season,
                                sess.rainy_bonus,
                                sess.weather_mult,
                                false,
                            );
                        }
                        ReelResult::Miss => {
                            let _ = Player::new(player).send(Text::legacy(
                                &plugin.config().tr("catch.minigame_escaped", &[]),
                            ));
                        }
                    }
                }
                return Ok(());
            }

            if ev.state() != fish_state::CAUGHT_FISH {
                return Ok(());
            }
            let cfg = plugin.config();
            let season = current_season_tag();
            let seed = (now_ms() as u64) ^ player.hi ^ player.lo;
            let Some(fish) = roll_fish(&cfg, &season, seed) else {
                return Ok(());
            };
            ev.cancel();
            let (weather_mult, rainy_bonus) = weather_bonus(player);
            let span = (fish.max_size - fish.min_size).max(0.0);
            let frac = (((seed.rotate_left(13)) >> 11) as f64) / ((1u64 << 53) as f64);
            let size_cm = (((fish.min_size + frac * span) * weather_mult) * 10.0).round() / 10.0;

            if cfg.minigame_enabled
                && fish.minigame_enabled
                && plugin.minigame.is_enabled_for(player)
            {
                let sess = MinigameSession::new(
                    fish.clone(),
                    size_cm,
                    season,
                    weather_mult,
                    rainy_bonus,
                    8_000,
                    now_ms(),
                    seed,
                    2,
                );
                let _ = Player::new(player)
                    .send(Text::legacy(&cfg.tr("catch.minigame_start", &[])));
                plugin.minigame.start(player, sess);
            } else {
                award_catch(
                    plugin,
                    ctx,
                    player,
                    fish,
                    size_cm,
                    &season,
                    rainy_bonus,
                    weather_mult,
                    false,
                );
            }
            Ok(())
        })?;

        load.on::<event::InventoryClick>().handle(|plugin, ctx, ev| {
            plugin.gui.on_click(plugin, ctx, ev);
            Ok(())
        })?;
        load.on::<event::InventoryClose>()
            .skip_own()
            .handle(|plugin, _ctx, ev| {
                plugin.gui.on_close(ev);
                Ok(())
            })?;
        load.on::<event::PlayerLeave>().handle(|plugin, _ctx, ev| {
            plugin.gui.clear_player(ev.player());
            plugin.minigame.clear_player(ev.player());
            Ok(())
        })?;

        Ok(Self {
            data_dir,
            cfg,
            storage,
            comps,
            gui,
            minigame,
            enabled: Arc::new(AtomicBool::new(false)),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta(PERM_ADMIN, "Quản trị CustomFishing", "Manage CustomFishing", "/cfish", 2);
        abi_support::perms::register_perm_meta(PERM_USE, "Sử dụng CustomFishing", "Use CustomFishing", "/cfish", 0);
        self.enabled.store(true, Ordering::Release);

        // Fast interactive minigame ActionBar ticker (every 4 ticks = 0.2s)
        let mg_handle = self.clone_handle();
        let mg_running = Arc::clone(&self.enabled);
        let _ = scheduler::every(Owner::Global, 4, 4, move |_ctx| {
            if !mg_running.load(Ordering::Acquire) {
                return Ok(());
            }
            let now = now_ms();
            let (updates, expired) = mg_handle.minigame.tick_all(now);
            if !updates.is_empty() || !expired.is_empty() {
                let cfg = mg_handle.config();
                for (u, bar) in updates {
                    let msg = cfg.tr(
                        "catch.minigame_bar",
                        &[("bar", &bar), ("seconds", "...")],
                    );
                    let _ = Player::new(u).action_bar(Text::legacy(&msg));
                }
                for u in expired {
                    let _ = Player::new(u).send(Text::legacy(&cfg.tr("catch.minigame_escaped", &[])));
                }
            }
            Ok(())
        });

        // Competition expiration & live actionbar update loop
        let p_handle = self.clone_handle();
        let running = Arc::clone(&self.enabled);
        let _ = scheduler::every(Owner::Global, 40, 40, move |_ctx| {
            if !running.load(Ordering::Acquire) {
                return Ok(());
            }
            let now = now_ms();
            if let Some(finished) = p_handle.comps.finish_if_expired(now) {
                let cfg = p_handle.config();
                let (winner, score) = finished.leader();
                let msg = if finished.scores.is_empty() {
                    cfg.tr("comp.no_winner", &[])
                } else {
                    cfg.tr("comp.ended", &[("winner", &winner), ("score", &format!("{score:.1}"))])
                };
                for p in Player::online().unwrap_or_default() {
                    let _ = p.send(Text::legacy(&msg));
                }
                if let Some((w_uuid, w_name, _)) = finished.leader_entry()
                    && cfg.comp_reward_money > 0.0
                    && matches!(Economy::deposit(w_uuid, "", cfg.comp_reward_money), Ok(out) if out.is_done())
                {
                    let rmsg = cfg.tr(
                        "comp.reward_paid",
                        &[
                            ("amount", &format!("{:.0}", cfg.comp_reward_money)),
                            ("winner", &w_name),
                        ],
                    );
                    for p in Player::online().unwrap_or_default() {
                        let _ = p.send(Text::legacy(&rmsg));
                    }
                }
            } else if let Some(active) = p_handle.comps.snapshot() {
                let cfg = p_handle.config();
                let left = ((active.end_ms - now).max(0) / 1000).to_string();
                let (leader, score) = active.leader();
                let bar = cfg.tr(
                    "comp.bossbar",
                    &[
                        ("goal", &active.goal),
                        ("seconds", &left),
                        ("leader", &leader),
                        ("score", &format!("{score:.1}")),
                    ],
                );
                for p in Player::online().unwrap_or_default() {
                    if !p_handle.minigame.has_active(p.uuid()) {
                        let _ = p.action_bar(Text::legacy(&bar));
                    }
                }
            }
            Ok(())
        });

        let c = self.config();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, fish_items={}, rods={}, baits={}, competitions={}, season={})",
            env!("CARGO_PKG_VERSION"),
            c.root_dir.display(),
            c.items.len(),
            c.rods.len(),
            c.baits.len(),
            c.competitions.len(),
            current_season_tag(),
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.enabled.store(false, Ordering::Release);
        self.minigame.clear_all();
        self.gui.clear_all();
        Ok(())
    }
}

fn build_command(name: &str) -> Command<CustomFishing, soulshale_plugin::Concurrent> {
    type Cmd = Command<CustomFishing, soulshale_plugin::Concurrent>;
    Cmd::literal(name)
        .executes(|plugin, _ctx, inv| {
            inv.reply(&Text::legacy(&plugin.config().tr("general.help", &[])))?;
            Ok(1)
        })
        .then(Cmd::literal("help").executes(|plugin, _ctx, inv| {
            inv.reply(&Text::legacy(&plugin.config().tr("general.help", &[])))?;
            Ok(1)
        }))
        .then(Cmd::literal("status").executes(|plugin, _ctx, inv| {
            let c = plugin.config();
            inv.reply(&Text::legacy(&format!(
                "§b[CustomFishing] §fv{} | fish={} | rods={} | baits={} | comps={} | season={} | lang={}",
                env!("CARGO_PKG_VERSION"),
                c.items.len(),
                c.rods.len(),
                c.baits.len(),
                c.competitions.len(),
                current_season_tag(),
                c.language
            )))?;
            Ok(1)
        }))
        .then(Cmd::literal("minigame").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let on = plugin.minigame.toggle_player(u);
            let key = if on {
                "catch.minigame_on"
            } else {
                "catch.minigame_off"
            };
            inv.reply(&Text::legacy(&plugin.config().tr(key, &[])))?;
            Ok(1)
        }))
        .then(
            Cmd::literal("reload")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| {
                    let c = plugin.reload();
                    inv.reply(&Text::legacy(&c.tr(
                        "general.reloaded",
                        &[
                            ("items", &c.items.len().to_string()),
                            ("rods", &c.rods.len().to_string()),
                            ("baits", &c.baits.len().to_string()),
                            ("comps", &c.competitions.len().to_string()),
                        ],
                    )))?;
                    Ok(1)
                }),
        )
        .then(Cmd::literal("stats").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let c = plugin.config();
            let s = plugin.storage.stats(u);
            inv.reply(&Text::legacy(&c.tr(
                "stats.summary",
                &[
                    ("total", &s.total_caught.to_string()),
                    ("species", &s.unique_species.to_string()),
                    ("max_species", &c.items.values().filter(|i| i.show_in_journal).count().to_string()),
                    ("max_size", &format!("{:.1}", s.max_size)),
                    ("season", &current_season_tag()),
                ],
            )))?;
            Ok(1)
        }))
        .then(Cmd::literal("journal").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let p_handle = plugin.clone_handle();
            let _ = scheduler::run_on(Owner::Entity(u), 0, move |ctx| {
                let _ = p_handle.gui.open_journal(&p_handle, ctx, u, 0);
                Ok(())
            });
            Ok(1)
        }))
        .then(Cmd::literal("gui").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let p_handle = plugin.clone_handle();
            let _ = scheduler::run_on(Owner::Entity(u), 0, move |ctx| {
                let _ = p_handle.gui.open_journal(&p_handle, ctx, u, 0);
                Ok(())
            });
            Ok(1)
        }))
        .then(Cmd::literal("sell").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let p_handle = plugin.clone_handle();
            let _ = scheduler::run_on(Owner::Entity(u), 0, move |ctx| {
                let c = p_handle.config();
                let Ok(stack) = ctx.player(u).slot("weapon.mainhand") else {
                    let _ = Player::new(u).send(Text::legacy(&c.tr("market.nothing_to_sell", &[])));
                    return Ok(());
                };
                let Some((id, unit_price, size)) = parse_fish_tag(&stack) else {
                    let _ = Player::new(u).send(Text::legacy(&c.tr("market.nothing_to_sell", &[])));
                    return Ok(());
                };
                let count = stack.count().unwrap_or(1);
                let total = unit_price * f64::from(count);
                match Economy::deposit(u, "", total) {
                    Ok(out) if out.is_done() => {
                        if let Ok(air) = ItemStack::of("minecraft:air", 1) {
                            let _ = ctx.player(u).set_slot("weapon.mainhand", &air);
                        }
                        let name = c.items.get(&id).map_or(id.as_str(), |d| d.display_name.as_str());
                        let _ = Player::new(u).send(Text::legacy(&c.tr(
                            "market.sold_one",
                            &[
                                ("name", name),
                                ("size", &format!("{size:.1}")),
                                ("price", &format!("{total:.2}")),
                            ],
                        )));
                    }
                    _ => {
                        let _ = Player::new(u).send(Text::legacy(&c.tr("market.eco_unavailable", &[])));
                    }
                }
                Ok(())
            });
            Ok(1)
        }))
        .then(Cmd::literal("sellall").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let p_handle = plugin.clone_handle();
            let _ = scheduler::run_on(Owner::Entity(u), 0, move |ctx| {
                let c = p_handle.config();
                let mut total = 0.0_f64;
                let mut count_fish = 0u32;
                let mut matched_slots = Vec::new();
                for idx in 0..36u32 {
                    let slot_name = format!("container.{idx}");
                    if let Ok(stack) = ctx.player(u).slot(&slot_name)
                        && !stack.is_empty()
                        && let Some((_, unit_price, _)) = parse_fish_tag(&stack)
                    {
                        let n = stack.count().unwrap_or(1);
                        total += unit_price * f64::from(n);
                        count_fish += n;
                        matched_slots.push(slot_name);
                    }
                }
                if count_fish == 0 {
                    let _ = Player::new(u).send(Text::legacy(&c.tr("market.nothing_to_sell", &[])));
                    return Ok(());
                }
                match Economy::deposit(u, "", total) {
                    Ok(out) if out.is_done() => {
                        if let Ok(air) = ItemStack::of("minecraft:air", 1) {
                            for sn in matched_slots {
                                let _ = ctx.player(u).set_slot(&sn, &air);
                            }
                        }
                        let _ = Player::new(u).send(Text::legacy(&c.tr(
                            "market.sold_all",
                            &[
                                ("count", &count_fish.to_string()),
                                ("total", &format!("{total:.2}")),
                            ],
                        )));
                    }
                    _ => {
                        let _ = Player::new(u).send(Text::legacy(&c.tr("market.eco_unavailable", &[])));
                    }
                }
                Ok(())
            });
            Ok(1)
        }))
        .then(
            Cmd::literal("comp")
                .then(Cmd::literal("status").executes(|plugin, _ctx, inv| {
                    let c = plugin.config();
                    if let Some(a) = plugin.comps.snapshot() {
                        let left = ((a.end_ms - now_ms()).max(0) / 1000).to_string();
                        let (leader, score) = a.leader();
                        inv.reply(&Text::legacy(&c.tr(
                            "comp.status",
                            &[
                                ("goal", &a.goal),
                                ("seconds", &left),
                                ("leader", &leader),
                                ("score", &format!("{score:.1}")),
                            ],
                        )))?;
                    } else {
                        inv.reply(&Text::legacy(&c.tr("comp.none_active", &[])))?;
                    }
                    Ok(1)
                }))
                .then(
                    Cmd::literal("start")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| {
                            let c = plugin.config();
                            if plugin.comps.start("CATCH_AMOUNT", 300, now_ms()) {
                                let msg = c.tr("comp.started", &[("goal", "CATCH_AMOUNT"), ("seconds", "300")]);
                                inv.reply(&Text::legacy(&msg))?;
                                for p in Player::online().unwrap_or_default() {
                                    let _ = p.send(Text::legacy(&msg));
                                }
                                Ok(1)
                            } else {
                                inv.reply(&Text::legacy(&c.tr("comp.already_active", &[])))?;
                                Ok(0)
                            }
                        })
                        .then(Cmd::argument("goal", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let c = plugin.config();
                            let raw_goal = inv.string("goal").unwrap_or("CATCH_AMOUNT").to_ascii_uppercase();
                            let goal = match raw_goal.as_str() {
                                "CATCH_AMOUNT" | "TOTAL_SCORE" | "MAX_SIZE" | "TOTAL_SIZE" => raw_goal.as_str(),
                                _ => "CATCH_AMOUNT",
                            };
                            if plugin.comps.start(goal, 300, now_ms()) {
                                let msg = c.tr("comp.started", &[("goal", goal), ("seconds", "300")]);
                                inv.reply(&Text::legacy(&msg))?;
                                for p in Player::online().unwrap_or_default() {
                                    let _ = p.send(Text::legacy(&msg));
                                }
                                Ok(1)
                            } else {
                                inv.reply(&Text::legacy(&c.tr("comp.already_active", &[])))?;
                                Ok(0)
                            }
                        })),
                )
                .then(
                    Cmd::literal("stop")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| {
                            let c = plugin.config();
                            if let Some(fin) = plugin.comps.stop() {
                                let (winner, score) = fin.leader();
                                let msg = if fin.scores.is_empty() {
                                    c.tr("comp.no_winner", &[])
                                } else {
                                    c.tr("comp.ended", &[("winner", &winner), ("score", &format!("{score:.1}"))])
                                };
                                inv.reply(&Text::legacy(&msg))?;
                                Ok(1)
                            } else {
                                inv.reply(&Text::legacy(&c.tr("comp.none_active", &[])))?;
                                Ok(0)
                            }
                        }),
                ),
        )
        .then(
            Cmd::literal("give")
                .requires(PERM_ADMIN)
                .then(
                    Cmd::argument("player", ArgType::Player).then(
                        Cmd::argument("id", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let Some(&target) = inv.players("player").first() else {
                                return Ok(0);
                            };
                            let Some(id) = inv.string("id").map(str::to_owned) else {
                                return Ok(0);
                            };
                            let c = plugin.config();
                            let Some(fish) = c.items.get(&id).cloned() else {
                                inv.reply(&Text::legacy(&format!("§cUnknown fish id: {id}")))?;
                                return Ok(0);
                            };
                            let size = ((fish.min_size + fish.max_size) * 0.5 * 10.0).round() / 10.0;
                            let season = current_season_tag();
                            let _ = scheduler::run_on(Owner::Entity(target), 0, move |ctx| {
                                if let Ok(stack) = build_fish_stack(&fish, size, &season) {
                                    let _ = ctx.player(target).give(&stack);
                                }
                                Ok(())
                            });
                            inv.reply(&Text::legacy(&format!("§a✓ Gave {id} ({size:.1}cm)")))?;
                            Ok(1)
                        }),
                    ),
                ),
        )
}

soulshale_plugin::export_plugin!(concurrent CustomFishing);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_lab_customfishing_and_tracks_stats_and_comps() {
        let dir = std::path::Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\CustomFishing");
        if dir.is_dir() {
            let cfg = FishConfigBundle::load(dir);
            assert!(cfg.items.len() >= 10, "expected >=10 fish items, got {}", cfg.items.len());
            assert!(cfg.items.contains_key("clam"));
            assert!(cfg.items.contains_key("crab"));
            let rolled = roll_fish(&cfg, "summer", 42);
            assert!(rolled.is_some());
        }

        let st = FishStorage::in_memory().expect("db");
        let p = Uuid { hi: 1, lo: 2 };
        assert!(st.record_catch(p, "crab", 25.0));
        assert!(!st.record_catch(p, "crab", 20.0));
        assert!(st.record_catch(p, "crab", 35.5));
        let stats = st.stats(p);
        assert_eq!(stats.total_caught, 3);
        assert_eq!(stats.unique_species, 1);
        assert!((stats.max_size - 35.5).abs() < 0.01);

        let cm = CompetitionManager::default();
        assert!(cm.start("MAX_SIZE", 60, 1000));
        cm.record_catch(p, "Alice", 22.0, 50.0);
        cm.record_catch(p, "Alice", 41.2, 80.0);
        assert_eq!(cm.snapshot().expect("active").leader(), ("Alice".to_owned(), 41.2));
        assert!(cm.finish_if_expired(62_000).is_some());
    }

    #[test]
    fn en_and_vi_translations_have_exact_key_parity() {
        let dir = std::env::temp_dir().join("cfish_parity_test");
        let cfg = FishConfigBundle::load(&dir);
        let en = cfg.translations.get("en").expect("en");
        let vi = cfg.translations.get("vi").expect("vi");
        let en_keys: std::collections::BTreeSet<&String> = en.keys().collect();
        let vi_keys: std::collections::BTreeSet<&String> = vi.keys().collect();
        assert_eq!(en_keys, vi_keys, "en.yml and vi.yml keys must match 1:1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
