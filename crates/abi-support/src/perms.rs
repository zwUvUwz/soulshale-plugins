//! Additive permission metadata registration service (`"permcore.meta.v1"`).
//!
//! Allows any plugin to advertise its permission nodes with bilingual descriptions,
//! associated command badge, and default value so `permcore` can surface them
//! dynamically in its Web Editor TreeView and autocomplete suggestions.

use soulshale_plugin::abi::{Status, Str};

use crate::service::{ServiceHeader, ServiceTable, find};

/// Standard service name for `permcore`'s additive permission metadata registry.
pub const SERVICE_PERMCORE_META_V1: &str = "permcore.meta.v1";

/// Versioned `#[repr(C)]` service table registered under `"permcore.meta.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct PermCoreMetaServiceV1 {
    /// Leading version/size header (offset 0).
    pub header: ServiceHeader,
    /// Registers metadata for a permission node.
    ///
    /// `default_val`: `0 = false`, `1 = true`, `2 = op`, `3 = not_op`.
    pub register_node: unsafe extern "C" fn(
        node: Str,
        desc_vi: Str,
        desc_en: Str,
        command: Str,
        default_val: u32,
    ) -> Status,
}

// SAFETY: `#[repr(C)]`, `ServiceHeader` at offset 0, version=1, all fields are ABI-safe fn ptrs.
unsafe impl ServiceTable for PermCoreMetaServiceV1 {
    const NAME: &'static str = SERVICE_PERMCORE_META_V1;
    const VERSION: u32 = 1;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Best-effort helper for plugins to register permission node metadata with `permcore`.
///
/// Gracefully does nothing if `permcore` (or its `permcore.meta.v1` service) is absent.
pub fn register_perm_meta(
    node: &str,
    desc_vi: &str,
    desc_en: &str,
    command: &str,
    default_val: u32,
) {
    if let Ok(Some(svc)) = find::<PermCoreMetaServiceV1>() {
        // SAFETY: All `Str` slices borrow valid UTF-8 Rust `&str`s for the duration of the call.
        let _ = unsafe {
            (svc.register_node)(
                Str::new(node),
                Str::new(desc_vi),
                Str::new(desc_en),
                Str::new(command),
                default_val,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn meta_service_constants_and_header() {
        assert_eq!(SERVICE_PERMCORE_META_V1, "permcore.meta.v1");
        let header = ServiceHeader::for_table::<PermCoreMetaServiceV1>(1);
        assert!(header.is_compatible(size_of::<PermCoreMetaServiceV1>(), 1));
        assert!(!header.is_compatible(size_of::<PermCoreMetaServiceV1>(), 2));
    }
}
