//! Versioned `#[repr(C)]` C-ABI service `chattags.v1` published via `abi_support::service`.
//!
//! Exposes active tag lookup, active tag ID lookup, active tag assignment, and loaded tag count
//! to peer native Rust Soulshale plugins (`tablistpro`, `nametagdisplay`, chat formatters, etc.).

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, uuid_to_bytes, write_out, write_str_buf};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, StrBuf, Uuid, status};

use crate::config::LoadedBundle;
use crate::placeholders::render_active_tag;
use crate::storage::{NO_TAG_SENTINEL, TagStorage};

/// Registered service name for `chattags`.
pub const SERVICE_CHATTAGS_V1: &str = "chattags.v1";

/// Version of the `chattags.v1` C-ABI service table.
pub const SERVICE_VERSION: u32 = 1;

/// Static `#[repr(C)]` vtable exposed as `chattags.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct ChatTagsServiceV1 {
    /// Header placed at offset 0 for version/size validation.
    pub header: ServiceHeader,
    /// Writes the player's formatted active tag (with `{COLOR}` applied, or empty if none).
    pub get_active_tag: extern "C" fn(uuid: Uuid, out_tag: *mut StrBuf) -> Status,
    /// Writes the player's active tag identifier (or empty string if none).
    pub get_active_tag_id: extern "C" fn(uuid: Uuid, out_id: *mut StrBuf) -> Status,
    /// Equips `tag_id` for `uuid` (empty or `"none"` clears active tag; unknown ID returns `NOT_FOUND`).
    pub set_active_tag: extern "C" fn(uuid: Uuid, tag_id: Str) -> Status,
    /// Writes the total number of loaded tags into `out_count`.
    pub tag_count: extern "C" fn(out_count: *mut u32) -> Status,
}

// SAFETY: `ChatTagsServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for ChatTagsServiceV1 {
    const NAME: &'static str = SERVICE_CHATTAGS_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Shared runtime backing the stateless C-ABI callbacks.
#[derive(Debug)]
pub struct ServiceBackend {
    /// Hot-reloadable bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Persistent player tag storage.
    pub storage: Arc<TagStorage>,
}

static GLOBAL_BACKEND: OnceLock<RwLock<Option<Arc<ServiceBackend>>>> = OnceLock::new();

/// Installs or replaces the global backend serving [`CHATTAGS_SERVICE_V1`].
pub fn set_global_backend(backend: Arc<ServiceBackend>) {
    if let Some(cell) = GLOBAL_BACKEND.get() {
        *cell.write() = Some(backend);
    } else {
        let _ = GLOBAL_BACKEND.set(RwLock::new(Some(backend)));
    }
}

/// Updates the hot-reloaded bundle inside the active service backend.
pub fn update_global_bundle(bundle: Arc<LoadedBundle>) {
    if let Some(backend) = current_backend() {
        *backend.bundle.write() = bundle;
    }
}

/// Clears the global backend reference on plugin disable.
pub fn clear_global_backend() {
    if let Some(cell) = GLOBAL_BACKEND.get() {
        *cell.write() = None;
    }
}

fn current_backend() -> Option<Arc<ServiceBackend>> {
    GLOBAL_BACKEND
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

fn to_uuid(raw: Uuid) -> uuid::Uuid {
    uuid::Uuid::from_bytes(uuid_to_bytes(raw))
}

/// Static service table registered under `"chattags.v1"`.
pub static CHATTAGS_SERVICE_V1: ChatTagsServiceV1 = ChatTagsServiceV1 {
    header: ServiceHeader::for_table::<ChatTagsServiceV1>(SERVICE_VERSION),
    get_active_tag: ffi_get_active_tag,
    get_active_tag_id: ffi_get_active_tag_id,
    set_active_tag: ffi_set_active_tag,
    tag_count: ffi_tag_count,
};

/// Registers `chattags.v1` with the host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&CHATTAGS_SERVICE_V1)
}

/// Withdraws `chattags.v1` from the host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<ChatTagsServiceV1>()
}

extern "C" fn ffi_get_active_tag(raw_uuid: Uuid, out_tag: *mut StrBuf) -> Status {
    catch_status_logged("chattags.get_active_tag", || {
        if out_tag.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(backend) = current_backend() else {
            return status::NOT_FOUND;
        };
        let bundle = Arc::clone(&backend.bundle.read());
        let data = backend.storage.get_cached(to_uuid(raw_uuid));
        let rendered = render_active_tag(&bundle, &data).unwrap_or_default();
        // SAFETY: checked non-null; `write_str_buf` validates buffer capacity and pointer.
        unsafe { write_str_buf(&rendered, out_tag) }
    })
}

extern "C" fn ffi_get_active_tag_id(raw_uuid: Uuid, out_id: *mut StrBuf) -> Status {
    catch_status_logged("chattags.get_active_tag_id", || {
        if out_id.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(backend) = current_backend() else {
            return status::NOT_FOUND;
        };
        let data = backend.storage.get_cached(to_uuid(raw_uuid));
        let id = if data.has_active_tag() {
            data.selected_tag.as_str()
        } else {
            ""
        };
        // SAFETY: checked non-null; `write_str_buf` validates buffer capacity and pointer.
        unsafe { write_str_buf(id, out_id) }
    })
}

extern "C" fn ffi_set_active_tag(raw_uuid: Uuid, tag_id: Str) -> Status {
    catch_status_logged("chattags.set_active_tag", || {
        // SAFETY: caller provides valid UTF-8 `Str` bytes for duration of call.
        let id_str = match unsafe { read_str(tag_id) } {
            Ok(s) => s.trim(),
            Err(code) => return code,
        };
        let Some(backend) = current_backend() else {
            return status::NOT_FOUND;
        };
        let uuid = to_uuid(raw_uuid);
        if id_str.is_empty() || id_str.eq_ignore_ascii_case(NO_TAG_SENTINEL) {
            return match backend.storage.clear_selected_tag(uuid, None) {
                Ok(_) => status::OK,
                Err(_) => status::ERROR,
            };
        }
        let bundle = Arc::clone(&backend.bundle.read());
        let Some(tag) = bundle.get_tag(id_str) else {
            return status::NOT_FOUND;
        };
        match backend.storage.set_selected_tag(uuid, None, &tag.id, None) {
            Ok(_) => status::OK,
            Err(_) => status::ERROR,
        }
    })
}

extern "C" fn ffi_tag_count(out_count: *mut u32) -> Status {
    catch_status_logged("chattags.tag_count", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(backend) = current_backend() else {
            return status::NOT_FOUND;
        };
        let count = u32::try_from(backend.bundle.read().tags.len()).unwrap_or(u32::MAX);
        // SAFETY: checked non-null; caller guarantees valid aligned pointer.
        unsafe { write_out(out_count, count) }
    })
}
