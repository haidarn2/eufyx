// eufyX web — the Events page: every camera's events, newest first, as one feed across days (like the eufy app's
// Events tab). It starts at the picked day (today by default) and older days load one at a time as the list nears
// its end. The date selector shows the day at the top of the list while scrolling; picking a day jumps to it.
// Filter by camera and by what was detected; click an event to play it.

import { h, icon, api, enc, compactDay, todayIso, shiftDay, dayLabel, dayTitle, shortDate, hourLabel, plural, EVENT_TYPES, EVENT_LABEL, typesOf, spinner } from "./util.js";
import { store, subscribe, cameras } from "./state.js";
import { eventRow } from "./player.js";
import { go } from "./router.js";

const MAX_DAYS = 30; // days in one feed before it asks to continue

export function eventsPage() {
  const feed = h("div.feed", { role: "list", "aria-label": "Events" });
  const sentinel = h("div.feed-sentinel");
  const dayBtn = h("button.day-btn", { type: "button", title: "Pick a day" });
  const dateInput = h("input.hidden-date", { type: "date", tabindex: "-1", "aria-hidden": "true" });
  const prevBtn = h("button.icon-btn", { type: "button", title: "Previous day", "aria-label": "Previous day", html: icon("left") });
  const nextBtn = h("button.icon-btn", { type: "button", title: "Next day", "aria-label": "Next day", html: icon("right") });
  const dayCount = h("span.day-count");
  const camSelect = h("select.chip-select", { "aria-label": "Camera" });
  const typeChips = h("div.chips", { role: "group", "aria-label": "What was detected" });
  const refreshBtn = h("button.icon-btn", { type: "button", title: "Refresh", "aria-label": "Refresh", html: icon("refresh") });
  const note = h("div.feed-toast", { hidden: true });
  const toolbar = h(
    "div.events-bar",
    h("div.daynav-row", h("div.daynav", prevBtn, h("span.daywrap", dayBtn, dateInput), nextBtn), h("span.grow"), dayCount),
    h("div.filter-row", h("label.chip.chip-cam", { html: icon("camera") }, camSelect, h("span.chev", { html: icon("down") })), typeChips),
  );
  const el = h("div.page-inner.events", h("div.page-head", h("h1.page-title", "Events"), refreshBtn), toolbar, feed, sentinel, note);

  const st = {
    start: todayIso(),
    days: [], // [{day, events: [...]|null, error, loading}]
    camera: null,
    type: null,
    resumeAt: 0,
    generation: 0,
  };
  let scroller = null;
  let topDay = st.start;
  let pendingDay = null;
  let visible = false;

  // ---- data ------------------------------------------------------------------------------------------

  async function loadDay(i, { quiet = false } = {}) {
    const d = st.days[i];
    if (!d || d.loading) return;
    const gen = st.generation;
    d.loading = true;
    if (!quiet) render();
    try {
      const r = await api(`/api/activity?date=${compactDay(d.day)}`);
      if (gen !== st.generation) return;
      // A quiet refresh that found nothing new leaves the rows (and their pictures) alone.
      const same = quiet && !d.error && d.events && sameEvents(d.events, r.events);
      d.events = r.events;
      d.error = null;
      if (same) return;
    } catch (e) {
      if (gen !== st.generation) return;
      if (quiet && d.events) return; // keep what's shown; the next refresh tries again
      d.error = e.message;
    } finally {
      d.loading = false;
    }
    render();
    maybeMore();
  }

  function startFeed(day) {
    st.generation++;
    st.start = day > todayIso() ? todayIso() : day;
    st.followToday = st.start === todayIso(); // a feed opened on today moves on to the new day after midnight
    st.days = [{ day: st.start, events: null, error: null, loading: false }];
    st.resumeAt = 0;
    st.jumping = false;
    st.ended = null;
    topDay = st.start;
    pendingDay = null;
    if (scroller) scroller.scrollTop = 0;
    render();
    loadDay(0);
  }

  /** Days at the end of the list with nothing to show (with the filters on). */
  function emptyTail() {
    let n = 0;
    for (let i = st.days.length - 1; i >= 0; i--) {
      const d = st.days[i];
      if (d.events == null || filtered(d.events).length) break;
      n++;
    }
    return n;
  }

  function loadOlder() {
    const last = st.days.at(-1);
    if (!last || last.loading || last.events == null || st.days.some((d) => d.loading) || st.jumping || st.ended) return;
    if (st.days.length >= MAX_DAYS) return;
    // A quiet stretch: ask the server for the newest earlier day that has something and go straight there (as the
    // eufy app does), rather than reading the stretch a day at a time.
    if (emptyTail() >= 2) return jumpBack();
    st.days.push({ day: shiftDay(last.day, -1), events: null, error: null, loading: false });
    loadDay(st.days.length - 1);
  }

  async function jumpBack() {
    const last = st.days.at(-1);
    const gen = st.generation;
    st.jumping = true;
    render();
    try {
      const q = new URLSearchParams({ before: last.day });
      if (st.camera) q.set("sn", st.camera);
      if (st.type) q.set("type", st.type);
      const r = await api(`/api/activity/last-day?${q}`);
      if (gen !== st.generation) return;
      st.jumping = false;
      if (r.day && r.day < last.day) {
        st.days.push({ day: r.day, events: null, error: null, loading: false });
        loadDay(st.days.length - 1);
        return;
      }
      st.ended = { before: last.day };
    } catch (e) {
      if (gen !== st.generation) return;
      st.jumping = false;
      st.ended = { before: last.day, error: e.message };
    }
    render();
  }

  // ---- building the rows -------------------------------------------------------------------------------

  const filtered = (list) =>
    st.camera || st.type ? list.filter((e) => (!st.camera || e.sn === st.camera) && (!st.type || typesOf(e).includes(st.type))) : list;

  let paused = false;
  function render() {
    const names = new Map(store.devices.map((d) => [d.sn, d.name]));
    const kids = [];
    let emptyRun = 0;
    let emptyNewest = null;
    st.days.forEach((d, i) => {
      const shown = d.events ? filtered(d.events) : null;
      // A day with nothing (to show) isn't listed at all; a long run of them ends in the "look further back" note.
      if (shown && !shown.length && !d.error) {
        if (i >= st.resumeAt) {
          if (!emptyRun) emptyNewest = d.day;
          emptyRun++;
        }
        return;
      }
      const sec = h("section.feed-day", { dataset: { day: d.day } });
      sec.append(h("div.feed-day-head", h("h2", dayLabel(d.day)), shown ? h("span", shown.length ? plural(shown.length, "event") : "No events") : null));
      if (!shown && d.error) {
        sec.append(feedNote(`Couldn't load ${lower(dayLabel(d.day))}: ${d.error}`, "Retry", () => loadDay(i)));
      } else if (!shown) {
        sec.append(h("div.feed-loading", spinner()));
      } else {
        let lastHour = -1;
        for (const e of shown) {
          const hr = Math.floor(e.startSec / 3600);
          if (hr !== lastHour) {
            lastHour = hr;
            sec.append(h("div.feed-hour", hourLabel(hr)));
          }
          sec.append(eventRow(e, names.get(e.sn) ?? e.sn, () => go(`/player/${enc(e.sn)}?event=${enc(e.id)}&day=${d.day}`), { rich: true }));
        }
        if (shown.length) emptyRun = 0;
        else if (i >= st.resumeAt) {
          if (!emptyRun) emptyNewest = d.day;
          emptyRun++;
        }
      }
      kids.push(sec);
    });
    const last = st.days.at(-1);
    paused = !!st.ended;
    if (st.jumping) kids.push(h("div.feed-loading", h("span.feed-looking", spinner(), "Looking for earlier events…")));
    if (st.ended) {
      const what = st.camera || st.type ? "matching events" : "events";
      const before = st.ended.before;
      kids.push(st.ended.error
        ? feedNote(`Couldn't look further back: ${st.ended.error}`, "Retry", () => {
          st.ended = null;
          jumpBack();
        })
        : feedNote(`No earlier ${what} found before ${shortDate(before)}.`, "Keep looking", () => {
          // (The server looks back about six weeks when the camera has been active since; carry on before that.)
          st.ended = null;
          st.days.push({ day: shiftDay(before, -46), events: null, error: null, loading: false });
          loadDay(st.days.length - 1);
        }));
    }
    if (st.days.length >= MAX_DAYS && last?.events) {
      const nextStart = shiftDay(last.day, -1);
      kids.push(feedNote(`Showing ${MAX_DAYS} days, back to ${shortDate(last.day)}.`, `Continue from ${shortDate(nextStart)}`, () => startFeed(nextStart)));
    }
    const keep = scroller?.scrollTop ?? 0;
    feed.replaceChildren(...kids);
    if (scroller) scroller.scrollTop = keep;
    if (pendingDay) {
      const target = feed.querySelector(`[data-day="${pendingDay}"]`);
      if (target) {
        scrollToDay(pendingDay);
        pendingDay = null;
      }
    }
    syncTop();
  }

  function feedNote(text, action, onAction) {
    return h("div.feed-note", h("p", text), h("button.link-btn", { type: "button", onclick: onAction }, action));
  }


  // ---- the day on top ---------------------------------------------------------------------------------

  function syncTop() {
    if (!scroller) return;
    const barBottom = toolbar.getBoundingClientRect().bottom;
    let day = feed.querySelector(".feed-day")?.dataset.day ?? st.days[0]?.day ?? st.start;
    for (const sec of feed.querySelectorAll(".feed-day")) {
      if (sec.getBoundingClientRect().top <= barBottom + 12) day = sec.dataset.day;
      else break;
    }
    topDay = day;
    dayBtn.innerHTML = `${icon("calendar")}<span>${dayTitle(day)}</span>`;
    nextBtn.disabled = day >= todayIso();
    const d = st.days.find((x) => x.day === day);
    const n = d?.events ? filtered(d.events).length : null;
    dayCount.textContent = n == null ? "" : plural(n, "event");
  }

  function scrollToDay(day) {
    const sec = feed.querySelector(`[data-day="${day}"]`);
    if (!sec || !scroller) return;
    const top = sec.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop - toolbar.offsetHeight - 8;
    scroller.scrollTo({ top: Math.max(0, top) });
  }

  /** Show a day: scroll to it when it's in the feed, else start the feed over from it (or load it next if it's just below the end). */
  function goTo(day) {
    if (day > todayIso()) return;
    if (feed.querySelector(`[data-day="${day}"]`)) return scrollToDay(day);
    const last = st.days.at(-1);
    if (last && day === shiftDay(last.day, -1) && last.events && !st.days.some((d) => d.loading) && st.days.length < MAX_DAYS) {
      st.resumeAt = st.days.length;
      pendingDay = day;
      loadOlder();
      return;
    }
    startFeed(day);
  }

  function maybeMore() {
    if (!scroller || paused) return;
    const r = sentinel.getBoundingClientRect();
    const sr = scroller.getBoundingClientRect();
    if (r.top < sr.bottom + 900) loadOlder();
  }

  // ---- controls -------------------------------------------------------------------------------------------

  function renderFilters() {
    const cams = cameras();
    const opts = [h("option", { value: "" }, "All cameras"), ...cams.map((d) => h("option", { value: d.sn }, d.name))];
    camSelect.replaceChildren(...opts);
    camSelect.value = st.camera ?? "";
    camSelect.closest(".chip").classList.toggle("on", !!st.camera);
    typeChips.replaceChildren(
      h("button.chip", { type: "button", class: st.type ? "" : "on", "aria-pressed": String(!st.type), onclick: () => filter(() => (st.type = null)) }, "All"),
      ...EVENT_TYPES.map((t) => h("button.chip", { type: "button", class: st.type === t ? "on" : "", "aria-pressed": String(st.type === t), onclick: () => filter(() => (st.type = st.type === t ? null : t)), html: `<span class="chip-ic t-${t}">${icon(t)}</span><span>${EVENT_LABEL[t]}</span>` })),
    );
  }

  /** Filters apply to the whole feed; the day on top stays on top. */
  function filter(change) {
    const day = topDay;
    change();
    st.resumeAt = 0;
    st.ended = null;
    renderFilters();
    pendingDay = day;
    render();
    maybeMore();
  }

  camSelect.addEventListener("change", () => filter(() => (st.camera = camSelect.value || null)));
  // ‹ / ›: the previous / next day that has events in the list (empty days aren't listed); past the loaded
  // days, the day before / after.
  const listedDays = () => [...feed.querySelectorAll(".feed-day")].map((n) => n.dataset.day); // newest first
  prevBtn.addEventListener("click", () => {
    const older = listedDays().find((d) => d < topDay);
    if (older) scrollToDay(older);
    else goTo(shiftDay(topDay, -1));
  });
  nextBtn.addEventListener("click", () => {
    const newer = listedDays().filter((d) => d > topDay).at(-1);
    if (newer) scrollToDay(newer);
    else goTo(shiftDay(topDay, 1));
  });
  dayBtn.addEventListener("click", () => {
    dateInput.max = todayIso();
    dateInput.value = topDay;
    try {
      dateInput.showPicker();
    } catch {
      dateInput.focus();
    }
  });
  dateInput.addEventListener("change", () => dateInput.value && goTo(dateInput.value));
  refreshBtn.addEventListener("click", () => startFeed(st.followToday ? todayIso() : st.start));

  /** Today's events again; a feed that was on today and is now on yesterday (midnight passed) starts on the new day. */
  function refreshToday({ atTop = true } = {}) {
    if (st.followToday && st.start !== todayIso()) {
      if (atTop) startFeed(todayIso());
    } else if (st.days[0]?.day === todayIso() && st.days[0].events) loadDay(0, { quiet: true });
  }

  // Device updates come every couple of minutes and with every push: rebuild the rows only when a name the rows
  // show changed (and only while the page is shown; show() renders anyway).
  let namesKey = "";
  subscribe((kind) => {
    if (kind !== "devices") return;
    renderFilters();
    const key = store.devices.map((d) => `${d.sn}=${d.name}`).join("|");
    if (key === namesKey) return;
    namesKey = key;
    if (visible && st.days.some((d) => d.events)) render();
  });

  // Today, while shown: new events appear as they're recorded.
  setInterval(() => {
    if (visible && !document.hidden) refreshToday({ atTop: !scroller || scroller.scrollTop < 40 });
  }, 60_000);

  renderFilters();

  return {
    el,
    title: "Events",
    mount(sc) {
      scroller = sc;
      let raf = 0;
      sc.addEventListener("scroll", () => {
        if (raf) return;
        raf = requestAnimationFrame(() => {
          raf = 0;
          syncTop();
          maybeMore();
        });
      }, { passive: true });
    },
    /** Shown (again), maybe with a camera and a day: #/events?sn=…&day=… */
    show(params) {
      visible = true;
      const sn = params.get("sn") || null;
      const day = params.get("day");
      if (sn !== null || params.has("sn")) st.camera = sn;
      else if (!st.days.length) st.camera = null;
      renderFilters();
      if (!st.days.length || (day && !feed.querySelector(`[data-day="${day}"]`))) startFeed(day || todayIso());
      else {
        render();
        if (day) scrollToDay(day);
        else refreshToday();
      }
    },
    hide() {
      visible = false;
    },
    /** A new event just came in: today's list again shortly (the HomeBase lists it once it's recorded). */
    refreshSoon() {
      clearTimeout(this.soon);
      this.soon = setTimeout(() => visible && refreshToday({ atTop: !scroller || scroller.scrollTop < 40 }), 45_000);
    },
  };
}

/** Same events, same order (ids; an event still recording changes its end, so that counts too). */
function sameEvents(a, b) {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i].id !== b[i].id || a[i].sn !== b[i].sn || a[i].end !== b[i].end) return false;
  return true;
}

const lower = (s) => (s === "Today" || s === "Yesterday" ? s.toLowerCase() : s);
