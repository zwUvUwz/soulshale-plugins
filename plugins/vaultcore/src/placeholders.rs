//! `vault` placeholder namespace implementing all 15+ Vault 2.0 placeholders
//! plus `%vault_prefix%`, `%vault_suffix%`, and `%vault_rank%` delegating to `Groups`.

use std::sync::Arc;

use soulshale_plugin::abi::Uuid;
use soulshale_plugin::services::{self, Groups, ServicePriority};

use crate::config::{
    format_commas_micros, format_currency_micros, format_fixed_micros, format_raw_micros,
    format_short_micros,
};
use crate::ledger::Ledger;

/// Resolves a single `vault` placeholder parameter string (without `%vault_` / `%`).
///
/// Supports:
/// - `balance`, `balance_formatted`
/// - `eco_balance`, `eco_balance_formatted`, `eco_balance_fixed`, `eco_balance_commas`, `eco_balance_short`
/// - `currency_symbol`
/// - `balance_<player>`, `balance_formatted_<player>`
/// - `ecobalance<0-8>dp`
/// - `top`, `top_<n>`, `top_name_<n>`, `top_amount_<n>`
/// - `prefix`, `suffix`, `rank` (delegated via `Groups` provider callback)
pub fn resolve_vault_placeholder(
    ledger: &Ledger,
    player: Option<Uuid>,
    params: &str,
    groups_lookup: impl Fn(Uuid, GroupMetaKind) -> Option<String>,
) -> Option<String> {
    let cfg = ledger.config().read().clone();
    let player_balance = || -> i128 {
        player
            .and_then(|u| ledger.balance_micros(u, ""))
            .unwrap_or(0)
    };

    match params {
        "balance" | "eco_balance" => Some(format_raw_micros(player_balance())),
        "balance_formatted" | "eco_balance_formatted" => {
            Some(format_currency_micros(player_balance(), &cfg.currency))
        }
        "eco_balance_fixed" => Some(format_fixed_micros(player_balance(), 2)),
        "eco_balance_commas" => Some(format_commas_micros(player_balance(), 2)),
        "eco_balance_short" => Some(format_short_micros(player_balance(), &cfg.currency.abbreviate)),
        "currency_symbol" => Some(cfg.currency.symbol),
        "prefix" => player.and_then(|u| groups_lookup(u, GroupMetaKind::Prefix)),
        "suffix" => player.and_then(|u| groups_lookup(u, GroupMetaKind::Suffix)),
        "rank" => player.and_then(|u| groups_lookup(u, GroupMetaKind::Rank)),
        "top" => {
            let entries = ledger.top_snapshot();
            if entries.is_empty() {
                return Some(String::new());
            }
            let lines: Vec<String> = entries
                .iter()
                .take(10)
                .enumerate()
                .map(|(i, e)| {
                    format!(
                        "#{} {}: {}",
                        i + 1,
                        e.name,
                        format_currency_micros(e.balance_micros, &cfg.currency)
                    )
                })
                .collect();
            Some(lines.join("\n"))
        }
        _ => {
            if let Some(target_name) = params.strip_prefix("balance_formatted_") {
                if target_name.is_empty() {
                    return None;
                }
                let bal = ledger
                    .find_uuid_by_name(target_name)
                    .and_then(|u| ledger.balance_micros(u, ""))
                    .unwrap_or(0);
                return Some(format_currency_micros(bal, &cfg.currency));
            }
            if let Some(target_name) = params.strip_prefix("balance_") {
                if target_name.is_empty() {
                    return None;
                }
                let bal = ledger
                    .find_uuid_by_name(target_name)
                    .and_then(|u| ledger.balance_micros(u, ""))
                    .unwrap_or(0);
                return Some(format_raw_micros(bal));
            }
            if let Some(rest) = params
                .strip_prefix("ecobalance")
                .and_then(|s| s.strip_suffix("dp"))
                && rest.len() == 1
                && let Ok(dp) = rest.parse::<usize>()
                && dp <= 8
            {
                return Some(format_fixed_micros(player_balance(), dp));
            }
            if let Some(rank_str) = params.strip_prefix("top_name_") {
                let rank = rank_str.parse::<usize>().ok()?;
                if rank == 0 {
                    return None;
                }
                let entries = ledger.top_snapshot();
                return Some(entries.get(rank - 1).map(|e| e.name.clone()).unwrap_or_default());
            }
            if let Some(rank_str) = params.strip_prefix("top_amount_") {
                let rank = rank_str.parse::<usize>().ok()?;
                if rank == 0 {
                    return None;
                }
                let entries = ledger.top_snapshot();
                return Some(
                    entries
                        .get(rank - 1)
                        .map(|e| format_currency_micros(e.balance_micros, &cfg.currency))
                        .unwrap_or_default(),
                );
            }
            if let Some(rank_str) = params.strip_prefix("top_") {
                let rank = rank_str.parse::<usize>().ok()?;
                if rank == 0 {
                    return None;
                }
                let entries = ledger.top_snapshot();
                return Some(
                    entries
                        .get(rank - 1)
                        .map(|e| {
                            format!(
                                "#{rank} {}: {}",
                                e.name,
                                format_currency_micros(e.balance_micros, &cfg.currency)
                            )
                        })
                        .unwrap_or_default(),
                );
            }
            None
        }
    }
}

/// Group metadata field delegated to `soulshale.services::Groups`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupMetaKind {
    /// Player prefix.
    Prefix,
    /// Player suffix.
    Suffix,
    /// Player primary group / rank.
    Rank,
}

/// Registers `vaultcore` (canonical) plus legacy `vault` and `vault2` placeholder namespaces at [`ServicePriority::Highest`].
pub fn register_vault_placeholders(ledger: Arc<Ledger>) -> soulshale_plugin::Result<()> {
    for ns in ["vaultcore", "vault", "vault2"] {
        let ledger_cl = Arc::clone(&ledger);
        services::register_placeholders(ns, ServicePriority::Highest, move |player, params| {
            resolve_vault_placeholder(&ledger_cl, player, params, |uuid, kind| match kind {
                GroupMetaKind::Prefix => Groups::prefix(uuid).ok().flatten(),
                GroupMetaKind::Suffix => Groups::suffix(uuid).ok().flatten(),
                GroupMetaKind::Rank => Groups::primary(uuid).ok().flatten(),
            })
        })?;
    }
    Ok(())
}
