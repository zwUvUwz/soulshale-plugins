//! Domain models, UUID utilities, Mojang texture base64 decoding, and Soulshale profile JSON codecs.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64_STD, STANDARD_NO_PAD as BASE64_NO_PAD};
use serde::{Deserialize, Serialize};
use soulshale_plugin::abi::Uuid as AbiUuid;

/// Returns current Unix epoch time in seconds.
pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Formats a Soulshale ABI [`AbiUuid`] as lowercase hyphenated UUID string.
pub fn format_abi_uuid(id: AbiUuid) -> String {
    let bytes = abi_support::ffi::uuid_to_bytes(id);
    uuid::Uuid::from_bytes(bytes).hyphenated().to_string()
}

/// Parses a hyphenated or undashed UUID string into a Soulshale ABI [`AbiUuid`].
pub fn parse_abi_uuid(s: &str) -> Option<AbiUuid> {
    let parsed = uuid::Uuid::parse_str(s.trim()).ok()?;
    Some(abi_support::ffi::uuid_from_bytes(*parsed.as_bytes()))
}

/// Formats an undashed 32-char Mojang UUID or standard UUID into canonical hyphenated lowercase.
pub fn normalize_uuid_str(raw: &str) -> Option<String> {
    let parsed = uuid::Uuid::parse_str(raw.trim()).ok()?;
    Some(parsed.hyphenated().to_string())
}

/// Skin arm model variant (`classic` / Steve or `slim` / Alex).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum SkinVariant {
    /// Standard 4px arms (Steve).
    #[default]
    Classic,
    /// Thin 3px arms (Alex).
    Slim,
}

impl SkinVariant {
    /// Parses a variant name (`classic`, `steve`, `slim`, `alex`).
    pub fn parse_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "classic" | "steve" | "default" => Some(Self::Classic),
            "slim" | "alex" => Some(Self::Slim),
            _ => None,
        }
    }

    /// Lowercase MineSkin/Mojang string (`"classic"` or `"slim"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Slim => "slim",
        }
    }
}

/// Source category of a stored or assigned skin, matching SkinsRestorer `SkinType`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum SkinType {
    /// Mojang/Ely.by player skin.
    #[default]
    Player,
    /// Direct URL skin uploaded via MineSkin.
    Url,
    /// Administrator custom skin file.
    Custom,
    /// Legacy `.skin` file.
    Legacy,
    /// Built-in / `recommendations.json` skin.
    Recommended,
}

impl SkinType {
    /// Canonical lowercase storage key string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Url => "url",
            Self::Custom => "custom",
            Self::Legacy => "legacy",
            Self::Recommended => "recommended",
        }
    }

    /// Parses a skin type from string (case-insensitive).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "player" | "playerskin" => Some(Self::Player),
            "url" | "urlskin" => Some(Self::Url),
            "custom" | "customskin" => Some(Self::Custom),
            "legacy" | "legacyskin" => Some(Self::Legacy),
            "recommended" | "recommendation" => Some(Self::Recommended),
            _ => None,
        }
    }
}

/// Builds a canonical SQLite primary key for a cached skin entry.
pub fn make_skin_key(kind: SkinType, identifier: &str, variant: Option<SkinVariant>) -> String {
    let norm = match kind {
        SkinType::Url => identifier.trim().to_owned(),
        _ => identifier.trim().to_ascii_lowercase(),
    };
    match (kind, variant) {
        (SkinType::Url, Some(v)) => format!("{}:{norm}:{}", kind.as_str(), v.as_str()),
        _ => format!("{}:{norm}", kind.as_str()),
    }
}

/// A signed Minecraft `textures` property cached in storage/memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinData {
    /// Canonical storage key (`player:notch`, `url:https://...`, `custom:vip`, etc.).
    pub skin_key: String,
    /// Category of the skin.
    pub skin_type: SkinType,
    /// Human-readable display name or identifier.
    pub display_name: String,
    /// Arm model variant if known.
    pub variant: Option<SkinVariant>,
    /// Base64-encoded Mojang textures JSON payload.
    pub value: String,
    /// Mojang RSA signature (base64).
    pub signature: String,
    /// Unix timestamp (seconds) when this texture was fetched/cached.
    pub fetched_at: i64,
}

impl SkinData {
    /// Decodes the embedded Mojang base64 texture JSON payload.
    pub fn decode_texture(&self) -> Option<DecodedTexture> {
        decode_texture_value(&self.value)
    }

    /// Serializes this skin as a Soulshale `set_profile` JSON properties array.
    pub fn to_profile_properties_json(&self) -> String {
        encode_profile_properties(&self.value, &self.signature)
    }
}

/// Decoded contents of a Mojang `textures` property base64 payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTexture {
    /// Texture timestamp in milliseconds (if present).
    pub timestamp_ms: Option<i64>,
    /// Undashed Mojang profile UUID (if present).
    pub profile_id: Option<String>,
    /// Mojang profile name (if present).
    pub profile_name: Option<String>,
    /// Full skin texture URL (e.g. `http://textures.minecraft.net/texture/<hash>`).
    pub texture_url: Option<String>,
    /// Final hash segment of `texture_url` (e.g. `5ba45a80...`).
    pub texture_id: Option<String>,
    /// Skin arm model (`Classic` by default when metadata.model is absent).
    pub variant: SkinVariant,
    /// Optional cape URL if present.
    pub cape_url: Option<String>,
}

#[derive(Deserialize)]
struct RawTexturePayload {
    timestamp: Option<i64>,
    #[serde(rename = "profileId")]
    profile_id: Option<String>,
    #[serde(rename = "profileName")]
    profile_name: Option<String>,
    textures: Option<RawTexturesMap>,
    skin: Option<RawSkinEntry>,
}

#[derive(Deserialize)]
struct RawTexturesMap {
    #[serde(rename = "SKIN")]
    skin: Option<RawSkinEntry>,
    #[serde(rename = "CAPE")]
    cape: Option<RawCapeEntry>,
}

#[derive(Deserialize)]
struct RawSkinEntry {
    url: Option<String>,
    #[serde(rename = "textureId")]
    texture_id: Option<String>,
    metadata: Option<RawSkinMetadata>,
}

#[derive(Deserialize)]
struct RawSkinMetadata {
    model: Option<String>,
}

#[derive(Deserialize)]
struct RawCapeEntry {
    url: Option<String>,
}

/// Decodes a base64-encoded Mojang `textures` JSON string.
///
/// Tolerates whitespace, standard padding, and missing padding.
pub fn decode_texture_value(base64_value: &str) -> Option<DecodedTexture> {
    let compact: String = base64_value
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if compact.is_empty() {
        return None;
    }
    let raw_bytes = BASE64_STD
        .decode(&compact)
        .or_else(|_| BASE64_NO_PAD.decode(compact.trim_end_matches('=')))
        .ok()?;
    let payload: RawTexturePayload = serde_json::from_slice(&raw_bytes).ok()?;
    let skin_entry = payload
        .textures
        .as_ref()
        .and_then(|t| t.skin.as_ref())
        .or(payload.skin.as_ref());

    let texture_url = skin_entry.and_then(|s| s.url.clone());
    let texture_id = skin_entry
        .and_then(|s| s.texture_id.clone())
        .or_else(|| texture_url.as_deref().and_then(extract_texture_id_from_url));

    let variant = skin_entry
        .and_then(|s| s.metadata.as_ref())
        .and_then(|m| m.model.as_deref())
        .and_then(SkinVariant::parse_opt)
        .unwrap_or(SkinVariant::Classic);

    let cape_url = payload
        .textures
        .as_ref()
        .and_then(|t| t.cape.as_ref())
        .and_then(|c| c.url.clone());

    Some(DecodedTexture {
        timestamp_ms: payload.timestamp,
        profile_id: payload.profile_id,
        profile_name: payload.profile_name,
        texture_url,
        texture_id,
        variant,
        cape_url,
    })
}

/// Extracts the texture hash segment from a `textures.minecraft.net/texture/<id>` URL.
pub fn extract_texture_id_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    let seg = trimmed.rsplit('/').next()?;
    if seg.is_empty() {
        None
    } else {
        Some(seg.to_owned())
    }
}

/// A single Mojang/Soulshale GameProfile property (`{"name","value","signature"}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilePropertyJson {
    /// Property name (e.g. `"textures"`).
    pub name: String,
    /// Property value (base64).
    pub value: String,
    /// Optional RSA signature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// Encodes a `(value, signature)` pair as a Soulshale `set_profile` JSON properties array.
pub fn encode_profile_properties(value: &str, signature: &str) -> String {
    let prop = ProfilePropertyJson {
        name: "textures".to_owned(),
        value: value.to_owned(),
        signature: (!signature.is_empty()).then(|| signature.to_owned()),
    };
    serde_json::to_string(&[prop]).unwrap_or_else(|_| "[]".to_owned())
}

/// Extracts the `"textures"` property `(value, signature)` from a Soulshale `profile_properties` JSON array.
pub fn extract_textures_from_properties_json(json: &str) -> Option<(String, String)> {
    let props: Vec<ProfilePropertyJson> = serde_json::from_str(json).ok()?;
    let tex = props.into_iter().find(|p| p.name == "textures")?;
    Some((tex.value, tex.signature.unwrap_or_default()))
}

/// Persisted skin assignment for a player UUID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerSkinRecord {
    /// Canonical lowercase hyphenated UUID.
    pub uuid: String,
    /// Last seen username for this UUID.
    pub last_known_name: String,
    /// Type of assigned skin.
    pub skin_type: SkinType,
    /// Identifier (player skin name, custom skin name, recommended id, or URL).
    pub skin_identifier: String,
    /// Optional explicit arm variant.
    pub skin_variant: Option<SkinVariant>,
    /// Unix timestamp (seconds) of last update.
    pub updated_at: i64,
}

impl PlayerSkinRecord {
    /// Returns the lookup key into the `skins` table.
    pub fn skin_key(&self) -> String {
        make_skin_key(self.skin_type, &self.skin_identifier, self.skin_variant)
    }
}

/// A historical skin entry for `/skin undo`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Database row ID.
    pub id: i64,
    /// Player UUID.
    pub uuid: String,
    /// Type of skin.
    pub skin_type: SkinType,
    /// Skin identifier.
    pub skin_identifier: String,
    /// Optional variant.
    pub skin_variant: Option<SkinVariant>,
    /// Unix timestamp (seconds).
    pub timestamp: i64,
}

/// A recommended skin loaded from SkinsRestorer's `recommendations.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecommendedSkin {
    /// Display name (e.g. `"Russian bear"`).
    pub skin_name: String,
    /// Slug identifier (e.g. `"russian-bear"`).
    pub skin_id: String,
    /// Base64 textures value.
    pub value: String,
    /// Mojang RSA signature.
    pub signature: String,
}

/// Cached Mojang username -> UUID mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UuidCacheEntry {
    /// Lowercase username.
    pub name_lower: String,
    /// Canonical hyphenated UUID.
    pub uuid: String,
    /// Mojang canonical casing.
    pub canonical_name: String,
    /// Unix timestamp (seconds).
    pub fetched_at: i64,
}

/// Checks whether a string looks like an HTTP(S) skin URL.
pub fn is_skin_url(input: &str) -> bool {
    let lower = input.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Validates a Minecraft username (1..=16 ASCII alphanumeric or underscore).
pub fn is_valid_mc_username(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=16).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// Computes Minecraft's exact Java `UUID.nameUUIDFromBytes("OfflinePlayer:<name>")` (UUID v3 / MD5).
pub fn offline_player_uuid(name: &str) -> String {
    let mut digest = md5_bytes(format!("OfflinePlayer:{name}").as_bytes());
    digest[6] = (digest[6] & 0x0f) | 0x30; // version 3
    digest[8] = (digest[8] & 0x3f) | 0x80; // RFC 4122 variant
    uuid::Uuid::from_bytes(digest).hyphenated().to_string()
}

fn md5_bytes(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20,
        5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76a_a478, 0xe8c7_b756, 0x2420_70db, 0xc1bd_ceee, 0xf57c_0faf, 0x4787_c62a, 0xa830_4613,
        0xfd46_9501, 0x6980_98d8, 0x8b44_f7af, 0xffff_5bb1, 0x895c_d7be, 0x6b90_1122, 0xfd98_7193,
        0xa679_438e, 0x49b4_0821, 0xf61e_2562, 0xc040_b340, 0x265e_5a51, 0xe9b6_c7aa, 0xd62f_105d,
        0x0244_1453, 0xd8a1_e681, 0xe7d3_fbc8, 0x21e1_cde6, 0xc337_07d6, 0xf4d5_0d87, 0x455a_14ed,
        0xa9e3_e905, 0xfcef_a3f8, 0x676f_02d9, 0x8d2a_4c8a, 0xfffa_3942, 0x8771_f681, 0x6d9d_6122,
        0xfde5_380c, 0xa4be_ea44, 0x4bde_cfa9, 0xf6bb_4b60, 0xbebf_bc70, 0x289b_7ec6, 0xeaa1_27fa,
        0xd4ef_3085, 0x0488_1d05, 0xd9d4_d039, 0xe6db_99e5, 0x1fa2_7cf8, 0xc4ac_5665, 0xf429_2244,
        0x432a_ff97, 0xab94_23a7, 0xfc93_a039, 0x655b_59c3, 0x8f0c_cc92, 0xffef_f47d, 0x8584_5dd1,
        0x6fa8_7e4f, 0xfe2c_e6e0, 0xa301_4314, 0x4e08_11a1, 0xf753_7e82, 0xbd3a_f235, 0x2ad7_d2bb,
        0xeb86_d391,
    ];

    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            let off = i * 4;
            *word = u32::from_le_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}
