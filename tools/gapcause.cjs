const { WebSocket } = require(require("path").join(__dirname, "..", "node_modules", "ws"));
(async () => {
  const d = (await (await fetch("http://127.0.0.1:8080/api/devices")).json()).find(x => x.name === "S4");
  const ws = new WebSocket("ws://127.0.0.1:8080/ws/live?mode=frames&sn=" + encodeURIComponent(d.sn));
  const f = [];
  ws.on("message", (m, bin) => { if (bin && m[0] === 1) f.push({ key: m[1] & 1, size: m.length - 16, src: m.readUInt32BE(4), recv: m.readDoubleBE(8) }); });
  setTimeout(() => {
    ws.close();
    const big = f.filter(x => x.key).map(x => x.size), small = f.filter(x => !x.key).map(x => x.size).sort((a, b) => a - b);
    console.log(`${f.length} frames; keyframes ${big.length}, avg ${(big.reduce((a, b) => a + b, 0) / big.length / 1024).toFixed(0)} KB; delta median ${(small[small.length >> 1] / 1024).toFixed(1)} KB, p95 ${(small[Math.floor(small.length * 0.95)] / 1024).toFixed(1)} KB`);
    // a "gap" = frame arriving >250ms after previous. Where does it sit relative to the nearest keyframe?
    const keyIdx = f.map((x, i) => x.key ? i : -1).filter(i => i >= 0);
    let nearKey = 0, gaps = 0; const dist = [];
    for (let i = 1; i < f.length; i++) {
      if (f[i].recv - f[i - 1].recv <= 250) continue;
      gaps++;
      const dk = Math.min(...keyIdx.map(k => Math.abs(k - i)));
      dist.push(dk); if (dk <= 2) nearKey++;
    }
    const gop = keyIdx.length > 1 ? (keyIdx.at(-1) - keyIdx[0]) / (keyIdx.length - 1) : 30;
    console.log(`${gaps} gaps >250ms; within 2 frames of a keyframe: ${nearKey} (${(nearKey / gaps * 100).toFixed(0)}%); if random, expect ~${(5 / gop * 100).toFixed(0)}%`);
    console.log(`distance to nearest keyframe (frames): ${dist.join(" ")}`);
    // was the camera itself late (source clock gap) or the network (source steady, arrival gap)?
    let srcGap = 0; for (let i = 1; i < f.length; i++) if (f[i].recv - f[i - 1].recv > 250 && f[i].src - f[i - 1].src > 200) srcGap++;
    console.log(`gaps where the camera's own clock also jumped >200ms (camera-side stall): ${srcGap} of ${gaps}`);
    process.exit(0);
  }, 45000);
})();
