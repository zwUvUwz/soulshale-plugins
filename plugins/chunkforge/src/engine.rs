//! Background pre-generation task engine, adaptive backpressure, and shared runtime state.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use abi_support::i18n::I18n;
use abi_support::menu::{OpenMenuTracker, PlayerKey};
use chrono::Utc;
use parking_lot::RwLock;
use soulshale_plugin::{raw, server};

use crate::gui::GuiSession;
use crate::patterns::{ChunkIterator, Pattern, Selection, load_csv_chunks};
use crate::storage::{
    PluginConfig, StatusSnapshot, TaskLifecycle, TaskRecord, TaskStatusJson, TrimSummaryJson,
    UndoRunJson, delete_task_file, load_all_tasks, load_config, save_config, save_status_json,
    save_task, scan_legacy_chunky_dir,
};
use crate::trim_ops::{find_world_handle, list_world_regions};

/// Pending confirmation action queued by `/chunky cancel` or `/chunky trim`.
#[derive(Clone, Debug)]
pub enum PendingAction {
    CancelWorld(String),
    CancelAll,
}

/// Custom virtual border entry for `/chunky border`.
#[derive(Clone, Debug)]
pub struct BorderSpec {
    pub world: String,
    pub shape: crate::shapes::Shape,
    pub center_x: f64,
    pub center_z: f64,
    pub radius_x: f64,
    pub radius_z: f64,
    pub wrap: bool,
}

/// Shared atomic counters updated directly from chunk completion callbacks.
#[derive(Debug)]
pub struct TaskCounters {
    pub in_flight: AtomicUsize,
    pub processed: AtomicU64,
    pub last_cx: AtomicI32,
    pub last_cz: AtomicI32,
}

impl TaskCounters {
    pub fn new(processed: u64, last_cx: i32, last_cz: i32) -> Self {
        Self {
            in_flight: AtomicUsize::new(0),
            processed: AtomicU64::new(processed),
            last_cx: AtomicI32::new(last_cx),
            last_cz: AtomicI32::new(last_cz),
        }
    }
}

/// Live in-memory task state managed by the background worker.
#[derive(Debug)]
pub struct LiveTask {
    pub record: TaskRecord,
    pub iter: Option<ChunkIterator>,
    pub counters: Arc<TaskCounters>,
    pub dispatched_index: u64,
    pub concurrency: usize,
    pub last_rate_time: Instant,
    pub last_rate_processed: u64,
    pub last_quiet_log: Instant,
    pub started_instant: Option<Instant>,
}

impl LiveTask {
    pub fn from_record(record: TaskRecord, world_regions: Vec<(i32, i32)>) -> Self {
        let counters = Arc::new(TaskCounters::new(
            record.processed,
            record.last_cx,
            record.last_cz,
        ));
        let sel = record.to_selection();
        let csv_coords = if sel.pattern == Pattern::Csv {
            sel.csv_path
                .as_deref()
                .and_then(|p| load_csv_chunks(std::path::Path::new(p)).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let iter = if matches!(record.state, TaskLifecycle::Running | TaskLifecycle::Paused) {
            Some(ChunkIterator::new(sel, record.current_index, csv_coords, world_regions))
        } else {
            None
        };
        let now = Instant::now();
        Self {
            dispatched_index: record.current_index,
            started_instant: (record.state == TaskLifecycle::Running).then_some(now),
            record,
            iter,
            counters,
            concurrency: 8,
            last_rate_time: now,
            last_rate_processed: 0,
            last_quiet_log: now,
        }
    }

    /// Syncs atomic counters into `self.record` and updates smoothed CPS rate & ETA.
    pub fn sync_metrics(&mut self, now: Instant) {
        let proc_now = self.counters.processed.load(Ordering::Relaxed);
        let prev_proc = self.last_rate_processed;
        self.record.processed = proc_now.min(self.record.total.max(proc_now));
        self.record.current_index = self.dispatched_index;
        self.record.last_cx = self.counters.last_cx.load(Ordering::Relaxed);
        self.record.last_cz = self.counters.last_cz.load(Ordering::Relaxed);
        self.record.updated_at = Utc::now().to_rfc3339();

        let dt = now.duration_since(self.last_rate_time).as_secs_f64();
        if dt >= 0.5 {
            let delta = proc_now.saturating_sub(prev_proc) as f64;
            let inst_rate = delta / dt;
            if self.record.rate_cps <= 0.01 {
                self.record.rate_cps = inst_rate;
            } else {
                // Exponential moving average for smooth ETA display.
                self.record.rate_cps = self.record.rate_cps * 0.65 + inst_rate * 0.35;
            }
            if let Some(started) = self.started_instant {
                let run_dt = now.duration_since(started).as_secs_f64();
                self.record.elapsed_secs += run_dt;
                self.started_instant = Some(now);
            }
            self.last_rate_time = now;
            self.last_rate_processed = proc_now;
        }
    }

    /// Builds the JSON telemetry object for `status.json`.
    pub fn to_status_json(&self) -> TaskStatusJson {
        TaskStatusJson {
            world: self.record.world.clone(),
            shape: self.record.shape.as_str().to_owned(),
            pattern: self.record.pattern.as_str().to_owned(),
            state: self.record.state.as_str().to_owned(),
            center_x: self.record.center_x,
            center_z: self.record.center_z,
            radius_x: self.record.radius_x,
            radius_z: self.record.radius_z,
            processed: self.record.processed,
            total: self.record.total,
            percent: self.record.percent(),
            rate_cps: (self.record.rate_cps * 100.0).round() / 100.0,
            eta_secs: self.record.eta_secs(),
            current_cx: self.record.last_cx,
            current_cz: self.record.last_cz,
            elapsed_secs: (self.record.elapsed_secs * 10.0).round() / 10.0,
            concurrency: self.concurrency,
        }
    }
}

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Shared central plugin state owned inside `Arc<SharedState>`.
pub struct SharedState {
    pub data_dir: PathBuf,
    pub i18n: Arc<I18n>,
    pub config: RwLock<PluginConfig>,
    pub selection: RwLock<Selection>,
    pub tasks: RwLock<BTreeMap<String, LiveTask>>,
    pub pending_confirm: RwLock<Option<(PendingAction, Instant)>>,
    pub borders: RwLock<BTreeMap<String, BorderSpec>>,
    pub border_bypass: RwLock<std::collections::HashSet<PlayerKey>>,
    pub last_trim: RwLock<Option<TrimSummaryJson>>,
    pub undo_runs: RwLock<Vec<UndoRunJson>>,
    pub gui_menus: OpenMenuTracker<GuiSession>,
    pub trim_active: AtomicBool,
    pub shutdown: AtomicBool,
    keep_awake_held: AtomicBool,
    pub server_mspt: RwLock<f64>,
    pub server_tps: RwLock<f64>,
    pub trim_busy: AtomicBool,
    pub throttle_reason: RwLock<Option<String>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    pub trim_thread: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for SharedState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedState")
            .field("data_dir", &self.data_dir)
            .field("trim_active", &self.trim_active.load(Ordering::Relaxed))
            .field("shutdown", &self.shutdown.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl SharedState {
    /// Initializes shared state, loading `config.toml`, saved tasks, and legacy Chunky imports.
    pub fn new(data_dir: PathBuf) -> Arc<Self> {
        let mut cfg = load_config(&data_dir);
        let mut records = load_all_tasks(&data_dir);

        // Attempt automatic import from sibling `plugins/Chunky/` if present.
        if let Some(plugins_dir) = data_dir.parent() {
            let legacy_dir = plugins_dir.join("Chunky");
            let existing_worlds: Vec<String> = records.iter().map(|r| r.world.clone()).collect();
            let (legacy_cfg, legacy_tasks) = scan_legacy_chunky_dir(&legacy_dir, &existing_worlds);
            if !data_dir.join("config.toml").exists()
                && let Some(imported_cfg) = legacy_cfg
            {
                cfg = imported_cfg;
                let _ = save_config(&data_dir, &cfg);
            }
            for rec in legacy_tasks {
                let _ = save_task(&data_dir, &rec);
                records.push(rec);
            }
        }

        let mut tasks = BTreeMap::new();
        for mut rec in records {
            if rec.state == TaskLifecycle::Running && !cfg.continue_on_restart {
                rec.state = TaskLifecycle::Paused;
            }
            let name = rec.world.clone();
            tasks.insert(name, LiveTask::from_record(rec, Vec::new()));
        }

        let locale = if cfg.language.trim().is_empty() {
            "vi"
        } else {
            cfg.language.as_str()
        };
        let i18n = Arc::new(I18n::load(
            &data_dir,
            locale,
            &[("en", EN_YML), ("vi", VI_YML)],
        ));

        Arc::new(Self {
            data_dir,
            i18n,
            config: RwLock::new(cfg),
            selection: RwLock::new(Selection::default()),
            tasks: RwLock::new(tasks),
            pending_confirm: RwLock::new(None),
            borders: RwLock::new(BTreeMap::new()),
            border_bypass: RwLock::new(std::collections::HashSet::new()),
            last_trim: RwLock::new(None),
            undo_runs: RwLock::new(Vec::new()),
            gui_menus: OpenMenuTracker::new(),
            trim_active: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            keep_awake_held: AtomicBool::new(false),
            server_mspt: RwLock::new(0.0),
            server_tps: RwLock::new(20.0),
            trim_busy: AtomicBool::new(false),
            throttle_reason: RwLock::new(None),
            worker: Mutex::new(None),
            trim_thread: Mutex::new(None),
        })
    }

    /// Starts the dedicated background pregen worker thread.
    pub fn start_worker(self: &Arc<Self>) {
        let mut guard = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return;
        }
        let state = Arc::clone(self);
        match thread::Builder::new()
            .name("chunkforge-worker".into())
            .spawn(move || worker_loop(state))
        {
            Ok(handle) => *guard = Some(handle),
            Err(e) => soulshale_plugin::warn!("[ChunkForge] failed to start worker thread: {e}"),
        }
    }

    /// Signals shutdown, joins worker and any active trim/restore thread, persists tasks, and releases keep-awake.
    pub fn stop_worker(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let handle = self
            .worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = handle {
            let _ = h.join();
        }
        let trim_handle = self
            .trim_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = trim_handle {
            let _ = h.join();
        }
        self.persist_all_tasks();
        self.write_status_snapshot();
        self.set_keep_awake(false);
    }

    /// Reloads `config.toml` and locale files from disk.
    pub fn reload_config(&self) {
        let cfg = load_config(&self.data_dir);
        let locale = if cfg.language.trim().is_empty() {
            "vi"
        } else {
            cfg.language.as_str()
        };
        self.i18n.set_locale(locale);
        self.i18n.reload();
        *self.config.write() = cfg;
    }

    /// Returns `true` when any pregen task is currently in the `Running` state.
    pub fn any_running(&self) -> bool {
        self.tasks
            .read()
            .values()
            .any(|t| t.record.state == TaskLifecycle::Running)
    }

    /// Updates `Lifecycle::keep_awake` only on state transitions.
    pub fn sync_keep_awake(&self) {
        let need_awake = self.any_running() || self.trim_active.load(Ordering::Relaxed);
        self.set_keep_awake(need_awake);
    }

    fn set_keep_awake(&self, awake: bool) {
        let prev = self.keep_awake_held.swap(awake, Ordering::SeqCst);
        if prev != awake {
            let _ = soulshale_plugin::keep_awake(awake);
        }
    }

    /// Starts (or replaces) a pre-generation task from the given selection.
    pub fn start_task(&self, sel: Selection) -> Result<String, String> {
        if sel.world.trim().is_empty() {
            return Err("World name cannot be empty.".to_owned());
        }
        if sel.radius_x < 0.0 || sel.radius_z < 0.0 {
            return Err("Radius must be non-negative.".to_owned());
        }

        let cfg = self.config.read().clone();
        let csv_coords = if sel.pattern == Pattern::Csv {
            let path = sel
                .csv_path
                .as_deref()
                .ok_or_else(|| "CSV pattern requires a file path.".to_owned())?;
            load_csv_chunks(std::path::Path::new(path))?
        } else {
            Vec::new()
        };
        let world_regions = if sel.pattern == Pattern::World {
            list_world_regions(&sel.world)
        } else {
            Vec::new()
        };

        let total = sel.count_chunks(csv_coords.len());
        let record = TaskRecord::from_selection(&sel, total, cfg.silent, cfg.update_interval);
        let world_name = record.world.clone();
        let _ = save_task(&self.data_dir, &record);

        let mut live = LiveTask {
            counters: Arc::new(TaskCounters::new(0, record.last_cx, record.last_cz)),
            dispatched_index: 0,
            concurrency: cfg.min_concurrency.max(1),
            last_rate_time: Instant::now(),
            last_rate_processed: 0,
            last_quiet_log: Instant::now(),
            started_instant: Some(Instant::now()),
            iter: Some(ChunkIterator::new(sel, 0, csv_coords, world_regions)),
            record,
        };
        live.record.state = TaskLifecycle::Running;

        self.tasks.write().insert(world_name.clone(), live);
        self.sync_keep_awake();
        self.write_status_snapshot();
        Ok(format!(
            "Task started for '{world_name}': {total} chunks."
        ))
    }

    /// Pauses a running task (or all running tasks when `world` is `None`).
    pub fn pause_task(&self, world: Option<&str>) -> Result<String, String> {
        let mut paused = Vec::new();
        {
            let mut tasks = self.tasks.write();
            for (name, task) in tasks.iter_mut() {
                if let Some(target) = world
                    && !name.eq_ignore_ascii_case(target)
                {
                    continue;
                }
                if task.record.state == TaskLifecycle::Running {
                    task.sync_metrics(Instant::now());
                    task.record.state = TaskLifecycle::Paused;
                    task.started_instant = None;
                    let _ = save_task(&self.data_dir, &task.record);
                    paused.push(name.clone());
                }
            }
        }
        self.sync_keep_awake();
        self.write_status_snapshot();
        if paused.is_empty() {
            Err("No running task found to pause.".to_owned())
        } else {
            Ok(format!("Paused task(s): {}", paused.join(", ")))
        }
    }

    /// Resumes a paused task (or all paused tasks when `world` is `None`).
    pub fn continue_task(&self, world: Option<&str>) -> Result<String, String> {
        let mut resumed = Vec::new();
        let mut missing_iter: Vec<(String, TaskRecord)> = Vec::new();

        {
            let mut tasks = self.tasks.write();
            for (name, task) in tasks.iter_mut() {
                if let Some(target) = world
                    && !name.eq_ignore_ascii_case(target)
                {
                    continue;
                }
                if task.record.state == TaskLifecycle::Paused {
                    if task.iter.is_none() {
                        missing_iter.push((name.clone(), task.record.clone()));
                    } else {
                        task.record.state = TaskLifecycle::Running;
                        task.started_instant = Some(Instant::now());
                        task.last_rate_time = Instant::now();
                        task.last_rate_processed = task.counters.processed.load(Ordering::Relaxed);
                        let _ = save_task(&self.data_dir, &task.record);
                        resumed.push(name.clone());
                    }
                }
            }
        }

        for (name, rec) in missing_iter {
            let world_regions = if rec.pattern == Pattern::World {
                list_world_regions(&name)
            } else {
                Vec::new()
            };
            let mut live = LiveTask::from_record(rec, world_regions);
            live.record.state = TaskLifecycle::Running;
            live.started_instant = Some(Instant::now());
            let _ = save_task(&self.data_dir, &live.record);
            self.tasks.write().insert(name.clone(), live);
            resumed.push(name);
        }

        self.sync_keep_awake();
        self.write_status_snapshot();
        if resumed.is_empty() {
            Err("No paused task found to continue.".to_owned())
        } else {
            Ok(format!("Continued task(s): {}", resumed.join(", ")))
        }
    }

    /// Cancels a task immediately (used after `/chunky confirm` or confirmed GUI click).
    pub fn cancel_task_now(&self, world: Option<&str>) -> Result<String, String> {
        let mut cancelled = Vec::new();
        {
            let mut tasks = self.tasks.write();
            let targets: Vec<String> = tasks
                .keys()
                .filter(|name| match world {
                    Some(w) => name.eq_ignore_ascii_case(w),
                    None => true,
                })
                .cloned()
                .collect();

            for name in targets {
                if let Some(mut task) = tasks.remove(&name) {
                    task.sync_metrics(Instant::now());
                    task.record.state = TaskLifecycle::Cancelled;
                    task.iter = None;
                    let _ = save_task(&self.data_dir, &task.record);
                    delete_task_file(&self.data_dir, &name);
                    cancelled.push(name);
                }
            }
        }
        self.sync_keep_awake();
        self.write_status_snapshot();
        if cancelled.is_empty() {
            Err("No active task found to cancel.".to_owned())
        } else {
            Ok(format!("Cancelled task(s): {}", cancelled.join(", ")))
        }
    }

    /// Queues a confirmation action valid for 60 seconds.
    pub fn queue_confirm(&self, action: PendingAction) {
        *self.pending_confirm.write() = Some((action, Instant::now()));
    }

    /// Executes the queued confirmation action if it has not expired.
    pub fn confirm_pending(&self) -> Result<String, String> {
        let pending = self.pending_confirm.write().take();
        let Some((action, created)) = pending else {
            return Err("Nothing to confirm.".to_owned());
        };
        if created.elapsed() > Duration::from_secs(60) {
            return Err("Confirmation expired. Please re-run the command.".to_owned());
        }
        match action {
            PendingAction::CancelWorld(w) => self.cancel_task_now(Some(&w)),
            PendingAction::CancelAll => self.cancel_task_now(None),
        }
    }

    /// Persists all in-memory tasks atomically.
    pub fn persist_all_tasks(&self) {
        let now = Instant::now();
        let mut tasks = self.tasks.write();
        for task in tasks.values_mut() {
            task.sync_metrics(now);
            let _ = save_task(&self.data_dir, &task.record);
        }
    }

    /// Builds a live telemetry snapshot.
    pub fn build_status_snapshot(&self) -> StatusSnapshot {
        let now = Instant::now();
        let mut tasks_out = Vec::new();
        let mut any_running = false;
        let mut active_world = None;

        {
            let mut tasks = self.tasks.write();
            for task in tasks.values_mut() {
                if task.record.state == TaskLifecycle::Running {
                    task.sync_metrics(now);
                    any_running = true;
                    if active_world.is_none() {
                        active_world = Some(task.record.world.clone());
                    }
                }
                tasks_out.push(task.to_status_json());
            }
        }

        if active_world.is_none() {
            active_world = Some(self.selection.read().world.clone());
        }

        StatusSnapshot {
            updated_at_epoch_ms: Utc::now().timestamp_millis(),
            any_running,
            active_world,
            server_mspt: *self.server_mspt.read(),
            server_tps: *self.server_tps.read(),
            trim_busy: self.trim_busy.load(Ordering::Relaxed),
            trim_active: self.trim_active.load(Ordering::Relaxed),
            throttle_reason: self.throttle_reason.read().clone(),
            tasks: tasks_out,
            last_trim: self.last_trim.read().clone(),
            undo_runs: self.undo_runs.read().clone(),
        }
    }

    /// Writes `plugins/chunkforge/tasks/status.json` atomically.
    pub fn write_status_snapshot(&self) {
        let snapshot = self.build_status_snapshot();
        let _ = save_status_json(&self.data_dir, &snapshot);
    }

    /// Formats a task's ETA as `HH:MM:SS` or `--:--:--`.
    pub fn format_eta(eta_secs: Option<u64>) -> String {
        match eta_secs {
            Some(secs) => {
                let h = secs / 3600;
                let m = (secs % 3600) / 60;
                let s = secs % 60;
                format!("{h:02}:{m:02}:{s:02}")
            }
            None => "--:--:--".to_owned(),
        }
    }
}

/// Computes the adaptive concurrency window given current server telemetry.
pub fn adaptive_concurrency(
    current: usize,
    mspt: f64,
    tps: f64,
    trim_busy: bool,
    cfg: &PluginConfig,
) -> (usize, Option<String>) {
    let min_c = cfg.min_concurrency.max(1);
    let max_c = cfg.max_concurrency.max(min_c);

    if trim_busy {
        return (min_c, Some("trim busy".to_owned()));
    }
    if mspt > cfg.mspt_threshold * 1.25 {
        return (0, Some(format!("MSPT {mspt:.1}ms > {:.1}ms (paused)", cfg.mspt_threshold * 1.25)));
    }
    if mspt > cfg.mspt_threshold || tps < cfg.tps_min_threshold {
        let shrunk = (current / 2).max(min_c);
        return (
            shrunk,
            Some(format!("throttled (MSPT {mspt:.1}ms, TPS {tps:.1})")),
        );
    }
    if mspt < cfg.mspt_threshold * 0.7 && tps >= cfg.tps_min_threshold {
        let grown = (current + 2).min(max_c);
        return (grown, None);
    }
    (current.clamp(min_c, max_c), None)
}

fn worker_loop(state: Arc<SharedState>) {
    let mut last_status_write = Instant::now() - Duration::from_secs(10);
    let mut last_checkpoint_write = Instant::now();
    let mut target_window = state.config.read().min_concurrency.max(1);

    while !state.shutdown.load(Ordering::Relaxed) {
        let cfg = state.config.read().clone();

        // Poll server stats + trim busy signal.
        let (mspt, tps) = match server::stats() {
            Ok(st) => (st.mspt, st.tps),
            Err(_) => (0.0, 20.0),
        };
        let trim_busy = raw::trim::busy().unwrap_or(false);
        *state.server_mspt.write() = mspt;
        *state.server_tps.write() = tps;
        state.trim_busy.store(trim_busy, Ordering::Relaxed);

        let (new_window, reason) = adaptive_concurrency(target_window, mspt, tps, trim_busy, &cfg);
        target_window = if new_window == 0 {
            cfg.min_concurrency.max(1)
        } else {
            new_window
        };
        *state.throttle_reason.write() = reason;

        let any_running = state.any_running();
        state.sync_keep_awake();

        if any_running && new_window > 0 {
            let mut finished_worlds = Vec::new();
            let mut to_dispatch: Vec<(String, i32, i32, Arc<TaskCounters>)> = Vec::new();

            {
                let mut tasks = state.tasks.write();
                for (name, task) in tasks.iter_mut() {
                    if task.record.state != TaskLifecycle::Running {
                        continue;
                    }
                    task.concurrency = new_window;
                    let in_flight = task.counters.in_flight.load(Ordering::Acquire);
                    let budget = new_window.saturating_sub(in_flight);
                    if budget == 0 {
                        continue;
                    }
                    let Some(iter) = task.iter.as_mut() else {
                        finished_worlds.push(name.clone());
                        continue;
                    };

                    let mut exhausted = false;
                    for _ in 0..budget {
                        if let Some((cx, cz)) = iter.next_chunk() {
                            task.dispatched_index = iter.index();
                            task.counters.in_flight.fetch_add(1, Ordering::AcqRel);
                            to_dispatch.push((name.clone(), cx, cz, Arc::clone(&task.counters)));
                        } else {
                            exhausted = true;
                            break;
                        }
                    }

                    if exhausted && task.counters.in_flight.load(Ordering::Acquire) == 0 {
                        task.sync_metrics(Instant::now());
                        task.record.state = TaskLifecycle::Completed;
                        task.record.processed = task.record.total;
                        task.iter = None;
                        let _ = save_task(&state.data_dir, &task.record);
                        finished_worlds.push(name.clone());
                    }
                }
            }

            // Dispatch chunk generation requests without holding the tasks lock.
            let mut missing_worlds: Vec<String> = Vec::new();
            for (world_name, cx, cz, counters) in to_dispatch {
                let Some(world) = find_world_handle(&world_name) else {
                    counters.in_flight.fetch_sub(1, Ordering::AcqRel);
                    if !missing_worlds.iter().any(|w| w == &world_name) {
                        missing_worlds.push(world_name);
                    }
                    continue;
                };
                let unload = cfg.unload_after_gen;
                let world_handle = world.0;
                let counters_cb = Arc::clone(&counters);
                let req_res = world.request_chunk(cx, cz, true, move |ctx| {
                    counters_cb.processed.fetch_add(1, Ordering::Relaxed);
                    counters_cb.last_cx.store(cx, Ordering::Relaxed);
                    counters_cb.last_cz.store(cz, Ordering::Relaxed);
                    if unload {
                        let _ = raw::chunks::unload(ctx, world_handle, cx, cz, true);
                    }
                    counters_cb.in_flight.fetch_sub(1, Ordering::AcqRel);
                    Ok(())
                });
                if req_res.is_err() {
                    counters.in_flight.fetch_sub(1, Ordering::AcqRel);
                    soulshale_plugin::warn!(
                        "[ChunkForge] request_chunk failed for '{world_name}' ({cx}, {cz}); pausing task"
                    );
                    if !missing_worlds.iter().any(|w| w == &world_name) {
                        missing_worlds.push(world_name);
                    }
                }
            }
            if !missing_worlds.is_empty() {
                let mut tasks = state.tasks.write();
                for w in missing_worlds {
                    if let Some(task) = tasks.get_mut(&w)
                        && task.record.state == TaskLifecycle::Running
                    {
                        task.record.state = TaskLifecycle::Paused;
                        task.started_instant = None;
                        let _ = save_task(&state.data_dir, &task.record);
                    }
                }
            }

            for w in finished_worlds {
                soulshale_plugin::info!("[ChunkForge] Pre-generation completed for '{w}'.");
            }
        }

        let now = Instant::now();
        let update_secs = cfg.update_interval.max(1);
        if now.duration_since(last_status_write) >= Duration::from_secs(update_secs) {
            state.write_status_snapshot();
            last_status_write = now;

            // Quiet console progress logging for running tasks.
            let quiet_dur = Duration::from_secs(cfg.quiet_interval.max(1));
            let mut tasks = state.tasks.write();
            for task in tasks.values_mut() {
                if task.record.state == TaskLifecycle::Running
                    && !task.record.silent
                    && now.duration_since(task.last_quiet_log) >= quiet_dur
                {
                    task.last_quiet_log = now;
                    soulshale_plugin::info!(
                        "[ChunkForge] {}: {:.2}% ({}/{}) | {:.1} cps | ETA {} | chunk ({}, {})",
                        task.record.world,
                        task.record.percent(),
                        task.record.processed,
                        task.record.total,
                        task.record.rate_cps,
                        SharedState::format_eta(task.record.eta_secs()),
                        task.record.last_cx,
                        task.record.last_cz
                    );
                }
            }
        }

        if any_running && now.duration_since(last_checkpoint_write) >= Duration::from_secs(5) {
            state.persist_all_tasks();
            last_checkpoint_write = now;
        }

        thread::sleep(Duration::from_millis(if any_running { 40 } else { 250 }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::Shape;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("chunkforge_engine_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn start_pause_continue_and_cancel_checkpoint_roundtrip() {
        let dir = temp_dir("lifecycle");
        let state = SharedState::new(dir.clone());

        let sel = Selection {
            world: "world".to_owned(),
            shape: Shape::Square,
            pattern: Pattern::Concentric,
            center_x: 0.0,
            center_z: 0.0,
            radius_x: 64.0,
            radius_z: 64.0,
            csv_path: None,
        };
        state.start_task(sel).expect("start ok");
        assert!(state.any_running());

        // Simulate progress before pausing.
        if let Some(task) = state.tasks.write().get_mut("world") {
            task.counters.processed.store(25, Ordering::Relaxed);
            task.dispatched_index = 25;
        }
        state.pause_task(Some("world")).expect("pause ok");
        assert!(!state.any_running());

        // Reload state from disk and confirm checkpoint survived.
        let reloaded = SharedState::new(dir.clone());
        {
            let tasks = reloaded.tasks.read();
            let t = tasks.get("world").expect("world task persisted");
            assert_eq!(t.record.state, TaskLifecycle::Paused);
            assert_eq!(t.record.processed, 25);
            assert_eq!(t.record.current_index, 25);
        }

        reloaded.continue_task(Some("world")).expect("continue ok");
        assert!(reloaded.any_running());

        reloaded.queue_confirm(PendingAction::CancelWorld("world".to_owned()));
        reloaded.confirm_pending().expect("confirm cancel ok");
        assert!(!reloaded.any_running());
        assert!(reloaded.tasks.read().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adaptive_concurrency_throttles_on_mspt_and_trim_busy() {
        let cfg = PluginConfig::default();
        // Healthy server ramps up.
        let (w, reason) = adaptive_concurrency(8, 10.0, 20.0, false, &cfg);
        assert_eq!(w, 10);
        assert!(reason.is_none());

        // Over MSPT threshold shrinks window.
        let (w, reason) = adaptive_concurrency(16, 48.0, 19.5, false, &cfg);
        assert_eq!(w, 8);
        assert!(reason.is_some());

        // Severe MSPT spike pauses dispatch.
        let (w, reason) = adaptive_concurrency(16, 65.0, 15.0, false, &cfg);
        assert_eq!(w, 0);
        assert!(reason.is_some());

        // Trim busy clamps to min_concurrency.
        let (w, reason) = adaptive_concurrency(24, 10.0, 20.0, true, &cfg);
        assert_eq!(w, cfg.min_concurrency);
        assert_eq!(reason.as_deref(), Some("trim busy"));
    }
}
