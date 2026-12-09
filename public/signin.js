// eufyX web — signing in to eufy (email, password, country; then a captcha or a verification code if eufy asks).

import { h, icon, api, prefs, spinner, brandMark, wordmark } from "./util.js";

const CODES = "AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BV BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY HK HM HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TC TD TF TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM US UY UZ VA VC VE VG VI VN VU WF WS YE YT ZA ZM ZW".split(" ");

/** Other names people type for a country (lower case, accents removed). */
const ALIASES = {
  GB: ["uk", "united kingdom", "great britain", "britain", "england", "scotland", "wales", "northern ireland"],
  US: ["usa", "america", "united states of america"],
  AE: ["uae", "emirates", "dubai"],
  KR: ["korea", "south korea"],
  NL: ["holland"],
  CZ: ["czech republic"],
  TR: ["turkey"],
  RU: ["russia"],
  VN: ["vietnam"],
  TW: ["taiwan"],
  HK: ["hong kong"],
  CH: ["swiss"],
};

const fold = (s) => s.normalize("NFD").replace(/\p{Mn}+/gu, "").toLowerCase();
/** Flags come from a sprite (img/flags.png, rendered from flag-icons, MIT): Windows' emoji font has no flags, so
 * flag emoji show there as two letters. 16 per row; each cell 26×20 at display size, the 24×18 flag at (1, 1). */
const FLAGS = "AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BV BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY HK HM HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TC TD TF TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM US UY UZ VA VC VE VG VI VN VU WF WS XK YE YT ZA ZM ZW".split(" ");
function flagEl(cc) {
  const el = h("span.flag");
  const i = FLAGS.indexOf(cc);
  if (i < 0) el.classList.add("none");
  else el.style.backgroundPosition = `-${(i % 16) * 26 + 1}px -${Math.floor(i / 16) * 20 + 1}px`;
  return el;
}

let countryList = null;
function countries() {
  if (countryList) return countryList;
  let names;
  let english;
  try {
    names = new Intl.DisplayNames([navigator.language, "en"], { type: "region" });
    english = new Intl.DisplayNames(["en"], { type: "region" });
  } catch {
    names = english = { of: (c) => c };
  }
  countryList = CODES.map((code) => ({ code, name: names.of(code) ?? code, en: english.of(code) ?? code })).sort((a, b) => a.name.localeCompare(b.name, navigator.language, { sensitivity: "base" }));
  return countryList;
}

/** Countries matching `q`, best first: the code or an alias, names starting with it, a word starting with it, containing it. */
function search(q) {
  q = fold(q.trim());
  if (!q) return countries();
  const ranked = [];
  for (const c of countries()) {
    const names = [fold(c.name), fold(c.en), ...(ALIASES[c.code] ?? [])];
    let rank = -1;
    if (c.code.toLowerCase() === q || (ALIASES[c.code] ?? []).includes(q)) rank = 0;
    else if (names.some((n) => n.startsWith(q))) rank = 1;
    else if (names.some((n) => n.split(/[\s\-(,]/).some((w) => w.startsWith(q)))) rank = 2;
    else if (names.some((n) => n.includes(q))) rank = 3;
    if (rank >= 0) ranked.push([rank, c]);
  }
  return ranked.sort((a, b) => a[0] - b[0]).map(([, c]) => c);
}

/**
 * The first guess at the user's country, with where it came from: the last one used, else the browser's language
 * region, else the US. The sign-in view then asks the server for this connection's country, which beats the language.
 */
function detectCountry() {
  const last = prefs.get("country", null);
  if (last && CODES.includes(last)) return { code: last, source: "Last used" };
  for (const tag of navigator.languages ?? [navigator.language]) {
    try {
      const loc = new Intl.Locale(tag);
      if (loc.region && CODES.includes(loc.region)) return { code: loc.region, source: "Detected" };
    } catch {}
  }
  try {
    const r = new Intl.Locale(navigator.language).maximize().region;
    if (r && CODES.includes(r)) return { code: r, source: "Detected" };
  } catch {}
  return { code: "US", source: null };
}

/** A searchable country picker (a button that opens a list with a search box). */
function countryPicker(initial, initialSource = null) {
  let value = initial;
  let touched = false; // picked by hand: no guess replaces it
  const label = h("span.cp-name");
  const flagSlot = h("span.cp-flag");
  const source = h("span.cp-src", { hidden: !initialSource }, initialSource ?? "");
  const btn = h("button.cp-btn.text-input", { type: "button", "aria-haspopup": "listbox", "aria-expanded": "false" }, flagSlot, label, source, h("span.cp-chev", { html: icon("down") }));
  const input = h("input.text-input.cp-search", { type: "search", placeholder: "Search by name or code", "aria-label": "Search countries", autocomplete: "off" });
  const list = h("div.cp-list", { role: "listbox", tabindex: "-1" });
  const pop = h("div.cp-pop", { hidden: true }, input, list);
  const el = h("div.cp", btn, pop);
  let shown = [];
  let active = 0;

  const sync = () => {
    const c = countries().find((x) => x.code === value);
    flagSlot.replaceChildren(flagEl(value));
    label.textContent = c ? c.name : value;
  };
  const renderList = () => {
    shown = search(input.value).slice(0, 300);
    active = Math.max(0, shown.findIndex((c) => c.code === value));
    if (input.value) active = 0;
    list.replaceChildren(...shown.map((c, i) => h("div.cp-opt", { role: "option", id: `cp-${c.code}`, class: `${i === active ? "active" : ""} ${c.code === value ? "sel" : ""}`, "aria-selected": String(c.code === value), dataset: { i } }, h("span.cp-flag", flagEl(c.code)), h("span", c.name), h("span.cp-code", c.code))));
    if (!shown.length) list.append(h("div.cp-none", "No country matches"));
    list.querySelector(".active")?.scrollIntoView({ block: "nearest" });
  };
  const open = () => {
    pop.hidden = false;
    btn.setAttribute("aria-expanded", "true");
    input.value = "";
    renderList();
    input.focus();
    setTimeout(() => document.addEventListener("pointerdown", away), 0);
  };
  const close = (focus = true) => {
    pop.hidden = true;
    btn.setAttribute("aria-expanded", "false");
    document.removeEventListener("pointerdown", away);
    if (focus) btn.focus();
  };
  const away = (e) => !el.contains(e.target) && close(false);
  const pick = (c) => {
    value = c.code;
    touched = true;
    source.hidden = true;
    sync();
    close();
  };
  const move = (d) => {
    if (!shown.length) return;
    active = Math.min(shown.length - 1, Math.max(0, active + d));
    for (const o of list.querySelectorAll(".cp-opt")) o.classList.toggle("active", Number(o.dataset.i) === active);
    list.querySelector(".active")?.scrollIntoView({ block: "nearest" });
  };
  btn.addEventListener("click", () => (pop.hidden ? open() : close()));
  input.addEventListener("input", renderList);
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") move(1);
    else if (e.key === "ArrowUp") move(-1);
    else if (e.key === "Enter") shown[active] && pick(shown[active]);
    else if (e.key === "Escape") close();
    else return;
    e.preventDefault();
  });
  list.addEventListener("click", (e) => {
    const o = e.target.closest(".cp-opt");
    if (o) pick(shown[Number(o.dataset.i)]);
  });
  sync();
  return {
    el,
    get value() {
      return value;
    },
    /** A better guess arrived (ignored once the user has picked one). */
    guess(code, from) {
      if (touched || !CODES.includes(code)) return;
      value = code;
      source.textContent = from;
      source.hidden = false;
      sync();
    },
  };
}

export function signInView() {
  const msg = h("p.auth-msg", { role: "alert" });
  const email = h("input.text-input", { type: "email", name: "email", autocomplete: "username", required: true, placeholder: "you@example.com" });
  const password = h("input.text-input", { type: "password", name: "password", autocomplete: "current-password", required: true });
  const eye = h("button.eye", { type: "button", "aria-label": "Show password", title: "Show password", html: icon("eye") });
  eye.addEventListener("click", () => {
    const show = password.type === "password";
    password.type = show ? "text" : "password";
    eye.innerHTML = icon(show ? "eyeOff" : "eye");
    eye.title = eye.ariaLabel = show ? "Hide password" : "Show password";
  });
  const first = detectCountry();
  const country = countryPicker(first.code, first.source);
  if (first.source !== "Last used") {
    api("/api/geo").then(({ country: c }) => c && country.guess(c, "Detected")).catch(() => {});
  }
  const submit = h("button.btn.primary.wide", { type: "submit" }, "Sign in");
  const loginForm = h("form.auth-form",
    h("label.field", h("span", "Email"), email),
    h("label.field", h("span", "Password"), h("span.pw-wrap", password, eye)),
    h("div.field", h("span", "Country / Region"), country.el),
    submit,
  );

  const capImg = h("img.captcha-img", { alt: "Captcha" });
  const capRetry = h("p.auth-warn", { hidden: true }, "That answer was wrong. Try the new picture.");
  const capAnswer = h("input.text-input", { name: "answer", autocomplete: "off", required: true, spellcheck: "false" });
  const capSubmit = h("button.btn.primary.wide", { type: "submit" }, "Continue");
  const captchaForm = h("form.auth-form", { hidden: true },
    h("p.auth-lead", "eufy wants to check you're not a robot. Type the characters in the picture."),
    capRetry,
    capImg,
    h("label.field", h("span", "Characters"), capAnswer),
    capSubmit,
    h("button.link-btn", { type: "button", onclick: () => restart() }, "Start over"),
  );

  const tfaMethod = h("span");
  const tfaCode = h("input.text-input.code-input", { name: "code", inputmode: "numeric", autocomplete: "one-time-code", required: true, maxlength: "8" });
  const tfaSubmit = h("button.btn.primary.wide", { type: "submit" }, "Verify");
  const tfaForm = h("form.auth-form", { hidden: true },
    h("p.auth-lead", "eufy sent a verification code ", tfaMethod, ". Enter it to finish signing in."),
    h("label.field", h("span", "Verification code"), tfaCode),
    tfaSubmit,
    h("button.link-btn", { type: "button", onclick: () => restart() }, "Start over"),
  );

  const card = h("div.auth-card",
    h("div.auth-brand", brandMark(), wordmark()),
    h("h1.auth-title", "Sign in to eufy"),
    h("p.auth-sub", "Use your eufy Security account. It goes only to your eufyX server, which keeps the session; nothing is stored in this browser."),
    loginForm, captchaForm, tfaForm, msg,
  );
  const el = h("div.auth", { hidden: true }, card);

  let onAuth = () => {};
  async function step(form, btn, path, body) {
    const label = btn.textContent;
    btn.disabled = true;
    btn.replaceChildren(spinner("sm"), h("span", label));
    msg.textContent = "";
    try {
      onAuth(await api(path, body));
    } catch (e) {
      msg.textContent = e.message;
    } finally {
      btn.disabled = false;
      btn.textContent = label;
    }
  }
  async function restart() {
    try {
      onAuth(await api("/api/auth/logout", {}));
    } catch (e) {
      msg.textContent = e.message;
    }
  }
  loginForm.addEventListener("submit", (e) => {
    e.preventDefault();
    prefs.set("country", country.value);
    step(loginForm, submit, "/api/auth/login", { email: email.value.trim(), password: password.value, country: country.value });
  });
  captchaForm.addEventListener("submit", (e) => {
    e.preventDefault();
    step(captchaForm, capSubmit, "/api/auth/captcha", { answer: capAnswer.value });
  });
  tfaForm.addEventListener("submit", (e) => {
    e.preventDefault();
    step(tfaForm, tfaSubmit, "/api/auth/2fa", { code: tfaCode.value });
  });

  return {
    el,
    setHandler(fn) {
      onAuth = fn;
    },
    render(auth) {
      const s = auth.status;
      loginForm.hidden = !["logged-out", "error", "logging-in"].includes(s);
      captchaForm.hidden = s !== "captcha";
      tfaForm.hidden = s !== "2fa";
      msg.textContent = auth.error ?? (s === "logging-in" ? "Signing in…" : "");
      if (auth.email && !email.value) email.value = auth.email;
      if (s === "captcha") {
        capImg.src = auth.image;
        capRetry.hidden = !auth.retry;
        capAnswer.value = "";
        setTimeout(() => capAnswer.focus(), 0);
      }
      if (s === "2fa") {
        tfaMethod.textContent = auth.method ? `by ${auth.method}` : "";
        tfaCode.value = "";
        setTimeout(() => tfaCode.focus(), 0);
      }
      if (!loginForm.hidden && !email.value) setTimeout(() => email.focus(), 0);
    },
  };
}
