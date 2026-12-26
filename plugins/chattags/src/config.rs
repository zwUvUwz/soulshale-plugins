//! AlonsoTagsPro 1:1 YAML & book configuration loader.
//!
//! Reads directly from sibling `../AlonsoTags/` (falling back to `data_dir()`):
//! - `config.yml`
//! - `tags.yml` (preserving YAML tag declaration order)
//! - `new_tags.yml` (catalog of additional default tags)
//! - `colors.yml` (tag dye colors & GUI slots)
//! - `books/defaultbook.txt`

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_yaml::Value;

use crate::error::ChatTagsResult;
use crate::text::{is_safe_sql_ident, parse_slot_list};

/// Deterministic pool of safe vanilla icon materials used when a tag specifies `Material: RANDOM`.
const RANDOM_MATERIAL_POOL: &[&str] = &[
    "NAME_TAG",
    "NETHER_STAR",
    "DIAMOND",
    "EMERALD",
    "GOLD_INGOT",
    "AMETHYST_SHARD",
    "HEART_OF_THE_SEA",
    "BLAZE_POWDER",
    "ENDER_EYE",
    "PRISMARINE_CRYSTALS",
    "FIREWORK_STAR",
    "EXPERIENCE_BOTTLE",
];

/// Permission evaluation mode for a tag or color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PermissionMode {
    /// Use the single `Permission` string (`"none"` = free).
    #[default]
    None,
    /// Require ALL permissions listed in `Permissions`.
    RequireAll,
    /// Require AT LEAST ONE permission listed in `Permissions`.
    RequireOne,
}

impl PermissionMode {
    fn parse(raw: Option<&str>) -> Self {
        match raw.unwrap_or("NONE").trim().to_ascii_uppercase().as_str() {
            "REQUIRE_ALL" | "ALL" => Self::RequireAll,
            "REQUIRE_ONE" | "ANY" | "ONE" => Self::RequireOne,
            _ => Self::None,
        }
    }
}

/// Currency provider type configured per tag under `Cost.Type`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CostType {
    /// Vault economy via `soulshale.services::Economy`.
    #[default]
    Vault,
    /// PlayerPoints via `pointledger.v1` C-ABI service.
    PlayerPoints,
    /// Vanilla player XP levels (`PLAYER_XP_LEVEL`).
    Level,
    /// Inventory material items (`Cost.Material`).
    Material,
    /// Placeholder-backed custom currency (`Cost.Balance-placeholder` + console commands).
    Placeholder,
    /// TokenManager compatibility mode.
    TokenManager,
}

impl CostType {
    /// Parses `Cost.Type` string.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "PLAYER_POINTS" | "PLAYERPOINTS" | "POINTS" => Self::PlayerPoints,
            "LEVEL" | "LEVELS" | "XP" => Self::Level,
            "MATERIAL" | "ITEM" => Self::Material,
            "PLACEHOLDER" | "PAPI" => Self::Placeholder,
            "TOKEN_MANAGER" | "TOKENMANAGER" | "TOKENS" => Self::TokenManager,
            _ => Self::Vault,
        }
    }
}

/// Per-tag cost specification (`Cost` section).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagCost {
    /// Economy backend type.
    pub kind: CostType,
    /// Material name when `kind == CostType::Material`.
    pub material: String,
    /// Placeholder string returning numeric balance when `kind == CostType::Placeholder`.
    pub balance_placeholder: String,
    /// Console command run to deduct balance when `kind == CostType::Placeholder`.
    pub command_to_remove: String,
    /// Console command run to refund balance when `kind == CostType::Placeholder`.
    pub command_to_add: String,
}

impl Default for TagCost {
    fn default() -> Self {
        Self {
            kind: CostType::Vault,
            material: "DIAMOND".to_owned(),
            balance_placeholder: String::new(),
            command_to_remove: String::new(),
            command_to_add: String::new(),
        }
    }
}

/// Locked/Unlocked/Selected lore variants for a tag item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagLore {
    /// Lore displayed while tag is locked.
    pub locked: Vec<String>,
    /// Lore displayed when player can equip the tag.
    pub unlocked: Vec<String>,
    /// Lore displayed when the tag is currently equipped.
    pub selected: Vec<String>,
}

/// Commands executed before and after selecting a tag.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectCommands {
    /// Run prior to updating active tag.
    pub pre: Vec<String>,
    /// Run after updating active tag.
    pub post: Vec<String>,
}

/// Parsed definition of a single chat tag from `tags.yml` or `new_tags.yml`.
#[derive(Clone, Debug, PartialEq)]
pub struct TagDef {
    /// Unique tag identifier (YAML key, e.g. `"new-tag"`).
    pub id: String,
    /// Raw material specification (`CUSTOM_HEAD`, `WHITE_BANNER`, `RANDOM`, `ITEMS_ADDER:*`, etc.).
    pub material: String,
    /// Material resolved at load time when `material == "RANDOM"`.
    pub resolved_material: String,
    /// Optional custom model data integer.
    pub custom_model_data: i32,
    /// Base64 skin texture when `material == "CUSTOM_HEAD"`.
    pub texture: String,
    /// Banner pattern NBT snippet (`{BlockEntityTag:{Patterns:[...]}}`).
    pub pattern: String,
    /// Whether this tag supports dyeing via `colors.yml`.
    pub dyeable: bool,
    /// Default color code substituted for `{COLOR}` (e.g. `"&6"`).
    pub default_color: String,
    /// Whether item flags/tooltips should be hidden.
    pub hide_flags: bool,
    /// Displayed tag string (may include `{COLOR}`, legacy `&`, or `#RRGGBB` hex).
    pub tag: String,
    /// Item display name shown in GUI.
    pub displayname: String,
    /// Optional recognition title string.
    pub recognition_title: String,
    /// Single permission node (`"none"` means no permission required).
    pub permission: String,
    /// Permission evaluation mode (`NONE`, `REQUIRE_ALL`, `REQUIRE_ONE`).
    pub permission_type: PermissionMode,
    /// Additional permission list used when `permission_type != None`.
    pub permissions: Vec<String>,
    /// Purchase price (`0.0` means not purchasable; free if permission is `"none"`).
    pub price: f64,
    /// Economy backend details.
    pub cost: TagCost,
    /// Whether item icon is unbreakable.
    pub unbreakable: bool,
    /// Tag description lines (`%alonsotags_tag_description%`).
    pub description: Vec<String>,
    /// Locked/Unlocked/Selected GUI lore.
    pub lore: TagLore,
    /// Message sent when player lacks permission to use this tag.
    pub no_permission_message: String,
    /// Message sent when player lacks funds to purchase this tag.
    pub not_enough_money_message: String,
    /// Action commands executed on purchase.
    pub purchase_commands: Vec<String>,
    /// Pre/Post action commands executed on selection.
    pub select_commands: SelectCommands,
}

impl TagDef {
    /// Returns `true` when this tag requires no permission and has price `<= 0`.
    #[must_use]
    pub fn is_free_for_all(&self) -> bool {
        self.price <= 0.0 && self.has_no_permission_requirement()
    }

    /// Returns `true` when this tag has no permission gate.
    #[must_use]
    pub fn has_no_permission_requirement(&self) -> bool {
        match self.permission_type {
            PermissionMode::None => {
                self.permission.trim().is_empty()
                    || self.permission.trim().eq_ignore_ascii_case("none")
            }
            PermissionMode::RequireAll | PermissionMode::RequireOne => {
                self.permissions.is_empty()
                    || self
                        .permissions
                        .iter()
                        .all(|p| p.trim().is_empty() || p.trim().eq_ignore_ascii_case("none"))
            }
        }
    }

    /// Returns `true` when this tag can be bought with currency (`price > 0`).
    #[must_use]
    pub fn is_purchasable(&self) -> bool {
        self.price > 0.0
    }

    /// Returns all concrete permission nodes referenced by this tag.
    #[must_use]
    pub fn all_permission_nodes(&self) -> Vec<String> {
        let mut nodes = Vec::new();
        let p = self.permission.trim();
        if !p.is_empty() && !p.eq_ignore_ascii_case("none") {
            nodes.push(p.to_owned());
        }
        for extra in &self.permissions {
            let e = extra.trim();
            if !e.is_empty() && !e.eq_ignore_ascii_case("none") {
                nodes.push(e.to_owned());
            }
        }
        nodes
    }
}

/// Visual icon specification for a GUI item (color buttons, nav buttons, player head, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuiItemSpec {
    /// Material name (`BOOK`, `RED_DYE`, `CUSTOM_HEAD`, `PLAYER`, `ARROW`, `BARRIER`, etc.).
    pub material: String,
    /// Base64 skin texture when `material == "CUSTOM_HEAD"`.
    pub texture: String,
    /// Optional custom model data integer.
    pub custom_model_data: i32,
    /// Whether to hide item flags.
    pub hide_flags: bool,
    /// Whether item is unbreakable.
    pub unbreakable: bool,
    /// Whether item has enchantment glint.
    pub glow: bool,
    /// Display name.
    pub displayname: String,
    /// Lore lines.
    pub lore: Vec<String>,
    /// Optional command run when clicked (used by Close buttons).
    pub command: String,
}

impl Default for GuiItemSpec {
    fn default() -> Self {
        Self {
            material: "STONE".to_owned(),
            texture: String::new(),
            custom_model_data: 0,
            hide_flags: true,
            unbreakable: false,
            glow: false,
            displayname: String::new(),
            lore: Vec::new(),
            command: "none".to_owned(),
        }
    }
}

/// Parsed dye color option from `colors.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorDef {
    /// Unique color identifier (YAML key, e.g. `"default"`, `"red"`, `"brown"`).
    pub id: String,
    /// Whether this color option is enabled in the Colors GUI.
    pub enabled: bool,
    /// Inventory slot index in the Colors GUI.
    pub slot: u32,
    /// Human-readable color name (e.g. `"&cRed color"`).
    pub name: String,
    /// Permission node (`"none"` = free).
    pub permission: String,
    /// Permission evaluation mode.
    pub permission_type: PermissionMode,
    /// Extra permission nodes for `REQUIRE_ALL` / `REQUIRE_ONE`.
    pub permissions: Vec<String>,
    /// Color code applied to `{COLOR}` (e.g. `"&c"`, `"#874600"`, or `"none"` for tag default).
    pub color: String,
    /// Message shown when player lacks permission for this color.
    pub no_permission_message: String,
    /// GUI item displayed when locked.
    pub locked_item: GuiItemSpec,
    /// GUI item displayed when unlocked.
    pub unlocked_item: GuiItemSpec,
}

impl ColorDef {
    /// Returns `true` when this color requires no permission.
    #[must_use]
    pub fn is_free(&self) -> bool {
        match self.permission_type {
            PermissionMode::None => {
                self.permission.trim().is_empty()
                    || self.permission.trim().eq_ignore_ascii_case("none")
            }
            PermissionMode::RequireAll | PermissionMode::RequireOne => self.permissions.is_empty(),
        }
    }

    /// Returns concrete permission nodes referenced by this color.
    #[must_use]
    pub fn all_permission_nodes(&self) -> Vec<String> {
        let mut nodes = Vec::new();
        let p = self.permission.trim();
        if !p.is_empty() && !p.eq_ignore_ascii_case("none") {
            nodes.push(p.to_owned());
        }
        for extra in &self.permissions {
            let e = extra.trim();
            if !e.is_empty() && !e.eq_ignore_ascii_case("none") {
                nodes.push(e.to_owned());
            }
        }
        nodes
    }
}

/// Placeholder formatting pair (`None` fallback + `Format` template).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceholderFormat {
    /// Value emitted when player has no tag / title selected.
    pub none: String,
    /// Template emitted when active (substitutes `{TAG}`, `{DESCRIPTION}`, `{RECOGNITION-TITLE}`).
    pub format: String,
}

impl PlaceholderFormat {
    fn new(none: &str, format: &str) -> Self {
        Self {
            none: none.to_owned(),
            format: format.to_owned(),
        }
    }
}

/// All placeholder templates from `Messages.Placeholders`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceholdersMessages {
    /// `%alonsotags_tag%`
    pub tag: PlaceholderFormat,
    /// `%alonsotags_tag_chat%`
    pub tag_chat: PlaceholderFormat,
    /// `%alonsotags_tag_tab%`
    pub tag_tab: PlaceholderFormat,
    /// `%alonsotags_tag_identifier%` / `%alonsotags_tag_id%`
    pub tag_identifier: PlaceholderFormat,
    /// `%alonsotags_tag_scoreboard%`
    pub tag_scoreboard: PlaceholderFormat,
    /// `%alonsotags_tag_description%`
    pub tag_description: PlaceholderFormat,
    /// `%alonsotags_recognition_title%`
    pub recognition_title: PlaceholderFormat,
    /// `%alonsotags_recognition_title_chat%`
    pub recognition_title_chat: PlaceholderFormat,
    /// `%alonsotags_recognition_title_name_tag%`
    pub recognition_title_name_tag: PlaceholderFormat,
    /// `%alonsotags_recognition_title_scoreboard%`
    pub recognition_title_scoreboard: PlaceholderFormat,
}

impl Default for PlaceholdersMessages {
    fn default() -> Self {
        Self {
            tag: PlaceholderFormat::new("&7None", "{TAG}"),
            tag_chat: PlaceholderFormat::new("", "{TAG} "),
            tag_tab: PlaceholderFormat::new("", " {TAG}"),
            tag_identifier: PlaceholderFormat::new("None", "{TAG}"),
            tag_scoreboard: PlaceholderFormat::new("&7None", "{TAG}"),
            tag_description: PlaceholderFormat::new("&7Use &6/tags&7 to pick one!", "{DESCRIPTION}"),
            recognition_title: PlaceholderFormat::new("&7None", "{RECOGNITION-TITLE}"),
            recognition_title_chat: PlaceholderFormat::new("&7No title", "{RECOGNITION-TITLE}"),
            recognition_title_name_tag: PlaceholderFormat::new("", "{RECOGNITION-TITLE}"),
            recognition_title_scoreboard: PlaceholderFormat::new("&7None", "{RECOGNITION-TITLE}"),
        }
    }
}

/// Message templates from `config.yml -> Messages`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessagesConfig {
    /// No permission message.
    pub no_permission: String,
    /// Config reload confirmation.
    pub reloaded: String,
    /// Disabled world error.
    pub disabled_world: String,
    /// Offline/invalid player error.
    pub invalid_player: String,
    /// Purchase failure error.
    pub error_purchasing: String,
    /// Currency backend unavailable error.
    pub currency_not_available: String,
    /// No permission to open tags menu.
    pub tags_menu_no_permission: String,
    /// Dyeable badge lore line.
    pub dyeable: String,
    /// Admin help lines.
    pub help_admin: Vec<String>,
    /// User help lines.
    pub help_user: Vec<String>,
    /// Colors GUI title.
    pub colors_title: String,
    /// Tags GUI title (`{PAGE}`, `{MAX}`).
    pub tags_title: String,
    /// Already selected tag message.
    pub already_selected: String,
    /// Tag selected message (`{TAG}`).
    pub tag_selected: String,
    /// Tag cleared message.
    pub tag_cleared: String,
    /// No tag currently selected message.
    pub tag_not_selected: String,
    /// Tag purchased message (`{PRICE}`, `{TAG}`, `{TAG_NAME}`).
    pub tag_purchased: String,
    /// Preview no permission.
    pub preview_no_permission: String,
    /// Preview no permission for specific tag.
    pub preview_no_permission_for_tag: String,
    /// Preview title text.
    pub preview_title: String,
    /// Preview subtitle text.
    pub preview_subtitle: String,
    /// Preview chat lines.
    pub preview_chat: Vec<String>,
    /// Right-click-to-preview lore line.
    pub right_click_to_preview: String,
    /// Filter no permission message.
    pub filter_no_permission: String,
    /// Placeholder formats.
    pub placeholders: PlaceholdersMessages,
    /// Admin set tag message.
    pub set_target_tag: String,
    /// Admin clear tag message.
    pub set_target_clear: String,
    /// Admin clear when target has no tag.
    pub set_target_no_tag: String,
    /// Invalid tag id message.
    pub set_invalid_tag: String,
    /// Custom tag usage message.
    pub set_custom_usage: String,
    /// Admin custom tag usage message.
    pub set_custom_usage_admin: String,
    /// Custom tag disabled words error (`{WORDS}`).
    pub set_custom_disabled_words: String,
    /// Custom tag updated confirmation for target.
    pub set_custom_to_target: String,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            no_permission: "&cYou don't have permission to do this.".to_owned(),
            reloaded: "&aConfiguration, tags, and colors reloaded!".to_owned(),
            disabled_world: "&cYou cannot use this command in this world.".to_owned(),
            invalid_player: "&cPlayer is not online!".to_owned(),
            error_purchasing: "&cUnexpected error purchasing this tag.".to_owned(),
            currency_not_available: "&cEconomy system for this tag is not available.".to_owned(),
            tags_menu_no_permission: "&cYou don't have permission to access the tags menu!".to_owned(),
            dyeable: "&6Dyeable tag.".to_owned(),
            help_admin: vec![
                "&6/tags &f- &7Open tags GUI".to_owned(),
                "&6/tags list [page] &f- &7List available tags".to_owned(),
                "&6/tags set <tag_id> &f- &7Equip a tag".to_owned(),
                "&6/tags set <player> <tag_id> [color] &f- &7Set tag for player".to_owned(),
                "&6/tags clear [player] &f- &7Clear active tag".to_owned(),
                "&6/tags color [color_id] &f- &7Open colors GUI or set color".to_owned(),
                "&6/tags buy <tag_id> &f- &7Purchase a tag".to_owned(),
                "&6/tags give <player> <tag_id> &f- &7Grant a tag to player".to_owned(),
                "&6/tags customtag <tag> &f- &7Set a custom tag".to_owned(),
                "&6/tags info [tag_id] &f- &7Show tag details".to_owned(),
                "&6/tags reload &f- &7Reload configs".to_owned(),
                "&6/tags status &f- &7Show plugin status".to_owned(),
            ],
            help_user: vec![
                "&6/tags &f- &7Open tags GUI".to_owned(),
                "&6/tags list [page] &f- &7List available tags".to_owned(),
                "&6/tags set <tag_id> &f- &7Equip a tag".to_owned(),
                "&6/tags clear &f- &7Clear active tag".to_owned(),
                "&6/tags color [color_id] &f- &7Choose tag color".to_owned(),
                "&6/tags buy <tag_id> &f- &7Purchase a tag".to_owned(),
                "&6/tags info [tag_id] &f- &7Show tag info".to_owned(),
            ],
            colors_title: "&8Select a color".to_owned(),
            tags_title: "&8Available tags ({PAGE}/{MAX})".to_owned(),
            already_selected: "&aYou already have this tag enabled!".to_owned(),
            tag_selected: "&aYou selected {TAG}&a tag!".to_owned(),
            tag_cleared: "&cYou cleared your current tag.".to_owned(),
            tag_not_selected: "&cYou don't have any tag selected.".to_owned(),
            tag_purchased: "&aYou successfully purchased tag &7{TAG_NAME}&a!".to_owned(),
            preview_no_permission: "&cYou don't have permission to preview tags.".to_owned(),
            preview_no_permission_for_tag: "&cYou don't have permission to preview this tag.".to_owned(),
            preview_title: "&6&lPreview".to_owned(),
            preview_subtitle: "{TAG} {PLAYER}".to_owned(),
            preview_chat: vec![
                "&c&lTag preview:".to_owned(),
                "&f{TAG} {PLAYER}&f: &7Hello this is a preview!".to_owned(),
            ],
            right_click_to_preview: "&eRight-click to preview.".to_owned(),
            filter_no_permission: "&cYou cannot filter by unlocked tags.".to_owned(),
            placeholders: PlaceholdersMessages::default(),
            set_target_tag: "&6Successfully set tag to player {PLAYER}!".to_owned(),
            set_target_clear: "&6Successfully cleared tag from {PLAYER}!".to_owned(),
            set_target_no_tag: "&cTarget {PLAYER} doesn't have a tag selected!".to_owned(),
            set_invalid_tag: "&cTag is not valid!".to_owned(),
            set_custom_usage: "&cUsage: /alonsotags customtag <tag>".to_owned(),
            set_custom_usage_admin: "&cUsage: /alonsotags setcustomtag <player> <tag>".to_owned(),
            set_custom_disabled_words: "&cYou cannot use some words here: &b{WORDS}".to_owned(),
            set_custom_to_target: "&aYour tag has been updated!".to_owned(),
        }
    }
}

/// Permissions section from `config.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionsConfig {
    /// Admin permission node.
    pub admin: String,
    /// Preview permission (`"none"` = everyone).
    pub preview: String,
    /// Filter permission (`"none"` = everyone).
    pub filter: String,
    /// Tags menu permission (`"none"` = everyone).
    pub tags_menu: String,
    /// Forced filter bypass permission.
    pub forced_filter_bypass: String,
    /// Custom tag creation permission.
    pub custom_tag: String,
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        Self {
            admin: "alonsotags.admin".to_owned(),
            preview: "none".to_owned(),
            filter: "none".to_owned(),
            tags_menu: "none".to_owned(),
            forced_filter_bypass: "alonsotags.forced-mode.bypass".to_owned(),
            custom_tag: "alonsotags.custom-tag".to_owned(),
        }
    }
}

/// Locked tag icon & obfuscation settings from `Items.Locked-tag-icon`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockedTagIconConfig {
    /// Whether locked tags use the override icon.
    pub enabled: bool,
    /// Material (`CUSTOM_HEAD` or vanilla material).
    pub material: String,
    /// Custom model data.
    pub custom_model_data: i32,
    /// Base64 skin texture.
    pub texture: String,
    /// Whether to obfuscate displayname/tag for locked tags.
    pub obfuscate_enabled: bool,
    /// Obfuscation prefix for displayname.
    pub obfuscate_displayname: String,
    /// Obfuscation prefix for tag preview in lore.
    pub obfuscate_tag_lore: String,
}

impl Default for LockedTagIconConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            material: "BARRIER".to_owned(),
            custom_model_data: 0,
            texture: String::new(),
            obfuscate_enabled: false,
            obfuscate_displayname: "&4&k&l".to_owned(),
            obfuscate_tag_lore: "&4&k&l".to_owned(),
        }
    }
}

/// GUI navigation & decoration item specs from `config.yml -> Items`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuiItemsConfig {
    /// Slot for player head item (-1 disables).
    pub player_slot: i32,
    /// Player head item when a tag is active.
    pub player_active: GuiItemSpec,
    /// Player head item when no tag is active.
    pub player_inactive: GuiItemSpec,
    /// Previous page arrow slot & spec.
    pub prev_page_slot: i32,
    /// Previous page item.
    pub prev_page: GuiItemSpec,
    /// Next page arrow slot & spec.
    pub next_page_slot: i32,
    /// Next page item.
    pub next_page: GuiItemSpec,
    /// Close button slot in Tags GUI (-1 disables).
    pub close_slot: i32,
    /// Close button item in Tags GUI.
    pub close: GuiItemSpec,
    /// Close button slot in Colors GUI (-1 disables).
    pub close_colors_slot: i32,
    /// Close button item in Colors GUI.
    pub close_colors: GuiItemSpec,
    /// Back-to-tags slot in Colors GUI (-1 disables).
    pub back_to_tags_slot: i32,
    /// Back-to-tags item in Colors GUI.
    pub back_to_tags: GuiItemSpec,
    /// Filter toggle slot in Tags GUI (-1 disables).
    pub filter_slot: i32,
    /// Filter icon when displaying all tags.
    pub filter_all: GuiItemSpec,
    /// Filter icon when displaying unlocked tags.
    pub filter_unlocked: GuiItemSpec,
    /// Optional locked tag override icon.
    pub locked_tag_icon: LockedTagIconConfig,
}

impl Default for GuiItemsConfig {
    fn default() -> Self {
        Self {
            player_slot: 49,
            player_active: GuiItemSpec {
                material: "PLAYER".to_owned(),
                displayname: "&a{PLAYER}".to_owned(),
                lore: vec![
                    "&7Current tag: &f{TAG}".to_owned(),
                    " ".to_owned(),
                    "&eClick to clear your current tag.".to_owned(),
                ],
                ..GuiItemSpec::default()
            },
            player_inactive: GuiItemSpec {
                material: "PLAYER".to_owned(),
                displayname: "&c{PLAYER}".to_owned(),
                lore: vec!["&7Current tag: &cNot selected".to_owned()],
                ..GuiItemSpec::default()
            },
            prev_page_slot: 45,
            prev_page: GuiItemSpec {
                material: "ARROW".to_owned(),
                displayname: "&aPrevious page".to_owned(),
                lore: vec!["&7Move to previous page.".to_owned()],
                ..GuiItemSpec::default()
            },
            next_page_slot: 53,
            next_page: GuiItemSpec {
                material: "ARROW".to_owned(),
                displayname: "&aNext page".to_owned(),
                lore: vec!["&7Move to next page.".to_owned()],
                ..GuiItemSpec::default()
            },
            close_slot: 48,
            close: GuiItemSpec {
                material: "BARRIER".to_owned(),
                displayname: "&cClose GUI".to_owned(),
                ..GuiItemSpec::default()
            },
            close_colors_slot: 44,
            close_colors: GuiItemSpec {
                material: "BARRIER".to_owned(),
                displayname: "&cClose GUI".to_owned(),
                ..GuiItemSpec::default()
            },
            back_to_tags_slot: 36,
            back_to_tags: GuiItemSpec {
                material: "ARROW".to_owned(),
                displayname: "&9Back to tags".to_owned(),
                ..GuiItemSpec::default()
            },
            filter_slot: 50,
            filter_all: GuiItemSpec {
                material: "HOPPER".to_owned(),
                displayname: "&aAll tags".to_owned(),
                lore: vec!["&7Click to cycle filter.".to_owned()],
                ..GuiItemSpec::default()
            },
            filter_unlocked: GuiItemSpec {
                material: "ENDER_EYE".to_owned(),
                displayname: "&9Unlocked tags".to_owned(),
                lore: vec!["&7Click to cycle filter.".to_owned()],
                ..GuiItemSpec::default()
            },
            locked_tag_icon: LockedTagIconConfig::default(),
        }
    }
}

/// Filler glass pane configuration for GUI borders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FillSlotsConfig {
    /// Whether filler panes are enabled.
    pub enabled: bool,
    /// Stained glass pane color prefix (e.g. `"BLACK"`).
    pub color: String,
    /// Explicit slot indices (empty means fill all unoccupied slots).
    pub slots: Vec<u32>,
    /// Custom model data.
    pub custom_model_data: i32,
    /// Unbreakable flag.
    pub unbreakable: bool,
}

impl Default for FillSlotsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            color: "BLACK".to_owned(),
            slots: vec![
                0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 17, 18, 26, 27, 35, 36, 44, 45, 46, 47, 48, 49, 50,
                51, 52, 53,
            ],
            custom_model_data: 0,
            unbreakable: false,
        }
    }
}

/// Close-on-action GUI behavior flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseOnActionConfig {
    /// Close Tags GUI on tag select.
    pub select: bool,
    /// Close Tags GUI on tag clear.
    pub clear: bool,
    /// Close Colors GUI on color select.
    pub select_color: bool,
    /// Close Tags GUI on tag preview.
    pub preview_tag: bool,
    /// Close Colors GUI on color preview.
    pub preview_color: bool,
}

impl Default for CloseOnActionConfig {
    fn default() -> Self {
        Self {
            select: false,
            clear: false,
            select_color: true,
            preview_tag: false,
            preview_color: false,
        }
    }
}

/// Preview behavior settings from `Options.Premium.Color.Preview`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewConfig {
    /// Whether right-click preview is enabled.
    pub enabled: bool,
    /// Send title/subtitle preview.
    pub title: bool,
    /// Send chat preview lines.
    pub chat: bool,
    /// Allow previewing locked tags.
    pub ignore_permission: bool,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            title: true,
            chat: true,
            ignore_permission: false,
        }
    }
}

/// Custom tag validation rules from `Options.Premium.Custom-tag`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomTagConfig {
    /// Pairs of `(token, replacement)` expanded in custom tags.
    pub allowed_replacements: Vec<(String, String)>,
    /// Disallowed substrings blocked in custom tags.
    pub disabled_words: Vec<String>,
}

impl Default for CustomTagConfig {
    fn default() -> Self {
        Self {
            allowed_replacements: vec![("{{PREFIX}}".to_owned(), "%luckperms_prefix%".to_owned())],
            disabled_words: vec!["%player_name%".to_owned(), "%".to_owned()],
        }
    }
}

/// Sounds configuration for Tags and Colors GUIs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SoundsConfig {
    /// Tags GUI sounds keyed by lowercase key (`previous-page`, `selected`, etc.).
    pub tags_menu: HashMap<String, String>,
    /// Colors GUI sounds keyed by lowercase key.
    pub colors_menu: HashMap<String, String>,
}

/// Database settings from `config.yml -> Database`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatabaseConfig {
    /// Backend type (`SQLite`).
    pub db_type: String,
    /// Table name (`alonsotags`).
    pub table: String,
    /// File stem (`database-alonsotags` -> `database-alonsotags.db`).
    pub file: String,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            db_type: "SQLite".to_owned(),
            table: "alonsotags".to_owned(),
            file: "database-alonsotags".to_owned(),
        }
    }
}

/// Parsed `books/defaultbook.txt` metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BookTemplate {
    /// Raw command/template line.
    pub raw_line: String,
    /// Extracted title if present.
    pub title: String,
    /// Extracted author if present.
    pub author: String,
}

/// Root configuration loaded from `config.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginConfig {
    /// All localized message strings and placeholder formats.
    pub messages: MessagesConfig,
    /// Top-level permission nodes.
    pub permissions: PermissionsConfig,
    /// GUI item specs.
    pub items: GuiItemsConfig,
    /// Primary command label.
    pub main_command: String,
    /// Command aliases.
    pub aliases: Vec<String>,
    /// Close-on-action flags.
    pub close_on_action: CloseOnActionConfig,
    /// Whether to parse nested placeholders in tag output.
    pub parse_output: bool,
    /// Whether to parse nested placeholders in recognition title output.
    pub parse_recognition_output: bool,
    /// Whether close button is enabled.
    pub show_close_item: bool,
    /// Tags GUI border filler.
    pub fill_tags: FillSlotsConfig,
    /// Colors GUI border filler.
    pub fill_colors: FillSlotsConfig,
    /// Allowed worlds list (empty = all worlds allowed).
    pub allowed_worlds: Vec<String>,
    /// Number of rows in Tags GUI (1..=6).
    pub tags_rows: u32,
    /// Content slot indices in Tags GUI.
    pub tags_slots: Vec<u32>,
    /// Number of rows in Colors GUI (1..=6).
    pub colors_rows: u32,
    /// Tag preview settings.
    pub preview: PreviewConfig,
    /// Sounds map.
    pub sounds: SoundsConfig,
    /// Force filter mode enabled.
    pub force_filter_enabled: bool,
    /// Forced filter mode (`ALL` or `UNLOCKED`).
    pub force_filter_mode: String,
    /// Custom tag rules.
    pub custom_tag: CustomTagConfig,
    /// Auto-save interval in minutes.
    pub auto_save_minutes: u64,
    /// SQLite database settings.
    pub database: DatabaseConfig,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            messages: MessagesConfig::default(),
            permissions: PermissionsConfig::default(),
            items: GuiItemsConfig::default(),
            main_command: "alonsotags".to_owned(),
            aliases: vec![
                "alonsotag".to_owned(),
                "atags".to_owned(),
                "tags".to_owned(),
                "atag".to_owned(),
                "tag".to_owned(),
            ],
            close_on_action: CloseOnActionConfig::default(),
            parse_output: false,
            parse_recognition_output: false,
            show_close_item: true,
            fill_tags: FillSlotsConfig::default(),
            fill_colors: FillSlotsConfig {
                slots: Vec::new(),
                ..FillSlotsConfig::default()
            },
            allowed_worlds: Vec::new(),
            tags_rows: 6,
            tags_slots: vec![
                10, 11, 12, 13, 14, 15, 16, 19, 20, 21, 22, 23, 24, 25, 28, 29, 30, 31, 32, 33, 34,
                37, 38, 39, 40, 41, 42, 43,
            ],
            colors_rows: 5,
            preview: PreviewConfig::default(),
            sounds: SoundsConfig::default(),
            force_filter_enabled: false,
            force_filter_mode: "UNLOCKED".to_owned(),
            custom_tag: CustomTagConfig::default(),
            auto_save_minutes: 15,
            database: DatabaseConfig::default(),
        }
    }
}

/// Complete loaded bundle from `AlonsoTags/` (or `chattags/`).
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Resolved directory from which configs and SQLite DB are loaded.
    pub config_dir: PathBuf,
    /// Full path to `database-alonsotags.db`.
    pub db_path: PathBuf,
    /// Parsed `config.yml`.
    pub config: PluginConfig,
    /// Ordered list of active tags from `tags.yml`.
    pub tags: Vec<TagDef>,
    /// Case-insensitive lookup (`lowercase_id -> index in tags`).
    pub tag_index: HashMap<String, usize>,
    /// Catalog of tags parsed from `new_tags.yml`.
    pub new_tags: Vec<TagDef>,
    /// Ordered list of dye colors from `colors.yml`.
    pub colors: Vec<ColorDef>,
    /// Case-insensitive lookup (`lowercase_id -> index in colors`).
    pub color_index: HashMap<String, usize>,
    /// Parsed `books/defaultbook.txt` if present.
    pub default_book: Option<BookTemplate>,
    /// Non-fatal warnings encountered while loading.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Resolves sibling `../AlonsoTags` if present, otherwise returns `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("AlonsoTags");
            if sibling.join("tags.yml").is_file()
                || sibling.join("config.yml").is_file()
                || sibling.join("database-alonsotags.db").is_file()
            {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml`, `tags.yml`, `new_tags.yml`, `colors.yml`, and `books/defaultbook.txt`.
    pub fn load_from_dir(dir: &Path) -> ChatTagsResult<Self> {
        let mut warnings = Vec::new();

        let config = match load_optional_yaml(&dir.join("config.yml"), &mut warnings) {
            Some(val) => parse_plugin_config(&val),
            None => PluginConfig::default(),
        };

        let mut tags = match load_optional_yaml(&dir.join("tags.yml"), &mut warnings) {
            Some(val) => parse_tags_yaml(&val),
            None => Vec::new(),
        };

        let new_tags = match load_optional_yaml(&dir.join("new_tags.yml"), &mut warnings) {
            Some(val) => parse_tags_yaml(&val),
            None => Vec::new(),
        };

        // If `tags.yml` did not exist at all, populate active tags from `new_tags.yml`.
        if tags.is_empty() && !new_tags.is_empty() && !dir.join("tags.yml").is_file() {
            tags = new_tags.clone();
        }

        let colors = match load_optional_yaml(&dir.join("colors.yml"), &mut warnings) {
            Some(val) => parse_colors_yaml(&val),
            None => default_colors(),
        };

        let default_book = parse_book_file(&dir.join("books").join("defaultbook.txt"));

        let mut tag_index = HashMap::with_capacity(tags.len());
        for (i, t) in tags.iter().enumerate() {
            tag_index.insert(t.id.to_ascii_lowercase(), i);
        }

        let mut color_index = HashMap::with_capacity(colors.len());
        for (i, c) in colors.iter().enumerate() {
            color_index.insert(c.id.to_ascii_lowercase(), i);
        }

        let db_file = if config.database.file.ends_with(".db") {
            config.database.file.clone()
        } else {
            format!("{}.db", config.database.file)
        };
        let db_path = dir.join(db_file);

        Ok(Self {
            config_dir: dir.to_path_buf(),
            db_path,
            config,
            tags,
            tag_index,
            new_tags,
            colors,
            color_index,
            default_book,
            warnings,
        })
    }

    /// Looks up a tag by ID (case-insensitive).
    #[must_use]
    pub fn get_tag(&self, id: &str) -> Option<&TagDef> {
        self.tag_index
            .get(&id.trim().to_ascii_lowercase())
            .and_then(|&i| self.tags.get(i))
    }

    /// Looks up a color by ID (case-insensitive).
    #[must_use]
    pub fn get_color(&self, id: &str) -> Option<&ColorDef> {
        self.color_index
            .get(&id.trim().to_ascii_lowercase())
            .and_then(|&i| self.colors.get(i))
    }

    /// Resolves effective color prefix for a `(tag, selected_color)` pair.
    #[must_use]
    pub fn resolve_color_code(&self, tag: &TagDef, selected_color: &str) -> String {
        if !tag.dyeable {
            return tag.default_color.clone();
        }
        let sel = selected_color.trim();
        if sel.is_empty()
            || sel.eq_ignore_ascii_case("default")
            || sel.eq_ignore_ascii_case("none")
        {
            return tag.default_color.clone();
        }
        if let Some(c) = self.get_color(sel) {
            if c.color.trim().is_empty() || c.color.trim().eq_ignore_ascii_case("none") {
                return tag.default_color.clone();
            }
            return c.color.clone();
        }
        // Allow admin direct color codes like `&c` or `#ff00aa`.
        if sel.starts_with('&') || sel.starts_with('#') || sel.starts_with('§') {
            return sel.to_owned();
        }
        tag.default_color.clone()
    }

    /// Collects all unique permission nodes across `config.yml`, `tags.yml`, `new_tags.yml`,
    /// and `colors.yml`.
    #[must_use]
    pub fn all_dynamic_permissions(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut push = |node: &str| {
            let trimmed = node.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case("none")
                && seen.insert(trimmed.to_ascii_lowercase())
            {
                out.push(trimmed.to_owned());
            }
        };

        push(&self.config.permissions.admin);
        push(&self.config.permissions.preview);
        push(&self.config.permissions.filter);
        push(&self.config.permissions.tags_menu);
        push(&self.config.permissions.forced_filter_bypass);
        push(&self.config.permissions.custom_tag);

        for t in self.tags.iter().chain(self.new_tags.iter()) {
            for node in t.all_permission_nodes() {
                push(&node);
            }
        }
        for c in &self.colors {
            for node in c.all_permission_nodes() {
                push(&node);
            }
        }
        out
    }

    /// Checks whether a world name is allowed according to `Options.Allowed-worlds`.
    #[must_use]
    pub fn is_world_allowed(&self, world_name: &str) -> bool {
        if self.config.allowed_worlds.is_empty() || world_name.is_empty() {
            return true;
        }
        self.config
            .allowed_worlds
            .iter()
            .any(|w| w.eq_ignore_ascii_case(world_name))
    }
}

fn load_optional_yaml(path: &Path, warnings: &mut Vec<String>) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    match std::fs::read_to_string(path) {
        Ok(raw) => match serde_yaml::from_str::<Value>(&raw) {
            Ok(v) => Some(v),
            Err(e) => {
                warnings.push(format!("failed to parse {}: {e}", path.display()));
                None
            }
        },
        Err(e) => {
            warnings.push(format!("failed to read {}: {e}", path.display()));
            None
        }
    }
}

/// Parses `tags.yml` or `new_tags.yml` into an ordered [`Vec<TagDef>`].
#[must_use]
pub fn parse_tags_yaml(root: &Value) -> Vec<TagDef> {
    let Some(tags_map) = get_map(root, "Tags") else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(tags_map.len());
    for (k, v) in tags_map {
        let Some(id) = k.as_str() else {
            continue;
        };
        let raw_material = get_str(v, "Material").unwrap_or("NAME_TAG").trim().to_owned();
        let resolved_material = if raw_material.eq_ignore_ascii_case("RANDOM") {
            pick_random_material(id)
        } else {
            raw_material.clone()
        };

        let cost_val = get_val(v, "Cost");
        let cost = TagCost {
            kind: CostType::parse(
                cost_val
                    .and_then(|c| get_str(c, "Type"))
                    .unwrap_or("VAULT"),
            ),
            material: cost_val
                .and_then(|c| get_str(c, "Material"))
                .unwrap_or("DIAMOND")
                .to_owned(),
            balance_placeholder: cost_val
                .and_then(|c| get_str(c, "Balance-placeholder"))
                .unwrap_or("")
                .to_owned(),
            command_to_remove: cost_val
                .and_then(|c| get_str(c, "Command-to-remove"))
                .unwrap_or("")
                .to_owned(),
            command_to_add: cost_val
                .and_then(|c| get_str(c, "Command-to-add"))
                .unwrap_or("")
                .to_owned(),
        };

        let lore_val = get_val(v, "Lore");
        let lore = TagLore {
            locked: lore_val
                .map(|l| get_str_list(l, "Locked"))
                .unwrap_or_default(),
            unlocked: lore_val
                .map(|l| get_str_list(l, "Unlocked"))
                .unwrap_or_default(),
            selected: lore_val
                .map(|l| get_str_list(l, "Selected"))
                .unwrap_or_default(),
        };

        let sel_val = get_val(v, "Select-commands");
        let select_commands = SelectCommands {
            pre: sel_val.map(|s| get_str_list(s, "Pre")).unwrap_or_default(),
            post: sel_val.map(|s| get_str_list(s, "Post")).unwrap_or_default(),
        };

        let price = get_f64(v, "Price").unwrap_or(0.0).max(0.0);

        out.push(TagDef {
            id: id.to_owned(),
            material: raw_material,
            resolved_material,
            custom_model_data: get_i64(v, "Custom-model-data").unwrap_or(0) as i32,
            texture: get_str(v, "Texture").unwrap_or("").trim().to_owned(),
            pattern: get_str(v, "Pattern").unwrap_or("").trim().to_owned(),
            dyeable: get_bool(v, "Dyeable").unwrap_or(false),
            default_color: get_str(v, "Default-color").unwrap_or("&f").to_owned(),
            hide_flags: get_bool(v, "Hide-flags").unwrap_or(true),
            tag: get_str(v, "Tag").unwrap_or("").to_owned(),
            displayname: get_str(v, "Displayname")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("&7{id}")),
            recognition_title: get_str(v, "Recognition-title").unwrap_or("").to_owned(),
            permission: get_str(v, "Permission").unwrap_or("none").trim().to_owned(),
            permission_type: PermissionMode::parse(get_str(v, "Permission-type")),
            permissions: get_str_list(v, "Permissions"),
            price,
            cost,
            unbreakable: get_bool(v, "Unbreakable").unwrap_or(false),
            description: get_str_list(v, "Description"),
            lore,
            no_permission_message: get_str(v, "No-permission-message")
                .unwrap_or("&cYou don't have permission to use this tag!")
                .to_owned(),
            not_enough_money_message: get_str(v, "Not-enough-money-message")
                .unwrap_or("&cYou don't have enough money to purchase this tag!")
                .to_owned(),
            purchase_commands: get_str_list(v, "Purchase-commands"),
            select_commands,
        });
    }
    out
}

/// Parses `colors.yml` into an ordered [`Vec<ColorDef>`].
#[must_use]
pub fn parse_colors_yaml(root: &Value) -> Vec<ColorDef> {
    let Some(colors_map) = get_map(root, "Colors") else {
        return default_colors();
    };
    let mut out = Vec::with_capacity(colors_map.len());
    for (k, v) in colors_map {
        let Some(id) = k.as_str() else {
            continue;
        };
        let items_val = get_val(v, "Items");
        let locked_item = items_val
            .and_then(|i| get_val(i, "Locked"))
            .map(parse_gui_item)
            .unwrap_or_else(|| GuiItemSpec {
                material: "GRAY_DYE".to_owned(),
                displayname: format!("&c{id}"),
                ..GuiItemSpec::default()
            });
        let unlocked_item = items_val
            .and_then(|i| get_val(i, "Unlocked"))
            .map(parse_gui_item)
            .unwrap_or_else(|| GuiItemSpec {
                material: "LIME_DYE".to_owned(),
                displayname: format!("&a{id}"),
                ..GuiItemSpec::default()
            });

        out.push(ColorDef {
            id: id.to_owned(),
            enabled: get_bool(v, "Enabled").unwrap_or(true),
            slot: get_i64(v, "Slot").unwrap_or(0).clamp(0, 53) as u32,
            name: get_str(v, "Name")
                .map(str::to_owned)
                .unwrap_or_else(|| id.to_owned()),
            permission: get_str(v, "Permission").unwrap_or("none").trim().to_owned(),
            permission_type: PermissionMode::parse(get_str(v, "Permission-type")),
            permissions: get_str_list(v, "Permissions"),
            color: get_str(v, "Color").unwrap_or("none").trim().to_owned(),
            no_permission_message: get_str(v, "No-permission-message")
                .unwrap_or("&cYou don't have permission to use this color.")
                .to_owned(),
            locked_item,
            unlocked_item,
        });
    }
    out
}

/// Parses `config.yml` into [`PluginConfig`], falling back to defaults for omitted keys.
#[must_use]
pub fn parse_plugin_config(root: &Value) -> PluginConfig {
    let mut cfg = PluginConfig::default();

    if let Some(msgs) = get_val(root, "Messages") {
        let m = &mut cfg.messages;
        assign_str(msgs, "No-permission", &mut m.no_permission);
        assign_str(msgs, "Reloaded", &mut m.reloaded);
        assign_str(msgs, "Disabled-world", &mut m.disabled_world);
        assign_str(msgs, "Invalid-player", &mut m.invalid_player);
        assign_str(msgs, "Error-purchasing", &mut m.error_purchasing);
        assign_str(msgs, "Currency-not-available", &mut m.currency_not_available);
        assign_str(msgs, "Tags-menu-no-permission", &mut m.tags_menu_no_permission);
        assign_str(msgs, "Dyeable", &mut m.dyeable);

        if let Some(help) = get_val(msgs, "Help") {
            let admin = get_str_list(help, "Admin");
            if !admin.is_empty() {
                m.help_admin = admin;
            }
            let user = get_str_list(help, "User");
            if !user.is_empty() {
                m.help_user = user;
            }
        }
        if let Some(colors) = get_val(msgs, "Colors") {
            assign_str(colors, "Title", &mut m.colors_title);
        }
        if let Some(tags) = get_val(msgs, "Tags") {
            assign_str(tags, "Title", &mut m.tags_title);
            assign_str(tags, "Already-selected", &mut m.already_selected);
            assign_str(tags, "Tag-selected", &mut m.tag_selected);
            assign_str(tags, "Tag-cleared", &mut m.tag_cleared);
            assign_str(tags, "Tag-not-selected", &mut m.tag_not_selected);
            assign_str(tags, "Tag-purchased", &mut m.tag_purchased);
        }
        if let Some(prev) = get_val(msgs, "Preview") {
            assign_str(prev, "No-permission", &mut m.preview_no_permission);
            assign_str(
                prev,
                "No-permission-for-tag",
                &mut m.preview_no_permission_for_tag,
            );
            assign_str(prev, "Title", &mut m.preview_title);
            assign_str(prev, "Subtitle", &mut m.preview_subtitle);
            let chat = get_str_list(prev, "Chat");
            if !chat.is_empty() {
                m.preview_chat = chat;
            }
            assign_str(prev, "Right-click-to-preview", &mut m.right_click_to_preview);
        }
        if let Some(flt) = get_val(msgs, "Filter") {
            assign_str(flt, "No-permission", &mut m.filter_no_permission);
        }
        if let Some(ph) = get_val(msgs, "Placeholders") {
            parse_placeholder_fmt(ph, "Tag", &mut m.placeholders.tag);
            parse_placeholder_fmt(ph, "Tag-chat", &mut m.placeholders.tag_chat);
            parse_placeholder_fmt(ph, "Tag-tab", &mut m.placeholders.tag_tab);
            parse_placeholder_fmt(ph, "Tag-identifier", &mut m.placeholders.tag_identifier);
            parse_placeholder_fmt(ph, "Tag-scoreboard", &mut m.placeholders.tag_scoreboard);
            parse_placeholder_fmt(ph, "Tag-description", &mut m.placeholders.tag_description);
            parse_placeholder_fmt(ph, "Recognition-title", &mut m.placeholders.recognition_title);
            parse_placeholder_fmt(
                ph,
                "Recognition-title-chat",
                &mut m.placeholders.recognition_title_chat,
            );
            parse_placeholder_fmt(
                ph,
                "Recognition-title-name-tag",
                &mut m.placeholders.recognition_title_name_tag,
            );
            parse_placeholder_fmt(
                ph,
                "Recognition-title-scoreboard",
                &mut m.placeholders.recognition_title_scoreboard,
            );
        }
        if let Some(set) = get_val(msgs, "Set") {
            assign_str(set, "Target-set-tag", &mut m.set_target_tag);
            assign_str(set, "Target-clear-tag", &mut m.set_target_clear);
            assign_str(set, "Target-no-tag-selected", &mut m.set_target_no_tag);
            assign_str(set, "Invalid-tag", &mut m.set_invalid_tag);
        }
        if let Some(set_c) = get_val(msgs, "Set-custom") {
            assign_str(set_c, "Usage", &mut m.set_custom_usage);
            assign_str(set_c, "Usage-admin", &mut m.set_custom_usage_admin);
            assign_str(set_c, "Disabled-words", &mut m.set_custom_disabled_words);
            assign_str(set_c, "To-target", &mut m.set_custom_to_target);
        }
    }

    if let Some(perms) = get_val(root, "Permissions") {
        assign_str(perms, "Admin", &mut cfg.permissions.admin);
        assign_str(perms, "Preview", &mut cfg.permissions.preview);
        assign_str(perms, "Filter", &mut cfg.permissions.filter);
        assign_str(perms, "Tags-menu", &mut cfg.permissions.tags_menu);
        assign_str(
            perms,
            "Forced-filter-bypass",
            &mut cfg.permissions.forced_filter_bypass,
        );
        assign_str(perms, "Custom-tag", &mut cfg.permissions.custom_tag);
    }

    if let Some(items) = get_val(root, "Items") {
        if let Some(p) = get_val(items, "Player") {
            if let Some(slot) = get_i64(p, "Slot") {
                cfg.items.player_slot = slot as i32;
            }
            if let Some(act) = get_val(p, "Active") {
                cfg.items.player_active = parse_gui_item(act);
            }
            if let Some(inact) = get_val(p, "Inactive") {
                cfg.items.player_inactive = parse_gui_item(inact);
            }
        }
        if let Some(prev) = get_val(items, "Previous-page") {
            if let Some(slot) = get_i64(prev, "Slot") {
                cfg.items.prev_page_slot = slot as i32;
            }
            cfg.items.prev_page = parse_gui_item(prev);
        }
        if let Some(next) = get_val(items, "Next-page") {
            if let Some(slot) = get_i64(next, "Slot") {
                cfg.items.next_page_slot = slot as i32;
            }
            cfg.items.next_page = parse_gui_item(next);
        }
        if let Some(close) = get_val(items, "Close") {
            if let Some(slot) = get_i64(close, "Slot") {
                cfg.items.close_slot = slot as i32;
            }
            cfg.items.close = parse_gui_item(close);
        }
        if let Some(close_c) = get_val(items, "Close-colors") {
            if let Some(slot) = get_i64(close_c, "Slot") {
                cfg.items.close_colors_slot = slot as i32;
            }
            cfg.items.close_colors = parse_gui_item(close_c);
        }
        if let Some(back) = get_val(items, "Back-to-tags") {
            if let Some(slot) = get_i64(back, "Slot") {
                cfg.items.back_to_tags_slot = slot as i32;
            }
            cfg.items.back_to_tags = parse_gui_item(back);
        }
        if let Some(flt) = get_val(items, "Filter") {
            if let Some(slot) = get_i64(flt, "Slot") {
                cfg.items.filter_slot = slot as i32;
            }
            if let Some(all) = get_val(flt, "All-tags") {
                cfg.items.filter_all = parse_gui_item(all);
            }
            if let Some(unl) = get_val(flt, "Unlocked-tags") {
                cfg.items.filter_unlocked = parse_gui_item(unl);
            }
        }
        if let Some(locked) = get_val(items, "Locked-tag-icon") {
            let l = &mut cfg.items.locked_tag_icon;
            if let Some(en) = get_bool(locked, "Enabled") {
                l.enabled = en;
            }
            assign_str(locked, "Material", &mut l.material);
            if let Some(cmd) = get_i64(locked, "Custom-model-data") {
                l.custom_model_data = cmd as i32;
            }
            assign_str(locked, "Texture", &mut l.texture);
            if let Some(obf) = get_val(locked, "Obfuscate") {
                if let Some(en) = get_bool(obf, "Enabled") {
                    l.obfuscate_enabled = en;
                }
                assign_str(obf, "Color-displayname", &mut l.obfuscate_displayname);
                assign_str(obf, "Color-tag-lore", &mut l.obfuscate_tag_lore);
            }
        }
    }

    if let Some(opts) = get_val(root, "Options") {
        assign_str(opts, "Main-command", &mut cfg.main_command);
        let aliases = get_str_list(opts, "Aliases");
        if !aliases.is_empty() {
            cfg.aliases = aliases;
        }
        if let Some(coa) = get_val(opts, "Close-on-action") {
            if let Some(b) = get_bool(coa, "Select") {
                cfg.close_on_action.select = b;
            }
            if let Some(b) = get_bool(coa, "Clear") {
                cfg.close_on_action.clear = b;
            }
            if let Some(b) = get_bool(coa, "Select-color") {
                cfg.close_on_action.select_color = b;
            }
            if let Some(b) = get_bool(coa, "Preview-tag") {
                cfg.close_on_action.preview_tag = b;
            }
            if let Some(b) = get_bool(coa, "Preview-color") {
                cfg.close_on_action.preview_color = b;
            }
        }
        if let Some(tag_opts) = get_val(opts, "Tag") {
            if let Some(b) = get_bool(tag_opts, "Parse-output") {
                cfg.parse_output = b;
            }
            if let Some(b) = get_bool(tag_opts, "Parse-recognition-output") {
                cfg.parse_recognition_output = b;
            }
        }
        if let Some(item_opts) = get_val(opts, "Items")
            && let Some(b) = get_bool(item_opts, "Close")
        {
            cfg.show_close_item = b;
        }
        if let Some(fill) = get_val(opts, "Fill-empty-slots") {
            parse_fill_slots(fill, &mut cfg.fill_tags);
        }
        if let Some(fill_c) = get_val(opts, "Fill-colors-empty-slots") {
            parse_fill_slots(fill_c, &mut cfg.fill_colors);
        }
        if get_val(opts, "Allowed-worlds").is_some() {
            cfg.allowed_worlds = get_str_list(opts, "Allowed-worlds");
        }
        if let Some(prem) = get_val(opts, "Premium") {
            if let Some(t) = get_val(prem, "Tags") {
                if let Some(r) = get_i64(t, "Rows") {
                    cfg.tags_rows = r.clamp(1, 6) as u32;
                }
                if let Some(s) = get_str(t, "Slots") {
                    let parsed = parse_slot_list(s);
                    if !parsed.is_empty() {
                        cfg.tags_slots = parsed;
                    }
                }
            }
            if let Some(c) = get_val(prem, "Color") {
                if let Some(r) = get_i64(c, "Rows") {
                    cfg.colors_rows = r.clamp(1, 6) as u32;
                }
                if let Some(prev) = get_val(c, "Preview") {
                    if let Some(b) = get_bool(prev, "Enabled") {
                        cfg.preview.enabled = b;
                    }
                    if let Some(b) = get_bool(prev, "Title") {
                        cfg.preview.title = b;
                    }
                    if let Some(b) = get_bool(prev, "Chat") {
                        cfg.preview.chat = b;
                    }
                    if let Some(b) = get_bool(prev, "Ignore-permission") {
                        cfg.preview.ignore_permission = b;
                    }
                }
            }
            if let Some(sounds) = get_val(prem, "Sounds") {
                if let Some(tm) = get_map(sounds, "Tags-menu") {
                    for (k, v) in tm {
                        if let (Some(ks), Some(vs)) = (k.as_str(), v.as_str()) {
                            cfg.sounds
                                .tags_menu
                                .insert(ks.to_ascii_lowercase(), vs.to_owned());
                        }
                    }
                }
                if let Some(cm) = get_map(sounds, "Colors-menu") {
                    for (k, v) in cm {
                        if let (Some(ks), Some(vs)) = (k.as_str(), v.as_str()) {
                            cfg.sounds
                                .colors_menu
                                .insert(ks.to_ascii_lowercase(), vs.to_owned());
                        }
                    }
                }
            }
            if let Some(flt) = get_val(prem, "Filter")
                && let Some(fm) = get_val(flt, "Force-mode")
            {
                if let Some(b) = get_bool(fm, "Enabled") {
                    cfg.force_filter_enabled = b;
                }
                assign_str(fm, "Mode", &mut cfg.force_filter_mode);
            }
            if let Some(ct) = get_val(prem, "Custom-tag") {
                let raw_reps = get_str_list(ct, "Allowed-replacements");
                if !raw_reps.is_empty() {
                    cfg.custom_tag.allowed_replacements = raw_reps
                        .into_iter()
                        .filter_map(|line| {
                            let (l, r) = line.split_once('=')?;
                            Some((l.to_owned(), r.to_owned()))
                        })
                        .collect();
                }
                if get_val(ct, "Disabled-words").is_some() {
                    cfg.custom_tag.disabled_words = get_str_list(ct, "Disabled-words");
                }
            }
        }
        if let Some(auto) = get_val(opts, "Auto-save")
            && let Some(mins) = get_i64(auto, "Interval")
        {
            cfg.auto_save_minutes = mins.max(0) as u64;
        }
    }

    if let Some(db) = get_val(root, "Database") {
        assign_str(db, "Type", &mut cfg.database.db_type);
        if let Some(tbl) = get_str(db, "Table")
            && is_safe_sql_ident(tbl.trim())
        {
            cfg.database.table = tbl.trim().to_owned();
        }
        assign_str(db, "File", &mut cfg.database.file);
    }

    cfg
}

fn parse_placeholder_fmt(parent: &Value, key: &str, out: &mut PlaceholderFormat) {
    if let Some(v) = get_val(parent, key) {
        assign_str(v, "None", &mut out.none);
        assign_str(v, "Format", &mut out.format);
    }
}

fn parse_fill_slots(val: &Value, out: &mut FillSlotsConfig) {
    if let Some(en) = get_bool(val, "Enabled") {
        out.enabled = en;
    }
    assign_str(val, "Color", &mut out.color);
    if let Some(s) = get_str(val, "Slots") {
        out.slots = parse_slot_list(s);
    }
    if let Some(cmd) = get_i64(val, "Custom-model-data") {
        out.custom_model_data = cmd as i32;
    }
    if let Some(unb) = get_bool(val, "Unbreakable") {
        out.unbreakable = unb;
    }
}

fn parse_gui_item(val: &Value) -> GuiItemSpec {
    GuiItemSpec {
        material: get_str(val, "Material").unwrap_or("STONE").trim().to_owned(),
        texture: get_str(val, "Texture").unwrap_or("").trim().to_owned(),
        custom_model_data: get_i64(val, "Custom-model-data").unwrap_or(0) as i32,
        hide_flags: get_bool(val, "Hide-flags").unwrap_or(true),
        unbreakable: get_bool(val, "Unbreakable").unwrap_or(false),
        glow: get_bool(val, "Glow").unwrap_or(false),
        displayname: get_str(val, "Displayname").unwrap_or("").to_owned(),
        lore: get_str_list(val, "Lore"),
        command: get_str(val, "Command").unwrap_or("none").trim().to_owned(),
    }
}

fn parse_book_file(path: &Path) -> Option<BookTemplate> {
    let raw = std::fs::read_to_string(path).ok()?;
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    let title = extract_quoted_field(line, "title:\"").unwrap_or_default();
    let author = extract_quoted_field(line, "author:\"").unwrap_or_default();
    Some(BookTemplate {
        raw_line: line.to_owned(),
        title,
        author,
    })
}

fn extract_quoted_field(haystack: &str, prefix: &str) -> Option<String> {
    let idx = haystack.find(prefix)?;
    let rest = &haystack[idx + prefix.len()..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

fn pick_random_material(seed_id: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in seed_id.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let idx = (hash as usize) % RANDOM_MATERIAL_POOL.len();
    RANDOM_MATERIAL_POOL[idx].to_owned()
}

fn default_colors() -> Vec<ColorDef> {
    vec![ColorDef {
        id: "default".to_owned(),
        enabled: true,
        slot: 11,
        name: "&fDefault color".to_owned(),
        permission: "none".to_owned(),
        permission_type: PermissionMode::None,
        permissions: Vec::new(),
        color: "none".to_owned(),
        no_permission_message: "&cNo permission.".to_owned(),
        locked_item: GuiItemSpec {
            material: "BOOK".to_owned(),
            displayname: "&cDefault".to_owned(),
            ..GuiItemSpec::default()
        },
        unlocked_item: GuiItemSpec {
            material: "BOOK".to_owned(),
            displayname: "&aDefault".to_owned(),
            ..GuiItemSpec::default()
        },
    }]
}

fn get_val<'a>(val: &'a Value, key: &str) -> Option<&'a Value> {
    val.as_mapping()?.get(Value::String(key.to_owned()))
}

fn get_map<'a>(val: &'a Value, key: &str) -> Option<&'a serde_yaml::Mapping> {
    get_val(val, key)?.as_mapping()
}

fn get_str<'a>(val: &'a Value, key: &str) -> Option<&'a str> {
    get_val(val, key)?.as_str()
}

fn get_bool(val: &Value, key: &str) -> Option<bool> {
    get_val(val, key)?.as_bool()
}

fn get_i64(val: &Value, key: &str) -> Option<i64> {
    let v = get_val(val, key)?;
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))
}

fn get_f64(val: &Value, key: &str) -> Option<f64> {
    let v = get_val(val, key)?;
    v.as_f64().or_else(|| v.as_i64().map(|i| i as f64))
}

fn get_str_list(val: &Value, key: &str) -> Vec<String> {
    let Some(v) = get_val(val, key) else {
        return Vec::new();
    };
    if let Some(seq) = v.as_sequence() {
        seq.iter()
            .filter_map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .or_else(|| item.as_i64().map(|i| i.to_string()))
                    .or_else(|| item.as_f64().map(|f| f.to_string()))
            })
            .collect()
    } else if let Some(s) = v.as_str() {
        vec![s.to_owned()]
    } else {
        Vec::new()
    }
}

fn assign_str(val: &Value, key: &str, target: &mut String) {
    if let Some(s) = get_str(val, key) {
        *target = s.to_owned();
    }
}
