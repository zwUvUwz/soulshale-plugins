//! Flatfile persistence matching mcMMO's exact `flatfile/mcmmo.users` (colon-delimited)
//! and `flatfile/parties.yml` formats.
//!
//! Real mcMMO 2.3.x `flatfile/mcmmo.users` line structure (58 colon-separated fields + trailing colon):
//! ```text
//! 0:  username
//! 1:  Mining level
//! 2:  IGNORED
//! 3:  IGNORED
//! 4:  Mining XP
//! 5:  Woodcutting level
//! 6:  Woodcutting XP
//! 7:  Repair level
//! 8:  Unarmed level
//! 9:  Herbalism level
//! 10: Excavation level
//! 11: Archery level
//! 12: Swords level
//! 13: Axes level
//! 14: Acrobatics level
//! 15: Repair XP
//! 16: Unarmed XP
//! 17: Herbalism XP
//! 18: Excavation XP
//! 19: Archery XP
//! 20: Swords XP
//! 21: Axes XP
//! 22: Acrobatics XP
//! 23: IGNORED
//! 24: Taming level
//! 25: Taming XP
//! 26: Berserk DAT
//! 27: Giga Drill Breaker DAT
//! 28: Tree Feller DAT
//! 29: Green Terra DAT
//! 30: Serrated Strikes DAT
//! 31: Skull Splitter DAT
//! 32: Super Breaker DAT
//! 33: IGNORED
//! 34: Fishing level
//! 35: Fishing XP
//! 36: Blast Mining DAT
//! 37: IGNORED (HUD type)
//! 38: IGNORED (mob healthbar)
//! 39: Alchemy level
//! 40: Alchemy XP
//! 41: UUID (dashed)
//! 42: Scoreboard tips shown
//! 43: Chimaera Wing DAT
//! 44: Last login timestamp (ms)
//! 45: Crossbows level
//! 46: Crossbows XP
//! 47: Tridents level
//! 48: Tridents XP
//! 49: Maces level
//! 50: Maces XP
//! 51..57: reserved / Spears / future fields (preserved verbatim!)
//! ```

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use soulshale_plugin::abi::Uuid;

use crate::skills::SkillType;

/// Minimum field count expected in an mcMMO user line (we always preserve trailing extra fields).
const MIN_FIELDS: usize = 58;

/// Convert a Soulshale `Uuid` into canonical lowercase dashed UUID string.
#[must_use]
pub fn uuid_to_dashed(u: Uuid) -> String {
    let bytes = abi_support::ffi::uuid_to_bytes(u);
    let mut out = String::with_capacity(36);
    for (i, b) in bytes.iter().enumerate() {
        if i == 4 || i == 6 || i == 8 || i == 10 {
            out.push('-');
        }
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Parse a dashed UUID string (case-insensitive) into a Soulshale `Uuid`.
#[must_use]
pub fn parse_uuid(raw: &str) -> Option<Uuid> {
    let hex_only: String = raw.chars().filter(|c| *c != '-').collect();
    if hex_only.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for (i, slot) in bytes.iter_mut().enumerate() {
        let idx = i * 2;
        let slice = hex_only.get(idx..idx + 2)?;
        *slot = u8::from_str_radix(slice, 16).ok()?;
    }
    Some(abi_support::ffi::uuid_from_bytes(bytes))
}

/// Full player RPG profile mirroring a single line of `flatfile/mcmmo.users`.
#[derive(Clone, Debug)]
pub struct PlayerProfile {
    /// Player UUID (dashed lowercase).
    pub uuid_str: String,
    /// Parsed Soulshale ABI UUID.
    pub uuid: Uuid,
    /// Last known player username.
    pub username: String,
    /// Skill levels indexed by [`SkillType::index`].
    pub levels: [i32; SkillType::COUNT],
    /// Current XP within the current level indexed by [`SkillType::index`].
    pub xp: [i64; SkillType::COUNT],
    /// Last login timestamp in Unix milliseconds.
    pub last_login_ms: i64,
    /// Raw colon-split tokens preserved verbatim so unknown/extra mcMMO columns never get lost.
    pub raw_fields: Vec<String>,
}

impl PlayerProfile {
    /// Creates a fresh zero-level profile for a new player.
    #[must_use]
    pub fn new(uuid: Uuid, username: &str, now_ms: i64) -> Self {
        let uuid_str = uuid_to_dashed(uuid);
        let mut raw_fields = vec!["0".to_owned(); MIN_FIELDS];
        raw_fields[0] = username.to_owned();
        raw_fields[2] = "IGNORED".to_owned();
        raw_fields[3] = "IGNORED".to_owned();
        raw_fields[23] = "IGNORED".to_owned();
        raw_fields[33] = "IGNORED".to_owned();
        raw_fields[37] = "IGNORED".to_owned();
        raw_fields[38] = "IGNORED".to_owned();
        raw_fields[41] = uuid_str.clone();
        raw_fields[44] = now_ms.to_string();

        Self {
            uuid_str,
            uuid,
            username: username.to_owned(),
            levels: [0; SkillType::COUNT],
            xp: [0; SkillType::COUNT],
            last_login_ms: now_ms,
            raw_fields,
        }
    }

    /// Computes mcMMO power level (sum of all primary non-child skills).
    #[must_use]
    pub fn power_level(&self) -> i32 {
        SkillType::ALL
            .iter()
            .filter(|s| s.counts_toward_power_level())
            .map(|s| self.levels[s.index()].max(0))
            .sum()
    }

    /// Total accumulated XP across all skills (used as tie-breaker in power leaderboards).
    #[must_use]
    pub fn total_xp(&self) -> i64 {
        self.xp.iter().sum()
    }

    /// Parses a single colon-delimited line from `flatfile/mcmmo.users`.
    #[must_use]
    pub fn from_mcmmo_line(line: &str) -> Option<Self> {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return None;
        }
        let has_trailing = trimmed.ends_with(':');
        let core = if has_trailing {
            &trimmed[..trimmed.len() - 1]
        } else {
            trimmed
        };
        let mut fields: Vec<String> = core.split(':').map(str::to_owned).collect();
        if fields.len() < 42 {
            return None;
        }
        if fields.len() < MIN_FIELDS {
            fields.resize(MIN_FIELDS, "0".to_owned());
        }

        let username = fields[0].clone();
        let uuid_str = fields[41].trim().to_ascii_lowercase();
        let uuid = parse_uuid(&uuid_str)?;

        let mut levels = [0i32; SkillType::COUNT];
        let mut xp = [0i64; SkillType::COUNT];

        // Exact mcMMO flatfile column mapping:
        levels[SkillType::Mining.index()] = parse_i32(&fields, 1);
        xp[SkillType::Mining.index()] = parse_i64(&fields, 4);
        levels[SkillType::Woodcutting.index()] = parse_i32(&fields, 5);
        xp[SkillType::Woodcutting.index()] = parse_i64(&fields, 6);
        levels[SkillType::Repair.index()] = parse_i32(&fields, 7);
        levels[SkillType::Unarmed.index()] = parse_i32(&fields, 8);
        levels[SkillType::Herbalism.index()] = parse_i32(&fields, 9);
        levels[SkillType::Excavation.index()] = parse_i32(&fields, 10);
        levels[SkillType::Archery.index()] = parse_i32(&fields, 11);
        levels[SkillType::Swords.index()] = parse_i32(&fields, 12);
        levels[SkillType::Axes.index()] = parse_i32(&fields, 13);
        levels[SkillType::Acrobatics.index()] = parse_i32(&fields, 14);
        xp[SkillType::Repair.index()] = parse_i64(&fields, 15);
        xp[SkillType::Unarmed.index()] = parse_i64(&fields, 16);
        xp[SkillType::Herbalism.index()] = parse_i64(&fields, 17);
        xp[SkillType::Excavation.index()] = parse_i64(&fields, 18);
        xp[SkillType::Archery.index()] = parse_i64(&fields, 19);
        xp[SkillType::Swords.index()] = parse_i64(&fields, 20);
        xp[SkillType::Axes.index()] = parse_i64(&fields, 21);
        xp[SkillType::Acrobatics.index()] = parse_i64(&fields, 22);
        levels[SkillType::Taming.index()] = parse_i32(&fields, 24);
        xp[SkillType::Taming.index()] = parse_i64(&fields, 25);
        levels[SkillType::Fishing.index()] = parse_i32(&fields, 34);
        xp[SkillType::Fishing.index()] = parse_i64(&fields, 35);
        levels[SkillType::Alchemy.index()] = parse_i32(&fields, 39);
        xp[SkillType::Alchemy.index()] = parse_i64(&fields, 40);
        let last_login_ms = parse_i64(&fields, 44);
        levels[SkillType::Crossbows.index()] = parse_i32(&fields, 45);
        xp[SkillType::Crossbows.index()] = parse_i64(&fields, 46);
        levels[SkillType::Tridents.index()] = parse_i32(&fields, 47);
        xp[SkillType::Tridents.index()] = parse_i64(&fields, 48);
        levels[SkillType::Maces.index()] = parse_i32(&fields, 49);
        xp[SkillType::Maces.index()] = parse_i64(&fields, 50);

        Some(Self {
            uuid_str,
            uuid,
            username,
            levels,
            xp,
            last_login_ms,
            raw_fields: fields,
        })
    }

    /// Serializes this profile back into an exact mcMMO colon-delimited line (with trailing `:`),
    /// preserving every untouched/IGNORED/extra field verbatim.
    #[must_use]
    pub fn to_mcmmo_line(&self) -> String {
        let mut fields = if self.raw_fields.len() >= MIN_FIELDS {
            self.raw_fields.clone()
        } else {
            let mut f = self.raw_fields.clone();
            f.resize(MIN_FIELDS, "0".to_owned());
            f
        };

        fields[0] = self.username.clone();
        fields[1] = self.levels[SkillType::Mining.index()].to_string();
        fields[4] = self.xp[SkillType::Mining.index()].to_string();
        fields[5] = self.levels[SkillType::Woodcutting.index()].to_string();
        fields[6] = self.xp[SkillType::Woodcutting.index()].to_string();
        fields[7] = self.levels[SkillType::Repair.index()].to_string();
        fields[8] = self.levels[SkillType::Unarmed.index()].to_string();
        fields[9] = self.levels[SkillType::Herbalism.index()].to_string();
        fields[10] = self.levels[SkillType::Excavation.index()].to_string();
        fields[11] = self.levels[SkillType::Archery.index()].to_string();
        fields[12] = self.levels[SkillType::Swords.index()].to_string();
        fields[13] = self.levels[SkillType::Axes.index()].to_string();
        fields[14] = self.levels[SkillType::Acrobatics.index()].to_string();
        fields[15] = self.xp[SkillType::Repair.index()].to_string();
        fields[16] = self.xp[SkillType::Unarmed.index()].to_string();
        fields[17] = self.xp[SkillType::Herbalism.index()].to_string();
        fields[18] = self.xp[SkillType::Excavation.index()].to_string();
        fields[19] = self.xp[SkillType::Archery.index()].to_string();
        fields[20] = self.xp[SkillType::Swords.index()].to_string();
        fields[21] = self.xp[SkillType::Axes.index()].to_string();
        fields[22] = self.xp[SkillType::Acrobatics.index()].to_string();
        fields[24] = self.levels[SkillType::Taming.index()].to_string();
        fields[25] = self.xp[SkillType::Taming.index()].to_string();
        fields[34] = self.levels[SkillType::Fishing.index()].to_string();
        fields[35] = self.xp[SkillType::Fishing.index()].to_string();
        fields[39] = self.levels[SkillType::Alchemy.index()].to_string();
        fields[40] = self.xp[SkillType::Alchemy.index()].to_string();
        fields[41] = self.uuid_str.clone();
        fields[44] = self.last_login_ms.to_string();
        fields[45] = self.levels[SkillType::Crossbows.index()].to_string();
        fields[46] = self.xp[SkillType::Crossbows.index()].to_string();
        fields[47] = self.levels[SkillType::Tridents.index()].to_string();
        fields[48] = self.xp[SkillType::Tridents.index()].to_string();
        fields[49] = self.levels[SkillType::Maces.index()].to_string();
        fields[50] = self.xp[SkillType::Maces.index()].to_string();

        let mut out = fields.join(":");
        out.push(':');
        out
    }
}

fn parse_i32(fields: &[String], idx: usize) -> i32 {
    fields
        .get(idx)
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(0)
        .max(0)
}

fn parse_i64(fields: &[String], idx: usize) -> i64 {
    fields
        .get(idx)
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0)
        .max(0)
}

/// Loaded `rpgskills.users` flatfile with preserved header comments.
#[derive(Clone, Debug, Default)]
pub struct LoadedUsersFile {
    /// Leading comment lines (e.g. `# mcMMO Database created on ...`).
    pub comments: Vec<String>,
    /// Parsed player profiles keyed by lowercase dashed UUID.
    pub profiles: HashMap<String, PlayerProfile>,
}

/// Reads `flatfile/mcmmo.users` preserving comments and exact column data.
pub fn load_users_file(path: &Path) -> Result<LoadedUsersFile, String> {
    if !path.is_file() {
        return Ok(LoadedUsersFile::default());
    }
    let content =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let mut result = LoadedUsersFile::default();
    for line in content.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            result.comments.push(trimmed.to_owned());
            continue;
        }
        if let Some(profile) = PlayerProfile::from_mcmmo_line(trimmed) {
            result.profiles.insert(profile.uuid_str.clone(), profile);
        }
    }
    Ok(result)
}

/// Atomically writes `flatfile/mcmmo.users` preserving header comments.
pub fn save_users_file(
    path: &Path,
    comments: &[String],
    profiles: &[PlayerProfile],
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let mut out = String::new();
    if comments.is_empty() {
        out.push_str("# mcMMO Database managed by rpgskills\n");
    } else {
        for c in comments {
            out.push_str(c);
            out.push('\n');
        }
    }
    let mut sorted = profiles.to_vec();
    sorted.sort_by_key(|a| a.username.to_ascii_lowercase());
    for p in &sorted {
        out.push_str(&p.to_mcmmo_line());
        out.push('\n');
    }
    let tmp = path.with_extension("users.tmp");
    fs::write(&tmp, out).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("failed to rename {}: {e}", path.display()))?;
    Ok(())
}

/// Persistent party structure compatible with `flatfile/parties.yml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyData {
    /// Party display name.
    pub name: String,
    /// Leader UUID (dashed lowercase).
    pub leader_uuid: String,
    /// Leader last known username.
    pub leader_name: String,
    /// Member UUIDs (dashed lowercase) including leader.
    pub members: HashSet<String>,
    /// Party level (1..=10).
    #[serde(default = "default_party_level")]
    pub level: i32,
    /// Accumulated party XP.
    #[serde(default)]
    pub xp: i64,
    /// Optional password for joining.
    #[serde(default)]
    pub password: Option<String>,
    /// Whether the party is locked.
    #[serde(default)]
    pub locked: bool,
}

const fn default_party_level() -> i32 {
    1
}

/// Loads `flatfile/parties.yml` (empty file yields empty map).
pub fn load_parties_file(path: &Path) -> Result<HashMap<String, PartyData>, String> {
    if !path.is_file() {
        return Ok(HashMap::new());
    }
    let content =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if content.trim().is_empty() {
        return Ok(HashMap::new());
    }
    serde_yaml::from_str::<HashMap<String, PartyData>>(&content)
        .map_err(|e| format!("failed to parse {}: {e}", path.display()))
}

/// Atomically writes `flatfile/parties.yml`.
pub fn save_parties_file(path: &Path, parties: &HashMap<String, PartyData>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let content = serde_yaml::to_string(parties)
        .map_err(|e| format!("failed to serialize parties.yml: {e}"))?;
    let tmp = path.with_extension("yml.tmp");
    fs::write(&tmp, content).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("failed to rename {}: {e}", path.display()))?;
    Ok(())
}
