//! Liaison avec le contrôleur GRBL dans un thread dédié.
//!
//! Envoi du G-code par « comptage de caractères » : on garde au plus
//! `RX_BUFFER` octets non acquittés dans le buffer série de GRBL.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::grbl::{self, Line, Status};
use crate::sim::Sim;

/// Taille du buffer de réception de GRBL (128) moins une marge.
const RX_BUFFER: usize = 127;
const POLL_EVERY: Duration = Duration::from_millis(200);
pub const BAUD: u32 = 115_200;
pub const SIM_PORT: &str = "Simulateur";

#[allow(dead_code)]
pub mod rt {
    pub const STATUS: u8 = b'?';
    pub const HOLD: u8 = b'!';
    pub const RESUME: u8 = b'~';
    pub const RESET: u8 = 0x18;
    pub const JOG_CANCEL: u8 = 0x85;
    pub const FEED_100: u8 = 0x90;
    pub const FEED_PLUS_10: u8 = 0x91;
    pub const FEED_MINUS_10: u8 = 0x92;
    pub const SPINDLE_100: u8 = 0x99;
    pub const SPINDLE_PLUS_10: u8 = 0x9A;
    pub const SPINDLE_MINUS_10: u8 = 0x9B;
}

pub enum Cmd {
    Connect(String),
    Disconnect,
    /// Ligne envoyée telle quelle (MDI, $H, $J=…)
    Send(String),
    /// Octet temps réel (non compté dans le buffer)
    Realtime(u8),
    StartJob(Vec<String>),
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
    },
    /// Usinage suspendu sur un M6 : (numéro d'outil, numéro de ligne)
    ToolChange {
        tool: Option<u32>,
        line: usize,
    },
    JobResumed,
    JobDone,
    JobAborted(String),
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
    next: usize,
    acked: usize,
    /// Toutes les lignes sont acquittées ; GRBL termine les mouvements de sa file.
    draining: bool,
    /// Ligne M6 atteinte : on attend l'arrêt complet avant de suspendre.
    tool_wait: bool,
    /// Suspendu pour changement d'outil : commandes manuelles autorisées.
    suspended: bool,
    /// Dernier état broche programmé (M3/M4 + S), pour la relancer à la reprise.
    spindle: Option<(u8, f64)>,
    last_s: f64,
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

fn track_spindle(job: &mut Job, line: &str) {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let mut j = i + 1;
        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.' || b[j] == b'-') {
            j += 1;
        }
        let v: f64 = line[i + 1..j].parse().unwrap_or(-1.0);
        match (c, v as i32) {
            (b'S', _) if v >= 0.0 => {
                job.last_s = v;
                if let Some((_, s)) = job.spindle.as_mut() {
                    *s = v;
                }
            }
            (b'M', 3) | (b'M', 4) => job.spindle = Some((v as u8, job.last_s)),
            (b'M', 5) | (b'M', 2) | (b'M', 30) => job.spindle = None,
            _ => {}
        }
        i = j;
    }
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
}

pub fn spawn() -> (Sender<Cmd>, Receiver<Ev>) {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    thread::Builder::new()
        .name("grbl".into())
        .spawn(move || Worker::new(ev_tx).run(cmd_rx))
        .expect("thread grbl");
    (cmd_tx, ev_rx)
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
            }
            Cmd::ResumeJob => {
                if let Some(j) = self.job.as_mut().filter(|j| j.suspended) {
                    j.suspended = false;
                    // La broche a été coupée pour le changement : on la relance.
                    if let Some((m, s)) = j.spindle {
                        self.user_q.push_back(format!("M{m}S{s}"));
                        self.user_q.push_back("G4P3".into());
                    }
                    self.emit(Ev::JobResumed);
                }
            }
            Cmd::Realtime(b) => self.write_rt(b),
            Cmd::StartJob(lines) => {
                if self.job.is_none() && !lines.is_empty() {
                    let n = lines.len();
                    self.job = Some(Job {
                        lines,
                        next: 0,
                        acked: 0,
                        draining: false,
                        tool_wait: false,
                        suspended: false,
                        spindle: None,
                        last_s: 0.0,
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
            Ok(p) => {
                self.port = Some(p);
                self.reset_state();
                self.emit(Ev::Connected(name.to_string()));
                // Ligne vide pour resynchroniser, puis premier état.
                self.write_rt(b'\n');
                self.write_rt(rt::STATUS);
            }
            Err(e) => self.emit(Ev::Disconnected(Some(e))),
        }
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
        let safe =
            state == "Hold:0" || state.starts_with("Alarm") || (state == "Idle" && self.pending.is_empty() && settled);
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
                track_spindle(j, &line);
                (line, Origin::Job, j.next)
            } else {
                return Ok(());
            };
            let len = line.len() + 1;
            // Une ligne trop longue passe seule quand le buffer est vide.
            if self.inflight + len > RX_BUFFER && self.inflight > 0 {
                return Ok(());
            }
            let Some(p) = self.port.as_mut() else {
                return Ok(());
            };
            p.write_all(line.as_bytes())?;
            p.write_all(b"\n")?;
            p.flush()?;
            self.inflight += len;
            self.pending.push_back((len, origin, idx));
            match origin {
                Origin::User => {
                    self.user_q.pop_front();
                    self.emit(Ev::Console { text: line, out: true });
                }
                Origin::Job => self.job.as_mut().unwrap().next += 1,
            }
        }
    }

    fn ack(&mut self, err: Option<u32>) {
        let Some((len, origin, idx)) = self.pending.pop_front() else {
            return;
        };
        self.inflight = self.inflight.saturating_sub(len);
        if origin != Origin::Job {
            return;
        }
        let Some(job) = self.job.as_mut() else { return };
        job.acked += 1;
        if let Some(code) = err {
            let line = job.lines.get(idx).cloned().unwrap_or_default();
            let msg = format!("ligne {} « {} » : {}", idx + 1, line, grbl::error_text(code));
            // Par sécurité, on arrête tout sur une erreur pendant l'usinage.
            self.job = None;
            self.emit(Ev::JobAborted(msg));
            self.stop();
            return;
        }
        let (acked, total) = (job.acked, job.lines.len());
        // « ok » signifie « entré dans la file de mouvements », pas « exécuté » :
        // la fin réelle est détectée quand la machine repasse au repos.
        if acked >= total {
            job.draining = true;
        }
        self.emit(Ev::JobProgress { acked, total });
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
                self.ack(Some(n));
                self.emit(Ev::Error(n));
                self.emit(Ev::Console {
                    text: grbl::error_text(n),
                    out: false,
                });
            }
            Line::Alarm(n) => {
                if self.job.take().is_some() {
                    self.emit(Ev::JobAborted(grbl::alarm_text(n)));
                }
                self.emit(Ev::Alarm(n));
                self.emit(Ev::Console {
                    text: grbl::alarm_text(n),
                    out: false,
                });
            }
            Line::Status(st) => {
                self.stop_progress(&st.state);
                let idle = st.state == "Idle" && self.pending.is_empty();
                if idle && self.job.as_ref().is_some_and(|j| j.tool_wait) {
                    let j = self.job.as_mut().unwrap();
                    j.tool_wait = false;
                    j.suspended = true;
                    let line = j.next;
                    // La ligne M6 (sans M6) sera envoyée à la reprise ; on lit son T.
                    let tool = strip_m6(&format!("{}M6", j.lines[line])).and_then(|(_, t)| t);
                    self.user_q.push_back("M5".into());
                    self.emit(Ev::ToolChange { tool, line: line + 1 });
                }
                if self.job.as_ref().is_some_and(|j| j.draining) && idle {
                    self.job = None;
                    self.emit(Ev::JobDone);
                }
                self.emit(Ev::Status(st));
            }
            Line::Welcome(w) => {
                // GRBL vient de redémarrer : tout ce qui était en vol est perdu.
                if self.job.take().is_some() {
                    self.emit(Ev::JobAborted("le contrôleur a redémarré".into()));
                }
                self.pending.clear();
                self.inflight = 0;
                self.stopping = None;
                self.emit(Ev::Console { text: w, out: false });
            }
            Line::Msg(m) => self.emit(Ev::Console {
                text: format!("[MSG:{m}]"),
                out: false,
            }),
            Line::Feedback(t) | Line::Other(t) => self.emit(Ev::Console { text: t, out: false }),
            Line::Setting(n, v) => self.emit(Ev::Console {
                text: format!("${n}={v}"),
                out: false,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;
    use crate::sim::{SimLogRef, SimOptions};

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
            w.handle_cmd(Cmd::StartJob(lines.clone()));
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
        let job = ["G21G90", "G0X1", "G0X-5", "G1X100F3000", "G1Y100", "G1X0"];
        w.handle_cmd(Cmd::StartJob(job.iter().map(|s| s.to_string()).collect()));
        run_for(&mut w, Duration::from_millis(3000));
        let evs: Vec<Ev> = rx.try_iter().collect();
        assert!(
            evs.iter()
                .any(|e| matches!(e, Ev::JobAborted(m) if m.contains("Erreur 15")))
        );
        assert!(!evs.iter().any(|e| matches!(e, Ev::Alarm(_))), "alarme pendant l'arrêt");
        assert!(w.stopping.is_none(), "le reset final n'a pas été envoyé");
    }

    /// La fin d'usinage n'est annoncée qu'une fois les mouvements terminés.
    #[test]
    fn job_done_only_when_motion_finished() {
        let (mut w, rx) = worker();
        run_for(&mut w, Duration::from_millis(100));
        w.handle_cmd(Cmd::StartJob(vec!["G1X20F1200".into()])); // 1 s de mouvement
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
        w.handle_cmd(Cmd::StartJob(job.iter().map(|s| s.to_string()).collect()));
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
        w.handle_cmd(Cmd::StartJob(vec!["G1X-200F600".into()]));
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
        let (tx, rx) = spawn();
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
        let (tx, rx) = spawn();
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
}
