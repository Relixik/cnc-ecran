//! Simulateur GRBL 1.1 minimal, pour développer l'interface sans machine.
//! Il se comporte comme un port série : on lui écrit des octets, il répond.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

const PLANNER: usize = 15;
const RAPID: f64 = 3000.0;
/// Course de la 4040-PRO MAX (mm), espace machine négatif comme GRBL.
const TRAVEL: [f64; 3] = [400.0, 400.0, 75.0];

#[derive(Clone, Copy, PartialEq)]
enum MoveKind {
    Normal,
    Jog,
    Home,
}

#[derive(Clone, Copy)]
struct Move {
    target: [f64; 3],
    feed: f64,
    kind: MoveKind,
}

pub struct Sim {
    out: VecDeque<u8>,
    inp: Vec<u8>,
    lines: VecDeque<String>,
    pos: [f64; 3],
    planned: [f64; 3],
    wco: [f64; 3],
    moves: VecDeque<Move>,
    hold: bool,
    alarm: bool,
    check: bool,
    absolute: bool,
    motion: u8,
    feed: f64,
    spindle: f64,
    ov_feed: u32,
    ov_spindle: u32,
    last: Instant,
}

impl Sim {
    pub fn new() -> Self {
        let mut s = Sim {
            out: VecDeque::new(),
            inp: Vec::new(),
            lines: VecDeque::new(),
            pos: [0.0; 3],
            planned: [0.0; 3],
            wco: [0.0; 3],
            moves: VecDeque::new(),
            hold: false,
            alarm: false,
            check: false,
            absolute: true,
            motion: 0,
            feed: 0.0,
            spindle: 0.0,
            ov_feed: 100,
            ov_spindle: 100,
            last: Instant::now(),
        };
        s.say("");
        s.say("Grbl 1.1h ['$' for help]");
        s
    }

    fn say(&mut self, s: &str) {
        self.out.extend(s.as_bytes());
        self.out.extend(b"\r\n");
    }

    fn state(&self) -> &'static str {
        if self.alarm {
            return "Alarm";
        }
        if self.check {
            return "Check";
        }
        match self.moves.front() {
            None => "Idle",
            Some(_) if self.hold => "Hold:0",
            Some(m) => match m.kind {
                MoveKind::Jog => "Jog",
                MoveKind::Home => "Home",
                MoveKind::Normal => "Run",
            },
        }
    }

    fn advance(&mut self) {
        let now = Instant::now();
        let mut dt = (now - self.last).as_secs_f64();
        self.last = now;
        if self.hold {
            return;
        }
        while dt > 0.0 {
            let Some(m) = self.moves.front().copied() else { break };
            let ov = if m.kind == MoveKind::Normal {
                self.ov_feed as f64 / 100.0
            } else {
                1.0
            };
            let speed = m.feed * ov / 60.0;
            let d: Vec<f64> = (0..3).map(|i| m.target[i] - self.pos[i]).collect();
            let dist = d.iter().map(|v| v * v).sum::<f64>().sqrt();
            let t = if speed > 0.0 { dist / speed } else { 0.0 };
            if t <= dt {
                self.pos = m.target;
                self.moves.pop_front();
                dt -= t;
            } else {
                let k = dt / t;
                for (p, di) in self.pos.iter_mut().zip(d) {
                    *p += di * k;
                }
                dt = 0.0;
            }
        }
        if self.moves.is_empty() {
            self.planned = self.pos;
        }
    }

    fn status(&mut self) {
        let p = self.pos;
        let w = self.wco;
        let f = match self.moves.front() {
            Some(m) if !self.hold => m.feed,
            _ => 0.0,
        };
        let s = format!(
            "<{}|MPos:{:.3},{:.3},{:.3}|FS:{:.0},{:.0}|WCO:{:.3},{:.3},{:.3}|Ov:{},100,{}>",
            self.state(),
            p[0],
            p[1],
            p[2],
            f,
            self.spindle,
            w[0],
            w[1],
            w[2],
            self.ov_feed,
            self.ov_spindle
        );
        self.say(&s);
    }

    fn reset(&mut self) {
        let was_moving = !self.moves.is_empty() && !self.hold;
        self.moves.clear();
        self.lines.clear();
        self.inp.clear();
        self.hold = false;
        self.planned = self.pos;
        self.spindle = 0.0;
        if was_moving {
            self.alarm = true;
        }
        self.say("");
        self.say("Grbl 1.1h ['$' for help]");
        if was_moving {
            self.say("ALARM:3");
        }
    }

    fn realtime(&mut self, b: u8) -> bool {
        match b {
            b'?' => self.status(),
            b'!' => {
                if !self.moves.is_empty() {
                    self.hold = true;
                }
            }
            b'~' => self.hold = false,
            0x18 => self.reset(),
            0x85 => {
                if self.moves.front().is_some_and(|m| m.kind == MoveKind::Jog) {
                    self.moves.clear();
                    self.planned = self.pos;
                }
            }
            0x90 => self.ov_feed = 100,
            0x91 => self.ov_feed = (self.ov_feed + 10).min(200),
            0x92 => self.ov_feed = self.ov_feed.saturating_sub(10).max(10),
            0x99 => self.ov_spindle = 100,
            0x9A => self.ov_spindle = (self.ov_spindle + 10).min(200),
            0x9B => self.ov_spindle = self.ov_spindle.saturating_sub(10).max(10),
            _ => return false,
        }
        true
    }

    fn words(line: &str) -> Vec<(char, f64)> {
        let mut out = Vec::new();
        let b: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c.is_ascii_alphabetic() {
                let mut j = i + 1;
                while j < b.len() && (b[j].is_ascii_digit() || b[j] == '.' || b[j] == '-' || b[j] == '+') {
                    j += 1;
                }
                let v: String = b[i + 1..j].iter().collect();
                out.push((c, v.parse().unwrap_or(f64::NAN)));
                i = j;
            } else {
                i += 1;
            }
        }
        out
    }

    fn clamp(t: [f64; 3]) -> Option<[f64; 3]> {
        // Comme la 4040-PRO MAX : origine à l'avant gauche en haut ($23=3, origine forcée à 0),
        // X et Y vont de 0 à +course, Z de 0 à -course.
        for i in 0..3 {
            let (lo, hi) = if i < 2 { (0.0, TRAVEL[i]) } else { (-TRAVEL[i], 0.0) };
            if t[i] > hi + 0.001 || t[i] < lo - 0.001 {
                return None;
            }
        }
        Some(t)
    }

    /// Exécute une ligne et renvoie le code d'erreur éventuel.
    fn exec(&mut self, raw: &str) -> Result<(), u32> {
        let line: String = raw
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase();
        if line.is_empty() {
            return Ok(());
        }
        if let Some(rest) = line.strip_prefix('$') {
            return self.dollar(rest);
        }
        if self.alarm {
            return Err(9);
        }
        let w = Self::words(&line);
        let mut target = self.planned;
        let mut has_axis = false;
        let mut g10 = false;
        let mut rel = !self.absolute;
        // G53 : coordonnées machine pour cette ligne
        let machine = w.iter().any(|&(c, v)| c == 'G' && v as i32 == 53);
        for &(c, v) in &w {
            match (c, v as i32) {
                ('G', 0) => self.motion = 0,
                ('G', 1) | ('G', 2) | ('G', 3) => self.motion = 1,
                ('G', 90) => {
                    self.absolute = true;
                    rel = false;
                }
                ('G', 91) => {
                    self.absolute = false;
                    rel = true;
                }
                ('G', 10) => g10 = true,
                ('G', 38) => return self.probe(&w, rel),
                ('G', 28) => {
                    target = [0.0; 3];
                    has_axis = true;
                }
                ('M', 3) | ('M', 4) => {}
                ('M', 5) => self.spindle = 0.0,
                _ => {}
            }
            if c == 'F' {
                self.feed = v;
            }
            if c == 'S' {
                self.spindle = v;
            }
        }
        let axis = |c: char| match c {
            'X' => Some(0),
            'Y' => Some(1),
            'Z' => Some(2),
            _ => None,
        };
        if g10 {
            // G10 L20 P1 X.. : la position actuelle devient la valeur donnée.
            for &(c, v) in &w {
                if let Some(i) = axis(c) {
                    self.wco[i] = self.planned[i] - v;
                }
            }
            return Ok(());
        }
        for &(c, v) in &w {
            if let Some(i) = axis(c) {
                has_axis = true;
                target[i] = if rel {
                    self.planned[i] + v
                } else if machine {
                    v
                } else {
                    v + self.wco[i]
                };
            }
        }
        if has_axis && self.check {
            return Ok(());
        }
        if has_axis {
            let feed = if self.motion == 0 { RAPID } else { self.feed };
            if feed <= 0.0 {
                return Err(22);
            }
            let Some(t) = Self::clamp(target) else { return Err(15) };
            self.moves.push_back(Move {
                target: t,
                feed,
                kind: MoveKind::Normal,
            });
            self.planned = t;
        }
        Ok(())
    }

    fn probe(&mut self, w: &[(char, f64)], rel: bool) -> Result<(), u32> {
        let (mut feed, mut z) = (self.feed, None);
        for &(c, v) in w {
            match c {
                'F' => feed = v,
                'Z' => z = Some(if rel { self.planned[2] + v } else { v + self.wco[2] }),
                _ => {}
            }
        }
        let Some(target) = z else { return Err(26) };
        let contact = self.planned[2] - 10.0;
        let mut t = self.planned;
        if target <= contact && contact >= -TRAVEL[2] {
            t[2] = contact;
            self.moves.push_back(Move {
                target: t,
                feed,
                kind: MoveKind::Normal,
            });
            self.planned = t;
            // Probe bloquant : on termine le mouvement avant de répondre.
            self.pos = t;
            self.moves.clear();
            self.say(&format!("[PRB:{:.3},{:.3},{:.3}:1]", t[0], t[1], t[2]));
            Ok(())
        } else {
            self.alarm = true;
            self.moves.clear();
            self.say("ALARM:5");
            Err(9)
        }
    }

    fn dollar(&mut self, rest: &str) -> Result<(), u32> {
        match rest {
            "H" => {
                self.alarm = false;
                self.moves.clear();
                self.moves.push_back(Move {
                    target: [0.0; 3],
                    feed: 1500.0,
                    kind: MoveKind::Home,
                });
                self.planned = [0.0; 3];
            }
            "HZ" => {
                let mut t = self.planned;
                t[2] = 0.0;
                self.moves.push_back(Move {
                    target: t,
                    feed: 1000.0,
                    kind: MoveKind::Home,
                });
                self.planned = t;
            }
            "C" => {
                if self.check {
                    // Sortie du mode test : GRBL fait un reset
                    self.check = false;
                    self.say("[MSG:Disabled]");
                    self.say("ok");
                    self.reset();
                    return Err(u32::MAX);
                }
                self.check = true;
                self.say("[MSG:Enabled]");
            }
            "X" => {
                self.alarm = false;
                self.say("[MSG:Caution: Unlocked]");
            }
            "I" => {
                self.say("[VER:1.1h.20190825:SIMULATEUR]");
                self.say("[OPT:V,15,128]");
            }
            "G" => self.say(&format!(
                "[GC:G{} G54 G17 G21 G{} G94 M5 M9 T0 F{} S{}]",
                self.motion,
                if self.absolute { 90 } else { 91 },
                self.feed,
                self.spindle
            )),
            "#" => {
                let w = self.wco;
                self.say(&format!("[G54:{:.3},{:.3},{:.3}]", w[0], w[1], w[2]));
            }
            "$" => {
                for s in [
                    "$22=1",
                    "$23=3",
                    "$100=800.000",
                    "$101=800.000",
                    "$102=800.000",
                    "$110=3000.000",
                    "$111=3000.000",
                    "$112=1000.000",
                    "$130=400.000",
                    "$131=400.000",
                    "$132=75.000",
                ] {
                    self.say(s);
                }
            }
            r if r.starts_with("J=") => {
                if self.alarm {
                    return Err(9);
                }
                let w = Self::words(&r[2..]);
                let rel = w.iter().any(|&(c, v)| c == 'G' && v as i32 == 91);
                let mut feed = 0.0;
                let mut t = self.planned;
                for &(c, v) in &w {
                    match c {
                        'F' => feed = v,
                        'X' | 'Y' | 'Z' => {
                            let i = (c as u8 - b'X') as usize;
                            t[i] = if rel { self.planned[i] + v } else { v + self.wco[i] };
                        }
                        _ => {}
                    }
                }
                if feed <= 0.0 {
                    return Err(22);
                }
                let Some(t) = Self::clamp(t) else { return Err(15) };
                self.moves.push_back(Move {
                    target: t,
                    feed,
                    kind: MoveKind::Jog,
                });
                self.planned = t;
            }
            _ => {}
        }
        Ok(())
    }

    fn process_lines(&mut self) {
        while self.moves.len() < PLANNER {
            let Some(l) = self.lines.pop_front() else { break };
            match self.exec(&l) {
                Ok(()) => self.say("ok"),
                Err(u32::MAX) => {}
                Err(n) => self.say(&format!("error:{n}")),
            }
        }
    }
}

impl Read for Sim {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.advance();
        self.process_lines();
        if self.out.is_empty() {
            std::thread::sleep(Duration::from_millis(10));
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = buf.len().min(self.out.len());
        for (i, b) in self.out.drain(..n).enumerate() {
            buf[i] = b;
        }
        Ok(n)
    }
}

impl Write for Sim {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.advance();
        for &b in buf {
            if self.realtime(b) {
                continue;
            }
            if b == b'\n' {
                let l = String::from_utf8_lossy(&self.inp).trim().to_string();
                self.inp.clear();
                self.lines.push_back(l);
            } else if b != b'\r' {
                self.inp.push(b);
            }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(s: &mut Sim) -> String {
        let mut out = String::new();
        let mut buf = [0u8; 256];
        while let Ok(n) = s.read(&mut buf) {
            out.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        out
    }

    #[test]
    fn jog_moves_and_zero() {
        let mut s = Sim::new();
        drain(&mut s);
        s.write_all(b"$J=G91G21X10F6000\n").unwrap();
        assert!(drain(&mut s).contains("ok"));
        std::thread::sleep(Duration::from_millis(150));
        s.write_all(b"?").unwrap();
        let st = drain(&mut s);
        assert!(st.contains("MPos:10.000"), "{st}");
        s.write_all(b"G10L20P1X0\n").unwrap();
        drain(&mut s);
        assert_eq!(s.wco[0], 10.0);
    }

    #[test]
    fn probe_sets_z_zero_on_plate() {
        let mut s = Sim::new();
        drain(&mut s);
        s.write_all(
            b"G21G91G38.2Z-40F100
G10L20P1Z20
",
        )
        .unwrap();
        let out = drain(&mut s);
        assert!(out.contains("[PRB:0.000,0.000,-10.000:1]"), "{out}");
        // contact à -10 machine, dessus de plaque = Z20 pièce
        assert_eq!(s.wco[2], -30.0);
    }

    #[test]
    fn out_of_bounds_is_error_15() {
        let mut s = Sim::new();
        drain(&mut s);
        s.write_all(b"G0X-5\n").unwrap();
        assert!(drain(&mut s).contains("error:15"));
        s.write_all(b"G0Z5\n").unwrap();
        assert!(drain(&mut s).contains("error:15"));
    }
}
