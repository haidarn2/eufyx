// eufyX web — the app: sign-in, the shell (header, side rail or floating tab bar), the pages, the player, and the
// live event channel. Talks only to the local server (REST + WebSockets).

import { $, h, icon, api, wsUrl, brandMark, wordmark } from "./util.js";
import { store, notify, subscribe, loadDevices, loadThumb, isCamera } from "./state.js";
import { route, go, back, onRoute } from "./router.js";
import { signInView } from "./signin.js";
import { homePage } from "./home.js";
import { eventsPage } from "./events.js";
import { settingsPage, handlePushEvent } from "./settings.js";
import { cameraPage, homeBasePage } from "./device.js";
import { zonesPage } from "./zones.js";
import { openPlayer, closePlayer, playerOpen } from "./player.js";

const TABS = [
  ["cameras", "Cameras", "cams"],
  ["events", "Events", "bell"],
  ["settings", "Settings", "settings"],
];

// ---- shell -------------------------------------------------------------------------------------------------

const signin = signInView();
const pushDot = h("span.push-dot", { title: "Live events" });
const refreshBtn = h("button.icon-btn", { type: "button", title: "Refresh devices and pictures", "aria-label": "Refresh", html: icon("refresh") });
// After the name: the server's version, and while a newer release is out a button to Settings, which says how to
// update (the web files are replaced by hand).
const versionEl = h("span.app-version");
const updateBtn = h("a.update-btn", { href: "#/settings", hidden: true });
const topbar = h("header.topbar",
  h("a.brand", { href: "#/cameras", "aria-label": "eufyX: Cameras" }, brandMark(), wordmark()),
  versionEl,
  updateBtn,
  h("span.grow"),
  pushDot,
  refreshBtn,
);
const navItem = ([key, label, ic]) => h("a.nav-item", { href: `#/${key}`, dataset: { tab: key }, "aria-label": label }, h("span.nav-ic", { html: icon(ic) }), h("span.nav-label", label));
const rail = h("nav.rail", { "aria-label": "Main" }, TABS.map(navItem));
const tabbar = h("nav.tabbar", { "aria-label": "Main" }, h("span.tab-pill"), TABS.map(navItem));
const pagesEl = h("main.pages");
const shell = h("div.shell", { hidden: true }, topbar, rail, pagesEl, tabbar);
document.body.prepend(signin.el, shell);

for (const a of [...rail.children, ...tabbar.querySelectorAll(".nav-item")]) {
  a.addEventListener("click", (e) => {
    e.preventDefault();
    const tab = a.dataset.tab;
    // A tab you're already on: back to its top.
    const sec = sections[tab];
    if (current === tab && sec) sec.scrollTo({ top: 0, behavior: "smooth" });
    go(`/${tab}`, { replace: route().parts[0] === tab });
  });
}

refreshBtn.addEventListener("click", async () => {
  refreshBtn.classList.add("spinning");
  await loadDevices({ pictures: false, fresh: true });
  await Promise.allSettled(store.devices.filter(isCamera).map((d) => loadThumb(d.sn)));
  refreshBtn.classList.remove("spinning");
});

// ---- pages ---------------------------------------------------------------------------------------------------

const pages = {};
const sections = {};
let current = null;
let detail = null;

function page(key) {
  if (!pages[key]) {
    pages[key] = key === "cameras" ? homePage() : key === "events" ? eventsPage() : settingsPage();
    const sec = h("section.page", { dataset: { page: key }, hidden: true }, pages[key].el);
    sections[key] = sec;
    pagesEl.append(sec);
    pages[key].mount?.(sec);
  }
  return pages[key];
}

function showSection(key, tab) {
  for (const [k, s] of Object.entries(sections)) s.hidden = k !== key;
  for (const a of document.querySelectorAll(".nav-item")) {
    const on = a.dataset.tab === tab;
    a.classList.toggle("on", on);
    if (on) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  }
  tabbar.style.setProperty("--i", String(Math.max(0, TABS.findIndex(([k]) => k === tab))));
  if (current !== key) {
    pages[current]?.hide?.();
    current = key;
  }
}

function render(r) {
  if (store.auth?.status !== "ok") return;
  const [first, sn] = r.parts;
  if (first === "player" && sn) {
    if (!current) showBase(route(), "cameras");
    const key = `${sn}?${r.params}`;
    if (!playerOpen() || playerKey !== key) {
      playerKey = key;
      openPlayer(sn, {
        tab: r.params.get("tab") ?? "live",
        event: r.params.get("event") ? { id: r.params.get("event"), day: r.params.get("day") } : null,
        at: r.params.get("at") ? Number(r.params.get("at")) : null,
        record: r.params.get("record"),
        path: r.params.get("path"),
      }, {
        onClose: () => back("/cameras"),
        onEvents: (s, day) => go(`/events?sn=${encodeURIComponent(s)}&day=${day}`),
      });
    }
    return;
  }
  if (playerOpen()) {
    closePlayer();
    playerKey = null;
    restoreTitle();
  }
  showBase(r, first);
}
let playerKey = null;

function showBase(r, first) {
  const [, sn] = r.parts;
  if (first === "camera" || first === "homebase") {
    if (!sn) return go("/cameras", { replace: true });
    // #/camera/SN/zones: the camera's activity zones.
    const zones = first === "camera" && r.parts[2] === "zones";
    const key = `${first}/${sn}${zones ? "/zones" : ""}`;
    if (detail?.key !== key) {
      detail?.page.destroy?.();
      const p = zones ? zonesPage(sn) : first === "camera" ? cameraPage(sn) : homeBasePage(sn);
      sections.detail?.remove();
      sections.detail = h("section.page", { dataset: { page: "detail" } }, p.el);
      pagesEl.append(sections.detail);
      detail = { key, page: p };
    }
    showSection("detail", "cameras");
    const name = store.bySn.get(sn)?.name ?? (first === "camera" ? "Camera" : "HomeBase");
    document.title = `${zones ? "Activity zones · " : ""}${name} · eufyX`;
    return;
  }
  const key = TABS.some(([k]) => k === first) ? first : "cameras";
  if (key !== first) return go("/cameras", { replace: true });
  const p = page(key);
  showSection(key, key);
  document.title = `${p.title} · eufyX`;
  p.show?.(r.params);
}

function restoreTitle() {
  const p = current === "detail" ? detail?.page : pages[current];
  if (p && current !== "detail") document.title = `${p.title} · eufyX`;
}

onRoute(render);

// ---- auth -----------------------------------------------------------------------------------------------------

function renderAuth(auth) {
  const was = store.auth?.status;
  store.auth = auth;
  const ok = auth.status === "ok";
  signin.el.hidden = ok;
  shell.hidden = !ok;
  if (!ok) {
    closePlayer();
    playerKey = null;
    signin.render(auth);
    document.title = "Sign in · eufyX";
    return;
  }
  if (was !== "ok") {
    loadDevices();
    render(route());
  }
}
signin.setHandler(renderAuth);
window.addEventListener("eufyx-auth", (e) => renderAuth(e.detail));

// ---- live events -----------------------------------------------------------------------------------------------

function connectEvents() {
  const ws = new WebSocket(wsUrl("/ws/events"));
  ws.onmessage = (ev) => {
    let msg;
    try {
      msg = JSON.parse(ev.data);
    } catch {
      return;
    }
    if (msg.type === "auth") renderAuth(msg.auth);
    else if (msg.type === "push") {
      store.pushUp = msg.up;
      notify("push");
    } else if (msg.type === "event") onDeviceEvent(msg);
  };
  ws.onclose = () => {
    store.pushUp = store.pushUp == null ? null : false;
    notify("push");
    setTimeout(connectEvents, 2000);
  };
}

function onDeviceEvent(msg) {
  const e = msg.event ?? {};
  const sn = e.deviceSn ?? e.sn;
  handlePushEvent(msg);
  // A detection: light up the card, then pick up the new picture and the finished recording.
  if (sn && /motion|person|doorbell|ring|pet|dog|vehicle|face|stranger|package|sound|crying/i.test(e.eventName ?? "")) {
    pages.cameras?.flash(sn);
    setTimeout(() => loadThumb(sn), 4000);
    setTimeout(() => loadThumb(sn), 30_000);
    pages.events?.refreshSoon();
  }
  if (e.eventName === "propertyChanged" && sn) {
    const d = store.bySn.get(sn);
    if (d?.properties && e.name && typeof e.value !== "object") {
      d.properties[e.name] = e.value;
      notify("devices");
    }
  }
}

subscribe((kind) => {
  if (kind !== "push") return;
  pushDot.classList.toggle("up", store.pushUp === true);
  pushDot.classList.toggle("down", store.pushUp === false);
  pushDot.title = store.pushUp ? "Live events: connected" : store.pushUp === false ? "Live events: disconnected (it reconnects on its own)" : "Live events";
});

// Keep the cards current: device states every 2 minutes, pictures every 10 (while the tab is visible).
setInterval(() => store.auth?.status === "ok" && !document.hidden && loadDevices({ pictures: false }), 120_000);
setInterval(() => {
  if (store.auth?.status !== "ok" || document.hidden || playerOpen()) return;
  for (const d of store.devices.filter(isCamera)) loadThumb(d.sn);
}, 600_000);

// ---- start -------------------------------------------------------------------------------------------------

try {
  renderAuth(await api("/api/auth"));
} catch (e) {
  renderAuth({ status: "error", error: `Can't reach the eufyX server: ${e.message}` });
}
connectEvents();
api("/api/update").then((u) => {
  versionEl.textContent = u.version ? `v${u.version}` : "";
  updateBtn.textContent = `Update to ${u.latest}`;
  updateBtn.hidden = !u.available;
}).catch(() => {});
