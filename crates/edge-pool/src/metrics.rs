use sandbox_core::{ExecutionMode, ExecutionResult, ExecutionStatus};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

const MAX_LATENCY_SAMPLES: usize = 2048;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatencySummary {
    pub count: usize,
    pub min_us: u64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub p99_us: u64,
    pub max_us: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsSnapshot {
    pub total_executions: u64,
    pub warm_executions: u64,
    pub cold_executions: u64,
    pub success_count: u64,
    pub fuel_traps: u64,
    pub timeouts: u64,
    pub oom_traps: u64,
    pub other_errors: u64,
    pub active_sandboxes: usize,
    pub peak_concurrent: usize,
    pub warm_latency: LatencySummary,
    pub cold_latency: LatencySummary,
}

pub struct RuntimeMetrics {
    total_executions: AtomicU64,
    warm_executions: AtomicU64,
    cold_executions: AtomicU64,
    success_count: AtomicU64,
    fuel_traps: AtomicU64,
    timeouts: AtomicU64,
    oom_traps: AtomicU64,
    other_errors: AtomicU64,
    active_sandboxes: AtomicUsize,
    peak_concurrent: AtomicUsize,
    warm_samples: Mutex<VecDeque<u64>>,
    cold_samples: Mutex<VecDeque<u64>>,
}

impl RuntimeMetrics {
    pub fn new() -> Self {
        Self {
            total_executions: AtomicU64::new(0),
            warm_executions: AtomicU64::new(0),
            cold_executions: AtomicU64::new(0),
            success_count: AtomicU64::new(0),
            fuel_traps: AtomicU64::new(0),
            timeouts: AtomicU64::new(0),
            oom_traps: AtomicU64::new(0),
            other_errors: AtomicU64::new(0),
            active_sandboxes: AtomicUsize::new(0),
            peak_concurrent: AtomicUsize::new(0),
            warm_samples: Mutex::new(VecDeque::with_capacity(MAX_LATENCY_SAMPLES)),
            cold_samples: Mutex::new(VecDeque::with_capacity(MAX_LATENCY_SAMPLES)),
        }
    }

    pub fn inc_active(&self) {
        let now = self.active_sandboxes.fetch_add(1, Ordering::AcqRel) + 1;
        let mut peak = self.peak_concurrent.load(Ordering::Acquire);
        while now > peak {
            match self.peak_concurrent.compare_exchange_weak(
                peak,
                now,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => peak = actual,
            }
        }
    }

    pub fn dec_active(&self) {
        self.active_sandboxes.fetch_sub(1, Ordering::AcqRel);
    }

    pub fn record(&self, res: &ExecutionResult) {
        self.total_executions.fetch_add(1, Ordering::Relaxed);
        match res.mode {
            ExecutionMode::Warm => {
                self.warm_executions.fetch_add(1, Ordering::Relaxed);
                push_sample(&self.warm_samples, res.duration_us);
            }
            ExecutionMode::Cold => {
                self.cold_executions.fetch_add(1, Ordering::Relaxed);
                push_sample(&self.cold_samples, res.duration_us);
            }
        }

        match &res.status {
            ExecutionStatus::Success => {
                self.success_count.fetch_add(1, Ordering::Relaxed);
            }
            ExecutionStatus::OutOfFuel => {
                self.fuel_traps.fetch_add(1, Ordering::Relaxed);
            }
            ExecutionStatus::Timeout => {
                self.timeouts.fetch_add(1, Ordering::Relaxed);
            }
            ExecutionStatus::MemoryLimitExceeded => {
                self.oom_traps.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                self.other_errors.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            total_executions: self.total_executions.load(Ordering::Relaxed),
            warm_executions: self.warm_executions.load(Ordering::Relaxed),
            cold_executions: self.cold_executions.load(Ordering::Relaxed),
            success_count: self.success_count.load(Ordering::Relaxed),
            fuel_traps: self.fuel_traps.load(Ordering::Relaxed),
            timeouts: self.timeouts.load(Ordering::Relaxed),
            oom_traps: self.oom_traps.load(Ordering::Relaxed),
            other_errors: self.other_errors.load(Ordering::Relaxed),
            active_sandboxes: self.active_sandboxes.load(Ordering::Relaxed),
            peak_concurrent: self.peak_concurrent.load(Ordering::Relaxed),
            warm_latency: summarize(&self.warm_samples),
            cold_latency: summarize(&self.cold_samples),
        }
    }
}

impl Default for RuntimeMetrics {
    fn default() -> Self {
        Self::new()
    }
}

fn push_sample(lock: &Mutex<VecDeque<u64>>, val: u64) {
    let mut guard = lock.lock().unwrap();
    if guard.len() >= MAX_LATENCY_SAMPLES {
        guard.pop_front();
    }
    guard.push_back(val);
}

pub fn summarize_slice(samples: &[u64]) -> LatencySummary {
    if samples.is_empty() {
        return LatencySummary {
            count: 0,
            min_us: 0,
            p50_us: 0,
            p95_us: 0,
            p99_us: 0,
            max_us: 0,
        };
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let pct = |p: f64| -> u64 {
        let idx = ((p / 100.0) * (sorted.len() as f64 - 1.0)).round() as usize;
        sorted[idx.min(sorted.len() - 1)]
    };
    LatencySummary {
        count: sorted.len(),
        min_us: sorted[0],
        p50_us: pct(50.0),
        p95_us: pct(95.0),
        p99_us: pct(99.0),
        max_us: *sorted.last().unwrap(),
    }
}

fn summarize(lock: &Mutex<VecDeque<u64>>) -> LatencySummary {
    let guard = lock.lock().unwrap();
    let vec: Vec<u64> = guard.iter().copied().collect();
    summarize_slice(&vec)
}
