//! Core domain model types for `claimcore`.

pub mod index;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::geometry::ClaimBounds;

/// Claim identifier assigned monotonically by SQLite.
pub type ClaimId = i64;

/// Hierarchical claim classification inspired by GriefDefender & GP3D v20.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClaimType {
    Wilderness,
    #[default]
    Basic,
    Subdivision,
    Town,
    Plot,
    Admin,
    Temporary,
}

impl ClaimType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wilderness => "wilderness",
            Self::Basic => "basic",
            Self::Subdivision => "subdivision",
            Self::Town => "town",
            Self::Plot => "plot",
            Self::Admin => "admin",
            Self::Temporary => "temporary",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw.to_ascii_lowercase().as_str() {
            "wilderness" => Self::Wilderness,
            "subdivision" => Self::Subdivision,
            "town" => Self::Town,
            "plot" => Self::Plot,
            "admin" => Self::Admin,
            "temporary" => Self::Temporary,
            _ => Self::Basic,
        }
    }
}

/// Ordered trust hierarchy (`Manager` > `Builder` > `Resident` > `Container` > `Accessor` > `Neighbor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrustLevel {
    Neighbor = 1,
    Accessor = 2,
    Container = 3,
    Resident = 4,
    Builder = 5,
    Manager = 6,
}

impl TrustLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Neighbor => "neighbor",
            Self::Accessor => "accessor",
            Self::Container => "container",
            Self::Resident => "resident",
            Self::Builder => "builder",
            Self::Manager => "manager",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "neighbor" | "neighbour" => Some(Self::Neighbor),
            "accessor" | "access" | "at" => Some(Self::Accessor),
            "container" | "containers" | "ct" => Some(Self::Container),
            "resident" => Some(Self::Resident),
            "builder" | "build" | "trust" | "t" => Some(Self::Builder),
            "manager" | "manage" | "permission" | "pt" => Some(Self::Manager),
            _ => None,
        }
    }

    pub fn satisfies(self, required: TrustLevel) -> bool {
        self >= required
    }
}

/// Trust entry subject key: player UUID string, `public`, `group:<name>`, or `perm:<node>`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TrustSubject(pub String);

impl TrustSubject {
    pub fn player(uuid: &str) -> Self {
        Self(uuid.to_ascii_lowercase())
    }

    pub fn public() -> Self {
        Self("public".to_owned())
    }

    pub fn group(name: &str) -> Self {
        Self(format!("group:{}", name.to_ascii_lowercase()))
    }

    pub fn perm(node: &str) -> Self {
        Self(format!("perm:{}", node.to_ascii_lowercase()))
    }
}

/// Spawn teleport target associated with a claim.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClaimSpawn {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
    pub pitch: f32,
}

/// Real estate lease/sale metadata (Phase 3, inert unless module enabled).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RealEstateState {
    pub for_sale: bool,
    pub sale_price: f64,
    pub for_rent: bool,
    pub rent_price: f64,
    pub rent_period_secs: u64,
    pub tenant_uuid: Option<String>,
    pub rent_expires_at: Option<i64>,
    pub bank_balance: f64,
    pub tax_owed: f64,
    pub tax_debt_cycles: u32,
}

/// Full in-memory claim record.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Claim {
    pub id: ClaimId,
    pub world: String,
    pub parent_id: Option<ClaimId>,
    pub group_id: Option<String>,
    pub claim_type: ClaimType,
    pub owner_uuid: Option<String>,
    pub owner_name: String,
    pub name: Option<String>,
    pub bounds: ClaimBounds,
    pub inherit_parent: bool,
    pub allow_all_neighbors: bool,
    pub trusts: BTreeMap<String, TrustLevel>,
    pub denied: BTreeSet<String>,
    pub pvp_trusted: BTreeSet<String>,
    pub pve_trusted: BTreeSet<String>,
    pub flags: BTreeMap<String, String>,
    pub spawn: Option<ClaimSpawn>,
    pub real_estate: RealEstateState,
    pub bluemap_color: Option<String>,
    pub expires_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Claim {
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("#{}", self.id))
    }

    pub fn is_admin(&self) -> bool {
        self.claim_type == ClaimType::Admin
    }

    pub fn is_owner(&self, uuid: &str) -> bool {
        !self.is_admin()
            && self
                .owner_uuid
                .as_deref()
                .is_some_and(|o| o.eq_ignore_ascii_case(uuid))
    }

    pub fn effective_depth(&self) -> u8 {
        if self.parent_id.is_some() {
            match self.claim_type {
                ClaimType::Subdivision | ClaimType::Plot => 2,
                _ => 1,
            }
        } else {
            0
        }
    }

    pub fn is_denied(&self, uuid: &str) -> bool {
        self.denied.contains(&uuid.to_ascii_lowercase())
    }

    pub fn direct_trust(&self, uuid: &str, groups: &[String]) -> Option<TrustLevel> {
        let lower = uuid.to_ascii_lowercase();
        let mut best: Option<TrustLevel> = self.trusts.get(&lower).copied();
        if let Some(pub_lvl) = self.trusts.get("public").copied() {
            best = Some(best.map_or(pub_lvl, |b| b.max(pub_lvl)));
        }
        for g in groups {
            let key = format!("group:{}", g.to_ascii_lowercase());
            if let Some(gl) = self.trusts.get(&key).copied() {
                best = Some(best.map_or(gl, |b| b.max(gl)));
            }
        }
        best
    }
}

/// Persistent per-player claim block account & UX preferences.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlayerClaimAccount {
    pub uuid: String,
    pub last_name: String,
    pub accrued_blocks: i64,
    pub bonus_blocks: i64,
    pub last_seen_ms: i64,
    pub onboarding_seen: bool,
    pub visualizer_enabled: bool,
    pub visualizer_mode: String,
    pub border_titles_enabled: bool,
    pub enter_alerts_enabled: bool,
    pub language: String,
    pub auto_trust_enabled: bool,
    pub auto_trust_defaults: BTreeMap<String, TrustLevel>,
}

impl PlayerClaimAccount {
    pub fn new(uuid: String, name: String, initial_blocks: i64, now_ms: i64, lang: &str) -> Self {
        Self {
            uuid: uuid.to_ascii_lowercase(),
            last_name: name,
            accrued_blocks: initial_blocks,
            bonus_blocks: 0,
            last_seen_ms: now_ms,
            onboarding_seen: false,
            visualizer_enabled: true,
            visualizer_mode: "fake_block".to_owned(),
            border_titles_enabled: true,
            enter_alerts_enabled: true,
            language: lang.to_owned(),
            auto_trust_enabled: true,
            auto_trust_defaults: BTreeMap::new(),
        }
    }

    pub fn total_blocks(&self) -> i64 {
        self.accrued_blocks.saturating_add(self.bonus_blocks)
    }
}

/// Audit log row stored in `claim_logs` (`ClaimLog` synthesis).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClaimLogEntry {
    pub id: i64,
    pub claim_id: ClaimId,
    pub world: String,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub actor_uuid: Option<String>,
    pub actor_name: String,
    pub action: String,
    pub detail: String,
    pub created_at: i64,
}

/// Shop transaction log row stored in `shop_tx` (`GPShop` synthesis).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShopTxEntry {
    pub id: i64,
    pub player_uuid: String,
    pub player_name: String,
    pub tx_type: String, // "buy" | "sell" | "transfer_out" | "transfer_in"
    pub quantity: i64,
    pub currency: String,
    pub price: f64,
    pub created_at: i64,
}

/// Pending death drop protection cluster (`GP` synthesis).
#[derive(Clone, Debug)]
pub struct PendingDropCluster {
    pub world: String,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub owner_uuid: String,
    pub expires_at_ms: i64,
}
