// 24/7 playback controls check: start, seeks (buffered / history / restart), speeds, 16x scan, audio,
// pause/resume and scrub hold/release, with first-frame times and measured rates. S4_SN=… node tools/pb247-controls.cjs
if (!process.env.S4_SN) throw new Error("set S4_SN");
const WebSocket = require(require("node:path").join(__dirname, "..", "node_modules", "ws"));
const d = new Date(); d.setHours(0,0,0,0);
const T = d.getTime()/1000 - 86400 + 13*3600;
const ws = new WebSocket(`ws://127.0.0.1:8080/ws/playback?sn=${process.env.S4_SN}&t=${T}`);
const t0 = Date.now();
let pos = null, mark = null, video = 0, audio = 0, back = 0, prev = null;
const fmt = (ms) => new Date(ms).toLocaleTimeString("en-US");
ws.on("message", (m, bin) => {
  if (!bin) { const j = JSON.parse(m); if (j.type !== "config") console.log(Date.now()-t0, "ms", j.type, j.error ?? ""); if (j.type === "flush") prev = null; return; }
  if (m[0] === 2) { audio++; return; }
  video++; const w = m.readDoubleBE(8);
  if (prev !== null && w < prev) back++; prev = w; pos = w;
  if (mark && !mark.done) { mark.done = true; console.log(`  ${mark.label}: first frame ${Date.now()-mark.at} ms → ${fmt(w)}`); }
});
const step = (label, msg) => { mark = { label, at: Date.now() }; if (msg) ws.send(JSON.stringify(msg)); };
const wait = (ms) => new Promise(r => setTimeout(r, ms));
const rate = async (label, ms) => { const p0 = pos, a0 = audio, w0 = Date.now(); await wait(ms); console.log(`  ${label}: ${((pos - p0) / (Date.now() - w0)).toFixed(2)}× · audio frames ${audio - a0} · at ${fmt(pos)}`); };
ws.on("open", async () => {
  step("start");
  await wait(3000); await rate("1× muted", 3000);
  step("seek +10s (buffered)", { type: "seek", t: pos + 10000 }); await wait(1500);
  step("seek -20s (history)", { type: "seek", t: pos - 20000 }); await wait(1500);
  step("seek +10min (restart)", { type: "seek", t: pos + 600000 }); await wait(2000);
  ws.send(JSON.stringify({ type: "speed", value: 4 })); await wait(500); await rate("4×", 4000);
  ws.send(JSON.stringify({ type: "speed", value: 8 })); await wait(500); await rate("8×", 4000);
  ws.send(JSON.stringify({ type: "speed", value: 16 })); await wait(1000); await rate("16× scan", 4000);
  ws.send(JSON.stringify({ type: "speed", value: 1 })); await wait(1500); await rate("1× again", 3000);
  ws.send(JSON.stringify({ type: "audio", on: true })); await wait(2500); await rate("1× audio on", 4000);
  ws.send(JSON.stringify({ type: "pause" })); await wait(300); await rate("paused", 2000);
  ws.send(JSON.stringify({ type: "resume" })); await wait(300); await rate("resumed", 2000);
  step("scrub hold", { type: "seek", t: pos - 3600000, hold: true }); await wait(1500); await rate("held", 1500);
  step("release", { type: "seek", t: pos + 5000, hold: false }); await wait(1500); await rate("after release", 2000);
  console.log("backward steps (outside flushes):", back, "video", video);
  ws.close(); setTimeout(() => process.exit(0), 500);
});
