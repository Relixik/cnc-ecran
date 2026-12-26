//! Applies a PCB height map to a program: every point below `LEVEL_LIMIT` is lowered or raised by the surface
//! height under it. Moves above stay as they are, and a line whose correction is zero stays identical.
//!
//! The output keeps, for each line sent, the index of the program line it comes from: errors, progress and
//! resumes keep talking about the user's file.

use crate::job::gcode::{Tracker, code, raw_words, words};
use crate::job::toolpath::Toolpath;
use crate::leveling::heightmap::{LEVEL_LIMIT, Map};
use crate::machine::grbl::LINE_MAX;

/// Longest leveled segment (mm). The map is linear between its points: a line is only cut where that is not
/// enough, see `TOL`.
const SEG_MAX: f64 = 1.0;
/// Error accepted between the interpolated surface and a straight segment (mm).
const TOL: f64 = 0.002;

pub struct Leveled {
    pub lines: Vec<String>,
    /// Program line (0-based) of each line of `lines`.
    pub source: Vec<u32>,
    /// Lines cut outside the probed zone (the nearest edge height is used).
    pub outside: usize,
}

impl Leveled {
    /// `tp`, the path of `lines`, numbered by program line: the path the bit really follows. The job is tracked on
    /// it: on the unleveled path, the bit runs `h(x, y)` away from every cut and no segment matches its position.
    pub fn track(&self, mut tp: Toolpath) -> Toolpath {
        for s in &mut tp.segs {
            s.line = self.source.get(s.line as usize).copied().unwrap_or(s.line);
        }
        tp
    }
}

fn refusal(n: i32) -> Option<&'static str> {
    Some(match n {
        20 | 30 => "arc (G2/G3) : l'autonivelage ne corrige que les lignes droites",
        930 => "avance en temps inverse (G93)",
        380..=389 => "palpage dans le programme",
        431 => "correction de longueur d'outil (G43.1)",
        100 | 280 | 281 | 300 | 301 | 530 | 920..=923 => "changement de repère ou coordonnées machine",
        _ => return None,
    })
}

fn fmt(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// `lines`: cleaned program; `start`: current work position (mm), where the first move starts from. A refusal names
/// the index of the refused line in `lines`, for the caller to turn into a file line.
pub fn apply(lines: &[String], map: &Map, start: [f64; 3]) -> Result<Leveled, (usize, String)> {
    let mut t = Tracker::new(start);
    // Where GRBL really is (mm, corrected); NaN after a tool change, when the user moved the tool by hand.
    let mut actual = start;
    let mut out = Leveled {
        lines: Vec::with_capacity(lines.len()),
        source: Vec::with_capacity(lines.len()),
        outside: 0,
    };
    let corr = |p: [f64; 3]| if p[2] < LEVEL_LIMIT { map.at(p[0], p[1]) } else { 0.0 };
    for (idx, line) in lines.iter().enumerate() {
        let err = |why: &str| (idx, format!("« {line} » : {why}"));
        let w = words(line);
        let mut codes = w.iter().filter(|&&(c, _)| c == b'G').map(|&(_, v)| code(v));
        if let Some(why) = codes.find_map(refusal) {
            return Err(err(why));
        }
        let tool_change = w.iter().any(|&(c, v)| c == b'M' && code(v) == 60);
        let Some(m) = t.step(line) else {
            out.lines.push(line.clone());
            out.source.push(idx as u32);
            if tool_change {
                actual = [f64::NAN; 3];
            }
            continue;
        };
        let unit = if t.modal.inches { 25.4 } else { 1.0 };
        let decimals = if t.modal.inches { 4 } else { 3 };
        let abs = t.modal.absolute;
        // Where the line as written takes GRBL from `actual`.
        let mut written = actual;
        for &(c, v) in &w {
            if let Some(k) = b"XYZ".iter().position(|&a| a == c) {
                written[k] = if abs { v * unit } else { written[k] + v * unit };
            }
        }
        let target = [m.to[0], m.to[1], m.to[2] + corr(m.to)];
        let d = ((m.to[0] - m.from[0]).powi(2) + (m.to[1] - m.from[1]).powi(2)).sqrt();
        let n = (d / SEG_MAX).ceil().max(1.0) as usize;
        let lerp = |s: f64| [0, 1, 2].map(|k| m.from[k] + (m.to[k] - m.from[k]) * s);
        let (c0, c1) = (corr(m.from), corr(m.to));
        let curved = (1..n).any(|k| {
            let s = k as f64 / n as f64;
            (corr(lerp(s)) - (c0 + (c1 - c0) * s)).abs() > TOL
        });
        let pieces = if curved { n } else { 1 };
        // Hors de la carte : un point qui coupe (sous Z0), comme la zone palpée (`cut_bounds`). Entre Z0 et
        // `LEVEL_LIMIT`, la hauteur du bord suffit à raccorder.
        if (0..=pieces).any(|k| {
            let p = lerp(k as f64 / pieces as f64);
            p[2] < 0.0 && !map.contains(p[0], p[1])
        }) {
            out.outside += 1;
        }
        let same = (0..3).all(|k| (written[k] - target[k]).abs() < 1e-9);
        if same && pieces == 1 {
            out.lines.push(line.clone());
            out.source.push(idx as u32);
            actual = written;
            continue;
        }
        if !abs && actual.iter().any(|v| v.is_nan()) {
            return Err(err("déplacement relatif (G91) juste après un changement d'outil"));
        }
        let raw = raw_words(line);
        let had = |a: usize| raw.iter().any(|&(c, _)| c == b"XYZ"[a]);
        let ten = 10f64.powi(decimals as i32);
        let mut prev = actual.map(|v| (v / unit * ten).round());
        for k in 1..=pieces {
            let p = lerp(k as f64 / pieces as f64);
            let goal = [p[0], p[1], p[2] + corr(p)];
            let scaled = goal.map(|v| (v / unit * ten).round());
            let axis = |a: usize| {
                let v = if abs { scaled[a] } else { scaled[a] - prev[a] };
                format!("{}{}", b"XYZ"[a] as char, fmt(v / ten, decimals))
            };
            // First piece: the line's own words in their order, then the axes it did not name but must move.
            let mut s = String::new();
            if k == 1 {
                for &(c, text) in &raw {
                    match b"XYZ".iter().position(|&a| a == c) {
                        Some(a) => s += &axis(a),
                        None => s += text,
                    }
                }
            }
            for a in 0..3 {
                let changed = scaled[a] != prev[a];
                if if k == 1 { !had(a) && changed } else { had(a) || changed } {
                    s += &axis(a);
                }
            }
            if s.len() > LINE_MAX {
                return Err(err("ligne corrigée trop longue pour GRBL"));
            }
            out.lines.push(s);
            out.source.push(idx as u32);
            prev = scaled;
        }
        actual = prev.map(|v| v / ten * unit);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::toolpath;
    use crate::leveling::heightmap::{Grid, Map};

    fn map(f: impl Fn(f64, f64) -> f64) -> Map {
        let grid = Grid::over([0.0, 0.0], [40.0, 40.0], 0.0, 5.0);
        let mut h = vec![0.0; grid.len()];
        for j in 0..grid.ny {
            for i in 0..grid.nx {
                let [x, y] = grid.point(i, j);
                h[j * grid.nx + i] = f(x, y);
            }
        }
        Map {
            grid,
            h,
            wco: [0.0; 2],
            time: 0,
        }
    }

    fn lines(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    /// Positions GRBL goes through (mm), following G90/G91/G20 like the board does.
    fn run(lines: &[String], start: [f64; 3]) -> Vec<[f64; 3]> {
        let mut t = Tracker::new(start);
        lines.iter().filter_map(|l| t.step(l)).map(|m| m.to).collect()
    }

    /// The job is tracked on the path the bit really follows: on the unleveled one, a cut 0.1 mm higher matches no
    /// segment, and progress freezes for the whole pass.
    #[test]
    fn the_leveled_path_finds_the_bit_and_names_program_lines() {
        let prog = lines(&["G21G90", "G0Z2", "G0X0Y5", "G1Z-0.1F100", "X40F300", "G0Z2"]);
        let r = apply(&prog, &map(|_, _| 0.1), [0.0, 0.0, 5.0]).unwrap();
        let bit = [20.0, 5.0, 0.0];
        let plain = toolpath::parse_from(&prog, [0.0, 0.0, 5.0]);
        assert_eq!(plain.locate(bit, 0, prog.len()), None);
        let tp = r.track(toolpath::parse_from(&r.lines, [0.0, 0.0, 5.0]));
        let i = tp
            .locate(bit, 0, prog.len())
            .expect("bit not found on the leveled path");
        assert_eq!(tp.segs[i].line, 4);
        assert!(tp.segs.iter().all(|s| (s.line as usize) < prog.len()));
    }

    #[test]
    fn flat_map_leaves_the_file_identical() {
        let prog = crate::testutil::fixtures::cleaned(&crate::testutil::fixtures::pcb_isolation());
        let grid_prog: Vec<String> = prog.iter().filter(|l| !l.starts_with("G4")).cloned().collect();
        let r = apply(&grid_prog, &map(|_, _| 0.0), [0.0; 3]).unwrap();
        assert_eq!(r.lines, grid_prog);
        assert_eq!(r.source, (0..grid_prog.len() as u32).collect::<Vec<_>>());
    }

    #[test]
    fn tilted_plane_is_corrected_exactly_without_cutting_lines() {
        let m = map(|x, y| 0.01 * x - 0.005 * y);
        let prog = lines(&[
            "G21G90",
            "G0Z2",
            "G0X10Y10",
            "G1Z-0.1F100",
            "X30F300",
            "Y20",
            "G0Z2",
            "X0Y0",
        ]);
        let r = apply(&prog, &m, [0.0, 0.0, 5.0]).unwrap();
        assert_eq!(
            r.lines,
            [
                "G21G90",
                "G0Z2",
                "G0X10Y10",
                "G1Z-0.05F100",
                "X30F300Z0.15",
                "Y20Z0.1",
                "G0Z2",
                "X0Y0"
            ]
        );
        assert_eq!(r.source, [0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn curved_surface_cuts_lines_and_follows_it() {
        let f = |x: f64, y: f64| 0.0004 * (x - 20.0).powi(2) - 0.0002 * y * x / 4.0;
        let m = map(f);
        let prog = lines(&["G21G90", "G0Z1", "X0Y5", "G1Z-0.1F100", "X40F300", "G0Z5"]);
        let r = apply(&prog, &m, [0.0; 3]).unwrap();
        let cut: Vec<&String> = r
            .lines
            .iter()
            .zip(&r.source)
            .filter(|(_, s)| **s == 4)
            .map(|(l, _)| l)
            .collect();
        assert_eq!(cut.len(), 40, "segments of 1 mm");
        assert!(cut[0].starts_with("X1F300Z"), "{}", cut[0]);
        for p in run(&r.lines, [0.0; 3]).into_iter().filter(|p| p[2] < 0.5) {
            assert!((p[2] - (-0.1 + m.at(p[0], p[1]))).abs() < 0.0006, "{p:?}");
        }
        assert_eq!(
            r.lines.last().map(String::as_str),
            Some("G0Z5"),
            "above the limit: untouched"
        );
    }

    #[test]
    fn relative_and_inch_programs_reach_the_corrected_points() {
        let m = map(|x, _| 0.01 * x);
        let prog = lines(&["G21G91", "G0X10Y10", "G1Z-2.1F100", "X10", "G0Z2.1", "X-20"]);
        let r = apply(&prog, &m, [0.0, 0.0, 2.0]).unwrap();
        let p = run(&r.lines, [0.0, 0.0, 2.0]);
        assert_eq!(p.len(), 5);
        assert!((p[1][2] - (-0.1 + 0.1)).abs() < 1e-9, "{p:?}");
        assert!((p[2][2] - (-0.1 + 0.2)).abs() < 1e-9, "{p:?}");
        assert!((p[3][2] - 2.0).abs() < 1e-9, "no drift above the limit: {p:?}");
        assert!((p[4][0]).abs() < 1e-9);
        let inch = lines(&["G20G90", "G0X1Y0.5", "G1Z-0.004F4", "X1.5"]);
        let r = apply(&inch, &m, [0.0; 3]).unwrap();
        let p = run(&r.lines, [0.0; 3]);
        assert!(
            (p[1][2] - (-0.004 * 25.4 + 0.01 * 25.4)).abs() < 2e-4,
            "{:?} {p:?}",
            r.lines
        );
        assert!(
            (p[2][2] - (-0.004 * 25.4 + 0.01 * 38.1)).abs() < 2e-4,
            "{:?} {p:?}",
            r.lines
        );
    }

    #[test]
    fn missing_axis_words_and_other_words_are_kept() {
        let m = map(|_, y| 0.02 * y);
        let r = apply(&lines(&["G0Z1", "X5Y5", "N7G1Z-0.1F80M3S1000", "Y10"]), &m, [0.0; 3]).unwrap();
        assert_eq!(r.lines, ["G0Z1", "X5Y5", "N7G1Z0F80M3S1000", "Y10Z0.1"]);
    }

    #[test]
    fn arcs_and_frame_changes_are_refused_with_the_file_line() {
        let m = map(|_, _| 0.0);
        let e = apply(&lines(&["G0Z1", "G2X10Y0I5J0"]), &m, [0.0; 3]).err().unwrap();
        assert!(e.0 == 1 && e.1.contains("arc"), "{e:?}");
        for bad in ["G92X0", "G53G0Z-1", "G38.2Z-5F10", "G93", "G28", "G43.1Z2"] {
            assert!(apply(&lines(&[bad]), &m, [0.0; 3]).is_err(), "{bad}");
        }
        // G43.1 is refused everywhere, so a post's safety G49 has nothing to cancel.
        assert!(apply(&lines(&["G17G21G40G49G80G90", "G0Z1"]), &m, [0.0; 3]).is_ok());
    }

    #[test]
    fn after_a_tool_change_the_next_move_names_every_axis() {
        let m = map(|x, _| 0.01 * x);
        let r = apply(&lines(&["G1Z-0.1F50", "X10", "M5", "T2M6", "X20"]), &m, [0.0; 3]).unwrap();
        assert_eq!(r.lines[4], "X20Y0Z0.1");
        let e = apply(&lines(&["G91", "G1Z-0.1F50", "M6", "X10"]), &m, [0.0; 3])
            .err()
            .unwrap();
        assert!(e.1.contains("G91"), "{e:?}");
    }

    #[test]
    fn lines_outside_the_map_are_counted() {
        let m = map(|_, _| 0.05);
        let r = apply(&lines(&["G0X50Y50", "G1Z-0.1F50", "X60", "G0Z5"]), &m, [0.0, 0.0, 5.0]).unwrap();
        assert_eq!(r.outside, 3, "plunge, cut and the retract that starts below");
        // The probed zone stops where a diagonal retract crosses Z0 (`cut_bounds`): its part above cuts nothing.
        let m = map(|x, _| 0.002 * (x - 20.0).powi(2));
        let r = apply(
            &lines(&["G0X10Y10Z1", "G1Z-1F100", "X30", "G0X62Y42Z3"]),
            &m,
            [0.0, 0.0, 5.0],
        )
        .unwrap();
        assert_eq!(r.outside, 0);
    }
}
