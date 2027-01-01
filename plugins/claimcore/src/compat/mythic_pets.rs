//! Optional `mythicmobs.v1` bridge distinguishing MythicMobs, Bosses, and owned MCPets pets.

use abi_support::service;
use mythic_abi::{FfiUuid, MythicMobsServiceV1};
use soulshale_plugin::abi::{Uuid, status};

/// Checks if `entity` is a registered MythicMob (including MCPets pets).
pub fn is_mythic_mob(entity: Uuid) -> bool {
    let Ok(Some(svc)) = service::find::<MythicMobsServiceV1>() else {
        return false;
    };
    let mut flag = 0u8;
    // SAFETY: Valid `FfiUuid` and initialized local `u8` output pointer.
    let st = unsafe { (svc.is_mythic_mob)(FfiUuid::from_abi(entity), &raw mut flag) };
    st == status::OK && flag != 0
}

/// Returns the owner UUID of a MythicMob / MCPets entity if present.
pub fn get_mob_owner(entity: Uuid) -> Option<Uuid> {
    let Ok(Some(svc)) = service::find::<MythicMobsServiceV1>() else {
        return None;
    };
    let mut owner = FfiUuid::NIL;
    // SAFETY: Valid `FfiUuid` and initialized local `FfiUuid` output pointer.
    let st = unsafe { (svc.get_owner)(FfiUuid::from_abi(entity), &raw mut owner) };
    if st == status::OK && !owner.is_nil() {
        Some(owner.to_abi())
    } else {
        None
    }
}
