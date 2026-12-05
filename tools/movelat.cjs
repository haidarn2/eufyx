// Measure PTZ click latency: HTTP round trip, and time until motion shows up in the live stream
// (P-frame sizes jump when the picture moves). Sends small alternating left/right steps.
const { WebSocket } = require(require("path").join(__dirname, "..", "node_modules", "ws"));
const sn = (process.env.S4_SN || "");
const zoom = Number(process.argv[2] || 3), n = Number(process.argv[3] || 4);
const frames = []; // {recv, size, key}
const ws = new WebSocket("ws://127.0.0.1:8080/ws/live?mode=frames&sn=" + sn, { origin: "http://127.0.0.1:8080" });
ws.on("message", (m, bin) => { if (bin && m[0] === 1) frames.push({ recv: m.readDoubleBE(8), now: Date.now(), size: m.length - 16, key: !!(m[1] & 1) }); });
const wait = ms => new Promise(r => setTimeout(r, ms));
(async () => {
  await new Promise(r => ws.on("open", r));
  await wait(22000);
  for (let i = 0; i < n; i++) {
    const dir = i % 2 ? "right" : "left";
    const base = frames.slice(-30).filter(f => !f.key).map(f => f.size).sort((a, b) => a - b);
    const med = base[Math.floor(base.length / 2)];
    const t0 = Date.now();
    const r = await fetch(`http://127.0.0.1:8080/api/devices/${sn}/ptz`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ op: "move", dir, zoom }) });
    const tHttp = Date.now() - t0;
    await r.text();
    await wait(6000);
    const after = frames.filter(f => f.now >= t0 && !f.key);
    const first = after.find((f, i) => f.size > med * 2 && after[i + 1]?.size > med * 2);
    const big = after.filter(f => f.size > med * 2);
    const last = big[big.length - 1];
    console.log(`${dir.padEnd(5)} http ${String(tHttp).padStart(4)}ms | motion visible at +${first ? first.now - t0 : "?"}ms (frame left HomeBase at +${first ? Math.round(first.recv - t0) : "?"}) | motion lasts ~${first && last ? last.now - first.now : "?"}ms | baseline P-frame ${med}B`);
  }
  ws.close();
})();
