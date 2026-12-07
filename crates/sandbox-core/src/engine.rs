use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use uuid::Uuid;
use wasmtime::{Config, Engine, InstancePre, Linker, Module, Store, Trap};
use wasmtime_wasi::pipe::MemoryInputPipe;
use wasmtime_wasi::preview1::{self, WasiP1Ctx};
use wasmtime_wasi::{DirPerms, FilePerms, I32Exit, WasiCtxBuilder};

use crate::host_api::{link_agent_host, AgentHostState};
use crate::limiter::SandboxLimiter;
use crate::pipe::BoundedOutputPipe;
use crate::policy::CapabilityPolicy;
use crate::result::{ExecutionMode, ExecutionResult, ExecutionStatus, StreamChunk};

const EPOCH_TICK_MS: u64 = 10;

/// Per-invocation isolated state held inside a fresh `wasmtime::Store`.
pub struct SandboxState {
    pub wasi: WasiP1Ctx,
    pub limiter: SandboxLimiter,
    pub agent_host: AgentHostState,
}

/// A compiled, import-resolved WASI module ready for sub-millisecond warm instantiation.
pub struct CompiledSandbox {
    pub sha256: String,
    pub size_bytes: usize,
    pub instance_pre: InstancePre<SandboxState>,
}

/// Core Wasmtime-backed WASI sandbox engine with background epoch ticker.
pub struct SandboxEngine {
    engine: Engine,
    linker: Arc<Linker<SandboxState>>,
    stop_ticker: Arc<AtomicBool>,
    _ticker: Option<JoinHandle<()>>,
}

impl SandboxEngine {
    pub fn new() -> Result<Self> {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        config.cranelift_opt_level(wasmtime::OptLevel::Speed);
        // Enable Wasm SIMD & bulk memory (standard for modern Rust/WASI guests)
        config.wasm_simd(true);
        config.wasm_bulk_memory(true);

        let engine = Engine::new(&config).context("failed to initialize Wasmtime engine")?;
        let mut linker: Linker<SandboxState> = Linker::new(&engine);

        preview1::add_to_linker_sync(&mut linker, |state: &mut SandboxState| &mut state.wasi)
            .context("failed to link WASI preview1")?;
        link_agent_host(&mut linker).context("failed to link agent_host ABI")?;

        let stop_ticker = Arc::new(AtomicBool::new(false));
        let engine_weak = engine.weak();
        let stop_flag = Arc::clone(&stop_ticker);

        let ticker = thread::Builder::new()
            .name("wasi-epoch-ticker".into())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(EPOCH_TICK_MS));
                    if let Some(eng) = engine_weak.upgrade() {
                        eng.increment_epoch();
                    } else {
                        break;
                    }
                }
            })
            .context("failed to spawn epoch ticker thread")?;

        Ok(Self {
            engine,
            linker: Arc::new(linker),
            stop_ticker,
            _ticker: Some(ticker),
        })
    }

    /// Compiles raw `.wasm` (or `.wat` text) bytes into a pre-linked `CompiledSandbox`.
    pub fn compile(&self, raw_bytes: &[u8]) -> Result<CompiledSandbox> {
        let wasm_bytes = wat::parse_bytes(raw_bytes).context("invalid WebAssembly / WAT bytes")?;
        let digest = hex::encode(Sha256::digest(&wasm_bytes));
        let size_bytes = wasm_bytes.len();

        let module =
            Module::new(&self.engine, &wasm_bytes).context("failed to compile Wasm module")?;
        let instance_pre = self
            .linker
            .instantiate_pre(&module)
            .context("failed to pre-link WASI / agent_host imports")?;

        Ok(CompiledSandbox {
            sha256: digest,
            size_bytes,
            instance_pre,
        })
    }

    /// Cold path: compiles + instantiates + executes from raw bytes in one shot.
    pub fn execute_cold(
        &self,
        raw_bytes: &[u8],
        stdin: &[u8],
        policy: &CapabilityPolicy,
        stream_tx: Option<broadcast::Sender<StreamChunk>>,
    ) -> Result<ExecutionResult> {
        let start = Instant::now();
        let compiled = self.compile(raw_bytes)?;
        let mut res = self.execute_compiled_inner(&compiled, stdin, policy, stream_tx, start, ExecutionMode::Cold)?;
        res.duration_us = start.elapsed().as_micros() as u64;
        Ok(res)
    }

    /// Warm path: instantiates a brand-new isolated `Store` from a pre-compiled `CompiledSandbox`.
    pub fn execute_warm(
        &self,
        compiled: &CompiledSandbox,
        stdin: &[u8],
        policy: &CapabilityPolicy,
        stream_tx: Option<broadcast::Sender<StreamChunk>>,
    ) -> Result<ExecutionResult> {
        let start = Instant::now();
        self.execute_compiled_inner(compiled, stdin, policy, stream_tx, start, ExecutionMode::Warm)
    }

    fn execute_compiled_inner(
        &self,
        compiled: &CompiledSandbox,
        stdin: &[u8],
        policy: &CapabilityPolicy,
        stream_tx: Option<broadcast::Sender<StreamChunk>>,
        start: Instant,
        mode: ExecutionMode,
    ) -> Result<ExecutionResult> {
        let execution_id = Uuid::new_v4();

        let (stdout_pipe, stdout_handle) =
            BoundedOutputPipe::new("stdout", policy.max_output_bytes, stream_tx.clone());
        let (stderr_pipe, stderr_handle) =
            BoundedOutputPipe::new("stderr", policy.max_output_bytes, stream_tx);

        let mut wasi_builder = WasiCtxBuilder::new();
        wasi_builder.stdin(MemoryInputPipe::new(stdin.to_vec()));
        wasi_builder.stdout(stdout_pipe);
        wasi_builder.stderr(stderr_pipe);

        // Zero ambient args/env: only pass what is explicitly granted in policy.
        wasi_builder.arg("sandbox");
        for arg in &policy.args {
            wasi_builder.arg(arg);
        }
        for (k, v) in &policy.env {
            wasi_builder.env(k, v);
        }

        if let Some(ref preopen) = policy.preopened_dir {
            let (dir_perms, file_perms) = if preopen.read_only {
                (DirPerms::READ, FilePerms::READ)
            } else {
                (DirPerms::all(), FilePerms::all())
            };
            wasi_builder
                .preopened_dir(&preopen.host_path, &preopen.guest_path, dir_perms, file_perms)
                .with_context(|| {
                    format!(
                        "failed to preopen host dir {:?} as {}",
                        preopen.host_path, preopen.guest_path
                    )
                })?;
        }

        let wasi = wasi_builder.build_p1();
        let limiter = SandboxLimiter::new(policy.max_memory_bytes, policy.max_table_elements);
        let agent_host = AgentHostState::new(
            policy.max_kv_entries,
            policy.max_kv_value_bytes,
            policy.allowed_egress_hosts.clone(),
        );

        let mut store = Store::new(
            &self.engine,
            SandboxState {
                wasi,
                limiter,
                agent_host,
            },
        );

        store.limiter(|s| &mut s.limiter);
        store
            .set_fuel(policy.max_fuel)
            .context("failed to set store fuel")?;

        let ticks = (policy.timeout_ms.max(EPOCH_TICK_MS) + EPOCH_TICK_MS - 1) / EPOCH_TICK_MS;
        store.set_epoch_deadline(ticks);
        store.epoch_deadline_trap();

        let (status, exit_code) = match compiled.instance_pre.instantiate(&mut store) {
            Err(err) => classify_error(err, store.data().limiter.memory_limit_hit()),
            Ok(instance) => {
                match instance.get_typed_func::<(), ()>(&mut store, "_start") {
                    Err(err) => (
                        ExecutionStatus::RuntimeError(format!("missing WASI _start export: {err}")),
                        None,
                    ),
                    Ok(start_fn) => match start_fn.call(&mut store, ()) {
                        Ok(()) => (ExecutionStatus::Success, Some(0)),
                        Err(err) => classify_error(err, store.data().limiter.memory_limit_hit()),
                    },
                }
            }
        };

        let remaining_fuel = store.get_fuel().unwrap_or(0);
        let fuel_consumed = policy.max_fuel.saturating_sub(remaining_fuel);
        let peak_memory_bytes = store.data().limiter.peak_memory_bytes();
        let kv_snapshot = store.data().agent_host.kv_snapshot_utf8();

        // Drop store before reading pipes to ensure any buffered writers are released.
        drop(store);

        let (stdout, stdout_truncated) = stdout_handle.take_utf8();
        let (stderr, stderr_truncated) = stderr_handle.take_utf8();
        let duration_us = start.elapsed().as_micros() as u64;

        Ok(ExecutionResult {
            execution_id,
            status,
            exit_code,
            stdout,
            stderr,
            stdout_truncated,
            stderr_truncated,
            fuel_consumed,
            peak_memory_bytes,
            duration_us,
            mode,
            kv_snapshot,
        })
    }
}

impl Drop for SandboxEngine {
    fn drop(&mut self) {
        self.stop_ticker.store(true, Ordering::Relaxed);
    }
}

fn classify_error(err: anyhow::Error, memory_limit_hit: bool) -> (ExecutionStatus, Option<i32>) {
    if let Some(exit) = err.downcast_ref::<I32Exit>() {
        if exit.0 == 0 {
            return (ExecutionStatus::Success, Some(0));
        }
        return (ExecutionStatus::NonZeroExit(exit.0), Some(exit.0));
    }

    if let Some(trap) = err.downcast_ref::<Trap>() {
        return match trap {
            Trap::OutOfFuel => (ExecutionStatus::OutOfFuel, None),
            Trap::Interrupt => (ExecutionStatus::Timeout, None),
            _ if memory_limit_hit => (ExecutionStatus::MemoryLimitExceeded, None),
            other => (ExecutionStatus::Trap(format!("{other}")), None),
        };
    }

    if memory_limit_hit {
        return (ExecutionStatus::MemoryLimitExceeded, None);
    }

    let msg = format!("{err:#}");
    if msg.contains("out of fuel") {
        (ExecutionStatus::OutOfFuel, None)
    } else if msg.contains("epoch deadline") || msg.contains("interrupt") {
        (ExecutionStatus::Timeout, None)
    } else if msg.contains("memory") && msg.contains("limit") {
        (ExecutionStatus::MemoryLimitExceeded, None)
    } else {
        (ExecutionStatus::RuntimeError(msg), None)
    }
}
