// 24/7 playback check: asks for yesterday's footage ranges, then streams from yesterday 12:00 (or
// PB_T, unix seconds) for PB_SECS seconds and reports pacing. Usage: S4_SN=… node tools/pb247.cjs
const path = require("node:path");
const WebSocket = require(path.join(__dirname, "..", "node_modules", "ws"));
const sn = process.env.S4_SN;
if (!sn) throw new Error("set S4_SN");
const base = "127.0.0.1:8080";
const day = new Date();
day.setHours(0, 0, 0, 0);
const from = day.getTime() / 1000 - 86400;

(async () => {
  const r = await fetch(`http://${base}/api/devices/${sn}/continuous?from=${from}&to=${from + 86400}`);
  const j = await r.json();
  console.log("ranges", r.status, JSON.stringify(j.ranges?.map((x) => [new Date(x.start * 1000).toLocaleTimeString(), new Date(x.end * 1000).toLocaleTimeString()]) ?? j));

  const t = Number(process.env.PB_T || from + 12 * 3600);
  const secs = Number(process.env.PB_SECS || 20);
  const t0 = Date.now();
  const ws = new WebSocket(`ws://${base}/ws/playback?sn=${sn}&t=${t}`);
  let maxStep = 0, back = 0, prevWall = null;
  let v = 0, a = 0, keys = 0, firstAt = null, firstWall = null, lastWall = null;
  const ctl = [];
  ws.on("message", (data, isBinary) => {
    if (!isBinary) return ctl.push(`${Date.now() - t0}ms ${data.toString().slice(0, 160)}`);
    const kind = data[0];
    if (kind === 1) {
      v++;
      if (data[1] & 1) keys++;
      const wall = data.readDoubleBE(8);
      if (firstAt === null) { firstAt = Date.now() - t0; firstWall = wall; }
      if (prevWall !== null) { maxStep = Math.max(maxStep, wall - prevWall); if (wall < prevWall) back++; }
      prevWall = wall;
      lastWall = wall;
    } else a++;
  });
  ws.on("close", () => console.log("closed by server"));
  setTimeout(() => {
    const el = (Date.now() - t0 - firstAt) / 1000;
    console.log(ctl.join("\n"));
    console.log({ firstFrameMs: firstAt, video: v, keys, audio: a, fps: +(v / el).toFixed(1),
      requested: new Date(t * 1000).toLocaleTimeString(), firstRecorded: firstWall && new Date(firstWall).toLocaleTimeString(),
      recordedSpanS: firstWall && +((lastWall - firstWall) / 1000).toFixed(1), elapsedS: +el.toFixed(1), maxStepMs: maxStep, backwardSteps: back });
    ws.close();
    setTimeout(() => process.exit(0), 500);
  }, secs * 1000);
})();
