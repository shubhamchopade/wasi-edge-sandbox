use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

/// Whether the invocation compiled the module cold or reused a pre-compiled `InstancePre`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    Cold,
    Warm,
}

/// Terminal status of a sandboxed execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum ExecutionStatus {
    Success,
    NonZeroExit(i32),
    OutOfFuel,
    Timeout,
    MemoryLimitExceeded,
    Trap(String),
    RuntimeError(String),
}

impl ExecutionStatus {
    pub fn is_ok(&self) -> bool {
        matches!(self, ExecutionStatus::Success)
    }
}

/// Real-time output chunk emitted over SSE / broadcast channels.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamChunk {
    pub stream: String, // "stdout" or "stderr"
    pub data: String,
}

/// Structured telemetry and output returned from every sandbox invocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionResult {
    pub execution_id: Uuid,
    pub status: ExecutionStatus,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub fuel_consumed: u64,
    pub peak_memory_bytes: usize,
    pub duration_us: u64,
    pub mode: ExecutionMode,
    pub kv_snapshot: HashMap<String, String>,
}
