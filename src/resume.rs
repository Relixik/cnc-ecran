//! Reprise d'un programme à partir d'une ligne (après une coupure, une fraise cassée…).
//!
//! On rejoue l'état modal des lignes précédentes (unités, plan, repère, broche, avance),
//! on remonte Z en coordonnées machine, on se place au-dessus du point de départ de la
//! ligne choisie, on redescend doucement, puis on enchaîne la suite du programme.

use crate::toolpath::Toolpath;

pub struct Resume {
    pub lines: Vec<String>,
    /// Nombre de lignes ajoutées avant la suite du programme.
    pub preamble: usize,
}

fn fmt(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `n` : index (à partir de 0) de la première ligne à exécuter.
pub fn build(lines: &[String], tp: &Toolpath, n: usize) -> Option<Resume> {
    if n == 0 || n >= lines.len() {
        return None;
    }
    let mut units = "G21";
    let mut dist = "G90";
    let mut plane = "G17";
    let mut wcs = "G54";
    let mut feed: Option<f64> = None;
    let mut spindle = "M5";
    let mut speed: Option<f64> = None;
    for l in &lines[..n] {
        let b = l.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.' || b[j] == b'-' || b[j] == b'+') {
                j += 1;
            }
            if let Ok(v) = l[i + 1..j].parse::<f64>() {
                let g = (v * 10.0).round() as i32;
                match (c, g) {
                    (b'G', 200) => units = "G20",
                    (b'G', 210) => units = "G21",
                    (b'G', 900) => dist = "G90",
                    (b'G', 910) => dist = "G91",
                    (b'G', 170) => plane = "G17",
                    (b'G', 180) => plane = "G18",
                    (b'G', 190) => plane = "G19",
                    (b'G', 540) => wcs = "G54",
                    (b'G', 550) => wcs = "G55",
                    (b'G', 560) => wcs = "G56",
                    (b'G', 570) => wcs = "G57",
                    (b'G', 580) => wcs = "G58",
                    (b'G', 590) => wcs = "G59",
                    (b'M', 30) => spindle = "M3",
                    (b'M', 40) => spindle = "M4",
                    (b'M', 50) => spindle = "M5",
                    (b'F', _) => feed = Some(v),
                    (b'S', _) => speed = Some(v),
                    _ => {}
                }
            }
            i = j.max(i + 1);
        }
    }
    // Point de départ de la ligne n : fin du dernier trajet avant elle (en mm, repère pièce).
    let start = tp
        .segs
        .iter()
        .take_while(|s| (s.line as usize) < n)
        .last()
        .map(|s| s.b)?;
    let scale = if units == "G20" { 25.4 } else { 1.0 };
    let plunge = feed.map(|f| (f * scale).min(300.0)).unwrap_or(100.0);

    let mut out = vec![
        format!("G21 G90 {plane} {wcs}"),
        // Remontée en coordonnées machine, juste sous la butée haute.
        "G53 G0 Z-1".to_string(),
    ];
    if spindle != "M5" {
        out.push(format!(
            "{spindle} S{}",
            speed.map(|s| fmt(s as f32)).unwrap_or_else(|| "10000".into())
        ));
        out.push("G4 P3".into());
    }
    out.push(format!("G0 X{} Y{}", fmt(start[0]), fmt(start[1])));
    out.push(format!("G0 Z{}", fmt(start[2] + 2.0)));
    out.push(format!("G1 Z{} F{}", fmt(start[2]), fmt(plunge as f32)));
    let mut modal = format!("{units} {dist}");
    if let Some(f) = feed {
        modal += &format!(" F{}", fmt(f as f32));
    }
    out.push(modal);
    let preamble = out.len();
    out.extend(lines[n..].iter().cloned());
    Some(Resume { lines: out, preamble })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toolpath::parse_from;

    #[test]
    fn rebuilds_state_and_approaches_safely() {
        let lines: Vec<String> = [
            "G21 G90 G17",
            "G55",
            "M3 S12000",
            "G0 Z5",
            "G0 X10 Y10",
            "G1 Z-2 F150",
            "G1 X30 F600",
            "G1 Y30",
            "G1 X10",
        ]
        .iter()
        .map(|s| s.replace(' ', ""))
        .collect();
        let tp = parse_from(&lines, [0.0; 3]);
        let r = build(&lines, &tp, 7).unwrap();
        assert_eq!(
            &r.lines[..r.preamble],
            [
                "G21 G90 G17 G55",
                "G53 G0 Z-1",
                "M3 S12000",
                "G4 P3",
                "G0 X30 Y10",
                "G0 Z0",
                "G1 Z-2 F300",
                "G21 G90 F600"
            ]
        );
        assert_eq!(&r.lines[r.preamble..], ["G1Y30", "G1X10"]);
        assert!(build(&lines, &tp, 0).is_none());
        assert!(build(&lines, &tp, 99).is_none());
    }
}
