//! Full `/lp` command tree (and aliases: `luckperms`, `perm`, `perms`, `permission`,
//! `permissions`) matching LuckPerms syntax 1:1.

use std::sync::Arc;

use abi_support::i18n::I18n;
use soulshale_plugin::{
    ArgType, Command, Concurrent, Invocation, Owner, Player, Result, Sender, Text, scheduler,
};

use crate::PermCore;
use crate::engine::{Actor, HolderKind, PermEngine, format_abi_uuid};
use crate::model::{
    ContextSet, Node, format_duration_secs, now_epoch_secs, parse_duration_secs,
};

/// Command aliases for PermCore.
pub const COMMAND_ALIASES: &[&str] = &[
    "pc",
    "permcore",
    "perm",
    "perms",
    "permission",
    "permissions",
];

/// Builds a Brigadier command tree for `alias`.
pub fn build_command(alias: &str) -> Command<PermCore, Concurrent> {
    Command::<PermCore, Concurrent>::literal(alias)
        .requires("luckperms.admin")
        .executes(|plugin, _ctx, inv| {
            let reply = format_info(&plugin.engine, &plugin.i18n);
            send_multiline(inv, &reply)?;
            Ok(1)
        })
        .then(
            Command::<PermCore, Concurrent>::argument("args", ArgType::GreedyString)
                .suggests(|plugin, _ctx, req| Ok(suggest_lp(&plugin.engine, req.remaining())))
                .executes(|plugin, _ctx, inv| {
                    let raw = inv.string("args").unwrap_or("");
                    let actor = actor_from_invocation(inv);
                    let tokens = tokenize(raw);
                    if tokens.first().is_some_and(|t| t.eq_ignore_ascii_case("gui")) {
                        match inv.sender() {
                            Sender::Player(p) => {
                                let gui = Arc::clone(&plugin.gui);
                                let engine = Arc::clone(&plugin.engine);
                                let _ = scheduler::run_on(Owner::of_entity(p), 0, move |pctx| {
                                    let _ = gui.open_main(pctx, &engine, p);
                                    Ok(())
                                });
                                return Ok(1);
                            }
                            _ => {
                                inv.reply(&Text::mini(&plugin.i18n.raw("errors.gui_players_only")))?;
                                return Ok(0);
                            }
                        }
                    }
                    let lines = execute_lp_i18n(&plugin.engine, &plugin.i18n, &actor, &tokens);
                    send_multiline(inv, &lines)?;
                    Ok(1)
                }),
        )
}

fn actor_from_invocation(inv: &Invocation<'_>) -> Actor {
    match inv.sender() {
        Sender::Player(uuid) => {
            let name = Player::new(uuid)
                .name()
                .unwrap_or_else(|_| format_abi_uuid(uuid));
            Actor::player(uuid, name)
        }
        _ => Actor::console(),
    }
}

fn send_multiline(inv: &Invocation<'_>, text: &str) -> Result<()> {
    for line in text.lines() {
        inv.reply(&Text::mini(line))?;
    }
    Ok(())
}

/// Splits a command string honoring double/single quotes.
pub fn tokenize(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == '\\'
                && let Some(next) = chars.next()
            {
                cur.push(next);
            } else if c == q {
                quote = None;
            } else {
                cur.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Parses trailing `key=value` context arguments into a [`ContextSet`].
fn parse_contexts_from_args(args: &[String]) -> ContextSet {
    let mut ctx = ContextSet::global();
    for a in args {
        if let Some((k, v)) = ContextSet::parse_kv(a) {
            ctx.insert(&k, &v);
        }
    }
    ctx
}

/// Parses basic tab-completion suggestions for `/lp ...`.
fn suggest_lp(engine: &PermEngine, remaining: &str) -> Vec<String> {
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        let top = [
            "user",
            "group",
            "track",
            "creategroup",
            "deletegroup",
            "listgroups",
            "createtrack",
            "deletetrack",
            "listtracks",
            "check",
            "search",
            "log",
            "verbose",
            "tree",
            "bulkupdate",
            "export",
            "import",
            "sync",
            "reloadconfig",
            "editor",
            "applyedits",
            "trusteditor",
            "gui",
            "info",
            "help",
        ];
        return top
            .into_iter()
            .filter(|s| s.starts_with(&prefix))
            .map(str::to_owned)
            .collect();
    }
    if parts[0].eq_ignore_ascii_case("group") && parts.len() <= 2 {
        let snap = engine.snapshot();
        return snap
            .groups_sorted_by_weight()
            .into_iter()
            .map(|g| g.name.clone())
            .collect();
    }
    if parts[0].eq_ignore_ascii_case("track") && parts.len() <= 2 {
        let snap = engine.snapshot();
        return snap.tracks.keys().cloned().collect();
    }
    if parts[0].eq_ignore_ascii_case("user") && parts.len() <= 2 {
        return engine
            .online_players()
            .into_iter()
            .map(|(_, name)| name)
            .collect();
    }
    Vec::new()
}

/// Dispatches any `/lp` subcommand using the default embedded English catalog (for unit tests).
pub fn execute_lp(engine: &Arc<PermEngine>, actor: &Actor, args: &[String]) -> String {
    let i18n = I18n::load(
        std::env::temp_dir().join("permcore_default_i18n"),
        "en",
        &[("en", crate::EN_YML), ("vi", crate::VI_YML)],
    );
    execute_lp_i18n(engine, &i18n, actor, args)
}

/// Dispatches any `/lp` subcommand and returns localized MiniMessage text.
pub fn execute_lp_i18n(
    engine: &Arc<PermEngine>,
    i18n: &I18n,
    actor: &Actor,
    args: &[String],
) -> String {
    if args.is_empty() {
        return format_info(engine, i18n);
    }
    let sub = args[0].to_ascii_lowercase();
    let rest = &args[1..];

    match sub.as_str() {
        "info" => format_info(engine, i18n),
        "help" => i18n.raw("help.body"),
        "sync" => match engine.sync_from_db() {
            Ok(rev) => {
                let rev_s = rev.to_string();
                i18n.get("cmd.sync.ok", &[("rev", &rev_s)])
            }
            Err(e) => {
                let err_s = e.to_string();
                i18n.get("cmd.sync.err", &[("err", &err_s)])
            }
        },
        "reloadconfig" => {
            i18n.reload();
            match engine.reload_config() {
                Ok(()) => i18n.raw("cmd.reload.ok"),
                Err(e) => {
                    let err_s = e.to_string();
                    i18n.get("cmd.reload.err", &[("err", &err_s)])
                }
            }
        }
        "listgroups" => {
            let snap = engine.snapshot();
            let list: Vec<String> = snap
                .groups_sorted_by_weight()
                .into_iter()
                .map(|g| format!("<aqua>{}</aqua><dark_gray>(w:{}, n:{})</dark_gray>", g.name, g.base_weight, g.holder.node_count))
                .collect();
            let count = list.len().to_string();
            let joined = list.join(", ");
            i18n.get("cmd.listgroups.header", &[("count", &count), ("list", &joined)])
        }
        "creategroup" => {
            let Some(name) = rest.first() else {
                return i18n.raw("cmd.creategroup.usage");
            };
            match engine.create_group(name, actor) {
                Ok(()) => i18n.get("cmd.creategroup.ok", &[("name", name)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "deletegroup" => {
            let Some(name) = rest.first() else {
                return i18n.raw("cmd.deletegroup.usage");
            };
            match engine.delete_group(name, actor) {
                Ok(()) => i18n.get("cmd.deletegroup.ok", &[("name", name)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "listtracks" => {
            let snap = engine.snapshot();
            if snap.tracks.is_empty() {
                return i18n.raw("cmd.listtracks.empty");
            }
            let lines: Vec<String> = snap
                .tracks
                .values()
                .map(|t| format!("<aqua>{}</aqua>: <gray>{}", t.name, t.groups.join(" -> ")))
                .collect();
            let count = lines.len().to_string();
            let joined = lines.join("\n");
            i18n.get("cmd.listtracks.header", &[("count", &count), ("list", &joined)])
        }
        "createtrack" => {
            let Some(name) = rest.first() else {
                return i18n.raw("cmd.createtrack.usage");
            };
            match engine.create_track(name, actor) {
                Ok(()) => i18n.get("cmd.createtrack.ok", &[("name", name)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "deletetrack" => {
            let Some(name) = rest.first() else {
                return i18n.raw("cmd.deletetrack.usage");
            };
            match engine.delete_track(name, actor) {
                Ok(()) => i18n.get("cmd.deletetrack.ok", &[("name", name)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "user" => cmd_user(engine, i18n, actor, rest),
        "group" => cmd_group(engine, i18n, actor, rest),
        "track" => cmd_track(engine, i18n, actor, rest),
        "check" => {
            if rest.len() < 2 {
                return i18n.raw("cmd.check.usage");
            }
            let Some((uuid, name)) = engine.resolve_user(&rest[0]) else {
                return i18n.get("errors.unknown_user", &[("user", &rest[0])]);
            };
            let node = &rest[1];
            let ctx = parse_contexts_from_args(&rest[2..]);
            let trace = engine.check_permission_verbose(&uuid, node, &ctx);
            let via = trace.matched_node.as_deref().unwrap_or("none");
            let res_s = format!("{:?}", trace.result);
            let ctx_s = trace.contexts.display();
            let us_s = trace.duration_us.to_string();
            i18n.get(
                "cmd.check.result",
                &[
                    ("name", &name),
                    ("node", &trace.queried_node),
                    ("result", &res_s),
                    ("via", via),
                    ("source", &trace.source),
                    ("ctx", &ctx_s),
                    ("us", &us_s),
                ],
            )
        }
        "search" => {
            let Some(pattern) = rest.first() else {
                return i18n.raw("cmd.search.usage");
            };
            let hits = engine.snapshot().search_node(pattern);
            if hits.is_empty() {
                return i18n.get("cmd.search.empty", &[("pattern", pattern)]);
            }
            let count = hits.len().to_string();
            let mut lines = vec![i18n.get(
                "cmd.search.header",
                &[("pattern", pattern), ("count", &count)],
            )];
            for (kind, label, node) in hits.into_iter().take(25) {
                lines.push(format!(
                    "<gray>- [{kind}] <aqua>{label}</aqua>: <white>{}</white> = {} <dark_gray>({})</dark_gray>",
                    node.key,
                    node.value,
                    node.contexts.display()
                ));
            }
            lines.join("\n")
        }
        "log" => cmd_log(engine, i18n, actor, rest),
        "verbose" => cmd_verbose(engine, i18n, actor, rest),
        "tree" => cmd_tree(engine, i18n, rest),
        "bulkupdate" => {
            if rest.len() < 3 {
                return i18n.raw("cmd.bulkupdate.usage");
            }
            match engine.bulk_update(&rest[0], &rest[1], &rest[2], rest.get(3).map(String::as_str), actor) {
                Ok(rep) => {
                    let holders = rep.holders_modified.to_string();
                    let nodes = rep.nodes_affected.to_string();
                    i18n.get("cmd.bulkupdate.ok", &[("holders", &holders), ("nodes", &nodes)])
                }
                Err(e) => i18n.get("cmd.bulkupdate.err", &[("err", &e)]),
            }
        }
        "export" => {
            let Some(target) = rest.first() else {
                return i18n.raw("cmd.export.usage");
            };
            match engine.export_to(target, &actor.name) {
                Ok(r) => {
                    let (u, g, t, n) = (r.users.to_string(), r.groups.to_string(), r.tracks.to_string(), r.nodes.to_string());
                    i18n.get(
                        "cmd.export.ok",
                        &[
                            ("format", &r.format),
                            ("target", target),
                            ("u", &u),
                            ("g", &g),
                            ("t", &t),
                            ("n", &n),
                            ("sha", &r.sha256[..16]),
                        ],
                    )
                }
                Err(e) => i18n.get("cmd.export.err", &[("err", &e)]),
            }
        }
        "import" => {
            let Some(source) = rest.iter().find(|s| !s.starts_with("--")) else {
                return i18n.raw("cmd.import.usage");
            };
            let dry_run = rest.iter().any(|s| s.eq_ignore_ascii_case("--dry-run"));
            match engine.import_from(source, dry_run, actor) {
                Ok(r) => {
                    let mode = if r.dry_run { "DRY-RUN" } else { "COMMITTED" };
                    let (u, g, t, n) = (r.users.to_string(), r.groups.to_string(), r.tracks.to_string(), r.nodes.to_string());
                    i18n.get(
                        "cmd.import.ok",
                        &[
                            ("mode", mode),
                            ("format", &r.format),
                            ("u", &u),
                            ("g", &g),
                            ("t", &t),
                            ("n", &n),
                            ("sha", &r.sha256),
                        ],
                    )
                }
                Err(e) => i18n.get("cmd.import.err", &[("err", &e)]),
            }
        }
        "editor" => {
            let filter = rest.first().cloned();
            let sess = engine.create_editor_session(actor, filter);
            let cfg = engine.config();
            let base = engine.active_web_url();
            let base = base.trim_end_matches('/');
            let url = format!("{base}/?token={}", sess.token);
            let ttl = (cfg.web_editor.token_ttl_seconds / 60).to_string();
            let rev = sess.base_revision.to_string();
            i18n.get(
                "cmd.editor.created",
                &[("ttl", &ttl), ("rev", &rev), ("url", &url)],
            )
        }
        "applyedits" => {
            let Some(code) = rest.first() else {
                return i18n.raw("cmd.applyedits.usage");
            };
            match engine.apply_staged_edit(code, actor) {
                Ok(n) => {
                    let count = n.to_string();
                    let rev = engine.revision().to_string();
                    i18n.get("cmd.applyedits.ok", &[("count", &count), ("rev", &rev)])
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "trusteditor" => {
            let Some(key_id) = rest.first() else {
                let keys = engine.trusted_keys();
                if keys.is_empty() {
                    return i18n.raw("cmd.trusteditor.empty");
                }
                let lines: Vec<String> = keys
                    .iter()
                    .map(|k| format!("<gray>- <aqua>{}</aqua> ({})", k.key_id, k.label))
                    .collect();
                let joined = lines.join("\n");
                return i18n.get("cmd.trusteditor.header", &[("list", &joined)]);
            };
            let Some(pubkey_b64) = rest.get(1) else {
                return i18n.raw("cmd.trusteditor.usage");
            };
            let label = rest[2..].join(" ");
            match engine.trust_editor_key(key_id, pubkey_b64, &label) {
                Ok(entry) => i18n.get("cmd.trusteditor.ok", &[("key_id", &entry.key_id)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        _ => i18n.get("errors.unknown_subcommand", &[("sub", &sub)]),
    }
}

fn cmd_user(engine: &PermEngine, i18n: &I18n, actor: &Actor, args: &[String]) -> String {
    if args.len() < 2 {
        return i18n.raw("cmd.user.usage");
    }
    let Some((uuid, display)) = engine.resolve_user(&args[0]) else {
        return i18n.get("errors.unknown_user", &[("user", &args[0])]);
    };
    let sub = args[1].to_ascii_lowercase();
    let rest = &args[2..];

    match sub.as_str() {
        "info" => format_holder_info(engine, i18n, HolderKind::User, &uuid, &display),
        "permission" | "perm" => cmd_holder_perm(engine, i18n, actor, HolderKind::User, &uuid, &display, rest),
        "parent" => cmd_holder_parent(engine, i18n, actor, HolderKind::User, &uuid, &display, rest),
        "meta" => cmd_holder_meta(engine, i18n, actor, HolderKind::User, &uuid, &display, rest),
        "promote" => {
            let Some(track) = rest.first() else {
                return i18n.raw("cmd.user.promote.usage");
            };
            let ctx = parse_contexts_from_args(&rest[1..]);
            match engine.promote_user(&uuid, track, ctx, actor) {
                Ok((from, to)) => i18n.get(
                    "cmd.user.promote.ok",
                    &[
                        ("user", &display),
                        ("track", track),
                        ("from", from.as_deref().unwrap_or("none")),
                        ("to", &to),
                    ],
                ),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "demote" => {
            let Some(track) = rest.first() else {
                return i18n.raw("cmd.user.demote.usage");
            };
            let ctx = parse_contexts_from_args(&rest[1..]);
            match engine.demote_user(&uuid, track, ctx, actor) {
                Ok((from, to)) => i18n.get(
                    "cmd.user.demote.ok",
                    &[
                        ("user", &display),
                        ("track", track),
                        ("from", &from),
                        ("to", to.as_deref().unwrap_or("none")),
                    ],
                ),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "clone" => {
            let Some(target) = rest.first() else {
                return i18n.raw("cmd.user.clone.usage");
            };
            let Some((t_uuid, t_name)) = engine.resolve_user(target) else {
                return i18n.get("errors.unknown_target_user", &[("user", target)]);
            };
            match engine.clone_holder(HolderKind::User, &uuid, &t_uuid, actor) {
                Ok(n) => {
                    let count = n.to_string();
                    i18n.get(
                        "cmd.user.clone.ok",
                        &[("count", &count), ("from", &display), ("to", &t_name)],
                    )
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "clear" => {
            let ctx = (!rest.is_empty()).then(|| parse_contexts_from_args(rest));
            match engine.clear_holder(HolderKind::User, &uuid, ctx.as_ref(), actor) {
                Ok(n) => {
                    let count = n.to_string();
                    i18n.get("cmd.user.clear.ok", &[("count", &count), ("user", &display)])
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        _ => i18n.get("errors.unknown_user_action", &[("action", &sub)]),
    }
}

fn cmd_group(engine: &PermEngine, i18n: &I18n, actor: &Actor, args: &[String]) -> String {
    if args.len() < 2 {
        return i18n.raw("cmd.group.usage");
    }
    let group = args[0].to_ascii_lowercase();
    let sub = args[1].to_ascii_lowercase();
    let rest = &args[2..];

    match sub.as_str() {
        "info" => format_holder_info(engine, i18n, HolderKind::Group, &group, &group),
        "permission" | "perm" => cmd_holder_perm(engine, i18n, actor, HolderKind::Group, &group, &group, rest),
        "parent" => cmd_holder_parent(engine, i18n, actor, HolderKind::Group, &group, &group, rest),
        "meta" => cmd_holder_meta(engine, i18n, actor, HolderKind::Group, &group, &group, rest),
        "listmembers" => {
            let snap = engine.snapshot();
            let members = snap.group_members(&group);
            if members.is_empty() {
                return i18n.get("cmd.group.listmembers.empty", &[("group", &group)]);
            }
            let names: Vec<String> = members
                .into_iter()
                .take(40)
                .map(|u| {
                    if u.username.is_empty() {
                        u.uuid.clone()
                    } else {
                        u.username.clone()
                    }
                })
                .collect();
            let joined = names.join(", ");
            i18n.get("cmd.group.listmembers.header", &[("group", &group), ("names", &joined)])
        }
        "setweight" => {
            let Some(Ok(w)) = rest.first().map(|s| s.parse::<i32>()) else {
                return i18n.raw("cmd.group.setweight.usage");
            };
            let snap = engine.snapshot();
            if let Some(g) = snap.raw.groups.get(&group) {
                for n in &g.nodes {
                    if n.key.starts_with("weight.") && n.contexts.is_empty() {
                        let _ = engine.unset_node(HolderKind::Group, &group, &n.key, &ContextSet::global(), actor);
                    }
                }
            }
            match engine.set_node(HolderKind::Group, &group, Node::new(format!("weight.{w}"), true), actor) {
                Ok(()) => {
                    let ws = w.to_string();
                    i18n.get("cmd.group.setweight.ok", &[("group", &group), ("weight", &ws)])
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "setdisplayname" => {
            let Some(name) = rest.first() else {
                return i18n.raw("cmd.group.setdisplayname.usage");
            };
            match engine.set_node(
                HolderKind::Group,
                &group,
                Node::new(format!("displayname.{name}"), true),
                actor,
            ) {
                Ok(()) => i18n.get("cmd.group.setdisplayname.ok", &[("group", &group), ("name", name)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "clone" => {
            let Some(target) = rest.first() else {
                return i18n.raw("cmd.group.clone.usage");
            };
            match engine.clone_holder(HolderKind::Group, &group, target, actor) {
                Ok(n) => {
                    let count = n.to_string();
                    i18n.get("cmd.group.clone.ok", &[("count", &count), ("from", &group), ("to", target)])
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "rename" => {
            let Some(target) = rest.first() else {
                return i18n.raw("cmd.group.rename.usage");
            };
            match engine.rename_group(&group, target, actor) {
                Ok(()) => i18n.get("cmd.group.rename.ok", &[("from", &group), ("to", target)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "clear" => {
            let ctx = (!rest.is_empty()).then(|| parse_contexts_from_args(rest));
            match engine.clear_holder(HolderKind::Group, &group, ctx.as_ref(), actor) {
                Ok(n) => {
                    let count = n.to_string();
                    i18n.get("cmd.group.clear.ok", &[("count", &count), ("group", &group)])
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        _ => i18n.get("errors.unknown_group_action", &[("action", &sub)]),
    }
}

fn cmd_holder_perm(
    engine: &PermEngine,
    i18n: &I18n,
    actor: &Actor,
    kind: HolderKind,
    id: &str,
    label: &str,
    args: &[String],
) -> String {
    let Some(op) = args.first().map(|s| s.to_ascii_lowercase()) else {
        return i18n.raw("cmd.perm.usage");
    };
    let rest = &args[1..];
    match op.as_str() {
        "info" => {
            let snap = engine.snapshot();
            let nodes = match kind {
                HolderKind::User => snap.raw.users.get(id).map(|u| u.nodes.as_slice()).unwrap_or(&[]),
                HolderKind::Group => snap.raw.groups.get(id).map(|g| g.nodes.as_slice()).unwrap_or(&[]),
            };
            if nodes.is_empty() {
                return i18n.get("cmd.perm.empty", &[("label", label)]);
            }
            let now = now_epoch_secs();
            let count = nodes.len().to_string();
            let mut lines = vec![i18n.get("cmd.perm.info_header", &[("label", label), ("count", &count)])];
            for n in nodes.iter().take(30) {
                let exp = n
                    .expiry
                    .map(|e| format!(" <yellow>({})</yellow>", format_duration_secs(e - now)))
                    .unwrap_or_default();
                let color = if n.value { "green" } else { "red" };
                lines.push(format!(
                    "<gray>- <{color}>{}</{color}> <dark_gray>[{}]</dark_gray>{exp}",
                    n.key,
                    n.contexts.display()
                ));
            }
            lines.join("\n")
        }
        "set" => {
            let Some(node_key) = rest.first() else {
                return i18n.raw("cmd.perm.set.usage");
            };
            let (value, ctx_start) = match rest.get(1).map(|s| s.to_ascii_lowercase()).as_deref() {
                Some("true") => (true, 2),
                Some("false") => (false, 2),
                _ => (true, 1),
            };
            let ctx = parse_contexts_from_args(&rest[ctx_start..]);
            let node = Node::with_meta(node_key, value, None, ctx.clone());
            match engine.set_node(kind, id, node, actor) {
                Ok(()) => {
                    let val_s = value.to_string();
                    let ctx_s = ctx.display();
                    i18n.get(
                        "cmd.perm.set.ok",
                        &[("node", node_key), ("value", &val_s), ("label", label), ("ctx", &ctx_s)],
                    )
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "settemp" => {
            if rest.len() < 2 {
                return i18n.raw("cmd.perm.settemp.usage");
            }
            let node_key = &rest[0];
            let (value, dur_idx) = match rest[1].to_ascii_lowercase().as_str() {
                "true" => (true, 2),
                "false" => (false, 2),
                _ => (true, 1),
            };
            let Some(dur_s) = rest.get(dur_idx) else {
                return i18n.raw("errors.missing_duration");
            };
            let Some(secs) = parse_duration_secs(dur_s) else {
                return i18n.get("errors.invalid_duration", &[("dur", dur_s)]);
            };
            let ctx = parse_contexts_from_args(&rest[dur_idx + 1..]);
            let expiry = now_epoch_secs() + secs;
            let node = Node::with_meta(node_key, value, Some(expiry), ctx.clone());
            match engine.set_node(kind, id, node, actor) {
                Ok(()) => {
                    let val_s = value.to_string();
                    let dur_fmt = format_duration_secs(secs);
                    i18n.get(
                        "cmd.perm.settemp.ok",
                        &[("node", node_key), ("value", &val_s), ("dur", &dur_fmt), ("label", label)],
                    )
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "unset" | "unsettemp" => {
            let Some(node_key) = rest.first() else {
                return i18n.raw("cmd.perm.unset.usage");
            };
            let ctx = parse_contexts_from_args(&rest[1..]);
            match engine.unset_node(kind, id, node_key, &ctx, actor) {
                Ok(true) => i18n.get("cmd.perm.unset.ok", &[("node", node_key), ("label", label)]),
                Ok(false) => i18n.get("cmd.perm.unset.not_found", &[("node", node_key), ("label", label)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "clear" => {
            let ctx = (!rest.is_empty()).then(|| parse_contexts_from_args(rest));
            match engine.clear_holder(kind, id, ctx.as_ref(), actor) {
                Ok(n) => {
                    let count = n.to_string();
                    i18n.get("cmd.perm.clear.ok", &[("count", &count), ("label", label)])
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "check" => {
            let Some(node_key) = rest.first() else {
                return i18n.raw("cmd.perm.check.usage");
            };
            let ctx = parse_contexts_from_args(&rest[1..]);
            let now = now_epoch_secs();
            let snap = engine.snapshot();
            let trace = match kind {
                HolderKind::User => snap.check_user_verbose(id, node_key, &ctx, now),
                HolderKind::Group => snap.check_group_verbose(id, node_key, &ctx, now),
            };
            let res_s = format!("{:?}", trace.result);
            i18n.get(
                "cmd.perm.check.ok",
                &[("label", label), ("node", &trace.queried_node), ("result", &res_s), ("source", &trace.source)],
            )
        }
        _ => i18n.get("errors.unknown_perm_action", &[("action", &op)]),
    }
}

fn cmd_holder_parent(
    engine: &PermEngine,
    i18n: &I18n,
    actor: &Actor,
    kind: HolderKind,
    id: &str,
    label: &str,
    args: &[String],
) -> String {
    let Some(op) = args.first().map(|s| s.to_ascii_lowercase()) else {
        return i18n.raw("cmd.parent.usage");
    };
    let rest = &args[1..];
    match op.as_str() {
        "info" => {
            let snap = engine.snapshot();
            let nodes = match kind {
                HolderKind::User => snap.raw.users.get(id).map(|u| u.nodes.as_slice()).unwrap_or(&[]),
                HolderKind::Group => snap.raw.groups.get(id).map(|g| g.nodes.as_slice()).unwrap_or(&[]),
            };
            let parents: Vec<String> = nodes
                .iter()
                .filter(|n| n.value)
                .filter_map(|n| {
                    n.as_inheritance_group()
                        .map(|g| format!("<aqua>{g}</aqua> ({})", n.contexts.display()))
                })
                .collect();
            let p_str = if parents.is_empty() {
                "none".to_owned()
            } else {
                parents.join(", ")
            };
            i18n.get("cmd.parent.info", &[("label", label), ("parents", &p_str)])
        }
        "add" => {
            let Some(group) = rest.first() else {
                return i18n.raw("cmd.parent.add.usage");
            };
            let ctx = parse_contexts_from_args(&rest[1..]);
            let node = Node::with_meta(format!("group.{}", group.to_ascii_lowercase()), true, None, ctx);
            match engine.set_node(kind, id, node, actor) {
                Ok(()) => i18n.get("cmd.parent.add.ok", &[("group", group), ("label", label)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "addtemp" => {
            if rest.len() < 2 {
                return i18n.raw("cmd.parent.addtemp.usage");
            }
            let group = &rest[0];
            let Some(secs) = parse_duration_secs(&rest[1]) else {
                return i18n.get("errors.invalid_duration", &[("dur", &rest[1])]);
            };
            let ctx = parse_contexts_from_args(&rest[2..]);
            let node = Node::with_meta(
                format!("group.{}", group.to_ascii_lowercase()),
                true,
                Some(now_epoch_secs() + secs),
                ctx,
            );
            match engine.set_node(kind, id, node, actor) {
                Ok(()) => {
                    let dur_fmt = format_duration_secs(secs);
                    i18n.get(
                        "cmd.parent.addtemp.ok",
                        &[("group", group), ("dur", &dur_fmt), ("label", label)],
                    )
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "remove" | "removetemp" => {
            let Some(group) = rest.first() else {
                return i18n.raw("cmd.parent.remove.usage");
            };
            let ctx = parse_contexts_from_args(&rest[1..]);
            match engine.unset_node(kind, id, &format!("group.{}", group.to_ascii_lowercase()), &ctx, actor) {
                Ok(true) => i18n.get("cmd.parent.remove.ok", &[("group", group), ("label", label)]),
                Ok(false) => i18n.get("cmd.parent.remove.not_found", &[("label", label), ("group", group)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "set" => {
            let Some(group) = rest.first() else {
                return i18n.raw("cmd.parent.set.usage");
            };
            let ctx = parse_contexts_from_args(&rest[1..]);
            match engine.set_parent(kind, id, group, ctx, actor) {
                Ok(()) => i18n.get("cmd.parent.set.ok", &[("label", label), ("group", group)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "setprimarygroup" => {
            if kind != HolderKind::User {
                return i18n.raw("errors.primary_group_users_only");
            }
            let Some(group) = rest.first() else {
                return i18n.raw("cmd.parent.setprimarygroup.usage");
            };
            match engine.set_user_primary_group(id, group, actor) {
                Ok(()) => i18n.get("cmd.parent.setprimarygroup.ok", &[("label", label), ("group", group)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "clear" => {
            let ctx = parse_contexts_from_args(rest);
            let snap = engine.snapshot();
            let keys: Vec<String> = match kind {
                HolderKind::User => snap.raw.users.get(id).map(|u| u.nodes.iter().filter(|n| n.key.starts_with("group.")).map(|n| n.key.clone()).collect()).unwrap_or_default(),
                HolderKind::Group => snap.raw.groups.get(id).map(|g| g.nodes.iter().filter(|n| n.key.starts_with("group.")).map(|n| n.key.clone()).collect()).unwrap_or_default(),
            };
            let mut removed = 0;
            for k in keys {
                if engine.unset_node(kind, id, &k, &ctx, actor).unwrap_or(false) {
                    removed += 1;
                }
            }
            let count = removed.to_string();
            i18n.get("cmd.parent.clear.ok", &[("count", &count), ("label", label)])
        }
        _ => i18n.get("errors.unknown_parent_action", &[("action", &op)]),
    }
}

fn cmd_holder_meta(
    engine: &PermEngine,
    i18n: &I18n,
    actor: &Actor,
    kind: HolderKind,
    id: &str,
    label: &str,
    args: &[String],
) -> String {
    let Some(op) = args.first().map(|s| s.to_ascii_lowercase()) else {
        return i18n.raw("cmd.meta.usage");
    };
    let rest = &args[1..];
    match op.as_str() {
        "info" => {
            let snap = engine.snapshot();
            let ctx = ContextSet::global();
            let now = now_epoch_secs();
            let (p, s) = match kind {
                HolderKind::User => (snap.user_prefix(id, &ctx, now), snap.user_suffix(id, &ctx, now)),
                HolderKind::Group => (snap.group_prefix(id, &ctx, now), snap.group_suffix(id, &ctx, now)),
            };
            let none = i18n.raw("state.none");
            i18n.get(
                "cmd.meta.info",
                &[
                    ("label", label),
                    ("prefix", p.as_deref().unwrap_or(&none)),
                    ("suffix", s.as_deref().unwrap_or(&none)),
                ],
            )
        }
        "setprefix" | "addprefix" => {
            if rest.len() < 2 {
                return i18n.raw("cmd.meta.setprefix.usage");
            }
            let Ok(prio) = rest[0].parse::<i32>() else {
                return i18n.raw("errors.priority_int");
            };
            let text = &rest[1];
            let ctx = parse_contexts_from_args(&rest[2..]);
            let node = Node::with_meta(format!("prefix.{prio}.{text}"), true, None, ctx);
            match engine.set_node(kind, id, node, actor) {
                Ok(()) => {
                    let prio_s = prio.to_string();
                    i18n.get(
                        "cmd.meta.setprefix.ok",
                        &[("prio", &prio_s), ("label", label), ("text", text)],
                    )
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "setsuffix" | "addsuffix" => {
            if rest.len() < 2 {
                return i18n.raw("cmd.meta.setsuffix.usage");
            }
            let Ok(prio) = rest[0].parse::<i32>() else {
                return i18n.raw("errors.priority_int");
            };
            let text = &rest[1];
            let ctx = parse_contexts_from_args(&rest[2..]);
            let node = Node::with_meta(format!("suffix.{prio}.{text}"), true, None, ctx);
            match engine.set_node(kind, id, node, actor) {
                Ok(()) => {
                    let prio_s = prio.to_string();
                    i18n.get(
                        "cmd.meta.setsuffix.ok",
                        &[("prio", &prio_s), ("label", label), ("text", text)],
                    )
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "removeprefix" => {
            let Some(Ok(prio)) = rest.first().map(|s| s.parse::<i32>()) else {
                return i18n.raw("cmd.meta.removeprefix.usage");
            };
            remove_affix_by_priority(engine, i18n, actor, kind, id, "prefix.", prio)
        }
        "removesuffix" => {
            let Some(Ok(prio)) = rest.first().map(|s| s.parse::<i32>()) else {
                return i18n.raw("cmd.meta.removesuffix.usage");
            };
            remove_affix_by_priority(engine, i18n, actor, kind, id, "suffix.", prio)
        }
        "set" => {
            if rest.len() < 2 {
                return i18n.raw("cmd.meta.set.usage");
            }
            let ctx = parse_contexts_from_args(&rest[2..]);
            let node = Node::with_meta(
                format!("meta.{}.{}", rest[0].to_ascii_lowercase(), rest[1]),
                true,
                None,
                ctx,
            );
            match engine.set_node(kind, id, node, actor) {
                Ok(()) => i18n.get(
                    "cmd.meta.set.ok",
                    &[("key", &rest[0]), ("val", &rest[1]), ("label", label)],
                ),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "unset" => {
            let Some(key) = rest.first() else {
                return i18n.raw("cmd.meta.unset.usage");
            };
            let prefix = format!("meta.{}.", key.to_ascii_lowercase());
            let snap = engine.snapshot();
            let matching: Vec<(String, ContextSet)> = match kind {
                HolderKind::User => snap.raw.users.get(id).map(|u| u.nodes.iter().filter(|n| n.key.starts_with(&prefix)).map(|n| (n.key.clone(), n.contexts.clone())).collect()).unwrap_or_default(),
                HolderKind::Group => snap.raw.groups.get(id).map(|g| g.nodes.iter().filter(|n| n.key.starts_with(&prefix)).map(|n| (n.key.clone(), n.contexts.clone())).collect()).unwrap_or_default(),
            };
            let mut removed = 0;
            for (k, c) in matching {
                if engine.unset_node(kind, id, &k, &c, actor).unwrap_or(false) {
                    removed += 1;
                }
            }
            let count = removed.to_string();
            i18n.get("cmd.meta.unset.ok", &[("count", &count), ("key", key)])
        }
        _ => i18n.get("errors.unknown_meta_action", &[("action", &op)]),
    }
}

fn remove_affix_by_priority(
    engine: &PermEngine,
    i18n: &I18n,
    actor: &Actor,
    kind: HolderKind,
    id: &str,
    prefix: &str,
    prio: i32,
) -> String {
    let target = format!("{prefix}{prio}.");
    let snap = engine.snapshot();
    let matches: Vec<(String, ContextSet)> = match kind {
        HolderKind::User => snap.raw.users.get(id).map(|u| u.nodes.iter().filter(|n| n.key.starts_with(&target)).map(|n| (n.key.clone(), n.contexts.clone())).collect()).unwrap_or_default(),
        HolderKind::Group => snap.raw.groups.get(id).map(|g| g.nodes.iter().filter(|n| n.key.starts_with(&target)).map(|n| (n.key.clone(), n.contexts.clone())).collect()).unwrap_or_default(),
    };
    let mut removed = 0;
    for (k, c) in matches {
        if engine.unset_node(kind, id, &k, &c, actor).unwrap_or(false) {
            removed += 1;
        }
    }
    let count = removed.to_string();
    i18n.get("cmd.meta.remove.ok", &[("count", &count)])
}

fn cmd_track(engine: &PermEngine, i18n: &I18n, actor: &Actor, args: &[String]) -> String {
    if args.len() < 2 {
        return i18n.raw("cmd.track.usage");
    }
    let name = args[0].to_ascii_lowercase();
    let sub = args[1].to_ascii_lowercase();
    let rest = &args[2..];

    let snap = engine.snapshot();
    let Some(mut track) = snap.tracks.get(&name).cloned() else {
        return i18n.get("errors.track_not_found", &[("track", &name)]);
    };

    match sub.as_str() {
        "info" => {
            let count = track.groups.len().to_string();
            let groups = track.groups.join(" -> ");
            i18n.get(
                "cmd.track.info",
                &[("name", &track.name), ("count", &count), ("groups", &groups)],
            )
        }
        "append" => {
            let Some(g) = rest.first() else {
                return i18n.raw("cmd.track.append.usage");
            };
            let g_l = g.to_ascii_lowercase();
            if !track.groups.contains(&g_l) {
                track.groups.push(g_l.clone());
            }
            match engine.save_track(track, actor, &format!("append {g_l}")) {
                Ok(()) => i18n.get("cmd.track.append.ok", &[("group", &g_l), ("name", &name)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "insert" => {
            if rest.len() < 2 {
                return i18n.raw("cmd.track.insert.usage");
            }
            let g_l = rest[0].to_ascii_lowercase();
            let Ok(pos) = rest[1].parse::<usize>() else {
                return i18n.raw("errors.position_int");
            };
            track.groups.retain(|x| x != &g_l);
            let idx = pos.saturating_sub(1).min(track.groups.len());
            track.groups.insert(idx, g_l.clone());
            match engine.save_track(track, actor, &format!("insert {g_l} {pos}")) {
                Ok(()) => {
                    let pos_s = pos.to_string();
                    i18n.get(
                        "cmd.track.insert.ok",
                        &[("group", &g_l), ("pos", &pos_s), ("name", &name)],
                    )
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "remove" => {
            let Some(g) = rest.first() else {
                return i18n.raw("cmd.track.remove.usage");
            };
            let g_l = g.to_ascii_lowercase();
            track.groups.retain(|x| x != &g_l);
            match engine.save_track(track, actor, &format!("remove {g_l}")) {
                Ok(()) => i18n.get("cmd.track.remove.ok", &[("group", &g_l), ("name", &name)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "clear" => {
            track.groups.clear();
            match engine.save_track(track, actor, "clear") {
                Ok(()) => i18n.get("cmd.track.clear.ok", &[("name", &name)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "clone" => {
            let Some(new_name) = rest.first() else {
                return i18n.raw("cmd.track.clone.usage");
            };
            track.name = new_name.to_ascii_lowercase();
            match engine.save_track(track, actor, &format!("clone from {name}")) {
                Ok(()) => i18n.get("cmd.track.clone.ok", &[("from", &name), ("to", new_name)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "rename" => {
            let Some(new_name) = rest.first() else {
                return i18n.raw("cmd.track.rename.usage");
            };
            let new_l = new_name.to_ascii_lowercase();
            track.name = new_l.clone();
            let _ = engine.delete_track(&name, actor);
            match engine.save_track(track, actor, &format!("rename from {name}")) {
                Ok(()) => i18n.get("cmd.track.rename.ok", &[("from", &name), ("to", &new_l)]),
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        _ => i18n.get("errors.unknown_track_action", &[("action", &sub)]),
    }
}

fn cmd_log(engine: &PermEngine, i18n: &I18n, actor: &Actor, args: &[String]) -> String {
    let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "recent".to_owned());
    match sub.as_str() {
        "recent" => {
            let page = args.get(1).and_then(|s| s.parse::<usize>().ok()).unwrap_or(1).max(1);
            match engine.recent_actions(10, page) {
                Ok(entries) if entries.is_empty() => i18n.raw("cmd.log.empty"),
                Ok(entries) => {
                    let page_s = page.to_string();
                    let mut lines = vec![i18n.get("cmd.log.recent_header", &[("page", &page_s)])];
                    for e in entries {
                        lines.push(format!(
                            "<gray>#{} [{}] <white>{}</white> -> <aqua>{}</aqua>: {}",
                            e.id, e.action_type, e.actor_name, e.acted_name, e.action
                        ));
                    }
                    lines.join("\n")
                }
                Err(e) => i18n.get("errors.generic", &[("err", &e)]),
            }
        }
        "userhistory" => {
            let Some(target) = args.get(1) else {
                return i18n.raw("cmd.log.userhistory.usage");
            };
            format_action_history(engine, i18n, 'U', target)
        }
        "grouphistory" => {
            let Some(target) = args.get(1) else {
                return i18n.raw("cmd.log.grouphistory.usage");
            };
            format_action_history(engine, i18n, 'G', target)
        }
        "trackhistory" => {
            let Some(target) = args.get(1) else {
                return i18n.raw("cmd.log.trackhistory.usage");
            };
            format_action_history(engine, i18n, 'T', target)
        }
        "notify" => {
            let enabled = match args.get(1).map(|s| s.to_ascii_lowercase()).as_deref() {
                Some("on") => true,
                Some("off") => false,
                _ => !engine.log_notify_enabled(&actor.uuid),
            };
            engine.set_log_notify(&actor.uuid, enabled);
            let state = i18n.raw(if enabled { "state.enabled" } else { "state.disabled" });
            i18n.get("cmd.log.notify", &[("state", &state)])
        }
        _ => i18n.raw("cmd.log.usage"),
    }
}

fn format_action_history(engine: &PermEngine, i18n: &I18n, kind: char, target: &str) -> String {
    match engine.actions_for(kind, target, 15) {
        Ok(entries) if entries.is_empty() => {
            i18n.get("cmd.log.history_empty", &[("target", target)])
        }
        Ok(entries) => {
            let mut lines = vec![i18n.get("cmd.log.history_header", &[("target", target)])];
            for e in entries {
                lines.push(format!("<gray>#{} <white>{}</white>: {}", e.id, e.actor_name, e.action));
            }
            lines.join("\n")
        }
        Err(e) => i18n.get("errors.generic", &[("err", &e)]),
    }
}

fn cmd_verbose(engine: &PermEngine, i18n: &I18n, actor: &Actor, args: &[String]) -> String {
    let mode = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "on".to_owned());
    match mode.as_str() {
        "off" | "false" => {
            engine.set_verbose(&actor.uuid, false, None);
            i18n.raw("cmd.verbose.off")
        }
        "on" | "true" | "record" => {
            let filter = args.get(1).cloned();
            engine.set_verbose(&actor.uuid, true, filter.clone());
            let f_sfx = filter
                .map(|f| i18n.get("cmd.verbose.filter_suffix", &[("filter", &f)]))
                .unwrap_or_default();
            i18n.get("cmd.verbose.on", &[("filter", &f_sfx)])
        }
        other => {
            engine.set_verbose(&actor.uuid, true, Some(other.to_owned()));
            let f_sfx = i18n.get("cmd.verbose.filter_suffix", &[("filter", other)]);
            i18n.get("cmd.verbose.on", &[("filter", &f_sfx)])
        }
    }
}

fn cmd_tree(engine: &PermEngine, i18n: &I18n, args: &[String]) -> String {
    let scope = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    let snap = engine.snapshot();
    let keys: Vec<String> = snap
        .known_permission_keys()
        .into_iter()
        .filter(|k| scope.is_empty() || k.starts_with(&scope))
        .take(40)
        .collect();
    if keys.is_empty() {
        return i18n.raw("cmd.tree.empty");
    }
    let count = keys.len().to_string();
    let mut lines = vec![i18n.get("cmd.tree.header", &[("count", &count)])];
    for k in keys {
        lines.push(format!("<gray>- <aqua>{k}</aqua>"));
    }
    lines.join("\n")
}

fn format_holder_info(
    engine: &PermEngine,
    i18n: &I18n,
    kind: HolderKind,
    id: &str,
    label: &str,
) -> String {
    let snap = engine.snapshot();
    let ctx = ContextSet::global();
    let now = now_epoch_secs();
    let none = i18n.raw("state.none");
    match kind {
        HolderKind::User => {
            let pg = snap.user_primary_group(id, &ctx, now);
            let groups = snap.user_groups(id, &ctx, now).join(", ");
            let prefix = snap.user_prefix(id, &ctx, now).unwrap_or_else(|| none.clone());
            let suffix = snap.user_suffix(id, &ctx, now).unwrap_or_else(|| none.clone());
            let node_count = snap.raw.users.get(id).map_or(0, |u| u.nodes.len()).to_string();
            i18n.get(
                "cmd.info.user",
                &[
                    ("label", label),
                    ("id", id),
                    ("pg", &pg),
                    ("groups", &groups),
                    ("prefix", &prefix),
                    ("suffix", &suffix),
                    ("nodes", &node_count),
                ],
            )
        }
        HolderKind::Group => {
            let Some(g) = snap.groups.get(id) else {
                return i18n.get("errors.group_not_found", &[("group", label)]);
            };
            let prefix = snap.group_prefix(id, &ctx, now).unwrap_or_else(|| none.clone());
            let suffix = snap.group_suffix(id, &ctx, now).unwrap_or_else(|| none.clone());
            let dn = snap.group_display_name(id).unwrap_or_else(|| none.clone());
            let weight = g.base_weight.to_string();
            let nodes = g.holder.node_count.to_string();
            i18n.get(
                "cmd.info.group",
                &[
                    ("label", label),
                    ("weight", &weight),
                    ("dn", &dn),
                    ("prefix", &prefix),
                    ("suffix", &suffix),
                    ("nodes", &nodes),
                ],
            )
        }
    }
}

fn format_info(engine: &PermEngine, i18n: &I18n) -> String {
    let cfg = engine.config();
    let (players, u_perms, groups, g_perms, tracks, actions) =
        engine.table_counts().unwrap_or((0, 0, 0, 0, 0, 0));
    let rev = engine.revision().to_string();
    let web = if cfg.web_editor.enabled {
        engine.active_web_url()
    } else {
        i18n.raw("state.disabled")
    };
    let (ps, up, gs, gp, ts, ac) = (
        players.to_string(),
        u_perms.to_string(),
        groups.to_string(),
        g_perms.to_string(),
        tracks.to_string(),
        actions.to_string(),
    );
    i18n.get(
        "cmd.info.main",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("server", &cfg.server),
            ("rev", &rev),
            ("web", &web),
            ("players", &ps),
            ("u_perms", &up),
            ("groups", &gs),
            ("g_perms", &gp),
            ("tracks", &ts),
            ("actions", &ac),
        ],
    )
}
