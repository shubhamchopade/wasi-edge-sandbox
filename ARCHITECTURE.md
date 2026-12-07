# Architecture — Serverless WASI Edge Runtime & AI-Agent Sandbox

## High-Level System Diagram

```text
                        ┌──────────────────────────────────────────────┐
                        │           Clients / AI Agents / CLI          │
                        │   HTTP JSON  │  SSE Stream  │  wasi-sandbox  │
                        └──────┬──────────────┬───────────────┬────────┘
                               │              │               │
                               ▼              ▼               ▼
                  ┌───────────────────────────────────────────────────────┐
                  │          edge-server (Axum Control Plane)             │
                  │  POST /v1/modules   POST /v1/execute (+ /stream SSE)  │
                  │  GET  /v1/metrics   GET  / (Live Playground UI)       │
                  └───────────────────────────┬───────────────────────────┘
                                              │
                                              ▼
                  ┌───────────────────────────────────────────────────────┐
                  │         edge-pool (WarmPool & ModuleRegistry)         │
                  │  • SHA-256 Content-Addressed Compiled Module Cache    │
                  │  • Pre-linked InstancePre<SandboxState> (zero-link)   │
                  │  • Tokio Semaphore (bounded max-concurrency)          │
                  │  • Atomic RuntimeMetrics + p50/p95/p99 Histogram      │
                  └───────────────────────────┬───────────────────────────┘
                                              │ spawn_blocking (fresh Store per call)
                        ┌─────────────────────┴─────────────────────┐
                        ▼                                           ▼
        ┌───────────────────────────────┐           ┌───────────────────────────────┐
        │   WASI Micro-Sandbox #1       │           │   WASI Micro-Sandbox #N       │
        │  • Fresh Store<SandboxState>  │           │  • Fresh Store<SandboxState>  │
        │  • ResourceLimiter (Mem Cap)  │           │  • ResourceLimiter (Mem Cap)  │
        │  • Fuel Meter (CPU Cap)       │           │  • Fuel Meter (CPU Cap)       │
        │  • Epoch Deadline (Wall Time) │           │  • Epoch Deadline (Wall Time) │
        │  • Bounded Stdout/Stderr Pipe │           │  • Bounded Stdout/Stderr Pipe │
        │  • Scoped VFS Preopen (RO/RW) │           │  • Scoped VFS Preopen (RO/RW) │
        │  • agent_host ABI (KV/Egress) │           │  • agent_host ABI (KV/Egress) │
        └───────────────────────────────┘           └───────────────────────────────┘
```

## Core Isolation & Execution Model

### 1. Cold Path vs. Warm Path
- **Cold execution**: Parses raw `.wasm`/`.wat` bytes → Cranelift JIT compiles to native machine code (`wasmtime::Module::new`) → resolves WASI Preview 1 & `agent_host` imports via `Linker::instantiate_pre` → allocates a fresh `Store` → instantiates & executes `_start`.
- **Warm execution (`WarmPool`)**: Modules are registered once and keyed by their **SHA-256 digest** (or logical name). The `ModuleRegistry` stores an `Arc<InstancePre<SandboxState>>` where Cranelift compilation and import resolution are already complete. Each invocation creates a **brand-new `Store<SandboxState>`** (zero shared mutable linear memory across tenants/invocations) and instantiates directly from `InstancePre` in **sub-millisecond** latency.

### 2. Multi-Layer Resource Containment
Every `Store<SandboxState>` enforces five independent boundaries:
1. **Linear Memory & Table Cap (`SandboxLimiter`)**: Implements `wasmtime::ResourceLimiter`. Rejects `memory.grow` and `table.grow` beyond `policy.max_memory_bytes` and `policy.max_table_elements`, while recording `peak_memory_bytes`.
2. **Deterministic CPU Metering (Fuel)**: `Config::consume_fuel(true)`. Each `Store` is funded with `policy.max_fuel` units. Infinite loops or CPU-burn attacks trap deterministically with `ExecutionStatus::OutOfFuel`.
3. **Wall-Clock Preemption (Epoch Interruption)**: `Config::epoch_interruption(true)`. A lightweight background daemon thread increments `engine.increment_epoch()` every 10ms. Each `Store` sets an epoch deadline of `ceil(timeout_ms / 10)` ticks, guaranteeing termination even if fuel is generous or hostcalls stall.
4. **Output Flood Protection (`BoundedPipe`)**: Custom `StdoutStream` / `OutputStream` implementation wrapping a capped buffer (`policy.max_output_bytes`) plus optional Tokio broadcast channel for live SSE streaming. Excess bytes are dropped and flagged (`stdout_truncated: true`) instead of exhausting host RAM.
5. **Capability-Based VFS & Zero Ambient Authority**:
   - No environment variables inherited unless explicitly listed in `policy.env`.
   - No filesystem access unless `policy.preopened_dir` is explicitly configured; WASI `cap-std` blocks `..` path traversal and symlink escapes out of the preopened root.
   - No raw sockets exposed to guests. Network egress is mediated solely through the `agent_host::http_egress_check` / allowlist gate, which denies by default and blocks RFC1918, loopback, link-local (`169.254.169.254` cloud metadata), and IPv6 ULA/loopback ranges.

### 3. Custom AI-Agent Hostcall ABI (`agent_host`)
To support real AI-agent tool execution without granting ambient host permissions, `sandbox-core` links a minimal, capability-gated host module `agent_host`:
- `kv_set(key_ptr, key_len, val_ptr, val_len) -> i32`: Writes to an invocation-scoped (or session-scoped) bounded KV store (capped entry count and value size).
- `kv_get(key_ptr, key_len, out_ptr, out_cap) -> i32`: Reads from the scoped KV store into guest linear memory.
- `egress_check(url_ptr, url_len) -> i32`: Evaluates a target URL against the sandbox's default-deny egress policy and SSRF IP/host blocklist (returns `0` if allowed, negative error code if denied).

## Key Engineering Tradeoffs

| Decision | Chosen Approach | Tradeoff / Alternative |
|---|---|---|
| **Isolation Boundary** | Wasmtime software fault isolation (SFI) + WASI capabilities | **Pro:** <1ms warm start, 1000s of sandboxes/GB RAM, cross-platform (macOS/Linux). **Con:** Relies on Wasmtime/Cranelift memory safety + Spectre mitigations rather than hardware virtualization (Firecracker). Production deployments often pair WASI *inside* a microVM for defense-in-depth. |
| **Warm Reuse Strategy** | Reuse `InstancePre` (compiled code + resolved imports), **fresh `Store` per run** | **Pro:** Zero cross-request state leakage, no dirty-memory scrub bugs, fresh PRNG/clocks per invocation, still sub-ms. **Con:** Slightly slower than CoW memory snapshot restore for huge (>50MB) initialized runtimes. |
| **WASI Version** | WASI Preview 1 (`wasm32-wasip1`) + custom `agent_host` module | **Pro:** Universal toolchain support (`rustc --target wasm32-wasip1`, TinyGo, Emscripten, Zig), zero extra CLI tooling required to build guests. **Con:** Component Model (WASIp2) WIT bindings are cleaner for complex typed interfaces; easy future upgrade path via `wasmtime::component`. |
| **Concurrency Model** | Tokio async control plane + `spawn_blocking` + `Semaphore` | **Pro:** CPU-bound Wasm execution never starves the Axum event loop; bounded concurrency prevents OOM under burst load. **Con:** Bounded by Tokio blocking threadpool size for pure CPU workloads. |
