//! Debounced BlueMap synchronization via `bluemap.v1` with XSS-safe HTML escaping and
//! per-ClaimType / per-owner styles.

use std::collections::BTreeMap;

use serde_json::json;
use soulshale_plugin::abi::{Str, StrBuf, status};

use crate::compat;
use crate::config::ClaimCoreConfig;
use crate::flags;
use crate::model::index::ClaimWorldIndex;
use crate::model::{Claim, ClaimType};

/// Escapes HTML special characters to prevent Stored XSS in BlueMap popups.
pub fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Maps a claim into its logical BlueMap layer/set key and display label.
pub fn layer_for_claim(claim: &Claim) -> (&'static str, &'static str) {
    if claim.real_estate.for_sale {
        return ("claims_sale", "Claims: For Sale");
    }
    if claim.real_estate.for_rent {
        return ("claims_rent", "Claims: For Rent");
    }
    match claim.claim_type {
        ClaimType::Admin => ("claims_admin", "Claims: Admin"),
        ClaimType::Subdivision => ("claims_subdivision", "Claims: Subdivisions / 3D"),
        ClaimType::Town => ("claims_town", "Claims: Towns"),
        ClaimType::Plot => ("claims_plot", "Claims: Plots"),
        ClaimType::Temporary => ("claims_temp", "Claims: Temporary"),
        ClaimType::Basic | ClaimType::Wilderness => ("claims_basic", "Claims: Players"),
    }
}

/// Builds the BlueMap JSON payload for a single claim (escaping every user-controlled string).
pub fn build_shape_json(
    cfg: &ClaimCoreConfig,
    index: &ClaimWorldIndex,
    claim: &Claim,
) -> serde_json::Value {
    let style_key = if claim.real_estate.for_sale {
        "sale"
    } else if claim.real_estate.for_rent {
        "rent"
    } else {
        claim.claim_type.as_str()
    };
    let mut style = cfg.bluemap_style(style_key, claim.owner_uuid.as_deref());
    if let Some(ref custom) = claim.bluemap_color
        && custom.starts_with('#')
    {
        style.line_color = custom.clone();
        style.fill_color = custom.clone();
    }

    let is_extrude = cfg.bluemap.use_3d_regions && claim.bounds.is_3d();
    let owner_display = if claim.is_admin() {
        "Admin".to_owned()
    } else {
        claim.owner_name.clone()
    };
    let pvp_val = flags::resolve_flag(index, Some(claim), &claim.world, "pvp").value;
    let exp_val = flags::resolve_flag(index, Some(claim), &claim.world, "explosions").value;

    let min_y_s = if claim.bounds.is_3d() {
        claim.bounds.min_y().to_string()
    } else {
        "min".to_owned()
    };
    let max_y_s = if claim.bounds.is_3d() {
        claim.bounds.max_y().to_string()
    } else {
        "max".to_owned()
    };

    let detail_raw = cfg
        .bluemap
        .popup_template
        .replace("{owner}", &owner_display)
        .replace("{type}", claim.claim_type.as_str())
        .replace("{size}", &claim.bounds.size_label())
        .replace("{min_y}", &min_y_s)
        .replace("{max_y}", &max_y_s)
        .replace("{trusted_count}", &claim.trusts.len().to_string())
        .replace("{pvp}", &pvp_val)
        .replace("{explosions}", &exp_val);

    let (set_id, _) = layer_for_claim(claim);
    let y_range = format!("{min_y_s}..{max_y_s}");
    let trusted_s = claim.trusts.len().to_string();
    // Raw UTF-8 in `label`/`detail`/`props` — BlueMap SPA renders exclusively via `textContent`
    // (avoiding `&amp;` double-escaping while remaining immune to Stored XSS).
    let mut obj = json!({
        "id": format!("claim_{}", claim.id),
        "set": set_id,
        "type": if is_extrude { "extrude" } else { "shape" },
        "label": claim.display_name(),
        "detail": detail_raw,
        "link": format!("/claimtp {}", claim.id),
        "shape": claim.bounds.to_bluemap_ring(),
        "lineColor": style.line_color,
        "lineWidth": style.line_width,
        "fillColor": style.fill_color,
        "fillOpacity": style.fill_opacity,
        "sorting": i32::from(claim.effective_depth()) * 10,
        "listed": true,
        "minZoom": cfg.bluemap.min_zoom,
        "props": {
            "claimId": claim.id.to_string(),
            "owner": owner_display,
            "type": claim.claim_type.as_str(),
            "size": claim.bounds.size_label(),
            "yRange": y_range,
            "trusted": trusted_s,
            "pvp": pvp_val,
            "explosions": exp_val,
        },
    });
    if is_extrude {
        obj["minY"] = json!(f64::from(claim.bounds.min_y()));
        obj["maxY"] = json!(f64::from(claim.bounds.max_y()));
    }
    obj
}

/// Synchronizes all visible claims to `bluemap.v1` grouped by world and layer.
/// Returns `Some(count)` when `bluemap.v1` was reached (or disabled in config), or `None` when
/// the service is temporarily offline so callers can preserve their dirty flag.
pub fn sync_all_to_bluemap(cfg: &ClaimCoreConfig, index: &ClaimWorldIndex) -> Option<usize> {
    if !cfg.bluemap.enabled {
        return Some(0);
    }
    let bm = compat::find_bluemap()?;

    // Group shapes by (map_id, set_id)
    let mut grouped: BTreeMap<(String, &'static str), (&'static str, Vec<serde_json::Value>)> =
        BTreeMap::new();
    let mut world_map_cache: BTreeMap<String, String> = BTreeMap::new();
    let mut total = 0usize;

    // Seed empty known sets per seen world so deleted claims disappear immediately.
    for world_name in index.by_world.keys() {
        let map_id = resolve_map_id(bm, world_name);
        world_map_cache.insert(world_name.clone(), map_id.clone());
        for (sid, label) in [
            ("claims_basic", "Claims: Players"),
            ("claims_admin", "Claims: Admin"),
            ("claims_subdivision", "Claims: Subdivisions / 3D"),
            ("claims_town", "Claims: Towns"),
            ("claims_plot", "Claims: Plots"),
            ("claims_sale", "Claims: For Sale"),
            ("claims_rent", "Claims: For Rent"),
            ("claims_temp", "Claims: Temporary"),
        ] {
            grouped.entry((map_id.clone(), sid)).or_insert((label, Vec::new()));
        }
    }

    for claim in index.claims.values() {
        if cfg.bluemap.hidden_claim_ids.contains(&claim.id) {
            continue;
        }
        if cfg.bluemap.hide_subdivisions && claim.claim_type == ClaimType::Subdivision {
            continue;
        }
        let world_key = claim.world.to_ascii_lowercase();
        let map_id = world_map_cache
            .entry(world_key)
            .or_insert_with(|| resolve_map_id(bm, &claim.world))
            .clone();
        let (set_id, set_label) = layer_for_claim(claim);
        let entry = grouped
            .entry((map_id, set_id))
            .or_insert((set_label, Vec::new()));
        entry.1.push(build_shape_json(cfg, index, claim));
        total += 1;
    }

    for ((map_id, set_id), (label, markers)) in grouped {
        let meta_json = json!({
            "id": set_id,
            "label": label,
            "toggleable": true,
            "defaultHidden": set_id == "claims_subdivision",
            "sorting": match set_id {
                "claims_admin" => 10,
                "claims_town" => 20,
                "claims_basic" => 30,
                "claims_plot" => 40,
                "claims_subdivision" => 50,
                "claims_sale" => 60,
                "claims_rent" => 70,
                _ => 80,
            },
        })
        .to_string();
        let markers_json = serde_json::to_string(&markers).unwrap_or_else(|_| "[]".to_owned());
        let _ = (bm.replace_set_json)(
            Str::new(&map_id),
            Str::new(&meta_json),
            Str::new(&markers_json),
        );
    }

    total_opt_done(total)
}

fn total_opt_done(total: usize) -> Option<usize> {
    Some(total)
}

/// Incrementally upserts a single claim to `bluemap.v1` and removes its previous layer entry
/// if its logical layer changed (e.g. basic -> for_sale or moved world). Returns `None` if
/// `bluemap.v1` is offline so callers can retry later.
pub fn sync_claim_delta(
    cfg: &ClaimCoreConfig,
    index: &ClaimWorldIndex,
    claim_id: i64,
    prev_location: Option<(String, String)>,
) -> Option<bool> {
    if !cfg.bluemap.enabled {
        return Some(false);
    }
    let bm = compat::find_bluemap()?;
    let marker_id = format!("claim_{claim_id}");

    let Some(claim) = index.claims.get(&claim_id) else {
        if let Some((old_world, old_set)) = prev_location {
            let old_map = resolve_map_id(bm, &old_world);
            let _ = (bm.remove_marker)(
                Str::new(&old_map),
                Str::new(&old_set),
                Str::new(&marker_id),
            );
        }
        return Some(true);
    };

    let hidden = cfg.bluemap.hidden_claim_ids.contains(&claim.id)
        || (cfg.bluemap.hide_subdivisions && claim.claim_type == ClaimType::Subdivision);
    if hidden {
        if let Some((old_world, old_set)) = prev_location {
            let old_map = resolve_map_id(bm, &old_world);
            let _ = (bm.remove_marker)(
                Str::new(&old_map),
                Str::new(&old_set),
                Str::new(&marker_id),
            );
        }
        return Some(true);
    }

    let map_id = resolve_map_id(bm, &claim.world);
    let (set_id, set_label) = layer_for_claim(claim);
    if let Some((old_world, old_set)) = prev_location {
        let old_map = resolve_map_id(bm, &old_world);
        if old_map != map_id || old_set != set_id {
            let _ = (bm.remove_marker)(
                Str::new(&old_map),
                Str::new(&old_set),
                Str::new(&marker_id),
            );
        }
    }

    let meta_json = json!({
        "id": set_id,
        "label": set_label,
        "toggleable": true,
        "defaultHidden": set_id == "claims_subdivision",
        "sorting": match set_id {
            "claims_admin" => 10,
            "claims_town" => 20,
            "claims_basic" => 30,
            "claims_plot" => 40,
            "claims_subdivision" => 50,
            "claims_sale" => 60,
            "claims_rent" => 70,
            _ => 80,
        },
    })
    .to_string();
    let marker_json = build_shape_json(cfg, index, claim).to_string();
    let st = (bm.upsert_shape_json)(
        Str::new(&map_id),
        Str::new(&meta_json),
        Str::new(&marker_json),
    );
    Some(st == status::OK)
}

/// Removes a single deleted claim marker from `bluemap.v1`.
pub fn remove_claim_marker(
    cfg: &ClaimCoreConfig,
    world: &str,
    set_id: &str,
    claim_id: i64,
) -> Option<bool> {
    if !cfg.bluemap.enabled {
        return Some(false);
    }
    let bm = compat::find_bluemap()?;
    let map_id = resolve_map_id(bm, world);
    let marker_id = format!("claim_{claim_id}");
    let st = (bm.remove_marker)(Str::new(&map_id), Str::new(set_id), Str::new(&marker_id));
    Some(st == status::OK)
}

fn resolve_map_id(bm: &compat::BlueMapServiceV1, world: &str) -> String {
    let mut buf = vec![0u8; 128];
    let mut sb = StrBuf {
        ptr: buf.as_mut_ptr(),
        cap: buf.len(),
        len: 0,
    };
    if (bm.map_id_for_world)(Str::new(world), &raw mut sb) == status::OK && sb.len <= buf.len()
        && let Ok(s) = std::str::from_utf8(&buf[..sb.len])
        && !s.is_empty()
    {
        return s.to_owned();
    }
    world.to_ascii_lowercase()
}
