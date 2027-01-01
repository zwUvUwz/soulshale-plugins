//! Complete, zero-hardcode TOML configuration for `claimcore` with atomic save, validation,
//! hot-reload, and runtime mutation support for the Admin Setup Studio GUI.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ClaimError, ClaimResult};

/// Default configuration file name inside the plugin data directory.
pub const CONFIG_FILE: &str = "config.toml";

/// Block accounting mode for basic claims.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockSystem {
    /// 2D horizontal area (`width * length`); 3D subclaims consume no extra blocks.
    #[default]
    Area,
    /// 3D volume (`width * height * length`).
    Volume,
}

/// Claim ruleset mode applied per world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorldClaimMode {
    #[default]
    Survival,
    Creative,
    Disabled,
}

/// Default boundary visualization method.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualizerMode {
    #[default]
    FakeBlock,
    Particle,
    Glow,
}

/// Default currency adapter for claim block shop / transfers / real estate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CurrencyKind {
    #[default]
    Money,
    Points,
    Xp,
}

/// Root configuration loaded from `config.toml`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ClaimCoreConfig {
    pub general: GeneralConfig,
    pub claims: ClaimsConfig,
    pub modules: ModulesConfig,
    pub worlds: BTreeMap<String, WorldRuleConfig>,
    pub tools: ToolsConfig,
    pub visuals: VisualsConfig,
    pub combat_border: CombatBorderConfig,
    pub alerts: AlertsConfig,
    pub expiration: ExpirationConfig,
    pub economy: EconomyConfig,
    pub real_estate: RealEstateConfig,
    pub webhook: WebhookConfig,
    pub bluemap: BlueMapConfig,
    pub storage: StorageRetentionConfig,
    pub commands: CommandsConfig,
    pub placeholders: PlaceholdersConfig,
    pub integrations: IntegrationsConfig,
    pub flags: FlagsConfig,
}

/// Retention, checkpoint, and backup rotation settings preventing `claims.db` bloat.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageRetentionConfig {
    pub log_retention_days: u32,
    pub log_max_entries: usize,
    pub snapshot_max_per_claim: usize,
    pub backup_max_keep: usize,
    pub auto_prune_interval_secs: u64,
}

impl Default for StorageRetentionConfig {
    fn default() -> Self {
        Self {
            log_retention_days: 30,
            log_max_entries: 50_000,
            snapshot_max_per_claim: 5,
            backup_max_keep: 5,
            auto_prune_interval_secs: 3600,
        }
    }
}

/// Command alias registration flags to avoid colliding with sibling plugins (`/ac`, `/ct`, `/pt`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CommandsConfig {
    /// Registers short legacy aliases `/ac`, `/ct`, `/pt` (disabled by default to avoid collisions
    /// with `anvilcolor`, `alonsotags`, and `playtime`).
    pub register_short_aliases: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub language: String,
    pub block_system: BlockSystem,
    pub autosave_interval_secs: u64,
    pub db_filename: String,
    pub debug: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: "vi".to_owned(),
            block_system: BlockSystem::Area,
            autosave_interval_secs: 60,
            db_filename: "claims.db".to_owned(),
            debug: false,
        }
    }
}

/// Permission tier defining bonus max accrued blocks or max claim slots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockTierConfig {
    pub permission: String,
    pub max_accrued_blocks: i64,
    pub max_claims: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ClaimsConfig {
    pub initial_blocks: i64,
    pub accrued_per_hour: i64,
    pub max_accrued_blocks: i64,
    pub accrual_interval_secs: u64,
    pub afk_min_move_blocks: f64,
    pub max_claims_per_player: u32,
    pub permission_tiers: Vec<BlockTierConfig>,
    pub min_width: i32,
    pub min_area: i64,
    pub max_area: i64,
    pub min_distance_between_claims: i32,
    pub min_y_override: Option<i32>,
    pub max_y_override: Option<i32>,
    pub allow_3d_subdivisions: bool,
    pub allow_3d_top_level: bool,
    pub allow_shaped_claims: bool,
    pub allow_merge_corridor: bool,
    pub allow_scroll_resize: bool,
    pub auto_chest_claim_enabled: bool,
    pub auto_chest_claim_radius: i32,
    pub death_drop_protection: bool,
    pub death_drop_timeout_secs: u64,
    pub onboarding_enabled: bool,
    pub onboarding_delay_secs: u64,
    pub claim_tp_warmup_secs: u64,
    pub claim_tp_cooldown_secs: u64,
    pub claim_tp_cost: f64,
    pub transfer_claim_cost: f64,
    pub transfer_claim_confirm_secs: u64,
    pub trapped_cooldown_secs: u64,
    pub max_polygon_vertices: usize,
    pub allow_all_neighbors_default: bool,
}

impl Default for ClaimsConfig {
    fn default() -> Self {
        Self {
            initial_blocks: 200,
            accrued_per_hour: 100,
            max_accrued_blocks: 80_000,
            accrual_interval_secs: 600,
            afk_min_move_blocks: 3.0,
            max_claims_per_player: 16,
            permission_tiers: vec![
                BlockTierConfig {
                    permission: "claimcore.tier.vip".to_owned(),
                    max_accrued_blocks: 160_000,
                    max_claims: 32,
                },
                BlockTierConfig {
                    permission: "claimcore.tier.mvp".to_owned(),
                    max_accrued_blocks: 320_000,
                    max_claims: 64,
                },
            ],
            min_width: 5,
            min_area: 25,
            max_area: 1_000_000,
            min_distance_between_claims: 0,
            min_y_override: None,
            max_y_override: None,
            allow_3d_subdivisions: true,
            allow_3d_top_level: false,
            allow_shaped_claims: false,
            allow_merge_corridor: false,
            allow_scroll_resize: false,
            auto_chest_claim_enabled: true,
            auto_chest_claim_radius: 4,
            death_drop_protection: true,
            death_drop_timeout_secs: 600,
            onboarding_enabled: true,
            onboarding_delay_secs: 3,
            claim_tp_warmup_secs: 3,
            claim_tp_cooldown_secs: 10,
            claim_tp_cost: 0.0,
            transfer_claim_cost: 0.0,
            transfer_claim_confirm_secs: 30,
            trapped_cooldown_secs: 300,
            max_polygon_vertices: 64,
            allow_all_neighbors_default: false,
        }
    }
}

/// Optional Phase 3 feature toggles (all default to `false` to keep baseline lean).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ModulesConfig {
    pub towns_and_plots: bool,
    pub temporary_campfire_claim: bool,
    pub temporary_claim_block: String,
    pub temporary_claim_chunk_radius: i32,
    pub temporary_claim_days: u64,
    pub rent_and_sell: bool,
    pub bank_and_tax: bool,
    pub siege_enabled: bool,
}

impl Default for ModulesConfig {
    fn default() -> Self {
        Self {
            towns_and_plots: false,
            temporary_campfire_claim: false,
            temporary_claim_block: "minecraft:campfire".to_owned(),
            temporary_claim_chunk_radius: 1,
            temporary_claim_days: 7,
            rent_and_sell: false,
            bank_and_tax: false,
            siege_enabled: false,
        }
    }
}

/// Per-world claim policy override.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldRuleConfig {
    pub enabled: bool,
    pub mode: WorldClaimMode,
    pub surface_block_level: i32,
    pub wilderness_fire_block: bool,
    pub min_y: i32,
    pub max_y: i32,
}

impl Default for WorldRuleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: WorldClaimMode::Survival,
            surface_block_level: 62,
            wilderness_fire_block: false,
            min_y: -64,
            max_y: 319,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    pub create_tool_item: String,
    pub inspect_tool_item: String,
    pub tool_cooldown_secs: u64,
    pub claim_kit_items: Vec<String>,
    pub claim_kit_cooldown_secs: u64,
    pub auto_claim_presets: Vec<u32>,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            create_tool_item: "minecraft:golden_shovel".to_owned(),
            inspect_tool_item: "minecraft:stick".to_owned(),
            tool_cooldown_secs: 60,
            claim_kit_items: vec![
                "minecraft:golden_shovel".to_owned(),
                "minecraft:stick".to_owned(),
            ],
            claim_kit_cooldown_secs: 300,
            auto_claim_presets: vec![10, 20, 30],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockVisualStyle {
    pub corner: String,
    pub filler: String,
}

impl Default for BlockVisualStyle {
    fn default() -> Self {
        Self {
            corner: "minecraft:glowstone".to_owned(),
            filler: "minecraft:gold_block".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualsConfig {
    pub default_mode: VisualizerMode,
    pub radius: i32,
    pub interval_ticks: u64,
    pub max_particles: usize,
    pub wall_height: i32,
    pub timeout_secs: u64,
    pub particle_type: String,
    pub block_styles: BTreeMap<String, BlockVisualStyle>,
}

impl Default for VisualsConfig {
    fn default() -> Self {
        let mut block_styles = BTreeMap::new();
        block_styles.insert(
            "basic".to_owned(),
            BlockVisualStyle {
                corner: "minecraft:glowstone".to_owned(),
                filler: "minecraft:gold_block".to_owned(),
            },
        );
        block_styles.insert(
            "admin".to_owned(),
            BlockVisualStyle {
                corner: "minecraft:pumpkin".to_owned(),
                filler: "minecraft:redstone_block".to_owned(),
            },
        );
        block_styles.insert(
            "subdivision".to_owned(),
            BlockVisualStyle {
                corner: "minecraft:iron_block".to_owned(),
                filler: "minecraft:white_wool".to_owned(),
            },
        );
        block_styles.insert(
            "town".to_owned(),
            BlockVisualStyle {
                corner: "minecraft:emerald_block".to_owned(),
                filler: "minecraft:lime_stained_glass".to_owned(),
            },
        );
        block_styles.insert(
            "plot".to_owned(),
            BlockVisualStyle {
                corner: "minecraft:diamond_block".to_owned(),
                filler: "minecraft:light_blue_stained_glass".to_owned(),
            },
        );
        block_styles.insert(
            "error".to_owned(),
            BlockVisualStyle {
                corner: "minecraft:netherrack".to_owned(),
                filler: "minecraft:redstone_ore".to_owned(),
            },
        );
        Self {
            default_mode: VisualizerMode::FakeBlock,
            radius: 60,
            interval_ticks: 10,
            max_particles: 1000,
            wall_height: 2,
            timeout_secs: 60,
            particle_type: "minecraft:end_rod".to_owned(),
            block_styles,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CombatBorderConfig {
    pub enabled: bool,
    pub pushback_strength: f64,
    pub barrier_block: String,
    pub warn_cooldown_ms: u64,
    pub show_world_border: bool,
}

impl Default for CombatBorderConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            pushback_strength: 0.65,
            barrier_block: "minecraft:red_stained_glass".to_owned(),
            warn_cooldown_ms: 1500,
            show_world_border: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertsConfig {
    pub enabled: bool,
    pub window_ms: u64,
    pub same_claim_radius: i32,
    pub cross_claim_radius: i32,
}

impl Default for AlertsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            window_ms: 2000,
            same_claim_radius: 8,
            cross_claim_radius: 5,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ExpirationConfig {
    pub enabled: bool,
    pub check_interval_secs: u64,
    pub new_player_chest_days: u64,
    pub unused_small_claim_days: u64,
    pub unused_max_area: i64,
    pub inactive_all_claims_days: u64,
    pub exempt_min_bonus_blocks: i64,
    pub exempt_min_total_blocks: i64,
}

impl Default for ExpirationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            check_interval_secs: 3600,
            new_player_chest_days: 7,
            unused_small_claim_days: 14,
            unused_max_area: 100,
            inactive_all_claims_days: 60,
            exempt_min_bonus_blocks: 5000,
            exempt_min_total_blocks: 10_000,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EconomyConfig {
    pub economy_mode: bool,
    pub default_currency: CurrencyKind,
    pub money_per_block_area: f64,
    pub buy_price_per_block: f64,
    pub sell_refund_ratio: f64,
    pub min_purchase_blocks: i64,
    pub max_purchase_blocks: i64,
    pub shop_history_max_entries: usize,
    pub preset_quantities: Vec<i64>,
}

impl Default for EconomyConfig {
    fn default() -> Self {
        Self {
            economy_mode: false,
            default_currency: CurrencyKind::Money,
            money_per_block_area: 1.0,
            buy_price_per_block: 10.0,
            sell_refund_ratio: 0.75,
            min_purchase_blocks: 1,
            max_purchase_blocks: 50_000,
            shop_history_max_entries: 5000,
            preset_quantities: vec![50, 100, 500],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct RealEstateConfig {
    pub tax_interval_secs: u64,
    pub default_tax_rate: f64,
    pub max_tax_debt_cycles: u32,
    pub rent_sign_header: String,
    pub sell_sign_header: String,
    pub snapshot_on_rent: bool,
}

impl Default for RealEstateConfig {
    fn default() -> Self {
        Self {
            tax_interval_secs: 86_400,
            default_tax_rate: 0.0,
            max_tax_debt_cycles: 3,
            rent_sign_header: "[CLAIM RENT]".to_owned(),
            sell_sign_header: "[CLAIM SELL]".to_owned(),
            snapshot_on_rent: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WebhookConfig {
    pub enabled: bool,
    pub url: String,
    pub embed_color: u32,
    pub username: String,
    pub thumbnail_url: String,
    pub timeout_secs: u64,
}

impl Default for WebhookConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            embed_color: 0x00FA_CC15,
            username: "ClaimCore".to_owned(),
            thumbnail_url: String::new(),
            timeout_secs: 5,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BlueMapStyle {
    pub line_color: String,
    pub line_width: f64,
    pub fill_color: String,
    pub fill_opacity: f64,
}

impl Default for BlueMapStyle {
    fn default() -> Self {
        Self {
            line_color: "#facc15".to_owned(),
            line_width: 2.0,
            fill_color: "#facc15".to_owned(),
            fill_opacity: 0.22,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BlueMapConfig {
    pub enabled: bool,
    pub sync_debounce_ms: u64,
    pub use_3d_regions: bool,
    pub hide_subdivisions: bool,
    pub min_zoom: f64,
    pub hidden_claim_ids: Vec<i64>,
    pub type_styles: BTreeMap<String, BlueMapStyle>,
    pub owner_styles: BTreeMap<String, BlueMapStyle>,
    pub popup_template: String,
}

impl Default for BlueMapConfig {
    fn default() -> Self {
        let mut type_styles = BTreeMap::new();
        let presets = [
            ("admin", "#ef4444", 0.22),
            ("basic", "#facc15", 0.20),
            ("subdivision", "#fb923c", 0.18),
            ("town", "#22c55e", 0.22),
            ("plot", "#38bdf8", 0.20),
            ("rent", "#a855f7", 0.24),
            ("sale", "#10b981", 0.24),
            ("temporary", "#94a3b8", 0.16),
        ];
        for (k, color, opacity) in presets {
            type_styles.insert(
                k.to_owned(),
                BlueMapStyle {
                    line_color: color.to_owned(),
                    line_width: 2.0,
                    fill_color: color.to_owned(),
                    fill_opacity: opacity,
                },
            );
        }
        Self {
            enabled: true,
            sync_debounce_ms: 1500,
            use_3d_regions: true,
            hide_subdivisions: false,
            min_zoom: 0.05,
            hidden_claim_ids: Vec::new(),
            type_styles,
            owner_styles: BTreeMap::new(),
            popup_template: "Owner: {owner}\nType: {type}\nSize: {size} (Y: {min_y}..{max_y})\nTrusted: {trusted_count}\nPvP: {pvp} | Explosions: {explosions}".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaceholdersConfig {
    pub compat_aliases_enabled: bool,
    pub format_short_numbers: bool,
}

impl Default for PlaceholdersConfig {
    fn default() -> Self {
        Self {
            compat_aliases_enabled: true,
            format_short_numbers: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationsConfig {
    pub mythicmobs_enabled: bool,
    pub mcpets_protect_pets: bool,
    pub nieko_glyphs_enabled: bool,
    pub nieko_hooks_enabled: bool,
    pub apiculture_hooks_enabled: bool,
    pub mobpickup_hooks_enabled: bool,
    pub pvpcontrol_enabled: bool,
    pub blockaudit_enabled: bool,
    pub regionedit_enabled: bool,
    pub discordsrv_enabled: bool,
}

impl Default for IntegrationsConfig {
    fn default() -> Self {
        Self {
            mythicmobs_enabled: true,
            mcpets_protect_pets: true,
            nieko_glyphs_enabled: true,
            nieko_hooks_enabled: true,
            apiculture_hooks_enabled: true,
            mobpickup_hooks_enabled: true,
            pvpcontrol_enabled: true,
            blockaudit_enabled: true,
            regionedit_enabled: true,
            discordsrv_enabled: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FlagPresetConfig {
    pub id: String,
    pub label_vi: String,
    pub label_en: String,
    pub icon: String,
    pub flags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct FlagsConfig {
    pub admin_only_flags: Vec<String>,
    pub custom_presets: Vec<FlagPresetConfig>,
    pub server_defaults: BTreeMap<String, String>,
    pub type_defaults: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for FlagsConfig {
    fn default() -> Self {
        Self {
            admin_only_flags: vec![
                "no-expiration".to_owned(),
                "keep-loaded".to_owned(),
                "change-biome".to_owned(),
                "owner-fly".to_owned(),
                "permission-fly".to_owned(),
                "mythic-boss-spawns".to_owned(),
                "spleef-arena".to_owned(),
                "command-whitelist".to_owned(),
            ],
            custom_presets: default_flag_presets(),
            server_defaults: BTreeMap::new(),
            type_defaults: BTreeMap::new(),
        }
    }
}

fn default_flag_presets() -> Vec<FlagPresetConfig> {
    let mk = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    };
    vec![
        FlagPresetConfig {
            id: "home".to_owned(),
            label_vi: "Nhà ở an toàn".to_owned(),
            label_en: "Safe Home".to_owned(),
            icon: "minecraft:oak_door".to_owned(),
            flags: mk(&[
                ("explosions", "deny"),
                ("creeper-explosion", "deny"),
                ("tnt-explosion", "deny"),
                ("fire-spread", "deny"),
                ("pvp", "deny"),
                ("no-monster-spawns", "allow"),
                ("protect-pets", "allow"),
                ("no-pet-damage", "allow"),
                ("crop-trampling", "deny"),
            ]),
        },
        FlagPresetConfig {
            id: "shop".to_owned(),
            label_vi: "Cửa hàng công cộng".to_owned(),
            label_en: "Public Shop".to_owned(),
            icon: "minecraft:emerald".to_owned(),
            flags: mk(&[
                ("open-doors", "allow"),
                ("allow-villager-trading", "allow"),
                ("view-containers", "allow"),
                ("pvp", "deny"),
                ("explosions", "deny"),
                ("no-item-drop", "allow"),
                ("fire-spread", "deny"),
            ]),
        },
        FlagPresetConfig {
            id: "farm".to_owned(),
            label_vi: "Trang trại / Nieko".to_owned(),
            label_en: "Farm / Nieko".to_owned(),
            icon: "minecraft:wheat".to_owned(),
            flags: mk(&[
                ("crop-trampling", "deny"),
                ("block-growth", "allow"),
                ("nieko-crops-trample", "deny"),
                ("nieko-crops-harvest", "deny"),
                ("nieko-furniture-edit", "deny"),
                ("nieko-traps-use", "deny"),
                ("apiculture-interact", "deny"),
                ("apiculture-break", "deny"),
                ("no-monster-spawns", "allow"),
                ("explosions", "deny"),
            ]),
        },
        FlagPresetConfig {
            id: "arena".to_owned(),
            label_vi: "Đấu trường PvP".to_owned(),
            label_en: "PvP Arena".to_owned(),
            icon: "minecraft:diamond_sword".to_owned(),
            flags: mk(&[
                ("pvp", "allow"),
                ("player-damage", "allow"),
                ("keep-inventory", "deny"),
                ("no-elytra", "allow"),
                ("explosions", "deny"),
                ("fire-spread", "deny"),
            ]),
        },
        FlagPresetConfig {
            id: "dungeon".to_owned(),
            label_vi: "Khu phó bản / Boss".to_owned(),
            label_en: "Dungeon / Boss".to_owned(),
            icon: "minecraft:wither_skeleton_skull".to_owned(),
            flags: mk(&[
                ("mythic-mob-spawns", "allow"),
                ("mythic-boss-spawns", "allow"),
                ("mythic-mob-grief", "deny"),
                ("explosions", "deny"),
                ("build", "deny"),
                ("pvp", "deny"),
            ]),
        },
        FlagPresetConfig {
            id: "private".to_owned(),
            label_vi: "Riêng tư tuyệt đối".to_owned(),
            label_en: "Strictly Private".to_owned(),
            icon: "minecraft:iron_door".to_owned(),
            flags: mk(&[
                ("no-enter", "allow"),
                ("open-doors", "deny"),
                ("chest-access", "deny"),
                ("pvp", "deny"),
                ("explosions", "deny"),
                ("protect-pets", "allow"),
            ]),
        },
    ]
}

impl ClaimCoreConfig {
    /// Returns the path to `config.toml` inside `data_dir`.
    pub fn config_path(data_dir: &Path) -> PathBuf {
        data_dir.join(CONFIG_FILE)
    }

    /// Loads `config.toml` from `data_dir`, creating a commented default file if missing.
    pub fn load_or_create(data_dir: &Path) -> ClaimResult<Self> {
        let path = Self::config_path(data_dir);
        if !path.is_file() {
            let cfg = Self::default();
            cfg.save_atomic(data_dir)?;
            return Ok(cfg);
        }
        let raw = fs::read_to_string(&path)?;
        let cfg: Self = toml::from_str(&raw)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Validates all numeric bounds and optional webhook URL safety.
    pub fn validate(&self) -> ClaimResult<()> {
        if self.claims.min_width < 1 {
            return Err(ClaimError::InvalidConfig("claims.min_width must be >= 1".to_owned()));
        }
        if self.claims.min_area < 1 {
            return Err(ClaimError::InvalidConfig("claims.min_area must be >= 1".to_owned()));
        }
        if self.claims.max_area < self.claims.min_area {
            return Err(ClaimError::InvalidConfig(
                "claims.max_area must be >= claims.min_area".to_owned(),
            ));
        }
        if self.claims.min_distance_between_claims < 0 {
            return Err(ClaimError::InvalidConfig(
                "claims.min_distance_between_claims must be >= 0".to_owned(),
            ));
        }
        if self.claims.max_polygon_vertices < 4 || self.claims.max_polygon_vertices > 256 {
            return Err(ClaimError::InvalidConfig(
                "claims.max_polygon_vertices must be in 4..=256".to_owned(),
            ));
        }
        if self.economy.buy_price_per_block < 0.0 || !self.economy.buy_price_per_block.is_finite() {
            return Err(ClaimError::InvalidConfig(
                "economy.buy_price_per_block must be finite and >= 0".to_owned(),
            ));
        }
        if !(0.0..=1.0).contains(&self.economy.sell_refund_ratio) {
            return Err(ClaimError::InvalidConfig(
                "economy.sell_refund_ratio must be in 0.0..=1.0".to_owned(),
            ));
        }
        if self.webhook.enabled && !self.webhook.url.trim().is_empty() {
            validate_webhook_url(&self.webhook.url)?;
        }
        if self.visuals.max_particles == 0 {
            return Err(ClaimError::InvalidConfig(
                "visuals.max_particles must be >= 1".to_owned(),
            ));
        }
        Ok(())
    }

    /// Saves the configuration atomically (`tmp -> rename`).
    pub fn save_atomic(&self, data_dir: &Path) -> ClaimResult<()> {
        fs::create_dir_all(data_dir)?;
        let path = Self::config_path(data_dir);
        let content = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, content)?;
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Resolves the rule for a world name (exact, case-insensitive, then default).
    pub fn world_rule(&self, world: &str) -> WorldRuleConfig {
        if let Some(r) = self.worlds.get(world) {
            return r.clone();
        }
        for (k, v) in &self.worlds {
            if k.eq_ignore_ascii_case(world) {
                return v.clone();
            }
        }
        WorldRuleConfig::default()
    }

    /// Returns BlueMap style for a claim type or owner UUID override.
    pub fn bluemap_style(&self, claim_type: &str, owner_uuid: Option<&str>) -> BlueMapStyle {
        if let Some(owner) = owner_uuid
            && let Some(style) = self.bluemap.owner_styles.get(owner)
        {
            return style.clone();
        }
        self.bluemap
            .type_styles
            .get(claim_type)
            .cloned()
            .unwrap_or_default()
    }
}

/// Validates that an optional Discord webhook URL uses HTTPS and targets a public host (SSRF guard).
pub fn validate_webhook_url(raw: &str) -> ClaimResult<()> {
    let url = raw.trim();
    let Some(rest) = url.strip_prefix("https://") else {
        return Err(ClaimError::Webhook(
            "webhook URL must start with https://".to_owned(),
        ));
    };
    let host_port = rest.split('/').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port
            .trim_start_matches('[')
            .split(']')
            .next()
            .unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".local")
        || host == "127.0.0.1"
        || host == "::1"
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host.starts_with("169.254.")
        || host == "0.0.0.0"
        || is_rfc1918_172(&host)
    {
        return Err(ClaimError::Webhook(format!(
            "disallowed private/local webhook host: {host}"
        )));
    }
    Ok(())
}

fn is_rfc1918_172(host: &str) -> bool {
    if let Some(rest) = host.strip_prefix("172.")
        && let Some(second) = rest.split('.').next()
        && let Ok(n) = second.parse::<u8>()
    {
        return (16..=31).contains(&n);
    }
    false
}
