# Serverless WASI Edge Runtime & AI-Agent Sandbox (`wasi-edge-sandbox`)

A multi-tenant, capability-secured **Serverless WASI Edge Runtime & AI-Agent Sandbox** built in Rust on top of **Wasmtime (WASI Preview 1)**, **Tokio**, and **Axum**.

Executes untrusted WebAssembly workloads (AI-agent tool calls, serverless functions, user plugins) with **sub-millisecond warm instantiation**, deterministic CPU/memory/output containment, capability-based VFS isolation, and an SSRF-hardened `agent_host` ABI.

## Measured Benchmarks (Apple Silicon, Release Build)

Measured on `echo-agent.wasm` (42.9 KiB Rust → `wasm32-wasip1` guest with stdin/stdout JSON + `agent_host` KV & egress hostcalls):

| Mode | Iterations / Concurrency | p50 | p95 | p99 | Notes |
|---|---:|---:|---:|---:|---|
| **Cold** (Cranelift JIT + link + run) | 8 iters | `10.14 ms` | `20.47 ms` | `20.47 ms` | Raw `.wasm` → native |
| **Warm** (`InstancePre` + fresh `Store`) | 200 iters | **`0.019 ms`** | `0.021 ms` | `0.025 ms` | **533.6x speedup**, zero shared state |
| **Burst** (`WarmPool` concurrent) | 100 concurrent | `0.252 ms` | `0.879 ms` | `1.007 ms` | **3.71 ms total wall time** |

- **Peak linear memory / sandbox:** `1.06 MiB` (**~963 concurrent sandboxes per GiB RAM**)
- **Red-team containment suite:** **13/13 tests passing (100%)** — infinite loop (fuel + epoch timeout), 256 MiB memory bomb, 4 MiB stdout flood, VFS path traversal (`../../../etc/passwd`), read-only preopen enforcement, cloud metadata SSRF (`169.254.169.254`, `127.0.0.1`, `[::1]`, `metadata.google.internal`), zero ambient host env inheritance, and KV quota enforcement.

## Quickstart (1-Command Demo < 60s)

```bash
# Prerequisites: rustup target add wasm32-wasip1
make demo      # Builds guests + release binaries, starts edge-server, runs live attacks + benchmarks
make test      # Runs all unit, integration, concurrency, and red-team escape/abuse tests
make bench     # Runs reproducible cold vs warm + 100-way burst benchmarks
```

Start the interactive HTTP/SSE control plane & live dark-mode Playground UI:

```bash
cargo run --release --bin edge-server -- --port 8080 --preload-dir target/guests
# Open http://127.0.0.1:8080
```

Run a single untrusted WASI module via CLI with structured JSON telemetry:

```bash
./target/release/wasi-sandbox run target/guests/echo-agent.wasm \
  --stdin '{"task":"summarize"}' \
  --max-mem-mb 16 \
  --max-fuel 5000000 \
  --timeout-ms 1000 \
  --allow-host api.openai.com
```

## HTTP & SSE Control Plane API

| Endpoint | Description |
|---|---|
| `GET /` | Embedded interactive Playground & Live Telemetry UI |
| `GET /health` | Health check |
| `GET /v1/modules` | List pre-compiled warm modules (`name`, `sha256`, `size_bytes`) |
| `POST /v1/modules` | Upload & pre-compile a `.wasm` (`wasm_base64`) or `.wat` module |
| `POST /v1/execute` | Execute warm (`module`) or cold (`wasm_base64`/`wat`) with `CapabilityPolicy` |
| `POST /v1/execute/stream` | Server-Sent Events (SSE) live stdout/stderr chunk streaming + final `result` |
| `GET /v1/metrics` | Live atomic counters + warm/cold p50/p95/p99 latency summaries |

## Documentation

- [PLAN.md](PLAN.md) — Detailed project plan & milestone tracker
- [ARCHITECTURE.md](ARCHITECTURE.md) — System architecture, data structures, and explicit engineering tradeoffs
- [THREAT_MODEL.md](THREAT_MODEL.md) — Formal STRIDE threat model, defense-in-depth matrix, and known limitations
