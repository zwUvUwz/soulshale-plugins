//! Lean, production-safe FFI support shared across native Soulshale plugins.
//!
//! Contains zero gameplay logic:
//! - [`ffi`]: panic containment (`catch_unwind`), safe `Str`/`StrBuf` conversions, and output
//!   pointer helpers.
//! - [`service`]: versioned `#[repr(C)]` service table headers and type-safe wrappers around
//!   `soulshale.lifecycle::{provide_service, withdraw_service, find_service}`.
//! - [`menu`]: [`OpenMenuTracker`] for safely tracking open plugin menus per player across
//!   `ClickEvent`s (which omit `container_id`).
//! - [`perms`]: additive `permcore.meta.v1` service table and [`perms::register_perm_meta`]
//!   helper for dynamic permission metadata discovery.
//! - [`i18n`]: lean, zero-dependency, hot-reloadable YAML i18n loader (`lang/<code>.yml`).

pub mod ffi;
pub mod fs_util;
pub mod i18n;
pub mod menu;
pub mod perms;
pub mod service;

pub use fs_util::{write_atomic_str, write_atomic_unique};

pub use i18n::{DEFAULT_FALLBACK_LOCALE, I18n};
pub use menu::{MenuSession, OpenMenuTracker, PlayerKey};
pub use perms::{PermCoreMetaServiceV1, SERVICE_PERMCORE_META_V1, register_perm_meta};
pub use service::{
    SERVICE_CORELIB_V1, SERVICE_PERMCORE_V1, SERVICE_PLACEHOLDERHUB_V1, SERVICE_POINTLEDGER_V1,
    ServiceHeader, ServiceTable,
};
