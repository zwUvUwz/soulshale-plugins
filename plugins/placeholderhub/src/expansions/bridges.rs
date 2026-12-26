//! 8 Service-Delegated Bridge expansions:
//! `luckperms`, `vault`, `pointsapi`, `chunky`, `playerstats`, `spark`, `viaversion`, `worldguard`.

use uuid::Uuid;

use crate::config::HubConfig;
use crate::registry::{Expansion, ExpansionRegistry, GroupField, ProtectionKind, ResolveEnv};

/// Registers the 8 Service-Delegated Bridge expansions.
pub fn register(registry: &ExpansionRegistry) {
    registry.register(Box::new(LuckPermsExpansion), true);
    registry.register(Box::new(VaultExpansion), true);
    registry.register(Box::new(PointsApiExpansion), true);
    registry.register(Box::new(ChunkyExpansion), true);
    registry.register(Box::new(PlayerStatsExpansion), true);
    registry.register(Box::new(SparkExpansion), true);
    registry.register(Box::new(ViaVersionExpansion), true);
    registry.register(Box::new(WorldGuardExpansion), true);
}

fn format_commas_f64(val: f64, decimals: usize) -> String {
    let s = format!("{val:.decimals$}");
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", s.as_str()),
    };
    let (int_p, frac_p) = match rest.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (rest, None),
    };
    let mut grouped = String::with_capacity(int_p.len() + int_p.len() / 3);
    for (idx, ch) in int_p.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let grouped: String = grouped.chars().rev().collect();
    match frac_p {
        Some(f) => format!("{neg}{grouped}.{f}"),
        None => format!("{neg}{grouped}"),
    }
}

fn format_short_number(val: f64) -> String {
    let abs = val.abs();
    if abs >= 1_000_000_000.0 {
        format!("{:.2}B", val / 1_000_000_000.0)
    } else if abs >= 1_000_000.0 {
        format!("{:.2}M", val / 1_000_000.0)
    } else if abs >= 1_000.0 {
        format!("{:.2}K", val / 1_000.0)
    } else {
        format!("{val:.2}")
    }
}

// -----------------------------------------------------------------------------
// 18. luckperms (delegates to GroupsSpec / permcore.v1)
// -----------------------------------------------------------------------------
struct LuckPermsExpansion;

impl Expansion for LuckPermsExpansion {
    fn id(&self) -> &'static str {
        "luckperms"
    }
    fn description(&self) -> &'static str {
        "Delegates to GroupsSpec / permcore.v1 for groups, prefixes, suffixes, and meta"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        // First give external provider a shot if someone else registered it.
        if let Some(v) = env.external_placeholder("luckperms", params, player) {
            return Some(v);
        }
        let uuid = player?;
        if let Some(meta_key) = params.strip_prefix("meta_") {
            return env
                .group_value(uuid, GroupField::Meta(meta_key))
                .or_else(|| Some(String::new()));
        }
        if let Some(group) = params.strip_prefix("in_group_") {
            let in_g = env
                .groups_of(uuid)
                .iter()
                .any(|g| g.eq_ignore_ascii_case(group));
            return Some(cfg.format_bool(in_g).to_owned());
        }
        if let Some(node) = params.strip_prefix("has_permission_") {
            let has = env.has_permission(uuid, node).unwrap_or(false);
            return Some(cfg.format_bool(has).to_owned());
        }
        match params {
            "prefix" => Some(env.group_value(uuid, GroupField::Prefix).unwrap_or_default()),
            "suffix" => Some(env.group_value(uuid, GroupField::Suffix).unwrap_or_default()),
            "primary_group_name" | "highest_group_by_weight" => Some(
                env.group_value(uuid, GroupField::PrimaryGroup)
                    .or_else(|| env.groups_of(uuid).into_iter().next())
                    .unwrap_or_default(),
            ),
            "groups" => Some(env.groups_of(uuid).join(", ")),
            _ => None,
        }
    }
}

// -----------------------------------------------------------------------------
// 19. vault (delegates to EconomySpec / GroupsSpec)
// -----------------------------------------------------------------------------
struct VaultExpansion;

impl Expansion for VaultExpansion {
    fn id(&self) -> &'static str {
        "vault"
    }
    fn description(&self) -> &'static str {
        "Delegates to EconomySpec and GroupsSpec for balances, ranks, prefixes, and suffixes"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        if let Some(v) = env.external_placeholder("vault", params, player) {
            return Some(v);
        }
        match params {
            "currency_name" => return env.economy_currency_name("", false),
            "currency_name_plural" => return env.economy_currency_name("", true),
            _ => {}
        }
        let uuid = player?;
        if let Some(group) = params.strip_prefix("in_group_") {
            let in_g = env
                .groups_of(uuid)
                .iter()
                .any(|g| g.eq_ignore_ascii_case(group));
            return Some(cfg.format_bool(in_g).to_owned());
        }
        // Handle `eco_balance_<N>dp`
        if let Some(rest) = params.strip_prefix("eco_balance_")
            && let Some(dp_str) = rest.strip_suffix("dp")
            && let Ok(dp) = dp_str.parse::<usize>()
        {
            let bal = env.economy_balance(uuid, "")?;
            return Some(format!("{bal:.*}", dp.min(8)));
        }

        match params {
            "eco_balance" | "balance" => env.economy_balance(uuid, "").map(|b| format!("{b:.2}")),
            "eco_balance_formatted" | "balance_formatted" => {
                let bal = env.economy_balance(uuid, "")?;
                env.economy_format("", bal)
                    .or_else(|| Some(format_commas_f64(bal, 2)))
            }
            "eco_balance_fixed" | "balance_fixed" => {
                env.economy_balance(uuid, "").map(|b| format!("{}", b.floor() as i64))
            }
            "eco_balance_commas" | "balance_commas" => {
                env.economy_balance(uuid, "").map(|b| format_commas_f64(b, 2))
            }
            "eco_balance_short" | "balance_short" => {
                env.economy_balance(uuid, "").map(format_short_number)
            }
            "has_account" => Some(cfg.format_bool(env.economy_has_account(uuid).unwrap_or(false)).to_owned()),
            "prefix" => Some(env.group_value(uuid, GroupField::Prefix).unwrap_or_default()),
            "suffix" => Some(env.group_value(uuid, GroupField::Suffix).unwrap_or_default()),
            "rank" => Some(
                env.group_value(uuid, GroupField::PrimaryGroup)
                    .or_else(|| env.groups_of(uuid).into_iter().next())
                    .unwrap_or_default(),
            ),
            "groups" => Some(env.groups_of(uuid).join(", ")),
            _ => None,
        }
    }
}

// -----------------------------------------------------------------------------
// 20. pointsapi (delegates to pointledger.v1 / playerpoints placeholders)
// -----------------------------------------------------------------------------
struct PointsApiExpansion;

impl Expansion for PointsApiExpansion {
    fn id(&self) -> &'static str {
        "pointsapi"
    }
    fn description(&self) -> &'static str {
        "Delegates to pointledger.v1 / playerpoints for secondary integer points currency"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        env.pointledger_value(player, params)
            .or_else(|| env.external_placeholder("playerpoints", params, player))
            .or_else(|| env.external_placeholder("pointsapi", params, player))
            .or_else(|| match params {
                "points" | "points_formatted" | "points_shorthand" => Some("0".to_owned()),
                _ => None,
            })
    }
}

// -----------------------------------------------------------------------------
// 21. chunky (delegates to chunkforge)
// -----------------------------------------------------------------------------
struct ChunkyExpansion;

impl Expansion for ChunkyExpansion {
    fn id(&self) -> &'static str {
        "chunky"
    }
    fn description(&self) -> &'static str {
        "Delegates to chunkforge pregeneration status placeholders"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        env.external_placeholder("chunky", params, player)
            .or_else(|| env.external_placeholder("chunkforge", params, player))
    }
}

// -----------------------------------------------------------------------------
// 22. playerstats (delegates to statboard, falls back to player snapshot stats)
// -----------------------------------------------------------------------------
struct PlayerStatsExpansion;

impl Expansion for PlayerStatsExpansion {
    fn id(&self) -> &'static str {
        "playerstats"
    }
    fn description(&self) -> &'static str {
        "Delegates to statboard or computes core player stats from snapshot"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        if let Some(v) = env.external_placeholder("statboard", params, player) {
            return Some(v);
        }
        let p = env.player_snapshot(player?)?;
        let key = params.strip_prefix("me_").unwrap_or(params);
        let get = |k: &str| p.stats.get(k).copied().unwrap_or(0);
        match key {
            "deaths" => Some(get("minecraft:custom:minecraft:deaths").to_string()),
            "kills" | "player_kills" => {
                Some(get("minecraft:custom:minecraft:player_kills").to_string())
            }
            "mob_kills" => Some(get("minecraft:custom:minecraft:mob_kills").to_string()),
            "jumps" => Some(get("minecraft:custom:minecraft:jump").to_string()),
            "playtime" => {
                let secs = i64::from(get("minecraft:custom:minecraft:play_time")) / 20;
                Some(secs.to_string())
            }
            "hours_played" => {
                let hours = i64::from(get("minecraft:custom:minecraft:play_time")) / (20 * 3600);
                Some(hours.to_string())
            }
            "blocks_broken" => {
                let sum: i64 = p
                    .stats
                    .iter()
                    .filter(|(k, _)| k.starts_with("minecraft:mined:"))
                    .map(|(_, &v)| i64::from(v))
                    .sum();
                Some(sum.to_string())
            }
            _ => None,
        }
    }
}

// -----------------------------------------------------------------------------
// 23. spark (TPS / MSPT / RAM via soulshale.server)
// -----------------------------------------------------------------------------
struct SparkExpansion;

impl Expansion for SparkExpansion {
    fn id(&self) -> &'static str {
        "spark"
    }
    fn description(&self) -> &'static str {
        "TPS, MSPT percentiles, and memory metrics via soulshale.server"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        _player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let m = env.server_metrics();
        let mib = |b: u64| b / (1024 * 1024);
        Some(match params {
            "tps" => format!("{:.1}, {:.1}, {:.1}", m.tps_1, m.tps_5, m.tps_15),
            "tps_5s" | "tps_10s" => format!("{:.1}", m.tps),
            "tps_1m" => format!("{:.1}", m.tps_1),
            "tps_5m" => format!("{:.1}", m.tps_5),
            "tps_15m" => format!("{:.1}", m.tps_15),
            "tickduration" => format!("{:.2}", m.mspt),
            "tickduration_min" => format!("{:.2}", m.mspt_min),
            "tickduration_max" => format!("{:.2}", m.mspt_max),
            "tickduration_median" => format!("{:.2}", m.mspt_median),
            "tickduration_95p" => format!("{:.2}", m.mspt_p95),
            "memory_used" => format!("{} MB", mib(m.ram_used_bytes)),
            "memory_free" => format!("{} MB", mib(m.ram_free_bytes)),
            "memory_total" => format!("{} MB", mib(m.ram_total_bytes)),
            "memory_max" => format!("{} MB", mib(m.ram_max_bytes)),
            "memory_percent" => {
                if m.ram_max_bytes == 0 {
                    "0".to_owned()
                } else {
                    format!(
                        "{:.1}",
                        (m.ram_used_bytes as f64 / m.ram_max_bytes as f64) * 100.0
                    )
                }
            }
            "cpu_system" | "cpu_process" => {
                let pct = if m.tick_rate > 0.0 {
                    ((m.mspt / (1000.0 / m.tick_rate)) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                format!("{pct:.1}")
            }
            _ => return None,
        })
    }
}

// -----------------------------------------------------------------------------
// 24. viaversion (client protocol version via soulshale.players::ClientInfo)
// -----------------------------------------------------------------------------
struct ViaVersionExpansion;

impl Expansion for ViaVersionExpansion {
    fn id(&self) -> &'static str {
        "viaversion"
    }
    fn description(&self) -> &'static str {
        "Client protocol and game version via soulshale.players::ClientInfo"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        _cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        let srv = env.server_metrics();
        match params {
            "server_version" => return Some(srv.version),
            "server_protocol" => return Some(srv.protocol.to_string()),
            _ => {}
        }
        let p = env.player_snapshot(player?)?;
        Some(match params {
            "player_protocol_version" => {
                if p.client_version.is_empty() {
                    srv.version
                } else {
                    p.client_version
                }
            }
            "player_protocol_id" => {
                if p.protocol == 0 {
                    srv.protocol.to_string()
                } else {
                    p.protocol.to_string()
                }
            }
            "player_version" => {
                if p.client_version.is_empty() {
                    srv.version
                } else {
                    p.client_version
                }
            }
            "player_edition" => if p.edition == 1 { "Bedrock" } else { "Java" }.to_owned(),
            _ => return None,
        })
    }
}

// -----------------------------------------------------------------------------
// 25. worldguard (region / build checks via soulshale.services::PROTECTION)
// -----------------------------------------------------------------------------
struct WorldGuardExpansion;

impl Expansion for WorldGuardExpansion {
    fn id(&self) -> &'static str {
        "worldguard"
    }
    fn description(&self) -> &'static str {
        "Delegates build/region protection queries to soulshale.services::PROTECTION"
    }
    fn resolve(
        &self,
        env: &dyn ResolveEnv,
        cfg: &HubConfig,
        player: Option<Uuid>,
        params: &str,
    ) -> Option<String> {
        if let Some(v) = env.external_placeholder("worldguard", params, player) {
            return Some(v);
        }
        let uuid = player?;
        match params {
            "build_allowed" | "may_place" => {
                let allowed = env.protection_may(uuid, ProtectionKind::Place).unwrap_or(true);
                Some(cfg.format_bool(allowed).to_owned())
            }
            "may_break" => {
                let allowed = env.protection_may(uuid, ProtectionKind::Break).unwrap_or(true);
                Some(cfg.format_bool(allowed).to_owned())
            }
            "may_interact" => {
                let allowed = env.protection_may(uuid, ProtectionKind::Interact).unwrap_or(true);
                Some(cfg.format_bool(allowed).to_owned())
            }
            "may_enter" => {
                let allowed = env.protection_may(uuid, ProtectionKind::Enter).unwrap_or(true);
                Some(cfg.format_bool(allowed).to_owned())
            }
            "region_name" => Some("__global__".to_owned()),
            "region_owner" => Some(String::new()),
            _ => None,
        }
    }
}
