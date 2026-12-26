//! Surfacing program: flattens the top of a part, row after row along X, in passes down to the depth.
//!
//! Origin X0 Y0 at the front left corner of the zone, Z0 on the highest point of the part. The tool centre
//! sweeps the whole zone and goes past each X end by its radius plus 1 mm, so it plunges outside the part.

use crate::actions::SettingField as F;
use crate::job::toolpath::Kinematics;
use crate::settings::{fmt_num, range};

/// Above this, a pass is plunged at this feed (mm/min).
const PLUNGE_MAX: f64 = 300.0;
const SAFE_Z: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surfacing {
    /// Zone (mm).
    pub x: f64,
    pub y: f64,
    /// Tool diameter (mm).
    pub tool: f64,
    /// Overlap between rows, % of the diameter.
    pub overlap: f64,
    /// Total depth and depth per pass (mm).
    pub depth: f64,
    pub pass: f64,
    /// Cutting feed (mm/min).
    pub feed: f64,
    /// Spindle speed sent with M3 (the router's dial sets the real speed).
    pub spindle: f64,
}

impl Surfacing {
    /// Same bounds as the keypad, the web and the settings file (`settings::range`), in one place.
    fn check(&self) -> Result<(), String> {
        let ok = |v: f64, f: F| {
            let (lo, hi) = range(f);
            v.is_finite() && (lo..=hi).contains(&v)
        };
        let span = |f: F| {
            let (lo, hi) = range(f);
            format!("{} à {}", fmt_num(lo), fmt_num(hi)).replace('.', ",")
        };
        if !ok(self.x, F::SurfX) || !ok(self.y, F::SurfY) {
            return Err(format!("Zone de {} mm de côté", span(F::SurfX)));
        }
        if !ok(self.tool, F::SurfTool) {
            return Err(format!("Diamètre de fraise de {} mm", span(F::SurfTool)));
        }
        if !ok(self.overlap, F::SurfOverlap) {
            return Err(format!("Recouvrement de {} %", span(F::SurfOverlap)));
        }
        if !ok(self.depth, F::SurfDepth) || !ok(self.pass, F::SurfPass) {
            return Err(format!(
                "Profondeur de {} mm, passes de {} mm",
                span(F::SurfDepth),
                span(F::SurfPass)
            ));
        }
        if !ok(self.feed, F::SurfFeed) {
            return Err(format!("Avance de {} mm/min", span(F::SurfFeed)));
        }
        Ok(())
    }

    /// Y of each row, evenly spaced, at most the allowed step apart.
    fn rows(&self) -> Vec<f64> {
        let step = self.tool * (1.0 - self.overlap / 100.0);
        let n = (self.y / step).ceil() as usize + 1;
        (0..n).map(|r| self.y * r as f64 / (n - 1) as f64).collect()
    }

    fn passes(&self) -> Vec<f64> {
        let n = (self.depth / self.pass - 1e-9).ceil().max(1.0) as usize;
        (1..=n).map(|k| -(k as f64 * self.pass).min(self.depth)).collect()
    }

    pub fn program(&self) -> Result<Vec<String>, String> {
        self.check()?;
        let lead = self.tool / 2.0 + 1.0;
        let (x0, x1) = (-lead, self.x + lead);
        let plunge = (self.feed / 3.0).min(PLUNGE_MAX);
        let passes = self.passes();
        let n = |v: f64| fmt_num(v);
        let mut out = vec![
            format!(
                "(Surfacage {} x {} mm, fraise {} mm, recouvrement {} %)",
                n(self.x),
                n(self.y),
                n(self.tool),
                n(self.overlap)
            ),
            format!(
                "(Profondeur {} mm en {} passes, avance {} mm/min)",
                n(self.depth),
                passes.len(),
                n(self.feed)
            ),
            "(Origine : coin avant gauche, Z0 : point le plus haut de la piece)".into(),
            "G21 G90 G94 G17".into(),
            format!("G0 Z{}", n(SAFE_Z)),
            format!("M3 S{}", n(self.spindle)),
            "G4 P3".into(),
        ];
        for z in passes {
            out.push(format!("G0 X{} Y0", n(x0)));
            out.push(format!("G1 Z{} F{}", n(z), n(plunge)));
            for (r, y) in self.rows().into_iter().enumerate() {
                if r > 0 {
                    out.push(format!("G1 Y{} F{}", n(y), n(self.feed)));
                }
                let x = if r % 2 == 0 { x1 } else { x0 };
                out.push(format!("G1 X{} F{}", n(x), n(self.feed)));
            }
            out.push(format!("G0 Z{}", n(SAFE_Z)));
        }
        out.extend(["M5".into(), "G0 X0 Y0".into()]);
        Ok(out)
    }

    /// Duration (s), approaches left out. GRBL nearly stops in the right angle at both ends of a row: each move
    /// speeds up from rest and brakes to it. In closed form, the summary being rebuilt at every screen tick.
    fn seconds(&self, kin: &Kinematics) -> f64 {
        let time = |len: f64, axis: usize| {
            let v = self.feed.min(f64::from(kin.rates[axis])).max(1.0) / 60.0;
            let a = f64::from(kin.accel[axis]).max(1.0);
            if len > v * v / a {
                len / v + v / a
            } else {
                2.0 * (len / a).sqrt()
            }
        };
        let rows = self.rows().len() as f64;
        let across = time(self.x + self.tool + 2.0, 0) * rows;
        let steps = time(self.y / (rows - 1.0), 1) * (rows - 1.0);
        (across + steps) * self.passes().len() as f64
    }

    pub fn file_name(&self) -> String {
        let n = |v: f64| fmt_num(v).replace('.', "_");
        format!("surfacage-{}x{}.nc", n(self.x), n(self.y))
    }

    /// One line for the screen and the web.
    pub fn summary(&self, kin: &Kinematics) -> String {
        if let Err(e) = self.check() {
            return e;
        }
        let secs = self.seconds(kin);
        let plural = |n: usize| if n > 1 { "s" } else { "" };
        let (rows, passes) = (self.rows().len(), self.passes().len());
        format!(
            "{rows} rangée{} × {passes} passe{}  ·  ≈ {} min  ·  fichier {}",
            plural(rows),
            plural(passes),
            (secs / 60.0).ceil(),
            self.file_name()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::gcode::Tracker;

    fn job() -> Surfacing {
        Surfacing {
            x: 100.0,
            y: 50.0,
            tool: 20.0,
            overlap: 40.0,
            depth: 1.2,
            pass: 0.5,
            feed: 1200.0,
            spindle: 10000.0,
        }
    }

    #[test]
    fn rows_cover_the_zone_and_passes_reach_the_depth() {
        let s = job();
        let rows = s.rows();
        assert_eq!(rows.first(), Some(&0.0));
        assert_eq!(rows.last(), Some(&50.0));
        assert!(rows.windows(2).all(|w| w[1] - w[0] <= 12.0 + 1e-9), "{rows:?}");
        assert_eq!(s.passes(), [-0.5, -1.0, -1.2]);
        assert_eq!(Surfacing { depth: 1.0, ..s }.passes(), [-0.5, -1.0]);
    }

    #[test]
    fn program_plunges_outside_and_sweeps_past_both_ends() {
        let s = job();
        let prog = s.program().unwrap();
        // G94: a G93 left by a previous file would read every F as an inverse time.
        assert!(prog.iter().any(|l| l.contains("G94")), "{prog:?}");
        let lines: Vec<String> = prog
            .iter()
            .filter_map(|l| crate::machine::grbl::clean_line(l).unwrap())
            .collect();
        assert!(lines.iter().all(|l| l.len() <= crate::machine::grbl::LINE_MAX));
        let mut t = Tracker::new([0.0, 0.0, 0.0]);
        let moves: Vec<_> = lines.iter().filter_map(|l| t.step(l)).collect();
        for m in moves.iter().filter(|m| m.to[2] < m.from[2] && m.to[2] < 0.0) {
            assert_eq!(m.to[0], -11.0, "plunge outside the part: {m:?}");
        }
        let cut: Vec<_> = moves.iter().filter(|m| m.from[2] < 0.0 && m.to[2] < 0.0).collect();
        let xs = cut.iter().map(|m| m.to[0]);
        assert_eq!(xs.clone().fold(f64::MAX, f64::min), -11.0);
        assert_eq!(xs.fold(f64::MIN, f64::max), 111.0);
        assert_eq!(moves.iter().map(|m| m.to[2]).fold(f64::MAX, f64::min), -1.2);
        assert_eq!(lines.last().map(String::as_str), Some("G0X0Y0"));
        assert!(lines.iter().any(|l| l == "M3S10000"));
    }

    /// The closed form agrees with the estimate of the program it writes.
    #[test]
    fn the_announced_duration_is_the_one_of_the_program() {
        let kin = Kinematics::default();
        let lines: Vec<String> = job()
            .program()
            .unwrap()
            .iter()
            .filter_map(|l| crate::machine::grbl::clean_line(l).unwrap())
            .collect();
        let program = f64::from(crate::job::toolpath::parse(&lines).estimate(0, &kin));
        let announced = job().seconds(&kin);
        assert!(
            announced < program && announced > 0.8 * program,
            "{announced} {program}"
        );
    }

    #[test]
    fn bad_values_are_refused_and_named() {
        let kin = Kinematics::default();
        assert!(
            Surfacing { tool: 0.0, ..job() }
                .program()
                .unwrap_err()
                .contains("fraise")
        );
        assert!(Surfacing { overlap: 95.0, ..job() }.program().is_err());
        assert_eq!(
            Surfacing { x: 500.0, ..job() }.summary(&kin),
            "Zone de 1 à 400 mm de côté"
        );
        assert_eq!(
            Surfacing { pass: 0.01, ..job() }.summary(&kin),
            "Profondeur de 0,05 à 20 mm, passes de 0,05 à 5 mm"
        );
        // Every value the keypad accepts makes a program: the two checks cannot disagree.
        for f in [
            F::SurfX,
            F::SurfY,
            F::SurfTool,
            F::SurfOverlap,
            F::SurfDepth,
            F::SurfPass,
            F::SurfFeed,
        ] {
            let mut s = crate::settings::Settings::default();
            for v in [range(f).0, range(f).1] {
                *s.field_mut(f) = v;
                assert!(s.surfacing().program().is_ok(), "{f:?} = {v}");
            }
        }
        assert_eq!(job().file_name(), "surfacage-100x50.nc");
        assert_eq!(Surfacing { x: 80.5, ..job() }.file_name(), "surfacage-80_5x50.nc");
        assert!(
            job().summary(&kin).starts_with("6 rangées × 3 passes"),
            "{}",
            job().summary(&kin)
        );
    }
}
