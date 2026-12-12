//! G-code words and GRBL modal state, read from cleaned lines (`grbl::clean_gcode_line`).

/// Words of a cleaned line: (uppercase letter, value). A letter without a valid number is skipped.
pub fn words(line: &str) -> Vec<(u8, f64)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let mut j = i + 1;
        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.' || b[j] == b'-' || b[j] == b'+') {
            j += 1;
        }
        if c.is_ascii_alphabetic()
            && let Ok(v) = line[i + 1..j].parse::<f64>()
        {
            out.push((c.to_ascii_uppercase(), v));
        }
        i = j.max(i + 1);
    }
    out
}

/// Words of a cleaned line with their raw text (`"X-1.50"`), so a line can be rebuilt with some words left out
/// and the others copied as written.
pub fn raw_words(line: &str) -> Vec<(u8, &str)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let mut j = i + 1;
        while j < b.len() && !b[j].is_ascii_alphabetic() {
            j += 1;
        }
        out.push((b[i].to_ascii_uppercase(), &line[i..j]));
        i = j;
    }
    out
}

/// G or M number × 10, so G38.2 is 382 and M3 is 30.
pub fn code(v: f64) -> i32 {
    (v * 10.0).round() as i32
}

/// `G` word for a code × 10: 170 → "G17", 382 → "G38.2".
pub fn g_word(n: i32) -> String {
    if n % 10 == 0 {
        format!("G{}", n / 10)
    } else {
        format!("G{}.{}", n / 10, n % 10)
    }
}

/// GRBL modal state after a sequence of lines. Codes are stored × 10 (see `code`).
#[derive(Clone, Debug, PartialEq)]
pub struct Modal {
    /// Motion mode: 0, 10, 20, 30, 382…385, 800.
    pub motion: i32,
    pub absolute: bool,
    pub inches: bool,
    /// 170, 180 or 190.
    pub plane: i32,
    /// G93: F is moves per minute, not mm/min.
    pub inverse_time: bool,
    /// 540 to 590; `None` until the program selects one, GRBL then keeps the active system.
    pub wcs: Option<i32>,
    /// mm/min as GRBL keeps it (an F under G20 is converted once); under G93, moves per minute as written.
    pub feed: Option<f64>,
    /// 30, 40 or 50.
    pub spindle: i32,
    pub speed: Option<f64>,
    /// Last `T` word: often on its own line before `M6`.
    pub tool: Option<u32>,
}

impl Default for Modal {
    /// GRBL's state after power-up or reset.
    fn default() -> Self {
        Modal {
            motion: 0,
            absolute: true,
            inches: false,
            plane: 170,
            inverse_time: false,
            wcs: None,
            feed: None,
            spindle: 50,
            speed: None,
            tool: None,
        }
    }
}

impl Modal {
    pub fn apply(&mut self, line: &str) {
        let mut f = None;
        for (c, v) in words(line) {
            let n = code(v);
            match (c, n) {
                (b'G', 0 | 10 | 20 | 30 | 382..=385 | 800) => self.motion = n,
                (b'G', 900) => self.absolute = true,
                (b'G', 910) => self.absolute = false,
                (b'G', 200) => self.inches = true,
                (b'G', 210) => self.inches = false,
                (b'G', 170 | 180 | 190) => self.plane = n,
                (b'G', 930) => self.inverse_time = true,
                (b'G', 940) => self.inverse_time = false,
                (b'G', 540..=590) if n % 10 == 0 => self.wcs = Some(n),
                (b'M', 30 | 40 | 50) => self.spindle = n,
                // M2/M30 end the program: GRBL stops the spindle.
                (b'M', 20 | 300) => self.spindle = 50,
                (b'F', _) => f = Some(v),
                (b'S', _) => self.speed = Some(v),
                (b'T', _) if v >= 0.0 => self.tool = Some(v as u32),
                _ => {}
            }
        }
        // F is read in the units of its whole line, wherever the G20 stands in it.
        if let Some(v) = f {
            let inch = self.inches && !self.inverse_time;
            self.feed = Some(if inch { v * 25.4 } else { v });
        }
    }

    /// State after `lines`, from GRBL's reset state.
    pub fn after(lines: &[String]) -> Self {
        let mut m = Modal::default();
        for l in lines {
            m.apply(l);
        }
        m
    }

    /// Units, distance mode, plane, feed mode and work system (if the program chose one), as one line.
    pub fn frame_line(&self) -> String {
        let mut s = format!(
            "{} {} {} {}",
            if self.inches { "G20" } else { "G21" },
            if self.absolute { "G90" } else { "G91" },
            g_word(self.plane),
            if self.inverse_time { "G93" } else { "G94" }
        );
        if let Some(w) = self.wcs {
            s += &format!(" {}", g_word(w));
        }
        s
    }

    /// One line that puts GRBL back in this state (spindle aside), before the program goes on with `next`. A probe or
    /// arc mode becomes G80: an axis word left alone must not start a probe, and GRBL refuses G2/G3 without one
    /// (error:26), dropping the whole line. Under G80 GRBL refuses any axis word, even on G28/G30 (error:31): before
    /// a G28/G30 line with an axis and no motion word, those modes become G0 instead.
    pub fn restore_line(&self, next: &str) -> String {
        let w = words(next);
        let retract = matches!(non_modal_axes(&w), Some(280 | 300))
            && w.iter().any(|&(c, _)| matches!(c, b'X' | b'Y' | b'Z'))
            && !w
                .iter()
                .any(|&(c, v)| c == b'G' && matches!(code(v), 0 | 10 | 20 | 30 | 382..=385 | 800));
        let motion = match self.motion {
            20 | 30 | 382..=385 if retract => 0,
            20 | 30 | 382..=385 => 800,
            m => m,
        };
        let mut s = format!("{} {}", self.frame_line(), g_word(motion));
        if let Some(f) = self.feed {
            let f = if self.inches && !self.inverse_time { f / 25.4 } else { f };
            s += &format!(" F{}", crate::settings::fmt_num(f));
        }
        s
    }

    /// Spindle back on after a stop, with the time it needs to reach its speed (GRBL waits for nothing).
    pub fn spindle_lines(&self) -> Vec<String> {
        if self.spindle == 50 {
            return Vec::new();
        }
        let speed = self
            .speed
            .map(|s| format!(" S{}", crate::settings::fmt_num(s)))
            .unwrap_or_default();
        vec![format!("M{}{speed}", self.spindle / 10), "G4 P3".into()]
    }
}

/// Non-modal codes whose axis words are not a move in work coordinates: G10, G28, G30, G53, G92.
pub fn non_modal_axes(w: &[(u8, f64)]) -> Option<i32> {
    w.iter()
        .filter(|&&(c, _)| c == b'G')
        .map(|&(_, v)| code(v))
        .find(|n| matches!(n, 100 | 280 | 281 | 300 | 301 | 530 | 920..=923))
}

/// First line of a file (1-based) that moves the work origin (G10, G43.1, G92, G92.1), and its G code × 10: the
/// travel check would miss the shift. G49 is left out: posts write it in their safety line, and it only cancels a
/// tool offset (G43.1).
pub fn origin_change_line(text: &str) -> Option<(usize, i32)> {
    text.lines().enumerate().find_map(|(i, l)| {
        let clean = crate::machine::grbl::clean_gcode_line(l)?;
        words(&clean)
            .iter()
            .filter(|&&(c, _)| c == b'G')
            .map(|&(_, v)| code(v))
            .find(|n| matches!(n, 100 | 431 | 920 | 921))
            .map(|n| (i + 1, n))
    })
}

/// A move whose target is in machine coordinates, in mm: G53, or G28/G30 to the position stored in GRBL.
#[derive(Clone, Debug, PartialEq)]
pub struct MachineMove {
    /// Index of the cleaned line.
    pub line: usize,
    /// 530, 280 or 300.
    pub code: i32,
    /// Machine target of each moved axis. G28/G30 count as machine 0, GRBL's stored position until G28.1/G30.1
    /// changes it.
    pub target: [Option<f64>; 3],
}

/// Machine-coordinate moves of a program: the travel check in work coordinates does not see them.
pub fn machine_moves(lines: &[String]) -> Vec<MachineMove> {
    let mut modal = Modal::default();
    let mut out = Vec::new();
    for (line, l) in lines.iter().enumerate() {
        modal.apply(l);
        let w = words(l);
        let Some(code) = non_modal_axes(&w).filter(|c| matches!(c, 530 | 280 | 300)) else {
            continue;
        };
        let scale = if modal.inches { 25.4 } else { 1.0 };
        let mut target = [None; 3];
        for &(c, v) in &w {
            if let Some(k) = b"XYZ".iter().position(|&a| a == c) {
                target[k] = Some(if code == 530 { v * scale } else { 0.0 });
            }
        }
        if target == [None; 3] {
            if code == 530 {
                continue;
            }
            target = [Some(0.0); 3];
        }
        out.push(MachineMove { line, code, target });
    }
    out
}

/// A move of the program, in mm and work coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Move {
    pub from: [f64; 3],
    pub to: [f64; 3],
    /// Motion mode × 10 (0, 10, 20, 30, 382…).
    pub motion: i32,
}

/// Follows the programmed position through G20/G21, G90/G91 and missing axis words.
#[derive(Clone, Debug)]
pub struct Tracker {
    pub modal: Modal,
    /// Programmed position, mm, work coordinates.
    pub pos: [f64; 3],
}

impl Tracker {
    pub fn new(start: [f64; 3]) -> Self {
        Tracker {
            modal: Modal::default(),
            pos: start,
        }
    }

    /// Applies a cleaned line; returns the move it makes, if any. Lines with G10/G53/G92 move nothing here (see
    /// `non_modal_axes`); G28/G30 give their intermediate point, a rapid in work coordinates, and the stored machine
    /// position that follows is left to `machine_moves`.
    pub fn step(&mut self, line: &str) -> Option<Move> {
        let w = words(line);
        self.modal.apply(line);
        let home = match non_modal_axes(&w) {
            Some(280 | 300) => true,
            Some(_) => return None,
            None if self.modal.motion == 800 => return None,
            None => false,
        };
        let scale = if self.modal.inches { 25.4 } else { 1.0 };
        let from = self.pos;
        let mut to = from;
        let mut moved = false;
        for &(c, v) in &w {
            let k = match c {
                b'X' => 0,
                b'Y' => 1,
                b'Z' => 2,
                _ => continue,
            };
            to[k] = if self.modal.absolute {
                v * scale
            } else {
                to[k] + v * scale
            };
            moved = true;
        }
        if !moved || (home && to == from) {
            return None;
        }
        self.pos = to;
        Some(Move {
            from,
            to,
            motion: if home { 0 } else { self.modal.motion },
        })
    }
}

/// Whether a program moves before choosing its units (G20/G21) and its distance mode (G90/G91): GRBL keeps G20
/// after M2/M30 and G91 until a reset, so such a program runs in the mode left by the previous one or the console.
pub fn open_modes(lines: &[String]) -> (bool, bool) {
    let (mut units, mut distance) = (false, false);
    for l in lines {
        let w = words(l);
        for &(c, v) in &w {
            match (c, code(v)) {
                (b'G', 200 | 210) => units = true,
                (b'G', 900 | 910) => distance = true,
                _ => {}
            }
        }
        if w.iter().any(|&(c, _)| matches!(c, b'X' | b'Y' | b'Z')) {
            return (!units, !distance);
        }
    }
    (false, false)
}

/// Programmed X/Y after `lines`, in mm and work coordinates. `None` for an axis no absolute move has set, or one a
/// relative move or a machine move (G53, G28, G30) has taken somewhere the tracker does not know.
pub fn xy_after(lines: &[String]) -> [Option<f64>; 2] {
    let mut t = Tracker::new([0.0; 3]);
    let mut xy = [None; 2];
    for l in lines {
        let w = words(l);
        let named = |a: u8| w.iter().any(|&(c, _)| c == a);
        let no_axis = !named(b'X') && !named(b'Y') && !named(b'Z');
        let moved = t.step(l).is_some();
        for (k, a) in b"XY".iter().copied().enumerate() {
            match non_modal_axes(&w) {
                Some(280 | 300) if named(a) || no_axis => xy[k] = None,
                Some(530) if named(a) => xy[k] = None,
                Some(_) => {}
                None if moved && named(a) => xy[k] = t.modal.absolute.then_some(t.pos[k]),
                None => {}
            }
        }
    }
    xy
}

/// Rapid to the known axes of `xy`, in mm and absolute, in the program's work system.
pub fn xy_return_line(modal: &Modal, xy: [Option<f64>; 2]) -> Option<String> {
    let axes: String = xy
        .iter()
        .zip(["X", "Y"])
        .filter_map(|(v, a)| v.map(|v| format!(" {a}{}", crate::settings::fmt_num(v))))
        .collect();
    if axes.is_empty() {
        return None;
    }
    let mm = Modal {
        inches: false,
        absolute: true,
        inverse_time: false,
        ..modal.clone()
    };
    Some(format!("{} G0{axes}", mm.frame_line()))
}

/// First M6 of a file (1-based line) a resume cannot handle: the X/Y it happens at comes from relative moves, or the
/// first move after it is relative and would start from the top of the travel.
pub fn relative_tool_change_line(text: &str) -> Option<usize> {
    let mut t = Tracker::new([0.0; 3]);
    let mut relative_xy = [false; 2];
    let mut pending = None;
    for (i, l) in text.lines().enumerate() {
        let Some(clean) = crate::machine::grbl::clean_gcode_line(l) else {
            continue;
        };
        let w = words(&clean);
        // GRBL changes the tool before it runs the line's move.
        if w.iter().any(|&(c, v)| c == b'M' && code(v) == 60) {
            if relative_xy.contains(&true) {
                return Some(i + 1);
            }
            pending = Some(i + 1);
        }
        if t.step(&clean).is_none() {
            continue;
        }
        if let Some(n) = pending.take()
            && !t.modal.absolute
        {
            return Some(n);
        }
        for (k, a) in b"XY".iter().copied().enumerate() {
            if w.iter().any(|&(c, _)| c == a) {
                relative_xy[k] = !t.modal.absolute;
            }
        }
    }
    None
}

/// GRBL's work coordinate systems.
pub const WCS: [&str; 6] = ["G54", "G55", "G56", "G57", "G58", "G59"];

/// Work coordinate systems (`G54`…`G59`) a program selects, in order of first use.
pub fn wcs_used(lines: &[String]) -> Vec<String> {
    let mut used = Vec::new();
    for l in lines {
        for (c, v) in words(l) {
            let n = code(v);
            if c == b'G' && (540..=590).contains(&n) && n % 10 == 0 {
                let w = g_word(n);
                if !used.contains(&w) {
                    used.push(w);
                }
            }
        }
    }
    used
}

/// X/Y bounds (min, max) of the cutting moves (below Z0) of a program started from `start` (work, mm): a G91
/// program cuts from where the bit is.
pub fn cut_bounds(lines: &[String], start: [f64; 3]) -> Option<([f64; 2], [f64; 2])> {
    let mut t = Tracker::new(start);
    let mut b: Option<([f64; 2], [f64; 2])> = None;
    for l in lines {
        let Some(m) = t.step(l) else { continue };
        if !(matches!(m.motion, 0 | 10 | 20 | 30) && (m.from[2] < 0.0 || m.to[2] < 0.0)) {
            continue;
        }
        for p in [m.from, m.to] {
            let (lo, hi) = b.get_or_insert(([p[0], p[1]], [p[0], p[1]]));
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GRBL keeps G20 after M2/M30 and G91 until a reset: a program that moves before choosing runs in whatever a
    /// previous program or the console left.
    #[test]
    fn modes_a_program_leaves_to_grbl() {
        let open = |l: &[&str]| open_modes(&lines(l));
        assert_eq!(open(&["G0X10Y10", "G1Z-1F100"]), (true, true));
        assert_eq!(open(&["G21 G90", "G0X10"]), (false, false));
        assert_eq!(open(&["G21 G0X10", "G90"]), (false, true));
        assert_eq!(open(&["G91 G0Z5", "G20"]), (true, false));
        // No move at all: nothing depends on the state left.
        assert_eq!(open(&["M3 S1000", "G4 P1"]), (false, false));
        // G28 without axis words goes to the stored machine position, in no unit.
        assert_eq!(open(&["G28", "G21 G90 G0X1"]), (false, false));
    }

    #[test]
    fn work_systems_used_by_a_program() {
        assert_eq!(
            wcs_used(&lines(&["G21", "G54 G0X0", "G1X5", "G55", "G54"])),
            ["G54", "G55"]
        );
        assert!(wcs_used(&lines(&["G0X0", "G53G0Z0", "G54.1"])).is_empty());
    }

    #[test]
    fn tracker_follows_units_relative_moves_and_missing_words() {
        let mut t = Tracker::new([0.0; 3]);
        assert_eq!(t.step("G21G90"), None);
        let m = t.step("G0X10Y5").unwrap();
        assert_eq!((m.from, m.to, m.motion), ([0.0; 3], [10.0, 5.0, 0.0], 0));
        assert_eq!(t.step("G1Z-1F100").unwrap().to, [10.0, 5.0, -1.0]);
        t.step("G91");
        assert_eq!(t.step("X2").unwrap().to, [12.0, 5.0, -1.0]);
        t.step("G90G20");
        assert_eq!(t.step("Y1").unwrap().to, [12.0, 25.4, -1.0]);
        assert_eq!(t.step("G53G0Z0"), None, "machine coordinates");
        assert_eq!(t.step("G92X0"), None);
        assert_eq!(t.pos, [12.0, 25.4, -1.0]);
    }

    /// G28/G30 first go to their axis words in work coordinates, then to the stored machine position.
    #[test]
    fn tracker_sees_the_intermediate_point_of_g28_g30() {
        let mut t = Tracker::new([10.0, 5.0, -1.0]);
        let m = t.step("G28G90Z50").unwrap();
        assert_eq!((m.from, m.to, m.motion), ([10.0, 5.0, -1.0], [10.0, 5.0, 50.0], 0));
        assert_eq!(t.step("G91G28Z0"), None, "no intermediate move");
        assert_eq!(t.step("G30"), None);
        assert_eq!(t.step("G28.1"), None);
    }

    /// Where the program left the bit before an M6: the user moves the machine during the change, REPRENDRE goes
    /// back there. An axis never set, or sent elsewhere by G53/G28/G30, is unknown.
    #[test]
    fn xy_where_the_program_left_the_bit() {
        assert_eq!(
            xy_after(&lines(&["G21G90", "G0X5Y5Z2", "G1Z-1F100"])),
            [Some(5.0), Some(5.0)]
        );
        assert_eq!(xy_after(&lines(&["G20G90", "G0X1", "G0Z1"])), [Some(25.4), None]);
        assert_eq!(xy_after(&lines(&["G0X5Y5", "G53G0X-10"])), [None, Some(5.0)]);
        assert_eq!(xy_after(&lines(&["G0X5Y5", "G28"])), [None, None]);
        assert_eq!(xy_after(&lines(&["G0X5Y5", "G91G28Z0", "G90"])), [Some(5.0), Some(5.0)]);
        assert_eq!(xy_after(&lines(&["G0X5Y5", "G91", "G0X1"])), [None, Some(5.0)]);
        let m = Modal::after(&lines(&["G20G91G55G93"]));
        assert_eq!(
            xy_return_line(&m, [Some(25.4), Some(-3.0)]).as_deref(),
            Some("G21 G90 G17 G94 G55 G0 X25.4 Y-3")
        );
        assert_eq!(
            xy_return_line(&m, [None, Some(1.0)]).as_deref(),
            Some("G21 G90 G17 G94 G55 G0 Y1")
        );
        assert_eq!(xy_return_line(&m, [None, None]), None);
    }

    /// The resume after an M6 needs the X/Y the program was at, and goes on from the top of the travel: a program
    /// that reached the M6 through relative X/Y moves, or goes on in G91, cannot resume there.
    #[test]
    fn relative_programs_with_a_tool_change() {
        assert_eq!(relative_tool_change_line("G21G90\nG0X5Y5\nT2M6\nG0X1"), None);
        assert_eq!(relative_tool_change_line("G91\nG0X5\nG90\nT2M6\nG0X1Y1"), Some(4));
        assert_eq!(
            relative_tool_change_line("G91\nG0X5\nG90\nG0X1Y1\nT2M6"),
            None,
            "X/Y set again"
        );
        assert_eq!(relative_tool_change_line("G0X5Y5\nG91\nT2\nM6\nG0Z-1"), Some(4));
        assert_eq!(relative_tool_change_line("G0X5Y5\nG91G0Z1\nM6\nG90\nG0Z-1"), None);
        assert_eq!(
            relative_tool_change_line("G0X5Y5\nG91\nG28Z0\nG90\nM6\nG0Z1"),
            None,
            "post's retract"
        );
        assert_eq!(
            relative_tool_change_line("G0X5Y5\nG91 G0 X1 M6"),
            Some(2),
            "M6 runs before the move"
        );
        assert_eq!(relative_tool_change_line("G91\nG0X5"), None, "no tool change");
    }

    /// A program that moves the work origin (G10, G92, G43.1) runs elsewhere than the travel check saw.
    #[test]
    fn origin_changes_in_a_file() {
        assert_eq!(origin_change_line("G21\n(G92 X0)\nG0 X1 ; G10\n"), None);
        assert_eq!(origin_change_line("G21\n\ng92 x0 y0\nG0X1"), Some((3, 920)));
        assert_eq!(origin_change_line("G10L20P1X0"), Some((1, 100)));
        assert_eq!(origin_change_line("G0X0\nG43.1Z2"), Some((2, 431)));
        assert_eq!(origin_change_line("G92.1"), Some((1, 921)));
        assert_eq!(origin_change_line("G0 X1\nG49"), None, "safety line of many posts");
    }

    #[test]
    fn cut_bounds_keep_only_moves_below_zero() {
        let l = lines(&[
            "G0Z5",
            "G0X-20Y-20",
            "X10Y10",
            "G1Z-0.1",
            "X30",
            "Y20",
            "G0Z5",
            "X90Y90",
        ]);
        assert_eq!(cut_bounds(&l, [0.0; 3]), Some(([10.0, 10.0], [30.0, 20.0])));
        assert_eq!(cut_bounds(&lines(&["G0Z5", "X10"]), [0.0; 3]), None);
    }

    #[test]
    fn machine_moves_of_a_program() {
        let l = lines(&[
            "G21", "G53G0Z-1", "G0X5", "G20", "G53G0X-1", "G28G91Z0", "G30", "G53", "G28.1",
        ]);
        assert_eq!(
            machine_moves(&l),
            [
                MachineMove {
                    line: 1,
                    code: 530,
                    target: [None, None, Some(-1.0)]
                },
                MachineMove {
                    line: 4,
                    code: 530,
                    target: [Some(-25.4), None, None]
                },
                MachineMove {
                    line: 5,
                    code: 280,
                    target: [None, None, Some(0.0)]
                },
                MachineMove {
                    line: 6,
                    code: 300,
                    target: [Some(0.0); 3]
                },
            ]
        );
    }

    fn lines(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn words_skip_letters_without_a_number() {
        assert_eq!(words("G1X-1.5Y+2F"), [(b'G', 1.0), (b'X', -1.5), (b'Y', 2.0)]);
    }

    #[test]
    fn modal_state_follows_the_program() {
        let m = Modal::after(&lines(&["G20G91G18", "G55", "M3S12000", "G1X1F30", "G38.2Z-1F5"]));
        assert_eq!(m.motion, 382);
        assert_eq!((m.inches, m.absolute, m.plane, m.wcs), (true, false, 180, Some(550)));
        assert_eq!((m.spindle, m.speed, m.feed), (30, Some(12000.0), Some(127.0)));
        assert_eq!(m.restore_line(""), "G20 G91 G18 G94 G55 G80 F5");
        let m = Modal::after(&lines(&["G54", "G1Z-1F150", "X5", "M30"]));
        assert_eq!(m.restore_line(""), "G21 G90 G17 G94 G54 G1 F150");
        assert_eq!(m.spindle, 50);
    }

    /// Under G80 GRBL refuses any axis word, even on G28/G30 (error:31): before such a line, an arc or probe mode is
    /// restored as G0, which the G28/G30 line does not use. Elsewhere it stays G80.
    #[test]
    fn restore_before_a_retract_line_accepts_its_axis() {
        let m = Modal::after(&lines(&["G21G90", "G1Z-1F100", "G2X10Y0I5J0"]));
        assert!(m.restore_line("G91G28Z0").ends_with(" G0 F100"));
        assert!(m.restore_line("G30").ends_with(" G80 F100"), "no axis word");
        assert!(m.restore_line("X0Y0I-5J0").ends_with(" G80 F100"));
        assert!(
            m.restore_line("G0G28Z0").ends_with(" G80 F100"),
            "has its own motion word"
        );
        let probe = Modal::after(&lines(&["G38.2Z-5F20"]));
        assert!(probe.restore_line("G28Z0").ends_with(" G0 F20"));
    }

    /// GRBL keeps the feed in mm/min: F written in inches is converted once, and a later G20/G21 does not change it.
    #[test]
    fn the_feed_is_kept_in_millimetres_per_minute() {
        let m = Modal::after(&lines(&["G21", "G1X1F500", "G20"]));
        assert_eq!(m.feed, Some(500.0));
        assert!(m.restore_line("").ends_with("G1 F19.685"), "{}", m.restore_line(""));
        let m = Modal::after(&lines(&["F10G20", "G1X1", "G21"]));
        assert!(m.restore_line("").ends_with("G1 F254"), "{}", m.restore_line(""));
        // Inverse time is not a length per minute.
        let m = Modal::after(&lines(&["G20G93", "G1X1F2"]));
        assert!(m.restore_line("").ends_with("G1 F2"), "{}", m.restore_line(""));
    }

    /// A program that selects no work system runs in the one active at start: restoring must not force G54.
    #[test]
    fn restore_keeps_the_active_work_system_when_the_program_sets_none() {
        assert_eq!(Modal::default().restore_line(""), "G21 G90 G17 G94 G0");
        let m = Modal::after(&lines(&["G1Z-1F150", "X5"]));
        assert_eq!(m.restore_line(""), "G21 G90 G17 G94 G1 F150");
    }

    /// Under G93, F is moves per minute: after a reset (G94), the program's F would be read as mm/min.
    #[test]
    fn restore_writes_the_feed_mode() {
        let m = Modal::after(&lines(&["G93", "G1X5F2"]));
        assert_eq!(m.restore_line(""), "G21 G90 G17 G93 G1 F2");
        let m = Modal::after(&lines(&["G93", "G94G1X5F200"]));
        assert_eq!(m.restore_line(""), "G21 G90 G17 G94 G1 F200");
    }

    /// No S known: a bare M3 keeps the speed GRBL holds, as the program did.
    #[test]
    fn spindle_restarts_with_a_dwell() {
        assert!(Modal::default().spindle_lines().is_empty());
        assert!(Modal::after(&lines(&["M3S1000", "M5"])).spindle_lines().is_empty());
        assert_eq!(
            Modal::after(&lines(&["M4S9000"])).spindle_lines(),
            ["M4 S9000", "G4 P3"]
        );
        assert_eq!(Modal::after(&lines(&["M3"])).spindle_lines(), ["M3", "G4 P3"]);
    }

    /// GRBL refuses G2/G3 without an axis word (error:26) and drops the whole line, units and feed included.
    #[test]
    fn restore_after_an_arc_cancels_the_motion_mode() {
        let m = Modal::after(&lines(&["G55", "G1Z-1F150", "G2X5Y5I2.5J2.5"]));
        assert_eq!(m.restore_line(""), "G21 G90 G17 G94 G55 G80 F150");
        let m = Modal::after(&lines(&["G1Z-1F150", "G3X5Y5R5"]));
        assert_eq!(m.restore_line(""), "G21 G90 G17 G94 G80 F150");
    }
}
