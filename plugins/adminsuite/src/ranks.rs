//! CMI Ranks & Auto-Rankup engine (`CMI/Settings/Ranks.yml`).

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_yaml::Value;

/// Single stat requirement parsed from `StatsRequirements` (e.g. `PlayTime:3600`, `MonsterKills:zombie:10`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatRequirement {
    /// Stat name (lowercase, e.g. `playtime`, `monsterkills`, `blocksmined`).
    pub stat: String,
    /// Optional sub-stat (e.g. `zombie`, `diamond_ore`).
    pub sub_stat: Option<String>,
    /// Required minimum amount (seconds for `PlayTime`).
    pub amount: i64,
}

/// Single permission requirement (`node:OptionalLabel`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermRequirement {
    /// Permission node (e.g. `cmi.command.fly`).
    pub node: String,
    /// Human-readable display label.
    pub label: String,
}

/// Single item requirement (`material[:data]:amount`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRequirement {
    /// Material name (e.g. `stone`, `book`).
    pub material: String,
    /// Required count.
    pub amount: u32,
}

/// Rank definition parsed from `Settings/Ranks.yml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RankDef {
    /// Canonical rank key (e.g. `Newbie`, `Branch1`).
    pub name: String,
    /// Enabled flag.
    pub enabled: bool,
    /// Formatted display name.
    pub display_name: String,
    /// Whether this rank can be assigned as a default starting rank.
    pub default_rank: bool,
    /// Whether eligible players auto-rankup into this rank.
    pub auto_rankup: bool,
    /// Whether manual confirmation is requested.
    pub confirmation: bool,
    /// Allowed next ranks from this rank.
    pub next_ranks: Vec<String>,
    /// Economy cost.
    pub money_cost: f64,
    /// Experience level cost.
    pub exp_cost: i64,
    /// Required vote count.
    pub votes: i64,
    /// Required permission nodes.
    pub perm_requirements: Vec<PermRequirement>,
    /// Required stats (including `PlayTime` in seconds).
    pub stat_requirements: Vec<StatRequirement>,
    /// Required items.
    pub item_requirements: Vec<ItemRequirement>,
    /// Commands executed on rankup (`broadcast!`, `cmi ...`, etc.).
    pub commands: Vec<String>,
}

/// Snapshot of player metrics used to evaluate rankup eligibility.
#[derive(Clone, Debug, Default)]
pub struct PlayerRankContext {
    /// Current rank name (or `None` if unassigned).
    pub current_rank: Option<String>,
    /// Total playtime in seconds.
    pub playtime_secs: i64,
    /// Current Vault economy balance.
    pub balance: f64,
    /// Current XP levels.
    pub xp_levels: i64,
    /// Vote count.
    pub votes: i64,
    /// Permission nodes owned by the player (or checked dynamically).
    pub permissions: Vec<String>,
}

/// Result of checking a player's eligibility for a target rank.
#[derive(Clone, Debug, PartialEq)]
pub struct RankupCheck {
    /// Target rank name.
    pub target_rank: String,
    /// Whether every requirement is satisfied.
    pub eligible: bool,
    /// List of unmet requirement descriptions (empty when eligible).
    pub missing: Vec<String>,
}

/// Collection of CMI ranks loaded from `Settings/Ranks.yml`.
#[derive(Clone, Debug, Default)]
pub struct RankRegistry {
    /// Ranks keyed by lowercase rank name.
    pub ranks: BTreeMap<String, RankDef>,
    /// Insertion order of enabled ranks.
    pub order: Vec<String>,
}

impl RankRegistry {
    /// Loads `Settings/Ranks.yml` from `source_dir`.
    #[must_use]
    pub fn load(source_dir: &Path) -> Self {
        let path = source_dir.join("Settings").join("Ranks.yml");
        load_ranks_yaml(&path)
    }

    /// Finds a rank case-insensitively.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&RankDef> {
        self.ranks.get(&name.to_ascii_lowercase())
    }

    /// Returns the first enabled `DefaultRank: true` rank.
    #[must_use]
    pub fn default_rank(&self) -> Option<&RankDef> {
        self.order
            .iter()
            .filter_map(|k| self.ranks.get(k))
            .find(|r| r.enabled && r.default_rank)
    }

    /// Returns the next possible ranks from `current_rank` (or default rank if none).
    #[must_use]
    pub fn next_ranks_for(&self, current_rank: Option<&str>) -> Vec<&RankDef> {
        let Some(cur_name) = current_rank.filter(|s| !s.trim().is_empty()) else {
            return self.default_rank().into_iter().collect();
        };
        let Some(cur) = self.get(cur_name) else {
            return self.default_rank().into_iter().collect();
        };
        cur.next_ranks
            .iter()
            .filter_map(|n| self.get(n))
            .filter(|r| r.enabled)
            .collect()
    }

    /// Evaluates whether `ctx` meets all requirements to rank up into `target_name`.
    #[must_use]
    pub fn check_eligibility(
        &self,
        ctx: &PlayerRankContext,
        target_name: &str,
        has_perm: impl Fn(&str) -> bool,
    ) -> Option<RankupCheck> {
        let target = self.get(target_name)?;
        if !target.enabled {
            return None;
        }
        let mut missing = Vec::new();

        if target.money_cost > 0.0 && ctx.balance < target.money_cost {
            missing.push(format!(
                "Money: {:.2}/{:.2}",
                ctx.balance, target.money_cost
            ));
        }
        if target.exp_cost > 0 && ctx.xp_levels < target.exp_cost {
            missing.push(format!("EXP Levels: {}/{}", ctx.xp_levels, target.exp_cost));
        }
        if target.votes > 0 && ctx.votes < target.votes {
            missing.push(format!("Votes: {}/{}", ctx.votes, target.votes));
        }
        for pr in &target.perm_requirements {
            let owned = has_perm(&pr.node)
                || ctx.permissions.iter().any(|p| p.eq_ignore_ascii_case(&pr.node));
            if !owned {
                missing.push(format!("Permission: {}", pr.label));
            }
        }
        for sr in &target.stat_requirements {
            if sr.stat == "playtime" && ctx.playtime_secs < sr.amount {
                missing.push(format!(
                    "PlayTime: {}s/{}s",
                    ctx.playtime_secs, sr.amount
                ));
            }
        }

        Some(RankupCheck {
            target_rank: target.name.clone(),
            eligible: missing.is_empty(),
            missing,
        })
    }
}

/// Parses CMI's `Settings/Ranks.yml` file.
#[must_use]
pub fn load_ranks_yaml(path: &Path) -> RankRegistry {
    let mut reg = RankRegistry::default();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return reg;
    };
    if raw.trim().is_empty() {
        return reg;
    }
    let Ok(Value::Mapping(root)) = serde_yaml::from_str::<Value>(&raw) else {
        return reg;
    };
    for (k, v) in root {
        let Some(name) = k.as_str() else {
            continue;
        };
        let Some(m) = v.as_mapping() else {
            continue;
        };
        let enabled = m
            .get(Value::String("Enabled".to_owned()))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if !enabled {
            continue;
        }
        let display_name = m
            .get(Value::String("DisplayName".to_owned()))
            .and_then(Value::as_str)
            .unwrap_or(name)
            .to_owned();
        let default_rank = m
            .get(Value::String("DefaultRank".to_owned()))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let auto_rankup = m
            .get(Value::String("AutoRankup".to_owned()))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let confirmation = m
            .get(Value::String("RankupConfirmation".to_owned()))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let money_cost = yaml_f64(m, "MoneyCost").unwrap_or(0.0);
        let exp_cost = yaml_i64(m, "ExpCost").unwrap_or(0);
        let votes = yaml_i64(m, "Votes").unwrap_or(0);
        let next_ranks = yaml_str_list(m, "NextRanks");
        let commands = yaml_str_list(m, "Commands");

        let perm_requirements = yaml_str_list(m, "PermissionRequirement")
            .into_iter()
            .filter_map(|line| {
                let t = line.trim();
                if t.is_empty() {
                    return None;
                }
                let (raw_node, label) = match t.split_once(':') {
                    Some((n, l)) => (n.trim().to_owned(), l.trim().to_owned()),
                    None => (t.to_owned(), t.to_owned()),
                };
                let node = if let Some(rest) = raw_node.strip_prefix("cmi.") {
                    format!("adminsuite.{rest}")
                } else {
                    raw_node
                };
                Some(PermRequirement { node, label })
            })
            .collect();

        let stat_requirements = yaml_str_list(m, "StatsRequirements")
            .into_iter()
            .filter_map(|line| parse_stat_req(&line))
            .collect();

        let item_requirements = yaml_str_list(m, "ItemRequirement")
            .into_iter()
            .filter_map(|line| parse_item_req(&line))
            .collect();

        let key = name.to_ascii_lowercase();
        reg.order.push(key.clone());
        reg.ranks.insert(
            key,
            RankDef {
                name: name.to_owned(),
                enabled,
                display_name,
                default_rank,
                auto_rankup,
                confirmation,
                next_ranks,
                money_cost,
                exp_cost,
                votes,
                perm_requirements,
                stat_requirements,
                item_requirements,
                commands,
            },
        );
    }
    reg
}

fn parse_stat_req(line: &str) -> Option<StatRequirement> {
    let parts: Vec<&str> = line.trim().split(':').collect();
    match parts.as_slice() {
        [stat, amt] => Some(StatRequirement {
            stat: stat.trim().to_ascii_lowercase(),
            sub_stat: None,
            amount: amt.trim().parse::<i64>().ok()?,
        }),
        [stat, sub, amt] => Some(StatRequirement {
            stat: stat.trim().to_ascii_lowercase(),
            sub_stat: Some(sub.trim().to_ascii_lowercase()),
            amount: amt.trim().parse::<i64>().ok()?,
        }),
        _ => None,
    }
}

fn parse_item_req(line: &str) -> Option<ItemRequirement> {
    let parts: Vec<&str> = line.trim().split(':').collect();
    match parts.as_slice() {
        [mat, amt] => Some(ItemRequirement {
            material: mat.trim().to_ascii_uppercase(),
            amount: amt.trim().parse::<u32>().ok()?,
        }),
        [mat, _data, amt] => Some(ItemRequirement {
            material: mat.trim().to_ascii_uppercase(),
            amount: amt.trim().parse::<u32>().ok()?,
        }),
        _ => None,
    }
}

fn yaml_str_list(m: &serde_yaml::Mapping, key: &str) -> Vec<String> {
    m.get(Value::String(key.to_owned()))
        .and_then(Value::as_sequence)
        .map(|s| {
            s.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn yaml_i64(m: &serde_yaml::Mapping, key: &str) -> Option<i64> {
    let v = m.get(Value::String(key.to_owned()))?;
    v.as_i64()
        .or_else(|| v.as_f64().map(|f| f as i64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn yaml_f64(m: &serde_yaml::Mapping, key: &str) -> Option<f64> {
    let v = m.get(Value::String(key.to_owned()))?;
    v.as_f64()
        .or_else(|| v.as_i64().map(|i| i as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}
