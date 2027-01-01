//! Shared `#[repr(C)]` C-ABI service contracts for the Soulshale Pure Rust mythic suite:
//! - [`mythiclib::MythicLibServiceV1`] (`"mythiclib.v1"`)
//! - [`modelengine::ModelEngineServiceV1`] (`"modelengine.v1"`)
//! - [`mythicmobs::MythicMobsServiceV1`] (`"mythicmobs.v1"`)
//!
//! Every service table starts with [`abi_support::service::ServiceHeader`] at offset 0 so
//! callers can validate both table version and byte size before calling through function pointers.

pub mod modelengine;
pub mod mythiclib;
pub mod mythicmobs;
pub mod types;

pub use abi_support::service::{ServiceHeader, ServiceTable};
pub use modelengine::{MODELENGINE_VERSION, ModelEngineServiceV1, SERVICE_MODELENGINE_V1};
pub use mythiclib::{MYTHICLIB_VERSION, MythicLibServiceV1, SERVICE_MYTHICLIB_V1};
pub use mythicmobs::{MYTHICMOBS_VERSION, MythicMobsServiceV1, SERVICE_MYTHICMOBS_V1};
pub use types::{
    DAMAGE_FLAG_BLOCKED, DAMAGE_FLAG_CANCELLED, DAMAGE_FLAG_CRIT, DAMAGE_FLAG_DODGED,
    DAMAGE_FLAG_PARRIED, DAMAGE_TYPE_DOT, DAMAGE_TYPE_MAGIC, DAMAGE_TYPE_MINION,
    DAMAGE_TYPE_PHYSICAL, DAMAGE_TYPE_PROJECTILE, DAMAGE_TYPE_SKILL, DAMAGE_TYPE_UNARMED,
    DAMAGE_TYPE_WEAPON, DamageResult, FfiSlice, FfiStr, FfiUuid, FfiVec3, STAT_OP_ADD_MULTIPLIER,
    STAT_OP_FLAT, STAT_OP_RELATIVE, TARGET_FLAG_ALLOW_ALLIES, TARGET_FLAG_ALLOW_INVINCIBLE,
    TARGET_FLAG_ALLOW_PETS, TARGET_FLAG_ALLOW_PVP, TARGET_FLAG_ALLOW_SELF,
    TARGET_FLAG_IGNORE_OWNER,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};
    use std::ptr;

    use soulshale_abi::{Status, StrBuf, Uuid, Vec3, WorldHandle, status};

    #[test]
    fn ffi_types_layout_and_roundtrip() {
        assert_eq!(size_of::<FfiStr>(), size_of::<*const u8>() + size_of::<usize>());
        assert_eq!(align_of::<FfiStr>(), align_of::<usize>());
        assert_eq!(size_of::<FfiUuid>(), 16);
        assert_eq!(align_of::<FfiUuid>(), 8);
        assert_eq!(size_of::<FfiVec3>(), 24);
        assert_eq!(align_of::<FfiVec3>(), 8);
        assert_eq!(size_of::<DamageResult>(), 24);
        assert_eq!(align_of::<DamageResult>(), 8);

        let s = FfiStr::from_str("mythic_test");
        // SAFETY: `s` borrows a static string literal for this call.
        assert_eq!(unsafe { s.as_str() }, Ok("mythic_test"));
        // SAFETY: empty `FfiStr` with null pointer never dereferences.
        assert_eq!(unsafe { FfiStr::empty().as_str() }, Ok(""));
        assert_eq!(
            // SAFETY: non-zero len with null pointer is rejected before dereference.
            unsafe {
                FfiStr {
                    ptr: ptr::null(),
                    len: 3,
                }
                .as_str()
            },
            Err(status::INVALID_ARGUMENT)
        );

        let raw_slice = [10u32, 20, 30];
        let ffi_slice = FfiSlice::from_slice(&raw_slice);
        // SAFETY: `raw_slice` outlives `ffi_slice`.
        assert_eq!(unsafe { ffi_slice.as_slice() }, Ok(&raw_slice[..]));
        // SAFETY: empty slice never dereferences null.
        assert_eq!(unsafe { FfiSlice::<u32>::empty().as_slice() }, Ok(&[][..]));

        let uuid = Uuid {
            hi: 0x0123_4567_89ab_cdef,
            lo: 0xfedc_ba98_7654_3210,
        };
        let fu = FfiUuid::from_abi(uuid);
        assert!(!fu.is_nil());
        assert_eq!(fu.to_abi(), uuid);
        assert_eq!(FfiUuid::from_bytes(fu.to_bytes()), fu);
        assert!(FfiUuid::NIL.is_nil());

        let v = Vec3 {
            x: 1.5,
            y: -2.25,
            z: 3.75,
        };
        let fv = FfiVec3::from_abi(v);
        assert_eq!(fv.to_abi().x, 1.5);
        assert_eq!(fv.to_abi().y, -2.25);
        assert_eq!(fv.to_abi().z, 3.75);
    }

    #[test]
    fn service_tables_header_offset_and_sizes() {
        assert_eq!(SERVICE_MYTHICLIB_V1, "mythiclib.v1");
        assert_eq!(SERVICE_MODELENGINE_V1, "modelengine.v1");
        assert_eq!(SERVICE_MYTHICMOBS_V1, "mythicmobs.v1");

        assert_eq!(offset_of!(MythicLibServiceV1, header), 0);
        assert_eq!(offset_of!(ModelEngineServiceV1, header), 0);
        assert_eq!(offset_of!(MythicMobsServiceV1, header), 0);

        let ptr_size = size_of::<usize>();
        assert_eq!(align_of::<MythicLibServiceV1>(), align_of::<ServiceHeader>().max(ptr_size));
        assert_eq!(align_of::<ModelEngineServiceV1>(), align_of::<ServiceHeader>().max(ptr_size));
        assert_eq!(align_of::<MythicMobsServiceV1>(), align_of::<ServiceHeader>().max(ptr_size));

        assert_eq!(size_of::<MythicLibServiceV1>(), size_of::<ServiceHeader>() + 8 * ptr_size);
        assert_eq!(size_of::<ModelEngineServiceV1>(), size_of::<ServiceHeader>() + 11 * ptr_size);
        assert_eq!(size_of::<MythicMobsServiceV1>(), size_of::<ServiceHeader>() + 10 * ptr_size);

        unsafe extern "C" fn dummy_apply_damage(
            _a: FfiUuid,
            _v: FfiUuid,
            _d: f64,
            _t: u32,
            _e: FfiStr,
            _o: *mut DamageResult,
        ) -> Status {
            status::OK
        }
        unsafe extern "C" fn dummy_can_target(_c: FfiUuid, _t: FfiUuid, _f: u32, _o: *mut u8) -> Status {
            status::OK
        }
        unsafe extern "C" fn dummy_get_stat(_e: FfiUuid, _s: FfiStr, _o: *mut f64) -> Status {
            status::OK
        }
        unsafe extern "C" fn dummy_add_mod(
            _e: FfiUuid,
            _s: FfiStr,
            _src: FfiStr,
            _op: u32,
            _v: f64,
            _dur: i64,
        ) -> Status {
            status::OK
        }
        unsafe extern "C" fn dummy_rem_mod(_e: FfiUuid, _s: FfiStr, _src: FfiStr) -> Status {
            status::OK
        }
        unsafe extern "C" fn dummy_fire_trig(_e: FfiUuid, _t: FfiStr, _tg: FfiUuid, _v: f64) -> Status {
            status::OK
        }
        unsafe extern "C" fn dummy_is_cd(_e: FfiUuid, _s: FfiStr, _o: *mut i64) -> Status {
            status::OK
        }
        unsafe extern "C" fn dummy_set_cd(_e: FfiUuid, _s: FfiStr, _d: i64) -> Status {
            status::OK
        }

        let ml = MythicLibServiceV1 {
            header: ServiceHeader::for_table::<MythicLibServiceV1>(MYTHICLIB_VERSION),
            apply_damage: dummy_apply_damage,
            can_target: dummy_can_target,
            get_stat: dummy_get_stat,
            add_stat_modifier: dummy_add_mod,
            remove_stat_modifier: dummy_rem_mod,
            fire_trigger: dummy_fire_trig,
            is_on_cooldown: dummy_is_cd,
            set_cooldown: dummy_set_cd,
        };
        assert!(ml.header.is_compatible(size_of::<MythicLibServiceV1>(), MYTHICLIB_VERSION));

        // Verify WorldHandle matches 8-byte C ABI expectation for MythicMobsServiceV1.
        assert_eq!(size_of::<WorldHandle>(), 8);
        let _sig_check: unsafe extern "C" fn(FfiUuid, *mut StrBuf) -> Status = {
            unsafe extern "C" fn f(_e: FfiUuid, _o: *mut StrBuf) -> Status {
                status::OK
            }
            f
        };
    }
}
