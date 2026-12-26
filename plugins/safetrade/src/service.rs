//! Versioned `safetrade.v1` C-ABI service table exported via `abi_support::service::provide`.

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, Uuid, status};

use crate::engine::TradeEngine;

/// Service name registered in Soulshale's lifecycle registry.
pub const SERVICE_SAFETRADE_V1: &str = "safetrade.v1";
/// Contract version for `safetrade.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// `#[repr(C)]` service table exposed under `"safetrade.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct SafeTradeServiceV1 {
    /// Leading header at offset 0 for version and size validation.
    pub header: ServiceHeader,
    /// Writes `1` into `out_trading` if `player` is currently in an active trade, else `0`.
    pub is_trading: extern "C" fn(player: Uuid, out_trading: *mut Bool) -> Status,
    /// Writes the number of active trade sessions into `out_count`.
    pub active_trades: extern "C" fn(out_count: *mut u32) -> Status,
}

// SAFETY: `SafeTradeServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and exposes
// only ABI-safe header fields and `extern "C"` function pointers.
unsafe impl ServiceTable for SafeTradeServiceV1 {
    const NAME: &'static str = SERVICE_SAFETRADE_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Static service table published under `"safetrade.v1"`.
pub static SAFETRADE_SERVICE_V1: SafeTradeServiceV1 = SafeTradeServiceV1 {
    header: ServiceHeader::for_table::<SafeTradeServiceV1>(SERVICE_VERSION),
    is_trading: ffi_is_trading,
    active_trades: ffi_active_trades,
};

static GLOBAL_ENGINE: OnceLock<RwLock<Option<Arc<TradeEngine>>>> = OnceLock::new();

/// Binds the live [`TradeEngine`] for C-ABI callbacks.
pub fn set_global_engine(engine: Arc<TradeEngine>) {
    if let Some(cell) = GLOBAL_ENGINE.get() {
        *cell.write() = Some(engine);
    } else {
        let _ = GLOBAL_ENGINE.set(RwLock::new(Some(engine)));
    }
}

/// Clears the global engine reference on plugin disable.
pub fn clear_global_engine() {
    if let Some(cell) = GLOBAL_ENGINE.get() {
        *cell.write() = None;
    }
}

fn current_engine() -> Option<Arc<TradeEngine>> {
    GLOBAL_ENGINE
        .get()
        .and_then(|c| c.read().as_ref().map(Arc::clone))
}

/// Registers `safetrade.v1` with the host service registry.
pub fn register(engine: Arc<TradeEngine>) {
    set_global_engine(engine);
    if let Err(e) = service::provide(&SAFETRADE_SERVICE_V1) {
        soulshale_plugin::warn!("safetrade: failed to provide safetrade.v1: {e}");
    }
}

/// Withdraws `safetrade.v1` on plugin disable.
pub fn withdraw() {
    let _ = service::withdraw::<SafeTradeServiceV1>();
    clear_global_engine();
}

extern "C" fn ffi_is_trading(player: Uuid, out_trading: *mut Bool) -> Status {
    catch_status_logged("safetrade.is_trading", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        let trading = Bool::from(engine.is_trading(player));
        // SAFETY: `write_out` checks for null before writing.
        unsafe { write_out(out_trading, trading) }
    })
}

extern "C" fn ffi_active_trades(out_count: *mut u32) -> Status {
    catch_status_logged("safetrade.active_trades", || {
        let Some(engine) = current_engine() else {
            return status::DISABLED;
        };
        let count = u32::try_from(engine.active_trades()).unwrap_or(u32::MAX);
        // SAFETY: `write_out` checks for null before writing.
        unsafe { write_out(out_count, count) }
    })
}
