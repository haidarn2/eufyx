// eufyX web — Settings (notifications, player, account, about) and the desktop notifications themselves: while a
// page is open, each eufy push that comes in over /ws/events becomes a browser notification, per these settings.

import { h, ic, icon, api, prefs, toast } from "./util.js";
import { store, subscribe, cameras } from "./state.js";
import { CROSSHAIRS, crosshairSvg, crosshairStyle } from "./player.js";
import { lowLatencySupported } from "./media.js";
import { go } from "./router.js";

const KINDS = [
  ["person", "People", "person"],
  ["ring", "Doorbell and alarms", "doorbell"],
  ["vehicle", "Vehicles", "vehicle"],
  ["pet", "Pets", "pet"],
  ["package", "Packages", "package"],
  ["motion", "Motion", "motion"],
  ["sound", "Sound", "sound"],
];

const notifyPrefs = () => ({ enabled: false, off: [], muted: [], ...prefs.get("notify", {}) });
const saveNotify = (n) => prefs.set("notify", n);

const canNotify = () => "Notification" in window && window.isSecureContext;

// ---- the notifications ------------------------------------------------------------------------------------

/** What a push is about, for the settings ("person", "ring", …) and the text; null when it isn't one to tell. */
function kindOf(e) {
  const byName = {
    motion: "motion", personDetected: "person", strangerDetected: "stranger", petDetection: "pet", dogDetected: "pet", vehicleDetected: "vehicle",
    doorbellPress: "ring", alarm: "alarm", soundDetected: "sound", cryingDetected: "crying", packageDelivered: "package", packageTaken: "package", packageStranded: "package",
  }[e.eventName];
  if (byName) return byName;
  const c = Number(e.eventType);
  if ([3101, 14, 3306, 3308].includes(c)) return "motion";
  if ([3102, 3111].includes(c)) return "person";
  if (c === 3112) return "stranger";
  if (c === 3103) return "ring";
  if (c === 3104) return "crying";
  if (c === 3105) return "sound";
  if ([3106, 3108, 3109, 3110].includes(c)) return "pet";
  if (c === 3107) return "vehicle";
  if ([3301, 3302, 3304].includes(c)) return "package";
  if ([10, 16].includes(c)) return "alarm";
  return null;
}
/** The setting a kind falls under. */
const settingOf = (k) => ({ stranger: "person", alarm: "ring", crying: "sound" })[k] ?? k;

const recent = new Map(); // "sn|kind" → time: eufy can send the same detection more than once
const isStranger = (name) => /^stranger\d*$/i.test(name.trim());

/** A device event from /ws/events: notify about it if it's a push the settings want told. */
export function handlePushEvent(msg) {
  const e = msg?.event;
  if (!e || e.eventType == null) return; // pushes only (the station's own state reports carry no event type)
  const kind = kindOf(e);
  if (!kind) return;
  const sn = e.deviceSn ?? null;
  const key = `${sn}|${kind}`;
  const now = Date.now();
  if (now - (recent.get(key) ?? 0) < 20_000) return;
  recent.set(key, now);
  const n = notifyPrefs();
  if (!n.enabled || n.off.includes(settingOf(kind)) || (sn && n.muted.includes(sn))) return;
  const name = store.bySn.get(sn)?.name ?? (typeof e.name === "string" && e.name) ?? "Camera";
  // A recognised face: eufy sends the person's name as nick_name (with person_id).
  const rawWho = [e.nick_name, e.person_name, e.face_name].find((x) => typeof x === "string" && x.trim());
  const who = rawWho && ((e.person_id != null && !["0", "-1"].includes(String(e.person_id))) || Number(e.eventType) === 3111) ? rawWho.trim() : null;
  const what = {
    person: who && isStranger(who) ? "A stranger has been spotted" : who ? `${who} has been spotted` : "Someone has been spotted",
    stranger: "A stranger has been spotted",
    ring: "Someone is ringing the doorbell",
    vehicle: "A vehicle has been spotted",
    pet: "A pet has been spotted",
    motion: "Motion has been detected",
    sound: "Sound has been detected",
    crying: "Crying has been detected",
    package: "Package activity",
    alarm: "The alarm went off",
  }[kind];
  const text = `${name}: ${what}`;
  const atSec = Math.floor((msg.ts ?? now) / 1000);
  const record = e.record_id != null && String(e.record_id) !== "0" ? String(e.record_id) : null;
  // The recording's file, when the push names it: played while it is still being written (see lib/underway.mjs).
  const file = typeof e.file_path === "string" && e.file_path.endsWith(".zxvideo") ? e.file_path : null;
  const open = () => sn && go(`/player/${encodeURIComponent(sn)}?at=${atSec}${record ? `&record=${encodeURIComponent(record)}` : ""}${file ? `&path=${encodeURIComponent(file)}` : ""}`);
  if (canNotify() && Notification.permission === "granted") {
    try {
      const note = new Notification("Eufy Security", { body: text, tag: `${sn}-${atSec}`, timestamp: msg.ts ?? now });
      note.onclick = () => {
        window.focus();
        open();
        note.close();
      };
      return;
    } catch {}
  }
  // No system notifications here (not allowed, or not https/localhost): a note inside the page instead.
  toast(text, { action: sn ? "Play" : undefined, onAction: open, timeout: 9000 });
}

// ---- the page -----------------------------------------------------------------------------------------------

function toggleRow(iconName, title, sub, on, onChange, { disabled = false } = {}) {
  const box = h("input", { type: "checkbox", checked: on, disabled });
  box.addEventListener("change", () => onChange(box.checked, box));
  return h("label.toggle-row", { class: disabled ? "disabled" : "" },
    h("span.toggle-ic", { class: on ? "on" : "", html: icon(iconName) }),
    h("span.toggle-text", h("span.toggle-title", title), sub ? h("span.toggle-sub", sub) : null),
    box,
    h("span.switch-ui", { "aria-hidden": "true" }),
  );
}
// title: the caption, or [iconName, caption] for one with its icon.
const section = (title, ...kids) => h("section.card-section", h("h2.section-cap", Array.isArray(title) ? [ic(title[0]), title[1]] : title), h("div.card.list-card", ...kids));

export function settingsPage() {
  const el = h("div.page-inner.settings");
  // The server's answer about a newer release (lib/updates.mjs); null until it comes.
  let update = null;
  let checking = false;
  const checkUpdate = async (fresh) => {
    checking = true;
    if (fresh) render();
    update = await api(`/api/update${fresh ? "?fresh=1" : ""}`).catch((e) => ({ error: e.message }));
    checking = false;
    render();
  };
  checkUpdate(false);
  // New web files are put in place by hand: say so, with the release.
  const updateRow = () => {
    const sub = checking ? "Checking…"
      : update?.available ? `Version ${update.latest} is available: replace the server's files with the release's web zip, then restart it.`
      : update?.error ? `Couldn't check: ${update.error}`
      : update ? "This is the latest version." : "Checking…";
    return h("div.info-row", h("span.toggle-ic", { html: icon("refresh") }),
      h("span.toggle-text", h("span.toggle-title", update?.available ? "Update available" : "Updates"), h("span.toggle-sub", sub)),
      update?.available && update.url
        ? h("a.btn", { href: update.url, target: "_blank", rel: "noopener" }, "Open")
        : h("button.btn", { type: "button", disabled: checking, onclick: () => checkUpdate(true) }, "Check again"));
  };
  // What this page shows from the device list and the event channel: other "devices" notices leave it alone.
  const shownSig = () => JSON.stringify([cameras().map((c) => [c.sn, c.name]), store.pushUp, store.auth?.email]);
  let renderedSig = null;

  function render() {
    renderedSig = shownSig();
    // A new sign-out button reads "Sign out of eufy", so it must take a fresh first click too.
    clearTimeout(armed);
    armed = 0;
    const n = notifyPrefs();
    const kids = [h("div.page-head", h("h1.page-title", "Settings"))];

    // Notifications
    let status;
    if (!("Notification" in window)) status = "This browser can't show notifications; events show inside the page instead.";
    else if (!window.isSecureContext) status = "Browsers only show notifications on https or localhost. Events show inside the page instead (open eufyX at http://localhost:8080 on the server's computer for desktop notifications).";
    else if (!n.enabled) status = "Get an alert on this computer when your cameras see something, while eufyX is open in a tab.";
    else if (Notification.permission === "denied") status = "Blocked in this browser's site settings; events show inside the page instead.";
    else if (store.pushUp === false) status = "On, but the eufy event channel is down right now (it reconnects on its own).";
    else status = "On: listening for events while this page is open.";
    const notifCard = [
      toggleRow("bell", "Event notifications", status, n.enabled, async (on, box) => {
        const p = notifyPrefs();
        p.enabled = on;
        if (on && canNotify() && Notification.permission === "default") {
          try {
            await Notification.requestPermission();
          } catch {}
        }
        saveNotify(p);
        render();
      }),
    ];
    if (n.enabled) {
      notifCard.push(h("div.row-actions", h("button.btn", { type: "button", onclick: () => test() }, ic("bell"), "Send a test notification")));
    }
    kids.push(section(["bell", "Notifications"], ...notifCard));
    if (n.enabled) {
      kids.push(section(["filter", "Notify me about"], ...KINDS.map(([k, label, ic]) => toggleRow(ic, label, null, !n.off.includes(k), (on) => {
        const p = notifyPrefs();
        p.off = on ? p.off.filter((x) => x !== k) : [...new Set([...p.off, k])];
        saveNotify(p);
        render();
      }))));
      const cams = cameras();
      if (cams.length) {
        kids.push(section(["cams", "Cameras"], ...cams.map((c) => toggleRow("cams", c.name, null, !n.muted.includes(c.sn), (on) => {
          const p = notifyPrefs();
          p.muted = on ? p.muted.filter((x) => x !== c.sn) : [...new Set([...p.muted, c.sn])];
          saveNotify(p);
          render();
        }))));
      }
    }

    // Player
    const xh = crosshairStyle();
    const swatches = h("div.swatches", CROSSHAIRS.map(([k, label]) => h("button.swatch.lg", { type: "button", class: k === xh ? "on" : "", "aria-pressed": String(k === xh), title: label, onclick: () => {
      prefs.set("crosshair", k);
      render();
    } }, h("span", { html: crosshairSvg(k) }), h("span.swatch-label", label))));
    const mode = lowLatencySupported && prefs.get("liveMode", "low-latency") !== "compatible" ? "low-latency" : "compatible";
    const playerCard = [
      toggleRow("sound", "Start with sound", "Play camera audio as soon as a stream starts.", !prefs.get("muted", false), (on) => {
        prefs.set("muted", !on);
        render();
      }),
      h("div.setting-block", h("div.setting-title", h("span.toggle-ic", { html: icon("target") }), h("span.toggle-text", h("span.toggle-title", "Aim crosshair"), h("span.toggle-sub", "On the S4's wide lens: drag it onto something and let go to turn the PTZ lens there."))), swatches),
    ];
    if (lowLatencySupported) {
      playerCard.push(h("div.setting-block", h("div.setting-title", h("span.toggle-ic", { html: icon("live") }), h("span.toggle-text", h("span.toggle-title", "Live mode"), h("span.toggle-sub", "Low latency decodes each frame as it arrives (about 0.1–0.3 s behind). Compatible uses the browser's video player (a few seconds behind, no sound)."))),
        h("div.seg", [["low-latency", "Low latency"], ["compatible", "Compatible"]].map(([v, label]) => h("button", { type: "button", class: v === mode ? "on" : "", onclick: () => {
          prefs.set("liveMode", v);
          render();
        } }, label)))));
    }
    kids.push(section(["play", "Live and playback"], ...playerCard));

    // Account
    kids.push(section(["person", "Account"],
      h("div.info-row", h("span.toggle-ic", { html: icon("mail") }), h("span.toggle-text", h("span.toggle-title", store.auth?.email ?? "Signed in"), h("span.toggle-sub", "Signed in to eufy on the eufyX server"))),
      h("button.danger-row", { type: "button", onclick: signOut, html: `${icon("logout")}<span>Sign out of eufy</span>` }),
    ));

    // About
    kids.push(section(["info", "About"],
      h("div.info-row", h("span.toggle-ic", { html: icon("info") }), h("span.toggle-text", h("span.toggle-title", h("span.wordmark", "eufy", h("span.wordmark-x", "X")), " for the web"), h("span.toggle-sub", "A self-hosted replacement for the eufy Security app, running on your own server.")), h("span.muted", `Version ${update?.version ?? "…"}`)),
      updateRow(),
    ));
    el.replaceChildren(...kids);
  }

  async function test() {
    const n = notifyPrefs();
    if (canNotify() && Notification.permission === "default") await Notification.requestPermission().catch(() => {});
    if (canNotify() && Notification.permission === "granted") {
      const note = new Notification("Eufy Security", { body: "eufyX: notifications are working", tag: "eufyx-test" });
      note.onclick = () => {
        window.focus();
        note.close();
      };
    } else toast(n.enabled ? "eufyX: events will show here, inside the page" : "Turn notifications on first");
    render();
  }

  let armed = 0;
  async function signOut(e) {
    const btn = e.currentTarget;
    if (!armed) {
      btn.querySelector("span").textContent = "Click again to sign out";
      armed = setTimeout(() => {
        armed = 0;
        btn.querySelector("span").textContent = "Sign out of eufy";
      }, 4000);
      return;
    }
    clearTimeout(armed);
    armed = 0;
    btn.disabled = true;
    try {
      const auth = await api("/api/auth/logout", {});
      window.dispatchEvent(new CustomEvent("eufyx-auth", { detail: auth }));
    } catch (err) {
      toast(`Couldn't sign out: ${err.message}`);
      btn.disabled = false;
    }
  }

  subscribe((kind) => (kind === "devices" || kind === "push") && el.isConnected && shownSig() !== renderedSig && render());
  render();
  return { el, title: "Settings", show: render };
}
