// Is there a newer eufyX? The latest release on GitHub, compared with this server's package.json version. Asked at
// most twice a day (or when Settings asks again); the web app is updated by hand (the release's web zip), so this
// only says so and links to the release.

import { readFileSync } from "node:fs";

const LATEST = "https://api.github.com/repos/haidarn2/eufyx/releases/latest";
const EVERY_MS = 12 * 3600_000;

export const VERSION = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).version;

let cached = null; // { at, value }

// "0.1.0" as [0, 1] (trailing zeros dropped, so "0.1" is the same version).
function parts(v) {
  const p = String(v).replace(/^v/, "").split(/[.-]/).map((x) => Number.parseInt(x, 10) || 0);
  while (p.length && p[p.length - 1] === 0) p.pop();
  return p;
}

export function isNewer(mine, theirs) {
  const a = parts(mine), b = parts(theirs);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    if ((b[i] ?? 0) !== (a[i] ?? 0)) return (b[i] ?? 0) > (a[i] ?? 0);
  }
  return false;
}

/** { version, latest, available, url } (latest and url null when GitHub didn't answer). */
export async function updateInfo({ fresh = false } = {}) {
  if (!fresh && cached && Date.now() - cached.at < EVERY_MS) return cached.value;
  let value;
  try {
    const r = await fetch(LATEST, { headers: { accept: "application/vnd.github+json", "user-agent": `eufyX/${VERSION} (web)` }, signal: AbortSignal.timeout(8000) });
    if (!r.ok) throw new Error(`GitHub answered ${r.status}`);
    const j = await r.json();
    const latest = String(j.tag_name ?? "").replace(/^v/, "");
    value = { version: VERSION, latest, available: isNewer(VERSION, latest), url: j.html_url ?? null };
  } catch (e) {
    value = { version: VERSION, latest: null, available: false, url: null, error: e.message };
  }
  // A check that failed is asked again after ten minutes, not half a day.
  cached = { at: value.error ? Date.now() - EVERY_MS + 600_000 : Date.now(), value };
  return value;
}
