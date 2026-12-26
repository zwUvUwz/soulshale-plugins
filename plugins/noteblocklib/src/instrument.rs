//! Instrument ID mapping and pitch calculation matching NoteBlockAPI 1.7.0.

/// Maps an NBS vanilla instrument ID (`0..=15`) to its Minecraft `block.note_block.*` sound key.
///
/// IDs outside `0..=15` fall back to `"minecraft:block.note_block.harp"`.
pub const fn instrument_sound_key(id: u8) -> &'static str {
    match id {
        0 => "minecraft:block.note_block.harp",
        1 => "minecraft:block.note_block.bass",
        2 => "minecraft:block.note_block.basedrum",
        3 => "minecraft:block.note_block.snare",
        4 => "minecraft:block.note_block.hat",
        5 => "minecraft:block.note_block.guitar",
        6 => "minecraft:block.note_block.flute",
        7 => "minecraft:block.note_block.bell",
        8 => "minecraft:block.note_block.chime",
        9 => "minecraft:block.note_block.xylophone",
        10 => "minecraft:block.note_block.iron_xylophone",
        11 => "minecraft:block.note_block.cow_bell",
        12 => "minecraft:block.note_block.didgeridoo",
        13 => "minecraft:block.note_block.bit",
        14 => "minecraft:block.note_block.banjo",
        15 => "minecraft:block.note_block.pling",
        _ => "minecraft:block.note_block.harp",
    }
}

/// Converts an NBS note key (`33..=57` standard two-octave range, centered on `45` = F#4)
/// and optional OpenNBS fine-pitch offset (in cents, where 100 cents = 1 semitone)
/// into the Minecraft sound pitch frequency multiplier `2^((key - 45 + pitch/100) / 12)`.
///
/// For vanilla clients, the effective pitch is clamped to `[0.5, 2.0]`.
#[inline]
pub fn note_pitch_clamped(key: u8, fine_pitch_cents: i16) -> f32 {
    let raw = note_pitch_unclamped(key, fine_pitch_cents);
    raw.clamp(0.5, 2.0)
}

/// Computes the exact unclamped frequency multiplier `2^((key - 45 + pitch/100) / 12)`.
#[inline]
pub fn note_pitch_unclamped(key: u8, fine_pitch_cents: i16) -> f32 {
    let semitones = (f32::from(key) - 45.0) + (f32::from(fine_pitch_cents) / 100.0);
    2.0_f32.powf(semitones / 12.0)
}

/// Computes the effective note volume combining master song volume, layer volume, and note velocity.
///
/// * `player_volume` is in `0.0..=1.0` (values outside are clamped).
/// * `layer_volume` is `0..=100` (from NBS layer header).
/// * `note_velocity` is `0..=100` (OpenNBS v4+; 100 for classic NBS).
#[inline]
pub fn note_volume(player_volume: f32, layer_volume: u8, note_velocity: u8) -> f32 {
    let pv = if player_volume.is_finite() {
        player_volume.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let lv = f32::from(layer_volume.min(100)) / 100.0;
    let nv = f32::from(note_velocity.min(100)) / 100.0;
    (pv * lv * nv).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_16_vanilla_instruments() {
        assert_eq!(instrument_sound_key(0), "minecraft:block.note_block.harp");
        assert_eq!(instrument_sound_key(1), "minecraft:block.note_block.bass");
        assert_eq!(instrument_sound_key(2), "minecraft:block.note_block.basedrum");
        assert_eq!(instrument_sound_key(3), "minecraft:block.note_block.snare");
        assert_eq!(instrument_sound_key(4), "minecraft:block.note_block.hat");
        assert_eq!(instrument_sound_key(5), "minecraft:block.note_block.guitar");
        assert_eq!(instrument_sound_key(6), "minecraft:block.note_block.flute");
        assert_eq!(instrument_sound_key(7), "minecraft:block.note_block.bell");
        assert_eq!(instrument_sound_key(8), "minecraft:block.note_block.chime");
        assert_eq!(instrument_sound_key(9), "minecraft:block.note_block.xylophone");
        assert_eq!(
            instrument_sound_key(10),
            "minecraft:block.note_block.iron_xylophone"
        );
        assert_eq!(instrument_sound_key(11), "minecraft:block.note_block.cow_bell");
        assert_eq!(
            instrument_sound_key(12),
            "minecraft:block.note_block.didgeridoo"
        );
        assert_eq!(instrument_sound_key(13), "minecraft:block.note_block.bit");
        assert_eq!(instrument_sound_key(14), "minecraft:block.note_block.banjo");
        assert_eq!(instrument_sound_key(15), "minecraft:block.note_block.pling");
        assert_eq!(instrument_sound_key(16), "minecraft:block.note_block.harp");
        assert_eq!(instrument_sound_key(255), "minecraft:block.note_block.harp");
    }

    #[test]
    fn pitch_formula_matches_standard_octaves() {
        assert!((note_pitch_clamped(33, 0) - 0.5).abs() < 1e-6);
        assert!((note_pitch_clamped(45, 0) - 1.0).abs() < 1e-6);
        assert!((note_pitch_clamped(57, 0) - 2.0).abs() < 1e-6);
        // One semitone above F#4 (key 46) = 2^(1/12)
        let expected_semi = 2.0_f32.powf(1.0 / 12.0);
        assert!((note_pitch_clamped(46, 0) - expected_semi).abs() < 1e-6);
        // +100 cents fine pitch equals +1 semitone
        assert!((note_pitch_clamped(45, 100) - expected_semi).abs() < 1e-6);
        // Clamping beyond 33..=57
        assert_eq!(note_pitch_clamped(0, 0), 0.5);
        assert_eq!(note_pitch_clamped(87, 0), 2.0);
    }

    #[test]
    fn volume_combines_and_clamps() {
        assert!((note_volume(1.0, 100, 100) - 1.0).abs() < 1e-6);
        assert!((note_volume(0.5, 80, 50) - 0.2).abs() < 1e-6);
        assert_eq!(note_volume(f32::NAN, 100, 100), 1.0);
        assert_eq!(note_volume(2.5, 100, 100), 1.0);
        assert_eq!(note_volume(-1.0, 100, 100), 0.0);
    }
}
