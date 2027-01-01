//! Lock-free `AreaProtectionProvider` implementation and pure access evaluation helpers.

pub mod alerts;
pub mod combat_border;
pub mod listeners;

use std::sync::Arc;

use soulshale_plugin::abi::{BlockBox, BlockPos, Uuid};
use soulshale_plugin::services::{
    Action, AreaBlocks, AreaProtection, AreaProtectionProvider, Protection, Subject,
};
use soulshale_plugin::World;

use crate::compat::mythic_pets;
use crate::flags;
use crate::geometry::polygon::Rect2D;
use crate::model::index::ClaimWorldIndex;
use crate::model::{Claim, TrustLevel};
use crate::state::ClaimCoreState;

/// Pure protection decision engine reading only an immutable [`ClaimWorldIndex`] snapshot.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_access(
    index: &ClaimWorldIndex,
    claim: Option<&Claim>,
    world: &str,
    player_uuid: Option<&str>,
    ignoring: bool,
    action: Action,
    pet_owner_uuid: Option<&str>,
    block_hint: Option<&str>,
) -> Protection {
    if ignoring {
        return Protection::Allow;
    }

    let Some(c) = claim else {
        // Wilderness: check explicit wilderness flags only for explosions/fire/etc.
        return Protection::Abstain;
    };

    // Explicit owner / trusted bypass logic
    if let Some(pu) = player_uuid {
        if c.is_owner(pu) {
            return Protection::Allow;
        }
        if matches!(action, Action::Enter) {
            if c.is_denied(pu) {
                return Protection::Deny;
            }
            if flags::resolve_flag(index, Some(c), world, "no-enter").as_bool() {
                return if has_trust_in_index(index, c, pu, TrustLevel::Accessor) {
                    Protection::Allow
                } else {
                    Protection::Deny
                };
            }
            return Protection::Allow;
        }
        if c.is_denied(pu) {
            return Protection::Deny;
        }
    }

    match action {
        Action::Place | Action::Break => {
            if let Some(pu) = player_uuid {
                if has_trust_in_index(index, c, pu, TrustLevel::Builder) {
                    return Protection::Allow;
                }
                let flag = if matches!(action, Action::Break) {
                    "block-break"
                } else {
                    "block-place"
                };
                if flags::resolve_flag(index, Some(c), world, flag).as_bool()
                    || flags::resolve_flag(index, Some(c), world, "build").as_bool()
                {
                    return Protection::Allow;
                }
                return Protection::Deny;
            }
            // Non-player action (explosion, fluid, piston, fire, wither, etc.)
            if flags::resolve_flag(index, Some(c), world, "explosions").as_bool() {
                Protection::Allow
            } else {
                Protection::Deny
            }
        }
        Action::Interact => {
            if let Some(pu) = player_uuid {
                // Pet owner interacts with own pet inside another player's claim.
                if let Some(po) = pet_owner_uuid
                    && po.eq_ignore_ascii_case(pu)
                    && flags::resolve_flag(index, Some(c), world, "pet-interact-own").as_bool()
                {
                    return Protection::Allow;
                }
                let bh = block_hint.unwrap_or("").to_ascii_lowercase();
                if is_door_like(&bh) {
                    if has_trust_in_index(index, c, pu, TrustLevel::Accessor)
                        || flags::resolve_flag(index, Some(c), world, "open-doors").as_bool()
                    {
                        return Protection::Allow;
                    }
                    return Protection::Deny;
                }
                if is_container_like(&bh) {
                    if has_trust_in_index(index, c, pu, TrustLevel::Container)
                        || flags::resolve_flag(index, Some(c), world, "chest-access").as_bool()
                    {
                        return Protection::Allow;
                    }
                    return Protection::Deny;
                }
                if has_trust_in_index(index, c, pu, TrustLevel::Container)
                    || flags::resolve_flag(index, Some(c), world, "interact-block").as_bool()
                {
                    return Protection::Allow;
                }
                return Protection::Deny;
            }
            Protection::Abstain
        }
        Action::Damage(_target) => {
            if let Some(pu) = player_uuid {
                if let Some(po) = pet_owner_uuid {
                    if po.eq_ignore_ascii_case(pu) {
                        return Protection::Allow;
                    }
                    if flags::resolve_flag(index, Some(c), world, "protect-pets").as_bool()
                        || flags::resolve_flag(index, Some(c), world, "no-pet-damage").as_bool()
                    {
                        return Protection::Deny;
                    }
                }
                if has_trust_in_index(index, c, pu, TrustLevel::Builder) {
                    return Protection::Allow;
                }
                return Protection::Deny;
            }
            if pet_owner_uuid.is_some()
                && flags::resolve_flag(index, Some(c), world, "no-pet-damage").as_bool()
            {
                return Protection::Deny;
            }
            Protection::Abstain
        }
        Action::Enter => Protection::Allow,
        _ => Protection::Abstain,
    }
}

/// Pure trust lookup traversing `inherit_parent` inside an immutable index snapshot.
pub fn has_trust_in_index(
    index: &ClaimWorldIndex,
    claim: &Claim,
    player_uuid: &str,
    required: TrustLevel,
) -> bool {
    if claim.is_owner(player_uuid) {
        return true;
    }
    if claim.is_denied(player_uuid) {
        return false;
    }
    if claim
        .direct_trust(player_uuid, &[])
        .is_some_and(|t| t.satisfies(required))
    {
        return true;
    }
    if claim.inherit_parent
        && let Some(pid) = claim.parent_id
        && let Some(parent) = index.claims.get(&pid)
    {
        return has_trust_in_index(index, parent, player_uuid, required);
    }
    false
}

fn is_door_like(kind: &str) -> bool {
    kind.contains("door")
        || kind.contains("fence_gate")
        || kind.contains("button")
        || kind.contains("lever")
        || kind.contains("pressure_plate")
}

fn is_container_like(kind: &str) -> bool {
    kind.contains("chest")
        || kind.contains("barrel")
        || kind.contains("shulker_box")
        || kind.contains("furnace")
        || kind.contains("smoker")
        || kind.contains("hopper")
        || kind.contains("dropper")
        || kind.contains("dispenser")
        || kind.contains("brewing_stand")
        || kind.contains("crafter")
}

/// Lock-free `AreaProtectionProvider` registered with Soulshale host services.
#[derive(Debug)]
pub struct ClaimProtectionProvider {
    pub state: Arc<ClaimCoreState>,
}

impl soulshale_plugin::services::ProtectionProvider for ClaimProtectionProvider {
    fn check(
        &self,
        player: Option<Uuid>,
        action: Action,
        world: World,
        pos: BlockPos,
    ) -> Protection {
        self.check_subject(player, action, Subject::new(), world, pos)
    }

    fn check_subject(
        &self,
        player: Option<Uuid>,
        action: Action,
        subject: Subject,
        world: World,
        pos: BlockPos,
    ) -> Protection {
        let world_name = self.state.world_name(world.0);
        let idx = self.state.index();
        let claim = idx
            .claim_at(&world_name, pos.x, pos.y, pos.z)
            .map(Arc::as_ref);
        let ignoring = player.is_some_and(|p| self.state.ignoring_claims.contains(&p.to_u128()));
        let player_u = player.map(ClaimCoreState::uuid_str);

        let pet_owner = if self.state.config.read().integrations.mcpets_protect_pets {
            let target_entity = match action {
                Action::Damage(target) => Some(target),
                _ => subject.entity,
            };
            target_entity
                .and_then(mythic_pets::get_mob_owner)
                .map(ClaimCoreState::uuid_str)
        } else {
            None
        };
        let block_hint = subject
            .state
            .and_then(|st| st.kind().ok())
            .and_then(|k| k.name().ok());

        evaluate_access(
            &idx,
            claim,
            &world_name,
            player_u.as_deref(),
            ignoring,
            action,
            pet_owner.as_deref(),
            block_hint.as_deref(),
        )
    }
}

impl AreaProtectionProvider for ClaimProtectionProvider {
    fn check_area(
        &self,
        player: Option<Uuid>,
        action: Action,
        world: World,
        area: BlockBox,
        blocks: Option<&mut AreaBlocks<'_>>,
    ) -> AreaProtection {
        if let Some(p) = player
            && self.state.ignoring_claims.contains(&p.to_u128())
        {
            return AreaProtection::Allow;
        }
        let world_name = self.state.world_name(world.0);
        let idx = self.state.index();
        let rect = Rect2D::new(area.min.x, area.min.z, area.max.x, area.max.z);
        let claims = idx.claims_in_box(&world_name, &rect, area.min.y, area.max.y, 0);
        if claims.is_empty() {
            return AreaProtection::Abstain;
        }

        let player_u = player.map(ClaimCoreState::uuid_str);
        let mut any_allow = false;
        let mut any_deny = false;
        let mut covers_whole = false;

        let mut decisions: Vec<(&Claim, Protection)> = Vec::with_capacity(claims.len());
        for c in &claims {
            let d = evaluate_access(
                &idx,
                Some(c),
                &world_name,
                player_u.as_deref(),
                false,
                action,
                None,
                None,
            );
            match d {
                Protection::Allow => any_allow = true,
                Protection::Deny => any_deny = true,
                Protection::Abstain => {}
            }
            if c.bounds.contains_bounds(&crate::geometry::ClaimBounds::rect_3d(
                area.min.x, area.min.y, area.min.z, area.max.x, area.max.y, area.max.z,
            )) {
                covers_whole = true;
            }
            decisions.push((c, d));
        }

        if covers_whole && claims.len() == 1 {
            return match decisions[0].1 {
                Protection::Allow => AreaProtection::Allow,
                Protection::Deny => AreaProtection::Deny,
                Protection::Abstain => AreaProtection::Abstain,
            };
        }

        if let Some(mask) = blocks {
            for (c, d) in decisions {
                let y0 = c.bounds.min_y().max(area.min.y);
                let y1 = c.bounds.max_y().min(area.max.y);
                for r in c.bounds.to_cell_region().to_rects() {
                    let bx = BlockBox {
                        min: BlockPos {
                            x: r.min_x,
                            y: y0,
                            z: r.min_z,
                        },
                        max: BlockPos {
                            x: r.max_x,
                            y: y1,
                            z: r.max_z,
                        },
                    };
                    match d {
                        Protection::Allow => mask.allow(bx),
                        Protection::Deny => mask.deny(bx),
                        Protection::Abstain => mask.abstain(bx),
                    }
                }
            }
            AreaProtection::Mixed
        } else if any_deny && !any_allow && covers_whole {
            AreaProtection::Deny
        } else if any_allow && !any_deny && covers_whole {
            AreaProtection::Allow
        } else {
            AreaProtection::Mixed
        }
    }
}
