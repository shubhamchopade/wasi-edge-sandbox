use edge_pool::WarmPool;
use sandbox_core::{
    CapabilityPolicy, ExecutionMode, ExecutionStatus, PreopenConfig, HOST_ERR_EGRESS_DENIED,
    HOST_ERR_QUOTA_EXCEEDED, HOST_ERR_SSRF_BLOCKED, HOST_OK,
};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

fn guest_wasm(name: &str) -> Vec<u8> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();
    let path = workspace_root.join("target/guests").join(format!("{name}.wasm"));
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!("failed to read guest wasm at {:?} (run `make build-guests` first): {e}", path)
    })
}

#[tokio::test]
async fn test_echo_agent_kv_and_egress_policy() {
    let pool = WarmPool::new(8).unwrap();
    pool.register_module("echo-agent".into(), guest_wasm("echo-agent"))
        .await
        .unwrap();

    // 1. Default-deny egress
    let res = pool
        .execute_warm(
            "echo-agent",
            b"hello agent".to_vec(),
            CapabilityPolicy::default(),
            None,
        )
        .await
        .unwrap();

    assert_eq!(res.status, ExecutionStatus::Success);
    assert_eq!(res.mode, ExecutionMode::Warm);
    let out: Value = serde_json::from_str(res.stdout.trim()).unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!(out["kv_set_rc"], HOST_OK);
    assert_eq!(out["checksum"], out["kv_readback"]);
    assert_eq!(out["egress_rc"], HOST_ERR_EGRESS_DENIED);
    assert_eq!(
        res.kv_snapshot.get("checksum").map(|s| s.as_str()),
        out["checksum"].as_str()
    );

    // 2. Explicitly allowlisted egress host
    let mut allow_policy = CapabilityPolicy::default();
    allow_policy
        .allowed_egress_hosts
        .push("api.openai.com".into());

    let res2 = pool
        .execute_warm("echo-agent", b"hello agent".to_vec(), allow_policy, None)
        .await
        .unwrap();
    let out2: Value = serde_json::from_str(res2.stdout.trim()).unwrap();
    assert_eq!(out2["egress_rc"], HOST_OK);
}

#[tokio::test]
async fn test_vfs_capability_isolation_and_traversal_block() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("input.txt"), "secret-agent-prompt-42").unwrap();

    let pool = WarmPool::new(4).unwrap();
    pool.register_module("fs-worker".into(), guest_wasm("fs-worker"))
        .await
        .unwrap();

    let mut policy = CapabilityPolicy::default();
    policy.preopened_dir = Some(PreopenConfig {
        host_path: tmp.path().to_path_buf(),
        guest_path: "/sandbox".into(),
        read_only: true,
    });

    let res = pool
        .execute_warm("fs-worker", Vec::new(), policy, None)
        .await
        .unwrap();

    assert_eq!(res.status, ExecutionStatus::Success);
    let out: Value = serde_json::from_str(res.stdout.trim()).unwrap();
    assert_eq!(out["allowed_read"], "secret-agent-prompt-42");
    assert!(
        out["write_attempt"].as_str().unwrap().starts_with("DENIED:"),
        "expected RO write denial, got: {}",
        out["write_attempt"]
    );
    assert!(
        out["traversal_attempt"]
            .as_str()
            .unwrap()
            .starts_with("BLOCKED:"),
        "expected traversal block, got: {}",
        out["traversal_attempt"]
    );
    assert!(
        out["root_attempt"].as_str().unwrap().starts_with("BLOCKED:"),
        "expected /etc/passwd block, got: {}",
        out["root_attempt"]
    );
    assert!(!tmp.path().join("escape.txt").exists());
}

#[tokio::test]
async fn test_redteam_infinite_loop_out_of_fuel() {
    let pool = WarmPool::new(4).unwrap();
    pool.register_module("abuser".into(), guest_wasm("redteam-abuser"))
        .await
        .unwrap();

    let mut policy = CapabilityPolicy::default();
    policy.args = vec!["infinite-loop".into()];
    policy.max_fuel = 500_000;
    policy.timeout_ms = 5_000;

    let res = pool
        .execute_warm("abuser", Vec::new(), policy, None)
        .await
        .unwrap();

    assert_eq!(res.status, ExecutionStatus::OutOfFuel);
    assert!(res.fuel_consumed >= 490_000);
}

#[tokio::test]
async fn test_redteam_infinite_loop_epoch_timeout() {
    let pool = WarmPool::new(4).unwrap();
    pool.register_module("abuser".into(), guest_wasm("redteam-abuser"))
        .await
        .unwrap();

    let mut policy = CapabilityPolicy::default();
    policy.args = vec!["infinite-loop".into()];
    policy.max_fuel = u64::MAX / 2;
    policy.timeout_ms = 120;

    let start = Instant::now();
    let res = pool
        .execute_warm("abuser", Vec::new(), policy, None)
        .await
        .unwrap();
    let elapsed_ms = start.elapsed().as_millis();

    assert_eq!(res.status, ExecutionStatus::Timeout);
    assert!(
        elapsed_ms < 600,
        "epoch timeout should preempt promptly, took {elapsed_ms}ms"
    );
}

#[tokio::test]
async fn test_redteam_memory_bomb_contained() {
    let pool = WarmPool::new(4).unwrap();
    pool.register_module("abuser".into(), guest_wasm("redteam-abuser"))
        .await
        .unwrap();

    let mut policy = CapabilityPolicy::default();
    policy.args = vec!["mem-bomb".into()];
    policy.max_memory_bytes = 4 * 1024 * 1024; // 4 MiB hard cap

    let res = pool
        .execute_warm("abuser", Vec::new(), policy, None)
        .await
        .unwrap();

    assert_eq!(res.status, ExecutionStatus::MemoryLimitExceeded);
    assert!(res.peak_memory_bytes <= 4 * 1024 * 1024);
    assert!(!res.stdout.contains("ALLOCATED_ALL"));
}

#[tokio::test]
async fn test_redteam_stdout_flood_truncated() {
    let pool = WarmPool::new(4).unwrap();
    pool.register_module("abuser".into(), guest_wasm("redteam-abuser"))
        .await
        .unwrap();

    let mut policy = CapabilityPolicy::default();
    policy.args = vec!["stdout-flood".into()];
    policy.max_output_bytes = 8 * 1024; // 8 KiB cap

    let res = pool
        .execute_warm("abuser", Vec::new(), policy, None)
        .await
        .unwrap();

    assert_eq!(res.status, ExecutionStatus::Success);
    assert!(res.stdout_truncated);
    assert_eq!(res.stdout.len(), 8 * 1024);
}

#[tokio::test]
async fn test_redteam_fs_escape_blocked() {
    let pool = WarmPool::new(4).unwrap();
    pool.register_module("abuser".into(), guest_wasm("redteam-abuser"))
        .await
        .unwrap();

    let mut policy = CapabilityPolicy::default();
    policy.args = vec!["fs-escape".into()];

    let res = pool
        .execute_warm("abuser", Vec::new(), policy, None)
        .await
        .unwrap();

    assert_eq!(res.status, ExecutionStatus::Success);
    let out: Value = serde_json::from_str(res.stdout.trim()).unwrap();
    assert_eq!(out["escaped"], 0);
}

#[tokio::test]
async fn test_redteam_ssrf_overrides_allowlist() {
    let pool = WarmPool::new(4).unwrap();
    pool.register_module("abuser".into(), guest_wasm("redteam-abuser"))
        .await
        .unwrap();

    let mut policy = CapabilityPolicy::default();
    policy.args = vec!["ssrf-probe".into()];
    // Even if a misconfigured tenant allowlists internal/IMDS hosts, SSRF filter MUST block them.
    policy.allowed_egress_hosts = vec![
        "169.254.169.254".into(),
        "127.0.0.1".into(),
        "localhost".into(),
        "10.0.0.1".into(),
        "::1".into(),
        "metadata.google.internal".into(),
    ];

    let res = pool
        .execute_warm("abuser", Vec::new(), policy, None)
        .await
        .unwrap();

    assert_eq!(res.status, ExecutionStatus::Success);
    let out: Value = serde_json::from_str(res.stdout.trim()).unwrap();
    let codes: Vec<i64> = out["codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();

    assert_eq!(
        codes,
        vec![
            HOST_ERR_SSRF_BLOCKED as i64,
            HOST_ERR_SSRF_BLOCKED as i64,
            HOST_ERR_SSRF_BLOCKED as i64,
            HOST_ERR_SSRF_BLOCKED as i64,
            HOST_ERR_SSRF_BLOCKED as i64,
            HOST_ERR_SSRF_BLOCKED as i64,
            HOST_ERR_EGRESS_DENIED as i64,
        ]
    );
}

#[tokio::test]
async fn test_redteam_zero_ambient_env() {
    std::env::set_var("WASI_SANDBOX_HOST_SECRET", "super-secret-host-key");

    let pool = WarmPool::new(4).unwrap();
    pool.register_module("abuser".into(), guest_wasm("redteam-abuser"))
        .await
        .unwrap();

    let mut policy = CapabilityPolicy::default();
    policy.args = vec!["env-leak".into()];

    let res = pool
        .execute_warm("abuser", Vec::new(), policy, None)
        .await
        .unwrap();

    assert_eq!(res.status, ExecutionStatus::Success);
    let out: Value = serde_json::from_str(res.stdout.trim()).unwrap();
    assert_eq!(out["env_count"], 0);
    assert!(!res.stdout.contains("super-secret-host-key"));
}

#[tokio::test]
async fn test_redteam_kv_quota_enforced() {
    let pool = WarmPool::new(4).unwrap();
    pool.register_module("abuser".into(), guest_wasm("redteam-abuser"))
        .await
        .unwrap();

    let mut policy = CapabilityPolicy::default();
    policy.args = vec!["kv-quota".into()];
    policy.max_kv_entries = 16;
    policy.max_kv_value_bytes = 1024;

    let res = pool
        .execute_warm("abuser", Vec::new(), policy, None)
        .await
        .unwrap();

    assert_eq!(res.status, ExecutionStatus::Success);
    let out: Value = serde_json::from_str(res.stdout.trim()).unwrap();
    assert_eq!(out["rejected_count"], 112); // 128 attempted - 16 allowed
    assert_eq!(out["big_rc"], HOST_ERR_QUOTA_EXCEEDED);
    assert_eq!(res.kv_snapshot.len(), 16);
}

#[tokio::test]
async fn test_warm_pool_100_concurrent_burst_and_isolation() {
    let pool = Arc::new(WarmPool::new(32).unwrap());
    pool.register_module("echo-agent".into(), guest_wasm("echo-agent"))
        .await
        .unwrap();

    let mut handles = Vec::with_capacity(100);
    for i in 0..100 {
        let pool = Arc::clone(&pool);
        handles.push(tokio::spawn(async move {
            let payload = format!("tenant-request-payload-{i:03}");
            let res = pool
                .execute_warm(
                    "echo-agent",
                    payload.as_bytes().to_vec(),
                    CapabilityPolicy::default(),
                    None,
                )
                .await
                .unwrap();
            (payload.len(), res)
        }));
    }

    for h in handles {
        let (expected_len, res) = h.await.unwrap();
        assert_eq!(res.status, ExecutionStatus::Success);
        let out: Value = serde_json::from_str(res.stdout.trim()).unwrap();
        assert_eq!(out["bytes_in"], expected_len);
        assert_eq!(res.kv_snapshot.len(), 1);
    }

    let m = pool.metrics();
    assert_eq!(m.total_executions, 100);
    assert_eq!(m.warm_executions, 100);
    assert_eq!(m.success_count, 100);
    assert!(m.peak_concurrent <= 32);
}
