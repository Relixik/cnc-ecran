"use strict";
// G-code parsing in the browser: port of grbl::clean_line, toolpath::parse_from and
// Toolpath::remaining_times. The CB1 only sends the raw file; keep these in step with the Rust code,
// because the line number the screen publishes (exec_line) indexes the cleaned lines.

const GCODE = (() => {
  /** Line without comments or spaces, upper case; null if empty. A comment ends at the first ")"; an unclosed
   *  "(" or a stray ")" throws: the screen refuses the whole file and shows no preview of it. */
  function clean(line) {
    let out = "";
    let paren = false;
    for (const c of line) {
      if (paren) paren = c !== ")";
      else if (c === "(") paren = true;
      else if (c === ")") throw new Error("stray )");
      else if (c === ";") break;
      else if (/\s/.test(c) || c === "/") continue;
      else out += c >= "a" && c <= "z" ? c.toUpperCase() : c;
    }
    if (paren) throw new Error("unclosed (");
    return out === "" || out === "%" ? null : out;
  }

  function words(l) {
    const out = [];
    let i = 0;
    while (i < l.length) {
      const c = l[i];
      let j = i + 1;
      while (j < l.length && /[0-9.+-]/.test(l[j])) j++;
      const num = l.slice(i + 1, j);
      const v = Number(num);
      if (/[A-Za-z]/.test(c) && num !== "" && !Number.isNaN(v)) out.push([c.toUpperCase(), v]);
      i = Math.max(j, i + 1);
    }
    return out;
  }

  const SKIP = new Set([100, 280, 281, 300, 301, 530, 920, 921, 382, 383, 384, 385]);

  /** G2/G3 arc split like toolpath.rs (same number of segments). */
  function arc(push, start, end, off, r, cw, plane, feed) {
    const [a0, a1, lin] = plane;
    let o = [off[a0], off[a1]];
    if (r != null) {
      const x = end[a0] - start[a0];
      const y = end[a1] - start[a1];
      const d = Math.hypot(x, y);
      const h = 4 * r * r - x * x - y * y;
      if (d === 0 || h < 0) return push(start, end, false, feed);
      let k = -Math.sqrt(h) / d;
      if (!cw) k = -k;
      if (r < 0) k = -k;
      o = [0.5 * (x - y * k), 0.5 * (y + x * k)];
    }
    const c = [start[a0] + o[0], start[a1] + o[1]];
    const [ru, rv] = [-o[0], -o[1]];
    const [tu, tv] = [end[a0] - c[0], end[a1] - c[1]];
    let sweep = Math.atan2(ru * tv - rv * tu, ru * tu + rv * tv);
    if (cw) {
      if (sweep >= -1e-6) sweep -= 2 * Math.PI;
    } else if (sweep <= 1e-6) sweep += 2 * Math.PI;
    const radius = Math.hypot(ru, rv);
    const n = Math.min(720, Math.max(1, Math.max(Math.ceil((Math.abs(sweep) * 36) / Math.PI), Math.ceil(Math.abs(sweep) * radius))));
    const ang0 = Math.atan2(rv, ru);
    let prev = start;
    for (let i = 1; i <= n; i++) {
      let p;
      if (i === n) p = end;
      else {
        const a = ang0 + (sweep * i) / n;
        p = [0, 0, 0];
        p[a0] = c[0] + radius * Math.cos(a);
        p[a1] = c[1] + radius * Math.sin(a);
        p[lin] = start[lin] + ((end[lin] - start[lin]) * i) / n;
      }
      push(prev, p, false, feed);
      prev = p;
    }
  }

  /**
   * Toolpath of a file: { count, segs (ax ay az bx by bz), rapid, line, feed, dwells ([next
   * segment, seconds] of each G4), min, max, lines }.
   * `start`: tool position (work coordinates) the first move leaves from.
   */
  function parse(text, start = [0, 0, 0]) {
    const xyz = [];
    const rapid = [];
    const lineOf = [];
    const feeds = [];
    const dwells = [];
    let pos = start.slice();
    const known = [false, false, false];
    const min = [Infinity, Infinity, Infinity];
    const max = [-Infinity, -Infinity, -Infinity];
    let motion = 0;
    let abs = true;
    let scale = 1;
    let plane = [0, 1, 2];
    let feed = 0;
    let n = -1;
    let cur = 0;
    const push = (a, b, isRapid, f) => {
      xyz.push(a[0], a[1], a[2], b[0], b[1], b[2]);
      rapid.push(isRapid ? 1 : 0);
      lineOf.push(cur);
      feeds.push(f);
    };
    for (const raw of text.split("\n")) {
      const l = clean(raw);
      if (l === null) continue;
      cur = ++n;
      const w = words(l);
      if (w.some(([c, v]) => c === "G" && Math.round(v * 10) === 40)) {
        const secs = w.find(([c]) => c === "P")?.[1] ?? 0;
        if (secs > 0) dwells.push([rapid.length, secs]);
      }
      let skip = false;
      let lineMotion = null;
      for (const [c, v] of w) {
        if (c !== "G") continue;
        const g = Math.round(v * 10);
        if (g === 0 || g === 10 || g === 20 || g === 30) lineMotion = g / 10;
        else if (g === 800) motion = null;
        else if (g === 900) abs = true;
        else if (g === 910) abs = false;
        else if (g === 200) scale = 25.4;
        else if (g === 210) scale = 1;
        else if (g === 170) plane = [0, 1, 2];
        else if (g === 180) plane = [2, 0, 1];
        else if (g === 190) plane = [1, 2, 0];
        else if (SKIP.has(g)) skip = true;
      }
      if (lineMotion !== null) motion = lineMotion;
      if (skip) continue;
      const target = pos.slice();
      let hasAxis = false;
      const off = [0, 0, 0];
      let r = null;
      for (const [c, v0] of w) {
        const v = v0 * scale;
        if (c === "X" || c === "Y" || c === "Z") {
          const k = c.charCodeAt(0) - 88;
          target[k] = abs ? v : pos[k] + v;
          hasAxis = true;
          known[k] = true;
        } else if (c === "I" || c === "J" || c === "K") off[c.charCodeAt(0) - 73] = v;
        else if (c === "R") r = v;
        else if (c === "F") feed = v;
      }
      if (motion === null || !hasAxis) continue;
      const first = rapid.length;
      if (motion === 2 || motion === 3) arc(push, pos, target, off, r, motion === 2, plane, feed);
      else push(pos, target, motion === 0, motion === 0 ? 0 : feed);
      for (let i = first; i < rapid.length; i++) {
        for (let k = 0; k < 3; k++) {
          if (!known[k]) continue;
          const b = xyz[i * 6 + 3 + k];
          if (b < min[k]) min[k] = b;
          if (b > max[k]) max[k] = b;
        }
      }
      pos = target;
    }
    const count = rapid.length;
    for (let k = 0; k < 3; k++) {
      if (!count) min[k] = max[k] = 0;
      else if (min[k] > max[k]) min[k] = max[k] = start[k];
    }
    return {
      count,
      segs: new Float32Array(xyz),
      rapid: Uint8Array.from(rapid),
      line: Uint32Array.from(lineOf),
      feed: Float32Array.from(feeds),
      dwells,
      min,
      max,
      lines: n + 1,
    };
  }

  /** Settings of a 4040-PRO MAX, until the page knows the machine's: max rates ($110-$112, mm/min), accelerations
   * ($120-$122, mm/s²), junction deviation and arc tolerance ($11, $12, mm). */
  const KIN = { rates: [2000, 2000, 2000], accel: [20, 20, 20], junction: [0.01, 0.002] };

  /** Per-axis limit along the direction `u` (GRBL's limit_value_by_axis_maximum). */
  function along(u, limits) {
    let m = Number.MAX_VALUE;
    for (let k = 0; k < 3; k++) if (Math.abs(u[k]) > 1e-6) m = Math.min(m, limits[k] / Math.abs(u[k]));
    return m;
  }

  /** Squared speed allowed in the corner between two moves: toolpath.rs `corner_speed2`. */
  function cornerSpeed2(p, c, sameArc, accel, [deviation, tolerance]) {
    const cos = -(p.u[0] * c.u[0] + p.u[1] * c.u[1] + p.u[2] * c.u[2]);
    if (cos > 0.999999) return 0;
    if (cos < -0.999999) return Number.MAX_VALUE;
    const j = c.u.map((v, k) => v - p.u[k]);
    const jl = Math.hypot(j[0], j[1], j[2]);
    const acc = Math.max(along(j.map((v) => v / jl), accel), 1);
    if (sameArc) return (acc * (Math.min(p.len, c.len) / Math.acos(-cos)) * deviation) / Math.max(tolerance, 1e-4);
    const sinHalf = Math.sqrt(0.5 * (1 - cos));
    return (acc * deviation * sinHalf) / (1 - sinHalf);
  }

  /** Estimated total duration (s): GRBL's planner, same model as Toolpath::remaining_times. */
  function duration(tp, { rates, accel, junction } = KIN) {
    const s = tp.segs;
    const blocks = [];
    for (let i = 0; i < tp.count; i++) {
      const o = i * 6;
      const d = [s[o + 3] - s[o], s[o + 4] - s[o + 1], s[o + 5] - s[o + 2]];
      const len = Math.hypot(d[0], d[1], d[2]);
      if (len < 1e-6) continue;
      const u = d.map((v) => v / len);
      const vmax = along(u, rates) / 60;
      const f = tp.feed[i];
      const v = tp.rapid[i] || f <= 0 ? vmax : Math.min(f / 60, vmax);
      blocks.push({ i, u, len, v: Math.max(v, 0.01), a: Math.max(along(u, accel), 1) });
    }
    const n = blocks.length;
    const v2 = new Float64Array(n + 1);
    let dw = 0;
    for (let k = 1; k < n; k++) {
      const [p, c] = [blocks[k - 1], blocks[k]];
      let stop = false;
      for (; dw < tp.dwells.length && tp.dwells[dw][0] <= c.i; dw++) stop ||= tp.dwells[dw][0] > p.i;
      if (!stop) v2[k] = Math.min(cornerSpeed2(p, c, tp.line[p.i] === tp.line[c.i], accel, junction), p.v * p.v, c.v * c.v);
    }
    for (let k = n - 1; k >= 0; k--) v2[k] = Math.min(v2[k], v2[k + 1] + 2 * blocks[k].a * blocks[k].len);
    let total = 0;
    for (let k = 0; k < n; k++) {
      const { len, v, a } = blocks[k];
      const reach = 2 * a * len;
      v2[k + 1] = Math.min(v2[k + 1], v2[k] + reach);
      const top = Math.min(v, Math.sqrt((reach + v2[k] + v2[k + 1]) / 2));
      const cruise = len - (2 * top * top - v2[k] - v2[k + 1]) / (2 * a);
      total += (2 * top - Math.sqrt(v2[k]) - Math.sqrt(v2[k + 1])) / a + Math.max(cruise, 0) / top;
    }
    for (const [, secs] of tp.dwells) total += secs;
    return total;
  }

  return { clean, parse, duration };
})();

// Loaded as a Web Worker by app.js: a big file parsed on the page's thread would freeze it, STOP key included, for
// seconds. Fetches the file, parses it, and hands back the arrays without copying them.
// A request replaces the running one of its `kind`: the browser opens 6 connections per host, and downloads nobody
// waits for any more must not leave STOP's request queued behind them.
if (typeof importScripts === "function") {
  const running = {};
  onmessage = async (e) => {
    const { id, kind, url, start, withDuration, kin } = e.data;
    running[kind]?.abort();
    const ctl = (running[kind] = new AbortController());
    try {
      const r = await fetch(url, { signal: ctl.signal });
      if (!r.ok) return postMessage({ id, ok: false });
      const tp = GCODE.parse(await r.text(), start);
      const duration = withDuration ? GCODE.duration(tp, kin) : null;
      postMessage({ id, ok: true, tp, duration }, [tp.segs.buffer, tp.rapid.buffer, tp.line.buffer, tp.feed.buffer]);
    } catch {
      postMessage({ id, ok: false, aborted: ctl.signal.aborted });
    }
  };
}
