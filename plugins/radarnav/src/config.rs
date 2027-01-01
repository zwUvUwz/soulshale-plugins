//! Configuration (`config.yml`) and Vietnamese/English localization (`lang.yml`) for `radarnav`.
//!
//! Resolves the sibling `../RadarNavigator/` directory first so an existing server deployment's
//! config, lang, playerdata, and userdata files are read and written in place without data loss.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_yaml::Value;

/// Directory name of the sibling Java RadarNavigator data folder.
pub const SIBLING_DIR_NAME: &str = "RadarNavigator";

/// Default bundled `config.yml` matching the production server layout.
pub const DEFAULT_CONFIG_YAML: &str = r#"config-version: 2
display-mode: "BOSSBAR"
permissions:
  enabled: true
  groups:
    vip:
      permission: "radarnav.group.vip"
      max-energy-multiplier: 1.5
      recharge-rate-multiplier: 1.5
      scan-radius-bonus: 16
      silent-track: false
      bypass-energy: false
      bypass-privacy: false
      unlocked-particles:
        - "END_ROD"
        - "FLAME"
        - "HAPPY_VILLAGER"
        - "SOUL_FIRE_FLAME"
    mvp:
      permission: "radarnav.group.mvp"
      max-energy-multiplier: 2.0
      recharge-rate-multiplier: 2.0
      scan-radius-bonus: 32
      silent-track: true
      bypass-energy: false
      bypass-privacy: false
      unlocked-particles:
        - "END_ROD"
        - "FLAME"
        - "HAPPY_VILLAGER"
        - "SOUL_FIRE_FLAME"
        - "PORTAL"
        - "DRAGON_BREATH"
    pro:
      permission: "radarnav.group.pro"
      max-energy-multiplier: 3.0
      recharge-rate-multiplier: 3.0
      scan-radius-bonus: 64
      silent-track: true
      bypass-energy: true
      bypass-privacy: true
      unlocked-particles:
        - "END_ROD"
        - "FLAME"
        - "HAPPY_VILLAGER"
        - "SOUL_FIRE_FLAME"
        - "PORTAL"
        - "DRAGON_BREATH"
        - "NOTE"
item-detection:
  require-item: true
  name-keywords:
    - "RADAR"
    - "ĐỊNH VỊ"
    - "LA BÀN"
    - "NAVIGATOR"
  check-offhand: true
  open-menu:
    enabled: true
    mode: "SHIFT_RIGHT_CLICK"
scanner:
  radius: 32
  scan-interval-ticks: 10
  read-delay-ticks: 5
  max-veins: 16
  cluster-merge-radius: 1.1
energy:
  max-seconds: 600
  drain:
    ore-scan: 1.0
    player-track: 0.5
  recharge:
    enabled: true
    rate-per-second: 0.333
    recharge-while-holding: true
  notify:
    depleted-chat: true
    recharged-chat: true
    low-warning-seconds: 60
    low-warning-interval: 20
  shop:
    enabled: true
    packages:
      - name: "&eGói Nhỏ"
        icon: REDSTONE
        seconds: 60
        price: 5000.0
        lore:
          - "&7Sạc thêm &e1 phút &7pin"
          - "&7Giá: &a$5,000"
      - name: "&6Gói Vừa"
        icon: REDSTONE_TORCH
        seconds: 300
        price: 20000.0
        lore:
          - "&7Sạc thêm &e5 phút &7pin"
          - "&7Giá: &a$20,000"
      - name: "&c&lGói Đầy"
        icon: GLOWSTONE
        seconds: 999
        price: 50000.0
        lore:
          - "&7&lSạc đầy 100% pin ngay lập tức"
          - "&7Giá: &a$50,000"
hologram:
  update-interval-ticks: 1
  ore:
    y-offset: 0.6
    line-gap: 0.30
    max-visible: 8
  block-display:
    enabled: true
    offset-x: -0.65
    offset-y: 0.0
    scale: 0.45
  player:
    far-distance-threshold: 12.0
    float-horizontal-radius: 4.5
    float-height: 3.0
    nearby-y-offset: 1.8
    line-gap: 0.30
particles:
  glow:
    enabled: true
    interval-ticks: 10
    type: SPELL_WITCH
    count: 8
    spread: 0.4
  beacon:
    enabled: true
    interval-ticks: 20
    height: 30
    particle-type: END_ROD
    particle-per-block: 2
  dust:
    enabled: true
    interval-ticks: 5
    count: 5
    size: 1.2
  max-render-distance: 24
pathfinding:
  enabled: true
  scan-radius: 32
  draw-radius: 21
actionbar:
  update-interval-ticks: 2
  ore-found: "&e⚡ {energy_m}:{energy_s} &7| &f{ore_name} {dist_color}{distance}m &7({y_diff}) [{direction}&7]"
  ore-locked: "&e⚡ {energy_m}:{energy_s} &7| &f🎯{ore_name} {dist_color}{distance}m &7({y_diff}) [{direction}&7]"
  player-found: "&b👤 {ore_name} &7▸ {dist_color}{distance}m &7({y_diff}) [{direction}&7]"
  scanning: "&e⚡ {energy_m}:{energy_s} &7| &cĐang quét {radius}m..."
  charging: "&a⚡ Sạc pin: &e{energy_m}:{energy_s} &7/ 10:00 &8({energy_pct}%)"
  depleted: "&c⚡ HẾT PIN! &7Cất la bàn để sạc tự động."
  other-world: "&c⚠ Mục tiêu ở thế giới khác"
  distance-color:
    near-max: 10
    mid-max: 25
direction:
  front: "&a&l▲ TRƯỚC"
  front-right: "&e&l◤ PHẢI"
  right: "&6&l► PHẢI"
  back-right: "&c&l◢ SAU-P"
  back: "&4&l▼ SAU"
  back-left: "&c&l◣ SAU-T"
  left: "&6&l◄ TRÁI"
  front-left: "&e&l◥ TRÁI"
targets:
  ores:
    - id: diamond_ore
      group: diamond
      gui-item: DIAMOND_ORE
    - id: deepslate_diamond_ore
      group: diamond
      gui-item: DEEPSLATE_DIAMOND_ORE
    - id: ancient_debris
      group: ancient_debris
      gui-item: ANCIENT_DEBRIS
    - id: emerald_ore
      group: emerald
      gui-item: EMERALD_ORE
    - id: deepslate_emerald_ore
      group: emerald
      gui-item: DEEPSLATE_EMERALD_ORE
    - id: gold_ore
      group: gold
      gui-item: GOLD_ORE
    - id: deepslate_gold_ore
      group: gold
      gui-item: DEEPSLATE_GOLD_ORE
    - id: nether_gold_ore
      group: gold
      gui-item: NETHER_GOLD_ORE
    - id: gold_block
      group: gold_block
      gui-item: GOLD_BLOCK
    - id: iron_ore
      group: iron
      gui-item: IRON_ORE
    - id: deepslate_iron_ore
      group: iron
      gui-item: DEEPSLATE_IRON_ORE
    - id: coal_ore
      group: coal
      gui-item: COAL_ORE
    - id: deepslate_coal_ore
      group: coal
      gui-item: DEEPSLATE_COAL_ORE
    - id: copper_ore
      group: copper
      gui-item: COPPER_ORE
    - id: deepslate_copper_ore
      group: copper
      gui-item: DEEPSLATE_COPPER_ORE
    - id: lapis_ore
      group: lapis
      gui-item: LAPIS_ORE
    - id: deepslate_lapis_ore
      group: lapis
      gui-item: DEEPSLATE_LAPIS_ORE
    - id: redstone_ore
      group: redstone
      gui-item: REDSTONE_ORE
    - id: deepslate_redstone_ore
      group: redstone
      gui-item: DEEPSLATE_REDSTONE_ORE
    - id: nether_quartz_ore
      group: quartz
      gui-item: NETHER_QUARTZ_ORE
    - id: amethyst_cluster
      group: amethyst
      gui-item: AMETHYST_CLUSTER
    - id: spawner
      group: spawner
      gui-item: SPAWNER
    - id: chest
      group: chest
      gui-item: CHEST
    - id: trapped_chest
      group: trapped_chest
      gui-item: TRAPPED_CHEST
    - id: barrel
      group: barrel
      gui-item: BARREL
  max-player-targets: 3
sounds:
  tracking-on: "block.note_block.pling:1.0:1.4"
  tracking-off: "block.note_block.bass:1.0:0.8"
  energy-depleted: "entity.item.break:1.0:0.8"
  energy-recharged: "entity.player.levelup:1.0:1.2"
  energy-low: "block.note_block.hat:0.8:1.0"
  gui-click: "ui.button.click:1.0:1.2"
  purchase-success: "entity.experience_orb.pickup:1.0:1.5"
  purchase-failed: "entity.villager.no:1.0:1.0"
"#;

/// Display mode for the 360° compass HUD.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum DisplayMode {
    /// BossBar at top of screen (default).
    #[default]
    BossBar,
    /// ActionBar above the hotbar.
    ActionBar,
    /// Both BossBar and ActionBar.
    Both,
}

impl DisplayMode {
    /// Parses a display mode case-insensitively.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "ACTIONBAR" | "ACTION_BAR" => Self::ActionBar,
            "BOTH" => Self::Both,
            _ => Self::BossBar,
        }
    }

    /// Canonical config string matching `config.yml` and `userdata/*.yml`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BossBar => "BOSSBAR",
            Self::ActionBar => "ACTIONBAR",
            Self::Both => "BOTH",
        }
    }

    /// Cycles to the next HUD mode: `BOSSBAR -> ACTIONBAR -> BOTH -> BOSSBAR`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::BossBar => Self::ActionBar,
            Self::ActionBar => Self::Both,
            Self::Both => Self::BossBar,
        }
    }
}

/// Top-level `config.yml` structure.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct RadarConfig {
    /// Schema version (`2`).
    #[serde(default = "default_config_version")]
    pub config_version: u32,
    /// Global default HUD display mode.
    #[serde(default = "default_display_mode_str")]
    pub display_mode: String,
    /// Permission group tiers.
    #[serde(default)]
    pub permissions: PermissionsConfig,
    /// Held radar item detection settings.
    #[serde(default)]
    pub item_detection: ItemDetectionConfig,
    /// Ore scanner settings.
    #[serde(default)]
    pub scanner: ScannerConfig,
    /// Energy / battery settings and fuel shop.
    #[serde(default)]
    pub energy: EnergyConfig,
    /// Hologram settings (kept for config compatibility and admin GUI).
    #[serde(default)]
    pub hologram: HologramConfig,
    /// Particle effect settings.
    #[serde(default)]
    pub particles: ParticlesConfig,
    /// Pathfinding settings.
    #[serde(default)]
    pub pathfinding: PathfindingConfig,
    /// ActionBar/BossBar formatting settings.
    #[serde(default)]
    pub actionbar: ActionBarConfig,
    /// 8-sector direction icons.
    #[serde(default)]
    pub direction: DirectionIcons,
    /// Ore targets and player target cap.
    #[serde(default)]
    pub targets: TargetsConfig,
    /// Sound cues (`"key:volume:pitch"`).
    #[serde(default)]
    pub sounds: SoundsConfig,
}

impl Default for RadarConfig {
    fn default() -> Self {
        serde_yaml::from_str(DEFAULT_CONFIG_YAML).unwrap_or_else(|_| Self {
            config_version: 2,
            display_mode: "BOSSBAR".to_owned(),
            permissions: PermissionsConfig::default(),
            item_detection: ItemDetectionConfig::default(),
            scanner: ScannerConfig::default(),
            energy: EnergyConfig::default(),
            hologram: HologramConfig::default(),
            particles: ParticlesConfig::default(),
            pathfinding: PathfindingConfig::default(),
            actionbar: ActionBarConfig::default(),
            direction: DirectionIcons::default(),
            targets: TargetsConfig::default(),
            sounds: SoundsConfig::default(),
        })
    }
}

impl RadarConfig {
    /// Parsed global display mode.
    #[must_use]
    pub fn parsed_display_mode(&self) -> DisplayMode {
        DisplayMode::parse(&self.display_mode)
    }

    /// Loads `config.yml` from `dir`, falling back to defaults if missing or invalid.
    #[must_use]
    pub fn load_from_dir(dir: &Path) -> Self {
        let path = dir.join("config.yml");
        match fs::read_to_string(&path) {
            Ok(content) => serde_yaml::from_str::<Self>(&content).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// Writes `config.yml` to `dir`.
    pub fn save_to_dir(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let path = dir.join("config.yml");
        let yaml = serde_yaml::to_string(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(path, yaml)
    }
}

fn default_config_version() -> u32 {
    2
}

fn default_display_mode_str() -> String {
    "BOSSBAR".to_owned()
}

fn default_true() -> bool {
    true
}

fn default_one() -> f64 {
    1.0
}

/// Permission groups section.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct PermissionsConfig {
    /// Whether permission group perks are enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Ordered map of group name -> perk definition.
    #[serde(default)]
    pub groups: BTreeMap<String, PermissionGroup>,
}

/// Single permission group tier (e.g. `vip`, `mvp`, `pro`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct PermissionGroup {
    /// Permission node granting this tier.
    #[serde(default)]
    pub permission: String,
    /// Multiplier applied to `energy.max-seconds`.
    #[serde(default = "default_one")]
    pub max_energy_multiplier: f64,
    /// Multiplier applied to `energy.recharge.rate-per-second`.
    #[serde(default = "default_one")]
    pub recharge_rate_multiplier: f64,
    /// Extra scan radius blocks.
    #[serde(default)]
    pub scan_radius_bonus: i32,
    /// Whether tracking requests skip notifying the target.
    #[serde(default)]
    pub silent_track: bool,
    /// Infinite energy flag.
    #[serde(default)]
    pub bypass_energy: bool,
    /// Bypass target privacy settings.
    #[serde(default)]
    pub bypass_privacy: bool,
    /// Optional custom waypoint icon privilege.
    #[serde(default)]
    pub allow_custom_icon: bool,
    /// Unlocked trail particle names.
    #[serde(default)]
    pub unlocked_particles: Vec<String>,
    /// Optional unlocked trail colors (if omitted, all standard colors are unlocked for VIP+ groups).
    #[serde(default)]
    pub unlocked_colors: Vec<String>,
}

/// Item detection settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ItemDetectionConfig {
    /// Require holding a compass/named radar item.
    #[serde(default = "default_true")]
    pub require_item: bool,
    /// Uppercase keywords matched against item display names.
    #[serde(default = "default_keywords")]
    pub name_keywords: Vec<String>,
    /// Also check the offhand slot.
    #[serde(default = "default_true")]
    pub check_offhand: bool,
    /// Quick-open menu interaction settings.
    #[serde(default)]
    pub open_menu: OpenMenuConfig,
}

impl Default for ItemDetectionConfig {
    fn default() -> Self {
        Self {
            require_item: true,
            name_keywords: default_keywords(),
            check_offhand: true,
            open_menu: OpenMenuConfig::default(),
        }
    }
}

fn default_keywords() -> Vec<String> {
    vec![
        "RADAR".to_owned(),
        "ĐỊNH VỊ".to_owned(),
        "LA BÀN".to_owned(),
        "NAVIGATOR".to_owned(),
    ]
}

/// Quick-open menu trigger settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct OpenMenuConfig {
    /// Whether clicking with a radar item opens the GUI.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Interaction mode (`SHIFT_RIGHT_CLICK`, `SHIFT_CLICK`, `RIGHT_CLICK`, `LEFT_CLICK`, `ANY_CLICK`).
    #[serde(default = "default_open_mode")]
    pub mode: String,
}

impl Default for OpenMenuConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: default_open_mode(),
        }
    }
}

fn default_open_mode() -> String {
    "SHIFT_RIGHT_CLICK".to_owned()
}

/// Ore scanner configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ScannerConfig {
    /// Base cubic scan radius in blocks.
    #[serde(default = "default_radius")]
    pub radius: i32,
    /// Tick interval between scans.
    #[serde(default = "default_scan_interval")]
    pub scan_interval_ticks: u64,
    /// Delay ticks for async chunk reads.
    #[serde(default = "default_read_delay")]
    pub read_delay_ticks: u64,
    /// Maximum veins returned per scan.
    #[serde(default = "default_max_veins")]
    pub max_veins: usize,
    /// Distance threshold for merging adjacent ore blocks into one vein.
    #[serde(default = "default_cluster_merge")]
    pub cluster_merge_radius: f64,
}

impl Default for ScannerConfig {
    fn default() -> Self {
        Self {
            radius: default_radius(),
            scan_interval_ticks: default_scan_interval(),
            read_delay_ticks: default_read_delay(),
            max_veins: default_max_veins(),
            cluster_merge_radius: default_cluster_merge(),
        }
    }
}

fn default_radius() -> i32 {
    32
}

fn default_scan_interval() -> u64 {
    10
}

fn default_read_delay() -> u64 {
    5
}

fn default_max_veins() -> usize {
    16
}

fn default_cluster_merge() -> f64 {
    1.1
}

/// Energy (battery) configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct EnergyConfig {
    /// Base max battery capacity in seconds.
    #[serde(default = "default_max_energy")]
    pub max_seconds: f64,
    /// Drain rates per second.
    #[serde(default)]
    pub drain: EnergyDrainConfig,
    /// Auto-recharge settings.
    #[serde(default)]
    pub recharge: EnergyRechargeConfig,
    /// Chat notification thresholds.
    #[serde(default)]
    pub notify: EnergyNotifyConfig,
    /// Vault fuel shop settings.
    #[serde(default)]
    pub shop: EnergyShopConfig,
}

impl Default for EnergyConfig {
    fn default() -> Self {
        Self {
            max_seconds: default_max_energy(),
            drain: EnergyDrainConfig::default(),
            recharge: EnergyRechargeConfig::default(),
            notify: EnergyNotifyConfig::default(),
            shop: EnergyShopConfig::default(),
        }
    }
}

fn default_max_energy() -> f64 {
    600.0
}

/// Per-second energy drain rates.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct EnergyDrainConfig {
    /// Drain while scanning ores.
    #[serde(default = "default_ore_drain")]
    pub ore_scan: f64,
    /// Drain while tracking players.
    #[serde(default = "default_player_drain")]
    pub player_track: f64,
}

impl Default for EnergyDrainConfig {
    fn default() -> Self {
        Self {
            ore_scan: default_ore_drain(),
            player_track: default_player_drain(),
        }
    }
}

fn default_ore_drain() -> f64 {
    1.0
}

fn default_player_drain() -> f64 {
    0.5
}

/// Auto-recharge configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct EnergyRechargeConfig {
    /// Enable passive recharging.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Seconds restored per real second.
    #[serde(default = "default_recharge_rate")]
    pub rate_per_second: f64,
    /// Whether to recharge even while holding a radar item (when idle).
    #[serde(default = "default_true")]
    pub recharge_while_holding: bool,
}

impl Default for EnergyRechargeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            rate_per_second: default_recharge_rate(),
            recharge_while_holding: true,
        }
    }
}

fn default_recharge_rate() -> f64 {
    0.333
}

/// Energy notification settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct EnergyNotifyConfig {
    /// Send chat message when depleted.
    #[serde(default = "default_true")]
    pub depleted_chat: bool,
    /// Send chat message when fully recharged.
    #[serde(default = "default_true")]
    pub recharged_chat: bool,
    /// Threshold in seconds for low-battery warnings.
    #[serde(default = "default_low_warn")]
    pub low_warning_seconds: f64,
    /// Seconds between low-battery warnings.
    #[serde(default = "default_low_interval")]
    pub low_warning_interval: u64,
}

impl Default for EnergyNotifyConfig {
    fn default() -> Self {
        Self {
            depleted_chat: true,
            recharged_chat: true,
            low_warning_seconds: default_low_warn(),
            low_warning_interval: default_low_interval(),
        }
    }
}

fn default_low_warn() -> f64 {
    60.0
}

fn default_low_interval() -> u64 {
    20
}

/// Fuel shop configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct EnergyShopConfig {
    /// Whether the fuel shop is enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Purchasable fuel packages.
    #[serde(default)]
    pub packages: Vec<FuelPackage>,
}

impl Default for EnergyShopConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            packages: vec![
                FuelPackage {
                    name: "&eGói Nhỏ".to_owned(),
                    icon: "REDSTONE".to_owned(),
                    seconds: 60.0,
                    price: 5000.0,
                    lore: vec![
                        "&7Sạc thêm &e1 phút &7pin".to_owned(),
                        "&7Giá: &a$5,000".to_owned(),
                    ],
                },
                FuelPackage {
                    name: "&6Gói Vừa".to_owned(),
                    icon: "REDSTONE_TORCH".to_owned(),
                    seconds: 300.0,
                    price: 20000.0,
                    lore: vec![
                        "&7Sạc thêm &e5 phút &7pin".to_owned(),
                        "&7Giá: &a$20,000".to_owned(),
                    ],
                },
                FuelPackage {
                    name: "&c&lGói Đầy".to_owned(),
                    icon: "GLOWSTONE".to_owned(),
                    seconds: 999.0,
                    price: 50000.0,
                    lore: vec![
                        "&7&lSạc đầy 100% pin ngay lập tức".to_owned(),
                        "&7Giá: &a$50,000".to_owned(),
                    ],
                },
            ],
        }
    }
}

/// Single fuel shop package entry.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FuelPackage {
    /// Legacy-colored display name.
    #[serde(default)]
    pub name: String,
    /// Bukkit/vanilla material name.
    #[serde(default = "default_pkg_icon")]
    pub icon: String,
    /// Energy seconds added on purchase.
    #[serde(default)]
    pub seconds: f64,
    /// Vault currency cost.
    #[serde(default)]
    pub price: f64,
    /// Lore lines.
    #[serde(default)]
    pub lore: Vec<String>,
}

fn default_pkg_icon() -> String {
    "REDSTONE".to_owned()
}

/// Hologram settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct HologramConfig {
    /// Update interval in ticks.
    #[serde(default = "default_holo_interval")]
    pub update_interval_ticks: u64,
    /// Ore hologram settings.
    #[serde(default)]
    pub ore: OreHoloConfig,
    /// 3D block display settings.
    #[serde(default)]
    pub block_display: BlockDisplayConfig,
    /// Player hologram settings.
    #[serde(default)]
    pub player: PlayerHoloConfig,
}

impl Default for HologramConfig {
    fn default() -> Self {
        Self {
            update_interval_ticks: 1,
            ore: OreHoloConfig::default(),
            block_display: BlockDisplayConfig::default(),
            player: PlayerHoloConfig::default(),
        }
    }
}

fn default_holo_interval() -> u64 {
    1
}

/// Ore hologram sub-config.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct OreHoloConfig {
    /// Vertical offset above highest block in vein.
    #[serde(default = "default_ore_y_offset")]
    pub y_offset: f64,
    /// Gap between hologram lines.
    #[serde(default = "default_line_gap")]
    pub line_gap: f64,
    /// Max visible ore holograms per player.
    #[serde(default = "default_max_visible")]
    pub max_visible: usize,
    /// Group -> color code map.
    #[serde(default)]
    pub ore_colors: BTreeMap<String, String>,
    /// Line templates.
    #[serde(default)]
    pub lines: BTreeMap<String, String>,
}

impl Default for OreHoloConfig {
    fn default() -> Self {
        Self {
            y_offset: default_ore_y_offset(),
            line_gap: default_line_gap(),
            max_visible: default_max_visible(),
            ore_colors: BTreeMap::new(),
            lines: BTreeMap::new(),
        }
    }
}

fn default_ore_y_offset() -> f64 {
    0.6
}

fn default_line_gap() -> f64 {
    0.30
}

fn default_max_visible() -> usize {
    8
}

/// 3D block display sub-config.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct BlockDisplayConfig {
    /// Enabled flag.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// X offset.
    #[serde(default = "default_block_ox")]
    pub offset_x: f64,
    /// Y offset.
    #[serde(default)]
    pub offset_y: f64,
    /// Display scale.
    #[serde(default = "default_block_scale")]
    pub scale: f64,
}

impl Default for BlockDisplayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            offset_x: default_block_ox(),
            offset_y: 0.0,
            scale: default_block_scale(),
        }
    }
}

fn default_block_ox() -> f64 {
    -0.65
}

fn default_block_scale() -> f64 {
    0.45
}

/// Player hologram sub-config.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct PlayerHoloConfig {
    /// Far distance threshold in blocks.
    #[serde(default = "default_far_threshold")]
    pub far_distance_threshold: f64,
    /// Float horizontal radius.
    #[serde(default = "default_float_h")]
    pub float_horizontal_radius: f64,
    /// Float height.
    #[serde(default = "default_float_y")]
    pub float_height: f64,
    /// Nearby Y offset.
    #[serde(default = "default_nearby_y")]
    pub nearby_y_offset: f64,
    /// Gap between lines.
    #[serde(default = "default_line_gap")]
    pub line_gap: f64,
    /// Line templates.
    #[serde(default)]
    pub lines: BTreeMap<String, String>,
}

impl Default for PlayerHoloConfig {
    fn default() -> Self {
        Self {
            far_distance_threshold: default_far_threshold(),
            float_horizontal_radius: default_float_h(),
            float_height: default_float_y(),
            nearby_y_offset: default_nearby_y(),
            line_gap: default_line_gap(),
            lines: BTreeMap::new(),
        }
    }
}

fn default_far_threshold() -> f64 {
    12.0
}

fn default_float_h() -> f64 {
    4.5
}

fn default_float_y() -> f64 {
    3.0
}

fn default_nearby_y() -> f64 {
    1.8
}

/// Particle effects configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ParticlesConfig {
    /// Glow particle settings.
    #[serde(default)]
    pub glow: GlowParticleConfig,
    /// Beacon beam particle settings.
    #[serde(default)]
    pub beacon: BeaconParticleConfig,
    /// Dust trail particle settings.
    #[serde(default)]
    pub dust: DustParticleConfig,
    /// Maximum render distance in blocks.
    #[serde(default = "default_particle_dist")]
    pub max_render_distance: f64,
}

impl Default for ParticlesConfig {
    fn default() -> Self {
        Self {
            glow: GlowParticleConfig::default(),
            beacon: BeaconParticleConfig::default(),
            dust: DustParticleConfig::default(),
            max_render_distance: default_particle_dist(),
        }
    }
}

fn default_particle_dist() -> f64 {
    24.0
}

/// Glow particle settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct GlowParticleConfig {
    /// Enabled flag.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Interval ticks.
    #[serde(default = "default_scan_interval")]
    pub interval_ticks: u64,
    /// Particle type name.
    #[serde(default = "default_glow_type")]
    pub r#type: String,
    /// Count per burst.
    #[serde(default = "default_glow_count")]
    pub count: u32,
    /// Spread radius.
    #[serde(default = "default_glow_spread")]
    pub spread: f64,
}

impl Default for GlowParticleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_ticks: 10,
            r#type: default_glow_type(),
            count: 8,
            spread: 0.4,
        }
    }
}

fn default_glow_type() -> String {
    "SPELL_WITCH".to_owned()
}

fn default_glow_count() -> u32 {
    8
}

fn default_glow_spread() -> f64 {
    0.4
}

/// Beacon particle settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct BeaconParticleConfig {
    /// Enabled flag.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Interval ticks.
    #[serde(default = "default_beacon_interval")]
    pub interval_ticks: u64,
    /// Column height in blocks.
    #[serde(default = "default_beacon_height")]
    pub height: i32,
    /// Particle type name.
    #[serde(default = "default_beacon_type")]
    pub particle_type: String,
    /// Particles per vertical block.
    #[serde(default = "default_ppb")]
    pub particle_per_block: u32,
}

impl Default for BeaconParticleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_ticks: 20,
            height: 30,
            particle_type: default_beacon_type(),
            particle_per_block: 2,
        }
    }
}

fn default_beacon_interval() -> u64 {
    20
}

fn default_beacon_height() -> i32 {
    30
}

fn default_beacon_type() -> String {
    "END_ROD".to_owned()
}

fn default_ppb() -> u32 {
    2
}

/// Dust trail particle settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct DustParticleConfig {
    /// Enabled flag.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Interval ticks.
    #[serde(default = "default_read_delay")]
    pub interval_ticks: u64,
    /// Particles per point.
    #[serde(default = "default_dust_count")]
    pub count: u32,
    /// Dust size.
    #[serde(default = "default_dust_size")]
    pub size: f32,
}

impl Default for DustParticleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_ticks: 5,
            count: 5,
            size: 1.2,
        }
    }
}

fn default_dust_count() -> u32 {
    5
}

fn default_dust_size() -> f32 {
    1.2
}

/// Pathfinding settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct PathfindingConfig {
    /// Enabled flag.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Search radius in blocks.
    #[serde(default = "default_radius")]
    pub scan_radius: i32,
    /// Draw radius in blocks.
    #[serde(default = "default_draw_radius")]
    pub draw_radius: i32,
}

impl Default for PathfindingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            scan_radius: 32,
            draw_radius: 21,
        }
    }
}

fn default_draw_radius() -> i32 {
    21
}

/// ActionBar & BossBar formatting settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ActionBarConfig {
    /// HUD refresh interval in ticks.
    #[serde(default = "default_hud_interval")]
    pub update_interval_ticks: u64,
    /// Format when tracking an ore.
    #[serde(default = "default_ore_found")]
    pub ore_found: String,
    /// Format when target is locked/focused.
    #[serde(default = "default_ore_locked")]
    pub ore_locked: String,
    /// Format when tracking a player.
    #[serde(default = "default_player_found")]
    pub player_found: String,
    /// Format while scanning with no match yet.
    #[serde(default = "default_scanning")]
    pub scanning: String,
    /// Format while recharging.
    #[serde(default = "default_charging")]
    pub charging: String,
    /// Format when battery is depleted.
    #[serde(default = "default_depleted")]
    pub depleted: String,
    /// Format when target is in another world.
    #[serde(default = "default_other_world")]
    pub other_world: String,
    /// Distance color thresholds.
    #[serde(default)]
    pub distance_color: DistanceColorConfig,
}

impl Default for ActionBarConfig {
    fn default() -> Self {
        Self {
            update_interval_ticks: 2,
            ore_found: default_ore_found(),
            ore_locked: default_ore_locked(),
            player_found: default_player_found(),
            scanning: default_scanning(),
            charging: default_charging(),
            depleted: default_depleted(),
            other_world: default_other_world(),
            distance_color: DistanceColorConfig::default(),
        }
    }
}

fn default_hud_interval() -> u64 {
    2
}

fn default_ore_found() -> String {
    "&e⚡ {energy_m}:{energy_s} &7| &f{ore_name} {dist_color}{distance}m &7({y_diff}) [{direction}&7]"
        .to_owned()
}

fn default_ore_locked() -> String {
    "&e⚡ {energy_m}:{energy_s} &7| &f🎯{ore_name} {dist_color}{distance}m &7({y_diff}) [{direction}&7]"
        .to_owned()
}

fn default_player_found() -> String {
    "&b👤 {ore_name} &7▸ {dist_color}{distance}m &7({y_diff}) [{direction}&7]".to_owned()
}

fn default_scanning() -> String {
    "&e⚡ {energy_m}:{energy_s} &7| &cĐang quét {radius}m...".to_owned()
}

fn default_charging() -> String {
    "&a⚡ Sạc pin: &e{energy_m}:{energy_s} &7/ 10:00 &8({energy_pct}%)".to_owned()
}

fn default_depleted() -> String {
    "&c⚡ HẾT PIN! &7Cất la bàn để sạc tự động.".to_owned()
}

fn default_other_world() -> String {
    "&c⚠ Mục tiêu ở thế giới khác".to_owned()
}

/// Distance color threshold config.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct DistanceColorConfig {
    /// Distance <= near_max uses green bold.
    #[serde(default = "default_near_max")]
    pub near_max: f64,
    /// Distance <= mid_max uses yellow bold; above uses red bold.
    #[serde(default = "default_mid_max")]
    pub mid_max: f64,
}

impl Default for DistanceColorConfig {
    fn default() -> Self {
        Self {
            near_max: 10.0,
            mid_max: 25.0,
        }
    }
}

fn default_near_max() -> f64 {
    10.0
}

fn default_mid_max() -> f64 {
    25.0
}

/// 8-sector direction icons.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct DirectionIcons {
    #[serde(default = "default_dir_front")]
    pub front: String,
    #[serde(default = "default_dir_front_right")]
    pub front_right: String,
    #[serde(default = "default_dir_right")]
    pub right: String,
    #[serde(default = "default_dir_back_right")]
    pub back_right: String,
    #[serde(default = "default_dir_back")]
    pub back: String,
    #[serde(default = "default_dir_back_left")]
    pub back_left: String,
    #[serde(default = "default_dir_left")]
    pub left: String,
    #[serde(default = "default_dir_front_left")]
    pub front_left: String,
}

impl Default for DirectionIcons {
    fn default() -> Self {
        Self {
            front: default_dir_front(),
            front_right: default_dir_front_right(),
            right: default_dir_right(),
            back_right: default_dir_back_right(),
            back: default_dir_back(),
            back_left: default_dir_back_left(),
            left: default_dir_left(),
            front_left: default_dir_front_left(),
        }
    }
}

fn default_dir_front() -> String {
    "&a&l▲ TRƯỚC".to_owned()
}
fn default_dir_front_right() -> String {
    "&e&l◤ PHẢI".to_owned()
}
fn default_dir_right() -> String {
    "&6&l► PHẢI".to_owned()
}
fn default_dir_back_right() -> String {
    "&c&l◢ SAU-P".to_owned()
}
fn default_dir_back() -> String {
    "&4&l▼ SAU".to_owned()
}
fn default_dir_back_left() -> String {
    "&c&l◣ SAU-T".to_owned()
}
fn default_dir_left() -> String {
    "&6&l◄ TRÁI".to_owned()
}
fn default_dir_front_left() -> String {
    "&e&l◥ TRÁI".to_owned()
}

/// Targets configuration section.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct TargetsConfig {
    /// Trackable ore/block targets.
    #[serde(default)]
    pub ores: Vec<OreTarget>,
    /// Maximum concurrent player targets.
    #[serde(default = "default_max_players")]
    pub max_player_targets: usize,
}

impl Default for TargetsConfig {
    fn default() -> Self {
        Self {
            ores: Vec::new(),
            max_player_targets: 3,
        }
    }
}

fn default_max_players() -> usize {
    3
}

/// Single trackable ore/block definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct OreTarget {
    /// Block ID without namespace (e.g. `diamond_ore`).
    pub id: String,
    /// Visual group name (e.g. `diamond`).
    #[serde(default)]
    pub group: String,
    /// GUI item material name (e.g. `DIAMOND_ORE`).
    #[serde(default)]
    pub gui_item: String,
}

/// Parsed sound cue `"sound.key:volume:pitch"`.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundSpec {
    /// Vanilla sound key (e.g. `block.note_block.pling`).
    pub key: String,
    /// Sound volume.
    pub volume: f32,
    /// Sound pitch.
    pub pitch: f32,
}

impl SoundSpec {
    /// Parses `"key:vol:pitch"` with safe defaults.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mut parts = trimmed.split(':');
        let key = parts.next()?.trim();
        if key.is_empty() {
            return None;
        }
        let volume = parts
            .next()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(1.0);
        let pitch = parts
            .next()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(1.0);
        Some(Self {
            key: key.to_owned(),
            volume,
            pitch,
        })
    }
}

/// Sound cue table matching `config.yml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct SoundsConfig {
    #[serde(default = "default_snd_on")]
    pub tracking_on: String,
    #[serde(default = "default_snd_off")]
    pub tracking_off: String,
    #[serde(default = "default_snd_depleted")]
    pub energy_depleted: String,
    #[serde(default = "default_snd_recharged")]
    pub energy_recharged: String,
    #[serde(default = "default_snd_low")]
    pub energy_low: String,
    #[serde(default = "default_snd_click")]
    pub gui_click: String,
    #[serde(default = "default_snd_buy_ok")]
    pub purchase_success: String,
    #[serde(default = "default_snd_buy_fail")]
    pub purchase_failed: String,
}

impl Default for SoundsConfig {
    fn default() -> Self {
        Self {
            tracking_on: default_snd_on(),
            tracking_off: default_snd_off(),
            energy_depleted: default_snd_depleted(),
            energy_recharged: default_snd_recharged(),
            energy_low: default_snd_low(),
            gui_click: default_snd_click(),
            purchase_success: default_snd_buy_ok(),
            purchase_failed: default_snd_buy_fail(),
        }
    }
}

fn default_snd_on() -> String {
    "block.note_block.pling:1.0:1.4".to_owned()
}
fn default_snd_off() -> String {
    "block.note_block.bass:1.0:0.8".to_owned()
}
fn default_snd_depleted() -> String {
    "entity.item.break:1.0:0.8".to_owned()
}
fn default_snd_recharged() -> String {
    "entity.player.levelup:1.0:1.2".to_owned()
}
fn default_snd_low() -> String {
    "block.note_block.hat:0.8:1.0".to_owned()
}
fn default_snd_click() -> String {
    "ui.button.click:1.0:1.2".to_owned()
}
fn default_snd_buy_ok() -> String {
    "entity.experience_orb.pickup:1.0:1.5".to_owned()
}
fn default_snd_buy_fail() -> String {
    "entity.villager.no:1.0:1.0".to_owned()
}

/// Loaded `lang.yml` tree providing dot-path lookup, ore names, and y-diff templates.
#[derive(Clone, Debug, Default)]
pub struct LangConfig {
    root: Value,
}

impl LangConfig {
    /// Loads `lang.yml` from `dir`, returning an empty fallback map if missing.
    #[must_use]
    pub fn load_from_dir(dir: &Path) -> Self {
        let path = dir.join("lang.yml");
        match fs::read_to_string(&path) {
            Ok(content) => Self {
                root: serde_yaml::from_str(&content).unwrap_or(Value::Null),
            },
            Err(_) => Self::default(),
        }
    }

    /// Parses `lang.yml` from a YAML string.
    #[must_use]
    pub fn from_yaml(content: &str) -> Self {
        Self {
            root: serde_yaml::from_str(content).unwrap_or(Value::Null),
        }
    }

    /// Raw string lookup by dot path (e.g. `"chat.reload-done"`).
    #[must_use]
    pub fn raw(&self, path: &str) -> Option<&str> {
        let mut cursor = &self.root;
        for part in path.split('.') {
            cursor = cursor.as_mapping()?.get(Value::String(part.to_owned()))?;
        }
        cursor.as_str()
    }

    /// Returns a cleaned string by dot path or the provided fallback.
    #[must_use]
    pub fn get(&self, path: &str, fallback: &str) -> String {
        clean_text(self.raw(path).unwrap_or(fallback))
    }

    /// Returns a cleaned string with `{key}` placeholders replaced.
    #[must_use]
    pub fn format(&self, path: &str, fallback: &str, vars: &[(&str, &str)]) -> String {
        let template = self.get(path, fallback);
        substitute(&template, vars)
    }

    /// Chat prefix (`prefix`).
    #[must_use]
    pub fn prefix(&self) -> String {
        self.get("prefix", "&8[&6Radar&8] &r")
    }

    /// Returns a prefixed chat line with placeholders replaced.
    #[must_use]
    pub fn chat(&self, key: &str, fallback: &str, vars: &[(&str, &str)]) -> String {
        let body = self.format(&format!("chat.{key}"), fallback, vars);
        format!("{}{body}", self.prefix())
    }

    /// Localized ore display name (`ore-names.<id>`).
    #[must_use]
    pub fn ore_name(&self, id: &str) -> String {
        let normalized = id.strip_prefix("minecraft:").unwrap_or(id).to_ascii_lowercase();
        if let Some(s) = self.raw(&format!("ore-names.{normalized}")) {
            clean_text(s)
        } else {
            normalized.replace('_', " ")
        }
    }

    /// Localized elevation difference indicator (`y-diff.above` / `below` / `same`).
    #[must_use]
    pub fn y_diff(&self, delta_y: f64) -> String {
        if delta_y > 0.8 {
            let n = (delta_y.abs().trunc() as i64).to_string();
            self.format("y-diff.above", "&e▲+{n}m", &[("n", &n)])
        } else if delta_y < -0.8 {
            let n = (delta_y.abs().trunc() as i64).to_string();
            self.format("y-diff.below", "&c▼-{n}m", &[("n", &n)])
        } else {
            self.get("y-diff.same", "&a✔ Cùng tầng")
        }
    }

    /// Reads an indexed map section like `gui-items.pin-lore` (`"0"`, `"1"`, ...).
    #[must_use]
    pub fn indexed_lines(&self, path: &str, fallback: &[&str]) -> Vec<String> {
        let mut cursor = &self.root;
        for part in path.split('.') {
            let Some(next) = cursor
                .as_mapping()
                .and_then(|m| m.get(Value::String(part.to_owned())))
            else {
                return fallback.iter().map(|s| clean_text(s)).collect();
            };
            cursor = next;
        }
        if let Some(seq) = cursor.as_sequence() {
            let lines: Vec<String> = seq
                .iter()
                .filter_map(Value::as_str)
                .map(clean_text)
                .collect();
            if !lines.is_empty() {
                return lines;
            }
        }
        if let Some(map) = cursor.as_mapping() {
            let mut entries: Vec<(i64, String)> = map
                .iter()
                .filter_map(|(k, v)| {
                    let key_str = match k {
                        Value::String(s) => s.as_str(),
                        Value::Number(n) => {
                            return Some((n.as_i64()?, clean_text(v.as_str()?)));
                        }
                        _ => return None,
                    };
                    let idx = key_str.parse::<i64>().ok()?;
                    Some((idx, clean_text(v.as_str()?)))
                })
                .collect();
            entries.sort_by_key(|(idx, _)| *idx);
            if !entries.is_empty() {
                return entries.into_iter().map(|(_, s)| s).collect();
            }
        }
        fallback.iter().map(|s| clean_text(s)).collect()
    }

    /// Returns whether the parsed `lang.yml` root contains a mapping.
    #[must_use]
    pub fn is_loaded(&self) -> bool {
        self.root.as_mapping().is_some_and(|m| !m.is_empty())
    }
}

/// Strips Unicode variation selectors and zero-width joiners matching Java `LangConfig.cleanText`.
#[must_use]
pub fn clean_text(input: &str) -> String {
    input
        .chars()
        .filter(|&c| {
            !matches!(
                c,
                '\u{FE00}'..='\u{FE0F}' | '\u{200B}'..='\u{200D}'
            )
        })
        .collect()
}

/// Substitutes `{key}` placeholders in `template`.
#[must_use]
pub fn substitute(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for (k, v) in vars {
        let needle = format!("{{{k}}}");
        out = out.replace(&needle, v);
    }
    out
}

/// Strips legacy `&` / `§` formatting codes and uppercases for keyword checks.
#[must_use]
pub fn strip_legacy_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if (c == '&' || c == '§')
            && let Some(&next) = chars.peek()
            && matches!(
                next,
                '0'..='9'
                    | 'a'..='f'
                    | 'A'..='F'
                    | 'k'..='o'
                    | 'K'..='O'
                    | 'r'
                    | 'R'
                    | 'x'
                    | 'X'
            )
        {
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

/// Resolves the active configuration directory: prefers sibling `../RadarNavigator` when present.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join(SIBLING_DIR_NAME);
        if sibling.is_dir() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}
