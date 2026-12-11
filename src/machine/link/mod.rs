//! Liaison avec le contrôleur GRBL dans un thread dédié.
//!
//! Envoi du G-code par « comptage de caractères » : on garde au plus
//! `RX_BUFFER` octets non acquittés dans le buffer série de GRBL.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::job::gcode::{Modal, code, raw_words, words};
use crate::machine::grbl::{self, Line, Status};
use crate::machine::sim::Sim;
use crate::settings::fmt_num;

/// Taille du buffer de réception de GRBL (128) moins une marge.
const RX_BUFFER: usize = 127;
const POLL_EVERY: Duration = Duration::from_millis(200);
/// Sans aucune réponse de GRBL pendant ce temps, la liaison est déclarée perdue.
const SILENCE_LIMIT: Duration = Duration::from_secs(3);
pub const BAUD: u32 = 115_200;
pub const SIM_PORT: &str = "Simulateur";

pub mod rt {
    pub const STATUS: u8 = b'?';
    pub const HOLD: u8 = b'!';
    pub const RESUME: u8 = b'~';
    pub const RESET: u8 = 0x18;
    pub const JOG_CANCEL: u8 = 0x85;
}

pub enum Cmd {
    Connect(String),
    Disconnect,
    /// Ligne envoyée telle quelle (MDI, $H, $J=…)
    Send(String),
    /// Octet temps réel (non compté dans le buffer)
    Realtime(u8),
    StartJob(JobLines),
    /// Reprise après un changement d'outil ; `raise` remonte Z avant tout (la fraise est restée près de la pièce).
    ResumeJob {
        raise: String,
    },
    Pause,
    Resume,
    Stop,
}

pub enum Ev {
    Connected(String),
    Disconnected(Option<String>),
    Status(Status),
    /// Texte de console ; `out` = envoyé par nous.
    Console {
        text: String,
        out: bool,
    },
    Alarm(u32),
    Error(u32),
    JobStarted(usize),
    JobProgress {
        acked: usize,
        total: usize,
        /// Lignes du programme d'origine déjà acquittées.
        line: usize,
    },
    /// Usinage suspendu sur un M6 : (numéro d'outil, numéro de ligne)
    ToolChange {
        tool: Option<u32>,
        line: usize,
    },
    JobResumed,
    JobDone,
    JobAborted(String),
    /// Prise d'origine réussie : tous les axes, ou Z seul (`$HZ`).
    Homed {
        z_only: bool,
    },
    /// Un `$H` est en file ou en cours. Aussi envoyé après chaque ligne manuelle reçue, pour corriger l'écran
    /// quand la ligne a été écartée.
    Homing(bool),
    /// Réglage `$n=v` lu avec `$$`.
    Setting(u32, String),
    /// Fin d'un palpage : contact en coordonnées machine, et s'il a touché.
    Probe([f64; 3], bool),
    /// Mots de l'état modal lu avec `$G`.
    Modal(Vec<String>),
    /// Lettres des options de compilation lues avec `$I` (`H` : `$HZ` possible, `Z` : origine forcée à 0).
    Options(String),
    /// GRBL vient de démarrer ou de redémarrer.
    Welcome,
}

/// Lignes d'un usinage, et pour chacune la ligne du programme d'origine (index à partir de 0) dont elle vient :
/// `ADDED` pour une ligne ajoutée (préambule de reprise). L'autonivelage découpe une ligne en plusieurs.
pub struct JobLines {
    pub lines: Vec<String>,
    pub source: Vec<u32>,
}

pub const ADDED: u32 = u32::MAX;

impl From<Vec<String>> for JobLines {
    fn from(lines: Vec<String>) -> Self {
        let source = (0..lines.len() as u32).collect();
        JobLines { lines, source }
    }
}

trait Port: Read + Write + Send {}
impl<T: Read + Write + Send> Port for T {}

#[derive(Clone, Copy, PartialEq)]
enum Origin {
    User,
    Job,
}

struct Job {
    lines: Vec<String>,
    source: Vec<u32>,
    next: usize,
    acked: usize,
    /// Toutes les lignes sont acquittées ; GRBL termine les mouvements de sa file.
    draining: bool,
    /// Ligne M6 atteinte : on attend l'arrêt complet avant de suspendre.
    tool_wait: bool,
    /// Suspendu pour changement d'outil : commandes manuelles autorisées.
    suspended: bool,
}

impl Job {
    /// Numéro (à partir de 1) dans le programme de la ligne `idx` envoyée ; `None` dans le préambule d'une reprise.
    fn program_line(&self, idx: usize) -> Option<usize> {
        self.source.get(idx).filter(|&&s| s != ADDED).map(|&s| s as usize + 1)
    }

    /// Lignes du programme acquittées : jusqu'à la dernière ligne acquittée qui en vient, sinon la première
    /// ligne du programme envoyée (une reprise commence au milieu).
    fn program_done(&self) -> usize {
        let acked = self.source[..self.acked.min(self.source.len())]
            .iter()
            .rev()
            .find(|&&s| s != ADDED);
        match acked {
            Some(&s) => s as usize + 1,
            None => self.source.iter().find(|&&s| s != ADDED).map_or(0, |&s| s as usize),
        }
    }
}

/// Retire les mots M6/M06 d'une ligne nettoyée ; `None` sans M6.
pub fn strip_m6(line: &str) -> Option<String> {
    let mut found = false;
    let mut rest = String::new();
    for (c, raw) in raw_words(line) {
        if c == b'M' && raw[1..].parse::<f64>().is_ok_and(|v| code(v) == 60) {
            found = true;
        } else {
            rest.push_str(raw);
        }
    }
    found.then_some(rest)
}

/// Ligne qui écrit l'EEPROM : l'AVR coupe la réception série pendant l'écriture, elle doit donc partir seule
/// (doc GRBL 1.1 Interface, « EEPROM Issues »).
fn writes_eeprom(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    if up.starts_with('$') {
        return up.contains('=') && !up.starts_with("$J=");
    }
    let w = words(&up);
    let g = |n: i32| w.iter().any(|&(c, v)| c == b'G' && code(v) == n);
    let l = |n: i32| w.iter().any(|&(c, v)| c == b'L' && code(v) == n * 10);
    (g(100) && (l(2) || l(20))) || g(281) || g(301)
}

/// Ligne de palpage (G38.2 à G38.5) : GRBL répond `[PRB:…]` avant son « ok ».
fn is_probe(line: &str) -> bool {
    words(&line.to_ascii_uppercase())
        .iter()
        .any(|&(c, v)| c == b'G' && (382..=385).contains(&code(v)))
}

struct Worker {
    ev: Sender<Ev>,
    port: Option<Box<dyn Port>>,
    rx: Vec<u8>,
    /// Lignes envoyées en attente de « ok »/« error » : (longueur, origine, numéro de ligne du job, palpage G38 dont
    /// le `[PRB]` n'est pas encore arrivé).
    pending: VecDeque<(usize, Origin, usize, bool)>,
    inflight: usize,
    user_q: VecDeque<String>,
    job: Option<Job>,
    last_poll: Instant,
    /// Arrêt en cours : on a envoyé « ! » et on attend l'arrêt complet avant le reset.
    stopping: Option<Instant>,
    /// Réglages `$$` reçus depuis l'ouverture du port.
    config_seen: bool,
    /// Texte des lignes manuelles en attente de réponse, dans l'ordre de `pending`.
    user_sent: VecDeque<String>,
    /// Dernier octet reçu de GRBL, et surveillance active (après le premier rapport d'état).
    last_rx: Instant,
    watched: bool,
    silence_limit: Duration,
    /// Une ligne qui écrit l'EEPROM attend son « ok » : rien d'autre ne part avant.
    eeprom_wait: bool,
    /// Une alarme a coupé les moteurs : un reset ne fait plus rien perdre. Après ALARM:1/2, GRBL ne répond plus
    /// à `?` jusqu'au reset.
    alarmed: bool,
    /// Dernière valeur de `Ev::Homing` envoyée.
    homing_shown: bool,
    /// ALARM:1/2 : GRBL boucle sans répondre jusqu'au reset (`protocol.c`), son silence n'est pas une panne.
    limit_lock: bool,
    /// Réponses encore attendues pour les lignes en vol lors de la dernière alarme.
    stale: usize,
    /// Dernier rapport d'état : republié en « Alarm » sur une alarme, faute de rapport après ALARM:1/2.
    last_status: Option<Status>,
}

pub fn spawn() -> io::Result<(Sender<Cmd>, Receiver<Ev>)> {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    thread::Builder::new()
        .name("grbl".into())
        .spawn(move || Worker::new(ev_tx).run(cmd_rx))?;
    Ok((cmd_tx, ev_rx))
}

pub fn list_ports() -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    #[cfg(target_os = "linux")]
    {
        if let Ok(rd) = std::fs::read_dir("/dev") {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.starts_with("ttyUSB") || n.starts_with("ttyACM") {
                    v.push(format!("/dev/{n}"));
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        if let Ok(ports) = serialport::available_ports() {
            v.extend(ports.into_iter().map(|p| p.port_name));
        }
    }
    v.sort();
    v
}

impl Worker {
    fn new(ev: Sender<Ev>) -> Self {
        Worker {
            ev,
            port: None,
            rx: Vec::new(),
            pending: VecDeque::new(),
            inflight: 0,
            user_q: VecDeque::new(),
            job: None,
            last_poll: Instant::now(),
            stopping: None,
            config_seen: false,
            user_sent: VecDeque::new(),
            last_rx: Instant::now(),
            watched: false,
            silence_limit: SILENCE_LIMIT,
            eeprom_wait: false,
            alarmed: false,
            homing_shown: false,
            limit_lock: false,
            stale: 0,
            last_status: None,
        }
    }

    /// Un `$H` attend son envoi ou sa réponse.
    fn homing(&self) -> bool {
        self.user_q
            .iter()
            .chain(&self.user_sent)
            .any(|l| l.trim().to_ascii_uppercase().starts_with("$H"))
    }

    fn publish_homing(&mut self, always: bool) {
        let h = self.homing();
        if always || h != self.homing_shown {
            self.homing_shown = h;
            self.emit(Ev::Homing(h));
        }
    }

    /// Relit l'état modal, et les réglages tant qu'ils n'ont pas été reçus : une carte qui redémarre perd ce
    /// qu'on lui a envoyé avant son message d'accueil.
    fn request_config(&mut self) {
        let wanted: &[&str] = if self.config_seen { &["$G"] } else { &["$G", "$$", "$I"] };
        for q in wanted {
            if !self.user_q.iter().chain(&self.user_sent).any(|l| l == q) {
                self.user_q.push_back(q.to_string());
            }
        }
    }

    fn emit(&self, e: Ev) {
        let _ = self.ev.send(e);
    }

    fn run(&mut self, cmds: Receiver<Cmd>) {
        loop {
            // Sans connexion : on attend simplement les commandes.
            if self.port.is_none() {
                match cmds.recv_timeout(Duration::from_millis(200)) {
                    Ok(c) => self.handle_cmd(c),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                continue;
            }
            loop {
                match cmds.try_recv() {
                    Ok(c) => self.handle_cmd(c),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
            if let Err(e) = self.pump() {
                self.close(Some(format!("Liaison perdue : {e}")));
            }
        }
    }

    fn handle_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Connect(name) => self.open(&name),
            Cmd::Disconnect => self.close(None),
            _ if self.port.is_none() => {}
            Cmd::Send(line) => {
                let manual = self.job.as_ref().is_none_or(|j| j.suspended);
                if manual && self.stopping.is_none() {
                    self.user_q.push_back(line);
                }
                self.publish_homing(true);
            }
            Cmd::ResumeJob { raise } => {
                if let Some(j) = self.job.as_mut().filter(|j| j.suspended) {
                    j.suspended = false;
                    self.user_q.push_back(raise);
                    // Le palpage ou une commande manuelle a pu changer l'état modal (G0, F, G91…) : on remet
                    // celui du programme, puis la broche coupée pour le changement.
                    let modal = Modal::after(&j.lines[..j.next]);
                    self.user_q.push_back(modal.restore_line());
                    if modal.spindle != 50 {
                        let speed = modal.speed.map(|s| format!("S{}", fmt_num(s))).unwrap_or_default();
                        self.user_q.push_back(format!("M{}{speed}", modal.spindle / 10));
                        self.user_q.push_back("G4P3".into());
                    }
                    self.emit(Ev::JobResumed);
                }
            }
            Cmd::Realtime(b) => {
                // 0x85 part tout de suite : un `$J=` encore en file partirait après lui, et GRBL l'exécuterait.
                if b == rt::JOG_CANCEL {
                    self.user_q
                        .retain(|l| !l.trim().to_ascii_uppercase().starts_with("$J="));
                }
                self.write_rt(b)
            }
            Cmd::StartJob(JobLines { lines, source }) => {
                if self.job.is_none() && !lines.is_empty() && source.len() == lines.len() {
                    let n = lines.len();
                    self.job = Some(Job {
                        lines,
                        source,
                        next: 0,
                        acked: 0,
                        draining: false,
                        tool_wait: false,
                        suspended: false,
                    });
                    self.emit(Ev::JobStarted(n));
                }
            }
            Cmd::Pause => self.write_rt(rt::HOLD),
            Cmd::Resume => self.write_rt(rt::RESUME),
            Cmd::Stop => self.stop(),
        }
    }

    fn open(&mut self, name: &str) {
        self.close(None);
        let port: Result<Box<dyn Port>, String> = if name == SIM_PORT {
            Ok(Box::new(Sim::new()))
        } else {
            serialport::new(name, BAUD)
                .timeout(Duration::from_millis(20))
                .open()
                .map(|p| Box::new(p) as Box<dyn Port>)
                .map_err(|e| match e.kind() {
                    serialport::ErrorKind::NoDevice => format!("{name} introuvable"),
                    _ => format!("{name} : {e} (port déjà utilisé par CNCjs ?)"),
                })
        };
        match port {
            Ok(p) => self.attach(p, name),
            Err(e) => self.emit(Ev::Disconnected(Some(e))),
        }
    }

    fn attach(&mut self, p: Box<dyn Port>, name: &str) {
        self.port = Some(p);
        self.reset_state();
        self.emit(Ev::Connected(name.to_string()));
        // Ligne vide pour resynchroniser, puis premier état. GRBL y répond « ok » : elle compte comme une ligne
        // en vol. Une carte qui redémarre à l'ouverture la perd, son message d'accueil vide alors `pending`.
        self.write_rt(b'\n');
        self.inflight = 1;
        self.pending.push_back((1, Origin::User, 0, false));
        self.user_sent.push_back(String::new());
        self.write_rt(rt::STATUS);
        self.request_config();
    }

    fn close(&mut self, why: Option<String>) {
        // Liaison perdue en plein usinage : une carte qui ne redémarre pas à l'ouverture du port finirait son
        // tampon sans surveillance. Hors usinage, une pause laisserait GRBL en « Hold ».
        if why.is_some() && self.job.is_some() {
            self.write_rt(rt::HOLD);
        }
        if self.port.take().is_some() {
            if self.job.take().is_some() {
                self.emit(Ev::JobAborted("liaison fermée".into()));
            }
            self.reset_state();
            self.emit(Ev::Disconnected(why));
        }
    }

    fn reset_state(&mut self) {
        self.rx.clear();
        self.pending.clear();
        self.inflight = 0;
        self.user_q.clear();
        self.stopping = None;
        self.config_seen = false;
        self.user_sent.clear();
        self.watched = false;
        self.eeprom_wait = false;
        self.alarmed = false;
        // L'écran remet son indicateur à zéro sur `Ev::Disconnected`.
        self.homing_shown = false;
        self.limit_lock = false;
        self.stale = 0;
        self.last_status = None;
    }

    fn write_rt(&mut self, b: u8) {
        if let Some(p) = self.port.as_mut() {
            let _ = p.write_all(&[b]);
            let _ = p.flush();
        }
    }

    /// Arrêt sûr : pause d'abord, reset seulement une fois la machine immobile.
    /// Un reset pendant un mouvement fait perdre la position (alarme 3).
    fn stop(&mut self) {
        if self.job.take().is_some() {
            self.emit(Ev::JobAborted("arrêt demandé".into()));
        }
        self.user_q.clear();
        // Pendant `$H`, GRBL ignore `!` et `?` ; la position n'est pas encore connue, le reset ne perd rien.
        let homing = self.homing();
        self.publish_homing(false);
        if self.alarmed || homing {
            self.write_rt(rt::RESET);
            return;
        }
        // On ne se fie pas au dernier état connu (vieux de 200 ms) : des lignes
        // déjà dans le buffer de GRBL peuvent démarrer un mouvement à tout instant.
        self.write_rt(rt::HOLD);
        self.write_rt(rt::STATUS);
        self.stopping = Some(Instant::now());
    }

    /// Appelé à chaque rapport d'état pendant un arrêt.
    fn stop_progress(&mut self, state: &str) {
        let Some(t) = self.stopping else { return };
        let settled = t.elapsed() >= Duration::from_millis(150);
        // En mode test, rien ne bouge.
        let safe = state == "Hold:0"
            || state == "Check"
            || state.starts_with("Alarm")
            || (state == "Idle" && self.pending.is_empty() && settled);
        if safe {
            self.stopping = None;
            self.write_rt(rt::RESET);
        } else if matches!(grbl::state_kind(state), grbl::Kind::Run | grbl::Kind::Moving) {
            // Un nouveau bloc a démarré après notre pause : on la renvoie.
            self.write_rt(rt::HOLD);
        }
    }

    fn pump(&mut self) -> io::Result<()> {
        // Lecture
        // Une commande traitée juste avant (déconnexion, connexion ratée) a pu fermer le port.
        let Some(port) = self.port.as_mut() else {
            return Ok(());
        };
        let mut buf = [0u8; 512];
        let n = match port.read(&mut buf) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "port fermé")),
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                0
            }
            Err(e) => return Err(e),
        };
        if n > 0 {
            self.last_rx = Instant::now();
        }
        // GRBL ne traite pas les `?` pendant une prise d'origine, qui peut durer plus de 30 s.
        if self.watched && !self.homing() && !self.limit_lock && self.last_rx.elapsed() > self.silence_limit {
            let secs = self.silence_limit.as_secs_f32();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("GRBL ne répond plus depuis {secs:.0} s"),
            ));
        }
        self.rx.extend_from_slice(&buf[..n]);
        while let Some(i) = self.rx.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.rx.drain(..=i).collect();
            let s = String::from_utf8_lossy(&raw).trim().to_string();
            if !s.is_empty() {
                self.on_line(&s);
            }
        }

        // Interrogation d'état
        if self.last_poll.elapsed() >= POLL_EVERY {
            self.last_poll = Instant::now();
            self.write_rt(rt::STATUS);
        }

        // Arrêt : reset si GRBL ne confirme pas l'arrêt dans les temps
        if let Some(t) = self.stopping
            && t.elapsed() > Duration::from_secs(5)
        {
            self.stopping = None;
            self.write_rt(rt::RESET);
        }

        self.fill()
    }

    /// Envoie autant de lignes que le buffer de GRBL peut en recevoir.
    fn fill(&mut self) -> io::Result<()> {
        if self.stopping.is_some() {
            return Ok(());
        }
        loop {
            if self.eeprom_wait {
                return Ok(());
            }
            let (line, origin, idx) = if let Some(l) = self.user_q.front() {
                (l.clone(), Origin::User, 0)
            } else if let Some(j) = self
                .job
                .as_mut()
                .filter(|j| j.next < j.lines.len() && !j.suspended && !j.tool_wait)
            {
                let line = j.lines[j.next].clone();
                if let Some(rest) = strip_m6(&line) {
                    // Changement d'outil : on n'envoie pas M6 (inconnu de GRBL), on
                    // attend que la machine s'arrête pour suspendre l'usinage.
                    j.lines[j.next] = rest;
                    j.tool_wait = true;
                    if j.lines[j.next].is_empty() {
                        j.lines[j.next] = "G4P0".into();
                    }
                    continue;
                }
                (line, Origin::Job, j.next)
            } else {
                return Ok(());
            };
            let len = line.len() + 1;
            // Une ligne trop longue passe seule quand le buffer est vide.
            let eeprom = writes_eeprom(&line);
            if self.inflight > 0 && (eeprom || self.inflight + len > RX_BUFFER) {
                return Ok(());
            }
            let Some(p) = self.port.as_mut() else {
                return Ok(());
            };
            p.write_all(line.as_bytes())?;
            p.write_all(b"\n")?;
            p.flush()?;
            self.inflight += len;
            self.eeprom_wait = eeprom;
            self.pending.push_back((len, origin, idx, is_probe(&line)));
            match origin {
                Origin::User => {
                    self.user_q.pop_front();
                    self.user_sent.push_back(line.clone());
                    self.emit(Ev::Console { text: line, out: true });
                }
                Origin::Job => {
                    if let Some(j) = self.job.as_mut() {
                        j.next += 1;
                    }
                }
            }
        }
    }

    fn ack(&mut self, err: Option<u32>) {
        let Some((len, origin, idx, _)) = self.pending.pop_front() else {
            return;
        };
        self.inflight = self.inflight.saturating_sub(len);
        self.stale = self.stale.saturating_sub(1);
        // Envoyée seule, la ligne EEPROM est la seule en vol : cette réponse est la sienne.
        self.eeprom_wait = false;
        if origin != Origin::Job {
            let text = self.user_sent.pop_front();
            self.publish_homing(false);
            if err.is_none()
                && let Some(t @ ("$H" | "$HZ")) = text.as_deref()
            {
                self.emit(Ev::Homed { z_only: t == "$HZ" });
            }
            return;
        }
        let Some(job) = self.job.as_mut() else { return };
        job.acked += 1;
        if let Some(code) = err {
            let line = job.lines.get(idx).cloned().unwrap_or_default();
            let at = match job.program_line(idx) {
                Some(n) => format!("ligne {n}"),
                None => "préambule de reprise".into(),
            };
            let msg = format!("{at} « {line} » : {}", grbl::error_text(code));
            // Par sécurité, on arrête tout sur une erreur pendant l'usinage.
            self.job = None;
            self.emit(Ev::JobAborted(msg));
            self.stop();
            return;
        }
        let (acked, total, line) = (job.acked, job.lines.len(), job.program_done());
        // « ok » signifie « entré dans la file de mouvements », pas « exécuté » :
        // la fin réelle est détectée quand la machine repasse au repos.
        if acked >= total {
            job.draining = true;
        }
        self.emit(Ev::JobProgress { acked, total, line });
    }

    fn on_line(&mut self, s: &str) {
        match grbl::parse_line(s) {
            Line::Ok => {
                let user = matches!(self.pending.front(), Some((_, Origin::User, ..)));
                self.ack(None);
                if user {
                    self.emit(Ev::Console {
                        text: "ok".into(),
                        out: false,
                    });
                }
            }
            Line::Error(n) => {
                // Les lignes en vol au moment d'une alarme sont refusées (error:9) : l'alarme reste le message.
                let after_alarm = self.stale > 0;
                self.ack(Some(n));
                if !after_alarm {
                    self.emit(Ev::Error(n));
                }
                self.emit(Ev::Console {
                    text: grbl::error_text(n),
                    out: false,
                });
            }
            Line::Alarm(n) => {
                self.alarmed = true;
                self.limit_lock |= matches!(n, 1 | 2);
                self.stale = self.pending.len();
                // La suite d'une séquence manuelle (palpage…) supposait l'alarme absente ; les commandes `$`
                // restent permises en alarme.
                self.user_q.retain(|l| {
                    let up = l.trim().to_ascii_uppercase();
                    up.starts_with('$') && !up.starts_with("$J=")
                });
                self.publish_homing(false);
                if let Some(mut st) = self.last_status.clone() {
                    st.state = "Alarm".into();
                    st.feed = Some(0.0);
                    st.spindle = Some(0.0);
                    self.emit(Ev::Status(st));
                }
                // L'abandon en dernier : son message (raison précise, reprise possible) reste affiché.
                self.emit(Ev::Alarm(n));
                if self.job.take().is_some() {
                    self.emit(Ev::JobAborted(grbl::alarm_text(n)));
                }
                self.emit(Ev::Console {
                    text: grbl::alarm_text(n),
                    out: false,
                });
            }
            Line::Status(st) => {
                self.watched = true;
                self.alarmed = st.state.starts_with("Alarm");
                self.stop_progress(&st.state);
                // Une carte trouvée en Run ou en Hold a refusé `$$` et `$I` (error:8) : on les redemande au repos.
                if !self.config_seen && matches!(grbl::state_kind(&st.state), grbl::Kind::Idle | grbl::Kind::Alarm) {
                    self.request_config();
                }
                // GRBL en mode test répond « Check », jamais « Idle ».
                let check = st.state == "Check";
                let idle = (st.state == "Idle" || check) && self.pending.is_empty();
                let tool_change = match self.job.as_mut() {
                    Some(j) if idle && j.tool_wait => {
                        j.tool_wait = false;
                        // En mode test, aucun outil à changer : on continue.
                        j.suspended = !check;
                        // La ligne M6 (sans M6) sera envoyée à la reprise ; le T peut être sur une ligne d'avant.
                        let tool = Modal::after(&j.lines[..=j.next]).tool;
                        let line = j.program_line(j.next).unwrap_or(j.program_done() + 1);
                        (!check).then_some((tool, line))
                    }
                    _ => None,
                };
                if let Some((tool, line)) = tool_change {
                    self.user_q.push_back("M5".into());
                    self.emit(Ev::ToolChange { tool, line });
                }
                if self.job.as_ref().is_some_and(|j| j.draining) && idle {
                    self.job = None;
                    self.emit(Ev::JobDone);
                }
                self.last_status = Some(st.clone());
                self.emit(Ev::Status(st));
            }
            Line::Welcome(w) => {
                // GRBL vient de redémarrer : tout ce qui était en vol est perdu.
                if self.job.take().is_some() {
                    self.emit(Ev::JobAborted("le contrôleur a redémarré".into()));
                }
                self.pending.clear();
                self.user_sent.clear();
                // Une suite de lignes manuelles supposait l'état d'avant le redémarrage.
                self.user_q.clear();
                self.inflight = 0;
                self.eeprom_wait = false;
                self.alarmed = false;
                self.limit_lock = false;
                self.stale = 0;
                self.stopping = None;
                self.watched = false;
                self.publish_homing(false);
                self.emit(Ev::Welcome);
                self.emit(Ev::Console { text: w, out: false });
                self.request_config();
            }
            Line::Msg(m) => self.emit(Ev::Console {
                text: format!("[MSG:{m}]"),
                out: false,
            }),
            Line::Feedback(t) | Line::Other(t) => self.emit(Ev::Console { text: t, out: false }),
            Line::Setting(n, v) => {
                self.config_seen = true;
                self.emit(Ev::Setting(n, v));
                self.emit(Ev::Console {
                    text: s.into(),
                    out: false,
                });
            }
            Line::Probe(p, ok) => {
                // `$#` se termine aussi par `[PRB:…]` (dernier palpage depuis l'allumage) : ce n'en est pas un.
                if let Some(e) = self.pending.iter_mut().find(|e| e.3) {
                    e.3 = false;
                    self.emit(Ev::Probe(p, ok));
                }
                self.emit(Ev::Console {
                    text: s.into(),
                    out: false,
                });
            }
            Line::Options(letters) => {
                self.emit(Ev::Options(letters));
                self.emit(Ev::Console {
                    text: s.into(),
                    out: false,
                });
            }
            Line::Modal(words) => {
                self.emit(Ev::Modal(words));
                self.emit(Ev::Console {
                    text: s.into(),
                    out: false,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests;
