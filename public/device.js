// eufyX web — a camera's page and a HomeBase's page: everything the cloud and the HomeBase report about it,
// read-only (a camera can be renamed; nothing else here changes anything).

import { h, ic, icon, api, enc, modal, signalBars, batteryBadge, plural, dateText, spinner, toast } from "./util.js";
import { store, subscribe, camState, isCamera, isWired, isLock, stationOf, routeOf, loadThumb, loadDevices } from "./state.js";
import { go, back } from "./router.js";

const MODEL_NAMES = { T8030: "HomeBase 3", T8010: "HomeBase 2", T8002: "HomeBase E", T8001: "HomeBase", T8172: "eufyCam S4", T8160: "eufyCam 3", T8506: "Smart Lock" };
const modelName = (m) => MODEL_NAMES[String(m ?? "").toUpperCase().slice(0, 5)] ?? null;
const GUARD = { 0: "Away", 1: "Home", 2: "Schedule", 3: "Custom 1", 4: "Custom 2", 5: "Custom 3", 6: "Off", 47: "Geofencing", 63: "Disarmed" };
const guardName = (v) => GUARD[String(v).trim()] ?? `Mode ${v}`;
const yesNo = (v, yes = "Yes", no = "No") => (["1", "true"].includes(String(v).trim().toLowerCase()) ? yes : ["0", "false"].includes(String(v).trim().toLowerCase()) ? no : String(v));
const signalWord = (r) => (r >= -50 ? "excellent" : r >= -60 ? "good" : r >= -70 ? "fair" : "weak");

/** "nightVision" → "Night vision". */
const propLabel = (k) => k.replace(/([a-z])([A-Z0-9])/g, "$1 $2").toLowerCase().replace(/^./, (c) => c.toUpperCase());
const propText = (v) => (v === true ? "On" : v === false ? "Off" : String(v));

// ---- shared pieces ------------------------------------------------------------------------------------------

function rows(list, mono = false) {
  return h("div.rows", list.map(([label, value]) => {
    const long = String(value).length > 42;
    return h(`div.row${long ? ".long" : ""}${mono ? ".mono" : ""}`, h("span.row-k", label), h("span.row-v", String(value)));
  }));
}
function section(title, ...kids) {
  return h("section.card-section", h("h2.section-cap", title), h("div.card", ...kids));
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
const push = (list, label, value) => value != null && value !== "" && list.push([label, value]);

function allInfo(rest) {
  const count = rest.params.length + rest.record.length;
  const body = h("div.allinfo-body");
  if (rest.params.length) body.append(h("div.sub-cap", "Cloud params"), rows(rest.params, true));
  if (rest.record.length) body.append(h("div.sub-cap", "Device record"), rows(rest.record, true));
  body.append(h("p.fine", "Passwords, keys, P2P ids and account details are never shown."));
  const det = h("details.allinfo", h("summary", h("span.sum-text", h("span.sum-title"), h("span.sum-sub", `${count} more fields from the cloud and the HomeBase`)), h("span.sum-chev", { html: icon("down") })), body);
  const title = det.querySelector(".sum-title");
  const sync = () => (title.textContent = det.open ? "Hide the rest" : "Show everything else");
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

  async function load(fresh = false) {
    loading = true;
    render();
    if (fresh) loadDevices({ pictures: false });
    try {
      details = await api(`/api/devices/${enc(sn)}/details${fresh ? "?fresh=1" : ""}`);
      detailsError = null;
    } catch (e) {
      detailsError = e.message;
    }
    loading = false;
    render();
  }

  function render() {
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
    const upd = f.r("needUpdate", "need_update");
    if (upd) push(status, "Firmware update", yesNo(upd, "Available", "Up to date"));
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
    push(hardware, "Model", [modelName(model), model].filter(Boolean).join(" · ") || null);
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

    const hero = h("div.hero.card",
      pic,
      h("div.hero-body",
        h("div.hero-name", h("i.state-dot", { class: state ?? "" }), h("h2", name), h("button.icon-btn", { type: "button", title: "Rename", "aria-label": "Rename", disabled: !d, html: icon("edit"), onclick: () => rename(sn, name) })),
        h("p.hero-sub", [modelName(model) ?? model, state === "on" ? "On" : state === "off" ? "Switched off" : state === "offline" ? "Offline" : null].filter(Boolean).join(" · ")),
        chips,
      ),
    );

    const main = h("div.detail-main");
    if (detailsError) main.append(h("p.page-error", `Couldn't load the cloud details: ${detailsError}`));
    if (loading && !details) main.append(h("div.detail-loading", spinner()));
    if (status.length) main.append(section("Status", rows(status)));
    const connCard = [rows(conn)];
    if (station) {
      connCard.push(h("button.link-row", { type: "button", onclick: () => go(`/homebase/${enc(station.sn)}`) },
        h("span.link-ic", { html: icon("base") }),
        h("span.link-text", h("span", station.name), h("span.muted", "The HomeBase it records to")),
        h("span.chev", { html: icon("right") })));
    }
    main.append(section("Connection", ...connCard));
    if (hardware.length) main.append(section("Hardware and firmware", rows(hardware)));
    if (readings.length) main.append(section("Readings and settings", rows(readings)));
    if (details) main.append(section("All info", allInfo(f.rest())));
    main.append(h("p.fine", "Only the name can be changed here; everything else shows what the camera, the HomeBase and the eufy cloud report."));

    el.replaceChildren(pageHead("Camera", () => load(true)), h("div.detail-grid", h("div.detail-side", hero), main));
  }

  const unsub = subscribe((kind, which) => {
    if (kind === "devices" || (kind === "picture" && which === sn)) render();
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
    if (fresh) loadDevices({ pictures: false });
    try {
      details = await api(`/api/devices/${enc(sn)}/details${fresh ? "?fresh=1" : ""}`);
      detailsError = null;
    } catch (e) {
      detailsError = e.message;
    }
    loading = false;
    render();
  }

  function render() {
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
    const upd = f.r("needUpdate", "need_update") ?? f.p(1133);
    if (upd) push(status, "Firmware update", yesNo(upd, "Available", "Up to date"));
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
    push(hardware, "Model", [modelName(model), model].filter(Boolean).join(" · ") || null);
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
        h("span.hb-ic", { html: icon("base") }),
        h("div.hb-name", h("h2", name), h("p.hero-sub", [modelName(model), model].filter(Boolean).join(" · ") || "HomeBase")),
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
      const thumb = pc ? h("span.att-thumb", h("img", { src: pc.url, alt: "", class: pc.dual ? "dual" : "", draggable: false })) : h("span.att-ic", { html: icon(cam ? "cams" : isLock(x) ? "lock" : "base") });
      const kids = [thumb, h("span.att-text", h("span.att-name", cam ? h("i.state-dot", { class: st }) : null, x.name), h("span.muted", sub))];
      if (cam) kids.push(h("span.chev", { html: icon("right") }));
      devList.append(cam
        ? h("button.att-row", { type: "button", onclick: () => go(`/camera/${enc(x.sn)}`) }, kids)
        : h("div.att-row", kids));
    }

    const main = h("div.detail-main");
    if (detailsError) main.append(h("p.page-error", `Couldn't load the cloud details: ${detailsError}`));
    if (loading && !details) main.append(h("div.detail-loading", spinner()));
    if (status.length) main.append(section("Status", rows(status)));
    if (network.length) main.append(section("Network", rows(network)));
    if (hardware.length) main.append(section("Hardware and firmware", rows(hardware)));
    main.append(section(attached.length ? `Devices on this HomeBase (${attached.length})` : "Devices on this HomeBase", devList));
    if (details) main.append(section("All info", allInfo(f.rest())));
    main.append(h("p.fine", "Read-only: this page shows what the eufy cloud and the HomeBase report; it changes nothing."));

    el.replaceChildren(pageHead("HomeBase", () => load(true)), h("div.detail-grid", h("div.detail-side", hero), main));
  }

  const unsub = subscribe((kind) => kind === "devices" && render());
  load();
  return { el, title: "HomeBase", destroy: unsub };
}


