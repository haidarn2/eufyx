// The country of this internet connection, from public "where am I" services, for the sign-in page's guess. All are
// asked at once with short timeouts and the first two-letter answer wins (typically ~100–300 ms); asked once per run.

const code = (s) => {
  s = String(s ?? "").trim().toUpperCase();
  return /^[A-Z]{2}$/.test(s) && s !== "XX" && s !== "T1" ? s : null; // XX unknown, T1 Tor (Cloudflare)
};

async function ask(url, parse) {
  const r = await fetch(url, { signal: AbortSignal.timeout(3000) });
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  const c = parse(await r.text());
  if (!c) throw new Error("no country");
  return c;
}

let pending = null;

/** This connection's ISO 3166-1 alpha-2 country, or null when no service answers. */
export function countryFromIp() {
  pending ??= Promise.any([
    ask("https://www.cloudflare.com/cdn-cgi/trace", (t) => code(/^loc=(.*)$/m.exec(t)?.[1])),
    ask("https://api.country.is/", (t) => code(JSON.parse(t).country)),
    ask("https://ipinfo.io/country", code),
  ]).catch(() => {
    pending = null; // nothing answered: ask again next time
    return null;
  });
  return pending;
}
