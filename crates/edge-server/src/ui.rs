pub const DASHBOARD_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>WASI Edge Runtime & AI-Agent Sandbox</title>
<style>
  :root { --bg:#0b101b; --card:#121928; --border:#1f2a40; --text:#e5ecf6; --muted:#8b9bb8; --accent:#22d3ee; --ok:#34d399; --err:#f87171; }
  * { box-sizing:border-box; }
  body { margin:0; font-family:ui-sans-serif,system-ui,-apple-system,sans-serif; background:var(--bg); color:var(--text); }
  header { padding:18px 28px; border-bottom:1px solid var(--border); display:flex; justify-content:space-between; align-items:center; }
  header h1 { margin:0; font-size:18px; letter-spacing:.3px; }
  .badge { font-size:12px; color:var(--accent); border:1px solid #164e63; background:#083344; padding:4px 10px; border-radius:999px; }
  main { max-width:1200px; margin:24px auto; padding:0 20px; display:grid; grid-template-columns:1.1fr 1fr; gap:20px; }
  .card { background:var(--card); border:1px solid var(--border); border-radius:12px; padding:18px; }
  h2 { margin:0 0 12px; font-size:14px; text-transform:uppercase; letter-spacing:.8px; color:var(--muted); }
  label { display:block; font-size:12px; color:var(--muted); margin:10px 0 4px; }
  select, input, textarea { width:100%; background:#0b1220; color:var(--text); border:1px solid var(--border); border-radius:8px; padding:9px 11px; font-family:ui-monospace,monospace; font-size:13px; }
  textarea { min-height:92px; resize:vertical; }
  .row { display:grid; grid-template-columns:1fr 1fr 1fr; gap:10px; }
  button { margin-top:14px; background:var(--accent); color:#042f2e; font-weight:700; border:0; border-radius:8px; padding:10px 16px; cursor:pointer; }
  button:hover { filter:brightness(1.1); }
  pre { background:#070b14; border:1px solid var(--border); border-radius:8px; padding:12px; overflow:auto; font-size:12px; line-height:1.45; max-height:360px; }
  .kpis { display:grid; grid-template-columns:repeat(4,1fr); gap:10px; margin-bottom:14px; }
  .kpi { background:#0b1220; border:1px solid var(--border); border-radius:8px; padding:10px; }
  .kpi .v { font-size:20px; font-weight:700; color:var(--accent); }
  .kpi .k { font-size:11px; color:var(--muted); margin-top:2px; }
</style>
</head>
<body>
<header>
  <h1>Serverless WASI Edge Runtime &amp; AI-Agent Sandbox</h1>
  <span class="badge">Wasmtime WASI · Fuel + Epoch + Memory Caps</span>
</header>
<main>
  <section class="card">
    <h2>Execute Sandboxed Workload</h2>
    <label>Registered WASI Module</label>
    <select id="module"></select>
    <label>Arguments (space-separated)</label>
    <input id="args" placeholder="e.g. infinite-loop or mem-bomb" />
    <label>Stdin Payload</label>
    <textarea id="stdin">{"task":"summarize","agent":"planner-v1","input":"hello from edge sandbox"}</textarea>
    <div class="row">
      <div><label>Max Memory (MiB)</label><input id="mem" type="number" value="16" /></div>
      <div><label>Max Fuel</label><input id="fuel" type="number" value="50000000" /></div>
      <div><label>Timeout (ms)</label><input id="timeout" type="number" value="2000" /></div>
    </div>
    <button onclick="runExec()">Run in Micro-Sandbox</button>
    <label>Execution Result (JSON)</label>
    <pre id="out">Ready.</pre>
  </section>
  <section class="card">
    <h2>Live Runtime Telemetry</h2>
    <div class="kpis">
      <div class="kpi"><div class="v" id="k-total">0</div><div class="k">Total Runs</div></div>
      <div class="kpi"><div class="v" id="k-p50">0 µs</div><div class="k">Warm p50</div></div>
      <div class="kpi"><div class="v" id="k-p99">0 µs</div><div class="k">Warm p99</div></div>
      <div class="kpi"><div class="v" id="k-traps">0</div><div class="k">Blocked Traps</div></div>
    </div>
    <pre id="metrics">Loading...</pre>
  </section>
</main>
<script>
async function loadModules() {
  const res = await fetch('/v1/modules');
  const mods = await res.json();
  const sel = document.getElementById('module');
  sel.innerHTML = mods.map(m => `<option value="${m.name}">${m.name} (${(m.size_bytes/1024).toFixed(1)} KiB)</option>`).join('');
}
async function refreshMetrics() {
  const res = await fetch('/v1/metrics');
  const data = await res.json();
  const m = data.metrics;
  document.getElementById('k-total').textContent = m.total_executions;
  document.getElementById('k-p50').textContent = m.warm_latency.p50_us + ' µs';
  document.getElementById('k-p99').textContent = m.warm_latency.p99_us + ' µs';
  document.getElementById('k-traps').textContent = m.fuel_traps + m.timeouts + m.oom_traps;
  document.getElementById('metrics').textContent = JSON.stringify(m, null, 2);
}
async function runExec() {
  const args = document.getElementById('args').value.trim();
  const body = {
    module: document.getElementById('module').value,
    stdin: document.getElementById('stdin').value,
    policy: {
      args: args ? args.split(/\s+/) : [],
      max_memory_bytes: Number(document.getElementById('mem').value) * 1024 * 1024,
      max_fuel: Number(document.getElementById('fuel').value),
      timeout_ms: Number(document.getElementById('timeout').value)
    }
  };
  const res = await fetch('/v1/execute', { method:'POST', headers:{'content-type':'application/json'}, body: JSON.stringify(body) });
  document.getElementById('out').textContent = JSON.stringify(await res.json(), null, 2);
  refreshMetrics();
}
loadModules();
refreshMetrics();
setInterval(refreshMetrics, 2500);
</script>
</body>
</html>
"##;
