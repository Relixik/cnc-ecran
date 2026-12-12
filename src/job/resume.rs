//! Reprise d'un programme à partir d'une ligne (après une coupure, une fraise cassée…).
//!
//! On rejoue l'état modal des lignes précédentes (unités, plan, repère, broche, avance),
//! on remonte Z, on se place au-dessus du point de départ de la ligne choisie, on redescend
//! doucement, puis on enchaîne la suite du programme.

use crate::job::gcode::{Modal, Tracker, code, g_word, is_motion, machine_moves, non_modal_axes, words};
use crate::job::toolpath::Toolpath;
use crate::machine::grbl::LINE_MAX;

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
    /// Z machine : haut de la course sous le contact d'origine, ou, sans origine, hauteur déjà atteinte (M6).
    Machine(f32),
    /// Z pièce, sans prise d'origine.
    Work(f32),
}

impl Raise {
    /// En mm : GRBL lit la cote dans les unités où il est, et un programme en pouces le laisse en G20.
    pub fn line(self) -> String {
        match self {
            Raise::Machine(z) => format!("G21 G53 G0 Z{}", fmt(z)),
            Raise::Work(z) => format!("G21 G90 G0 Z{}", fmt(z)),
        }
    }
}

/// Pourquoi le point de départ de la ligne `n` n'est pas sûr : les trajets en G91 dépendent de la position de la
/// fraise au moment où GRBL les a lus, que ni le reset ni un rechargement ne redonnent. G92 est refusé au chargement.
fn unsafe_start(lines: &[String], n: usize) -> Option<String> {
    let mut t = Tracker::new([0.0; 3]);
    for l in &lines[..n] {
        if t.step(l).is_some() && !t.modal.absolute {
            return Some("le programme se déplace en relatif (G91) avant cette ligne".into());
        }
    }
    None
}

/// Mouvement en mode arc continué sans son G2/G3 : la ligne de remise en état laisse G80, qui refuserait ses axes
/// (error:31). On lui rend son code ; sans mot d'axe, G2/G3 serait refusé (error:26), et à côté de G10/G28/G30/G53/G92,
/// dont les axes ne sont pas un mouvement d'arc, aussi (error:24).
fn with_motion(line: &str, before: &Modal) -> String {
    let w = words(line);
    let has_motion = w.iter().any(|&(c, v)| c == b'G' && is_motion(code(v)));
    let has_axis = w.iter().any(|&(c, _)| matches!(c, b'X' | b'Y' | b'Z'));
    if matches!(before.motion, 20 | 30) && !has_motion && has_axis && non_modal_axes(&w).is_none() {
        format!("{}{line}", g_word(before.motion))
    } else {
        line.to_string()
    }
}

/// `n` : index (à partir de 0) de la première ligne à exécuter.
pub fn build(lines: &[String], tp: &Toolpath, n: usize, raise: Raise) -> Result<Resume, String> {
    if n == 0 || n >= lines.len() {
        return Err("aucun déplacement avant".into());
    }
    if let Some(e) = unsafe_start(lines, n) {
        return Err(e);
    }
    let modal = Modal::after(&lines[..n]);
    // Point de départ de la ligne n : fin du dernier trajet avant elle (en mm, repère pièce).
    let last = tp
        .segs
        .iter()
        .take_while(|s| (s.line as usize) < n)
        .last()
        .ok_or("aucun déplacement avant")?;
    let start = last.b;
    // Le Z suivi ignore G53/G28/G30 : s'il y en a une sur Z depuis la dernière ligne qui a fixé Z en repère pièce
    // (ou sur la ligne n), ce Z est périmé et on reste en haut.
    let z_set = lines[..n].iter().rposition(|l| {
        let w = words(l);
        w.iter().any(|&(c, _)| c == b'Z') && !matches!(non_modal_axes(&w), Some(100 | 530 | 920..=923))
    });
    let retracted = machine_moves(&lines[..=n])
        .iter()
        .any(|m| m.target[2].is_some() && z_set.is_none_or(|z| m.line >= z));
    let plunge = modal
        .feed
        .filter(|_| !modal.inverse_time)
        .map(|f| f.min(300.0))
        .unwrap_or(100.0);

    let mut out = vec![modal.mm_frame_line(), raise.line()];
    out.extend(modal.spindle_lines());
    out.push(format!("G0 X{} Y{}", fmt(start[0]), fmt(start[1])));
    // Un rapide qui nomme Z descend lui-même ; sans Z, il resterait à la hauteur de remontée. Après une remontée
    // machine, redescendre ferait passer la ligne à la hauteur de coupe d'avant.
    let rapid_z = Modal::after(&lines[..=n]).motion == 0 && words(&lines[n]).iter().any(|&(c, _)| c == b'Z');
    if !rapid_z && !retracted {
        out.push(format!("G0 Z{}", fmt((start[2] + 2.0).min(tp.max[2]).max(start[2]))));
        out.push(format!("G1 Z{} F{}", fmt(start[2]), fmt(plunge as f32)));
    }
    // Les lignes sans axe ni mouvement (M8, F…) laissent le mode arc à la suivante, qui reçoit alors la G80.
    let first_move = (n..lines.len())
        .find(|&i| {
            words(&lines[i])
                .iter()
                .any(|&(c, v)| matches!(c, b'X' | b'Y' | b'Z') || (c == b'G' && is_motion(code(v))))
        })
        .unwrap_or(n);
    // Le G2/G3 rendu allonge la ligne : au-delà de ce que GRBL lit, elle serait refusée fraise dans la matière.
    // Lignes déjà nettoyées au chargement (et lignes nivelées construites à partir d'elles).
    if with_motion(&lines[first_move], &modal).len() > LINE_MAX {
        return Err("ligne d'arc trop longue une fois complétée de son G2/G3".into());
    }
    out.push(modal.restore_line(&lines[first_move]));
    let preamble = out.len();
    out.extend(lines[n..].iter().enumerate().map(|(i, l)| {
        if n + i == first_move {
            with_motion(l, &modal)
        } else {
            l.clone()
        }
    }));
    Ok(Resume { lines: out, preamble })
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
                "G21 G90 G17 G94 G55",
                "G21 G53 G0 Z-2",
                "M3 S12000",
                "G4 P3",
                "G0 X30 Y10",
                "G0 Z0",
                "G1 Z-2 F300",
                "G21 G90 G17 G94 G55 G1 F600"
            ]
        );
        assert_eq!(&r.lines[r.preamble..], ["G1Y30", "G1X10"]);
        assert!(build(&lines, &tp, 0, Raise::Machine(-1.0)).is_err());
        assert!(build(&lines, &tp, 99, Raise::Machine(-1.0)).is_err());
        let r = build(&lines, &tp, 7, Raise::Work(5.0)).unwrap();
        assert_eq!(r.lines[1], "G21 G90 G0 Z5", "sans origine, pas de G53");
    }

    fn prog(l: &[&str]) -> (Vec<String>, Toolpath) {
        let lines: Vec<String> = l.iter().map(|s| s.to_string()).collect();
        let tp = parse_from(&lines, [0.0; 3]);
        (lines, tp)
    }

    /// Le suivi ne voit pas une remontée G53 : redescendre avant un rapide le ferait passer à la hauteur de coupe.
    #[test]
    fn a_rapid_resumes_at_the_raise_height() {
        let (lines, tp) = prog(&[
            "G21G90",
            "G0Z5",
            "G0X10Y0",
            "G1Z-2F100",
            "G1X20",
            "G53G0Z-1",
            "G0X50Y50",
            "G0Z1",
            "G1Z-2",
        ]);
        let r = build(&lines, &tp, 6, Raise::Machine(-1.0)).unwrap();
        let pre = &r.lines[..r.preamble];
        assert!(pre.contains(&"G0 X20 Y0".to_string()), "{pre:?}");
        assert!(
            !pre.iter().any(|l| l.starts_with("G0 Z") || l.starts_with("G1 Z")),
            "{pre:?}"
        );
    }

    /// Même cas après une remontée G53, mais la ligne suivante est une coupe : elle a tourné à la hauteur de la
    /// remontée, l'approche ne doit pas la ramener à la profondeur d'avant.
    #[test]
    fn a_cut_after_a_machine_retract_stays_up() {
        for retract in ["G53G0Z-1", "G28G91Z0"] {
            let (lines, tp) = prog(&[
                "G21G90",
                "G0Z5",
                "G0X10Y0",
                "G1Z-2F100",
                "G1X20",
                retract,
                "G90",
                "G1X50Y50F600",
            ]);
            let r = build(&lines, &tp, 7, Raise::Machine(-1.0)).unwrap();
            let pre = &r.lines[..r.preamble];
            assert!(
                !pre.iter().any(|l| l.starts_with("G0 Z") || l.starts_with("G1 Z")),
                "{retract} : {pre:?}"
            );
        }
    }

    /// GRBL lit la remontée dans les unités où il est : un programme en pouces change Z-1 en Z-25,4.
    #[test]
    fn the_raise_is_in_millimetres() {
        assert_eq!(Raise::Machine(-1.0).line(), "G21 G53 G0 Z-1");
        assert_eq!(Raise::Work(5.0).line(), "G21 G90 G0 Z5");
    }

    /// Les trajets relatifs partent de la position de la fraise au chargement, qu'un rechargement après une coupure
    /// change.
    #[test]
    fn refuses_after_relative_moves() {
        let (lines, tp) = prog(&["G21G90", "G0X0Y0Z5", "G91", "G1Z-7F100", "G1X10", "G90", "G1X20"]);
        let e = build(&lines, &tp, 6, Raise::Machine(-1.0)).err().unwrap();
        assert!(e.contains("G91"), "{e}");
        // G91 G28 Z0 ne déplace rien en repère pièce.
        let (lines, tp) = prog(&["G91G28Z0", "G90", "G0X0Y0Z5", "G1Z-1F100", "G1X10"]);
        assert!(build(&lines, &tp, 4, Raise::Machine(-1.0)).is_ok());
    }

    /// La ligne de remise en état finit par G80 : un arc continué sans son G2/G3 prendrait error:31, fraise dans
    /// la matière.
    #[test]
    fn an_arc_without_its_g_word_gets_it_back() {
        let (lines, tp) = prog(&["G21G90", "G0X0Y0Z1", "G1Z-1F100", "G2X10Y0I5J0", "X0Y0I-5J0", "F200"]);
        let r = build(&lines, &tp, 4, Raise::Machine(-1.0)).unwrap();
        assert!(r.lines[r.preamble - 1].contains("G80"), "{:?}", r.lines);
        assert_eq!(r.lines[r.preamble], "G2X0Y0I-5J0");
        // Sans mot d'axe, G2 serait error:26.
        let r = build(&lines, &tp, 5, Raise::Machine(-1.0)).unwrap();
        assert_eq!(r.lines[r.preamble], "F200");
    }

    /// Un arc continué de 78 caractères en fait 80 avec son G2 : GRBL le refuserait (error:11) après l'approche.
    #[test]
    fn a_continued_arc_too_long_with_its_g_word_is_refused() {
        let arc = format!("X0.{}Y0I-5J0", "0".repeat(68));
        let (lines, tp) = prog(&["G21G90", "G0X0Y0Z1", "G1Z-1F100", "G2X10Y0I5J0", &arc]);
        assert!(build(&lines, &tp, 4, Raise::Machine(-1.0)).is_err());
    }

    /// Reprise sur une ligne sans axe (M8, F…) : c'est l'arc suivant qui doit retrouver son G2.
    #[test]
    fn an_arc_after_a_line_without_axis_gets_it_back() {
        let (lines, tp) = prog(&["G21G90", "G0X0Y0Z1", "G1Z-1F100", "G2X10Y0I5J0", "M8", "X0Y0I-5J0"]);
        let r = build(&lines, &tp, 4, Raise::Machine(-1.0)).unwrap();
        assert_eq!(r.lines[r.preamble..], ["M8", "G2X0Y0I-5J0"]);
    }

    /// Un trajet X/Y après la remontée ne redescend pas la fraise : le Z suivi est encore celui d'avant la remontée,
    /// et redescendre là ferait entrer un rapide dans la matière non usinée.
    #[test]
    fn an_x_y_move_after_a_machine_retract_stays_up() {
        for retract in ["G53G0Z-1", "G28"] {
            let (lines, tp) = prog(&[
                "G21G90",
                "G0Z5",
                "G0X10Y0",
                "G1Z-20F100",
                "G1X20",
                retract,
                "G0X50Y50",
                "G1Z-3F100",
            ]);
            let r = build(&lines, &tp, 7, Raise::Machine(-1.0)).unwrap();
            let pre = &r.lines[..r.preamble];
            assert!(
                !pre.iter().any(|l| l.starts_with("G0 Z") || l.starts_with("G1 Z")),
                "{retract} : {pre:?}"
            );
        }
    }

    /// Une ligne G28/G30 juste après un arc a un mot d'axe mais n'est pas un arc : G2 devant elle donne error:24
    /// (gcode.c), fraise déjà descendue. Sa remontée est sur la ligne choisie elle-même.
    #[test]
    fn a_retract_after_an_arc_is_sent_as_written() {
        let (lines, tp) = prog(&[
            "G21G90",
            "G0X0Y0Z1",
            "G1Z-1F100",
            "G2X10Y0I5J0",
            "G91G28Z0",
            "G90",
            "G0X20Y20",
        ]);
        let r = build(&lines, &tp, 4, Raise::Machine(-1.0)).unwrap();
        assert_eq!(r.lines[r.preamble], "G91G28Z0");
        let pre = &r.lines[..r.preamble];
        assert!(!pre.iter().any(|l| l.starts_with("G1 Z")), "{pre:?}");
    }

    /// L'approche ne doit pas monter au-dessus du haut du programme, celui que le contrôle de course a accepté.
    #[test]
    fn the_approach_stays_under_the_program_top() {
        let (lines, tp) = prog(&["G21G90", "G0X0Y0Z0", "G1X10F100", "G1X20"]);
        let r = build(&lines, &tp, 3, Raise::Machine(-1.0)).unwrap();
        let pre = &r.lines[..r.preamble];
        assert!(pre.contains(&"G0 Z0".to_string()), "{pre:?}");
    }

    /// Un programme sans G54…G59 reprend dans le repère actif maintenant, pas en G54.
    #[test]
    fn resume_keeps_the_active_work_system() {
        let lines: Vec<String> = ["G21G90", "G0Z5", "G0X10Y10", "G1Z-1F100", "G1X30"]
            .map(String::from)
            .to_vec();
        let tp = parse_from(&lines, [0.0; 3]);
        let r = build(&lines, &tp, 4, Raise::Machine(-1.0)).unwrap();
        assert_eq!(r.lines[0], "G21 G90 G17 G94");
        assert!(
            !r.lines[..r.preamble].iter().any(|l| l.contains("G54")),
            "{:?}",
            &r.lines[..r.preamble]
        );
    }

    /// Un rapide sans Z laisse la fraise à la hauteur de remontée : l'approche doit la redescendre, sinon chaque
    /// coupe jusqu'au prochain mot Z se fait en l'air.
    #[test]
    fn a_rapid_without_z_still_gets_the_approach() {
        let (lines, tp) = prog(&["G21G90", "G0Z5", "G0X0Y0", "G1Z-2F100", "G1X20F600", "G0X0Y10", "G1X20"]);
        let r = build(&lines, &tp, 5, Raise::Machine(-1.0)).unwrap();
        assert!(
            r.lines[..r.preamble].contains(&"G1 Z-2 F300".to_string()),
            "{:?}",
            &r.lines[..r.preamble]
        );
    }
}
