//! Permission nodes, wildcard hierarchy evaluation, and Soulshale registration
//! (1:1 compatible with `MyWorldsStandalone` permission scheme).

use soulshale_plugin::{Concurrent, Load, PermissionDefault, Player, Result, Sender, Uuid};

use crate::WorldMgr;

/// Administrative wildcard node granting all `worldmgr` privileges.
pub const PERM_ADMIN: &str = "myworlds.admin";
/// Top-level wildcard node.
pub const PERM_ALL: &str = "myworlds.*";
/// Wildcard for all command nodes.
pub const PERM_COMMAND_ALL: &str = "myworlds.command.*";
/// Wildcard for all world access nodes.
pub const PERM_WORLD_ALL: &str = "myworlds.world.*";
/// Wildcard for all portal nodes.
pub const PERM_PORTAL_ALL: &str = "myworlds.portal.*";

/// Individual command permission nodes.
pub const PERM_CMD_LIST: &str = "myworlds.command.list";
pub const PERM_CMD_INFO: &str = "myworlds.command.info";
pub const PERM_CMD_TP: &str = "myworlds.command.tp";
pub const PERM_CMD_TP_OTHERS: &str = "myworlds.command.tp.others";
pub const PERM_CMD_SPAWN: &str = "myworlds.command.spawn";
pub const PERM_CMD_SETSPAWN: &str = "myworlds.command.setspawn";
pub const PERM_CMD_CREATE: &str = "myworlds.command.create";
pub const PERM_CMD_LOAD: &str = "myworlds.command.load";
pub const PERM_CMD_UNLOAD: &str = "myworlds.command.unload";
pub const PERM_CMD_DELETE: &str = "myworlds.command.delete";
pub const PERM_CMD_SAVE: &str = "myworlds.command.save";
pub const PERM_CMD_GAMEMODE: &str = "myworlds.command.gamemode";
pub const PERM_CMD_DIFFICULTY: &str = "myworlds.command.difficulty";
pub const PERM_CMD_PVP: &str = "myworlds.command.pvp";
pub const PERM_CMD_WEATHER: &str = "myworlds.command.weather";
pub const PERM_CMD_TIME: &str = "myworlds.command.time";
pub const PERM_CMD_PORTAL: &str = "myworlds.command.portal";
pub const PERM_CMD_GUI: &str = "myworlds.command.gui";
pub const PERM_CMD_RELOAD: &str = "myworlds.command.reload";
pub const PERM_CMD_HUNGER: &str = "myworlds.command.hunger";
pub const PERM_CMD_BEDRESPAWN: &str = "myworlds.command.bedrespawn";
pub const PERM_CMD_REMEMBERLASTPOS: &str = "myworlds.command.rememberlastpos";
pub const PERM_CMD_ALLOWSPAWN: &str = "myworlds.command.allowspawn";
pub const PERM_CMD_DENYSPAWN: &str = "myworlds.command.denyspawn";
pub const PERM_CMD_SPAWNLOADED: &str = "myworlds.command.spawnloaded";
pub const PERM_CMD_EVACUATE: &str = "myworlds.command.evacuate";
pub const PERM_CMD_REJOIN: &str = "myworlds.command.rejoin";
pub const PERM_CMD_ADVANCEMENTS: &str = "myworlds.command.advancements";
pub const PERM_CMD_SETAUTOLOAD: &str = "myworlds.command.setautoload";
pub const PERM_CMD_LISTGENERATORS: &str = "myworlds.command.listgenerators";

/// Portal interaction/sign nodes.
pub const PERM_PORTAL_CREATE: &str = "myworlds.portal.create";
pub const PERM_PORTAL_SIGN: &str = "myworlds.portal.sign";

/// Player feature nodes.
pub const PERM_KEEP_LAST_POS: &str = "myworlds.keeplastpos";
pub const PERM_KEEP_INVENTORY: &str = "myworlds.keepinventory";

/// Registers all static `myworlds.*` permission nodes with the Soulshale host.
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

/// Builds a per-world permission node such as `myworlds.world.enter.<world>`.
#[must_use]
pub fn world_perm(action: &str, world: &str) -> String {
    format!("myworlds.world.{action}.{}", world.to_ascii_lowercase())
}

/// Builds a per-portal use permission node `myworlds.portal.use.<portal>`.
#[must_use]
pub fn portal_use_perm(portal: &str) -> String {
    format!("myworlds.portal.use.{}", portal.to_ascii_lowercase())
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

/// Pure permission evaluator checking `node` plus hierarchical wildcards (`myworlds.command.*`,
/// `myworlds.world.*`, `myworlds.portal.*`, `myworlds.admin`, `myworlds.*`).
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
        let granted: HashSet<&str> = ["myworlds.command.*"].into_iter().collect();
        assert!(evaluate_permission(PERM_CMD_TP, |n| granted.contains(n)));
        assert!(evaluate_permission(PERM_CMD_TP_OTHERS, |n| granted.contains(n)));
        assert!(!evaluate_permission("myworlds.world.enter.nether", |n| {
            granted.contains(n)
        }));

        let world_wild: HashSet<&str> = ["myworlds.world.*"].into_iter().collect();
        assert!(evaluate_permission(&world_perm("enter", "world_nether"), |n| {
            world_wild.contains(n)
        }));
        assert!(evaluate_permission(&world_perm("build", "world"), |n| {
            world_wild.contains(n)
        }));
        assert!(!evaluate_permission(PERM_CMD_RELOAD, |n| {
            world_wild.contains(n)
        }));

        let portal_wild: HashSet<&str> = ["myworlds.portal.*"].into_iter().collect();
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
