//! Optional `nieko.v1` bridge for `:glyph:` rendering in GUIs/titles and compatibility checks.

use abi_support::service::{ServiceHeader, find_named};
use soulshale_plugin::abi::{Status, Str, StrBuf, status};

/// Prefix-compatible layout for `nieko.v1` (`plugins/nieko/src/service.rs`).
#[repr(C)]
#[derive(Debug)]
pub struct NiekoServiceV1 {
    pub header: ServiceHeader,
    pub lookup_asset_name: unsafe extern "C" fn(id: Str, out: *mut StrBuf) -> Status,
    pub lookup_asset_material: unsafe extern "C" fn(id: Str, out: *mut StrBuf) -> Status,
    pub resolve_glyph: unsafe extern "C" fn(name: Str, out: *mut StrBuf) -> Status,
    pub replace_glyphs: unsafe extern "C" fn(input: Str, out: *mut StrBuf) -> Status,
}

/// Returns `true` when `nieko.v1` is registered and compatible.
pub fn is_available() -> bool {
    // SAFETY: Matches prefix of `plugins/nieko/src/service.rs::NiekoServiceV1` v1 layout.
    unsafe { find_named::<NiekoServiceV1>("nieko.v1", 1) }
        .ok()
        .flatten()
        .is_some()
}

/// Replaces `:glyph:` tokens via `nieko.v1::replace_glyphs` when available, otherwise returns input.
pub fn replace_glyphs(input: &str, enabled: bool) -> String {
    if !enabled || !input.contains(':') {
        return input.to_owned();
    }
    // SAFETY: Prefix-compatible `NiekoServiceV1` v1 table verified by header size & version.
    let Ok(Some(svc)) = (unsafe { find_named::<NiekoServiceV1>("nieko.v1", 1) }) else {
        return input.to_owned();
    };
    let mut buf = vec![0u8; (input.len() * 2).max(256)];
    let mut out = StrBuf {
        ptr: buf.as_mut_ptr(),
        cap: buf.len(),
        len: 0,
    };
    // SAFETY: `input` and `buf` live for the duration of the FFI call.
    let st = unsafe { (svc.replace_glyphs)(Str::new(input), &raw mut out) };
    if st == status::OK && out.len <= buf.len() {
        std::str::from_utf8(&buf[..out.len])
            .map(str::to_owned)
            .unwrap_or_else(|_| input.to_owned())
    } else {
        input.to_owned()
    }
}
