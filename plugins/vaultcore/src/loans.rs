//! Loan engine: request/accept/repay/status/list, tiered minimum installments,
//! automatic due installment scheduler, default transition, and penalty effect mapping.

use std::sync::Arc;

use chrono::Utc;
use soulshale_plugin::abi::Uuid;

use crate::config::{MICRO_SCALE, format_raw_micros};
use crate::ledger::{Ledger, LedgerError};
use crate::storage::LoanRow;

/// Loan validation / runtime errors.
#[derive(Debug, thiserror::Error)]
pub enum LoanError {
    /// Loan system disabled in config.
    #[error("loan system is disabled")]
    Disabled,
    /// Player already at `max_active_per_player`.
    #[error("maximum active loans reached ({0})")]
    MaxActiveReached(usize),
    /// Amount below configured `min_amount`.
    #[error("loan amount must be at least {0}")]
    TooSmall(String),
    /// Amount above configured `max_amount`.
    #[error("loan amount must be at most {0}")]
    TooLarge(String),
    /// Installment count exceeds `max_installments`.
    #[error("too many installments (max {0})")]
    TooManyInstallments(u32),
    /// Installment amount violates `min_installment_by_amount`.
    #[error("minimum installment for {loan_amount} is {min_installment}")]
    InstallmentTooSmall {
        /// Requested loan principal.
        loan_amount: String,
        /// Required minimum installment.
        min_installment: String,
    },
    /// No active loan found.
    #[error("no active loan")]
    NoActiveLoan,
    /// Insufficient balance for repayment.
    #[error("insufficient funds")]
    InsufficientFunds,
    /// Invalid numeric argument.
    #[error("invalid amount: {0}")]
    InvalidAmount(String),
    /// Deposit failed when issuing loan.
    #[error("deposit failed: {0}")]
    DepositFailed(String),
    /// SQLite failure.
    #[error("storage error: {0}")]
    Storage(String),
}

/// Outcome of processing a single due loan installment.
#[derive(Clone, Debug)]
pub enum LoanChargeOutcome {
    /// Installment charged cleanly (loan remains `ACTIVE`).
    Charged {
        /// Loan row id.
        loan_id: i64,
        /// Borrower UUID.
        borrower: Uuid,
        /// Amount withdrawn in micro-units.
        charged_micros: i128,
        /// Remaining debt in micro-units.
        remaining_micros: i128,
    },
    /// Final installment charged; loan is now `PAID`.
    PaidOff {
        /// Loan row id.
        loan_id: i64,
        /// Borrower UUID.
        borrower: Uuid,
        /// Amount withdrawn in micro-units.
        charged_micros: i128,
    },
    /// Borrower lacked funds; missed counter incremented.
    Missed {
        /// Loan row id.
        loan_id: i64,
        /// Borrower UUID.
        borrower: Uuid,
        /// Due amount in micro-units.
        due_micros: i128,
        /// Updated missed counter.
        missed: u32,
        /// Configured max missed limit.
        max_missed: u32,
    },
    /// Missed counter hit max limit; loan transitioned to `DEFAULTED`.
    Defaulted {
        /// Loan row id.
        loan_id: i64,
        /// Borrower UUID.
        borrower: Uuid,
        /// Remaining unpaid balance in micro-units.
        remaining_micros: i128,
    },
}

/// Parsed Minecraft potion effect specification for defaulted loan penalties.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PenaltyEffect {
    /// Namespaced Minecraft effect key (e.g. `"minecraft:slowness"`).
    pub key: String,
    /// 0-based amplifier (`LEVEL - 1`).
    pub amplifier: i32,
}

/// Maps legacy Bukkit effect names (`SLOW`, `SLOW_DIGGING`, etc.) and modern Mojang IDs
/// formatted as `NAME:LEVEL` (1-based) into [`PenaltyEffect`] values.
pub fn parse_penalty_effects(specs: &[String]) -> Vec<PenaltyEffect> {
    let mut out = Vec::with_capacity(specs.len());
    for raw in specs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (name_part, level_part) = match trimmed.rsplit_once(':') {
            Some((n, l)) => (n.trim(), l.trim()),
            None => (trimmed, "1"),
        };
        let level = level_part.parse::<i32>().unwrap_or(1).max(1);
        let amplifier = level - 1;
        let normalized = name_part.to_ascii_lowercase();
        let key = match normalized.as_str() {
            "slow" | "slowness" | "minecraft:slowness" => "minecraft:slowness".to_owned(),
            "slow_digging" | "mining_fatigue" | "minecraft:mining_fatigue" => {
                "minecraft:mining_fatigue".to_owned()
            }
            "weakness" | "minecraft:weakness" => "minecraft:weakness".to_owned(),
            "hunger" | "minecraft:hunger" => "minecraft:hunger".to_owned(),
            "poison" | "minecraft:poison" => "minecraft:poison".to_owned(),
            "wither" | "minecraft:wither" => "minecraft:wither".to_owned(),
            "blindness" | "minecraft:blindness" => "minecraft:blindness".to_owned(),
            "confusion" | "nausea" | "minecraft:nausea" => "minecraft:nausea".to_owned(),
            "darkness" | "minecraft:darkness" => "minecraft:darkness".to_owned(),
            other if other.contains(':') => other.to_owned(),
            other => format!("minecraft:{other}"),
        };
        out.push(PenaltyEffect { key, amplifier });
    }
    out
}

/// High-level loan engine managing creation, repayments, scheduling, and defaults.
#[derive(Debug)]
pub struct LoanManager {
    ledger: Arc<Ledger>,
    /// Serializes loan creation, repayments, and installment ticks to eliminate TOCTOU races.
    op_lock: parking_lot::Mutex<()>,
}

impl LoanManager {
    /// Creates a new loan manager backed by `ledger`.
    pub fn new(ledger: Arc<Ledger>) -> Self {
        Self {
            ledger,
            op_lock: parking_lot::Mutex::new(()),
        }
    }

    /// Creates and immediately funds a new loan for `borrower` (with rollback if deposit fails).
    pub fn create_loan(
        &self,
        borrower: Uuid,
        borrower_name: &str,
        principal_micros: i128,
        installments: u32,
        interval_hours: Option<u64>,
    ) -> Result<LoanRow, LoanError> {
        self.create_loan_at(
            borrower,
            borrower_name,
            principal_micros,
            installments,
            interval_hours,
            Utc::now().timestamp(),
        )
    }

    /// Deterministic variant of [`Self::create_loan`] accepting `now_secs` (for testing).
    pub fn create_loan_at(
        &self,
        borrower: Uuid,
        borrower_name: &str,
        principal_micros: i128,
        installments: u32,
        interval_hours: Option<u64>,
        now_secs: i64,
    ) -> Result<LoanRow, LoanError> {
        let cfg = self.ledger.config().read().loans.clone();
        if !cfg.enabled {
            return Err(LoanError::Disabled);
        }
        if principal_micros <= 0 {
            return Err(LoanError::InvalidAmount("must be positive".to_owned()));
        }
        if !cfg.min_amount.is_finite() || !cfg.max_amount.is_finite() {
            return Err(LoanError::InvalidAmount("loan limits invalid".to_owned()));
        }
        let min_micros = (cfg.min_amount.max(0.0) * MICRO_SCALE as f64).round() as i128;
        let max_micros = (cfg.max_amount.max(0.0) * MICRO_SCALE as f64).round() as i128;
        if principal_micros < min_micros {
            return Err(LoanError::TooSmall(format_raw_micros(min_micros)));
        }
        if principal_micros > max_micros {
            return Err(LoanError::TooLarge(format_raw_micros(max_micros)));
        }
        let installments = installments.max(1);
        if installments > cfg.max_installments {
            return Err(LoanError::TooManyInstallments(cfg.max_installments));
        }

        let _guard = self.op_lock.lock();
        let existing = self
            .ledger
            .storage()
            .loans_for_player(borrower)
            .map_err(LoanError::Storage)?;
        let active_count = existing
            .iter()
            .filter(|l| l.status == "ACTIVE" || l.status == "DEFAULTED")
            .count();
        if active_count >= cfg.max_active_per_player {
            return Err(LoanError::MaxActiveReached(cfg.max_active_per_player));
        }

        let inst_div = i128::from(installments);
        // Ceiling division so installments always cover the entire principal.
        let installment_micros = (principal_micros + inst_div - 1) / inst_div;
        let min_inst = cfg.min_installment_micros_for(principal_micros);
        if installment_micros < min_inst {
            return Err(LoanError::InstallmentTooSmall {
                loan_amount: format_raw_micros(principal_micros),
                min_installment: format_raw_micros(min_inst),
            });
        }

        let hours = interval_hours
            .filter(|h| *h > 0)
            .unwrap_or(cfg.default_interval_hours)
            .max(1);
        let interval_seconds = i64::try_from(hours.saturating_mul(3600)).unwrap_or(86_400);
        let next_charge_at = now_secs.saturating_add(interval_seconds);

        let id = self
            .ledger
            .storage()
            .insert_loan(
                borrower,
                borrower_name,
                principal_micros,
                principal_micros,
                installment_micros,
                interval_seconds,
                next_charge_at,
                0,
                cfg.max_missed_payments,
                "ACTIVE",
            )
            .map_err(LoanError::Storage)?;

        if !borrower_name.is_empty() {
            self.ledger.remember_name(borrower, borrower_name);
        }

        if let Err(err) = self
            .ledger
            .deposit_micros(borrower, "", principal_micros, &format!("loan:{id}:issue"))
        {
            let _ = self.ledger.storage().delete_loan(id);
            return Err(LoanError::DepositFailed(err.to_string()));
        }

        Ok(LoanRow {
            id,
            borrower_uuid: borrower,
            borrower_name: borrower_name.to_owned(),
            principal_micros,
            remaining_micros: principal_micros,
            installment_micros,
            interval_seconds,
            next_charge_at,
            missed_payments: 0,
            max_missed_payments: cfg.max_missed_payments,
            status: "ACTIVE".to_owned(),
            created_at: now_secs,
            updated_at: now_secs,
        })
    }

    /// Repays `amount_micros` (or full remaining when `pay_all` is `true`) toward the player's
    /// oldest `ACTIVE` or `DEFAULTED` loan. Returns `(paid_micros, remaining_micros, loan_id)`.
    pub fn repay_loan(
        &self,
        borrower: Uuid,
        amount_micros: i128,
        pay_all: bool,
    ) -> Result<(i128, i128, i64), LoanError> {
        let _guard = self.op_lock.lock();
        let loans = self
            .ledger
            .storage()
            .loans_for_player(borrower)
            .map_err(LoanError::Storage)?;
        let Some(loan) = loans
            .into_iter()
            .find(|l| l.status == "ACTIVE" || l.status == "DEFAULTED")
        else {
            return Err(LoanError::NoActiveLoan);
        };

        let to_pay = if pay_all {
            loan.remaining_micros
        } else {
            if amount_micros <= 0 {
                return Err(LoanError::InvalidAmount("must be positive".to_owned()));
            }
            amount_micros.min(loan.remaining_micros)
        };

        match self
            .ledger
            .withdraw_micros(borrower, "", to_pay, &format!("loan:{}:repay", loan.id))
        {
            Ok(_) => {}
            Err(LedgerError::InsufficientFunds | LedgerError::NoAccount) => {
                return Err(LoanError::InsufficientFunds);
            }
            Err(e) => return Err(LoanError::Storage(e.to_string())),
        }

        let new_remaining = loan.remaining_micros.saturating_sub(to_pay);
        let new_status = if new_remaining == 0 {
            "PAID"
        } else {
            "ACTIVE"
        };
        let new_missed = if new_status == "PAID" || loan.status == "DEFAULTED" {
            0
        } else {
            loan.missed_payments
        };
        self.ledger
            .storage()
            .update_loan(loan.id, new_remaining, loan.next_charge_at, new_missed, new_status)
            .map_err(LoanError::Storage)?;

        Ok((to_pay, new_remaining, loan.id))
    }

    /// Processes all `ACTIVE` loans due at or before `now_secs`.
    pub fn process_due_installments(&self, now_secs: i64) -> Result<Vec<LoanChargeOutcome>, String> {
        let _guard = self.op_lock.lock();
        let due = self.ledger.storage().due_active_loans(now_secs)?;
        let mut outcomes = Vec::with_capacity(due.len());

        for loan in due {
            let charge = loan.installment_micros.min(loan.remaining_micros);
            let next_due = now_secs.saturating_add(loan.interval_seconds.max(60));
            match self.ledger.withdraw_micros(
                loan.borrower_uuid,
                "",
                charge,
                &format!("loan:{}:installment", loan.id),
            ) {
                Ok(_) => {
                    let rem = loan.remaining_micros.saturating_sub(charge);
                    if rem == 0 {
                        self.ledger
                            .storage()
                            .update_loan(loan.id, 0, next_due, 0, "PAID")?;
                        outcomes.push(LoanChargeOutcome::PaidOff {
                            loan_id: loan.id,
                            borrower: loan.borrower_uuid,
                            charged_micros: charge,
                        });
                    } else {
                        self.ledger
                            .storage()
                            .update_loan(loan.id, rem, next_due, 0, "ACTIVE")?;
                        outcomes.push(LoanChargeOutcome::Charged {
                            loan_id: loan.id,
                            borrower: loan.borrower_uuid,
                            charged_micros: charge,
                            remaining_micros: rem,
                        });
                    }
                }
                Err(LedgerError::InsufficientFunds | LedgerError::NoAccount) => {
                    let missed = loan.missed_payments.saturating_add(1);
                    if missed >= loan.max_missed_payments {
                        self.ledger.storage().update_loan(
                            loan.id,
                            loan.remaining_micros,
                            next_due,
                            missed,
                            "DEFAULTED",
                        )?;
                        outcomes.push(LoanChargeOutcome::Defaulted {
                            loan_id: loan.id,
                            borrower: loan.borrower_uuid,
                            remaining_micros: loan.remaining_micros,
                        });
                    } else {
                        self.ledger.storage().update_loan(
                            loan.id,
                            loan.remaining_micros,
                            next_due,
                            missed,
                            "ACTIVE",
                        )?;
                        outcomes.push(LoanChargeOutcome::Missed {
                            loan_id: loan.id,
                            borrower: loan.borrower_uuid,
                            due_micros: charge,
                            missed,
                            max_missed: loan.max_missed_payments,
                        });
                    }
                }
                Err(err) => {
                    // Transient storage errors must NOT penalize solvent borrowers with missed payments.
                    return Err(format!("loan {} installment withdraw error: {err}", loan.id));
                }
            }
        }

        Ok(outcomes)
    }

    /// Returns active or defaulted loan for `borrower`, if any.
    pub fn active_loan(&self, borrower: Uuid) -> Result<Option<LoanRow>, String> {
        let _guard = self.op_lock.lock();
        let loans = self.ledger.storage().loans_for_player(borrower)?;
        Ok(loans
            .into_iter()
            .find(|l| l.status == "ACTIVE" || l.status == "DEFAULTED"))
    }

    /// Lists all loans for `borrower`.
    pub fn loans_for(&self, borrower: Uuid) -> Result<Vec<LoanRow>, String> {
        self.ledger.storage().loans_for_player(borrower)
    }

    /// Lists all loans across all players.
    pub fn all_loans(&self) -> Result<Vec<LoanRow>, String> {
        self.ledger.storage().all_loans()
    }

    /// Returns distinct UUIDs of players with `DEFAULTED` loans.
    pub fn defaulted_borrowers(&self) -> Result<Vec<Uuid>, String> {
        self.ledger.storage().defaulted_borrowers()
    }
}
