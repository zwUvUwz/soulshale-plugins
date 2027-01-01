//! `#[repr(C)]` FFI value types and bitflag constants shared by all mythic-suite services.

use std::ptr;
use std::slice;

use abi_support::ffi::{uuid_from_bytes, uuid_to_bytes};
use soulshale_abi::{Status, Str, Uuid, Vec3, status};

/// Borrowed UTF-8 byte slice across the C-ABI boundary.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FfiStr {
    /// Pointer to UTF-8 bytes (may be null only when `len == 0`).
    pub ptr: *const u8,
    /// Byte length.
    pub len: usize,
}

// SAFETY: `FfiStr` is an immutable borrowed view passed strictly for the duration of an FFI call.
unsafe impl Send for FfiStr {}
// SAFETY: `FfiStr` is an immutable borrowed view passed strictly for the duration of an FFI call.
unsafe impl Sync for FfiStr {}

impl FfiStr {
    /// An empty `FfiStr` with a null pointer.
    pub const EMPTY: Self = Self {
        ptr: ptr::null(),
        len: 0,
    };

    /// Returns an empty `FfiStr`.
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        Self::EMPTY
    }

    /// Constructs an `FfiStr` borrowing a Rust `&str`.
    #[inline]
    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub const fn from_str(s: &str) -> Self {
        Self {
            ptr: s.as_ptr(),
            len: s.len(),
        }
    }

    /// Converts from Soulshale ABI `Str`.
    #[inline]
    #[must_use]
    pub const fn from_abi(s: Str) -> Self {
        Self {
            ptr: s.ptr,
            len: s.len,
        }
    }

    /// Converts to Soulshale ABI `Str`.
    #[inline]
    #[must_use]
    pub const fn to_abi(self) -> Str {
        Str {
            ptr: self.ptr,
            len: self.len,
        }
    }

    /// Safely borrows this `FfiStr` as a UTF-8 `&str`.
    ///
    /// Returns `Ok("")` when `len == 0`, even if `ptr` is null.
    /// Returns `Err(status::INVALID_ARGUMENT)` when `len > 0` with a null pointer or invalid UTF-8.
    ///
    /// # Safety
    /// If `self.len > 0` and `!self.ptr.is_null()`, `self.ptr` must be valid for reads of
    /// `self.len` bytes for the lifetime `'a`.
    pub unsafe fn as_str<'a>(self) -> Result<&'a str, Status> {
        // SAFETY: Preconditions match `abi_support::ffi::read_str`.
        unsafe { abi_support::ffi::read_str(self.to_abi()) }
    }

    /// Safely borrows an optional UTF-8 string (`Ok(None)` if null or empty).
    ///
    /// # Safety
    /// Same as [`Self::as_str`].
    pub unsafe fn as_opt_str<'a>(self) -> Result<Option<&'a str>, Status> {
        // SAFETY: Preconditions match `abi_support::ffi::read_opt_str`.
        unsafe { abi_support::ffi::read_opt_str(self.to_abi()) }
    }
}

/// Borrowed immutable slice of `#[repr(C)]` items across the C-ABI boundary.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FfiSlice<T> {
    /// Pointer to first element (may be null only when `len == 0`).
    pub ptr: *const T,
    /// Element count.
    pub len: usize,
}

impl<T> FfiSlice<T> {
    /// Returns an empty slice.
    #[inline]
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            ptr: ptr::null(),
            len: 0,
        }
    }

    /// Constructs an `FfiSlice` borrowing a Rust slice.
    #[inline]
    #[must_use]
    pub const fn from_slice(s: &[T]) -> Self {
        Self {
            ptr: s.as_ptr(),
            len: s.len(),
        }
    }

    /// Safely borrows this `FfiSlice` as `&[T]`.
    ///
    /// # Safety
    /// If `self.len > 0` and `!self.ptr.is_null()`, `self.ptr` must be properly aligned and valid
    /// for reads of `self.len` initialized values of `T` for the lifetime `'a`.
    pub unsafe fn as_slice<'a>(self) -> Result<&'a [T], Status> {
        if self.len == 0 {
            return Ok(&[]);
        }
        if self.ptr.is_null() {
            return Err(status::INVALID_ARGUMENT);
        }
        if !(self.ptr as usize).is_multiple_of(std::mem::align_of::<T>()) {
            return Err(status::INVALID_ARGUMENT);
        }
        // SAFETY: Caller guarantees valid aligned readable memory for `len` items of `T`.
        Ok(unsafe { slice::from_raw_parts(self.ptr, self.len) })
    }
}

/// 128-bit UUID across the C-ABI boundary (big-endian halves matching `soulshale_abi::Uuid`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FfiUuid {
    /// Most-significant 64 bits.
    pub hi: u64,
    /// Least-significant 64 bits.
    pub lo: u64,
}

impl FfiUuid {
    /// The nil UUID (`00000000-0000-0000-0000-000000000000`).
    pub const NIL: Self = Self { hi: 0, lo: 0 };

    /// Returns `true` when this UUID is nil.
    #[inline]
    #[must_use]
    pub const fn is_nil(self) -> bool {
        self.hi == 0 && self.lo == 0
    }

    /// Converts from Soulshale ABI `Uuid`.
    #[inline]
    #[must_use]
    pub const fn from_abi(u: Uuid) -> Self {
        Self { hi: u.hi, lo: u.lo }
    }

    /// Converts to Soulshale ABI `Uuid`.
    #[inline]
    #[must_use]
    pub const fn to_abi(self) -> Uuid {
        Uuid {
            hi: self.hi,
            lo: self.lo,
        }
    }

    /// Converts from big-endian 16 bytes.
    #[inline]
    #[must_use]
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self::from_abi(uuid_from_bytes(bytes))
    }

    /// Converts to big-endian 16 bytes.
    #[inline]
    #[must_use]
    pub fn to_bytes(self) -> [u8; 16] {
        uuid_to_bytes(self.to_abi())
    }
}

/// 3D floating-point vector across the C-ABI boundary.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FfiVec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl FfiVec3 {
    /// Zero vector.
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    /// Converts from Soulshale ABI `Vec3`.
    #[inline]
    #[must_use]
    pub const fn from_abi(v: Vec3) -> Self {
        Self {
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }

    /// Converts to Soulshale ABI `Vec3`.
    #[inline]
    #[must_use]
    pub const fn to_abi(self) -> Vec3 {
        Vec3 {
            x: self.x,
            y: self.y,
            z: self.z,
        }
    }
}

// DamageType bitflags (MythicLib `DamageType` parity).
pub const DAMAGE_TYPE_WEAPON: u32 = 1 << 0;
pub const DAMAGE_TYPE_PHYSICAL: u32 = 1 << 1;
pub const DAMAGE_TYPE_SKILL: u32 = 1 << 2;
pub const DAMAGE_TYPE_MAGIC: u32 = 1 << 3;
pub const DAMAGE_TYPE_PROJECTILE: u32 = 1 << 4;
pub const DAMAGE_TYPE_UNARMED: u32 = 1 << 5;
pub const DAMAGE_TYPE_DOT: u32 = 1 << 6;
pub const DAMAGE_TYPE_MINION: u32 = 1 << 7;

// DamageResult outcome flags.
pub const DAMAGE_FLAG_CRIT: u32 = 1 << 0;
pub const DAMAGE_FLAG_DODGED: u32 = 1 << 1;
pub const DAMAGE_FLAG_PARRIED: u32 = 1 << 2;
pub const DAMAGE_FLAG_BLOCKED: u32 = 1 << 3;
pub const DAMAGE_FLAG_CANCELLED: u32 = 1 << 4;

/// Output record populated by `MythicLibServiceV1::apply_damage`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DamageResult {
    /// Final post-mitigation damage to apply.
    pub final_damage: f64,
    /// Total damage mitigated by defense/elemental resistance/parry/block.
    pub mitigated: f64,
    /// Bitmask of `DAMAGE_FLAG_*` outcome flags.
    pub flags: u32,
    /// Reserved padding (always 0).
    pub reserved: u32,
}

// Target check flags (`can_target`).
pub const TARGET_FLAG_ALLOW_PVP: u32 = 1 << 0;
pub const TARGET_FLAG_ALLOW_PETS: u32 = 1 << 1;
pub const TARGET_FLAG_ALLOW_ALLIES: u32 = 1 << 2;
pub const TARGET_FLAG_ALLOW_INVINCIBLE: u32 = 1 << 3;
pub const TARGET_FLAG_ALLOW_SELF: u32 = 1 << 4;
pub const TARGET_FLAG_IGNORE_OWNER: u32 = 1 << 5;

// Stat modifier operation modes (`add_stat_modifier`).
pub const STAT_OP_FLAT: u32 = 0;
pub const STAT_OP_RELATIVE: u32 = 1;
pub const STAT_OP_ADD_MULTIPLIER: u32 = 2;
