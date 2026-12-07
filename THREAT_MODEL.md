# Threat Model — Serverless WASI Edge Runtime & AI-Agent Sandbox

## 1. Security Scope & Trust Boundaries

**Untrusted Input:**
- Arbitrary WebAssembly (`.wasm` / `.wat`) binaries submitted by tenants or generated dynamically by AI coding agents.
- Arbitrary `stdin`, CLI arguments, and `agent_host` hostcall arguments (memory pointers, lengths, keys, URLs).

**Trusted Computing Base (TCB):**
- Host OS kernel, Rust standard library, Wasmtime runtime & Cranelift compiler, `cap-std` capability-based filesystem, and the `sandbox-core` / `edge-pool` host crates.

**Security Goal:**
Ensure that a malicious or buggy guest workload **cannot**:
1. Read, modify, or exfiltrate host memory, host environment variables, or other tenants' sandbox state.
2. Access host files outside an explicitly preopened capability directory, or write to a read-only preopen.
3. Exhaust host CPU, RAM, or log/stdout buffers (Denial of Service / noisy neighbor).
4. Reach internal networks, loopback services, or cloud metadata endpoints (SSRF).

---

## 2. STRIDE Threat Analysis & Mitigations

| Category | Threat Vector | Control / Mitigation | Verified By |
|---|---|---|---|
| **Spoofing / Tampering** | Cross-tenant state leakage across warm invocations | Warm pool reuses **immutable** `InstancePre<SandboxState>` (compiled code + linked imports) only; every invocation allocates a **brand-new `wasmtime::Store`**, fresh linear memory, fresh `WasiP1Ctx`, and fresh `AgentHostState` KV map. | `test_warm_pool_100_concurrent_burst_and_isolation` |
| **Tampering** | Path traversal (`../../../etc/passwd`) or symlink escape out of VFS | WASI `cap-std` capability-based filesystem handles; zero ambient root mount; read-only preopens enforce `DirPerms::READ` & `FilePerms::READ`. | `test_vfs_capability_isolation_and_traversal_block`, `test_redteam_fs_escape_blocked` |
| **Information Disclosure** | Host secret leakage via environment variables (`AWS_SECRET_ACCESS_KEY`, etc.) | `WasiCtxBuilder` never calls `inherit_env()`; only keys explicitly present in `CapabilityPolicy::env` are injected. | `test_redteam_zero_ambient_env` |
| **Information Disclosure / SSRF** | Cloud metadata (`169.254.169.254`), loopback (`127.0.0.1`, `[::1]`), RFC1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), CGNAT, or `.internal` access | Default-deny egress allowlist (`allowed_egress_hosts: []`), plus a mandatory SSRF IP/hostname blocklist (`is_ssrf_blocked_host`) evaluated **before** the allowlist so even a misconfigured allowlist cannot expose IMDS/loopback. | `test_redteam_ssrf_overrides_allowlist` |
| **Denial of Service (CPU)** | Infinite loop / crypto-mining / algorithmic complexity attack | Dual CPU containment: (1) deterministic Wasmtime **Fuel metering** (`ExecutionStatus::OutOfFuel`) and (2) asynchronous **Epoch Interruption** wall-clock ticker (`ExecutionStatus::Timeout`). | `test_redteam_infinite_loop_out_of_fuel`, `test_redteam_infinite_loop_epoch_timeout` |
| **Denial of Service (RAM)** | Memory bomb (`memory.grow` loop) or host KV / stdout flood | (1) `SandboxLimiter` (`ResourceLimiter`) rejects linear memory growth above `max_memory_bytes` and table growth above `max_table_elements`; (2) `BoundedOutputPipe` caps stdout/stderr at `max_output_bytes` and drops excess bytes; (3) `agent_host::kv_set` caps entry count & value bytes. | `test_redteam_memory_bomb_contained`, `test_redteam_stdout_flood_truncated`, `test_redteam_kv_quota_enforced` |
| **Denial of Service (Concurrency)** | Thundering-herd request burst exhausting host threads/RAM | `WarmPool` enforces a Tokio `Semaphore` bound (`max_concurrent`), isolating CPU-bound Wasm runs on `spawn_blocking` threads while keeping the Axum control plane responsive. | `test_warm_pool_100_concurrent_burst_and_isolation` |
| **Elevation of Privilege** | Out-of-bounds memory read/write via `agent_host` hostcalls | `read_guest_bytes` and `kv_get` perform checked arithmetic (`checked_add`) and bounds checks against the guest's exported linear memory slice before any copy; invalid pointers return `HOST_ERR_INVALID_MEM (-1)`. | `crates/sandbox-core/src/host_api.rs` |

---

## 3. Defense-in-Depth & Known Limitations

1. **Software Fault Isolation (SFI) vs. Hardware Virtualization**: Wasmtime enforces memory safety in software via bounds checks / guard pages and Cranelift codegen. Against untrusted adversarial code at internet scale (e.g., Spectre v1/v2 side channels or a hypothetical JIT compiler bug), production deployments should layer `edge-server` **inside** a hardware-isolated microVM (Firecracker / Cloud Hypervisor) or seccomp-bpf + Linux namespaces container.
2. **DNS Rebinding (Future Live HTTP Egress)**: The current `agent_host::egress_check` validates literal IP addresses and hostnames statically. When wiring live outbound HTTP sockets into `agent_host`, DNS resolution must be performed in the host and the resolved `SocketAddr` re-checked against `is_private_or_reserved_ip` right before `connect()` to defeat DNS rebinding.
3. **Compilation Bomb Mitigation**: Untrusted raw `.wasm` uploads should enforce a maximum module byte size and compile-time budget at the HTTP reverse-proxy / Axum body-limit layer to prevent pathological Cranelift compile times.
