//! Runtime state and `CorelibServiceV1` C-ABI provider callbacks.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use abi_support::ffi::{catch_status_logged, read_str, uuid_to_bytes, write_out, write_str_buf};
use abi_support::service::ServiceHeader;
use corelib_api::color::{self, ColorOptions};
use corelib_api::format::{self, DurationLang};
use corelib_api::{CorelibServiceV1, SERVICE_VERSION};
use parking_lot::RwLock;
use soulshale_plugin::abi::{Bool, Status, Str, StrBuf, Uuid, status};

use crate::config::{CmiLibConfig, CorelibPluginConfig};
use crate::items::ItemNameRegistry;
use crate::locale::LocaleRegistry;
use crate::worlds::WorldNameRegistry;

/// Snapshot of all loaded `corelib` configs and registries.
#[derive(Clone, Debug)]
pub struct CorelibState {
    pub data_dir: PathBuf,
    pub cmilib_dir: PathBuf,
    pub config_source: Option<PathBuf>,
    pub plugin_config: CorelibPluginConfig,
    pub cmilib_config: CmiLibConfig,
    pub color_options: ColorOptions,
    pub duration_lang: DurationLang,
    pub locale: LocaleRegistry,
    pub worlds: WorldNameRegistry,
    pub items: ItemNameRegistry,
    pub load_warning: Option<String>,
}

impl CorelibState {
    /// Loads all configuration and registry files cleanly from disk.
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let plugin_cfg_path = data_dir.join("config.toml");
        let plugin_config = CorelibPluginConfig::load_from_path(&plugin_cfg_path);
        let cmilib_dir = plugin_config.resolve_cmilib_dir(data_dir);
        let (cmilib_config, config_source, load_warning) =
            CmiLibConfig::load_with_fallback(&cmilib_dir, data_dir, &plugin_config.default_language);
        let color_options = cmilib_config.colors.to_options();
        let duration_lang = DurationLang::from_code(&cmilib_config.language);
        let locale = LocaleRegistry::load(&cmilib_dir, data_dir, &cmilib_config.language);
        let worlds = WorldNameRegistry::load(&cmilib_dir, data_dir);
        let items = ItemNameRegistry::load(&cmilib_dir, data_dir, &cmilib_config.language);

        Self {
            data_dir: data_dir.to_path_buf(),
            cmilib_dir,
            config_source,
            plugin_config,
            cmilib_config,
            color_options,
            duration_lang,
            locale,
            worlds,
            items,
            load_warning,
        }
    }

    /// Creates a minimal in-memory state with default settings (for tests).
    pub fn default_in_memory() -> Self {
        let cmilib_config = CmiLibConfig::default();
        let color_options = cmilib_config.colors.to_options();
        let duration_lang = DurationLang::from_code(&cmilib_config.language);
        Self {
            data_dir: PathBuf::new(),
            cmilib_dir: PathBuf::new(),
            config_source: None,
            plugin_config: CorelibPluginConfig::default(),
            cmilib_config,
            color_options,
            duration_lang,
            locale: LocaleRegistry::from_yaml("VI", None, None),
            worlds: WorldNameRegistry::default(),
            items: ItemNameRegistry::default(),
            load_warning: None,
        }
    }
}

/// Global shared state cell backing the stateless `extern "C"` vtable functions.
static GLOBAL_STATE: OnceLock<RwLock<Option<Arc<CorelibState>>>> = OnceLock::new();

/// Initializes (or replaces) the global service state backing [`CORELIB_SERVICE_V1`].
pub fn set_global_state(state: Arc<CorelibState>) {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = Some(state);
    } else {
        let _ = GLOBAL_STATE.set(RwLock::new(Some(state)));
    }
}

/// Clears the global service state on plugin disable so old state isn't retained across reloads.
pub fn clear_global_state() {
    if let Some(cell) = GLOBAL_STATE.get() {
        *cell.write() = None;
    }
}

/// Returns a cheap `Arc` snapshot of the current state, or `None` if uninitialized/disabled.
pub fn current_state() -> Option<Arc<CorelibState>> {
    GLOBAL_STATE
        .get()
        .and_then(|cell| cell.read().as_ref().map(Arc::clone))
}

fn with_state<T>(f: impl FnOnce(&CorelibState) -> T) -> T {
    if let Some(state) = current_state() {
        f(&state)
    } else {
        let fallback = CorelibState::default_in_memory();
        f(&fallback)
    }
}

/// Static `#[repr(C)]` vtable published as `corelib.v1`.
pub static CORELIB_SERVICE_V1: CorelibServiceV1 = CorelibServiceV1 {
    header: ServiceHeader::for_table::<CorelibServiceV1>(SERVICE_VERSION),
    colorize_legacy: ffi_colorize_legacy,
    colorize_json: ffi_colorize_json,
    colorize_minimessage: ffi_colorize_minimessage,
    strip_color: ffi_strip_color,
    locale_get: ffi_locale_get,
    world_name: ffi_world_name,
    item_name: ffi_item_name,
    exploit_check_item: ffi_exploit_check_item,
    exploit_sanitize_item: ffi_exploit_sanitize_item,
    format_duration: ffi_format_duration,
    format_number: ffi_format_number,
};

extern "C" fn ffi_colorize_legacy(input: Str, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.colorize_legacy", || {
        // SAFETY: host/caller guarantees valid `Str` for the call duration.
        let text = match unsafe { read_str(input) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let rendered = with_state(|st| color::to_legacy_section(text, &st.color_options));
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&rendered, out) }
    })
}

extern "C" fn ffi_colorize_json(input: Str, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.colorize_json", || {
        // SAFETY: host/caller guarantees valid `Str` for the call duration.
        let text = match unsafe { read_str(input) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let rendered = with_state(|st| color::to_component_json(text, &st.color_options));
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&rendered, out) }
    })
}

extern "C" fn ffi_colorize_minimessage(input: Str, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.colorize_minimessage", || {
        // SAFETY: host/caller guarantees valid `Str` for the call duration.
        let text = match unsafe { read_str(input) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let rendered = with_state(|st| color::to_minimessage(text, &st.color_options));
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&rendered, out) }
    })
}

extern "C" fn ffi_strip_color(input: Str, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.strip_color", || {
        // SAFETY: host/caller guarantees valid `Str` for the call duration.
        let text = match unsafe { read_str(input) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let stripped = color::strip_color(text);
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&stripped, out) }
    })
}

extern "C" fn ffi_locale_get(key: Str, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.locale_get", || {
        // SAFETY: host/caller guarantees valid `Str` for the call duration.
        let k = match unsafe { read_str(key) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let Some(val) = with_state(|st| st.locale.get(k)) else {
            return status::NOT_FOUND;
        };
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&val, out) }
    })
}

extern "C" fn ffi_world_name(world_uuid: Uuid, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.world_name", || {
        let id = uuid::Uuid::from_bytes(uuid_to_bytes(world_uuid));
        let name = with_state(|st| st.worlds.display_name(id));
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&name, out) }
    })
}

extern "C" fn ffi_item_name(material_key: Str, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.item_name", || {
        // SAFETY: host/caller guarantees valid `Str` for the call duration.
        let key = match unsafe { read_str(material_key) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let name = with_state(|st| st.items.display_name(key));
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&name, out) }
    })
}

extern "C" fn ffi_exploit_check_item(input: Str, blocked: *mut Bool) -> Status {
    catch_status_logged("corelib.exploit_check_item", || {
        // SAFETY: host/caller guarantees valid `Str` for the call duration.
        let text = match unsafe { read_str(input) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let is_blocked = with_state(|st| {
            format::contains_blocked_placeholder(text, st.cmilib_config.block_check_item())
        });
        // SAFETY: caller supplies `blocked` pointer checked for null in `write_out`.
        unsafe { write_out(blocked, Bool::from(is_blocked)) }
    })
}

extern "C" fn ffi_exploit_sanitize_item(input: Str, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.exploit_sanitize_item", || {
        // SAFETY: host/caller guarantees valid `Str` for the call duration.
        let text = match unsafe { read_str(input) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        let res = with_state(|st| {
            format::sanitize_item_text(text, st.cmilib_config.block_check_item())
        });
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&res.text, out) }
    })
}

extern "C" fn ffi_format_duration(seconds: u64, long: Bool, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.format_duration", || {
        let formatted =
            with_state(|st| format::format_duration(seconds, st.duration_lang, long != 0));
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&formatted, out) }
    })
}

extern "C" fn ffi_format_number(value: f64, decimals: i32, out: *mut StrBuf) -> Status {
    catch_status_logged("corelib.format_number", || {
        let formatted = format::format_number(value, decimals);
        // SAFETY: caller supplies output buffer checked for null/capacity in `write_str_buf`.
        unsafe { write_str_buf(&formatted, out) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use abi_support::ffi::uuid_from_bytes;
    use abi_support::service::validate_table_header;
    use std::ffi::c_void;

    #[test]
    fn ffi_service_round_trip_validates_all_endpoints_and_buffer_growth() {
        let mut st = CorelibState::default_in_memory();
        st.locale = LocaleRegistry::from_yaml(
            "VI",
            Some("info:\n  prefix: '{gcp}[CL] '\n  NoPerm: '!prefix!{gcw}Denied'"),
            None,
        );
        st.worlds = WorldNameRegistry::parse_yaml(
            "e47bd289-f6fa-4df0-b163-a8e4a0a18ec0: test_ice\n",
        )
        .expect("worlds yaml");
        st.items = ItemNameRegistry::from_yaml(Some("DIAMOND: Kim Cương\n"), None);
        set_global_state(Arc::new(st));

        let ptr = (&raw const CORELIB_SERVICE_V1).cast::<c_void>();
        // SAFETY: `CORELIB_SERVICE_V1` is a valid static `#[repr(C)]` vtable.
        let svc = unsafe { validate_table_header::<CorelibServiceV1>(ptr, 1, 1) }
            .expect("valid v1 table");

        assert_eq!(svc.colorize_legacy_str("{gcp}Hi").expect("legacy"), "§6Hi");
        let long_input = format!("{{gcp}}{}", "A".repeat(400));
        let long_json = svc.colorize_json_str(&long_input).expect("heap growth json");
        assert!(long_json.len() > 400);
        assert_eq!(
            svc.colorize_minimessage_str("&aGo").expect("mini"),
            "<reset><green>Go"
        );
        assert_eq!(svc.strip_color_str("{#ff0000}Red").expect("strip"), "Red");
        assert_eq!(
            svc.locale_get_str("info.NoPerm").expect("locale"),
            "{gcp}[CL] {gcw}Denied"
        );
        assert!(svc.locale_get_str("does.not.exist").is_err());

        let w_id = uuid::Uuid::parse_str("e47bd289-f6fa-4df0-b163-a8e4a0a18ec0").expect("uuid");
        assert_eq!(
            svc.world_name_str(uuid_from_bytes(*w_id.as_bytes()))
                .expect("world"),
            "test_ice"
        );
        assert_eq!(
            svc.item_name_str("minecraft:diamond").expect("item"),
            "Kim Cương"
        );
        assert!(
            svc.is_item_exploit("x %checkitem_mat:tnt% y")
                .expect("exploit check")
        );
        assert_eq!(
            svc.sanitize_item_str("x %checkitem_mat:tnt% y")
                .expect("sanitize"),
            "x  y"
        );
        assert_eq!(svc.format_duration_str(3661, false).expect("dur"), "1g 1p 1gi");
        assert_eq!(svc.format_number_str(1_200.0, -1).expect("num"), "1.2K");
    }
}
