//! Optional dynamic C-ABI integration with `modelengine.v1` and `mythicmobs.defs.v1`.
//!
//! Uses local `#[repr(C)]` vtable views (zero compile-time dependency on `mythic-abi`) so
//! `morphdisguise` continues to compile and run cleanly on servers without ModelEngine or MythicMobs.

use std::path::Path;
use std::time::Instant;

use abi_support::service::{ServiceHeader, ServiceTable, find};
use serde::Deserialize;
use soulshale_abi::{Status, Str, StrBuf, Uuid, status};

use crate::config::CustomModelsConfig;
use crate::disguise::{
    DisguiseCategory, DisguiseOptions, DisguiseSpec, ParseBounds, apply_disguise_flags,
    classify_entity_type, tokenize_disguise_args,
};

/// Local ABI-compatible view of `modelengine.v1` (mirrors `mythic_abi::ModelEngineServiceV1`).
#[repr(C)]
#[derive(Debug)]
struct ModelEngineTableV1 {
    header: ServiceHeader,
    apply_model: unsafe extern "C" fn(entity: Uuid, blueprint: Str) -> Status,
    remove_model: unsafe extern "C" fn(entity: Uuid) -> Status,
    has_model: unsafe extern "C" fn(entity: Uuid, out_has: *mut u8) -> Status,
    play_state: unsafe extern "C" fn(
        entity: Uuid,
        state: Str,
        speed: f32,
        loop_mode: u8,
        lerp_in: f32,
        lerp_out: f32,
    ) -> Status,
    _stop_state: usize,
    _set_part_visibility: usize,
    _set_tint: usize,
    _get_bone_location: usize,
    _mount_player: usize,
    _dismount_player: usize,
    _reload_blueprints: usize,
}

// SAFETY: Exact field order and pointer count match `modelengine.v1` v1 (`ServiceHeader` + 11 fn ptrs).
unsafe impl ServiceTable for ModelEngineTableV1 {
    const NAME: &'static str = "modelengine.v1";
    const VERSION: u32 = 1;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Local ABI-compatible view of `mythicmobs.defs.v1`.
#[repr(C)]
#[derive(Debug)]
struct MythicMobsDefsTableV1 {
    header: ServiceHeader,
    get_mob_def: unsafe extern "C" fn(mob_id: Str, out_json: *mut StrBuf) -> Status,
    list_mob_ids: unsafe extern "C" fn(model_only: u8, out_json: *mut StrBuf) -> Status,
}

// SAFETY: Exact field order and pointer count match `mythicmobs.defs.v1` v1 (`ServiceHeader` + 2 fn ptrs).
unsafe impl ServiceTable for MythicMobsDefsTableV1 {
    const NAME: &'static str = "mythicmobs.defs.v1";
    const VERSION: u32 = 1;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Source prefix category for a custom disguise command token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomSourceKind {
    /// Direct ModelEngine blueprint (`meg:<blueprint>[@scale]`).
    ModelEngine,
    /// MythicMobs definition (`mythic:<mob_id>[@scale]`), using linked 3D model or vanilla fallback.
    MythicMob,
}

impl CustomSourceKind {
    /// Permission/label segment (`"model"` or `"mythic"`).
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::ModelEngine => "model",
            Self::MythicMob => "mythic",
        }
    }
}

/// JSON metadata returned by `mythicmobs.defs.v1::get_mob_def`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct MythicMobMeta {
    pub id: String,
    #[serde(rename = "type", default)]
    pub entity_type: String,
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub model_scale: Option<f64>,
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub small: bool,
    #[serde(default)]
    pub invisible: bool,
    #[serde(default)]
    pub silent: bool,
    #[serde(default)]
    pub always_show_name: bool,
    #[serde(default)]
    pub color: Option<String>,
}

/// Returns `(modelengine_connected, mythicmobs_defs_connected)`.
#[must_use]
pub fn service_status() -> (bool, bool) {
    let meg = find::<ModelEngineTableV1>().ok().flatten().is_some();
    let mm = find::<MythicMobsDefsTableV1>().ok().flatten().is_some();
    (meg, mm)
}

/// Checks whether `token` matches a configured custom disguise prefix (`meg:...` / `mythic:...`).
#[must_use]
pub fn parse_custom_prefix(
    token: &str,
    cfg: &CustomModelsConfig,
) -> Option<(CustomSourceKind, String)> {
    if !cfg.enabled {
        return None;
    }
    let (prefix, rest) = token.trim().split_once(':')?;
    let p_low = prefix.to_ascii_lowercase();
    let target = rest.trim();
    if target.is_empty() {
        return None;
    }
    if cfg.allow_model_engine
        && cfg
            .model_engine_prefixes
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&p_low))
    {
        return Some((CustomSourceKind::ModelEngine, target.to_owned()));
    }
    if cfg.allow_mythic_mobs
        && cfg
            .mythic_mobs_prefixes
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&p_low))
    {
        return Some((CustomSourceKind::MythicMob, target.to_owned()));
    }
    None
}

/// Parses an optional `@<scale>` suffix (e.g. `fox_spirit@0.8`), clamping to `[min_scale, max_scale]`.
#[must_use]
pub fn parse_id_and_scale(
    raw: &str,
    default_scale: f64,
    min_scale: f64,
    max_scale: f64,
) -> (String, f64, bool) {
    let lo = min_scale.max(0.05);
    let hi = max_scale.max(lo);
    if let Some((id, sc_raw)) = raw.rsplit_once('@')
        && !id.trim().is_empty()
        && let Ok(parsed) = sc_raw.trim().parse::<f64>()
        && parsed.is_finite()
        && parsed > 0.0
    {
        return (id.trim().to_owned(), parsed.clamp(lo, hi), true);
    }
    (raw.trim().to_owned(), default_scale.clamp(lo, hi), false)
}

/// Formats a blueprint ID + optional scale into the `id@scale` syntax understood by `modelengine`.
#[must_use]
pub fn format_model_spec(blueprint: &str, scale: f64) -> String {
    if (scale - 1.0).abs() > 0.001 && scale.is_finite() && scale > 0.0 {
        format!("{blueprint}@{scale:.3}")
    } else {
        blueprint.to_owned()
    }
}

/// Attaches a 3D ModelEngine blueprint to `entity`, optionally starting `idle_state`.
pub fn apply_meg_model(entity: Uuid, model_spec: &str, cfg: &CustomModelsConfig) -> bool {
    let Ok(Some(table)) = find::<ModelEngineTableV1>() else {
        return false;
    };
    // SAFETY: `model_spec` is borrowed for the duration of the synchronous FFI call.
    let rc = unsafe { (table.apply_model)(entity, Str::new(model_spec)) };
    if rc != status::OK {
        return false;
    }
    if cfg.apply_idle_state && !cfg.idle_state.trim().is_empty() {
        // SAFETY: `idle_state` is borrowed for the duration of the synchronous FFI call.
        let _ = unsafe {
            (table.play_state)(
                entity,
                Str::new(cfg.idle_state.trim()),
                1.0,
                1,
                0.1,
                0.1,
            )
        };
    }
    true
}

/// Detaches any ModelEngine blueprint currently attached to `entity`.
pub fn remove_meg_model(entity: Uuid) -> bool {
    let Ok(Some(table)) = find::<ModelEngineTableV1>() else {
        return false;
    };
    // SAFETY: Valid `Uuid` value passed by value to `modelengine.v1::remove_model`.
    unsafe { (table.remove_model)(entity) == status::OK }
}

fn read_str_buf(mut call: impl FnMut(*mut StrBuf) -> Status) -> Option<String> {
    let mut buf = vec![0u8; 256];
    for _ in 0..4 {
        let mut out = StrBuf {
            ptr: buf.as_mut_ptr(),
            cap: buf.len(),
            len: 0,
        };
        let rc = call(&raw mut out);
        if rc == status::BUFFER_TOO_SMALL || (rc == status::OK && out.len > buf.len()) {
            buf.resize(out.len.max(buf.len() * 2), 0);
            continue;
        }
        if rc != status::OK {
            return None;
        }
        buf.truncate(out.len);
        return String::from_utf8(buf).ok();
    }
    None
}

/// Queries live MythicMobs definition metadata from `mythicmobs.defs.v1`.
#[must_use]
pub fn query_mythic_mob(mob_id: &str) -> Option<MythicMobMeta> {
    let table = find::<MythicMobsDefsTableV1>().ok().flatten()?;
    let json = read_str_buf(|out| {
        // SAFETY: `mob_id` and `out` remain valid for the duration of this synchronous call.
        unsafe { (table.get_mob_def)(Str::new(mob_id), out) }
    })?;
    serde_json::from_str(&json).ok()
}

/// Lists loaded MythicMob IDs from `mythicmobs.defs.v1` (optionally only those with a 3D model).
#[must_use]
pub fn list_mythic_mob_ids(model_only: bool) -> Vec<String> {
    let Some(table) = find::<MythicMobsDefsTableV1>().ok().flatten() else {
        return Vec::new();
    };
    let Some(json) = read_str_buf(|out| {
        // SAFETY: `out` remains valid for the duration of this synchronous call.
        unsafe { (table.list_mob_ids)(u8::from(model_only), out) }
    }) else {
        return Vec::new();
    };
    serde_json::from_str(&json).unwrap_or_default()
}

/// Scans configured `BlueprintsDir` (relative to `storage_dir` parent or absolute) for `.bbmodel` IDs.
#[must_use]
pub fn list_blueprint_ids(data_dir: &Path, cfg: &CustomModelsConfig) -> Vec<String> {
    if !cfg.enabled || !cfg.allow_model_engine || cfg.blueprints_dir.trim().is_empty() {
        return Vec::new();
    }
    let bp_path = Path::new(cfg.blueprints_dir.trim());
    let resolved = if bp_path.is_absolute() {
        bp_path.to_path_buf()
    } else {
        data_dir.join(bp_path)
    };
    let mut ids = Vec::new();
    collect_bbmodel_ids(&resolved, &mut ids);
    ids.sort();
    ids.dedup();
    ids
}

fn collect_bbmodel_ids(dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_bbmodel_ids(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("bbmodel"))
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            let sanitized = stem
                .trim()
                .to_ascii_lowercase()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect::<String>();
            if !sanitized.is_empty() {
                out.push(sanitized);
            }
        }
    }
}

/// Builds a [`DisguiseSpec`] from a `MythicMobMeta` plus optional explicit scale & trailing flags.
pub fn spec_from_mythic_meta(
    meta: &MythicMobMeta,
    explicit_scale: Option<f64>,
    cfg: &CustomModelsConfig,
    trailing_tokens: &[String],
    bounds: ParseBounds,
    random_uuid: bool,
    fallback_uuid: Uuid,
) -> Result<DisguiseSpec, crate::disguise::ParseError> {
    let mut options = DisguiseOptions {
        silent: meta.silent,
        color: meta.color.clone().map(|c| c.to_ascii_lowercase()),
        ..DisguiseOptions::default()
    };
    if meta.always_show_name && !meta.display.trim().is_empty() {
        options.custom_name = Some(meta.display.clone());
        options.custom_name_visible = true;
    }

    let disguise_uuid = if random_uuid {
        Uuid::from_u128(uuid::Uuid::new_v4().as_u128())
    } else {
        fallback_uuid
    };

    if let Some(bp) = meta
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let base_scale = meta.model_scale.unwrap_or(1.0) * meta.scale.unwrap_or(1.0);
        let eff_scale = explicit_scale
            .unwrap_or(if base_scale.is_finite() && base_scale > 0.0 {
                base_scale
            } else {
                cfg.default_scale
            })
            .clamp(cfg.min_custom_scale.max(0.05), cfg.max_custom_scale.max(0.1));
        options.invisible = cfg.keep_host_invisible || meta.invisible;
        options.scale = Some(eff_scale);

        apply_disguise_flags(trailing_tokens, bounds, &mut options)?;
        let final_scale = options
            .scale
            .unwrap_or(eff_scale)
            .clamp(cfg.min_custom_scale.max(0.05), cfg.max_custom_scale.max(0.1));
        options.scale = Some(final_scale);

        let short_name = meta.id.to_ascii_lowercase();
        Ok(DisguiseSpec {
            category: DisguiseCategory::Custom,
            entity_type: "minecraft:player".to_owned(),
            short_name,
            player_name: None,
            disguise_uuid,
            custom_model: Some(format_model_spec(bp, final_scale)),
            custom_source: Some(CustomSourceKind::MythicMob.key().to_owned()),
            options,
            applied_at: Instant::now(),
        })
    } else {
        // MythicMob without a 3D ModelEngine blueprint: fall back cleanly to its vanilla mob type.
        let Some((category, short_name)) = classify_entity_type(&meta.entity_type) else {
            return Err(crate::disguise::ParseError::UnknownType(format!(
                "mythic:{} (type={})",
                meta.id, meta.entity_type
            )));
        };
        if meta.small {
            options.baby = Some(true);
        }
        options.invisible = meta.invisible;
        if let Some(sc) = explicit_scale.or(meta.scale) {
            options.scale = Some(sc.clamp(bounds.min_scale, bounds.max_scale));
        }
        apply_disguise_flags(trailing_tokens, bounds, &mut options)?;
        Ok(DisguiseSpec {
            category,
            entity_type: format!("minecraft:{short_name}"),
            short_name,
            player_name: None,
            disguise_uuid,
            custom_model: None,
            custom_source: Some(CustomSourceKind::MythicMob.key().to_owned()),
            options,
            applied_at: Instant::now(),
        })
    }
}

/// Attempts to parse `raw_input` as a custom ModelEngine or MythicMobs disguise (`meg:...` / `mythic:...`).
/// Returns `None` when the first token does not match any configured custom prefix.
pub fn try_parse_custom_disguise(
    raw_input: &str,
    cfg: &CustomModelsConfig,
    bounds: ParseBounds,
    random_uuid: bool,
    fallback_uuid: Uuid,
) -> Option<Result<DisguiseSpec, crate::disguise::ParseError>> {
    let tokens = tokenize_disguise_args(raw_input);
    let first = tokens.first()?;
    let (kind, target) = parse_custom_prefix(first, cfg)?;
    let trailing = &tokens[1..];
    let (id, parsed_scale, has_explicit_scale) = parse_id_and_scale(
        &target,
        cfg.default_scale,
        cfg.min_custom_scale,
        cfg.max_custom_scale,
    );

    match kind {
        CustomSourceKind::ModelEngine => {
            let bp = id.to_ascii_lowercase();
            let mut options = DisguiseOptions {
                invisible: cfg.keep_host_invisible,
                scale: Some(parsed_scale),
                ..DisguiseOptions::default()
            };
            if let Err(err) = apply_disguise_flags(trailing, bounds, &mut options) {
                return Some(Err(err));
            }
            let final_scale = options
                .scale
                .unwrap_or(parsed_scale)
                .clamp(cfg.min_custom_scale.max(0.05), cfg.max_custom_scale.max(0.1));
            options.scale = Some(final_scale);
            let disguise_uuid = if random_uuid {
                Uuid::from_u128(uuid::Uuid::new_v4().as_u128())
            } else {
                fallback_uuid
            };
            Some(Ok(DisguiseSpec {
                category: DisguiseCategory::Custom,
                entity_type: "minecraft:player".to_owned(),
                short_name: bp.clone(),
                player_name: None,
                disguise_uuid,
                custom_model: Some(format_model_spec(&bp, final_scale)),
                custom_source: Some(CustomSourceKind::ModelEngine.key().to_owned()),
                options,
                applied_at: Instant::now(),
            }))
        }
        CustomSourceKind::MythicMob => {
            let Some(meta) = query_mythic_mob(&id) else {
                return Some(Err(crate::disguise::ParseError::UnknownType(format!(
                    "mythic:{id} (mythicmobs.defs.v1 unavailable or mob not found)"
                ))));
            };
            let explicit = has_explicit_scale.then_some(parsed_scale);
            Some(spec_from_mythic_meta(
                &meta,
                explicit,
                cfg,
                trailing,
                bounds,
                random_uuid,
                fallback_uuid,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::can_use_spec_perm;
    use crate::config::MorphConfig;
    use crate::packet_hook::{PacketAction, rewrite_add_entity, rewrite_entity_data, rewrite_equipment};
    use soulshale_plugin::nbt::{Compound, Nbt};

    fn uid(n: u64) -> Uuid {
        Uuid { hi: 7, lo: n }
    }

    #[test]
    fn custom_prefixes_scale_and_mythic_resolution() {
        let cfg = CustomModelsConfig::default();
        assert_eq!(
            parse_custom_prefix("meg:fox_spirit@0.75", &cfg),
            Some((CustomSourceKind::ModelEngine, "fox_spirit@0.75".to_owned()))
        );
        assert_eq!(
            parse_custom_prefix("mm:Dracula", &cfg),
            Some((CustomSourceKind::MythicMob, "Dracula".to_owned()))
        );
        assert_eq!(parse_custom_prefix("zombie", &cfg), None);

        let (id, sc, explicit) = parse_id_and_scale("fox_spirit@0.75", 1.0, 0.1, 4.0);
        assert_eq!(id, "fox_spirit");
        assert!((sc - 0.75).abs() < 1e-6);
        assert!(explicit);
        assert_eq!(format_model_spec("fox_spirit", 0.75), "fox_spirit@0.750");

        let meta_3d = MythicMobMeta {
            id: "Dracula".to_owned(),
            entity_type: "HUSK".to_owned(),
            display: "Count Dracula".to_owned(),
            model: Some("ua_dracula".to_owned()),
            model_scale: Some(1.2),
            scale: Some(1.0),
            silent: true,
            always_show_name: true,
            ..MythicMobMeta::default()
        };
        let spec_3d = spec_from_mythic_meta(
            &meta_3d,
            None,
            &cfg,
            &["setGlowing".to_owned()],
            ParseBounds::default(),
            false,
            uid(1),
        )
        .expect("3d mythic spec");
        assert_eq!(spec_3d.category, DisguiseCategory::Custom);
        assert_eq!(spec_3d.display_label(), "mythic:dracula");
        assert_eq!(spec_3d.permission_node(), "morphdisguise.disguise.mythic.dracula");
        assert_eq!(spec_3d.custom_model.as_deref(), Some("ua_dracula@1.200"));
        assert!(spec_3d.options.invisible);
        assert!(spec_3d.options.glowing);
        assert!(spec_3d.options.silent);
        assert_eq!(spec_3d.options.custom_name.as_deref(), Some("Count Dracula"));

        let meta_vanilla = MythicMobMeta {
            id: "MiniZombie".to_owned(),
            entity_type: "ZOMBIE".to_owned(),
            small: true,
            ..MythicMobMeta::default()
        };
        let spec_v = spec_from_mythic_meta(
            &meta_vanilla,
            None,
            &cfg,
            &[],
            ParseBounds::default(),
            false,
            uid(2),
        )
        .expect("vanilla fallback spec");
        assert_eq!(spec_v.category, DisguiseCategory::Mob);
        assert_eq!(spec_v.short_name, "zombie");
        assert_eq!(spec_v.options.baby, Some(true));
        assert!(spec_v.custom_model.is_none());

        assert!(can_use_spec_perm(|p| p == "morphdisguise.disguise.mythic.*", &spec_3d));
        assert!(!can_use_spec_perm(|p| p == "morphdisguise.disguise.model.*", &spec_3d));
    }

    #[test]
    fn custom_disguise_packets_keep_host_invisible_and_strip_equipment() {
        let reg = crate::disguise::DisguiseRegistry::new(true);
        let cfg = MorphConfig::default();
        let target = uid(10);
        let viewer = uid(11);
        reg.register_player(target, "Hider", Some(101), false);
        reg.register_player(viewer, "Seeker", Some(102), false);

        let spec = try_parse_custom_disguise(
            "meg:lr_owlbear@0.8",
            &cfg.runtime.custom_models,
            ParseBounds::default(),
            false,
            target,
        )
        .expect("matched meg")
        .expect("valid spec");
        assert_eq!(spec.category, DisguiseCategory::Custom);
        assert_eq!(spec.custom_model.as_deref(), Some("lr_owlbear@0.800"));

        let add = Compound::new()
            .with("entity_id", 101i32)
            .with("entity_type", "minecraft:player");
        assert_eq!(
            rewrite_add_entity(&reg, &cfg, viewer, target, &spec, &add),
            PacketAction::Allow
        );

        let data = Compound::new().with("entity_id", 101i32).with("items", Nbt::List(vec![]));
        match rewrite_entity_data(&reg, &cfg, viewer, target, &spec, &data) {
            PacketAction::Rewrite(out) => {
                let items = out.get("items").and_then(Nbt::as_list).expect("items");
                let flag_val = items
                    .iter()
                    .filter_map(Nbt::as_compound)
                    .find(|c| c.get("index").and_then(Nbt::as_i64) == Some(0))
                    .and_then(|c| c.get("value"))
                    .and_then(Nbt::as_i64)
                    .unwrap_or(0);
                assert_ne!(flag_val & 0x20, 0, "host player must be invisible");
            }
            other => panic!("expected Rewrite, got {other:?}"),
        }

        let equip = Compound::new().with(
            "slots",
            Nbt::List(vec![
                Nbt::Compound(Compound::new().with("slot", "chest")),
                Nbt::Compound(Compound::new().with("slot", "main_hand")),
            ]),
        );
        assert_eq!(
            rewrite_equipment(&reg, &cfg, viewer, target, &spec, &equip),
            PacketAction::Cancel
        );
    }
}
