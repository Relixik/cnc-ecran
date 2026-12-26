//! A G-code file as the screen runs it: its cleaned lines (`grbl::clean_line`), each with its line number in the
//! file. Everything inside the job (toolpath, resume, link) indexes the cleaned lines; everything the user reads or
//! types (errors, progress, resume line, history) uses the file's numbers, so comments and blank lines never shift
//! them.

use crate::job::gcode;
use crate::machine::grbl::{LINE_MAX, clean_line, forbidden_char};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    /// Non-empty cleaned lines, as sent to GRBL.
    pub lines: Vec<String>,
    /// 1-based file line of each cleaned line.
    pub file_lines: Vec<u32>,
}

impl Program {
    /// Cleans every line. A broken comment is refused with its file line; nothing else is checked, so the file list
    /// can preview a program `load` would refuse.
    pub fn clean(text: &str) -> Result<Program, String> {
        let mut p = Program::default();
        for (i, l) in text.lines().enumerate() {
            match clean_line(l) {
                Ok(Some(c)) => {
                    p.lines.push(c);
                    p.file_lines.push(u32::try_from(i + 1).unwrap_or(u32::MAX));
                }
                Ok(None) => {}
                Err(e) => {
                    return Err(format!(
                        "Ligne {} du fichier : {e} dans un commentaire. Corrige-le (FAO ou éditeur de texte).",
                        i + 1
                    ));
                }
            }
        }
        Ok(p)
    }

    /// `clean`, then every check a program must pass before it can run, on the cleaned lines only: a G92 written in
    /// a comment is not a G92.
    pub fn load(text: &str) -> Result<Program, String> {
        let p = Program::clean(text)?;
        p.check()?;
        Ok(p)
    }

    fn check(&self) -> Result<(), String> {
        for (i, l) in self.lines.iter().enumerate() {
            let n = self.file_line(i);
            if l.len() > LINE_MAX {
                return Err(format!(
                    "Ligne {n} du fichier trop longue pour GRBL : {} caractères utiles (hors commentaires et espaces), {LINE_MAX} au maximum",
                    l.len()
                ));
            }
            // GRBL runs `!`, `~`, `?` and bytes >= 0x80 as real-time commands wherever they are.
            if forbidden_char(l) {
                return Err(format!(
                    "Ligne {n} du fichier : caractère que GRBL prendrait pour une commande temps réel (accent, ! ~ ?) hors commentaire. Fichier abîmé ? Régénère-le en FAO."
                ));
            }
            // In a job a `$` line bypasses the guards, and `$H` silences GRBL past the link watchdog.
            if l.starts_with('$') {
                return Err(format!(
                    "Ligne {n} du fichier : commande $ (origine, déverrouillage…) interdite dans un programme. Retire-la et fais-la depuis l'écran."
                ));
            }
            // GRBL 1.1 has no tool table: it would stop the job at this line (error:20), the bit maybe in the stock.
            if gcode::words(l).iter().any(|&(c, v)| c == b'G' && gcode::code(v) == 430) {
                return Err(format!(
                    "Ligne {n} du fichier : G43 (longueur d'outil) inconnu de GRBL, qui arrêterait l'usinage à cette ligne. Régénère le fichier avec le post-processeur GRBL et refais le zéro Z à chaque fraise."
                ));
            }
        }
        if let Some((i, g)) = gcode::origin_change(&self.lines) {
            return Err(format!(
                "Ligne {} du fichier : {} déplace l'origine pièce en cours de programme, le contrôle de course ne peut pas le suivre. Retire-la et fais le zéro depuis l'écran.",
                self.file_line(i),
                gcode::g_word(g)
            ));
        }
        if let Some(i) = gcode::relative_tool_change(&self.lines) {
            return Err(format!(
                "Ligne {} du fichier : changement d'outil (M6) dans un programme en relatif (G91), la reprise ne saurait pas où repartir. Régénère le fichier en absolu (G90) en FAO.",
                self.file_line(i)
            ));
        }
        Ok(())
    }

    pub fn file_line(&self, i: usize) -> usize {
        file_line(&self.file_lines, i)
    }
}

/// 1-based file line of cleaned line `i`. Past the last one (a finished job), the lines that would follow it. An
/// empty map (lines the screen builds itself) numbers the lines as they are.
pub fn file_line(map: &[u32], i: usize) -> usize {
    match map.get(i) {
        Some(&n) => n as usize,
        None => map.last().map_or(0, |&n| n as usize) + i + 1 - map.len(),
    }
}

/// Cleaned line a resume at file line `n` (1-based) starts from: the first program line at `n` or after it, since a
/// comment or blank line holds nothing to run. `None` past the last one. An empty map: `n - 1`, unchecked.
pub fn index_at(map: &[u32], n: usize) -> Option<usize> {
    if map.is_empty() {
        return n.checked_sub(1);
    }
    map.iter().position(|&f| f as usize >= n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::gcode::Modal;
    use crate::job::toolpath;

    const EASYSHAPE: &str = r#"(easycam op n=1 type=profile tool=1 file="Trace 2" feed=1200 plunge=150 spindle=8000 depth=3 step=1 zmin=-3)"#;

    fn err(text: &str) -> String {
        Program::load(text).unwrap_err()
    }

    #[test]
    fn a_long_comment_alone_is_accepted_and_sends_nothing() {
        assert_eq!(EASYSHAPE.len(), 108);
        let p = Program::load(&format!("{EASYSHAPE}\r\n")).unwrap();
        assert!(p.lines.is_empty());
    }

    #[test]
    fn words_around_a_comment_are_kept() {
        let p = Program::load("G21\nG1 X10 (texte) Y5 F150\n").unwrap();
        assert_eq!(p.lines, ["G21", "G1X10Y5F150"]);
        assert_eq!(p.file_lines, [1, 2]);
    }

    #[test]
    fn a_long_comment_after_a_short_command_is_accepted() {
        let p = Program::load(&format!("G0 Z5 {EASYSHAPE}\nG1 X1 F100 ; {}", "x".repeat(150))).unwrap();
        assert_eq!(p.lines, ["G0Z5", "G1X1F100"]);
    }

    /// GRBL holds 80 bytes with the line end: 80 useful characters or more cannot be sent.
    #[test]
    fn a_long_gcode_line_is_refused_with_its_file_line() {
        let line = format!("G1 X{} F100", "1".repeat(73));
        assert_eq!(line.replace(' ', "").len(), 80);
        let e = err(&format!("{EASYSHAPE}\nG21\n\n{line}\n"));
        assert!(e.starts_with("Ligne 4 du fichier trop longue"), "{e}");
        assert!(e.contains("80 caractères utiles"), "{e}");
        let ok = format!("G1 X{} F100", "1".repeat(72));
        assert!(Program::load(&ok).is_ok(), "79 useful characters fit");
    }

    #[test]
    fn a_g92_counts_only_outside_a_comment() {
        assert!(Program::load("G21\n(G92 X0)\nG0 X1 ; G10 L20\n").is_ok());
        let e = err("G21\n(zéro)\nG92 X0\n");
        assert!(e.starts_with("Ligne 3 du fichier : G92 "), "{e}");
        assert!(err("G0X0\nG43.1Z2").starts_with("Ligne 2 du fichier : G43.1 "));
        assert!(err("G10L20P1X0").starts_with("Ligne 1 du fichier : G10 "));
        assert!(err("G92.1").starts_with("Ligne 1 du fichier : G92.1 "));
        assert!(Program::load("G0 X1\nG49").is_ok(), "safety line of many posts");
    }

    /// GRBL 1.1 knows G43.1 only: a G43 would stop the job mid-cut with error:20.
    #[test]
    fn a_g43_counts_only_outside_a_comment() {
        assert!(Program::load("G21\n(G43 H2 : outil 2)\nG0 Z5 ; G43\n").is_ok());
        let e = err("G21\n(outil 2)\nT2 M6\ng43 h2 z5\n");
        assert!(e.starts_with("Ligne 4 du fichier : G43 "), "{e}");
        assert!(err("G0 G43 H1 Z10").starts_with("Ligne 1 du fichier : G43 "));
    }

    #[test]
    fn a_system_command_counts_only_outside_a_comment() {
        assert!(Program::load("G21\n(voir $H)\nG0 X1 ; $X\n").is_ok());
        assert!(err("G21\n\n $H\nG0 X1\n").starts_with("Ligne 3 du fichier : commande $"));
        assert!(err("$J=G91X1F100").starts_with("Ligne 1 du fichier : commande $"));
    }

    /// Comments are stripped before sending, so they may hold accents or real-time characters; the sent part may not.
    #[test]
    fn realtime_bytes_count_only_outside_a_comment() {
        assert!(Program::load("G21\n(pièce n°2 ! ? ~ é)\nG0 X1 ; fin ~ à\n").is_ok());
        assert!(err("G21\nG0 X1\nG1 X2! F100\n").starts_with("Ligne 3 du fichier : caractère"));
        assert!(err("G1 Xé1").starts_with("Ligne 1 du fichier : caractère"));
        assert!(Program::load("G0 X1\tY2").is_ok(), "tab is whitespace, removed");
        for example in [
            include_str!("../../gcodes/exemple_carre.nc"),
            include_str!("../../gcodes/exemple_changement_outil.nc"),
            include_str!("../../gcodes/exemple_poche.nc"),
        ] {
            assert!(Program::load(example).is_ok());
        }
    }

    #[test]
    fn a_relative_tool_change_is_refused_with_its_file_line() {
        let e = err("G91\n(approche)\nG0X5\nG90\n(outil 2)\nT2M6\nG0X1Y1");
        assert!(e.starts_with("Ligne 6 du fichier : changement d'outil"), "{e}");
    }

    #[test]
    fn a_broken_comment_is_refused_with_its_file_line() {
        let e = err("G21\n(ok)\nG0 X1 (pas fermé\nG0 X2\n");
        assert!(
            e.starts_with("Ligne 3 du fichier : parenthèse « ( » jamais fermée"),
            "{e}"
        );
        let e = err("G21\r\n\r\n(fraise 3mm (plate) longueur 38)\r\n");
        assert!(e.starts_with("Ligne 3 du fichier : « ) » sans « ( »"), "{e}");
        // The list preview cleans too: a broken file has none.
        assert!(Program::clean("G0 X1 )").is_err());
    }

    #[test]
    fn crlf_blank_lines_and_accents() {
        let p =
            Program::load("(Gravure « été » — Ø3 mm)\r\n\r\nG21 G90\r\n   \r\n%\r\nG0 Z5 (dégagement)\r\n").unwrap();
        assert_eq!(p.lines, ["G21G90", "G0Z5"]);
        assert_eq!(p.file_lines, [3, 6]);
        assert!(Program::load("").unwrap().lines.is_empty());
    }

    #[test]
    fn a_comment_changes_neither_bounds_nor_path() {
        let plain = "G21 G90\nG0 Z5\nG0 X10 Y10\nG1 Z-1 F100\nG2 X20 Y10 I5 J0\nG1 Y20\nG0 Z5\n";
        let commented = format!(
            "{EASYSHAPE}\n(début)\nG21 G90 ; unités\n\nG0 Z5 (sécurité)\n(G92 X0) G0 X10 Y10\nG1 Z-1 F100 {EASYSHAPE}\nG2 X20 (arc ; sens horaire) Y10 I5 J0\nG1 Y20\n; fin\nG0 Z5\n"
        );
        let (a, b) = (Program::load(plain).unwrap(), Program::load(&commented).unwrap());
        assert_eq!(a.lines, b.lines);
        let (ta, tb) = (
            toolpath::parse_from(&a.lines, [0.0; 3]),
            toolpath::parse_from(&b.lines, [0.0; 3]),
        );
        assert_eq!((ta.min, ta.max), (tb.min, tb.max));
        let ends = |t: &toolpath::Toolpath| t.segs.iter().map(|s| (s.a, s.b)).collect::<Vec<_>>();
        assert_eq!(ends(&ta), ends(&tb));
    }

    #[test]
    fn file_lines_and_cleaned_lines_map_both_ways() {
        let map = [3, 4, 9, 10];
        assert_eq!(file_line(&map, 0), 3);
        assert_eq!(file_line(&map, 2), 9);
        assert_eq!(file_line(&map, 4), 11, "past the end");
        assert_eq!(file_line(&[], 4), 5, "lines built by the screen");
        assert_eq!(index_at(&map, 1), Some(0));
        assert_eq!(index_at(&map, 4), Some(1));
        assert_eq!(
            index_at(&map, 5),
            Some(2),
            "a comment line resumes at the next program line"
        );
        assert_eq!(index_at(&map, 10), Some(3));
        assert_eq!(index_at(&map, 11), None);
        assert_eq!(index_at(&[], 5), Some(4));
        assert_eq!(index_at(&[], 0), None);
    }

    /// The modal state replayed before a resume comes from the program lines before it, whatever comments sit
    /// between them.
    #[test]
    fn a_resume_after_comments_keeps_its_line_and_modal_state() {
        let text = format!(
            "{EASYSHAPE}\n(op 1)\nG20 G91 G18\nG21 G90 ; mm absolu\n(plan XY)\nG17\nG0 Z5\nG0 X10 Y10\n{EASYSHAPE}\nG1 Z-1 F150 (plongée)\n(passe)\n; commentaire\nG1 X30\nG1 Y30\n"
        );
        let p = Program::load(&text).unwrap();
        let tp = toolpath::parse_from(&p.lines, [0.0; 3]);
        // File line 12 is a comment: the resume starts at line 13, « G1 X30 ».
        let i = index_at(&p.file_lines, 12).unwrap();
        assert_eq!((p.lines[i].as_str(), p.file_line(i)), ("G1X30", 13));
        let m = Modal::after(&p.lines[..i]);
        assert_eq!((m.inches, m.absolute, m.plane, m.feed), (false, true, 170, Some(150.0)));
        let r = crate::job::resume::build(&p.lines, &tp, i, crate::job::resume::Raise::Work(10.0)).unwrap();
        assert_eq!(r.lines[0], "G21 G90 G17 G94");
        assert!(r.lines.contains(&"G0 X10 Y10".to_string()), "{:?}", r.lines);
        assert_eq!(r.lines[r.preamble - 1], "G21 G90 G17 G94 G1 F150");
        assert_eq!(&r.lines[r.preamble..], ["G1X30", "G1Y30"]);
    }
}
