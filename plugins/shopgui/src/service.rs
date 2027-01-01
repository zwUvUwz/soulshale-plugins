//! Versioned `#[repr(C)]` C-ABI service `shopgui.v1` published via `abi_support::service`.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, status};

use crate::config::ShopBundle;

/// Registered service name for `shopgui`.
pub const SERVICE_SHOPGUI_V1: &str = "shopgui.v1";

/// Version of the `shopgui.v1` C-ABI service table.
pub const SERVICE_VERSION: u32 = 1;

/// Static `#[repr(C)]` vtable exposed as `shopgui.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct ShopGuiServiceV1 {
    /// Header placed at offset 0 for version/size validation.
    pub header: ServiceHeader,
    /// Writes the number of loaded shop sections into `out_count`.
    pub section_count: extern "C" fn(out_count: *mut u32) -> Status,
    /// Writes the total number of loaded shop items into `out_count`.
    pub item_count: extern "C" fn(out_count: *mut u32) -> Status,
    /// Writes the best sell price for `material` (or `-1.0` if unsellable) into `out_price`.
    pub get_sell_price: extern "C" fn(material: Str, out_price: *mut f64) -> Status,
}

// SAFETY: `ShopGuiServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and only
// exposes ABI-safe `extern "C"` function pointers.
unsafe impl ServiceTable for ShopGuiServiceV1 {
    const NAME: &'static str = SERVICE_SHOPGUI_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

static GLOBAL_BUNDLE: OnceLock<RwLock<Option<Arc<ShopBundle>>>> = OnceLock::new();

/// Installs or inspired by the global bundle backing `shopgui.v1`.
pub fn set_global_bundle(bundle: Arc<ShopBundle>) {
    if let Some(cell) = GLOBAL_BUNDLE.get() {
        *cell.write() = Some(bundle);
    } else {
        let _ = GLOBAL_BUNDLE.set(RwLock::new(Some(bundle)));
    }
}

/// Clears the global bundle on plugin disable.
pub fn clear_global_bundle() {
    if let Some(cell) = GLOBAL_BUNDLE.get() {
        *cell.write() = None;
    }
}

fn current_bundle() -> Option<Arc<ShopBundle>> {
    GLOBAL_BUNDLE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static service table registered under `"shopgui.v1"`.
pub static SHOPGUI_SERVICE_V1: ShopGuiServiceV1 = ShopGuiServiceV1 {
    header: ServiceHeader::for_table::<ShopGuiServiceV1>(SERVICE_VERSION),
    section_count: ffi_section_count,
    item_count: ffi_item_count,
    get_sell_price: ffi_get_sell_price,
};

/// Registers `shopgui.v1` with the host service registry.
pub fn provide() -> soulshale_plugin::Result<()> {
    service::provide(&SHOPGUI_SERVICE_V1)
}

/// Withdraws `shopgui.v1` from the host service registry.
pub fn withdraw() -> soulshale_plugin::Result<()> {
    service::withdraw::<ShopGuiServiceV1>()
}

extern "C" fn ffi_section_count(out_count: *mut u32) -> Status {
    catch_status_logged("shopgui.section_count", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(bundle) = current_bundle() else {
            return status::NOT_FOUND;
        };
        // SAFETY: Null check performed above.
        unsafe { write_out(out_count, bundle.sections.len() as u32) };
        status::OK
    })
}

extern "C" fn ffi_item_count(out_count: *mut u32) -> Status {
    catch_status_logged("shopgui.item_count", || {
        if out_count.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(bundle) = current_bundle() else {
            return status::NOT_FOUND;
        };
        // SAFETY: Null check performed above.
        unsafe { write_out(out_count, bundle.total_items as u32) };
        status::OK
    })
}

extern "C" fn ffi_get_sell_price(material: Str, out_price: *mut f64) -> Status {
    catch_status_logged("shopgui.get_sell_price", || {
        if out_price.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(bundle) = current_bundle() else {
            return status::NOT_FOUND;
        };
        // SAFETY: `material` comes from an ABI caller using Soulshale's `Str` contract.
        let Ok(mat) = (unsafe { read_str(material) }) else {
            return status::INVALID_ARGUMENT;
        };
        let price = bundle
            .best_sell_item(mat)
            .map_or(-1.0, |(_, item)| item.sell_price);
        // SAFETY: Null check performed above.
        unsafe { write_out(out_price, price) };
        status::OK
    })
}
