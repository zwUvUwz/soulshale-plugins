//! High-throughput async batch consumer draining audit records to SQLite off the game tick.
//!
//! Event listeners perform a non-blocking `try_send` into a bounded channel; a dedicated
//! background writer thread wakes every `flush_interval_ms` (default 500ms) or when a batch
//! reaches `batch_size` and commits all buffered records inside a single SQLite transaction.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::error::{AuditResult, BlockAuditError};
use crate::storage::{AuditRecord, AuditStorage};

enum ConsumerCommand {
    Record(Box<AuditRecord>),
    Flush(SyncSender<Result<usize, String>>),
    Shutdown(SyncSender<usize>),
}

/// Snapshot of async consumer queue telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConsumerMetrics {
    /// Approximate number of records currently queued in the channel/buffer.
    pub queued: u64,
    /// Total records successfully committed to SQLite since boot.
    pub written: u64,
    /// Total records dropped due to full bounded queue.
    pub dropped: u64,
    /// Whether the consumer is currently paused.
    pub paused: bool,
}

/// Background SQLite batch writer with clean synchronous flush and graceful shutdown.
#[derive(Debug)]
pub struct AuditConsumer {
    sender: SyncSender<ConsumerCommand>,
    queued: Arc<AtomicU64>,
    written: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    shutdown_called: AtomicBool,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl AuditConsumer {
    /// Spawns the background consumer thread backed by `storage`.
    pub fn start(
        storage: Arc<AuditStorage>,
        channel_capacity: usize,
        batch_size: usize,
        flush_interval: Duration,
    ) -> AuditResult<Self> {
        let cap = channel_capacity.max(64);
        let max_batch = batch_size.max(1);
        let (tx, rx) = mpsc::sync_channel::<ConsumerCommand>(cap);

        let queued = Arc::new(AtomicU64::new(0));
        let written = Arc::new(AtomicU64::new(0));
        let dropped = Arc::new(AtomicU64::new(0));
        let paused = Arc::new(AtomicBool::new(false));

        let q_ref = Arc::clone(&queued);
        let w_ref = Arc::clone(&written);
        let p_ref = Arc::clone(&paused);

        let handle = thread::Builder::new()
            .name("blockaudit-consumer".to_owned())
            .spawn(move || {
                consumer_loop(storage, rx, q_ref, w_ref, p_ref, max_batch, flush_interval);
            })
            .map_err(BlockAuditError::Io)?;

        Ok(Self {
            sender: tx,
            queued,
            written,
            dropped,
            paused,
            shutdown_called: AtomicBool::new(false),
            worker: Mutex::new(Some(handle)),
        })
    }

    /// Enqueues an audit record without ever blocking the calling game tick thread.
    ///
    /// Returns `true` if queued, or `false` if dropped because the bounded queue is full
    /// or the consumer has shut down.
    pub fn enqueue(&self, record: AuditRecord) -> bool {
        match self.sender.try_send(ConsumerCommand::Record(Box::new(record))) {
            Ok(()) => {
                self.queued.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// Pauses or resumes periodic batch flushing (matching `/co consumer pause|resume`).
    ///
    /// Returns the previous paused state.
    pub fn set_paused(&self, pause: bool) -> bool {
        self.paused.swap(pause, Ordering::SeqCst)
    }

    /// Returns whether the consumer is currently paused.
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Returns current queue depth, written count, and drop count.
    pub fn metrics(&self) -> ConsumerMetrics {
        ConsumerMetrics {
            queued: self.queued.load(Ordering::Relaxed),
            written: self.written.load(Ordering::Relaxed),
            dropped: self.dropped.load(Ordering::Relaxed),
            paused: self.paused.load(Ordering::Relaxed),
        }
    }

    /// Forces an immediate flush of all currently buffered records and waits for SQLite commit.
    pub fn flush_sync(&self, timeout: Duration) -> AuditResult<usize> {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        self.sender
            .send(ConsumerCommand::Flush(ack_tx))
            .map_err(|_| BlockAuditError::Consumer("consumer thread disconnected".to_owned()))?;
        match ack_rx.recv_timeout(timeout) {
            Ok(Ok(count)) => Ok(count),
            Ok(Err(msg)) => Err(BlockAuditError::Consumer(msg)),
            Err(_) => Err(BlockAuditError::Consumer("flush timed out".to_owned())),
        }
    }

    /// Cleanly drains every queued record to SQLite and joins the background writer thread.
    pub fn shutdown(&self) -> usize {
        if self.shutdown_called.swap(true, Ordering::SeqCst) {
            return 0;
        }
        self.paused.store(false, Ordering::SeqCst);
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        let flushed = if self.sender.send(ConsumerCommand::Shutdown(ack_tx)).is_ok() {
            ack_rx.recv_timeout(Duration::from_secs(15)).unwrap_or(0)
        } else {
            0
        };
        if let Some(handle) = self.worker.lock().take() {
            let _ = handle.join();
        }
        flushed
    }
}

impl Drop for AuditConsumer {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn consumer_loop(
    storage: Arc<AuditStorage>,
    rx: mpsc::Receiver<ConsumerCommand>,
    queued: Arc<AtomicU64>,
    written: Arc<AtomicU64>,
    paused: Arc<AtomicBool>,
    max_batch: usize,
    flush_interval: Duration,
) {
    let mut batch: Vec<AuditRecord> = Vec::with_capacity(max_batch.min(2048));
    let mut last_flush = Instant::now();

    let flush_batch = |batch: &mut Vec<AuditRecord>| -> Result<usize, String> {
        if batch.is_empty() {
            return Ok(0);
        }
        let count = batch.len();
        let res = storage.write_batch(batch).map_err(|e| e.to_string());
        batch.clear();
        decrement_saturating(&queued, u64::try_from(count).unwrap_or(u64::MAX));
        match res {
            Ok(n) => {
                written.fetch_add(u64::try_from(n).unwrap_or(0), Ordering::Relaxed);
                Ok(n)
            }
            Err(err) => {
                soulshale_plugin::warn!("blockaudit: batch write failed ({count} records): {err}");
                Err(err)
            }
        }
    };

    loop {
        let wait = if paused.load(Ordering::Relaxed) {
            Duration::from_millis(100)
        } else {
            flush_interval
                .checked_sub(last_flush.elapsed())
                .unwrap_or(Duration::from_millis(5))
                .max(Duration::from_millis(5))
        };

        match rx.recv_timeout(wait) {
            Ok(ConsumerCommand::Record(rec)) => {
                batch.push(*rec);
                // Opportunistically drain already-queued records up to `max_batch`.
                while batch.len() < max_batch {
                    match rx.try_recv() {
                        Ok(ConsumerCommand::Record(more)) => batch.push(*more),
                        Ok(ConsumerCommand::Flush(ack)) => {
                            let res = flush_batch(&mut batch);
                            last_flush = Instant::now();
                            let _ = ack.send(res);
                            break;
                        }
                        Ok(ConsumerCommand::Shutdown(ack)) => {
                            let n = flush_all_remaining(&rx, &mut batch, &flush_batch);
                            let _ = ack.send(n);
                            return;
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            let _ = flush_batch(&mut batch);
                            return;
                        }
                    }
                }
                if !paused.load(Ordering::Relaxed)
                    && (batch.len() >= max_batch || last_flush.elapsed() >= flush_interval)
                {
                    let _ = flush_batch(&mut batch);
                    last_flush = Instant::now();
                }
            }
            Ok(ConsumerCommand::Flush(ack)) => {
                // Drain any pending records currently in the channel before flushing.
                while let Ok(msg) = rx.try_recv() {
                    match msg {
                        ConsumerCommand::Record(r) => batch.push(*r),
                        ConsumerCommand::Flush(other) => {
                            let res = flush_batch(&mut batch);
                            let _ = other.send(res);
                        }
                        ConsumerCommand::Shutdown(other) => {
                            let n = flush_all_remaining(&rx, &mut batch, &flush_batch);
                            let _ = ack.send(Ok(n));
                            let _ = other.send(n);
                            return;
                        }
                    }
                }
                let res = flush_batch(&mut batch);
                last_flush = Instant::now();
                let _ = ack.send(res);
            }
            Ok(ConsumerCommand::Shutdown(ack)) => {
                let n = flush_all_remaining(&rx, &mut batch, &flush_batch);
                let _ = ack.send(n);
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                if !paused.load(Ordering::Relaxed) && !batch.is_empty() {
                    let _ = flush_batch(&mut batch);
                    last_flush = Instant::now();
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = flush_batch(&mut batch);
                return;
            }
        }
    }
}

fn flush_all_remaining<F>(
    rx: &mpsc::Receiver<ConsumerCommand>,
    batch: &mut Vec<AuditRecord>,
    flush_batch: &F,
) -> usize
where
    F: Fn(&mut Vec<AuditRecord>) -> Result<usize, String>,
{
    let mut total = 0usize;
    let mut pending_acks = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        match msg {
            ConsumerCommand::Record(r) => {
                batch.push(*r);
                if batch.len() >= 2000 {
                    total += flush_batch(batch).unwrap_or(0);
                }
            }
            ConsumerCommand::Flush(ack) => {
                pending_acks.push(ack);
            }
            ConsumerCommand::Shutdown(ack) => {
                let _ = ack.send(0);
            }
        }
    }
    let final_res = flush_batch(batch);
    if let Ok(n) = &final_res {
        total += *n;
    }
    for ack in pending_acks {
        let _ = ack.send(final_res.clone());
    }
    total
}

fn decrement_saturating(counter: &AtomicU64, delta: u64) {
    let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
        Some(cur.saturating_sub(delta))
    });
}
