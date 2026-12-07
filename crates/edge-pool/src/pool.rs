use anyhow::{anyhow, Result};
use sandbox_core::{
    CapabilityPolicy, CompiledSandbox, ExecutionResult, SandboxEngine, StreamChunk,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use tokio::sync::{broadcast, Semaphore};

use crate::metrics::{MetricsSnapshot, RuntimeMetrics};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleInfo {
    pub name: String,
    pub sha256: String,
    pub size_bytes: usize,
}

struct RegisteredModule {
    info: ModuleInfo,
    compiled: Arc<CompiledSandbox>,
}

/// Content-addressed warm module registry + bounded concurrency execution pool.
///
/// Modules are compiled once into `InstancePre<SandboxState>` (Cranelift JIT +
/// WASI/`agent_host` import resolution), while every invocation gets a brand-new
/// isolated `wasmtime::Store` guarded by a Tokio concurrency semaphore.
pub struct WarmPool {
    engine: Arc<SandboxEngine>,
    by_name: RwLock<HashMap<String, Arc<RegisteredModule>>>,
    by_sha: RwLock<HashMap<String, Arc<RegisteredModule>>>,
    concurrency_limit: Arc<Semaphore>,
    metrics: Arc<RuntimeMetrics>,
}

impl WarmPool {
    pub fn new(max_concurrent: usize) -> Result<Self> {
        let engine = Arc::new(SandboxEngine::new()?);
        Ok(Self {
            engine,
            by_name: RwLock::new(HashMap::new()),
            by_sha: RwLock::new(HashMap::new()),
            concurrency_limit: Arc::new(Semaphore::new(max_concurrent.max(1))),
            metrics: Arc::new(RuntimeMetrics::new()),
        })
    }

    pub fn engine(&self) -> &Arc<SandboxEngine> {
        &self.engine
    }

    /// Compiles and caches a `.wasm` or `.wat` module under `name` and its SHA-256 digest.
    pub async fn register_module(&self, name: String, raw_bytes: Vec<u8>) -> Result<ModuleInfo> {
        let engine = Arc::clone(&self.engine);
        let compiled = tokio::task::spawn_blocking(move || engine.compile(&raw_bytes)).await??;
        let info = ModuleInfo {
            name: name.clone(),
            sha256: compiled.sha256.clone(),
            size_bytes: compiled.size_bytes,
        };
        let entry = Arc::new(RegisteredModule {
            info: info.clone(),
            compiled: Arc::new(compiled),
        });
        self.by_sha
            .write()
            .unwrap()
            .insert(info.sha256.clone(), Arc::clone(&entry));
        self.by_name.write().unwrap().insert(name, entry);
        Ok(info)
    }

    pub fn list_modules(&self) -> Vec<ModuleInfo> {
        let guard = self.by_name.read().unwrap();
        let mut out: Vec<ModuleInfo> = guard.values().map(|m| m.info.clone()).collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    fn resolve(&self, name_or_sha: &str) -> Option<Arc<CompiledSandbox>> {
        if let Some(m) = self.by_name.read().unwrap().get(name_or_sha) {
            return Some(Arc::clone(&m.compiled));
        }
        self.by_sha
            .read()
            .unwrap()
            .get(name_or_sha)
            .map(|m| Arc::clone(&m.compiled))
    }

    /// Warm-path execution of a registered module with bounded concurrency.
    pub async fn execute_warm(
        &self,
        name_or_sha: &str,
        stdin: Vec<u8>,
        policy: CapabilityPolicy,
        stream_tx: Option<broadcast::Sender<StreamChunk>>,
    ) -> Result<ExecutionResult> {
        let compiled = self
            .resolve(name_or_sha)
            .ok_or_else(|| anyhow!("module not found: {name_or_sha}"))?;

        let _permit = self
            .concurrency_limit
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| anyhow!("pool closed"))?;

        let engine = Arc::clone(&self.engine);
        let metrics = Arc::clone(&self.metrics);
        metrics.inc_active();

        let result = tokio::task::spawn_blocking(move || {
            engine.execute_warm(&compiled, &stdin, &policy, stream_tx)
        })
        .await;

        metrics.dec_active();
        let exec_res = result??;
        metrics.record(&exec_res);
        Ok(exec_res)
    }

    /// Cold-path execution directly from raw `.wasm` / `.wat` bytes.
    pub async fn execute_cold(
        &self,
        raw_bytes: Vec<u8>,
        stdin: Vec<u8>,
        policy: CapabilityPolicy,
        stream_tx: Option<broadcast::Sender<StreamChunk>>,
    ) -> Result<ExecutionResult> {
        let _permit = self
            .concurrency_limit
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| anyhow!("pool closed"))?;

        let engine = Arc::clone(&self.engine);
        let metrics = Arc::clone(&self.metrics);
        metrics.inc_active();

        let result = tokio::task::spawn_blocking(move || {
            engine.execute_cold(&raw_bytes, &stdin, &policy, stream_tx)
        })
        .await;

        metrics.dec_active();
        let exec_res = result??;
        metrics.record(&exec_res);
        Ok(exec_res)
    }

    pub fn metrics(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }
}
