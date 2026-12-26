//! Minecraft glow colors (all 16 Vanilla team colors) and animated glow modes
//! (`Static`, `Rainbow`, `Flashing`, `FlashingRainbow`, `None`).

use std::fmt;

use soulshale_plugin::scoreboard::TeamColor;

/// All 16 Minecraft Vanilla scoreboard team colors supported by entity glow outlines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlowColor {
    /// `&0` / `#000000`
    Black,
    /// `&1` / `#0000AA`
    DarkBlue,
    /// `&2` / `#00AA00`
    DarkGreen,
    /// `&3` / `#00AAAA`
    DarkAqua,
    /// `&4` / `#AA0000`
    DarkRed,
    /// `&5` / `#AA00AA`
    DarkPurple,
    /// `&6` / `#FFAA00`
    Gold,
    /// `&7` / `#AAAAAA`
    Gray,
    /// `&8` / `#555555`
    DarkGray,
    /// `&9` / `#5555FF`
    Blue,
    /// `&a` / `#55FF55`
    Green,
    /// `&b` / `#55FFFF`
    Aqua,
    /// `&c` / `#FF5555`
    Red,
    /// `&d` / `#FF55FF`
    LightPurple,
    /// `&e` / `#FFFF55`
    Yellow,
    /// `&f` / `#FFFFFF`
    White,
}

impl GlowColor {
    /// Every supported Minecraft glow color in canonical Vanilla team order.
    pub const ALL: [GlowColor; 16] = [
        Self::Black,
        Self::DarkBlue,
        Self::DarkGreen,
        Self::DarkAqua,
        Self::DarkRed,
        Self::DarkPurple,
        Self::Gold,
        Self::Gray,
        Self::DarkGray,
        Self::Blue,
        Self::Green,
        Self::Aqua,
        Self::Red,
        Self::LightPurple,
        Self::Yellow,
        Self::White,
    ];

    /// Spectrum ordering used by `Rainbow` mode for smooth visual cycling.
    pub const RAINBOW_CYCLE: [GlowColor; 12] = [
        Self::Red,
        Self::Gold,
        Self::Yellow,
        Self::Green,
        Self::DarkGreen,
        Self::Aqua,
        Self::DarkAqua,
        Self::Blue,
        Self::DarkBlue,
        Self::DarkPurple,
        Self::LightPurple,
        Self::White,
    ];

    /// Canonical lowercase name matching Vanilla `TeamColor` and `fancyglow.<color>` nodes.
    #[must_use]
    pub const fn canonical_name(self) -> &'static str {
        match self {
            Self::Black => "black",
            Self::DarkBlue => "dark_blue",
            Self::DarkGreen => "dark_green",
            Self::DarkAqua => "dark_aqua",
            Self::DarkRed => "dark_red",
            Self::DarkPurple => "dark_purple",
            Self::Gold => "gold",
            Self::Gray => "gray",
            Self::DarkGray => "dark_gray",
            Self::Blue => "blue",
            Self::Green => "green",
            Self::Aqua => "aqua",
            Self::Red => "red",
            Self::LightPurple => "light_purple",
            Self::Yellow => "yellow",
            Self::White => "white",
        }
    }

    /// Human-readable default display name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Black => "Black",
            Self::DarkBlue => "Dark Blue",
            Self::DarkGreen => "Dark Green",
            Self::DarkAqua => "Dark Aqua",
            Self::DarkRed => "Dark Red",
            Self::DarkPurple => "Dark Purple",
            Self::Gold => "Gold",
            Self::Gray => "Gray",
            Self::DarkGray => "Dark Gray",
            Self::Blue => "Blue",
            Self::Green => "Green",
            Self::Aqua => "Aqua",
            Self::Red => "Red",
            Self::LightPurple => "Pink",
            Self::Yellow => "Yellow",
            Self::White => "White",
        }
    }

    /// Corresponding Soulshale scoreboard [`TeamColor`].
    #[must_use]
    pub const fn team_color(self) -> TeamColor {
        match self {
            Self::Black => TeamColor::Black,
            Self::DarkBlue => TeamColor::DarkBlue,
            Self::DarkGreen => TeamColor::DarkGreen,
            Self::DarkAqua => TeamColor::DarkAqua,
            Self::DarkRed => TeamColor::DarkRed,
            Self::DarkPurple => TeamColor::DarkPurple,
            Self::Gold => TeamColor::Gold,
            Self::Gray => TeamColor::Gray,
            Self::DarkGray => TeamColor::DarkGray,
            Self::Blue => TeamColor::Blue,
            Self::Green => TeamColor::Green,
            Self::Aqua => TeamColor::Aqua,
            Self::Red => TeamColor::Red,
            Self::LightPurple => TeamColor::LightPurple,
            Self::Yellow => TeamColor::Yellow,
            Self::White => TeamColor::White,
        }
    }

    /// Converts a Soulshale [`TeamColor`] to [`GlowColor`].
    #[must_use]
    pub const fn from_team_color(color: TeamColor) -> Self {
        match color {
            TeamColor::Black => Self::Black,
            TeamColor::DarkBlue => Self::DarkBlue,
            TeamColor::DarkGreen => Self::DarkGreen,
            TeamColor::DarkAqua => Self::DarkAqua,
            TeamColor::DarkRed => Self::DarkRed,
            TeamColor::DarkPurple => Self::DarkPurple,
            TeamColor::Gold => Self::Gold,
            TeamColor::Gray => Self::Gray,
            TeamColor::DarkGray => Self::DarkGray,
            TeamColor::Blue => Self::Blue,
            TeamColor::Green => Self::Green,
            TeamColor::Aqua => Self::Aqua,
            TeamColor::Red => Self::Red,
            TeamColor::LightPurple => Self::LightPurple,
            TeamColor::Yellow => Self::Yellow,
            TeamColor::White => Self::White,
        }
    }

    /// Dedicated scoreboard team name managed by `glowfx` (`<= 15` chars for universal compat).
    #[must_use]
    pub const fn team_name(self) -> &'static str {
        match self {
            Self::Black => "fg_black",
            Self::DarkBlue => "fg_dark_blue",
            Self::DarkGreen => "fg_dark_green",
            Self::DarkAqua => "fg_dark_aqua",
            Self::DarkRed => "fg_dark_red",
            Self::DarkPurple => "fg_dark_purple",
            Self::Gold => "fg_gold",
            Self::Gray => "fg_gray",
            Self::DarkGray => "fg_dark_gray",
            Self::Blue => "fg_blue",
            Self::Green => "fg_green",
            Self::Aqua => "fg_aqua",
            Self::Red => "fg_red",
            Self::LightPurple => "fg_light_purple",
            Self::Yellow => "fg_yellow",
            Self::White => "fg_white",
        }
    }

    /// Ampersand legacy color code (`&0`..`&f`).
    #[must_use]
    pub const fn legacy_ampersand(self) -> &'static str {
        match self {
            Self::Black => "&0",
            Self::DarkBlue => "&1",
            Self::DarkGreen => "&2",
            Self::DarkAqua => "&3",
            Self::DarkRed => "&4",
            Self::DarkPurple => "&5",
            Self::Gold => "&6",
            Self::Gray => "&7",
            Self::DarkGray => "&8",
            Self::Blue => "&9",
            Self::Green => "&a",
            Self::Aqua => "&b",
            Self::Red => "&c",
            Self::LightPurple => "&d",
            Self::Yellow => "&e",
            Self::White => "&f",
        }
    }

    /// Section-sign legacy color code (`§0`..`§f`).
    #[must_use]
    pub const fn legacy_section(self) -> &'static str {
        match self {
            Self::Black => "§0",
            Self::DarkBlue => "§1",
            Self::DarkGreen => "§2",
            Self::DarkAqua => "§3",
            Self::DarkRed => "§4",
            Self::DarkPurple => "§5",
            Self::Gold => "§6",
            Self::Gray => "§7",
            Self::DarkGray => "§8",
            Self::Blue => "§9",
            Self::Green => "§a",
            Self::Aqua => "§b",
            Self::Red => "§c",
            Self::LightPurple => "§d",
            Self::Yellow => "§e",
            Self::White => "§f",
        }
    }

    /// MiniMessage opening color tag.
    #[must_use]
    pub const fn mini_tag(self) -> &'static str {
        match self {
            Self::Black => "<black>",
            Self::DarkBlue => "<dark_blue>",
            Self::DarkGreen => "<dark_green>",
            Self::DarkAqua => "<dark_aqua>",
            Self::DarkRed => "<dark_red>",
            Self::DarkPurple => "<dark_purple>",
            Self::Gold => "<gold>",
            Self::Gray => "<gray>",
            Self::DarkGray => "<dark_gray>",
            Self::Blue => "<blue>",
            Self::Green => "<green>",
            Self::Aqua => "<aqua>",
            Self::Red => "<red>",
            Self::LightPurple => "<light_purple>",
            Self::Yellow => "<yellow>",
            Self::White => "<white>",
        }
    }

    /// Canonical Vanilla 24-bit RGB value (`0xRRGGBB`) for dyed GUI items and `%fancyglow_hex%`.
    #[must_use]
    pub const fn rgb_hex_u32(self) -> u32 {
        match self {
            Self::Black => 0x000000,
            Self::DarkBlue => 0x0000AA,
            Self::DarkGreen => 0x00AA00,
            Self::DarkAqua => 0x00AAAA,
            Self::DarkRed => 0xAA0000,
            Self::DarkPurple => 0xAA00AA,
            Self::Gold => 0xFFAA00,
            Self::Gray => 0xAAAAAA,
            Self::DarkGray => 0x555555,
            Self::Blue => 0x5555FF,
            Self::Green => 0x55FF55,
            Self::Aqua => 0x55FFFF,
            Self::Red => 0xFF5555,
            Self::LightPurple => 0xFF55FF,
            Self::Yellow => 0xFFFF55,
            Self::White => 0xFFFFFF,
        }
    }

    /// Canonical `#rrggbb` string.
    #[must_use]
    pub fn hex_string(self) -> String {
        format!("#{:06x}", self.rgb_hex_u32())
    }

    /// Permission node granting this specific color (`fancyglow.<color>`).
    #[must_use]
    pub fn permission_node(self) -> String {
        format!("fancyglow.{}", self.canonical_name())
    }

    /// Parses a color name (case-insensitive) including FancyGlow and DeluxeMenus aliases
    /// (`darkred`, `darkblue`, `darkgreen`, `darkaqua`, `darkgray`, `purple`, `pink`, `grey`).
    #[must_use]
    pub fn parse(input: &str) -> Option<Self> {
        let norm: String = input
            .trim()
            .to_ascii_lowercase()
            .replace(['-', ' '], "_");
        match norm.as_str() {
            "black" => Some(Self::Black),
            "dark_blue" | "darkblue" => Some(Self::DarkBlue),
            "dark_green" | "darkgreen" => Some(Self::DarkGreen),
            "dark_aqua" | "darkaqua" | "cyan" => Some(Self::DarkAqua),
            "dark_red" | "darkred" => Some(Self::DarkRed),
            "dark_purple" | "darkpurple" | "purple" => Some(Self::DarkPurple),
            "gold" | "orange" => Some(Self::Gold),
            "gray" | "grey" => Some(Self::Gray),
            "dark_gray" | "darkgray" | "dark_grey" | "darkgrey" => Some(Self::DarkGray),
            "blue" => Some(Self::Blue),
            "green" | "lime" => Some(Self::Green),
            "aqua" | "light_blue" | "lightblue" => Some(Self::Aqua),
            "red" => Some(Self::Red),
            "light_purple" | "lightpurple" | "pink" | "magenta" => Some(Self::LightPurple),
            "yellow" => Some(Self::Yellow),
            "white" => Some(Self::White),
            _ => None,
        }
    }
}

impl fmt::Display for GlowColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.canonical_name())
    }
}

/// Optional animation speed modifier (e.g. `/glow rainbow slow` from DeluxeMenus).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpeedModifier {
    /// Configured `Rainbow_Update_Interval` / `Flashing_Update_Interval`.
    #[default]
    Normal,
    /// 2x slower interval (used by DeluxeMenus `glow rainbow slow`).
    Slow,
    /// 2x faster interval (clamped to `>= 1` tick).
    Fast,
}

impl SpeedModifier {
    /// Parses `"slow"`, `"fast"`, or `"normal"`.
    #[must_use]
    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "slow" => Some(Self::Slow),
            "fast" => Some(Self::Fast),
            "normal" | "default" => Some(Self::Normal),
            _ => None,
        }
    }

    /// Adjusts a base tick interval according to this speed modifier.
    #[must_use]
    pub const fn apply_interval(self, base_ticks: u64) -> u64 {
        let base = if base_ticks == 0 { 1 } else { base_ticks };
        match self {
            Self::Normal => base,
            Self::Slow => base.saturating_mul(2),
            Self::Fast => {
                let half = base / 2;
                if half == 0 { 1 } else { half }
            }
        }
    }
}

/// Active glow state for a player.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlowMode {
    /// Not glowing.
    #[default]
    None,
    /// Solid single color glow.
    Static(GlowColor),
    /// Cycling rainbow outline.
    Rainbow,
    /// Blinking outline using the specified color.
    Flashing(GlowColor),
    /// Combined blinking + cycling rainbow (when `Flash_Rainbow: true`).
    FlashingRainbow,
}

impl GlowMode {
    /// Returns `true` if any glow effect is enabled.
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Returns `true` if rainbow color cycling is active.
    #[must_use]
    pub const fn is_rainbow(self) -> bool {
        matches!(self, Self::Rainbow | Self::FlashingRainbow)
    }

    /// Returns `true` if flashing/blinking is active.
    #[must_use]
    pub const fn is_flashing(self) -> bool {
        matches!(self, Self::Flashing(_) | Self::FlashingRainbow)
    }

    /// Returns the static color if this mode is bound to a specific color.
    #[must_use]
    pub const fn static_color(self) -> Option<GlowColor> {
        match self {
            Self::Static(c) | Self::Flashing(c) => Some(c),
            Self::None | Self::Rainbow | Self::FlashingRainbow => None,
        }
    }

    /// Short mode string exposed by placeholders and C-ABI (`"none"`, `"red"`, `"rainbow"`,
    /// `"flashing"`, `"flashing_rainbow"`).
    #[must_use]
    pub const fn mode_label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Static(c) => c.canonical_name(),
            Self::Rainbow => "rainbow",
            Self::Flashing(_) => "flashing",
            Self::FlashingRainbow => "flashing_rainbow",
        }
    }

    /// Lossless storage / C-ABI serialization string (`"none"`, `"red"`, `"rainbow"`,
    /// `"flashing:aqua"`, `"flashing_rainbow"`).
    #[must_use]
    pub fn to_spec_string(self) -> String {
        match self {
            Self::None => "none".to_owned(),
            Self::Static(c) => c.canonical_name().to_owned(),
            Self::Rainbow => "rainbow".to_owned(),
            Self::Flashing(c) => format!("flashing:{}", c.canonical_name()),
            Self::FlashingRainbow => "flashing_rainbow".to_owned(),
        }
    }

    /// Parses a standalone mode specification (used by storage, C-ABI, `/glow set`).
    ///
    /// Supports:
    /// - `"none"` / `"off"` / `"disable"` / `"disabled"` / `"clear"` / `"reset"`
    /// - `"rainbow"` (and `"rainbow slow"` / `"rainbow fast"`)
    /// - `"flashing"` / `"flash"` (defaults to `White`) or `"flashing:<color>"` / `"flashing <color>"`
    /// - `"flashing_rainbow"` / `"rainbow_flashing"`
    /// - Any of the 16 colors and aliases (e.g. `"red"`, `"dark_red"`, `"darkred"`, `"pink"`, `"purple"`).
    #[must_use]
    pub fn parse_spec(input: &str) -> Option<(Self, SpeedModifier)> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        let first = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        let second = parts.get(1).copied();

        match first.as_str() {
            "none" | "off" | "disable" | "disabled" | "clear" | "reset" => {
                Some((Self::None, SpeedModifier::Normal))
            }
            "rainbow" => {
                let speed = second.and_then(SpeedModifier::parse).unwrap_or_default();
                Some((Self::Rainbow, speed))
            }
            "flashing_rainbow" | "rainbow_flashing" | "flash_rainbow" => {
                let speed = second.and_then(SpeedModifier::parse).unwrap_or_default();
                Some((Self::FlashingRainbow, speed))
            }
            "flashing" | "flash" | "blink" => {
                if let Some(arg) = second {
                    if let Some(color) = GlowColor::parse(arg) {
                        return Some((Self::Flashing(color), SpeedModifier::Normal));
                    }
                    if let Some(speed) = SpeedModifier::parse(arg) {
                        return Some((Self::Flashing(GlowColor::White), speed));
                    }
                }
                Some((Self::Flashing(GlowColor::White), SpeedModifier::Normal))
            }
            other => {
                if let Some(color_part) = other.strip_prefix("flashing:") {
                    let color = GlowColor::parse(color_part)?;
                    return Some((Self::Flashing(color), SpeedModifier::Normal));
                }
                GlowColor::parse(&first).map(|c| (Self::Static(c), SpeedModifier::Normal))
            }
        }
    }

    /// Resolves the effective display color at a given rainbow palette index.
    #[must_use]
    pub fn effective_color(self, rainbow_index: usize) -> Option<GlowColor> {
        match self {
            Self::None => None,
            Self::Static(c) | Self::Flashing(c) => Some(c),
            Self::Rainbow | Self::FlashingRainbow => {
                let idx = rainbow_index % GlowColor::RAINBOW_CYCLE.len();
                GlowColor::RAINBOW_CYCLE.get(idx).copied()
            }
        }
    }
}

/// Checks whether a scoreboard team name is owned by `glowfx` (`fg_<color>`).
#[must_use]
pub fn is_glowfx_team_name(name: &str) -> bool {
    GlowColor::ALL.iter().any(|c| c.team_name() == name)
}
