//! World UUID -> display name registry reading `CMILib/Saves/worldNames.yml`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use uuid::Uuid;

/// Maps world UUIDs to human-readable display names.
#[derive(Clone, Debug, Default)]
pub struct WorldNameRegistry {
    by_uuid: HashMap<Uuid, String>,
}

impl WorldNameRegistry {
    /// Loads `Saves/worldNames.yml` from `base_dir` (fallback `fallback_dir`).
    pub fn load(base_dir: &Path, fallback_dir: &Path) -> Self {
        let candidates = [
            base_dir.join("Saves").join("worldNames.yml"),
            fallback_dir.join("Saves").join("worldNames.yml"),
        ];
        for path in candidates {
            if let Ok(raw) = fs::read_to_string(&path)
                && let Ok(reg) = Self::parse_yaml(&raw)
            {
                return reg;
            }
        }
        Self::default()
    }

    /// Parses a `uuid: display_name` YAML mapping without panicking.
    pub fn parse_yaml(raw: &str) -> Result<Self, String> {
        let map: HashMap<String, String> =
            serde_yaml::from_str(raw).map_err(|e| e.to_string())?;
        let mut by_uuid = HashMap::with_capacity(map.len());
        for (k, v) in map {
            if let Ok(parsed) = Uuid::parse_str(k.trim()) {
                by_uuid.insert(parsed, v);
            }
        }
        Ok(Self { by_uuid })
    }

    /// Number of loaded world UUID mappings.
    #[inline]
    pub fn len(&self) -> usize {
        self.by_uuid.len()
    }

    /// Returns `true` when no mappings are loaded.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.by_uuid.is_empty()
    }

    /// Returns the display name for `world_uuid`, if registered.
    pub fn get(&self, world_uuid: Uuid) -> Option<&str> {
        self.by_uuid.get(&world_uuid).map(String::as_str)
    }

    /// Returns the display name for `world_uuid`, falling back to its hyphenated UUID string.
    pub fn display_name(&self, world_uuid: Uuid) -> String {
        self.get(world_uuid)
            .map(str::to_owned)
            .unwrap_or_else(|| world_uuid.to_string())
    }

    /// Finds all UUIDs mapped to `name` (case-insensitive).
    pub fn uuids_for_name(&self, name: &str) -> Vec<Uuid> {
        self.by_uuid
            .iter()
            .filter(|(_, v)| v.eq_ignore_ascii_case(name))
            .map(|(k, _)| *k)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_world_names_yaml_format() {
        let sample = r#"
a3282114-02c8-4abb-9c61-43a1ff82ab2f: world_nether
d99dca5c-c139-4ea5-88d9-bbe96b58c821: world_nether
fa4bfd16-27c1-49a7-ae19-be205f105056: world_the_end
c40ba3c9-9718-4b3c-a64b-c67275091d9c: world
e47bd289-f6fa-4df0-b163-a8e4a0a18ec0: test_ice
not-a-uuid: ignored
"#;
        let reg = WorldNameRegistry::parse_yaml(sample).expect("valid yaml");
        assert_eq!(reg.len(), 5);
        let id = Uuid::parse_str("e47bd289-f6fa-4df0-b163-a8e4a0a18ec0").expect("uuid");
        assert_eq!(reg.display_name(id), "test_ice");
        assert_eq!(reg.uuids_for_name("world_nether").len(), 2);

        let unknown = Uuid::nil();
        assert_eq!(reg.display_name(unknown), unknown.to_string());
    }
}
