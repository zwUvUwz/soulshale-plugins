//! `rpgskills` — native Rust Soulshale plugin inspired by `mcMMO`.
//!
//! Features:
//! - Direct compatibility with sibling `../mcMMO/` (`config.yml`, `experience.yml`, `advanced.yml`,
//!   `skillranks.yml`, `party.yml`, `treasures.yml`, `fishing_treasures.yml`, `world_blacklist.txt`,
//!   `flatfile/mcmmo.users`, `flatfile/parties.yml`).
//! - All 18 primary mcMMO skills (+ `Spears` alias), configurable LINEAR/EXPONENTIAL XP curves,
//!   level-up chat/title/milestone broadcasts, power level calculation, bonus double drops,
//!   super abilities, and party CRUD + XP sharing + `/party chat`.
//! - Complete command suite (`/mcmmo`, `/mcstats`, `/mctop`, `/mcrank`, `/mcability`, `/addxp`,
//!   `/addlevels`, `/mmoedit`, `/party`, and 13 individual skill commands).
//! - `%mcmmo_*%` placeholders & `rpgskills.v1` C-ABI service matching `rpgskills-gui` and
//!   `mcmmo-stats`.

pub mod commands;
pub mod config;
pub mod engine;
pub mod placeholders;
pub mod service;
pub mod skills;
pub mod storage;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::i18n::I18n;
use parking_lot::Mutex;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;

use crate::commands::{broadcast_party_chat, notify_level_up};
use crate::engine::{RpgEngine, now_ms};
use crate::skills::SkillType;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "rpgskills";

/// Main concurrent plugin handle for `rpgskills`.
#[derive(Debug)]
pub struct RpgSkills {
    /// Core thread-safe RPG skills engine.
    pub engine: Arc<RpgEngine>,
    /// Localized message catalog.
    pub i18n: Arc<I18n>,
    /// Periodic auto-save task handle.
    save_task: Mutex<Option<TaskId>>,
}

impl ConcurrentPlugin for RpgSkills {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/rpgskills"));
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));
        let engine = Arc::new(RpgEngine::new(data_dir));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_events(load)?;

        service::set_global_engine(Arc::clone(&engine));
        service::provide()?;

        Ok(Self {
            engine,
            i18n,
            save_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("rpgskills.skills.*", "Rèn luyện và lên cấp toàn bộ kỹ năng RPG", "Train and level all RPG skills", "/rpg", 1);
        abi_support::perms::register_perm_meta("rpgskills.commands.*", "Sử dụng tất cả lệnh kỹ năng RPG cơ bản", "Use all basic RPG skill commands", "/rpg", 1);
        abi_support::perms::register_perm_meta("rpgskills.ability.*", "Kích hoạt toàn bộ kỹ năng chủ động", "Activate all active skill abilities", "/mcability", 1);
        abi_support::perms::register_perm_meta("rpgskills.admin", "Quyền quản trị RpgSkills (addxp/mmoedit)", "Administer RpgSkills plugin", "/rpg", 2);
        let cfg = self.engine.config();
        for w in &cfg.warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        if let Err(err) = placeholders::register(Arc::clone(&self.engine)) {
            soulshale_plugin::debug!("{PLUGIN_ID}: placeholder registration skipped: {err}");
        }

        let interval_ticks = cfg.save_interval_minutes.max(1).saturating_mul(60 * 20);
        let engine_for_save = Arc::clone(&self.engine);
        let task_id = scheduler::every(Owner::Global, interval_ticks, interval_ticks, move |_ctx| {
            if let Err(err) = engine_for_save.save_if_dirty() {
                soulshale_plugin::warn!("{PLUGIN_ID}: auto-save failed: {err}");
            }
            Ok(())
        })?;
        *self.save_task.lock() = Some(task_id);

        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, users={}, parties={}, retro={}, service={})",
            env!("CARGO_PKG_VERSION"),
            self.engine.config_dir().display(),
            self.engine.user_count(),
            self.engine.party_count(),
            cfg.retro_mode,
            service::SERVICE_RPGSKILLS_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task) = self.save_task.lock().take() {
            let _ = task.cancel();
        }
        let _ = placeholders::unregister();
        let _ = service::withdraw();
        service::clear_global_engine();
        if let Err(err) = self.engine.save_all() {
            soulshale_plugin::warn!("{PLUGIN_ID}: shutdown save failed: {err}");
        }
        Ok(())
    }
}

fn register_events(load: &mut Load<RpgSkills, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::PlayerJoin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin
                .engine
                .on_player_join(ev.player(), ev.name(), now_ms());
            Ok(())
        })?;

    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin.engine.on_player_leave(ev.player());
            Ok(())
        })?;

    load.on::<event::PlayerChat>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let uuid = ev.player();
            if plugin.engine.is_party_chat_enabled(uuid)
                && plugin.engine.get_party_name(uuid).is_some()
            {
                ev.cancel();
                broadcast_party_chat(plugin, uuid, ev.text());
            }
            Ok(())
        })?;

    load.on::<event::PlayerInteract>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            use soulshale_plugin::abi::events::interact;
            if ev.action() != interact::USE_ITEM && ev.action() != interact::USE_ON_BLOCK {
                return Ok(());
            }
            let uuid = ev.player();
            if !Player::new(uuid)
                .has_permission(commands::PERM_ABILITY_ALL)
                .unwrap_or(false)
            {
                return Ok(());
            }
            let world_name = world_folder_name(ev.world());
            let cfg = plugin.engine.config();
            if let Some(ref wn) = world_name
                && cfg.is_world_blacklisted(wn)
            {
                return Ok(());
            }
            let item_id = ev
                .item()
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_default();
            let Some(skill) = crate::engine::RpgEngine::skill_for_tool(&item_id) else {
                return Ok(());
            };
            let Some(ab_name) = skill.ability_name() else {
                return Ok(());
            };
            let now = now_ms();
            match plugin.engine.ready_ability(uuid, skill, now, 4_000) {
                Ok(true) => {
                    let msg = plugin
                        .i18n
                        .get("ability.ready", &[("ability", ab_name)]);
                    let _ = Player::new(uuid).send(Text::legacy(&msg));
                    // Blast Mining: sneaking + right-clicking with a pickaxe while Mining >= 125
                    // triggers a controlled mini-detonation on the targeted block.
                    if skill == SkillType::Mining
                        && ev.action() == interact::USE_ON_BLOCK
                        && plugin.engine.get_skill_level(uuid, SkillType::Mining) >= 125
                        && Player::new(uuid)
                            .position()
                            .is_ok_and(|pos| pos.pitch > -90.0)
                    {
                        let target = ev.pos();
                        let world = ev.world();
                        let allowed = soulshale_plugin::services::may(
                            Some(uuid),
                            soulshale_plugin::services::Action::Break,
                            World(world),
                            target,
                        )
                        .unwrap_or(false);
                        if !allowed {
                            return Ok(());
                        }
                        let blast_msg = plugin
                            .i18n
                            .get("ability.blast_mining", &[("power", "2.0")]);
                        let engine_ref = Arc::clone(&plugin.engine);
                        let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                            if pctx.player(uuid).sneaking().unwrap_or(false)
                                && engine_ref
                                    .try_activate_ability(uuid, SkillType::Mining, now_ms())
                                    .is_ok()
                            {
                                let at = Vec3 {
                                    x: f64::from(target.x) + 0.5,
                                    y: f64::from(target.y) + 0.5,
                                    z: f64::from(target.z) + 0.5,
                                };
                                let _ = pctx.world(world).explode(at, 2.0, 0, uuid);
                                let _ = Player::new(uuid).action_bar(Text::legacy(&blast_msg));
                            }
                            Ok(())
                        });
                    }
                }
                Ok(false) => {}
                Err(cd) if cd > 0 => {
                    let cd_s = cd.to_string();
                    let msg = plugin
                        .i18n
                        .get("ability.cooldown", &[("ability", ab_name), ("secs", &cd_s)]);
                    let _ = Player::new(uuid).action_bar(Text::legacy(&msg));
                }
                Err(_) => {}
            }
            Ok(())
        })?;

    load.on::<event::BlockBreak>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let uuid = ev.player();
            if !Player::new(uuid)
                .has_permission(commands::PERM_SKILLS_ALL)
                .unwrap_or(false)
            {
                return Ok(());
            }
            let cfg = plugin.engine.config();
            if let Some(wn) = world_folder_name(ev.world())
                && cfg.is_world_blacklisted(&wn)
            {
                return Ok(());
            }
            let block_name = soulshale_plugin::BlockState(ev.state())
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_else(|| "minecraft:air".to_owned());
            let now = now_ms();
            for skill in [
                SkillType::Mining,
                SkillType::Woodcutting,
                SkillType::Herbalism,
                SkillType::Excavation,
            ] {
                if let Some(xp) = cfg.block_xp_for(skill, &block_name)
                    && xp > 0
                {
                    if let Ok(Some(dur)) = plugin.engine.consume_and_activate_readied(uuid, skill, now)
                        && let Some(ab_name) = skill.ability_name()
                    {
                        let dur_s = dur.to_string();
                        let msg = plugin
                            .i18n
                            .get("ability.activated", &[("ability", ab_name), ("secs", &dur_s)]);
                        let _ = Player::new(uuid).send(Text::legacy(&msg));
                        if skill == SkillType::Mining || skill == SkillType::Excavation {
                            let bar = plugin.i18n.get(
                                "ability.active_bar",
                                &[("ability", ab_name), ("secs", &dur_s)],
                            );
                            let _ = Player::new(uuid).action_bar(Text::legacy(&bar));
                        }
                    }
                    let boosted_xp = if plugin.engine.is_ability_active(uuid, skill, now) {
                        xp.saturating_mul(2)
                    } else {
                        xp
                    };
                    award_xp_with_party(plugin, uuid, skill, boosted_xp, false);
                    break;
                }
            }
            Ok(())
        })?;

    load.on::<event::EntityDamage>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let attacker = ev.attacker();
            if attacker.is_nil() {
                return Ok(());
            }
            let now = now_ms();
            // Try matching readied Swords / Axes / Unarmed combat ability.
            for skill in [SkillType::Swords, SkillType::Axes, SkillType::Unarmed] {
                if let Ok(Some(dur)) =
                    plugin.engine.consume_and_activate_readied(attacker, skill, now)
                    && let Some(ab_name) = skill.ability_name()
                {
                    let dur_s = dur.to_string();
                    let msg = plugin
                        .i18n
                        .get("ability.activated", &[("ability", ab_name), ("secs", &dur_s)]);
                    let _ = Player::new(attacker).send(Text::legacy(&msg));
                    break;
                }
            }
            let active_bonus = [SkillType::Swords, SkillType::Axes, SkillType::Unarmed]
                .iter()
                .any(|&s| plugin.engine.is_ability_active(attacker, s, now));
            if active_bonus {
                ev.set_amount(ev.amount() * 1.25);
            }
            Ok(())
        })?;

    Ok(())
}

fn award_xp_with_party(
    plugin: &RpgSkills,
    uuid: Uuid,
    skill: SkillType,
    raw_xp: i64,
    is_pvp: bool,
) {
    let username = plugin
        .engine
        .get_profile(uuid)
        .map_or_else(|| "Player".to_owned(), |p| p.username);

    if let Some(party) = plugin.engine.get_player_party(uuid)
        && party.members.len() > 1
    {
        let online_ids: std::collections::HashSet<u128> = Player::online()
            .ok()
            .map(|list| list.into_iter().map(|p| p.uuid().to_u128()).collect())
            .unwrap_or_default();
        let src_pos = Player::new(uuid).position().ok();
        let max_range_sq = {
            let r = plugin.engine.config().party_share_range;
            r * r
        };
        let eligible: Vec<Uuid> = party
            .members
            .iter()
            .filter_map(|ms| storage::parse_uuid(ms))
            .filter(|&mu| {
                if mu.to_u128() == uuid.to_u128() {
                    return true;
                }
                if !online_ids.contains(&mu.to_u128()) {
                    return false;
                }
                if let (Some(sp), Ok(mp)) = (src_pos.as_ref(), Player::new(mu).position()) {
                    if sp.world != mp.world {
                        return false;
                    }
                    let dx = sp.pos.x - mp.pos.x;
                    let dy = sp.pos.y - mp.pos.y;
                    let dz = sp.pos.z - mp.pos.z;
                    max_range_sq <= 0.0 || (dx * dx + dy * dy + dz * dz) <= max_range_sq
                } else {
                    false
                }
            })
            .collect();
        if eligible.len() > 1 {
            let share = plugin.engine.party_xp_share_amount(raw_xp, eligible.len());
            if share > 0 {
                for member_uuid in eligible {
                    if let Some(out) = plugin
                        .engine
                        .add_skill_xp(member_uuid, skill, share, true, is_pvp)
                    {
                        let m_name = plugin
                            .engine
                            .get_profile(member_uuid)
                            .map_or_else(|| "Player".to_owned(), |p| p.username);
                        notify_level_up(plugin, member_uuid, &m_name, &out);
                    }
                }
            }
            return;
        }
    }

    if let Some(out) = plugin
        .engine
        .add_skill_xp(uuid, skill, raw_xp, true, is_pvp)
    {
        notify_level_up(plugin, uuid, &username, &out);
    }
}

fn world_folder_name(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        // SAFETY: Host string slice is valid for the duration of the callback.
        if let Ok(folder) = unsafe { abi_support::ffi::read_str(info.folder) }
            && !folder.is_empty()
        {
            name = Some(folder.to_owned());
        }
    });
    name
}

soulshale_plugin::export_plugin!(concurrent RpgSkills);

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::mem::{offset_of, size_of};
    use std::path::Path;

    use abi_support::ffi::uuid_to_bytes;
    use abi_support::service::validate_table_header;

    use crate::config::{RpgConfig, XpCurve, load_from_dir};
    use crate::engine::{PartyError, RpgEngine};
    use crate::placeholders::resolve_placeholder;
    use crate::service::{
        RPGSKILLS_SERVICE_V1, RpgSkillsServiceV1, SERVICE_RPGSKILLS_V1, set_global_engine,
    };
    use crate::storage::{PlayerProfile, load_parties_file, load_users_file, parse_uuid, uuid_to_dashed};

    fn uid(n: u64) -> Uuid {
        Uuid {
            hi: 0x1111_2222_3333_4444,
            lo: n,
        }
    }

    fn make_engine() -> Arc<RpgEngine> {
        let cfg = RpgConfig {
            retro_mode: true,
            xp_curve: XpCurve::Linear,
            linear_base: 1020.0,
            linear_multiplier: 20.0,
            ..RpgConfig::default()
        };
        Arc::new(RpgEngine::from_parts(
            PathBuf::from("test_rpgskills"),
            cfg,
            vec!["# test db".to_owned()],
            HashMap::new(),
            HashMap::new(),
        ))
    }

    #[test]
    fn real_lab_mcmmo_configs_and_users_readonly() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\mcMMO");
        if !lab_dir.join("flatfile").join("rpgskills.users").is_file() {
            return;
        }

        let cfg = load_from_dir(lab_dir);
        assert!(
            cfg.warnings.is_empty(),
            "unexpected config warnings: {:?}",
            cfg.warnings
        );
        assert!(cfg.retro_mode);
        assert!(cfg.party_enabled);
        assert_eq!(cfg.xp_curve, XpCurve::Linear);
        assert!((cfg.linear_base - 1020.0).abs() < f64::EPSILON);
        assert!((cfg.linear_multiplier - 20.0).abs() < f64::EPSILON);
        assert!(cfg.block_xp_for(SkillType::Mining, "diamond_ore").unwrap_or(0) > 0);
        assert!(!cfg.excavation_treasures.is_empty());
        assert!(!cfg.fishing_treasures.is_empty());
        assert!(!cfg.skill_ranks.is_empty());

        let users_path = lab_dir.join("flatfile").join("rpgskills.users");
        let loaded = load_users_file(&users_path).expect("load mcmmo.users");
        assert!(!loaded.profiles.is_empty(), "expected at least 1 profile in mcmmo.users");
        let fdx = loaded
            .profiles
            .values()
            .find(|p| p.username == "FDxMinh")
            .expect("FDxMinh present");
        assert_eq!(fdx.uuid_str, "b8fd5549-25aa-30ba-819e-18fbd71b3b72");
        assert!(fdx.last_login_ms > 0);

        // Verify exact lossless roundtrip serialization of FDxMinh line
        let raw_line = std::fs::read_to_string(&users_path)
            .expect("read raw")
            .lines()
            .find(|l| l.starts_with("FDxMinh:"))
            .expect("raw FDxMinh line")
            .trim_end_matches('\r')
            .to_owned();
        assert_eq!(fdx.to_mcmmo_line(), raw_line);

        let parties_path = lab_dir.join("flatfile").join("parties.yml");
        let parties = load_parties_file(&parties_path).expect("load empty parties.yml");
        assert!(parties.is_empty());
    }

    #[test]
    fn xp_curve_level_up_power_level_and_bonus_drops() {
        let engine = make_engine();
        let p = uid(1);
        engine.on_player_join(p, "Miner", 1_000);

        // Linear: lvl 0 -> 1020 XP, lvl 1 -> 1040 XP
        let cfg = engine.config();
        assert_eq!(cfg.xp_to_next_level(0), 1020);
        assert_eq!(cfg.xp_to_next_level(1), 1040);

        let out = engine
            .add_skill_xp(p, SkillType::Mining, 2100, false, false)
            .expect("xp outcome");
        assert_eq!(out.old_level, 0);
        assert_eq!(out.new_level, 2);
        assert_eq!(out.current_xp, 40); // 2100 - 1020 - 1040
        assert!(out.leveled_up());
        assert_eq!(out.power_level, 2);

        // Child skills Salvage/Smelting do not inflate power level
        engine.set_skill_level(p, SkillType::Smelting, 50);
        assert_eq!(engine.get_power_level(p), 2);

        // Double drop chance scales linearly in retro mode (0..1000 -> 0..100%)
        assert!((cfg.bonus_drop_chance(SkillType::Mining, 250, "diamond_ore") - 25.0).abs() < 0.01);
        assert!((cfg.bonus_drop_chance(SkillType::Mining, 2000, "stone") - 100.0).abs() < 0.01);
    }

    #[test]
    fn party_crud_invites_and_xp_share() {
        let engine = make_engine();
        let a = uid(10);
        let b = uid(11);
        engine.on_player_join(a, "Alice", 1_000);
        engine.on_player_join(b, "Bob", 1_000);

        let party = engine.party_create(a, "Alice", "Knights").expect("create");
        assert_eq!(party.name, "Knights");
        assert!(engine.is_party_leader(a));
        assert_eq!(engine.party_create(a, "Alice", "Other"), Err(PartyError::AlreadyInParty));

        engine.party_invite(a, b).expect("invite");
        engine.party_join(b, "knights").expect("join");
        assert_eq!(engine.get_party_name(b).as_deref(), Some("Knights"));

        // 2-member share with 1.1x bonus: 100 * 1.1 / 2 = 55
        assert_eq!(engine.party_xp_share_amount(100, 2), 55);

        assert_eq!(engine.party_kick(b, a), Err(PartyError::NotLeader));
        engine.party_leave(a).expect("leave");
        // Bob promoted to leader
        assert!(engine.is_party_leader(b));
        engine.party_leave(b).expect("last leave disbands");
        assert_eq!(engine.party_count(), 0);
    }

    #[test]
    fn leaderboard_placeholders_and_rpgskills_v1_abi() {
        let engine = make_engine();
        let a = uid(100);
        let b = uid(101);
        engine.on_player_join(a, "Alpha", 1_000);
        engine.on_player_join(b, "Beta", 1_000);
        engine.set_skill_level(a, SkillType::Mining, 50);
        engine.set_skill_level(b, SkillType::Mining, 120);
        engine.add_skill_xp(b, SkillType::Mining, 250, false, false);
        engine.party_create(b, "Beta", "Vanguard").expect("party");

        assert_eq!(
            resolve_placeholder(&engine, Some(b), "power_level").as_deref(),
            Some("120")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(b), "level_mining").as_deref(),
            Some("120")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(b), "xp_amount_mining").as_deref(),
            Some("250")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(b), "rank_mining").as_deref(),
            Some("1")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(a), "rank_power").as_deref(),
            Some("2")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(b), "party_name").as_deref(),
            Some("Vanguard")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(b), "is_party_leader").as_deref(),
            Some("true")
        );

        // C-ABI header and callback validation
        assert_eq!(offset_of!(RpgSkillsServiceV1, header), 0);
        assert!(size_of::<RpgSkillsServiceV1>() > size_of::<abi_support::service::ServiceHeader>());
        assert_eq!(SERVICE_RPGSKILLS_V1, "rpgskills.v1");
        let raw_ptr = (&raw const RPGSKILLS_SERVICE_V1).cast::<std::ffi::c_void>();
        let validated = unsafe {
            // SAFETY: `RPGSKILLS_SERVICE_V1` is a valid `'static` service table with header at offset 0.
            validate_table_header::<RpgSkillsServiceV1>(
                raw_ptr,
                RPGSKILLS_SERVICE_V1.header.version,
                1,
            )
        };
        assert!(validated.is_some());

        set_global_engine(Arc::clone(&engine));
        let b_bytes = uuid_to_bytes(b);
        let skill = b"mining";
        assert_eq!(
            (RPGSKILLS_SERVICE_V1.get_skill_level)(
                std::ptr::null(),
                b_bytes.as_ptr(),
                skill.as_ptr(),
                skill.len()
            ),
            120
        );
        assert_eq!(
            (RPGSKILLS_SERVICE_V1.get_skill_xp)(
                std::ptr::null(),
                b_bytes.as_ptr(),
                skill.as_ptr(),
                skill.len()
            ),
            250
        );
        assert_eq!(
            (RPGSKILLS_SERVICE_V1.get_power_level)(std::ptr::null(), b_bytes.as_ptr()),
            120
        );
        assert_eq!(
            (RPGSKILLS_SERVICE_V1.add_skill_xp)(
                std::ptr::null(),
                b_bytes.as_ptr(),
                skill.as_ptr(),
                skill.len(),
                50
            ),
            1
        );
        assert_eq!(
            (RPGSKILLS_SERVICE_V1.get_skill_xp)(
                std::ptr::null(),
                b_bytes.as_ptr(),
                skill.as_ptr(),
                skill.len()
            ),
            300
        );

        let mut buf = [0u8; 512];
        let power = b"power";
        let n = (RPGSKILLS_SERVICE_V1.get_top_json)(
            std::ptr::null(),
            power.as_ptr(),
            power.len(),
            10,
            buf.as_mut_ptr(),
            buf.len(),
        );
        let json = std::str::from_utf8(&buf[..n]).expect("valid json");
        let parsed: serde_json::Value = serde_json::from_str(json).expect("json array");
        assert_eq!(parsed[0]["name"], "Beta");
        assert_eq!(parsed[0]["level"], 120);

        let mut pbuf = [0u8; 64];
        let pn = (RPGSKILLS_SERVICE_V1.get_party_name)(
            std::ptr::null(),
            b_bytes.as_ptr(),
            pbuf.as_mut_ptr(),
            pbuf.len(),
        );
        assert_eq!(std::str::from_utf8(&pbuf[..pn]).expect("utf8"), "Vanguard");

        assert_eq!(
            parse_uuid(&uuid_to_dashed(a)).expect("roundtrip uuid").to_u128(),
            a.to_u128()
        );
    }

    #[test]
    fn skill_parsing_includes_all_18_and_spears_alias() {
        assert_eq!(SkillType::ALL.len(), 18);
        for s in SkillType::ALL {
            assert_eq!(SkillType::parse(s.key()), Some(s));
            assert_eq!(SkillType::parse(s.display_name()), Some(s));
        }
        assert_eq!(SkillType::parse("spears"), Some(SkillType::Tridents));
        assert_eq!(SkillType::parse("Spear"), Some(SkillType::Tridents));
        assert_eq!(RpgEngine::skill_for_tool("minecraft:diamond_pickaxe"), Some(SkillType::Mining));
        assert_eq!(RpgEngine::skill_for_tool("minecraft:iron_shovel"), Some(SkillType::Excavation));
        assert_eq!(RpgEngine::skill_for_tool("minecraft:netherite_axe"), Some(SkillType::Woodcutting));
        assert_eq!(RpgEngine::skill_for_tool("minecraft:golden_hoe"), Some(SkillType::Herbalism));
        assert_eq!(RpgEngine::skill_for_tool("minecraft:stone_sword"), Some(SkillType::Swords));
        assert_eq!(RpgEngine::skill_for_tool("air"), Some(SkillType::Unarmed));

        let engine = make_engine();
        let p = uid(777);
        engine.on_player_join(p, "Hero", 1_000);
        assert_eq!(engine.ready_ability(p, SkillType::Woodcutting, 1_000, 4_000), Ok(true));
        // Axe combat consumes Woodcutting readied state to activate Skull Splitter.
        assert_eq!(engine.consume_and_activate_readied(p, SkillType::Axes, 2_000), Ok(Some(2)));
        assert!(engine.is_ability_active(p, SkillType::Axes, 3_000));
        assert!(matches!(engine.ready_ability(p, SkillType::Axes, 5_000, 4_000), Err(cd) if cd > 0));
        engine.refresh_cooldowns(p);
        assert_eq!(engine.ready_ability(p, SkillType::Axes, 5_000, 4_000), Ok(true));

        let p = uid(999);
        engine.on_player_join(p, "OverflowTest", 1_000);
        let out = engine
            .add_skill_xp(p, SkillType::Mining, i64::MAX / 2, false, false)
            .expect("massive xp should terminate");
        assert!(out.new_level > 0);
        // Verify exact linear XP parity on small/medium values.
        let p2 = uid(1001);
        engine.on_player_join(p2, "LinearParity", 1_000);
        let out2 = engine
            .add_skill_xp(p2, SkillType::Mining, 2060, false, false)
            .expect("exact 2-level grant");
        assert_eq!(out2.new_level, 2);
        assert_eq!(out2.current_xp, 0);
        assert!(engine.party_xp_share_amount(1, 10) == 0);
        let dummy = PlayerProfile::new(uid(999), "Dummy", 0);
        assert_eq!(dummy.power_level(), 0);
    }
}
