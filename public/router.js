// eufyX web — hash routes (#/cameras, #/events?sn=…, #/camera/SN[/zones], #/homebase/SN, #/player/SN?…), with history
// entries so the browser's Back works, and "back" inside the app goes where you came from.

const listeners = new Set();
let depth = history.state?.d ?? 0;

/** The current route: {path: "/player/SN", parts: ["player", "SN"], params: URLSearchParams}. */
export function route() {
  const raw = location.hash.replace(/^#/, "") || "/cameras";
  const [path, query = ""] = raw.split("?");
  // (A hand-edited hash with a stray "%" must not throw out of the navigation handlers.)
  const decode = (s) => {
    try {
      return decodeURIComponent(s);
    } catch {
      return s;
    }
  };
  return { path, parts: path.split("/").filter(Boolean).map(decode), params: new URLSearchParams(query) };
}

/** Go to `path` ("/events?sn=…"), as a new history entry (or replacing this one). */
export function go(path, { replace = false } = {}) {
  const url = `#${path}`;
  if (url === location.hash && !replace) return;
  if (replace) history.replaceState({ d: depth }, "", url);
  else history.pushState({ d: ++depth }, "", url);
  emit();
}

/** Back to where the user came from inside the app, else to `fallback`. */
export function back(fallback = "/cameras") {
  if (depth > 0) history.back();
  else go(fallback, { replace: true });
}

export function onRoute(fn) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

function emit() {
  const r = route();
  for (const fn of listeners) fn(r);
}

window.addEventListener("popstate", (e) => {
  depth = e.state?.d ?? 0;
  emit();
});
window.addEventListener("hashchange", () => {
  // A hash typed or linked from outside (no history state of ours).
  if (history.state?.d == null) history.replaceState({ d: depth }, "", location.hash);
  emit();
});
