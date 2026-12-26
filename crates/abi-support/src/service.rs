//! Versioned `#[repr(C)]` service table headers and type-safe wrappers around
//! `soulshale.lifecycle::{provide_service, withdraw_service, find_service}`.
//!
//! Each cross-plugin service table starts with [`ServiceHeader`] as its very first field so
//! consumers can validate both table version and byte size before dereferencing extended fields.

use std::ffi::c_void;
use std::mem::{align_of, size_of};
use std::ptr;

use soulshale_plugin::{Error, ErrorCode, Result, abi};

/// Standard service name for `corelib` (`CMILib` 1:1 replacement).
pub const SERVICE_CORELIB_V1: &str = "corelib.v1";
/// Standard service name for `permcore` (`LuckPerms` 1:1 replacement).
pub const SERVICE_PERMCORE_V1: &str = "permcore.v1";
/// Standard service name for `placeholderhub` (`PlaceholderAPI` 1:1 replacement).
pub const SERVICE_PLACEHOLDERHUB_V1: &str = "placeholderhub.v1";
/// Standard service name for `pointledger` (`PlayerPoints` 1:1 replacement).
pub const SERVICE_POINTLEDGER_V1: &str = "pointledger.v1";

/// Versioned header placed at offset 0 of every custom `#[repr(C)]` service table.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceHeader {
    /// Total byte size of the concrete service table (`size_of::<ConcreteTable>()`).
    pub size: u32,
    /// Contract version offered by the provider.
    pub version: u32,
    /// Provider feature flags (0 for baseline contracts).
    pub flags: u32,
    /// Reserved for future use; always 0.
    pub reserved: u32,
}

impl ServiceHeader {
    /// Creates a new header for a table of `size` bytes at `version`.
    #[inline]
    pub const fn new(size: u32, version: u32) -> Self {
        Self {
            size,
            version,
            flags: 0,
            reserved: 0,
        }
    }

    /// Creates a new header with feature `flags`.
    #[inline]
    pub const fn with_flags(size: u32, version: u32, flags: u32) -> Self {
        Self {
            size,
            version,
            flags,
            reserved: 0,
        }
    }

    /// Helper for initializing a table header from its concrete Rust type.
    #[inline]
    pub const fn for_table<T>(version: u32) -> Self {
        Self::new(size_of::<T>() as u32, version)
    }

    /// Returns `true` when the table matches `expected_version` and is at least `min_size` bytes.
    #[inline]
    pub const fn is_compatible(&self, min_size: usize, expected_version: u32) -> bool {
        self.version == expected_version && (self.size as usize) >= min_size
    }
}

/// Marker trait for a `#[repr(C)]` service table whose first field (offset 0) is
/// [`ServiceHeader`].
///
/// # Safety
///
/// Implementors MUST:
/// - Be `#[repr(C)]`.
/// - Place [`ServiceHeader`] as the very first field at offset 0.
/// - Initialize `header.version == Self::VERSION` and `header.size >= size_of::<Self>()`.
/// - Only expose ABI-safe fields (plain integers, `repr(C)` structs, `extern "C"` fn pointers).
pub unsafe trait ServiceTable: Sync + Sized + 'static {
    /// Registered name passed to `soulshale.lifecycle::provide_service`.
    const NAME: &'static str;
    /// Contract version passed to `soulshale.lifecycle::provide_service`.
    const VERSION: u32;

    /// Returns the leading header of this service table.
    fn header(&self) -> &ServiceHeader;
}

/// Registers a static service table with the Soulshale host.
pub fn provide<T: ServiceTable>(table: &'static T) -> Result<()> {
    let header = table.header();
    if !header.is_compatible(size_of::<T>(), T::VERSION) {
        return Err(Error::new(
            ErrorCode::InvalidArgument,
            format!(
                "service '{}' header mismatch: got v{} ({} bytes), expected v{} (>={} bytes)",
                T::NAME,
                header.version,
                header.size,
                T::VERSION,
                size_of::<T>(),
            ),
        ));
    }
    soulshale_plugin::provide_service(T::NAME, T::VERSION, table)
}

/// Withdraws a previously registered service table from the Soulshale host.
pub fn withdraw<T: ServiceTable>() -> Result<()> {
    soulshale_plugin::withdraw_service(T::NAME)
}

/// Validates a raw service table pointer and version before casting it to `&'static T`.
///
/// Checks:
/// - pointer is non-null and aligned for both [`ServiceHeader`] and `T`,
/// - host-reported `host_version == expected_version`,
/// - embedded `ServiceHeader.version == expected_version`,
/// - embedded `ServiceHeader.size >= size_of::<T>()`.
///
/// # Safety
///
/// If `ptr` is non-null and `host_version == expected_version`, `ptr` must point to a `'static`
/// initialized [`ServiceHeader`] (and, if its declared size is `>= size_of::<T>()`, a valid `T`).
pub unsafe fn validate_table_header<T: 'static>(
    ptr: *const c_void,
    host_version: u32,
    expected_version: u32,
) -> Option<&'static T> {
    if ptr.is_null() || host_version != expected_version {
        return None;
    }
    let addr = ptr as usize;
    if !addr.is_multiple_of(align_of::<ServiceHeader>()) || !addr.is_multiple_of(align_of::<T>()) {
        return None;
    }
    if size_of::<T>() < size_of::<ServiceHeader>() {
        return None;
    }
    // SAFETY: Caller guarantees `ptr` points to a readable `'static` `ServiceHeader` at offset 0.
    let header = unsafe { ptr::read(ptr.cast::<ServiceHeader>()) };
    if !header.is_compatible(size_of::<T>(), expected_version) {
        return None;
    }
    // SAFETY: Header confirmed `size >= size_of::<T>()` and matching version; alignment verified.
    Some(unsafe { &*ptr.cast::<T>() })
}

/// Looks up and validates a typed service table offered by another plugin.
///
/// Returns `Ok(None)` when no plugin provides the service, or when the offered version / table
/// size is incompatible with `T`.
pub fn find<T: ServiceTable>() -> Result<Option<&'static T>> {
    match soulshale_plugin::raw::lifecycle::find_service(T::NAME) {
        Ok(info) => {
            // SAFETY: `info.table` comes from the host's service registry; we validate version,
            // alignment, and header size before forming `&'static T`.
            Ok(unsafe { validate_table_header::<T>(info.table, info.version, T::VERSION) })
        }
        Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Convenience helper for looking up a service by explicit name and version.
///
/// # Safety
///
/// `T` must be the exact `#[repr(C)]` table layout starting with [`ServiceHeader`] registered
/// under `name` for `expected_version`.
pub unsafe fn find_named<T: Sync + 'static>(
    name: &str,
    expected_version: u32,
) -> Result<Option<&'static T>> {
    match soulshale_plugin::raw::lifecycle::find_service(name) {
        Ok(info) => Ok(
            // SAFETY: Guaranteed by caller and checked by `validate_table_header`.
            unsafe { validate_table_header::<T>(info.table, info.version, expected_version) },
        ),
        Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Convenience helper returning `true` when the named service is currently registered with a
/// compatible version and table size.
pub fn is_available<T: ServiceTable>() -> bool {
    matches!(find::<T>(), Ok(Some(_)))
}

/// Re-exported raw ABI status type for convenience when defining service fn pointers.
pub type ServiceStatus = abi::Status;

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    #[derive(Debug)]
    struct MockServiceV1 {
        header: ServiceHeader,
        add: extern "C" fn(i32, i32) -> i32,
    }

    #[repr(C)]
    #[derive(Debug)]
    struct MockServiceExtendedV1 {
        header: ServiceHeader,
        add: extern "C" fn(i32, i32) -> i32,
        sub: extern "C" fn(i32, i32) -> i32,
    }

    extern "C" fn add_impl(a: i32, b: i32) -> i32 {
        a + b
    }

    extern "C" fn sub_impl(a: i32, b: i32) -> i32 {
        a - b
    }

    static MOCK_V1: MockServiceV1 = MockServiceV1 {
        header: ServiceHeader::for_table::<MockServiceV1>(1),
        add: add_impl,
    };

    static MOCK_EXT_V1: MockServiceExtendedV1 = MockServiceExtendedV1 {
        header: ServiceHeader::for_table::<MockServiceExtendedV1>(1),
        add: add_impl,
        sub: sub_impl,
    };

    static MOCK_BAD_SIZE: MockServiceV1 = MockServiceV1 {
        header: ServiceHeader::new(4, 1),
        add: add_impl,
    };

    #[test]
    fn header_constants_and_size_check() {
        assert_eq!(SERVICE_CORELIB_V1, "corelib.v1");
        assert_eq!(SERVICE_PERMCORE_V1, "permcore.v1");
        assert_eq!(SERVICE_PLACEHOLDERHUB_V1, "placeholderhub.v1");
        assert_eq!(SERVICE_POINTLEDGER_V1, "pointledger.v1");
        assert_eq!(size_of::<ServiceHeader>(), 16);
        assert!(MOCK_V1.header.is_compatible(size_of::<MockServiceV1>(), 1));
        assert!(!MOCK_V1.header.is_compatible(size_of::<MockServiceV1>(), 2));
        assert!(!MOCK_BAD_SIZE.header.is_compatible(size_of::<MockServiceV1>(), 1));
    }

    #[test]
    fn validate_table_header_accepts_exact_and_extended_tables() {
        let ptr = (&raw const MOCK_V1).cast::<c_void>();
        // SAFETY: `MOCK_V1` is static and properly laid out.
        let found = unsafe { validate_table_header::<MockServiceV1>(ptr, 1, 1) }
            .expect("valid v1 table");
        assert_eq!((found.add)(2, 3), 5);

        // Forward-compatible larger table with same version can be read as base v1.
        let ext_ptr = (&raw const MOCK_EXT_V1).cast::<c_void>();
        // SAFETY: `MOCK_EXT_V1` is static and shares prefix layout with `MockServiceV1`.
        let as_base = unsafe { validate_table_header::<MockServiceV1>(ext_ptr, 1, 1) }
            .expect("extended table compatible with base");
        assert_eq!((as_base.add)(7, 8), 15);
        assert_eq!((MOCK_EXT_V1.sub)(10, 4), 6);
    }

    #[test]
    fn validate_table_header_rejects_null_version_mismatch_truncated_and_unaligned() {
        // SAFETY: null is checked before any read.
        assert!(unsafe { validate_table_header::<MockServiceV1>(ptr::null(), 1, 1) }.is_none());

        let ptr = (&raw const MOCK_V1).cast::<c_void>();
        // SAFETY: `MOCK_V1` is static.
        assert!(unsafe { validate_table_header::<MockServiceV1>(ptr, 2, 1) }.is_none());
        // SAFETY: `MOCK_V1` is static.
        assert!(unsafe { validate_table_header::<MockServiceV1>(ptr, 1, 2) }.is_none());

        let bad_ptr = (&raw const MOCK_BAD_SIZE).cast::<c_void>();
        // SAFETY: `MOCK_BAD_SIZE` is static.
        assert!(unsafe { validate_table_header::<MockServiceV1>(bad_ptr, 1, 1) }.is_none());

        let unaligned = ptr.cast::<u8>().wrapping_add(1).cast::<c_void>();
        // SAFETY: alignment check fires before any read.
        assert!(unsafe { validate_table_header::<MockServiceV1>(unaligned, 1, 1) }.is_none());
    }
}
