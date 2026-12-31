//! Global GUI button definitions, pagination math, and media formatting wrappers.

use serde::{Deserialize, Serialize};
use soulshale_plugin::abi::Vec3;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::bossbar::{BarColor, BarStyle, BossBar};
use soulshale_plugin::{Player, Result, Uuid};

use crate::color::{ColorOptions, to_text};

/// Default base64 head texture for `GlobalGui.Pages.Previous` (from `CMILib/config.yml`).
pub const DEFAULT_PREVIOUS_HEAD: &str = "head:eyJ0ZXh0dXJlcyI6eyJTS0lOIjp7InVybCI6Imh0dHA6Ly90ZXh0dXJlcy5taW5lY3JhZnQubmV0L3RleHR1cmUvMzdhZWU5YTc1YmYwZGY3ODk3MTgzMDE1Y2NhMGIyYTdkNzU1YzYzMzg4ZmYwMTc1MmQ1ZjQ0MTlmYzY0NSJ9fX0=";
/// Default base64 head texture for `GlobalGui.Pages.Next` (from `CMILib/config.yml`).
pub const DEFAULT_NEXT_HEAD: &str = "head:eyJ0ZXh0dXJlcyI6eyJTS0lOIjp7InVybCI6Imh0dHA6Ly90ZXh0dXJlcy5taW5lY3JhZnQubmV0L3RleHR1cmUvNjgyYWQxYjljYjRkZDIxMjU5YzBkNzVhYTMxNWZmMzg5YzNjZWY3NTJiZTM5NDkzMzgxNjRiYWM4NGE5NmUifX19";
/// Default base64 head texture for `GlobalGui.Pages.Middle` (from `CMILib/config.yml`).
pub const DEFAULT_MIDDLE_HEAD: &str = "head:eyJ0ZXh0dXJlcyI6eyJTS0lOIjp7InVybCI6Imh0dHA6Ly90ZXh0dXJlcy5taW5lY3JhZnQubmV0L3RleHR1cmUvZmEyYWZhN2JiMDYzYWMxZmYzYmJlMDhkMmM1NThhN2RmMmUyYmFjZGYxNWRhYzJhNjQ2NjJkYzQwZjhmZGJhZCJ9fX0=";
/// Default base64 head texture for `GlobalGui.Close` (from `CMILib/config.yml`).
pub const DEFAULT_CLOSE_HEAD: &str = "head:eyJ0ZXh0dXJlcyI6eyJTS0lOIjp7InVybCI6Imh0dHA6Ly90ZXh0dXJlcy5taW5lY3JhZnQubmV0L3RleHR1cmUvYzM4YWIxNDU3NDdiNGJkMDljZTAzNTQzNTQ5NDhjZTY5ZmY2ZjQxZDllMDk4YzY4NDhiODBlMTg3ZTkxOSJ9fX0=";
/// Default base64 head texture for `GlobalGui.Info` (from `CMILib/config.yml`).
pub const DEFAULT_INFO_HEAD: &str = "head:eyJ0ZXh0dXJlcyI6eyJTS0lOIjp7InVybCI6Imh0dHA6Ly90ZXh0dXJlcy5taW5lY3JhZnQubmV0L3RleHR1cmUvMjcwNWZkOTRhMGM0MzE5MjdmYjRlNjM5YjBmY2ZiNDk3MTdlNDEyMjg1YTAyYjQzOWUwMTEyZGEyMmIyZTJlYyJ9fX0=";

/// Standard `CMILib` `GlobalGui.Pages` icons.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalGuiPages {
    #[serde(alias = "Previous")]
    pub previous: String,
    #[serde(alias = "Next")]
    pub next: String,
    #[serde(alias = "Middle")]
    pub middle: String,
}

impl Default for GlobalGuiPages {
    fn default() -> Self {
        Self {
            previous: DEFAULT_PREVIOUS_HEAD.to_owned(),
            next: DEFAULT_NEXT_HEAD.to_owned(),
            middle: DEFAULT_MIDDLE_HEAD.to_owned(),
        }
    }
}

/// Standard `CMILib` `GlobalGui` configuration section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalGuiConfig {
    #[serde(alias = "EmptyField")]
    pub empty_field: String,
    #[serde(alias = "Pages")]
    pub pages: GlobalGuiPages,
    #[serde(alias = "Close")]
    pub close: String,
    #[serde(alias = "Info")]
    pub info: String,
}

impl Default for GlobalGuiConfig {
    fn default() -> Self {
        Self {
            empty_field: "BLACK_STAINED_GLASS_PANE".to_owned(),
            pages: GlobalGuiPages::default(),
            close: DEFAULT_CLOSE_HEAD.to_owned(),
            info: DEFAULT_INFO_HEAD.to_owned(),
        }
    }
}

/// Parsed icon specification from a `GlobalGui` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuiIconSpec {
    /// Vanilla material key (e.g., `minecraft:black_stained_glass_pane`).
    Material(String),
    /// Base64 skin texture for a player head.
    Base64Head(String),
    /// Named player head.
    PlayerHead(String),
}

impl GuiIconSpec {
    /// Parses `head:<base64>`, `player:<name>`, or a material identifier.
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if let Some(b64) = trimmed.strip_prefix("head:") {
            Self::Base64Head(b64.to_owned())
        } else if let Some(b64) = trimmed.strip_prefix("basehead-") {
            Self::Base64Head(b64.to_owned())
        } else if let Some(name) = trimmed.strip_prefix("player:") {
            Self::PlayerHead(name.to_owned())
        } else if let Some(name) = trimmed.strip_prefix("head-") {
            Self::PlayerHead(name.to_owned())
        } else {
            let lower = trimmed.to_ascii_lowercase();
            let key = if lower.contains(':') {
                lower
            } else {
                format!("minecraft:{lower}")
            };
            Self::Material(key)
        }
    }
}

/// Standard navigation slot positions in the bottom row of a chest GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavSlots {
    /// Total menu size (`rows * 9`, valid range `9..=54`).
    pub size: usize,
    /// Previous page button slot.
    pub previous: usize,
    /// Middle/page indicator button slot.
    pub middle: usize,
    /// Next page button slot.
    pub next: usize,
    /// Close button slot.
    pub close: usize,
    /// Info button slot.
    pub info: usize,
}

impl NavSlots {
    /// Computes standard footer navigation slots for a chest of `rows` (`1..=6`).
    pub const fn for_rows(rows: usize) -> Self {
        let clamped_rows = if rows < 2 {
            2
        } else if rows > 6 {
            6
        } else {
            rows
        };
        let size = clamped_rows * 9;
        let footer = (clamped_rows - 1) * 9;
        Self {
            size,
            info: footer,
            previous: footer + 3,
            middle: footer + 4,
            next: footer + 5,
            close: footer + 8,
        }
    }

    /// Returns all footer filler slots not occupied by nav buttons.
    pub fn footer_filler_slots(&self) -> Vec<usize> {
        let footer = self.size - 9;
        (footer..self.size)
            .filter(|s| {
                *s != self.info
                    && *s != self.previous
                    && *s != self.middle
                    && *s != self.next
                    && *s != self.close
            })
            .collect()
    }
}

/// Calculated page slice and navigation flags for a paginated chest GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageLayout {
    /// 0-based active page index.
    pub page: usize,
    /// Total pages (always >= 1).
    pub total_pages: usize,
    /// Total item count across all pages.
    pub total_items: usize,
    /// Maximum content items per page.
    pub page_size: usize,
    /// Start index (inclusive) into the item slice.
    pub start: usize,
    /// End index (exclusive) into the item slice.
    pub end: usize,
    /// Whether a previous page exists.
    pub has_previous: bool,
    /// Whether a next page exists.
    pub has_next: bool,
}

impl PageLayout {
    /// Calculates pagination state for `total_items`, `page_size`, and requested 0-based `page`.
    pub fn calculate(total_items: usize, page_size: usize, requested_page: usize) -> Self {
        let effective_size = page_size.max(1);
        let total_pages = if total_items == 0 {
            1
        } else {
            total_items.div_ceil(effective_size)
        };
        let page = requested_page.min(total_pages - 1);
        let start = page * effective_size;
        let end = (start + effective_size).min(total_items);
        Self {
            page,
            total_pages,
            total_items,
            page_size: effective_size,
            start,
            end,
            has_previous: page > 0,
            has_next: page + 1 < total_pages,
        }
    }

    /// 1-based page number suitable for display (`"Page 1/3"`).
    #[inline]
    pub const fn page_one_based(&self) -> usize {
        self.page + 1
    }

    /// Slices `items` to the entries visible on this page.
    pub fn slice<'a, T>(&self, items: &'a [T]) -> &'a [T] {
        let end = self.end.min(items.len());
        let start = self.start.min(end);
        &items[start..end]
    }
}

/// Returns usable inner content slots for a bordered chest GUI (`rows` in `3..=6`).
pub fn bordered_content_slots(rows: usize) -> Vec<usize> {
    let clamped = rows.clamp(3, 6);
    let mut slots = Vec::with_capacity((clamped - 2) * 7);
    for row in 1..(clamped - 1) {
        for col in 1..8 {
            slots.push(row * 9 + col);
        }
    }
    slots
}

/// Sound cue helper wrapping `Player::sound`.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundCue {
    /// Namespaced sound key (e.g., `minecraft:entity.experience_orb.pickup`).
    pub sound: String,
    /// ABI sound source constant (`soulshale_plugin::abi::players::sound_source::*`).
    pub source: u32,
    /// Volume multiplier (`1.0` default).
    pub volume: f32,
    /// Pitch multiplier (`1.0` default).
    pub pitch: f32,
}

impl SoundCue {
    /// Creates a new UI/master sound cue.
    pub fn new(sound: &str, volume: f32, pitch: f32) -> Self {
        Self {
            sound: normalize_sound_key(sound),
            source: sound_source::MASTER,
            volume,
            pitch,
        }
    }

    /// Parses `"SOUND_NAME[:volume[:pitch]]"` (case-insensitive, Bukkit or namespaced).
    pub fn parse(spec: &str) -> Option<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mut parts = trimmed.split(':');
        let first = parts.next()?;
        let (name, rest_vol, rest_pitch) = if first == "minecraft" {
            let id = parts.next()?;
            (format!("minecraft:{id}"), parts.next(), parts.next())
        } else {
            (first.to_owned(), parts.next(), parts.next())
        };
        let volume = rest_vol
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(1.0);
        let pitch = rest_pitch
            .and_then(|p| p.parse::<f32>().ok())
            .filter(|p| p.is_finite() && *p > 0.0)
            .unwrap_or(1.0);
        Some(Self::new(&name, volume, pitch))
    }

    /// Plays this sound for `player` at `pos`.
    pub fn play(&self, player: Player, pos: Vec3) -> Result<()> {
        player.sound(&self.sound, self.source, pos, self.volume, self.pitch)
    }
}

fn normalize_sound_key(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.contains(':') {
        trimmed
    } else if trimmed.contains('.') {
        format!("minecraft:{trimmed}")
    } else {
        format!("minecraft:{}", trimmed.replace('_', "."))
    }
}

/// Title/subtitle cue wrapper around `Player::title`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleCue {
    pub title: String,
    pub subtitle: String,
    pub fade_in_ticks: i32,
    pub stay_ticks: i32,
    pub fade_out_ticks: i32,
}

impl TitleCue {
    /// Creates a title cue with standard Minecraft timing (10, 70, 20 ticks).
    pub fn new(title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: subtitle.into(),
            fade_in_ticks: 10,
            stay_ticks: 70,
            fade_out_ticks: 20,
        }
    }

    /// Sends this title to `player` rendered with `ColorOptions`.
    pub fn send(&self, player: Player, opts: &ColorOptions) -> Result<()> {
        let title_text = to_text(&self.title, opts);
        let subtitle_text = to_text(&self.subtitle, opts);
        player.title(
            &title_text,
            &subtitle_text,
            self.fade_in_ticks,
            self.stay_ticks,
            self.fade_out_ticks,
        )
    }
}

/// Actionbar cue wrapper around `Player::action_bar`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionBarCue {
    pub text: String,
}

impl ActionBarCue {
    /// Creates a new actionbar cue.
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    /// Sends this actionbar message to `player` rendered with `ColorOptions`.
    pub fn send(&self, player: Player, opts: &ColorOptions) -> Result<()> {
        player.action_bar(to_text(&self.text, opts))
    }
}

/// Bossbar cue wrapper around `soulshale_plugin::bossbar::BossBar`.
#[derive(Clone, Debug, PartialEq)]
pub struct BossBarCue {
    pub title: String,
    pub progress: f32,
    pub color: BarColor,
    pub style: BarStyle,
}

impl BossBarCue {
    /// Creates a new bossbar cue.
    pub fn new(title: impl Into<String>, progress: f32, color: BarColor, style: BarStyle) -> Self {
        Self {
            title: title.into(),
            progress: progress.clamp(0.0, 1.0),
            color,
            style,
        }
    }

    /// Creates a live [`BossBar`] and displays it to `viewers`.
    pub fn show(&self, viewers: &[Uuid], opts: &ColorOptions) -> Result<BossBar> {
        let bar = BossBar::new(to_text(&self.title, opts), self.progress, self.color, self.style)?;
        bar.show(viewers)?;
        Ok(bar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_global_gui_matches_cmilib_heads() {
        let cfg = GlobalGuiConfig::default();
        assert_eq!(cfg.empty_field, "BLACK_STAINED_GLASS_PANE");
        assert!(cfg.pages.previous.starts_with("head:"));
        assert!(cfg.pages.next.starts_with("head:"));
        assert!(cfg.pages.middle.starts_with("head:"));
        assert!(cfg.close.starts_with("head:"));
        assert!(cfg.info.starts_with("head:"));

        assert!(matches!(
            GuiIconSpec::parse(&cfg.pages.previous),
            GuiIconSpec::Base64Head(_)
        ));
        assert_eq!(
            GuiIconSpec::parse("BLACK_STAINED_GLASS_PANE"),
            GuiIconSpec::Material("minecraft:black_stained_glass_pane".to_owned())
        );
        assert_eq!(
            GuiIconSpec::parse("player:Steve"),
            GuiIconSpec::PlayerHead("Steve".to_owned())
        );
    }

    #[test]
    fn pagination_and_nav_slots_math() {
        let nav = NavSlots::for_rows(6);
        assert_eq!(nav.size, 54);
        assert_eq!(nav.info, 45);
        assert_eq!(nav.previous, 48);
        assert_eq!(nav.middle, 49);
        assert_eq!(nav.next, 50);
        assert_eq!(nav.close, 53);
        assert_eq!(nav.footer_filler_slots(), vec![46, 47, 51, 52]);

        let empty = PageLayout::calculate(0, 45, 5);
        assert_eq!(empty.total_pages, 1);
        assert_eq!(empty.page, 0);
        assert!(!empty.has_previous);
        assert!(!empty.has_next);

        let items: Vec<usize> = (0..100).collect();
        let p0 = PageLayout::calculate(items.len(), 45, 0);
        assert_eq!(p0.total_pages, 3);
        assert!(!p0.has_previous);
        assert!(p0.has_next);
        assert_eq!(p0.slice(&items).len(), 45);

        let p2 = PageLayout::calculate(items.len(), 45, 99);
        assert_eq!(p2.page, 2);
        assert_eq!(p2.page_one_based(), 3);
        assert!(p2.has_previous);
        assert!(!p2.has_next);
        assert_eq!(p2.slice(&items), &(90..100).collect::<Vec<_>>()[..]);

        assert_eq!(bordered_content_slots(6).len(), 28);
    }

    #[test]
    fn sound_cue_normalization() {
        let cue = SoundCue::parse("ENTITY_EXPERIENCE_ORB_PICKUP:0.8:1.5").expect("valid cue");
        assert_eq!(cue.sound, "minecraft:entity.experience.orb.pickup");
        assert!((cue.volume - 0.8).abs() < 1e-6);
        assert!((cue.pitch - 1.5).abs() < 1e-6);

        let ns = SoundCue::parse("minecraft:ui.button.click:0.5:1.0").expect("valid ns cue");
        assert_eq!(ns.sound, "minecraft:ui.button.click");
        assert!((ns.volume - 0.5).abs() < 1e-6);
    }
}
