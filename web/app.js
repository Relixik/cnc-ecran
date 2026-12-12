"use strict";
// Web interface of the CNC screen: live state (SSE) and actions (POST /api/action).

const $ = (id) => document.getElementById(id);
// A browser blocking site data throws on any storage access: the page, and its STOP, must work without it.
const store = {
  get: (k) => { try { return localStorage.getItem(k); } catch { return null; } },
  set: (k, v) => { try { localStorage.setItem(k, v); } catch {} },
};
const KIND = { idle: 1, run: 2, hold: 3, alarm: 4, moving: 5 };
// Pill colour per GRBL state, so the pill shows the controller's own state.
const STATE_COLORS = { Idle: "var(--success)", Run: "var(--info)", Hold: "var(--warning)", Door: "var(--warning)", Jog: "var(--purple)", Home: "var(--purple)", Alarm: "var(--error)", Check: "var(--info)" };
let snap = null;

function icon(name) {
  const d = ICONS[name];
  return d ? `<svg class="i" viewBox="0 0 24 24"><path d="${d}"/></svg>` : "";
}
function esc(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}
function toast(text) {
  const t = $("toast");
  t.textContent = text;
  t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (t.hidden = true), 4000);
}
const num = (text) => parseFloat(String(text).trim().replace(",", "."));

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
  return (url, { kind, start, withDuration, rates, accel } = {}) =>
    new Promise((resolve) => {
      const id = ++next;
      waiting.set(id, resolve);
      worker.postMessage({ id, kind, url, start, withDuration, rates, accel });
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

// Wired before anything else can throw; `setupHeader` adds its greying later.
$("stop").onclick = () => act({ action: "stop" });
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
  if (!s.connected) return "Machine non connectée";
  if (s.job_running && !s.job_suspended) return "Usinage en cours";
  if (s.state_kind === KIND.alarm) return "Alarme : déverrouille ($X) d'abord";
  if (s.state_kind !== KIND.idle) return `Machine occupée (${s.state_label})`;
  if (!s.job_loaded) return "Aucun programme chargé";
  if (s.job_warning) return "Contrôle de course : voir l'avertissement orange";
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
const confirmed = (question, action) => () => (confirm(question) ? action : null);
// The 4040-PRO MAX router has its own power switch: the screen cannot turn it back on after a tool change.
const ROUTER_ON = "La défonceuse tourne ?\nElle a son propre interrupteur : rallume-la avant de reprendre l'usinage.";

// --- Pop-up menus ---
let openMenu = null;
function closeMenu() {
  if (openMenu) openMenu.remove();
  openMenu = null;
}
/** `items`: [{ label, run, disabled, cls }], shown under `anchor`. */
function popupMenu(anchor, items) {
  closeMenu();
  const m = document.createElement("div");
  m.className = "menu";
  for (const it of items) {
    const b = document.createElement("button");
    b.textContent = it.label;
    if (it.cls) b.className = it.cls;
    b.disabled = !!it.disabled;
    b.onclick = (e) => {
      e.stopPropagation();
      closeMenu();
      it.run();
    };
    m.appendChild(b);
  }
  document.body.appendChild(m);
  const r = anchor.getBoundingClientRect();
  const top = r.bottom + 4 + m.offsetHeight > innerHeight ? r.top - m.offsetHeight - 4 : r.bottom + 4;
  m.style.left = `${Math.max(8, Math.min(r.left, innerWidth - m.offsetWidth - 8))}px`;
  m.style.top = `${Math.max(8, top)}px`;
  openMenu = m;
}
document.addEventListener("pointerdown", (e) => openMenu && !openMenu.contains(e.target) && closeMenu());
document.addEventListener("scroll", closeMenu, true);
window.addEventListener("resize", closeMenu);

function render(s) {
  snap = s;
  const st = $("state");
  st.textContent = s.connected ? s.state_label : "Déconnecté";
  st.style.background = (s.connected && STATE_COLORS[s.state.split(":")[0]]) || "var(--faint)";
  st.title = s.connected ? `État GRBL : ${s.state}` : "";
  $("unlock").hidden = !(s.connected && s.state_kind === KIND.alarm);
  $("pins").hidden = !s.connected;
  // `$HZ` only when `$I` lists single-axis homing: stock GRBL 1.1h gets stuck in the homing state.
  if ($("home-z")) $("home-z").hidden = !s.home_z;
  if ($("soft-limits")) {
    $("soft-limits").textContent = s.soft_limits_warning;
    $("soft-limits").hidden = !s.soft_limits_warning;
  }
  for (const el of $("pins").children) el.classList.toggle("on", s.pins.includes(el.dataset.pin));

  const ports = $("ports");
  const list = s.ports.join("\n");
  if (ports.dataset.list !== list) {
    ports.dataset.list = list;
    ports.innerHTML = s.ports.map((p) => `<option>${esc(p)}</option>`).join("");
  }
  if (s.port && document.activeElement !== ports) ports.value = s.port;
  ports.disabled = s.connected;
  const link = $("link");
  link.textContent = s.connected ? "Déconnecter" : "Connecter";
  link.className = s.connected ? "" : "ok";
  drawNotice(s);

  axisEls.forEach((el, i) => {
    el.w.textContent = s.wpos[i].toFixed(3);
    el.m.textContent = `MPos ${s.mpos[i].toFixed(3)}`;
  });
  $("feed").textContent = s.feed.toFixed(0);
  $("spindle").textContent = s.spindle.toFixed(0);
  // Without a relay GRBL's spindle output drives nothing: the router has only its own switch.
  $("spindle").parentElement.hidden = !s.spindle_relay;

  $("job-name").textContent = s.job_name || "aucun programme";
  $("job-info").textContent = s.job_info;
  $("job-info").title = s.job_bounds;
  $("level-badge").hidden = !s.level.badge;
  $("level-badge").textContent = s.level.badge;
  $("job-warning").hidden = !s.job_warning;
  $("job-warning").textContent = s.job_warning;
  $("tool-change").hidden = !s.job_suspended;
  $("tool-change-text").textContent = s.tool_change_text;
  $("bar").style.width = `${(s.progress * 100).toFixed(1)}%`;
  $("pct").textContent = `${(s.progress * 100).toFixed(0)} %`;
  $("lines").textContent = s.lines_total ? `ligne ${s.lines_done} / ${s.lines_total}` : "";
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

// --- Message banner: events (interrupted job, errors, actions from the screen), apart from the state pill ---
const notice = { key: null, dismissed: null, actions: [] };
function resumeAtHint() {
  const { load_id: load, resume_hint: line, job_name: name } = snap;
  return confirm(`Reprendre ${name} à la ligne ${line + 1} ?\nLa fraise remonte, va au départ de cette ligne, redescend puis continue.`) && confirm(ROUTER_ON)
    ? { action: "resume_at", line, load }
    : null;
}
/** Rebuilt only when the message or the interrupted job changes; [button, rule] pairs. */
function noticeActions(s) {
  if (s.job_running) return [];
  if (s.job_loaded && s.resume_hint != null) return [[button(`Reprendre à la ligne ${s.resume_hint + 1}`, resumeAtHint, null, "ok", "play"), can.resumeAt]];
  if (s.resume_file) return [[button(`Recharger ${s.resume_file}`, { action: "reload_resume" }, null, "primary", "file"), (x) => !x.job_running]];
  return [];
}
function drawNotice(s) {
  const key = `${s.message}|${s.message_error}|${s.job_running}|${s.job_loaded}|${s.resume_hint}|${s.resume_file}`;
  if (key !== notice.key) {
    notice.key = key;
    notice.actions = noticeActions(s);
    $("notice-text").textContent = s.message;
    $("notice-actions").replaceChildren(...notice.actions.map(([b]) => b));
    $("notice").className = "notice" + (s.message_error ? " error" : "");
  }
  $("notice").hidden = notice.dismissed === key || !(s.message || notice.actions.length);
  for (const [b, rule] of notice.actions) applyRule(b, rule(s), s);
}

/** Console options, remembered in the browser. */
const consoleOpts = { hideOk: store.get("cnc-console-hide-ok") === "1", follow: store.get("cnc-console-follow") !== "0" };
function appendConsole(lines) {
  const c = $("console");
  for (const l of lines) {
    const div = document.createElement("div");
    div.className = `k${l.kind}${l.kind === 0 && l.text === "ok" ? " ok" : ""}`;
    div.textContent = l.text;
    c.appendChild(div);
  }
  while (c.childElementCount > 500) c.firstChild.remove();
  if (consoleOpts.follow) c.scrollTop = c.scrollHeight;
}
function setupConsoleTools() {
  const c = $("console");
  const toggle = (label, key, tip) => {
    const b = document.createElement("button");
    b.textContent = label;
    b.title = tip;
    const draw = () => {
      b.classList.toggle("on", consoleOpts[key]);
      c.classList.toggle("hide-ok", consoleOpts.hideOk);
      if (consoleOpts.follow) c.scrollTop = c.scrollHeight;
    };
    b.onclick = () => {
      consoleOpts[key] = !consoleOpts[key];
      store.set(key === "hideOk" ? "cnc-console-hide-ok" : "cnc-console-follow", consoleOpts[key] ? "1" : "0");
      draw();
    };
    draw();
    return b;
  };
  const clear = button("Effacer", () => (c.replaceChildren(), null), null, "", "cancel");
  clear.title = "Vider la console de cette page (la machine n'est pas touchée)";
  $("console-tools").append(
    toggle("Masquer ok", "hideOk", "Cacher les réponses « ok » de GRBL"),
    toggle("Défilement auto", "follow", "Suivre les nouvelles lignes"),
    clear,
  );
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
  guard($("link"), (s) => !s.job_running && (s.connected || s.ports.length > 0)).onclick = () =>
    act(snap.connected ? { action: "disconnect" } : { action: "connect", port: $("ports").value });
  guard($("unlock"), (s) => can.manual(s) && s.state_kind === KIND.alarm).onclick = () => act({ action: "unlock" });
  guard($("reset"), (s) => s.connected && !s.job_running && ![KIND.run, KIND.moving].includes(s.state_kind)).onclick = () =>
    confirm("Réinitialiser le contrôleur GRBL ?\nUn mouvement en cours s'arrête net.") && act({ action: "reset" });
  guard($("stop"), (s) => s.connected).onclick = () => act({ action: "stop" });
  $("stop").title = "Arrêt immédiat (touche Échap pendant un usinage ou un déplacement)";
  for (const b of document.querySelectorAll("button[data-icon]")) setLabel(b, b.textContent);
  $("notice-close").onclick = () => {
    notice.dismissed = notice.key;
    $("notice").hidden = true;
  };

  const cam = $("camera");
  const camBox = remember($("camera-box"), "Caméra", true);
  cam.onerror = () => {
    cam.hidden = true;
    $("camera-off").hidden = false;
    camBox.dataset.quiet = "1";
    camBox.open = false;
  };
  cam.src = `http://${location.hostname}:8080/stream`;
}

// --- Bottom tabs (files, USB key, history…) ---
const tabs = [];
let currentTab = null;
function addTab(id, label, show) {
  const b = document.createElement("button");
  b.textContent = label;
  b.onclick = () => openTab(id);
  $("tabs").appendChild(b);
  tabs.push({ id, b, show });
  if (!currentTab) openTab(id);
}
function openTab(id) {
  currentTab = id;
  for (const t of tabs) t.b.classList.toggle("on", t.id === id);
  tabs.find((t) => t.id === id).show($("tab-body"));
}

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

// The $110-$122 settings are part of the key: a duration computed with other settings is computed again.
const metaKey = (root, rel, e) => `cnc-meta:${root}:${rel}:${e.size}:${e.modified}:${snap.rates}:${snap.accel}`;
function metaCached(root, rel, e) {
  try {
    return JSON.parse(store.get(metaKey(root, rel, e))) || {};
  } catch {
    return {};
  }
}

function fileBrowser(root) {
  const st = { path: "", sort: "date", desc: false, search: "", entries: [], rev: -1, live: "" };
  const join = (name) => (st.path ? `${st.path}/${name}` : name);
  const q = (p) => `root=${root}&path=${encodeURIComponent(p)}`;
  // Whole real paths: `a.nc` here is not `old/a.nc`, nor `a.nc` on the USB key.
  const norm = (p) => p.replaceAll("\\", "/");
  const inDir = (path, name) => !!path && !!st.dir && norm(path) === `${norm(st.dir)}/${name}`;
  const isBusy = (name) => !!snap && inDir(snap.busy_path, name);
  const isResume = (name) => !!snap && inDir(snap.resume_path, name);
  let body = null;

  async function post(url, data) {
    const r = await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ root, ...data }) });
    const j = await r.json().catch(() => ({}));
    if (!r.ok) toast(j.error || `Erreur ${r.status}`);
    else reload();
    return r.ok;
  }
  async function reload() {
    // Only the last listing asked for is shown: an older one arriving late would pair its rows with the new path.
    const n = (st.seq = (st.seq || 0) + 1);
    const r = await fetch(`/api/files?${q(st.path)}`);
    const j = await r.json().catch(() => ({}));
    if (n !== st.seq) return;
    if (!r.ok) {
      toast(j.error || "Dossier illisible");
      // The rows shown belong to the lost folder: menus would resolve their names against the new path.
      st.entries = [];
      draw();
      if (st.path) {
        st.path = "";
        return reload();
      }
      return;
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
        const { ok, aborted, tp, duration } = await parseFile(`/api/files/download?${q(rel)}`, { kind: "meta", withDuration: true, rates: snap?.rates, accel: snap?.accel });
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
      x.upload.onprogress = (e) => bar && (bar.textContent = `Envoi de ${file.name} : ${Math.round((100 * e.loaded) / e.total)} %`);
      x.onloadend = async () => {
        if (bar) bar.textContent = "";
        const j = JSON.parse(x.responseText || "{}");
        if (x.status === 409 && !replace && j.error === "Le fichier existe déjà") {
          if (confirm(`${file.name} existe déjà. Le remplacer ?`)) return resolve(await upload(file, true));
        } else if (x.status !== 200) toast(j.error || `Erreur ${x.status}`);
        resolve();
      };
      x.send(file);
    });
  }
  function rename(rel, name) {
    const to = prompt("Nouveau nom :", name);
    if (to && to !== name) post("/api/files/rename", { from: rel, to: join(to.trim()) });
  }
  function remove(rel, name, dir) {
    if (confirm(dir ? `Supprimer le dossier ${name} et tout son contenu ?\nC'est définitif.` : `Supprimer ${name} ?\nC'est définitif.`)) post("/api/files/delete", { path: rel });
  }
  function menuFor(anchor, e) {
    const rel = join(e.name);
    const busy = isBusy(e.name);
    const items = e.dir
      ? []
      : [
          { label: "Aperçu", run: () => showPreview(`/api/files/download?${q(rel)}`, e.name) },
          { label: "Télécharger", run: () => (location.href = `/api/files/download?${q(rel)}`) },
        ];
    if (root === "usb" && !e.dir) items.push({ label: "Copier dans gcodes", run: () => post("/api/files/copy", { from: rel, to: "" }) });
    if (root === "gcodes") {
      items.push({ label: busy ? "Renommer (fichier chargé)" : "Renommer", disabled: busy, run: () => rename(rel, e.name) });
      items.push({ label: busy ? "Supprimer (fichier chargé)" : "Supprimer…", disabled: busy, cls: "destructive", run: () => remove(rel, e.name, e.dir) });
    }
    popupMenu(anchor, items);
  }
  function bar() {
    body.innerHTML = `<div class="row files-bar"><span class="crumbs"></span>
        <input class="search" type="search" placeholder="Rechercher…" title="Filtrer par nom">
        <select class="sort" title="Trier par">${Object.entries({ date: "date", name: "nom", size: "taille", dims: "dimensions", duration: "durée" })
          .map(([k, v]) => `<option value="${k}" ${k === st.sort ? "selected" : ""}>${v}</option>`)
          .join("")}</select><button class="dir"></button>
        ${root === "gcodes" ? `<button class="mkdir">Nouveau dossier</button><label class="pick"><input type="file" multiple hidden>Envoyer…</label>` : ""}</div>
      <div class="upload dim"></div>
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
    if (input)
      input.onchange = async () => {
        for (const f of input.files) await upload(f);
        reload();
      };
    const mk = body.querySelector(".mkdir");
    if (mk)
      mk.onclick = () => {
        const name = prompt("Nom du nouveau dossier :");
        if (name) post("/api/files/mkdir", { path: join(name.trim()) });
      };
  }
  function draw() {
    if (!body || currentTab !== root) return;
    if (!body.querySelector(".list")) bar();
    body.querySelector(".crumbs").innerHTML = [`<a data-path="">${root === "usb" ? "Clé USB" : "gcodes"}</a>`]
      .concat(st.path.split("/").filter(Boolean).map((p, i, a) => `<a data-path="${esc(a.slice(0, i + 1).join("/"))}">${esc(p)}</a>`))
      .join(" / ");
    for (const a of body.querySelectorAll(".crumbs a")) a.onclick = () => go(a.dataset.path);
    // Each sort starts in its natural order (newest, A→Z, biggest, longest); the arrow reverses it.
    const dir = body.querySelector(".dir");
    dir.textContent = st.desc ? "↑" : "↓";
    dir.title = st.desc ? "Ordre inversé : cliquer pour l'ordre normal" : "Cliquer pour inverser l'ordre";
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
        const menu = e.dir && root !== "gcodes" ? "" : `<button data-do="menu" title="Plus d'actions">⋯</button>`;
        return `<div class="file" data-i="${i}" title="${e.dir ? "Ouvrir le dossier" : "Clic : aperçu du parcours"}">
          <div class="fmain"><span class="fname">${icon(e.dir ? "files" : "file")} ${esc(e.name)}${isBusy(e.name) ? `<span class="badge">chargé</span>` : ""}${
            isResume(e.name) ? `<span class="badge warn">interrompu L${snap.resume_line + 1}</span>` : ""
          }</span>
          <span class="fmeta">${meta}</span></div>${main}${menu}</div>`;
      })
      .join("");
    const empty = needle ? `Aucun fichier ne contient « ${esc(st.search.trim())} ».` : root === "gcodes" ? "Dossier vide : glisse des fichiers G-code ici." : "Aucun fichier G-code.";
    const list = body.querySelector(".list");
    list.innerHTML = rows || `<p class="dim">${empty}</p>`;
    for (const row of list.querySelectorAll(".file")) {
      const e = sorted[+row.dataset.i];
      const rel = join(e.name);
      row.onclick = () => (e.dir ? go(rel) : showPreview(`/api/files/download?${q(rel)}`, e.name));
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
    reload();
  }
  return {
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
      const machine = `${s.rates}:${s.accel}`;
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
  p.innerHTML = `<h2>${title}</h2>`;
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
function stepper(values, get, set, cap = () => Infinity) {
  const r = rowOf();
  r.classList.add("choice");
  const input = document.createElement("input");
  input.inputMode = "decimal";
  input.title = "Valeur libre";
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
      b.classList.toggle("on", values[i] === get());
      b.disabled = values[i] > c;
    });
    if (document.activeElement !== input) input.value = String(Math.min(get(), c));
  }
  input.onchange = () => {
    const v = num(input.value);
    if (!(v > 0)) {
      toast("Valeur invalide");
    } else {
      if (v > cap()) toast(`Limité à ${cap()} mm/min par la machine`);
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

function jogButton(label, dx, dy, dz, cls, col, row) {
  const b = guard(document.createElement("button"), can.move);
  b.textContent = label;
  b.className = cls;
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
  if (e.key === "Escape") {
    if (openMenu) closeMenu();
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
  if (!k || !document.querySelector(".pad")?.matches(":hover")) return;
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
function setPos(axis) {
  const v = prompt(`Position pièce de ${axis} à définir ici (mm) :`, "0");
  if (v === null || v.trim() === "" || Number.isNaN(num(v))) return null;
  return { action: "set_work", axis, value: num(v) };
}
const axisEls = ["X", "Y", "Z"].map((n) => {
  const row = document.createElement("div");
  row.className = "axis";
  row.innerHTML = `<span class="n ax-${n}">${n}</span><span class="w">0.000</span>`;
  const zero = button("0", { action: "zero", x: n === "X", y: n === "Y", z: n === "Z" }, can.cmd);
  zero.title = `Zéro ${n} : la position actuelle devient ${n}0`;
  const set = button("=", () => setPos(n), can.cmd);
  set.title = `Définir la position pièce de ${n}`;
  const m = document.createElement("span");
  m.className = "m";
  row.append(zero, set, m);
  $("axes").appendChild(row);
  return { w: row.querySelector(".w"), m };
});
for (const w of ["G54", "G55", "G56", "G57", "G58", "G59"]) {
  const b = button(w, { action: "wcs", name: w }, can.cmd);
  b.title = `Repère de travail ${w}`;
  renderHooks.push((s) => b.classList.toggle("on", s.wcs === w));
  $("wcs-select").appendChild(b);
}
{
  const xy = button("Zéro XY", { action: "zero", x: true, y: true, z: false }, can.cmd);
  const xyz = button("Zéro XYZ", () => confirmed(`Zéro XYZ dans ${snap.wcs} : la position actuelle devient l'origine de la pièce sur les trois axes ?`, { action: "zero", x: true, y: true, z: true })(), can.cmd, "destructive");
  renderHooks.push((s) => {
    setLabel(xy, `Zéro XY (${s.wcs})`);
    setLabel(xyz, `Zéro XYZ (${s.wcs})`);
  });
  $("zeros").append(xy, xyz);
}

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
      const del = button("✕", () => (row.remove(), drawAdd(), null), null, "flat");
      del.title = "Retirer cette macro";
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
    box.replaceChildren(list, rowOf(add, save, cancel), textOf("hint", "6 macros au plus. Commandes séparées par « ; », sans accent ni ! ~ ?."));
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

/** Numeric setting input: sent on change, refreshed from the snapshot unless being typed in. */
function settingInput(field, get) {
  const input = document.createElement("input");
  input.inputMode = "decimal";
  input.onchange = () => {
    const v = num(input.value);
    if (input.value.trim() === "" || Number.isNaN(v)) {
      toast("Valeur invalide");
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
  const form = document.createElement("div");
  form.className = "probe";
  for (const [field, label, get] of [["grid_step", "Pas de la grille", (s) => s.level.step], ["grid_margin", "Marge autour de la coupe", (s) => s.level.margin]]) {
    form.append(Object.assign(document.createElement("span"), { textContent: label }), settingInput(field, get), Object.assign(document.createElement("span"), { textContent: "mm" }));
  }
  const zone = textOf("hint");
  const run = textOf("label");
  const map = textOf("map-state");
  const flat = textOf("hint pre");
  const probing = (s) => can.cmd(s) && !s.job_running && s.job_loaded && !s.probe_contact && !s.check_mode;
  const toggle = button("", () => ({ action: "set_leveling", on: !snap.level.on }), (s) => !s.job_running && (s.level.on || [1, 2].includes(s.level.map_kind)));
  renderHooks.push((s) => {
    zone.textContent = s.level.zone;
    run.textContent = s.level.run;
    map.textContent = s.level.map;
    map.className = `map-state k${s.level.map_kind}`;
    flat.textContent = s.level.flat || "Planéité pas encore mesurée.";
    toggle.textContent = s.level.on ? "Autonivelage actif" : "Autonivelage inactif";
    toggle.className = s.level.on ? "ok" : "";
  });
  return foldPanel(
    "Autonivelage PCB",
    form,
    zone,
    rowOf(
      button("Palper la grille", () => ({ action: "probe_grid", load: snap.load_id }), probing, "primary", "probe"),
      button("Contrôle de planéité", () => ({ action: "check_flatness", load: snap.load_id }), probing),
    ),
    run,
    textOf("label", "Carte de hauteurs"),
    map,
    rowOf(toggle, button("Effacer la carte", confirmed("Effacer la carte de hauteurs ?", { action: "clear_map" }), (s) => !s.job_running && s.level.map_kind !== 0)),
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
  const form = document.createElement("div");
  form.className = "probe";
  fields.forEach(([field, label, unit], i) => {
    form.append(Object.assign(document.createElement("span"), { textContent: label }), settingInput(field, (s) => s.surfacing[i]), Object.assign(document.createElement("span"), { textContent: unit }));
  });
  const info = textOf("hint");
  renderHooks.push((s) => (info.textContent = s.surfacing_info));
  return foldPanel(
    "Surfaçage",
    form,
    info,
    rowOf(button("Créer et charger le programme", { action: "surfacing" }, (s) => !s.job_running, "primary", "job")),
    textOf("hint", "Origine X0 Y0 au coin avant gauche de la zone, Z0 sur le point le plus haut de la pièce. Pièce plane des deux côtés : surface une face, retourne la pièce, surface l'autre."),
  );
}

function setupControls() {
  const c = $("controls");
  const pad = document.createElement("div");
  pad.className = "pad";
  pad.title = "Au clavier, souris sur la croix : flèches pour X et Y, Page↑ / Page↓ pour Z";
  const stopJog = button("Stop", { action: "jog_stop" }, (s) => s.connected);
  stopJog.title = "Arrêter le déplacement";
  stopJog.style.gridColumn = 2;
  stopJog.style.gridRow = 2;
  const zLabel = textOf("zlabel", "Z");
  pad.append(
    jogButton("Y+", 0, 1, 0, "y", 2, 1),
    jogButton("X−", -1, 0, 0, "x", 1, 2),
    stopJog,
    jogButton("X+", 1, 0, 0, "x", 3, 2),
    jogButton("Y−", 0, -1, 0, "y", 2, 3),
    jogButton("Z+", 0, 0, 1, "z zup", 5, 1),
    zLabel,
    jogButton("Z−", 0, 0, -1, "z zdown", 5, 3),
  );
  const modes = document.createElement("div");
  modes.className = "modes row";
  const modeBtns = [["Pas à pas", false, "Un appui = un pas"], ["Continu", true, "Bouge tant que le bouton est enfoncé"]].map(([label, cont, tip]) => {
    const b = document.createElement("button");
    b.textContent = label;
    b.title = tip;
    b.onclick = () => {
      jogState.continuous = cont;
      modeBtns.forEach((x, i) => x.classList.toggle("on", i === (cont ? 1 : 0)));
    };
    modes.appendChild(b);
    return b;
  });
  modeBtns[0].classList.add("on");
  const zHint = textOf("hint");
  renderHooks.push((s) => (zHint.textContent = s.rates[2] > 0 ? `Vitesse Z limitée à ${s.rates[2]} mm/min ($112), XY à ${Math.min(s.rates[0], s.rates[1])} mm/min ($110/$111).` : ""));
  const homing = (s) => can.manual(s) && [KIND.idle, KIND.alarm].includes(s.state_kind);
  c.appendChild(
    panel(
      "Déplacements",
      pad,
      modes,
      textOf("label", "Pas XY (mm)"),
      stepper(STEPS, () => jogState.xy.step, (v) => (jogState.xy.step = v)),
      textOf("label", "Pas Z (mm)"),
      stepper(STEPS, () => jogState.z.step, (v) => (jogState.z.step = v)),
      textOf("label", "Vitesse XY (mm/min)"),
      stepper(FEEDS_XY, () => jogState.xy.feed, (v) => (jogState.xy.feed = v), () => feedCap("xy")),
      textOf("label", "Vitesse Z (mm/min)"),
      stepper(FEEDS_Z, () => jogState.z.feed, (v) => (jogState.z.feed = v), () => feedCap("z")),
      zHint,
      keysHint(),
      textOf("label", "Aller à"),
      rowOf(
        button("X0 Y0", { action: "goto", to: "xy0" }, can.cmd),
        button("Z0", { action: "goto", to: "z0" }, can.cmd),
        button("Z en haut", { action: "goto", to: "z_top" }, can.cmd),
      ),
      textOf("label", "Machine"),
      rowOf(
        button("Prise d'origine ($H)", { action: "home" }, homing, "", "home"),
        Object.assign(button("Prise d'origine Z", { action: "home_z" }, homing), { id: "home-z" }),
        button("Déverrouiller ($X)", { action: "unlock" }, (s) => can.manual(s) && s.state_kind === KIND.alarm, "", "unlock"),
      ),
    ),
  );

  const fields = [["plate", "Épaisseur de la plaque", "mm"], ["depth", "Descente maximale", "mm"], ["feed", "Vitesse de palpage", "mm/min"], ["retract", "Dégagement", "mm"]];
  const form = document.createElement("div");
  form.className = "probe";
  form.innerHTML = fields.map(([k, l, u]) => `<span>${l}</span><input data-k="${k}" inputmode="decimal"><span>${u}</span>`).join("");
  form.querySelectorAll("input").forEach((input, i) => {
    input.onchange = () => {
      // Empty or unreadable field: +"" would be 0, an accepted plate thickness. The screen refuses it too.
      const v = num(input.value);
      if (input.value.trim() === "" || Number.isNaN(v)) {
        toast("Valeur invalide");
        input.value = snap.settings[i];
        return;
      }
      act({ action: "set_setting", field: input.dataset.k, value: v });
    };
  });
  renderHooks.push((s) => form.querySelectorAll("input").forEach((input, i) => document.activeElement !== input && (input.value = s.settings[i])));
  const contact = textOf("light");
  renderHooks.push((s) => {
    contact.textContent = s.probe_contact ? "Sonde : contact" : "Sonde : ouverte";
    contact.classList.toggle("on", s.probe_contact);
  });
  c.appendChild(
    foldPanel(
      "Palpage Z",
      form,
      contact,
      textOf("hint", "Test : touche la plaque avec la pince, le voyant doit passer au vert."),
      rowOf(button("Palper Z", { action: "probe" }, (s) => can.cmd(s) && !s.probe_contact, "primary", "probe")),
    ),
  );

  c.appendChild(levelPanel());
  c.appendChild(surfacingPanel());
  const spindle = foldPanel(
    "Broche",
    rowOf(button("Marche", { action: "spindle_on", cw: true }, can.cmd, "ok", "play"), button("Arrêt", { action: "spindle_off" }, can.manual, "", "cancel")),
    textOf("hint", "Vitesse réglée par la molette du moteur."),
  );
  renderHooks.push((s) => (spindle.hidden = !s.spindle_relay));
  c.appendChild(spindle);
  c.appendChild(foldPanel("Macros", macrosPanel()));
  const check = button("Mode test ($C)", { action: "check_mode" }, (s) => s.connected && !s.job_running && (can.idle(s) || s.check_mode), "", "test");
  renderHooks.push((s) => {
    check.classList.toggle("on", s.check_mode);
    setLabel(check, s.check_mode ? "Mode test ($C) : actif" : "Mode test ($C)");
  });
  c.appendChild(foldPanel("Machine", rowOf(check)));

  // Run bar: every job command in one place, under the view.
  const resumeMenu = button("Reprendre…", null, (s) => can.resumeAt(s) || can.toolChange(s));
  resumeMenu.onclick = () =>
    popupMenu(resumeMenu, [
      {
        label: "À une ligne…",
        disabled: !can.resumeAt(snap),
        run: () => {
          // The program shown at the click: a load during the prompt makes the resume refused.
          const load = snap.load_id;
          const n = prompt("Reprendre à la ligne n° (la fraise remonte, va au départ de cette ligne, redescend puis continue) :", String((snap.resume_hint ?? 0) + 1));
          if (n && +n >= 1 && confirm(ROUTER_ON)) act({ action: "resume_at", line: Math.floor(+n) - 1, load });
        },
      },
      { label: "Après changement d'outil", disabled: !can.toolChange(snap), run: () => confirm(ROUTER_ON) && act({ action: "resume_tool_change" }) },
    ]);
  $("exec").append(
    button("Lancer", () => ({ action: "start_job", load: snap.load_id }), can.start, "ok big", "play"),
    Object.assign(button("Pause", { action: "pause" }, can.pause, "", "pause"), { title: "Pause (touche Espace)" }),
    Object.assign(button("Reprise", { action: "resume" }, can.pause, "", "play"), { title: "Reprise (touche Espace)" }),
    button("STOP", { action: "stop" }, (s) => s.connected, "stop", "stop"),
    resumeMenu,
  );
  $("tool-change").appendChild(
    button("Reprendre", confirmed(ROUTER_ON, { action: "resume_tool_change" }), can.toolChange, "primary", "play"),
  );

  // Overrides: feed around its current value (click = back to 100 %), rapids 25/50/100. No spindle override: the
  // spindle speed is set by the motor's dial.
  const ov = (label, byte) => button(label, { action: "override", byte }, (s) => s.connected);
  const feedNow = ov("100 %", 0x90);
  feedNow.classList.add("cur");
  feedNow.title = "Remettre l'avance à 100 %";
  const rapids = [[25, 0x97], [50, 0x96], [100, 0x95]].map(([v, byte]) => [v, ov(`${v} %`, byte)]);
  renderHooks.push((s) => {
    feedNow.textContent = `${s.ov[0]} %`;
    for (const [v, b] of rapids) b.classList.toggle("on", s.ov[1] === v);
  });
  const name = (t) => Object.assign(document.createElement("span"), { className: "name", textContent: t });
  $("overrides").append(name("Avance"), ov("−10", 0x92), ov("−1", 0x94), feedNow, ov("+1", 0x93), ov("+10", 0x91), name("Rapide"), ...rapids.map(([, b]) => b));

  // G-code input
  const input = document.createElement("input");
  input.placeholder = "G-code…";
  input.title = "Entrée : envoyer. ↑ / ↓ : commandes précédentes.";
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
  const queries = rowOf(...["$$", "$#", "$G", "$I"].map((q) => button(q, { action: "mdi", line: q }, can.manual)));
  queries.classList.add("queries");
  const softLimits = Object.assign(document.createElement("div"), { id: "soft-limits", className: "warning", hidden: true });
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
  const { ok, tp } = await parseFile(url, { kind: "view", start });
  if (n !== viewState.seq) return;
  if (!ok) return toast("Parcours illisible");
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
    t.innerHTML = `Aperçu : ${esc(viewState.preview)} <button>Revenir à l'usinage</button>`;
    t.querySelector("button").onclick = showJob;
  } else t.textContent = "Parcours du programme chargé";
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
["Dessus", "3D", "Face"].forEach((label, i) => {
  const b = document.createElement("button");
  b.textContent = label;
  b.onclick = () => view.preset(i);
  $("view-presets").appendChild(b);
});
{
  const fit = button("Ajuster", () => (view.fit(), null), null, "", "target");
  fit.title = "Recadrer sur le parcours";
  $("view-presets").appendChild(fit);
}
$("view-empty-open").onclick = () => {
  openTab("gcodes");
  $("tabs").scrollIntoView({ behavior: "smooth", block: "nearest" });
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
    const list = await fetch("/api/history").then((r) => r.json()).catch(() => []);
    if (!Array.isArray(list)) {
      body.innerHTML = `<p class="err">${esc(list.error || "Historique illisible")}</p>`;
      return;
    }
    body.innerHTML = list.length
      ? `<table class="files"><thead><tr><th>Fichier</th><th>Début</th><th>Durée</th><th>Fin</th><th></th></tr></thead><tbody>${list
          .map(
            (r) => `<tr><td>${esc(r.file)}</td><td>${fmtDate(r.start)}</td><td>${fmtSecs(r.seconds)}</td>
            <td class="${r.result === "terminé" ? "" : "err"}">${esc(r.result)}${r.reason ? ` : ${esc(r.reason)}` : ""}${r.line ? ` (ligne ${r.line})` : ""}</td>
            <td class="act">${r.result !== "terminé" ? `<button data-start="${r.start}">Recharger et reprendre</button>` : ""}</td></tr>`,
          )
          .join("")}</tbody></table>`
      : `<p class="dim">Aucun usinage enregistré.</p>`;
    for (const b of body.querySelectorAll("button[data-start]")) {
      b.onclick = async () => {
        const r = await fetch("/api/history/reload", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ start: +b.dataset.start }) });
        const j = await r.json().catch(() => ({}));
        if (!r.ok) return toast(j.error || `Erreur ${r.status}`);
        // Line checked by the server against the file's content: none if it was regenerated.
        const n = prompt("Fichier rechargé. Reprendre à la ligne n° :", j.resume_line ?? "");
        if (n && +n >= 1 && confirm(ROUTER_ON)) act({ action: "resume_at", line: Math.floor(+n) - 1, load: j.load });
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
