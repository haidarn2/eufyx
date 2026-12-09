// eufyX web — the Cameras page: a card per camera (picture, on/off switch, Live · Playback · Events, signal and
// power), then the other devices (HomeBases first). Both groups can be rearranged by dragging; the order is saved
// in this browser.

import { h, ic, icon, prefs, plural, signalBars, batteryBadge, spinner, toast, devicePic } from "./util.js";
import {
  store, subscribe, cameras, otherDevices, camState, canSwitchPower, recordsContinuously, isWired, isHomeBase, isLock, setPower, setMotion,
} from "./state.js";
import { go } from "./router.js";

export function homePage() {
  const grid = h("div.cam-grid", { role: "list" });
  const count = h("span.page-count");
  const othersHead = h("h2.section-title", { hidden: true }, "Other devices");
  const others = h("div.dev-grid", { role: "list" });
  const err = h("p.page-error", { hidden: true });
  const page = h(
    "div.page-inner.home",
    h("div.page-head", h("h1.page-title", "Cameras"), count),
    err,
    grid,
    othersHead,
    others,
  );

  const cards = new Map(); // sn → card
  const tiles = new Map();

  function render() {
    const cams = cameras();
    if (store.error && !cams.length) {
      err.hidden = false;
      err.textContent = `Couldn't load devices: ${store.error}`;
    } else err.hidden = true;
    count.textContent = cams.length ? plural(cams.length, "camera") : "";
    if (!store.loaded) {
      if (!grid.querySelector(".cam-card")) grid.replaceChildren(...Array.from({ length: 4 }, skeletonCard));
      return;
    }
    grid.querySelectorAll(".skeleton").forEach((n) => n.remove());
    const seen = new Set();
    for (const d of cams) {
      seen.add(d.sn);
      let c = cards.get(d.sn);
      if (!c) {
        c = cameraCard(d.sn);
        cards.set(d.sn, c);
      }
      c.update();
    }
    for (const [sn, c] of cards) if (!seen.has(sn)) {
      c.el.remove();
      cards.delete(sn);
    }
    reorder(grid, cams.map((d) => cards.get(d.sn).el));
    if (!cams.length && !grid.querySelector(".empty")) grid.replaceChildren(h("p.empty", "No cameras on this account."));

    const oth = otherDevices();
    othersHead.hidden = !oth.length;
    const seenO = new Set();
    for (const d of oth) {
      seenO.add(d.sn);
      let t = tiles.get(d.sn);
      if (!t) {
        t = deviceTile(d.sn);
        tiles.set(d.sn, t);
      }
      t.update();
    }
    for (const [sn, t] of tiles) if (!seenO.has(sn)) {
      t.el.remove();
      tiles.delete(sn);
    }
    reorder(others, oth.map((d) => tiles.get(d.sn).el));
  }

  subscribe((kind, sn) => {
    if (kind === "devices") render();
    else if (kind === "picture") cards.get(sn)?.picture();
    else if (kind === "power" || kind === "motion") cards.get(sn)?.update();
  });
  render();

  sortable(grid, ".cam-card", (order) => prefs.set("order.cameras", order));
  sortable(others, ".dev-tile", (order) => prefs.set("order.others", order));

  return {
    el: page,
    title: "Cameras",
    /** A detection on a camera: its card lights up for a moment. */
    flash(sn) {
      const c = cards.get(sn);
      if (!c) return;
      c.el.classList.remove("flash");
      void c.el.offsetWidth;
      c.el.classList.add("flash");
      setTimeout(() => c.el.classList.remove("flash"), 4000);
    },
  };
}

/** Put `nodes` in this order inside `parent` (moving only what's out of place). */
function reorder(parent, nodes) {
  nodes.forEach((n, i) => {
    if (parent.children[i] !== n) parent.insertBefore(n, parent.children[i] ?? null);
  });
}

function skeletonCard() {
  return h("div.cam-card.skeleton", { "aria-hidden": "true" }, h("div.cam-pic.shimmer"), h("div.cam-meta", h("span.skel-line.shimmer"), h("span.skel-line.short.shimmer")));
}

// ---- a camera's card ------------------------------------------------------------------------------------

/**
 * The card's buttons (the app's cardActions), in the order Live · Playback · Events:
 *  - on, records 24/7: Live · Events (live and the 24/7 footage are one view; Events is the Events page for it);
 *  - on, events only: Live · Events (the player on the latest clip);
 *  - off or offline: one button, Playback if it records 24/7, else Events.
 */
function cardActions(on, continuous) {
  const LIVE = { key: "live", label: "Live", icon: "live", primary: true };
  const PLAYBACK = { key: "playback", label: "Playback", icon: "history" };
  const EVENTS_PAGE = { key: "events", label: "Events", icon: "bell" };
  const CLIPS = { key: "playback", label: "Events", icon: "bell" };
  if (on && continuous) return [LIVE, EVENTS_PAGE];
  if (on) return [LIVE, CLIPS];
  return continuous ? [PLAYBACK] : [CLIPS];
}

function openCamera(sn, key) {
  if (key === "events") go(`/events?sn=${encodeURIComponent(sn)}`);
  else go(`/player/${encodeURIComponent(sn)}${key === "playback" ? "?tab=playback" : ""}`);
}

function cameraCard(sn) {
  const img = h("img.cam-shot", { alt: "", draggable: false, decoding: "async" });
  const nopic = h("span.cam-nopic", "No picture yet");
  const badge = h("span.cam-badge", { hidden: true });
  const detOff = h("span.cam-badge.det-off", { hidden: true }, "Detection off");
  const power = powerSwitch(sn);
  const motion = motionButton(sn);
  const actions = h("div.cam-actions");
  const pic = h(
    "div.cam-pic",
    { tabindex: "0", role: "button" },
    h("div.cam-skel.shimmer"),
    img,
    nopic,
    h("div.cam-shade-top"),
    h("div.cam-shade-bottom"),
    h("div.cam-top", badge, detOff, h("span.grow"), power.el),
    actions,
  );
  const dot = h("i.state-dot");
  const name = h("button.cam-name", { type: "button", title: "Camera details" });
  const stats = h("span.cam-stats");
  const el = h("article.cam-card", { role: "listitem", dataset: { sn } }, pic, h("div.cam-meta", dot, name, motion.el, stats));

  const open = () => {
    const d = store.bySn.get(sn);
    openCamera(sn, camState(d) === "on" ? "live" : "playback");
  };
  pic.addEventListener("click", (e) => {
    if (e.target.closest("button")) return;
    open();
  });
  pic.addEventListener("keydown", (e) => {
    if ((e.key === "Enter" || e.key === " ") && e.target === pic) {
      e.preventDefault();
      open();
    }
  });
  name.addEventListener("click", () => go(`/camera/${encodeURIComponent(sn)}`));

  let actionsKey = "";
  function update() {
    const d = store.bySn.get(sn);
    if (!d) return;
    const state = camState(d);
    const on = state === "on";
    el.classList.toggle("off", state === "off");
    el.classList.toggle("offline", state === "offline");
    badge.hidden = on;
    badge.textContent = state === "offline" ? "Offline" : "Off";
    badge.className = `cam-badge ${state}`;
    pic.setAttribute("aria-label", on ? `${d.name}: open live view` : `${d.name}: open recordings`);
    name.textContent = d.name;
    dot.className = `state-dot ${state}`;
    dot.title = state === "on" ? "On" : state === "off" ? "Switched off" : "Offline";
    const continuous = recordsContinuously(sn);
    const acts = cardActions(on, continuous);
    const key = acts.map((a) => a.key + a.label).join("|");
    if (key !== actionsKey) {
      actionsKey = key;
      actions.classList.toggle("single", acts.length === 1);
      actions.replaceChildren(...acts.map((a) => h(`button.pill${a.primary ? ".primary" : ""}`, {
        type: "button",
        title: a.key === "events" ? "This camera's events" : a.key === "live" ? "Live (and its recordings, behind it)" : a.label,
        "aria-label": `${a.label}: ${d.name}`,
        onclick: () => openCamera(sn, a.key),
        html: `${icon(a.icon)}<span>${a.label}</span>`,
      })));
    }
    const p = d.properties ?? {};
    const kids = [];
    if (state === "offline") kids.push(signalBars(null));
    else if (on && typeof p.wifiRssi === "number" && p.wifiRssi > -100) kids.push(signalBars(p.wifiRssi));
    if (isWired(d)) kids.push(h("span.plug", { title: "Wired power", "aria-label": "Wired power", html: icon("plug") }));
    else if (typeof p.battery === "number") kids.push(batteryBadge(p.battery));
    stats.replaceChildren(...kids);
    power.update(d);
    motion.update(d, on);
    // Detection switched off (here or in eufy's app): the camera is on but records no events.
    detOff.hidden = !(on && (store.motionPending.get(sn) ?? d.motion) === false);
    picture();
  }

  function picture() {
    const pc = store.pictures.get(sn);
    if (pc) {
      if (img.getAttribute("src") !== pc.url) {
        img.onload = () => pic.classList.add("loaded");
        img.src = pc.url;
      }
      img.classList.toggle("dual", !!pc.dual);
      pic.classList.remove("empty");
    } else if (store.noPicture.has(sn)) {
      pic.classList.add("empty");
    }
  }

  return { el, update, picture };
}

// ---- the on/off switch ----------------------------------------------------------------------------------

/**
 * A card's on/off switch over the picture's top-right corner: a small capsule whose knob (with a power glyph) slides
 * right and turns the track flat white when the camera is on. One click switches it either way. While it's under way
 * the knob sits at the new side with a spinner; a failure snaps back and says so in a pill beside it.
 */
function powerSwitch(sn) {
  const pill = h("button.pw-pill", { type: "button", tabindex: "-1" });
  const knob = h("span.pw-knob");
  const sw = h("button.pw-switch", { type: "button", role: "switch" }, h("span.pw-track", knob));
  const el = h("div.pw", pill, sw);
  let confirming = false;
  let failed = false;
  let confirmTimer = 0;
  let failTimer = 0;
  let lastOn = null;
  let name = "";

  const setPill = () => {
    const show = (confirming || failed) && !store.powerPending.has(sn);
    if (show) {
      // What the pill says stays as it was while it fades out.
      pill.classList.toggle("ask", confirming);
      pill.innerHTML = confirming ? `${icon("power")}<span>Turn off</span>` : "<span>Couldn't switch</span>";
      pill.tabIndex = confirming ? 0 : -1;
      pill.setAttribute("aria-label", confirming ? `Turn off ${name}` : "Couldn't switch");
    }
    pill.classList.toggle("show", show);
  };

  const send = async (target) => {
    confirming = false;
    failed = false;
    clearTimeout(confirmTimer);
    setPill();
    try {
      await setPower(sn, target);
      navigator.vibrate?.(15);
    } catch (e) {
      failed = true;
      setPill();
      clearTimeout(failTimer);
      failTimer = setTimeout(() => {
        failed = false;
        setPill();
      }, 3000);
      console.warn("[eufyx] power", e);
    }
  };

  sw.addEventListener("click", (e) => {
    e.stopPropagation();
    if (store.powerPending.has(sn)) return;
    const d = store.bySn.get(sn);
    const on = camState(d) === "on";
    // One click either way (no "Turn off" question).
    send(!on);
  });
  pill.addEventListener("click", (e) => {
    e.stopPropagation();
    if (confirming) send(false);
  });

  function update(d) {
    name = d.name;
    const state = camState(d);
    el.hidden = !canSwitchPower(d) || state === "offline";
    const on = state === "on";
    // The camera changed under us (a refresh, the eufy app): a question about the old state no longer applies.
    if (lastOn !== null && lastOn !== on) {
      confirming = false;
      clearTimeout(confirmTimer);
    }
    lastOn = on;
    const pending = store.powerPending.get(sn);
    const busy = pending !== undefined;
    const shown = busy ? pending : on;
    sw.classList.toggle("on", shown);
    sw.classList.toggle("busy", busy);
    sw.disabled = busy;
    sw.setAttribute("aria-checked", String(on));
    sw.setAttribute("aria-label", `${d.name} power`);
    sw.title = busy ? (shown ? "Switching on…" : "Switching off…") : on ? "On: click to switch off" : "Off: click to switch on";
    knob.replaceChildren(busy ? spinner("xs") : ic("power"));
    setPill();
  }
  return { el, update };
}

// ---- the motion-detection switch --------------------------------------------------------------------------

/**
 * A card's motion-detection switch beside its name: a walking figure, struck through (amber while the camera is on)
 * when detection is off. One click turns it off or back on, leaving the camera on; a spinner while the HomeBase
 * answers, the new state shown at once and put back (with a note) if it refuses. Hidden until the camera's setting is
 * known, and on cameras without one here.
 */
function motionButton(sn) {
  const el = h("button.mdet", { type: "button", hidden: true });
  el.addEventListener("click", async (e) => {
    e.stopPropagation();
    if (store.motionPending.has(sn)) return;
    const d = store.bySn.get(sn);
    if (typeof d?.motion !== "boolean") return;
    const target = !d.motion;
    try {
      await setMotion(sn, target);
      navigator.vibrate?.(15);
    } catch (err) {
      toast(`Couldn't turn motion detection ${target ? "on" : "off"}: ${err.message}`);
    }
  });

  function update(d, camOn) {
    const pending = store.motionPending.get(sn);
    const busy = pending !== undefined;
    const det = busy ? pending : d.motion;
    el.hidden = typeof det !== "boolean";
    if (el.hidden) return;
    el.disabled = busy;
    el.classList.toggle("off", !det);
    el.classList.toggle("warn", !det && camOn);
    el.setAttribute("aria-pressed", String(det));
    el.setAttribute("aria-label", `${d.name}: motion detection ${det ? "on" : "off"}`);
    el.title = busy
      ? (det ? "Turning motion detection on…" : "Turning motion detection off…")
      : det ? "Motion detection on: click to turn it off" : "Motion detection off: click to turn it on";
    el.replaceChildren(busy ? spinner("xs") : ic(det ? "walk" : "walkOff"));
  }
  return { el, update };
}

// ---- other devices ----------------------------------------------------------------------------------------

function deviceTile(sn) {
  const iconBox = h("span.dev-ic");
  const name = h("span.dev-name");
  const sub = h("span.dev-sub");
  const chev = h("span.dev-chev", { html: icon("right"), hidden: true });
  const el = h("div.dev-tile", { role: "listitem", dataset: { sn } }, iconBox, h("span.dev-text", name, sub), chev);
  let clickable = false;
  let iconKey = null;
  el.addEventListener("click", () => clickable && go(`/homebase/${encodeURIComponent(sn)}`));
  el.addEventListener("keydown", (e) => {
    if (clickable && (e.key === "Enter" || e.key === " ")) {
      e.preventDefault();
      go(`/homebase/${encodeURIComponent(sn)}`);
    }
  });
  function update() {
    const d = store.bySn.get(sn);
    if (!d) return;
    const base = isHomeBase(d);
    const lock = isLock(d);
    clickable = base;
    el.classList.toggle("clickable", base);
    el.tabIndex = base ? 0 : -1;
    el.setAttribute("role", base ? "link" : "listitem");
    chev.hidden = !base;
    // eufy's product picture when there's one for the model, else the generic icon (redrawn only when that changes).
    const pic = devicePic(d.model);
    const key = pic ?? (lock ? "lock" : "base");
    if (key !== iconKey) {
      iconKey = key;
      iconBox.classList.toggle("pic", !!pic);
      iconBox.replaceChildren();
      if (pic) iconBox.append(h("img.dev-pic", { src: pic, alt: "", draggable: false }));
      else iconBox.innerHTML = icon(key);
    }
    name.textContent = d.name;
    const p = d.properties ?? {};
    const kind = lock ? "Smart lock" : base ? "HomeBase" : d.deviceClass;
    const bits = [kind, d.model];
    if (typeof p.battery === "number") bits.push(`${p.battery}%`);
    if (base && p.hubStatus === false) bits.push("offline");
    sub.textContent = d.error ? `error: ${d.error}` : bits.filter(Boolean).join(" · ");
  }
  return { el, update };
}

// ---- dragging to rearrange --------------------------------------------------------------------------------

/**
 * Rearrange `selector` items inside `container` by dragging: with a mouse, press and move; on a touch screen, press
 * and hold, then move. The others make room with a short glide; the held one settles into its slot when let go.
 */
function sortable(container, selector, onDrop) {
  let drag = null;
  let suppressClick = false;

  container.addEventListener("touchmove", (e) => drag?.active && e.preventDefault(), { passive: false });
  container.addEventListener("click", (e) => {
    if (suppressClick) {
      e.stopPropagation();
      e.preventDefault();
      suppressClick = false;
    }
  }, true);
  container.addEventListener("dragstart", (e) => e.preventDefault());

  container.addEventListener("pointerdown", (e) => {
    const item = e.target.closest(selector);
    if (!item || e.button > 0 || e.target.closest(".pw, input, select, textarea")) return;
    if (item.classList.contains("skeleton")) return;
    const r = item.getBoundingClientRect();
    drag = { item, id: e.pointerId, x0: e.clientX, y0: e.clientY, gx: e.clientX - r.left, gy: e.clientY - r.top, active: false, touch: e.pointerType !== "mouse" };
    if (drag.touch) {
      drag.timer = setTimeout(() => {
        if (drag && !drag.moved) begin(e.clientX, e.clientY);
      }, 420);
    }
  });

  const begin = (x, y) => {
    drag.active = true;
    drag.item.classList.add("dragging");
    container.classList.add("sorting");
    try {
      drag.item.setPointerCapture(drag.id);
    } catch {}
    navigator.vibrate?.(20);
    follow(x, y);
  };

  const slotRect = (item) => {
    const r = item.getBoundingClientRect();
    const m = new DOMMatrixReadOnly(getComputedStyle(item).transform);
    return { left: r.left - m.m41, top: r.top - m.m42, width: r.width, height: r.height };
  };

  const follow = (x, y) => {
    const it = drag.item;
    const s = slotRect(it);
    it.style.transform = `translate(${x - drag.gx - s.left}px, ${y - drag.gy - s.top}px) scale(1.03)`;
    const cx = x - drag.gx + s.width / 2;
    const cy = y - drag.gy + s.height / 2;
    const siblings = [...container.querySelectorAll(selector)].filter((n) => n !== it && !n.classList.contains("skeleton"));
    // Against each card's resting slot (not where its glide has it right now: a card gliding under the pointer was
    // being swapped straight back, over and over), well inside it, and not the card it just swapped with until the
    // pointer has left that one.
    const over = siblings.find((n) => {
      const b = slotRect(n);
      const ix = b.width * 0.2, iy = b.height * 0.2;
      return cx >= b.left + ix && cx <= b.left + b.width - ix && cy >= b.top + iy && cy <= b.top + b.height - iy;
    });
    if (drag.last && drag.last !== over) {
      const b = slotRect(drag.last);
      const inside = cx >= b.left && cx <= b.left + b.width && cy >= b.top && cy <= b.top + b.height;
      if (!inside) drag.last = null;
    }
    if (!over || over === drag.last) return;
    drag.last = over;
    // FLIP: note where everyone is, move the held one in the DOM, then glide the others from their old places.
    const before = new Map(siblings.map((n) => [n, n.getBoundingClientRect()]));
    const all = [...container.querySelectorAll(selector)];
    if (all.indexOf(it) < all.indexOf(over)) over.after(it);
    else over.before(it);
    for (const [n, b] of before) {
      const a = n.getBoundingClientRect();
      const dx = b.left - a.left;
      const dy = b.top - a.top;
      if (!dx && !dy) continue;
      n.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: "none" }], { duration: 200, easing: "cubic-bezier(.2,.8,.2,1)" });
    }
    const s2 = slotRect(it);
    it.style.transform = `translate(${x - drag.gx - s2.left}px, ${y - drag.gy - s2.top}px) scale(1.03)`;
  };

  container.addEventListener("pointermove", (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    const far = Math.hypot(e.clientX - drag.x0, e.clientY - drag.y0) > 6;
    if (!drag.active) {
      if (!far) return;
      if (drag.touch) {
        // Moved before the hold: it's a scroll, not a drag.
        clearTimeout(drag.timer);
        drag = null;
        return;
      }
      begin(e.clientX, e.clientY);
    }
    drag.moved = true;
    follow(e.clientX, e.clientY);
  });

  const end = (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    clearTimeout(drag.timer);
    const d = drag;
    drag = null;
    if (!d.active) return;
    suppressClick = true;
    setTimeout(() => (suppressClick = false), 50);
    const it = d.item;
    container.classList.remove("sorting");
    const from = it.style.transform;
    it.style.transform = "";
    it.classList.remove("dragging");
    it.animate([{ transform: from }, { transform: "none" }], { duration: 220, easing: "cubic-bezier(.2,.8,.2,1)" });
    onDrop([...container.querySelectorAll(selector)].map((n) => n.dataset.sn).filter(Boolean));
  };
  container.addEventListener("pointerup", end);
  container.addEventListener("pointercancel", end);
}

