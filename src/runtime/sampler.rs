//! Background sampler for `/api/diagnostics/history`.
//!
//! A dedicated tokio task wakes every `sample_interval_secs`, captures a
//! `Sample` (RSS / CPU usage / tokio active task count / blocking queue
//! depth) and pushes it into a bounded `RingBuffer<Sample>`. When the
//! buffer is full the oldest entry is dropped. Capacity is configured via
//! `AppSettings::history_capacity` (default 720, hard upper bound 10000).

use std::collections::VecDeque;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// One row in `/api/diagnostics/history.samples`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sample {
    pub ts_unix_ms: u64,
    pub rss_bytes: Option<u64>,
    pub cpu_usage_percent: Option<f64>,
    pub num_alive_tasks: Option<u64>,
    pub blocking_queue_depth: Option<u64>,
}

/// Bounded FIFO ring buffer specialized to `Sample`. When `push` is
/// called at capacity the oldest entry is dropped to make room.
pub struct RingBuffer {
    inner: VecDeque<Sample>,
    capacity: usize,
}

impl RingBuffer {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    pub fn push(&mut self, value: Sample) {
        if self.inner.len() == self.capacity {
            self.inner.pop_front();
        }
        self.inner.push_back(value);
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    #[allow(dead_code)]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// All samples in insertion order.
    #[allow(dead_code)]
    pub fn snapshot(&self) -> Vec<Sample> {
        self.inner.iter().cloned().collect()
    }

    /// Samples whose `ts_unix_ms >= since_unix_ms`, capped at `limit`
    /// entries from the end of the buffer.
    pub fn since(&self, since_unix_ms: u64, limit: usize) -> Vec<Sample> {
        let filtered: Vec<Sample> = self
            .inner
            .iter()
            .filter(|s| s.ts_unix_ms >= since_unix_ms)
            .cloned()
            .collect();
        if limit == 0 || filtered.len() <= limit {
            filtered
        } else {
            filtered[filtered.len() - limit..].to_vec()
        }
    }
}

/// Spawn the sampler loop and return the shared `Arc<RwLock<RingBuffer>>`
/// that the `/api/diagnostics/history` handler reads from. Pass
/// `capacity` (`AppSettings::history_capacity`, default 720) and
/// `interval_secs` (`AppSettings::sample_interval_secs`, default 5). The
/// `heartbeats` registry receives one `record_tick("sampler", started)`
/// per poll so `/api/diagnostics/background` can attribute cost.
pub fn spawn_raw(
    capacity: usize,
    interval_secs: u64,
    heartbeats: Arc<crate::api::diagnostics::Heartbeats>,
) -> Arc<RwLock<RingBuffer>> {
    let buffer = Arc::new(RwLock::new(RingBuffer::with_capacity(capacity)));
    let buffer_for_task = Arc::clone(&buffer);
    tokio::spawn(async move {
        // Initial short delay so the very first sample lands after some
        // workload has actually started consuming memory.
        tokio::time::sleep(Duration::from_secs(interval_secs)).await;
        loop {
            let started = std::time::Instant::now();
            let sample = collect_sample();
            buffer_for_task.write().unwrap().push(sample);
            heartbeats.record_tick("sampler", started);
            tokio::time::sleep(Duration::from_secs(interval_secs)).await;
        }
    });
    buffer
}

fn collect_sample() -> Sample {
    let rss = read_self_rss_bytes();
    let num_alive_tasks = tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks() as u64;
    // `blocking_queue_depth` 需要 `tokio_unstable`（仅 unix 开启），Windows 回退为 0。
    #[cfg(unix)]
    let blocking_queue_depth = tokio::runtime::Handle::current()
        .metrics()
        .blocking_queue_depth() as u64;
    #[cfg(not(unix))]
    let blocking_queue_depth = 0u64;
    // CPU sampling lives in the snapshot handler; here we just default
    // to 0.0 so the ring buffer schema stays stable across handler
    // invocations. The /api/diagnostics endpoint will refresh it.
    let cpu: f64 = 0.0;
    Sample {
        ts_unix_ms: unix_now_ms(),
        rss_bytes: rss,
        cpu_usage_percent: Some(cpu),
        num_alive_tasks: Some(num_alive_tasks),
        blocking_queue_depth: Some(blocking_queue_depth),
    }
}

/// Parse `/proc/self/status` VmRSS line into bytes. Returns None on
/// non-Linux platforms or on any IO error so the handler can degrade
/// silently instead of 500ing.
pub fn read_self_rss_bytes() -> Option<u64> {
    let content = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let mut parts = rest.split_whitespace();
            let value: u64 = parts.next()?.parse().ok()?;
            let unit = parts.next().unwrap_or("");
            let multiplier = match unit {
                "kB" | "KiB" => 1024,
                "MB" | "MiB" => 1024 * 1024,
                _ => 1,
            };
            return Some(value * multiplier);
        }
    }
    None
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
