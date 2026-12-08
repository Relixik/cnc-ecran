"use strict";
// Web interface of the CNC screen: live state (SSE) and actions (POST /api/action).

const $ = (id) => document.getElementById(id);
const KIND_COLORS = ["var(--faint)", "var(--success)", "var(--info)", "var(--warning)", "var(--error)", "var(--purple)", "var(--faint)"];
const KIND = { idle: 1, run: 2, hold: 3, alarm: 4, moving: 5 };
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

/** Sends an action; the screen (UI thread) decides. Returns true if accepted. */
async function act(action) {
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

// Same rules as `actions::check` to grey out buttons; the server stays the judge.
const can = {
  manual: (s) => s.connected && (!s.job_running || s.job_suspended),
  idle: (s) => s.state_kind === KIND.idle,
  move: (s) => can.manual(s) && (s.state_kind === KIND.idle || s.state_kind === KIND.moving),
  cmd: (s) => can.manual(s) && can.idle(s),
  pause: (s) => s.connected,
};
// Buttons whose state depends on the machine: [element, rule].
const guarded = [];
function guard(el, rule) {
  guarded.push([el, rule]);
  return el;
}
function button(label, action, rule, cls = "", iconName = "") {
  const b = document.createElement("button");
  b.innerHTML = icon(iconName) + esc(label);
  if (cls) b.className = cls;
  if (action) b.onclick = () => act(typeof action === "function" ? action() : action);
  return rule ? guard(b, rule) : b;
}

function render(s) {
  snap = s;
  const st = $("state");
  st.textContent = s.connected ? s.state_label : "Déconnecté";
  st.style.background = KIND_COLORS[s.connected ? s.state_kind : 0];
  const msg = $("message");
  msg.textContent = s.message;
  msg.className = "message" + (s.message_error ? " error" : "");

  const ports = $("ports");
  const list = s.ports.join("\n");
  if (ports.dataset.list !== list) {
    ports.dataset.list = list;
    ports.innerHTML = s.ports.map((p) => `<option>${esc(p)}</option>`).join("");
  }
  if (s.port && document.activeElement !== ports) ports.value = s.port;

  $("wcs").textContent = s.wcs;
  $("axes").innerHTML = ["X", "Y", "Z"]
    .map((n, i) => `<div class="axis"><span class="n ax-${n}">${n}</span><span class="w">${s.wpos[i].toFixed(3)}</span><span class="m">machine ${s.mpos[i].toFixed(3)}</span></div>`)
    .join("");
  $("feed").textContent = s.feed.toFixed(0);
  $("spindle").textContent = s.spindle.toFixed(0);

  $("job-name").textContent = s.job_name || "aucun programme";
  $("job-info").textContent = s.job_info;
  $("job-warning").hidden = !s.job_warning;
  $("job-warning").textContent = s.job_warning;
  $("tool-change").hidden = !s.job_suspended;
  $("tool-change").textContent = s.tool_change_text;
  $("bar").style.width = `${(s.progress * 100).toFixed(1)}%`;
  $("pct").textContent = `${(s.progress * 100).toFixed(0)} %`;
  $("lines").textContent = s.lines_total ? `${s.lines_done} / ${s.lines_total} lignes` : "-";
  $("elapsed").textContent = s.elapsed;
  $("left").textContent = s.left;
  ["feed", "rapid", "spindle"].forEach((k, i) => ($(`ov-${k}`).textContent = `${s.ov[i]} %`));

  for (const [el, rule] of guarded) el.disabled = !rule(s);
  for (const f of renderHooks) f(s);
}
// The other parts of the page (files, controls, 3D view…) subscribe here.
const renderHooks = [];

function appendConsole(lines) {
  const c = $("console");
  const atBottom = c.scrollTop + c.clientHeight >= c.scrollHeight - 4;
  for (const l of lines) {
    const div = document.createElement("div");
    div.className = `k${l.kind}`;
    div.textContent = l.text;
    c.appendChild(div);
  }
  while (c.childElementCount > 500) c.firstChild.remove();
  if (atBottom) c.scrollTop = c.scrollHeight;
}

function connectEvents() {
  const es = new EventSource("/api/events");
  es.addEventListener("state", (e) => render(JSON.parse(e.data)));
  es.addEventListener("console", (e) => appendConsole(JSON.parse(e.data)));
  // Every stream starts with the server's last 500 console lines.
  es.onopen = () => {
    $("lost").hidden = true;
    $("console").replaceChildren();
  };
  es.onerror = () => {
    $("lost").hidden = false;
    // EventSource gives up for good on an HTTP error (503 when 4 browsers are connected).
    if (es.readyState === EventSource.CLOSED) setTimeout(connectEvents, 3000);
  };
}

function setupHeader() {
  guard($("connect"), (s) => !s.job_running && s.ports.length > 0).onclick = () => act({ action: "connect", port: $("ports").value });
  guard($("disconnect"), (s) => s.connected && !s.job_running).onclick = () => act({ action: "disconnect" });
  guard($("pause"), can.pause).onclick = () => act({ action: "pause" });
  guard($("resume"), can.pause).onclick = () => act({ action: "resume" });
  guard($("stop"), (s) => s.connected).onclick = () => act({ action: "stop" });
  for (const b of document.querySelectorAll("button[data-icon]")) b.innerHTML = icon(b.dataset.icon) + b.innerHTML;

  const cam = $("camera");
  cam.onerror = () => {
    cam.hidden = true;
    $("camera-off").hidden = false;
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
const fmtDims = (d) => (d === undefined ? "…" : d ? d.map((v) => v.toFixed(0)).join(" × ") + " mm" : "–");
const fmtDur = (s) => (s === undefined ? "…" : s === null ? "–" : s >= 3600 ? `${Math.floor(s / 3600)} h ${String(Math.round((s % 3600) / 60)).padStart(2, "0")}` : `${Math.max(1, Math.round(s / 60))} min`);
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
    return JSON.parse(localStorage.getItem(metaKey(root, rel, e))) || {};
  } catch {
    return {};
  }
}

function fileBrowser(root) {
  const st = { path: "", sort: "date", entries: [], rev: -1 };
  const join = (name) => (st.path ? `${st.path}/${name}` : name);
  const q = (p) => `root=${root}&path=${encodeURIComponent(p)}`;
  let body = null;

  async function post(url, data) {
    const r = await fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ root, ...data }) });
    const j = await r.json().catch(() => ({}));
    if (!r.ok) toast(j.error || `Erreur ${r.status}`);
    else reload();
    return r.ok;
  }
  async function reload() {
    const r = await fetch(`/api/files?${q(st.path)}`);
    const j = await r.json().catch(() => ({}));
    if (!r.ok) {
      toast(j.error || "Dossier illisible");
      st.path = "";
      return;
    }
    st.entries = j.entries;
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
        const r = await fetch(`/api/files/download?${q(rel)}`);
        const tp = r.ok ? GCODE.parse(await r.text()) : null;
        const m = tp && tp.count ? { dims: [0, 1, 2].map((k) => tp.max[k] - tp.min[k]), duration: GCODE.duration(tp, snap.rates, snap.accel) } : { dims: null, duration: null };
        Object.assign(e, m);
        localStorage.setItem(metaKey(root, rel, e), JSON.stringify(m));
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
      x.upload.onprogress = (e) => (bar.textContent = `Envoi de ${file.name} : ${Math.round((100 * e.loaded) / e.total)} %`);
      x.onloadend = async () => {
        bar.textContent = "";
        const j = JSON.parse(x.responseText || "{}");
        if (x.status === 409 && !replace && j.error === "Le fichier existe déjà") {
          if (confirm(`${file.name} existe déjà. Le remplacer ?`)) return resolve(await upload(file, true));
        } else if (x.status !== 200) toast(j.error || `Erreur ${x.status}`);
        resolve();
      };
      x.send(file);
    });
  }
  function draw() {
    if (!body || currentTab !== root) return;
    const busy = snap && snap.busy_path;
    const crumbs = [`<a data-path="">${root === "usb" ? "Clé USB" : "gcodes"}</a>`]
      .concat(st.path.split("/").filter(Boolean).map((p, i, a) => `<a data-path="${esc(a.slice(0, i + 1).join("/"))}">${esc(p)}</a>`))
      .join(" / ");
    const rows = [...st.entries]
      .sort((a, b) => b.dir - a.dir || SORTS[st.sort](a, b))
      .map((e) => {
        const actions = e.dir
          ? `<button data-do="open">Ouvrir</button>`
          : `<button data-do="preview">Aperçu</button><button data-do="load" class="primary">Charger</button><button data-do="download">Télécharger</button>` +
            (root === "usb" ? `<button data-do="copy">Copier dans gcodes</button>` : "");
        const edit = root === "gcodes" ? `<button data-do="rename">Renommer</button><button data-do="delete">Supprimer</button>` : "";
        return `<tr data-name="${esc(e.name)}" data-dir="${e.dir}"><td>${icon(e.dir ? "files" : "file")} ${esc(e.name)}</td>
          <td>${e.dir ? "" : fmtSize(e.size)}</td><td>${fmtDate(e.modified)}</td>
          <td>${e.dir ? "" : fmtDims(e.dims)}</td><td>${e.dir ? "" : fmtDur(e.duration)}</td><td class="act">${actions}${edit}</td></tr>`;
      })
      .join("");
    body.innerHTML = `<div class="row files-bar"><span class="crumbs">${crumbs}</span><span class="spacer"></span>
        <label>Tri <select class="sort">${Object.entries({ date: "date", name: "nom", size: "taille", dims: "dimensions", duration: "durée" })
          .map(([k, v]) => `<option value="${k}" ${k === st.sort ? "selected" : ""}>${v}</option>`)
          .join("")}</select></label>
        ${root === "gcodes" ? `<button class="mkdir">Nouveau dossier</button><label class="pick"><input type="file" multiple hidden>Envoyer…</label>` : ""}</div>
      <div class="upload dim"></div>
      <table class="files"><thead><tr><th>Nom</th><th>Taille</th><th>Date</th><th>Dimensions</th><th>Durée</th><th></th></tr></thead>
      <tbody>${rows || `<tr><td colspan="6" class="dim">${root === "gcodes" ? "Dossier vide : glisse des fichiers G-code ici." : "Aucun fichier G-code."}</td></tr>`}</tbody></table>`;
    body.querySelector(".sort").onchange = (e) => {
      st.sort = e.target.value;
      draw();
    };
    for (const a of body.querySelectorAll(".crumbs a")) a.onclick = () => go(a.dataset.path);
    const input = body.querySelector("input[type=file]");
    if (input) input.onchange = async () => {
      for (const f of input.files) await upload(f);
      reload();
    };
    const mk = body.querySelector(".mkdir");
    if (mk) mk.onclick = () => {
      const name = prompt("Nom du nouveau dossier :");
      if (name) post("/api/files/mkdir", { path: join(name.trim()) });
    };
    for (const tr of body.querySelectorAll("tbody tr[data-name]")) {
      const name = tr.dataset.name;
      const rel = join(name);
      const isBusy = busy && busy.replaceAll("\\", "/").endsWith("/" + rel);
      for (const b of tr.querySelectorAll("button")) {
        if (isBusy && ["rename", "delete"].includes(b.dataset.do)) b.disabled = true;
        b.onclick = () => {
          switch (b.dataset.do) {
            case "open": return go(rel);
            case "preview": return showPreview(`/api/files/download?${q(rel)}`, name);
            case "load": return post("/api/files/load", { path: rel });
            case "download": return (location.href = `/api/files/download?${q(rel)}`);
            case "copy": return post("/api/files/copy", { from: rel, to: "" });
            case "rename": {
              const to = prompt("Nouveau nom :", name);
              if (to && to !== name) post("/api/files/rename", { from: rel, to: join(to.trim()) });
              return;
            }
            case "delete":
              if (confirm(tr.dataset.dir === "true" ? `Supprimer le dossier ${name} et tout son contenu ?` : `Supprimer ${name} ?`))
                post("/api/files/delete", { path: rel });
          }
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
    },
  };
}

// --- Controls ---
const STEPS = [0.01, 0.1, 1, 10, 50];
const FEEDS = [100, 500, 1000, 2000, 3000];
const jogState = { step: 1, feed: 1000, continuous: false, timer: null };
const editable = (el) => el && ["INPUT", "SELECT", "TEXTAREA"].includes(el.tagName);

function panel(title, ...children) {
  const p = document.createElement("section");
  p.className = "panel";
  p.innerHTML = `<h2>${title}</h2>`;
  for (const c of children) p.appendChild(c);
  return p;
}
function rowOf(...els) {
  const r = document.createElement("div");
  r.className = "row";
  for (const e of els) r.appendChild(e);
  return r;
}
function choice(values, get, set, fmt = (v) => v) {
  const r = rowOf();
  r.classList.add("choice");
  const draw = () => r.querySelectorAll("button").forEach((b, i) => b.classList.toggle("on", values[i] === get()));
  for (const v of values) {
    const b = document.createElement("button");
    b.textContent = fmt(v);
    b.onclick = () => {
      set(v);
      draw();
    };
    r.appendChild(b);
  }
  draw();
  return r;
}

function jogStart(dx, dy, dz) {
  jogStop();
  act({ action: "jog_start", dx, dy, dz, feed: jogState.feed });
  jogState.timer = setInterval(() => act({ action: "jog_keep" }), 250);
}
function jogStop() {
  if (jogState.timer === null) return;
  clearInterval(jogState.timer);
  jogState.timer = null;
  act({ action: "jog_stop" });
}
function jogStep(dx, dy, dz) {
  act({ action: "jog", dx, dy, dz, step: jogState.step, feed: jogState.feed });
}
// Anything that can lose the release stops a continuous jog.
window.addEventListener("blur", jogStop);
document.addEventListener("visibilitychange", () => document.hidden && jogStop());

function jogButton(label, dx, dy, dz, cls = "") {
  const b = guard(document.createElement("button"), can.move);
  b.textContent = label;
  b.className = "jog " + cls;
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
document.addEventListener("keydown", (e) => {
  const k = KEYS[e.key];
  if (!k || !document.querySelector(".pad")?.matches(":hover")) return;
  if (editable(document.activeElement) || !snap || !can.move(snap)) return;
  e.preventDefault();
  if (e.repeat) return;
  if (jogState.continuous) jogStart(...k);
  else jogStep(...k);
});
document.addEventListener("keyup", (e) => KEYS[e.key] && jogState.continuous && jogStop());

function setupControls() {
  const c = $("controls");
  const pad = document.createElement("div");
  pad.className = "pad";
  pad.append(
    jogButton("Y+", 0, 1, 0, "y"), jogButton("Z+", 0, 0, 1, "z"),
    jogButton("X−", -1, 0, 0, "x"), jogButton("X+", 1, 0, 0, "x"),
    jogButton("Y−", 0, -1, 0, "y"), jogButton("Z−", 0, 0, -1, "z"),
  );
  const cont = document.createElement("label");
  cont.innerHTML = `<input type="checkbox"> Continu (tant que le bouton est enfoncé)`;
  cont.querySelector("input").onchange = (e) => (jogState.continuous = e.target.checked);
  c.appendChild(
    panel(
      "Déplacements",
      pad,
      document.createTextNode("Pas (mm)"),
      choice(STEPS, () => jogState.step, (v) => (jogState.step = v)),
      document.createTextNode("Vitesse (mm/min)"),
      choice(FEEDS, () => jogState.feed, (v) => (jogState.feed = v)),
      cont,
      rowOf(
        button("ALLER À X0 Y0", { action: "goto", to: "xy0" }, can.cmd),
        button("ALLER À Z0", { action: "goto", to: "z0" }, can.cmd),
        button("Z EN HAUT", { action: "goto", to: "z_top" }, can.cmd),
      ),
      rowOf(
        button("ORIGINE $H", { action: "home" }, (s) => can.manual(s) && [KIND.idle, KIND.alarm].includes(s.state_kind), "", "home"),
        button("ORIGINE Z", { action: "home_z" }, (s) => can.manual(s) && [KIND.idle, KIND.alarm].includes(s.state_kind)),
        button("DÉVERROUILLER", { action: "unlock" }, (s) => can.manual(s) && s.state_kind === KIND.alarm, "", "unlock"),
      ),
    ),
  );

  const setPos = (axis) => () => {
    const v = prompt(`Position pièce de ${axis} à définir ici (mm) :`, "0");
    if (v !== null && v.trim() !== "" && !isNaN(+v.replace(",", "."))) act({ action: "set_work", axis, value: +v.replace(",", ".") });
  };
  c.appendChild(
    panel(
      "Zéros",
      rowOf(
        button("ZÉRO X", { action: "zero", x: true, y: false, z: false }, can.cmd),
        button("ZÉRO Y", { action: "zero", x: false, y: true, z: false }, can.cmd),
        button("ZÉRO Z", { action: "zero", x: false, y: false, z: true }, can.cmd),
      ),
      rowOf(button("ZÉRO XY", { action: "zero", x: true, y: true, z: false }, can.cmd), button("ZÉRO XYZ", { action: "zero", x: true, y: true, z: true }, can.cmd)),
      rowOf(...["X", "Y", "Z"].map((a) => guard(Object.assign(document.createElement("button"), { textContent: `${a} = …`, onclick: setPos(a) }), can.cmd))),
      rowOf(...["G54", "G55", "G56", "G57", "G58", "G59"].map((w) => {
        const b = button(w, { action: "wcs", name: w }, can.cmd);
        renderHooks.push((s) => b.classList.toggle("on", s.wcs === w));
        return b;
      })),
    ),
  );

  const fields = [["plate", "Épaisseur de la plaque", "mm"], ["depth", "Descente maximale", "mm"], ["feed", "Vitesse de palpage", "mm/min"], ["retract", "Dégagement", "mm"]];
  const form = document.createElement("div");
  form.className = "probe";
  form.innerHTML = fields.map(([k, l, u]) => `<label>${l}<span><input data-k="${k}" type="number" step="0.01"> ${u}</span></label>`).join("");
  form.querySelectorAll("input").forEach((input, i) => {
    input.onchange = () => {
      // Empty or unreadable field: +"" would be 0, an accepted plate thickness. The screen refuses it too.
      if (input.value.trim() === "" || Number.isNaN(input.valueAsNumber)) {
        toast("Valeur invalide");
        input.value = snap.settings[i];
        return;
      }
      act({ action: "set_setting", field: input.dataset.k, value: input.valueAsNumber });
    };
  });
  renderHooks.push((s) => form.querySelectorAll("input").forEach((input, i) => document.activeElement !== input && (input.value = s.settings[i])));
  const contact = document.createElement("div");
  renderHooks.push((s) => {
    contact.textContent = s.probe_contact ? "Sonde : CONTACT" : "Sonde : ouverte";
    contact.className = s.probe_contact ? "warning" : "dim";
  });
  c.appendChild(panel("Palpage Z", form, contact, rowOf(button("PALPER Z", { action: "probe" }, (s) => can.cmd(s) && !s.probe_contact, "primary", "probe"))));

  c.appendChild(
    panel(
      "Broche",
      rowOf(
        button("MARCHE", { action: "spindle_on", cw: true }, can.cmd, "ok", "play"),
        button("ARRÊT", { action: "spindle_off" }, can.manual, "", "cancel"),
      ),
    ),
  );
  const macros = rowOf();
  let macroList = "";
  renderHooks.push((s) => {
    if (s.macros.join("\n") === macroList) return;
    macroList = s.macros.join("\n");
    macros.innerHTML = "";
    s.macros.forEach((name, index) => macros.appendChild(button(name, { action: "macro", index }, can.cmd)));
    for (const [el, rule] of guarded) el.disabled = !rule(s);
  });
  c.appendChild(panel("Macros", macros));
  c.appendChild(
    panel(
      "Machine",
      rowOf(
        button("MODE TEST $C", { action: "check_mode" }, (s) => s.connected && !s.job_running && (can.idle(s) || s.check_mode)),
        button("RÉINITIALISER", { action: "reset" }, (s) => s.connected && !s.job_running, "", "reset"),
      ),
    ),
  );

  // Job
  const ov = (label, byte) => button(label, { action: "override", byte }, (s) => s.connected);
  $("job-actions").append(
    button("LANCER", () => ({ action: "start_job", load: snap.load_id }), (s) => s.job_loaded && s.connected && (can.idle(s) || s.check_mode) && !s.job_running && !s.job_warning, "ok big", "play"),
    guard(
      Object.assign(document.createElement("button"), {
        textContent: "REPRENDRE À UNE LIGNE",
        onclick: () => {
          // The program shown at the click: a load during the prompt makes the resume refused.
          const load = snap.load_id;
          const n = prompt("Reprendre à la ligne n° (la fraise remonte, va au départ de cette ligne, redescend puis continue) :", String((snap.resume_hint ?? 0) + 1));
          if (n && +n >= 1) act({ action: "resume_at", line: Math.floor(+n) - 1, load });
        },
      }),
      (s) => s.job_loaded && s.connected && can.idle(s) && !s.job_running && !s.check_mode && !s.job_warning,
    ),
    button("REPRENDRE APRÈS CHANGEMENT D'OUTIL", { action: "resume_tool_change" }, (s) => s.job_suspended && can.idle(s), "primary"),
    document.createTextNode("Avance"), ov("−10", 0x92), ov("−1", 0x94), ov("100", 0x90), ov("+1", 0x93), ov("+10", 0x91),
    document.createTextNode("Rapide"), ov("25 %", 0x97), ov("50 %", 0x96), ov("100 %", 0x95),
  );

  // G-code input
  const input = document.createElement("input");
  input.placeholder = "Commande G-code (Entrée pour envoyer)";
  input.onkeydown = async (e) => {
    if (e.key === "Enter" && input.value.trim() && (await act({ action: "mdi", line: input.value }))) input.value = "";
  };
  guard(input, can.manual);
  $("mdi").append(rowOf(input, ...["$$", "$#", "$G", "$I"].map((q) => button(q, { action: "mdi", line: q }, can.manual))));
}

setupControls();

// --- 3D view: the job's toolpath, or the preview of a listed file ---
const view = new View3D(document.querySelector("#view canvas"));
const viewState = { jobId: -1, preview: null };
/** The raw G-code file, parsed here: `start` is the tool position the first move leaves from. */
async function loadInto(url, start) {
  const r = await fetch(url);
  if (!r.ok) return toast("Parcours illisible");
  view.load(GCODE.parse(await r.text(), start));
}
async function showPreview(url, name) {
  viewState.preview = name;
  view.setDone(null);
  view.setTool(null);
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
  if (s.job_id !== viewState.jobId) {
    viewState.jobId = s.job_id;
    if (!s.job_loaded) view.load(null);
    else loadInto("/api/job/file", s.wpos).then(() => onViewState(snap));
  }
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
    body.innerHTML = list.length
      ? `<table class="files"><thead><tr><th>Fichier</th><th>Début</th><th>Durée</th><th>Fin</th><th></th></tr></thead><tbody>${list
          .map(
            (r) => `<tr><td>${esc(r.file)}</td><td>${fmtDate(r.start)}</td><td>${fmtSecs(r.seconds)}</td>
            <td class="${r.result === "terminé" ? "" : "err"}">${esc(r.result)}${r.reason ? ` : ${esc(r.reason)}` : ""}${r.line ? ` (ligne ${r.line})` : ""}</td>
            <td class="act">${r.result !== "terminé" ? `<button data-start="${r.start}" data-line="${r.line ?? ""}">Recharger et reprendre</button>` : ""}</td></tr>`,
          )
          .join("")}</tbody></table>`
      : `<p class="dim">Aucun usinage enregistré.</p>`;
    for (const b of body.querySelectorAll("button[data-start]")) {
      b.onclick = async () => {
        const r = await fetch("/api/history/reload", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ start: +b.dataset.start }) });
        const j = await r.json().catch(() => ({}));
        if (!r.ok) return toast(j.error || `Erreur ${r.status}`);
        const n = prompt("Fichier rechargé. Reprendre à la ligne n° :", b.dataset.line || "");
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
connectEvents();
