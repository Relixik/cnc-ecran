//! Simulateur GRBL 1.1 minimal, pour développer l'interface sans machine.
//! Il se comporte comme un port série : on lui écrit des octets, il répond.
//!
//! Comme la vraie carte : tampon de réception borné, lignes de 79 caractères au plus, WCO et Ov seulement dans un
//! rapport sur dix, `Pn:P` quand la sonde touche, palpage sur une surface donnée, codes non supportés refusés
//! (`error:20`), aucune ligne lue en Hold, commandes `$` refusées hors des états permis (`error:8`), alarme
//! signalée avant le message d'accueil sur un reset en mouvement, alarme à la mise sous tension (`$22=1`), pause sur
//! M0. Les tests lisent ce qu'il a reçu et exécuté dans un `SimLog`.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::grbl::{LINE_MAX, clean_line};
use crate::job::gcode::{code, is_motion};

const PLANNER: usize = 15;
/// Durée du freinage après `!` en temps réel (divisée par l'accélération du temps).
const BRAKE: Duration = Duration::from_millis(100);
/// Vitesse max annoncée de la 4040-PRO MAX (mm/min).
const RAPID: f64 = 2000.0;
/// Course de la 4040-PRO MAX (mm), espace machine négatif comme GRBL.
const TRAVEL: [f64; 3] = [400.0, 400.0, 75.0];
/// GRBL 1.1h garde 128 octets (anneau de 129 cases, `serial.c`) ; le simulateur s'arrête à 127, la limite de la
/// liaison, pour que les tests vérifient sa marge.
const RX_USABLE: usize = 127;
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
    /// La prise d'origine ne trouve pas ses contacts (ALARM:9).
    pub homing_fails: bool,
    /// Description après chaque valeur de `$$`, comme la carte ARM32 V3.8 de la 4040-PRO MAX.
    pub described_settings: bool,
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
            homing_fails: false,
            described_settings: false,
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
    /// G0 : soumis à la surcharge des rapides, pas à celle de l'avance.
    Rapid,
    Jog,
    Home,
}

/// M0 lu (`gcode.c`) : GRBL finit les mouvements d'avant, se met en Hold:0, et ne répond qu'après `~`.
#[derive(Clone, Copy, PartialEq)]
enum Pause {
    Sync,
    Held,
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
    /// Part de G92 dans `wco` : effacée au reset, alors que le repère G54 (EEPROM) reste.
    g92: [f64; 3],
    moves: VecDeque<Move>,
    hold: bool,
    /// Fin du freinage après `!` (Hold:1) : la machine bouge encore, un reset lève ALARM:3.
    braking: Option<Instant>,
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
    /// Arrosage modal : 7, 8, ou 9 (coupé).
    coolant: u8,
    ov_feed: u32,
    ov_rapid: u32,
    ov_spindle: u32,
    wco_count: u32,
    ov_count: u32,
    last: Instant,
    boot_until: Option<Instant>,
    /// `?` reçu pendant une prise d'origine : GRBL n'y répond qu'à la fin.
    status_pending: bool,
    /// `ok` d'un `$H` : GRBL ne l'envoie, et ne lit la ligne suivante, qu'en fin de cycle.
    homing_ok: bool,
    pause: Option<Pause>,
    speed: f64,
    surface: Surface,
    soft_limits: bool,
    hard_limits: bool,
    /// `$130`-`$132` (mm).
    travel: [f64; 3],
    homing_fails: bool,
    described_settings: bool,
    /// Après ALARM:1/2 : GRBL boucle sans rien traiter ni répondre jusqu'au reset.
    locked: bool,
    /// La ligne qui a levé ALARM:2, ou qui attendait une place dans la file, reçoit son `ok` quand le reset sort de
    /// la boucle d'alarme.
    lock_ok: bool,
    /// Ligne `[PRB:…]` du dernier palpage, répétée à la fin de `$#` comme GRBL.
    last_probe: String,
    /// `$N0`, `$N1` (non rejouées au reset).
    startup: [String; 2],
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
            g92: [0.0; 3],
            moves: VecDeque::new(),
            hold: false,
            braking: None,
            // `$22=1` et `HOMING_INIT_LOCK` (actif par défaut) : la carte s'allume en alarme (`main.c`).
            alarm: true,
            check: false,
            absolute: true,
            inches: false,
            motion: 0,
            feed: 0.0,
            spindle: 0.0,
            spindle_mode: 5,
            coolant: 9,
            ov_feed: 100,
            ov_rapid: 100,
            ov_spindle: 100,
            wco_count: 0,
            ov_count: 0,
            last: Instant::now(),
            boot_until: None,
            status_pending: false,
            homing_ok: false,
            pause: None,
            speed: opts.speed,
            surface: opts.surface,
            soft_limits: opts.soft_limits,
            hard_limits: opts.hard_limits,
            travel: TRAVEL,
            homing_fails: opts.homing_fails,
            described_settings: opts.described_settings,
            locked: false,
            lock_ok: false,
            last_probe: "[PRB:0.000,0.000,0.000:0]".into(),
            startup: Default::default(),
            log,
        };
        if opts.boot.is_zero() {
            s.welcome();
        } else {
            s.boot_until = Some(Instant::now() + opts.boot);
        }
        s
    }

    /// Message d'accueil ; en alarme, la carte dit comment la lever.
    fn welcome(&mut self) {
        self.say("");
        self.say(WELCOME);
        if self.alarm {
            self.say("[MSG:'$H'|'$X' to unlock]");
        }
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

    fn say_setting(&mut self, line: &str) {
        let description = match line.split_once('=') {
            _ if !self.described_settings => "",
            Some(("$22", _)) => " (home cycle,bool)",
            Some(("$23", _)) => " (homing dir invert mask)",
            Some(("$130", _)) => " (X aixs max travel:mm)",
            Some(("$131", _)) => " (Y aixs max travel:mm)",
            Some(("$132", _)) => " (Z aixs max travel:mm)",
            _ => " (setting)",
        };
        self.say(&format!("{line}{description}"));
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
            Some(_) if self.braking.is_some() => "Hold:1",
            _ if self.hold => "Hold:0",
            None => "Idle",
            Some(m) => match m.kind {
                MoveKind::Jog => "Jog",
                MoveKind::Home => "Home",
                MoveKind::Normal | MoveKind::Rapid => "Run",
            },
        }
    }

    fn advance(&mut self) {
        let now = Instant::now();
        let until = match (self.hold, self.braking) {
            (false, _) => now,
            // Pendant le freinage, le mouvement continue jusqu'à l'arrêt.
            (true, Some(end)) => now.min(end),
            (true, None) => self.last,
        };
        if self.braking.is_some_and(|end| now >= end) {
            self.braking = None;
        }
        let mut dt = until.saturating_duration_since(self.last).as_secs_f64() * self.speed;
        self.last = now;
        while dt > 0.0 {
            let Some(m) = self.moves.front().copied() else { break };
            let ov = match m.kind {
                MoveKind::Normal => self.ov_feed as f64 / 100.0,
                MoveKind::Rapid => self.ov_rapid as f64 / 100.0,
                MoveKind::Jog | MoveKind::Home => 1.0,
            };
            let speed = m.feed * ov / 60.0;
            let d: Vec<f64> = (0..3).map(|i| m.target[i] - self.pos[i]).collect();
            let dist = d.iter().map(|v| v * v).sum::<f64>().sqrt();
            let t = if speed > 0.0 { dist / speed } else { 0.0 };
            if t <= dt {
                // Une ligne attend la file : elle reviendra au reset, et elle aura son `ok`.
                let blocked = self.line_waits();
                self.pos = m.target;
                self.moves.pop_front();
                dt -= t;
                if m.to_switch {
                    self.lock("ALARM:1");
                    self.lock_ok = blocked;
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
        // En mode test, la position du programme avance seule : la machine ne bouge pas.
        if self.moves.is_empty() && !self.check {
            self.planned = self.pos;
        }
    }

    fn status(&mut self) {
        let p = self.pos;
        let f = match self.moves.front() {
            Some(m) if !self.hold || self.braking.is_some() => m.feed,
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
            s += &format!("|Ov:{},{},{}", self.ov_feed, self.ov_rapid, self.ov_spindle);
            self.ov_count = OV_EVERY;
        } else {
            self.ov_count -= 1;
        }
        self.wco_count = self.wco_count.saturating_sub(1);
        s.push('>');
        self.say(&s);
    }

    fn jogging(&self) -> bool {
        self.moves.front().is_some_and(|m| m.kind == MoveKind::Jog)
    }

    fn cancel_jog(&mut self) {
        if self.jogging() {
            self.moves.clear();
            self.planned = self.pos;
        }
    }

    /// Reset (0x18), comme `mc_reset` : en mouvement, moteurs coupés et alarme (6 pendant `$H`, sinon 3), signalée
    /// avant le redémarrage. La ligne bloquée sur une file pleine, le `$H` ou le M0 en cours, reçoit son `ok`.
    fn reset(&mut self) {
        if self.homing() {
            self.alarm = true;
            self.say("ALARM:6");
        } else if !self.moves.is_empty() && (!self.hold || self.braking.is_some()) {
            self.alarm = true;
            self.say("ALARM:3");
        }
        if self.homing_ok || self.lock_ok || self.pause.is_some() || self.line_waits() {
            self.say("ok");
        }
        self.reboot();
    }

    /// Réinitialisation de `main.c` : tampon de réception vidé, état modal par défaut (`gc_init` : avance nulle,
    /// G92 effacé), surcharges à 100 %, message d'accueil. L'alarme reste, et la carte dit comment la lever.
    fn reboot(&mut self) {
        self.lock_ok = false;
        self.feed = 0.0;
        self.ov_feed = 100;
        self.ov_rapid = 100;
        self.ov_spindle = 100;
        for i in 0..3 {
            self.wco[i] -= self.g92[i];
        }
        self.g92 = [0.0; 3];
        self.moves.clear();
        self.lines.clear();
        self.inp.clear();
        self.rx = 0;
        self.hold = false;
        self.braking = None;
        self.check = false;
        self.locked = false;
        self.homing_ok = false;
        self.planned = self.pos;
        self.spindle = 0.0;
        self.spindle_mode = 5;
        self.coolant = 9;
        self.absolute = true;
        self.inches = false;
        self.motion = 0;
        self.wco_count = 0;
        self.ov_count = 0;
        self.pause = None;
        self.welcome();
    }

    /// Surcharge d'avance ou de broche : `step` 0 à 3 = +10, −10, +1, −1 %, bornée à 10–200 %.
    fn nudge(ov: u32, step: u8) -> u32 {
        let v = match step {
            0 => ov + 10,
            1 => ov.saturating_sub(10),
            2 => ov + 1,
            _ => ov.saturating_sub(1),
        };
        v.clamp(10, 200)
    }

    fn realtime(&mut self, b: u8) -> bool {
        let realtime = matches!(b, b'?' | b'!' | b'~' | 0x18) || b >= 0x80;
        if self.locked && b != 0x18 {
            return realtime;
        }
        match b {
            b'?' if self.homing() => self.status_pending = true,
            b'?' => self.status(),
            // GRBL ignore `!` en alarme, en mode test et pendant `$H` ; il annule un jog au lieu de le suspendre.
            b'!' if self.alarm || self.check || self.homing() => {}
            b'!' if self.jogging() => self.cancel_jog(),
            b'!' => {
                if !self.hold && !self.moves.is_empty() {
                    self.braking = Some(Instant::now() + BRAKE.div_f64(self.speed));
                }
                self.hold = true;
            }
            // GRBL ne reprend qu'une fois l'arrêt complet (Hold:0).
            b'~' if self.braking.is_some() => {}
            b'~' => self.hold = false,
            0x18 => self.reset(),
            0x85 => self.cancel_jog(),
            0x90 => self.ov_feed = 100,
            0x91..=0x94 => self.ov_feed = Self::nudge(self.ov_feed, b - 0x91),
            0x95 => self.ov_rapid = 100,
            0x96 => self.ov_rapid = 50,
            0x97 => self.ov_rapid = 25,
            0x99 => self.ov_spindle = 100,
            0x9A..=0x9D => self.ov_spindle = Self::nudge(self.ov_spindle, b - 0x9A),
            // GRBL ignore les autres octets étendus.
            b if b >= 0x80 => {}
            _ => return false,
        }
        if (0x90..=0x9D).contains(&b) {
            self.ov_count = 0;
        }
        true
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

    /// Cible ramenée dans la course de la 4040-PRO MAX : origine à l'avant gauche en haut ($23=3, origine forcée
    /// à 0), X et Y de 0 à +course, Z de 0 à -course.
    fn inside(&self, t: [f64; 3]) -> [f64; 3] {
        let mut inside = t;
        for i in 0..3 {
            let (lo, hi) = if i < 2 {
                (0.0, self.travel[i])
            } else {
                (-self.travel[i], 0.0)
            };
            inside[i] = t[i].clamp(lo, hi);
        }
        inside
    }

    fn outside(&self, t: [f64; 3]) -> bool {
        let inside = self.inside(t);
        (0..3).any(|i| (t[i] - inside[i]).abs() > 0.001)
    }

    /// `$20=1` : une cible hors course lève ALARM:2 avant tout mouvement (`limits_soft_check`), mode test compris.
    fn soft_check(&mut self, t: [f64; 3]) -> Result<(), u32> {
        if self.soft_limits && self.outside(t) {
            self.lock("ALARM:2");
            self.lock_ok = true;
            return Err(u32::MAX);
        }
        Ok(())
    }

    /// Cible bornée à la course comme GRBL : `$20=1` refuse un jog (error:15) et lève ALARM:2 sur un G-code ;
    /// sinon, avec `$21=1`, le mouvement va jusqu'au contact (`to_switch`). Sans les deux, il sort de la course.
    fn bound(&mut self, t: [f64; 3], jog: bool) -> Result<([f64; 3], bool), u32> {
        if !self.outside(t) {
            return Ok((t, false));
        }
        if self.soft_limits && jog {
            return Err(15);
        }
        self.soft_check(t)?;
        Ok(if self.hard_limits {
            (self.inside(t), true)
        } else {
            (t, false)
        })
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

    /// Exécute une ligne et renvoie le code d'erreur éventuel. Une ligne refusée ne change aucun mode : GRBL ne
    /// recopie le bloc dans son état qu'une fois tous les contrôles passés (`gcode.c`). M2/M30 remettent ensuite
    /// G1 G90 M5 et les corrections à 100 %, et l'annoncent, en mode test aussi.
    fn exec(&mut self, raw: &str) -> Result<(), u32> {
        let modes = (
            self.motion,
            self.absolute,
            self.inches,
            self.feed,
            self.spindle,
            self.spindle_mode,
            self.coolant,
        );
        if let Err(e) = self.block(raw) {
            if e != u32::MAX {
                (
                    self.motion,
                    self.absolute,
                    self.inches,
                    self.feed,
                    self.spindle,
                    self.spindle_mode,
                    self.coolant,
                ) = modes;
            }
            return Err(e);
        }
        if Self::ends_program(raw) {
            self.motion = 10;
            self.absolute = true;
            self.spindle_mode = 5;
            self.coolant = 9;
            (self.ov_feed, self.ov_rapid, self.ov_spindle) = (100, 100, 100);
            self.ov_count = 0;
            self.say("[MSG:Pgm End]");
        }
        Ok(())
    }

    /// Mot `M` ou `G` de la ligne parmi `m` ou `g` (codes de `code`), hors commande `$`.
    fn has_code(raw: &str, m: &[i32], g: &[i32]) -> bool {
        clean_line(raw).ok().flatten().is_some_and(|l| {
            !l.starts_with('$')
                && Self::words(&l).iter().any(|&(c, v)| match c {
                    'M' => m.contains(&code(v)),
                    'G' => g.contains(&code(v)),
                    _ => false,
                })
        })
    }

    fn ends_program(raw: &str) -> bool {
        Self::has_code(raw, &[20, 300], &[])
    }

    /// La ligne en tête ne peut pas être lue : file pleine (`mc_line`), ou une ligne qui vide d'abord la file
    /// (`protocol_buffer_synchronize`). Pendant un jog, elle est lue et refusée (error:9).
    fn line_waits(&self) -> bool {
        let Some(next) = self.lines.front() else {
            return false;
        };
        self.moves.len() >= PLANNER || (!self.moves.is_empty() && !self.jogging() && self.syncs(next))
    }

    /// Comme `gcode.c` : M2/M30 et G4 vident toujours la file ; la broche (`spindle_sync`) et l'arrosage
    /// (`coolant_sync`) seulement quand leur état change, vitesse comprise broche en marche.
    fn syncs(&self, raw: &str) -> bool {
        let Some(l) = clean_line(raw).ok().flatten().filter(|l| !l.starts_with('$')) else {
            return false;
        };
        let w = Self::words(&l);
        let m = |n: i32| w.iter().any(|&(c, v)| c == 'M' && code(v) == n);
        if m(20) || m(300) || w.iter().any(|&(c, v)| c == 'G' && code(v) == 40) {
            return true;
        }
        let last = |codes: [i32; 3], now: u8| codes.into_iter().rev().find(|&n| m(n)).map_or(now, |n| (n / 10) as u8);
        let mode = last([30, 40, 50], self.spindle_mode);
        let speed = w
            .iter()
            .rev()
            .find(|&&(c, _)| c == 'S')
            .map_or(self.spindle, |&(_, v)| v);
        mode != self.spindle_mode
            || (mode != 5 && speed != self.spindle)
            || last([70, 80, 90], self.coolant) != self.coolant
    }

    fn block(&mut self, raw: &str) -> Result<(), u32> {
        // GRBL garde une `)` isolée, que l'analyseur refuse ensuite (error:1) ; l'écran n'en envoie jamais.
        let Some(line) = clean_line(raw).map_err(|_| 1u32)? else {
            return Ok(());
        };
        if line.len() > LINE_MAX {
            return Err(11);
        }
        if let Some(rest) = line.strip_prefix('$') {
            return self.dollar(rest);
        }
        if self.alarm || self.jogging() {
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
            let n = code(v);
            if (c == 'G' && !G_CODES.contains(&n)) || (c == 'M' && (n % 10 != 0 || !M_CODES.contains(&(n / 10)))) {
                return Err(20);
            }
        }
        let gs: Vec<i32> = w.iter().filter(|&&(c, _)| c == 'G').map(|&(_, v)| code(v)).collect();
        // Comme `gcode.c` : sous G80, tout mot d'axe est refusé, même sur G28/G30/G10/G92 (error:31) ; G2/G3 écrit sans
        // axe est refusé (error:26). La ligne entière est alors ignorée.
        let named: Vec<usize> = w.iter().filter_map(|&(c, _)| Self::axis(c)).collect();
        let motion = gs.iter().rev().find(|&&g| is_motion(g)).copied().unwrap_or(self.motion);
        if motion == 800 && !named.is_empty() {
            return Err(31);
        }
        if gs.iter().any(|g| matches!(g, 20 | 30)) && named.is_empty() {
            return Err(26);
        }
        let mut target = self.planned;
        let mut has_axis = false;
        let mut home = false;
        for &g in &gs {
            match g {
                0 | 10 | 20 | 30 | 382 | 383 | 384 | 385 | 800 => self.motion = g,
                900 => self.absolute = true,
                910 => self.absolute = false,
                200 => self.inches = true,
                210 => self.inches = false,
                280 => home = true,
                _ => {}
            }
        }
        let scale = if self.inches { 25.4 } else { 1.0 };
        for &(c, v) in &w {
            match (c, code(v)) {
                ('M', 0) if !self.check => self.pause = Some(Pause::Sync),
                ('M', 30) => self.spindle_mode = 3,
                ('M', 40) => self.spindle_mode = 4,
                // M2 et M30 arrêtent la broche comme M5.
                ('M', 50 | 20 | 300) => self.spindle_mode = 5,
                ('M', 70) => self.coolant = 7,
                ('M', 80) => self.coolant = 8,
                ('M', 90) => self.coolant = 9,
                ('F', _) => self.feed = v * scale,
                ('S', _) => self.spindle = v,
                _ => {}
            }
        }
        // G10 L2 : le décalage du repère devient la valeur ; G10 L20 et G92 : la position actuelle devient la valeur.
        // Le simulateur ne connaît que G54 (P0 ou P1) : écrire un autre repère ne change pas le décalage actif.
        let g10 = gs.contains(&100);
        if g10 || gs.contains(&920) {
            let num = |k: char| w.iter().find(|&&(c, _)| c == k).map(|&(_, v)| v.round() as i32);
            let active = !g10 || matches!(num('P'), None | Some(0 | 1));
            let l2 = g10 && num('L') == Some(2);
            for &(c, v) in &w {
                if let Some(i) = Self::axis(c).filter(|_| active) {
                    let wco = if l2 {
                        v * scale + self.g92[i]
                    } else {
                        self.planned[i] - v * scale
                    };
                    if gs.contains(&920) {
                        self.g92[i] += wco - self.wco[i];
                    }
                    self.wco[i] = wco;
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
        // G28 : en rapide à la position mémorisée (0 machine), sur les axes nommés ou sur tous sans axe ; le point
        // intermédiaire n'est pas simulé.
        if home {
            for (i, t) in target.iter_mut().enumerate() {
                if named.is_empty() || named.contains(&i) {
                    *t = 0.0;
                }
            }
            has_axis = true;
        }
        if !has_axis || (self.motion == 800 && !home) {
            return Ok(());
        }
        if (382..=385).contains(&self.motion) && !home {
            return self.probe(target);
        }
        // Avance contrôlée avant le mode test, comme dans `gc_execute_line`.
        let rapid = self.motion == 0 || home;
        let feed = if rapid { RAPID } else { self.feed };
        if feed <= 0.0 {
            return Err(22);
        }
        if self.check {
            // Les lignes suivantes partent de la position du programme, comme dans `gc_state`.
            self.soft_check(target)?;
            self.planned = target;
            return Ok(());
        }
        let (t, to_switch) = self.bound(target, false)?;
        self.moves.push_back(Move {
            target: t,
            feed,
            kind: if rapid { MoveKind::Rapid } else { MoveKind::Normal },
            to_switch,
        });
        self.record(|l| l.moves.push(SimMove { target: t, feed, rapid }));
        self.planned = t;
        Ok(())
    }

    /// Palpage vers le bas (G38.2 / G38.3) jusqu'à `target` (Z machine) ; G38.4/5 ne sont pas simulés.
    fn probe(&mut self, target: [f64; 3]) -> Result<(), u32> {
        if self.motion >= 384 {
            return Err(20);
        }
        if self.feed <= 0.0 {
            return Err(22);
        }
        // En mode test, `mc_probe_cycle` sort avant tout mouvement ; la position du programme passe à la cible.
        if self.check {
            self.planned = target;
            return Ok(());
        }
        // GRBL termine d'abord les mouvements en attente ; le simulateur y saute directement.
        self.pos = self.planned;
        self.moves.clear();
        if self.touching() {
            self.alarm = true;
            self.say("ALARM:4");
            return Ok(());
        }
        self.soft_check(target)?;
        let target = target[2];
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
        self.last_probe = format!("[PRB:{:.3},{:.3},{:.3}:{}]", t[0], t[1], t[2], u8::from(found));
        self.say(&self.last_probe.clone());
        Ok(())
    }

    fn dollar(&mut self, rest: &str) -> Result<(), u32> {
        // États permis par `system_execute_line`, sinon error:8.
        let state = self.state();
        let allowed = match rest {
            "" | "G" | "X" => true,
            "$" => !matches!(state, "Run" | "Hold:0"),
            "C" => self.check || state == "Idle",
            r if r.starts_with("J=") => matches!(state, "Idle" | "Jog"),
            // Ligne de démarrage enregistrée : « Prevents motion during ALARM ».
            r if r.starts_with('N') && r.len() > 1 => state == "Idle",
            _ => matches!(state, "Idle" | "Alarm"),
        };
        if !allowed {
            return Err(8);
        }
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
                self.alarm = false;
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
            r if r.starts_with("RST=") => {
                // `$RST=#` et `$RST=*` effacent aussi les repères.
                if r.ends_with('#') || r.ends_with('*') {
                    self.wco = [0.0; 3];
                    self.g92 = [0.0; 3];
                }
                self.say("[MSG:Restoring defaults]");
                self.say("ok");
                self.reset();
                return Err(u32::MAX);
            }
            "X" if self.alarm => {
                self.alarm = false;
                self.say("[MSG:Caution: Unlocked]");
            }
            "I" => {
                self.say("[VER:1.1h.20190825:SIMULATEUR]");
                // Z : origine forcée à 0 (voir `bound`) ; H : `$HZ` accepté.
                self.say("[OPT:VZH,15,128]");
            }
            "G" => self.say(&format!(
                "[GC:G{} G54 G17 G{} G{} G94 M{} M{} T0 F{} S{}]",
                self.motion as f64 / 10.0,
                if self.inches { 20 } else { 21 },
                if self.absolute { 90 } else { 91 },
                self.spindle_mode,
                self.coolant,
                self.feed,
                self.spindle
            )),
            "N" => {
                for (i, l) in self.startup.clone().iter().enumerate() {
                    self.say(&format!("$N{i}={l}"));
                }
            }
            // GRBL exécute la ligne pour la valider avant de l'enregistrer (`system.c`).
            r if r.starts_with('N') && r.contains('=') => {
                let (n, line) = r[1..].split_once('=').unwrap_or_default();
                let i = n.parse::<usize>().ok().filter(|&i| i < 2).ok_or(3u32)?;
                // `gc_execute_line` ne lit que du G-code : une commande `$` n'a pas de lettre en tête (error:1).
                if line.starts_with('$') {
                    return Err(1);
                }
                self.exec(line)?;
                self.startup[i] = line.to_string();
            }
            "#" => {
                let w = self.wco;
                self.say(&format!("[G54:{:.3},{:.3},{:.3}]", w[0], w[1], w[2]));
                self.say(&self.last_probe.clone());
            }
            "$" => {
                let limits = [
                    format!("$20={}", u8::from(self.soft_limits)),
                    format!("$21={}", u8::from(self.hard_limits)),
                ];
                self.say_setting("$10=1");
                for s in &limits {
                    self.say_setting(s);
                }
                for s in [
                    "$22=1",
                    "$23=3",
                    "$100=800.000",
                    "$101=800.000",
                    "$102=800.000",
                    "$110=2000.000",
                    "$111=2000.000",
                    "$112=1000.000",
                ] {
                    self.say_setting(s);
                }
                for (i, t) in self.travel.into_iter().enumerate() {
                    self.say_setting(&format!("${}={t:.3}", 130 + i));
                }
            }
            r if r.starts_with("J=") => {
                let w = Self::words(&r[2..]);
                let g = |n: i32| w.iter().any(|&(c, v)| c == 'G' && code(v) == n);
                // Modes absents de la ligne : ceux du parseur (`gcode.c`). G53 : cotes machine, absolues même en G91.
                let machine = g(530);
                let rel = (g(910) || (!g(900) && !self.absolute)) && !machine;
                let scale = if g(200) || (!g(210) && self.inches) { 25.4 } else { 1.0 };
                let mut feed = 0.0;
                let mut t = self.planned;
                for &(c, v) in &w {
                    let v = v * scale;
                    match c {
                        'F' => feed = v,
                        'X' | 'Y' | 'Z' => {
                            let i = (c as u8 - b'X') as usize;
                            t[i] = if rel {
                                self.planned[i] + v
                            } else if machine {
                                v
                            } else {
                                v + self.wco[i]
                            };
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
            // `$n=valeur` : les réglages que le simulateur applique ; les autres sont acceptés sans effet.
            r if let Some((n, v)) = r.split_once('=')
                && let Ok(n) = n.parse::<usize>() =>
            {
                let v: f64 = v.parse().map_err(|_| 2u32)?;
                match n {
                    20 => self.soft_limits = v != 0.0,
                    21 => self.hard_limits = v != 0.0,
                    130..=132 => self.travel[n - 130] = v,
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn process_lines(&mut self) {
        if self.homing_ok && self.moves.is_empty() {
            self.homing_ok = false;
            if self.homing_fails {
                // `limits_go_home` : alarme et reset, puis `system_execute_line` répond quand même `ok`.
                self.alarm = true;
                self.say("ALARM:9");
                self.say("ok");
                self.reboot();
                return;
            }
            self.say("ok");
        }
        loop {
            match self.pause {
                Some(Pause::Sync) if self.moves.is_empty() => {
                    self.hold = true;
                    self.pause = Some(Pause::Held);
                }
                Some(Pause::Held) if !self.hold => {
                    self.pause = None;
                    self.say("ok");
                }
                _ => {}
            }
            // En Hold, la boucle principale de GRBL est bloquée dans `protocol_exec_rt_suspend` : aucune ligne lue.
            if self.hold || self.pause.is_some() || self.homing_ok || self.line_waits() {
                return;
            }
            let Some(l) = self.lines.pop_front() else { return };
            self.rx = self.rx.saturating_sub(l.len() + 1);
            let text = l.trim().to_string();
            if !text.is_empty() {
                self.record(|log| log.lines.push(text.clone()));
            }
            match self.exec(&text) {
                Ok(()) if self.homing_ok || self.pause.is_some() => {}
                Ok(()) => self.say("ok"),
                Err(u32::MAX) => {}
                Err(n) => {
                    self.pause = None;
                    self.say(&format!("error:{n}"));
                }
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
mod tests;
