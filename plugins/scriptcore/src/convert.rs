//! Unit-vector look direction, eye-position math, and serialization helpers (`json`/`yaml`).

use rhai::{Dynamic, Map};
use serde_json::Value as JsonValue;

/// Computes the unit look vector `(x, y, z)` from Minecraft yaw and pitch (in degrees).
///
/// Uses standard Minecraft conventions:
/// - `yaw = 0°` faces `+Z` (South)
/// - `yaw = 90°` faces `-X` (West)
/// - `yaw = -90°` faces `+X` (East)
/// - `pitch = -90°` faces `+Y` (Up)
/// - `pitch = +90°` faces `-Y` (Down)
pub fn facing_unit_vector(yaw_deg: f64, pitch_deg: f64) -> (f64, f64, f64) {
    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.to_radians();
    let cos_pitch = pitch.cos();
    let x = -yaw.sin() * cos_pitch;
    let y = -pitch.sin();
    let z = yaw.cos() * cos_pitch;
    (x, y, z)
}

/// Converts a Minecraft `game_mode` ABI id into a lowercase name.
pub fn game_mode_name(id: u32) -> &'static str {
    match id {
        0 => "survival",
        1 => "creative",
        2 => "adventure",
        3 => "spectator",
        _ => "unknown",
    }
}

/// Extracts an integer from a Rhai `Dynamic` (accepting `i64` or `f64`).
pub fn dynamic_to_i64(val: &Dynamic) -> Option<i64> {
    if let Ok(i) = val.as_int() {
        return Some(i);
    }
    if let Ok(f) = val.as_float()
        && f.is_finite()
    {
        return Some(f.round() as i64);
    }
    None
}

/// Extracts a float from a Rhai `Dynamic` (accepting `f64` or `i64`).
pub fn dynamic_to_f64(val: &Dynamic) -> Option<f64> {
    if let Ok(f) = val.as_float() {
        return Some(f);
    }
    if let Ok(i) = val.as_int() {
        return Some(i as f64);
    }
    None
}

/// Extracts a string from a Rhai `Dynamic` (falls back to `to_string` for primitives).
pub fn dynamic_to_string(val: &Dynamic) -> String {
    if val.is_unit() {
        String::new()
    } else if let Ok(s) = val.clone().into_string() {
        s
    } else {
        val.to_string()
    }
}

/// Parses a Rhai `Array` of strings from a `Dynamic` (or splits a `|`-delimited string).
pub fn dynamic_to_string_vec(val: &Dynamic) -> Vec<String> {
    if val.is_unit() {
        return Vec::new();
    }
    if let Some(arr) = val.read_lock::<rhai::Array>() {
        return arr.iter().map(dynamic_to_string).collect();
    }
    let s = dynamic_to_string(val);
    if s.is_empty() {
        Vec::new()
    } else {
        s.split('|').map(str::to_owned).collect()
    }
}

/// Converts a Rhai `Dynamic` value into a `serde_json::Value`.
pub fn dynamic_to_json(val: &Dynamic) -> Result<JsonValue, String> {
    rhai::serde::from_dynamic::<JsonValue>(val).map_err(|e| format!("serialize error: {e}"))
}

/// Converts a `serde_json::Value` into a Rhai `Dynamic`.
pub fn json_to_dynamic(val: &JsonValue) -> Result<Dynamic, String> {
    rhai::serde::to_dynamic(val).map_err(|e| format!("deserialize error: {e}"))
}

/// Converts a `serde_yaml::Value` into a Rhai `Dynamic` (via `serde_json::Value` for clean maps/arrays).
pub fn yaml_to_dynamic(val: &serde_yaml::Value) -> Result<Dynamic, String> {
    let json = serde_json::to_value(val).map_err(|e| format!("yaml->json error: {e}"))?;
    json_to_dynamic(&json)
}

/// Converts a Rhai `Dynamic` into a `serde_yaml::Value`.
pub fn dynamic_to_yaml(val: &Dynamic) -> Result<serde_yaml::Value, String> {
    let json = dynamic_to_json(val)?;
    serde_yaml::to_value(&json).map_err(|e| format!("json->yaml error: {e}"))
}

/// Helper to read an optional string field from a Rhai `Map`.
pub fn map_str(map: &Map, key: &str) -> String {
    map.get(key).map(dynamic_to_string).unwrap_or_default()
}

/// Helper to read an optional `i64` field from a Rhai `Map`.
pub fn map_i64(map: &Map, key: &str, default: i64) -> i64 {
    map.get(key).and_then(dynamic_to_i64).unwrap_or(default)
}

/// Helper to read an optional `bool` field from a Rhai `Map`.
pub fn map_bool(map: &Map, key: &str, default: bool) -> bool {
    map.get(key)
        .and_then(|v| v.as_bool().ok())
        .unwrap_or(default)
}

/// Helper to parse a `pdc` sub-map into `Vec<(String, String)>`.
pub fn map_pdc(map: &Map, key: &str) -> Vec<(String, String)> {
    let Some(val) = map.get(key) else {
        return Vec::new();
    };
    let Some(sub) = val.read_lock::<Map>() else {
        return Vec::new();
    };
    sub.iter()
        .map(|(k, v)| (k.to_string(), dynamic_to_string(v)))
        .collect()
}
