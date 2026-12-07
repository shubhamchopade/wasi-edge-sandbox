use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use axum::Router;
use base64::Engine as _;
use edge_pool::WarmPool;
use futures::stream::Stream;
use sandbox_core::{CapabilityPolicy, StreamChunk};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::ui::DASHBOARD_HTML;

#[derive(Clone)]
pub struct AppState {
    pub pool: Arc<WarmPool>,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index_ui))
        .route("/health", get(health))
        .route("/v1/modules", get(list_modules).post(register_module))
        .route("/v1/execute", post(execute_sync))
        .route("/v1/execute/stream", post(execute_stream))
        .route("/v1/metrics", get(get_metrics))
        .with_state(state)
}

async fn index_ui() -> Html<&'static str> {
    Html(DASHBOARD_HTML)
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok", "runtime": "wasi-edge-sandbox" }))
}

async fn list_modules(State(state): State<AppState>) -> impl IntoResponse {
    Json(state.pool.list_modules())
}

#[derive(Debug, Deserialize)]
struct RegisterModuleRequest {
    name: String,
    wasm_base64: Option<String>,
    wat: Option<String>,
}

async fn register_module(
    State(state): State<AppState>,
    Json(req): Json<RegisterModuleRequest>,
) -> impl IntoResponse {
    let raw_bytes = match (req.wasm_base64, req.wat) {
        (Some(b64), _) => match base64::engine::general_purpose::STANDARD.decode(b64) {
            Ok(b) => b,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": format!("invalid base64: {e}") })),
                )
                    .into_response();
            }
        },
        (None, Some(wat_src)) => wat_src.into_bytes(),
        (None, None) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "provide either wasm_base64 or wat" })),
            )
                .into_response();
        }
    };

    match state.pool.register_module(req.name, raw_bytes).await {
        Ok(info) => (StatusCode::CREATED, Json(info)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": format!("{e:#}") })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct ExecuteRequest {
    /// Registered module name or SHA-256 (warm path).
    module: Option<String>,
    /// Inline base64-encoded `.wasm` (cold path).
    wasm_base64: Option<String>,
    /// Inline WebAssembly Text `.wat` (cold path).
    wat: Option<String>,
    #[serde(default)]
    stdin: String,
    #[serde(default)]
    policy: CapabilityPolicy,
}

async fn execute_sync(
    State(state): State<AppState>,
    Json(req): Json<ExecuteRequest>,
) -> impl IntoResponse {
    let res = run_request(&state.pool, req, None).await;
    match res {
        Ok(exec) => (StatusCode::OK, Json(exec)).into_response(),
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

async fn execute_stream(
    State(state): State<AppState>,
    Json(req): Json<ExecuteRequest>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (tx, mut rx) = broadcast::channel::<StreamChunk>(128);
    let pool = Arc::clone(&state.pool);

    let stream = async_stream::stream! {
        let exec_handle = tokio::spawn(async move {
            run_request(&pool, req, Some(tx)).await
        });

        while let Ok(chunk) = rx.recv().await {
            if let Ok(json) = serde_json::to_string(&chunk) {
                yield Ok(Event::default().event("chunk").data(json));
            }
        }

        match exec_handle.await {
            Ok(Ok(result)) => {
                if let Ok(json) = serde_json::to_string(&result) {
                    yield Ok(Event::default().event("result").data(json));
                }
            }
            Ok(Err((_code, msg))) => {
                yield Ok(Event::default().event("error").data(msg));
            }
            Err(e) => {
                yield Ok(Event::default().event("error").data(format!("task join error: {e}")));
            }
        }
    };

    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn run_request(
    pool: &WarmPool,
    req: ExecuteRequest,
    stream_tx: Option<broadcast::Sender<StreamChunk>>,
) -> Result<sandbox_core::ExecutionResult, (StatusCode, String)> {
    let stdin = req.stdin.into_bytes();

    if let Some(module_ref) = req.module {
        return pool
            .execute_warm(&module_ref, stdin, req.policy, stream_tx)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, format!("{e:#}")));
    }

    let raw_bytes = match (req.wasm_base64, req.wat) {
        (Some(b64), _) => base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid base64: {e}")))?,
        (None, Some(wat_src)) => wat_src.into_bytes(),
        (None, None) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "provide module, wasm_base64, or wat".to_string(),
            ));
        }
    };

    pool.execute_cold(raw_bytes, stdin, req.policy, stream_tx)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("{e:#}")))
}

#[derive(Serialize)]
struct MetricsEnvelope {
    runtime: &'static str,
    metrics: edge_pool::MetricsSnapshot,
}

async fn get_metrics(State(state): State<AppState>) -> impl IntoResponse {
    Json(MetricsEnvelope {
        runtime: "wasi-edge-sandbox",
        metrics: state.pool.metrics(),
    })
}
