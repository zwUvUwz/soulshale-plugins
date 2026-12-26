//! Persistent per-player YAML storage (`players/<uuid>.yml`) preserving existing ChatColor2
//! files without losing unknown fields.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{ChatColorError, ChatColorResult};

/// On-disk format for `ChatColor2/players/<uuid>.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct PlayerColorData {
    /// Selected color string (e.g. `"&f"`, `"&c&l"`, `"%bright-rainbow"`, `"&#ff5500"`).
    pub color: String,
    /// Numeric default code matching `config.yml`'s `default.code`.
    pub default_code: i64,
    /// Preserved unknown fields so existing player files never lose data on save.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_yaml::Value>,
}

impl Default for PlayerColorData {
    fn default() -> Self {
        Self {
            color: "&f".to_owned(),
            default_code: 1,
            extra: BTreeMap::new(),
        }
    }
}

impl PlayerColorData {
    /// Returns `true` when `color` refers to a custom color (`%name`).
    #[must_use]
    pub fn is_custom(&self) -> bool {
        self.color.trim().starts_with('%')
    }

    /// Returns the custom color name without the leading `%`, if any.
    #[must_use]
    pub fn custom_name(&self) -> Option<&str> {
        self.color.trim().strip_prefix('%')
    }
}

/// Thread-safe in-memory cache backed by `players/<uuid>.yml`.
#[derive(Debug)]
pub struct PlayerStore {
    players_dir: PathBuf,
    default_color: RwLock<String>,
    default_code: RwLock<i64>,
    cache: RwLock<BTreeMap<Uuid, PlayerColorData>>,
}

impl PlayerStore {
    /// Opens or creates the player store rooted at `players_dir`.
    pub fn open(players_dir: PathBuf, default_color: String, default_code: i64) -> Self {
        let store = Self {
            players_dir,
            default_color: RwLock::new(default_color),
            default_code: RwLock::new(default_code),
            cache: RwLock::new(BTreeMap::new()),
        };
        store.preload_all();
        store
    }

    /// Updates default color/code values after a config reload.
    pub fn update_defaults(&self, default_color: String, default_code: i64) {
        *self.default_color.write() = default_color;
        *self.default_code.write() = default_code;
    }

    /// Loads all existing `<uuid>.yml` files into the cache (read-only).
    pub fn preload_all(&self) {
        let Ok(entries) = fs::read_dir(&self.players_dir) else {
            return;
        };
        let mut cache = self.cache.write();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("yml") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(uuid) = Uuid::parse_str(stem) else {
                continue;
            };
            if let Ok(data) = load_player_file(&path) {
                cache.insert(uuid, data);
            }
        }
    }

    /// Returns the player's cached data, falling back to reading disk or defaults.
    #[must_use]
    pub fn get(&self, uuid: Uuid) -> PlayerColorData {
        if let Some(existing) = self.cache.read().get(&uuid).cloned() {
            return existing;
        }
        let path = self.player_path(uuid);
        if path.is_file()
            && let Ok(loaded) = load_player_file(&path)
        {
            self.cache.write().insert(uuid, loaded.clone());
            return loaded;
        }
        PlayerColorData {
            color: self.default_color.read().clone(),
            default_code: *self.default_code.read(),
            extra: BTreeMap::new(),
        }
    }

    /// Updates a player's stored color string, preserving any existing `extra` YAML keys.
    pub fn set_color(&self, uuid: Uuid, new_color: impl Into<String>) -> ChatColorResult<PlayerColorData> {
        let mut data = self.get(uuid);
        data.color = new_color.into();
        self.save_player(uuid, &data)?;
        self.cache.write().insert(uuid, data.clone());
        Ok(data)
    }

    /// Clears a player's color back to the configured default.
    pub fn clear_color(&self, uuid: Uuid) -> ChatColorResult<PlayerColorData> {
        let def = self.default_color.read().clone();
        self.set_color(uuid, def)
    }

    /// Returns the number of cached player records.
    #[must_use]
    pub fn player_count(&self) -> usize {
        self.cache.read().len()
    }

    /// Writes a single player record atomically to `players/<uuid>.yml`.
    pub fn save_player(&self, uuid: Uuid, data: &PlayerColorData) -> ChatColorResult<()> {
        fs::create_dir_all(&self.players_dir).map_err(|source| ChatColorError::Io {
            path: self.players_dir.clone(),
            source,
        })?;
        let path = self.player_path(uuid);
        let yaml = serde_yaml::to_string(data).map_err(|source| ChatColorError::Yaml {
            path: path.clone(),
            source,
        })?;
        fs::write(&path, yaml).map_err(|source| ChatColorError::Io { path, source })
    }

    /// Returns the path for a given player UUID.
    #[must_use]
    pub fn player_path(&self, uuid: Uuid) -> PathBuf {
        self.players_dir.join(format!("{uuid}.yml"))
    }
}

/// Reads and parses a single ChatColor2 `players/<uuid>.yml` file.
pub fn load_player_file(path: &Path) -> ChatColorResult<PlayerColorData> {
    let raw = fs::read_to_string(path).map_err(|source| ChatColorError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    serde_yaml::from_str(&raw).map_err(|source| ChatColorError::Yaml {
        path: path.to_path_buf(),
        source,
    })
}
