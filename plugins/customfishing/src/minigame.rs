//! Interactive ActionBar timing minigame for `customfishing`.
//!
//! When a fish bites (`fish_state::CAUGHT_FISH`), if the minigame is active for this player
//! and fish species, an oscillating cursor moves across a 19-cell bar rendered to the ActionBar.
//! Reeling in (`PlayerInteract` or `PlayerFish`) inside the GREEN zone lands the fish:
//! - **PERFECT** (center bullseye): `+15%` size & price bonus!
//! - **GOOD** (inside green zone): standard catch.
//! - **MISS** (outside green zone or timeout): fish escapes!

use std::collections::HashMap;
use std::collections::HashSet;

use parking_lot::Mutex;
use soulshale_plugin::abi::Uuid;

use crate::config::FishItemDef;

/// Result of attempting to reel in an active minigame bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReelResult {
    /// Cursor hit dead-center of the green zone (`+15%` bonus).
    Perfect,
    /// Cursor hit inside the green zone.
    Good,
    /// Cursor missed the green zone.
    Miss,
}

/// Active per-player minigame session.
#[derive(Clone, Debug)]
pub struct MinigameSession {
    /// Target fish rolled for this bite.
    pub fish: FishItemDef,
    /// Pre-rolled base size (cm).
    pub base_size_cm: f64,
    /// Current season when hooked.
    pub season: String,
    /// Weather bonus multiplier already rolled (`1.0`, `1.12`, `1.20`).
    pub weather_mult: f64,
    /// Whether weather bonus applies (rain/thunder).
    pub rainy_bonus: bool,
    /// Total cells in the bar (`19`).
    pub width: usize,
    /// Current cursor index (`0..width`).
    pub cursor: usize,
    /// Direction (`+1` or `-1`).
    pub dir: isize,
    /// Inclusive green-zone range `[zone_start, zone_end]`.
    pub zone_start: usize,
    /// Inclusive green-zone end.
    pub zone_end: usize,
    /// Center bullseye cell.
    pub bullseye: usize,
    /// UNIX ms deadline.
    pub end_ms: i64,
    /// Advance speed (`1` = normal, `2` = fast).
    pub speed: usize,
}

impl MinigameSession {
    /// Creates a new oscillating minigame session.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        fish: FishItemDef,
        base_size_cm: f64,
        season: String,
        weather_mult: f64,
        rainy_bonus: bool,
        duration_ms: i64,
        now_ms: i64,
        seed: u64,
        zone_half_width: usize,
    ) -> Self {
        let width = 19usize;
        let hw = zone_half_width.clamp(1, 4);
        let min_c = hw + 2;
        let max_c = width - hw - 3;
        let span = (max_c.saturating_sub(min_c)) + 1;
        let bullseye = min_c + ((seed as usize) % span);
        let zone_start = bullseye.saturating_sub(hw);
        let zone_end = (bullseye + hw).min(width - 1);
        Self {
            fish,
            base_size_cm,
            season,
            weather_mult,
            rainy_bonus,
            width,
            cursor: 0,
            dir: 1,
            zone_start,
            zone_end,
            bullseye,
            end_ms: now_ms.saturating_add(duration_ms.max(2_500)),
            speed: 1,
        }
    }

    /// Advances the oscillating cursor by one frame.
    pub fn step(&mut self) {
        let mut next = self.cursor as isize + self.dir * self.speed as isize;
        let max_i = (self.width - 1) as isize;
        if next >= max_i {
            next = max_i;
            self.dir = -1;
        } else if next <= 0 {
            next = 0;
            self.dir = 1;
        }
        self.cursor = next as usize;
    }

    /// Evaluates the player's reel-in timing.
    #[must_use]
    pub fn evaluate(&self) -> ReelResult {
        if self.cursor == self.bullseye {
            ReelResult::Perfect
        } else if (self.zone_start..=self.zone_end).contains(&self.cursor) {
            ReelResult::Good
        } else {
            ReelResult::Miss
        }
    }

    /// Renders the oscillating tension bar using legacy `§` formatting.
    #[must_use]
    pub fn render_bar(&self) -> String {
        let mut s = String::with_capacity(96);
        s.push_str("§8[");
        for i in 0..self.width {
            if i == self.cursor {
                s.push_str("§f§l┃§r");
            } else if i == self.bullseye {
                s.push_str("§6★");
            } else if (self.zone_start..=self.zone_end).contains(&i) {
                s.push_str("§a■");
            } else {
                s.push_str("§7─");
            }
        }
        s.push_str("§8]");
        s
    }
}

/// Concurrent manager of active minigames and player opt-out toggles.
#[derive(Debug, Default)]
pub struct MinigameManager {
    sessions: Mutex<HashMap<String, MinigameSession>>,
    disabled_players: Mutex<HashSet<String>>,
}

fn pkey(player: Uuid) -> String {
    format!("{:016x}{:016x}", player.hi, player.lo)
}

impl MinigameManager {
    /// Returns `true` if `player` has not disabled their personal minigame.
    #[must_use]
    pub fn is_enabled_for(&self, player: Uuid) -> bool {
        !self.disabled_players.lock().contains(&pkey(player))
    }

    /// Toggles the minigame for `player` and returns the new enabled state.
    pub fn toggle_player(&self, player: Uuid) -> bool {
        let k = pkey(player);
        let mut set = self.disabled_players.lock();
        if set.contains(&k) {
            set.remove(&k);
            true
        } else {
            set.insert(k);
            false
        }
    }

    /// Starts (or replaces) a minigame session for `player`.
    pub fn start(&self, player: Uuid, session: MinigameSession) {
        self.sessions.lock().insert(pkey(player), session);
    }

    /// Checks whether `player` currently has an active minigame.
    #[must_use]
    pub fn has_active(&self, player: Uuid) -> bool {
        self.sessions.lock().contains_key(&pkey(player))
    }

    /// Attempts to reel in `player`'s active session, removing it and returning `(session, result)`.
    pub fn reel(&self, player: Uuid) -> Option<(MinigameSession, ReelResult)> {
        let session = self.sessions.lock().remove(&pkey(player))?;
        let res = session.evaluate();
        Some((session, res))
    }

    /// Steps all active sessions forward, returning `(updates, expired_player_keys)`.
    pub fn tick_all(&self, now_ms: i64) -> (Vec<(Uuid, String)>, Vec<Uuid>) {
        let mut guard = self.sessions.lock();
        let mut updates = Vec::new();
        let mut expired = Vec::new();
        guard.retain(|k, sess| {
            let uuid = parse_pkey(k);
            if now_ms >= sess.end_ms {
                if let Some(u) = uuid {
                    expired.push(u);
                }
                return false;
            }
            sess.step();
            if let Some(u) = uuid {
                updates.push((u, sess.render_bar()));
            }
            true
        });
        (updates, expired)
    }

    /// Removes a player's active session on disconnect.
    pub fn clear_player(&self, player: Uuid) {
        self.sessions.lock().remove(&pkey(player));
    }

    /// Clears all active sessions on plugin disable.
    pub fn clear_all(&self) {
        self.sessions.lock().clear();
    }
}

fn parse_pkey(k: &str) -> Option<Uuid> {
    if k.len() != 32 {
        return None;
    }
    let hi = u64::from_str_radix(&k[..16], 16).ok()?;
    let lo = u64::from_str_radix(&k[16..], 16).ok()?;
    Some(Uuid { hi, lo })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_fish() -> FishItemDef {
        FishItemDef {
            id: "crab".to_owned(),
            material: "minecraft:cod".to_owned(),
            display_name: "Crab".to_owned(),
            lore: vec![],
            min_size: 10.0,
            max_size: 30.0,
            base_price: 20.0,
            size_bonus_price: 1.0,
            show_in_journal: true,
            seasons: vec![],
            weight: 10.0,
            minigame_enabled: true,
            item_model: None,
            nieko_id: None,
            environments: vec![crate::config::FishingEnvironment::Water],
            min_depth: None,
            max_depth: None,
            time_window: None,
            biomes: Vec::new(),
            loot_order: None,
            first_loot_bonus: 0.25,
            weight_multipliers: crate::config::WeightMultipliers::default(),
        }
    }

    #[test]
    fn minigame_oscillates_and_scores_perfect_good_miss() {
        let mut s = MinigameSession::new(dummy_fish(), 20.0, "spring".to_owned(), 1.0, false, 6000, 0, 5, 2);
        s.cursor = s.bullseye;
        assert_eq!(s.evaluate(), ReelResult::Perfect);
        s.cursor = s.zone_start;
        assert_eq!(s.evaluate(), ReelResult::Good);
        s.cursor = 0;
        assert_eq!(s.evaluate(), ReelResult::Miss);
        let bar = s.render_bar();
        assert!(bar.contains("§f§l┃") && bar.contains("§6★"));
        s.step();
        assert_eq!(s.cursor, 1);
    }

    #[test]
    fn minigame_manager_toggle_and_expiry() {
        let mgr = MinigameManager::default();
        let p = Uuid { hi: 0xAA, lo: 0xBB };
        assert!(mgr.is_enabled_for(p));
        assert!(!mgr.toggle_player(p));
        assert!(!mgr.is_enabled_for(p));
        assert!(mgr.toggle_player(p));

        mgr.start(
            p,
            MinigameSession::new(dummy_fish(), 15.0, "summer".to_owned(), 1.12, true, 3000, 100, 3, 2),
        );
        let (updates, expired) = mgr.tick_all(200);
        assert_eq!(updates.len(), 1);
        assert!(expired.is_empty());
        let (_, expired2) = mgr.tick_all(4000);
        assert_eq!(expired2, vec![p]);
    }
}
