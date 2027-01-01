//! Phase 3 real estate domain logic (buy/sell claim, lease/rent, bank, tax cycle calculations).
//! Guarded at runtime by `config.modules.rent_and_sell` and `config.modules.bank_and_tax`.

use crate::model::{Claim, RealEstateState};

/// Evaluates whether a lease has expired at `now_ms`.
pub fn is_rent_expired(re: &RealEstateState, now_ms: i64) -> bool {
    re.tenant_uuid.is_some() && re.rent_expires_at.is_some_and(|exp| now_ms >= exp)
}

/// Computes tax due for a claim based on its 2D area and configured rate.
pub fn compute_tax_due(claim: &Claim, tax_rate_per_block: f64) -> f64 {
    if claim.is_admin() || tax_rate_per_block <= 0.0 || !tax_rate_per_block.is_finite() {
        return 0.0;
    }
    (claim.bounds.area_2d() as f64) * tax_rate_per_block
}
