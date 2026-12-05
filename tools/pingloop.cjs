const { exec } = require("child_process");
const [, , ip, n, label] = process.argv;
const one = () => new Promise(r => exec(`ping -n 1 -w 1000 ${ip}`, (e, out) => { const m = out.match(/time[=<](\d+)ms/i); r(/TTL=/i.test(out) && m ? +m[1] : -1); }));
(async () => {
  const res = [];
  for (let i = 0; i < +n; i++) { const t = Date.now(); res.push(await one()); const w = 200 - (Date.now() - t); if (w > 0) await new Promise(r => setTimeout(r, w)); }
  const ok = res.filter(x => x >= 0).sort((a, b) => a - b);
  const q = p => ok[Math.min(ok.length - 1, Math.floor(ok.length * p))];
  console.log(`${label}: ${res.length} pings, lost ${res.length - ok.length} (${((res.length - ok.length) / res.length * 100).toFixed(1)}%), median ${q(0.5)}ms, p90 ${q(0.9)}ms, p99 ${q(0.99)}ms, max ${ok.at(-1)}ms, over 100ms: ${ok.filter(x => x > 100).length}`);
})();
