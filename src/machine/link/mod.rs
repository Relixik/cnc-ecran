//! Liaison avec le contrôleur GRBL dans un thread dédié.
//!
//! Envoi du G-code par « comptage de caractères » : on garde au plus
//! `RX_BUFFER` octets non acquittés dans le buffer série de GRBL.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::job::gcode::{self, Modal, code, raw_words, words};
use crate::job::program::file_line;
use crate::machine::grbl::{self, Line, Status};
use crate::machine::sim::Sim;

/// Taille du buffer de réception de GRBL (128) moins une marge.
const RX_BUFFER: usize = 127;
const POLL_EVERY: Duration = Duration::from_millis(200);
/// Sans aucune réponse de GRBL pendant ce temps, la liaison est déclarée perdue.
const SILENCE_LIMIT: Duration = Duration::from_secs(3);
const RESET_RETRY: Duration = Duration::from_secs(1);
/// Réglages sans lesquels le contrôle de course est impossible : prise d'origine et course.
const REQUIRED_SETTINGS: [u32; 4] = [22, 130, 131, 132];
/// Délai entre deux relectures au repos, pour une carte qui n'envoie jamais un de ces réglages.
const CONFIG_RETRY: Duration = Duration::from_secs(5);
/// Sans un octet de la carte après l'ouverture du port, elle est remise à zéro.
const CONNECT_SILENCE: Duration = Duration::from_millis(1500);
/// Sans rapport d'état ni message d'accueil depuis l'ouverture du port (reset compris), la connexion est abandonnée.
const CONNECT_LIMIT: Duration = Duration::from_millis(6500);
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
    /// Usinage refusé avant son départ : rien n'a été envoyé.
    JobRefused(String),
    /// Ligne manuelle ou REPRISE non envoyée, ou suite manuelle annulée après un refus de GRBL.
    LineRefused(String),
    /// Prise d'origine réussie : tous les axes, ou Z seul (`$HZ`).
    Homed {
        z_only: bool,
    },
    /// Un `$H` est en file ou en cours. Aussi envoyé après chaque ligne manuelle reçue, pour corriger l'écran
    /// quand la ligne a été écartée.
    Homing(bool),
    /// Un `$J=` attend son envoi ou sa réponse (derrière un `G4`, un `$$`…) : GRBL l'ajoutera aux jogs en cours,
    /// même si le dernier rapport dit Idle.
    JogQueued(bool),
    /// Une ligne G-code manuelle (console, macro, palpage, aller à) attend son envoi ou sa réponse : derrière un
    /// `G4`, GRBL dit Idle alors qu'elle va bouger. Les lectures (`$G`, `$$`…) ne comptent pas.
    ManualQueued(bool),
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
    /// Avertissement à afficher (ligne de démarrage `$N` qui déplace la machine).
    Notice(String),
}

/// Lignes d'un usinage, et pour chacune la ligne du programme d'origine (index à partir de 0) dont elle vient :
/// `ADDED` pour une ligne ajoutée (préambule de reprise). L'autonivelage découpe une ligne en plusieurs.
pub struct JobLines {
    pub lines: Vec<String>,
    pub source: Vec<u32>,
    /// Ligne du fichier (à partir de 1) de chaque ligne du programme, pour les messages ; vide : même numérotation.
    pub file_lines: Vec<u32>,
}

pub const ADDED: u32 = u32::MAX;

impl From<Vec<String>> for JobLines {
    fn from(lines: Vec<String>) -> Self {
        let source = (0..lines.len() as u32).collect();
        JobLines {
            lines,
            source,
            file_lines: Vec::new(),
        }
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
    file_lines: Vec<u32>,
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
    /// Ligne du fichier (à partir de 1) de la ligne `idx` envoyée ; `None` dans le préambule d'une reprise.
    fn program_line(&self, idx: usize) -> Option<usize> {
        self.source
            .get(idx)
            .filter(|&&s| s != ADDED)
            .map(|&s| file_line(&self.file_lines, s as usize))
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
pub(crate) fn writes_eeprom(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    if up.starts_with('$') {
        return up.contains('=') && !up.starts_with("$J=");
    }
    let w = words(&up);
    let g = |n: i32| w.iter().any(|&(c, v)| c == b'G' && code(v) == n);
    let l = |n: i32| w.iter().any(|&(c, v)| c == b'L' && code(v) == n * 10);
    (g(100) && (l(2) || l(20))) || g(281) || g(301)
}

/// `$n=v`, `$Nn=ligne` ou `$RST=` : réglages GRBL changés.
fn writes_setting(line: &str) -> bool {
    let up = line.trim().to_ascii_uppercase();
    up.starts_with("$RST=")
        || up
            .strip_prefix('$')
            .is_some_and(|r| r.trim_start_matches('N').starts_with(|c: char| c.is_ascii_digit()) && r.contains('='))
}

/// Ligne de démarrage qui déplace la machine (des axes hors réglage de décalage G10, G92, G43.1, ou G28/G30) ou
/// démarre la broche (M3/M4).
fn startup_moves(line: &str) -> bool {
    let w = words(&line.to_ascii_uppercase());
    let g = |n: i32| w.iter().any(|&(c, v)| c == b'G' && code(v) == n);
    let axes = w.iter().any(|&(c, _)| matches!(c, b'X' | b'Y' | b'Z'));
    let spindle = w.iter().any(|&(c, v)| c == b'M' && matches!(code(v), 30 | 40));
    g(280) || g(300) || spindle || (axes && !g(100) && !g(920) && !g(431))
}

fn is_jog(line: &str) -> bool {
    line.trim().to_ascii_uppercase().starts_with("$J=")
}

/// Relecture d'état demandée par la liaison (`$G`, `$$`, `$I`, `$#`, `$N`) : sans effet sur la machine.
fn is_report_query(line: &str) -> bool {
    matches!(line, "$G" | "$$" | "$I" | "$#" | "$N")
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
    /// `REQUIRED_SETTINGS` pas encore reçus avec une valeur lisible depuis l'ouverture du port ou la dernière écriture.
    config_missing: Vec<u32>,
    /// Dernière relecture demandée au repos.
    config_retry: Option<Instant>,
    /// Texte des lignes manuelles en attente de réponse, dans l'ordre de `pending`.
    user_sent: VecDeque<String>,
    /// Dernier octet reçu de GRBL, et surveillance active (après le premier rapport d'état).
    last_rx: Instant,
    watched: bool,
    silence_limit: Duration,
    /// Une ligne qui écrit l'EEPROM attend son « ok » : rien d'autre ne part avant.
    eeprom_wait: bool,
    /// Dernière valeur de `Ev::Homing` envoyée.
    homing_shown: bool,
    /// Dernière valeur de `Ev::JogQueued` envoyée.
    jog_shown: bool,
    /// Dernière valeur de `Ev::ManualQueued` envoyée.
    manual_shown: bool,
    /// ALARM:1/2 : GRBL boucle sans répondre jusqu'au reset (`protocol.c`), son silence n'est pas une panne.
    limit_lock: bool,
    /// Réponses encore attendues pour les lignes en vol lors de la dernière alarme.
    stale: usize,
    /// ALARM:4/5 : GRBL garde G38.x et le G91 de la séquence abandonnée (`gcode.c`) ; le `$X` ou `$H` suivant (qui
    /// lèvent l'alarme sans toucher à l'état modal) remet G90 G80.
    probe_modal: bool,
    /// Dernier rapport d'état : republié en « Alarm » sur une alarme, faute de rapport après ALARM:1/2.
    last_status: Option<Status>,
    /// Un reset est parti : GRBL vide son tampon au début du reset puis exécute ce qui suit, alors qu'on oublie
    /// tout sur son message d'accueil. Aucune ligne ne part avant lui.
    welcome_wait: bool,
    reset_at: Option<Instant>,
    /// Octets en vol permis : `RX_BUFFER`, ou moins si la carte annonce un tampon plus petit (`$I`).
    rx_limit: usize,
    /// 0x85 reçu pendant qu'un `$J=` attendait sa réponse : GRBL l'ignore hors de l'état Jog, il est renvoyé
    /// une fois le jog planifié.
    jog_cancel_due: bool,
    /// Rapports au repos reçus de suite, sans ligne en vol ni envoyée entre eux. GRBL répond à `?` entre le `ok`
    /// d'un mouvement et le départ de son cycle (`protocol.c`) : un seul « Idle » ne prouve pas l'arrêt.
    idle_reports: u32,
    /// Connexion ou déconnexion demandée pendant un arrêt : faite une fois le reset parti, sinon la carte garderait
    /// en Hold les lignes de l'usinage abandonné.
    after_stop: Option<Cmd>,
    /// Ouverture du port, et premier rapport d'état ou message d'accueil reçu depuis : des octets illisibles (mauvaise
    /// vitesse) ne prouvent pas qu'une carte GRBL écoute.
    opened: Instant,
    heard: bool,
    connect_limit: Duration,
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
            config_missing: REQUIRED_SETTINGS.to_vec(),
            config_retry: None,
            user_sent: VecDeque::new(),
            last_rx: Instant::now(),
            watched: false,
            silence_limit: SILENCE_LIMIT,
            eeprom_wait: false,
            homing_shown: false,
            jog_shown: false,
            manual_shown: false,
            limit_lock: false,
            stale: 0,
            probe_modal: false,
            last_status: None,
            welcome_wait: false,
            reset_at: None,
            rx_limit: RX_BUFFER,
            jog_cancel_due: false,
            idle_reports: 0,
            after_stop: None,
            opened: Instant::now(),
            heard: false,
            connect_limit: CONNECT_LIMIT,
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

    fn publish_jog(&mut self) {
        let j = self.user_q.iter().chain(&self.user_sent).any(|l| is_jog(l));
        if j != self.jog_shown {
            self.jog_shown = j;
            self.emit(Ev::JogQueued(j));
        }
        let m = self
            .user_q
            .iter()
            .chain(&self.user_sent)
            .any(|l| !l.trim_start().starts_with('$'));
        if m != self.manual_shown {
            self.manual_shown = m;
            self.emit(Ev::ManualQueued(m));
        }
    }

    fn config_seen(&self) -> bool {
        self.config_missing.is_empty()
    }

    fn forget_config(&mut self) {
        self.config_missing = REQUIRED_SETTINGS.to_vec();
        self.config_retry = None;
    }

    /// Réglages incomplets, sans `$$` en cours, et dernière relecture assez ancienne.
    fn config_due(&self) -> bool {
        !self.config_seen()
            && !self.user_q.iter().chain(&self.user_sent).any(|l| l == "$$")
            && self.config_retry.is_none_or(|t| t.elapsed() > CONFIG_RETRY)
    }

    /// Relit l'état modal, et les réglages tant qu'ils n'ont pas été reçus : une carte qui redémarre perd ce
    /// qu'on lui a envoyé avant son message d'accueil.
    fn request_config(&mut self) {
        let wanted: &[&str] = if self.config_seen() {
            &["$G"]
        } else {
            &["$G", "$$", "$I", "$N"]
        };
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
            c @ (Cmd::Connect(_) | Cmd::Disconnect) if self.stopping.is_some() => self.after_stop = Some(c),
            Cmd::Connect(name) => self.open(&name),
            Cmd::Disconnect => self.close(None),
            _ if self.port.is_none() => {}
            Cmd::Send(line) => {
                let manual = self.job.as_ref().is_none_or(|j| j.suspended);
                if !manual {
                    self.emit(Ev::LineRefused(format!("« {line} » non envoyée : usinage en cours")));
                } else if self.restarting() {
                    self.emit(Ev::LineRefused(format!(
                        "« {line} » non envoyée : {}, réessayer dans un instant",
                        self.busy_reason()
                    )));
                } else {
                    // Nettoyée comme GRBL le fait (espaces, commentaires, majuscules) : un long commentaire
                    // déborderait son tampon de réception quand il ne lit pas (Hold). Un commentaire seul n'envoie rien.
                    match grbl::clean_line(&line) {
                        Err(e) => self.emit(Ev::LineRefused(format!("« {line} » non envoyée : {e}"))),
                        Ok(clean) => {
                            let unlock = clean.as_deref().is_some_and(|l| l == "$X" || l.starts_with("$H"));
                            self.user_q.extend(clean);
                            if unlock && std::mem::take(&mut self.probe_modal) {
                                // `$G` relu après : celui de l'alarme a montré le G91 que G90G80 efface.
                                self.user_q.extend(["G90G80".into(), "$G".into()]);
                            }
                        }
                    }
                }
                self.publish_homing(true);
            }
            Cmd::ResumeJob { raise } => {
                if let Some(j) = self.job.as_mut().filter(|j| j.suspended) {
                    j.suspended = false;
                    self.user_q.push_back(raise);
                    // Le palpage ou une commande manuelle a pu changer l'état modal (G0, F, G91…) : on remet
                    // celui du programme, puis la broche coupée pour le changement. La machine a été déplacée
                    // pendant le changement : retour au X/Y du M6, en haut, avant la suite.
                    let before = &j.lines[..j.next];
                    let modal = Modal::after(before);
                    self.user_q
                        .extend(gcode::xy_return_line(&modal, gcode::xy_after(before)));
                    let next = j.lines.get(j.next).map_or("", |l| l.as_str());
                    self.user_q.push_back(modal.restore_line(next));
                    self.user_q.extend(modal.spindle_lines());
                    self.emit(Ev::JobResumed);
                }
            }
            Cmd::Realtime(b) => {
                // 0x85 part tout de suite : un `$J=` encore en file partirait après lui, et GRBL l'exécuterait.
                if b == rt::JOG_CANCEL {
                    self.user_q.retain(|l| !is_jog(l));
                    self.jog_cancel_due = self.user_sent.iter().any(|l| is_jog(l));
                }
                self.write_rt(b)
            }
            Cmd::StartJob(_) if self.restarting() => {
                self.emit(Ev::JobRefused(format!(
                    "{} : relancer dans un instant",
                    self.busy_reason()
                )));
            }
            Cmd::StartJob(_) if self.job.is_some() => {
                self.emit(Ev::JobRefused("un usinage est déjà en cours".into()));
            }
            Cmd::StartJob(JobLines {
                lines,
                source,
                file_lines,
            }) => {
                if lines.is_empty() || source.len() != lines.len() {
                    self.emit(Ev::JobRefused("programme vide".into()));
                } else {
                    let n = lines.len();
                    self.job = Some(Job {
                        lines,
                        source,
                        file_lines,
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
            // Pendant un arrêt, `~` relancerait l'usinage abandonné ; avant le message d'accueil, des lignes laissées
            // par la connexion précédente.
            Cmd::Resume if self.restarting() => {
                self.emit(Ev::LineRefused(format!("Reprise ignorée : {}", self.busy_reason())));
            }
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
        // La carte a pu redémarrer à l'ouverture du port, ou garder ce que la connexion précédente lui a laissé :
        // une ligne à moitié reçue, que notre premier saut de ligne terminerait, ou des lignes en Hold. Aucune ligne
        // avant un message d'accueil ; une carte trouvée au repos est remise à zéro (`reset_if_stale`).
        self.welcome_wait = true;
        self.last_rx = Instant::now();
        self.opened = Instant::now();
        // La pause de `close` s'est perdue si le port est mort : une carte qui n'a pas redémarré finirait sa file
        // (ou un jog) sans surveillance. Sans effet en Alarm, en mode test et pendant `$H` ; au repos, Hold:0.
        self.write_rt(rt::HOLD);
        self.write_rt(rt::STATUS);
        self.request_config();
    }

    /// Message d'accueil attendu et carte au repos : un reset vide ce qu'elle garde sans lever d'alarme (un reset
    /// en mouvement fait perdre la position). Renvoyé si l'accueil s'est perdu.
    fn reset_if_stale(&mut self, state: &str) {
        let due = self.reset_at.is_none_or(|t| t.elapsed() > RESET_RETRY);
        if self.welcome_wait && self.stopping.is_none() && at_rest(state) && due {
            self.reset();
        }
    }

    fn close(&mut self, why: Option<String>) {
        // Liaison perdue en plein usinage : une carte qui ne redémarre pas à l'ouverture du port finirait son
        // tampon sans surveillance. Hors usinage, une pause laisserait GRBL en « Hold ».
        if why.is_some() && self.job.is_some() {
            self.write_rt(rt::HOLD);
        }
        // Port fermé, le relâchement d'un jog continu n'irait plus nulle part. Sans effet hors de l'état Jog.
        self.write_rt(rt::JOG_CANCEL);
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
        self.forget_config();
        self.user_sent.clear();
        self.watched = false;
        self.eeprom_wait = false;
        // L'écran remet ses indicateurs à zéro sur `Ev::Disconnected`.
        self.homing_shown = false;
        self.jog_shown = false;
        self.manual_shown = false;
        self.limit_lock = false;
        self.stale = 0;
        self.probe_modal = false;
        self.last_status = None;
        self.welcome_wait = false;
        self.reset_at = None;
        self.rx_limit = RX_BUFFER;
        self.jog_cancel_due = false;
        self.after_stop = None;
        self.heard = false;
    }

    /// Fin d'un arrêt : le reset part, puis la connexion ou déconnexion demandée entre-temps.
    fn stop_done(&mut self) {
        self.stopping = None;
        self.reset();
        if let Some(c) = self.after_stop.take() {
            self.handle_cmd(c);
        }
    }

    fn busy_reason(&self) -> &'static str {
        if self.stopping.is_some() {
            "arrêt de la machine en cours"
        } else {
            "GRBL redémarre"
        }
    }

    /// Arrêt ou reset en cours : rien ne part tant que GRBL n'a pas redémarré.
    fn restarting(&self) -> bool {
        self.stopping.is_some() || self.welcome_wait
    }

    fn reset(&mut self) {
        self.write_rt(rt::RESET);
        self.await_reboot();
    }

    /// Un reset est en cours (le nôtre, ou celui que GRBL fait après `$C`, `$RST=` ou une prise d'origine ratée).
    fn await_reboot(&mut self) {
        self.welcome_wait = true;
        self.reset_at = Some(Instant::now());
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
        // Pendant `$H`, GRBL ignore `!` et `?` ; la position n'est pas encore connue, le reset ne perd rien. Après
        // ALARM:1/2, il ne répond plus et les moteurs sont coupés. Toute autre alarme passe par la pause : un `$X`
        // suivi d'un mouvement a pu la lever depuis le dernier rapport.
        let homing = self.homing();
        self.publish_homing(false);
        if self.limit_lock || homing {
            self.reset();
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
        // Un rapport parti avant notre `!` dit l'état d'avant (une reprise a pu suivre) : seul un plus récent compte.
        let fresh = t.elapsed() >= Duration::from_millis(150);
        // En Idle, une ligne encore sans réponse peut démarrer un mouvement.
        let safe = fresh && at_rest(state) && (state != "Idle" || self.pending.is_empty());
        if safe {
            self.stop_done();
        } else if matches!(grbl::state_kind(state), grbl::Kind::Run | grbl::Kind::Moving) {
            // Un nouveau bloc a démarré après notre pause : on la renvoie.
            self.write_rt(rt::HOLD);
        }
    }

    fn pump(&mut self) -> io::Result<()> {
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
        if !self.heard && self.opened.elapsed() > self.connect_limit {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("GRBL ne répond pas : mauvais port, ou vitesse autre que {BAUD} bauds ?"),
            ));
        }
        // Carte muette depuis l'ouverture du port (boucle d'ALARM:1/2, `$H` en cours) : un reset la ramène, et
        // une carte qui démarre l'ignore.
        if self.welcome_wait && self.reset_at.is_none() && self.last_rx.elapsed() > CONNECT_SILENCE {
            self.reset();
        }
        self.rx.extend_from_slice(&buf[..n]);
        while let Some(i) = self.rx.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.rx.drain(..=i).collect();
            let s = String::from_utf8_lossy(&raw).trim().to_string();
            if !s.is_empty() {
                self.on_line(&s);
            }
        }

        if self.last_poll.elapsed() >= POLL_EVERY {
            self.last_poll = Instant::now();
            self.write_rt(rt::STATUS);
        }
        // Dernier recours si l'arrêt n'est jamais confirmé (porte ouverte, carte muette) : le reset arrête tout. Sauf
        // pendant le parking de la porte (Door:2, Door:3) : ce sont des mouvements, un reset y lèverait ALARM:3.
        let parking = self
            .last_status
            .as_ref()
            .is_some_and(|s| matches!(s.state.as_str(), "Door:2" | "Door:3"));
        if let Some(t) = self.stopping
            && t.elapsed() > Duration::from_secs(5)
            && !parking
        {
            self.stop_done();
        }

        self.publish_jog();
        self.fill()
    }

    /// Envoie autant de lignes que le buffer de GRBL peut en recevoir.
    fn fill(&mut self) -> io::Result<()> {
        if self.restarting() {
            return Ok(());
        }
        loop {
            // Une ligne manuelle ne part qu'après la réponse à la précédente : une suite (macro, palpage, reprise) qui
            // continuerait après un refus déplacerait la machine depuis un état qu'elle n'a pas atteint.
            let manual_wait = self.pending.iter().any(|e| e.1 == Origin::User);
            if self.eeprom_wait || manual_wait {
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
            if self.inflight > 0 && (eeprom || self.inflight + len > self.rx_limit) {
                return Ok(());
            }
            let Some(p) = self.port.as_mut() else {
                return Ok(());
            };
            p.write_all(line.as_bytes())?;
            p.write_all(b"\n")?;
            p.flush()?;
            self.inflight += len;
            self.idle_reports = 0;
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
        // GRBL répond aussi `ok` à un `$H` raté ou arrêté, après son alarme (6 à 10).
        let after_alarm = self.stale > 0;
        self.stale = self.stale.saturating_sub(1);
        // Envoyée seule, la ligne EEPROM est la seule en vol : cette réponse est la sienne.
        self.eeprom_wait = false;
        if origin != Origin::Job {
            let text = self.user_sent.pop_front();
            // GRBL passe en Jog avant de répondre : l'annulation arrive maintenant au bon état.
            if self.jog_cancel_due && text.as_deref().is_some_and(is_jog) {
                self.jog_cancel_due = false;
                self.write_rt(rt::JOG_CANCEL);
            }
            self.publish_homing(false);
            if err.is_none()
                && !after_alarm
                && let Some(t @ ("$H" | "$HZ")) = text.as_deref()
            {
                self.emit(Ev::Homed { z_only: t == "$HZ" });
                // GRBL lance les lignes de démarrage ($N) après un `$H` complet : elles peuvent changer l'état modal.
                self.request_config();
            }
            // Course, vitesses, `$22`… : les gardes jugent sur les réglages lus, à relire après une écriture.
            if err.is_none() && text.as_deref().is_some_and(writes_setting) {
                self.forget_config();
                self.request_config();
            }
            if let Some(code) = err
                && !after_alarm
            {
                self.refused(text.unwrap_or_default(), code);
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

    /// Ligne manuelle refusée par GRBL : la suite écrite pour après elle est annulée (les relectures d'état restent),
    /// et une reprise d'usinage s'arrête.
    fn refused(&mut self, line: String, code: u32) {
        // `$$` ou `$I` refusés par une carte occupée sont redemandés au repos (`request_config`).
        if is_report_query(&line) {
            return;
        }
        let why = grbl::error_text(code);
        self.user_q.retain(|l| is_report_query(l));
        if self.job.as_ref().is_some_and(|j| !j.suspended) {
            self.job = None;
            self.emit(Ev::JobAborted(format!("préambule de reprise « {line} » : {why}")));
            self.stop();
        } else {
            self.emit(Ev::LineRefused(format!(
                "« {line} » refusée par GRBL ({why}) : commandes suivantes annulées"
            )));
        }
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
                let manual = matches!(self.pending.front(), Some((_, Origin::User, ..)));
                let head = self.user_sent.front().filter(|_| manual).map(String::as_str);
                // Relecture refusée par une carte occupée : redemandée au repos (`refused`), rien à signaler.
                let busy_read = n == 8 && head.is_some_and(is_report_query);
                // Les lignes en vol au moment d'une alarme sont refusées (error:9) : l'alarme reste le message.
                // L'erreur d'abord : l'abandon ou l'annulation qui la suit reste le message affiché.
                if self.stale == 0 && !busy_read {
                    self.emit(Ev::Error(n));
                }
                // Lecture EEPROM ratée dans `$N` ou `$#` : GRBL répond ensuite `ok` à la même ligne.
                let inside_report = n == 7 && matches!(head, Some("$N" | "$#"));
                if !inside_report {
                    self.ack(Some(n));
                }
                self.emit(Ev::Console {
                    text: grbl::error_text(n),
                    out: false,
                });
            }
            Line::Alarm(n) => {
                self.limit_lock |= matches!(n, 1 | 2);
                // Les autres alarmes passent par un reset, qui remet l'état modal par défaut.
                self.probe_modal = matches!(n, 4 | 5);
                // Prise d'origine ratée ou arrêtée : GRBL répond `ok` au `$H` puis redémarre (`limits.c`).
                if (6..=10).contains(&n) {
                    self.await_reboot();
                }
                self.stale = self.pending.len();
                // Après ALARM:5, GRBL envoie encore `[PRB:…:0]` : ce n'est plus un résultat de palpage.
                for e in &mut self.pending {
                    e.3 = false;
                }
                // La suite d'une séquence manuelle (palpage…) supposait l'alarme absente ; les commandes `$`
                // restent permises en alarme.
                self.user_q.retain(|l| {
                    let up = l.trim().to_ascii_uppercase();
                    up.starts_with('$') && !up.starts_with("$J=")
                });
                // Un palpage raté perd le G90 de fin de séquence, sans reset : GRBL reste en G91.
                if matches!(n, 4 | 5) {
                    self.request_config();
                }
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
                self.heard = true;
                self.reset_if_stale(&st.state);
                // Une carte occupée juste après son accueil (lignes de démarrage `$N`) a refusé `$$` et `$I`
                // (error:8), ou une réponse était incomplète : on les redemande au repos.
                if self.config_due() && matches!(grbl::state_kind(&st.state), grbl::Kind::Idle | grbl::Kind::Alarm) {
                    self.config_retry = Some(Instant::now());
                    self.request_config();
                }
                // GRBL en mode test répond « Check », jamais « Idle ».
                let check = st.state == "Check";
                let at_rest = (st.state == "Idle" || check) && self.pending.is_empty();
                self.idle_reports = if at_rest { self.idle_reports + 1 } else { 0 };
                let idle = self.idle_reports >= 2;
                let tool_change = match self.job.as_mut() {
                    Some(j) if idle && j.tool_wait => {
                        j.tool_wait = false;
                        // En mode test, aucun outil à changer : on continue.
                        j.suspended = !check;
                        // La ligne M6 (sans M6) sera envoyée à la reprise ; le T peut être sur une ligne d'avant.
                        let tool = Modal::after(&j.lines[..=j.next]).tool;
                        let line = j
                            .program_line(j.next)
                            .unwrap_or(file_line(&j.file_lines, j.program_done()));
                        (!check).then_some((tool, line))
                    }
                    _ => None,
                };
                if let Some((tool, line)) = tool_change {
                    // Les commandes manuelles et macros du changement sont écrites en mm et en absolu ; la
                    // reprise remet l'état modal du programme.
                    self.user_q.push_back("M5 G21 G90 G94".into());
                    self.emit(Ev::ToolChange { tool, line });
                }
                if self.job.as_ref().is_some_and(|j| j.draining) && idle {
                    self.job = None;
                    self.emit(Ev::JobDone);
                    // M2/M30 laissent G20 : le contrôle du programme suivant a besoin des unités réelles.
                    self.request_config();
                }
                self.last_status = Some(st.clone());
                self.emit(Ev::Status(st.clone()));
                // En dernier : la fin d'un arrêt exécute la (dé)connexion mise de côté, que ce rapport de l'ancienne
                // carte ne doit pas suivre.
                self.stop_progress(&st.state);
            }
            Line::Welcome(w) => {
                // GRBL vient de redémarrer : tout ce qui était en vol est perdu.
                if self.job.take().is_some() {
                    self.emit(Ev::JobAborted("le contrôleur a redémarré".into()));
                }
                self.pending.clear();
                self.user_sent.clear();
                self.jog_cancel_due = false;
                // Une suite de lignes manuelles supposait l'état d'avant le redémarrage.
                self.user_q.clear();
                self.inflight = 0;
                self.eeprom_wait = false;
                self.limit_lock = false;
                self.stale = 0;
                self.probe_modal = false;
                self.stopping = None;
                self.welcome_wait = false;
                self.watched = true;
                self.heard = true;
                self.publish_homing(false);
                self.emit(Ev::Welcome);
                self.emit(Ev::Console { text: w, out: false });
                self.request_config();
                if let Some(c) = self.after_stop.take() {
                    self.handle_cmd(c);
                }
            }
            Line::Msg(m) => {
                // Sortie du mode test, réglages d'usine : GRBL redémarre juste après son `ok` (`system.c`).
                if m == "Disabled" || m == "Restoring defaults" {
                    self.await_reboot();
                }
                self.emit(Ev::Console {
                    text: format!("[MSG:{m}]"),
                    out: false,
                });
            }
            Line::Feedback(t) | Line::Other(t) => self.emit(Ev::Console { text: t, out: false }),
            Line::Setting(n, v) => {
                if grbl::setting_number(&v).is_some() {
                    self.config_missing.retain(|&m| m != n);
                }
                self.emit(Ev::Setting(n, v));
                self.emit(Ev::Console {
                    text: s.into(),
                    out: false,
                });
            }
            Line::Startup(n, line) => {
                if startup_moves(&line) {
                    self.emit(Ev::Notice(format!(
                        "Ligne de démarrage « {s} » : GRBL l'exécute à chaque redémarrage (connexion, STOP) et elle déplace la machine ou démarre la broche. Vide-la avec « $N{n}= »."
                    )));
                }
                self.emit(Ev::Console {
                    text: s.into(),
                    out: false,
                });
            }
            Line::Probe(p, ok) => {
                // `$#` se termine aussi par `[PRB:…]` (dernier palpage depuis l'allumage) : ce n'en est pas un.
                if let Some(e) = self.pending.front_mut().filter(|e| e.3) {
                    e.3 = false;
                    self.emit(Ev::Probe(p, ok));
                }
                self.emit(Ev::Console {
                    text: s.into(),
                    out: false,
                });
            }
            Line::Options(letters, rx_buffer) => {
                if let Some(n) = rx_buffer {
                    self.rx_limit = n.min(RX_BUFFER + 1).saturating_sub(1);
                }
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

/// La carte ne bouge pas : en mode test, en Sleep (où `!` est ignoré), en alarme, et porte à l'arrêt (Door:0 fermée
/// attend la reprise, Door:1 ouverte parcage fini ; pas Door:2/Door:3).
fn at_rest(state: &str) -> bool {
    matches!(state, "Idle" | "Check" | "Hold:0" | "Sleep" | "Door:0" | "Door:1") || state.starts_with("Alarm")
}

#[cfg(test)]
mod tests;
