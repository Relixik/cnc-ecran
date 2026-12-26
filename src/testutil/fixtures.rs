//! Generated G-code test files in the user's format: GRBL, G21 G90, G0/G1 only, G1 segments of 1 mm at most,
//! comments in parentheses, M3 S… / M5, G4 P3 at start. Origin X0 Y0 at the front-left corner, Z0 on the surface.

use crate::job::program::Program;

fn header(out: &mut Vec<String>, name: &str) {
    out.push(format!("({name})"));
    out.push("G21 G90".into());
    out.push("G0 Z2".into());
    out.push("M3 S10000".into());
    out.push("G4 P3".into());
}

fn footer(out: &mut Vec<String>) {
    out.push("G0 Z5".into());
    out.push("M5".into());
    out.push("G0 X0 Y0".into());
}

/// Cuts from `from` to `to` in G1 segments of 1 mm at most; returns the length cut.
fn cut(out: &mut Vec<String>, from: [f64; 2], to: [f64; 2], feed: f64) -> f64 {
    let len = (to[0] - from[0]).hypot(to[1] - from[1]);
    let n = len.ceil().max(1.0) as usize;
    for i in 1..=n {
        let k = i as f64 / n as f64;
        let (x, y) = (from[0] + (to[0] - from[0]) * k, from[1] + (to[1] - from[1]) * k);
        let f = if i == 1 { format!(" F{feed}") } else { String::new() };
        out.push(format!("G1 X{x:.3} Y{y:.3}{f}"));
    }
    len
}

/// Closed rectangle at depth `z`, starting from the safe height; returns the length cut.
fn rectangle(out: &mut Vec<String>, x0: f64, y0: f64, w: f64, h: f64, z: f64, feed: f64) -> f64 {
    out.push(format!("G0 X{x0:.3} Y{y0:.3}"));
    out.push(format!("G1 Z{z:.3} F60"));
    let c = [[x0, y0], [x0 + w, y0], [x0 + w, y0 + h], [x0, y0 + h], [x0, y0]];
    let len = c.windows(2).map(|p| cut(out, p[0], p[1], feed)).sum();
    out.push("G0 Z1".into());
    len
}

/// PCB isolation with a V bit: 30 closed tracks of 110 mm at Z-0.12, 3 300 mm of cut in total.
pub fn pcb_isolation() -> String {
    let mut out = Vec::new();
    header(&mut out, "Isolation PCB, fraise en V 30 degres");
    for i in 0..30 {
        let (col, row) = ((i % 2) as f64, (i / 2) as f64);
        out.push(format!("(piste {})", i + 1));
        rectangle(&mut out, 2.0 + col * 45.0, 2.0 + row * 5.0, 40.0, 15.0, -0.12, 300.0);
    }
    footer(&mut out);
    out.join("\n")
}

/// 48 holes, 0.8 mm drill, 1.8 mm deep.
pub fn drilling() -> String {
    let mut out = Vec::new();
    header(&mut out, "Percage 0.8 mm");
    for i in 0..48 {
        let (x, y) = (5.0 + (i % 8) as f64 * 2.54, 5.0 + (i / 8) as f64 * 2.54);
        out.push(format!("G0 X{x:.3} Y{y:.3}"));
        out.push("G1 Z-1.8 F60".into());
        out.push("G0 Z1".into());
    }
    footer(&mut out);
    out.join("\n")
}

/// Board outline 60 × 40 mm in three passes down to Z-1.8.
pub fn contour() -> String {
    let mut out = Vec::new();
    header(&mut out, "Detourage 60 x 40");
    for z in [-0.6, -1.2, -1.8] {
        out.push(format!("(passe Z{z})"));
        rectangle(&mut out, 0.0, 0.0, 60.0, 40.0, z, 400.0);
    }
    footer(&mut out);
    out.join("\n")
}

/// Lines as the screen loads them.
pub fn cleaned(text: &str) -> Vec<String> {
    Program::clean(text).expect("fixture comments are balanced").lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::toolpath::parse;

    #[test]
    fn pcb_isolation_cuts_3300_mm_in_1_mm_segments() {
        let tp = parse(&cleaned(&pcb_isolation()));
        let cuts: Vec<f32> = tp
            .segs
            .iter()
            .filter(|s| !s.rapid && s.a[2] == s.b[2])
            .map(|s| (0..3).map(|k| (s.b[k] - s.a[k]).powi(2)).sum::<f32>().sqrt())
            .collect();
        let total: f32 = cuts.iter().sum();
        assert!((total - 3300.0).abs() < 1.0, "{total}");
        assert!(cuts.iter().all(|&l| l <= 1.0 + 1e-4));
        assert!(tp.min[2] > -0.13 && tp.max[0] < 100.0 && tp.max[1] < 100.0);
    }
}
