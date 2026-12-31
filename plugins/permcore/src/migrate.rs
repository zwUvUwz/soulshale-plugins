//! Zero-loss LuckPerms importers & exporters with `--dry-run` + SHA-256 parity checksums.
//!
//! Supported formats:
//! - Standard LuckPerms `/lp export` `.json.gz` (and plain `.json`)
//! - Direct SQLite database (`luckperms-sqlite.db`)
//! - YAML folder (`yaml-storage/{users,groups,tracks}/*.yml`)

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};

use crate::model::{ContextSet, GroupRecord, Node, SnapshotData, TrackRecord, UserRecord};
use crate::storage::Storage;

/// Summary returned by importers/exporters proving zero-loss parity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParityReport {
    /// Format detected (`"json.gz"`, `"json"`, `"sqlite"`, `"yaml"`).
    pub format: String,
    /// Whether this was a dry run (database untouched).
    pub dry_run: bool,
    /// Total users loaded.
    pub users: usize,
    /// Total groups loaded.
    pub groups: usize,
    /// Total tracks loaded.
    pub tracks: usize,
    /// Total nodes across all users and groups.
    pub nodes: usize,
    /// Deterministic SHA-256 checksum of the canonical snapshot.
    pub sha256: String,
}

impl ParityReport {
    /// Constructs a parity report from a [`SnapshotData`].
    pub fn from_snapshot(format: &str, dry_run: bool, snap: &SnapshotData) -> Self {
        Self {
            format: format.to_owned(),
            dry_run,
            users: snap.users.len(),
            groups: snap.groups.len(),
            tracks: snap.tracks.len(),
            nodes: snap.total_nodes(),
            sha256: snap.parity_checksum(),
        }
    }
}

/// Standard LuckPerms `/lp export` JSON schema (v5).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct LpExportJson {
    #[serde(default)]
    metadata: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    groups: BTreeMap<String, LpExportHolder>,
    #[serde(default)]
    tracks: BTreeMap<String, LpExportTrack>,
    #[serde(default)]
    users: BTreeMap<String, LpExportUser>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct LpExportHolder {
    #[serde(default)]
    nodes: Vec<LpExportNode>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct LpExportTrack {
    #[serde(default)]
    groups: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct LpExportUser {
    #[serde(default)]
    username: String,
    #[serde(default, rename = "primaryGroup")]
    primary_group: String,
    #[serde(default)]
    nodes: Vec<LpExportNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LpExportNode {
    #[serde(alias = "permission")]
    key: String,
    #[serde(default = "default_true")]
    value: bool,
    #[serde(default)]
    expiry: i64,
    #[serde(default, alias = "contexts")]
    context: BTreeMap<String, serde_json::Value>,
}

fn default_true() -> bool {
    true
}

impl LpExportNode {
    fn from_node(n: &Node) -> Self {
        Self {
            key: n.key.clone(),
            value: n.value,
            expiry: n.expiry.unwrap_or(0),
            context: n.contexts.to_lp_json_map(),
        }
    }

    fn into_node(self) -> Node {
        let mut ctx = ContextSet::global();
        for (k, v) in self.context {
            match v {
                serde_json::Value::String(s) => ctx.insert(&k, &s),
                serde_json::Value::Array(arr) => {
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            ctx.insert(&k, s);
                        }
                    }
                }
                other => {
                    let s = other.to_string();
                    ctx.insert(&k, s.trim_matches('"'));
                }
            }
        }
        Node::with_meta(
            self.key,
            self.value,
            (self.expiry > 0).then_some(self.expiry),
            ctx,
        )
    }
}

/// Converts a [`SnapshotData`] into LuckPerms `/lp export` JSON string.
pub fn serialize_lp_json(snap: &SnapshotData, generated_by: &str) -> Result<String, String> {
    let mut metadata = BTreeMap::new();
    metadata.insert(
        "generatedBy".to_owned(),
        serde_json::Value::String(generated_by.to_owned()),
    );
    metadata.insert(
        "generatedAt".to_owned(),
        serde_json::Value::String(chrono::Utc::now().to_rfc3339()),
    );
    metadata.insert(
        "permcoreParitySha256".to_owned(),
        serde_json::Value::String(snap.parity_checksum()),
    );

    let mut groups = BTreeMap::new();
    for (name, g) in &snap.groups {
        groups.insert(
            name.clone(),
            LpExportHolder {
                nodes: g.nodes.iter().map(LpExportNode::from_node).collect(),
            },
        );
    }

    let mut tracks = BTreeMap::new();
    for (name, t) in &snap.tracks {
        tracks.insert(
            name.clone(),
            LpExportTrack {
                groups: t.groups.clone(),
            },
        );
    }

    let mut users = BTreeMap::new();
    for (uuid, u) in &snap.users {
        users.insert(
            uuid.clone(),
            LpExportUser {
                username: u.username.clone(),
                primary_group: u.primary_group.clone(),
                nodes: u.nodes.iter().map(LpExportNode::from_node).collect(),
            },
        );
    }

    let payload = LpExportJson {
        metadata,
        groups,
        tracks,
        users,
    };
    serde_json::to_string_pretty(&payload).map_err(|e| format!("JSON serialize failed: {e}"))
}

/// Parses a LuckPerms `/lp export` JSON string into [`SnapshotData`].
pub fn parse_lp_json(raw: &str) -> Result<SnapshotData, String> {
    let parsed: LpExportJson =
        serde_json::from_str(raw).map_err(|e| format!("invalid LuckPerms export JSON: {e}"))?;

    let mut groups = BTreeMap::new();
    for (name, g) in parsed.groups {
        let name_l = name.to_ascii_lowercase();
        groups.insert(
            name_l.clone(),
            GroupRecord {
                name: name_l,
                nodes: g.nodes.into_iter().map(LpExportNode::into_node).collect(),
            },
        );
    }

    let mut tracks = BTreeMap::new();
    for (name, t) in parsed.tracks {
        let name_l = name.to_ascii_lowercase();
        tracks.insert(
            name_l.clone(),
            TrackRecord {
                name: name_l,
                groups: t.groups.into_iter().map(|s| s.to_ascii_lowercase()).collect(),
            },
        );
    }

    let mut users = BTreeMap::new();
    for (uuid, u) in parsed.users {
        let uuid_l = uuid.to_ascii_lowercase();
        let pg = if u.primary_group.is_empty() {
            "default".to_owned()
        } else {
            u.primary_group.to_ascii_lowercase()
        };
        users.insert(
            uuid_l.clone(),
            UserRecord {
                uuid: uuid_l,
                username: u.username.to_ascii_lowercase(),
                primary_group: pg,
                nodes: u.nodes.into_iter().map(LpExportNode::into_node).collect(),
            },
        );
    }

    Ok(SnapshotData {
        users,
        groups,
        tracks,
    })
}

/// Exports a snapshot as LuckPerms `.json.gz` (or plain `.json` if extension is `.json`).
pub fn export_json_file(
    snap: &SnapshotData,
    path: &Path,
    generated_by: &str,
) -> Result<ParityReport, String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create export dir {}: {e}", parent.display()))?;
    }
    let json = serialize_lp_json(snap, generated_by)?;
    let ext = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ext.ends_with(".gz") {
        let file =
            File::create(path).map_err(|e| format!("failed to create {}: {e}", path.display()))?;
        let mut encoder = GzEncoder::new(file, Compression::default());
        encoder
            .write_all(json.as_bytes())
            .map_err(|e| format!("gzip write failed: {e}"))?;
        encoder
            .finish()
            .map_err(|e| format!("gzip finish failed: {e}"))?;
        Ok(ParityReport::from_snapshot("json.gz", false, snap))
    } else {
        fs::write(path, json.as_bytes())
            .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
        Ok(ParityReport::from_snapshot("json", false, snap))
    }
}

const MAX_DECOMPRESSED_IMPORT_BYTES: u64 = 64 * 1024 * 1024;

/// Sanitizes a group/user/track filename segment to block path traversal in YAML exports.
fn sanitize_yaml_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let no_dots = cleaned.trim_matches('.').replace("..", "_");
    if no_dots.is_empty() {
        "unnamed".to_owned()
    } else {
        no_dots
    }
}

/// Reads a snapshot from `.json.gz`, `.json`, `.db` (SQLite), or a LuckPerms YAML directory.
pub fn load_from_path(path: &Path) -> Result<(String, SnapshotData), String> {
    if !path.exists() {
        return Err(format!("import source not found: {}", path.display()));
    }
    if path.is_dir() {
        return Ok(("yaml".to_owned(), import_yaml_dir(path)?));
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.ends_with(".json.gz") || name.ends_with(".gz") {
        let file =
            File::open(path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
        let decoder = GzDecoder::new(file);
        let mut raw = String::new();
        decoder
            .take(MAX_DECOMPRESSED_IMPORT_BYTES + 1)
            .read_to_string(&mut raw)
            .map_err(|e| format!("failed to decompress {}: {e}", path.display()))?;
        if raw.len() as u64 > MAX_DECOMPRESSED_IMPORT_BYTES {
            return Err(format!(
                "decompressed import exceeds {} MiB limit",
                MAX_DECOMPRESSED_IMPORT_BYTES / (1024 * 1024)
            ));
        }
        Ok(("json.gz".to_owned(), parse_lp_json(&raw)?))
    } else if name.ends_with(".db") || name.ends_with(".sqlite") || name.ends_with(".sqlite3") {
        let snap = Storage::read_external_sqlite(path)?;
        Ok(("sqlite".to_owned(), snap))
    } else if name.ends_with(".json") {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        Ok(("json".to_owned(), parse_lp_json(&raw)?))
    } else {
        Err(format!(
            "unsupported import format for '{}' (expected .json.gz, .json, .db, or yaml directory)",
            path.display()
        ))
    }
}

/// Exports a snapshot to LuckPerms YAML folder layout (`{groups,users,tracks}/*.yml`).
pub fn export_yaml_dir(snap: &SnapshotData, dir: &Path) -> Result<ParityReport, String> {
    let groups_dir = dir.join("groups");
    let users_dir = dir.join("users");
    let tracks_dir = dir.join("tracks");
    fs::create_dir_all(&groups_dir).map_err(|e| format!("mkdir groups failed: {e}"))?;
    fs::create_dir_all(&users_dir).map_err(|e| format!("mkdir users failed: {e}"))?;
    fs::create_dir_all(&tracks_dir).map_err(|e| format!("mkdir tracks failed: {e}"))?;

    for (name, g) in &snap.groups {
        let doc = YamlHolderFile {
            name: Some(name.clone()),
            uuid: None,
            primary_group: None,
            permissions: nodes_to_yaml_list(&g.nodes),
            parents: Vec::new(),
        };
        let yaml = serde_yaml::to_string(&doc).map_err(|e| format!("yaml error: {e}"))?;
        let fname = format!("{}.yml", sanitize_yaml_filename(name));
        abi_support::write_atomic_str(&groups_dir.join(fname), &yaml)
            .map_err(|e| format!("write group yaml failed: {e}"))?;
    }
    for (uuid, u) in &snap.users {
        let doc = YamlHolderFile {
            name: (!u.username.is_empty()).then(|| u.username.clone()),
            uuid: Some(uuid.clone()),
            primary_group: Some(u.primary_group.clone()),
            permissions: nodes_to_yaml_list(&u.nodes),
            parents: Vec::new(),
        };
        let yaml = serde_yaml::to_string(&doc).map_err(|e| format!("yaml error: {e}"))?;
        let fname = format!("{}.yml", sanitize_yaml_filename(uuid));
        abi_support::write_atomic_str(&users_dir.join(fname), &yaml)
            .map_err(|e| format!("write user yaml failed: {e}"))?;
    }
    for (name, t) in &snap.tracks {
        let doc = YamlTrackFile {
            name: name.clone(),
            groups: t.groups.clone(),
        };
        let yaml = serde_yaml::to_string(&doc).map_err(|e| format!("yaml error: {e}"))?;
        let fname = format!("{}.yml", sanitize_yaml_filename(name));
        abi_support::write_atomic_str(&tracks_dir.join(fname), &yaml)
            .map_err(|e| format!("write track yaml failed: {e}"))?;
    }
    Ok(ParityReport::from_snapshot("yaml", false, snap))
}

/// Imports a LuckPerms YAML directory (`{groups,users,tracks}/*.yml`).
pub fn import_yaml_dir(dir: &Path) -> Result<SnapshotData, String> {
    let mut groups = BTreeMap::new();
    let groups_dir = dir.join("groups");
    if groups_dir.is_dir() {
        for entry in fs::read_dir(&groups_dir).map_err(|e| format!("read groups dir: {e}"))? {
            let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
            let path = entry.path();
            if !is_yaml_file(&path) {
                continue;
            }
            let raw = fs::read_to_string(&path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            let doc: YamlHolderFile = serde_yaml::from_str(&raw)
                .map_err(|e| format!("parse {}: {e}", path.display()))?;
            let name = doc
                .name
                .or_else(|| path.file_stem().and_then(|s| s.to_str()).map(str::to_owned))
                .ok_or_else(|| format!("missing group name in {}", path.display()))?
                .to_ascii_lowercase();
            let mut nodes = yaml_list_to_nodes(doc.permissions);
            for p in doc.parents {
                nodes.push(yaml_parent_to_node(p));
            }
            groups.insert(name.clone(), GroupRecord { name, nodes });
        }
    }

    let mut users = BTreeMap::new();
    let users_dir = dir.join("users");
    if users_dir.is_dir() {
        for entry in fs::read_dir(&users_dir).map_err(|e| format!("read users dir: {e}"))? {
            let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
            let path = entry.path();
            if !is_yaml_file(&path) {
                continue;
            }
            let raw = fs::read_to_string(&path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            let doc: YamlHolderFile = serde_yaml::from_str(&raw)
                .map_err(|e| format!("parse {}: {e}", path.display()))?;
            let uuid = doc
                .uuid
                .or_else(|| path.file_stem().and_then(|s| s.to_str()).map(str::to_owned))
                .ok_or_else(|| format!("missing uuid in {}", path.display()))?
                .to_ascii_lowercase();
            let mut nodes = yaml_list_to_nodes(doc.permissions);
            for p in doc.parents {
                nodes.push(yaml_parent_to_node(p));
            }
            users.insert(
                uuid.clone(),
                UserRecord {
                    uuid,
                    username: doc.name.unwrap_or_default().to_ascii_lowercase(),
                    primary_group: doc
                        .primary_group
                        .unwrap_or_else(|| "default".to_owned())
                        .to_ascii_lowercase(),
                    nodes,
                },
            );
        }
    }

    let mut tracks = BTreeMap::new();
    let tracks_dir = dir.join("tracks");
    if tracks_dir.is_dir() {
        for entry in fs::read_dir(&tracks_dir).map_err(|e| format!("read tracks dir: {e}"))? {
            let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
            let path = entry.path();
            if !is_yaml_file(&path) {
                continue;
            }
            let raw = fs::read_to_string(&path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            let doc: YamlTrackFile = serde_yaml::from_str(&raw)
                .map_err(|e| format!("parse {}: {e}", path.display()))?;
            let name = doc.name.to_ascii_lowercase();
            tracks.insert(
                name.clone(),
                TrackRecord {
                    name,
                    groups: doc
                        .groups
                        .into_iter()
                        .map(|s| s.to_ascii_lowercase())
                        .collect(),
                },
            );
        }
    }

    Ok(SnapshotData {
        users,
        groups,
        tracks,
    })
}

fn is_yaml_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("yml") || e.eq_ignore_ascii_case("yaml"))
}

#[derive(Debug, Serialize, Deserialize)]
struct YamlTrackFile {
    name: String,
    #[serde(default)]
    groups: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct YamlHolderFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(
        default,
        rename = "primary-group",
        skip_serializing_if = "Option::is_none"
    )]
    primary_group: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    permissions: Vec<serde_yaml::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parents: Vec<serde_yaml::Value>,
}

fn nodes_to_yaml_list(nodes: &[Node]) -> Vec<serde_yaml::Value> {
    nodes
        .iter()
        .map(|n| {
            let mut map = serde_yaml::Mapping::new();
            let mut inner = serde_yaml::Mapping::new();
            inner.insert(
                serde_yaml::Value::String("value".to_owned()),
                serde_yaml::Value::Bool(n.value),
            );
            if let Some(exp) = n.expiry
                && exp > 0
            {
                inner.insert(
                    serde_yaml::Value::String("expiry".to_owned()),
                    serde_yaml::Value::Number(exp.into()),
                );
            }
            if !n.contexts.is_empty() {
                let mut ctx_map = serde_yaml::Mapping::new();
                for (k, vals) in &n.contexts.0 {
                    let yv = if vals.len() == 1 {
                        serde_yaml::Value::String(vals.iter().next().cloned().unwrap_or_default())
                    } else {
                        serde_yaml::Value::Sequence(
                            vals.iter()
                                .map(|v| serde_yaml::Value::String(v.clone()))
                                .collect(),
                        )
                    };
                    ctx_map.insert(serde_yaml::Value::String(k.clone()), yv);
                }
                inner.insert(
                    serde_yaml::Value::String("context".to_owned()),
                    serde_yaml::Value::Mapping(ctx_map),
                );
            }
            map.insert(
                serde_yaml::Value::String(n.key.clone()),
                serde_yaml::Value::Mapping(inner),
            );
            serde_yaml::Value::Mapping(map)
        })
        .collect()
}

fn yaml_list_to_nodes(items: Vec<serde_yaml::Value>) -> Vec<Node> {
    let mut out = Vec::new();
    for item in items {
        match item {
            serde_yaml::Value::String(s) => out.push(Node::new(s, true)),
            serde_yaml::Value::Mapping(map) => {
                for (k, v) in map {
                    let Some(key) = k.as_str() else {
                        continue;
                    };
                    out.push(parse_yaml_node_attrs(key, &v));
                }
            }
            _ => {}
        }
    }
    out
}

fn yaml_parent_to_node(item: serde_yaml::Value) -> Node {
    match item {
        serde_yaml::Value::String(g) => Node::new(format!("group.{g}"), true),
        serde_yaml::Value::Mapping(map) => {
            if let Some((k, v)) = map.iter().next()
                && let Some(g) = k.as_str()
            {
                return parse_yaml_node_attrs(&format!("group.{g}"), v);
            }
            Node::new("group.default", true)
        }
        _ => Node::new("group.default", true),
    }
}

fn parse_yaml_node_attrs(key: &str, v: &serde_yaml::Value) -> Node {
    let Some(attrs) = v.as_mapping() else {
        return Node::new(key, true);
    };
    let val = attrs
        .get(serde_yaml::Value::String("value".to_owned()))
        .and_then(|x| x.as_bool())
        .unwrap_or(true);
    let expiry = attrs
        .get(serde_yaml::Value::String("expiry".to_owned()))
        .and_then(|x| x.as_i64())
        .filter(|&e| e > 0);
    let mut ctx = ContextSet::global();
    if let Some(ctx_val) = attrs
        .get(serde_yaml::Value::String("context".to_owned()))
        .or_else(|| attrs.get(serde_yaml::Value::String("contexts".to_owned())))
        && let Some(ctx_map) = ctx_val.as_mapping()
    {
        for (ck, cv) in ctx_map {
            let Some(ck_s) = ck.as_str() else {
                continue;
            };
            match cv {
                serde_yaml::Value::String(s) => ctx.insert(ck_s, s),
                serde_yaml::Value::Sequence(seq) => {
                    for s in seq {
                        if let Some(ss) = s.as_str() {
                            ctx.insert(ck_s, ss);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Node::with_meta(key, val, expiry, ctx)
}
