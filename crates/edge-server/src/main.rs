mod routes;
mod ui;

use anyhow::Result;
use clap::Parser;
use edge_pool::WarmPool;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::info;

#[derive(Parser, Debug)]
#[command(name = "edge-server", about = "Serverless WASI Edge Runtime & AI-Agent Sandbox")]
struct Args {
    #[arg(long, default_value_t = 8080)]
    port: u16,

    #[arg(long, default_value_t = 64)]
    max_concurrent: usize,

    /// Optional directory of `.wasm` modules to pre-compile into the warm pool at startup.
    #[arg(long)]
    preload_dir: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "edge_server=info,edge_pool=info".into()),
        )
        .init();

    let args = Args::parse();
    let pool = Arc::new(WarmPool::new(args.max_concurrent)?);

    if let Some(dir) = args.preload_dir {
        if dir.is_dir() {
            for entry in std::fs::read_dir(&dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("wasm") {
                    let name = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("module")
                        .to_string();
                    let bytes = std::fs::read(&path)?;
                    let info = pool.register_module(name, bytes).await?;
                    info!(
                        module = %info.name,
                        sha256 = %&info.sha256[..12],
                        size_bytes = info.size_bytes,
                        "preloaded warm WASI module"
                    );
                }
            }
        }
    }

    let app = routes::build_router(routes::AppState { pool });
    let addr = SocketAddr::from(([127, 0, 0, 1], args.port));
    info!(%addr, max_concurrent = args.max_concurrent, "starting edge-server");

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
