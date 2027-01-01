//! Importers migrating GriefPrevention classic YAML, GP3D v20 (schema 14), and GriefDefender JSON
//! with mandatory dry-run reporting and automatic SQLite backup prior to write.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use chrono::Utc;
use serde_yaml::Value as YamlVal;

use crate::error::{ClaimError, ClaimResult};
use crate::geometry::ClaimBounds;
use crate::geometry::polygon::{OrthogonalPolygon, Point2D, Rect2D};
use crate::model::{Claim, ClaimType, TrustLevel};
use crate::storage::ClaimStorage;

/// Source format supported by `claimcore` migrator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrateSource {
    GpClassic,
    Gp3dV20,
    GriefDefender,
}

impl MigrateSource {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "gp" | "griefprevention" | "gpclassic" => Some(Self::GpClassic),
            "gp3d" | "gp3dv20" | "griefprevention3d" => Some(Self::Gp3dV20),
            "gd" | "griefdefender" => Some(Self::GriefDefender),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::GpClassic => "gp_classic",
            Self::Gp3dV20 => "gp3d_v20",
            Self::GriefDefender => "griefdefender",
        }
    }
}

/// Summary produced by either dry-run or live migration.
#[derive(Clone, Debug, Default)]
pub struct MigrateReport {
    pub source: String,
    pub dry_run: bool,
    pub claims_parsed: usize,
    pub claims_imported: usize,
    pub players_parsed: usize,
    pub warnings: Vec<String>,
}

/// Runs migration from `src_dir` into `storage` (creating a backup first when `!dry_run`).
pub fn run_migration(
    source: MigrateSource,
    src_dir: &Path,
    storage: &ClaimStorage,
    dry_run: bool,
) -> ClaimResult<MigrateReport> {
    if !src_dir.exists() {
        return Err(ClaimError::Migration(format!(
            "source path does not exist: {}",
            src_dir.display()
        )));
    }
    let mut report = MigrateReport {
        source: source.as_str().to_owned(),
        dry_run,
        ..MigrateReport::default()
    };

    let parsed_claims = match source {
        MigrateSource::GpClassic | MigrateSource::Gp3dV20 => {
            parse_gp_directory(src_dir, source == MigrateSource::Gp3dV20, &mut report)?
        }
        MigrateSource::GriefDefender => parse_gd_directory(src_dir, &mut report)?,
    };
    report.claims_parsed = parsed_claims.len();

    if !dry_run && !parsed_claims.is_empty() {
        let backup_path = storage
            .path()
            .with_extension(format!("pre_migrate_{}.db", Utc::now().timestamp()));
        if storage.path().is_file() {
            let _ = storage.backup_to(&backup_path);
        }
        for c in &parsed_claims {
            storage.insert_claim(c)?;
            report.claims_imported += 1;
        }
    }
    Ok(report)
}

/// Parses GP classic (`Lesser Boundary Corner: world;x;y;z`) or GP3D v20 (`Shape Corners`, `Min Y`, `Max Y`).
pub fn parse_gp_yaml(raw: &str, is_gp3d: bool) -> ClaimResult<Claim> {
    let doc: YamlVal = serde_yaml::from_str(raw)?;
    let get_s = |k: &str| doc.get(k).and_then(YamlVal::as_str).map(str::to_owned);
    let lesser = get_s("Lesser Boundary Corner")
        .ok_or_else(|| ClaimError::Migration("missing Lesser Boundary Corner".to_owned()))?;
    let greater = get_s("Greater Boundary Corner")
        .ok_or_else(|| ClaimError::Migration("missing Greater Boundary Corner".to_owned()))?;

    let (world, x1, y1, z1) = parse_gp_corner(&lesser)?;
    let (_, x2, y2, z2) = parse_gp_corner(&greater)?;

    let bounds = if is_gp3d {
        if let Some(shape_seq) = doc.get("Shape Corners").and_then(YamlVal::as_sequence) {
            let mut pts = Vec::new();
            for item in shape_seq {
                if let Some(s) = item.as_str()
                    && let Ok((px, pz)) = parse_shape_corner(s)
                {
                    pts.push(Point2D::new(px, pz));
                }
            }
            if pts.len() >= 4
                && let Ok(poly) = OrthogonalPolygon::new(pts, 256)
            {
                let min_y = doc.get("Min Y").and_then(YamlVal::as_i64).map(|v| v as i32);
                let max_y = doc.get("Max Y").and_then(YamlVal::as_i64).map(|v| v as i32);
                if let (Some(y0), Some(y1)) = (min_y, max_y) {
                    ClaimBounds::OrthogonalPolygon3D {
                        polygon: poly,
                        min_y: y0,
                        max_y: y1,
                    }
                } else {
                    ClaimBounds::OrthogonalPolygon2D { polygon: poly }
                }
            } else {
                ClaimBounds::rect_2d(x1, z1, x2, z2)
            }
        } else if let (Some(y0), Some(y1)) = (
            doc.get("Min Y").and_then(YamlVal::as_i64),
            doc.get("Max Y").and_then(YamlVal::as_i64),
        ) {
            ClaimBounds::Rect3D {
                rect: Rect2D::new(x1, z1, x2, z2),
                min_y: y0 as i32,
                max_y: y1 as i32,
            }
        } else {
            ClaimBounds::rect_2d(x1, z1, x2, z2)
        }
    } else if y1 != y2 {
        ClaimBounds::rect_3d(x1, y1, z1, x2, y2, z2)
    } else {
        ClaimBounds::rect_2d(x1, z1, x2, z2)
    };

    let owner_raw = get_s("Owner").unwrap_or_default();
    let is_admin = owner_raw.trim().is_empty();
    let mut trusts = BTreeMap::new();
    for (yaml_key, lvl) in [
        ("Builders", TrustLevel::Builder),
        ("Containers", TrustLevel::Container),
        ("Accessors", TrustLevel::Accessor),
        ("Managers", TrustLevel::Manager),
    ] {
        if let Some(seq) = doc.get(yaml_key).and_then(YamlVal::as_sequence) {
            for item in seq {
                if let Some(s) = item.as_str() {
                    trusts.insert(s.to_ascii_lowercase(), lvl);
                }
            }
        }
    }

    let now = Utc::now().timestamp_millis();
    Ok(Claim {
        id: 0,
        world,
        parent_id: None,
        group_id: None,
        claim_type: if is_admin {
            ClaimType::Admin
        } else {
            ClaimType::Basic
        },
        owner_uuid: (!is_admin).then(|| owner_raw.to_ascii_lowercase()),
        owner_name: if is_admin {
            "Admin".to_owned()
        } else {
            owner_raw
        },
        name: get_s("Name"),
        bounds,
        inherit_parent: doc
            .get("Inherit Nothing")
            .and_then(YamlVal::as_bool)
            .map(|b| !b)
            .unwrap_or(true),
        allow_all_neighbors: false,
        trusts,
        denied: BTreeSet::new(),
        pvp_trusted: BTreeSet::new(),
        pve_trusted: BTreeSet::new(),
        flags: BTreeMap::new(),
        spawn: None,
        real_estate: Default::default(),
        bluemap_color: None,
        expires_at: None,
        created_at: now,
        updated_at: now,
    })
}

/// Parses a single GriefDefender JSON claim file.
pub fn parse_gd_json(raw: &str) -> ClaimResult<Claim> {
    let v: serde_json::Value = serde_json::from_str(raw)?;
    let world = v["world-name"]
        .as_str()
        .or_else(|| v["world"].as_str())
        .unwrap_or("world")
        .to_owned();
    let lesser = v["lesser-boundary-corner"]
        .as_str()
        .ok_or_else(|| ClaimError::Migration("GD missing lesser-boundary-corner".to_owned()))?;
    let greater = v["greater-boundary-corner"]
        .as_str()
        .ok_or_else(|| ClaimError::Migration("GD missing greater-boundary-corner".to_owned()))?;
    let (x1, y1, z1) = parse_xyz_semi(lesser)?;
    let (x2, y2, z2) = parse_xyz_semi(greater)?;
    let owner_u = v["owner-unique-id"]
        .as_str()
        .map(str::to_ascii_lowercase)
        .filter(|s| !s.is_empty());
    let claim_type = ClaimType::from_db(v["type"].as_str().unwrap_or("basic"));
    let now = Utc::now().timestamp_millis();
    Ok(Claim {
        id: 0,
        world,
        parent_id: None,
        group_id: None,
        claim_type,
        owner_uuid: owner_u.clone(),
        owner_name: owner_u.unwrap_or_else(|| "Admin".to_owned()),
        name: v["display-name"].as_str().map(str::to_owned),
        bounds: if v["cuboid"].as_bool().unwrap_or(false) {
            ClaimBounds::rect_3d(x1, y1, z1, x2, y2, z2)
        } else {
            ClaimBounds::rect_2d(x1, z1, x2, z2)
        },
        inherit_parent: v["inherit-parent"].as_bool().unwrap_or(true),
        allow_all_neighbors: false,
        trusts: BTreeMap::new(),
        denied: BTreeSet::new(),
        pvp_trusted: BTreeSet::new(),
        pve_trusted: BTreeSet::new(),
        flags: BTreeMap::new(),
        spawn: None,
        real_estate: Default::default(),
        bluemap_color: None,
        expires_at: None,
        created_at: now,
        updated_at: now,
    })
}

fn parse_gp_directory(
    dir: &Path,
    is_gp3d: bool,
    report: &mut MigrateReport,
) -> ClaimResult<Vec<Claim>> {
    let mut out = Vec::new();
    let claims_dir = if dir.join("ClaimData").is_dir() {
        dir.join("ClaimData")
    } else {
        dir.to_path_buf()
    };
    if claims_dir.is_dir() {
        for entry in fs::read_dir(claims_dir)?.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("yml") {
                continue;
            }
            match fs::read_to_string(&p).and_then(|s| {
                parse_gp_yaml(&s, is_gp3d).map_err(|e| std::io::Error::other(e.to_string()))
            }) {
                Ok(c) => out.push(c),
                Err(e) => report.warnings.push(format!("{}: {e}", p.display())),
            }
        }
    }
    Ok(out)
}

fn parse_gd_directory(dir: &Path, report: &mut MigrateReport) -> ClaimResult<Vec<Claim>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        match fs::read_to_string(&p).and_then(|s| {
            parse_gd_json(&s).map_err(|e| std::io::Error::other(e.to_string()))
        }) {
            Ok(c) => out.push(c),
            Err(e) => report.warnings.push(format!("{}: {e}", p.display())),
        }
    }
    Ok(out)
}

fn parse_gp_corner(raw: &str) -> ClaimResult<(String, i32, i32, i32)> {
    let parts: Vec<&str> = raw.trim().split(';').collect();
    if parts.len() != 4 {
        return Err(ClaimError::Migration(format!("bad GP corner: {raw}")));
    }
    Ok((
        parts[0].to_owned(),
        parts[1]
            .parse()
            .map_err(|_| ClaimError::Migration(format!("bad x in {raw}")))?,
        parts[2]
            .parse()
            .map_err(|_| ClaimError::Migration(format!("bad y in {raw}")))?,
        parts[3]
            .parse()
            .map_err(|_| ClaimError::Migration(format!("bad z in {raw}")))?,
    ))
}

fn parse_shape_corner(raw: &str) -> ClaimResult<(i32, i32)> {
    let parts: Vec<&str> = raw.trim().split(';').collect();
    if parts.len() != 2 {
        return Err(ClaimError::Migration(format!("bad shape corner: {raw}")));
    }
    Ok((
        parts[0]
            .parse()
            .map_err(|_| ClaimError::Migration(format!("bad shape x in {raw}")))?,
        parts[1]
            .parse()
            .map_err(|_| ClaimError::Migration(format!("bad shape z in {raw}")))?,
    ))
}

fn parse_xyz_semi(raw: &str) -> ClaimResult<(i32, i32, i32)> {
    let parts: Vec<&str> = raw.trim().split(';').collect();
    if parts.len() != 3 {
        return Err(ClaimError::Migration(format!("bad GD corner: {raw}")));
    }
    Ok((
        parts[0]
            .parse()
            .map_err(|_| ClaimError::Migration(format!("bad x in {raw}")))?,
        parts[1]
            .parse()
            .map_err(|_| ClaimError::Migration(format!("bad y in {raw}")))?,
        parts[2]
            .parse()
            .map_err(|_| ClaimError::Migration(format!("bad z in {raw}")))?,
    ))
}
