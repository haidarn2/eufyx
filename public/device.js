// eufyX web — a camera's page and a HomeBase's page: everything the cloud and the HomeBase report about it,
// read-only but for a camera's name, its few settings (live view resolution, timed snapshots) and the way to its zones.

import { h, ic, icon, api, enc, modal, signalBars, batteryBadge, plural, dateText, spinner, toast, devicePic } from "./util.js";
import { store, subscribe, camState, isCamera, isWired, isLock, stationOf, routeOf, loadThumb, loadDevices } from "./state.js";
import { go, back } from "./router.js";
import { zonesSummary } from "./zones.js";

// eufy's own product names by model code (from its app's device plugins).
const MODEL_NAMES = {
  T8001: "HomeBase", T8002: "HomeBase E", T8010: "HomeBase 2", T8020: "Wi-Fi Doorbell Chime",
  T8021: "Wi-Fi Bridge & Doorbell Chime", T8023: "MiniBase Chime", T8024: "Video Doorbell Chime (WiFi Repeater)", T8025: "HomeBase Mini",
  T8026: "Wi-Fi Doorbell Chime 2", T8028: "eufy Doorbell Chime mini", T8030: "HomeBase 3", T8111: "eufyCam",
  T8112: "eufyCam E", T8113: "eufyCam 2C", T8114: "eufyCam 2", T8115: "eufyCam C38",
  T8119: "eufyCam C33", T8122: "SoloCam L20", T8123: "SoloCam L40", T8124: "SoloCam S40",
  T8124R: "SoloCam S230", T8126: "eufy 4G LTE Cam E10", T8130: "SoloCam E20", T8131: "SoloCam E40",
  T8134: "SoloCam C20", T8140: "eufyCam 2 Pro", T8142: "eufyCam 2C Pro", T8144: "eufyCam E40",
  T814X: "eufyCam C37", T8150: "4G Starlight Camera", T8151: "4G Starlight Camera", T8160: "eufyCam 3",
  T8161: "eufyCam 3C", T8162: "eufyCam S3 Pro", T8165: "eufyCam C39", T8170: "SoloCam S340", T8170E: "SoloCam S340",
  T8171: "eufy SoloCam E30", T8172: "eufyCam S4", T8173: "SoloCam E42", T8174: "eufyCam E52",
  T817L: "eufyCam C31", T8180: "SoloCam E50", T8191: "SoloCam E60", T81A0: "Solar Wall Light Cam S120",
  T8200: "Video Doorbell 2K", T8200X: "Video Doorbell 2K", T8201: "Video Doorbell 1080p", T8201X: "Video Doorbell 1080p",
  T8202: "Video Doorbell 2C", T8203: "Video Doorbell Dual (Wired)", T8210: "Video Doorbell 2K", T8210C: "Video Doorbell 2K",
  T8213: "Video Doorbell Dual S330", T8214: "Video Doorbell E340", T8215: "Video Doorbell S4", T8217: "Video Doorbell C45",
  T8220: "Video Doorbell 1080p slim", T8221: "Video Doorbell 2E", T8222: "Video Doorbell 1080p", T8223: "Video Doorbell C31",
  T8224: "Video Doorbell C30", T8400: "Indoor Cam 2K", T8401: "Indoor Cam 1080p", T8404: "Window Camera E10",
  T8410: "Indoor Cam Pan&Tilt 2K", T8410C: "Indoor Cam Pan&Tilt 2K", T8411: "Indoor Cam Pan&Tilt 1080p", T8414: "Indoor Cam Mini",
  T8416: "4K Indoor Cam Dual", T8417: "Indoor Cam Pan&Tilt 4K", T8419: "IndoorCam C210", T8420: "Floodlight Cam 1080p",
  T8420X: "Floodlight Cam 1080p", T8422: "Floodlight Cam E", T8423: "Floodlight Cam 2 Pro", T8424: "Floodlight Cam 2K",
  T8425: "Floodlight Cam E340", T8426: "Floodlight Cam E30", T8441: "Outdoor Cam Pro", T8442: "Outdoor Cam",
  T8450: "Garage Door Sensor", T8452: "Floodlight Cam 2 Pro", T8453: "Garage-Control Cam Plus", T8480: "Things Cam X7",
  T84A1: "Wall Light Cam S100", T8500: "Smart Lock C100", T8501: "Smart Lock C110", T8502: "Smart Lock C210",
  T8503: "Retrofit Smart Lock R10", T8504: "Retrofit Smart Lock R20", T8506: "Smart Lock C220", T8510: "Smart Lock E130",
  T8520: "Smart Lock S230", T8520P: "Smart Lock S231", T8530: "Video Smart Lock S330", T8531: "Video Smart Lock E330",
  T8532: "Smart Lock E38", T853A: "Video Smart Lock S330", T85D0: "Smart Lock C30", T85D2: "Smart Lock C34",
  T85F0: "Smart Lock E31", T85F1: "Smart Lock E30", T85F3: "Smart Lock E33", T85L0: "Lever Smart Lock C33",
  T85L1: "Smart Lock C32", T85M0: "FamiLock E40", T85M1: "Smart Lock S4 Max", T85P0: "FamiLock E34",
  T85P1: "FamiLock E35", T85V0: "FamiLock S3 Max", T8600: "eufyCam Professional Solo", T86C1: "eufy Wall Light Cam S4",
  T86P2: "4G&Wi-Fi Spotlight Cam", T87A0: "eufy Smart Display E10", T8900: "Entry Sensor", T8910: "Motion Sensor",
  T8920: "Water and Freeze Sensor", T8931: "Smoke Alarm Listener", T8960: "Keypad", T8970: "Siren",
  T8B00: "SoloCam C210", T8L60: "eufy TrackLight Cam S1", T8W11: "IndoorCam C220", T8W11C: "IndoorCam C220",
  T9000: "HomeBase Professional S1", T90E0: "eufy Entry Sensor E20", T90F0: "eufy Flood&Freeze Sensor E20", T90G0: "eufy Glass Break Sensor E10",
  T90K0: "eufy Key Fob E10", T90M0: "eufy Motion Sensor E20", T90P0: "eufy Panic Button E10", T90R0: "eufy Indoor Siren E20",
  T90R1: "Outdoor Siren E20", T90S0: "eufy Smoke Sensor E10",
};
const modelName = (m) => { const c = String(m ?? "").trim().toUpperCase(); return MODEL_NAMES[c] ?? MODEL_NAMES[c.slice(0, 5)] ?? null; };
/** "eufyCam S4 (T8172)": the name people know, the code in brackets; just the code when there's no name. */
const modelLabel = (m) => { const c = String(m ?? "").trim(); return c ? (modelName(c) ? `${modelName(c)} (${c})` : c) : null; };
const GUARD = { 0: "Away", 1: "Home", 2: "Schedule", 3: "Custom 1", 4: "Custom 2", 5: "Custom 3", 6: "Off", 47: "Geofencing", 63: "Disarmed" };
const guardName = (v) => GUARD[String(v).trim()] ?? `Mode ${v}`;
const yesNo = (v, yes = "Yes", no = "No") => (["1", "true"].includes(String(v).trim().toLowerCase()) ? yes : ["0", "false"].includes(String(v).trim().toLowerCase()) ? no : String(v));
const signalWord = (r) => (r >= -50 ? "excellent" : r >= -60 ? "good" : r >= -70 ? "fair" : "weak");

/** "nightVision" → "Night vision". */
const propLabel = (k) => k.replace(/([a-z])([A-Z0-9])/g, "$1 $2").toLowerCase().replace(/^./, (c) => c.toUpperCase());
const propText = (v) => (v === true ? "On" : v === false ? "Off" : String(v));
/** The camera settings this page changes (the server's /settings); the others aren't shown here. */
const SHOWN_SETTINGS = new Set(["liveResolution", "snapshot"]);
/** Each setting's icon (the same map in every app; which ones show is SHOWN_SETTINGS). */
const SETTING_ICON = {
  motionDetection: "walk", sensitivity: "sliders", detectionTypes: "eye", notifications: "bell", notifyTypes: "filter",
  clipLength: "timer", retrigger: "hourglass", endClipEarly: "stop", preRecord: "replay", audioRecording: "mic",
  continuous: "clock", snapshot: "camera", liveResolution: "resolution", statusLed: "bulb",
};
const settingIcon = (key) => SETTING_ICON[key] ?? "settings";

/** An info row's icon by its label (the same table in every app); null for none. page: "camera" or "homebase". */
function factIcon(label, value, { page, route } = {}) {
  if (/^Version \(/.test(label)) return "chip";
  if (label === "Power") return value === "Wired" ? "plug" : "battery";
  if (label === "Model") return page === "homebase" ? "base" : "cams";
  if (label === "Reached" || label === "Path") return route === "local" ? "home" : "globe";
  return FACT_ICON[label] ?? null;
}
const FACT_ICON = {
  State: "power", Signal: "wifi", "Wi-Fi signal": "wifi", "Wi-Fi network": "wifi", "Wi-Fi MAC": "wifi",
  "Firmware update": "download", Received: "download",
  "Added to the account": "calendar", Bound: "calendar", "Firmware released": "calendar", "Secondary firmware released": "calendar",
  "Cloud record updated": "refresh",
  "Reached at": "network", "IP address": "network", "LAN address": "network", "IP address (reported)": "network", "IP address (record)": "network", "Local IP (record)": "network",
  "Channel on the HomeBase": "base", HomeBase: "base", "Bluetooth MAC": "bluetooth", "WAN mode": "globe",
  "Serial number": "tag", "Device type": "tag", SKU: "tag", Lot: "tag", "Cloud device id": "tag",
  Firmware: "chip", "Secondary firmware": "chip", "System version": "chip", "Hardware version": "chip", "Secondary hardware": "chip", "WebRTC SDK": "chip",
  "Guard mode": "shield", "Current mode": "shield",
  "Alarm tone": "sound", "Alarm volume": "sound", "Prompt volume": "sound",
  "Cloud connection": "cloud", "Time zone": "clock", "Round trip": "timer", Sessions: "link", "Lost packets": "alert", Encryption: "lock",
  Health: "pulse", "Drive status": "drive", "Work status": "drive",
  // readings (labels from the property keys)
  Battery: "battery", "Night vision": "moon", "Motion detection": "walk", "Status led": "bulb", "Led status": "bulb", "Wifi rssi": "wifi",
};

// ---- shared pieces ------------------------------------------------------------------------------------------

/** ctx ({page, route}) picks the icons; mono (raw) rows have none. When any row has one, all keep the slot. */
function rows(list, mono = false, ctx = {}) {
  const icons = list.map(([label, value]) => (mono ? null : factIcon(label, String(value), ctx)));
  const slot = icons.some(Boolean);
  return h(`div.rows${slot ? ".ics" : ""}`, list.map(([label, value], i) => {
    const long = String(value).length > 42;
    return h(`div.row${long ? ".long" : ""}${mono ? ".mono" : ""}`, h("span.row-k", slot ? h("span.row-ic", icons[i] ? ic(icons[i]) : null) : null, label), h("span.row-v", String(value)));
  }));
}
/** title: the caption, or [iconName, caption] for one with its icon. */
function section(title, ...kids) {
  return h("section.card-section", h("h2.section-cap", Array.isArray(title) ? [ic(title[0]), title[1]] : title), h("div.card", ...kids));
}

/** The facts a record and params give, with what wasn't used kept for "All info". */
function factReader(details) {
  const usedP = new Set();
  const usedR = new Set();
  const params = new Map((details?.params ?? []).map((x) => [x.id, x]));
  const p = (id) => {
    const v = params.get(id)?.value;
    if (v == null || String(v).trim() === "") return null;
    usedP.add(id);
    return String(v);
  };
  const r = (...keys) => {
    for (const k of keys) {
      const v = details?.record?.[k];
      if (v != null && String(v).trim() !== "" && String(v) !== "undefined") {
        usedR.add(k);
        return String(v);
      }
    }
    return null;
  };
  const rest = () => ({
    params: (details?.params ?? []).filter((x) => !usedP.has(x.id)).map((x) => [`${x.name ?? ""} #${x.id}`.trim(), `${x.value ?? ""}${x.updated ? `  (${dateText(x.updated)})` : ""}`]),
    record: Object.entries(details?.record ?? {}).filter(([k]) => !usedR.has(k)).map(([k, v]) => [k, k.endsWith("_time") && /^\d+$/.test(String(v)) && Number(v) > 0 ? `${v} (${dateText(v)})` : String(v)]),
  });
  return { p, r, rest };
}
/** The cloud's `needUpdate` and the HomeBase's own report (param 1133 for itself, 1134 for a camera): either can say so. */
const updateText = (...vs) => {
  const got = vs.filter((v) => v != null);
  return !got.length ? null : got.some((v) => yesNo(v, true, false) === true) ? "Available" : "Up to date";
};
const push = (list, label, value) => value != null && value !== "" && list.push([label, value]);

/** `open`: as the user left it before this render (a re-render must not snap it shut). */
function allInfo(rest, open = false) {
  const count = rest.params.length + rest.record.length;
  const body = h("div.allinfo-body");
  if (rest.params.length) body.append(h("div.sub-cap", ic("cloud"), "Cloud params"), rows(rest.params, true));
  if (rest.record.length) body.append(h("div.sub-cap", ic("list"), "Device record"), rows(rest.record, true));
  body.append(h("p.fine", "Passwords, keys, P2P ids and account details are never shown."));
  const det = h("details.allinfo", h("summary", h("span.toggle-ic", { html: icon("list") }), h("span.sum-text", h("span.sum-title"), h("span.sum-sub", `${count} more fields from the cloud and the HomeBase`)), h("span.sum-chev", { html: icon("down") })), body);
  const title = det.querySelector(".sum-title");
  const sync = () => (title.textContent = det.open ? "Hide the rest" : "Show everything else");
  det.open = open;
  det.addEventListener("toggle", sync);
  sync();
  return det;
}

function pageHead(title, onRefresh) {
  return h("div.page-head.detail-head",
    h("button.icon-btn", { type: "button", "aria-label": "Back", title: "Back", html: icon("back"), onclick: () => back("/cameras") }),
    h("h1.page-title", title),
    h("span.grow"),
    h("button.icon-btn", { type: "button", "aria-label": "Refresh", title: "Refresh", html: icon("refresh"), onclick: onRefresh }),
  );
}

// =========================================================================================================
// A camera
// =========================================================================================================

export function cameraPage(sn) {
  const el = h("div.page-inner.detail");
  let details = null;
  let detailsError = null;
  let loading = true;
  let settings = null; // [{key, group, label, help, options: [{value, label, short}], value}]
  const settingBusy = new Set();
  let zones = null; // the camera's activity zones (zones.js); null when it has none here

  async function load(fresh = false) {
    loading = true;
    render();
    if (fresh) loadDevices({ pictures: false, fresh: true });
    loadSettings();
    loadZones();
    try {
      details = await api(`/api/devices/${enc(sn)}/details${fresh ? "?fresh=1" : ""}`);
      detailsError = null;
    } catch (e) {
      detailsError = e.message;
    }
    loading = false;
    render();
  }

  async function loadSettings() {
    try {
      const list = (await api(`/api/devices/${enc(sn)}/settings`)).settings.filter((s) => SHOWN_SETTINGS.has(s.key));
      if (settingBusy.size) return;
      settings = list;
    } catch {
      return;
    }
    render();
  }

  async function loadZones() {
    try {
      zones = await api(`/api/devices/${enc(sn)}/zones`);
    } catch {
      return;
    }
    render();
  }

  /** The user's choice: shown at once, put back (with a note) if the HomeBase refuses. */
  async function changeSetting(s, value) {
    if (settingBusy.has(s.key) || value === s.value) return;
    const prev = s.value;
    s.value = value;
    settingBusy.add(s.key);
    render();
    try {
      await api(`/api/devices/${enc(sn)}/settings`, { key: s.key, value });
      toast(`${s.label}: ${s.options.find((o) => o.value === value)?.label ?? value}`);
    } catch (e) {
      s.value = prev;
      toast(`Couldn't change ${s.label.toLowerCase()}: ${e.message}`);
    }
    settingBusy.delete(s.key);
    render();
  }

  function settingBlock(s) {
    const busy = settingBusy.has(s.key);
    return h("div.setting-block",
      h("div.setting-title", h("span.toggle-ic", { html: icon(settingIcon(s.key)) }), h("span.toggle-text", h("span.toggle-title", s.label), h("span.toggle-sub", [s.group, s.help].filter(Boolean).join(" · ")))),
      h("div.seg", { role: "radiogroup", "aria-label": s.label }, s.options.map((o) => h("button", {
        type: "button", class: o.value === s.value ? "on" : "", role: "radio", "aria-checked": String(o.value === s.value), disabled: busy, onclick: () => changeSetting(s, o.value),
      }, o.label))),
    );
  }

  // What this page shows of the shared device list: a "devices" notice for anything else needn't rebuild it.
  const shownSig = () => { const d = store.bySn.get(sn); return JSON.stringify([d ?? null, stationOf(d)]); };
  let renderedSig = null;

  function render() {
    renderedSig = shownSig();
    const d = store.bySn.get(sn);
    const name = d?.name ?? details?.name ?? details?.record?.device_name ?? "Camera";
    if (!el.closest(".page")?.hidden) document.title = `${name} · eufyX`;
    const state = d ? camState(d) : null;
    const f = factReader(details);
    f.r("device_name", "device_sn");
    const model = f.r("device_model") ?? d?.model ?? null;
    const firmware = f.r("main_sw_version");
    const wired = d ? isWired(d) : false;
    const props = d?.properties ?? {};

    const status = [];
    push(status, "State", state === "on" ? "On" : state === "off" ? "Switched off" : state === "offline" ? "Offline (not connected to the HomeBase)" : null);
    push(status, "Power", wired ? "Wired" : typeof props.battery === "number" ? `Battery, ${props.battery}%` : null);
    if (typeof props.wifiRssi === "number" && props.wifiRssi > -100) push(status, "Signal", `${props.wifiRssi} dBm (${signalWord(props.wifiRssi)})`);
    push(status, "Firmware update", updateText(f.r("needUpdate", "need_update"), f.p(1134)));
    const created = f.r("create_time");
    if (created && Number(created) > 0) push(status, "Added to the account", dateText(created));
    const updated = f.r("update_time");
    if (updated && Number(updated) > 0) push(status, "Cloud record updated", dateText(updated));

    const station = stationOf(d);
    const route = routeOf(d);
    const conn = [];
    push(conn, "Reached", route === "local" ? "Through the eufyX server, on your home network" : route === "remote" ? "Through the eufyX server, over the internet" : "The HomeBase isn't connected right now");
    push(conn, "Channel on the HomeBase", details?.channel ?? null);
    push(conn, "IP address", f.r("ip_addr", "local_ip"));
    push(conn, "Wi-Fi network", f.r("wifi_ssid"));
    push(conn, "Wi-Fi MAC", f.r("wifi_mac"));
    push(conn, "Bluetooth MAC", f.r("bt_mac"));

    const hardware = [];
    push(hardware, "Model", modelLabel(model));
    push(hardware, "Serial number", details?.sn ?? sn);
    push(hardware, "Firmware", firmware);
    const fwT = f.r("main_sw_time");
    if (fwT) push(hardware, "Firmware released", dateText(fwT));
    push(hardware, "Secondary firmware", f.r("sec_sw_version"));
    const sfwT = f.r("sec_sw_time");
    if (sfwT) push(hardware, "Secondary firmware released", dateText(sfwT));
    push(hardware, "Hardware version", f.r("main_hw_version"));
    push(hardware, "Secondary hardware", f.r("sec_hw_version"));
    push(hardware, "Device type", f.r("device_type"));
    push(hardware, "SKU", f.r("sku_number"));
    push(hardware, "Lot", f.r("lot_number"));
    push(hardware, "HomeBase", f.r("station_sn", "parent_sn"));

    const shown = new Set(["battery", "wifiRssi", "enabled"]);
    const readings = Object.entries(props).filter(([k, v]) => !shown.has(k) && v != null && v !== "").sort(([a], [b]) => a.localeCompare(b)).map(([k, v]) => [propLabel(k), propText(v)]);

    // header card
    const pc = store.pictures.get(sn);
    const pic = h("div.hero-pic", pc ? h("img", { src: pc.url, alt: "", class: pc.dual ? "dual" : "", draggable: false }) : h("span.hero-nopic", store.noPicture.has(sn) ? "No picture yet" : ""));
    if (state && state !== "on") pic.classList.add("dim");
    const acts = h("div.hero-actions");
    if (state === "on") acts.append(h("button.pill.primary", { type: "button", html: `${icon("live")}<span>Live</span>`, onclick: () => go(`/player/${enc(sn)}`) }));
    else acts.append(h("button.pill", { type: "button", html: `${icon("history")}<span>Playback</span>`, onclick: () => go(`/player/${enc(sn)}?tab=playback`) }));
    acts.append(h("button.pill", { type: "button", html: `${icon("bell")}<span>Events</span>`, onclick: () => go(`/events?sn=${enc(sn)}`) }));
    const snap = h("button.glass.round.hero-snap", { type: "button", title: state === "on" ? "Take a fresh snapshot (wakes the camera)" : "The camera isn't on", "aria-label": "Take a fresh snapshot", disabled: state !== "on", html: icon("camera") });
    snap.addEventListener("click", async () => {
      snap.disabled = true;
      snap.replaceChildren(spinner("sm"));
      try {
        await loadThumb(sn, { live: true });
      } catch (e) {
        toast(e.message);
      }
      snap.disabled = false;
      snap.innerHTML = icon("camera");
    });
    pic.append(h("div.hero-shade"), acts, snap);

    const chips = h("div.hero-chips");
    if (state === "offline") chips.append(h("span.hchip", signalBars(null), "No signal"));
    else if (typeof props.wifiRssi === "number" && props.wifiRssi > -100) chips.append(h("span.hchip", signalBars(props.wifiRssi), `${props.wifiRssi} dBm`));
    if (wired) chips.append(h("span.hchip", ic("plug"), "Wired power"));
    else if (typeof props.battery === "number") chips.append(h("span.hchip", batteryBadge(props.battery)));
    if (firmware) chips.append(h("span.hchip", `Firmware ${firmware}`));

    const devPic = devicePic(model);
    const hero = h("div.hero.card",
      pic,
      h("div.hero-body", { class: devPic ? "with-pic" : "" },
        devPic ? h("img.dev-pic.hero-dev", { src: devPic, alt: "", draggable: false }) : null,
        h("div.hero-info",
          h("div.hero-name", h("i.state-dot", { class: state ?? "" }), h("h2", name), h("button.icon-btn", { type: "button", title: "Rename", "aria-label": "Rename", disabled: !d, html: icon("edit"), onclick: () => rename(sn, name) })),
          h("p.hero-sub", [modelLabel(model), state === "on" ? "On" : state === "off" ? "Switched off" : state === "offline" ? "Offline" : null].filter(Boolean).join(" · ")),
          chips,
        ),
      ),
    );

    const main = h("div.detail-main");
    if (detailsError) main.append(h("p.page-error", `Couldn't load the cloud details: ${detailsError}`));
    if (loading && !details) main.append(h("div.detail-loading", spinner()));
    const ctx = { page: "camera", route };
    if (status.length) main.append(section(["pulse", "Status"], rows(status, false, ctx)));
    const connCard = [rows(conn, false, ctx)];
    if (station) {
      connCard.push(h("button.link-row", { type: "button", onclick: () => go(`/homebase/${enc(station.sn)}`) },
        devicePic(station.model) ? h("img.dev-pic.link-pic", { src: devicePic(station.model), alt: "", draggable: false }) : h("span.link-ic", { html: icon("base") }),
        h("span.link-text", h("span", station.name), h("span.muted", "The HomeBase it records to")),
        h("span.chev", { html: icon("right") })));
    }
    main.append(section(["link", "Connection"], ...connCard));
    if (hardware.length) main.append(section(["chip", "Hardware and firmware"], rows(hardware, false, ctx)));
    if (settings?.length) main.append(section(["settings", "Settings"], ...settings.map(settingBlock)));
    if (zones) {
      main.append(section(["walk", "Detection"], h("button.link-row", { type: "button", onclick: () => go(`/camera/${enc(sn)}/zones`) },
        h("span.link-ic", { html: icon("zones") }),
        h("span.link-text", h("span", "Activity zones"), h("span.muted", zonesSummary(zones))),
        h("span.chev", { html: icon("right") }))));
    }
    if (readings.length) main.append(section(["stats", "Readings and settings"], rows(readings, false, ctx)));
    if (details) main.append(section(["list", "All info"], allInfo(f.rest(), !!el.querySelector("details.allinfo")?.open)));
    main.append(h("p.fine", settings?.length || zones
      ? "The name and the settings above can be changed here; everything else shows what the camera, the HomeBase and the eufy cloud report."
      : "Only the name can be changed here; everything else shows what the camera, the HomeBase and the eufy cloud report."));

    el.replaceChildren(pageHead("Camera", () => load(true)), h("div.detail-grid", h("div.detail-side", hero), main));
  }

  const unsub = subscribe((kind, which) => {
    if ((kind === "devices" && shownSig() !== renderedSig) || (kind === "picture" && which === sn)) render();
  });
  load();
  return { el, title: "Camera", destroy: unsub };
}

function rename(sn, current) {
  const input = h("input.text-input", { type: "text", value: current, maxlength: "64", "aria-label": "Name", autocomplete: "off" });
  const note = h("p.modal-note", "The HomeBase passes the new name on to the eufy app too.");
  const save = h("button.btn.primary", { type: "button" }, "Save");
  const cancel = h("button.btn", { type: "button" }, "Cancel");
  const valid = () => {
    const v = input.value.trim();
    return v && v !== current && new TextEncoder().encode(v).length <= 127;
  };
  const sync = () => (save.disabled = !valid());
  input.addEventListener("input", () => {
    note.classList.remove("bad");
    note.textContent = "The HomeBase passes the new name on to the eufy app too.";
    sync();
  });
  const { dialog, close } = modal("Rename camera", h("div", h("label.field", h("span", "Name"), input), note), [cancel, save]);
  const doSave = async () => {
    if (!valid() || save.disabled) return;
    const name = input.value.trim();
    save.disabled = cancel.disabled = input.disabled = true;
    save.replaceChildren(spinner("sm"));
    try {
      await api(`/api/devices/${enc(sn)}/name`, { name });
      const d = store.bySn.get(sn);
      if (d) d.name = name;
      close();
      toast(`Renamed to “${name}”.`);
      loadDevices({ pictures: false });
    } catch (e) {
      note.textContent = `Couldn't rename it: ${e.message}`;
      note.classList.add("bad");
      save.textContent = "Save";
      cancel.disabled = input.disabled = false;
      sync();
    }
  };
  save.addEventListener("click", doSave);
  cancel.addEventListener("click", close);
  input.addEventListener("keydown", (e) => e.key === "Enter" && doSave());
  dialog.addEventListener("cancel", (e) => input.disabled && e.preventDefault());
  sync();
  setTimeout(() => {
    input.focus();
    input.select();
  }, 30);
}

// =========================================================================================================
// A HomeBase
// =========================================================================================================

export function homeBasePage(sn) {
  const el = h("div.page-inner.detail");
  let details = null;
  let detailsError = null;
  let loading = true;

  async function load(fresh = false) {
    loading = true;
    render();
    if (fresh) loadDevices({ pictures: false, fresh: true });
    try {
      details = await api(`/api/devices/${enc(sn)}/details${fresh ? "?fresh=1" : ""}`);
      detailsError = null;
    } catch (e) {
      detailsError = e.message;
    }
    loading = false;
    render();
  }

  // This HomeBase and what's attached to it: a "devices" notice for anything else needn't rebuild the page.
  const shownSig = () => JSON.stringify(store.devices.filter((x) => x.sn === sn || x.stationSn === sn));
  let renderedSig = null;

  function render() {
    renderedSig = shownSig();
    const d = store.bySn.get(sn);
    const name = d?.name ?? details?.name ?? details?.record?.device_name ?? "HomeBase";
    if (!el.closest(".page")?.hidden) document.title = `${name} · eufyX`;
    const props = d?.properties ?? {};
    const f = factReader(details);
    f.r("device_name", "device_sn");
    const model = f.r("device_model") ?? d?.model ?? null;
    const firmware = f.r("main_sw_version");
    const guardRaw = f.p(1224) ?? (props.armingMode != null ? String(props.armingMode) : null);
    const guard = guardRaw != null ? guardName(guardRaw) : null;
    const online = props.hubStatus !== false && !!d;
    const route = routeOf(d);
    const attached = store.devices.filter((x) => x.stationSn === sn && x.sn !== sn).sort((a, b) => Number(isCamera(b)) - Number(isCamera(a)) || a.name.localeCompare(b.name));
    const camCount = attached.filter(isCamera).length;

    const status = [];
    push(status, "State", d ? (online ? "Online" : "Offline") : null);
    push(status, "Guard mode", guard);
    const cur = f.p(1151);
    if (cur) push(status, "Current mode", guardName(cur));
    const tone = f.p(1281);
    if (tone) push(status, "Alarm tone", `Tone ${tone}`);
    push(status, "Alarm volume", f.p(1508));
    push(status, "Prompt volume", f.p(1292));
    const cloud = f.p(1182);
    if (cloud) push(status, "Cloud connection", yesNo(cloud, "Connected", "Not connected"));
    push(status, "Firmware update", updateText(f.r("needUpdate", "need_update"), f.p(1133)));
    const tz = f.r("time_zone") ?? f.p(1215);
    if (tz) push(status, "Time zone", tz.split("|")[0].split(",")[0]);
    const created = f.r("create_time");
    if (created && Number(created) > 0) push(status, "Added to the account", dateText(created));
    const updated = f.r("update_time");
    if (updated && Number(updated) > 0) push(status, "Cloud record updated", dateText(updated));
    const bound = f.r("bind_time");
    if (bound && Number(bound) > 0) push(status, "Bound", dateText(bound));

    const network = [];
    push(network, "Reached", route === "local" ? "On your home network (the eufyX server reaches it there)" : route === "remote" ? "Over the internet" : "Not connected right now");
    push(network, "IP address (reported)", f.p(1176) ?? (props.ipAddress ? String(props.ipAddress) : null));
    push(network, "IP address (record)", f.r("ip_addr"));
    push(network, "Local IP (record)", f.r("local_ip"));
    const wifi = f.p(1264);
    push(network, "Wi-Fi network", f.r("wifi_ssid") ?? f.p(6200) ?? (wifi ? /"ssid"\s*:\s*"([^"]*)"/.exec(wifi)?.[1] : null) ?? null);
    const sig = f.p(1142) ?? f.p(1141);
    if (sig) push(network, "Wi-Fi signal", `${sig} dBm`);
    const wan = f.p(1265);
    if (wan) push(network, "WAN mode", wan);
    push(network, "Wi-Fi MAC", f.r("wifi_mac", "station_conn.wifi_mac"));
    push(network, "Sub-GHz radio MAC", f.r("sub1g_mac"));
    push(network, "Bluetooth MAC", f.r("bt_mac", "station_conn.bt_mac"));

    const hardware = [];
    push(hardware, "Model", modelLabel(model));
    push(hardware, "Serial number", details?.sn ?? sn);
    push(hardware, "Firmware", firmware);
    const fwT = f.r("main_sw_time");
    if (fwT) push(hardware, "Firmware released", dateText(fwT));
    push(hardware, "Secondary firmware", f.r("sec_sw_version"));
    const sfwT = f.r("sec_sw_time");
    if (sfwT) push(hardware, "Secondary firmware released", dateText(sfwT));
    push(hardware, "System version", f.p(7013));
    for (const id of [1074, 5006, 5007, 5008, 5009, 5010, 5011, 5012]) push(hardware, `Version (${id})`, f.p(id));
    push(hardware, "Hardware version", f.r("main_hw_version", "station_conn.main_hw_version"));
    push(hardware, "Secondary hardware", f.r("sec_hw_version"));
    push(hardware, "WebRTC SDK", f.r("webrtc_sdk_version"));
    push(hardware, "Device type", f.r("device_type"));
    push(hardware, "SKU", f.r("sku_number"));
    push(hardware, "Lot", f.r("lot_number"));

    const routeChip = route
      ? h("span.route-badge", { class: route, html: `${icon(route === "local" ? "home" : "globe")}<span>${route === "local" ? "Local" : "Remote"}</span>` })
      : h("span.route-badge.none", "Offline");
    const chips = [guard ? `Guard: ${guard}` : null, camCount ? plural(camCount, "camera") : null, firmware ? `Firmware ${firmware}` : null].filter(Boolean);
    const hero = h("div.hero.card.hb-hero",
      h("div.hb-top",
        devicePic(model) ? h("img.dev-pic.hb-pic", { src: devicePic(model), alt: "", draggable: false }) : h("span.hb-ic", { html: icon("base") }),
        h("div.hb-name", h("h2", name), h("p.hero-sub", modelLabel(model) || "HomeBase")),
        routeChip,
      ),
      h("div.hb-state", { class: online ? "on" : "off" }, h("i"), h("span", !d ? "—" : online ? (route === "local" ? "Online · on your home network" : "Online") : "Offline")),
      chips.length ? h("div.hero-chips.boxed", chips.map((c) => h("span.hchip.box", c))) : null,
    );

    const devList = h("div.attached");
    if (!attached.length) devList.append(h("p.muted.pad", "None"));
    for (const x of attached) {
      const cam = isCamera(x);
      const st = cam ? camState(x) : null;
      const p = x.properties ?? {};
      const sub = [x.model, typeof p.battery === "number" && !isWired(x) ? `${p.battery}%` : null, cam && typeof p.wifiRssi === "number" && p.wifiRssi > -100 ? `${p.wifiRssi} dBm` : null, st === "off" ? "switched off" : st === "offline" ? "offline" : null].filter(Boolean).join(" · ");
      const pc = cam ? store.pictures.get(x.sn) : null;
      const dp = pc ? null : devicePic(x.model);
      const thumb = pc ? h("span.att-thumb", h("img", { src: pc.url, alt: "", class: pc.dual ? "dual" : "", draggable: false }))
        : dp ? h("span.att-pic", h("img.dev-pic", { src: dp, alt: "", draggable: false }))
        : h("span.att-ic", { html: icon(cam ? "cams" : isLock(x) ? "lock" : "base") });
      const kids = [thumb, h("span.att-text", h("span.att-name", cam ? h("i.state-dot", { class: st }) : null, x.name), h("span.muted", sub))];
      if (cam) kids.push(h("span.chev", { html: icon("right") }));
      devList.append(cam
        ? h("button.att-row", { type: "button", onclick: () => go(`/camera/${enc(x.sn)}`) }, kids)
        : h("div.att-row", kids));
    }

    const main = h("div.detail-main");
    if (detailsError) main.append(h("p.page-error", `Couldn't load the cloud details: ${detailsError}`));
    if (loading && !details) main.append(h("div.detail-loading", spinner()));
    const ctx = { page: "homebase", route };
    if (status.length) main.append(section(["pulse", "Status"], rows(status, false, ctx)));
    if (network.length) main.append(section(["network", "Network"], rows(network, false, ctx)));
    if (hardware.length) main.append(section(["chip", "Hardware and firmware"], rows(hardware, false, ctx)));
    main.append(section(["cams", attached.length ? `Devices on this HomeBase (${attached.length})` : "Devices on this HomeBase"], devList));
    if (details) main.append(section(["list", "All info"], allInfo(f.rest(), !!el.querySelector("details.allinfo")?.open)));
    main.append(h("p.fine", "Read-only: this page shows what the eufy cloud and the HomeBase report; it changes nothing."));

    el.replaceChildren(pageHead("HomeBase", () => load(true)), h("div.detail-grid", h("div.detail-side", hero), main));
  }

  const unsub = subscribe((kind) => kind === "devices" && shownSig() !== renderedSig && render());
  load();
  return { el, title: "HomeBase", destroy: unsub };
}


