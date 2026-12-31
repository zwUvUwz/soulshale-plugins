//! Shared economy operations wrapping Soulshale's `ECONOMY` service and logging every
//! administrative adjustment to `economy_transactions`.

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::services::Economy;
use soulshale_plugin::{Player, Uuid};
use uuid::Uuid as StdUuid;

use crate::config::LoadedBundle;
use crate::storage::TransactionStorage;
use crate::text::format_money;

/// Action type for admin balance modifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BalanceAction {
    /// Add `amount` to target balance.
    Give,
    /// Subtract `amount` from target balance.
    Take,
    /// Set target balance directly to `amount`.
    Set,
}

impl BalanceAction {
    /// Short display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Give => "Give",
            Self::Take => "Take",
            Self::Set => "Set",
        }
    }
}

/// Result of attempting a balance modification.
#[derive(Clone, Debug, PartialEq)]
pub enum OpOutcome {
    /// Operation succeeded; carries the player's new balance and signed delta logged.
    Ok {
        /// Updated player balance after the operation.
        new_balance: f64,
        /// Signed delta recorded in `economy_transactions`.
        delta: f64,
    },
    /// Amount was negative, zero (when positive required), or non-finite.
    InvalidAmount(String),
    /// Amount exceeded `features.max-amount`.
    ExceedsMax(f64),
    /// Player did not have enough funds for withdrawal.
    InsufficientFunds,
    /// Economy provider unavailable or returned an error.
    Failed(String),
}

/// Converts a Soulshale ABI [`Uuid`] to [`uuid::Uuid`].
#[must_use]
pub fn to_std_uuid(u: Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(u))
}

/// Converts a [`uuid::Uuid`] to a Soulshale ABI [`Uuid`].
#[must_use]
pub fn to_abi_uuid(u: StdUuid) -> Uuid {
    Uuid::from_u128(u.as_u128())
}

/// Fetches a player's current balance from `ECONOMY`, defaulting to `0.0` if unavailable.
#[must_use]
pub fn get_balance(player: Uuid) -> Option<f64> {
    Economy::balance(player, "").ok()
}

/// Collects `(uuid, name, balance)` entries for all known & online players sorted richest-first.
#[must_use]
pub fn collect_top_balances(storage: &TransactionStorage) -> Vec<(StdUuid, String, f64)> {
    // Remember currently online players so they always appear in the leaderboard.
    if let Ok(online) = Player::online() {
        for p in online {
            if let Ok(name) = p.name() {
                storage.remember_player(to_std_uuid(p.uuid()), &name);
            }
        }
    }

    let mut rows: Vec<(StdUuid, String, f64)> = storage
        .known_players()
        .into_iter()
        .map(|(std_uuid, name)| {
            let bal = get_balance(to_abi_uuid(std_uuid)).unwrap_or(0.0);
            (std_uuid, name, bal)
        })
        .collect();

    rows.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    rows
}

/// Executes `give` / `take` / `set` through `ECONOMY` and logs the change to `economy_transactions`.
pub fn apply_balance_action(
    bundle: &LoadedBundle,
    storage: &TransactionStorage,
    target: Uuid,
    action: BalanceAction,
    amount: f64,
    executor: &str,
    description: Option<&str>,
) -> OpOutcome {
    if !amount.is_finite() {
        return OpOutcome::InvalidAmount(
            bundle
                .messages
                .get("error.invalid-amount-format", "Invalid amount format.")
                .to_owned(),
        );
    }
    match action {
        BalanceAction::Give | BalanceAction::Take if amount <= 0.0 => {
            return OpOutcome::InvalidAmount(
                bundle
                    .messages
                    .get("error.invalid-amount", "Amount must be positive.")
                    .to_owned(),
            );
        }
        BalanceAction::Set if amount < 0.0 => {
            return OpOutcome::InvalidAmount(
                bundle
                    .messages
                    .get("error.negative-amount", "Amount cannot be negative.")
                    .to_owned(),
            );
        }
        _ => {}
    }
    if bundle.exceeds_max_amount(amount) {
        return OpOutcome::ExceedsMax(bundle.config.features.max_amount);
    }

    let target_std = to_std_uuid(target);
    let current = match action {
        BalanceAction::Set => match get_balance(target) {
            Some(b) if b.is_finite() => b,
            _ => {
                return OpOutcome::Failed(
                    bundle
                        .messages
                        .get("error.action-failed", "Could not read target balance.")
                        .to_owned(),
                );
            }
        },
        _ => get_balance(target).unwrap_or(0.0),
    };

    let (result, delta, default_desc) = match action {
        BalanceAction::Give => (
            Economy::deposit(target, "", amount),
            amount,
            format!("Admin give ${} by {executor}", format_money(amount)),
        ),
        BalanceAction::Take => (
            Economy::withdraw(target, "", amount),
            -amount,
            format!("Admin take ${} by {executor}", format_money(amount)),
        ),
        BalanceAction::Set => {
            let diff = amount - current;
            let res = if diff > 0.0 {
                Economy::deposit(target, "", diff)
            } else if diff < 0.0 {
                Economy::withdraw(target, "", -diff)
            } else {
                // No-op delta; still verify economy provider is reachable.
                match Economy::balance(target, "") {
                    Ok(_) => {
                        let fallback_desc = default_desc_set(amount, executor);
                        let desc = description
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(&fallback_desc);
                        if let Err(err) = storage.log_transaction(target_std, 0.0, Some(desc), Some(executor)) {
                            soulshale_plugin::warn!("econgui: failed to log no-op set tx: {err}");
                        }
                        return OpOutcome::Ok {
                            new_balance: current,
                            delta: 0.0,
                        };
                    }
                    Err(e) => return OpOutcome::Failed(e.to_string()),
                }
            };
            (
                res,
                diff,
                default_desc_set(amount, executor),
            )
        }
    };

    match result {
        Ok(out) if out.is_done() => {
            let new_balance = get_balance(target).unwrap_or(current + delta);
            let final_desc = description
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&default_desc);
            if let Err(err) = storage.log_transaction(target_std, delta, Some(final_desc), Some(executor)) {
                soulshale_plugin::warn!("econgui: failed to log tx (delta={delta}): {err}");
            }
            OpOutcome::Ok { new_balance, delta }
        }
        Ok(_) => {
            if matches!(action, BalanceAction::Take) {
                OpOutcome::InsufficientFunds
            } else {
                OpOutcome::Failed(
                    bundle
                        .messages
                        .get("error.action-failed", "Action failed.")
                        .to_owned(),
                )
            }
        }
        Err(e) => OpOutcome::Failed(e.to_string()),
    }
}

fn default_desc_set(amount: f64, executor: &str) -> String {
    format!("Admin set balance to ${} by {executor}", format_money(amount))
}

/// Resolves a target player by name or UUID from online players first, then known cache.
#[must_use]
pub fn resolve_target_player(storage: &TransactionStorage, input: &str) -> Option<(Uuid, String)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(online) = Player::online() {
        for p in online {
            if let Ok(name) = p.name() {
                storage.remember_player(to_std_uuid(p.uuid()), &name);
                if name.eq_ignore_ascii_case(trimmed) {
                    return Some((p.uuid(), name));
                }
            }
        }
    }

    if let Ok(parsed) = StdUuid::parse_str(trimmed) {
        let name = storage
            .name_of(parsed)
            .unwrap_or_else(|| parsed.hyphenated().to_string());
        return Some((to_abi_uuid(parsed), name));
    }

    storage
        .find_uuid_by_name(trimmed)
        .map(|(std_u, name)| (to_abi_uuid(std_u), name))
}
