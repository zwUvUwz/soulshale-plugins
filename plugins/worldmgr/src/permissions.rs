//! Permission nodes, wildcard hierarchy evaluation, and Soulshale registration
//! (compatible with `MyWorldsStandalone` permission scheme).

use soulshale_plugin::{Concurrent, Load, PermissionDefault, Player, Result, Sender, Uuid};

use crate::WorldMgr;

/// Administrative wildcard node granting all `worldmgr` privileges.
pub const PERM_ADMIN: &str = "worldmgr.admin";
/// Top-level wildcard node.
pub const PERM_ALL: &str = "worldmgr.*";
/// Wildcard for all command nodes.
pub const PERM_COMMAND_ALL: &str = "worldmgr.command.*";
/// Wildcard for all world access nodes.
pub const PERM_WORLD_ALL: &str = "worldmgr.world.*";
/// Wildcard for all portal nodes.
pub const PERM_PORTAL_ALL: &str = "worldmgr.portal.*";

/// Individual command permission nodes.
pub const PERM_CMD_LIST: &str = "worldmgr.command.list";
pub const PERM_CMD_INFO: &str = "worldmgr.command.info";
pub const PERM_CMD_TP: &str = "worldmgr.command.tp";
pub const PERM_CMD_TP_OTHERS: &str = "worldmgr.command.tp.others";
pub const PERM_CMD_SPAWN: &str = "worldmgr.command.spawn";
pub const PERM_CMD_SETSPAWN: &str = "worldmgr.command.setspawn";
pub const PERM_CMD_CREATE: &str = "worldmgr.command.create";
pub const PERM_CMD_LOAD: &str = "worldmgr.command.load";
pub const PERM_CMD_UNLOAD: &str = "worldmgr.command.unload";
pub const PERM_CMD_DELETE: &str = "worldmgr.command.delete";
pub const PERM_CMD_SAVE: &str = "worldmgr.command.save";
pub const PERM_CMD_GAMEMODE: &str = "worldmgr.command.gamemode";
pub const PERM_CMD_DIFFICULTY: &str = "worldmgr.command.difficulty";
pub const PERM_CMD_PVP: &str = "worldmgr.command.pvp";
pub const PERM_CMD_WEATHER: &str = "worldmgr.command.weather";
pub const PERM_CMD_TIME: &str = "worldmgr.command.time";
pub const PERM_CMD_PORTAL: &str = "worldmgr.command.portal";
pub const PERM_CMD_GUI: &str = "worldmgr.command.gui";
pub const PERM_CMD_RELOAD: &str = "worldmgr.command.reload";
pub const PERM_CMD_HUNGER: &str = "worldmgr.command.hunger";
pub const PERM_CMD_BEDRESPAWN: &str = "worldmgr.command.bedrespawn";
pub const PERM_CMD_REMEMBERLASTPOS: &str = "worldmgr.command.rememberlastpos";
pub const PERM_CMD_ALLOWSPAWN: &str = "worldmgr.command.allowspawn";
pub const PERM_CMD_DENYSPAWN: &str = "worldmgr.command.denyspawn";
pub const PERM_CMD_SPAWNLOADED: &str = "worldmgr.command.spawnloaded";
pub const PERM_CMD_EVACUATE: &str = "worldmgr.command.evacuate";
pub const PERM_CMD_REJOIN: &str = "worldmgr.command.rejoin";
pub const PERM_CMD_ADVANCEMENTS: &str = "worldmgr.command.advancements";
pub const PERM_CMD_SETAUTOLOAD: &str = "worldmgr.command.setautoload";
pub const PERM_CMD_LISTGENERATORS: &str = "worldmgr.command.listgenerators";

/// Portal interaction/sign nodes.
pub const PERM_PORTAL_CREATE: &str = "worldmgr.portal.create";
pub const PERM_PORTAL_SIGN: &str = "worldmgr.portal.sign";

/// Player feature nodes.
pub const PERM_KEEP_LAST_POS: &str = "worldmgr.keeplastpos";
pub const PERM_KEEP_INVENTORY: &str = "worldmgr.keepinventory";

/// Registers all static `worldmgr.*` permission nodes with the Soulshale host.
pub fn register_permissions(load: &mut Load<WorldMgr, Concurrent>) -> Result<()> {
    let op_nodes = [
        PERM_ALL,
        PERM_ADMIN,
        PERM_COMMAND_ALL,
        PERM_WORLD_ALL,
        PERM_PORTAL_ALL,
        PERM_CMD_LIST,
        PERM_CMD_INFO,
        PERM_CMD_TP,
        PERM_CMD_TP_OTHERS,
        PERM_CMD_SPAWN,
        PERM_CMD_SETSPAWN,
        PERM_CMD_CREATE,
        PERM_CMD_LOAD,
        PERM_CMD_UNLOAD,
        PERM_CMD_DELETE,
        PERM_CMD_SAVE,
        PERM_CMD_GAMEMODE,
        PERM_CMD_DIFFICULTY,
        PERM_CMD_PVP,
        PERM_CMD_WEATHER,
        PERM_CMD_TIME,
        PERM_CMD_PORTAL,
        PERM_CMD_GUI,
        PERM_CMD_RELOAD,
        PERM_CMD_HUNGER,
        PERM_CMD_BEDRESPAWN,
        PERM_CMD_REMEMBERLASTPOS,
        PERM_CMD_ALLOWSPAWN,
        PERM_CMD_DENYSPAWN,
        PERM_CMD_SPAWNLOADED,
        PERM_CMD_EVACUATE,
        PERM_CMD_REJOIN,
        PERM_CMD_ADVANCEMENTS,
        PERM_CMD_SETAUTOLOAD,
        PERM_CMD_LISTGENERATORS,
        PERM_PORTAL_CREATE,
        PERM_PORTAL_SIGN,
        PERM_KEEP_LAST_POS,
        PERM_KEEP_INVENTORY,
    ];
    for node in op_nodes {
        load.permission(node, PermissionDefault::Op)?;
    }
    Ok(())
}

/// Builds a per-world permission node such as `worldmgr.world.enter.<world>`.
#[must_use]
pub fn world_perm(action: &str, world: &str) -> String {
    format!("worldmgr.world.{action}.{}", world.to_ascii_lowercase())
}

/// Builds a per-portal use permission node `worldmgr.portal.use.<portal>`.
#[must_use]
pub fn portal_use_perm(portal: &str) -> String {
    format!("worldmgr.portal.use.{}", portal.to_ascii_lowercase())
}

/// Returns candidate permission nodes from most specific to broadest wildcard.
#[must_use]
pub fn permission_candidates(node: &str) -> Vec<String> {
    let mut out = vec![node.to_owned()];
    let parts: Vec<&str> = node.split('.').collect();
    for len in (1..parts.len()).rev() {
        let wildcard = format!("{}.*", parts[..len].join("."));
        if !out.contains(&wildcard) {
            out.push(wildcard);
        }
    }
    if node != PERM_ADMIN && !out.iter().any(|s| s == PERM_ADMIN) {
        out.push(PERM_ADMIN.to_owned());
    }
    out
}

/// Pure permission evaluator checking `node` plus hierarchical wildcards (`worldmgr.command.*`,
/// `worldmgr.world.*`, `worldmgr.portal.*`, `worldmgr.admin`, `worldmgr.*`).
pub fn evaluate_permission(node: &str, mut has_node: impl FnMut(&str) -> bool) -> bool {
    for candidate in permission_candidates(node) {
        if has_node(&candidate) {
            return true;
        }
    }
    false
}

/// Checks whether a live online player has `node` (considering wildcards and OP level >= 2).
#[must_use]
pub fn player_has_permission(player: Uuid, node: &str) -> bool {
    let p = Player::new(player);
    if evaluate_permission(node, |cand| p.has_permission(cand).unwrap_or(false)) {
        return true;
    }
    p.info().is_ok_and(|info| info.op_level >= 2)
}

/// Checks whether a command sender has `node`. Console and command blocks always pass.
#[must_use]
pub fn sender_has_permission(sender: Sender, node: &str) -> bool {
    match sender {
        Sender::Player(uuid) => player_has_permission(uuid, node),
        Sender::Console => true,
        // Default-deny command blocks, non-player entities, and any unknown sender variants.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn wildcard_hierarchy_grants_expected_permissions() {
        let granted: HashSet<&str> = ["worldmgr.command.*"].into_iter().collect();
        assert!(evaluate_permission(PERM_CMD_TP, |n| granted.contains(n)));
        assert!(evaluate_permission(PERM_CMD_TP_OTHERS, |n| granted.contains(n)));
        assert!(!evaluate_permission("worldmgr.world.enter.nether", |n| {
            granted.contains(n)
        }));

        let world_wild: HashSet<&str> = ["worldmgr.world.*"].into_iter().collect();
        assert!(evaluate_permission(&world_perm("enter", "world_nether"), |n| {
            world_wild.contains(n)
        }));
        assert!(evaluate_permission(&world_perm("build", "world"), |n| {
            world_wild.contains(n)
        }));
        assert!(!evaluate_permission(PERM_CMD_RELOAD, |n| {
            world_wild.contains(n)
        }));

        let portal_wild: HashSet<&str> = ["worldmgr.portal.*"].into_iter().collect();
        assert!(evaluate_permission(&portal_use_perm("HubGate"), |n| {
            portal_wild.contains(n)
        }));
        assert!(evaluate_permission(PERM_PORTAL_SIGN, |n| {
            portal_wild.contains(n)
        }));

        let admin: HashSet<&str> = [PERM_ADMIN].into_iter().collect();
        assert!(evaluate_permission(PERM_CMD_DELETE, |n| admin.contains(n)));
        assert!(evaluate_permission(&world_perm("chat", "world"), |n| {
            admin.contains(n)
        }));
    }
}
