//! Complete mcMMO command suite and permission matrix:
//! - `/mcmmo [reload|save|version|help]`
//! - `/mcstats [player]`
//! - `/mctop [skill] [page]`
//! - `/mcrank [player]`
//! - `/mcability`
//! - `/addxp <player> <skill> <xp>`
//! - `/addlevels <player> <skill> <lvl>`
//! - `/mmoedit <player> <skill> <lvl>`
//! - `/party <create|join|leave|invite|kick|info|chat|list>`
//! - Individual skill commands: `/mining`, `/woodcutting`, `/herbalism`, `/excavation`,
//!   `/fishing`, `/swords`, `/axes`, `/archery`, `/unarmed`, `/acrobatics`, `/mcrepair`
//!   (plus `/rpg repair` to avoid colliding with `adminsuite`'s `/repair`), `/alchemy`, `/taming`

use abi_support::i18n::I18n;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::RpgSkills;
use crate::engine::{PartyError, XpGainOutcome, now_ms};
use crate::skills::SkillType;

/// Permission: admin commands (`/mcmmo reload`, `/addxp`, `/addlevels`, `/mmoedit`).
pub const PERM_ADMIN: &str = "rpgskills.admin";
/// Permission: wildcard skill access.
pub const PERM_SKILLS_ALL: &str = "rpgskills.skills.*";
/// Permission: wildcard command access.
pub const PERM_COMMANDS_ALL: &str = "rpgskills.commands.*";
/// Permission: wildcard ability access.
pub const PERM_ABILITY_ALL: &str = "rpgskills.ability.*";

type Cmd = Command<RpgSkills, soulshale_plugin::Concurrent>;
type CmdHandler = fn(&RpgSkills, &Ctx<'_>, &Invocation<'_>) -> Result<i32>;

/// Registers all `rpgskills.*` permission nodes.
pub fn register_permissions(
    load: &mut Load<RpgSkills, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.permission(PERM_SKILLS_ALL, PermissionDefault::True)?;
    load.permission(PERM_COMMANDS_ALL, PermissionDefault::True)?;
    load.permission(PERM_ABILITY_ALL, PermissionDefault::True)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    Ok(())
}

/// Registers every `rpgskills` command.
pub fn register_commands(load: &mut Load<RpgSkills, soulshale_plugin::Concurrent>) -> Result<()> {
    let defs: &[(&str, CmdHandler)] = &[
        ("rpg", cmd_mcmmo),
        ("rpgskills", cmd_mcmmo),
        ("mcstats", cmd_mcstats),
        ("mctop", cmd_mctop),
        ("mcrank", cmd_mcrank),
        ("mcability", cmd_mcability),
        ("mccooldown", cmd_mcability),
        ("mccooldowns", cmd_mcability),
        ("addxp", cmd_addxp),
        ("addlevels", cmd_addlevels),
        ("mmoedit", cmd_mmoedit),
        ("party", cmd_party),
        ("partychat", cmd_partychat),
        ("mining", cmd_skill_info),
        ("woodcutting", cmd_skill_info),
        ("herbalism", cmd_skill_info),
        ("excavation", cmd_skill_info),
        ("fishing", cmd_skill_info),
        ("swords", cmd_skill_info),
        ("axes", cmd_skill_info),
        ("archery", cmd_skill_info),
        ("unarmed", cmd_skill_info),
        ("acrobatics", cmd_skill_info),
        ("mcrepair", cmd_skill_info),
        ("alchemy", cmd_skill_info),
        ("taming", cmd_skill_info),
        ("salvage", cmd_skill_info),
        ("smelting", cmd_skill_info),
        ("crossbows", cmd_skill_info),
        ("tridents", cmd_skill_info),
        ("maces", cmd_skill_info),
        ("spears", cmd_skill_info),
        ("mmopower", cmd_mmopower),
        ("powerlevel", cmd_mmopower),
        ("mmopowerlevel", cmd_mmopower),
        ("inspect", cmd_mcstats),
        ("mcinspect", cmd_mcstats),
        ("mmoinspect", cmd_mcstats),
        ("skillreset", cmd_skillreset),
        ("mcrefresh", cmd_mcrefresh),
    ];

    for (name, handler) in defs {
        let h = *handler;
        let tree = Cmd::literal(name).executes(h).then(
            Cmd::argument("args", ArgType::GreedyString)
                .suggests(|_plugin, _ctx, req| Ok(suggest_args(req.remaining())))
                .executes(h),
        );
        if let Err(err) = load.command(tree) {
            soulshale_plugin::warn!("rpgskills: command '/{name}' skipped: {err}");
        }
    }
    Ok(())
}

/// Basic tab completions for skills and party subcommands.
#[must_use]
pub fn suggest_args(remaining: &str) -> Vec<String> {
    let prefix = remaining.trim().to_ascii_lowercase();
    let mut items: Vec<String> = SkillType::ALL.iter().map(|s| s.key().to_owned()).collect();
    for s in [
        "power", "create", "join", "leave", "invite", "kick", "info", "chat", "list", "reload",
        "save", "version",
    ] {
        items.push(s.to_owned());
    }
    items.retain(|i| i.starts_with(&prefix));
    items
}

fn reply(inv: &Invocation<'_>, text: &str) {
    let _ = inv.reply(&Text::legacy(text));
}

fn sender_uuid(inv: &Invocation<'_>) -> Option<Uuid> {
    match inv.sender() {
        Sender::Player(p) => Some(p),
        _ => None,
    }
}

fn has_admin(inv: &Invocation<'_>) -> bool {
    match sender_uuid(inv) {
        Some(uuid) => Player::new(uuid).has_permission(PERM_ADMIN).unwrap_or(false),
        None => true,
    }
}

fn args_vec(inv: &Invocation<'_>) -> Vec<String> {
    inv.string("args")
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// Sends level-up chat notification, title, sound, and optional milestone broadcast.
pub fn notify_level_up(plugin: &RpgSkills, uuid: Uuid, username: &str, out: &XpGainOutcome) {
    if !out.leveled_up() {
        return;
    }
    let i18n = &plugin.i18n;
    let cfg = plugin.engine.config();
    let p = Player::new(uuid);
    let delta = (out.new_level - out.old_level).to_string();
    let level = out.new_level.to_string();
    let msg = i18n.get(
        "levelup.chat",
        &[("skill", out.skill.display_name()), ("delta", &delta), ("level", &level)],
    );
    let _ = p.send(Text::legacy(&msg));

    if cfg.level_up_titles {
        let _ = p.title(
            &Text::legacy(&i18n.get("levelup.title", &[("skill", out.skill.display_name())])),
            &Text::legacy(&i18n.get("levelup.subtitle", &[("level", &level)])),
            10,
            40,
            10,
        );
    }

    if cfg.level_up_broadcast_enabled {
        let interval = cfg.level_up_milestone_interval.max(1);
        let crossed = (out.old_level / interval) < (out.new_level / interval);
        if crossed {
            let milestone = ((out.new_level / interval) * interval).to_string();
            let _ = soulshale_plugin::server::broadcast(Text::legacy(&i18n.get(
                "levelup.milestone",
                &[
                    ("player", username),
                    ("skill", out.skill.display_name()),
                    ("milestone", &milestone),
                ],
            )));
        }
    }
}

fn cmd_mcmmo(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let args = args_vec(inv);
    let sub = args
        .first()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "help".to_owned());

    match sub.as_str() {
        "reload" => {
            if !has_admin(inv) {
                reply(inv, &i18n.raw("errors.no_perm_reload"));
                return Ok(0);
            }
            i18n.reload();
            let cfg = plugin.engine.reload_config();
            let dir = cfg.config_dir.display().to_string();
            let warns = cfg.warnings.len().to_string();
            reply(inv, &i18n.get("cmd.reload.ok", &[("dir", &dir), ("warnings", &warns)]));
        }
        "save" => {
            if !has_admin(inv) {
                reply(inv, &i18n.raw("errors.no_perm_save"));
                return Ok(0);
            }
            match plugin.engine.save_all() {
                Ok(()) => {
                    let users = plugin.engine.user_count().to_string();
                    let parties = plugin.engine.party_count().to_string();
                    reply(inv, &i18n.get("cmd.save.ok", &[("users", &users), ("parties", &parties)]));
                }
                Err(e) => {
                    let err = e.to_string();
                    reply(inv, &i18n.get("cmd.save.err", &[("err", &err)]));
                }
            }
        }
        "version" => {
            let users = plugin.engine.user_count().to_string();
            let retro = plugin.engine.config().retro_mode.to_string();
            reply(
                inv,
                &i18n.get(
                    "cmd.version.body",
                    &[("version", env!("CARGO_PKG_VERSION")), ("users", &users), ("retro", &retro)],
                ),
            );
        }
        other if SkillType::parse(other).is_some() => {
            if let Some(uuid) = sender_uuid(inv)
                && let Some(skill) = SkillType::parse(other)
            {
                send_skill_info(plugin, inv, uuid, skill);
            } else {
                reply(inv, &i18n.raw("errors.players_only"));
                return Ok(0);
            }
        }
        _ => {
            for key in [
                "help.header",
                "help.mcstats",
                "help.mctop",
                "help.mcrank",
                "help.mcability",
                "help.party",
                "help.admin",
            ] {
                reply(inv, &i18n.raw(key));
            }
        }
    }
    Ok(1)
}

fn cmd_mcstats(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let args = args_vec(inv);
    let profile = if let Some(target_name) = args.first() {
        let Some(p) = plugin.engine.find_by_name(target_name) else {
            reply(inv, &i18n.get("errors.player_not_found", &[("player", target_name)]));
            return Ok(0);
        };
        p
    } else {
        let Some(uuid) = sender_uuid(inv) else {
            reply(inv, &i18n.raw("cmd.mcstats.usage"));
            return Ok(0);
        };
        let Some(p) = plugin.engine.get_profile(uuid) else {
            reply(inv, &i18n.raw("errors.no_profile"));
            return Ok(0);
        };
        p
    };

    let cfg = plugin.engine.config();
    reply(inv, &i18n.get("cmd.mcstats.header", &[("player", &profile.username)]));
    for cat in ["Gathering", "Combat", "Misc"] {
        reply(inv, &i18n.get("cmd.mcstats.category", &[("category", cat)]));
        for skill in SkillType::ALL.iter().filter(|s| s.category() == cat) {
            let lvl = profile.levels[skill.index()];
            let xp = profile.xp[skill.index()];
            let needed = cfg.xp_to_next_level(lvl);
            let (ls, xs, ns) = (lvl.to_string(), xp.to_string(), needed.to_string());
            reply(
                inv,
                &i18n.get(
                    "cmd.mcstats.row",
                    &[("skill", skill.display_name()), ("level", &ls), ("xp", &xs), ("needed", &ns)],
                ),
            );
        }
    }
    let power = profile.power_level().to_string();
    reply(inv, &i18n.get("cmd.mcstats.power", &[("power", &power)]));
    Ok(1)
}

fn cmd_mctop(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let args = args_vec(inv);
    let mut skill: Option<SkillType> = None;
    let mut page: usize = 1;

    if let Some(first) = args.first() {
        if let Ok(p) = first.parse::<usize>() {
            page = p.max(1);
        } else if !first.eq_ignore_ascii_case("power") && !first.eq_ignore_ascii_case("all") {
            match SkillType::parse(first) {
                Some(s) => skill = Some(s),
                None => {
                    reply(inv, &i18n.get("errors.unknown_skill", &[("skill", first)]));
                    return Ok(0);
                }
            }
            if let Some(pg_str) = args.get(1) {
                page = pg_str.parse::<usize>().unwrap_or(1).max(1);
            }
        } else if let Some(pg_str) = args.get(1) {
            page = pg_str.parse::<usize>().unwrap_or(1).max(1);
        }
    }

    let power_title = i18n.raw("cmd.mctop.power_title");
    let title = match skill {
        Some(s) => s.display_name(),
        None => power_title.as_str(),
    };
    let all = plugin.engine.leaderboard(skill, 0);
    let per_page = 10usize;
    let start = (page - 1) * per_page;
    let slice = if start < all.len() {
        &all[start..(start + per_page).min(all.len())]
    } else {
        &[]
    };

    let page_s = page.to_string();
    reply(inv, &i18n.get("cmd.mctop.header", &[("title", title), ("page", &page_s)]));
    if slice.is_empty() {
        reply(inv, &i18n.raw("cmd.mctop.empty"));
        return Ok(1);
    }
    for (i, entry) in slice.iter().enumerate() {
        let (rank_s, lvl_s, xp_s) = (
            (start + i + 1).to_string(),
            entry.level.to_string(),
            entry.xp.to_string(),
        );
        reply(
            inv,
            &i18n.get(
                "cmd.mctop.row",
                &[("rank", &rank_s), ("name", &entry.name), ("level", &lvl_s), ("xp", &xp_s)],
            ),
        );
    }
    Ok(1)
}

fn cmd_mcrank(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let args = args_vec(inv);
    let profile = if let Some(target_name) = args.first() {
        let Some(p) = plugin.engine.find_by_name(target_name) else {
            reply(inv, &i18n.get("errors.player_not_found", &[("player", target_name)]));
            return Ok(0);
        };
        p
    } else {
        let Some(uuid) = sender_uuid(inv) else {
            reply(inv, &i18n.raw("cmd.mcrank.usage"));
            return Ok(0);
        };
        let Some(p) = plugin.engine.get_profile(uuid) else {
            reply(inv, &i18n.raw("errors.no_profile"));
            return Ok(0);
        };
        p
    };

    reply(inv, &i18n.get("cmd.mcrank.header", &[("player", &profile.username)]));
    for skill in SkillType::ALL {
        let rank = plugin
            .engine
            .player_rank(profile.uuid, Some(skill))
            .unwrap_or(0)
            .to_string();
        let lvl = profile.levels[skill.index()].to_string();
        reply(
            inv,
            &i18n.get(
                "cmd.mcrank.row",
                &[("skill", skill.display_name()), ("rank", &rank), ("level", &lvl)],
            ),
        );
    }
    let power_rank = plugin.engine.player_rank(profile.uuid, None).unwrap_or(0).to_string();
    let power = profile.power_level().to_string();
    reply(inv, &i18n.get("cmd.mcrank.power", &[("rank", &power_rank), ("power", &power)]));
    Ok(1)
}

fn cmd_mcability(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let Some(uuid) = sender_uuid(inv) else {
        reply(inv, &i18n.raw("errors.players_only"));
        return Ok(0);
    };
    let cds = plugin.engine.ability_cooldowns(uuid, now_ms());
    reply(inv, &i18n.raw("cmd.mcability.header"));
    if cds.is_empty() {
        reply(inv, &i18n.raw("cmd.mcability.ready"));
        return Ok(1);
    }
    for (skill, rem_secs, active) in cds {
        let name = skill.ability_name().unwrap_or(skill.display_name());
        let secs = rem_secs.to_string();
        let key = if active {
            "cmd.mcability.active"
        } else {
            "cmd.mcability.cooldown"
        };
        reply(inv, &i18n.get(key, &[("name", name), ("secs", &secs)]));
    }
    Ok(1)
}

fn cmd_addxp(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    if !has_admin(inv) {
        reply(inv, &i18n.raw("errors.no_perm"));
        return Ok(0);
    }
    let args = args_vec(inv);
    if args.len() < 3 {
        reply(inv, &i18n.raw("cmd.addxp.usage"));
        return Ok(0);
    }
    let Some(profile) = plugin.engine.find_by_name(&args[0]) else {
        reply(inv, &i18n.get("errors.player_not_found", &[("player", &args[0])]));
        return Ok(0);
    };
    let Some(skill) = SkillType::parse(&args[1]) else {
        reply(inv, &i18n.get("errors.unknown_skill", &[("skill", &args[1])]));
        return Ok(0);
    };
    let Ok(xp) = args[2].parse::<i64>() else {
        reply(inv, &i18n.get("errors.invalid_xp", &[("val", &args[2])]));
        return Ok(0);
    };
    if let Some(out) = plugin.engine.add_skill_xp(profile.uuid, skill, xp, false, false) {
        notify_level_up(plugin, profile.uuid, &profile.username, &out);
        let (xp_s, old_s, new_s, cur_s, need_s) = (
            out.xp_added.to_string(),
            out.old_level.to_string(),
            out.new_level.to_string(),
            out.current_xp.to_string(),
            out.xp_needed.to_string(),
        );
        reply(
            inv,
            &i18n.get(
                "cmd.addxp.ok",
                &[
                    ("xp", &xp_s),
                    ("skill", skill.display_name()),
                    ("player", &profile.username),
                    ("old", &old_s),
                    ("new", &new_s),
                    ("cur", &cur_s),
                    ("needed", &need_s),
                ],
            ),
        );
    }
    Ok(1)
}

fn cmd_addlevels(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    if !has_admin(inv) {
        reply(inv, &i18n.raw("errors.no_perm"));
        return Ok(0);
    }
    let args = args_vec(inv);
    if args.len() < 3 {
        reply(inv, &i18n.raw("cmd.addlevels.usage"));
        return Ok(0);
    }
    let Some(profile) = plugin.engine.find_by_name(&args[0]) else {
        reply(inv, &i18n.get("errors.player_not_found", &[("player", &args[0])]));
        return Ok(0);
    };
    let Some(skill) = SkillType::parse(&args[1]) else {
        reply(inv, &i18n.get("errors.unknown_skill", &[("skill", &args[1])]));
        return Ok(0);
    };
    let Ok(delta) = args[2].parse::<i32>() else {
        reply(inv, &i18n.get("errors.invalid_levels", &[("val", &args[2])]));
        return Ok(0);
    };
    let new_lvl = plugin.engine.add_skill_levels(profile.uuid, skill, delta);
    let (ds, ls) = (delta.to_string(), new_lvl.to_string());
    reply(
        inv,
        &i18n.get(
            "cmd.addlevels.ok",
            &[("delta", &ds), ("skill", skill.display_name()), ("player", &profile.username), ("level", &ls)],
        ),
    );
    Ok(1)
}

fn cmd_mmoedit(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    if !has_admin(inv) {
        reply(inv, &i18n.raw("errors.no_perm"));
        return Ok(0);
    }
    let args = args_vec(inv);
    if args.len() < 3 {
        reply(inv, &i18n.raw("cmd.mmoedit.usage"));
        return Ok(0);
    }
    let Some(profile) = plugin.engine.find_by_name(&args[0]) else {
        reply(inv, &i18n.get("errors.player_not_found", &[("player", &args[0])]));
        return Ok(0);
    };
    let Some(skill) = SkillType::parse(&args[1]) else {
        reply(inv, &i18n.get("errors.unknown_skill", &[("skill", &args[1])]));
        return Ok(0);
    };
    let Ok(level) = args[2].parse::<i32>() else {
        reply(inv, &i18n.get("errors.invalid_level", &[("val", &args[2])]));
        return Ok(0);
    };
    let new_lvl = plugin.engine.set_skill_level(profile.uuid, skill, level);
    let ls = new_lvl.to_string();
    reply(
        inv,
        &i18n.get(
            "cmd.mmoedit.ok",
            &[("player", &profile.username), ("skill", skill.display_name()), ("level", &ls)],
        ),
    );
    Ok(1)
}

fn cmd_party(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let args = args_vec(inv);
    let sub = args
        .first()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "info".to_owned());

    match sub.as_str() {
        "list" => {
            let parties = plugin.engine.list_parties();
            reply(inv, &i18n.raw("cmd.party.list.header"));
            if parties.is_empty() {
                reply(inv, &i18n.raw("cmd.party.list.empty"));
            } else {
                for p in parties {
                    let (ms, ls) = (p.members.len().to_string(), p.level.to_string());
                    reply(
                        inv,
                        &i18n.get(
                            "cmd.party.list.row",
                            &[("name", &p.name), ("leader", &p.leader_name), ("members", &ms), ("level", &ls)],
                        ),
                    );
                }
            }
        }
        "create" => {
            let Some(uuid) = sender_uuid(inv) else {
                reply(inv, &i18n.raw("errors.players_only"));
                return Ok(0);
            };
            let Some(name) = args.get(1) else {
                reply(inv, &i18n.raw("cmd.party.create.usage"));
                return Ok(0);
            };
            let leader_name = plugin
                .engine
                .get_profile(uuid)
                .map_or_else(|| "Player".to_owned(), |p| p.username);
            match plugin.engine.party_create(uuid, &leader_name, name) {
                Ok(p) => reply(inv, &i18n.get("cmd.party.create.ok", &[("name", &p.name)])),
                Err(e) => reply(inv, &party_err_msg(i18n, e)),
            }
        }
        "join" => {
            let Some(uuid) = sender_uuid(inv) else {
                reply(inv, &i18n.raw("errors.players_only"));
                return Ok(0);
            };
            let Some(name) = args.get(1) else {
                reply(inv, &i18n.raw("cmd.party.join.usage"));
                return Ok(0);
            };
            match plugin.engine.party_join(uuid, name) {
                Ok(p) => reply(inv, &i18n.get("cmd.party.join.ok", &[("name", &p.name)])),
                Err(e) => reply(inv, &party_err_msg(i18n, e)),
            }
        }
        "leave" => {
            let Some(uuid) = sender_uuid(inv) else {
                reply(inv, &i18n.raw("errors.players_only"));
                return Ok(0);
            };
            match plugin.engine.party_leave(uuid) {
                Ok(name) => reply(inv, &i18n.get("cmd.party.leave.ok", &[("name", &name)])),
                Err(e) => reply(inv, &party_err_msg(i18n, e)),
            }
        }
        "invite" => {
            let Some(uuid) = sender_uuid(inv) else {
                reply(inv, &i18n.raw("errors.players_only"));
                return Ok(0);
            };
            let Some(target_name) = args.get(1) else {
                reply(inv, &i18n.raw("cmd.party.invite.usage"));
                return Ok(0);
            };
            let Some(target) = plugin.engine.find_by_name(target_name) else {
                reply(inv, &i18n.get("errors.player_not_found", &[("player", target_name)]));
                return Ok(0);
            };
            match plugin.engine.party_invite(uuid, target.uuid) {
                Ok(party_name) => {
                    reply(
                        inv,
                        &i18n.get(
                            "cmd.party.invite.ok",
                            &[("player", &target.username), ("party", &party_name)],
                        ),
                    );
                    let _ = Player::new(target.uuid).send(Text::legacy(&i18n.get(
                        "cmd.party.invite.target",
                        &[("party", &party_name)],
                    )));
                }
                Err(e) => reply(inv, &party_err_msg(i18n, e)),
            }
        }
        "kick" => {
            let Some(uuid) = sender_uuid(inv) else {
                reply(inv, &i18n.raw("errors.players_only"));
                return Ok(0);
            };
            let Some(target_name) = args.get(1) else {
                reply(inv, &i18n.raw("cmd.party.kick.usage"));
                return Ok(0);
            };
            let Some(target) = plugin.engine.find_by_name(target_name) else {
                reply(inv, &i18n.get("errors.player_not_found", &[("player", target_name)]));
                return Ok(0);
            };
            match plugin.engine.party_kick(uuid, target.uuid) {
                Ok(party_name) => {
                    reply(
                        inv,
                        &i18n.get(
                            "cmd.party.kick.ok",
                            &[("player", &target.username), ("party", &party_name)],
                        ),
                    );
                }
                Err(e) => reply(inv, &party_err_msg(i18n, e)),
            }
        }
        "chat" => {
            let Some(uuid) = sender_uuid(inv) else {
                reply(inv, &i18n.raw("errors.players_only"));
                return Ok(0);
            };
            if plugin.engine.get_party_name(uuid).is_none() {
                reply(inv, &i18n.raw("cmd.party.chat.not_in_party"));
                return Ok(0);
            }
            if args.len() > 1 {
                let message = args[1..].join(" ");
                broadcast_party_chat(plugin, uuid, &message);
            } else {
                let enabled = plugin.engine.toggle_party_chat(uuid);
                let state = i18n.raw(if enabled {
                    "cmd.party.chat.on"
                } else {
                    "cmd.party.chat.off"
                });
                reply(inv, &i18n.get("cmd.party.chat.toggle", &[("state", &state)]));
            }
        }
        _ => {
            let Some(uuid) = sender_uuid(inv) else {
                reply(inv, &i18n.raw("cmd.party.info.console_usage"));
                return Ok(0);
            };
            let Some(p) = plugin.engine.get_player_party(uuid) else {
                reply(inv, &i18n.raw("cmd.party.info.none"));
                return Ok(1);
            };
            let (ls, xs, ms) = (
                p.level.to_string(),
                p.xp.to_string(),
                p.members.len().to_string(),
            );
            reply(inv, &i18n.get("cmd.party.info.header", &[("name", &p.name)]));
            reply(inv, &i18n.get("cmd.party.info.leader", &[("leader", &p.leader_name)]));
            reply(inv, &i18n.get("cmd.party.info.level", &[("level", &ls), ("xp", &xs)]));
            reply(inv, &i18n.get("cmd.party.info.members", &[("members", &ms)]));
        }
    }
    Ok(1)
}

/// Broadcasts a chat message to all members of `sender`'s party.
pub fn broadcast_party_chat(plugin: &RpgSkills, sender: Uuid, message: &str) {
    let Some(party) = plugin.engine.get_player_party(sender) else {
        return;
    };
    let sender_name = plugin
        .engine
        .get_profile(sender)
        .map_or_else(|| "Player".to_owned(), |p| p.username);
    let formatted = plugin.i18n.get(
        "cmd.party.chat.format",
        &[("party", &party.name), ("sender", &sender_name), ("message", message)],
    );
    for member_str in &party.members {
        if let Some(member_uuid) = crate::storage::parse_uuid(member_str) {
            let _ = Player::new(member_uuid).send(Text::legacy(&formatted));
        }
    }
}

fn party_err_msg(i18n: &I18n, err: PartyError) -> String {
    let key = match err {
        PartyError::Disabled => "party.err.disabled",
        PartyError::AlreadyInParty => "party.err.already_in_party",
        PartyError::NotInParty => "party.err.not_in_party",
        PartyError::NameTaken => "party.err.name_taken",
        PartyError::NotFound => "party.err.not_found",
        PartyError::NotLeader => "party.err.not_leader",
        PartyError::PartyFull => "party.err.party_full",
        PartyError::NotInvited => "party.err.not_invited",
        PartyError::InvalidName => "party.err.invalid_name",
    };
    i18n.raw(key)
}

fn send_skill_info(plugin: &RpgSkills, inv: &Invocation<'_>, uuid: Uuid, skill: SkillType) {
    let i18n = &plugin.i18n;
    let cfg = plugin.engine.config();
    let lvl = plugin.engine.get_skill_level(uuid, skill);
    let xp = plugin.engine.get_skill_xp(uuid, skill);
    let needed = cfg.xp_to_next_level(lvl);
    let rank = plugin.engine.player_rank(uuid, Some(skill)).unwrap_or(0);

    let (xs, ns, ls, rs) = (
        xp.to_string(),
        needed.to_string(),
        lvl.to_string(),
        rank.to_string(),
    );
    reply(inv, &i18n.get("cmd.skill.header", &[("skill", skill.display_name())]));
    reply(
        inv,
        &i18n.get("cmd.skill.xp", &[("xp", &xs), ("needed", &ns), ("level", &ls), ("rank", &rs)]),
    );
    if let Some(ability) = skill.ability_name() {
        let dur = cfg.ability_duration_secs(lvl).to_string();
        let cd = cfg.ability_cooldown_secs(skill).to_string();
        reply(
            inv,
            &i18n.get("cmd.skill.ability", &[("ability", ability), ("dur", &dur), ("cd", &cd)]),
        );
    }
    if skill.has_bonus_drops() {
        let chance = format!("{:.1}", cfg.bonus_drop_chance(skill, lvl, "stone"));
        reply(inv, &i18n.get("cmd.skill.double_drop", &[("chance", &chance)]));
    }
}

fn cmd_skill_info(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let Some(uuid) = sender_uuid(inv) else {
        reply(inv, &i18n.raw("errors.players_only"));
        return Ok(0);
    };
    let raw_cmd = inv.line().trim().trim_start_matches('/');
    let cmd_first = raw_cmd.split_whitespace().next().unwrap_or("mining");
    let cmd_name = cmd_first.rsplit(':').next().unwrap_or(cmd_first);
    let normalized = if cmd_name.eq_ignore_ascii_case("mcrepair") {
        "repair"
    } else {
        cmd_name
    };
    let Some(skill) = SkillType::parse(normalized) else {
        reply(inv, &i18n.get("errors.unknown_skill", &[("skill", cmd_name)]));
        return Ok(0);
    };
    send_skill_info(plugin, inv, uuid, skill);
    Ok(1)
}

fn cmd_partychat(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let Some(uuid) = sender_uuid(inv) else {
        reply(inv, &i18n.raw("errors.players_only"));
        return Ok(0);
    };
    if plugin.engine.get_party_name(uuid).is_none() {
        reply(inv, &i18n.raw("cmd.party.chat.not_in_party"));
        return Ok(0);
    }
    let args = args_vec(inv);
    if !args.is_empty() {
        let msg = args.join(" ");
        broadcast_party_chat(plugin, uuid, &msg);
    } else {
        let enabled = plugin.engine.toggle_party_chat(uuid);
        let state = i18n.raw(if enabled {
            "cmd.party.chat.on"
        } else {
            "cmd.party.chat.off"
        });
        reply(inv, &i18n.get("cmd.party.chat.toggle", &[("state", &state)]));
    }
    Ok(1)
}

fn cmd_mmopower(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let args = args_vec(inv);
    let target = if let Some(name) = args.first() {
        let Some(p) = plugin.engine.find_by_name(name) else {
            reply(inv, &i18n.get("errors.player_not_found", &[("player", name)]));
            return Ok(0);
        };
        p
    } else {
        let Some(uuid) = sender_uuid(inv) else {
            reply(inv, &i18n.raw("cmd.mcstats.usage"));
            return Ok(0);
        };
        let Some(p) = plugin.engine.get_profile(uuid) else {
            reply(inv, &i18n.raw("errors.no_profile"));
            return Ok(0);
        };
        p
    };
    let power = target.power_level();
    let rank = plugin.engine.player_rank(target.uuid, None).unwrap_or(0);
    reply(
        inv,
        &format!(
            "§6§lPower Level: §e{} §7| §f{} §7(Rank §e#{}§7)",
            power, target.username, rank
        ),
    );
    Ok(1)
}

fn cmd_skillreset(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    let args = args_vec(inv);
    if !has_admin(inv) {
        reply(inv, &i18n.raw("errors.no_perm"));
        return Ok(0);
    }
    if args.is_empty() {
        reply(inv, "§cUsage: /skillreset [player] <skill|all>");
        return Ok(0);
    }
    let (target_profile, skill_arg) = if args.len() >= 2 {
        let Some(p) = plugin.engine.find_by_name(&args[0]) else {
            reply(inv, &i18n.get("errors.player_not_found", &[("player", &args[0])]));
            return Ok(0);
        };
        (p, args[1].as_str())
    } else {
        let Some(uuid) = sender_uuid(inv) else {
            reply(inv, "§cUsage: /skillreset <player> <skill|all>");
            return Ok(0);
        };
        let Some(p) = plugin.engine.get_profile(uuid) else {
            reply(inv, &i18n.raw("errors.no_profile"));
            return Ok(0);
        };
        (p, args[0].as_str())
    };
    if skill_arg.eq_ignore_ascii_case("all") {
        for s in SkillType::ALL {
            plugin.engine.set_skill_level(target_profile.uuid, s, 0);
        }
        reply(inv, &format!("§aReset all skills for §e{}§a.", target_profile.username));
        return Ok(1);
    }
    let Some(skill) = SkillType::parse(skill_arg) else {
        reply(inv, &i18n.get("errors.unknown_skill", &[("skill", skill_arg)]));
        return Ok(0);
    };
    plugin.engine.set_skill_level(target_profile.uuid, skill, 0);
    reply(
        inv,
        &format!(
            "§aReset §b{} §afor §e{}§a.",
            skill.display_name(),
            target_profile.username
        ),
    );
    Ok(1)
}

fn cmd_mcrefresh(plugin: &RpgSkills, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let i18n = &plugin.i18n;
    if !has_admin(inv) {
        reply(inv, &i18n.raw("errors.no_perm"));
        return Ok(0);
    }
    let args = args_vec(inv);
    let (target_uuid, target_name) = if let Some(name) = args.first() {
        let Some(p) = plugin.engine.find_by_name(name) else {
            reply(inv, &i18n.get("errors.player_not_found", &[("player", name)]));
            return Ok(0);
        };
        (p.uuid, p.username)
    } else {
        let Some(uuid) = sender_uuid(inv) else {
            reply(inv, "§cUsage: /mcrefresh <player>");
            return Ok(0);
        };
        let name = plugin
            .engine
            .get_profile(uuid)
            .map_or_else(|| "Player".to_owned(), |p| p.username);
        (uuid, name)
    };
    plugin.engine.refresh_cooldowns(target_uuid);
    reply(inv, &format!("§aRefreshed all RPG ability cooldowns for §e{target_name}§a."));
    Ok(1)
}
