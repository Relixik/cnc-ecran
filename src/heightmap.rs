//! PCB height map: the probe grid over the cutting zone of a program, and the surface heights it measured.
//!
//! Heights are relative to the reference point (the first point of the grid), where the probing sets Z0 on the
//! copper. GRBL reports `[PRB]` in machine coordinates; the map is stored in work coordinates, with the X/Y work
//! offset it was measured under, so a moved X/Y origin is detected.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::settings::fmt_num;

/// Above this, the map is shown with a warning: a PCB that warped this much is worth checking.
pub const SPREAD_WARN: f64 = 0.15;
/// Heights must stay below this (mm): leveling corrects every point below it and leaves the moves above alone.
pub const LEVEL_LIMIT: f64 = 1.0;
/// Planned point and `[PRB]` must agree within this (mm), or the work offset changed during the probing.
const XY_TOL: f64 = 0.05;

/// Probing parameters (mm, mm/min).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProbeParams {
    /// Work Z of the first approach.
    pub safe: f64,
    /// Rise after each contact, before moving to the next point.
    pub clear: f64,
    /// The probe goes down to work Z -depth at most.
    pub depth: f64,
    pub fast: f64,
    pub slow: f64,
    /// Second, slow touch after the fast one; only the slow one is kept.
    pub double: bool,
}

impl Default for ProbeParams {
    fn default() -> Self {
        ProbeParams {
            safe: 1.0,
            clear: 1.0,
            depth: 2.0,
            fast: 50.0,
            slow: 20.0,
            double: true,
        }
    }
}

/// Regular grid: `nx` × `ny` points from `origin`, `step` apart, in work coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    pub origin: [f64; 2],
    pub step: [f64; 2],
    pub nx: usize,
    pub ny: usize,
}

impl Grid {
    /// Grid over `min`..`max` widened by `margin`, with at least 3 × 3 points and at most `step` between them.
    /// The real step is shortened so the points land on the edges of the zone.
    pub fn over(min: [f64; 2], max: [f64; 2], margin: f64, step: f64) -> Grid {
        let mut origin = [0.0; 2];
        let mut real = [0.0; 2];
        let mut n = [0usize; 2];
        for k in 0..2 {
            let len = (max[k] - min[k] + 2.0 * margin).max(0.0);
            n[k] = ((len / step).ceil() as usize + 1).max(3);
            origin[k] = min[k] - margin;
            real[k] = len / (n[k] - 1) as f64;
        }
        Grid {
            origin,
            step: real,
            nx: n[0],
            ny: n[1],
        }
    }

    pub fn len(&self) -> usize {
        self.nx * self.ny
    }

    pub fn point(&self, i: usize, j: usize) -> [f64; 2] {
        [
            self.origin[0] + i as f64 * self.step[0],
            self.origin[1] + j as f64 * self.step[1],
        ]
    }

    /// Probing order: rows along X, one way then back (serpentine). Starts at the reference point (0, 0).
    pub fn order(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::with_capacity(self.len());
        for j in 0..self.ny {
            for k in 0..self.nx {
                let i = if j % 2 == 0 { k } else { self.nx - 1 - k };
                out.push((i, j));
            }
        }
        out
    }

    pub fn size(&self) -> [f64; 2] {
        [self.step[0] * (self.nx - 1) as f64, self.step[1] * (self.ny - 1) as f64]
    }
}

/// G-code probing `points` (work X/Y) from the current height `start_z`. `zero_first`: Z0 is set on the
/// surface at the first point (the reference). Every contact prints one `[PRB]` line (two with `double`).
pub fn probe_program(points: &[[f64; 2]], p: &ProbeParams, start_z: f64, zero_first: bool) -> Vec<String> {
    let mut out = vec!["G21G90".to_string()];
    if start_z < p.safe {
        out.push(format!("G0Z{}", fmt_num(p.safe)));
    }
    for (k, xy) in points.iter().enumerate() {
        out.push(format!("G0X{}Y{}", fmt_num(xy[0]), fmt_num(xy[1])));
        if k == 0 {
            out.push(format!("G0Z{}", fmt_num(p.safe)));
        }
        out.push(format!("G38.2Z-{}F{}", fmt_num(p.depth), fmt_num(p.fast)));
        if p.double {
            out.push("G91G0Z0.3".into());
            out.push(format!("G38.2Z-0.6F{}", fmt_num(p.slow)));
            out.push("G90".into());
        }
        if k == 0 && zero_first {
            out.push("G10L20P0Z0".into());
        }
        out.push(format!("G91G0Z{}", fmt_num(p.clear)));
        out.push("G90".into());
    }
    out.push("G0Z5".into());
    out
}

/// Duration estimate of `probe_program` (s): descents at probing speed dominate.
pub fn probe_seconds(points: usize, p: &ProbeParams) -> f64 {
    let fast = (p.clear + 0.1) / p.fast * 60.0;
    let slow = if p.double { 0.4 / p.slow * 60.0 + 0.5 } else { 0.0 };
    points as f64 * (fast + slow + 1.0)
}

/// `[PRB:x,y,z:1]` → (machine position, contact).
pub fn parse_prb(text: &str) -> Option<([f64; 3], bool)> {
    let body = text.strip_prefix("[PRB:")?.strip_suffix(']')?;
    let (pos, ok) = body.rsplit_once(':')?;
    let mut v = pos.split(',').map(|s| s.trim().parse::<f64>());
    let p = [v.next()?.ok()?, v.next()?.ok()?, v.next()?.ok()?];
    Some((p, ok == "1"))
}

/// Measured heights of a PCB, relative to the reference point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Map {
    pub grid: Grid,
    /// Row by row: `h[j * nx + i]`.
    pub h: Vec<f64>,
    /// X/Y work offset (machine minus work) while probing.
    pub wco: [f64; 2],
    /// Unix time of the probing.
    pub time: u64,
    pub feed: f64,
    pub double: bool,
}

impl Map {
    /// Builds the map from the contacts of `probe_program` (in probing order, machine coordinates).
    pub fn from_probes(
        grid: Grid,
        contacts: &[[f64; 3]],
        p: &ProbeParams,
        wco: [f64; 2],
        time: u64,
    ) -> Result<Map, String> {
        let per = if p.double { 2 } else { 1 };
        let order = grid.order();
        if contacts.len() != order.len() * per {
            return Err(format!(
                "carte incomplète : {} contacts reçus pour {} points",
                contacts.len() / per,
                order.len()
            ));
        }
        let kept: Vec<[f64; 3]> = contacts.chunks(per).map(|c| c[per - 1]).collect();
        let reference = kept[0][2];
        let mut h = vec![0.0; grid.len()];
        for (&(i, j), c) in order.iter().zip(&kept) {
            let want = grid.point(i, j);
            let got = [c[0] - wco[0], c[1] - wco[1]];
            if (got[0] - want[0]).abs() > XY_TOL || (got[1] - want[1]).abs() > XY_TOL {
                return Err(format!(
                    "contact en X{:.3} Y{:.3} au lieu de X{:.3} Y{:.3} : l'origine a bougé pendant le palpage",
                    got[0], got[1], want[0], want[1]
                ));
            }
            h[j * grid.nx + i] = c[2] - reference;
        }
        let map = Map {
            grid,
            h,
            wco,
            time,
            feed: p.slow,
            double: p.double,
        };
        let (lo, hi) = map.range();
        if lo <= -LEVEL_LIMIT || hi >= LEVEL_LIMIT {
            return Err(format!(
                "écart de hauteur trop grand ({:.3} à {:.3} mm, {} mm au plus) : plaque mal fixée ou pince sur autre chose que le cuivre ?",
                lo,
                hi,
                fmt_num(LEVEL_LIMIT)
            ));
        }
        Ok(map)
    }

    /// Lowest and highest heights.
    pub fn range(&self) -> (f64, f64) {
        self.h
            .iter()
            .fold((f64::MAX, f64::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)))
    }

    pub fn spread(&self) -> f64 {
        let (lo, hi) = self.range();
        hi - lo
    }

    /// Inside the probed zone (to within a hundredth of a millimetre).
    pub fn contains(&self, x: f64, y: f64) -> bool {
        let [w, h] = self.grid.size();
        let (dx, dy) = (x - self.grid.origin[0], y - self.grid.origin[1]);
        (-0.01..=w + 0.01).contains(&dx) && (-0.01..=h + 0.01).contains(&dy)
    }

    /// Surface height at (x, y): bilinear between the four nearest points; outside the grid, the height of the
    /// nearest edge.
    pub fn at(&self, x: f64, y: f64) -> f64 {
        let g = &self.grid;
        let cell = |v: f64, o: f64, s: f64, n: usize| {
            let u = ((v - o) / s).clamp(0.0, (n - 1) as f64);
            let i = (u.floor() as usize).min(n - 2);
            (i, u - i as f64)
        };
        let (i, tx) = cell(x, g.origin[0], g.step[0], g.nx);
        let (j, ty) = cell(y, g.origin[1], g.step[1], g.ny);
        let v = |i: usize, j: usize| self.h[j * g.nx + i];
        let bottom = v(i, j) * (1.0 - tx) + v(i + 1, j) * tx;
        let top = v(i, j + 1) * (1.0 - tx) + v(i + 1, j + 1) * tx;
        bottom * (1.0 - ty) + top * ty
    }

    /// The X/Y origin has not moved since the probing.
    pub fn matches(&self, wco: [f64; 2]) -> bool {
        (self.wco[0] - wco[0]).abs() < 0.01 && (self.wco[1] - wco[1]).abs() < 0.01
    }

    pub fn load(path: &Path) -> Option<Map> {
        let text = std::fs::read_to_string(path).ok()?;
        let m: Map = serde_json::from_str(&text).ok()?;
        (m.grid.nx >= 2 && m.grid.ny >= 2 && m.h.len() == m.grid.len()).then_some(m)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_covers_the_zone_with_at_least_3_by_3_points() {
        let g = Grid::over([0.0, 0.0], [60.0, 40.0], 0.5, 5.0);
        assert_eq!((g.nx, g.ny), (14, 10));
        assert!((g.size()[0] - 61.0).abs() < 1e-9 && (g.size()[1] - 41.0).abs() < 1e-9);
        assert!(g.step[0] <= 5.0 && g.step[1] <= 5.0);
        assert_eq!(g.origin, [-0.5, -0.5]);
        let tiny = Grid::over([10.0, 10.0], [11.0, 10.0], 0.5, 5.0);
        assert_eq!((tiny.nx, tiny.ny), (3, 3));
    }

    #[test]
    fn probing_order_is_a_serpentine_from_the_reference() {
        let g = Grid::over([0.0, 0.0], [10.0, 10.0], 0.0, 5.0);
        let o = g.order();
        assert_eq!(o[..6], [(0, 0), (1, 0), (2, 0), (2, 1), (1, 1), (0, 1)]);
        assert_eq!(o.len(), 9);
    }

    #[test]
    fn probe_program_zeroes_on_the_reference_only() {
        let p = ProbeParams::default();
        let prog = probe_program(&[[0.0, 0.0], [5.0, 0.0]], &p, 0.0, true);
        assert_eq!(
            prog,
            [
                "G21G90",
                "G0Z1",
                "G0X0Y0",
                "G0Z1",
                "G38.2Z-2F50",
                "G91G0Z0.3",
                "G38.2Z-0.6F20",
                "G90",
                "G10L20P0Z0",
                "G91G0Z1",
                "G90",
                "G0X5Y0",
                "G38.2Z-2F50",
                "G91G0Z0.3",
                "G38.2Z-0.6F20",
                "G90",
                "G91G0Z1",
                "G90",
                "G0Z5",
            ]
        );
        let check = probe_program(&[[0.0, 0.0]], &ProbeParams { double: false, ..p }, 10.0, false);
        assert_eq!(
            check,
            ["G21G90", "G0X0Y0", "G0Z1", "G38.2Z-2F50", "G91G0Z1", "G90", "G0Z5"]
        );
    }

    #[test]
    fn prb_lines_are_parsed() {
        assert_eq!(
            parse_prb("[PRB:1.000,-2.500,-40.125:1]"),
            Some(([1.0, -2.5, -40.125], true))
        );
        assert_eq!(parse_prb("[PRB:0,0,0:0]"), Some(([0.0; 3], false)));
        assert_eq!(parse_prb("[PRB:x:1]"), None);
    }

    /// Contacts of a tilted surface z = 0.01 x + 0.02 y, probed under the work offset (100, 50).
    fn tilted(g: Grid, p: &ProbeParams) -> Vec<[f64; 3]> {
        let per = if p.double { 2 } else { 1 };
        g.order()
            .into_iter()
            .flat_map(|(i, j)| {
                let [x, y] = g.point(i, j);
                let c = [x + 100.0, y + 50.0, -40.0 + 0.01 * x + 0.02 * y];
                std::iter::repeat_n(c, per)
            })
            .collect()
    }

    #[test]
    fn map_is_relative_to_the_reference_and_interpolates() {
        let p = ProbeParams::default();
        let g = Grid::over([0.0, 0.0], [20.0, 10.0], 0.0, 5.0);
        let m = Map::from_probes(g, &tilted(g, &p), &p, [100.0, 50.0], 0).unwrap();
        assert_eq!(m.h[0], 0.0);
        for (x, y) in [(0.0, 0.0), (7.3, 2.1), (20.0, 10.0), (13.0, 9.99)] {
            assert!((m.at(x, y) - (0.01 * x + 0.02 * y)).abs() < 1e-9, "({x}, {y})");
        }
        // Outside: the nearest edge.
        assert!((m.at(-5.0, 5.0) - m.at(0.0, 5.0)).abs() < 1e-12);
        assert!((m.at(30.0, 20.0) - m.at(20.0, 10.0)).abs() < 1e-12);
        assert!(m.contains(20.0, 10.0) && !m.contains(20.1, 10.0));
        assert!((m.spread() - 0.4).abs() < 1e-9);
        assert!(m.matches([100.0, 50.004]) && !m.matches([100.0, 51.0]));
    }

    #[test]
    fn incomplete_or_shifted_probing_gives_no_map() {
        let p = ProbeParams::default();
        let g = Grid::over([0.0, 0.0], [10.0, 10.0], 0.0, 5.0);
        let mut c = tilted(g, &p);
        c.pop();
        assert!(
            Map::from_probes(g, &c, &p, [100.0, 50.0], 0)
                .unwrap_err()
                .contains("incomplète")
        );
        let c = tilted(g, &p);
        assert!(
            Map::from_probes(g, &c, &p, [100.0, 49.0], 0)
                .unwrap_err()
                .contains("origine a bougé")
        );
        let mut c = tilted(g, &p);
        c[7][2] += 1.5;
        assert!(
            Map::from_probes(g, &c, &p, [100.0, 50.0], 0)
                .unwrap_err()
                .contains("trop grand")
        );
    }

    #[test]
    fn map_round_trips_through_json() {
        let p = ProbeParams::default();
        let g = Grid::over([0.0, 0.0], [10.0, 10.0], 0.0, 5.0);
        let m = Map::from_probes(g, &tilted(g, &p), &p, [100.0, 50.0], 1_765_000_000).unwrap();
        let path = std::env::temp_dir().join(format!("cnc-carte-{}.json", std::process::id()));
        m.save(&path).unwrap();
        assert_eq!(Map::load(&path), Some(m));
        std::fs::write(&path, "{").unwrap();
        assert_eq!(Map::load(&path), None);
        let _ = std::fs::remove_file(path);
    }
}
