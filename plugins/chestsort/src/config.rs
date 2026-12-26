//! Configuration loader for `ChestSort`: `config.yml`, `gui.yml`, and `categories/*.txt`.
//!
//! Directly reads the sibling `../ChestSort/` folder if present (matching `shulkerview`'s lab
//! convention), falling back to `data_dir`. Handles YAML anchors and merge keys (`<<:`) in
//! `gui.yml` safely.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_yaml::Value as YamlValue;

use crate::categories::CategoryRegistry;

/// Sort trigger timing for automatic container sorting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SortTime {
    /// Sort when a container is opened.
    Open,
    /// Sort when a container is closed (default).
    #[default]
    Close,
    /// Sort on both open and close.
    Both,
}

impl SortTime {
    #[must_use]
    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "open" => Self::Open,
            "both" => Self::Both,
            _ => Self::Close,
        }
    }
}

/// Supported tokens in `sorting-method`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKeyToken {
    /// `{category}`
    Category,
    /// `{keepCategoryOrder}`
    KeepCategoryOrder,
    /// `{itemsFirst}`
    ItemsFirst,
    /// `{blocksFirst}`
    BlocksFirst,
    /// `{tier}`
    Tier,
    /// `{name}`
    Name,
    /// `{color}`
    Color,
    /// `{customName}`
    CustomName,
    /// `{lore}`
    Lore,
}

impl SortKeyToken {
    /// Parses a comma-separated `sorting-method` string such as
    /// `"{category},{itemsFirst},{name},{color},{customName}"`.
    #[must_use]
    pub fn parse_method(raw: &str) -> Vec<Self> {
        let mut tokens = Vec::new();
        for part in raw.split(',') {
            let trimmed = part.trim().trim_matches('{').trim_matches('}');
            let tok = match trimmed.to_ascii_lowercase().as_str() {
                "category" => Some(Self::Category),
                "keepcategoryorder" => Some(Self::KeepCategoryOrder),
                "itemsfirst" => Some(Self::ItemsFirst),
                "blocksfirst" => Some(Self::BlocksFirst),
                "tier" => Some(Self::Tier),
                "name" => Some(Self::Name),
                "color" => Some(Self::Color),
                "customname" => Some(Self::CustomName),
                "lore" => Some(Self::Lore),
                _ => None,
            };
            if let Some(t) = tok {
                tokens.push(t);
            }
        }
        if tokens.is_empty() {
            tokens.extend([
                Self::Category,
                Self::ItemsFirst,
                Self::Name,
                Self::Color,
                Self::CustomName,
            ]);
        }
        tokens
    }
}

/// Default hotkey booleans for new players.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotkeyDefaults {
    /// Middle click on any slot.
    pub middle_click: bool,
    /// Shift + left-click on an empty slot.
    pub shift_click: bool,
    /// Double left-click on an empty slot.
    pub double_click: bool,
    /// Shift + right-click on an empty slot.
    pub shift_right_click: bool,
    /// Left-click outside inventory to fill chest.
    pub left_click: bool,
    /// Right-click outside inventory to empty chest.
    pub right_click: bool,
    /// Left-click a container block from outside to sort it.
    pub outside: bool,
}

impl Default for HotkeyDefaults {
    fn default() -> Self {
        Self {
            middle_click: true,
            shift_click: true,
            double_click: true,
            shift_right_click: true,
            left_click: false,
            right_click: false,
            outside: false,
        }
    }
}

/// All localized messages from `config.yml`.
#[derive(Clone, Debug)]
pub struct MessagesConfig {
    /// Hint when using a chest with auto-sort disabled.
    pub when_using_chest: String,
    /// Hint when using a chest with auto-sort enabled.
    pub when_using_chest2: String,
    /// Auto chest sorting disabled.
    pub sorting_disabled: String,
    /// Auto chest sorting enabled.
    pub sorting_enabled: String,
    /// Auto inventory sorting disabled.
    pub inv_sorting_disabled: String,
    /// Auto inventory sorting enabled.
    pub inv_sorting_enabled: String,
    /// Player inventory sorted.
    pub player_inventory_sorted: String,
    /// Error: players only.
    pub error_players_only: String,
    /// Error: invalid options (`%s`, `%s`).
    pub error_invalid_options: String,
    /// Container sorted message.
    pub container_sorted: String,
    /// GUI label: enabled.
    pub gui_enabled: String,
    /// GUI label: disabled.
    pub gui_disabled: String,
    /// GUI label: middle click.
    pub gui_middle_click: String,
    /// GUI label: shift click.
    pub gui_shift_click: String,
    /// GUI label: double click.
    pub gui_double_click: String,
    /// GUI label: shift right click.
    pub gui_shift_right_click: String,
    /// GUI label: left click (fill chest).
    pub gui_left_click: String,
    /// GUI label: right click (empty chest).
    pub gui_right_click: String,
    /// GUI label: left click outside.
    pub gui_left_click_outside: String,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            when_using_chest: "&7Hint: Type &6/chestsort&7 to enable automatic chest sorting.".to_owned(),
            when_using_chest2: "&7Hint: Type &6/chestsort&7 to disable automatic chest sorting.".to_owned(),
            sorting_disabled: "&7Automatic chest sorting has been &cdisabled&7.".to_owned(),
            sorting_enabled: "&7Automatic chest sorting has been &aenabled&7.".to_owned(),
            inv_sorting_disabled: "&7Automatic inventory sorting has been &cdisabled&7.".to_owned(),
            inv_sorting_enabled: "&7Automatic inventory sorting has been &aenabled&7.".to_owned(),
            player_inventory_sorted: "&7Your inventory has been sorted.".to_owned(),
            error_players_only: "&cError: This command can only be run by players.".to_owned(),
            error_invalid_options: "&cError: Unknown option %s. Valid options are %s.".to_owned(),
            container_sorted: "&aContainer sorted!".to_owned(),
            gui_enabled: "&aEnabled".to_owned(),
            gui_disabled: "&cDisabled".to_owned(),
            gui_middle_click: "Middle-Click".to_owned(),
            gui_shift_click: "Shift + Click".to_owned(),
            gui_double_click: "Double-Click".to_owned(),
            gui_shift_right_click: "Shift + Right-Click".to_owned(),
            gui_left_click: "Fill Chest (Left-Click/Double-Left-Click)".to_owned(),
            gui_right_click: "Empty Chest (Right-Click/Double-Right-Click)".to_owned(),
            gui_left_click_outside: "Left-Click from outside".to_owned(),
        }
    }
}

/// Parsed `ChestSort/config.yml`.
#[derive(Clone, Debug)]
pub struct ChestSortConfig {
    /// Enforce `chestsort.use` / `chestsort.use.inventory` permissions.
    pub use_permissions: bool,
    /// Allow players to enable automatic chest sorting.
    pub allow_automatic_sorting: bool,
    /// Allow players to enable automatic inventory sorting.
    pub allow_automatic_inventory_sorting: bool,
    /// Default auto chest sorting for new players.
    pub sorting_enabled_by_default: bool,
    /// Default auto inventory sorting for new players.
    pub inv_sorting_enabled_by_default: bool,
    /// Allow `/chestsort` and `/invsort` commands.
    pub allow_commands: bool,
    /// Allow settings GUI; when false `/sort` toggles directly.
    pub allow_gui: bool,
    /// Show hint message when using a chest with sorting disabled.
    pub show_message_when_using_chest: bool,
    /// Show hint message when using a chest with sorting enabled.
    pub show_message_when_using_chest_and_sorting_is_enabled: bool,
    /// Reset hint-shown flag after logout.
    pub show_message_again_after_logout: bool,
    /// When to automatically sort containers (`open`, `close`, `both`).
    pub sort_time: SortTime,
    /// Allow inventory sorting hotkeys.
    pub allow_sorting_hotkeys: bool,
    /// Cooldown in milliseconds between hotkey triggers.
    pub hotkey_cooldown_ms: u64,
    /// Allow left-clicking a chest block from outside to sort it.
    pub allow_left_click_to_sort: bool,
    /// Allow fill/empty chest hotkeys.
    pub allow_additional_hotkeys: bool,
    /// Default hotkey toggles for new players.
    pub hotkeys: HotkeyDefaults,
    /// Worlds where automatic sorting is disabled (lowercased).
    pub disabled_worlds: HashSet<String>,
    /// Regex patterns for blocked inventory holder names.
    pub blocked_holder_patterns: Vec<String>,
    /// Compiled regexes for blocked inventory holder names.
    pub blocked_holder_regexes: Vec<Regex>,
    /// Prevent sorting null-holder plugin GUIs.
    pub prevent_sorting_null_inventories: bool,
    /// Raw `sorting-method` string.
    pub sorting_method_raw: String,
    /// Parsed sorting key tokens in priority order.
    pub sorting_method: Vec<SortKeyToken>,
    /// Verbose logging toggle.
    pub verbose: bool,
    /// Debug logging toggle.
    pub debug: bool,
    /// Localized messages.
    pub messages: MessagesConfig,
    /// `config-version` from YAML.
    pub config_version: u64,
    /// `plugin-version` from YAML.
    pub plugin_version: String,
}

impl Default for ChestSortConfig {
    fn default() -> Self {
        let method_raw = "{category},{itemsFirst},{name},{color},{customName}".to_owned();
        Self {
            use_permissions: true,
            allow_automatic_sorting: true,
            allow_automatic_inventory_sorting: true,
            sorting_enabled_by_default: false,
            inv_sorting_enabled_by_default: false,
            allow_commands: true,
            allow_gui: true,
            show_message_when_using_chest: true,
            show_message_when_using_chest_and_sorting_is_enabled: false,
            show_message_again_after_logout: true,
            sort_time: SortTime::Close,
            allow_sorting_hotkeys: true,
            hotkey_cooldown_ms: 200,
            allow_left_click_to_sort: true,
            allow_additional_hotkeys: true,
            hotkeys: HotkeyDefaults::default(),
            disabled_worlds: HashSet::new(),
            blocked_holder_patterns: Vec::new(),
            blocked_holder_regexes: Vec::new(),
            prevent_sorting_null_inventories: false,
            sorting_method: SortKeyToken::parse_method(&method_raw),
            sorting_method_raw: method_raw,
            verbose: false,
            debug: false,
            messages: MessagesConfig::default(),
            config_version: 0,
            plugin_version: "14.2.0".to_owned(),
        }
    }
}

impl ChestSortConfig {
    /// Returns `true` if `world_name` is disabled (case-insensitive).
    #[must_use]
    pub fn is_world_disabled(&self, world_name: &str) -> bool {
        self.disabled_worlds
            .contains(&world_name.to_ascii_lowercase())
    }

    /// Parses `config.yml` contents into a [`ChestSortConfig`].
    pub fn parse_yaml(content: &str) -> (Self, Vec<String>) {
        let mut cfg = Self::default();
        let mut warnings = Vec::new();
        let doc: YamlValue = match serde_yaml::from_str(content) {
            Ok(v) => v,
            Err(err) => {
                warnings.push(format!("config.yml parse error: {err}"));
                return (cfg, warnings);
            }
        };
        let Some(map) = doc.as_mapping() else {
            warnings.push("config.yml root is not a mapping".to_owned());
            return (cfg, warnings);
        };

        if let Some(v) = get_bool(map, "use-permissions") {
            cfg.use_permissions = v;
        }
        if let Some(v) = get_bool(map, "allow-automatic-sorting") {
            cfg.allow_automatic_sorting = v;
        }
        if let Some(v) = get_bool(map, "allow-automatic-inventory-sorting") {
            cfg.allow_automatic_inventory_sorting = v;
        }
        if let Some(v) = get_bool(map, "sorting-enabled-by-default") {
            cfg.sorting_enabled_by_default = v;
        }
        if let Some(v) = get_bool(map, "inv-sorting-enabled-by-default") {
            cfg.inv_sorting_enabled_by_default = v;
        }
        if let Some(v) = get_bool(map, "allow-commands") {
            cfg.allow_commands = v;
        }
        if let Some(v) = get_bool(map, "allow-gui") {
            cfg.allow_gui = v;
        }
        if let Some(v) = get_bool(map, "show-message-when-using-chest") {
            cfg.show_message_when_using_chest = v;
        }
        if let Some(v) = get_bool(map, "show-message-when-using-chest-and-sorting-is-enabled") {
            cfg.show_message_when_using_chest_and_sorting_is_enabled = v;
        }
        if let Some(v) = get_bool(map, "show-message-again-after-logout") {
            cfg.show_message_again_after_logout = v;
        }
        if let Some(s) = get_str(map, "sort-time") {
            cfg.sort_time = SortTime::parse(&s);
        }
        if let Some(v) = get_bool(map, "allow-sorting-hotkeys") {
            cfg.allow_sorting_hotkeys = v;
        }
        if let Some(secs) = get_f64(map, "hotkey-cooldown") {
            cfg.hotkey_cooldown_ms = (secs.max(0.0) * 1000.0).round() as u64;
        }
        if let Some(v) = get_bool(map, "allow-left-click-to-sort") {
            cfg.allow_left_click_to_sort = v;
        }
        if let Some(v) = get_bool(map, "left-click-to-sort-enabled-by-default") {
            cfg.hotkeys.outside = v;
        }
        if let Some(v) = get_bool(map, "allow-additional-hotkeys") {
            cfg.allow_additional_hotkeys = v;
        }
        if let Some(sub) = get_mapping(map, "sorting-hotkeys") {
            if let Some(v) = get_bool(sub, "middle-click") {
                cfg.hotkeys.middle_click = v;
            }
            if let Some(v) = get_bool(sub, "shift-click") {
                cfg.hotkeys.shift_click = v;
            }
            if let Some(v) = get_bool(sub, "double-click") {
                cfg.hotkeys.double_click = v;
            }
            if let Some(v) = get_bool(sub, "shift-right-click") {
                cfg.hotkeys.shift_right_click = v;
            }
        }
        if let Some(sub) = get_mapping(map, "additional-hotkeys") {
            if let Some(v) = get_bool(sub, "left-click") {
                cfg.hotkeys.left_click = v;
            }
            if let Some(v) = get_bool(sub, "right-click") {
                cfg.hotkeys.right_click = v;
            }
        }
        if let Some(list) = get_string_list(map, "disabled-worlds") {
            cfg.disabled_worlds = list.into_iter().map(|s| s.to_ascii_lowercase()).collect();
        }
        if let Some(list) = get_string_list(map, "blocked-inventory-holders-regex") {
            for pat in list {
                match Regex::new(&pat) {
                    Ok(re) => {
                        cfg.blocked_holder_regexes.push(re);
                        cfg.blocked_holder_patterns.push(pat);
                    }
                    Err(err) => warnings.push(format!("invalid blocked holder regex '{pat}': {err}")),
                }
            }
        }
        if let Some(v) = get_bool(map, "prevent-sorting-null-inventories") {
            cfg.prevent_sorting_null_inventories = v;
        }
        if let Some(s) = get_str(map, "sorting-method") {
            cfg.sorting_method = SortKeyToken::parse_method(&s);
            cfg.sorting_method_raw = s;
        }
        if let Some(v) = get_bool(map, "verbose") {
            cfg.verbose = v;
        }
        if let Some(v) = get_bool(map, "debug") {
            cfg.debug = v;
        }
        if let Some(v) = get_u64(map, "config-version") {
            cfg.config_version = v;
        }
        if let Some(s) = get_str(map, "plugin-version") {
            cfg.plugin_version = s;
        }

        // Messages.
        let m = &mut cfg.messages;
        assign_str(map, "message-when-using-chest", &mut m.when_using_chest);
        assign_str(map, "message-when-using-chest2", &mut m.when_using_chest2);
        assign_str(map, "message-sorting-disabled", &mut m.sorting_disabled);
        assign_str(map, "message-sorting-enabled", &mut m.sorting_enabled);
        assign_str(map, "message-inv-sorting-disabled", &mut m.inv_sorting_disabled);
        assign_str(map, "message-inv-sorting-enabled", &mut m.inv_sorting_enabled);
        assign_str(map, "message-player-inventory-sorted", &mut m.player_inventory_sorted);
        assign_str(map, "message-error-players-only", &mut m.error_players_only);
        assign_str(map, "message-error-invalid-options", &mut m.error_invalid_options);
        assign_str(map, "message-container-sorted", &mut m.container_sorted);
        assign_str(map, "message-gui-enabled", &mut m.gui_enabled);
        assign_str(map, "message-gui-disabled", &mut m.gui_disabled);
        assign_str(map, "message-gui-middle-click", &mut m.gui_middle_click);
        assign_str(map, "message-gui-shift-click", &mut m.gui_shift_click);
        assign_str(map, "message-gui-double-click", &mut m.gui_double_click);
        assign_str(map, "message-gui-shift-right-click", &mut m.gui_shift_right_click);
        assign_str(map, "message-gui-left-click", &mut m.gui_left_click);
        assign_str(map, "message-gui-right-click", &mut m.gui_right_click);
        assign_str(map, "message-gui-left-click-outside", &mut m.gui_left_click_outside);

        (cfg, warnings)
    }
}

/// One toggleable setting rendered inside the ChestSort settings GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GuiToggleKind {
    /// `autosorting`
    AutoSorting,
    /// `autoinvsorting`
    AutoInvSorting,
    /// `shiftclick`
    ShiftClick,
    /// `middleclick`
    MiddleClick,
    /// `doubleclick`
    DoubleClick,
    /// `shiftrightclick`
    ShiftRightClick,
    /// `outside`
    Outside,
    /// `leftclick`
    LeftClick,
    /// `rightclick`
    RightClick,
}

impl GuiToggleKind {
    /// Parses the ChestSort `gui.yml` slot token name.
    #[must_use]
    pub fn from_slot_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "autosorting" => Some(Self::AutoSorting),
            "autoinvsorting" => Some(Self::AutoInvSorting),
            "shiftclick" => Some(Self::ShiftClick),
            "middleclick" => Some(Self::MiddleClick),
            "doubleclick" => Some(Self::DoubleClick),
            "shiftrightclick" => Some(Self::ShiftRightClick),
            "outside" => Some(Self::Outside),
            "leftclick" => Some(Self::LeftClick),
            "rightclick" => Some(Self::RightClick),
            _ => None,
        }
    }

    /// Returns the `gui.yml` key prefix (e.g. `"autosorting"`).
    #[must_use]
    pub const fn key_prefix(self) -> &'static str {
        match self {
            Self::AutoSorting => "autosorting",
            Self::AutoInvSorting => "autoinvsorting",
            Self::ShiftClick => "shiftclick",
            Self::MiddleClick => "middleclick",
            Self::DoubleClick => "doubleclick",
            Self::ShiftRightClick => "shiftrightclick",
            Self::Outside => "outside",
            Self::LeftClick => "leftclick",
            Self::RightClick => "rightclick",
        }
    }
}

/// Visual definition of a single item in `gui.yml`.
#[derive(Clone, Debug)]
pub struct GuiItemSpec {
    /// Minecraft material id (lowercased, normalized without `minecraft:`).
    pub material: String,
    /// Formatted display name.
    pub display_name: String,
    /// Formatted lore lines.
    pub lore: Vec<String>,
    /// Stack amount (clamped `1..=64`).
    pub amount: u32,
    /// Optional base64 skin texture for `player_head`.
    pub base64: Option<String>,
    /// Optional custom model data.
    pub custom_model_data: Option<i32>,
}

/// Content of a slot in `gui.yml`.
#[derive(Clone, Debug)]
pub enum GuiSlotEntry {
    /// Dynamic toggle button referencing `<kind>-enabled|disabled|nopermission` in `items`.
    Toggle(GuiToggleKind),
    /// Static item defined inline or referenced by key in `items`.
    Static(GuiItemSpec),
}

/// Parsed `ChestSort/gui.yml`.
#[derive(Clone, Debug)]
pub struct GuiConfig {
    /// GUI title string (with legacy / hex tags).
    pub title: String,
    /// Inventory size (clamped to valid chest multiple of 9: 9..=54).
    pub size: usize,
    /// Named items map (e.g. `autosorting-enabled`, `autosorting-disabled`, etc.).
    pub items: HashMap<String, GuiItemSpec>,
    /// Slot assignments (`0..size`).
    pub slots: BTreeMap<usize, GuiSlotEntry>,
}

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            title: "&0&l[&2&lChest&a&lSort&0&l] &rSettings".to_owned(),
            size: 45,
            items: HashMap::new(),
            slots: BTreeMap::new(),
        }
    }
}

impl GuiConfig {
    /// Parses `gui.yml`, resolving YAML anchors and `<<:` merge keys safely.
    pub fn parse_yaml(content: &str) -> (Self, Vec<String>) {
        let mut cfg = Self::default();
        let mut warnings = Vec::new();
        let mut doc: YamlValue = match serde_yaml::from_str(content) {
            Ok(v) => v,
            Err(err) => {
                warnings.push(format!("gui.yml parse error: {err}"));
                return (cfg, warnings);
            }
        };
        if let Err(err) = doc.apply_merge() {
            warnings.push(format!("gui.yml merge error: {err}"));
        }
        let Some(root) = doc.as_mapping() else {
            warnings.push("gui.yml root is not a mapping".to_owned());
            return (cfg, warnings);
        };
        if let Some(title) = get_str(root, "title") {
            cfg.title = title;
        }
        if let Some(raw_size) = get_u64(root, "size") {
            let clamped = (raw_size as usize).clamp(9, 54);
            cfg.size = (clamped / 9) * 9;
            if cfg.size == 0 {
                cfg.size = 45;
            }
        }
        if let Some(items_map) = get_mapping(root, "items") {
            for (k, v) in items_map {
                let Some(key) = k.as_str() else { continue };
                if let Some(spec) = parse_item_spec(v) {
                    cfg.items.insert(key.to_owned(), spec);
                }
            }
        }
        if let Some(slots_map) = get_mapping(root, "slots") {
            for (k, v) in slots_map {
                let slot_idx = match k {
                    YamlValue::Number(n) => n.as_u64().map(|u| u as usize),
                    YamlValue::String(s) => s.trim().parse::<usize>().ok(),
                    _ => None,
                };
                let Some(idx) = slot_idx else { continue };
                if idx >= cfg.size {
                    continue;
                }
                if let Some(name) = v.as_str() {
                    if let Some(kind) = GuiToggleKind::from_slot_name(name) {
                        cfg.slots.insert(idx, GuiSlotEntry::Toggle(kind));
                    } else if let Some(spec) = cfg.items.get(name).cloned() {
                        cfg.slots.insert(idx, GuiSlotEntry::Static(spec));
                    }
                } else if let Some(spec) = parse_item_spec(v) {
                    cfg.slots.insert(idx, GuiSlotEntry::Static(spec));
                }
            }
        }
        (cfg, warnings)
    }

    /// Returns the toggle mapped to `slot`, if any.
    #[must_use]
    pub fn toggle_at(&self, slot: usize) -> Option<GuiToggleKind> {
        match self.slots.get(&slot) {
            Some(GuiSlotEntry::Toggle(kind)) => Some(*kind),
            _ => None,
        }
    }

    /// Resolves the [`GuiItemSpec`] to display for a toggle button based on state & permission.
    #[must_use]
    pub fn toggle_item(&self, kind: GuiToggleKind, enabled: bool, permitted: bool) -> GuiItemSpec {
        let prefix = kind.key_prefix();
        let suffix = if !permitted {
            "nopermission"
        } else if enabled {
            "enabled"
        } else {
            "disabled"
        };
        let key = format!("{prefix}-{suffix}");
        if let Some(spec) = self.items.get(&key) {
            return spec.clone();
        }
        GuiItemSpec {
            material: if !permitted {
                "barrier".to_owned()
            } else if enabled {
                "lime_wool".to_owned()
            } else {
                "red_wool".to_owned()
            },
            display_name: format!("&b{prefix}"),
            lore: vec![if !permitted {
                "&cNo Permission".to_owned()
            } else if enabled {
                "&aEnabled".to_owned()
            } else {
                "&cDisabled".to_owned()
            }],
            amount: 1,
            base64: None,
            custom_model_data: None,
        }
    }
}

/// Complete loaded bundle from a `ChestSort` directory.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Directory from which files were loaded.
    pub config_dir: PathBuf,
    /// Parsed `config.yml`.
    pub config: ChestSortConfig,
    /// Parsed `gui.yml`.
    pub gui: GuiConfig,
    /// Loaded `categories/*.txt`.
    pub categories: CategoryRegistry,
    /// Non-fatal warnings encountered during load.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Prefers sibling `../ChestSort/` when it exists (lab parity), otherwise uses `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("ChestSort");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml`, `gui.yml`, and `categories/*.txt` from `dir`.
    #[must_use]
    pub fn load_from_dir(dir: &Path) -> Self {
        let mut warnings = Vec::new();
        let config = match fs::read_to_string(dir.join("config.yml")) {
            Ok(raw) => {
                let (cfg, mut w) = ChestSortConfig::parse_yaml(&raw);
                warnings.append(&mut w);
                cfg
            }
            Err(err) => {
                warnings.push(format!("config.yml unavailable in {}: {err}", dir.display()));
                ChestSortConfig::default()
            }
        };
        let gui = match fs::read_to_string(dir.join("gui.yml")) {
            Ok(raw) => {
                let (g, mut w) = GuiConfig::parse_yaml(&raw);
                warnings.append(&mut w);
                g
            }
            Err(err) => {
                warnings.push(format!("gui.yml unavailable in {}: {err}", dir.display()));
                GuiConfig::default()
            }
        };
        let (categories, mut cw) = CategoryRegistry::load_from_dir(&dir.join("categories"));
        warnings.append(&mut cw);

        Self {
            config_dir: dir.to_path_buf(),
            config,
            gui,
            categories,
            warnings,
        }
    }
}

fn parse_item_spec(value: &YamlValue) -> Option<GuiItemSpec> {
    let map = value.as_mapping()?;
    let material = get_str(map, "material")
        .unwrap_or_else(|| "stone".to_owned())
        .trim()
        .to_ascii_lowercase();
    let material = material
        .strip_prefix("minecraft:")
        .unwrap_or(&material)
        .to_owned();
    let display_name = get_str(map, "display-name").unwrap_or_default();
    let lore = get_string_list(map, "lore").unwrap_or_default();
    let amount = get_u64(map, "amount").unwrap_or(1).clamp(1, 64) as u32;
    let base64 = get_str(map, "base64").filter(|s| !s.is_empty());
    let custom_model_data = get_u64(map, "custom-model-data").map(|v| v as i32);
    Some(GuiItemSpec {
        material,
        display_name,
        lore,
        amount,
        base64,
        custom_model_data,
    })
}

fn get_val<'a>(map: &'a serde_yaml::Mapping, key: &str) -> Option<&'a YamlValue> {
    map.get(YamlValue::String(key.to_owned()))
}

fn get_mapping<'a>(map: &'a serde_yaml::Mapping, key: &str) -> Option<&'a serde_yaml::Mapping> {
    get_val(map, key).and_then(YamlValue::as_mapping)
}

fn get_str(map: &serde_yaml::Mapping, key: &str) -> Option<String> {
    match get_val(map, key)? {
        YamlValue::String(s) => Some(s.clone()),
        YamlValue::Number(n) => Some(n.to_string()),
        YamlValue::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn assign_str(map: &serde_yaml::Mapping, key: &str, out: &mut String) {
    if let Some(s) = get_str(map, key) {
        *out = s;
    }
}

fn get_bool(map: &serde_yaml::Mapping, key: &str) -> Option<bool> {
    get_val(map, key).and_then(YamlValue::as_bool)
}

fn get_u64(map: &serde_yaml::Mapping, key: &str) -> Option<u64> {
    get_val(map, key).and_then(YamlValue::as_u64)
}

fn get_f64(map: &serde_yaml::Mapping, key: &str) -> Option<f64> {
    get_val(map, key).and_then(YamlValue::as_f64)
}

fn get_string_list(map: &serde_yaml::Mapping, key: &str) -> Option<Vec<String>> {
    match get_val(map, key)? {
        YamlValue::Sequence(seq) => Some(
            seq.iter()
                .filter_map(|v| match v {
                    YamlValue::String(s) => Some(s.clone()),
                    YamlValue::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect(),
        ),
        YamlValue::Null => Some(Vec::new()),
        _ => None,
    }
}
