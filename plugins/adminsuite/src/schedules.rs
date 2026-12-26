//! CMI Schedules engine (`CMI/Settings/Schedules.yml`).
//!
//! Supports interval (`Delay`) and calendar (`PerformOn` with `Month`/`Day`/`Hour`/`Minute`/
//! `Second`/`FirstMonthDay`/`LastMonthDay`) triggers, `Randomize`, `DuplicateRandomize`,
//! `SingleLinear`, `MinPlayers`/`MaxPlayers`, `MinPlayersCommands`, and specialized commands
//! (`;;`, `broadcast!`, `msg!`, `actionbar!`, `title!`, `subtitle!`, `kickall!`, `delay! <secs>`,
//! `[randomPlayer]`, `[allPlayers]`, `%rand/a-b%`).

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{Datelike, Local, NaiveDateTime, Timelike, Weekday};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_yaml::Value;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Owner, Player, scheduler};

/// Day matcher inside `PerformOn`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DaySpec {
    /// Day of month (1..=31).
    MonthDay(u32),
    /// Day of week (`Monday`..`Sunday`).
    Weekday(u32),
}

/// Single `PerformOn` calendar trigger frame.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerformOnFrame {
    /// Month (1..=12).
    pub month: Option<u32>,
    /// Day of month or weekday.
    pub day: Option<DaySpec>,
    /// First matching weekday of the month (`FirstMonthDay: tuesday`).
    pub first_month_day: Option<u32>,
    /// Last matching weekday of the month (`LastMonthDay: friday`).
    pub last_month_day: Option<u32>,
    /// Hour (0..=23).
    pub hour: Option<u32>,
    /// Minute (0..=59).
    pub minute: Option<u32>,
    /// Second (0..=59).
    pub second: Option<u32>,
}

impl PerformOnFrame {
    /// Returns `true` if `dt` matches this calendar trigger frame.
    #[must_use]
    pub fn matches(&self, dt: &NaiveDateTime) -> bool {
        if let Some(m) = self.month
            && dt.month() != m
        {
            return false;
        }
        if let Some(ref day) = self.day {
            match *day {
                DaySpec::MonthDay(d) if dt.day() != d => return false,
                DaySpec::Weekday(wd) if dt.weekday().num_days_from_monday() != wd => return false,
                _ => {}
            }
        }
        if let Some(wd) = self.first_month_day
            && (dt.weekday().num_days_from_monday() != wd || dt.day() > 7)
        {
            return false;
        }
        if let Some(wd) = self.last_month_day {
            if dt.weekday().num_days_from_monday() != wd {
                return false;
            }
            let next_week = dt.date() + chrono::Duration::days(7);
            if next_week.month() == dt.month() {
                return false;
            }
        }
        if let Some(h) = self.hour
            && dt.hour() != h
        {
            return false;
        }
        if let Some(min) = self.minute {
            if dt.minute() != min {
                return false;
            }
        } else if self.hour.is_some() && dt.minute() != 0 {
            return false;
        }
        if let Some(sec) = self.second {
            if dt.second() != sec {
                return false;
            }
        } else if (self.hour.is_some() || self.minute.is_some()) && dt.second() != 0 {
            return false;
        }
        true
    }
}

/// Schedule definition parsed from `Settings/Schedules.yml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleDef {
    /// Schedule key name.
    pub name: String,
    /// Enabled toggle.
    pub enabled: bool,
    /// Interval delay in seconds (`0` if PerformOn-only).
    pub delay_secs: u64,
    /// Repeat after triggering.
    pub repeat: bool,
    /// Randomize without repeats until exhausted.
    pub randomize: bool,
    /// Randomize allowing repeats.
    pub duplicate_randomize: bool,
    /// Linear single-command stepping.
    pub single_linear: bool,
    /// Minimum online players required.
    pub min_players: Option<usize>,
    /// Maximum online players allowed.
    pub max_players: Option<usize>,
    /// Commands executed when online count < `min_players`.
    pub min_players_commands: Vec<String>,
    /// Log feedback when skipped.
    pub feedback: bool,
    /// Calendar trigger frames (`PerformOn`).
    pub perform_on: Vec<PerformOnFrame>,
    /// Raw command entries.
    pub commands: Vec<String>,
}

/// Parsed specialized command action produced by [`tokenize_schedule_commands`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleAction {
    /// Delay subsequent commands by `secs` seconds.
    Delay(u64),
    /// Broadcast message to all players.
    Broadcast(String),
    /// Direct message `(target, text)`.
    Msg(String, String),
    /// Action bar to all players.
    ActionBar(String),
    /// Title to all players.
    Title(String),
    /// Subtitle to all players.
    Subtitle(String),
    /// Kick all online players with reason.
    KickAll(String),
    /// Execute console command line.
    Console(String),
}

/// Tokenizes CMI schedule command lines (splitting `;;` and parsing specialized prefixes).
#[must_use]
pub fn tokenize_schedule_commands(lines: &[String]) -> Vec<ScheduleAction> {
    let mut actions = Vec::new();
    for line in lines {
        for segment in line.split(";;") {
            let trimmed = segment.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("delay!") {
                if let Ok(secs) = rest.trim().parse::<u64>() {
                    actions.push(ScheduleAction::Delay(secs));
                }
            } else if let Some(rest) = trimmed.strip_prefix("broadcast!") {
                actions.push(ScheduleAction::Broadcast(rest.trim().to_owned()));
            } else if let Some(rest) = trimmed.strip_prefix("msg!") {
                let mut parts = rest.trim().splitn(2, char::is_whitespace);
                if let (Some(target), Some(msg)) = (parts.next(), parts.next()) {
                    actions.push(ScheduleAction::Msg(
                        target.trim().to_owned(),
                        msg.trim().to_owned(),
                    ));
                }
            } else if let Some(rest) = trimmed.strip_prefix("actionbar!") {
                actions.push(ScheduleAction::ActionBar(rest.trim().to_owned()));
            } else if let Some(rest) = trimmed.strip_prefix("title!") {
                actions.push(ScheduleAction::Title(rest.trim().to_owned()));
            } else if let Some(rest) = trimmed.strip_prefix("subtitle!") {
                actions.push(ScheduleAction::Subtitle(rest.trim().to_owned()));
            } else if let Some(rest) = trimmed.strip_prefix("kickall!") {
                actions.push(ScheduleAction::KickAll(rest.trim().to_owned()));
            } else {
                actions.push(ScheduleAction::Console(trimmed.to_owned()));
            }
        }
    }
    actions
}

/// Expands `%rand/min-max%` tokens deterministically using `seed`.
#[must_use]
pub fn expand_rand_tokens(input: &str, mut seed: u64) -> String {
    let mut out = input.to_owned();
    while let Some(start) = out.find("%rand/") {
        let rest = &out[start + 6..];
        let Some(end) = rest.find('%') else {
            break;
        };
        let body = &rest[..end];
        let replacement = if let Some((a_s, b_s)) = body.split_once('-')
            && let (Ok(a), Ok(b)) = (a_s.trim().parse::<i64>(), b_s.trim().parse::<i64>())
        {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            let span = (hi - lo).unsigned_abs().saturating_add(1);
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let picked = lo + (seed % span) as i64;
            picked.to_string()
        } else {
            "1".to_owned()
        };
        out.replace_range(start..start + 6 + end + 1, &replacement);
    }
    out
}

#[derive(Clone, Debug, Default)]
struct ScheduleRuntime {
    last_run_epoch: i64,
    next_index: usize,
    used_indices: Vec<usize>,
    fired_once: bool,
}

/// Runtime manager executing CMI schedules on a 1-second timer.
#[derive(Debug)]
pub struct ScheduleManager {
    source_dir: std::path::PathBuf,
    schedules: RwLock<BTreeMap<String, ScheduleDef>>,
    runtime: RwLock<BTreeMap<String, ScheduleRuntime>>,
}

impl ScheduleManager {
    /// Loads `Settings/Schedules.yml` from `source_dir`.
    #[must_use]
    pub fn load(source_dir: &Path) -> Self {
        let defs = load_schedules_yaml(&source_dir.join("Settings").join("Schedules.yml"));
        Self {
            source_dir: source_dir.to_path_buf(),
            schedules: RwLock::new(defs),
            runtime: RwLock::new(BTreeMap::new()),
        }
    }

    /// Reloads `Settings/Schedules.yml`.
    pub fn reload(&self) -> usize {
        let defs = load_schedules_yaml(&self.source_dir.join("Settings").join("Schedules.yml"));
        let n = defs.len();
        *self.schedules.write() = defs;
        self.runtime.write().clear();
        n
    }

    /// Lists all schedules.
    #[must_use]
    pub fn list(&self) -> Vec<ScheduleDef> {
        self.schedules.read().values().cloned().collect()
    }

    /// Gets a schedule by name (case-insensitive).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<ScheduleDef> {
        self.schedules.read().get(&name.to_ascii_lowercase()).cloned()
    }

    /// Enables or disables a schedule at runtime.
    pub fn set_enabled(&self, name: &str, enabled: bool) -> bool {
        let key = name.to_ascii_lowercase();
        if let Some(s) = self.schedules.write().get_mut(&key) {
            s.enabled = enabled;
            return true;
        }
        false
    }

    /// Evaluates one 1-second tick against `now_local` and executes any due schedules.
    pub fn tick_once(&self, now_local: NaiveDateTime, epoch_secs: i64) {
        let defs: Vec<ScheduleDef> = self
            .schedules
            .read()
            .values()
            .filter(|s| s.enabled)
            .cloned()
            .collect();

        for def in defs {
            let key = def.name.to_ascii_lowercase();
            let should_fire = {
                let mut rt_map = self.runtime.write();
                let rt = rt_map.entry(key.clone()).or_default();
                if !def.repeat && rt.fired_once {
                    false
                } else if !def.perform_on.is_empty() {
                    let matched = def.perform_on.iter().any(|f| f.matches(&now_local));
                    if matched && rt.last_run_epoch != epoch_secs {
                        rt.last_run_epoch = epoch_secs;
                        rt.fired_once = true;
                        true
                    } else {
                        false
                    }
                } else if def.delay_secs > 0 {
                    if rt.last_run_epoch == 0 {
                        rt.last_run_epoch = epoch_secs;
                        false
                    } else if epoch_secs - rt.last_run_epoch >= def.delay_secs as i64 {
                        rt.last_run_epoch = epoch_secs;
                        rt.fired_once = true;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if should_fire {
                self.execute_schedule(&def);
            }
        }
    }

    /// Executes a schedule immediately (also used by `/cmi schedule run <name>`).
    pub fn execute_schedule(&self, def: &ScheduleDef) {
        let online = Player::online().unwrap_or_default();
        let count = online.len();
        if let Some(min_p) = def.min_players
            && count < min_p
        {
            if !def.min_players_commands.is_empty() {
                dispatch_actions(&tokenize_schedule_commands(&def.min_players_commands), &online);
            }
            return;
        }
        if let Some(max_p) = def.max_players
            && count > max_p
        {
            return;
        }
        if def.commands.is_empty() {
            return;
        }
        let selected: Vec<String> = if def.single_linear || def.randomize || def.duplicate_randomize {
            let key = def.name.to_ascii_lowercase();
            let mut rt_map = self.runtime.write();
            let rt = rt_map.entry(key).or_default();
            let len = def.commands.len();
            let idx = if def.single_linear {
                let i = rt.next_index % len;
                rt.next_index = (i + 1) % len;
                i
            } else if def.duplicate_randomize {
                (chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0) as usize) % len
            } else {
                if rt.used_indices.len() >= len {
                    rt.used_indices.clear();
                }
                let avail: Vec<usize> = (0..len).filter(|i| !rt.used_indices.contains(i)).collect();
                let pick = avail
                    .get((chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0) as usize) % avail.len().max(1))
                    .copied()
                    .unwrap_or(0);
                rt.used_indices.push(pick);
                pick
            };
            vec![def.commands[idx].clone()]
        } else {
            def.commands.clone()
        };

        let actions = tokenize_schedule_commands(&selected);
        dispatch_actions(&actions, &online);
    }

    /// Starts the background 1-second timer scheduler on Soulshale's Global owner.
    pub fn start_scheduler(self: &std::sync::Arc<Self>) -> Result<scheduler::TaskId> {
        let mgr = std::sync::Arc::clone(self);
        scheduler::every(Owner::Global, 20, 20, move |_ctx| {
            let now = Local::now();
            mgr.tick_once(now.naive_local(), now.timestamp());
            Ok(())
        })
    }
}

fn dispatch_actions(actions: &[ScheduleAction], online: &[Player]) {
    let names: Vec<String> = online
        .iter()
        .filter_map(|p| p.name().ok())
        .collect();
    let seed_base = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(1) as u64;
    let random_player = if names.is_empty() {
        String::new()
    } else {
        names[(seed_base as usize) % names.len()].clone()
    };

    let mut acc_delay_ticks: u64 = 0;
    for (idx, action) in actions.iter().enumerate() {
        if let ScheduleAction::Delay(secs) = action {
            acc_delay_ticks = acc_delay_ticks.saturating_add(secs.saturating_mul(20));
            continue;
        }
        let act = action.clone();
        let rp = random_player.clone();
        let all_names = names.clone();
        let seed = seed_base.wrapping_add(idx as u64);
        let run = move || {
            let expand = |s: &str| {
                expand_rand_tokens(&s.replace("[randomPlayer]", &rp), seed)
            };
            match act {
                ScheduleAction::Delay(_) => {}
                ScheduleAction::Broadcast(msg) => {
                    let _ = soulshale_plugin::server::broadcast(Text::legacy(&expand(&msg)));
                }
                ScheduleAction::Msg(target, msg) => {
                    let t = expand(&target);
                    let m = expand(&msg);
                    if let Ok(p) = Player::find(&t) {
                        let _ = p.send(Text::legacy(&m));
                    }
                }
                ScheduleAction::ActionBar(msg) => {
                    let text = Text::legacy(&expand(&msg));
                    for p in Player::online().unwrap_or_default() {
                        let _ = p.action_bar(text.clone());
                    }
                }
                ScheduleAction::Title(msg) => {
                    let t = Text::legacy(&expand(&msg));
                    let sub = Text::plain("");
                    for p in Player::online().unwrap_or_default() {
                        let _ = p.title(&t, &sub, 10, 60, 10);
                    }
                }
                ScheduleAction::Subtitle(msg) => {
                    let t = Text::plain("");
                    let sub = Text::legacy(&expand(&msg));
                    for p in Player::online().unwrap_or_default() {
                        let _ = p.title(&t, &sub, 10, 60, 10);
                    }
                }
                ScheduleAction::KickAll(reason) => {
                    let r = Text::legacy(&expand(&reason));
                    for p in Player::online().unwrap_or_default() {
                        let _ = p.kick(r.clone());
                    }
                }
                ScheduleAction::Console(cmd) => {
                    if cmd.contains("[allPlayers]") {
                        for name in &all_names {
                            let expanded = expand(&cmd.replace("[allPlayers]", name));
                            let _ = soulshale_plugin::run_console(&expanded);
                        }
                    } else {
                        let expanded = expand(&cmd);
                        let _ = soulshale_plugin::run_console(&expanded);
                    }
                }
            }
        };

        if acc_delay_ticks == 0 {
            run();
        } else {
            let _ = scheduler::run_on(Owner::Global, acc_delay_ticks, move |_ctx| {
                run();
                Ok(())
            });
        }
    }
}

/// Parses CMI's `Settings/Schedules.yml` file.
#[must_use]
pub fn load_schedules_yaml(path: &Path) -> BTreeMap<String, ScheduleDef> {
    let mut map = BTreeMap::new();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return map;
    };
    if raw.trim().is_empty() {
        return map;
    }
    let Ok(Value::Mapping(root)) = serde_yaml::from_str::<Value>(&raw) else {
        return map;
    };
    for (k, v) in root {
        let Some(name) = k.as_str() else {
            continue;
        };
        let Some(m) = v.as_mapping() else {
            continue;
        };
        let enabled = get_bool(m, "Enabled").unwrap_or(false);
        let delay_secs = get_u64(m, "Delay").unwrap_or(0);
        let repeat = get_bool(m, "Repeat").unwrap_or(true);
        let randomize = get_bool(m, "Randomize").unwrap_or(false);
        let duplicate_randomize = get_bool(m, "DuplicateRandomize").unwrap_or(false);
        let single_linear = get_bool(m, "SingleLinear").unwrap_or(false);
        let min_players = get_u64(m, "MinPlayers").map(|n| n as usize);
        let max_players = get_u64(m, "MaxPlayers").map(|n| n as usize);
        let feedback = get_bool(m, "FeedBack")
            .or_else(|| get_bool(m, "Feedback"))
            .unwrap_or(true);
        let min_players_commands = get_str_list(m, "MinPlayersCommands");
        let commands = get_str_list(m, "Commands");
        let perform_on = parse_perform_on(m.get(Value::String("PerformOn".to_owned())));

        map.insert(
            name.to_ascii_lowercase(),
            ScheduleDef {
                name: name.to_owned(),
                enabled,
                delay_secs,
                repeat,
                randomize,
                duplicate_randomize,
                single_linear,
                min_players,
                max_players,
                min_players_commands,
                feedback,
                perform_on,
                commands,
            },
        );
    }
    map
}

fn parse_perform_on(val: Option<&Value>) -> Vec<PerformOnFrame> {
    let mut out = Vec::new();
    match val {
        Some(Value::Sequence(seq)) => {
            for item in seq {
                if let Some(m) = item.as_mapping() {
                    out.push(parse_frame(m));
                }
            }
        }
        Some(Value::Mapping(map)) => {
            for (_, v) in map {
                if let Some(m) = v.as_mapping() {
                    out.push(parse_frame(m));
                }
            }
        }
        _ => {}
    }
    out
}

fn parse_frame(m: &serde_yaml::Mapping) -> PerformOnFrame {
    let day = m.get(Value::String("Day".to_owned())).and_then(|v| {
        if let Some(n) = v.as_u64() {
            Some(DaySpec::MonthDay(n as u32))
        } else if let Some(s) = v.as_str() {
            if let Ok(n) = s.trim().parse::<u32>() {
                Some(DaySpec::MonthDay(n))
            } else {
                parse_weekday(s).map(DaySpec::Weekday)
            }
        } else {
            None
        }
    });
    let first_month_day = m
        .get(Value::String("FirstMonthDay".to_owned()))
        .and_then(Value::as_str)
        .and_then(parse_weekday);
    let last_month_day = m
        .get(Value::String("LastMonthDay".to_owned()))
        .and_then(Value::as_str)
        .and_then(parse_weekday);

    PerformOnFrame {
        month: get_u64(m, "Month").map(|n| n as u32),
        day,
        first_month_day,
        last_month_day,
        hour: get_u64(m, "Hour").map(|n| n as u32),
        minute: get_u64(m, "Minute").map(|n| n as u32),
        second: get_u64(m, "Second").map(|n| n as u32),
    }
}

fn parse_weekday(s: &str) -> Option<u32> {
    let wd = match s.trim().to_ascii_lowercase().as_str() {
        "monday" | "mon" => Weekday::Mon,
        "tuesday" | "tue" => Weekday::Tue,
        "wednesday" | "wed" => Weekday::Wed,
        "thursday" | "thu" => Weekday::Thu,
        "friday" | "fri" => Weekday::Fri,
        "saturday" | "sat" => Weekday::Sat,
        "sunday" | "sun" => Weekday::Sun,
        _ => return None,
    };
    Some(wd.num_days_from_monday())
}

fn get_bool(m: &serde_yaml::Mapping, key: &str) -> Option<bool> {
    m.get(Value::String(key.to_owned()))?.as_bool()
}

fn get_u64(m: &serde_yaml::Mapping, key: &str) -> Option<u64> {
    let v = m.get(Value::String(key.to_owned()))?;
    v.as_u64()
        .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn get_str_list(m: &serde_yaml::Mapping, key: &str) -> Vec<String> {
    m.get(Value::String(key.to_owned()))
        .and_then(Value::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
