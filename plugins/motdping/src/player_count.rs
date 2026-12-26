//! Player count calculation matching MiniMOTD 2.2.4 semantics 1:1.

use crate::config::{FakePlayersMode, PlayerCountSettings};

/// Computed player count and hover visibility for a single server list ping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComputedPlayerCount {
    /// Displayed online player count.
    pub online: i32,
    /// Displayed maximum player count.
    pub max: i32,
    /// Whether the entire `players` block should be omitted (`???` in Minecraft client).
    pub hide_players: bool,
    /// Whether the hover player list sample should be cleared (`[]`).
    pub disable_hover: bool,
}

/// Computes displayed `online`, `max`, hover hiding, and player count hiding.
///
/// Order of operations matches MiniMOTD 2.2.4 (`PlayerCountModifier`):
/// 1. Apply `fake-players` to `online` (if `fake-players-enabled`).
/// 2. Compute `max`:
///    - If `just-x-more-enabled`: `max = online + x_value`.
///    - Else if `max-players-enabled`: `max = max_players`.
///    - Else: keep server's `raw_max`.
/// 3. If `!allow-exceeding-maximum`, cap `online` at `max`.
/// 4. Set `hide_players` and `disable_hover`.
#[must_use]
pub fn compute_player_count(
    raw_online: i32,
    raw_max: i32,
    settings: &PlayerCountSettings,
    rng_u64: u64,
) -> ComputedPlayerCount {
    let mut online = raw_online.max(0);

    if settings.fake_players.enabled {
        online = match settings.fake_players.mode {
            FakePlayersMode::Add(delta) => online.saturating_add(delta),
            FakePlayersMode::Constant(val) => val,
            FakePlayersMode::Minimum(min_val) => online.max(min_val),
            FakePlayersMode::Random(a, b) => {
                let low = a.min(b);
                let high = a.max(b);
                let span = (i64::from(high) - i64::from(low)) as u64;
                let offset = if span == 0 {
                    0
                } else {
                    (rng_u64 % (span + 1)) as i64
                };
                let added = (i64::from(low) + offset)
                    .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                online.saturating_add(added)
            }
            FakePlayersMode::Percent(pct) => {
                let extra = ((f64::from(online)) * (pct / 100.0)).ceil();
                let added = if extra.is_finite() {
                    extra.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
                } else {
                    0
                };
                online.saturating_add(added)
            }
        }
        .max(0);
    }

    let mut max = raw_max.max(0);
    if settings.just_x_more_settings.enabled {
        max = online.saturating_add(settings.just_x_more_settings.x_value);
    } else if settings.max_players_enabled {
        max = settings.max_players;
    }
    max = max.max(0);

    if !settings.allow_exceeding_maximum && online > max {
        online = max;
    }

    ComputedPlayerCount {
        online,
        max,
        hide_players: settings.hide_player_count,
        disable_hover: settings.disable_player_list_hover || settings.hide_player_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{FakePlayersSettings, JustXMoreSettings};

    fn base_settings() -> PlayerCountSettings {
        PlayerCountSettings {
            max_players_enabled: true,
            max_players: 69,
            disable_player_list_hover: false,
            hide_player_count: false,
            allow_exceeding_maximum: false,
            fake_players: FakePlayersSettings::default(),
            just_x_more_settings: JustXMoreSettings::default(),
            servers: Vec::new(),
        }
    }

    #[test]
    fn just_x_more_overrides_max_players() {
        let mut s = base_settings();
        s.just_x_more_settings.enabled = true;
        s.just_x_more_settings.x_value = 3;
        let out = compute_player_count(16, 100, &s, 0);
        assert_eq!(out.online, 16);
        assert_eq!(out.max, 19);
    }

    #[test]
    fn fake_players_all_five_modes() {
        // Add
        let mut s = base_settings();
        s.fake_players.enabled = true;
        s.fake_players.mode = FakePlayersMode::Add(5);
        assert_eq!(compute_player_count(10, 100, &s, 0).online, 15);

        // Constant
        s.fake_players.mode = FakePlayersMode::Constant(42);
        assert_eq!(compute_player_count(0, 100, &s, 0).online, 42);

        // Minimum
        s.fake_players.mode = FakePlayersMode::Minimum(7);
        assert_eq!(compute_player_count(2, 100, &s, 0).online, 7);
        assert_eq!(compute_player_count(12, 100, &s, 0).online, 12);

        // Random (3..=6)
        s.fake_players.mode = FakePlayersMode::Random(3, 6);
        assert_eq!(compute_player_count(10, 100, &s, 0).online, 13);
        assert_eq!(compute_player_count(10, 100, &s, 1).online, 14);
        assert_eq!(compute_player_count(10, 100, &s, 2).online, 15);
        assert_eq!(compute_player_count(10, 100, &s, 3).online, 16);
        assert_eq!(compute_player_count(10, 100, &s, 4).online, 13);

        // Percent (25%, rounding up: ceil(10 * 0.25) = 3 -> 13; ceil(1 * 0.25) = 1 -> 2; 0 -> 0)
        s.fake_players.mode = FakePlayersMode::Percent(25.0);
        assert_eq!(compute_player_count(10, 100, &s, 0).online, 13);
        assert_eq!(compute_player_count(1, 100, &s, 0).online, 2);
        assert_eq!(compute_player_count(0, 100, &s, 0).online, 0);
    }

    #[test]
    fn allow_exceeding_maximum_caps_or_allows() {
        let mut s = base_settings();
        s.max_players = 20;
        s.fake_players.enabled = true;
        s.fake_players.mode = FakePlayersMode::Constant(35);

        s.allow_exceeding_maximum = false;
        let capped = compute_player_count(5, 100, &s, 0);
        assert_eq!(capped.online, 20);
        assert_eq!(capped.max, 20);

        s.allow_exceeding_maximum = true;
        let uncapped = compute_player_count(5, 100, &s, 0);
        assert_eq!(uncapped.online, 35);
        assert_eq!(uncapped.max, 20);
    }

    #[test]
    fn fake_players_combined_with_just_x_more() {
        let mut s = base_settings();
        s.fake_players.enabled = true;
        s.fake_players.mode = FakePlayersMode::Percent(50.0);
        s.just_x_more_settings.enabled = true;
        s.just_x_more_settings.x_value = 1;
        // 10 + ceil(5.0) = 15 online, max = 15 + 1 = 16
        let out = compute_player_count(10, 100, &s, 0);
        assert_eq!(out.online, 15);
        assert_eq!(out.max, 16);
    }

    #[test]
    fn hide_player_count_also_disables_hover() {
        let mut s = base_settings();
        s.hide_player_count = true;
        let out = compute_player_count(5, 20, &s, 0);
        assert!(out.hide_players);
        assert!(out.disable_hover);
    }
}
