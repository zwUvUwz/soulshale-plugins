//! Script discovery, compilation, hot-reload, error isolation, and event/command/timer dispatch.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use parking_lot::RwLock;
use rhai::{AST, CallFnOptions, Dynamic, Engine, Scope};

use crate::host::{HostBridge, ScriptCapabilities, ScriptRegistrations, build_engine_with_caps, run_ast_init};
use crate::storage::VarStore;
use crate::util::normalize_script_name;

/// Canonical status of a discovered `.rhai` script file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptStatus {
    /// Active, compiled, and registered.
    Active,
    /// Filename starts with `-` (skipped on load, just like Skript).
    Disabled,
    /// Failed to compile or run top-level registration (isolated from other scripts).
    Error(String),
}

/// Snapshot of a loaded or discovered script for `/scriptcore list` and `/scriptcore info`.
#[derive(Clone, Debug)]
pub struct ScriptInfo {
    /// Logical script name (without leading `-` and trailing `.rhai`).
    pub name: String,
    /// File name on disk (e.g. `welcome.rhai` or `-bounce-boots.rhai`).
    pub file_name: String,
    /// Full path to the `.rhai` file.
    pub path: PathBuf,
    /// Current status.
    pub status: ScriptStatus,
    /// Compile + init time in microseconds.
    pub compile_us: u128,
    /// Registered event handlers `(event_name, fn_name)`.
    pub events: Vec<(String, String)>,
    /// Registered commands `(cmd_name, perm, fn_name)`.
    pub commands: Vec<(String, String, String)>,
    /// Registered periodic timers `(period_ticks, fn_name)`.
    pub timers: Vec<(u64, String)>,
    /// Total invocations executed against this script since load.
    pub call_count: u64,
    /// Last runtime error encountered (if any).
    pub last_error: Option<String>,
}

/// Internal runtime handle for an active compiled script.
struct LoadedScript {
    info: ScriptInfo,
    engine: Engine,
    ast: AST,
    calls: AtomicU64,
    last_error: RwLock<Option<String>>,
}

impl std::fmt::Debug for LoadedScript {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedScript")
            .field("name", &self.info.name)
            .field("status", &self.info.status)
            .field("events", &self.info.events)
            .field("commands", &self.info.commands)
            .field("timers", &self.info.timers)
            .finish()
    }
}

/// Result of reloading one or all scripts.
#[derive(Clone, Debug, Default)]
pub struct ReloadReport {
    /// Number of active scripts successfully loaded.
    pub active: usize,
    /// Number of `-prefix` disabled scripts skipped.
    pub disabled: usize,
    /// Failed scripts with `(name, error_message)`.
    pub errors: Vec<(String, String)>,
    /// Total reload duration in microseconds.
    pub elapsed_us: u128,
}

#[derive(Debug, Default)]
struct Registry {
    scripts: HashMap<String, Arc<LoadedScript>>,
    discovered: Vec<ScriptInfo>,
    events: HashMap<String, Vec<(Arc<LoadedScript>, String)>>,
    commands: HashMap<String, (Arc<LoadedScript>, String, String)>,
    timers: Vec<(Arc<LoadedScript>, u64, String)>,
}

/// Bit positions for known script events in [`ScriptManager::event_mask`].
#[inline]
fn event_bit(name: &str) -> Option<u32> {
    Some(match name {
        "join" => 1 << 0,
        "quit" => 1 << 1,
        "chat" => 1 << 2,
        "command" => 1 << 3,
        "block_break" => 1 << 4,
        "block_place" => 1 << 5,
        "interact" => 1 << 6,
        "interact_entity" => 1 << 7,
        "damage" => 1 << 8,
        "death" => 1 << 9,
        "respawn" => 1 << 10,
        "move" => 1 << 11,
        "sneak" => 1 << 12,
        "entity_spawn" => 1 << 13,
        "tick" => 1 << 14,
        _ => return None,
    })
}

fn compute_event_mask(reg: &Registry) -> u32 {
    let mut mask = 0u32;
    for (name, handlers) in &reg.events {
        if !handlers.is_empty()
            && let Some(bit) = event_bit(name)
        {
            mask |= bit;
        }
    }
    mask
}

/// Thread-safe Rhai script manager handling discovery, hot-reload, dispatch, and persistence.
#[derive(Debug)]
pub struct ScriptManager {
    data_dir: PathBuf,
    scripts_dir: PathBuf,
    host: Arc<dyn HostBridge>,
    vars: Arc<VarStore>,
    registry: RwLock<Registry>,
    event_mask: AtomicU32,
    has_timers: AtomicBool,
    tick_counter: AtomicU64,
}

impl ScriptManager {
    /// Creates a new [`ScriptManager`] backed by `data_dir/scripts/` and `data_dir/variables.db`.
    pub fn new(
        data_dir: PathBuf,
        host: Arc<dyn HostBridge>,
        vars: Arc<VarStore>,
    ) -> Result<Self, String> {
        let scripts_dir = data_dir.join("scripts");
        std::fs::create_dir_all(&scripts_dir)
            .map_err(|e| format!("failed to create scripts dir {}: {e}", scripts_dir.display()))?;
        Ok(Self {
            data_dir,
            scripts_dir,
            host,
            vars,
            registry: RwLock::new(Registry::default()),
            event_mask: AtomicU32::new(0),
            has_timers: AtomicBool::new(false),
            tick_counter: AtomicU64::new(0),
        })
    }

    /// Returns the plugin data directory path.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Returns the `scripts/` directory path.
    pub fn scripts_dir(&self) -> &Path {
        &self.scripts_dir
    }

    /// Returns the persistent SQLite WAL variable store.
    pub fn vars(&self) -> &Arc<VarStore> {
        &self.vars
    }

    /// Compiles and loads every `.rhai` file in `scripts_dir`.
    /// Files prefixed with `-` are recorded as [`ScriptStatus::Disabled`] and skipped.
    /// Errors in one script are isolated and never affect other scripts.
    pub fn reload_all(&self) -> ReloadReport {
        let start = Instant::now();
        let mut reg = Registry::default();
        let mut report = ReloadReport::default();

        let entries = match std::fs::read_dir(&self.scripts_dir) {
            Ok(rd) => rd,
            Err(e) => {
                report
                    .errors
                    .push(("scripts/".to_owned(), format!("read_dir failed: {e}")));
                report.elapsed_us = start.elapsed().as_micros();
                return report;
            }
        };

        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("rhai"))
            })
            .collect();
        files.sort();

        for path in files {
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned)
            else {
                continue;
            };
            let logical_name = normalize_script_name(&file_name);

            if file_name.starts_with('-') {
                report.disabled += 1;
                reg.discovered.push(ScriptInfo {
                    name: logical_name,
                    file_name,
                    path,
                    status: ScriptStatus::Disabled,
                    compile_us: 0,
                    events: Vec::new(),
                    commands: Vec::new(),
                    timers: Vec::new(),
                    call_count: 0,
                    last_error: None,
                });
                continue;
            }

            match self.compile_one(&logical_name, &file_name, &path) {
                Ok(loaded) => {
                    report.active += 1;
                    let arc = Arc::new(loaded);
                    Self::index_loaded(&mut reg, &arc);
                    reg.discovered.push(arc.info.clone());
                    reg.scripts.insert(logical_name, arc);
                }
                Err(err_box) => {
                    let (info, err_msg) = *err_box;
                    report.errors.push((logical_name, err_msg));
                    reg.discovered.push(info);
                }
            }
        }

        self.sync_flags(&reg);
        *self.registry.write() = reg;
        report.elapsed_us = start.elapsed().as_micros();
        report
    }

    /// Hot-reloads a single script by logical name (or `"all"` / empty for all scripts).
    pub fn reload_one(&self, target: &str) -> Result<ReloadReport, String> {
        let trimmed = target.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
            return Ok(self.reload_all());
        }

        let start = Instant::now();
        let logical_name = normalize_script_name(trimmed);
        let active_path = self.scripts_dir.join(format!("{logical_name}.rhai"));
        let disabled_path = self.scripts_dir.join(format!("-{logical_name}.rhai"));

        if !active_path.is_file() {
            if disabled_path.is_file() {
                return Err(format!(
                    "script '{logical_name}' is disabled (-{logical_name}.rhai); use enable first"
                ));
            }
            return Err(format!("script '{logical_name}' not found in scripts/"));
        }

        let file_name = format!("{logical_name}.rhai");
        let mut report = ReloadReport::default();

        match self.compile_one(&logical_name, &file_name, &active_path) {
            Ok(loaded) => {
                let arc = Arc::new(loaded);
                let mut reg = self.registry.write();
                Self::remove_indexed(&mut reg, &logical_name);
                Self::index_loaded(&mut reg, &arc);
                reg.discovered.push(arc.info.clone());
                reg.discovered.sort_by(|a, b| a.name.cmp(&b.name));
                reg.scripts.insert(logical_name, arc);
                self.sync_flags(&reg);
                report.active = 1;
            }
            Err(err_box) => {
                let (info, err_msg) = *err_box;
                let mut reg = self.registry.write();
                Self::remove_indexed(&mut reg, &logical_name);
                reg.discovered.push(info);
                reg.discovered.sort_by(|a, b| a.name.cmp(&b.name));
                self.sync_flags(&reg);
                report.errors.push((logical_name, err_msg));
            }
        }

        report.elapsed_us = start.elapsed().as_micros();
        Ok(report)
    }

    /// Enables a disabled script by renaming `-name.rhai` → `name.rhai` and loading it immediately.
    pub fn enable_script(&self, name: &str) -> Result<ReloadReport, String> {
        let logical = normalize_script_name(name);
        let disabled_path = self.scripts_dir.join(format!("-{logical}.rhai"));
        let active_path = self.scripts_dir.join(format!("{logical}.rhai"));

        if active_path.is_file() {
            return Err(format!("script '{logical}' is already enabled"));
        }
        if !disabled_path.is_file() {
            return Err(format!("disabled script '-{logical}.rhai' not found"));
        }
        std::fs::rename(&disabled_path, &active_path)
            .map_err(|e| format!("failed to rename -{logical}.rhai -> {logical}.rhai: {e}"))?;
        self.reload_one(&logical)
    }

    /// Disables an active script by unloading it and renaming `name.rhai` → `-name.rhai`.
    pub fn disable_script(&self, name: &str) -> Result<(), String> {
        let logical = normalize_script_name(name);
        let active_path = self.scripts_dir.join(format!("{logical}.rhai"));
        let disabled_path = self.scripts_dir.join(format!("-{logical}.rhai"));

        if disabled_path.is_file() && !active_path.is_file() {
            return Err(format!("script '{logical}' is already disabled"));
        }
        if !active_path.is_file() {
            return Err(format!("active script '{logical}.rhai' not found"));
        }
        std::fs::rename(&active_path, &disabled_path)
            .map_err(|e| format!("failed to rename {logical}.rhai -> -{logical}.rhai: {e}"))?;

        let mut reg = self.registry.write();
        Self::remove_indexed(&mut reg, &logical);
        reg.discovered.push(ScriptInfo {
            name: logical.clone(),
            file_name: format!("-{logical}.rhai"),
            path: disabled_path,
            status: ScriptStatus::Disabled,
            compile_us: 0,
            events: Vec::new(),
            commands: Vec::new(),
            timers: Vec::new(),
            call_count: 0,
            last_error: None,
        });
        reg.discovered.sort_by(|a, b| a.name.cmp(&b.name));
        self.sync_flags(&reg);
        Ok(())
    }

    /// Returns a snapshot of all discovered scripts (active, disabled, and errored).
    pub fn list_scripts(&self) -> Vec<ScriptInfo> {
        let reg = self.registry.read();
        let mut out = reg.discovered.clone();
        for item in &mut out {
            if let Some(loaded) = reg.scripts.get(&item.name) {
                item.call_count = loaded.calls.load(Ordering::Relaxed);
                item.last_error = loaded.last_error.read().clone();
            }
        }
        out
    }

    /// Returns detailed info for a single script by name.
    pub fn script_info(&self, name: &str) -> Option<ScriptInfo> {
        let logical = normalize_script_name(name);
        self.list_scripts().into_iter().find(|s| s.name == logical)
    }

    /// Returns summary counts `(active, disabled, errored)`.
    pub fn counts(&self) -> (usize, usize, usize) {
        let reg = self.registry.read();
        let mut active = 0usize;
        let mut disabled = 0usize;
        let mut errored = 0usize;
        for s in &reg.discovered {
            match s.status {
                ScriptStatus::Active => active += 1,
                ScriptStatus::Disabled => disabled += 1,
                ScriptStatus::Error(_) => errored += 1,
            }
        }
        (active, disabled, errored)
    }

    /// Returns `true` if at least one active script registered a handler for `event_name`.
    /// Lock-free atomic bitmask check for all standard events.
    #[inline]
    pub fn has_event_listeners(&self, event_name: &str) -> bool {
        if let Some(bit) = event_bit(event_name) {
            return (self.event_mask.load(Ordering::Relaxed) & bit) != 0;
        }
        let key = event_name.trim().to_ascii_lowercase();
        let reg = self.registry.read();
        reg.events.get(&key).is_some_and(|v| !v.is_empty())
    }

    fn sync_flags(&self, reg: &Registry) {
        self.event_mask
            .store(compute_event_mask(reg), Ordering::Relaxed);
        self.has_timers
            .store(!reg.timers.is_empty(), Ordering::Relaxed);
    }

    /// Dispatches a named event with `payload` to all registered script handlers.
    /// Returns `true` if any handler returned `false` (indicating cancellation).
    pub fn dispatch_event(&self, event_name: &str, payload: Dynamic) -> bool {
        let key = event_name.trim().to_ascii_lowercase();
        let targets: Vec<(Arc<LoadedScript>, String)> = {
            let reg = self.registry.read();
            reg.events.get(&key).cloned().unwrap_or_default()
        };

        let mut cancelled = false;
        for (script, fn_name) in targets {
            script.calls.fetch_add(1, Ordering::Relaxed);
            let mut scope = Scope::new();
            let opts = CallFnOptions::new().eval_ast(false);
            match script.engine.call_fn_with_options::<Dynamic>(
                opts,
                &mut scope,
                &script.ast,
                &fn_name,
                (payload.clone(),),
            ) {
                Ok(val) => {
                    if let Ok(false) = val.as_bool() {
                        cancelled = true;
                    }
                }
                Err(e) => {
                    let msg = format!("event '{key}' handler '{fn_name}' error: {e}");
                    self.host
                        .log_warn(&format!("[{}] {msg}", script.info.name));
                    *script.last_error.write() = Some(msg);
                }
            }
        }
        cancelled
    }

    /// Dispatches a registered script command if present.
    ///
    /// Returns `None` if no script registered `cmd_name`, or `Some(Ok(msg))` / `Some(Err(err))`
    /// after permission checking and executing the handler.
    pub fn dispatch_command(
        &self,
        cmd_name: &str,
        sender_uuid: &str,
        args: Vec<String>,
    ) -> Option<Result<Dynamic, String>> {
        let key = cmd_name.trim().trim_start_matches('/').to_ascii_lowercase();
        let entry = {
            let reg = self.registry.read();
            reg.commands.get(&key).cloned()
        }?;

        let (script, perm, fn_name) = entry;
        if !perm.is_empty()
            && !sender_uuid.is_empty()
            && !self.host.player_has_perm(sender_uuid, &perm)
        {
            return Some(Err(format!("missing permission '{perm}'")));
        }

        script.calls.fetch_add(1, Ordering::Relaxed);
        let mut scope = Scope::new();
        let opts = CallFnOptions::new().eval_ast(false);
        let args_dyn: rhai::Array = args.into_iter().map(Dynamic::from).collect();
        match script.engine.call_fn_with_options::<Dynamic>(
            opts,
            &mut scope,
            &script.ast,
            &fn_name,
            (sender_uuid.to_owned(), args_dyn),
        ) {
            Ok(val) => Some(Ok(val)),
            Err(e) => {
                let msg = format!("command '/{key}' handler '{fn_name}' error: {e}");
                self.host
                    .log_warn(&format!("[{}] {msg}", script.info.name));
                *script.last_error.write() = Some(msg.clone());
                Some(Err(msg))
            }
        }
    }

    /// Invokes a named Rhai function directly on the script that registered/owns it.
    /// Used by GUI click dispatch (`click_fn_name(player_uuid, slot, button, is_shift)`).
    ///
    /// Returns `Some(Dynamic)` from the first script exporting `fn_name` that succeeds.
    pub fn invoke_function(&self, fn_name: &str, args: Vec<Dynamic>) -> Option<Dynamic> {
        let scripts: Vec<Arc<LoadedScript>> = {
            let reg = self.registry.read();
            reg.scripts.values().cloned().collect()
        };
        let target = fn_name.trim();
        if target.is_empty() {
            return None;
        }
        for script in scripts {
            let mut scope = Scope::new();
            let opts = CallFnOptions::new().eval_ast(false);
            let result = match args.len() {
                0 => script.engine.call_fn_with_options::<Dynamic>(
                    opts,
                    &mut scope,
                    &script.ast,
                    target,
                    (),
                ),
                1 => script.engine.call_fn_with_options::<Dynamic>(
                    opts,
                    &mut scope,
                    &script.ast,
                    target,
                    (args[0].clone(),),
                ),
                2 => script.engine.call_fn_with_options::<Dynamic>(
                    opts,
                    &mut scope,
                    &script.ast,
                    target,
                    (args[0].clone(), args[1].clone()),
                ),
                3 => script.engine.call_fn_with_options::<Dynamic>(
                    opts,
                    &mut scope,
                    &script.ast,
                    target,
                    (args[0].clone(), args[1].clone(), args[2].clone()),
                ),
                4 => script.engine.call_fn_with_options::<Dynamic>(
                    opts,
                    &mut scope,
                    &script.ast,
                    target,
                    (
                        args[0].clone(),
                        args[1].clone(),
                        args[2].clone(),
                        args[3].clone(),
                    ),
                ),
                _ => {
                    return None;
                }
            };
            match result {
                Ok(val) => {
                    script.calls.fetch_add(1, Ordering::Relaxed);
                    return Some(val);
                }
                Err(err) => {
                    // Skip scripts that simply don't define this function name.
                    if matches!(*err, rhai::EvalAltResult::ErrorFunctionNotFound(_, _)) {
                        continue;
                    }
                    let msg = format!("callback '{target}' error: {err}");
                    self.host
                        .log_warn(&format!("[{}] {msg}", script.info.name));
                    *script.last_error.write() = Some(msg);
                    return None;
                }
            }
        }
        None
    }

    /// Returns all currently registered script command names.
    pub fn registered_commands(&self) -> Vec<(String, String)> {
        let reg = self.registry.read();
        let mut out: Vec<(String, String)> = reg
            .commands
            .iter()
            .map(|(cmd, (_, perm, _))| (cmd.clone(), perm.clone()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Advances the global tick counter by 1 and runs due `every_ticks` handlers + `tick` event.
    pub fn on_server_tick(&self) {
        let tick = self.tick_counter.fetch_add(1, Ordering::Relaxed) + 1;
        let has_timers = self.has_timers.load(Ordering::Relaxed);
        let has_tick = self.has_event_listeners("tick");
        if !has_timers && !has_tick {
            return;
        }

        let due_timers: Vec<(Arc<LoadedScript>, String)> = if has_timers {
            let reg = self.registry.read();
            reg.timers
                .iter()
                .filter(|(_, period, _)| *period > 0 && tick.is_multiple_of(*period))
                .map(|(script, _, fn_name)| (Arc::clone(script), fn_name.clone()))
                .collect()
        } else {
            Vec::new()
        };

        for (script, fn_name) in due_timers {
            script.calls.fetch_add(1, Ordering::Relaxed);
            let mut scope = Scope::new();
            let opts = CallFnOptions::new().eval_ast(false);
            if let Err(e) = script.engine.call_fn_with_options::<Dynamic>(
                opts,
                &mut scope,
                &script.ast,
                &fn_name,
                (),
            ) {
                let msg = format!("timer '{fn_name}' error: {e}");
                self.host
                    .log_warn(&format!("[{}] {msg}", script.info.name));
                *script.last_error.write() = Some(msg);
            }
        }

        // Only allocate/dispatch `tick` event if at least one handler subscribed.
        if has_tick {
            let mut map = rhai::Map::new();
            map.insert("tick".into(), Dynamic::from(tick as i64));
            self.dispatch_event("tick", Dynamic::from_map(map));
        }
    }

    fn compile_one(
        &self,
        logical_name: &str,
        file_name: &str,
        path: &Path,
    ) -> Result<LoadedScript, Box<(ScriptInfo, String)>> {
        let start = Instant::now();
        let source = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                let err = format!("read error: {e}");
                return Err(Box::new((
                    ScriptInfo {
                        name: logical_name.to_owned(),
                        file_name: file_name.to_owned(),
                        path: path.to_path_buf(),
                        status: ScriptStatus::Error(err.clone()),
                        compile_us: start.elapsed().as_micros(),
                        events: Vec::new(),
                        commands: Vec::new(),
                        timers: Vec::new(),
                        call_count: 0,
                        last_error: Some(err.clone()),
                    },
                    err,
                )));
            }
        };

        let caps = ScriptCapabilities::from_source(&source);
        let regs = Arc::new(parking_lot::Mutex::new(ScriptRegistrations::default()));
        let engine = build_engine_with_caps(
            Arc::clone(&self.host),
            Arc::clone(&self.vars),
            self.data_dir.clone(),
            Arc::clone(&regs),
            caps,
        );

        let const_scope = extract_top_level_consts(&engine, &source);
        let ast = match engine.compile_with_scope(&const_scope, &source) {
            Ok(ast) => ast,
            Err(e) => {
                let err = format!("syntax error at {}: {e}", e.position());
                return Err(Box::new((
                    ScriptInfo {
                        name: logical_name.to_owned(),
                        file_name: file_name.to_owned(),
                        path: path.to_path_buf(),
                        status: ScriptStatus::Error(err.clone()),
                        compile_us: start.elapsed().as_micros(),
                        events: Vec::new(),
                        commands: Vec::new(),
                        timers: Vec::new(),
                        call_count: 0,
                        last_error: Some(err.clone()),
                    },
                    err,
                )));
            }
        };

        if let Err(err) = run_ast_init(&engine, &ast) {
            let formatted = format!("init error: {err}");
            return Err(Box::new((
                ScriptInfo {
                    name: logical_name.to_owned(),
                    file_name: file_name.to_owned(),
                    path: path.to_path_buf(),
                    status: ScriptStatus::Error(formatted.clone()),
                    compile_us: start.elapsed().as_micros(),
                    events: Vec::new(),
                    commands: Vec::new(),
                    timers: Vec::new(),
                    call_count: 0,
                    last_error: Some(formatted.clone()),
                },
                formatted,
            )));
        }

        let captured = regs.lock().clone();
        let compile_us = start.elapsed().as_micros();
        let info = ScriptInfo {
            name: logical_name.to_owned(),
            file_name: file_name.to_owned(),
            path: path.to_path_buf(),
            status: ScriptStatus::Active,
            compile_us,
            events: captured.events,
            commands: captured.commands,
            timers: captured.timers,
            call_count: 0,
            last_error: None,
        };

        Ok(LoadedScript {
            info,
            engine,
            ast,
            calls: AtomicU64::new(0),
            last_error: RwLock::new(None),
        })
    }

    fn index_loaded(reg: &mut Registry, arc: &Arc<LoadedScript>) {
        for (ev, fn_name) in &arc.info.events {
            reg.events
                .entry(ev.clone())
                .or_default()
                .push((Arc::clone(arc), fn_name.clone()));
        }
        for (cmd, perm, fn_name) in &arc.info.commands {
            reg.commands.insert(
                cmd.clone(),
                (Arc::clone(arc), perm.clone(), fn_name.clone()),
            );
        }
        for (period, fn_name) in &arc.info.timers {
            reg.timers
                .push((Arc::clone(arc), *period, fn_name.clone()));
        }
    }

    fn remove_indexed(reg: &mut Registry, logical_name: &str) {
        reg.scripts.remove(logical_name);
        reg.discovered.retain(|s| s.name != logical_name);
        for handlers in reg.events.values_mut() {
            handlers.retain(|(s, _)| s.info.name != logical_name);
        }
        reg.events.retain(|_, v| !v.is_empty());
        reg.commands.retain(|_, (s, _, _)| s.info.name != logical_name);
        reg.timers.retain(|(s, _, _)| s.info.name != logical_name);
    }
}

/// Extracts top-level `const NAME = ...;` declarations from a `.rhai` source file and
/// evaluates them into a [`Scope`] so `Engine::compile_with_scope` propagates those
/// constants into every `fn` body inside the script (matching user expectations).
fn extract_top_level_consts(engine: &Engine, source: &str) -> Scope<'static> {
    let mut const_chunks = String::new();
    let mut lines = source.lines().peekable();
    let mut brace_depth: i32 = 0;

    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if brace_depth == 0 && trimmed.starts_with("const ") {
            let mut stmt = String::from(line);
            stmt.push('\n');
            let mut stmt_depth = delimiter_delta(line);
            let mut ended = stmt_depth <= 0 && ends_with_semicolon(line);
            while !ended {
                let Some(next_line) = lines.next() else {
                    break;
                };
                stmt.push_str(next_line);
                stmt.push('\n');
                stmt_depth += delimiter_delta(next_line);
                if stmt_depth <= 0 && ends_with_semicolon(next_line) {
                    ended = true;
                }
            }
            const_chunks.push_str(&stmt);
        } else {
            brace_depth = (brace_depth + brace_delta(line)).max(0);
        }
    }

    let mut scope = Scope::new();
    if !const_chunks.is_empty()
        && let Err(e) = engine.eval_with_scope::<Dynamic>(&mut scope, &const_chunks)
    {
        soulshale_plugin::warn!("scriptcore const pre-eval failed: {e}");
    }
    scope
}

fn brace_delta(line: &str) -> i32 {
    let mut delta = 0i32;
    let mut in_str: Option<char> = None;
    let mut prev_escape = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = in_str {
            if prev_escape {
                prev_escape = false;
            } else if c == '\\' {
                prev_escape = true;
            } else if c == q {
                in_str = None;
            }
            continue;
        }
        if c == '/' && chars.peek() == Some(&'/') {
            break;
        }
        match c {
            '"' | '\'' | '`' => in_str = Some(c),
            '{' => delta += 1,
            '}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn delimiter_delta(line: &str) -> i32 {
    let mut delta = 0i32;
    let mut in_str: Option<char> = None;
    let mut prev_escape = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = in_str {
            if prev_escape {
                prev_escape = false;
            } else if c == '\\' {
                prev_escape = true;
            } else if c == q {
                in_str = None;
            }
            continue;
        }
        if c == '/' && chars.peek() == Some(&'/') {
            break;
        }
        match c {
            '"' | '\'' | '`' => in_str = Some(c),
            '{' | '[' | '(' => delta += 1,
            '}' | ']' | ')' => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn ends_with_semicolon(line: &str) -> bool {
    let mut last_non_ws = '\0';
    let mut in_str: Option<char> = None;
    let mut prev_escape = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = in_str {
            if prev_escape {
                prev_escape = false;
            } else if c == '\\' {
                prev_escape = true;
            } else if c == q {
                in_str = None;
                last_non_ws = c;
            }
            continue;
        }
        if c == '/' && chars.peek() == Some(&'/') {
            break;
        }
        match c {
            '"' | '\'' | '`' => {
                in_str = Some(c);
                last_non_ws = c;
            }
            ch if !ch.is_whitespace() => last_non_ws = ch,
            _ => {}
        }
    }
    last_non_ws == ';'
}
