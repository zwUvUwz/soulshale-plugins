//! Shared contract crate and utility helpers for `corelib` (`CMILib` 1:1 replacement) consumers.
//!
//! [`CorelibServiceV1`] keeps [`ServiceHeader`] at offset 0 and uses append-only `extern "C"`
//! function pointers so separate 1:1 Rust plugins can call color formatting, locale lookup,
//! world display names, item localization, and exploit sanitization across DLL boundaries.

pub mod color;
pub mod format;
pub mod gui;

use abi_support::service::{SERVICE_CORELIB_V1, ServiceHeader, ServiceTable};
use soulshale_plugin::abi::{Bool, Status, Str, StrBuf, Uuid, status};
use soulshale_plugin::{Error, ErrorCode, Result};

/// Service registry name for `corelib` v1.
pub const SERVICE_NAME: &str = SERVICE_CORELIB_V1;
/// Service contract version for `corelib` v1.
pub const SERVICE_VERSION: u32 = 1;

/// `#[repr(C)]` vtable exposed by `corelib` via `soulshale.lifecycle::provide_service`.
#[repr(C)]
#[derive(Debug)]
pub struct CorelibServiceV1 {
    /// Must remain at offset 0 for ABI version/size validation.
    pub header: ServiceHeader,
    /// Colorizes input with `CMILib` formats into legacy `§`-coded text.
    pub colorize_legacy: extern "C" fn(input: Str, out: *mut StrBuf) -> Status,
    /// Colorizes input with `CMILib` formats (incl. hover/click raw tags) into JSON component text.
    pub colorize_json: extern "C" fn(input: Str, out: *mut StrBuf) -> Status,
    /// Colorizes input with `CMILib` formats into Adventure MiniMessage markup.
    pub colorize_minimessage: extern "C" fn(input: Str, out: *mut StrBuf) -> Status,
    /// Strips all legacy/hex/gradient/global/MiniMessage/raw formatting from input.
    pub strip_color: extern "C" fn(input: Str, out: *mut StrBuf) -> Status,
    /// Resolves a flattened locale key (e.g., `info.NoPermission`) with `!prefix!` expanded.
    pub locale_get: extern "C" fn(key: Str, out: *mut StrBuf) -> Status,
    /// Resolves a world UUID to its display name from `Saves/worldNames.yml`.
    pub world_name: extern "C" fn(world_uuid: Uuid, out: *mut StrBuf) -> Status,
    /// Resolves a material/enchantment/potion/entity key to its localized name.
    pub item_name: extern "C" fn(material_key: Str, out: *mut StrBuf) -> Status,
    /// Checks whether an item name/lore contains blocked placeholders (e.g. `%checkitem_...%`).
    pub exploit_check_item: extern "C" fn(input: Str, blocked: *mut Bool) -> Status,
    /// Sanitizes blocked placeholders out of an item name/lore string.
    pub exploit_sanitize_item: extern "C" fn(input: Str, out: *mut StrBuf) -> Status,
    /// Formats a duration in seconds according to the active locale (`long != 0` for full words).
    pub format_duration: extern "C" fn(seconds: u64, long: Bool, out: *mut StrBuf) -> Status,
    /// Formats a numeric value (`decimals < 0` for compact `1.2K`/`3.4M`).
    pub format_number: extern "C" fn(value: f64, decimals: i32, out: *mut StrBuf) -> Status,
}

// SAFETY: `CorelibServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains only
// ABI-safe header data and `extern "C"` function pointers.
unsafe impl ServiceTable for CorelibServiceV1 {
    const NAME: &'static str = SERVICE_NAME;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Maximum allocation size permitted when retrying a `BUFFER_TOO_SMALL` FFI string call.
const MAX_FFI_STR_BYTES: usize = 1024 * 1024;

/// Calls a two-pass `StrBuf`-returning FFI function and returns a UTF-8 `String`.
fn call_str_fn(mut call: impl FnMut(*mut StrBuf) -> Status) -> Result<String> {
    let mut stack = [0u8; 256];
    let mut buf = StrBuf {
        ptr: stack.as_mut_ptr(),
        cap: stack.len(),
        len: 0,
    };
    let st = call(&raw mut buf);
    if st == status::OK {
        let len = buf.len.min(stack.len());
        return std::str::from_utf8(&stack[..len])
            .map(str::to_owned)
            .map_err(|e| Error::new(ErrorCode::InvalidArgument, format!("invalid utf-8: {e}")));
    }
    if st != status::BUFFER_TOO_SMALL {
        return Err(status_to_error(st, "corelib service call failed"));
    }
    let needed = buf.len;
    if needed > MAX_FFI_STR_BYTES {
        return Err(Error::new(
            ErrorCode::Limit,
            format!("corelib service string exceeded cap ({needed} > {MAX_FFI_STR_BYTES})"),
        ));
    }
    let mut heap = vec![0u8; needed];
    let mut heap_buf = StrBuf {
        ptr: heap.as_mut_ptr(),
        cap: heap.len(),
        len: 0,
    };
    let st2 = call(&raw mut heap_buf);
    if st2 != status::OK {
        return Err(status_to_error(st2, "corelib service call retry failed"));
    }
    heap.truncate(heap_buf.len.min(heap.len()));
    String::from_utf8(heap)
        .map_err(|e| Error::new(ErrorCode::InvalidArgument, format!("invalid utf-8: {e}")))
}

fn status_to_error(code: Status, msg: &str) -> Error {
    let ec = match code {
        status::BUFFER_TOO_SMALL => ErrorCode::Limit,
        other => ErrorCode::from_status(other),
    };
    Error::new(ec, format!("{msg} (status={code})"))
}

impl CorelibServiceV1 {
    /// Renders `input` into a legacy `§`-coded string using `corelib`'s active `ColorOptions`.
    pub fn colorize_legacy_str(&self, input: &str) -> Result<String> {
        call_str_fn(|out| (self.colorize_legacy)(Str::new(input), out))
    }

    /// Renders `input` into a Vanilla JSON text component using `corelib`'s active `ColorOptions`.
    pub fn colorize_json_str(&self, input: &str) -> Result<String> {
        call_str_fn(|out| (self.colorize_json)(Str::new(input), out))
    }

    /// Renders `input` into MiniMessage markup using `corelib`'s active `ColorOptions`.
    pub fn colorize_minimessage_str(&self, input: &str) -> Result<String> {
        call_str_fn(|out| (self.colorize_minimessage)(Str::new(input), out))
    }

    /// Strips all color/formatting codes and tags from `input`.
    pub fn strip_color_str(&self, input: &str) -> Result<String> {
        call_str_fn(|out| (self.strip_color)(Str::new(input), out))
    }

    /// Fetches a localized message string by dotted key (e.g. `info.NoPermission`).
    pub fn locale_get_str(&self, key: &str) -> Result<String> {
        call_str_fn(|out| (self.locale_get)(Str::new(key), out))
    }

    /// Resolves a world UUID to its display name from `worldNames.yml`.
    pub fn world_name_str(&self, world_uuid: Uuid) -> Result<String> {
        call_str_fn(|out| (self.world_name)(world_uuid, out))
    }

    /// Resolves a material/enchantment/potion/entity key to its localized name.
    pub fn item_name_str(&self, material_key: &str) -> Result<String> {
        call_str_fn(|out| (self.item_name)(Str::new(material_key), out))
    }

    /// Checks whether `input` contains a blocked item placeholder.
    pub fn is_item_exploit(&self, input: &str) -> Result<bool> {
        let mut blocked: Bool = 0;
        let st = (self.exploit_check_item)(Str::new(input), &raw mut blocked);
        if st != status::OK {
            return Err(status_to_error(st, "exploit_check_item failed"));
        }
        Ok(blocked != 0)
    }

    /// Sanitizes blocked placeholders from `input`.
    pub fn sanitize_item_str(&self, input: &str) -> Result<String> {
        call_str_fn(|out| (self.exploit_sanitize_item)(Str::new(input), out))
    }

    /// Formats a duration in seconds using `corelib`'s active locale.
    pub fn format_duration_str(&self, seconds: u64, long: bool) -> Result<String> {
        call_str_fn(|out| (self.format_duration)(seconds, Bool::from(long), out))
    }

    /// Formats a number (`decimals < 0` for compact `1.2K`/`3.4M`).
    pub fn format_number_str(&self, value: f64, decimals: i32) -> Result<String> {
        call_str_fn(|out| (self.format_number)(value, decimals, out))
    }
}

/// Looks up the active `corelib` v1 service table, if loaded.
pub fn find_corelib() -> Result<Option<&'static CorelibServiceV1>> {
    abi_support::service::find::<CorelibServiceV1>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn corelib_header_is_at_offset_zero() {
        assert_eq!(offset_of!(CorelibServiceV1, header), 0);
        assert!(size_of::<CorelibServiceV1>() > size_of::<ServiceHeader>());
        assert_eq!(CorelibServiceV1::NAME, "corelib.v1");
        assert_eq!(CorelibServiceV1::VERSION, 1);
    }
}
