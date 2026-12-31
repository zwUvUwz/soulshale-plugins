//! Versioned `#[repr(C)]` C-ABI service `nametagdisplay.v1` published via `abi_support::service`.
//!
//! Allows companion plugins such as `stealthfilter` (StealthGuard vanish) to cleanly hide/unhide
//! a player's text-display nametag and trigger immediate refreshes across DLL boundaries.
//! Every `extern "C"` callback is wrapped in [`abi_support::ffi::catch_status_logged`].

use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, write_out};
use abi_support::service::{self, ServiceHeader, ServiceTable};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, Uuid, status};
use soulshale_plugin::services::{self as host_services, ServicePriority};

use super::manager::NameTagManager;

/// Registered C-ABI service name for `nametagdisplay`.
pub const SERVICE_NAMETAGDISPLAY_V1: &str = "nametagdisplay.v1";

/// Contract version for `nametagdisplay.v1`.
pub const SERVICE_VERSION: u32 = 1;

/// Placeholder namespace registered by `nametagdisplay` (`%unt_*%`).
pub const PLACEHOLDER_NAMESPACE: &str = "unt";

/// `#[repr(C)]` vtable exposed as `nametagdisplay.v1`.
#[repr(C)]
#[derive(Debug)]
pub struct NameTagDisplayServiceV1 {
    /// Must remain at offset 0 for `abi_support::service` version & size validation.
    pub header: ServiceHeader,
    /// Hides (`hidden != 0`) or unhides (`hidden == 0`) a player's nametag (e.g. for vanish).
    pub set_hidden: extern "C" fn(player: Uuid, hidden: Bool) -> Status,
    /// Writes `1` if the player's nametag is currently hidden, `0` otherwise.
    pub is_hidden: extern "C" fn(player: Uuid, out_hidden: *mut Bool) -> Status,
    /// Schedules an immediate nametag refresh for one player.
    pub refresh_player: extern "C" fn(player: Uuid) -> Status,
    /// Schedules an immediate nametag refresh for all online players.
    pub refresh_all: extern "C" fn() -> Status,
    /// Sets whether a player sees their own nametag (per-player override).
    pub set_show_own: extern "C" fn(player: Uuid, show_own: Bool) -> Status,
    /// Reloads `settings.yml` from disk and marks all players for refresh.
    pub reload: extern "C" fn() -> Status,
}

// SAFETY: `NameTagDisplayServiceV1` is `#[repr(C)]` with `ServiceHeader` at offset 0 and contains
// only ABI-safe header fields and `extern "C"` function pointers.
unsafe impl ServiceTable for NameTagDisplayServiceV1 {
    const NAME: &'static str = SERVICE_NAMETAGDISPLAY_V1;
    const VERSION: u32 = SERVICE_VERSION;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

type ReloadHook = Arc<dyn Fn(bool) + Send + Sync>;

static GLOBAL_MANAGER: OnceLock<RwLock<Option<Arc<NameTagManager>>>> = OnceLock::new();
static GLOBAL_ON_RELOAD: OnceLock<RwLock<Option<ReloadHook>>> = OnceLock::new();

/// Binds (or clears with `None`) the manager backing [`NAMETAGDISPLAY_SERVICE_V1`].
pub fn bind_manager(manager: Option<Arc<NameTagManager>>) {
    if let Some(cell) = GLOBAL_MANAGER.get() {
        *cell.write() = manager;
    } else {
        let _ = GLOBAL_MANAGER.set(RwLock::new(manager));
    }
}

/// Registers a callback invoked when `nametagdisplay.v1::reload` reloads settings so
/// `TabEngine` updates its single scoreboard-team `Visibility::Never` override.
pub fn bind_on_reload(hook: Option<ReloadHook>) {
    if let Some(cell) = GLOBAL_ON_RELOAD.get() {
        *cell.write() = hook;
    } else {
        let _ = GLOBAL_ON_RELOAD.set(RwLock::new(hook));
    }
}

fn notify_reload(hide_vanilla: bool) {
    if let Some(hook) = GLOBAL_ON_RELOAD.get().and_then(|c| c.read().clone()) {
        hook(hide_vanilla);
    }
}

fn current_manager() -> Option<Arc<NameTagManager>> {
    GLOBAL_MANAGER
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

/// Static `#[repr(C)]` vtable published under `"nametagdisplay.v1"`.
pub static NAMETAGDISPLAY_SERVICE_V1: NameTagDisplayServiceV1 = NameTagDisplayServiceV1 {
    header: ServiceHeader::for_table::<NameTagDisplayServiceV1>(SERVICE_VERSION),
    set_hidden: ffi_set_hidden,
    is_hidden: ffi_is_hidden,
    refresh_player: ffi_refresh_player,
    refresh_all: ffi_refresh_all,
    set_show_own: ffi_set_show_own,
    reload: ffi_reload,
};

/// Registers `nametagdisplay.v1` and `%unt_*%` placeholders with the Soulshale host.
pub fn register_all(manager: Arc<NameTagManager>) {
    bind_manager(Some(Arc::clone(&manager)));
    if let Err(err) = service::provide(&NAMETAGDISPLAY_SERVICE_V1) {
        soulshale_plugin::warn!("nametagdisplay: failed to provide {SERVICE_NAMETAGDISPLAY_V1}: {err}");
    }
    for ns in ["nametag", PLACEHOLDER_NAMESPACE] {
        let mgr_ph = Arc::clone(&manager);
        if let Err(err) = host_services::register_placeholders(
            ns,
            ServicePriority::Normal,
            move |player, params| resolve_placeholder(&mgr_ph, player, params),
        ) {
            soulshale_plugin::warn!("tablistpro: failed to register %{ns}_*% placeholders: {err}");
        }
    }
}

/// Withdraws `nametagdisplay.v1` and `%nametag_*%` / `%unt_*%` placeholders on plugin disable.
pub fn withdraw_all() {
    for ns in ["nametag", PLACEHOLDER_NAMESPACE] {
        let _ = host_services::unregister_placeholders(ns);
    }
    let _ = service::withdraw::<NameTagDisplayServiceV1>();
    bind_on_reload(None);
    bind_manager(None);
}

/// Resolves `%unt_<params>%` placeholders (`hidden`, `profile`, `show_own`, `displays`).
#[must_use]
pub fn resolve_placeholder(
    manager: &NameTagManager,
    player: Option<Uuid>,
    params: &str,
) -> Option<String> {
    match params.to_ascii_lowercase().as_str() {
        "hidden" => {
            let p = player?;
            Some(if manager.is_hidden(p) { "true" } else { "false" }.to_owned())
        }
        "profile" | "tag" => {
            let p = player?;
            let snap = manager.owner_snapshot(p)?;
            Some(snap.selected_profile_id)
        }
        "show_own" | "showown" => {
            let p = player?;
            let cfg = manager.settings();
            let val = manager
                .owner_snapshot(p)
                .and_then(|s| s.show_own_override)
                .unwrap_or(cfg.visibility.show_own_nametag);
            Some(if val { "true" } else { "false" }.to_owned())
        }
        "displays" => Some(manager.stats().spawned_displays.to_string()),
        _ => None,
    }
}

extern "C" fn ffi_set_hidden(player: Uuid, hidden: Bool) -> Status {
    catch_status_logged("nametagdisplay.set_hidden", || {
        let Some(mgr) = current_manager() else {
            return status::NOT_FOUND;
        };
        mgr.set_hidden_api(player, hidden != 0);
        status::OK
    })
}

extern "C" fn ffi_is_hidden(player: Uuid, out_hidden: *mut Bool) -> Status {
    catch_status_logged("nametagdisplay.is_hidden", || {
        if out_hidden.is_null() {
            return status::INVALID_ARGUMENT;
        }
        let Some(mgr) = current_manager() else {
            return status::NOT_FOUND;
        };
        let hidden = mgr.is_hidden(player);
        // SAFETY: Checked non-null; caller guarantees valid aligned `out_hidden` pointer.
        unsafe { write_out(out_hidden, Bool::from(hidden)) }
    })
}

extern "C" fn ffi_refresh_player(player: Uuid) -> Status {
    catch_status_logged("nametagdisplay.refresh_player", || {
        let Some(mgr) = current_manager() else {
            return status::NOT_FOUND;
        };
        mgr.mark_refresh_player(player);
        status::OK
    })
}

extern "C" fn ffi_refresh_all() -> Status {
    catch_status_logged("nametagdisplay.refresh_all", || {
        let Some(mgr) = current_manager() else {
            return status::NOT_FOUND;
        };
        mgr.mark_refresh_all();
        status::OK
    })
}

extern "C" fn ffi_set_show_own(player: Uuid, show_own: Bool) -> Status {
    catch_status_logged("nametagdisplay.set_show_own", || {
        let Some(mgr) = current_manager() else {
            return status::NOT_FOUND;
        };
        mgr.set_show_own(player, show_own != 0);
        status::OK
    })
}

extern "C" fn ffi_reload() -> Status {
    catch_status_logged("nametagdisplay.reload", || {
        let Some(mgr) = current_manager() else {
            return status::NOT_FOUND;
        };
        let fresh = mgr.reload();
        notify_reload(fresh.behavior.disable_default_nametag && !fresh.name_tags.is_empty());
        status::OK
    })
}
