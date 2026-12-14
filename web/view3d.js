"use strict";
// Wireframe 3D view of the toolpath (same orthographic projection as the screen, toolpath.rs).

const VIEW_PRESETS = [[0, 0], [-30, 55], [0, 90]]; // top, 3D, front (yaw, pitch in degrees)
const Z_BINS = 8;
const GRID_MM = 10;
/** The `path` and axis colours of DESIGN.md, read from the page's tokens (app.css `:root`). */
const PALETTE = (() => {
  const css = getComputedStyle(document.documentElement);
  const v = (name) => css.getPropertyValue(name).trim();
  const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  return {
    bg: v("--path-bg"),
    grid: v("--path-grid"),
    rapid: v("--path-rapid"),
    // Done moves in the safe green; cuts still to come shade in the running blue.
    done: v("--path-done"),
    cutLow: rgb(v("--path-cut-low")),
    cutHigh: rgb(v("--path-cut-high")),
    tool: v("--path-tool"),
    tip: v("--primary"),
    axes: [v("--ax-x"), v("--ax-y"), v("--ax-z")],
  };
})();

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
    // One finger pans instead of rotating (the page's « Déplacer »).
    this.panMode = false;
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

  /** One paint per frame: several changes come with one state. */
  draw() {
    this.frame ||= requestAnimationFrame(() => {
      this.frame = 0;
      this.paint();
    });
  }

  /** Projection to canvas pixels for the current view. */
  projector() {
    const r = this.rot();
    const cx = this.canvas.width / 2 + this.pan[0];
    const cy = this.canvas.height / 2 + this.pan[1];
    const [c0, c1, c2] = this.center;
    const s = this.scale;
    return (x, y, z) => {
      const [px, py] = View3D.raw(r, x - c0, y - c1, z - c2);
      return [cx + px * s, cy - py * s];
    };
  }

  /**
   * The toolpath is drawn once per view in `base`, and the done moves are added to `doneLayer` as the job goes:
   * redrawing millions of moves at each state would hold the page, and its STOP, for the whole paint.
   */
  paint() {
    const { ctx, canvas } = this;
    const w = canvas.width;
    const h = canvas.height;
    const dpr = window.devicePixelRatio || 1;
    const P = this.projector();
    const key = [w, h, dpr, this.yaw, this.pitch, this.scale, ...this.pan, ...this.center, this.envKey].join();
    if (key !== this.baseKey || this.baseSegs !== this.segs) {
      this.baseKey = key;
      this.baseSegs = this.segs;
      this.base = View3D.layer(this.base, w, h);
      this.paintBase(this.base.getContext("2d"), P, dpr);
      this.doneLayer = View3D.layer(this.doneLayer, w, h);
      this.doneTo = 0;
    }
    const done = this.segs ? Math.min(this.count, Math.max(0, this.done ?? 0)) : 0;
    if (done < this.doneTo) {
      this.doneLayer = View3D.layer(this.doneLayer, w, h);
      this.doneTo = 0;
    }
    if (done > this.doneTo) {
      const path = new Path2D();
      for (let i = this.doneTo; i < done; i++) {
        if (this.rapid[i]) continue;
        const o = i * 6;
        path.moveTo(...P(this.segs[o], this.segs[o + 1], this.segs[o + 2]));
        path.lineTo(...P(this.segs[o + 3], this.segs[o + 4], this.segs[o + 5]));
      }
      const dc = this.doneLayer.getContext("2d");
      dc.lineWidth = 1.5 * dpr;
      dc.strokeStyle = PALETTE.done;
      dc.stroke(path);
      this.doneTo = done;
    }
    ctx.drawImage(this.base, 0, 0);
    ctx.drawImage(this.doneLayer, 0, 0);
    if (this.segs && this.tool) {
      const [x, y, z] = this.tool;
      const tip = P(x, y, z);
      const top = P(x, y, z + 20 / this.scale);
      ctx.strokeStyle = PALETTE.tool;
      ctx.lineWidth = 3 * dpr;
      ctx.beginPath();
      ctx.moveTo(tip[0], tip[1]);
      ctx.lineTo(top[0], top[1]);
      ctx.stroke();
      ctx.fillStyle = PALETTE.tip;
      ctx.beginPath();
      ctx.arc(tip[0], tip[1], 4 * dpr, 0, 2 * Math.PI);
      ctx.fill();
    }
  }

  /** An empty canvas of `w` x `h`, reusing `c` when it has that size. */
  static layer(c, w, h) {
    c ||= document.createElement("canvas");
    if (c.width !== w || c.height !== h) {
      c.width = w;
      c.height = h;
    } else {
      c.getContext("2d").clearRect(0, 0, w, h);
    }
    return c;
  }

  /** Background, grid, travel box, the whole toolpath (one path per colour: rapids and 8 height bands) and axes. */
  paintBase(ctx, P, dpr) {
    ctx.fillStyle = PALETTE.bg;
    ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
    if (!this.segs) return;
    const zlo = this.min[2];
    const span = Math.max(this.max[2] - zlo, 1e-3);
    this.drawGrid(ctx, P, dpr);
    const rapid = new Path2D();
    const bins = Array.from({ length: Z_BINS }, () => new Path2D());
    const seg = this.segs;
    for (let i = 0; i < this.count; i++) {
      const o = i * 6;
      let p;
      if (this.rapid[i]) p = rapid;
      else {
        const t = ((seg[o + 2] + seg[o + 5]) / 2 - zlo) / span;
        p = bins[Math.min(Z_BINS - 1, Math.max(0, Math.floor(t * Z_BINS)))];
      }
      p.moveTo(...P(seg[o], seg[o + 1], seg[o + 2]));
      p.lineTo(...P(seg[o + 3], seg[o + 4], seg[o + 5]));
    }
    ctx.lineWidth = dpr;
    ctx.setLineDash([4 * dpr, 4 * dpr]);
    ctx.strokeStyle = PALETTE.rapid;
    ctx.stroke(rapid);
    ctx.setLineDash([]);
    bins.forEach((p, k) => {
      const t = (k + 0.5) / Z_BINS;
      ctx.strokeStyle = `rgb(${PALETTE.cutLow.map((v, j) => Math.round(v + (PALETTE.cutHigh[j] - v) * t)).join(",")})`;
      ctx.stroke(p);
    });
    this.drawAxes(ctx, P, dpr);
  }

  /** 10 mm grid on the Z0 plane around the toolpath, and the machine travel as a dashed box. */
  drawGrid(ctx, P, dpr) {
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
    ctx.strokeStyle = PALETTE.grid;
    ctx.globalAlpha = 0.5;
    ctx.stroke(grid);
    ctx.globalAlpha = 1;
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
    ctx.strokeStyle = PALETTE.rapid;
    ctx.stroke(box);
    ctx.setLineDash([]);
  }

  /** X / Y / Z at the work origin, with a fixed length on screen like the screen's view. */
  drawAxes(ctx, P, dpr) {
    const o = P(0, 0, 0);
    ctx.lineWidth = 2 * dpr;
    PALETTE.axes.forEach((color, k) => {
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

  /** Zooms by `f` around the view's centre. */
  zoom(f) {
    this.scale *= f;
    this.pan = [this.pan[0] * f, this.pan[1] * f];
    this.draw();
  }

  setupInput() {
    const c = this.canvas;
    let drag = null;
    // Two fingers on a touch screen: pinch to zoom.
    const touches = new Map();
    let pinch = 0;
    const spread = () => {
      const [a, b] = [...touches.values()];
      return Math.hypot(a.x - b.x, a.y - b.y);
    };
    c.addEventListener("contextmenu", (e) => e.preventDefault());
    c.addEventListener("pointerdown", (e) => {
      c.setPointerCapture(e.pointerId);
      touches.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (touches.size === 2) {
        pinch = spread();
        drag = null;
        return;
      }
      drag = { x: e.clientX, y: e.clientY, pan: this.panMode || e.button === 2 || e.shiftKey };
    });
    const lift = (e) => {
      touches.delete(e.pointerId);
      if (touches.size < 2) pinch = 0;
    };
    c.addEventListener("pointerup", lift);
    c.addEventListener("pointercancel", lift);
    c.addEventListener("pointermove", (e) => {
      if (touches.has(e.pointerId)) touches.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (pinch && touches.size === 2) {
        const d = spread();
        if (d > 0) this.zoom(d / pinch);
        pinch = d;
        return;
      }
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
        this.zoom(e.deltaY < 0 ? 1.15 : 1 / 1.15);
      },
      { passive: false },
    );
  }
}
