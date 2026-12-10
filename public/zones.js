// eufyX web — a camera's activity zones: the parts of its picture where motion starts a recording (the server's
// /zones, lib/zones.mjs). Drawn over the latest event picture (the S4's wide lens) or a preset's picture (each of the
// S4's PTZ positions has its own zones). Zones are fractions 0–1 of the lens's picture, never pixels, so they fit
// whatever size the picture is.

import { h, icon, api, enc, plural, prefs, spinner, toast } from "./util.js";
import { store, subscribe, loadThumb } from "./state.js";
import { back } from "./router.js";

const WIDE = 0;
const PTZ = 1;
const SVG = "http://www.w3.org/2000/svg";

/** One list's key: "0" for the wide (or only) lens, "1:<position>" for a PTZ position (as the native apps key it). */
const keyOf = (lens, position) => (position == null ? `${lens}` : `${lens}:${position}`);
/** The stored list for (lens, position), or none. */
const storedOf = (model, lens, position) => model?.lists.find((l) => l.lens === lens && (l.position ?? null) === position)?.zones ?? [];
/** A fraction of the picture as the camera's 0–1000, rounded as the server rounds it (lib/zones.mjs `toDevice`). */
const dev = (f) => Math.min(1000, Math.max(0, Math.round(f * 1000)));
/** A list as the camera's points, as text: two lists are the same when these are. */
const sig = (zones) => JSON.stringify(zones.map((z) => z.points.map((p) => [dev(p.x), dev(p.y)])));
const clone = (zones) => zones.map((z) => ({ points: z.points.map((p) => ({ x: p.x, y: p.y })) }));
const clamp01 = (v) => Math.min(1, Math.max(0, v));
/** Two lenses stacked (the S4's pictures): taller than wide, as state.js tells them. */
const isDual = ({ w, h }) => h > w * 0.9;
/** A picture's size in pixels. */
async function sizeOf(url) {
  const img = new Image();
  await new Promise((ok) => {
    img.onload = img.onerror = ok;
    img.src = url;
  });
  return { w: img.naturalWidth, h: img.naturalHeight };
}

/** The camera page's line for its zones: "Whole picture", "2 zones"; on the S4 also "· PTZ: N positions". */
export function zonesSummary(model) {
  const wide = storedOf(model, WIDE, null).length;
  const text = wide ? plural(wide, "zone") : "Whole picture";
  const ptz = model.perPosition ? model.lists.filter((l) => l.lens === PTZ && l.zones.length).length : 0;
  return ptz ? `${text} · PTZ: ${plural(ptz, "position")}` : text;
}

export function zonesPage(sn) {
  const el = h("div.page-inner.detail.zones");
  let model = null; // the server's answer: {lists, maxZones, sides, perPosition, fromStation}
  let loadError = null;
  let lens = WIDE;
  let position = null; // the PTZ position shown (0-based preset id)
  let presets = null; // the S4's preset slots [{id, enable}], null until read
  let presetsFailed = false; // the preset list couldn't be read (offered again)
  /** Unsaved edits by list key, kept while the user switches lens or position. */
  const drafts = new Map();
  let selected = -1;
  let saving = false;
  let drag = null;
  /** PTZ position → its preset picture: {url, dual} once read, {none: true} when there's none, {loading: true} meanwhile. */
  const ptzPics = new Map();
  // The player's small preset pictures (kept in this browser), for the position strip until a full one is read.
  const savedThumbs = prefs.get(`ptz-pics:${sn}`, {}) ?? {};
  let destroyed = false;

  const key = () => keyOf(lens, lens === PTZ ? position : null);
  const stored = () => storedOf(model, lens, lens === PTZ ? position : null);
  const zones = () => drafts.get(key()) ?? stored();
  /** The list on screen, as a draft (made on the first change). */
  function editable() {
    if (!drafts.has(key())) drafts.set(key(), clone(stored()));
    return drafts.get(key());
  }
  /** A draft that's back to what the camera holds is no draft. */
  function settle() {
    const d = drafts.get(key());
    if (d && sig(d) === sig(stored())) drafts.delete(key());
  }

  async function load(fresh = false) {
    loadError = null;
    if (fresh) model = null;
    render();
    try {
      model = await api(`/api/devices/${enc(sn)}/zones${fresh ? "?fresh=1" : ""}`);
    } catch (e) {
      loadError = e.message;
    }
    if (model?.perPosition && !presets) loadPresets();
    render();
  }

  async function loadPresets() {
    presetsFailed = false;
    try {
      const list = (await api(`/api/devices/${enc(sn)}/ptz`)).presets;
      presets = Array.isArray(list) ? list : [];
    } catch {
      presets = [];
      presetsFailed = true;
    }
    if (!destroyed) render();
  }

  /** The PTZ positions to offer: the saved presets, then any position that holds zones without one. */
  function positions() {
    const set = new Map();
    for (const p of presets ?? []) if (p.enable) set.set(p.id, true);
    for (const l of model?.lists ?? []) if (l.lens === PTZ && l.position != null && l.zones.length && !set.has(l.position)) set.set(l.position, false);
    return [...set].sort((a, b) => a[0] - b[0]).map(([id, preset]) => ({ id, preset }));
  }

  let picChain = Promise.resolve();
  /**
   * A preset's picture (a query to the camera), once per visit and one at a time, as the player reads them. Like the
   * event picture it holds both lenses stacked (`dual`), the PTZ lens below.
   */
  function loadPtzPic(id) {
    if (ptzPics.has(id)) return;
    ptzPics.set(id, { loading: true });
    picChain = picChain.then(async () => {
      if (destroyed) return;
      try {
        const res = await fetch(`/api/devices/${enc(sn)}/ptz/preset/${id}/image`);
        if (!res.ok) throw new Error(String(res.status));
        const url = URL.createObjectURL(await res.blob());
        ptzPics.set(id, { url, dual: isDual(await sizeOf(url)) });
      } catch {
        ptzPics.set(id, { none: true });
      }
      if (!destroyed && !drag) render();
    });
  }

  function chooseLens(v) {
    if (v === lens) return;
    lens = v;
    selected = -1;
    if (lens === PTZ && position == null) position = positions()[0]?.id ?? null;
    render();
  }

  function choosePosition(id) {
    position = id;
    selected = -1;
    render();
  }

  // ---- the picture ----

  /**
   * What to draw on: {url, half}, or null (none yet). `half`: the lens's half of the S4's stacked picture ("top" for
   * the wide lens, "bottom" for the PTZ), null for a picture of one lens.
   */
  function picture() {
    if (lens === WIDE) {
      const pc = store.pictures.get(sn);
      // A live snapshot of one S4 lens can't say which lens it is: wait for the event picture (both lenses).
      if (!pc || (model?.perPosition && pc.fresh && !pc.dual)) return null;
      return { url: pc.url, half: pc.dual ? "top" : null };
    }
    const pp = position == null ? null : ptzPics.get(position);
    return pp?.url ? { url: pp.url, half: pp.dual ? "bottom" : null } : null;
  }
  let aspect = 16 / 9; // the picture's width / height (after the crop), for new zones and the stage's shape

  /** The stage takes the picture's shape, as wide as the page allows and at most 68% of the window high. */
  function shape(box, a) {
    aspect = a;
    box.style.aspectRatio = String(a);
    box.style.width = `min(100%, ${(68 * a).toFixed(2)}vh)`;
  }

  function stage() {
    const pic = picture();
    const box = h("div.zone-stage");
    if (pic) {
      shape(box, aspect);
      const img = h("img.zone-img", { src: pic.url, alt: "", draggable: false, class: pic.half ?? "" });
      img.addEventListener("load", () => {
        const a = img.naturalWidth / (img.naturalHeight / (pic.half ? 2 : 1));
        if (a > 0 && Math.abs(a - aspect) > 0.01) shape(box, a);
      });
      box.append(h("div.zone-pic", img));
    } else {
      shape(box, 16 / 9);
      const loading = lens === PTZ ? presets == null || ptzPics.get(position)?.loading : !store.noPicture.has(sn);
      box.append(h("div.zone-pic", h("span.zone-nopic", loading ? spinner() : "No picture yet")));
    }
    const svg = document.createElementNS(SVG, "svg");
    svg.setAttribute("class", "zone-svg");
    svg.setAttribute("viewBox", "0 0 1 1");
    svg.setAttribute("preserveAspectRatio", "none");
    const handles = h("div.zone-handles");
    box.append(svg, handles);
    drawOverlay(svg, handles);
    box.addEventListener("pointerdown", (e) => pointerDown(e, box));
    box.addEventListener("pointermove", (e) => pointerMove(e, box));
    box.addEventListener("pointerup", () => pointerUp());
    box.addEventListener("pointercancel", () => pointerUp());
    return box;
  }

  /** The zones as polygons (the selected one last, on top) and the selected one's corner handles. */
  function drawOverlay(svg, handles) {
    svg.replaceChildren();
    handles.replaceChildren();
    const list = zones();
    const order = [...list.keys()].filter((i) => i !== selected);
    if (selected >= 0 && selected < list.length) order.push(selected);
    for (const i of order) {
      const poly = document.createElementNS(SVG, "polygon");
      poly.setAttribute("points", list[i].points.map((p) => `${p.x},${p.y}`).join(" "));
      poly.setAttribute("class", `zone-poly${i === selected ? " on" : ""}`);
      poly.dataset.i = String(i);
      svg.append(poly);
    }
    if (selected >= 0 && selected < list.length) {
      list[selected].points.forEach((p, k) => {
        handles.append(h("span.zone-handle", { dataset: { k: String(k) }, style: { left: `${p.x * 100}%`, top: `${p.y * 100}%` } }));
      });
    }
  }

  function redrawOverlay() {
    const svg = el.querySelector(".zone-svg");
    const handles = el.querySelector(".zone-handles");
    if (svg && handles) drawOverlay(svg, handles);
  }

  /** The pointer's place as fractions of the picture, kept inside it. */
  function at(e, box) {
    const r = box.getBoundingClientRect();
    return { x: clamp01((e.clientX - r.left) / r.width), y: clamp01((e.clientY - r.top) / r.height) };
  }

  function pointerDown(e, box) {
    if (saving || !model || (e.pointerType === "mouse" && e.button !== 0)) return;
    const handle = e.target.closest?.(".zone-handle");
    const poly = e.target.closest?.(".zone-poly");
    if (handle && selected >= 0) {
      drag = { kind: "corner", k: Number(handle.dataset.k) };
    } else if (poly) {
      selected = Number(poly.dataset.i);
      drag = { kind: "move", from: at(e, box), start: clone([zones()[selected]])[0] };
    } else {
      drag = null;
      if (selected >= 0) {
        selected = -1;
        render();
      }
      return;
    }
    e.preventDefault();
    box.setPointerCapture(e.pointerId);
    redrawOverlay();
  }

  function pointerMove(e, box) {
    if (!drag || selected < 0) return;
    const p = at(e, box);
    const z = editable()[selected];
    if (drag.kind === "corner") {
      z.points[drag.k] = p;
    } else {
      // The whole zone, kept inside the picture.
      const xs = drag.start.points.map((q) => q.x);
      const ys = drag.start.points.map((q) => q.y);
      const dx = Math.min(1 - Math.max(...xs), Math.max(-Math.min(...xs), p.x - drag.from.x));
      const dy = Math.min(1 - Math.max(...ys), Math.max(-Math.min(...ys), p.y - drag.from.y));
      z.points = drag.start.points.map((q) => ({ x: q.x + dx, y: q.y + dy }));
    }
    redrawOverlay();
  }

  function pointerUp() {
    if (!drag) return;
    drag = null;
    settle();
    render();
  }

  // ---- the buttons ----

  /** A new zone in the middle: as many corners as the others (a list's zones are all alike), else the camera's. */
  function addZone() {
    const list = editable();
    if (list.length >= model.maxZones) return;
    const n = list[0]?.points.length ?? model.sides;
    const turn = n === 4 ? Math.PI / 4 : 0; // a square, not a diamond
    const points = [...Array(n).keys()].map((k) => {
      const a = (2 * Math.PI * k) / n + turn;
      return { x: clamp01(0.5 + 0.15 * Math.cos(a)), y: clamp01(0.5 + 0.15 * aspect * Math.sin(a)) };
    });
    list.push({ points });
    selected = list.length - 1;
    settle();
    render();
  }

  function deleteZone() {
    if (selected < 0) return;
    editable().splice(selected, 1);
    selected = -1;
    settle();
    render();
  }

  function undo() {
    drafts.delete(key());
    selected = -1;
    render();
  }

  async function save() {
    const list = drafts.get(key());
    if (!list || saving) return;
    const k = key();
    const body = { lens, position: lens === PTZ ? position : null, zones: list };
    saving = true;
    render();
    try {
      model = await api(`/api/devices/${enc(sn)}/zones`, body, "PUT");
      drafts.delete(k);
      selected = -1;
      toast("Saved");
    } catch (e) {
      toast(`Couldn't save the zones: ${e.message}`);
    }
    saving = false;
    if (!destroyed) render();
  }

  // ---- the page ----

  function render() {
    // The stage is rebuilt, so a drag under way ends here (its pointer capture goes with the old stage).
    if (drag) {
      drag = null;
      settle();
    }
    const d = store.bySn.get(sn);
    const name = d?.name ?? "Camera";
    if (!el.closest(".page")?.hidden) document.title = `Activity zones · ${name} · eufyX`;
    const head = h("div.page-head.detail-head",
      h("button.icon-btn", { type: "button", "aria-label": "Back", title: "Back", html: icon("back"), onclick: () => back(`/camera/${enc(sn)}`) }),
      h("div.zones-title", h("h1.page-title", "Activity zones"), h("span.muted", name)),
      h("span.grow"),
      h("button.icon-btn", { type: "button", "aria-label": "Read again", title: "Read the zones again from the HomeBase", html: icon("refresh"), disabled: saving, onclick: () => load(true) }),
    );
    const body = h("div.zones-body");
    if (loadError) body.append(h("p.page-error", `Couldn't read the zones: ${loadError}`));
    else if (!model) body.append(h("div.detail-loading", spinner()));
    else body.append(...editor());
    el.replaceChildren(head, body);
  }

  function editor() {
    const out = [];
    if (model.perPosition) {
      const dot = (l) => [...drafts.keys()].some((k) => k.split(":")[0] === String(l));
      out.push(h("div.seg.zones-lens", { role: "radiogroup", "aria-label": "Lens" }, [[WIDE, "Wide lens"], [PTZ, "PTZ lens"]].map(([v, label]) => h("button", {
        type: "button", class: v === lens ? "on" : "", role: "radio", "aria-checked": String(v === lens), disabled: saving, onclick: () => chooseLens(v),
      }, label, dot(v) ? h("i.zones-dot") : null))));
      if (lens === PTZ) {
        const list = positions();
        if (position == null && list.length) position = list[0].id;
        if (!list.length && presetsFailed) {
          out.push(h("p.zones-note", "Couldn't read the preset positions. ",
            h("button.link-btn", { type: "button", onclick: () => { presets = null; render(); loadPresets(); } }, "Try again")));
          return out;
        }
        if (!list.length) {
          out.push(h("p.zones-note", presets ? "No preset positions yet: save one in the player first." : "Reading the preset positions…"));
          return out;
        }
        out.push(h("div.zones-strip", list.map(({ id, preset }) => {
          const pic = ptzPics.get(id)?.url ?? savedThumbs[id];
          return h("button.zones-pos", {
            type: "button", class: id === position ? "on" : "", disabled: saving, "aria-pressed": String(id === position), onclick: () => choosePosition(id),
          },
          h("span.zones-pos-pic", pic ? h("img", { src: pic, alt: "", draggable: false, onload: (e) => e.target.classList.toggle("bottom", isDual({ w: e.target.naturalWidth, h: e.target.naturalHeight })) }) : null),
          h("span.zones-pos-name", preset ? `Preset ${id + 1}` : `Position ${id + 1}`, drafts.has(keyOf(PTZ, id)) ? h("i.zones-dot") : null));
        })));
        out.push(h("p.zones-fine", "Each preset position has its own zones."));
        // The shown position's picture first, then the other presets' for the strip.
        for (const p of [...list].sort((a, b) => (b.id === position) - (a.id === position))) {
          if (p.preset) loadPtzPic(p.id);
          else if (presets && !ptzPics.has(p.id)) ptzPics.set(p.id, { none: true }); // no preset: no picture to ask for
        }
      }
    }
    if (lens === WIDE && !store.pictures.has(sn) && !store.noPicture.has(sn)) loadThumb(sn);

    const list = zones();
    const dirty = drafts.has(key());
    const full = list.length >= model.maxZones;
    out.push(stage());
    out.push(h("p.zones-note", list.length ? "Only motion inside the zones starts a recording." : "No zones: the whole picture is watched."));
    out.push(h("div.zones-actions",
      h("button.btn", { type: "button", disabled: saving || full, title: full ? `At most ${model.maxZones} zones` : "", onclick: addZone, html: `${icon("plus")}<span>Add zone</span>` }),
      h("button.btn", { type: "button", disabled: saving || selected < 0 || selected >= list.length, onclick: deleteZone, html: `${icon("trash")}<span>Delete zone</span>` }),
      h("button.btn", { type: "button", disabled: saving || !dirty, onclick: undo, html: `${icon("replay")}<span>Undo changes</span>` }),
      h("span.grow"),
      h("button.btn.primary", { type: "button", disabled: saving || !dirty, onclick: save }, saving ? [spinner("sm"), "Saving…"] : "Save"),
    ));
    if (full) out.push(h("p.zones-fine", `At most ${model.maxZones} zones`));
    return out;
  }

  const unsub = subscribe((kind, which) => {
    if (kind === "picture" && which === sn && lens === WIDE && !drag) render();
  });
  // Fresh from the HomeBase: another app may have changed the zones since the table was last read.
  load(true);
  return {
    el,
    title: "Activity zones",
    destroy() {
      destroyed = true;
      unsub();
      for (const p of ptzPics.values()) if (p.url) URL.revokeObjectURL(p.url);
    },
  };
}
