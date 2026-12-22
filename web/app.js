"use strict";
// Web interface of the CNC screen: live state (SSE) and actions (POST /api/action).

const $ = (id) => document.getElementById(id);
// A browser blocking site data throws on any storage access: the page, and its STOP, must work without it.
const store = {
  get: (k) => { try { return localStorage.getItem(k); } catch { return null; } },
  set: (k, v) => { try { localStorage.setItem(k, v); } catch {} },
};
const KIND = { idle: 1, run: 2, hold: 3, alarm: 4, moving: 5 };
// Band colour per GRBL state, as the screen's top bar (DESIGN.md: running in blue, jog, homing and check in purple).
const STATE_CLASS = { Idle: "k-idle", Run: "k-run", Hold: "k-hold", Door: "k-hold", Jog: "k-jog", Home: "k-jog", Alarm: "k-alarm", Check: "k-jog" };
let snap = null;
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
const reveal = (el, block = "nearest") => el.scrollIntoView({ behavior: reducedMotion.matches ? "auto" : "smooth", block });

function icon(name) {
  const d = ICONS[name];
  return d ? `<svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="${d}"/></svg>` : "";
}
function esc(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}
const num = (text) => parseFloat(String(text).trim().replace(",", "."));
/** As the screen's `group_thousands`: dot decimals, thousands split by a no-break space. */
const grp = (t) => String(t).replace(/^(-?)(\d+)/, (_, sign, int) => sign + int.replace(/\B(?=(\d{3})+$)/g, " "));
const pct = (v) => `${v} %`;

// --- Message line: the server's events and this page's refusals share it, as the screen's single feedback box ---
const notice = { local: "", timer: null, key: null, dismissed: null };
/** A refusal or an error of this page: shown 10 s in the message line, then the server's message comes back. */
function toast(text) {
  notice.local = text;
  clearTimeout(notice.timer);
  notice.timer = setTimeout(() => {
    notice.local = "";
    paintNotice();
  }, 10000);
  paintNotice();
}
function paintNotice() {
  const text = notice.local || snap?.message || "";
  const error = notice.local ? true : !!snap?.message_error;
  notice.key = notice.local ? `local|${notice.local}` : `${snap?.message}|${snap?.message_error}`;
  $("notice-text").textContent = text;
  $("notice").className = "notice" + (error ? " error" : "");
  $("notice").hidden = !text || notice.dismissed === notice.key;
}
$("notice-close").onclick = () => {
  if (notice.local) {
    notice.local = "";
    clearTimeout(notice.timer);
  } else notice.dismissed = notice.key;
  paintNotice();
};

/** Fetches and parses a G-code file in a worker (`gcode.js`), off the page's thread: STOP and Escape stay live.
 * Resolves to `{ ok, tp, duration }`; `duration` only when `withDuration`. A new request of the same `kind`
 * cancels the running one, which resolves `{ ok: false, aborted: true }`. */
const parseFile = (() => {
  const worker = new Worker("/gcode.js");
  const waiting = new Map();
  let next = 0;
  worker.onmessage = (e) => {
    waiting.get(e.data.id)?.(e.data);
    waiting.delete(e.data.id);
  };
  return (url, { kind, start, withDuration, kin } = {}) =>
    new Promise((resolve) => {
      const id = ++next;
      waiting.set(id, resolve);
      worker.postMessage({ id, kind, url, start, withDuration, kin });
    });
})();

/** Sends an action; the screen (UI thread) decides. Returns true if accepted. */
// When the last action left: its move shows in the state 100 to 400 ms later (report, tick, SSE, Wi-Fi).
let lastAct = 0;
async function act(action) {
  lastAct = performance.now();
  try {
    const r = await fetch("/api/action", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(action) });
    const j = await r.json().catch(() => ({}));
    if (!r.ok) toast(j.error || `Erreur ${r.status}`);
    return r.ok;
  } catch (e) {
    toast("Écran injoignable");
    return false;
  }
}

/** Fires on the press, as on the screen: a finger that slides into a scroll still sends it. Keyboard clicks too. */
function onPress(el, fn) {
  el.addEventListener("pointerdown", (e) => e.button === 0 && !el.disabled && fn(e));
  el.addEventListener("click", (e) => e.detail === 0 && !el.disabled && fn(e));
}
// Wired before anything else can throw; `setupHeader` adds its greying later.
onPress($("stop"), () => act({ action: "stop" }));
// A file dropped outside the drop zone would make the browser open it in place of the page, STOP included.
for (const type of ["dragover", "drop"]) document.addEventListener(type, (e) => e.preventDefault());

// Same rules as `actions::check` to grey out buttons; the server stays the judge.
const can = {
  manual: (s) => s.connected && (!s.job_running || s.job_suspended),
  idle: (s) => s.state_kind === KIND.idle,
  move: (s) => can.manual(s) && (s.state_kind === KIND.idle || s.state_kind === KIND.moving),
  cmd: (s) => can.manual(s) && can.idle(s),
  pause: (s) => s.connected,
  start: (s) => s.job_loaded && s.connected && (can.idle(s) || s.check_mode) && !s.job_running && !s.job_warning,
  resumeAt: (s) => s.job_loaded && s.connected && can.idle(s) && !s.job_running && !s.check_mode && !s.job_warning,
  toolChange: (s) => s.job_suspended && can.idle(s),
};
/** Why a guarded control is greyed out, shown as its tooltip. */
function whyDisabled(s) {
  if (!s.connected) return "Machine non connectée : choisis le port dans Connexion, puis Connecter";
  if (s.job_running && !s.job_suspended) return "Usinage en cours : attends la fin ou mets en Pause";
  if (s.state_kind === KIND.alarm) return "Alarme : appuie sur Déverrouiller ($X) en haut d'abord";
  if (s.state_kind !== KIND.idle) return `Machine occupée (${s.state_label}) : attends qu'elle soit au repos`;
  if (!s.job_loaded) return "Aucun programme chargé : choisis un fichier dans Fichiers";
  if (s.job_warning) return "Contrôle de course : voir l'avertissement au-dessus de la vue";
  return "Indisponible pour le moment";
}
function applyRule(el, ok, s) {
  el.disabled = !ok;
  if (el.dataset.tip === undefined) el.dataset.tip = el.title || "";
  el.title = ok ? el.dataset.tip : whyDisabled(s);
}
// Buttons whose state depends on the machine: [element, rule].
const guarded = [];
function guard(el, rule) {
  guarded.push([el, rule]);
  return el;
}
function setLabel(b, label) {
  b.innerHTML = icon(b.dataset.icon || "") + esc(label);
}
/** `action`: an action, or a function returning one (null: nothing to send, e.g. a refused confirmation). */
function button(label, action, rule, cls = "", iconName = "") {
  const b = document.createElement("button");
  if (iconName) b.dataset.icon = iconName;
  setLabel(b, label);
  if (cls) b.className = cls;
  if (action)
    b.onclick = () => {
      const a = typeof action === "function" ? action() : action;
      if (a) act(a);
    };
  return rule ? guard(b, rule) : b;
}
// The 4040-PRO MAX router has its own power switch: the screen cannot turn it back on after a tool change.
const ROUTER_ON = "La défonceuse a son propre interrupteur : rallume-la avant de reprendre l'usinage.";

/** Dialog in place of prompt() / confirm(), under the header so STOP stays reachable. Resolves the typed text
 * (`value` given), true (a confirmation), or null when cancelled. `enter: false`: Enter does not validate (a
 * resume moves the machine, the screen asks for two presses). */
function ask({ title, text = "", value = null, numeric = true, ok = "Valider", danger = false, enter = true }) {
  const d = $("dialog");
  if (d.open) d.close();
  $("dialog-title").textContent = title;
  $("dialog-text").textContent = text;
  $("dialog-text").hidden = !text;
  const input = $("dialog-input");
  input.hidden = value === null;
  input.value = value ?? "";
  input.inputMode = numeric ? "decimal" : "text";
  input.setAttribute("aria-label", title);
  input.onkeydown = enter ? null : (e) => e.key === "Enter" && e.preventDefault();
  const okB = $("dialog-ok");
  okB.textContent = ok;
  okB.className = danger ? "destructive" : "primary";
  d.returnValue = "";
  const back = document.activeElement;
  $("scrim").hidden = false;
  d.show();
  // A confirmation starts on Annuler: Enter on a reflex must not confirm it.
  (value === null ? $("dialog-cancel") : input).focus();
  if (value !== null) input.select();
  return new Promise((resolve) => {
    d.onclose = () => {
      $("scrim").hidden = true;
      if (back?.isConnected) back.focus({ preventScroll: true });
      resolve(d.returnValue === "ok" ? (value === null ? true : input.value) : null);
    };
  });
}
$("scrim").onclick = $("dialog-cancel").onclick = () => $("dialog").close();

const ARMED_SUB = "Appuie encore pour confirmer";
const armedHtml = (label) => `<span class="lines"><span>${esc(label)}</span><span class="sub">${ARMED_SUB}</span></span>`;
/** Two-tap confirmation, as the screen's ArmedBtn: the first tap arms the button for 4 s (warning fill, « Appuie
 * encore pour confirmer »), the second sends `action()`. */
function armed(b, armedLabel, action) {
  let rest = null;
  const disarm = () => {
    if (!rest) return;
    clearTimeout(rest.timer);
    b.innerHTML = rest.html;
    b.className = rest.cls;
    delete b.dataset.armed;
    rest = null;
  };
  b.onclick = () => {
    if (rest) {
      disarm();
      const a = action();
      if (a) act(a);
      return;
    }
    rest = { html: b.innerHTML, cls: b.className, timer: setTimeout(disarm, 4000) };
    b.dataset.armed = "1";
    b.className = "armed " + b.className.replace(/\b(destructive|primary|ok|warning)\b/g, "");
    b.innerHTML = armedHtml(armedLabel);
  };
  // A rule that greys the button out also disarms it.
  renderHooks.push(() => b.disabled && disarm());
  return b;
}

// --- Pop-up menus: role menu, arrows move, Escape or a choice gives the focus back to the button that opened it ---
let openMenu = null;
function closeMenu(refocus = false) {
  if (!openMenu) return;
  const { anchor } = openMenu;
  openMenu.el.remove();
  openMenu = null;
  if (refocus && anchor.isConnected) anchor.focus({ preventScroll: true });
}
/** `items`: [{ label, run, disabled, cls, confirm }], shown under `anchor`. `confirm`: the item arms on the first
 * tap, as an ArmedBtn, and runs on the second. */
function popupMenu(anchor, items) {
  closeMenu();
  const m = document.createElement("div");
  m.className = "menu";
  m.setAttribute("role", "menu");
  for (const it of items) {
    const b = document.createElement("button");
    b.textContent = it.label;
    b.setAttribute("role", "menuitem");
    if (it.cls) b.className = it.cls;
    b.disabled = !!it.disabled;
    b.onclick = (e) => {
      e.stopPropagation();
      if (it.confirm && !b.dataset.armed) {
        b.dataset.armed = "1";
        b.className = "armed";
        b.innerHTML = armedHtml(it.confirm);
        b.focus();
        return;
      }
      closeMenu(true);
      it.run();
    };
    m.appendChild(b);
  }
  m.addEventListener("keydown", (e) => {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) return;
    e.preventDefault();
    const list = [...m.querySelectorAll("button:not(:disabled)")];
    const i = list.indexOf(document.activeElement);
    const next = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: list.length - 1 }[e.key];
    list[(next + list.length) % list.length]?.focus();
  });
  document.body.appendChild(m);
  const r = anchor.getBoundingClientRect();
  const top = r.bottom + 4 + m.offsetHeight > innerHeight ? r.top - m.offsetHeight - 4 : r.bottom + 4;
  m.style.left = `${Math.max(8, Math.min(r.left, innerWidth - m.offsetWidth - 8))}px`;
  m.style.top = `${Math.max(8, top)}px`;
  openMenu = { el: m, anchor };
  m.querySelector("button:not(:disabled)")?.focus();
}
document.addEventListener("pointerdown", (e) => openMenu && !openMenu.el.contains(e.target) && closeMenu());
document.addEventListener("scroll", (e) => openMenu && !openMenu.el.contains(e.target) && closeMenu(), true);
window.addEventListener("resize", () => closeMenu());

function render(s) {
  snap = s;
  // Same order as the screen's state-color: disconnected, tool change, check mode, then the GRBL state.
  const kind = !s.connected ? "" : s.job_suspended ? "k-hold" : s.check_mode ? "k-jog" : STATE_CLASS[s.state.split(":")[0]] || "";
  $("band").className = `band ${kind}`;
  const st = $("state");
  st.textContent = !s.connected ? "Déconnecté" : s.job_suspended ? "Changement d'outil" : s.state_label;
  st.title = s.connected ? `État GRBL : ${s.state}` : "";
  $("state-sub").textContent = s.connected ? `Repère ${s.wcs} · ${s.port}` : s.ports.length ? "Aucune machine : Connexion, à gauche" : "Aucune machine branchée";
  $("unlock").hidden = !(s.connected && s.state_kind === KIND.alarm);
  $("tool-resume").hidden = !s.job_suspended;
  $("pins").hidden = !s.connected;
  // `$HZ` only when `$I` lists single-axis homing: stock GRBL 1.1h gets stuck in the homing state.
  if ($("home-z")) $("home-z").hidden = !s.home_z;
  if ($("soft-limits")) {
    $("soft-limits").textContent = s.soft_limits_warning;
    $("soft-limits").hidden = !s.soft_limits_warning;
  }
  const lit = [];
  for (const el of $("pins").children) {
    const on = s.pins.includes(el.dataset.pin);
    el.classList.toggle("on", on);
    if (on) lit.push(PINS[el.dataset.pin]);
  }
  $("pins").setAttribute("aria-label", lit.length ? `Capteurs actifs : ${lit.join(", ")}` : "Aucun capteur actif");
  paintNotice();

  axisEls.forEach((el, i) => {
    el.w.textContent = grp(s.wpos[i].toFixed(3));
    el.m.textContent = `machine ${grp(s.mpos[i].toFixed(3))}`;
  });
  $("feed").textContent = grp(s.feed.toFixed(0));
  $("spindle").textContent = grp(s.spindle.toFixed(0));
  // Without a relay GRBL's spindle output drives nothing: the router has only its own switch.
  $("spindle").parentElement.hidden = !s.spindle_relay;

  $("job-name").textContent = s.job_name || "aucun fichier chargé";
  $("job-info").textContent = s.job_info;
  $("job-info").title = s.job_bounds;
  $("level-badge").hidden = !s.level.badge;
  $("level-badge").textContent = s.level.badge;
  $("job-warning").hidden = !s.job_warning;
  $("job-warning").textContent = s.job_warning;
  $("tool-change").hidden = !s.job_suspended;
  $("tool-change-text").textContent = s.tool_change_text;
  $("bar").style.width = `${(s.progress * 100).toFixed(1)}%`;
  $("bar").classList.toggle("done", s.progress >= 1 && !s.job_running);
  $("pct").textContent = pct((s.progress * 100).toFixed(0));
  $("bar").parentElement.setAttribute("aria-valuenow", (s.progress * 100).toFixed(0));
  $("lines").textContent = s.lines_total ? `ligne ${grp(s.lines_done)} / ${grp(s.lines_total)}` : "";
  const known = (v) => v && v !== "-";
  $("elapsed-box").hidden = !known(s.elapsed);
  $("elapsed").textContent = s.elapsed;
  $("left-box").hidden = !known(s.left);
  $("left").textContent = s.left;

  for (const [el, rule] of guarded) applyRule(el, rule(s), s);
  for (const f of renderHooks) f(s);
}
// The other parts of the page (files, controls, 3D view…) subscribe here.
const renderHooks = [];

const PINS = { X: "fin de course X", Y: "fin de course Y", Z: "fin de course Z", P: "sonde", D: "porte" };
for (const el of $("pins").children) el.title = PINS[el.dataset.pin];

/** Console options, remembered in the browser. The console follows new lines while it is scrolled to the bottom,
 * as the screen's; scrolled up, « Aller en bas » brings it back. */
const consoleOpts = { hideOk: store.get("cnc-console-hide-ok") === "1" };
const atBottom = (c) => c.scrollHeight - c.scrollTop - c.clientHeight < 24;
function appendConsole(lines) {
  const c = $("console");
  const follow = atBottom(c);
  for (const l of lines) {
    const div = document.createElement("div");
    div.className = `k${l.kind}${l.kind === 0 && l.text === "ok" ? " ok" : ""}`;
    div.textContent = l.text;
    c.appendChild(div);
  }
  while (c.childElementCount > 500) c.firstChild.remove();
  if (follow) c.scrollTop = c.scrollHeight;
  $("console-bottom").hidden = atBottom(c);
}
function setupConsoleTools() {
  const c = $("console");
  const hide = document.createElement("button");
  hide.textContent = "Masquer ok";
  hide.title = "Cacher les réponses « ok » de GRBL";
  const draw = () => {
    hide.classList.toggle("on", consoleOpts.hideOk);
    hide.setAttribute("aria-pressed", String(consoleOpts.hideOk));
    c.classList.toggle("hide-ok", consoleOpts.hideOk);
  };
  hide.onclick = () => {
    consoleOpts.hideOk = !consoleOpts.hideOk;
    store.set("cnc-console-hide-ok", consoleOpts.hideOk ? "1" : "0");
    draw();
  };
  draw();
  const clear = button("Effacer", () => (c.replaceChildren(), ($("console-bottom").hidden = true), null), null, "", "delete");
  clear.title = "Vider la console de cette page (la machine n'est pas touchée)";
  $("console-tools").append(hide, clear);
  c.addEventListener("scroll", () => ($("console-bottom").hidden = atBottom(c)));
  $("console-bottom").onclick = () => {
    c.scrollTop = c.scrollHeight;
    $("console-bottom").hidden = true;
  };
}

// Kept across reloads of this tab: the server swaps this tab's old stream instead of evicting another browser.
// (crypto.randomUUID needs HTTPS.)
const pageId = (() => {
  try {
    return (sessionStorage.cncPage ||= Math.random().toString(36).slice(2));
  } catch {
    return "";
  }
})();
// One per page load: EventSource reconnects by itself with the same URL, and the server drops that load's dead stream.
const loadId = Math.random().toString(36).slice(2);

function connectEvents() {
  const es = new EventSource(`/api/events?page=${pageId}&inst=${loadId}`);
  // The server pings every 5 s: a stream silent for 15 s is dead without the browser knowing (CB1 power cut, Wi-Fi
  // gone), and the page would keep showing a stale state.
  let quiet;
  const retry = (ms) => {
    clearTimeout(quiet);
    es.close();
    setTimeout(connectEvents, ms);
  };
  const alive = () => {
    clearTimeout(quiet);
    quiet = setTimeout(() => {
      $("lost").hidden = false;
      retry(0);
    }, 15000);
  };
  alive();
  es.addEventListener("ping", alive);
  es.addEventListener("state", (e) => {
    alive();
    render(JSON.parse(e.data));
  });
  es.addEventListener("console", (e) => {
    alive();
    appendConsole(JSON.parse(e.data));
  });
  // Every stream starts with the server's last 500 console lines.
  es.onopen = () => {
    alive();
    $("lost").hidden = true;
    $("console").replaceChildren();
  };
  // A fifth browser took this page's place: no automatic retry, or the pages would evict each other in turn.
  es.addEventListener("evicted", () => {
    clearTimeout(quiet);
    es.close();
    $("lost").textContent = "Page remplacée par un autre navigateur (4 au plus) : recharge-la pour reprendre la main.";
    $("lost").hidden = false;
  });
  es.onerror = () => {
    $("lost").hidden = false;
    // EventSource gives up for good on an HTTP error (503 past the stream thread cap).
    if (es.readyState === EventSource.CLOSED) retry(3000);
  };
}

function setupHeader() {
  for (const b of document.querySelectorAll("button[data-icon]")) setLabel(b, b.textContent);
  guard($("unlock"), (s) => can.manual(s) && s.state_kind === KIND.alarm).onclick = () => act({ action: "unlock" });
  // Tool change: the one Reprendre sits in the header, armed, as the screen's top bar.
  armed(guard($("tool-resume"), can.toolChange), "Reprendre : défonceuse rallumée ?", () => ({ action: "resume_tool_change" }));
  guard($("stop"), (s) => s.connected);
  $("stop").title = "Arrêt immédiat (touche Échap pendant un usinage ou un déplacement)";
  // One Pause / Reprise control, as on the screen: pause on the press, resume on the release and only from a press
  // that began on « Reprise » (a hold reached during the press does not turn it into a resume).
  const pause = guard($("pause"), can.pause);
  pause.title = "Pause / reprise (touche Espace)";
  let pressedHold = false;
  pause.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || pause.disabled) return;
    pressedHold = snap.state_kind === KIND.hold;
    if (!pressedHold) act({ action: "pause" });
  });
  pause.addEventListener("click", (e) => {
    if (e.detail === 0) act({ action: snap.state_kind === KIND.hold ? "resume" : "pause" });
    else if (pressedHold && snap.state_kind === KIND.hold) act({ action: "resume" });
  });
  renderHooks.push((s) => {
    const hold = s.state_kind === KIND.hold;
    pause.dataset.icon = hold ? "play" : "pause";
    pause.className = hold ? "ok machine" : "warning machine";
    setLabel(pause, hold ? "Reprise" : "Pause");
  });

  const cam = $("camera");
  remember($("camera-box"), "Caméra", false);
  cam.onerror = () => {
    cam.hidden = true;
    $("camera-off").hidden = false;
    $("camera-msg").hidden = false;
  };
  cam.src = `http://${location.hostname}:8080/stream`;
}

// --- Bottom tabs (files, USB key, history…) ---
const tabs = [];
let currentTab = null;
function addTab(id, label, show) {
  const b = document.createElement("button");
  b.textContent = label;
  b.id = `tab-${id}`;
  b.setAttribute("role", "tab");
  b.setAttribute("aria-controls", "tab-body");
  b.onclick = () => openTab(id);
  $("tabs").appendChild(b);
  tabs.push({ id, b, show });
  if (!currentTab) openTab(id);
}
function openTab(id) {
  currentTab = id;
  for (const t of tabs) {
    t.b.classList.toggle("sel", t.id === id);
    t.b.setAttribute("aria-selected", String(t.id === id));
    t.b.tabIndex = t.id === id ? 0 : -1;
  }
  $("tab-body").setAttribute("aria-labelledby", `tab-${id}`);
  tabs.find((t) => t.id === id).show($("tab-body"));
}
// Arrows move between tabs, as the WAI-ARIA tab pattern.
$("tabs").addEventListener("keydown", (e) => {
  if (!["ArrowLeft", "ArrowRight"].includes(e.key)) return;
  e.preventDefault();
  const shown = tabs.filter((t) => !t.b.hidden);
  const i = shown.findIndex((t) => t.id === currentTab);
  const next = shown[(i + (e.key === "ArrowRight" ? 1 : -1) + shown.length) % shown.length];
  openTab(next.id);
  next.b.focus();
});

// --- Files ---
const fmtSize = (n) => (n >= 1 << 20 ? `${(n / (1 << 20)).toFixed(1)} Mo` : n >= 1024 ? `${(n / 1024).toFixed(0)} ko` : `${n} o`);
const fmtDate = (s) => new Date(s * 1000).toLocaleString("fr-FR", { dateStyle: "short", timeStyle: "short" });
// undefined: not computed yet; null: no move.
const fmtDims = (d) => (d === undefined ? "…" : d ? d.map((v) => v.toFixed(0)).join(" × ") + " mm" : "sans déplacement");
// Rounded to the minute first: 7170 s reads « 2 h 00 », not « 1 h 60 ».
const fmtDur = (s) => {
  if (s === undefined) return "…";
  if (s === null) return "";
  const m = Math.max(1, Math.round(s / 60));
  return m >= 60 ? `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")}` : `${m} min`;
};
const SORTS = {
  date: (a, b) => b.modified - a.modified,
  name: (a, b) => a.name.localeCompare(b.name, "fr", { numeric: true }),
  size: (a, b) => b.size - a.size,
  dims: (a, b) => (b.dims ? b.dims[0] * b.dims[1] : -1) - (a.dims ? a.dims[0] * a.dims[1] : -1),
  duration: (a, b) => (b.duration ?? -1) - (a.duration ?? -1),
};

/** The GRBL settings a duration depends on; undefined before the first state: `gcode.js` has defaults. */
const kinOf = (s) => (s ? { rates: s.rates, accel: s.accel, junction: s.junction } : undefined);
const kinKey = (s) => `${s.rates}:${s.accel}:${s.junction}`;
// These settings are part of the key: a duration computed with other settings is computed again. « 2 »: the model
// changed, the durations kept by an older page are wrong and go away.
const metaKey = (root, rel, e) => `cnc-meta2:${root}:${rel}:${e.size}:${e.modified}:${kinKey(snap)}`;
try {
  for (const k of Object.keys(localStorage)) if (k.startsWith("cnc-meta:")) localStorage.removeItem(k);
} catch {
  // No storage: nothing was kept.
}
function metaCached(root, rel, e) {
  try {
    return JSON.parse(store.get(metaKey(root, rel, e))) || {};
  } catch {
    return {};
  }
}

function fileBrowser(root) {
  // `loaded`: false until the first listing answers (« Chargement… », not « Dossier vide »).
  // `auto`: the path is the server's `start` (as the screen's `files_auto`), followed until the user picks a folder.
  const st = { path: "", auto: true, sort: "date", desc: false, search: "", entries: [], rev: -1, live: "", loaded: false };
  const join = (name) => (st.path ? `${st.path}/${name}` : name);
  const q = (p) => `root=${root}&path=${encodeURIComponent(p)}`;
  // Whole real paths: `a.nc` here is not `old/a.nc`, nor `a.nc` on the USB key.
  const norm = (p) => p.replaceAll("\\", "/");
  const inDir = (path, name) => !!path && !!st.dir && norm(path) === `${norm(st.dir)}/${name}`;
  const isBusy = (name) => !!snap && inDir(snap.busy_path, name);
  // The loaded file, or a folder holding it: what the server refuses to rename, move or delete.
  const holdsJob = (name) => isBusy(name) || (!!snap?.busy_path && !!st.dir && norm(snap.busy_path).startsWith(`${norm(st.dir)}/${name}/`));
  const isResume = (name) => !!snap && inDir(snap.resume_path, name);
  let body = null;

  async function post(url, data) {
    const r = await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ root, ...data }) });
    const j = await r.json().catch(() => ({}));
    if (!r.ok) toast(j.error || `Erreur ${r.status}`);
    else {
      // The refusal of the try before no longer holds.
      notice.local = "";
      paintNotice();
      reload();
    }
    return r.ok;
  }
  async function reload() {
    // Only the last listing asked for is shown: an older one arriving late would pair its rows with the new path.
    const n = (st.seq = (st.seq || 0) + 1);
    const r = await fetch(`/api/files?${q(st.path)}`);
    const j = await r.json().catch(() => ({}));
    if (n !== st.seq) return;
    st.loaded = true;
    if (!r.ok) {
      toast(j.error || "Dossier illisible");
      // The rows shown belong to the lost folder: menus would resolve their names against the new path.
      st.entries = [];
      draw();
      if (st.path) {
        st.path = "";
        st.auto = true;
        return reload();
      }
      return;
    }
    if (st.auto && j.start !== undefined && j.start !== st.path) {
      st.path = j.start;
      return reload();
    }
    st.entries = j.entries;
    st.dir = j.dir;
    if (root === "gcodes") tabs.find((t) => t.id === "usb").b.hidden = !j.usb;
    for (const e of st.entries) if (!e.dir) Object.assign(e, metaCached(root, join(e.name), e));
    draw();
    fillMeta();
  }
  /** Sizes and durations of the listed files, read one by one in the browser (the CB1 computes nothing). */
  async function fillMeta() {
    if (st.filling) return;
    st.filling = true;
    try {
      for (let e; (e = st.entries.find((x) => !x.dir && x.dims === undefined)); ) {
        const rel = join(e.name);
        const { ok, aborted, tp, duration } = await parseFile(`/api/files/download?${q(rel)}`, { kind: "meta", withDuration: true, kin: kinOf(snap) });
        // The other explorer took the worker's slot: this list resumes at its next display.
        if (aborted) return;
        const m = ok && tp.count ? { dims: [0, 1, 2].map((k) => tp.max[k] - tp.min[k]), duration } : { dims: null, duration: null };
        Object.assign(e, m);
        // A failed read (Wi-Fi lost) is not « no move »: retried at the next listing.
        if (ok) store.set(metaKey(root, rel, e), JSON.stringify(m));
        draw();
      }
    } finally {
      st.filling = false;
    }
  }
  function upload(file, replace = false) {
    return new Promise((resolve) => {
      const x = new XMLHttpRequest();
      x.open("PUT", `/api/files/upload?path=${encodeURIComponent(join(file.name))}&replace=${replace ? 1 : 0}`);
      const bar = body.querySelector(".upload");
      // The History tab may have replaced the bar: the next files must still go.
      x.upload.onprogress = (e) => bar && (bar.textContent = `Envoi de ${file.name} : ${pct(Math.round((100 * e.loaded) / e.total))}`);
      x.onloadend = async () => {
        if (bar) bar.textContent = "";
        const j = JSON.parse(x.responseText || "{}");
        if (x.status === 409 && !replace && j.error === "Le fichier existe déjà") {
          if (await ask({ title: `${file.name} existe déjà`, text: "Le remplacer par le fichier envoyé ?", ok: "Remplacer", danger: true })) return resolve(await upload(file, true));
        } else if (x.status !== 200) toast(j.error || `Erreur ${x.status}`);
        resolve();
      };
      x.send(file);
    });
  }
  /** The extension is not typed: it is put back, as on the screen, unless another G-code one is typed. */
  async function rename(rel, e) {
    const ext = e.dir ? "" : e.name.slice(e.name.lastIndexOf("."));
    const proposed = e.name.slice(0, e.name.length - ext.length);
    const typed = await ask({ title: `Renommer ${e.name}`, value: proposed, numeric: false, ok: "Renommer" });
    if (typed === null) return;
    const name = typed.trim();
    // Same list as GCODE_EXT in src/job/files.rs. The proposed name unchanged (piece.nc of piece.nc.gcode) keeps its extension.
    const to = ext && (name === proposed || !/\.(nc|gcode|ngc|tap|gc|cnc)$/i.test(name)) ? name + ext : name;
    if (!name) toast("Donne un nom");
    // The server takes an unchanged last name as a move: « a/x » would move x.nc into a.
    else if (name.includes("/")) toast("Nom refusé : pas de « / » dans un nom");
    else if (to !== e.name) post("/api/files/rename", { from: rel, to: join(to) });
  }
  /** Second menu: every folder but the one the entry is in and, for a folder, itself and its content. */
  async function move(anchor, e) {
    const rel = join(e.name);
    const r = await fetch("/api/files/folders");
    const j = await r.json().catch(() => ({}));
    if (!r.ok) return toast(j.error || "Dossiers illisibles");
    const to = ["", ...j.folders].filter((d) => d !== st.path && d !== rel && !d.startsWith(`${rel}/`));
    if (!to.length) return toast("Aucun autre dossier : crée-en un avec Nouveau dossier…");
    // The list may have been drawn again meanwhile.
    const at = anchor.isConnected ? anchor : body.querySelector(".mkdir");
    if (!at) return;
    popupMenu(
      at,
      to.map((d) => ({ label: d ? `Vers ${d}` : "Vers gcodes (premier niveau)", run: () => post("/api/files/rename", { from: rel, to: d ? `${d}/${e.name}` : e.name }) })),
    );
  }
  function menuFor(anchor, e) {
    const rel = join(e.name);
    const busy = holdsJob(e.name);
    const why = e.dir ? " (programme chargé dedans)" : " (fichier chargé)";
    const items = e.dir
      ? []
      : [
          { label: "Aperçu", run: () => showPreview(`/api/files/download?${q(rel)}`, e.name) },
          { label: "Télécharger", run: () => (location.href = `/api/files/download?${q(rel)}`) },
        ];
    if (root === "usb" && !e.dir) items.push({ label: "Copier dans gcodes", run: () => post("/api/files/copy", { from: rel, to: "" }) });
    if (root === "gcodes") {
      items.push({ label: busy ? `Renommer${why}` : "Renommer…", disabled: busy, run: () => rename(rel, e) });
      items.push({ label: busy ? `Déplacer${why}` : "Déplacer…", disabled: busy, run: () => move(anchor, e) });
      // Destructive and last, armed in place as the screen's Supprimer: no dialog to read.
      items.push({
        label: busy ? `Supprimer${why}` : e.dir ? "Supprimer le dossier et son contenu" : "Supprimer",
        disabled: busy,
        cls: "destructive",
        confirm: e.dir ? "Supprimer tout le dossier" : `Supprimer ${e.name}`,
        run: () => post("/api/files/delete", { path: rel }),
      });
    }
    // The job this file was cut by stopped: reload it, then Reprendre… › À une ligne starts from the line it reached.
    if (isResume(e.name)) items.unshift({ label: "Recharger et reprendre", disabled: !!snap?.job_running, run: () => act({ action: "reload_resume" }) });
    popupMenu(anchor, items);
  }
  function bar() {
    body.innerHTML = `<div class="row files-bar"><nav class="crumbs" aria-label="Dossier"></nav>
        <input class="search" type="search" placeholder="Rechercher…" aria-label="Filtrer par nom">
        <select class="sort" aria-label="Trier par">${Object.entries({ date: "date", name: "nom", size: "taille", dims: "dimensions", duration: "durée" })
          .map(([k, v]) => `<option value="${k}" ${k === st.sort ? "selected" : ""}>${v}</option>`)
          .join("")}</select><button class="dir"></button>
        ${root === "gcodes" ? `<button class="pick primary">Envoyer…</button><button class="mkdir">Nouveau dossier…</button><input type="file" multiple hidden>` : ""}</div>
      <div class="upload dim" role="status"></div>
      <div class="list"></div>`;
    const search = body.querySelector(".search");
    search.value = st.search;
    search.oninput = () => {
      st.search = search.value;
      draw();
    };
    body.querySelector(".sort").onchange = (ev) => {
      st.sort = ev.target.value;
      st.desc = false;
      draw();
    };
    body.querySelector(".dir").onclick = () => {
      st.desc = !st.desc;
      draw();
    };
    const input = body.querySelector("input[type=file]");
    const pick = body.querySelector(".pick");
    if (pick) pick.onclick = () => input.click();
    if (input)
      input.onchange = async () => {
        for (const f of input.files) await upload(f);
        reload();
      };
    const mk = body.querySelector(".mkdir");
    if (mk)
      mk.onclick = async () => {
        const name = await ask({ title: "Nouveau dossier", value: "", numeric: false, ok: "Créer" });
        if (name === null) return;
        if (await post("/api/files/mkdir", { path: st.path, name: name.trim() })) {
          // A filter would hide the new folder.
          st.search = search.value = "";
          draw();
        }
      };
  }
  function draw() {
    if (!body || currentTab !== root) return;
    if (!body.querySelector(".list")) bar();
    body.querySelector(".crumbs").innerHTML = [`<button class="link" data-path="">${root === "usb" ? "Clé USB" : "gcodes"}</button>`]
      .concat(st.path.split("/").filter(Boolean).map((p, i, a) => `<button class="link" data-path="${esc(a.slice(0, i + 1).join("/"))}">${esc(p)}</button>`))
      .join(" / ");
    for (const a of body.querySelectorAll(".crumbs button")) a.onclick = () => go(a.dataset.path);
    // Each sort starts in its natural order (newest, A→Z, biggest, longest); the arrow reverses it.
    const dir = body.querySelector(".dir");
    dir.innerHTML = icon(st.desc ? "up" : "down");
    dir.title = st.desc ? "Ordre inversé : cliquer pour l'ordre normal" : "Cliquer pour inverser l'ordre";
    dir.setAttribute("aria-label", st.desc ? "Ordre inversé" : "Inverser l'ordre");
    const needle = st.search.trim().toLocaleLowerCase("fr");
    const sorted = st.entries
      .filter((e) => !needle || e.name.toLocaleLowerCase("fr").includes(needle))
      .sort((a, b) => b.dir - a.dir || (st.desc ? -1 : 1) * SORTS[st.sort](a, b));
    const rows = sorted
      .map((e, i) => {
        const rel = join(e.name);
        const meta = e.dir
          ? "dossier"
          : [fmtDims(e.dims), fmtDur(e.duration), fmtSize(e.size), fmtDate(e.modified)].filter(Boolean).map(esc).join(" · ");
        const main = e.dir ? `<button data-do="open">Ouvrir</button>` : `<button data-do="load" class="primary">Charger</button>`;
        const menu = e.dir && root !== "gcodes" ? "" : `<button data-do="menu" class="more" title="Plus d'actions" aria-label="Actions pour ${esc(e.name)}" aria-haspopup="menu">${icon("more")}</button>`;
        const sel = !e.dir && viewState.preview === e.name ? " sel" : "";
        return `<div class="file${sel}" data-i="${i}" title="${e.dir ? "Ouvrir le dossier" : "Clic : aperçu du parcours"}">
          <div class="fmain"><span class="fname">${icon(e.dir ? "files" : "file")}<span class="n">${esc(e.name)}</span>${isBusy(e.name) ? `<span class="badge">chargé</span>` : ""}${
            isResume(e.name) ? `<span class="badge warn">interrompu L${snap.resume_line + 1}</span>` : ""
          }</span>
          <span class="fmeta">${meta}</span></div>${main}${menu}</div>`;
      })
      .join("");
    const empty = !st.loaded ? "Chargement…" : needle ? `Aucun fichier ne contient « ${esc(st.search.trim())} ».` : root === "gcodes" ? "Dossier vide : glisse des fichiers G-code ici ou appuie sur Envoyer…" : "Aucun fichier G-code.";
    const list = body.querySelector(".list");
    list.innerHTML = rows || `<p class="dim">${empty}</p>`;
    for (const row of list.querySelectorAll(".file")) {
      const e = sorted[+row.dataset.i];
      const rel = join(e.name);
      row.onclick = () => {
        if (e.dir) return go(rel);
        showPreview(`/api/files/download?${q(rel)}`, e.name);
        draw();
      };
      for (const b of row.querySelectorAll("button")) {
        if (b.dataset.do === "load") b.disabled = !!(snap && snap.job_running);
        b.onclick = (ev) => {
          ev.stopPropagation();
          if (b.dataset.do === "open") go(rel);
          else if (b.dataset.do === "load") post("/api/files/load", { path: rel });
          else menuFor(b, e);
        };
      }
    }
  }
  function go(path) {
    st.path = path;
    st.auto = false;
    reload();
  }
  return {
    redraw: () => draw(),
    show(el) {
      body = el;
      el.ondragover = (e) => {
        if (root !== "gcodes") return;
        e.preventDefault();
        el.classList.add("drop");
      };
      el.ondragleave = () => el.classList.remove("drop");
      el.ondrop = async (e) => {
        if (root !== "gcodes") return;
        e.preventDefault();
        el.classList.remove("drop");
        for (const f of e.dataTransfer.files) await upload(f);
        reload();
      };
      bar();
      draw();
      // No state received yet, so no machine settings: `onState` will load the list.
      if (snap) reload();
    },
    onState(s) {
      const machine = kinKey(s);
      if (s.files_rev !== st.rev || machine !== st.machine) {
        st.rev = s.files_rev;
        st.machine = machine;
        if (currentTab === root) reload();
      }
      // The "chargé" badge and the Charger buttons follow the loaded program and the job.
      const live = `${s.busy_path}|${s.job_running}|${s.resume_path}|${s.resume_line}`;
      if (live !== st.live) {
        st.live = live;
        draw();
      }
    },
  };
}

// --- Controls ---
const STEPS = [0.01, 0.1, 1, 10, 100];
const FEEDS_XY = [100, 500, 1000, 2000, 3000];
const FEEDS_Z = [50, 100, 300, 500, 1000];
const jogState = { xy: { step: 1, feed: 1000 }, z: { step: 1, feed: 300 }, continuous: false, hold: null, sent: Promise.resolve() };
const editable = (el) => el && ["INPUT", "SELECT", "TEXTAREA"].includes(el.tagName);
/** Max feed GRBL accepts for these axes ($110-$112); unknown before the first `$$`. */
function feedCap(axis) {
  const r = (snap && snap.rates) || [0, 0, 0];
  const cap = axis === "z" ? r[2] : Math.min(r[0], r[1]);
  return cap > 0 ? cap : Infinity;
}
const jogAxis = (dz) => (dz ? "z" : "xy");
const jogFeed = (dz) => Math.min(jogState[jogAxis(dz)].feed, feedCap(jogAxis(dz)));

function panel(title, ...children) {
  const p = document.createElement("section");
  p.className = "panel";
  p.innerHTML = `<div class="panel-head"><h2>${title}</h2></div>`;
  for (const c of children) p.appendChild(c);
  return p;
}
/** Keeps a <details> panel open or folded as the user left it. */
function remember(details, title, openByDefault) {
  const key = `cnc-open:${title}`;
  const saved = store.get(key);
  details.open = saved === null ? openByDefault : saved === "1";
  details.addEventListener("toggle", () => {
    if (details.dataset.quiet) delete details.dataset.quiet;
    else store.set(key, details.open ? "1" : "0");
  });
  return details;
}
/** Secondary panel, folded by default. */
function foldPanel(title, ...children) {
  const p = document.createElement("details");
  p.className = "panel fold";
  p.innerHTML = `<summary><h2>${title}</h2></summary>`;
  for (const c of children) p.appendChild(c);
  return remember(p, title, false);
}
function rowOf(...els) {
  const r = document.createElement("div");
  r.className = "row";
  for (const e of els) r.appendChild(e);
  return r;
}
function textOf(cls, text = "") {
  const d = document.createElement("div");
  d.className = cls;
  d.textContent = text;
  return d;
}
/** Presets plus a free value (comma or dot), capped by `cap()`. */
function stepper(label, values, get, set, cap = () => Infinity) {
  const r = rowOf();
  r.classList.add("choice");
  r.setAttribute("role", "group");
  r.setAttribute("aria-label", label);
  const input = document.createElement("input");
  input.inputMode = "decimal";
  input.title = "Valeur libre";
  input.setAttribute("aria-label", `${label} : valeur libre`);
  const btns = values.map((v) => {
    const b = document.createElement("button");
    b.textContent = String(v);
    b.onclick = () => {
      set(v);
      draw();
    };
    r.appendChild(b);
    return b;
  });
  r.appendChild(input);
  function draw() {
    const c = cap();
    btns.forEach((b, i) => {
      b.classList.toggle("sel", values[i] === get());
      b.setAttribute("aria-pressed", String(values[i] === get()));
      b.disabled = values[i] > c;
    });
    if (document.activeElement !== input) input.value = String(Math.min(get(), c));
  }
  input.onchange = () => {
    const v = num(input.value);
    if (!(v > 0)) {
      toast("Valeur invalide : tape un nombre plus grand que 0.");
    } else {
      if (v > cap()) toast(`Limité à ${grp(cap())} mm/min par la machine ($110 à $112).`);
      set(Math.min(v, cap()));
    }
    input.blur();
    draw();
  };
  draw();
  renderHooks.push(draw);
  return r;
}

// Start and stop go one after the other: a stop overtaking its start on the Wi-Fi would leave the jog running
// until the dead-man switch.
const jogSend = (action) => (jogState.sent = jogState.sent.then(() => act(action)));
// The dead-man is shared by every browser: each press draws an id and renews only its own jog, else its renewals
// would keep alive the jog of a page that lost the Wi-Fi.
function jogStart(dx, dy, dz) {
  jogStop();
  const hold = (jogState.hold = { timer: null, id: 1 + Math.floor(Math.random() * 2 ** 52) });
  jogSend({ action: "jog_start", dx, dy, dz, feed: jogFeed(dz), hold: hold.id }).then((ok) => {
    if (!ok || jogState.hold !== hold) return;
    const keep = () => act({ action: "jog_keep", hold: hold.id });
    keep();
    hold.timer = setInterval(keep, 250);
  });
}
function jogStop() {
  const hold = jogState.hold;
  if (!hold) return;
  jogState.hold = null;
  clearInterval(hold.timer);
  jogSend({ action: "jog_stop" });
}
function jogStep(dx, dy, dz) {
  act({ action: "jog", dx, dy, dz, step: jogState[jogAxis(dz)].step, feed: jogFeed(dz) });
}
// Anything that can lose the release stops a continuous jog.
window.addEventListener("blur", jogStop);
document.addEventListener("visibilitychange", () => document.hidden && jogStop());

/** Arrow in the axis colour, label in the text colour (DESIGN.md: colour never carries the meaning alone). */
function jogButton(label, iconName, dx, dy, dz, cls, col, row) {
  const b = guard(document.createElement("button"), can.move);
  b.innerHTML = `${icon(iconName)}<span>${esc(label)}</span>`;
  b.className = `machine ${cls}`;
  b.style.gridColumn = col;
  b.style.gridRow = row;
  b.onpointerdown = (e) => {
    if (b.disabled) return;
    if (jogState.continuous) {
      b.setPointerCapture(e.pointerId);
      jogStart(dx, dy, dz);
    } else jogStep(dx, dy, dz);
  };
  for (const ev of ["pointerup", "pointercancel", "lostpointercapture"]) b.addEventListener(ev, () => jogState.continuous && jogStop());
  // Keyboard (Enter on the focused button): one step, whatever the mode.
  b.addEventListener("click", (e) => e.detail === 0 && !b.disabled && jogStep(dx, dy, dz));
  b.setAttribute("aria-label", `Déplacer ${label}`);
  return b;
}

// Arrows and Page Up/Down also scroll the page and the console: they move the machine only while the
// pointer is over the jog pad, so a scroll never becomes a plunge.
const KEYS = { ArrowLeft: [-1, 0, 0], ArrowRight: [1, 0, 0], ArrowUp: [0, 1, 0], ArrowDown: [0, -1, 0], PageUp: [0, 0, 1], PageDown: [0, 0, -1] };
// Space pauses or resumes a job or a move; Escape stops them, and closes an open menu too. During $H GRBL
// sends no status: the state is the last one read, the homing flag says it moves.
const moving = (s) => s.connected && (s.homing || s.job_running || [KIND.run, KIND.moving, KIND.hold].includes(s.state_kind));
// An action sent less than a second ago may already move while the state still says Idle.
// Stream lost: the state shown is stale, the machine may be moving.
const mayMove = () => !!snap && (moving(snap) || !$("lost").hidden || (snap.connected && performance.now() - lastAct < 1000));
let spaceTaken = false;
// A clicked button keeps the focus: Enter would run it again (a macro, a zero, a move). Keyboard clicks (detail 0)
// keep it for keyboard navigation.
document.addEventListener("click", (e) => { if (e.detail) e.target.closest?.("button")?.blur(); }, true);
document.addEventListener("keydown", (e) => {
  // An open menu or dialog takes Escape for itself: closing it must not stop the job (STOP stays one click away).
  if (e.key === "Escape" && (openMenu || $("dialog").open)) {
    e.preventDefault();
    if (openMenu) closeMenu(true);
    else $("dialog").close();
    return;
  }
  if (e.key === "Escape") {
    if (mayMove()) {
      e.preventDefault();
      jogStop();
      act({ action: "stop" });
    }
    return;
  }
  // Space is always taken outside a text field: at rest, the browser would click the focused button again
  // (a zero, a macro, a move).
  if (e.key === " " && !editable(document.activeElement)) {
    e.preventDefault();
    spaceTaken = true;
    if (!e.repeat && mayMove()) act({ action: snap.state_kind === KIND.hold ? "resume" : "pause" });
    return;
  }
  const k = KEYS[e.key];
  const pad = document.querySelector(".pad");
  if (!k || !(pad?.matches(":hover") || pad?.contains(document.activeElement))) return;
  if (editable(document.activeElement) || !snap || !can.move(snap)) return;
  e.preventDefault();
  if (e.repeat) return;
  if (jogState.continuous) jogStart(...k);
  else jogStep(...k);
});
document.addEventListener("keyup", (e) => {
  // A focused button would otherwise be clicked by the Space release.
  if (e.key === " " && spaceTaken) {
    e.preventDefault();
    spaceTaken = false;
  }
  if (KEYS[e.key] && jogState.continuous) jogStop();
});

// --- Positions: work position per axis with its zero and « = », the work offset in use ---
async function setPos(axis) {
  const v = await ask({ title: `Position pièce de ${axis}`, text: "Valeur à donner à la position actuelle (mm) :", value: "0" });
  if (v === null || v.trim() === "" || Number.isNaN(num(v))) return;
  act({ action: "set_work", axis, value: num(v) });
}
const DIM_L = `<span class="dim" aria-hidden="true"><svg viewBox="0 0 9 14" width="9" height="14"><path d="M.5 0V14M8.5 3L1 7l7.5 4" fill="none" stroke="currentColor"/></svg></span>`;
const DIM_R = `<span class="dim r" aria-hidden="true"><svg viewBox="0 0 9 14" width="9" height="14"><path d="M8.5 0V14M.5 3L8 7 .5 11" fill="none" stroke="currentColor"/></svg></span>`;
const axisEls = ["X", "Y", "Z"].map((n) => {
  const row = document.createElement("div");
  row.className = "axis";
  // Flat row read like a dimension on a drawing: axis letter, |<- value ->|, machine position under it.
  row.innerHTML = `<span class="letter ${n}" aria-hidden="true">${n}</span><span class="val">${DIM_L}<span class="w" aria-label="${n}">0.000</span>${DIM_R}</span>`;
  const zero = button("0", { action: "zero", x: n === "X", y: n === "Y", z: n === "Z" }, can.cmd);
  zero.title = `Zéro ${n} : la position actuelle devient ${n}0`;
  zero.setAttribute("aria-label", `Zéro ${n}`);
  const set = button("", () => (setPos(n), null), can.cmd, "", "edit");
  set.title = `Définir la position pièce de ${n}…`;
  set.setAttribute("aria-label", `Définir la position pièce de ${n}`);
  const m = document.createElement("span");
  m.className = "m";
  row.append(zero, set, m);
  $("axes").appendChild(row);
  return { w: row.querySelector(".w"), m };
});
// Work offset chooser: a menu under the head button, as the screen's Repère dialog.
guard($("wcs"), can.cmd).onclick = () =>
  popupMenu(
    $("wcs"),
    ["G54", "G55", "G56", "G57", "G58", "G59"].map((w) => ({ label: `Repère ${w}`, cls: snap.wcs === w ? "sel" : "", run: () => act({ action: "wcs", name: w }) })),
  );
renderHooks.push((s) => setLabel($("wcs"), s.wcs));
$("zeros").append(
  button("Zéro XY", { action: "zero", x: true, y: true, z: false }, can.cmd, "machine"),
  armed(button("Zéro XYZ", null, can.cmd, "machine"), "Zéro XYZ", () => ({ action: "zero", x: true, y: true, z: true })),
);

function keysHint() {
  const d = textOf("hint keys");
  d.innerHTML = "Clavier, souris sur la croix : <kbd>←</kbd><kbd>→</kbd><kbd>↑</kbd><kbd>↓</kbd> X Y, <kbd>Page↑</kbd><kbd>Page↓</kbd> Z. Partout : <kbd>Espace</kbd> pause / reprise, <kbd>Échap</kbd> STOP.";
  return d;
}

/** Macro buttons, and their editor (name + commands separated by « ; »), saved in macros.txt by the screen. */
function macrosPanel() {
  const box = document.createElement("div");
  const st = { key: null, editing: false, buttons: [] };
  function view(s) {
    st.buttons = s.macros.map((name, index) => button(name, { action: "macro", index, name }, null, "", "macro"));
    st.buttons.forEach((b, i) => (b.title = s.macro_commands[i] || ""));
    const edit = button(s.macros.length ? "Modifier les macros…" : "Ajouter une macro", () => ((st.editing = true), editor(s), null), null, "flat", "edit");
    box.replaceChildren(rowOf(...st.buttons), rowOf(edit));
    for (const b of st.buttons) applyRule(b, can.cmd(s), s);
  }
  function editor(s) {
    const list = document.createElement("div");
    const addRow = (name = "", cmds = "") => {
      const row = document.createElement("div");
      row.className = "macro-edit";
      const n = Object.assign(document.createElement("input"), { value: name, maxLength: 30, placeholder: "Nom (ex. Parking)", className: "name" });
      const c = Object.assign(document.createElement("input"), { value: cmds, placeholder: "Commandes : G21 G90 G53 G0 Z-1 ; G0 X0 Y0", className: "cmds" });
      const del = button("", () => (row.remove(), drawAdd(), null), null, "flat", "close");
      del.title = "Retirer cette macro";
      del.setAttribute("aria-label", "Retirer cette macro");
      n.setAttribute("aria-label", "Nom de la macro");
      c.setAttribute("aria-label", "Commandes de la macro");
      row.append(n, c, del);
      list.appendChild(row);
      drawAdd();
    };
    const add = button("Ajouter", () => (addRow(), null), null);
    const drawAdd = () => (add.disabled = list.childElementCount >= 6);
    s.macros.forEach((name, i) => addRow(name, s.macro_commands[i] || ""));
    if (!s.macros.length) addRow();
    const save = button("Enregistrer", async () => {
      const macros = [];
      for (const row of list.children) {
        const name = row.querySelector(".name").value.trim();
        const commands = row.querySelector(".cmds").value.split(";").map((x) => x.trim()).filter(Boolean);
        if (name || commands.length) macros.push({ name, commands });
      }
      if (await act({ action: "set_macros", macros })) {
        st.editing = false;
        st.key = null;
      }
      return null;
    }, null, "primary");
    const cancel = button("Annuler", () => ((st.editing = false), (st.key = null), view(snap), null));
    const spacer = Object.assign(document.createElement("span"), { className: "spacer" });
    box.replaceChildren(list, rowOf(add, spacer, cancel, save), textOf("hint", "6 macros au plus. Commandes séparées par « ; », sans accent ni ! ~ ?."));
  }
  renderHooks.push((s) => {
    const key = `${s.macros.join("\n")}|${s.macro_commands.join("\n")}`;
    if (!st.editing && key !== st.key) {
      st.key = key;
      view(s);
    }
    if (!st.editing) for (const b of st.buttons) applyRule(b, can.cmd(s), s);
  });
  return box;
}

/** Field as on the screen: label over value + unit, in a <label> so the input carries the name. */
function field(label, input, unit, wide = false) {
  const f = document.createElement("label");
  f.className = wide ? "field wide" : "field";
  f.innerHTML = `<span class="lbl">${esc(label)}</span><span class="val"></span>`;
  f.querySelector(".val").append(input, Object.assign(document.createElement("span"), { className: "unit", textContent: unit }));
  return f;
}
function fieldsOf(...fields) {
  const d = document.createElement("div");
  d.className = "fields";
  d.append(...fields);
  return d;
}

/** Numeric setting input: sent on change, refreshed from the snapshot unless being typed in. */
function settingInput(field, get) {
  const input = document.createElement("input");
  input.inputMode = "decimal";
  input.onchange = () => {
    const v = num(input.value);
    if (input.value.trim() === "" || Number.isNaN(v)) {
      toast("Valeur invalide : tape un nombre, par exemple 2,5.");
      input.value = get(snap);
      return;
    }
    act({ action: "set_setting", field, value: v });
  };
  renderHooks.push((s) => document.activeElement !== input && (input.value = get(s)));
  return input;
}

/** PCB autoleveling: same actions and guards as the screen's Palpage › Autonivelage PCB view. */
function levelPanel() {
  const form = fieldsOf(
    ...[["grid_step", "Pas de la grille", (s) => s.level.step], ["grid_margin", "Marge autour de la coupe", (s) => s.level.margin]].map(([k, label, get]) =>
      field(label, settingInput(k, get), "mm"),
    ),
  );
  const zone = textOf("hint");
  const run = textOf("label");
  const map = textOf("map-state");
  const flat = textOf("hint pre");
  const probing = (s) => can.cmd(s) && !s.job_running && s.job_loaded && !s.probe_contact && !s.check_mode;
  const toggle = button("Autonivelage", () => ({ action: "set_leveling", on: !snap.level.on }), (s) => !s.job_running && (s.level.on || [1, 2].includes(s.level.map_kind)));
  const clear = armed(button("Effacer la carte", null, (s) => !s.job_running && s.level.map_kind !== 0, "destructive", "delete"), "Effacer la carte", () => ({ action: "clear_map" }));
  renderHooks.push((s) => {
    zone.textContent = s.level.zone;
    run.textContent = s.level.run;
    map.textContent = s.level.map;
    map.className = `map-state k${s.level.map_kind}`;
    flat.textContent = s.level.flat || "Planéité pas encore mesurée.";
    toggle.textContent = s.level.on ? "Autonivelage : actif" : "Autonivelage : inactif";
    toggle.classList.toggle("on", s.level.on);
    toggle.setAttribute("aria-pressed", String(s.level.on));
  });
  return foldPanel(
    "Autonivelage PCB",
    form,
    zone,
    rowOf(
      button("Palper la grille", () => ({ action: "probe_grid", load: snap.load_id }), probing, "primary machine main", "probe"),
      button("Contrôle de planéité", () => ({ action: "check_flatness", load: snap.load_id }), probing),
    ),
    run,
    textOf("label", "Carte de hauteurs"),
    map,
    rowOf(toggle, clear),
    flat,
    textOf("hint", "Pince sur le cuivre, hors de la zone palpée. La grille refait le zéro Z au premier point (coin avant gauche de la zone). Après un changement d'outil, palpe Z à la plaque au-dessus de la zone gravée."),
  );
}

/** Surfacing program generator: same settings and action as the screen's Surfaçage page. */
function surfacingPanel() {
  const fields = [
    ["surf_x", "Longueur de la zone (X)", "mm"],
    ["surf_y", "Largeur de la zone (Y)", "mm"],
    ["surf_tool", "Diamètre de la fraise", "mm"],
    ["surf_overlap", "Recouvrement des rangées", "%"],
    ["surf_depth", "Profondeur totale", "mm"],
    ["surf_pass", "Profondeur par passe", "mm"],
    ["surf_feed", "Avance", "mm/min"],
  ];
  const form = fieldsOf(...fields.map(([k, label, unit], i) => field(label, settingInput(k, (s) => s.surfacing[i]), unit, i === fields.length - 1)));
  const info = textOf("hint");
  renderHooks.push((s) => (info.textContent = s.surfacing_info));
  return foldPanel(
    "Surfaçage",
    form,
    info,
    rowOf(button("Créer et charger le programme", { action: "surfacing" }, (s) => !s.job_running, "primary main", "job")),
    textOf("hint", "Origine X0 Y0 au coin avant gauche de la zone, Z0 sur le point le plus haut de la pièce, puis Démarrer. Pièce plane des deux côtés : surface une face, retourne la pièce, surface l'autre."),
  );
}

function setupControls() {
  const c = $("controls");

  // Connexion: the port and its button, folded once connected (the band names the port).
  const ports = document.createElement("select");
  ports.setAttribute("aria-label", "Port série");
  const link = guard(button("Connecter", () => (snap.connected ? { action: "disconnect" } : { action: "connect", port: ports.value }), null, "ok machine", "usb"), (s) => !s.job_running && (s.connected || s.ports.length > 0));
  const noPort = textOf("hint", "Aucun port série : branche le câble USB de la machine.");
  const conn = foldPanel("Connexion", fieldsOf(field("Port", ports, "", true)), noPort, rowOf(link));
  renderHooks.push((s) => {
    const list = s.ports.join("\n");
    if (ports.dataset.list !== list) {
      ports.dataset.list = list;
      ports.innerHTML = s.ports.map((p) => `<option>${esc(p)}</option>`).join("");
    }
    if (s.port && document.activeElement !== ports) ports.value = s.port;
    ports.disabled = s.connected;
    noPort.hidden = s.connected || s.ports.length > 0;
    setLabel(link, s.connected ? "Déconnecter" : "Connecter");
    link.className = s.connected ? "machine" : "ok machine";
    if (conn.dataset.connected !== String(s.connected)) {
      conn.dataset.connected = String(s.connected);
      if (!s.connected && !conn.open) {
        conn.dataset.quiet = "1";
        conn.open = true;
      }
    }
  });
  c.appendChild(conn);

  // Déplacement, in the screen's order: mode, steps and feeds, the pad, then the shortcuts.
  const pad = document.createElement("div");
  pad.className = "pad";
  // Cancels a manual move (GRBL jog cancel); STOP is the header's.
  const stopJog = button("Annuler", { action: "jog_stop" }, (s) => s.connected, "machine");
  stopJog.title = "Annuler le déplacement manuel";
  stopJog.style.gridColumn = 2;
  stopJog.style.gridRow = 2;
  pad.append(
    jogButton("X− Y+", "upleft", -1, 1, 0, "xy", 1, 1),
    jogButton("Y+", "up", 0, 1, 0, "y", 2, 1),
    jogButton("X+ Y+", "upright", 1, 1, 0, "xy", 3, 1),
    jogButton("X−", "left", -1, 0, 0, "x", 1, 2),
    stopJog,
    jogButton("X+", "right", 1, 0, 0, "x", 3, 2),
    jogButton("X− Y−", "downleft", -1, -1, 0, "xy", 1, 3),
    jogButton("Y−", "down", 0, -1, 0, "y", 2, 3),
    jogButton("X+ Y−", "downright", 1, -1, 0, "xy", 3, 3),
    jogButton("Z+", "up", 0, 0, 1, "z zup", 5, 1),
    textOf("zlabel", "Z"),
    jogButton("Z−", "down", 0, 0, -1, "z zdown", 5, 3),
  );
  const modes = document.createElement("div");
  modes.className = "modes";
  modes.setAttribute("role", "group");
  modes.setAttribute("aria-label", "Mode de déplacement");
  const modeBtns = [["Pas à pas", false], ["Continu (maintenir)", true]].map(([label, cont]) => {
    const b = document.createElement("button");
    b.textContent = label;
    b.onclick = () => {
      jogState.continuous = cont;
      modeBtns.forEach((x, i) => {
        x.classList.toggle("sel", i === (cont ? 1 : 0));
        x.setAttribute("aria-pressed", String(i === (cont ? 1 : 0)));
      });
    };
    modes.appendChild(b);
    return b;
  });
  modeBtns[0].classList.add("sel");
  modeBtns[0].setAttribute("aria-pressed", "true");
  const zHint = textOf("hint");
  renderHooks.push((s) => (zHint.textContent = s.rates[2] > 0 ? `Vitesse Z limitée à ${grp(s.rates[2])} mm/min ($112), XY à ${grp(Math.min(s.rates[0], s.rates[1]))} mm/min ($110/$111).` : ""));
  c.appendChild(
    panel(
      "Déplacement",
      modes,
      textOf("label", "Pas XY (mm)"),
      stepper("Pas XY", STEPS, () => jogState.xy.step, (v) => (jogState.xy.step = v)),
      textOf("label", "Pas Z (mm)"),
      stepper("Pas Z", STEPS, () => jogState.z.step, (v) => (jogState.z.step = v)),
      textOf("label", "Vitesse XY (mm/min)"),
      stepper("Vitesse XY", FEEDS_XY, () => jogState.xy.feed, (v) => (jogState.xy.feed = v), () => feedCap("xy")),
      textOf("label", "Vitesse Z (mm/min)"),
      stepper("Vitesse Z", FEEDS_Z, () => jogState.z.feed, (v) => (jogState.z.feed = v), () => feedCap("z")),
      zHint,
      pad,
      rowOf(
        button("Z en haut", { action: "goto", to: "z_top" }, can.cmd, "", "zup"),
        button("Aller à X0 Y0", { action: "goto", to: "xy0" }, can.cmd, "", "target"),
        button("Aller à Z0", { action: "goto", to: "z0" }, can.cmd, "", "zdown"),
      ),
      keysHint(),
    ),
  );

  const homing = (s) => can.manual(s) && [KIND.idle, KIND.alarm].includes(s.state_kind);
  c.appendChild(
    foldPanel(
      "Prise d'origine (fins de course)",
      rowOf(
        button("Prise d'origine ($H)", { action: "home" }, homing, "machine", "home"),
        Object.assign(button("Origine Z ($HZ)", { action: "home_z" }, homing, "machine", "zup"), { id: "home-z" }),
        button("Déverrouiller ($X)", { action: "unlock" }, (s) => can.manual(s) && s.state_kind === KIND.alarm, "", "unlock"),
      ),
    ),
  );

  const fields = [["plate", "Épaisseur de la plaque (mesurée au pied à coulisse)", "mm"], ["depth", "Descente maximale", "mm"], ["feed", "Vitesse de palpage", "mm/min"], ["retract", "Dégagement après contact", "mm"]];
  const form = fieldsOf(
    ...fields.map(([k, l, u], i) => {
      const input = Object.assign(document.createElement("input"), { inputMode: "decimal" });
      input.dataset.k = k;
      return field(l, input, u, i === 0 || i === 3);
    }),
  );
  form.querySelectorAll("input").forEach((input, i) => {
    input.onchange = () => {
      // Empty or unreadable field: +"" would be 0, an accepted plate thickness. The screen refuses it too.
      const v = num(input.value);
      if (input.value.trim() === "" || Number.isNaN(v)) {
        toast("Valeur invalide : tape un nombre, par exemple 19,6.");
        input.value = snap.settings[i];
        return;
      }
      act({ action: "set_setting", field: input.dataset.k, value: v });
    };
  });
  renderHooks.push((s) => form.querySelectorAll("input").forEach((input, i) => document.activeElement !== input && (input.value = s.settings[i])));
  const contact = document.createElement("div");
  contact.className = "light";
  contact.setAttribute("role", "status");
  contact.innerHTML = `<span class="t"></span>`;
  renderHooks.push((s) => {
    contact.firstChild.textContent = s.probe_contact ? "Contact" : "Pas de contact";
    contact.classList.toggle("on", s.probe_contact);
  });
  c.appendChild(
    foldPanel(
      "Palpage Z",
      contact,
      textOf("hint", "Touche la plaque avec la pince : le voyant doit passer au vert. Sinon, vérifie le branchement avant de palper."),
      form,
      rowOf(button("Palper Z", { action: "probe" }, (s) => can.cmd(s) && !s.probe_contact, "primary machine main", "probe")),
    ),
  );

  c.appendChild(levelPanel());
  c.appendChild(surfacingPanel());
  const spindle = foldPanel(
    "Broche",
    rowOf(button("Marche (M3)", { action: "spindle_on", cw: true }, can.cmd, "ok machine", "play"), button("Arrêt (M5)", { action: "spindle_off" }, can.manual, "machine", "cancel")),
    textOf("hint", "Le relais alimente la défonceuse ; sa vitesse se règle à la molette du moteur."),
  );
  renderHooks.push((s) => (spindle.hidden = !s.spindle_relay));
  c.appendChild(spindle);
  c.appendChild(foldPanel("Macros", macrosPanel()));

  // Contrôleur: the test mode toggle, then the reset, destructive and last.
  const check = button("Mode test ($C)", { action: "check_mode" }, (s) => s.connected && !s.job_running && (can.idle(s) || s.check_mode), "", "test");
  renderHooks.push((s) => {
    check.classList.toggle("on", s.check_mode);
    check.setAttribute("aria-pressed", String(s.check_mode));
    setLabel(check, s.check_mode ? "Mode test ($C) : actif" : "Mode test ($C) : inactif");
  });
  const reset = armed(
    button("Réinitialiser", null, (s) => s.connected && !s.job_running && ![KIND.run, KIND.moving].includes(s.state_kind), "destructive", "reset"),
    "Réinitialiser",
    () => ({ action: "reset" }),
  );
  c.appendChild(
    foldPanel(
      "Contrôleur",
      rowOf(check),
      rowOf(reset),
      textOf("hint", "Réinitialiser redémarre GRBL : un mouvement en cours s'arrête net et la position doit être refaite."),
    ),
  );

  // Run bar: the job commands under the view; Pause and STOP are the header's.
  // One resume, as the screen's « Reprendre… / à une ligne »: the tool change has its own in the header.
  const resumeAt = button("", async () => {
    // The program shown at the click: a load during the dialog makes the resume refused.
    const load = snap.load_id;
    const n = await ask({
      title: "Reprendre à une ligne",
      text: `Ligne n° : la fraise remonte, va au départ de cette ligne, redescend puis continue.\n${ROUTER_ON}`,
      value: String((snap.resume_hint ?? 0) + 1),
      ok: "Reprendre",
      enter: false,
    });
    if (n && +n >= 1) act({ action: "resume_at", line: Math.floor(+n) - 1, load });
    return null;
  }, can.resumeAt, "machine");
  resumeAt.innerHTML = `${icon("play")}<span class="lines"><span>Reprendre…</span><span class="sub">à une ligne</span></span>`;
  const start = button("Démarrer", () => ({ action: "start_job", load: snap.load_id }), can.start, "ok big main", "play");
  renderHooks.push((s) => setLabel(start, s.check_mode ? "Tester" : "Démarrer"));
  $("exec").append(start, resumeAt);
  renderHooks.push((s) => {
    const why = s.job_loaded && !s.job_running && !can.start(s) ? whyDisabled(s) : "";
    $("exec-why").textContent = why;
    $("exec-why").hidden = !why;
  });

  // Corrections: feed around its current value (click = back to 100 %), rapids 25/50/100. No spindle override: the
  // spindle speed is set by the motor's dial.
  const ov = (label, byte) => button(label, { action: "override", byte }, (s) => s.connected);
  // Each override stays on one line with its name: on a phone, « +10 » never lands next to « Rapide ».
  const group = (label, ...els) => {
    const g = document.createElement("div");
    g.className = "ov-group";
    g.setAttribute("role", "group");
    g.setAttribute("aria-label", label);
    g.append(Object.assign(document.createElement("span"), { className: "name", textContent: label }), ...els);
    return g;
  };
  const feedNow = ov(pct(100), 0x90);
  feedNow.classList.add("cur");
  feedNow.title = "Remettre l'avance à 100 %";
  const rapids = [[25, 0x97], [50, 0x96], [100, 0x95]].map(([v, byte]) => [v, ov(pct(v), byte)]);
  renderHooks.push((s) => {
    feedNow.textContent = pct(s.ov[0]);
    for (const [v, b] of rapids) {
      b.classList.toggle("sel", s.ov[1] === v);
      b.setAttribute("aria-pressed", String(s.ov[1] === v));
    }
  });
  const rapidSeg = Object.assign(document.createElement("span"), { className: "seg" });
  rapidSeg.append(...rapids.map(([, b]) => b));
  $("overrides").append(group("Avance", ov("−10", 0x92), ov("−1", 0x94), feedNow, ov("+1", 0x93), ov("+10", 0x91)), group("Rapide", rapidSeg));

  // G-code input
  const input = document.createElement("input");
  input.placeholder = "G-code…";
  input.title = "Entrée : envoyer. ↑ / ↓ : commandes précédentes.";
  input.setAttribute("aria-label", "Commande G-code");
  const hist = { lines: JSON.parse(store.get("cnc-mdi-history") || "[]"), at: 0 };
  hist.at = hist.lines.length;
  input.onkeydown = async (e) => {
    if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      e.preventDefault();
      hist.at = Math.max(0, Math.min(hist.lines.length, hist.at + (e.key === "ArrowUp" ? -1 : 1)));
      input.value = hist.lines[hist.at] ?? "";
      return;
    }
    const line = input.value.trim();
    if (e.key !== "Enter" || !line || !(await act({ action: "mdi", line }))) return;
    if (hist.lines.at(-1) !== line) hist.lines = [...hist.lines, line].slice(-50);
    store.set("cnc-mdi-history", JSON.stringify(hist.lines));
    hist.at = hist.lines.length;
    input.value = "";
  };
  guard(input, can.manual);
  const queries = rowOf(...[["Réglages ($$)", "$$"], ["Décalages ($#)", "$#"], ["État G ($G)", "$G"], ["Version ($I)", "$I"]].map(([label, q]) => button(label, { action: "mdi", line: q }, can.manual)));
  queries.classList.add("queries");
  const softLimits = Object.assign(document.createElement("div"), { id: "soft-limits", className: "warning-box", hidden: true });
  $("mdi").append(softLimits, rowOf(input), queries);
}

setupControls();

// --- 3D view: the job's toolpath, or the preview of a listed file ---
const view = new View3D(document.querySelector("#view canvas"));
const viewState = { jobId: -1, preview: null, seq: 0 };
/** The raw G-code file, parsed here: `start` is the tool position the first move leaves from. Only the latest
 * request is drawn: a big file answering late must not replace the program asked for after it. */
async function loadInto(url, start) {
  const n = ++viewState.seq;
  $("view-busy").hidden = false;
  const { ok, tp } = await parseFile(url, { kind: "view", start });
  if (n !== viewState.seq) return;
  $("view-busy").hidden = true;
  if (!ok) return toast("Parcours illisible : le fichier n'a pas pu être lu. Recharge la page ou choisis-le à nouveau.");
  view.load(tp);
}
async function showPreview(url, name) {
  viewState.preview = name;
  view.setDone(null);
  view.setTool(null);
  $("view-empty").hidden = true;
  await loadInto(url);
  drawViewTitle();
}
function showJob() {
  viewState.preview = null;
  viewState.jobId = -1;
  if (snap) onViewState(snap);
  drawViewTitle();
}
function drawViewTitle() {
  const t = $("view-title");
  if (viewState.preview) {
    t.hidden = false;
    t.innerHTML = `<span>Aperçu : <b>${esc(viewState.preview)}</b></span><button>Revenir à l'usinage</button>`;
    t.querySelector("button").onclick = () => {
      showJob();
      for (const f of [gcodes, usb]) f.redraw();
    };
  } else t.hidden = true;
}
function onViewState(s) {
  if (viewState.preview) return;
  $("view-empty").hidden = s.job_loaded;
  if (s.job_id !== viewState.jobId) {
    viewState.jobId = s.job_id;
    if (!s.job_loaded) view.load(null);
    else loadInto("/api/job/file", s.wpos).then(() => onViewState(snap));
  }
  view.setEnvelope(s.envelope);
  view.setDoneLine(s.job_running || s.progress > 0 ? s.exec_line : null);
  view.setTool(s.connected ? s.wpos : null);
}
renderHooks.push(onViewState);
// Presets are one-shot moves of the camera, not a mode: no selected segment.
["Dessus", "3D", "Face"].forEach((label, i) => {
  const b = document.createElement("button");
  b.textContent = label;
  b.onclick = () => view.preset(i);
  $("view-presets").appendChild(b);
});
{
  // Rotate or pan with one finger, as the screen's Pivoter / Déplacer (right button or Shift pans with a mouse).
  const modes = ["Pivoter", "Déplacer"].map((label, i) => {
    const b = document.createElement("button");
    b.textContent = label;
    b.onclick = () => {
      view.panMode = i === 1;
      modes.forEach((x, k) => {
        x.classList.toggle("sel", k === i);
        x.setAttribute("aria-pressed", String(k === i));
      });
    };
    return b;
  });
  modes[0].classList.add("sel");
  modes[0].setAttribute("aria-pressed", "true");
  $("view-modes").append(...modes);
  const zoom = (f, name, iconName) => {
    const b = button("", () => (view.zoom(f), null), null, "", iconName);
    b.setAttribute("aria-label", name);
    b.title = name;
    return b;
  };
  const fit = button("Ajuster", () => (view.fit(), null), null, "", "target");
  fit.title = "Recadrer sur le parcours";
  $("view-tools").append(zoom(0.8, "Zoom arrière", "zoom_out"), zoom(1.25, "Zoom avant", "zoom_in"), fit);
}
$("view-empty-open").onclick = () => {
  openTab("gcodes");
  reveal($("tabs"));
};
drawViewTitle();

const gcodes = fileBrowser("gcodes");
const usb = fileBrowser("usb");
renderHooks.push((s) => gcodes.onState(s), (s) => usb.onState(s));
addTab("gcodes", "Fichiers", (el) => gcodes.show(el));
addTab("usb", "Clé USB", (el) => usb.show(el));

// --- History ---
const historyTab = (() => {
  let body = null;
  let rev = -1;
  const fmtSecs = (s) => (s >= 3600 ? `${Math.floor(s / 3600)} h ${String(Math.floor((s % 3600) / 60)).padStart(2, "0")} min` : `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, "0")} s`);
  async function reload() {
    if (!body || currentTab !== "history") return;
    if (!body.firstChild) body.innerHTML = `<p class="dim">Chargement…</p>`;
    const list = await fetch("/api/history").then((r) => r.json()).catch(() => ({ error: "Écran injoignable : historique non lu." }));
    if (!Array.isArray(list)) {
      body.innerHTML = `<p class="err-text">${esc(list.error || "Historique illisible")}</p>`;
      return;
    }
    body.innerHTML = list.length
      ? `<table class="files"><thead><tr><th>Fichier</th><th>Début</th><th>Durée</th><th>Fin</th><th></th></tr></thead><tbody>${list
          .map(
            (r) => `<tr><td>${esc(r.file)}</td><td>${fmtDate(r.start)}</td><td>${fmtSecs(r.seconds)}</td>
            <td class="${r.result === "terminé" ? "" : "err"}">${esc(r.result)}${r.reason ? ` : ${esc(r.reason)}` : ""}${r.line ? ` (ligne ${r.line})` : ""}</td>
            <td class="act">${r.result !== "terminé" ? `<button data-start="${r.start}">Recharger et reprendre…</button>` : ""}</td></tr>`,
          )
          .join("")}</tbody></table>`
      : `<p class="dim">Aucun usinage enregistré.</p>`;
    for (const b of body.querySelectorAll("button[data-start]")) {
      b.onclick = async () => {
        const r = await fetch("/api/history/reload", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ start: +b.dataset.start }) });
        const j = await r.json().catch(() => ({}));
        if (!r.ok) return toast(j.error || `Erreur ${r.status}`);
        // Line checked by the server against the file's content: none if it was regenerated.
        const n = await ask({ title: "Fichier rechargé : reprendre à la ligne", text: ROUTER_ON, value: String(j.resume_line ?? ""), ok: "Reprendre", enter: false });
        if (n && +n >= 1) act({ action: "resume_at", line: Math.floor(+n) - 1, load: j.load });
      };
    }
  }
  renderHooks.push((s) => {
    if (s.history_rev !== rev) {
      rev = s.history_rev;
      reload();
    }
  });
  return {
    show(el) {
      body = el;
      el.ondragover = el.ondrop = null;
      reload();
    },
  };
})();
addTab("history", "Historique", (el) => historyTab.show(el));

setupHeader();
setupConsoleTools();
connectEvents();
