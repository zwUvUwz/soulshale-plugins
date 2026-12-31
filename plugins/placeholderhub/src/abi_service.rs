//! Versioned C-ABI service table `placeholderhub.v1` registered via `soulshale.lifecycle`.
//!
//! Enables other native Rust plugins to:
//! - resolve standard `%id_params%`, `{id_params}`, and relational `%rel_id_params%` placeholders
//! - dynamically register / unregister native expansions at runtime

use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

use abi_support::ffi::{
    catch_status_logged, read_opt_str, read_str, uuid_to_bytes, write_str_buf,
};
use abi_support::service::{SERVICE_PLACEHOLDERHUB_V1, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Status, Str, StrBuf, Uuid as AbiUuid, status};
use uuid::Uuid;

use crate::config::HubConfig;
use crate::parser;
use crate::registry::{Expansion, ExpansionRegistry, ResolveEnv};

/// C-ABI callback invoked to resolve a single dynamic expansion placeholder.
pub type ExternalResolveFn = unsafe extern "C" fn(
    user: *mut c_void,
    player: *const AbiUuid,
    params: Str,
    out: *mut StrBuf,
) -> Status;

/// C-ABI callback invoked to resolve a relational two-player placeholder.
pub type ExternalRelationalFn = unsafe extern "C" fn(
    user: *mut c_void,
    one: *const AbiUuid,
    two: *const AbiUuid,
    params: Str,
    out: *mut StrBuf,
) -> Status;

/// C-ABI destructor for an external expansion's `user` pointer.
pub type ExternalDropFn = unsafe extern "C" fn(user: *mut c_void);

/// Versioned `#[repr(C)]` vtable exposed as `"placeholderhub.v1"`.
#[repr(C)]
#[derive(Debug)]
pub struct PlaceholderHubServiceV1 {
    pub header: ServiceHeader,
    pub resolve: unsafe extern "C" fn(
        player: *const AbiUuid,
        text: Str,
        flags: u32,
        out: *mut StrBuf,
    ) -> Status,
    pub resolve_relational: unsafe extern "C" fn(
        one: *const AbiUuid,
        two: *const AbiUuid,
        text: Str,
        out: *mut StrBuf,
    ) -> Status,
    pub register_expansion: unsafe extern "C" fn(
        id: Str,
        author: Str,
        version: Str,
        user: *mut c_void,
        resolve_fn: ExternalResolveFn,
        rel_fn: Option<ExternalRelationalFn>,
        drop_fn: Option<ExternalDropFn>,
    ) -> Status,
    pub unregister_expansion: unsafe extern "C" fn(id: Str) -> Status,
    pub has_expansion: unsafe extern "C" fn(id: Str) -> u32,
    pub expansion_count: unsafe extern "C" fn() -> u32,
}

// SAFETY: `PlaceholderHubServiceV1` is `#[repr(C)]`, starts with `ServiceHeader` at offset 0,
// initializes `header` via `ServiceHeader::for_table::<Self>(1)`, and contains only plain data
// and `extern "C"` fn pointers.
unsafe impl ServiceTable for PlaceholderHubServiceV1 {
    const NAME: &'static str = SERVICE_PLACEHOLDERHUB_V1;
    const VERSION: u32 = 1;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Shared runtime handle accessed by the static C-ABI vtable functions.
pub struct ServiceRuntime {
    pub registry: Arc<ExpansionRegistry>,
    pub env: Arc<dyn ResolveEnv>,
    pub config: Arc<RwLock<HubConfig>>,
}

impl std::fmt::Debug for ServiceRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceRuntime")
            .field("registry", &self.registry)
            .finish_non_exhaustive()
    }
}

static RUNTIME: OnceLock<Arc<ServiceRuntime>> = OnceLock::new();

/// Installs the runtime backing `placeholderhub.v1` before calling `provide_service`.
pub fn init_runtime(runtime: Arc<ServiceRuntime>) {
    let _ = RUNTIME.set(runtime);
}

fn abi_uuid_opt(ptr: *const AbiUuid) -> Option<Uuid> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees non-null `ptr` points to a readable `AbiUuid` for the call.
    let raw = unsafe { *ptr };
    Some(Uuid::from_bytes(uuid_to_bytes(raw)))
}

fn to_abi_uuid(u: Uuid) -> AbiUuid {
    abi_support::ffi::uuid_from_bytes(*u.as_bytes())
}

struct DynamicExpansion {
    user: *mut c_void,
    resolve_fn: ExternalResolveFn,
    rel_fn: Option<ExternalRelationalFn>,
    drop_fn: Option<ExternalDropFn>,
}

// SAFETY: External providers registering on `placeholderhub.v1` are required to be thread-safe
// (same contract as `soulshale.services::PlaceholderSpec`).
unsafe impl Send for DynamicExpansion {}
// SAFETY: Same as above.
unsafe impl Sync for DynamicExpansion {}

impl Drop for DynamicExpansion {
    fn drop(&mut self) {
        if let Some(drop_fn) = self.drop_fn {
            let _ = catch_status_logged("placeholderhub.v1::dynamic_drop", || {
                // SAFETY: `drop_fn` matches the registered `user` pointer and runs once on drop.
                unsafe { drop_fn(self.user) };
                status::OK
            });
        }
    }
}

impl DynamicExpansion {
    fn call_str(
        f: impl FnOnce(*mut StrBuf) -> Status + Clone,
    ) -> Option<String> {
        let mut buf = vec![0u8; 128];
        for _ in 0..3 {
            let mut sb = StrBuf {
                ptr: buf.as_mut_ptr(),
                cap: buf.len(),
                len: 0,
            };
            let st = f.clone()(&raw mut sb);
            if st == status::OK {
                let slice = &buf[..sb.len.min(buf.len())];
                return std::str::from_utf8(slice).ok().map(str::to_owned);
            }
            if st == status::BUFFER_TOO_SMALL && sb.len <= 64 * 1024 {
                buf.resize(sb.len, 0);
                continue;
            }
            return None;
        }
        None
    }
}

impl Expansion for DynamicExpansion {
    fn id(&self) -> &'static str {
        "dynamic"
    }

    fn resolve(
        &self,
        _env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let abi_u = player.map(to_abi_uuid);
        let p_ptr = abi_u.as_ref().map_or(std::ptr::null(), |u| u as *const AbiUuid);
        let params_str = Str::new(params);
        let resolve_fn = self.resolve_fn;
        let user = self.user;
        let mut out_val = None;
        let _ = catch_status_logged("placeholderhub.v1::dynamic_resolve", || {
            out_val = Self::call_str(|sb| {
                // SAFETY: `user`, `p_ptr`, `params_str`, and `sb` are valid for the call.
                unsafe { resolve_fn(user, p_ptr, params_str, sb) }
            });
            status::OK
        });
        out_val
    }

    fn resolve_relational(
        &self,
        _env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        one: Option<Uuid>,
        two: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let rel_fn = self.rel_fn?;
        let u1 = one.map(to_abi_uuid);
        let u2 = two.map(to_abi_uuid);
        let p1 = u1.as_ref().map_or(std::ptr::null(), |u| u as *const AbiUuid);
        let p2 = u2.as_ref().map_or(std::ptr::null(), |u| u as *const AbiUuid);
        let params_str = Str::new(params);
        let user = self.user;
        let mut out_val = None;
        let _ = catch_status_logged("placeholderhub.v1::dynamic_rel", || {
            out_val = Self::call_str(|sb| {
                // SAFETY: `user`, `p1`, `p2`, `params_str`, and `sb` are valid for the call.
                unsafe { rel_fn(user, p1, p2, params_str, sb) }
            });
            status::OK
        });
        out_val
    }
}

unsafe extern "C" fn svc_resolve(
    player: *const AbiUuid,
    text: Str,
    flags: u32,
    out: *mut StrBuf,
) -> Status {
    catch_status_logged("placeholderhub.v1::resolve", || {
        let Some(rt) = RUNTIME.get() else {
            return status::UNSUPPORTED;
        };
        // SAFETY: Caller passes valid `Str` for the call duration.
        let input = match unsafe { read_str(text) } {
            Ok(s) => s,
            Err(e) => return e,
        };
        let player_uuid = abi_uuid_opt(player);
        let cfg = rt.config.read().clone();
        let resolved =
            parser::resolve_with_flags(&rt.registry, rt.env.as_ref(), &cfg, player_uuid, input, flags);
        // SAFETY: `write_str_buf` checks null and buffer bounds.
        unsafe { write_str_buf(&resolved, out) }
    })
}

unsafe extern "C" fn svc_resolve_relational(
    one: *const AbiUuid,
    two: *const AbiUuid,
    text: Str,
    out: *mut StrBuf,
) -> Status {
    catch_status_logged("placeholderhub.v1::resolve_relational", || {
        let Some(rt) = RUNTIME.get() else {
            return status::UNSUPPORTED;
        };
        // SAFETY: Caller passes valid `Str` for the call duration.
        let input = match unsafe { read_str(text) } {
            Ok(s) => s,
            Err(e) => return e,
        };
        let u1 = abi_uuid_opt(one);
        let u2 = abi_uuid_opt(two);
        let cfg = rt.config.read().clone();
        let resolved =
            parser::resolve_relational(&rt.registry, rt.env.as_ref(), &cfg, u1, u2, input);
        // SAFETY: `write_str_buf` checks null and buffer bounds.
        unsafe { write_str_buf(&resolved, out) }
    })
}

unsafe extern "C" fn svc_register_expansion(
    id: Str,
    author: Str,
    version: Str,
    user: *mut c_void,
    resolve_fn: ExternalResolveFn,
    rel_fn: Option<ExternalRelationalFn>,
    drop_fn: Option<ExternalDropFn>,
) -> Status {
    catch_status_logged("placeholderhub.v1::register_expansion", || {
        let Some(rt) = RUNTIME.get() else {
            return status::UNSUPPORTED;
        };
        // SAFETY: Caller passes valid UTF-8 `Str` slices for the duration of the call.
        let exp_id = match unsafe { read_str(id) } {
            Ok(s) if !s.is_empty() && s.len() <= 64 => s.to_ascii_lowercase(),
            _ => return status::INVALID_ARGUMENT,
        };
        if !exp_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: Caller passes optional valid UTF-8 `Str` slices.
        let exp_author = unsafe { read_opt_str(author) }
            .ok()
            .flatten()
            .unwrap_or("External")
            .to_owned();
        // SAFETY: Same as above.
        let exp_version = unsafe { read_opt_str(version) }
            .ok()
            .flatten()
            .unwrap_or("1.0.0")
            .to_owned();

        if let Some(existing) = rt.registry.info(&exp_id)
            && existing.builtin
        {
            return status::INVALID_ARGUMENT;
        }
        let wrapper = Arc::new(DynamicExpansion {
            user,
            resolve_fn,
            rel_fn,
            drop_fn,
        });
        rt.registry.register_dynamic(
            exp_id,
            exp_author,
            exp_version,
            "Dynamically registered native expansion".to_owned(),
            wrapper,
        );
        status::OK
    })
}

unsafe extern "C" fn svc_unregister_expansion(id: Str) -> Status {
    catch_status_logged("placeholderhub.v1::unregister_expansion", || {
        let Some(rt) = RUNTIME.get() else {
            return status::UNSUPPORTED;
        };
        // SAFETY: Caller passes valid `Str` for the duration of the call.
        let exp_id = match unsafe { read_str(id) } {
            Ok(s) if !s.is_empty() => s,
            _ => return status::INVALID_ARGUMENT,
        };
        if let Some(existing) = rt.registry.info(exp_id)
            && existing.builtin
        {
            return status::INVALID_ARGUMENT;
        }
        if rt.registry.unregister(exp_id) {
            status::OK
        } else {
            status::NOT_FOUND
        }
    })
}

unsafe extern "C" fn svc_has_expansion(id: Str) -> u32 {
    let mut found = 0u32;
    let _ = catch_status_logged("placeholderhub.v1::has_expansion", || {
        if let Some(rt) = RUNTIME.get() {
            // SAFETY: Caller passes valid `Str` for the duration of the call.
            if let Ok(exp_id) = unsafe { read_str(id) } {
                found = u32::from(rt.registry.has_enabled(exp_id));
            }
        }
        status::OK
    });
    found
}

unsafe extern "C" fn svc_expansion_count() -> u32 {
    let mut count = 0u32;
    let _ = catch_status_logged("placeholderhub.v1::expansion_count", || {
        if let Some(rt) = RUNTIME.get() {
            count = u32::try_from(rt.registry.enabled_count()).unwrap_or(u32::MAX);
        }
        status::OK
    });
    count
}

/// Static vtable instance provided via `abi_support::service::provide`.
pub static SERVICE_V1: PlaceholderHubServiceV1 = PlaceholderHubServiceV1 {
    header: ServiceHeader::for_table::<PlaceholderHubServiceV1>(1),
    resolve: svc_resolve,
    resolve_relational: svc_resolve_relational,
    register_expansion: svc_register_expansion,
    unregister_expansion: svc_unregister_expansion,
    has_expansion: svc_has_expansion,
    expansion_count: svc_expansion_count,
};

#[cfg(test)]
mod tests {
    use super::*;
    use abi_support::service::validate_table_header;

    #[test]
    fn service_v1_header_validates() {
        let ptr = (&raw const SERVICE_V1).cast::<c_void>();
        // SAFETY: `SERVICE_V1` is a valid static `PlaceholderHubServiceV1`.
        let validated = unsafe { validate_table_header::<PlaceholderHubServiceV1>(ptr, 1, 1) };
        assert!(validated.is_some());
    }
}
