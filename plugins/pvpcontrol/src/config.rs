//! Configuration, `messages.properties`, and `plugin-hooks.yml` loader compatible with
//! sibling `../PvPManager/` (falling back to `data_dir()`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml::Value;

/// Result of loading `pvpcontrol` configuration files from disk.
#[derive(Clone, Debug)]
pub struct LoadedConfig {
    /// Directory from which config files were resolved.
    pub config_dir: PathBuf,
    /// Parsed `config.yml` settings.
    pub config: PvpConfig,
    /// Parsed `messages.properties` entries.
    pub messages: Messages,
    /// Parsed `plugin-hooks.yml` settings.
    pub hooks: PluginHooksConfig,
    /// Non-fatal warnings encountered while parsing.
    pub warnings: Vec<String>,
}

/// Action bar display configuration for combat tagging.
#[derive(Clone, Debug)]
pub struct ActionBarConfig {
    /// Whether the combat action bar is enabled.
    pub enabled: bool,
    /// Template message with `<time>`, `<barsLeft>`, `<barsPassed>`, placeholders.
    pub message: String,
    /// Symbol repeated for progress bars.
    pub symbol: String,
    /// Total number of bars.
    pub total_bars: usize,
}

impl Default for ActionBarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            message: "&8[&c&lCOMBAT&8] &7<time>s &8• &a<barsLeft>&#AA5555<barsPassed> &8• &7%pvpmanager_current_enemy% &8(&c%pvpmanager_current_enemy_health%❤&8)".to_owned(),
            symbol: "▊".to_owned(),
            total_bars: 20,
        }
    }
}

/// Command blocking configuration during combat.
#[derive(Clone, Debug)]
pub struct CombatCommandsConfig {
    /// Whether command filtering is active during combat.
    pub enabled: bool,
    /// `true` = `command_list` is a whitelist; `false` = blacklist.
    pub whitelist: bool,
    /// Lowercased root command names (without leading `/`).
    pub command_list: HashSet<String>,
}

impl Default for CombatCommandsConfig {
    fn default() -> Self {
        let mut command_list = HashSet::new();
        command_list.insert("tell".to_owned());
        command_list.insert("msg".to_owned());
        command_list.insert("combattag".to_owned());
        Self {
            enabled: true,
            whitelist: true,
            command_list,
        }
    }
}

impl CombatCommandsConfig {
    /// Returns `true` if `raw_cmd` (with or without leading `/`) is allowed during combat.
    #[must_use]
    pub fn is_allowed(&self, raw_cmd: &str) -> bool {
        if !self.enabled {
            return true;
        }
        let root = raw_cmd
            .trim()
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if root.is_empty() {
            return true;
        }
        let listed = self.command_list.contains(&root);
        if self.whitelist { listed } else { !listed }
    }
}

/// Anti-combat-log punishment settings.
#[derive(Clone, Debug)]
pub struct CombatLogConfig {
    /// Money lost on combat log (`<= 1.0` treated as fraction of balance, `> 1.0` flat amount).
    pub money_penalty: f64,
    /// Whether to kill the player on logout while tagged.
    pub kill_on_logout: bool,
    /// Drop inventory items on combat-log kill.
    pub drop_inventory: bool,
    /// Drop experience on combat-log kill.
    pub drop_experience: bool,
    /// Drop armor on combat-log kill.
    pub drop_armor: bool,
    /// Whether to punish players kicked during combat.
    pub punish_on_kick: bool,
    /// Console/announce commands executed on combat log (`{player}`, `{prefix}`).
    pub commands_on_combat_log: Vec<String>,
}

impl Default for CombatLogConfig {
    fn default() -> Self {
        Self {
            money_penalty: 0.0,
            kill_on_logout: true,
            drop_inventory: true,
            drop_experience: true,
            drop_armor: true,
            punish_on_kick: true,
            commands_on_combat_log: vec![
                "announce {prefix} #f09a11{player} #ed5e26tried to escape combat!".to_owned(),
            ],
        }
    }
}

/// Anti-kill-abuse detection settings.
#[derive(Clone, Debug)]
pub struct AntiKillAbuseConfig {
    /// Whether anti-kill-abuse detection is active.
    pub enabled: bool,
    /// Maximum kills of the same victim within `time_limit_secs` before punishment.
    pub max_kills: u32,
    /// Sliding window in seconds.
    pub time_limit_secs: u64,
    /// Warn the attacker one kill before triggering punishment.
    pub warn_before: bool,
    /// Commands run on abuse (`{player}`, `{victim}`).
    pub commands_on_abuse: Vec<String>,
    /// Post-respawn protection duration in seconds.
    pub respawn_protection_secs: u64,
    /// Post-teleport protection duration in seconds.
    pub teleport_protection_secs: u64,
}

impl Default for AntiKillAbuseConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_kills: 5,
            time_limit_secs: 20,
            warn_before: true,
            commands_on_abuse: vec!["kick {player} &cKill Abuse Is Not Allowed!".to_owned()],
            respawn_protection_secs: 3,
            teleport_protection_secs: 0,
        }
    }
}

/// Flags for abilities disabled when entering PvP combat.
#[derive(Clone, Debug)]
pub struct DisableOnHitConfig {
    /// Disable flight on combat hit.
    pub fly: bool,
    /// Restore flight when combat ends.
    pub restore_fly: bool,
    /// Force non-Survival players to Survival on hit.
    pub game_mode: bool,
    /// Disable disguises on hit.
    pub disguise: bool,
    /// Disable god mode on hit.
    pub god_mode: bool,
    /// Cancel elytra gliding on hit.
    pub elytra: bool,
    /// Strip invisibility potions on hit.
    pub invisibility: bool,
}

impl Default for DisableOnHitConfig {
    fn default() -> Self {
        Self {
            fly: true,
            restore_fly: true,
            game_mode: true,
            disguise: true,
            god_mode: true,
            elytra: false,
            invisibility: false,
        }
    }
}

/// Full configuration parsed from `PvPManager/config.yml`.
#[derive(Clone, Debug)]
pub struct PvpConfig {
    /// Command list executed when tagged.
    pub commands_on_tag: Vec<String>,
    /// Command list executed when untagged.
    pub commands_on_untag: Vec<String>,
    /// Whether `PvP Toggle.State Cooldown` is enabled.
    pub state_cooldown_enabled: bool,
    /// Delay in seconds before `/pvp` toggle takes effect.
    pub state_cooldown_secs: u64,
    /// Whether global PvP is enabled (toggled by `/pvpglobal on|off`).
    pub global_pvp_enabled: bool,
    /// Auto-soup healing amount (`0` = disabled).
    pub auto_soup_health: f64,
    /// Whether `Combat Tag.Actions Blocked.EnderPearls` is enabled.
    pub block_ender_pearls: bool,
    /// Whether `Combat Tag.Actions Blocked.ChorusFruits` is enabled.
    pub block_chorus_fruits: bool,
    /// Whether `Combat Tag.Actions Blocked.Eat` is enabled.
    pub block_eat: bool,
    /// Whether `Combat Tag.Actions Blocked.Open Inventory` is enabled.
    pub block_open_inventory: bool,
    /// Whether `Combat Tag.Actions Blocked.Enter Portal` is enabled.
    pub block_enter_portal: bool,
    /// Whether `Newbie Protection.Block Place Blocks` is enabled.
    pub newbie_block_place: bool,
    /// Whether `Newbie Protection.Block Break Blocks` is enabled.
    pub newbie_block_break: bool,
    /// Locale identifier (e.g. `"EN"`).
    pub locale: String,
    /// Auto-respawn players on death.
    pub auto_respawn: bool,
    /// Count all deaths while combat-tagged as PvP deaths.
    pub deaths_while_tagged_count_pvp: bool,
    /// Lowercased world names where `pvpcontrol` has no effect.
    pub world_exclusions: HashSet<String>,

    /// Whether combat tagging is enabled.
    pub combat_tag_enabled: bool,
    /// Combat tag duration in seconds.
    pub combat_tag_time_secs: u64,
    /// Apply glowing effect while combat-tagged.
    pub combat_tag_glowing: bool,
    /// Untag killer when killing their tagged enemy.
    pub untag_on_kill: bool,
    /// Allow players to self-tag.
    pub self_tag: bool,
    /// Renew tag when throwing an ender pearl.
    pub ender_pearl_renews_tag: bool,
    /// Renew tag when using a wind charge.
    pub wind_charge_renews_tag: bool,
    /// Close inventory when tagged.
    pub close_inventory_on_tag: bool,
    /// Fair 1v1 duel mode.
    pub duel_mode: bool,
    /// Action bar display config.
    pub action_bar: ActionBarConfig,
    /// Block placing blocks during combat.
    pub block_place_in_combat: bool,
    /// Block breaking blocks during combat.
    pub block_break_in_combat: bool,
    /// Block teleports during combat.
    pub block_teleport_in_combat: bool,
    /// Block elytra gliding during combat.
    pub block_elytra_gliding: bool,
    /// Combat command filter.
    pub combat_commands: CombatCommandsConfig,
    /// Anti-combat-log punishment settings.
    pub combat_log: CombatLogConfig,

    /// Default PvP toggle state for new players.
    pub default_pvp: bool,
    /// Cooldown in seconds between `/pvp` toggles.
    pub pvp_toggle_cooldown_secs: u64,

    /// Whether newbie protection is enabled.
    pub newbie_enabled: bool,
    /// Duration of newbie protection in seconds.
    pub newbie_time_secs: u64,
    /// Allow players to remove newbie protection via `/newbie disable`.
    pub newbie_allow_player_disable: bool,
    /// Protect newbies from all damage (including PvE).
    pub newbie_protect_from_everything: bool,
    /// Commands blocked while under newbie protection.
    pub newbie_command_blacklist: HashSet<String>,

    /// Vault economy reward on PvP kill (`<= 1.0` percentage of victim balance, `> 1.0` flat).
    pub kill_money_reward: f64,
    /// Vault economy penalty on PvP death (`<= 1.0` percentage of victim balance, `> 1.0` flat).
    pub kill_money_penalty: f64,
    /// Steal reward directly from victim's balance.
    pub kill_money_steal: bool,
    /// Anti-kill-abuse config.
    pub anti_kill_abuse: AntiKillAbuseConfig,

    /// Abilities disabled on hit.
    pub disable_on_hit: DisableOnHitConfig,
    /// Send protection denials to action bar instead of chat.
    pub protection_messages_to_actionbar: bool,
    /// Ignore zero-damage hits (snowballs, eggs, etc.).
    pub ignore_no_damage_hits: bool,

    /// PlaceholderAPI boolean format for `true`.
    pub bool_true: String,
    /// PlaceholderAPI boolean format for `false`.
    pub bool_false: String,
    /// Debug logging flag.
    pub debug_mode: bool,
    /// Schema config version from `config.yml`.
    pub config_version: u32,
    /// Schema database version from `config.yml`.
    pub database_version: u32,
}

impl Default for PvpConfig {
    fn default() -> Self {
        Self {
            commands_on_tag: Vec::new(),
            commands_on_untag: Vec::new(),
            state_cooldown_enabled: false,
            state_cooldown_secs: 30,
            global_pvp_enabled: true,
            auto_soup_health: 0.0,
            block_ender_pearls: false,
            block_chorus_fruits: false,
            block_eat: false,
            block_open_inventory: false,
            block_enter_portal: true,
            newbie_block_place: false,
            newbie_block_break: false,
            locale: "EN".to_owned(),
            auto_respawn: true,
            deaths_while_tagged_count_pvp: true,
            world_exclusions: HashSet::new(),
            combat_tag_enabled: true,
            combat_tag_time_secs: 15,
            combat_tag_glowing: true,
            untag_on_kill: false,
            self_tag: false,
            ender_pearl_renews_tag: true,
            wind_charge_renews_tag: true,
            close_inventory_on_tag: true,
            duel_mode: false,
            action_bar: ActionBarConfig::default(),
            block_place_in_combat: false,
            block_break_in_combat: false,
            block_teleport_in_combat: true,
            block_elytra_gliding: false,
            combat_commands: CombatCommandsConfig::default(),
            combat_log: CombatLogConfig::default(),
            default_pvp: true,
            pvp_toggle_cooldown_secs: 15,
            newbie_enabled: true,
            newbie_time_secs: 600,
            newbie_allow_player_disable: true,
            newbie_protect_from_everything: false,
            newbie_command_blacklist: HashSet::new(),
            kill_money_reward: 0.0,
            kill_money_penalty: 0.0,
            kill_money_steal: false,
            anti_kill_abuse: AntiKillAbuseConfig::default(),
            disable_on_hit: DisableOnHitConfig::default(),
            protection_messages_to_actionbar: true,
            ignore_no_damage_hits: true,
            bool_true: "#6fc93e✓".to_owned(),
            bool_false: "#c9453e✗".to_owned(),
            debug_mode: false,
            config_version: 208,
            database_version: 2,
        }
    }
}

impl PvpConfig {
    /// Returns `true` if the world name is listed in `General Settings.World Exclusions`.
    #[must_use]
    pub fn is_world_excluded(&self, world_name: &str) -> bool {
        let lower = world_name.trim().to_ascii_lowercase();
        self.world_exclusions.contains(&lower)
    }
}

/// Target display channel parsed from a `messages.properties` value prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageTarget {
    /// Deliver in chat (default or `!chat`).
    Chat,
    /// Deliver to the player's action bar (`!actionbar`).
    ActionBar,
}

/// Parsed message ready to be sent to a player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormattedMessage {
    /// Chat vs action bar channel.
    pub target: MessageTarget,
    /// Rendered message text with placeholders expanded.
    pub text: String,
}

/// Key/value map loaded from `messages.properties`.
#[derive(Clone, Debug)]
pub struct Messages {
    entries: HashMap<String, String>,
}

impl Default for Messages {
    fn default() -> Self {
        let mut entries = HashMap::new();
        entries.insert("Prefix".to_owned(), "&#992222&lPvP &#FF5555➤".to_owned());
        entries.insert(
            "PvP_Disabled".to_owned(),
            "{prefix} &aPvP disabled! You are now protected".to_owned(),
        );
        entries.insert(
            "PvP_Enabled".to_owned(),
            "{prefix} &cPvP enabled! You can now attack and be attacked".to_owned(),
        );
        entries.insert(
            "Attack_Denied_You".to_owned(),
            "!actionbar {prefix} &#c9453eYou have PvP protection!".to_owned(),
        );
        entries.insert(
            "Attack_Denied_Other".to_owned(),
            "!actionbar {prefix} &f{player} &#c9453ehas PvP protection!".to_owned(),
        );
        entries.insert(
            "Tagged_Attacker".to_owned(),
            "{prefix} &7You tagged &f{player}&7! Do not log out!".to_owned(),
        );
        entries.insert(
            "Tagged_Defender".to_owned(),
            "{prefix} &7Tagged by &f{player}&7! Do not log out!".to_owned(),
        );
        entries.insert(
            "Out_Of_Combat".to_owned(),
            "{prefix} &aYou are no longer in combat".to_owned(),
        );
        entries.insert(
            "Out_Of_Combat_ActionBar".to_owned(),
            "&aYou are no longer in combat".to_owned(),
        );
        entries.insert(
            "Command_Denied_InCombat".to_owned(),
            "{prefix} &cCommand denied! You are still in combat!".to_owned(),
        );
        entries.insert(
            "Newbie_Protection".to_owned(),
            "{prefix} &aWelcome! You are protected against PvP for &e{time}".to_owned(),
        );
        entries.insert(
            "Newbie_Protection_End".to_owned(),
            "{prefix} &6Your PvP protection expired! You can be attacked!".to_owned(),
        );
        entries.insert(
            "Newbie_Protection_Removed".to_owned(),
            "{prefix} &aYou removed your PvP protection! Be careful".to_owned(),
        );
        entries.insert(
            "Newbie_Protection_On_Hit".to_owned(),
            "{prefix} &#c9453eYou have PvP protection! Remove it with &f/newbie disable".to_owned(),
        );
        entries.insert(
            "Newbie_Protection_Attacker".to_owned(),
            "!actionbar {prefix} &f{player} &#c9453ehas Newbie protection!".to_owned(),
        );
        entries.insert(
            "World_Protection".to_owned(),
            "!actionbar {prefix} &#c9453ePvP is disabled in this world!".to_owned(),
        );
        entries.insert(
            "Error_Permission".to_owned(),
            "&cYou don't have permission!".to_owned(),
        );
        entries.insert(
            "Error_Player_Not_Found".to_owned(),
            "&cPlayer not found: &f{player}".to_owned(),
        );
        entries.insert(
            "Error_Not_Player".to_owned(),
            "&cThis command is only available for players".to_owned(),
        );
        entries.insert(
            "Error_PvP_Cooldown".to_owned(),
            "{prefix} &cYou can't toggle PvP yet! Wait &e{time}".to_owned(),
        );
        entries.insert(
            "Error_PvPToggle_ForcePvP".to_owned(),
            "{prefix} &cYou are blocked from disabling PvP".to_owned(),
        );
        entries.insert(
            "Error_PvPToggle_NoPvP".to_owned(),
            "{prefix} &cYou are blocked from enabling PvP".to_owned(),
        );
        entries.insert(
            "Error_Not_Newbie".to_owned(),
            "{prefix} &cYou are not a newbie!".to_owned(),
        );
        entries.insert(
            "Kill_Abuse_Warning".to_owned(),
            "{prefix} &cYou will be punished if you kill this player again! Please stop.".to_owned(),
        );
        entries.insert(
            "Tag_Timeleft".to_owned(),
            "&7You are in combat for another &e{time}".to_owned(),
        );
        entries.insert(
            "Tag_Not_In_Combat".to_owned(),
            "&7You are currently not in combat".to_owned(),
        );
        entries.insert("Enabled".to_owned(), "#6fc93eEnabled".to_owned());
        entries.insert("Disabled".to_owned(), "#c9453eDisabled".to_owned());
        Self { entries }
    }
}

impl Messages {
    /// Parses a Java `.properties` file string.
    #[must_use]
    pub fn parse_properties(raw: &str) -> Self {
        let mut msg = Self::default();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                continue;
            }
            if let Some((key, val)) = trimmed.split_once('=') {
                let k = key.trim();
                if k.is_empty() {
                    continue;
                }
                let v = unescape_properties(val.trim_start());
                msg.entries.insert(k.to_owned(), v);
            }
        }
        msg
    }

    /// Returns the raw entry for `key`, if present.
    #[must_use]
    pub fn raw(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    /// Returns the total number of loaded message entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no message entries are loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the configured `{prefix}` string.
    #[must_use]
    pub fn prefix(&self) -> &str {
        self.entries
            .get("Prefix")
            .map(String::as_str)
            .unwrap_or("&#992222&lPvP &#FF5555➤")
    }

    /// Formats `key` with `{prefix}` and custom replacements, returning `None` if disabled/empty.
    #[must_use]
    pub fn format(&self, key: &str, replacements: &[(&str, &str)]) -> Option<FormattedMessage> {
        let raw = self.entries.get(key)?.trim();
        if raw.is_empty() {
            return None;
        }
        let (target, body) = if let Some(rest) = raw.strip_prefix("!actionbar") {
            (MessageTarget::ActionBar, rest.trim_start())
        } else if let Some(rest) = raw.strip_prefix("!chat") {
            (MessageTarget::Chat, rest.trim_start())
        } else {
            (MessageTarget::Chat, raw)
        };
        let mut text = body.replace("{prefix}", self.prefix());
        for (k, v) in replacements {
            let token = format!("{{{k}}}");
            text = text.replace(&token, v);
        }
        Some(FormattedMessage { target, text })
    }
}

fn unescape_properties(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(' ') => out.push(' '),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Optional plugin hooks loaded from `plugin-hooks.yml`.
#[derive(Clone, Debug, Default)]
pub struct PluginHooksConfig {
    /// Protect AFK players from PvP (CMI / Essentials).
    pub protect_afk: bool,
    /// Disable PvP protection if player has a bounty.
    pub no_protection_with_bounty: bool,
    /// Disable PvP protection if in a faction/town/lands war.
    pub no_protection_in_war: bool,
    /// Show combat prefix/suffix in TAB.
    pub tab_show_in_tab: bool,
    /// Show combat prefix/suffix above player head.
    pub tab_show_above_player: bool,
}

/// Resolves sibling `../PvPManager/` if it contains `config.yml`, else `data_dir`.
#[must_use]
pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
    if let Some(parent) = data_dir.parent() {
        let sibling = parent.join("PvPManager");
        if sibling.join("config.yml").is_file() || sibling.join("database.db").is_file() {
            return sibling;
        }
    }
    data_dir.to_path_buf()
}

/// Loads `config.yml`, `messages.properties`, and `plugin-hooks.yml` from sibling
/// `../PvPManager/` when present, falling back to `data_dir`.
#[must_use]
pub fn load_from_disk(data_dir: &Path) -> LoadedConfig {
    let dir = resolve_config_dir(data_dir);
    load_from_dir(&dir)
}

/// Loads configuration files directly from `dir`.
#[must_use]
pub fn load_from_dir(dir: &Path) -> LoadedConfig {
    let mut warnings = Vec::new();
    let cfg_path = dir.join("config.yml");
    let config = if cfg_path.is_file() {
        match fs::read_to_string(&cfg_path) {
            Ok(raw) => match parse_config_yaml(&raw) {
                Ok(c) => c,
                Err(e) => {
                    warnings.push(format!("failed to parse {}: {e}", cfg_path.display()));
                    PvpConfig::default()
                }
            },
            Err(e) => {
                warnings.push(format!("failed to read {}: {e}", cfg_path.display()));
                PvpConfig::default()
            }
        }
    } else {
        PvpConfig::default()
    };

    let msg_path = dir.join("messages.properties");
    let messages = if msg_path.is_file() {
        match fs::read_to_string(&msg_path) {
            Ok(raw) => Messages::parse_properties(&raw),
            Err(e) => {
                warnings.push(format!("failed to read {}: {e}", msg_path.display()));
                Messages::default()
            }
        }
    } else {
        Messages::default()
    };

    let hooks_path = dir.join("plugin-hooks.yml");
    let hooks = if hooks_path.is_file() {
        match fs::read_to_string(&hooks_path) {
            Ok(raw) => parse_hooks_yaml(&raw),
            Err(e) => {
                warnings.push(format!("failed to read {}: {e}", hooks_path.display()));
                PluginHooksConfig::default()
            }
        }
    } else {
        PluginHooksConfig::default()
    };

    LoadedConfig {
        config_dir: dir.to_path_buf(),
        config,
        messages,
        hooks,
        warnings,
    }
}

/// Parses a `PvPManager/config.yml` YAML string into [`PvpConfig`].
pub fn parse_config_yaml(raw: &str) -> Result<PvpConfig, serde_yaml::Error> {
    let doc: Value = serde_yaml::from_str(raw)?;
    let mut cfg = PvpConfig::default();

    if let Some(general) = get_map(&doc, &["General Settings"]) {
        if let Some(s) = get_str(general, &["Locale"]) {
            cfg.locale = s;
        }
        if let Some(b) = get_bool(general, &["Auto Respawn"]) {
            cfg.auto_respawn = b;
        }
        if let Some(b) = get_bool(general, &["Deaths While Tagged Count PvP"]) {
            cfg.deaths_while_tagged_count_pvp = b;
        }
        if let Some(list) = get_str_list(general, &["World Exclusions"]) {
            cfg.world_exclusions = list.into_iter().map(|w| w.to_ascii_lowercase()).collect();
        }
    }

    if let Some(ct) = get_map(&doc, &["Combat Tag"]) {
        if let Some(b) = get_bool(ct, &["Enabled"]) {
            cfg.combat_tag_enabled = b;
        }
        if let Some(n) = get_u64(ct, &["Time"]) {
            cfg.combat_tag_time_secs = n;
        }
        if let Some(b) = get_bool(ct, &["Glowing"]) {
            cfg.combat_tag_glowing = b;
        }
        if let Some(b) = get_bool(ct, &["Untag On Kill"]) {
            cfg.untag_on_kill = b;
        }
        if let Some(b) = get_bool(ct, &["Self Tag"]) {
            cfg.self_tag = b;
        }
        if let Some(b) = get_bool(ct, &["EnderPearl Renews Tag"]) {
            cfg.ender_pearl_renews_tag = b;
        }
        if let Some(b) = get_bool(ct, &["WindCharge Renews Tag"]) {
            cfg.wind_charge_renews_tag = b;
        }
        if let Some(b) = get_bool(ct, &["Close Inventory On Tag"]) {
            cfg.close_inventory_on_tag = b;
        }
        if let Some(b) = get_bool(ct, &["Duel Mode"]) {
            cfg.duel_mode = b;
        }
        if let Some(list) = get_str_list(ct, &["Commands On Tag"]) {
            cfg.commands_on_tag = list
                .into_iter()
                .filter(|c| !c.contains("examplecommand"))
                .collect();
        }
        if let Some(list) = get_str_list(ct, &["Commands On Untag"]) {
            cfg.commands_on_untag = list
                .into_iter()
                .filter(|c| !c.contains("examplecommand"))
                .collect();
        }
        if let Some(ab) = get_map(ct, &["Display", "Action Bar"]) {
            if let Some(b) = get_bool(ab, &["Enabled"]) {
                cfg.action_bar.enabled = b;
            }
            if let Some(s) = get_str(ab, &["Message"]) {
                cfg.action_bar.message = s;
            }
            if let Some(s) = get_str(ab, &["Symbol"]) {
                cfg.action_bar.symbol = s;
            }
            if let Some(n) = get_u64(ab, &["Total Bars"]) {
                cfg.action_bar.total_bars = usize::try_from(n).unwrap_or(20).clamp(1, 60);
            }
        }
        if let Some(blk) = get_map(ct, &["Actions Blocked"]) {
            if let Some(b) = get_bool(blk, &["Place Blocks"]) {
                cfg.block_place_in_combat = b;
            }
            if let Some(b) = get_bool(blk, &["Break Blocks"]) {
                cfg.block_break_in_combat = b;
            }
            if let Some(b) = get_bool(blk, &["Teleport"]) {
                cfg.block_teleport_in_combat = b;
            }
            if let Some(b) = get_bool(blk, &["EnderPearls"]) {
                cfg.block_ender_pearls = b;
            }
            if let Some(b) = get_bool(blk, &["ChorusFruits"]) {
                cfg.block_chorus_fruits = b;
            }
            if let Some(b) = get_bool(blk, &["Eat"]) {
                cfg.block_eat = b;
            }
            if let Some(b) = get_bool(blk, &["Open Inventory"]) {
                cfg.block_open_inventory = b;
            }
            if let Some(b) = get_bool(blk, &["Enter Portal"]) {
                cfg.block_enter_portal = b;
            }
            if let Some(b) = get_bool(blk, &["Elytra", "Block Gliding"]) {
                cfg.block_elytra_gliding = b;
            }
            if let Some(cmds) = get_map(blk, &["Commands"]) {
                if let Some(b) = get_bool(cmds, &["Enabled"]) {
                    cfg.combat_commands.enabled = b;
                }
                if let Some(b) = get_bool(cmds, &["Whitelist"]) {
                    cfg.combat_commands.whitelist = b;
                }
                if let Some(list) = get_str_list(cmds, &["Command List"]) {
                    cfg.combat_commands.command_list = list
                        .into_iter()
                        .map(|c| c.trim().trim_start_matches('/').to_ascii_lowercase())
                        .collect();
                }
            }
        }
    }

    if let Some(cl) = get_map(&doc, &["Combat Log Punishments"]) {
        if let Some(f) = get_f64(cl, &["Money Penalty"]) {
            cfg.combat_log.money_penalty = f;
        }
        if let Some(b) = get_bool(cl, &["Kill on Logout", "Enabled"]) {
            cfg.combat_log.kill_on_logout = b;
        }
        if let Some(b) = get_bool(cl, &["Kill on Logout", "Player Drops", "Inventory"]) {
            cfg.combat_log.drop_inventory = b;
        }
        if let Some(b) = get_bool(cl, &["Kill on Logout", "Player Drops", "Experience"]) {
            cfg.combat_log.drop_experience = b;
        }
        if let Some(b) = get_bool(cl, &["Kill on Logout", "Player Drops", "Armor"]) {
            cfg.combat_log.drop_armor = b;
        }
        if let Some(b) = get_bool(cl, &["Punish On Kick", "Enabled"]) {
            cfg.combat_log.punish_on_kick = b;
        }
        if let Some(list) = get_str_list(cl, &["Commands On Combat Log"]) {
            cfg.combat_log.commands_on_combat_log = list;
        }
    }

    if let Some(pt) = get_map(&doc, &["PvP Toggle"]) {
        if let Some(b) = get_bool(pt, &["Default PvP"]) {
            cfg.default_pvp = b;
        }
        if let Some(n) = get_u64(pt, &["Cooldown"]) {
            cfg.pvp_toggle_cooldown_secs = n;
        }
        if let Some(b) = get_bool(pt, &["State Cooldown", "Enabled"]) {
            cfg.state_cooldown_enabled = b;
        }
        if let Some(n) = get_u64(pt, &["State Cooldown", "Time"]) {
            cfg.state_cooldown_secs = n;
        }
    }

    if let Some(nb) = get_map(&doc, &["Newbie Protection"]) {
        if let Some(b) = get_bool(nb, &["Enabled"]) {
            cfg.newbie_enabled = b;
        }
        if let Some(n) = get_u64(nb, &["Time"]) {
            cfg.newbie_time_secs = n;
        }
        if let Some(b) = get_bool(nb, &["Allow Player Disable"]) {
            cfg.newbie_allow_player_disable = b;
        }
        if let Some(b) = get_bool(nb, &["Protect From Everything"]) {
            cfg.newbie_protect_from_everything = b;
        }
        if let Some(b) = get_bool(nb, &["Block Place Blocks"]) {
            cfg.newbie_block_place = b;
        }
        if let Some(b) = get_bool(nb, &["Block Break Blocks"]) {
            cfg.newbie_block_break = b;
        }
        if let Some(list) = get_str_list(nb, &["Command Blacklist"]) {
            cfg.newbie_command_blacklist = list
                .into_iter()
                .map(|c| c.trim().trim_start_matches('/').to_ascii_lowercase())
                .collect();
        }
    }

    if let Some(pk) = get_map(&doc, &["Player Kills"]) {
        if let Some(f) = get_f64(pk, &["Money Reward"]) {
            cfg.kill_money_reward = f;
        }
        if let Some(f) = get_f64(pk, &["Money Penalty"]) {
            cfg.kill_money_penalty = f;
        }
        if let Some(b) = get_bool(pk, &["Money Steal"]) {
            cfg.kill_money_steal = b;
        }
        if let Some(aka) = get_map(pk, &["Anti Kill Abuse"]) {
            if let Some(b) = get_bool(aka, &["Enabled"]) {
                cfg.anti_kill_abuse.enabled = b;
            }
            if let Some(n) = get_u64(aka, &["Max Kills"]) {
                cfg.anti_kill_abuse.max_kills = u32::try_from(n).unwrap_or(u32::MAX);
            }
            if let Some(n) = get_u64(aka, &["Time Limit"]) {
                cfg.anti_kill_abuse.time_limit_secs = n;
            }
            if let Some(b) = get_bool(aka, &["Warn Before"]) {
                cfg.anti_kill_abuse.warn_before = b;
            }
            if let Some(list) = get_str_list(aka, &["Commands on Abuse"]) {
                cfg.anti_kill_abuse.commands_on_abuse = list;
            }
            if let Some(n) = get_u64(aka, &["Respawn Protection"]) {
                cfg.anti_kill_abuse.respawn_protection_secs = n;
            }
            if let Some(n) = get_u64(aka, &["Teleport Protection"]) {
                cfg.anti_kill_abuse.teleport_protection_secs = n;
            }
        }
    }

    if let Some(os) = get_map(&doc, &["Other Settings"]) {
        if let Some(b) = get_bool(os, &["Ignore No Damage Hits"]) {
            cfg.ignore_no_damage_hits = b;
        }
        if let Some(b) = get_bool(os, &["Protection Messages to Action Bar"]) {
            cfg.protection_messages_to_actionbar = b;
        }
        if let Some(f) = get_f64(os, &["Auto Soup", "Health"]) {
            cfg.auto_soup_health = f;
        }
    }

    if let Some(dh) = get_map(&doc, &["Disable On Hit"]) {
        if let Some(b) = get_bool(dh, &["Fly"]) {
            cfg.disable_on_hit.fly = b;
        }
        if let Some(b) = get_bool(dh, &["Restore Fly"]) {
            cfg.disable_on_hit.restore_fly = b;
        }
        if let Some(b) = get_bool(dh, &["GameMode"]) {
            cfg.disable_on_hit.game_mode = b;
        }
        if let Some(b) = get_bool(dh, &["Disguise"]) {
            cfg.disable_on_hit.disguise = b;
        }
        if let Some(b) = get_bool(dh, &["GodMode"]) {
            cfg.disable_on_hit.god_mode = b;
        }
        if let Some(b) = get_bool(dh, &["Elytra"]) {
            cfg.disable_on_hit.elytra = b;
        }
        if let Some(b) = get_bool(dh, &["Invisibility"]) {
            cfg.disable_on_hit.invisibility = b;
        }
    }

    if let Some(s) = get_str(&doc, &["Placeholders", "Boolean Format", "True"]) {
        cfg.bool_true = s;
    }
    if let Some(s) = get_str(&doc, &["Placeholders", "Boolean Format", "False"]) {
        cfg.bool_false = s;
    }
    if let Some(b) = get_bool(&doc, &["Debug Mode"]) {
        cfg.debug_mode = b;
    }
    if let Some(n) = get_u64(&doc, &["Config Version"]) {
        cfg.config_version = u32::try_from(n).unwrap_or(cfg.config_version);
    }
    if let Some(n) = get_u64(&doc, &["Database Version"]) {
        cfg.database_version = u32::try_from(n).unwrap_or(cfg.database_version);
    }

    Ok(cfg)
}

/// Parses `plugin-hooks.yml` (returns defaults on malformed input).
#[must_use]
pub fn parse_hooks_yaml(raw: &str) -> PluginHooksConfig {
    let mut hooks = PluginHooksConfig::default();
    let Ok(doc) = serde_yaml::from_str::<Value>(raw) else {
        return hooks;
    };
    if let Some(ph) = get_map(&doc, &["Plugin Hooks"]) {
        hooks.protect_afk = get_bool(ph, &["CMI", "Protect AFK"]).unwrap_or(false)
            || get_bool(ph, &["Essentials", "Protect AFK"]).unwrap_or(false);
        hooks.no_protection_with_bounty =
            get_bool(ph, &["BountyHunters", "No Protection With Bounty"]).unwrap_or(false)
                || get_bool(ph, &["NotBounties", "No Protection With Bounty"]).unwrap_or(false);
        hooks.no_protection_in_war = get_bool(ph, &["Lands", "No Protection In War"])
            .unwrap_or(false)
            || get_bool(ph, &["Kingdoms", "No Protection In War"]).unwrap_or(false)
            || get_bool(ph, &["SimpleClans", "No Protection In War"]).unwrap_or(false)
            || get_bool(ph, &["Towny", "No Protection In War"]).unwrap_or(false)
            || get_bool(ph, &["HuskTowns", "No Protection In War"]).unwrap_or(false);
        hooks.tab_show_in_tab = get_bool(ph, &["TAB", "Show In Tab"]).unwrap_or(false);
        hooks.tab_show_above_player = get_bool(ph, &["TAB", "Show Above Player"]).unwrap_or(false);
    }
    hooks
}

fn get_map<'a>(root: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = root;
    for key in path {
        cur = cur.get(*key)?;
    }
    if cur.is_mapping() { Some(cur) } else { None }
}

fn get_val<'a>(root: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = root;
    for key in path {
        cur = cur.get(*key)?;
    }
    Some(cur)
}

fn get_str(root: &Value, path: &[&str]) -> Option<String> {
    get_val(root, path)?.as_str().map(str::to_owned)
}

fn get_bool(root: &Value, path: &[&str]) -> Option<bool> {
    get_val(root, path)?.as_bool()
}

fn get_u64(root: &Value, path: &[&str]) -> Option<u64> {
    let v = get_val(root, path)?;
    v.as_u64()
        .or_else(|| v.as_i64().and_then(|i| u64::try_from(i).ok()))
}

fn get_f64(root: &Value, path: &[&str]) -> Option<f64> {
    let v = get_val(root, path)?;
    v.as_f64()
        .or_else(|| v.as_i64().map(|i| i as f64))
        .or_else(|| v.as_u64().map(|u| u as f64))
}

fn get_str_list(root: &Value, path: &[&str]) -> Option<Vec<String>> {
    let seq = get_val(root, path)?.as_sequence()?;
    Some(
        seq.iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
    )
}

/// Formats a duration in seconds as human-readable text (`1m 30s`, `45s`, `2h 10m`).
#[must_use]
pub fn format_duration_secs(secs: u64) -> String {
    if secs == 0 {
        return "0s".to_owned();
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let rem = secs % 60;
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if mins > 0 {
        parts.push(format!("{mins}m"));
    }
    if rem > 0 || parts.is_empty() {
        parts.push(format!("{rem}s"));
    }
    parts.join(" ")
}

/// Converts `&#RRGGBB` / `#RRGGBB` hex tokens and legacy `&` color codes into `§` codes
/// suitable for `Text::legacy`.
#[must_use]
pub fn colorize_legacy(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '&' && i + 7 < chars.len() && chars[i + 1] == '#' {
            let hex_slice = &chars[i + 2..i + 8];
            if hex_slice.iter().all(|c| c.is_ascii_hexdigit()) {
                out.push('§');
                out.push('x');
                for c in hex_slice {
                    out.push('§');
                    out.push(c.to_ascii_lowercase());
                }
                i += 8;
                continue;
            }
        }
        if chars[i] == '#' && i + 6 < chars.len() {
            let hex_slice = &chars[i + 1..i + 7];
            if hex_slice.iter().all(|c| c.is_ascii_hexdigit()) {
                out.push('§');
                out.push('x');
                for c in hex_slice {
                    out.push('§');
                    out.push(c.to_ascii_lowercase());
                }
                i += 7;
                continue;
            }
        }
        if chars[i] == '&' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if matches!(
                next.to_ascii_lowercase(),
                '0'..='9' | 'a'..='f' | 'k'..='o' | 'r'
            ) {
                out.push('§');
                out.push(next.to_ascii_lowercase());
                i += 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}
