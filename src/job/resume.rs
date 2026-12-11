//! Reprise d'un programme à partir d'une ligne (après une coupure, une fraise cassée…).
//!
//! On rejoue l'état modal des lignes précédentes (unités, plan, repère, broche, avance),
//! on remonte Z, on se place au-dessus du point de départ de la ligne choisie, on redescend
//! doucement, puis on enchaîne la suite du programme.

use crate::job::gcode::Modal;
use crate::job::toolpath::Toolpath;

pub struct Resume {
    pub lines: Vec<String>,
    /// Nombre de lignes ajoutées avant la suite du programme.
    pub preamble: usize,
}

fn fmt(v: f32) -> String {
    crate::settings::fmt_num(f64::from(v))
}

/// Hauteur de remontée avant de rejoindre le point de reprise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Raise {
    /// Z machine du haut de la course, sous le contact d'origine (prise d'origine faite).
    Machine(f32),
    /// Z pièce, sans prise d'origine.
    Work(f32),
}

impl Raise {
    pub fn line(self) -> String {
        match self {
            Raise::Machine(z) => format!("G53 G0 Z{}", fmt(z)),
            Raise::Work(z) => format!("G90 G0 Z{}", fmt(z)),
        }
    }
}

/// `n` : index (à partir de 0) de la première ligne à exécuter.
pub fn build(lines: &[String], tp: &Toolpath, n: usize, raise: Raise) -> Option<Resume> {
    if n == 0 || n >= lines.len() {
        return None;
    }
    let modal = Modal::after(&lines[..n]);
    // Point de départ de la ligne n : fin du dernier trajet avant elle (en mm, repère pièce).
    let start = tp
        .segs
        .iter()
        .take_while(|s| (s.line as usize) < n)
        .last()
        .map(|s| s.b)?;
    let scale = if modal.inches { 25.4 } else { 1.0 };
    let plunge = modal.feed.map(|f| (f * scale).min(300.0)).unwrap_or(100.0);

    let mm = Modal {
        inches: false,
        absolute: true,
        ..modal.clone()
    };
    let mut out = vec![mm.frame_line(), raise.line()];
    if modal.spindle != 50 {
        out.push(format!(
            "M{} S{}",
            modal.spindle / 10,
            modal.speed.map(|s| fmt(s as f32)).unwrap_or_else(|| "10000".into())
        ));
        out.push("G4 P3".into());
    }
    out.push(format!("G0 X{} Y{}", fmt(start[0]), fmt(start[1])));
    out.push(format!("G0 Z{}", fmt(start[2] + 2.0)));
    out.push(format!("G1 Z{} F{}", fmt(start[2]), fmt(plunge as f32)));
    out.push(modal.restore_line());
    let preamble = out.len();
    out.extend(lines[n..].iter().cloned());
    Some(Resume { lines: out, preamble })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::toolpath::parse_from;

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
        let r = build(&lines, &tp, 7, Raise::Machine(-2.0)).unwrap();
        assert_eq!(
            &r.lines[..r.preamble],
            [
                "G21 G90 G17 G55",
                "G53 G0 Z-2",
                "M3 S12000",
                "G4 P3",
                "G0 X30 Y10",
                "G0 Z0",
                "G1 Z-2 F300",
                "G21 G90 G17 G55 G1 F600"
            ]
        );
        assert_eq!(&r.lines[r.preamble..], ["G1Y30", "G1X10"]);
        assert!(build(&lines, &tp, 0, Raise::Machine(-1.0)).is_none());
        assert!(build(&lines, &tp, 99, Raise::Machine(-1.0)).is_none());
        let r = build(&lines, &tp, 7, Raise::Work(5.0)).unwrap();
        assert_eq!(r.lines[1], "G90 G0 Z5", "sans origine, pas de G53");
    }

    /// A program without G54…G59 resumes in the work system active now, not in G54.
    #[test]
    fn resume_keeps_the_active_work_system() {
        let lines: Vec<String> = ["G21G90", "G0Z5", "G0X10Y10", "G1Z-1F100", "G1X30"]
            .map(String::from)
            .to_vec();
        let tp = parse_from(&lines, [0.0; 3]);
        let r = build(&lines, &tp, 4, Raise::Machine(-1.0)).unwrap();
        assert_eq!(r.lines[0], "G21 G90 G17");
        assert!(
            !r.lines[..r.preamble].iter().any(|l| l.contains("G54")),
            "{:?}",
            &r.lines[..r.preamble]
        );
    }
}
