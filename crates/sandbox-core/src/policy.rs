use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

/// Filesystem preopen capability configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreopenConfig {
    /// Host directory to expose inside the sandbox.
    pub host_path: PathBuf,
    /// Guest virtual mount path (e.g. "/sandbox").
    pub guest_path: String,
    /// If true, guest receives read-only directory & file permissions.
    #[serde(default = "default_true")]
    pub read_only: bool,
}

fn default_true() -> bool {
    true
}

/// Capability and resource limits enforced on every WASI sandbox invocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityPolicy {
    /// Hard cap on guest linear memory in bytes (default: 16 MiB).
    #[serde(default = "default_max_memory_bytes")]
    pub max_memory_bytes: usize,

    /// Hard cap on Wasm table elements (default: 10,000).
    #[serde(default = "default_max_table_elements")]
    pub max_table_elements: usize,

    /// Deterministic CPU instruction budget in Wasmtime fuel units (default: 50,000,000).
    #[serde(default = "default_max_fuel")]
    pub max_fuel: u64,

    /// Wall-clock timeout in milliseconds enforced via epoch interruption (default: 2,000 ms).
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,

    /// Hard cap on captured stdout/stderr bytes per stream (default: 64 KiB).
    #[serde(default = "default_max_output_bytes")]
    pub max_output_bytes: usize,

    /// Explicitly granted environment variables (default: empty — zero host env inheritance).
    #[serde(default)]
    pub env: HashMap<String, String>,

    /// Command-line arguments passed to the WASI module (argv[0] is set to "sandbox").
    #[serde(default)]
    pub args: Vec<String>,

    /// Optional capability-scoped preopened directory. None = no filesystem access.
    #[serde(default)]
    pub preopened_dir: Option<PreopenConfig>,

    /// Explicit allowlist of egress hostnames (default: empty = default-deny egress).
    /// Even when listed, private/loopback/link-local/metadata IPs are always blocked.
    #[serde(default)]
    pub allowed_egress_hosts: Vec<String>,

    /// Maximum number of entries in the scoped `agent_host` KV store.
    #[serde(default = "default_max_kv_entries")]
    pub max_kv_entries: usize,

    /// Maximum byte size per value in the scoped `agent_host` KV store.
    #[serde(default = "default_max_kv_value_bytes")]
    pub max_kv_value_bytes: usize,
}

fn default_max_memory_bytes() -> usize {
    16 * 1024 * 1024 // 16 MiB
}

fn default_max_table_elements() -> usize {
    10_000
}

fn default_max_fuel() -> u64 {
    50_000_000
}

fn default_timeout_ms() -> u64 {
    2_000
}

fn default_max_output_bytes() -> usize {
    64 * 1024 // 64 KiB
}

fn default_max_kv_entries() -> usize {
    64
}

fn default_max_kv_value_bytes() -> usize {
    4 * 1024 // 4 KiB
}

impl Default for CapabilityPolicy {
    fn default() -> Self {
        Self {
            max_memory_bytes: default_max_memory_bytes(),
            max_table_elements: default_max_table_elements(),
            max_fuel: default_max_fuel(),
            timeout_ms: default_timeout_ms(),
            max_output_bytes: default_max_output_bytes(),
            env: HashMap::new(),
            args: Vec::new(),
            preopened_dir: None,
            allowed_egress_hosts: Vec::new(),
            max_kv_entries: default_max_kv_entries(),
            max_kv_value_bytes: default_max_kv_value_bytes(),
        }
    }
}
