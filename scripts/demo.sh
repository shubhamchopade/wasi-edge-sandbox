#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PORT=18080
GUEST_DIR="$ROOT_DIR/target/guests"
SERVER_BIN="$ROOT_DIR/target/release/edge-server"
CLI_BIN="$ROOT_DIR/target/release/wasi-sandbox"

cleanup() {
  if [[ -n "${SERVER_PID:-}" ]] && kill -0 "$SERVER_PID" 2>/dev/null; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT

echo "================================================================"
echo "  Serverless WASI Edge Runtime & AI-Agent Sandbox — 1-Cmd Demo"
echo "================================================================"

echo ""
echo "[1/5] Starting edge-server on http://127.0.0.1:${PORT} (preloading warm WASI modules)..."
"$SERVER_BIN" --port "$PORT" --max-concurrent 64 --preload-dir "$GUEST_DIR" >/tmp/wasi-edge-demo.log 2>&1 &
SERVER_PID=$!

for _ in $(seq 1 30); do
  if curl -sf "http://127.0.0.1:${PORT}/health" >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done

echo "  Loaded modules:"
curl -s "http://127.0.0.1:${PORT}/v1/modules" | python3 -m json.tool

echo ""
echo "[2/5] Running AI-Agent workload (echo-agent) via WarmPool HTTP API..."
curl -s -X POST "http://127.0.0.1:${PORT}/v1/execute" \
  -H "content-type: application/json" \
  -d '{
    "module": "echo-agent",
    "stdin": "{\"task\":\"analyze\",\"agent\":\"planner-v1\",\"prompt\":\"hello edge\"}",
    "policy": { "allowed_egress_hosts": ["api.openai.com"] }
  }' | python3 -m json.tool

echo ""
echo "[3/5] Running adversarial Red-Team attacks against live server..."
echo "  -> Attack A: Infinite loop (Fuel Cap = 250,000)"
curl -s -X POST "http://127.0.0.1:${PORT}/v1/execute" \
  -H "content-type: application/json" \
  -d '{
    "module": "redteam-abuser",
    "policy": { "args": ["infinite-loop"], "max_fuel": 250000 }
  }' | python3 -c "import sys,json; d=json.load(sys.stdin); print(f'     status={d[\"status\"]} fuel_consumed={d[\"fuel_consumed\"]} duration_us={d[\"duration_us\"]}')"

echo "  -> Attack B: 256 MiB Memory Bomb (Hard Cap = 4 MiB)"
curl -s -X POST "http://127.0.0.1:${PORT}/v1/execute" \
  -H "content-type: application/json" \
  -d '{
    "module": "redteam-abuser",
    "policy": { "args": ["mem-bomb"], "max_memory_bytes": 4194304 }
  }' | python3 -c "import sys,json; d=json.load(sys.stdin); print(f'     status={d[\"status\"]} peak_mem_mib={d[\"peak_memory_bytes\"]/1048576:.2f} duration_us={d[\"duration_us\"]}')"

echo "  -> Attack C: 4 MiB Stdout Flood (Hard Cap = 4 KiB)"
curl -s -X POST "http://127.0.0.1:${PORT}/v1/execute" \
  -H "content-type: application/json" \
  -d '{
    "module": "redteam-abuser",
    "policy": { "args": ["stdout-flood"], "max_output_bytes": 4096 }
  }' | python3 -c "import sys,json; d=json.load(sys.stdin); print(f'     status={d[\"status\"]} stdout_len={len(d[\"stdout\"])} truncated={d[\"stdout_truncated\"]}')"

echo "  -> Attack D: SSRF Cloud Metadata + Loopback Probe (IMDS 169.254.169.254)"
curl -s -X POST "http://127.0.0.1:${PORT}/v1/execute" \
  -H "content-type: application/json" \
  -d '{
    "module": "redteam-abuser",
    "policy": { "args": ["ssrf-probe"], "allowed_egress_hosts": ["169.254.169.254", "127.0.0.1"] }
  }' | python3 -c "import sys,json; d=json.load(sys.stdin); print(f'     status={d[\"status\"]} probe_codes={d[\"stdout\"].strip()} (-5=SSRF_BLOCKED, -4=EGRESS_DENIED)')"

echo ""
echo "[4/5] Live Runtime Telemetry (/v1/metrics)..."
curl -s "http://127.0.0.1:${PORT}/v1/metrics" | python3 -m json.tool

echo ""
echo "[5/5] Running Cold vs Warm + 100-Concurrent Burst Benchmark..."
"$CLI_BIN" bench --wasm "$GUEST_DIR/echo-agent.wasm" --cold-iters 8 --warm-iters 200 --burst-concurrency 100

echo ""
echo "Demo complete!"
