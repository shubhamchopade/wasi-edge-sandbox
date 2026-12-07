# Serverless WASI Edge Runtime & AI-Agent Sandbox — Project Plan

> **Project:** `wasi-edge-sandbox`
> **Stack:** Rust + Wasmtime (WASI Preview 1) + Tokio + Axum
> **Target Roles:** AI Infrastructure, Security Engineering, Cloud & Edge Platforms

## 1. Vision & Objectives

Build a production-grade, multi-tenant **Serverless WASI Edge Runtime & AI-Agent Sandbox** capable of executing untrusted WebAssembly workloads (AI-agent tool calls, serverless edge functions, user plugins) with:
- **Sub-millisecond warm instantiation** via content-addressed AOT compilation (`Module` + `InstancePre`) and fresh per-invocation `Store` isolation.
- **Defense-in-depth resource & capability enforcement**: linear memory caps (`ResourceLimiter`), deterministic CPU instruction metering (Wasmtime Fuel), wall-clock preemption (Epoch Interruption), bounded stdout/stderr pipes, capability-based VFS preopens, and default-deny network egress with SSRF IP-range filtering.
- **AI-Agent Hostcall ABI (`agent_host`)**: safe, policy-gated host functions for scoped KV state and allowlisted HTTP egress so agents can run stateful tool invocations without ambient host authority.
- **Full Control Plane**: HTTP + Server-Sent Events (SSE) streaming API, embedded interactive playground/telemetry dashboard, and a standalone CLI (`wasi-sandbox`).
- **Automated Red-Team & Benchmark Suite**: 7+ adversarial escape/abuse tests (100% pass rate), 100-way concurrent burst load testing, and reproducible cold-vs-warm latency histograms (p50/p95/p99).

---

## 2. Architecture & Crate Breakdown

| Crate / Path | Responsibility | Key Components |
|---|---|---|
| `crates/sandbox-core` | Core Wasmtime WASI sandbox engine | `CapabilityPolicy`, `SandboxLimiter`, `BoundedPipe`, `AgentHostState`, `SandboxEngine`, `ExecutionResult` |
| `crates/edge-pool` | Content-addressed module registry, warm pool & telemetry | `ModuleRegistry` (SHA-256), `WarmPool` (`InstancePre` + semaphore concurrency control), `RuntimeMetrics` |
| `crates/edge-server` | Serverless HTTP/SSE control plane & UI | Axum REST API (`/v1/modules`, `/v1/execute`, `/v1/execute/stream`, `/v1/metrics`), embedded dashboard |
| `crates/sandbox-cli` | Operator & developer CLI (`wasi-sandbox`) | `run` (JSON telemetry), `bench` (cold vs warm p50/p95/p99 + concurrency burst) |
| `guests/echo-agent` | Real Rust → `wasm32-wasip1` AI-agent tool workload | JSON stdin/stdout processing + `agent_host` KV hostcall demo |
| `guests/fs-worker` | Capability-based VFS test guest | Reads `/sandbox/input.txt`, attempts `../../../etc/passwd` escape |
| `guests/redteam-abuser` | Multi-mode adversarial guest binary | `infinite-loop`, `mem-bomb`, `stdout-flood`, `fs-escape`, `ssrf-probe`, `stack-overflow`, `env-leak` |
| `tests/integration_redteam.rs` | Automated red-team & concurrency suite | Verifies 100% containment across all abuse vectors + 100 concurrent burst |

---

## 3. Execution Milestones

### Phase 1 — Foundation & Sandbox Core (`sandbox-core`)
- [x] Scaffold Rust workspace, `Makefile`, `PLAN.md`, `ARCHITECTURE.md`
- [x] Implement `CapabilityPolicy` (memory cap, fuel budget, wall-clock timeout, stdout/stderr cap, env allowlist, preopened dir, egress allowlist)
- [x] Implement `SandboxLimiter` (`wasmtime::ResourceLimiter`) tracking peak memory and enforcing hard linear memory / table limits
- [x] Implement `BoundedPipe` for non-blocking stdout/stderr capture with hard byte caps and live chunk streaming
- [x] Implement `agent_host` custom hostcall ABI (`kv_get`, `kv_set`, `egress_check`) with SSRF private-IP blocklist
- [x] Implement `SandboxEngine` with background epoch ticker thread, fuel metering, and `InstancePre` compilation

### Phase 2 — Warm Pool, Concurrency & Control Plane (`edge-pool`, `edge-server`, `sandbox-cli`)
- [x] Implement SHA-256 content-addressed `ModuleRegistry` + `WarmPool` with bounded concurrency semaphore and per-invocation fresh `Store`
- [x] Implement `RuntimeMetrics` (atomic counters + ring-buffered latency samples for p50/p95/p99)
- [x] Build Axum `edge-server` with module upload, sync execution, SSE streaming execution, Prometheus-friendly JSON metrics, and embedded Playground UI
- [x] Build `wasi-sandbox` CLI with `run` (structured JSON) and `bench` (cold vs warm + 100-concurrent burst)

### Phase 3 — Real WASI Guests & Red-Team Suite (`guests/*`, `tests/*`)
- [x] Compile real `wasm32-wasip1` guests: `echo-agent`, `fs-worker`, `redteam-abuser`
- [x] Implement automated red-team test suite covering all 7 abuse vectors + 100-way concurrent burst isolation
- [x] Verify 100% test pass rate via `make test`

### Phase 4 — Benchmarks, 1-Command Demo & Documentation
- [x] Run reproducible cold vs warm benchmarks (`make bench`) and record actual p50/p95/p99 numbers
- [x] Build 1-command end-to-end demo (`make demo`) runnable in under 60 seconds
- [x] Author `THREAT_MODEL.md` (STRIDE analysis, defense-in-depth, known limitations) and update `README.md`
