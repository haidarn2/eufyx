const { WebSocket } = require(require("path").join(__dirname, "..", "node_modules", "ws"));
const names = process.argv[3].split(","), secs = +process.argv[4];
(async () => {
  const devs = await (await fetch("http://127.0.0.1:8080/api/devices")).json();
  for (const name of names) {
    const d = devs.find(x => x.name === name);
    await new Promise(resolve => {
      const ws = new WebSocket("ws://127.0.0.1:8080/ws/live?mode=frames&sn=" + encodeURIComponent(d.sn));
      let recv = [], src = [], configs = [], bytes = 0, startup = null, err = null;
      ws.on("message", (m, bin) => {
        if (!bin) { const j = JSON.parse(String(m)); if (j.type === "config") configs.push(`${j.width}x${j.height}`); if (j.type === "first-frame") startup = j.startupMs; if (j.type === "error") err = j.error; return; }
        if (m[0] !== 1) return;
        recv.push(m.readDoubleBE(8)); src.push(m.readUInt32BE(4)); bytes += m.length - 16;
      });
      const finish = () => {
        ws.close();
        if (err || recv.length < 2) { console.log(`${name.padEnd(11)} ${err ?? "no video"}`); return resolve(); }
        // measure only after startup settles
        const gaps = []; for (let i = 1; i < recv.length; i++) gaps.push(recv[i] - recv[i - 1]);
        const big = gaps.filter(g => g > 250), span = (recv.at(-1) - recv[0]) / 1000;
        // source-vs-arrival jitter: how late each frame arrived relative to the camera clock's best case
        const off = recv.map((r, i) => r - src[i]); const minOff = Math.min(...off);
        const late = off.map(o => o - minOff).sort((a, b) => a - b);
        const p = q => late[Math.floor(late.length * q)].toFixed(0);
        console.log(`${name.padEnd(11)} startup ${startup}ms | ${(recv.length / span).toFixed(1)} fps | ${(bytes * 8 / span / 1e6).toFixed(2)} Mbps | gaps>250ms: ${big.length} (max ${Math.max(...gaps).toFixed(0)}ms) | late p50/p95/max ${p(0.5)}/${p(0.95)}/${late.at(-1).toFixed(0)}ms | res changes: ${configs.length - 1} [${[...new Set(configs)].join(", ")}]`);
        resolve();
      };
      setTimeout(finish, secs * 1000);
    });
    await new Promise(r => setTimeout(r, 2000));
  }
  process.exit(0);
})();
