//! Pure-Rust binary decoder for classic NBS (v0) and OpenNBS (v1..=v5) `.nbs` files.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use thiserror::Error;

/// Maximum reasonable file size for a `.nbs` song (32 MiB) to guard against malformed inputs.
const MAX_NBS_BYTES: usize = 32 * 1024 * 1024;
/// Maximum string byte length allowed inside an NBS header field.
const MAX_NBS_STRING_BYTES: usize = 1024 * 1024;
/// Maximum number of layers parsed from a single NBS file.
const MAX_LAYERS: usize = 4096;
/// Maximum number of total notes decoded from a single NBS file to prevent OOM DoS.
const MAX_NOTES: usize = 250_000;
/// Maximum number of custom instruments parsed from a single NBS file.
const MAX_CUSTOM_INSTRUMENTS: usize = 256;

/// Errors returned when decoding or loading an NBS file.
#[derive(Debug, Error)]
pub enum NbsError {
    #[error("I/O error reading NBS file: {0}")]
    Io(#[from] std::io::Error),
    #[error("NBS file exceeds maximum allowed size ({0} bytes)")]
    FileTooLarge(usize),
    #[error("unexpected end of NBS data at offset {offset} (needed {needed} bytes)")]
    UnexpectedEof { offset: usize, needed: usize },
    #[error("unsupported NBS version: {0}")]
    UnsupportedVersion(u8),
    #[error("NBS string length {0} exceeds safety limit")]
    StringTooLong(u32),
    #[error("NBS layer count {0} exceeds safety limit")]
    TooManyLayers(usize),
    #[error("NBS note count exceeds safety limit ({0})")]
    TooManyNotes(usize),
    #[error("invalid tick jump value (0) in note block stream")]
    InvalidJump,
}

/// A single decoded note block event inside a layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// Layer index (`0..layers.len()`).
    pub layer: usize,
    /// Vanilla instrument ID (`0..=15`) or custom instrument ID (`>= first_custom_instrument`).
    pub instrument: u8,
    /// Note key (`0..=87`, standard Minecraft range `33..=57`, center `45` = F#4).
    pub key: u8,
    /// Velocity (`0..=100`, defaults to `100` in classic NBS v0..v3).
    pub velocity: u8,
    /// Stereo panning (`0..=200`, `100` = center; defaults to `100` in v0..v3).
    pub panning: u8,
    /// Fine pitch offset in cents (`-32768..=32767`, `0` = exact semitone).
    pub pitch: i16,
}

/// A decoded song layer header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    /// Display name of the layer.
    pub name: String,
    /// Whether the layer is locked in OpenNBS (v4+).
    pub locked: bool,
    /// Layer volume (`0..=100`).
    pub volume: u8,
    /// Stereo panning (`0..=200`, `100` = center; defaults to `100` in v0..v1).
    pub stereo: u8,
}

/// A custom instrument definition appended to the end of an NBS file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomInstrument {
    pub name: String,
    pub sound_file: String,
    pub pitch: u8,
    pub press_key: bool,
}

/// A fully decoded classic NBS (v0) or OpenNBS (v1..=v5) song.
#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    /// Format version (`0` = classic, `1..=5` = OpenNBS).
    pub version: u8,
    /// Number of vanilla instruments before custom IDs (16 for classic/modern vanilla).
    pub first_custom_instrument: u8,
    /// Total song length in NBS ticks.
    pub length: u16,
    /// Number of layers declared in the header.
    pub layer_height: u16,
    /// Song title.
    pub title: String,
    /// Song author.
    pub author: String,
    /// Original song author (for covers/transcriptions).
    pub original_author: String,
    /// Description text.
    pub description: String,
    /// Tempo in ticks per second (stored as `tps * 100` in the binary format).
    pub speed_tps: f32,
    /// Auto-save enabled flag.
    pub auto_save: bool,
    /// Auto-save duration in minutes.
    pub auto_save_duration: u8,
    /// Time signature (2..=8).
    pub time_signature: u8,
    /// Optional loop flag (OpenNBS v4+).
    pub loop_enabled: bool,
    /// Maximum loop count (0 = infinite, OpenNBS v4+).
    pub max_loop_count: u8,
    /// Tick offset to jump back to when looping (OpenNBS v4+).
    pub loop_start_tick: u16,
    /// Notes grouped by NBS tick index.
    pub notes_by_tick: BTreeMap<u32, Vec<Note>>,
    /// Layer metadata.
    pub layers: Vec<Layer>,
    /// Custom instrument metadata.
    pub custom_instruments: Vec<CustomInstrument>,
}

impl Song {
    /// Returns the display title, falling back to `"Untitled"` when empty.
    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            "Untitled"
        } else {
            &self.title
        }
    }

    /// Returns the song duration in seconds based on `length` and `speed_tps`.
    pub fn duration_seconds(&self) -> f32 {
        if self.speed_tps <= 0.0 || !self.speed_tps.is_finite() {
            0.0
        } else {
            f32::from(self.length) / self.speed_tps
        }
    }

    /// Returns the total number of notes across all ticks.
    pub fn note_count(&self) -> usize {
        self.notes_by_tick.values().map(Vec::len).sum()
    }

    /// Returns the notes scheduled for an exact NBS tick.
    pub fn notes_at(&self, tick: u32) -> &[Note] {
        self.notes_by_tick
            .get(&tick)
            .map_or(&[], Vec::as_slice)
    }

    /// Returns the volume (`0..=100`) of `layer_idx`, defaulting to `100` if absent.
    pub fn layer_volume(&self, layer_idx: usize) -> u8 {
        self.layers.get(layer_idx).map_or(100, |l| l.volume)
    }
}

/// Loads and decodes a `.nbs` file from disk.
pub fn load_nbs_file(path: &Path) -> Result<Song, NbsError> {
    let meta = fs::metadata(path)?;
    if meta.len() as usize > MAX_NBS_BYTES {
        return Err(NbsError::FileTooLarge(meta.len() as usize));
    }
    let bytes = fs::read(path)?;
    parse_nbs(&bytes)
}

/// Decodes a `.nbs` binary buffer supporting classic NBS (v0) and OpenNBS (v1..=v5).
pub fn parse_nbs(data: &[u8]) -> Result<Song, NbsError> {
    if data.len() > MAX_NBS_BYTES {
        return Err(NbsError::FileTooLarge(data.len()));
    }
    let mut r = Cursor::new(data);

    // Classic NBS stores song length directly as the first u16 (non-zero).
    // OpenNBS (v1..=v5) sets the first two bytes to 0x00, 0x00.
    let first_word = r.read_u16()?;
    let (version, first_custom_instrument, length) = if first_word == 0 {
        let ver = r.read_u8()?;
        if ver > 5 {
            return Err(NbsError::UnsupportedVersion(ver));
        }
        let vanilla_instruments = r.read_u8()?;
        let song_len = if ver >= 3 {
            r.read_u16()?
        } else {
            // OpenNBS v1/v2 omitted song length and derived it from the last note tick.
            0
        };
        (ver, vanilla_instruments, song_len)
    } else {
        (0, 16, first_word)
    };

    let layer_height = r.read_u16()?;
    let title = r.read_nbs_string()?;
    let author = r.read_nbs_string()?;
    let original_author = r.read_nbs_string()?;
    let description = r.read_nbs_string()?;
    let tempo_hundredths = r.read_u16()?;
    let speed_tps = f32::from(tempo_hundredths) / 100.0;
    let auto_save = r.read_u8()? != 0;
    let auto_save_duration = r.read_u8()?;
    let time_signature = r.read_u8()?;

    // Statistics (minutes spent, left clicks, right clicks, blocks added, blocks removed)
    let _minutes_spent = r.read_i32()?;
    let _left_clicks = r.read_i32()?;
    let _right_clicks = r.read_i32()?;
    let _blocks_added = r.read_i32()?;
    let _blocks_removed = r.read_i32()?;
    let _midi_name = r.read_nbs_string()?;

    let (loop_enabled, max_loop_count, loop_start_tick) = if version >= 4 {
        let loop_flag = r.read_u8()? != 0;
        let max_loops = r.read_u8()?;
        let loop_start = r.read_u16()?;
        (loop_flag, max_loops, loop_start)
    } else {
        (false, 0, 0)
    };

    // Read note blocks using tick jumps and layer jumps.
    let mut notes_by_tick: BTreeMap<u32, Vec<Note>> = BTreeMap::new();
    let mut total_notes: usize = 0;
    let mut current_tick: i32 = -1;
    let mut max_tick_seen: u32 = 0;

    loop {
        let jump_ticks = r.read_u16()?;
        if jump_ticks == 0 {
            break;
        }
        current_tick = current_tick.saturating_add(i32::from(jump_ticks));
        let tick_u32 = u32::try_from(current_tick).map_err(|_| NbsError::InvalidJump)?;
        if tick_u32 > max_tick_seen {
            max_tick_seen = tick_u32;
        }

        let mut current_layer: i32 = -1;
        loop {
            let jump_layers = r.read_u16()?;
            if jump_layers == 0 {
                break;
            }
            current_layer = current_layer.saturating_add(i32::from(jump_layers));
            let layer_idx = usize::try_from(current_layer).map_err(|_| NbsError::InvalidJump)?;
            if layer_idx >= MAX_LAYERS {
                return Err(NbsError::TooManyLayers(layer_idx.saturating_add(1)));
            }

            let instrument = r.read_u8()?;
            let key = r.read_u8()?;
            let (velocity, panning, pitch) = if version >= 4 {
                let vel = r.read_u8()?;
                let pan = r.read_u8()?;
                let fine = r.read_i16()?;
                (vel, pan, fine)
            } else {
                (100, 100, 0)
            };

            total_notes = total_notes.saturating_add(1);
            if total_notes > MAX_NOTES {
                return Err(NbsError::TooManyNotes(MAX_NOTES));
            }
            notes_by_tick.entry(tick_u32).or_default().push(Note {
                layer: layer_idx,
                instrument,
                key,
                velocity,
                panning,
                pitch,
            });
        }
    }

    let resolved_length = if version == 0 || version >= 3 {
        length
    } else {
        u16::try_from(max_tick_seen).unwrap_or(u16::MAX)
    };

    // Layers section (optional if file ends right after notes).
    let layer_count = usize::from(layer_height);
    if layer_count > MAX_LAYERS {
        return Err(NbsError::TooManyLayers(layer_count));
    }
    let mut layers = Vec::with_capacity(layer_count);
    for _ in 0..layer_count {
        if r.remaining() == 0 {
            break;
        }
        let name = r.read_nbs_string()?;
        let locked = if version >= 4 && r.remaining() >= 1 {
            r.read_u8()? != 0
        } else {
            false
        };
        let volume = if r.remaining() >= 1 {
            r.read_u8()?
        } else {
            100
        };
        let stereo = if version >= 2 && r.remaining() >= 1 {
            r.read_u8()?
        } else {
            100
        };
        layers.push(Layer {
            name,
            locked,
            volume,
            stereo,
        });
    }

    // Custom instruments section (optional).
    let mut custom_instruments = Vec::new();
    if r.remaining() >= 1 {
        let count = usize::from(r.read_u8()?).min(MAX_CUSTOM_INSTRUMENTS);
        for _ in 0..count {
            if r.remaining() < 4 {
                break;
            }
            let name = r.read_nbs_string()?;
            let sound_file = r.read_nbs_string()?;
            let pitch = if r.remaining() >= 1 {
                r.read_u8()?
            } else {
                45
            };
            let press_key = if r.remaining() >= 1 {
                r.read_u8()? != 0
            } else {
                false
            };
            custom_instruments.push(CustomInstrument {
                name,
                sound_file,
                pitch,
                press_key,
            });
        }
    }

    Ok(Song {
        version,
        first_custom_instrument,
        length: resolved_length,
        layer_height,
        title,
        author,
        original_author,
        description,
        speed_tps,
        auto_save,
        auto_save_duration,
        time_signature,
        loop_enabled,
        max_loop_count,
        loop_start_tick,
        notes_by_tick,
        layers,
        custom_instruments,
    })
}

/// Bounds-checked little-endian binary reader.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], NbsError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(NbsError::UnexpectedEof {
                offset: self.pos,
                needed: n,
            })?;
        if end > self.data.len() {
            return Err(NbsError::UnexpectedEof {
                offset: self.pos,
                needed: n,
            });
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, NbsError> {
        Ok(self.take(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, NbsError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_i16(&mut self) -> Result<i16, NbsError> {
        let b = self.take(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    fn read_i32(&mut self) -> Result<i32, NbsError> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_nbs_string(&mut self) -> Result<String, NbsError> {
        let len_i32 = self.read_i32()?;
        let len = u32::try_from(len_i32).map_err(|_| NbsError::StringTooLong(0))?;
        let len_usize = usize::try_from(len).map_err(|_| NbsError::StringTooLong(len))?;
        if len_usize > MAX_NBS_STRING_BYTES {
            return Err(NbsError::StringTooLong(len));
        }
        let bytes = self.take(len_usize)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_nbs_string(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as i32).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    fn build_classic_v0_nbs() -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&4u16.to_le_bytes()); // length = 4 ticks
        buf.extend_from_slice(&2u16.to_le_bytes()); // 2 layers
        push_nbs_string(&mut buf, "Classic Theme");
        push_nbs_string(&mut buf, "AuthorA");
        push_nbs_string(&mut buf, "OrigA");
        push_nbs_string(&mut buf, "A classic v0 song");
        buf.extend_from_slice(&1000u16.to_le_bytes()); // 10.00 TPS
        buf.push(1); // auto_save
        buf.push(10); // auto_save_duration
        buf.push(4); // time_signature
        for _ in 0..5 {
            buf.extend_from_slice(&0i32.to_le_bytes());
        }
        push_nbs_string(&mut buf, "classic.mid");

        // Tick 0: layer 0 harp key 45, layer 1 bass key 33
        buf.extend_from_slice(&1u16.to_le_bytes()); // jump tick +1 -> 0
        buf.extend_from_slice(&1u16.to_le_bytes()); // jump layer +1 -> 0
        buf.push(0); // harp
        buf.push(45); // F#4
        buf.extend_from_slice(&1u16.to_le_bytes()); // jump layer +1 -> 1
        buf.push(1); // bass
        buf.push(33); // F#3
        buf.extend_from_slice(&0u16.to_le_bytes()); // end tick 0

        // Tick 3: layer 0 pling key 57
        buf.extend_from_slice(&3u16.to_le_bytes()); // jump tick +3 -> 3
        buf.extend_from_slice(&1u16.to_le_bytes()); // jump layer +1 -> 0
        buf.push(15); // pling
        buf.push(57); // F#5
        buf.extend_from_slice(&0u16.to_le_bytes()); // end tick 3
        buf.extend_from_slice(&0u16.to_le_bytes()); // end notes

        // Layers
        push_nbs_string(&mut buf, "Melody");
        buf.push(100);
        push_nbs_string(&mut buf, "Bass");
        buf.push(75);
        buf.push(0); // 0 custom instruments
        buf
    }

    fn build_opennbs_v5() -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&0u16.to_le_bytes()); // OpenNBS marker
        buf.push(5); // version 5
        buf.push(16); // vanilla instrument count
        buf.extend_from_slice(&8u16.to_le_bytes()); // length = 8
        buf.extend_from_slice(&1u16.to_le_bytes()); // 1 layer
        push_nbs_string(&mut buf, "Modern v5");
        push_nbs_string(&mut buf, "ComposerB");
        push_nbs_string(&mut buf, "OrigB");
        push_nbs_string(&mut buf, "OpenNBS v5 test");
        buf.extend_from_slice(&2000u16.to_le_bytes()); // 20.00 TPS
        buf.push(0); // auto_save
        buf.push(15); // auto_save_duration
        buf.push(4); // time_signature
        for _ in 0..5 {
            buf.extend_from_slice(&0i32.to_le_bytes());
        }
        push_nbs_string(&mut buf, "modern.mid");
        buf.push(1); // loop_enabled
        buf.push(2); // max_loop_count
        buf.extend_from_slice(&2u16.to_le_bytes()); // loop_start_tick

        // Tick 2: layer 0 flute key 45, vel 80, pan 120, pitch +100 cents
        buf.extend_from_slice(&3u16.to_le_bytes()); // jump tick +3 -> 2
        buf.extend_from_slice(&1u16.to_le_bytes()); // jump layer +1 -> 0
        buf.push(6); // flute
        buf.push(45);
        buf.push(80);
        buf.push(120);
        buf.extend_from_slice(&100i16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes()); // end tick
        buf.extend_from_slice(&0u16.to_le_bytes()); // end notes

        // Layer 0
        push_nbs_string(&mut buf, "Lead");
        buf.push(1); // locked
        buf.push(90); // volume
        buf.push(110); // stereo

        // 1 custom instrument
        buf.push(1);
        push_nbs_string(&mut buf, "CustomSynth");
        push_nbs_string(&mut buf, "custom_synth.ogg");
        buf.push(45);
        buf.push(1);
        buf
    }

    #[test]
    fn decodes_classic_nbs_v0() {
        let song = parse_nbs(&build_classic_v0_nbs()).expect("valid v0 NBS");
        assert_eq!(song.version, 0);
        assert_eq!(song.first_custom_instrument, 16);
        assert_eq!(song.length, 4);
        assert_eq!(song.layer_height, 2);
        assert_eq!(song.title, "Classic Theme");
        assert_eq!(song.author, "AuthorA");
        assert_eq!(song.original_author, "OrigA");
        assert!((song.speed_tps - 10.0).abs() < 1e-6);
        assert_eq!(song.note_count(), 3);
        assert_eq!(song.notes_at(0).len(), 2);
        assert_eq!(song.notes_at(0)[0].instrument, 0);
        assert_eq!(song.notes_at(0)[0].key, 45);
        assert_eq!(song.notes_at(0)[0].velocity, 100);
        assert_eq!(song.notes_at(3)[0].instrument, 15);
        assert_eq!(song.notes_at(3)[0].key, 57);
        assert_eq!(song.layers.len(), 2);
        assert_eq!(song.layer_volume(1), 75);
    }

    #[test]
    fn decodes_opennbs_v5() {
        let song = parse_nbs(&build_opennbs_v5()).expect("valid v5 OpenNBS");
        assert_eq!(song.version, 5);
        assert_eq!(song.length, 8);
        assert_eq!(song.title, "Modern v5");
        assert!((song.speed_tps - 20.0).abs() < 1e-6);
        assert!(song.loop_enabled);
        assert_eq!(song.max_loop_count, 2);
        assert_eq!(song.loop_start_tick, 2);
        assert_eq!(song.notes_at(2).len(), 1);
        let note = &song.notes_at(2)[0];
        assert_eq!(note.instrument, 6);
        assert_eq!(note.velocity, 80);
        assert_eq!(note.panning, 120);
        assert_eq!(note.pitch, 100);
        assert_eq!(song.layers.len(), 1);
        assert!(song.layers[0].locked);
        assert_eq!(song.layers[0].volume, 90);
        assert_eq!(song.layers[0].stereo, 110);
        assert_eq!(song.custom_instruments.len(), 1);
        assert_eq!(song.custom_instruments[0].name, "CustomSynth");
        assert!(song.custom_instruments[0].press_key);
    }

    #[test]
    fn rejects_unsupported_version_and_truncated_input() {
        let bad_ver = [0u8, 0u8, 9u8, 16u8];
        assert!(matches!(
            parse_nbs(&bad_ver),
            Err(NbsError::UnsupportedVersion(9))
        ));
        assert!(matches!(
            parse_nbs(&[1u8]),
            Err(NbsError::UnexpectedEof { .. })
        ));
    }
}
