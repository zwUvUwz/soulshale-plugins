//! Reward evaluation, streak advancement, and claiming for all 5 PlayTime reward types:
//! `Constant`, `Unique`, `Session`, `Daily`, and `Streaks`.

use soulshale_plugin::abi::Uuid as AbiUuid;
use soulshale_plugin::{Player, raw};
use uuid::Uuid;

use crate::config::{LoadedBundle, RewardDef, RewardType};
use crate::storage::{PlayTimeStorage, PlayerSnapshot, StreakProgress};
use crate::text::{format_duration, parse_iso_date, replace_vars, to_text, today_iso};

/// Abstraction over permission checks so unit tests can run without a live host.
pub trait PermissionChecker: Send + Sync {
    /// Returns `true` when the player holds `node`.
    fn has_permission(&self, node: &str) -> bool;
}

/// Live permission checker backed by Soulshale's `raw::commands::has_permission`.
#[derive(Clone, Copy, Debug)]
pub struct HostPermissionChecker {
    player: AbiUuid,
}

impl HostPermissionChecker {
    /// Creates a checker for `player`.
    #[must_use]
    pub const fn new(player: AbiUuid) -> Self {
        Self { player }
    }
}

impl PermissionChecker for HostPermissionChecker {
    fn has_permission(&self, node: &str) -> bool {
        raw::commands::has_permission(self.player, node).unwrap_or(false)
    }
}

/// Eligibility status of a single reward for a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RewardStatus {
    /// Already claimed / achieved (for non-repeatable types).
    Claimed,
    /// Eligible to be claimed right now.
    Eligible,
    /// Player lacks one of `permissions-required`.
    MissingPermission,
    /// Player has not met the required playtime / streak threshold yet.
    NotEligible,
}

/// Evaluated state of a reward definition for rendering GUIs and executing claims.
#[derive(Clone, Debug)]
pub struct EvaluatedReward {
    /// Current eligibility status.
    pub status: RewardStatus,
    /// Human-readable progress string (e.g. `45m / 2h`, `3/7 days`, `100%`).
    pub progress_text: String,
    /// Current streak days played (only meaningful for `RewardType::Streaks`).
    pub days_played: u64,
}

/// Checks if a player holds all required permissions for `reward`.
#[must_use]
pub fn has_reward_permissions(reward: &RewardDef, perms: &dyn PermissionChecker) -> bool {
    if reward.permissions_required.is_empty() {
        return true;
    }
    reward
        .permissions_required
        .iter()
        .all(|node| node.is_empty() || perms.has_permission(node))
}

/// Evaluates a single reward for `snap`.
#[must_use]
pub fn evaluate_reward(
    bundle: &LoadedBundle,
    storage: &PlayTimeStorage,
    snap: &PlayerSnapshot,
    reward: &RewardDef,
    perms: &dyn PermissionChecker,
) -> EvaluatedReward {
    let settings = &bundle.config.settings;
    match reward.reward_type {
        RewardType::Constant => {
            let interval = reward.required_seconds.max(1);
            let current_milestone = snap.total_seconds / interval;
            let claimed_milestone = storage.constant_claim_count(snap.uuid, &reward.id);
            let progress_secs = snap.total_seconds % interval;
            let progress_text = format!(
                "{} / {}",
                format_duration(progress_secs, settings),
                format_duration(interval, settings)
            );
            let status = if !has_reward_permissions(reward, perms) {
                RewardStatus::MissingPermission
            } else if current_milestone > claimed_milestone {
                RewardStatus::Eligible
            } else {
                RewardStatus::NotEligible
            };
            EvaluatedReward {
                status,
                progress_text,
                days_played: 0,
            }
        }
        RewardType::Unique => {
            let req = reward.required_seconds;
            let progress_text = format!(
                "{} / {}",
                format_duration(snap.total_seconds.min(req), settings),
                format_duration(req, settings)
            );
            let status = if storage.has_achieved(snap.uuid, RewardType::Unique, &reward.id) {
                RewardStatus::Claimed
            } else if !has_reward_permissions(reward, perms) {
                RewardStatus::MissingPermission
            } else if snap.total_seconds >= req {
                RewardStatus::Eligible
            } else {
                RewardStatus::NotEligible
            };
            EvaluatedReward {
                status,
                progress_text,
                days_played: 0,
            }
        }
        RewardType::Session => {
            let req = reward.required_seconds;
            let progress_text = format!(
                "{} / {}",
                format_duration(snap.session_seconds.min(req), settings),
                format_duration(req, settings)
            );
            let status = if storage.has_achieved(snap.uuid, RewardType::Session, &reward.id) {
                RewardStatus::Claimed
            } else if !has_reward_permissions(reward, perms) {
                RewardStatus::MissingPermission
            } else if snap.session_seconds >= req {
                RewardStatus::Eligible
            } else {
                RewardStatus::NotEligible
            };
            EvaluatedReward {
                status,
                progress_text,
                days_played: 0,
            }
        }
        RewardType::Daily => {
            let req = reward.required_seconds;
            let progress_text = format!(
                "{} / {}",
                format_duration(snap.daily_seconds.min(req), settings),
                format_duration(req, settings)
            );
            let status = if storage.has_achieved(snap.uuid, RewardType::Daily, &reward.id) {
                RewardStatus::Claimed
            } else if !has_reward_permissions(reward, perms) {
                RewardStatus::MissingPermission
            } else if snap.daily_seconds >= req {
                RewardStatus::Eligible
            } else {
                RewardStatus::NotEligible
            };
            EvaluatedReward {
                status,
                progress_text,
                days_played: 0,
            }
        }
        RewardType::Streaks => {
            let prog = storage.streak_progress(snap.uuid, &reward.id);
            let req_days = reward.streak_days.max(1);
            let progress_text = format!("{}/{} days", prog.days_played, req_days);
            let status = if storage.has_achieved(snap.uuid, RewardType::Streaks, &reward.id) {
                RewardStatus::Claimed
            } else if !has_reward_permissions(reward, perms) {
                RewardStatus::MissingPermission
            } else if prog.days_played >= req_days {
                RewardStatus::Eligible
            } else {
                RewardStatus::NotEligible
            };
            EvaluatedReward {
                status,
                progress_text,
                days_played: prog.days_played,
            }
        }
    }
}

/// Updates streak day progress for `snap` when their daily playtime meets a streak's `Duration`.
pub fn update_streaks_for_player(
    bundle: &LoadedBundle,
    storage: &PlayTimeStorage,
    snap: &PlayerSnapshot,
    today: &str,
) {
    if !bundle.is_reward_type_enabled(RewardType::Streaks) {
        return;
    }
    let Some(cat) = bundle.rewards.get(&RewardType::Streaks) else {
        return;
    };
    let Some(today_date) = parse_iso_date(today) else {
        return;
    };

    for reward in &cat.rewards {
        let req_secs = reward.streak_duration_minutes.saturating_mul(60);
        if req_secs == 0 || snap.daily_seconds < req_secs {
            continue;
        }
        let mut prog = storage.streak_progress(snap.uuid, &reward.id);
        if prog.last_date == today {
            continue;
        }
        let is_consecutive = parse_iso_date(&prog.last_date)
            .is_some_and(|prev| (today_date - prev).num_days() == 1);
        prog.days_played = if is_consecutive {
            prog.days_played.saturating_add(1)
        } else {
            1
        };
        prog.last_date = today.to_owned();
        storage.set_streak_progress(snap.uuid, &reward.id, prog);
    }
}

/// Executes a reward claim (records achievement/count, dispatches console commands, sends message).
pub fn claim_reward(
    bundle: &LoadedBundle,
    storage: &PlayTimeStorage,
    uuid: Uuid,
    abi_uuid: AbiUuid,
    snap: &PlayerSnapshot,
    reward: &RewardDef,
) -> Result<(), &'static str> {
    if !bundle.is_reward_type_enabled(reward.reward_type) {
        return Err("disabled");
    }
    match reward.reward_type {
        RewardType::Constant => {
            let interval = reward.required_seconds.max(1);
            let milestone = snap.total_seconds / interval;
            let prev = storage.constant_claim_count(uuid, &reward.id);
            if milestone <= prev {
                return Err("not-eligible");
            }
            storage.set_constant_claim_count(uuid, &reward.id, milestone);
        }
        RewardType::Streaks => {
            if storage.has_achieved(uuid, RewardType::Streaks, &reward.id) && !reward.reset_on_claim
            {
                return Err("claimed");
            }
            let mut prog = storage.streak_progress(uuid, &reward.id);
            if prog.days_played < reward.streak_days.max(1) {
                return Err("not-eligible");
            }
            if reward.reset_on_claim {
                prog = StreakProgress {
                    days_played: 0,
                    last_date: today_iso(),
                    last_claimed_date: today_iso(),
                };
                storage.set_streak_progress(uuid, &reward.id, prog);
            } else {
                prog.last_claimed_date = today_iso();
                storage.set_streak_progress(uuid, &reward.id, prog);
                storage.mark_achieved(uuid, RewardType::Streaks, &reward.id);
            }
        }
        other => {
            if storage.has_achieved(uuid, other, &reward.id) {
                return Err("claimed");
            }
            storage.mark_achieved(uuid, other, &reward.id);
        }
    }

    for cmd in &reward.commands {
        let rendered = replace_vars(
            cmd,
            &[
                ("%player%", &snap.name),
                ("%uuid%", &uuid.to_string()),
                ("%reward%", &reward.reward_desc),
            ],
        );
        let trimmed = rendered.trim_start_matches('/');
        if !trimmed.is_empty() {
            let _ = soulshale_plugin::run_console(trimmed);
        }
    }

    if let Some(msg) = &reward.message {
        let rendered = bundle.messages.render(
            msg,
            &[
                ("%player%", &snap.name),
                ("%interval%", &reward.gui_interval),
                ("%reward%", &reward.reward_desc),
            ],
        );
        let _ = Player::new(abi_uuid).send(to_text(&rendered));
    }
    Ok(())
}

/// Evaluates and auto-claims all eligible rewards when `Auto-Claim.Enabled: true`.
pub fn process_auto_claims(
    bundle: &LoadedBundle,
    storage: &PlayTimeStorage,
    uuid: Uuid,
    abi_uuid: AbiUuid,
) {
    if !bundle.config.settings.rewards.enabled
        || !bundle.config.settings.rewards.auto_claim_enabled
    {
        return;
    }
    let Some(snap) = storage.snapshot(uuid) else {
        return;
    };
    let perms = HostPermissionChecker::new(abi_uuid);
    for rt in RewardType::ALL {
        if !bundle.is_reward_type_enabled(rt) {
            continue;
        }
        let Some(cat) = bundle.rewards.get(&rt) else {
            continue;
        };
        for reward in &cat.rewards {
            let eval = evaluate_reward(bundle, storage, &snap, reward, &perms);
            if eval.status == RewardStatus::Eligible {
                let _ = claim_reward(bundle, storage, uuid, abi_uuid, &snap, reward);
            }
        }
    }
}
