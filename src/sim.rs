//! Simulateur GRBL 1.1 minimal, pour développer l'interface sans machine.
//! Il se comporte comme un port série : on lui écrit des octets, il répond.
//!
//! Comme la vraie carte : tampon de réception de 128 octets (127 utilisables), lignes de 79 caractères au plus,
//! WCO et Ov seulement dans un rapport sur dix, `Pn:P` quand la sonde touche, palpage sur une surface donnée,
//! codes non supportés refusés (`error:20`). Les tests lisent ce qu'il a reçu et exécuté dans un `SimLog`.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PLANNER: usize = 15;
const RAPID: f64 = 3000.0;
/// Course de la 4040-PRO MAX (mm), espace machine négatif comme GRBL.
const TRAVEL: [f64; 3] = [400.0, 400.0, 75.0];
/// Tampon circulaire de 128 octets : une case reste toujours vide.
const RX_USABLE: usize = 127;
/// `LINE_BUFFER_SIZE` de GRBL (80) moins la fin de ligne.
const LINE_MAX: usize = 79;
/// GRBL n'ajoute WCO et Ov qu'à certains rapports.
const WCO_EVERY: u32 = 10;
const OV_EVERY: u32 = 10;
const WELCOME: &str = "Grbl 1.1h ['$' for help]";

/// Codes G (×10) et M acceptés par GRBL 1.1.
const G_CODES: &[i32] = &[
    0, 10, 20, 30, 40, 100, 170, 180, 190, 200, 210, 280, 281, 300, 301, 382, 383, 384, 385, 400, 431, 490, 530, 540,
    550, 560, 570, 580, 590, 610, 800, 900, 910, 911, 920, 921, 930, 940,
];
const M_CODES: &[i32] = &[0, 1, 2, 3, 4, 5, 7, 8, 9, 30, 56];

/// Hauteur de la surface palpée (Z machine) selon X et Y machine.
pub type Surface = Box<dyn Fn(f64, f64) -> f64 + Send>;

pub struct SimOptions {
    /// Démarrage de la carte (chargeur d'amorçage) : octets reçus perdus, puis message d'accueil.
    pub boot: Duration,
    /// Accélération du temps (1 = temps réel).
    pub speed: f64,
    pub surface: Surface,
    /// `$20` : limites logicielles.
    pub soft_limits: bool,
    /// `$21` : fins de course.
    pub hard_limits: bool,
}

impl Default for SimOptions {
    /// Fins de course actives, limites logicielles coupées : réglages d'usine publiés de la 4040-PRO.
    fn default() -> Self {
        SimOptions {
            boot: Duration::ZERO,
            speed: 1.0,
            surface: Box::new(|_, _| -10.0),
            soft_limits: false,
            hard_limits: true,
        }
    }
}

/// Mouvement exécuté : cible machine, avance (mm/min), rapide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimMove {
    pub target: [f64; 3],
    pub feed: f64,
    pub rapid: bool,
}

/// Ce que le simulateur a reçu et fait, lu par les tests.
#[derive(Default, Debug)]
pub struct SimLog {
    /// Lignes reçues complètes, dans l'ordre (hors commandes temps réel).
    pub lines: Vec<String>,
    pub moves: Vec<SimMove>,
    /// Occupation maximale du tampon de réception (octets).
    pub max_rx: usize,
    /// Un octet est arrivé tampon plein : GRBL l'aurait perdu.
    pub overflow: bool,
    /// Carte figée : plus aucune réponse.
    pub frozen: bool,
}

pub type SimLogRef = Arc<Mutex<SimLog>>;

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
    /// La cible demandée sortait de la course : le mouvement s'arrête sur le contact de fin de course.
    to_switch: bool,
}

pub struct Sim {
    out: VecDeque<u8>,
    inp: Vec<u8>,
    lines: VecDeque<String>,
    /// Octets occupés dans le tampon de réception.
    rx: usize,
    pos: [f64; 3],
    planned: [f64; 3],
    wco: [f64; 3],
    moves: VecDeque<Move>,
    hold: bool,
    alarm: bool,
    check: bool,
    absolute: bool,
    inches: bool,
    /// Mode de mouvement modal, G×10 (0, 10, 20, 30, 382…).
    motion: i32,
    feed: f64,
    /// Dernier S programmé : GRBL le garde après M5.
    spindle: f64,
    /// Broche modale : 3, 4, ou 5 (arrêtée).
    spindle_mode: u8,
    ov_feed: u32,
    ov_spindle: u32,
    wco_count: u32,
    ov_count: u32,
    last: Instant,
    boot_until: Option<Instant>,
    /// `?` reçu pendant une prise d'origine : GRBL n'y répond qu'à la fin.
    status_pending: bool,
    /// `ok` d'un `$H` : GRBL ne l'envoie, et ne lit la ligne suivante, qu'en fin de cycle.
    homing_ok: bool,
    speed: f64,
    surface: Surface,
    soft_limits: bool,
    hard_limits: bool,
    /// Après ALARM:1/2 : GRBL boucle sans rien traiter ni répondre jusqu'au reset.
    locked: bool,
    log: Option<SimLogRef>,
}

impl Sim {
    pub fn new() -> Self {
        Self::with(SimOptions::default(), None)
    }

    pub fn with(opts: SimOptions, log: Option<SimLogRef>) -> Self {
        let mut s = Sim {
            out: VecDeque::new(),
            inp: Vec::new(),
            lines: VecDeque::new(),
            rx: 0,
            pos: [0.0; 3],
            planned: [0.0; 3],
            wco: [0.0; 3],
            moves: VecDeque::new(),
            hold: false,
            alarm: false,
            check: false,
            absolute: true,
            inches: false,
            motion: 0,
            feed: 0.0,
            spindle: 0.0,
            spindle_mode: 5,
            ov_feed: 100,
            ov_spindle: 100,
            wco_count: 0,
            ov_count: 0,
            last: Instant::now(),
            boot_until: None,
            status_pending: false,
            homing_ok: false,
            speed: opts.speed,
            surface: opts.surface,
            soft_limits: opts.soft_limits,
            hard_limits: opts.hard_limits,
            locked: false,
            log,
        };
        if opts.boot.is_zero() {
            s.welcome();
        } else {
            s.boot_until = Some(Instant::now() + opts.boot);
        }
        s
    }

    fn welcome(&mut self) {
        self.say("");
        self.say(WELCOME);
    }

    fn record(&self, f: impl FnOnce(&mut SimLog)) {
        if let Some(mut l) = self.log.as_ref().and_then(|l| l.lock().ok()) {
            f(&mut l);
        }
    }

    fn frozen(&self) -> bool {
        self.log.as_ref().and_then(|l| l.lock().ok()).is_some_and(|l| l.frozen)
    }

    /// Vrai tant que la carte démarre ; envoie le message d'accueil à la fin du démarrage.
    fn booting(&mut self) -> bool {
        match self.boot_until {
            Some(t) if Instant::now() < t => true,
            Some(_) => {
                self.boot_until = None;
                self.last = Instant::now();
                self.welcome();
                false
            }
            None => false,
        }
    }

    fn say(&mut self, s: &str) {
        self.out.extend(s.as_bytes());
        self.out.extend(b"\r\n");
    }

    fn homing(&self) -> bool {
        self.moves.front().is_some_and(|m| m.kind == MoveKind::Home)
    }

    fn touching(&self) -> bool {
        self.pos[2] <= (self.surface)(self.pos[0], self.pos[1]) + 1e-9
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
        let mut dt = (now - self.last).as_secs_f64() * self.speed;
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
                if m.to_switch {
                    self.lock("ALARM:1");
                    break;
                }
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
        let f = match self.moves.front() {
            Some(m) if !self.hold => m.feed,
            _ => 0.0,
        };
        let mut s = format!(
            "<{}|MPos:{:.3},{:.3},{:.3}|FS:{:.0},{:.0}",
            self.state(),
            p[0],
            p[1],
            p[2],
            f,
            if self.spindle_mode == 5 { 0.0 } else { self.spindle }
        );
        if self.touching() {
            s += "|Pn:P";
        }
        if self.wco_count == 0 {
            let w = self.wco;
            s += &format!("|WCO:{:.3},{:.3},{:.3}", w[0], w[1], w[2]);
            self.wco_count = WCO_EVERY;
        } else if self.ov_count == 0 {
            s += &format!("|Ov:{},100,{}", self.ov_feed, self.ov_spindle);
            self.ov_count = OV_EVERY;
        } else {
            self.ov_count -= 1;
        }
        self.wco_count = self.wco_count.saturating_sub(1);
        s.push('>');
        self.say(&s);
    }

    fn reset(&mut self) {
        let was_moving = !self.moves.is_empty() && !self.hold;
        self.moves.clear();
        self.lines.clear();
        self.inp.clear();
        self.rx = 0;
        self.hold = false;
        self.check = false;
        self.locked = false;
        self.homing_ok = false;
        self.planned = self.pos;
        self.spindle = 0.0;
        self.spindle_mode = 5;
        self.absolute = true;
        self.inches = false;
        self.motion = 0;
        self.wco_count = 0;
        self.ov_count = 0;
        if was_moving {
            self.alarm = true;
        }
        self.welcome();
        if was_moving {
            self.say("ALARM:3");
        }
    }

    fn realtime(&mut self, b: u8) -> bool {
        let realtime = matches!(b, b'?' | b'!' | b'~' | 0x18) || b >= 0x80;
        if self.locked && b != 0x18 {
            return realtime;
        }
        match b {
            b'?' if self.homing() => self.status_pending = true,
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
            // GRBL ignore les autres octets étendus.
            b if b >= 0x80 => {}
            _ => return false,
        }
        if (0x90..=0x9D).contains(&b) {
            self.ov_count = 0;
        }
        true
    }

    /// Retire espaces et commentaires comme GRBL, en majuscules.
    fn strip(raw: &str) -> String {
        let mut out = String::new();
        let mut paren = false;
        for c in raw.chars() {
            match c {
                '(' => paren = true,
                ')' => paren = false,
                ';' if !paren => break,
                _ if paren || c.is_whitespace() => {}
                c => out.push(c.to_ascii_uppercase()),
            }
        }
        out
    }

    fn words(line: &str) -> Vec<(char, f64)> {
        let mut out = Vec::new();
        let b: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == '.' || b[j] == '-' || b[j] == '+') {
                j += 1;
            }
            let v: String = b[i + 1..j].iter().collect();
            out.push((c, v.parse().unwrap_or(f64::NAN)));
            i = j;
        }
        out
    }

    /// Cible bornée à la course comme GRBL : `$20=1` refuse un jog (error:15) et lève ALARM:2 sur un G-code ;
    /// sinon, avec `$21=1`, le mouvement va jusqu'au contact (`to_switch`). Sans les deux, il sort de la course.
    fn bound(&mut self, t: [f64; 3], jog: bool) -> Result<([f64; 3], bool), u32> {
        // Comme la 4040-PRO MAX : origine à l'avant gauche en haut ($23=3, origine forcée à 0),
        // X et Y vont de 0 à +course, Z de 0 à -course.
        let mut inside = t;
        for i in 0..3 {
            let (lo, hi) = if i < 2 { (0.0, TRAVEL[i]) } else { (-TRAVEL[i], 0.0) };
            inside[i] = t[i].clamp(lo, hi);
        }
        if (0..3).all(|i| (t[i] - inside[i]).abs() <= 0.001) {
            return Ok((t, false));
        }
        match (self.soft_limits, self.hard_limits) {
            (true, _) if jog => Err(15),
            (true, _) => {
                self.lock("ALARM:2");
                Err(u32::MAX)
            }
            (false, true) => Ok((inside, true)),
            (false, false) => Ok((t, false)),
        }
    }

    /// Alarme de fin de course : moteurs coupés, puis GRBL ne répond plus à rien jusqu'au reset.
    fn lock(&mut self, alarm: &str) {
        self.moves.clear();
        self.planned = self.pos;
        self.alarm = true;
        self.locked = true;
        self.say(alarm);
        self.say("[MSG:Reset to continue]");
    }

    fn axis(c: char) -> Option<usize> {
        match c {
            'X' => Some(0),
            'Y' => Some(1),
            'Z' => Some(2),
            _ => None,
        }
    }

    /// Exécute une ligne et renvoie le code d'erreur éventuel.
    fn exec(&mut self, raw: &str) -> Result<(), u32> {
        let line = Self::strip(raw);
        if line.is_empty() {
            return Ok(());
        }
        if line.len() > LINE_MAX {
            return Err(11);
        }
        if let Some(rest) = line.strip_prefix('$') {
            return self.dollar(rest);
        }
        if self.alarm {
            return Err(9);
        }
        let w = Self::words(&line);
        for &(c, v) in &w {
            if !"GMXYZFSTPLNIJKR".contains(c) {
                return Err(if c.is_ascii_alphabetic() { 20 } else { 1 });
            }
            if v.is_nan() {
                return Err(2);
            }
            let code = (v * 10.0).round() as i32;
            if (c == 'G' && !G_CODES.contains(&code))
                || (c == 'M' && (code % 10 != 0 || !M_CODES.contains(&(code / 10))))
            {
                return Err(20);
            }
        }
        let gs: Vec<i32> = w
            .iter()
            .filter(|&&(c, _)| c == 'G')
            .map(|&(_, v)| (v * 10.0).round() as i32)
            .collect();
        let mut target = self.planned;
        let mut has_axis = false;
        for &g in &gs {
            match g {
                0 | 10 | 20 | 30 | 382 | 383 | 384 | 385 | 800 => self.motion = g,
                900 => self.absolute = true,
                910 => self.absolute = false,
                200 => self.inches = true,
                210 => self.inches = false,
                280 => {
                    target = [0.0; 3];
                    has_axis = true;
                }
                _ => {}
            }
        }
        let scale = if self.inches { 25.4 } else { 1.0 };
        for &(c, v) in &w {
            match (c, (v * 10.0).round() as i32) {
                ('M', 30) => self.spindle_mode = 3,
                ('M', 40) => self.spindle_mode = 4,
                // M2 et M30 arrêtent la broche comme M5.
                ('M', 50 | 20 | 300) => self.spindle_mode = 5,
                ('F', _) => self.feed = v * scale,
                ('S', _) => self.spindle = v,
                _ => {}
            }
        }
        // G10 L20 et G92 : la position actuelle devient la valeur donnée.
        if gs.contains(&100) || gs.contains(&920) {
            for &(c, v) in &w {
                if let Some(i) = Self::axis(c) {
                    self.wco[i] = self.planned[i] - v * scale;
                }
            }
            self.wco_count = 0;
            return Ok(());
        }
        let machine = gs.contains(&530);
        let rel = !self.absolute;
        for &(c, v) in &w {
            if let Some(i) = Self::axis(c) {
                has_axis = true;
                let v = v * scale;
                target[i] = if rel {
                    self.planned[i] + v
                } else if machine {
                    v
                } else {
                    v + self.wco[i]
                };
            }
        }
        if !has_axis || self.motion == 800 {
            return Ok(());
        }
        if (382..=385).contains(&self.motion) {
            return self.probe(target[2]);
        }
        if self.check {
            return Ok(());
        }
        let feed = if self.motion == 0 { RAPID } else { self.feed };
        if feed <= 0.0 {
            return Err(22);
        }
        let (t, to_switch) = self.bound(target, false)?;
        self.moves.push_back(Move {
            target: t,
            feed,
            kind: MoveKind::Normal,
            to_switch,
        });
        self.record(|l| {
            l.moves.push(SimMove {
                target: t,
                feed,
                rapid: self.motion == 0,
            })
        });
        self.planned = t;
        Ok(())
    }

    /// Palpage vers le bas (G38.2 / G38.3) jusqu'à `target` (Z machine) ; G38.4/5 ne sont pas simulés.
    fn probe(&mut self, target: f64) -> Result<(), u32> {
        if self.motion >= 384 {
            return Err(20);
        }
        if self.feed <= 0.0 {
            return Err(22);
        }
        // GRBL termine d'abord les mouvements en attente ; le simulateur y saute directement.
        self.pos = self.planned;
        self.moves.clear();
        if self.check {
            return Ok(());
        }
        if self.touching() {
            self.alarm = true;
            self.say("ALARM:4");
            return Ok(());
        }
        let surface = (self.surface)(self.pos[0], self.pos[1]);
        let found = target <= surface;
        self.pos[2] = if found { surface } else { target };
        self.planned = self.pos;
        let feed = self.feed;
        let t = self.pos;
        self.record(|l| {
            l.moves.push(SimMove {
                target: t,
                feed,
                rapid: false,
            })
        });
        if !found && self.motion == 382 {
            self.alarm = true;
            self.say("ALARM:5");
        }
        self.say(&format!(
            "[PRB:{:.3},{:.3},{:.3}:{}]",
            t[0],
            t[1],
            t[2],
            u8::from(found)
        ));
        Ok(())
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
                    to_switch: false,
                });
                self.planned = [0.0; 3];
                self.homing_ok = true;
            }
            "HZ" => {
                let mut t = self.planned;
                t[2] = 0.0;
                self.moves.push_back(Move {
                    target: t,
                    feed: 1000.0,
                    kind: MoveKind::Home,
                    to_switch: false,
                });
                self.planned = t;
                self.homing_ok = true;
            }
            "C" => {
                if self.check {
                    // Sortie du mode test : GRBL fait un reset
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
                "[GC:G{} G54 G17 G{} G{} G94 M{} M9 T0 F{} S{}]",
                self.motion as f64 / 10.0,
                if self.inches { 20 } else { 21 },
                if self.absolute { 90 } else { 91 },
                self.spindle_mode,
                self.feed,
                self.spindle
            )),
            "#" => {
                let w = self.wco;
                self.say(&format!("[G54:{:.3},{:.3},{:.3}]", w[0], w[1], w[2]));
            }
            "$" => {
                let limits = [
                    format!("$20={}", u8::from(self.soft_limits)),
                    format!("$21={}", u8::from(self.hard_limits)),
                ];
                self.say("$10=1");
                for s in &limits {
                    self.say(s);
                }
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
                let (t, to_switch) = self.bound(t, true)?;
                self.moves.push_back(Move {
                    target: t,
                    feed,
                    kind: MoveKind::Jog,
                    to_switch,
                });
                self.planned = t;
            }
            _ => {}
        }
        Ok(())
    }

    fn process_lines(&mut self) {
        if self.homing_ok && self.moves.is_empty() {
            self.homing_ok = false;
            self.say("ok");
        }
        while self.moves.len() < PLANNER && !self.homing_ok {
            let Some(l) = self.lines.pop_front() else { break };
            self.rx = self.rx.saturating_sub(l.len() + 1);
            let text = l.trim().to_string();
            if !text.is_empty() {
                self.record(|log| log.lines.push(text.clone()));
            }
            match self.exec(&text) {
                Ok(()) if self.homing_ok => {}
                Ok(()) => self.say("ok"),
                Err(u32::MAX) => {}
                Err(n) => self.say(&format!("error:{n}")),
            }
        }
    }
}

impl Read for Sim {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.frozen() || self.booting() {
            std::thread::sleep(Duration::from_millis(10));
            return Err(io::ErrorKind::TimedOut.into());
        }
        if !self.locked {
            self.advance();
            self.process_lines();
        }
        if self.status_pending && !self.homing() && !self.locked {
            self.status_pending = false;
            self.status();
        }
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
        if self.frozen() || self.booting() {
            return Ok(buf.len());
        }
        if !self.locked {
            self.advance();
        }
        for &b in buf {
            if self.realtime(b) {
                continue;
            }
            if self.rx >= RX_USABLE {
                self.record(|l| l.overflow = true);
                continue;
            }
            self.rx += 1;
            let rx = self.rx;
            self.record(|l| l.max_rx = l.max_rx.max(rx));
            if b == b'\n' {
                let l = String::from_utf8_lossy(&self.inp).to_string();
                self.inp.clear();
                self.lines.push_back(l);
            } else {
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

    fn logged(opts: SimOptions) -> (Sim, SimLogRef) {
        let log = SimLogRef::default();
        let mut s = Sim::with(opts, Some(log.clone()));
        drain(&mut s);
        (s, log)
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

    /// GRBL runs `$H` to the end before answering it, and reads no other line meanwhile (`system_execute_line`
    /// returns from `mc_homing_cycle` first): an early `ok` tells the link homing is over while `?` still gets no
    /// answer, and its watchdog drops the board.
    #[test]
    fn homing_is_answered_when_the_cycle_ends() {
        let mut s = Sim::with(
            SimOptions {
                speed: 100.0,
                ..Default::default()
            },
            None,
        );
        drain(&mut s);
        s.pos = [100.0, 0.0, 0.0];
        s.planned = s.pos;
        s.write_all(b"$H\nG0X5\n").unwrap();
        let early = drain(&mut s);
        assert!(!early.contains("ok"), "ok before the end of homing: {early:?}");
        let t = Instant::now();
        let mut buf = [0u8; 256];
        loop {
            assert!(t.elapsed() < Duration::from_secs(1), "homing never answered");
            if let Ok(n) = s.read(&mut buf)
                && String::from_utf8_lossy(&buf[..n]).contains("ok")
            {
                break;
            }
        }
        // Read on the answer itself: the next line starts moving right after.
        assert_eq!(s.pos[0], 0.0, "ok while still homing");
    }

    /// Runs the simulator long enough for short moves to finish (time sped up).
    fn settle(s: &mut Sim) -> String {
        let t = Instant::now();
        let mut out = String::new();
        while t.elapsed() < Duration::from_millis(100) {
            out += &drain(s);
        }
        out
    }

    fn fast(soft_limits: bool, hard_limits: bool) -> Sim {
        let mut s = Sim::with(
            SimOptions {
                speed: 1000.0,
                soft_limits,
                hard_limits,
                ..Default::default()
            },
            None,
        );
        drain(&mut s);
        s
    }

    /// `$20=1`: a jog past the travel is refused (error:15); a G-code move raises ALARM:2, then GRBL answers
    /// nothing, not even `?`, until a reset.
    #[test]
    fn soft_limits_refuse_jogs_and_lock_on_gcode() {
        let mut s = fast(true, true);
        s.write_all(b"$J=G91X-5F1000\n").unwrap();
        assert!(settle(&mut s).contains("error:15"));
        s.write_all(b"G0X-5\n").unwrap();
        let out = settle(&mut s);
        assert!(out.contains("ALARM:2") && out.contains("Reset to continue"), "{out}");
        s.write_all(b"?").unwrap();
        assert_eq!(settle(&mut s), "");
        s.write_all(&[0x18]).unwrap();
        s.write_all(b"?").unwrap();
        let out = settle(&mut s);
        assert!(out.contains("Grbl 1.1h") && out.contains("<Alarm"), "{out}");
    }

    /// `$20=0`, `$21=1` (4040-PRO factory settings): a move past the travel runs into the switch, ALARM:1.
    #[test]
    fn hard_limits_stop_at_the_switch() {
        let mut s = fast(false, true);
        s.write_all(b"$J=G91X-5F1000\n").unwrap();
        let out = settle(&mut s);
        assert!(out.contains("ALARM:1"), "{out}");
        s.write_all(b"?").unwrap();
        assert_eq!(settle(&mut s), "");
    }

    #[test]
    fn without_limits_moves_go_through() {
        let mut s = fast(false, false);
        s.write_all(b"G0X-5\n").unwrap();
        let out = settle(&mut s);
        assert!(!out.contains("ALARM") && !out.contains("error"), "{out}");
        assert_eq!(s.pos[0], -5.0);
    }

    #[test]
    fn settings_report_the_limit_switches() {
        let mut s = fast(true, false);
        s.write_all(b"$$\n").unwrap();
        let out = settle(&mut s);
        assert!(out.contains("$20=1") && out.contains("$21=0"), "{out}");
    }

    /// The screen's spindle state comes from `$G`: always answering M5 hid it on the PC.
    #[test]
    fn modal_report_follows_the_spindle() {
        let mut s = Sim::new();
        drain(&mut s);
        s.write_all(b"M3S1000\n$G\n").unwrap();
        let on = drain(&mut s);
        assert!(on.contains(" M3 "), "{on}");
        s.write_all(b"M5\n$G\n").unwrap();
        let mut off = drain(&mut s);
        s.write_all(b"?").unwrap();
        off += &drain(&mut s);
        assert!(off.contains(" M5 ") && off.contains("FS:0,0"), "{off}");
        // GRBL keeps the last S: M3 alone turns the spindle back on.
        s.write_all(b"M3\n$G\n").unwrap();
        let again = drain(&mut s);
        assert!(again.contains(" M3 ") && again.contains("S1000]"), "{again}");
        // A program end stops it.
        s.write_all(b"M30\n$G\n").unwrap();
        let end = drain(&mut s);
        assert!(end.contains(" M5 "), "{end}");
    }

    /// Plus de 127 octets non lus : GRBL perd les suivants, le journal le signale.
    #[test]
    fn rx_buffer_overflow_is_detected() {
        let (mut s, log) = logged(SimOptions::default());
        // Planification pleine : les lignes restent dans le tampon de réception.
        for i in 0..PLANNER {
            s.write_all(format!("G1X{}F10\n", i + 1).as_bytes()).unwrap();
            drain(&mut s);
        }
        s.write_all(&[b'G'; RX_USABLE]).unwrap();
        assert!(!log.lock().unwrap().overflow);
        s.write_all(b"\n").unwrap();
        let l = log.lock().unwrap();
        assert!(l.overflow);
        assert_eq!(l.max_rx, RX_USABLE);
    }

    #[test]
    fn grbl_limits_and_unsupported_codes() {
        let mut s = Sim::new();
        drain(&mut s);
        let long = format!("G1X1{}F100\n", "0".repeat(80));
        s.write_all(long.as_bytes()).unwrap();
        assert!(drain(&mut s).contains("error:11"));
        for (line, code) in [("M6T2\n", "error:20"), ("G41X1\n", "error:20"), ("G1X\n", "error:2")] {
            s.write_all(line.as_bytes()).unwrap();
            assert!(drain(&mut s).contains(code), "{line}");
        }
        s.write_all(b"G0 Z-1 (commentaire) ; fin\n").unwrap();
        assert!(drain(&mut s).contains("ok"));
    }

    /// Octets envoyés pendant le démarrage perdus, puis message d'accueil.
    #[test]
    fn boot_drops_bytes_then_welcomes() {
        let (mut s, log) = logged(SimOptions {
            boot: Duration::from_millis(100),
            ..Default::default()
        });
        s.write_all(b"$$\n?").unwrap();
        assert_eq!(drain(&mut s), "");
        std::thread::sleep(Duration::from_millis(120));
        let out = drain(&mut s);
        assert!(out.contains("Grbl 1.1h") && !out.contains("$130"), "{out}");
        assert!(log.lock().unwrap().lines.is_empty());
    }

    #[test]
    fn wco_and_ov_are_periodic() {
        let mut s = Sim::new();
        drain(&mut s);
        let reports: Vec<String> = (0..12)
            .map(|_| {
                s.write_all(b"?").unwrap();
                drain(&mut s)
            })
            .collect();
        assert!(reports[0].contains("WCO:") && !reports[1].contains("WCO:"));
        assert!(reports[1].contains("Ov:"));
        assert_eq!(reports.iter().filter(|r| r.contains("WCO:")).count(), 2);
    }

    /// Palpage sur un plan incliné : le contact dépend de X ; sonde déjà en contact : alarme 4.
    #[test]
    fn probe_follows_the_surface() {
        let (mut s, _) = logged(SimOptions {
            surface: Box::new(|x, _| -10.0 + 0.01 * x),
            ..Default::default()
        });
        s.write_all(b"G0X50\nG91G38.2Z-30F50\n").unwrap();
        let out = drain(&mut s);
        assert!(out.contains("[PRB:50.000,0.000,-9.500:1]"), "{out}");
        s.write_all(b"?").unwrap();
        assert!(drain(&mut s).contains("Pn:P"));
        s.write_all(b"G38.2Z-1F50\n").unwrap();
        assert!(drain(&mut s).contains("ALARM:4"));
        s.write_all(b"$X\nG90G0Z-1\nG91G38.2Z-2F50\n").unwrap();
        let out = drain(&mut s);
        assert!(out.contains("ALARM:5") && out.contains(":0]"), "{out}");
    }
}
