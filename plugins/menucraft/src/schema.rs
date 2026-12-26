//! Direct YAML schema parser for `DeluxeMenus/config.yml` and `gui_menus/**/*.yml`.
//!
//! Uses lenient `serde_yaml::Value` extraction with zero `.unwrap()` calls on untrusted YAML
//! so real-world configs (non-multiple-of-9 sizes like 35/44, omitted `slot`/`slots`, string vs
//! list `open_command`, numeric vs string `amount`/`expression`, legacy `enchantments` &
//! `item_flags`, `rgb: "R,G,B"`, etc.) load directly as-is without edits.

use std::collections::BTreeMap;

use serde_yaml::{Mapping, Value};

/// Parsed `DeluxeMenus/config.yml`.
#[derive(Clone, Debug, Default)]
pub struct MainConfig {
    /// Debug verbosity label (`LOW`, `HIGH`, `HIGHEST`).
    pub debug: String,
    /// Hide menus requiring admin permissions from `/dm list`.
    pub use_admin_commands_in_menus_list: bool,
    /// Page size for `/dm list`.
    pub menus_list_page_size: usize,
    /// Page size for `/dm meta show`.
    pub metas_list_page_size: usize,
    /// Map of `menu_name -> relative file path` under `gui_menus/`.
    pub gui_menus: BTreeMap<String, String>,
}

/// Parsed single GUI menu YAML file.
#[derive(Clone, Debug)]
pub struct GuiMenuConfig {
    /// Menu identifier key from `config.yml` (or file stem when loaded directly).
    pub id: String,
    /// Source file path (for reload & `/dm dump`).
    pub source_file: String,
    /// Raw menu title (with legacy color codes & placeholders).
    pub menu_title: String,
    /// Command aliases opening this menu (`open_command` string or list).
    pub open_commands_aliases: Vec<String>,
    /// Whether to register `open_command` as top-level server commands.
    pub register_command: bool,
    /// Actions executed when the menu opens (`open_commands`).
    pub open_commands: Vec<String>,
    /// Actions executed when the menu closes (`close_commands`).
    pub close_commands: Vec<String>,
    /// Raw requested inventory size.
    pub raw_size: u32,
    /// Effective chest size rounded up to a multiple of 9 (9..=54).
    pub size: u32,
    /// Optional Minecraft inventory type (defaults to chest).
    pub inventory_type: Option<String>,
    /// Periodic refresh interval in seconds (`0` = disabled).
    pub update_interval: u64,
    /// Optional menu open requirement block.
    pub open_requirement: Option<RequirementBlock>,
    /// Positional argument names (`args`).
    pub args: Vec<String>,
    /// Usage message sent when required args are missing.
    pub args_usage_message: Option<String>,
    /// Menu items in declaration order.
    pub items: Vec<MenuItemConfig>,
}

/// Click slot type for requirement/command lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickKind {
    Left,
    Right,
    Middle,
    ShiftLeft,
    ShiftRight,
}

/// Parsed item entry inside a menu's `items:` section.
#[derive(Clone, Debug, Default)]
pub struct MenuItemConfig {
    /// Unique identifier within the menu.
    pub id: String,
    /// Material spec (`STONE`, `head-<player>`, `basehead-<b64>`, `placeholder-<...>`, `hdb-<id>`).
    pub material: String,
    /// Legacy item data value (optional).
    pub data: Option<u32>,
    /// Static stack size (1..=99, default 1).
    pub amount: u32,
    /// Dynamic amount expression/placeholder evaluated at render time.
    pub dynamic_amount: Option<String>,
    /// Resolved slot indices (0-based, deduplicated, sorted).
    pub slots: Vec<u32>,
    /// Priority (lower integer = higher priority; omitted = `i32::MAX`).
    pub priority: i32,
    /// Whether this item refreshes on `update_interval`.
    pub update: bool,
    /// Raw display name.
    pub display_name: Option<String>,
    /// Raw lore lines.
    pub lore: Vec<String>,
    /// Enchantments (`(name, level)`).
    pub enchantments: Vec<(String, u32)>,
    /// Item flags (`HIDE_ATTRIBUTES`, `HIDE_ENCHANTS`, `HIDE_DYE`, etc.).
    pub item_flags: Vec<String>,
    /// Shorthand hide booleans.
    pub hide_attributes: bool,
    pub hide_enchantments: bool,
    pub hide_effects: bool,
    pub hide_unbreakable: bool,
    /// Optional RGB dye color (`[r, g, b]`).
    pub rgb: Option<[u8; 3]>,
    /// Optional custom model data value.
    pub custom_model_data: Option<f32>,
    /// Banner patterns `(dye_color, pattern_type)`.
    pub banner_meta: Vec<(String, String)>,
    /// Persistent custom NBT data entries (`nbt_string`, `nbt_int`, `nbt_strings`, `nbt_ints`).
    pub nbt_data: Vec<NbtEntry>,
    /// Visibility requirement.
    pub view_requirement: Option<RequirementBlock>,
    /// Click requirements.
    pub click_requirement: Option<RequirementBlock>,
    pub left_click_requirement: Option<RequirementBlock>,
    pub right_click_requirement: Option<RequirementBlock>,
    pub middle_click_requirement: Option<RequirementBlock>,
    pub shift_left_click_requirement: Option<RequirementBlock>,
    pub shift_right_click_requirement: Option<RequirementBlock>,
    /// Click action lists.
    pub click_commands: Vec<String>,
    pub left_click_commands: Vec<String>,
    pub right_click_commands: Vec<String>,
    pub middle_click_commands: Vec<String>,
    pub shift_left_click_commands: Vec<String>,
    pub shift_right_click_commands: Vec<String>,
}

impl MenuItemConfig {
    /// Returns the most specific requirement block for `kind`, falling back to `click_requirement`.
    #[must_use]
    pub fn requirement_for(&self, kind: ClickKind) -> Option<&RequirementBlock> {
        let specific = match kind {
            ClickKind::Left => self.left_click_requirement.as_ref(),
            ClickKind::Right => self.right_click_requirement.as_ref(),
            ClickKind::Middle => self.middle_click_requirement.as_ref(),
            ClickKind::ShiftLeft => self.shift_left_click_requirement.as_ref(),
            ClickKind::ShiftRight => self.shift_right_click_requirement.as_ref(),
        };
        specific.or(self.click_requirement.as_ref())
    }

    /// Returns the action commands for `kind`, combining click-specific and generic `click_commands`.
    #[must_use]
    pub fn commands_for(&self, kind: ClickKind) -> Vec<&str> {
        let specific = match kind {
            ClickKind::Left => &self.left_click_commands,
            ClickKind::Right => &self.right_click_commands,
            ClickKind::Middle => &self.middle_click_commands,
            ClickKind::ShiftLeft => &self.shift_left_click_commands,
            ClickKind::ShiftRight => &self.shift_right_click_commands,
        };
        let mut out: Vec<&str> = specific.iter().map(String::as_str).collect();
        if out.is_empty() {
            out.extend(self.click_commands.iter().map(String::as_str));
        }
        out
    }
}

/// Custom NBT entry declared on a menu item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NbtEntry {
    String { key: String, value: String },
    Int { key: String, value: i32 },
    Strings { entries: Vec<(String, String)> },
    Ints { entries: Vec<(String, i32)> },
}

/// Requirement block (`open_requirement`, `view_requirement`, `*_click_requirement`).
#[derive(Clone, Debug, Default)]
pub struct RequirementBlock {
    /// Minimum number of individual requirements that must pass (`None` = all non-optional).
    pub minimum_requirements: Option<usize>,
    /// Stop evaluating once minimum requirements are satisfied.
    pub stop_at_success: bool,
    /// Commands executed when the block fails.
    pub deny_commands: Vec<String>,
    /// Commands executed when the block succeeds.
    pub success_commands: Vec<String>,
    /// Individual named requirements.
    pub requirements: Vec<RequirementEntry>,
}

/// Single requirement inside a [`RequirementBlock`].
#[derive(Clone, Debug, Default)]
pub struct RequirementEntry {
    /// Name key inside `requirements:`.
    pub name: String,
    /// Normalized requirement type (lowercased, trimmed).
    pub req_type: String,
    /// Whether the requirement is inverted (prefix `!`).
    pub inverted: bool,
    /// Optional requirement (counts toward `minimum_requirements`, doesn't hard-fail alone).
    pub optional: bool,
    /// Permission node (or list for `has permissions`).
    pub permission: Option<String>,
    pub permissions: Vec<String>,
    /// Input string/number (for string/regex/numeric comparisons).
    pub input: Option<String>,
    /// Output string/number (for string/numeric comparisons).
    pub output: Option<String>,
    /// Regex pattern (for `regex matches`).
    pub regex: Option<String>,
    /// JS expression (for `javascript`).
    pub expression: Option<String>,
    /// Numeric amount (`has money`, `has exp`, `has item`).
    pub amount: Option<String>,
    /// Whether `has exp` checks levels instead of points.
    pub level: bool,
    /// Item matcher fields (`has item`).
    pub material: Option<String>,
    pub data: Option<u32>,
    pub name_contains: Option<String>,
    pub lore_contains: Option<Vec<String>>,
    /// Meta fields (`has meta`).
    pub key: Option<String>,
    pub meta_type: Option<String>,
    pub value: Option<String>,
    /// Location fields (`is near`).
    pub location: Option<String>,
    pub distance: Option<f64>,
    /// Per-requirement deny/success commands.
    pub deny_commands: Vec<String>,
    pub success_commands: Vec<String>,
}

/// Rounds an inventory size up to a valid chest size (multiple of 9, 9..=54).
#[must_use]
pub fn normalize_chest_size(raw: u32) -> u32 {
    if raw == 0 {
        return 54;
    }
    let clamped = raw.clamp(1, 54);
    clamped.div_ceil(9) * 9
}

/// Parses a `DeluxeMenus/config.yml` document.
pub fn parse_main_config(yaml: &str) -> Result<MainConfig, String> {
    let root: Value = serde_yaml::from_str(yaml).map_err(|e| format!("config.yml YAML error: {e}"))?;
    let Some(map) = root.as_mapping() else {
        return Ok(MainConfig {
            menus_list_page_size: 10,
            metas_list_page_size: 15,
            ..MainConfig::default()
        });
    };

    let mut gui_menus = BTreeMap::new();
    if let Some(menus_map) = get_map(map, "gui_menus") {
        for (k, v) in menus_map {
            let Some(name) = value_to_string(k) else {
                continue;
            };
            if let Some(m) = v.as_mapping()
                && let Some(file) = get_str(m, "file")
                && !file.trim().is_empty()
            {
                gui_menus.insert(name, file.trim().to_owned());
            }
        }
    }

    Ok(MainConfig {
        debug: get_str(map, "debug").unwrap_or_else(|| "LOW".to_owned()),
        use_admin_commands_in_menus_list: get_bool(map, "use_admin_commands_in_menus_list")
            .unwrap_or(false),
        menus_list_page_size: get_u64(map, "menus_list_page_size").unwrap_or(10) as usize,
        metas_list_page_size: get_u64(map, "metas_list_page_size").unwrap_or(15) as usize,
        gui_menus,
    })
}

/// Parses a single DeluxeMenus GUI menu YAML document.
///
/// Matches SnakeYAML's lenient last-key-wins semantics for duplicate mapping keys (found in
/// real-world DeluxeMenus configs such as duplicate `type:` entries inside a requirement).
pub fn parse_menu_yaml(id: &str, source_file: &str, yaml: &str) -> Result<GuiMenuConfig, String> {
    let root: Value = match serde_yaml::from_str(yaml) {
        Ok(v) => v,
        Err(first_err) if first_err.to_string().contains("duplicate entry with key") => {
            let cleaned = dedup_yaml_duplicate_keys(yaml);
            serde_yaml::from_str(&cleaned)
                .map_err(|e| format!("{source_file}: YAML error: {e}"))?
        }
        Err(e) => return Err(format!("{source_file}: YAML error: {e}")),
    };
    let map = root
        .as_mapping()
        .ok_or_else(|| format!("{source_file}: root document must be a YAML mapping"))?;

    let menu_title = get_str(map, "menu_title").unwrap_or_else(|| id.to_owned());
    let open_commands_aliases = get_string_or_list(map, "open_command");
    let register_command = get_bool(map, "register_command").unwrap_or(true);
    let open_commands = get_string_list(map, "open_commands");
    let close_commands = get_string_list(map, "close_commands");
    let raw_size = get_u64(map, "size").unwrap_or(54) as u32;
    let size = normalize_chest_size(raw_size);
    let inventory_type = get_str(map, "inventory_type").map(|s| s.trim().to_ascii_lowercase());
    let update_interval = get_u64(map, "update_interval").unwrap_or(0);
    let open_requirement = get_map(map, "open_requirement").map(parse_requirement_block);
    let args = get_string_list(map, "args");
    let args_usage_message = get_str(map, "args_usage_message");

    let mut items = Vec::new();
    if let Some(items_map) = get_map(map, "items") {
        for (k, v) in items_map {
            let Some(item_id) = value_to_string(k) else {
                continue;
            };
            if let Some(item_map) = v.as_mapping() {
                items.push(parse_item(&item_id, item_map));
            }
        }
    }

    Ok(GuiMenuConfig {
        id: id.to_owned(),
        source_file: source_file.to_owned(),
        menu_title,
        open_commands_aliases,
        register_command,
        open_commands,
        close_commands,
        raw_size,
        size,
        inventory_type,
        update_interval,
        open_requirement,
        args,
        args_usage_message,
        items,
    })
}

fn parse_item(id: &str, map: &Mapping) -> MenuItemConfig {
    let mut slots = Vec::new();
    if let Some(slot_val) = get_value(map, "slot") {
        slots.extend(parse_slot_value(slot_val));
    }
    if let Some(slots_val) = get_value(map, "slots") {
        match slots_val {
            Value::Sequence(seq) => {
                for entry in seq {
                    slots.extend(parse_slot_value(entry));
                }
            }
            other => slots.extend(parse_slot_value(other)),
        }
    }
    slots.sort_unstable();
    slots.dedup();

    let enchantments = get_string_list(map, "enchantments")
        .into_iter()
        .filter_map(|line| parse_enchant_line(&line))
        .collect();

    let banner_meta = get_string_list(map, "banner_meta")
        .into_iter()
        .filter_map(|line| {
            let (color, pattern) = line.split_once(';')?;
            Some((color.trim().to_owned(), pattern.trim().to_owned()))
        })
        .collect();

    let mut nbt_data = Vec::new();
    if let Some(s) = get_str(map, "nbt_string")
        && let Some((k, v)) = s.split_once(':')
    {
        nbt_data.push(NbtEntry::String {
            key: k.trim().to_owned(),
            value: v.trim().to_owned(),
        });
    }
    if let Some(s) = get_str(map, "nbt_int")
        && let Some((k, v)) = s.split_once(':')
        && let Ok(parsed) = v.trim().parse::<i32>()
    {
        nbt_data.push(NbtEntry::Int {
            key: k.trim().to_owned(),
            value: parsed,
        });
    }
    let nbt_strings: Vec<(String, String)> = get_string_list(map, "nbt_strings")
        .into_iter()
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            Some((k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect();
    if !nbt_strings.is_empty() {
        nbt_data.push(NbtEntry::Strings {
            entries: nbt_strings,
        });
    }
    let nbt_ints: Vec<(String, i32)> = get_string_list(map, "nbt_ints")
        .into_iter()
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            Some((k.trim().to_owned(), v.trim().parse::<i32>().ok()?))
        })
        .collect();
    if !nbt_ints.is_empty() {
        nbt_data.push(NbtEntry::Ints { entries: nbt_ints });
    }

    let rgb = get_str(map, "rgb").and_then(|s| parse_rgb(&s));
    let custom_model_data = get_f64(map, "custom_model_data").map(|v| v as f32);

    MenuItemConfig {
        id: id.to_owned(),
        material: get_str(map, "material").unwrap_or_else(|| "STONE".to_owned()),
        data: get_u64(map, "data").map(|v| v as u32),
        amount: get_u64(map, "amount").unwrap_or(1).clamp(1, 99) as u32,
        dynamic_amount: get_str(map, "dynamic_amount"),
        slots,
        priority: get_i64(map, "priority").map(|v| v as i32).unwrap_or(i32::MAX),
        update: get_bool(map, "update").unwrap_or(false),
        display_name: get_str(map, "display_name"),
        lore: get_string_list(map, "lore"),
        enchantments,
        item_flags: get_string_list(map, "item_flags"),
        hide_attributes: get_bool(map, "hide_attributes").unwrap_or(false),
        hide_enchantments: get_bool(map, "hide_enchantments").unwrap_or(false),
        hide_effects: get_bool(map, "hide_effects").unwrap_or(false),
        hide_unbreakable: get_bool(map, "hide_unbreakable").unwrap_or(false),
        rgb,
        custom_model_data,
        banner_meta,
        nbt_data,
        view_requirement: get_map(map, "view_requirement").map(parse_requirement_block),
        click_requirement: get_map(map, "click_requirement").map(parse_requirement_block),
        left_click_requirement: get_map(map, "left_click_requirement").map(parse_requirement_block),
        right_click_requirement: get_map(map, "right_click_requirement")
            .map(parse_requirement_block),
        middle_click_requirement: get_map(map, "middle_click_requirement")
            .map(parse_requirement_block),
        shift_left_click_requirement: get_map(map, "shift_left_click_requirement")
            .map(parse_requirement_block),
        shift_right_click_requirement: get_map(map, "shift_right_click_requirement")
            .map(parse_requirement_block),
        click_commands: get_string_list(map, "click_commands"),
        left_click_commands: get_string_list(map, "left_click_commands"),
        right_click_commands: get_string_list(map, "right_click_commands"),
        middle_click_commands: get_string_list(map, "middle_click_commands"),
        shift_left_click_commands: get_string_list(map, "shift_left_click_commands"),
        shift_right_click_commands: get_string_list(map, "shift_right_click_commands"),
    }
}

fn parse_requirement_block(map: &Mapping) -> RequirementBlock {
    let mut requirements = Vec::new();
    if let Some(reqs_map) = get_map(map, "requirements") {
        for (k, v) in reqs_map {
            let Some(name) = value_to_string(k) else {
                continue;
            };
            if let Some(rmap) = v.as_mapping() {
                requirements.push(parse_requirement_entry(&name, rmap));
            }
        }
    }

    RequirementBlock {
        minimum_requirements: get_u64(map, "minimum_requirements").map(|v| v as usize),
        stop_at_success: get_bool(map, "stop_at_success").unwrap_or(false),
        deny_commands: get_string_list(map, "deny_commands"),
        success_commands: get_string_list(map, "success_commands"),
        requirements,
    }
}

fn parse_requirement_entry(name: &str, map: &Mapping) -> RequirementEntry {
    let raw_type = get_str(map, "type").unwrap_or_default();
    let trimmed = raw_type.trim().to_ascii_lowercase();
    let (inverted, req_type) = if let Some(rest) = trimmed.strip_prefix('!') {
        (true, rest.trim().to_owned())
    } else {
        (false, trimmed)
    };

    let permissions = get_string_list(map, "permissions");
    let lore_contains = get_value(map, "lore").and_then(|v| match v {
        Value::Sequence(seq) => Some(seq.iter().filter_map(value_to_string).collect()),
        other => value_to_string(other).map(|s| vec![s]),
    });

    RequirementEntry {
        name: name.to_owned(),
        req_type,
        inverted,
        optional: get_bool(map, "optional").unwrap_or(false),
        permission: get_str(map, "permission"),
        permissions,
        input: get_str(map, "input"),
        output: get_str(map, "output"),
        regex: get_str(map, "regex"),
        expression: get_str(map, "expression"),
        amount: get_str(map, "amount"),
        level: get_bool(map, "level").unwrap_or(false),
        material: get_str(map, "material"),
        data: get_u64(map, "data").map(|v| v as u32),
        name_contains: get_str(map, "name"),
        lore_contains,
        key: get_str(map, "key"),
        meta_type: get_str(map, "meta_type"),
        value: get_str(map, "value"),
        location: get_str(map, "location"),
        distance: get_f64(map, "distance"),
        deny_commands: get_string_list(map, "deny_commands"),
        success_commands: get_string_list(map, "success_commands"),
    }
}

/// Parses a single slot token (integer, `"4"`, or range `"0-8"`).
pub fn parse_slot_token(token: &str) -> Vec<u32> {
    let t = token.trim();
    if let Some((start_s, end_s)) = t.split_once('-')
        && let (Ok(start), Ok(end)) = (start_s.trim().parse::<u32>(), end_s.trim().parse::<u32>())
    {
        let (lo, hi) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        return (lo..=hi.min(53)).collect();
    }
    if let Ok(single) = t.parse::<u32>() {
        return vec![single];
    }
    Vec::new()
}

fn parse_slot_value(value: &Value) -> Vec<u32> {
    match value {
        Value::Number(n) => n
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .into_iter()
            .collect(),
        Value::String(s) => parse_slot_token(s),
        _ => Vec::new(),
    }
}

/// Parses `"R,G,B"` into `[r, g, b]`.
pub fn parse_rgb(s: &str) -> Option<[u8; 3]> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return None;
    }
    let r = parts[0].parse::<u8>().ok()?;
    let g = parts[1].parse::<u8>().ok()?;
    let b = parts[2].parse::<u8>().ok()?;
    Some([r, g, b])
}

fn parse_enchant_line(line: &str) -> Option<(String, u32)> {
    let (name, lvl) = line.split_once(';').or_else(|| line.split_once(':'))?;
    let level = lvl.trim().parse::<u32>().unwrap_or(1).clamp(1, 255);
    Some((name.trim().to_owned(), level))
}

fn get_value<'a>(map: &'a Mapping, key: &str) -> Option<&'a Value> {
    map.get(Value::String(key.to_owned()))
}

fn get_map<'a>(map: &'a Mapping, key: &str) -> Option<&'a Mapping> {
    get_value(map, key).and_then(Value::as_mapping)
}

fn get_str(map: &Mapping, key: &str) -> Option<String> {
    get_value(map, key).and_then(value_to_string)
}

fn get_bool(map: &Mapping, key: &str) -> Option<bool> {
    match get_value(map, key)? {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Some(true),
            "false" | "no" | "0" => Some(false),
            _ => None,
        },
        Value::Number(n) => n.as_i64().map(|v| v != 0),
        _ => None,
    }
}

fn get_u64(map: &Mapping, key: &str) -> Option<u64> {
    match get_value(map, key)? {
        Value::Number(n) => n.as_u64().or_else(|| n.as_i64().filter(|&v| v >= 0).map(|v| v as u64)),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn get_i64(map: &Mapping, key: &str) -> Option<i64> {
    match get_value(map, key)? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn get_f64(map: &Mapping, key: &str) -> Option<f64> {
    match get_value(map, key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn get_string_list(map: &Mapping, key: &str) -> Vec<String> {
    match get_value(map, key) {
        Some(Value::Sequence(seq)) => seq.iter().filter_map(value_to_string).collect(),
        Some(other) => value_to_string(other).into_iter().collect(),
        None => Vec::new(),
    }
}

fn get_string_or_list(map: &Mapping, key: &str) -> Vec<String> {
    get_string_list(map, key)
}

/// Deduplicates consecutive or same-scope duplicate mapping keys in block YAML, keeping the
/// last occurrence (matching Java SnakeYAML's behavior).
pub fn dedup_yaml_duplicate_keys(yaml: &str) -> String {
    let lines: Vec<&str> = yaml.lines().collect();
    let mut keep = vec![true; lines.len()];
    // Stack of (indent_spaces, map of key -> line_index) for currently open block mappings.
    let mut stack: Vec<(usize, BTreeMap<String, usize>)> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.bytes().take_while(|b| *b == b' ').count();
        if trimmed.starts_with('-') && (trimmed.len() == 1 || trimmed.as_bytes()[1] == b' ') {
            // Sequence item resets deeper mapping scopes.
            while stack.last().is_some_and(|(si, _)| *si >= indent) {
                stack.pop();
            }
            continue;
        }
        let Some((raw_key, rest)) = trimmed.split_once(':') else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
            continue;
        }
        let key = raw_key.trim().trim_matches('\'').trim_matches('"').to_owned();
        if key.is_empty() {
            continue;
        }

        // Pop scopes strictly deeper than current indent.
        while stack.last().is_some_and(|(si, _)| *si > indent) {
            stack.pop();
        }
        if stack.last().is_none_or(|(si, _)| *si < indent) {
            stack.push((indent, BTreeMap::new()));
        }
        if let Some((_, scope)) = stack.last_mut()
            && let Some(prev_idx) = scope.insert(key, idx)
        {
            // Mark the previous duplicate entry (and any indented child lines) as removed.
            keep[prev_idx] = false;
            for j in (prev_idx + 1)..idx {
                let child = lines[j].trim();
                if child.is_empty() || child.starts_with('#') {
                    continue;
                }
                let child_indent = lines[j].bytes().take_while(|b| *b == b' ').count();
                if child_indent > indent {
                    keep[j] = false;
                } else {
                    break;
                }
            }
        }
    }

    let mut out = String::with_capacity(yaml.len());
    for (idx, line) in lines.iter().enumerate() {
        if keep[idx] {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_ranges_and_rgb_and_size_normalization() {
        assert_eq!(parse_slot_token("0-8"), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(parse_slot_token("5-3"), vec![3, 4, 5]);
        assert_eq!(parse_slot_token("49"), vec![49]);
        assert!(parse_slot_token("invalid").is_empty());
        assert_eq!(parse_rgb("255,170,0"), Some([255, 170, 0]));
        assert_eq!(parse_rgb("300,0,0"), None);
        assert_eq!(normalize_chest_size(35), 36);
        assert_eq!(normalize_chest_size(44), 45);
        assert_eq!(normalize_chest_size(0), 54);
        assert_eq!(normalize_chest_size(54), 54);
    }

    #[test]
    fn parse_menu_handles_quirky_yaml() {
        let yaml = r#"
menu_title: '&#f1b9cb&lTest'
open_command:
  - testcmd
  - test alias
size: 35
update_interval: 2
items:
  bg:
    material: BLACK_STAINED_GLASS_PANE
    slots: ['0-8', 10]
    rgb: '255,170,0'
    enchantments:
      - 'DURABILITY;1'
    nbt_string: 'custom_id:abc'
    nbt_int: 'tier:2'
  noslot:
    material: ARROW
    display_name: '&aBack'
"#;
        let menu = parse_menu_yaml("test", "test.yml", yaml).expect("parse ok");
        assert_eq!(menu.size, 36);
        assert_eq!(menu.raw_size, 35);
        assert_eq!(menu.update_interval, 2);
        assert_eq!(menu.open_commands_aliases, vec!["testcmd", "test alias"]);
        assert_eq!(menu.items.len(), 2);
        assert_eq!(menu.items[0].slots, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 10]);
        assert_eq!(menu.items[0].rgb, Some([255, 170, 0]));
        assert_eq!(menu.items[0].enchantments, vec![("DURABILITY".into(), 1)]);
        assert_eq!(menu.items[0].priority, i32::MAX);
        assert!(menu.items[1].slots.is_empty());
    }
}
