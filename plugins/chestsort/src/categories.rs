//! ChestSort category file parser (`categories/*.txt`).
//!
//! Files are ordered by their numeric prefix (e.g. `900-weapons.txt`, `905-common-tools.txt`).
//! Wildcards (`*`) are supported at the start and/or end of each pattern.

use std::fs;
use std::path::Path;

/// Parsed category pattern matching Minecraft material ids (without `minecraft:` prefix).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CategoryPattern {
    /// Exact match: `diamond_sword`.
    Exact(String),
    /// Prefix match: `glowstone*`.
    Prefix(String),
    /// Suffix match: `*_sword`.
    Suffix(String),
    /// Substring match: `*_coral*`.
    Contains(String),
}

impl CategoryPattern {
    /// Compiles a raw pattern string (lowercased, stripped of `minecraft:` prefix).
    #[must_use]
    pub fn compile(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_lowercase();
        let s = s.strip_prefix("minecraft:").unwrap_or(&s);
        if s.is_empty() {
            return None;
        }
        let starts = s.starts_with('*');
        let ends = s.ends_with('*');
        match (starts, ends) {
            (true, true) => {
                let inner = s.trim_matches('*');
                if inner.is_empty() {
                    None
                } else {
                    Some(Self::Contains(inner.to_owned()))
                }
            }
            (true, false) => {
                let inner = s.trim_start_matches('*');
                if inner.is_empty() {
                    None
                } else {
                    Some(Self::Suffix(inner.to_owned()))
                }
            }
            (false, true) => {
                let inner = s.trim_end_matches('*');
                if inner.is_empty() {
                    None
                } else {
                    Some(Self::Prefix(inner.to_owned()))
                }
            }
            (false, false) => Some(Self::Exact(s.to_owned())),
        }
    }

    /// Returns `true` if the normalized material id matches this pattern.
    #[must_use]
    pub fn matches(&self, normalized_id: &str) -> bool {
        match self {
            Self::Exact(v) => normalized_id == v,
            Self::Prefix(v) => normalized_id.starts_with(v),
            Self::Suffix(v) => normalized_id.ends_with(v),
            Self::Contains(v) => normalized_id.contains(v),
        }
    }
}

/// One loaded category file (e.g. `900-weapons.txt`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryFile {
    /// Priority weight from the filename prefix (`000..=999`). Lower sorts earlier.
    pub weight: u32,
    /// Category name without `.txt` (e.g. `"900-weapons"`).
    pub name: String,
    /// Whether `sticky=true` was set in the category file.
    pub sticky: bool,
    /// Ordered match patterns from the file.
    pub patterns: Vec<CategoryPattern>,
}

/// Result of matching a material id against the loaded categories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryMatch {
    /// Numeric priority weight (lower = earlier).
    pub weight: u32,
    /// Category name.
    pub name: String,
    /// Line/pattern index inside the category file.
    pub line_index: usize,
    /// Whether the matched category is sticky (`sticky=true`).
    pub sticky: bool,
}

/// Ordered registry of all loaded ChestSort category files.
#[derive(Clone, Debug, Default)]
pub struct CategoryRegistry {
    /// Categories sorted by `(weight, name)`.
    pub categories: Vec<CategoryFile>,
}

impl CategoryRegistry {
    /// Loads every `*.txt` category file from `dir` whose filename starts with an ASCII digit.
    /// Files starting with `_` (such as `_ReadMe - Category files.txt`) are skipped.
    pub fn load_from_dir(dir: &Path) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut categories = Vec::new();

        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(err) => {
                warnings.push(format!(
                    "failed to read categories dir {}: {err}",
                    dir.display()
                ));
                return (Self { categories }, warnings);
            }
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if file_name.starts_with('_') || !file_name.ends_with(".txt") {
                continue;
            }
            let stem = file_name.strip_suffix(".txt").unwrap_or(file_name);
            let digits: String = stem.chars().take_while(char::is_ascii_digit).collect();
            let Ok(weight) = digits.parse::<u32>() else {
                warnings.push(format!("skipping category file without numeric prefix: {file_name}"));
                continue;
            };
            let content = match fs::read_to_string(&path) {
                Ok(c) => c,
                Err(err) => {
                    warnings.push(format!("failed to read category file {file_name}: {err}"));
                    continue;
                }
            };
            categories.push(parse_category_content(weight, stem.to_owned(), &content));
        }

        categories.sort_by(|a, b| a.weight.cmp(&b.weight).then_with(|| a.name.cmp(&b.name)));
        (Self { categories }, warnings)
    }

    /// Looks up the first matching category and line index for a Minecraft material id.
    #[must_use]
    pub fn find(&self, item_id: &str) -> Option<CategoryMatch> {
        let normalized = normalize_material_id(item_id);
        for cat in &self.categories {
            for (idx, pat) in cat.patterns.iter().enumerate() {
                if pat.matches(&normalized) {
                    return Some(CategoryMatch {
                        weight: cat.weight,
                        name: cat.name.clone(),
                        line_index: idx,
                        sticky: cat.sticky,
                    });
                }
            }
        }
        None
    }

    /// Total number of patterns across all loaded categories.
    #[must_use]
    pub fn total_patterns(&self) -> usize {
        self.categories.iter().map(|c| c.patterns.len()).sum()
    }
}

/// Parses the contents of a single ChestSort `.txt` category file.
#[must_use]
pub fn parse_category_content(weight: u32, name: String, content: &str) -> CategoryFile {
    let mut sticky = false;
    let mut patterns = Vec::new();
    for raw_line in content.lines() {
        // Strip inline `#` comments.
        let line = raw_line
            .split('#')
            .next()
            .unwrap_or("")
            .trim();
        if line.is_empty() {
            continue;
        }
        if let Some(val) = line.strip_prefix("sticky=") {
            sticky = val.trim().eq_ignore_ascii_case("true");
            continue;
        }
        if let Some(pat) = CategoryPattern::compile(line) {
            patterns.push(pat);
        }
    }
    CategoryFile {
        weight,
        name,
        sticky,
        patterns,
    }
}

/// Lowercases and strips the `minecraft:` namespace prefix from an item id.
#[must_use]
pub fn normalize_material_id(item_id: &str) -> String {
    let lower = item_id.trim().to_ascii_lowercase();
    lower
        .strip_prefix("minecraft:")
        .unwrap_or(&lower)
        .to_owned()
}
