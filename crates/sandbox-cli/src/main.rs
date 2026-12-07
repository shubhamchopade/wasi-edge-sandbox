use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use edge_pool::{summarize_slice, WarmPool};
use sandbox_core::{CapabilityPolicy, PreopenConfig, SandboxEngine};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "wasi-sandbox",
    about = "CLI for Serverless WASI Edge Runtime & AI-Agent Sandbox"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Execute a `.wasm` or `.wat` workload in an isolated micro-sandbox and print JSON telemetry.
    Run {
        wasm: PathBuf,
        #[arg(long, default_value = "")]
        stdin: String,
        #[arg(long, default_value_t = 16)]
        max_mem_mb: usize,
        #[arg(long, default_value_t = 50_000_000)]
        max_fuel: u64,
        #[arg(long, default_value_t = 2_000)]
        timeout_ms: u64,
        #[arg(long, default_value_t = 65_536)]
        max_output_bytes: usize,
        /// Preopen directory as HOST_PATH:GUEST_PATH[:ro|rw]
        #[arg(long)]
        preopen: Option<String>,
        #[arg(long = "allow-host")]
        allow_hosts: Vec<String>,
        #[arg(long = "env")]
        envs: Vec<String>,
        #[arg(long = "arg")]
        args: Vec<String>,
    },

    /// Benchmark cold compilation vs. warm `InstancePre` instantiation and 100-way burst concurrency.
    Bench {
        #[arg(long)]
        wasm: PathBuf,
        #[arg(long, default_value_t = 10)]
        cold_iters: usize,
        #[arg(long, default_value_t = 200)]
        warm_iters: usize,
        #[arg(long, default_value_t = 100)]
        burst_concurrency: usize,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Run {
            wasm,
            stdin,
            max_mem_mb,
            max_fuel,
            timeout_ms,
            max_output_bytes,
            preopen,
            allow_hosts,
            envs,
            args,
        } => {
            let bytes =
                std::fs::read(&wasm).with_context(|| format!("failed to read {:?}", wasm))?;
            let mut policy = CapabilityPolicy {
                max_memory_bytes: max_mem_mb * 1024 * 1024,
                max_fuel,
                timeout_ms,
                max_output_bytes,
                args,
                allowed_egress_hosts: allow_hosts,
                ..Default::default()
            };

            for kv in envs {
                if let Some((k, v)) = kv.split_once('=') {
                    policy.env.insert(k.to_string(), v.to_string());
                }
            }

            if let Some(spec) = preopen {
                let parts: Vec<&str> = spec.split(':').collect();
                if parts.len() >= 2 {
                    let read_only = parts.get(2).copied().unwrap_or("ro") != "rw";
                    policy.preopened_dir = Some(PreopenConfig {
                        host_path: PathBuf::from(parts[0]),
                        guest_path: parts[1].to_string(),
                        read_only,
                    });
                }
            }

            let engine = SandboxEngine::new()?;
            let stdin_bytes = stdin.into_bytes();
            let res = tokio::task::spawn_blocking(move || {
                engine.execute_cold(&bytes, &stdin_bytes, &policy, None)
            })
            .await??;
            println!("{}", serde_json::to_string_pretty(&res)?);
        }

        Commands::Bench {
            wasm,
            cold_iters,
            warm_iters,
            burst_concurrency,
        } => {
            let bytes =
                std::fs::read(&wasm).with_context(|| format!("failed to read {:?}", wasm))?;
            let bytes_for_bench = bytes.clone();

            let (cold_us, warm_us, peak_mem, compiled_size_bytes) =
                tokio::task::spawn_blocking(move || -> Result<_> {
                    let payload = br#"{"task":"bench","agent":"eval","input":"benchmark payload"}"#;
                    let policy = CapabilityPolicy::default();

                    let engine = SandboxEngine::new()?;
                    let mut cold_us = Vec::with_capacity(cold_iters);
                    for _ in 0..cold_iters {
                        let res = engine.execute_cold(&bytes_for_bench, payload, &policy, None)?;
                        assert!(res.status.is_ok(), "cold run failed: {:?}", res.status);
                        cold_us.push(res.duration_us);
                    }

                    let compiled = engine.compile(&bytes_for_bench)?;
                    let size_bytes = compiled.size_bytes;
                    // 1 warmup iteration to prime CPU caches
                    let _ = engine.execute_warm(&compiled, payload, &policy, None)?;

                    let mut warm_us = Vec::with_capacity(warm_iters);
                    let mut peak_mem = 0usize;
                    for _ in 0..warm_iters {
                        let res = engine.execute_warm(&compiled, payload, &policy, None)?;
                        assert!(res.status.is_ok(), "warm run failed: {:?}", res.status);
                        peak_mem = peak_mem.max(res.peak_memory_bytes);
                        warm_us.push(res.duration_us);
                    }
                    Ok((cold_us, warm_us, peak_mem, size_bytes))
                })
                .await??;

            // Concurrent burst test via WarmPool
            let pool = Arc::new(WarmPool::new(burst_concurrency)?);
            pool.register_module("bench".into(), bytes).await?;

            let burst_start = Instant::now();
            let mut handles = Vec::with_capacity(burst_concurrency);
            for i in 0..burst_concurrency {
                let pool = Arc::clone(&pool);
                let stdin = format!(r#"{{"task":"burst","id":{i}}}"#).into_bytes();
                handles.push(tokio::spawn(async move {
                    pool.execute_warm("bench", stdin, CapabilityPolicy::default(), None)
                        .await
                }));
            }

            let mut burst_us = Vec::with_capacity(burst_concurrency);
            for h in handles {
                let res = h.await??;
                assert!(res.status.is_ok(), "burst run failed: {:?}", res.status);
                burst_us.push(res.duration_us);
            }
            let burst_wall_ms = burst_start.elapsed().as_secs_f64() * 1000.0;

            let cold_sum = summarize_slice(&cold_us);
            let warm_sum = summarize_slice(&warm_us);
            let burst_sum = summarize_slice(&burst_us);
            let speedup = if warm_sum.p50_us > 0 {
                cold_sum.p50_us as f64 / warm_sum.p50_us as f64
            } else {
                0.0
            };
            let density_per_gb = if peak_mem > 0 {
                (1024 * 1024 * 1024) / peak_mem
            } else {
                0
            };

            println!("================================================================");
            println!("  WASI Edge Sandbox Benchmark Report");
            println!("  Module: {:?} ({:.1} KiB)", wasm, compiled_size_bytes as f64 / 1024.0);
            println!("================================================================");
            println!(
                "  Cold ({:>3} iters) | p50: {:>8.2} ms | p95: {:>8.2} ms | p99: {:>8.2} ms",
                cold_sum.count,
                cold_sum.p50_us as f64 / 1000.0,
                cold_sum.p95_us as f64 / 1000.0,
                cold_sum.p99_us as f64 / 1000.0
            );
            println!(
                "  Warm ({:>3} iters) | p50: {:>8.3} ms | p95: {:>8.3} ms | p99: {:>8.3} ms",
                warm_sum.count,
                warm_sum.p50_us as f64 / 1000.0,
                warm_sum.p95_us as f64 / 1000.0,
                warm_sum.p99_us as f64 / 1000.0
            );
            println!(
                "  Burst ({:>3} conc) | p50: {:>8.3} ms | p95: {:>8.3} ms | p99: {:>8.3} ms | wall: {:.2} ms",
                burst_sum.count,
                burst_sum.p50_us as f64 / 1000.0,
                burst_sum.p95_us as f64 / 1000.0,
                burst_sum.p99_us as f64 / 1000.0,
                burst_wall_ms
            );
            println!("----------------------------------------------------------------");
            println!("  Warm-vs-Cold p50 Speedup : {:.1}x", speedup);
            println!(
                "  Peak Linear Memory / Run : {:.2} MiB (~{} concurrent sandboxes / GiB)",
                peak_mem as f64 / (1024.0 * 1024.0),
                density_per_gb
            );
            println!("================================================================");
        }
    }

    Ok(())
}
