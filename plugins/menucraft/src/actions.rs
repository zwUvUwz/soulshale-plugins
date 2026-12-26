//! DeluxeMenus action parser & executor (all 18 action types + `<delay=T>` + `<chance=N>`).

use rand::Rng;
use regex::Regex;
use std::sync::OnceLock;

/// Supported DeluxeMenus action kinds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Player,
    Console,
    CommandEvent,
    Message,
    Broadcast,
    MiniMessage,
    MiniBroadcast,
    Json,
    Sound,
    BroadcastSound,
    Close,
    Refresh,
    OpenGuiMenu,
    GiveMoney,
    TakeMoney,
    GiveExp,
    TakeExp,
    Meta,
    Connect,
    Unknown(String),
}

/// Parsed single action line with modifiers extracted.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedAction {
    /// Action tag kind.
    pub kind: ActionKind,
    /// Action payload (trimmed, with `<delay=...>` and `<chance=...>` removed).
    pub payload: String,
    /// Optional delay in server ticks (`<delay=20>`).
    pub delay_ticks: u64,
    /// Optional execution probability `0.0..=100.0` (`<chance=50>`).
    pub chance: Option<f64>,
}

fn delay_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<delay=([0-9]+)>").ok())
        .as_ref()
}

fn chance_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<chance=([0-9]+(?:\.[0-9]+)?)>").ok())
        .as_ref()
}

/// Parses a DeluxeMenus action string into [`ParsedAction`].
#[must_use]
pub fn parse_action(raw: &str) -> ParsedAction {
    let mut delay_ticks = 0u64;
    let mut chance = None;

    let after_delay = if let Some(re) = delay_regex() {
        re.replace_all(raw, |caps: &regex::Captures<'_>| {
            if let Ok(t) = caps[1].parse::<u64>() {
                delay_ticks = t;
            }
            ""
        })
        .into_owned()
    } else {
        raw.to_owned()
    };
    let cleaned = if let Some(re) = chance_regex() {
        re.replace_all(&after_delay, |caps: &regex::Captures<'_>| {
            if let Ok(c) = caps[1].parse::<f64>() {
                chance = Some(c.clamp(0.0, 100.0));
            }
            ""
        })
        .into_owned()
    } else {
        after_delay
    };

    let trimmed = cleaned.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((tag, body)) = rest.split_once(']')
    {
        let kind = match tag.trim().to_ascii_lowercase().as_str() {
            "player" => ActionKind::Player,
            "console" => ActionKind::Console,
            "commandevent" => ActionKind::CommandEvent,
            "message" => ActionKind::Message,
            "broadcast" => ActionKind::Broadcast,
            "minimessage" => ActionKind::MiniMessage,
            "minibroadcast" => ActionKind::MiniBroadcast,
            "json" => ActionKind::Json,
            "sound" => ActionKind::Sound,
            "broadcastsound" => ActionKind::BroadcastSound,
            "close" => ActionKind::Close,
            "refresh" => ActionKind::Refresh,
            "openguimenu" | "openmenu" => ActionKind::OpenGuiMenu,
            "givemoney" => ActionKind::GiveMoney,
            "takemoney" => ActionKind::TakeMoney,
            "giveexp" => ActionKind::GiveExp,
            "takeexp" => ActionKind::TakeExp,
            "meta" => ActionKind::Meta,
            "connect" => ActionKind::Connect,
            other => ActionKind::Unknown(other.to_owned()),
        };
        return ParsedAction {
            kind,
            payload: body.trim().to_owned(),
            delay_ticks,
            chance,
        };
    }

    ParsedAction {
        kind: ActionKind::Unknown(String::new()),
        payload: trimmed.to_owned(),
        delay_ticks,
        chance,
    }
}

/// Evaluates whether a `<chance=N>` modifier passes using a random roll in `[0, 100)`.
#[must_use]
pub fn passes_chance(chance: Option<f64>) -> bool {
    match chance {
        None => true,
        Some(c) if c >= 100.0 => true,
        Some(c) if c <= 0.0 => false,
        Some(c) => {
            let roll: f64 = rand::rng().random_range(0.0..100.0);
            roll < c
        }
    }
}

/// Converts a Bukkit/DeluxeMenus sound spec (e.g. `"BLOCK_NOTE_BLOCK_PLING 1.0 1.2"`)
/// into `(minecraft_sound_id, volume, pitch)`.
#[must_use]
pub fn parse_sound_spec(payload: &str) -> (String, f32, f32) {
    let parts: Vec<&str> = payload.split_whitespace().collect();
    let raw_id = parts.first().copied().unwrap_or("");
    let volume = parts
        .get(1)
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(1.0)
        .max(0.0);
    let pitch = parts
        .get(2)
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(1.0)
        .clamp(0.5, 2.0);
    (normalize_sound_id(raw_id), volume, pitch)
}

/// Normalizes a Bukkit sound enum (`BLOCK_NOTE_BLOCK_IRon_XYLOPHonE`) to `minecraft:...`.
#[must_use]
pub fn normalize_sound_id(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return String::new();
    }
    if lower.contains(':') {
        return lower;
    }
    if lower.contains('.') {
        return format!("minecraft:{lower}");
    }
    let mapped = match lower.as_str() {
        "arrow" | "entity_arrow_shoot" => "entity.arrow.shoot",
        "block_note_block_iron_xylophone" | "block_note_block_iron_xylophonek" => {
            "block.note_block.iron_xylophone"
        }
        "block_note_block_bass" => "block.note_block.bass",
        "block_note_block_bell" => "block.note_block.bell",
        "block_note_block_guitar" => "block.note_block.guitar",
        "block_note_block_pling" => "block.note_block.pling",
        "block_note_block_harp" => "block.note_block.harp",
        "block_note_block_chime" => "block.note_block.chime",
        "block_note_block_hat" => "block.note_block.hat",
        "block_note_block_snare" => "block.note_block.snare",
        "block_note_block_basedrum" => "block.note_block.basedrum",
        "block_note_block_flute" => "block.note_block.flute",
        "block_note_block_xylophone" => "block.note_block.xylophone",
        "block_note_block_cow_bell" => "block.note_block.cow_bell",
        "block_note_block_didgeridoo" => "block.note_block.didgeridoo",
        "block_note_block_bit" => "block.note_block.bit",
        "block_note_block_banjo" => "block.note_block.banjo",
        "block_chest_close" => "block.chest.close",
        "block_chest_open" => "block.chest.open",
        "block_wooden_door_open" => "block.wooden_door.open",
        "block_wooden_door_close" => "block.wooden_door.close",
        "block_beacon_activate" => "block.beacon.activate",
        "entity_experience_orb_pickup" => "entity.experience_orb.pickup",
        "entity_player_levelup" => "entity.player.levelup",
        "entity_villager_no" => "entity.villager.no",
        "entity_villager_yes" => "entity.villager.yes",
        "entity_firework_rocket_blast" => "entity.firework_rocket.blast",
        "entity_snow_golem_death" => "entity.snow_golem.death",
        "ui_toast_challenge_complete" => "ui.toast.challenge_complete",
        "ui_button_click" => "ui.button.click",
        other => return format!("minecraft:{}", other.replace('_', ".")),
    };
    format!("minecraft:{mapped}")
}

/// Parses an XP payload like `"100"`, `"5L"`, or `"-2L"` into `(amount, is_levels)`.
#[must_use]
pub fn parse_exp_amount(payload: &str) -> Option<(i64, bool)> {
    let t = payload.trim();
    if let Some(num) = t.strip_suffix('L').or_else(|| t.strip_suffix('l')) {
        num.trim().parse::<i64>().ok().map(|v| (v, true))
    } else {
        t.parse::<i64>().ok().map(|v| (v, false))
    }
}

/// Host callbacks used to execute parsed actions immediately.
pub trait ActionHost {
    fn resolve(&self, text: &str) -> String;
    fn run_player_command(&mut self, cmd: &str);
    fn run_console_command(&mut self, cmd: &str);
    fn run_command_event(&mut self, cmd: &str);
    fn send_legacy_message(&mut self, msg: &str);
    fn broadcast_legacy_message(&mut self, msg: &str);
    fn send_minimessage(&mut self, msg: &str);
    fn broadcast_minimessage(&mut self, msg: &str);
    fn send_json(&mut self, json: &str);
    fn play_sound(&mut self, sound_id: &str, volume: f32, pitch: f32);
    fn broadcast_sound(&mut self, sound_id: &str, volume: f32, pitch: f32);
    fn close_menu(&mut self);
    fn refresh_menu(&mut self);
    fn open_menu(&mut self, menu_name: &str, args: Vec<String>);
    fn give_money(&mut self, amount: f64);
    fn take_money(&mut self, amount: f64);
    fn give_exp(&mut self, amount: i64, levels: bool);
    fn take_exp(&mut self, amount: i64, levels: bool);
    fn meta_op(&mut self, op: &str, key: &str, meta_type: &str, value: &str);
    fn connect_server(&mut self, server: &str);
}

/// Executes a single already-parsed action (ignoring `<delay>` / `<chance>` which callers handle).
pub fn execute_parsed(action: &ParsedAction, host: &mut dyn ActionHost) {
    let payload = host.resolve(&action.payload);
    match &action.kind {
        ActionKind::Player => {
            let cmd = payload.strip_prefix('/').unwrap_or(&payload);
            if !cmd.trim().is_empty() {
                host.run_player_command(cmd.trim());
            }
        }
        ActionKind::Console => {
            let cmd = payload.strip_prefix('/').unwrap_or(&payload);
            if !cmd.trim().is_empty() {
                host.run_console_command(cmd.trim());
            }
        }
        ActionKind::CommandEvent => {
            let cmd = payload.strip_prefix('/').unwrap_or(&payload);
            if !cmd.trim().is_empty() {
                host.run_command_event(cmd.trim());
            }
        }
        ActionKind::Message => host.send_legacy_message(&payload),
        ActionKind::Broadcast => host.broadcast_legacy_message(&payload),
        ActionKind::MiniMessage => host.send_minimessage(&payload),
        ActionKind::MiniBroadcast => host.broadcast_minimessage(&payload),
        ActionKind::Json => host.send_json(&payload),
        ActionKind::Sound => {
            let (id, vol, pitch) = parse_sound_spec(&payload);
            if !id.is_empty() {
                host.play_sound(&id, vol, pitch);
            }
        }
        ActionKind::BroadcastSound => {
            let (id, vol, pitch) = parse_sound_spec(&payload);
            if !id.is_empty() {
                host.broadcast_sound(&id, vol, pitch);
            }
        }
        ActionKind::Close => host.close_menu(),
        ActionKind::Refresh => host.refresh_menu(),
        ActionKind::OpenGuiMenu => {
            let mut parts = payload.split_whitespace();
            if let Some(menu_name) = parts.next() {
                let args: Vec<String> = parts.map(str::to_owned).collect();
                host.open_menu(menu_name, args);
            }
        }
        ActionKind::GiveMoney => {
            if let Ok(amt) = payload.trim().replace(',', "").parse::<f64>()
                && amt.is_finite()
                && amt > 0.0
            {
                host.give_money(amt);
            }
        }
        ActionKind::TakeMoney => {
            if let Ok(amt) = payload.trim().replace(',', "").parse::<f64>()
                && amt.is_finite()
                && amt > 0.0
            {
                host.take_money(amt);
            }
        }
        ActionKind::GiveExp => {
            if let Some((amt, is_lvl)) = parse_exp_amount(&payload) {
                host.give_exp(amt, is_lvl);
            }
        }
        ActionKind::TakeExp => {
            if let Some((amt, is_lvl)) = parse_exp_amount(&payload) {
                host.take_exp(amt, is_lvl);
            }
        }
        ActionKind::Meta => {
            // Syntax: [meta] <set|add|subtract|remove> <key> [type] [value...]
            let parts: Vec<&str> = payload.split_whitespace().collect();
            if let (Some(op), Some(key)) = (parts.first(), parts.get(1)) {
                let meta_type = parts.get(2).copied().unwrap_or("STRING");
                let value = if parts.len() > 3 {
                    parts[3..].join(" ")
                } else {
                    String::new()
                };
                host.meta_op(op, key, meta_type, &value);
            }
        }
        ActionKind::Connect => {
            if !payload.trim().is_empty() {
                host.connect_server(payload.trim());
            }
        }
        ActionKind::Unknown(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct LogHost {
        log: Vec<String>,
    }

    impl ActionHost for LogHost {
        fn resolve(&self, text: &str) -> String {
            text.replace("%player_name%", "Alice")
        }
        fn run_player_command(&mut self, cmd: &str) {
            self.log.push(format!("player:{cmd}"));
        }
        fn run_console_command(&mut self, cmd: &str) {
            self.log.push(format!("console:{cmd}"));
        }
        fn run_command_event(&mut self, cmd: &str) {
            self.log.push(format!("cmdevent:{cmd}"));
        }
        fn send_legacy_message(&mut self, msg: &str) {
            self.log.push(format!("msg:{msg}"));
        }
        fn broadcast_legacy_message(&mut self, msg: &str) {
            self.log.push(format!("bcast:{msg}"));
        }
        fn send_minimessage(&mut self, msg: &str) {
            self.log.push(format!("mini:{msg}"));
        }
        fn broadcast_minimessage(&mut self, msg: &str) {
            self.log.push(format!("mbcast:{msg}"));
        }
        fn send_json(&mut self, json: &str) {
            self.log.push(format!("json:{json}"));
        }
        fn play_sound(&mut self, sound_id: &str, vol: f32, pitch: f32) {
            self.log.push(format!("sound:{sound_id}:{vol}:{pitch}"));
        }
        fn broadcast_sound(&mut self, sound_id: &str, vol: f32, pitch: f32) {
            self.log.push(format!("bsound:{sound_id}:{vol}:{pitch}"));
        }
        fn close_menu(&mut self) {
            self.log.push("close".into());
        }
        fn refresh_menu(&mut self) {
            self.log.push("refresh".into());
        }
        fn open_menu(&mut self, menu_name: &str, args: Vec<String>) {
            self.log.push(format!("open:{menu_name}:{}", args.join(",")));
        }
        fn give_money(&mut self, amount: f64) {
            self.log.push(format!("givemoney:{amount}"));
        }
        fn take_money(&mut self, amount: f64) {
            self.log.push(format!("takemoney:{amount}"));
        }
        fn give_exp(&mut self, amount: i64, levels: bool) {
            self.log.push(format!("giveexp:{amount}:{levels}"));
        }
        fn take_exp(&mut self, amount: i64, levels: bool) {
            self.log.push(format!("takeexp:{amount}:{levels}"));
        }
        fn meta_op(&mut self, op: &str, key: &str, meta_type: &str, value: &str) {
            self.log.push(format!("meta:{op}:{key}:{meta_type}:{value}"));
        }
        fn connect_server(&mut self, server: &str) {
            self.log.push(format!("connect:{server}"));
        }
    }

    #[test]
    fn parses_delay_chance_and_sound_quirks() {
        let a = parse_action("[player] glow_color<delay=20><chance=50.5>");
        assert_eq!(a.kind, ActionKind::Player);
        assert_eq!(a.payload, "glow_color");
        assert_eq!(a.delay_ticks, 20);
        assert_eq!(a.chance, Some(50.5));

        assert!(passes_chance(None));
        assert!(passes_chance(Some(100.0)));
        assert!(!passes_chance(Some(0.0)));

        let (id, vol, pitch) = parse_sound_spec("BLOCK_NOTE_BLOCK_IRon_XYLOPHonE 0.8 1.5");
        assert_eq!(id, "minecraft:block.note_block.iron_xylophone");
        assert!((vol - 0.8).abs() < 1e-5);
        assert!((pitch - 1.5).abs() < 1e-5);

        assert_eq!(
            normalize_sound_id("BLOCK_NOTE_BLOCK_IRON_XYLOPHONEK"),
            "minecraft:block.note_block.iron_xylophone"
        );
        assert_eq!(normalize_sound_id("ARROW"), "minecraft:entity.arrow.shoot");
    }

    #[test]
    fn executes_all_18_action_types() {
        let mut host = LogHost::default();
        let samples = [
            "[player] /spawn %player_name%",
            "[console] give %player_name% diamond 1",
            "[commandevent] warp home",
            "[message] &aHi %player_name%",
            "[broadcast] &eServer msg",
            "[minimessage] <gold>Mini",
            "[minibroadcast] <aqua>All",
            "[json] {\"text\":\"hi\"}",
            "[sound] ENTITY_EXPERIENCE_ORB_PICKUP",
            "[close]",
            "[refresh]",
            "[openguimenu] shop 1",
            "[givemoney] 100.5",
            "[takemoney] 50",
            "[giveexp] 10L",
            "[takeexp] 25",
            "[meta] set tier INTEGER 5",
            "[connect] lobby",
        ];
        for s in samples {
            let p = parse_action(s);
            execute_parsed(&p, &mut host);
        }
        assert_eq!(host.log.len(), 18);
        assert_eq!(host.log[0], "player:spawn Alice");
        assert_eq!(host.log[1], "console:give Alice diamond 1");
        assert_eq!(host.log[8], "sound:minecraft:entity.experience_orb.pickup:1:1");
        assert_eq!(host.log[11], "open:shop:1");
        assert_eq!(host.log[14], "giveexp:10:true");
        assert_eq!(host.log[15], "takeexp:25:false");
        assert_eq!(host.log[16], "meta:set:tier:INTEGER:5");
        assert_eq!(host.log[17], "connect:lobby");
    }
}
