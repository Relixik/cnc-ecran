"use strict";
// G-code parsing in the browser: port of grbl::clean_gcode_line, toolpath::parse_from and
// Toolpath::remaining_times. The CB1 only sends the raw file; keep these in step with the Rust code,
// because the line number the screen publishes (exec_line) indexes the cleaned lines.

const GCODE = (() => {
  /** Line without comments or spaces, upper case; null if empty. */
  function clean(line) {
    let out = "";
    let paren = false;
    for (const c of line) {
      if (c === "(") paren = true;
      else if (c === ")") paren = false;
      else if (c === ";" && !paren) break;
      else if (paren || /\s/.test(c) || c === "/") continue;
      else out += c >= "a" && c <= "z" ? c.toUpperCase() : c;
    }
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
   * Toolpath of a file: { count, segs (ax ay az bx by bz), rapid, line, feed, min, max, lines }.
   * `start`: tool position (work coordinates) the first move leaves from.
   */
  function parse(text, start = [0, 0, 0]) {
    const xyz = [];
    const rapid = [];
    const lineOf = [];
    const feeds = [];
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
      min,
      max,
      lines: n + 1,
    };
  }

  /** Estimated total duration (s), same model as Toolpath::remaining_times. */
  function duration(tp, rates = [3000, 3000, 1000], accel = [300, 300, 300]) {
    const info = [];
    for (let i = 0; i < tp.count; i++) {
      const s = tp.segs;
      const o = i * 6;
      const d = [s[o + 3] - s[o], s[o + 4] - s[o + 1], s[o + 5] - s[o + 2]];
      const len = Math.hypot(d[0], d[1], d[2]);
      if (len < 1e-6) {
        info.push([[0, 0, 0], 0, 1, 1]);
        continue;
      }
      const u = d.map((v) => v / len);
      let vmax = Number.MAX_VALUE;
      let amax = Number.MAX_VALUE;
      for (let k = 0; k < 3; k++) {
        if (Math.abs(u[k]) > 1e-6) {
          vmax = Math.min(vmax, rates[k] / 60 / Math.abs(u[k]));
          amax = Math.min(amax, accel[k] / Math.abs(u[k]));
        }
      }
      const f = tp.feed[i];
      const v = tp.rapid[i] || f <= 0 ? vmax : Math.min(f / 60, vmax);
      info.push([u, len, Math.max(v, 0.01), Math.max(amax, 1)]);
    }
    let total = 0;
    let vIn = 0;
    for (let i = 0; i < info.length; i++) {
      const [u, len, v, a] = info[i];
      if (len === 0) continue;
      let vOut = 0;
      if (i + 1 < info.length) {
        const [u2, l2, v2] = info[i + 1];
        if (l2 !== 0) {
          const cos = u[0] * u2[0] + u[1] * u2[1] + u[2] * u2[2];
          vOut = Math.min(v, v2) * Math.min(1, Math.max(0, (1 + cos) / 2));
        }
      }
      const v0 = Math.min(vIn, v);
      const v1 = Math.min(vOut, v);
      const dAcc = (v * v - v0 * v0) / (2 * a);
      const dDec = (v * v - v1 * v1) / (2 * a);
      if (dAcc + dDec <= len) total += (v - v0) / a + (v - v1) / a + (len - dAcc - dDec) / v;
      else {
        const vp = Math.sqrt((2 * a * len + v0 * v0 + v1 * v1) / 2);
        total += vp > Math.max(v0, v1) ? (vp - v0) / a + (vp - v1) / a : (2 * len) / Math.max(v0 + v1, 0.01);
      }
      vIn = v1;
    }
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
    const { id, kind, url, start, withDuration, rates, accel } = e.data;
    running[kind]?.abort();
    const ctl = (running[kind] = new AbortController());
    try {
      const r = await fetch(url, { signal: ctl.signal });
      if (!r.ok) return postMessage({ id, ok: false });
      const tp = GCODE.parse(await r.text(), start);
      const duration = withDuration ? GCODE.duration(tp, rates, accel) : null;
      postMessage({ id, ok: true, tp, duration }, [tp.segs.buffer, tp.rapid.buffer, tp.line.buffer, tp.feed.buffer]);
    } catch {
      postMessage({ id, ok: false, aborted: ctl.signal.aborted });
    }
  };
}
