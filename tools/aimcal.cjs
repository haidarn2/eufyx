// Measure where the S4 lands an aimed point in the PTZ view. For each target (x,y) on the wide lens:
// home → aim → snapshot → find the wide-view patch around the target in the PTZ image (NCC over a few
// scales) → print landing (u,v) in 0..1 of the PTZ frame. Optional argv[2] = JSON [[dx,dy]] correction off.
const { execFileSync } = require("child_process");
const fs = require("fs");
const sn = (process.env.S4_SN || "");
const B = `http://127.0.0.1:8080/api/devices/${sn}`;
const W = 320, H = 180;
const post = (b) => fetch(B + "/ptz", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(b) }).then(r => r.json());
const wait = ms => new Promise(r => setTimeout(r, ms));
function gray(jpg, half) { // half 0 = top (wide), 1 = bottom (PTZ)
  return execFileSync("ffmpeg", ["-v", "error", "-i", jpg, "-vf", `crop=iw:ih/2:0:${half ? "ih/2" : "0"},scale=${W}:${H}`, "-f", "rawvideo", "-pix_fmt", "gray", "-"], { maxBuffer: 1e7 });
}
function patch(img, cx, cy, r, s) { // sample a (2r+1)^2 patch around (cx,cy) with scale s (bilinear-free nearest)
  const out = new Float64Array((2 * r + 1) ** 2); let i = 0;
  for (let dy = -r; dy <= r; dy++) for (let dx = -r; dx <= r; dx++) {
    const x = Math.round(cx + dx * s), y = Math.round(cy + dy * s);
    out[i++] = x >= 0 && x < W && y >= 0 && y < H ? img[y * W + x] : NaN;
  }
  return out;
}
function ncc(a, b) {
  let n = 0, sa = 0, sb = 0; for (let i = 0; i < a.length; i++) if (!isNaN(a[i]) && !isNaN(b[i])) { n++; sa += a[i]; sb += b[i]; }
  if (n < a.length * 0.8) return -1; const ma = sa / n, mb = sb / n; let num = 0, da = 0, db = 0;
  for (let i = 0; i < a.length; i++) if (!isNaN(a[i]) && !isNaN(b[i])) { const x = a[i] - ma, y = b[i] - mb; num += x * y; da += x * x; db += y * y; }
  return da && db ? num / Math.sqrt(da * db) : -1;
}
function locate(wide, ptz, tx, ty) {
  const r = 14; const tpl = patch(wide, tx * W, ty * H, r, 1);
  let best = { score: -2 };
  for (const s of [0.8, 0.9, 1.0, 1.1, 1.25, 1.4]) { // PTZ px per wide px
    for (let y = 0; y < H; y += 2) for (let x = 0; x < W; x += 2) {
      const c = ncc(tpl, patch(ptz, x, y, r, s)); if (c > best.score) best = { score: c, x, y, s };
    }
  }
  return best;
}
(async () => {
  const targets = [[0.2, 0.3], [0.5, 0.3], [0.8, 0.3], [0.2, 0.55], [0.5, 0.55], [0.8, 0.55], [0.3, 0.8], [0.6, 0.8]];
  await post({ op: "zoom", value: 1 });
  for (const [x, y] of targets) {
    await post({ op: "preset", verb: "preview", id: 0 }); await wait(7000);
    await post({ op: "aim", x, y }); await wait(8000);
    const jpg = `${__dirname}/cal.jpg`;
    fs.writeFileSync(jpg, Buffer.from(await (await fetch(B + "/snapshot?live=1")).arrayBuffer()));
    const m = locate(gray(jpg, 0), gray(jpg, 1), x, y);
    console.log(`target ${x.toFixed(2)},${y.toFixed(2)} → lands ${(m.x / W).toFixed(2)},${(m.y / H).toFixed(2)}  err ${(m.x / W - 0.5).toFixed(3)},${(m.y / H - 0.5).toFixed(3)}  scale ${m.s} ncc ${m.score.toFixed(2)}`);
  }
  fs.rmSync(`${__dirname}/cal.jpg`, { force: true });
  await post({ op: "preset", verb: "preview", id: 0 });
})();
