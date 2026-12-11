//! Liaison avec le contrôleur GRBL dans un thread dédié.
//!
//! Envoi du G-code par « comptage de caractères » : on garde au plus
//! `RX_BUFFER` octets non acquittés dans le buffer série de GRBL.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::job::gcode::{Modal, code, words};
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
    /// Reprise après un changement d'outil.
    ResumeJob,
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

/// Retire les mots M6/M06 d'une ligne nettoyée. Renvoie (ligne restante, outil T).
pub fn strip_m6(line: &str) -> Option<(String, Option<u32>)> {
    let b = line.as_bytes();
    let mut out = String::new();
    let mut found = false;
    let mut tool = None;
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        let mut j = i + 1;
        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.' || b[j] == b'-') {
            j += 1;
        }
        let num = &line[i + 1..j];
        if c == 'M' && num.parse::<f64>().ok() == Some(6.0) {
            found = true;
        } else {
            if c == 'T' {
                tool = num.parse().ok();
            }
            out.push_str(&line[i..j]);
        }
        i = j;
    }
    found.then_some((out, tool))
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

struct Worker {
    ev: Sender<Ev>,
    port: Option<Box<dyn Port>>,
    rx: Vec<u8>,
    /// Lignes envoyées en attente de « ok »/« error » : (longueur, origine, numéro de ligne du job)
    pending: VecDeque<(usize, Origin, usize)>,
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
        let wanted: &[&str] = if self.config_seen { &["$G"] } else { &["$G", "$$"] };
        for q in wanted {
            if !self.user_q.iter().any(|l| l == q) {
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
            Cmd::ResumeJob => {
                if let Some(j) = self.job.as_mut().filter(|j| j.suspended) {
                    j.suspended = false;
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
            Cmd::Realtime(b) => self.write_rt(b),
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
        self.pending.push_back((1, Origin::User, 0));
        self.user_sent.push_back(String::new());
        self.write_rt(rt::STATUS);
        self.request_config();
    }

    fn close(&mut self, why: Option<String>) {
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
        self.publish_homing(false);
        if self.alarmed {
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
                if let Some((rest, _)) = strip_m6(&line) {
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
            self.pending.push_back((len, origin, idx));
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
        let Some((len, origin, idx)) = self.pending.pop_front() else {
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
                let user = matches!(self.pending.front(), Some((_, Origin::User, _)));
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
                // GRBL en mode test répond « Check », jamais « Idle ».
                let check = st.state == "Check";
                let idle = (st.state == "Idle" || check) && self.pending.is_empty();
                let tool_change = match self.job.as_mut() {
                    Some(j) if idle && j.tool_wait => {
                        j.tool_wait = false;
                        // En mode test, aucun outil à changer : on continue.
                        j.suspended = !check;
                        // La ligne M6 (sans M6) sera envoyée à la reprise ; on lit son T.
                        let tool = strip_m6(&format!("{}M6", j.lines[j.next])).and_then(|(_, t)| t);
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
                self.emit(Ev::Probe(p, ok));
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
mod tests {
    use super::*;
    use crate::machine::sim::{SimLogRef, SimMove, SimOptions};
    use crate::testutil::fixtures;

    fn worker() -> (Worker, Receiver<Ev>) {
        let (tx, rx) = mpsc::channel();
        let mut w = Worker::new(tx);
        w.open(SIM_PORT);
        (w, rx)
    }

    /// Surface of the stock, in machine Z; the work zero is set on it at X100 Y100 by `sim_worker`.
    const STOCK_TOP: f64 = -40.0;

    /// Worker on a simulator built with `opts`, work zero set on the stock; the test reads the simulator's log.
    fn sim_worker(opts: SimOptions) -> (Worker, Receiver<Ev>, SimLogRef) {
        let (tx, rx) = mpsc::channel();
        let log = SimLogRef::default();
        let mut w = Worker::new(tx);
        w.port = Some(Box::new(Sim::with(opts, Some(log.clone()))));
        w.write_rt(b'\n');
        run_for(&mut w, Duration::from_millis(50));
        w.handle_cmd(Cmd::Send(format!("G53G0X100Y100Z{STOCK_TOP}")));
        w.handle_cmd(Cmd::Send("G10L20P1X0Y0Z0".into()));
        run_for(&mut w, Duration::from_millis(100));
        *log.lock().unwrap() = Default::default();
        rx.try_iter().for_each(drop);
        (w, rx, log)
    }

    fn fast() -> SimOptions {
        SimOptions {
            speed: 1000.0,
            surface: Box::new(|_, _| STOCK_TOP),
            ..Default::default()
        }
    }

    /// Runs until the job ends (done or aborted) and returns every event.
    fn run_job(w: &mut Worker, rx: &Receiver<Ev>, limit: Duration) -> Vec<Ev> {
        let t = Instant::now();
        let mut evs = Vec::new();
        while t.elapsed() < limit {
            w.pump().unwrap();
            evs.extend(rx.try_iter());
            if evs.iter().any(|e| matches!(e, Ev::JobDone | Ev::JobAborted(_))) {
                break;
            }
        }
        evs
    }

    fn aborts(evs: &[Ev]) -> Vec<&str> {
        evs.iter()
            .filter_map(|e| match e {
                Ev::JobAborted(m) => Some(m.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Real-size files through the link: every line reaches GRBL once, in order, without overflowing its
    /// 128-byte receive buffer.
    #[test]
    fn real_files_stream_without_loss_or_overflow() {
        for (name, text) in [
            ("isolation", fixtures::pcb_isolation()),
            ("perçage", fixtures::drilling()),
            ("détourage", fixtures::contour()),
        ] {
            let (mut w, rx, log) = sim_worker(fast());
            let lines = fixtures::cleaned(&text);
            w.handle_cmd(Cmd::StartJob(lines.clone().into()));
            let evs = run_job(&mut w, &rx, Duration::from_secs(30));
            let done = evs.iter().any(|e| matches!(e, Ev::JobDone));
            assert!(done, "{name} : usinage non terminé {:?}", aborts(&evs));
            let l = log.lock().unwrap();
            assert_eq!(l.lines, lines, "{name} : lignes perdues, doublées ou modifiées");
            assert!(
                !l.overflow && l.max_rx <= 127,
                "{name} : tampon dépassé ({} octets)",
                l.max_rx
            );
            assert!(l.max_rx > 100, "{name} : tampon sous-utilisé ({} octets)", l.max_rx);
        }
    }

    fn run_for(w: &mut Worker, d: Duration) {
        let t = Instant::now();
        while t.elapsed() < d {
            w.pump().unwrap();
        }
    }

    /// Une erreur en cours d'usinage, alors que les lignes suivantes sont déjà
    /// dans le buffer et font bouger la machine, ne doit pas provoquer de reset
    /// pendant le mouvement (alarme 3).
    #[test]
    fn error_mid_job_stops_without_alarm() {
        let (mut w, rx) = worker();
        run_for(&mut w, Duration::from_millis(100));
        // G1 before any F: error:22.
        let job = ["G21G90", "G0X1", "G1X5", "G1X100F3000", "G1Y100", "G1X0"];
        w.handle_cmd(Cmd::StartJob(
            job.iter().map(|s| s.to_string()).collect::<Vec<_>>().into(),
        ));
        run_for(&mut w, Duration::from_millis(3000));
        let evs: Vec<Ev> = rx.try_iter().collect();
        assert!(
            evs.iter()
                .any(|e| matches!(e, Ev::JobAborted(m) if m.contains("Erreur 22")))
        );
        assert!(!evs.iter().any(|e| matches!(e, Ev::Alarm(_))), "alarme pendant l'arrêt");
        assert!(w.stopping.is_none(), "le reset final n'a pas été envoyé");
    }

    /// La fin d'usinage n'est annoncée qu'une fois les mouvements terminés.
    #[test]
    fn job_done_only_when_motion_finished() {
        let (mut w, rx) = worker();
        run_for(&mut w, Duration::from_millis(100));
        w.handle_cmd(Cmd::StartJob(vec!["G1X20F1200".to_string()].into())); // 1 s de mouvement
        run_for(&mut w, Duration::from_millis(500));
        assert!(
            !rx.try_iter().any(|e| matches!(e, Ev::JobDone)),
            "fin annoncée trop tôt"
        );
        run_for(&mut w, Duration::from_millis(1000));
        assert!(rx.try_iter().any(|e| matches!(e, Ev::JobDone)));
    }

    #[test]
    fn m6_detection() {
        assert_eq!(strip_m6("T2M6"), Some(("T2".into(), Some(2))));
        assert_eq!(strip_m6("M06T3"), Some(("T3".into(), Some(3))));
        assert_eq!(strip_m6("G0Z10M6"), Some(("G0Z10".into(), None)));
        assert_eq!(strip_m6("M3S1000"), None);
        assert_eq!(strip_m6("G1X60Y6"), None);
    }

    /// M6 : arrêt de l'envoi, suspension une fois immobile, commandes manuelles
    /// possibles, puis reprise avec relance de la broche.
    #[test]
    fn tool_change_suspends_and_resumes() {
        let (mut w, rx) = worker();
        run_for(&mut w, Duration::from_millis(100));
        let job = ["G21G90", "M3S12000", "G1X10F3000", "T2M6", "G1X20F3000", "M5"];
        w.handle_cmd(Cmd::StartJob(
            job.iter().map(|s| s.to_string()).collect::<Vec<_>>().into(),
        ));
        run_for(&mut w, Duration::from_millis(800));
        let evs: Vec<Ev> = rx.try_iter().collect();
        assert!(
            evs.iter()
                .any(|e| matches!(e, Ev::ToolChange { tool: Some(2), line: 4 }))
        );
        assert!(w.job.as_ref().unwrap().suspended);
        // Pendant la suspension, une commande manuelle passe (ex. palpage / jog).
        w.handle_cmd(Cmd::Send("$J=G91X1F3000".into()));
        run_for(&mut w, Duration::from_millis(300));
        assert!(w.user_q.is_empty());
        w.handle_cmd(Cmd::ResumeJob);
        run_for(&mut w, Duration::from_millis(5000));
        let evs: Vec<Ev> = rx.try_iter().collect();
        assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "usinage non terminé");
        let sent: Vec<String> = evs
            .iter()
            .filter_map(|e| match e {
                Ev::Console { text, out: true } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(sent.contains(&"M3S12000".to_string()), "broche non relancée : {sent:?}");
    }

    /// STOP pendant un mouvement : pause, puis reset une fois arrêté, sans alarme.
    #[test]
    fn stop_while_moving_has_no_alarm() {
        let (mut w, rx) = worker();
        run_for(&mut w, Duration::from_millis(100));
        w.handle_cmd(Cmd::StartJob(vec!["G1X200F600".to_string()].into()));
        run_for(&mut w, Duration::from_millis(600));
        w.handle_cmd(Cmd::Stop);
        run_for(&mut w, Duration::from_millis(1500));
        let evs: Vec<Ev> = rx.try_iter().collect();
        assert!(!evs.iter().any(|e| matches!(e, Ev::Alarm(_))), "alarme pendant l'arrêt");
        assert!(w.stopping.is_none());
    }

    /// Attend le premier événement de connexion ou de déconnexion ; `None` si le thread grbl est mort.
    fn next_link_event(rx: &Receiver<Ev>) -> Option<Ev> {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(2) {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(e @ (Ev::Connected(_) | Ev::Disconnected(_))) => return Some(e),
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
        None
    }

    /// Le bouton DÉCONNECTER (écran ou web), puis CONNECTER : le thread grbl doit survivre.
    #[test]
    fn reconnect_after_disconnect() {
        let (tx, rx) = spawn().unwrap();
        let _ = tx.send(Cmd::Connect(SIM_PORT.into()));
        assert!(matches!(next_link_event(&rx), Some(Ev::Connected(_))));
        let _ = tx.send(Cmd::Disconnect);
        assert!(matches!(next_link_event(&rx), Some(Ev::Disconnected(None))));
        let _ = tx.send(Cmd::Connect(SIM_PORT.into()));
        assert!(
            matches!(next_link_event(&rx), Some(Ev::Connected(_))),
            "thread grbl arrêté après la déconnexion"
        );
    }

    /// Connexion à un port absent alors qu'on est connecté : refus, puis le thread grbl doit survivre.
    #[test]
    fn reconnect_after_failed_connect() {
        let (tx, rx) = spawn().unwrap();
        let _ = tx.send(Cmd::Connect(SIM_PORT.into()));
        assert!(matches!(next_link_event(&rx), Some(Ev::Connected(_))));
        let _ = tx.send(Cmd::Connect("PORT_ABSENT".into()));
        assert!(matches!(next_link_event(&rx), Some(Ev::Disconnected(None))));
        assert!(matches!(next_link_event(&rx), Some(Ev::Disconnected(Some(_)))));
        // Le temps de recliquer : envoyée trop tôt, la commande serait lue avant `pump` et masquerait le bug.
        thread::sleep(Duration::from_millis(200));
        let _ = tx.send(Cmd::Connect(SIM_PORT.into()));
        assert!(
            matches!(next_link_event(&rx), Some(Ev::Connected(_))),
            "thread grbl arrêté après l'échec de connexion"
        );
    }

    /// $C validation: a job run in check mode must end (GRBL reports `Check`, never `Idle`).
    #[test]
    fn check_mode_job_finishes() {
        let (mut w, rx, _) = sim_worker(fast());
        w.handle_cmd(Cmd::Send("$C".into()));
        run_for(&mut w, Duration::from_millis(100));
        w.handle_cmd(Cmd::StartJob(fixtures::cleaned(&fixtures::drilling()).into()));
        let evs = run_job(&mut w, &rx, Duration::from_secs(5));
        assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
    }

    /// A board that resets when the port opens loses what was sent before its welcome message: `$$` must still
    /// be read (travel for the limits check, rates for the estimate).
    #[test]
    fn settings_are_read_from_a_board_that_resets_on_open() {
        let (tx, rx) = mpsc::channel();
        let mut w = Worker::new(tx);
        let opts = SimOptions {
            boot: Duration::from_millis(300),
            ..Default::default()
        };
        w.port = Some(Box::new(Sim::with(opts, None)));
        w.write_rt(b'\n');
        // What the screen sends on `Connected`.
        w.handle_cmd(Cmd::Send("$G".into()));
        w.handle_cmd(Cmd::Send("$$".into()));
        run_for(&mut w, Duration::from_millis(800));
        let got = rx
            .try_iter()
            .any(|e| matches!(e, Ev::Console { text, .. } if text.starts_with("$130=")));
        assert!(got, "$$ perdu pendant le démarrage de la carte");
    }

    /// After M6 the user probes (G0 retract, probe feed) before resuming: the program must go on with its own
    /// modal state. Here `Z-0.1` after the change is a G1 plunge at F100, not a rapid.
    #[test]
    fn tool_change_restores_the_program_modal_state() {
        let (mut w, rx, log) = sim_worker(fast());
        let job = ["G21G90", "G0Z2", "G1Z-0.1F100", "X5", "Z2", "T2M6", "Z-0.1", "X10"];
        w.handle_cmd(Cmd::StartJob(
            job.iter().map(|s| s.to_string()).collect::<Vec<_>>().into(),
        ));
        run_for(&mut w, Duration::from_millis(500));
        assert!(rx.try_iter().any(|e| matches!(e, Ev::ToolChange { .. })));
        for l in ["G21G91", "G38.2Z-10F20", "G90", "G10L20P0Z0", "G91", "G0Z4", "G90"] {
            w.handle_cmd(Cmd::Send(l.into()));
        }
        run_for(&mut w, Duration::from_millis(300));
        w.handle_cmd(Cmd::ResumeJob);
        let evs = run_job(&mut w, &rx, Duration::from_secs(5));
        assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
        let l = log.lock().unwrap();
        let after: Vec<&SimMove> = l.moves.iter().rev().take(2).collect();
        assert!(
            after.iter().all(|m| !m.rapid && m.feed == 100.0),
            "après le changement d'outil : {after:?}"
        );
    }

    /// An error after a resume names the program's line, not the index in the resume list.
    #[test]
    fn error_after_resume_names_the_program_line() {
        let (mut w, rx, _) = sim_worker(fast());
        // G1 before any F: error:22.
        let lines = ["G21G90", "G0Z2", "G0X1", "G1X5"].map(String::from).to_vec();
        w.handle_cmd(Cmd::StartJob(JobLines {
            lines,
            source: vec![ADDED, ADDED, 10, 11],
        }));
        let evs = run_job(&mut w, &rx, Duration::from_secs(5));
        let why = aborts(&evs);
        assert!(why.first().is_some_and(|m| m.contains("ligne 12 ")), "{why:?}");
    }

    /// A board that stops answering while the USB port stays open: the link is declared lost.
    #[test]
    fn silent_grbl_closes_the_link() {
        let (mut w, _rx, log) = sim_worker(fast());
        w.silence_limit = Duration::from_millis(300);
        // Watching starts with the first status report.
        run_for(&mut w, Duration::from_millis(300));
        assert!(w.watched);
        log.lock().unwrap().frozen = true;
        let t = Instant::now();
        let err = loop {
            if let Err(e) = w.pump() {
                break e;
            }
            assert!(t.elapsed() < Duration::from_secs(2), "GRBL muet non détecté");
        };
        assert!(err.to_string().contains("ne répond plus"), "{err}");
    }

    /// GRBL does not answer `?` while homing: a long homing cycle is not taken for a dead board, and its end is
    /// reported.
    #[test]
    fn homing_silence_is_not_a_lost_link() {
        let (mut w, rx, _) = sim_worker(SimOptions {
            speed: 10.0,
            ..Default::default()
        });
        w.silence_limit = Duration::from_millis(300);
        w.handle_cmd(Cmd::Send("$H".into()));
        let t = Instant::now();
        let mut homed = false;
        while t.elapsed() < Duration::from_secs(2) && !homed {
            w.pump().expect("liaison coupée pendant la prise d'origine");
            homed = rx.try_iter().any(|e| matches!(e, Ev::Homed { z_only: false }));
        }
        assert!(homed);
    }

    /// Machine Z of a warped PCB: a bowl along X and a slope along Y, below the stock top at the setup point.
    fn warped(x: f64, y: f64) -> f64 {
        STOCK_TOP - 0.2 + 0.0004 * (x - 120.0).powi(2) + 0.003 * (y - 100.0)
    }

    /// Probes the grid through the link and returns the `[PRB]` contacts, and the events.
    fn probe_grid(w: &mut Worker, rx: &Receiver<Ev>, points: &[[f64; 2]]) -> (Vec<[f64; 3]>, Vec<Ev>) {
        let p = crate::leveling::heightmap::ProbeParams::default();
        let prog = crate::leveling::heightmap::probe_program(points, &p, 0.0, true);
        w.handle_cmd(Cmd::StartJob(prog.into()));
        let evs = run_job(w, rx, Duration::from_secs(20));
        let contacts = evs
            .iter()
            .filter_map(|e| match e {
                Ev::Probe(p, true) => Some(*p),
                _ => None,
            })
            .collect();
        (contacts, evs)
    }

    /// The whole autoleveling on the simulator: the grid probed through the link gives the surface, and the
    /// leveled PCB program cuts 0.1 mm into the copper everywhere, though the board is 0.4 mm out of flat.
    #[test]
    fn autoleveled_pcb_cuts_at_constant_depth_on_a_warped_board() {
        use crate::leveling::heightmap::{Grid, Map, ProbeParams};
        let (mut w, rx, log) = sim_worker(SimOptions {
            speed: 1000.0,
            surface: Box::new(warped),
            ..Default::default()
        });
        let mut prog = vec![
            "G21G90".to_string(),
            "G0Z1".into(),
            "G0X2Y2".into(),
            "G1Z-0.1F100".into(),
        ];
        for i in 1..=28 {
            prog.push(format!("G1X{}Y2F300", 2 + i));
        }
        for i in 1..=18 {
            prog.push(format!("G1X30Y{}", 2 + i));
        }
        prog.extend(["G0Z5".to_string(), "G0X0Y0".into()]);
        let (lo, hi) = crate::job::gcode::cut_bounds(&prog).unwrap();
        let grid = Grid::over(lo, hi, 0.5, 5.0);
        let points: Vec<[f64; 2]> = grid.order().into_iter().map(|(i, j)| grid.point(i, j)).collect();
        let (contacts, evs) = probe_grid(&mut w, &rx, &points);
        assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
        let map = Map::from_probes(grid, &contacts, &ProbeParams::default(), [100.0, 100.0], 0).unwrap();
        let reference = warped(100.0 + grid.origin[0], 100.0 + grid.origin[1]);
        for (x, y) in [(2.0, 2.0), (16.0, 11.0), (30.0, 20.0)] {
            let want = warped(100.0 + x, 100.0 + y) - reference;
            assert!(
                (map.at(x, y) - want).abs() < 0.003,
                "({x}, {y}) : {} au lieu de {want}",
                map.at(x, y)
            );
        }
        assert!(map.spread() > 0.1, "the test board must be warped");

        let lv = crate::leveling::level::apply(&prog, &map, [0.0, 0.0, 5.0]).unwrap();
        log.lock().unwrap().moves.clear();
        w.handle_cmd(Cmd::StartJob(JobLines {
            lines: lv.lines,
            source: lv.source,
        }));
        let evs = run_job(&mut w, &rx, Duration::from_secs(20));
        assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
        let l = log.lock().unwrap();
        let cuts: Vec<&SimMove> = l.moves.iter().filter(|m| m.feed == 300.0).collect();
        assert_eq!(cuts.len(), 46);
        for m in cuts {
            let depth = m.target[2] - warped(m.target[0], m.target[1]);
            assert!((depth + 0.1).abs() < 0.005, "{m:?} : profondeur {depth:.4}");
        }
    }

    /// No contact on a point (ALARM:5): the probing stops there, and the contacts do not make a map.
    #[test]
    fn a_missed_contact_stops_the_grid_and_gives_no_map() {
        use crate::leveling::heightmap::{Grid, Map, ProbeParams};
        let (mut w, rx, _) = sim_worker(SimOptions {
            speed: 1000.0,
            surface: Box::new(|x, _| if x > 110.0 { STOCK_TOP - 5.0 } else { STOCK_TOP - 0.1 }),
            ..Default::default()
        });
        let grid = Grid::over([0.0, 0.0], [20.0, 10.0], 0.0, 5.0);
        let points: Vec<[f64; 2]> = grid.order().into_iter().map(|(i, j)| grid.point(i, j)).collect();
        let (contacts, evs) = probe_grid(&mut w, &rx, &points);
        assert!(evs.iter().any(|e| matches!(e, Ev::Alarm(5))), "{:?}", aborts(&evs));
        assert!(!aborts(&evs).is_empty());
        let err = Map::from_probes(grid, &contacts, &ProbeParams::default(), [100.0, 100.0], 0).unwrap_err();
        assert!(err.contains("incomplète"), "{err}");
    }

    /// A port whose answers the test writes by hand; it records what the link sends.
    #[derive(Clone, Default)]
    struct ScriptPort {
        sent: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        answers: std::sync::Arc<std::sync::Mutex<VecDeque<u8>>>,
    }

    impl Read for ScriptPort {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut a = self.answers.lock().unwrap();
            let n = a.len().min(buf.len());
            if n == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            for b in buf.iter_mut().take(n) {
                *b = a.pop_front().unwrap();
            }
            Ok(n)
        }
    }

    impl Write for ScriptPort {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.sent.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl ScriptPort {
        /// Lines received so far, real-time bytes left out.
        fn lines(&self) -> Vec<String> {
            let sent = self.sent.lock().unwrap();
            let text: String = sent
                .iter()
                .filter(|&&b| b != b'?' && b < 0x80)
                .map(|&b| b as char)
                .collect();
            text.split('\n').filter(|l| !l.is_empty()).map(str::to_string).collect()
        }

        fn answer(&self, s: &str) {
            self.answers.lock().unwrap().extend(s.bytes());
        }
    }

    fn script_worker() -> (Worker, Receiver<Ev>, ScriptPort) {
        let (tx, rx) = mpsc::channel();
        let mut w = Worker::new(tx);
        let port = ScriptPort::default();
        w.port = Some(Box::new(port.clone()));
        (w, rx, port)
    }

    /// GRBL's AVR drops serial bytes while it writes the EEPROM (G10 L2/L20, G28.1, G30.1, `$x=`): such a line goes
    /// alone into an empty buffer, and nothing follows it before its `ok`.
    #[test]
    fn eeprom_writes_are_sent_alone() {
        let (mut w, _rx, port) = script_worker();
        let job = ["G0X1", "G10L20P0Z0", "G0X2", "G0X3"].map(String::from).to_vec();
        w.handle_cmd(Cmd::StartJob(job.into()));
        w.pump().unwrap();
        assert_eq!(port.lines(), ["G0X1"], "G10 envoyé derrière une autre ligne");
        port.answer("ok\r\n");
        w.pump().unwrap();
        assert_eq!(
            port.lines(),
            ["G0X1", "G10L20P0Z0"],
            "ligne envoyée pendant l'écriture EEPROM"
        );
        port.answer("ok\r\n");
        w.pump().unwrap();
        assert_eq!(port.lines(), ["G0X1", "G10L20P0Z0", "G0X2", "G0X3"]);
    }

    /// After ALARM:1/2 GRBL answers nothing until a reset, and the motion is already killed: STOP resets at once
    /// instead of waiting for a status report that never comes.
    #[test]
    fn stop_after_an_alarm_resets_at_once() {
        let (mut w, _rx, port) = script_worker();
        port.answer("ALARM:1\r\n");
        w.pump().unwrap();
        w.handle_cmd(Cmd::Stop);
        assert!(
            port.sent.lock().unwrap().contains(&rt::RESET),
            "reset attendu sans rapport d'état"
        );
        assert!(w.stopping.is_none());
    }

    /// RESET right after PAUSE (the machine still braking, Hold:1) would raise ALARM:3: the reset waits for Hold:0.
    #[test]
    fn stop_while_braking_waits_for_the_hold_to_complete() {
        let (mut w, _rx, port) = script_worker();
        w.handle_cmd(Cmd::Stop);
        port.answer("<Hold:1|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
        w.pump().unwrap();
        assert!(
            !port.sent.lock().unwrap().contains(&rt::RESET),
            "reset pendant le freinage"
        );
        port.answer("<Hold:0|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
        w.pump().unwrap();
        assert!(port.sent.lock().unwrap().contains(&rt::RESET));
    }

    fn homing_events(rx: &Receiver<Ev>) -> Vec<bool> {
        rx.try_iter()
            .filter_map(|e| match e {
                Ev::Homing(h) => Some(h),
                _ => None,
            })
            .collect()
    }

    /// The link says when a `$H` is queued or running, and when it is over (done, refused or dropped).
    #[test]
    fn homing_in_progress_is_published() {
        let (mut w, rx, port) = script_worker();
        w.handle_cmd(Cmd::Send("$H".into()));
        assert_eq!(homing_events(&rx), [true]);
        w.pump().unwrap();
        port.answer("ok\r\n");
        w.pump().unwrap();
        assert_eq!(homing_events(&rx), [false]);
        // Refused by GRBL.
        w.handle_cmd(Cmd::Send("$HZ".into()));
        w.pump().unwrap();
        port.answer("error:5\r\n");
        w.pump().unwrap();
        assert_eq!(homing_events(&rx), [true, false]);
        // Dropped by the link during a stop: the screen must not stay locked.
        w.handle_cmd(Cmd::Stop);
        w.handle_cmd(Cmd::Send("$H".into()));
        assert_eq!(homing_events(&rx), [false]);
    }

    /// After ALARM:1/2 GRBL loops without answering `?` until a reset: that silence is not a lost link, else the
    /// RESET button disappears exactly when it is needed.
    #[test]
    fn limit_alarm_silence_is_not_a_lost_link() {
        let (mut w, _rx, port) = script_worker();
        w.silence_limit = Duration::from_millis(50);
        port.answer("<Idle|MPos:0.000,0.000,0.000|FS:0,0>\r\nALARM:1\r\n[MSG:Reset to continue]\r\n");
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(200) {
            w.pump().expect("liaison coupée après une alarme de fin de course");
        }
        // The reset brings GRBL back: watching starts again with its first status report.
        w.handle_cmd(Cmd::Stop);
        port.answer("\r\nGrbl 1.1h ['$' for help]\r\n<Alarm|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
        w.pump().unwrap();
        assert!(w.watched);
        let t = Instant::now();
        while w.pump().is_ok() {
            assert!(
                t.elapsed() < Duration::from_secs(1),
                "surveillance pas réactivée après le reset"
            );
        }
    }

    /// After ALARM:1/2 no status report comes until the reset, so the last one (Run, Jog) would stay the
    /// machine state: the screen shows it moving and refuses RESET and unlock exactly when they are needed.
    #[test]
    fn limit_alarm_is_published_as_the_alarm_state() {
        let (mut w, rx, port) = script_worker();
        port.answer("<Run|MPos:5.000,0.000,0.000|FS:1000,12000>\r\n");
        w.pump().unwrap();
        port.answer("ALARM:1\r\n[MSG:Reset to continue]\r\n");
        w.pump().unwrap();
        let last = rx
            .try_iter()
            .filter_map(|e| match e {
                Ev::Status(st) => Some((st.state, st.feed, st.spindle)),
                _ => None,
            })
            .last();
        // The alarm's reset (`mc_reset`) also stops the spindle.
        assert_eq!(last, Some(("Alarm".into(), Some(0.0), Some(0.0))));
    }

    /// A failed probe (ALARM:5): the rest of the probe sequence is dropped, not sent to be refused with error:9,
    /// and the alarm stays the message shown.
    #[test]
    fn lines_queued_behind_an_alarm_are_dropped() {
        let (mut w, rx, port) = script_worker();
        for l in ["G38.2Z-10F20", "G10L20P0Z0", "G0Z5"] {
            w.handle_cmd(Cmd::Send(l.into()));
        }
        w.pump().unwrap();
        port.answer("ALARM:5\r\nok\r\n");
        w.pump().unwrap();
        w.pump().unwrap();
        assert_eq!(port.lines(), ["G38.2Z-10F20"]);
        assert!(!rx.try_iter().any(|e| matches!(e, Ev::Error(_))));
    }

    /// Lines already in GRBL's buffer when the alarm comes all get error:9: the screen keeps the alarm (and the
    /// aborted job's reason) instead of « Erreur 9 ».
    #[test]
    fn error_9_after_an_alarm_is_not_reported() {
        let (mut w, rx, port) = script_worker();
        let job = ["G0X1", "G0X2", "G0X3"].map(String::from).to_vec();
        w.handle_cmd(Cmd::StartJob(job.into()));
        w.pump().unwrap();
        port.answer("ALARM:5\r\nerror:9\r\nerror:9\r\nerror:9\r\n");
        w.pump().unwrap();
        let evs: Vec<Ev> = rx.try_iter().collect();
        assert!(!evs.iter().any(|e| matches!(e, Ev::Error(_))), "{:?}", aborts(&evs));
        let alarm = evs.iter().position(|e| matches!(e, Ev::Alarm(5)));
        let aborted = evs.iter().position(|e| matches!(e, Ev::JobAborted(_)));
        assert!(alarm < aborted, "l'abandon doit être le dernier message affiché");
    }

    /// The link hands over what GRBL said already parsed, so the screen never reads console text again.
    #[test]
    fn grbl_answers_come_as_typed_events() {
        let (mut w, rx, port) = script_worker();
        port.answer("$130=400.000\r\n[PRB:1.000,2.000,-3.000:1]\r\n[GC:G0 G55 M3]\r\nGrbl 1.1h ['$' for help]\r\n");
        w.pump().unwrap();
        let evs: Vec<Ev> = rx.try_iter().collect();
        assert!(evs.iter().any(|e| matches!(e, Ev::Setting(130, v) if v == "400.000")));
        assert!(
            evs.iter()
                .any(|e| matches!(e, Ev::Probe(p, true) if *p == [1.0, 2.0, -3.0]))
        );
        assert!(
            evs.iter()
                .any(|e| matches!(e, Ev::Modal(m) if m.contains(&"G55".to_string())))
        );
        assert!(evs.iter().any(|e| matches!(e, Ev::Welcome)));
        // The console still shows every line as GRBL wrote it.
        let console: Vec<&str> = evs
            .iter()
            .filter_map(|e| match e {
                Ev::Console { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            console.contains(&"$130=400.000") && console.contains(&"[GC:G0 G55 M3]"),
            "{console:?}"
        );
        assert!(console.contains(&"[PRB:1.000,2.000,-3.000:1]"), "{console:?}");
    }

    /// GRBL answers `ok` to the empty resync line sent on connect: that `ok` must not be taken for the answer to
    /// `$G`, else every later answer is one line early (a `$H` reported done while homing).
    #[test]
    fn resync_line_answer_is_counted() {
        let (tx, _rx) = mpsc::channel();
        let mut w = Worker::new(tx);
        let port = ScriptPort::default();
        w.attach(Box::new(port.clone()), "test");
        w.pump().unwrap();
        assert_eq!(port.lines(), ["$G", "$$"]);
        port.answer("ok\r\n");
        w.pump().unwrap();
        assert_eq!(
            w.user_sent.front().map(String::as_str),
            Some("$G"),
            "ok de la ligne vide pris pour $G"
        );
    }

    /// The board reboots on its own (brown-out, USB) while a macro still has lines queued: they were meant for the
    /// state before the reboot and are not sent to the fresh board.
    #[test]
    fn queued_manual_lines_are_dropped_on_a_reboot() {
        let (mut w, _rx, port) = script_worker();
        // 58 + 59 bytes fill the 127-byte buffer: the third line waits.
        let (a, b) = (
            format!("G1X1.{}F100", "0".repeat(48)),
            format!("G0Y2.{}", "0".repeat(53)),
        );
        let c = format!("G91G0Z5.{}", "0".repeat(20));
        for l in [&a, &b, &c] {
            w.handle_cmd(Cmd::Send(l.clone()));
        }
        w.pump().unwrap();
        assert_eq!(
            port.lines(),
            [a.clone(), b.clone()],
            "la troisième ligne doit attendre de la place"
        );
        port.answer("\r\nGrbl 1.1h ['$' for help]\r\n");
        w.pump().unwrap();
        assert!(
            !port.lines().contains(&c),
            "ligne de la macro envoyée après le redémarrage"
        );
        assert!(port.lines().contains(&"$G".to_string()), "état modal pas relu");
    }

    #[test]
    fn eeprom_writers_are_recognized() {
        for l in [
            "G10L20P0Z0",
            "G10 L2 P1 X0",
            "G28.1",
            "G30.1",
            "$110=3000",
            "$N0=G54",
            "$I=x",
            "$RST=$",
            "g10l20p0z0",
        ] {
            assert!(writes_eeprom(l), "{l}");
        }
        for l in [
            "G0X1",
            "$J=G91X1F100",
            "$H",
            "$$",
            "$G",
            "G28",
            "G10L1P1Z5",
            "G38.2Z-10F20",
        ] {
            assert!(!writes_eeprom(l), "{l}");
        }
    }
}
