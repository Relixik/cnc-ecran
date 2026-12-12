"use strict";
// Wireframe 3D view of the toolpath (same orthographic projection as the screen, toolpath.rs).

const VIEW_PRESETS = [[0, 0], [-30, 55], [0, 90]]; // top, 3D, front (yaw, pitch in degrees)
const CUT_LOW = [0x1e, 0x6f, 0xd0];
const CUT_HIGH = [0x9c, 0xe0, 0xff];
const Z_BINS = 8;
// Done moves in orange: red is the accent colour of the page.
const DONE = "#ffa726";
const AXES = ["#ef5350", "#66bb6a", "#42a5f5"];
const GRID_MM = 10;

class View3D {
  constructor(canvas) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.tp = null;
    this.segs = null; // Float32Array: ax ay az bx by bz per segment
    this.rapid = null; // Uint8Array
    this.count = 0;
    this.min = [-50, -50, -10];
    this.max = [50, 50, 10];
    this.yaw = -30;
    this.pitch = 55;
    this.scale = 1;
    this.center = [0, 0, 0];
    this.pan = [0, 0];
    this.done = null;
    this.tool = null;
    this.envelope = null;
    this.setupInput();
    new ResizeObserver(() => this.fit()).observe(canvas);
  }

  /** Shows a toolpath read by `GCODE.parse` (null: nothing). */
  load(tp) {
    this.tp = tp;
    this.count = tp ? tp.count : 0;
    this.segs = tp && tp.count ? tp.segs : null;
    this.rapid = tp ? tp.rapid : null;
    if (tp && tp.count) {
      this.min = tp.min;
      this.max = tp.max;
    }
    this.done = null;
    this.fit();
  }

  /** Moves of the lines before `line` (cleaned-line index) drawn as done; null: none. */
  setDoneLine(line) {
    if (line == null || !this.tp) return this.setDone(null);
    const l = this.tp.line;
    let lo = 0;
    let hi = this.count;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (l[mid] < line) lo = mid + 1;
      else hi = mid;
    }
    this.setDone(lo);
  }

  setDone(i) {
    if (i !== this.done) {
      this.done = i;
      this.draw();
    }
  }
  setTool(p) {
    const same = p && this.tool && p.every((v, k) => Math.abs(v - this.tool[k]) < 1e-3);
    if (!same && (p || this.tool)) {
      this.tool = p;
      this.draw();
    }
  }
  /** Machine travel in work coordinates ([min, max]), drawn as a dashed box; null: unknown. */
  setEnvelope(env) {
    const key = JSON.stringify(env);
    if (key !== this.envKey) {
      this.envKey = key;
      this.envelope = env;
      this.draw();
    }
  }
  preset(i) {
    [this.yaw, this.pitch] = VIEW_PRESETS[i];
    this.fit();
  }

  rot() {
    const y = (this.yaw * Math.PI) / 180;
    const p = (this.pitch * Math.PI) / 180;
    return [Math.sin(y), Math.cos(y), Math.sin(p), Math.cos(p)];
  }
  static raw([sy, cy, sp, cp], x, y, z) {
    return [x * cy - y * sy, (x * sy + y * cy) * cp + z * sp];
  }

  /** Fits the toolpath's extent in the canvas, like `View::fit`. */
  fit() {
    const { width: w, height: h } = this.resize();
    const c = [0, 1, 2].map((k) => (this.min[k] + this.max[k]) / 2);
    const r = this.rot();
    let lo = [Infinity, Infinity];
    let hi = [-Infinity, -Infinity];
    for (let i = 0; i < 8; i++) {
      const [x, y] = View3D.raw(r, (i & 1 ? this.max[0] : this.min[0]) - c[0], (i & 2 ? this.max[1] : this.min[1]) - c[1], (i & 4 ? this.max[2] : this.min[2]) - c[2]);
      lo = [Math.min(lo[0], x), Math.min(lo[1], y)];
      hi = [Math.max(hi[0], x), Math.max(hi[1], y)];
    }
    this.scale = 0.88 * Math.min(w / Math.max(hi[0] - lo[0], 1), h / Math.max(hi[1] - lo[1], 1));
    this.center = c;
    this.pan = [(-(lo[0] + hi[0]) / 2) * this.scale, ((lo[1] + hi[1]) / 2) * this.scale];
    this.draw();
  }

  resize() {
    const dpr = window.devicePixelRatio || 1;
    const w = Math.max(1, Math.round(this.canvas.clientWidth * dpr));
    const h = Math.max(1, Math.round(this.canvas.clientHeight * dpr));
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    return { width: w, height: h };
  }

  /** One paint per frame: each state redraws the whole toolpath, and several changes come with one state. */
  draw() {
    this.frame ||= requestAnimationFrame(() => {
      this.frame = 0;
      this.paint();
    });
  }

  paint() {
    const { ctx, canvas } = this;
    const w = canvas.width;
    const h = canvas.height;
    ctx.fillStyle = "#161616";
    ctx.fillRect(0, 0, w, h);
    if (!this.segs) return;
    const r = this.rot();
    const cx = w / 2 + this.pan[0];
    const cy = h / 2 + this.pan[1];
    const [c0, c1, c2] = this.center;
    const s = this.scale;
    const P = (x, y, z) => {
      const [px, py] = View3D.raw(r, x - c0, y - c1, z - c2);
      return [cx + px * s, cy - py * s];
    };
    // One path per colour: rapids, done, and 8 height bands for cutting moves.
    const zlo = this.min[2];
    const span = Math.max(this.max[2] - zlo, 1e-3);
    const dpr = window.devicePixelRatio || 1;
    this.drawGrid(P, dpr);
    const paths = { rapid: new Path2D(), done: new Path2D(), bins: Array.from({ length: Z_BINS }, () => new Path2D()) };
    const seg = this.segs;
    const done = this.done ?? -1;
    for (let i = 0; i < this.count; i++) {
      const o = i * 6;
      const a = P(seg[o], seg[o + 1], seg[o + 2]);
      const b = P(seg[o + 3], seg[o + 4], seg[o + 5]);
      let p;
      if (this.rapid[i]) p = paths.rapid;
      else if (i < done) p = paths.done;
      else {
        const t = ((seg[o + 2] + seg[o + 5]) / 2 - zlo) / span;
        p = paths.bins[Math.min(Z_BINS - 1, Math.max(0, Math.floor(t * Z_BINS)))];
      }
      p.moveTo(a[0], a[1]);
      p.lineTo(b[0], b[1]);
    }
    ctx.lineWidth = dpr;
    ctx.setLineDash([4 * dpr, 4 * dpr]);
    ctx.strokeStyle = "rgba(128,128,128,0.6)";
    ctx.stroke(paths.rapid);
    ctx.setLineDash([]);
    paths.bins.forEach((p, k) => {
      const t = (k + 0.5) / Z_BINS;
      ctx.strokeStyle = `rgb(${CUT_LOW.map((v, j) => Math.round(v + (CUT_HIGH[j] - v) * t)).join(",")})`;
      ctx.stroke(p);
    });
    ctx.lineWidth = 1.5 * dpr;
    ctx.strokeStyle = DONE;
    ctx.stroke(paths.done);
    this.drawAxes(P, dpr);
    if (this.tool) {
      const [x, y, z] = this.tool;
      const tip = P(x, y, z);
      const top = P(x, y, z + 20 / s);
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 3 * dpr;
      ctx.beginPath();
      ctx.moveTo(tip[0], tip[1]);
      ctx.lineTo(top[0], top[1]);
      ctx.stroke();
      ctx.fillStyle = "#d41216";
      ctx.beginPath();
      ctx.arc(tip[0], tip[1], 4 * dpr, 0, 2 * Math.PI);
      ctx.fill();
    }
  }

  /** 10 mm grid on the Z0 plane around the toolpath, and the machine travel as a dashed box. */
  drawGrid(P, dpr) {
    const { ctx } = this;
    const lo = [0, 1].map((k) => Math.floor(Math.min(0, this.min[k]) / GRID_MM) * GRID_MM - GRID_MM);
    const hi = [0, 1].map((k) => Math.ceil(Math.max(0, this.max[k]) / GRID_MM) * GRID_MM + GRID_MM);
    const grid = new Path2D();
    for (let x = lo[0]; x <= hi[0]; x += GRID_MM) {
      grid.moveTo(...P(x, lo[1], 0));
      grid.lineTo(...P(x, hi[1], 0));
    }
    for (let y = lo[1]; y <= hi[1]; y += GRID_MM) {
      grid.moveTo(...P(lo[0], y, 0));
      grid.lineTo(...P(hi[0], y, 0));
    }
    ctx.lineWidth = dpr;
    ctx.strokeStyle = "rgba(255,255,255,0.06)";
    ctx.stroke(grid);
    if (!this.envelope) return;
    const [a, b] = this.envelope;
    const box = new Path2D();
    const c = [[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]];
    for (const z of [a[2], b[2]]) {
      box.moveTo(...P(c[3][0], c[3][1], z));
      for (const [x, y] of c) box.lineTo(...P(x, y, z));
    }
    for (const [x, y] of c) {
      box.moveTo(...P(x, y, a[2]));
      box.lineTo(...P(x, y, b[2]));
    }
    ctx.setLineDash([6 * dpr, 6 * dpr]);
    ctx.strokeStyle = "rgba(160,160,160,0.45)";
    ctx.stroke(box);
    ctx.setLineDash([]);
  }

  /** X / Y / Z at the work origin, with a fixed length on screen like the screen's view. */
  drawAxes(P, dpr) {
    const { ctx } = this;
    const o = P(0, 0, 0);
    ctx.lineWidth = 2 * dpr;
    AXES.forEach((color, k) => {
      const t = P(k === 0 ? 1 : 0, k === 1 ? 1 : 0, k === 2 ? 1 : 0);
      const len = Math.hypot(t[0] - o[0], t[1] - o[1]);
      if (len < 1e-6) return;
      const f = (34 * dpr) / len;
      ctx.strokeStyle = color;
      ctx.beginPath();
      ctx.moveTo(o[0], o[1]);
      ctx.lineTo(o[0] + (t[0] - o[0]) * f, o[1] + (t[1] - o[1]) * f);
      ctx.stroke();
    });
  }

  setupInput() {
    const c = this.canvas;
    let drag = null;
    c.addEventListener("contextmenu", (e) => e.preventDefault());
    c.addEventListener("pointerdown", (e) => {
      c.setPointerCapture(e.pointerId);
      drag = { x: e.clientX, y: e.clientY, pan: e.button === 2 || e.shiftKey };
    });
    c.addEventListener("pointermove", (e) => {
      if (!drag) return;
      const dx = e.clientX - drag.x;
      const dy = e.clientY - drag.y;
      drag.x = e.clientX;
      drag.y = e.clientY;
      if (drag.pan) {
        const dpr = window.devicePixelRatio || 1;
        this.pan = [this.pan[0] + dx * dpr, this.pan[1] + dy * dpr];
      } else {
        this.yaw -= dx * 0.4;
        this.pitch = Math.min(90, Math.max(0, this.pitch + dy * 0.4));
      }
      this.draw();
    });
    c.addEventListener("pointerup", () => (drag = null));
    c.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const f = e.deltaY < 0 ? 1.15 : 1 / 1.15;
        this.scale *= f;
        this.pan = [this.pan[0] * f, this.pan[1] * f];
        this.draw();
      },
      { passive: false },
    );
  }
}
