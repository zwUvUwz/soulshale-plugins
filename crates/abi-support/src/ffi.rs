//! Safe C-ABI boundary helpers.
//!
//! All callbacks exported to other plugins or the host should wrap their bodies with
//! [`catch_status`] or [`catch_result`] so panics never unwind across the C-ABI boundary.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use soulshale_plugin::abi::{Status, Str, StrBuf, Uuid, log_level, status};

/// Runs `f` and converts any panic into [`status::PANICKED`].
#[inline]
pub fn catch_status(f: impl FnOnce() -> Status) -> Status {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(status::PANICKED)
}

/// Runs `f` returning `Result<(), Status>`, converting panics into [`status::PANICKED`].
#[inline]
pub fn catch_result(f: impl FnOnce() -> Result<(), Status>) -> Status {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => status::OK,
        Ok(Err(code)) => code,
        Err(_) => status::PANICKED,
    }
}

/// Runs `f`, logs panics under `scope` via the plugin host logger, and returns
/// [`status::PANICKED`].
pub fn catch_status_logged(scope: &str, f: impl FnOnce() -> Status) -> Status {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(code) => code,
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_owned()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_owned()
            };
            soulshale_plugin::raw::log(
                log_level::ERROR,
                &format!("panic contained at FFI boundary [{scope}]: {msg}"),
            );
            status::PANICKED
        }
    }
}

/// Safely borrows a UTF-8 [`Str`] passed across the C-ABI boundary.
///
/// Returns `Ok("")` when `len == 0` (even if `ptr` is null or dangling).
/// Returns [`status::INVALID_ARGUMENT`] when `len > 0` with a null pointer or invalid UTF-8.
///
/// # Safety
///
/// If `s.len > 0` and `!s.ptr.is_null()`, `s.ptr` must be valid for reads of `s.len` bytes for
/// the duration of `'a`.
pub unsafe fn read_str<'a>(s: Str) -> Result<&'a str, Status> {
    if s.len == 0 {
        return Ok("");
    }
    if s.ptr.is_null() {
        return Err(status::INVALID_ARGUMENT);
    }
    // SAFETY: Caller guarantees `s.ptr` is valid for `s.len` bytes when non-null and non-empty.
    let bytes = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
    std::str::from_utf8(bytes).map_err(|_| status::INVALID_ARGUMENT)
}

/// Safely borrows an optional UTF-8 [`Str`] passed across the C-ABI boundary.
///
/// Returns `Ok(None)` when `ptr` is null or `len == 0`.
///
/// # Safety
///
/// If `s.len > 0` and `!s.ptr.is_null()`, `s.ptr` must be valid for reads of `s.len` bytes for
/// the duration of `'a`.
pub unsafe fn read_opt_str<'a>(s: Str) -> Result<Option<&'a str>, Status> {
    if s.ptr.is_null() || s.len == 0 {
        return Ok(None);
    }
    // SAFETY: Forwarded with the same precondition.
    unsafe { read_str(s) }.map(Some)
}

/// Writes `value` into a caller-supplied [`StrBuf`].
///
/// - Returns [`status::INVALID_ARGUMENT`] if `out` is null, or if `value` is non-empty and
///   `out.cap > 0` while `out.ptr` is null.
/// - Always sets `out.len = value.len()`.
/// - If `value.len() > out.cap`, writes nothing and returns [`status::BUFFER_TOO_SMALL`].
/// - Otherwise copies the bytes and returns [`status::OK`].
///
/// # Safety
///
/// If `out` is non-null, it must be valid for writes of `StrBuf`. If `out.cap > 0` and
/// `out.ptr` is non-null, `out.ptr` must be valid for writes of `out.cap` bytes.
pub unsafe fn write_str_buf(value: &str, out: *mut StrBuf) -> Status {
    if out.is_null() {
        return status::INVALID_ARGUMENT;
    }
    // SAFETY: Checked non-null; caller guarantees valid `StrBuf` pointer.
    let buf = unsafe { &mut *out };
    let bytes = value.as_bytes();
    buf.len = bytes.len();
    if bytes.is_empty() {
        return status::OK;
    }
    if bytes.len() > buf.cap {
        return status::BUFFER_TOO_SMALL;
    }
    if buf.ptr.is_null() {
        return status::INVALID_ARGUMENT;
    }
    // SAFETY: `buf.ptr` is non-null, `bytes.len() <= buf.cap`, and caller guarantees valid buffer.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), buf.ptr, bytes.len()) };
    status::OK
}

/// Writes `value` into a non-null output pointer, returning [`status::INVALID_ARGUMENT`] if null.
///
/// # Safety
///
/// If `out` is non-null, it must be properly aligned and valid for writes of `T`.
pub unsafe fn write_out<T: Copy>(out: *mut T, value: T) -> Status {
    if out.is_null() {
        return status::INVALID_ARGUMENT;
    }
    // SAFETY: Checked non-null; caller guarantees alignment and write validity.
    unsafe { ptr::write(out, value) };
    status::OK
}

/// Converts a big-endian 16-byte UUID array to a Soulshale ABI [`Uuid`].
#[inline]
pub fn uuid_from_bytes(bytes: [u8; 16]) -> Uuid {
    let mut hi = [0u8; 8];
    let mut lo = [0u8; 8];
    hi.copy_from_slice(&bytes[0..8]);
    lo.copy_from_slice(&bytes[8..16]);
    Uuid {
        hi: u64::from_be_bytes(hi),
        lo: u64::from_be_bytes(lo),
    }
}

/// Converts a Soulshale ABI [`Uuid`] to a big-endian 16-byte array.
#[inline]
pub fn uuid_to_bytes(uuid: Uuid) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[0..8].copy_from_slice(&uuid.hi.to_be_bytes());
    out[8..16].copy_from_slice(&uuid.lo.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catch_status_contains_panics_and_passes_codes() {
        assert_eq!(catch_status(|| status::OK), status::OK);
        assert_eq!(catch_status(|| status::DENIED), status::DENIED);
        assert_eq!(catch_status(|| panic!("boom")), status::PANICKED);
    }

    #[test]
    fn catch_result_maps_ok_err_and_panic() {
        assert_eq!(catch_result(|| Ok(())), status::OK);
        assert_eq!(catch_result(|| Err(status::NOT_FOUND)), status::NOT_FOUND);
        assert_eq!(catch_result(|| panic!("boom")), status::PANICKED);
    }

    #[test]
    fn read_str_handles_valid_empty_null_and_invalid_utf8() {
        let valid = Str::new("hello");
        // SAFETY: `valid` borrows a static string literal.
        assert_eq!(unsafe { read_str(valid) }, Ok("hello"));

        let empty_null = Str {
            ptr: ptr::null(),
            len: 0,
        };
        // SAFETY: `len == 0` never dereferences `ptr`.
        assert_eq!(unsafe { read_str(empty_null) }, Ok(""));
        // SAFETY: `len == 0` never dereferences `ptr`.
        assert_eq!(unsafe { read_opt_str(empty_null) }, Ok(None));
        // SAFETY: `valid` borrows a static string literal.
        assert_eq!(unsafe { read_opt_str(valid) }, Ok(Some("hello")));

        let bad_null = Str {
            ptr: ptr::null(),
            len: 4,
        };
        // SAFETY: `read_str` rejects null with `len > 0` before dereferencing.
        assert_eq!(unsafe { read_str(bad_null) }, Err(status::INVALID_ARGUMENT));

        let bad_utf8_bytes = [0xffu8, 0xfe, 0xfd];
        let bad_utf8 = Str {
            ptr: bad_utf8_bytes.as_ptr(),
            len: bad_utf8_bytes.len(),
        };
        // SAFETY: `bad_utf8_bytes` is alive for the call.
        assert_eq!(unsafe { read_str(bad_utf8) }, Err(status::INVALID_ARGUMENT));
    }

    #[test]
    fn write_str_buf_copies_reports_needed_len_and_checks_null() {
        // SAFETY: `ptr::null_mut()` is explicitly checked and rejected by `write_str_buf`.
        let status_null = unsafe { write_str_buf("hi", ptr::null_mut()) };
        assert_eq!(status_null, status::INVALID_ARGUMENT);

        let mut small = [0u8; 2];
        let mut buf = StrBuf {
            ptr: small.as_mut_ptr(),
            cap: small.len(),
            len: 0,
        };
        // SAFETY: `buf` points to valid `small` array.
        assert_eq!(unsafe { write_str_buf("hello", &raw mut buf) }, status::BUFFER_TOO_SMALL);
        assert_eq!(buf.len, 5);

        let mut exact = [0u8; 5];
        let mut buf = StrBuf {
            ptr: exact.as_mut_ptr(),
            cap: exact.len(),
            len: 0,
        };
        // SAFETY: `buf` points to valid `exact` array.
        assert_eq!(unsafe { write_str_buf("hello", &raw mut buf) }, status::OK);
        assert_eq!(buf.len, 5);
        assert_eq!(&exact, b"hello");

        let mut empty_buf = StrBuf {
            ptr: ptr::null_mut(),
            cap: 0,
            len: 99,
        };
        // SAFETY: empty write does not touch `ptr`.
        assert_eq!(unsafe { write_str_buf("", &raw mut empty_buf) }, status::OK);
        assert_eq!(empty_buf.len, 0);
    }

    #[test]
    fn write_out_checks_null_and_writes() {
        // SAFETY: `ptr::null_mut()` is explicitly checked and rejected by `write_out`.
        let status_null = unsafe { write_out(ptr::null_mut::<u32>(), 42) };
        assert_eq!(status_null, status::INVALID_ARGUMENT);
        let mut slot = 0u32;
        // SAFETY: `slot` is valid and aligned.
        assert_eq!(unsafe { write_out(&raw mut slot, 42) }, status::OK);
        assert_eq!(slot, 42);
    }

    #[test]
    fn uuid_byte_roundtrip() {
        let raw = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54,
            0x32, 0x10,
        ];
        let abi_uuid = uuid_from_bytes(raw);
        assert_eq!(abi_uuid.hi, 0x0123_4567_89ab_cdef);
        assert_eq!(abi_uuid.lo, 0xfedc_ba98_7654_3210);
        assert_eq!(uuid_to_bytes(abi_uuid), raw);
    }
}
