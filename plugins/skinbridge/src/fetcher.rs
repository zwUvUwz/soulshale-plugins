//! Dedicated background Tokio runtime and async HTTP client (`reqwest` + `rustls-tls`)
//! for Mojang profile/texture lookups, Ely.by fallback, and MineSkin v2 URL skin uploads.

use std::fmt;
use std::future::Future;
use std::time::Duration;

use parking_lot::Mutex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::runtime::{Builder, Runtime};

use crate::config::SkinBridgeConfig;
use crate::model::{
    SkinData, SkinType, SkinVariant, UuidCacheEntry, decode_texture_value, make_skin_key,
    normalize_uuid_str, now_epoch_secs,
};
use crate::storage::SkinStorage;

const MOJANG_UUID_API: &str = "https://api.mojang.com/users/profiles/minecraft";
const MOJANG_SESSION_API: &str = "https://sessionserver.mojang.com/session/minecraft/profile";
const ELY_BY_SIGNED_API: &str = "https://skinsystem.ely.by/textures/signed";
const MINESKIN_V2_GENERATE_API: &str = "https://api.mineskin.org/v2/generate";
const MINESKIN_V2_QUEUE_API: &str = "https://api.mineskin.org/v2/queue";
const USER_AGENT: &str = "SkinBridge/0.1.0 (Soulshale Native Rust; SkinsRestorer-compatible)";

/// Dedicated async runtime and HTTP client pool for non-blocking skin resolution.
pub struct SkinFetcher {
    runtime: Mutex<Option<Runtime>>,
    client: Client,
}

impl fmt::Debug for SkinFetcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SkinFetcher")
            .field("running", &self.runtime.lock().is_some())
            .finish_non_exhaustive()
    }
}

impl SkinFetcher {
    /// Creates a new background multi-threaded Tokio runtime (2 workers) and `rustls-tls` HTTP client.
    pub fn new(timeout_secs: u64) -> Result<Self, String> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("skinbridge-net")
            .build()
            .map_err(|e| format!("failed to build skinbridge tokio runtime: {e}"))?;

        let client = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(timeout_secs.clamp(3, 30)))
            .timeout(Duration::from_secs(timeout_secs.clamp(5, 60)))
            .build()
            .map_err(|e| format!("failed to build reqwest client: {e}"))?;

        Ok(Self {
            runtime: Mutex::new(Some(runtime)),
            client,
        })
    }

    /// Spawns an async task on the dedicated background runtime without blocking the caller.
    ///
    /// Returns `false` if the runtime has already been shut down.
    pub fn spawn<F>(&self, fut: F) -> bool
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let guard = self.runtime.lock();
        if let Some(rt) = guard.as_ref() {
            rt.spawn(fut);
            true
        } else {
            false
        }
    }

    /// Gracefully shuts down the background Tokio runtime (called during `disable`).
    pub fn shutdown(&self) {
        if let Some(rt) = self.runtime.lock().take() {
            rt.shutdown_timeout(Duration::from_secs(2));
        }
    }

    /// Returns a cloned handle to the underlying `reqwest::Client`.
    pub fn client(&self) -> Client {
        self.client.clone()
    }
}

impl Drop for SkinFetcher {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.get_mut().take() {
            rt.shutdown_timeout(Duration::from_secs(1));
        }
    }
}

/// Fetches a signed Minecraft player skin by username via Mojang (or Ely.by when configured).
///
/// Uses `storage`'s `uuid_cache` when fresh (unless `force_refresh` is true).
pub async fn fetch_mojang_skin(
    client: &Client,
    storage: &SkinStorage,
    cfg: &SkinBridgeConfig,
    username: &str,
    force_refresh: bool,
) -> Result<SkinData, String> {
    if cfg.no_connections {
        return Err("External connections are disabled (advanced.noConnections = true).".to_owned());
    }
    let clean_name = username.trim();
    if clean_name.is_empty() {
        return Err("Skin name cannot be empty.".to_owned());
    }

    if cfg.ely_by_enabled {
        return fetch_ely_by_skin(client, clean_name).await;
    }

    let now = now_epoch_secs();
    let uuid_entry = if !force_refresh {
        storage
            .get_fresh_uuid_cache(clean_name, now, cfg.uuid_ttl_secs())
            .ok()
            .flatten()
    } else {
        None
    };

    let (undashed_uuid, canonical_name) = if let Some(cached) = uuid_entry {
        (cached.uuid.replace('-', ""), cached.canonical_name)
    } else {
        let lookup_url = format!("{MOJANG_UUID_API}/{clean_name}");
        let resp = client
            .get(&lookup_url)
            .send()
            .await
            .map_err(|e| format!("Mojang UUID lookup failed for '{clean_name}': {e}"))?;

        if resp.status().as_u16() == 204 || resp.status().as_u16() == 404 {
            return Err(format!("No Mojang premium profile found for '{clean_name}'."));
        }
        if !resp.status().is_success() {
            return Err(format!(
                "Mojang UUID API returned HTTP {} for '{clean_name}'.",
                resp.status()
            ));
        }
        let body: MojangProfileLookup = resp
            .json()
            .await
            .map_err(|e| format!("Invalid Mojang UUID response for '{clean_name}': {e}"))?;

        let canonical_uuid = normalize_uuid_str(&body.id)
            .ok_or_else(|| format!("Invalid UUID returned by Mojang: '{}'", body.id))?;
        let _ = storage.upsert_uuid_cache(&UuidCacheEntry {
            name_lower: clean_name.to_ascii_lowercase(),
            uuid: canonical_uuid,
            canonical_name: body.name.clone(),
            fetched_at: now_epoch_secs(),
        });
        (body.id, body.name)
    };

    let session_url = format!("{MOJANG_SESSION_API}/{undashed_uuid}?unsigned=false");
    let resp = client
        .get(&session_url)
        .send()
        .await
        .map_err(|e| format!("Mojang session lookup failed for '{canonical_name}': {e}"))?;

    if !resp.status().is_success() {
        return Err(format!(
            "Mojang Session API returned HTTP {} for '{canonical_name}'.",
            resp.status()
        ));
    }

    let profile: MojangSessionProfile = resp
        .json()
        .await
        .map_err(|e| format!("Invalid Mojang session JSON for '{canonical_name}': {e}"))?;

    let tex_prop = profile
        .properties
        .into_iter()
        .find(|p| p.name == "textures")
        .ok_or_else(|| format!("Mojang profile for '{canonical_name}' contains no textures."))?;

    let decoded = decode_texture_value(&tex_prop.value);
    let variant = decoded.as_ref().map(|d| d.variant);
    let fetched_at = now_epoch_secs();

    let skin = SkinData {
        skin_key: make_skin_key(SkinType::Player, &canonical_name, None),
        skin_type: SkinType::Player,
        display_name: canonical_name,
        variant,
        value: tex_prop.value,
        signature: tex_prop.signature.unwrap_or_default(),
        fetched_at,
    };
    storage.upsert_skin(&skin)?;
    Ok(skin)
}

async fn fetch_ely_by_skin(client: &Client, username: &str) -> Result<SkinData, String> {
    let url = format!("{ELY_BY_SIGNED_API}/{username}");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Ely.by lookup failed for '{username}': {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Ely.by API returned HTTP {} for '{username}'.",
            resp.status()
        ));
    }
    let profile: MojangSessionProfile = resp
        .json()
        .await
        .map_err(|e| format!("Invalid Ely.by JSON for '{username}': {e}"))?;
    let tex_prop = profile
        .properties
        .into_iter()
        .find(|p| p.name == "textures")
        .ok_or_else(|| format!("Ely.by profile for '{username}' contains no textures."))?;
    let variant = decode_texture_value(&tex_prop.value).map(|d| d.variant);
    Ok(SkinData {
        skin_key: make_skin_key(SkinType::Player, username, None),
        skin_type: SkinType::Player,
        display_name: username.to_owned(),
        variant,
        value: tex_prop.value,
        signature: tex_prop.signature.unwrap_or_default(),
        fetched_at: now_epoch_secs(),
    })
}

/// Uploads a direct image URL through MineSkin v2 (`POST https://api.mineskin.org/v2/generate`)
/// and returns a signed Mojang texture property.
pub async fn fetch_mineskin_url(
    client: &Client,
    storage: &SkinStorage,
    cfg: &SkinBridgeConfig,
    url: &str,
    variant: Option<SkinVariant>,
) -> Result<SkinData, String> {
    if cfg.no_connections {
        return Err("External connections are disabled (advanced.noConnections = true).".to_owned());
    }
    if !cfg.allow_mineskin_api {
        return Err("MineSkin URL skin generation is disabled in config.".to_owned());
    }
    let trimmed_url = url.trim();
    if !cfg.is_url_allowed(trimmed_url) {
        return Err("That image host is not allowed by commands.restrictSkinUrls.".to_owned());
    }

    let payload = MineSkinV2GenerateRequest {
        url: trimmed_url.to_owned(),
        variant: variant.map_or("unknown", SkinVariant::as_str).to_owned(),
        visibility: if cfg.mineskin_secret_skins {
            "unlisted".to_owned()
        } else {
            "public".to_owned()
        },
    };

    let mut req = client
        .post(MINESKIN_V2_GENERATE_API)
        .header("Accept", "application/json")
        .json(&payload);
    if let Some(ref key) = cfg.mineskin_api_key {
        req = req.header("Authorization", format!("Bearer {key}"));
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("MineSkin v2 request failed: {e}"))?;

    let status_code = resp.status();
    let body_text = resp
        .text()
        .await
        .map_err(|e| format!("Failed reading MineSkin v2 response: {e}"))?;

    if !status_code.is_success() {
        return Err(format!(
            "MineSkin v2 returned HTTP {status_code}: {}",
            truncate_msg(&body_text, 160)
        ));
    }

    let parsed: serde_json::Value = serde_json::from_str(&body_text)
        .map_err(|e| format!("Invalid MineSkin v2 JSON response: {e}"))?;

    if let Some((value, signature)) = extract_mineskin_texture(&parsed) {
        return store_url_skin(storage, trimmed_url, variant, value, signature);
    }

    // MineSkin v2 may queue the job and return `job.id`; poll up to 8 times within timeout.
    if let Some(job_id) = parsed
        .pointer("/job/id")
        .and_then(serde_json::Value::as_str)
    {
        let poll_url = format!("{MINESKIN_V2_QUEUE_API}/{job_id}");
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let mut poll_req = client
                .get(&poll_url)
                .header("Accept", "application/json");
            if let Some(ref key) = cfg.mineskin_api_key {
                poll_req = poll_req.header("Authorization", format!("Bearer {key}"));
            }
            let Ok(poll_resp) = poll_req.send().await else {
                continue;
            };
            let Ok(poll_val) = poll_resp.json::<serde_json::Value>().await else {
                continue;
            };
            if let Some((value, signature)) = extract_mineskin_texture(&poll_val) {
                return store_url_skin(storage, trimmed_url, variant, value, signature);
            }
            if poll_val
                .pointer("/job/status")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("failed"))
            {
                return Err("MineSkin v2 job failed while generating skin.".to_owned());
            }
        }
        return Err("Timed out waiting for MineSkin v2 skin generation job.".to_owned());
    }

    Err("MineSkin v2 response did not contain texture data.".to_owned())
}

fn store_url_skin(
    storage: &SkinStorage,
    url: &str,
    requested_variant: Option<SkinVariant>,
    value: String,
    signature: String,
) -> Result<SkinData, String> {
    let variant = requested_variant.or_else(|| decode_texture_value(&value).map(|d| d.variant));
    let skin = SkinData {
        skin_key: make_skin_key(SkinType::Url, url, variant),
        skin_type: SkinType::Url,
        display_name: url.to_owned(),
        variant,
        value,
        signature,
        fetched_at: now_epoch_secs(),
    };
    storage.upsert_skin(&skin)?;
    Ok(skin)
}

/// Extracts `(value, signature)` from MineSkin v2 (or v1-compatible) JSON payloads.
pub fn extract_mineskin_texture(json: &serde_json::Value) -> Option<(String, String)> {
    let candidates = [
        "/skin/texture/data",
        "/data/texture",
        "/texture/data",
    ];
    for ptr in candidates {
        if let Some(obj) = json.pointer(ptr)
            && let Some(val) = obj.get("value").and_then(serde_json::Value::as_str)
            && !val.is_empty()
        {
            let sig = obj
                .get("signature")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_owned();
            return Some((val.to_owned(), sig));
        }
    }
    None
}

fn truncate_msg(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_owned()
    } else {
        let mut end = max;
        while !s.is_char_boundary(end) && end > 0 {
            end -= 1;
        }
        format!("{}...", &s[..end])
    }
}

#[derive(Deserialize)]
struct MojangProfileLookup {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct MojangSessionProfile {
    #[serde(default)]
    properties: Vec<MojangProperty>,
}

#[derive(Deserialize)]
struct MojangProperty {
    name: String,
    value: String,
    signature: Option<String>,
}

#[derive(Serialize)]
struct MineSkinV2GenerateRequest {
    url: String,
    variant: String,
    visibility: String,
}
