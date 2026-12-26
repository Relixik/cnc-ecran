//! L'application de l'écran : l'état partagé par les rappels de l'interface et la boucle d'événements GRBL.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use slint::VecModel;

use crate::actions::JogGuard;
use crate::job::toolpath::{Kinematics, Renderer, Toolpath, View};
use crate::job::{files, gcode, history};
use crate::leveling::heightmap;
use crate::machine::grbl::Pos;
use crate::machine::link::Cmd;
use crate::settings::{self, Settings};
use crate::shared::SharedRef;
use crate::web::{self, WebReq};
use crate::{AppWindow, ConsoleLine};

pub mod autolevel;
mod callbacks;
mod events;
mod file_list;
mod format;
mod job;
mod path_view;
mod perform;
mod publish;
mod settings_view;
#[cfg(test)]
mod tests;

pub use callbacks::{console, wire};
pub use events::start;

/// L'état de l'application, propriété du thread de l'interface.
pub type AppRef = Rc<RefCell<App>>;

use job::load_resume;
use publish::set_msg;
use settings_view::{apply_settings, show_macros};

/// Dernier palpage : quand, et Z machine du contact avec « zéro réglé », ou la raison de l'échec.
type ProbeOutcome = (Instant, Result<(f64, bool), String>);

pub(super) struct App {
    tx: Sender<Cmd>,
    connected: bool,
    /// Reconnexion automatique tant que l'utilisateur n'a pas déconnecté à la main.
    auto_connect: bool,
    last_scan: Instant,
    wco: Pos,
    state: String,
    ports: Vec<String>,
    /// Dossiers G-code de l'écran, lus une fois (un test les remplace par un dossier temporaire).
    roots: files::Roots,
    files: Vec<PathBuf>,
    /// Onglet et sous-dossier (relatif, vide au premier niveau) que montre la page Fichiers.
    files_root: i32,
    files_sub: String,
    /// `files_sub` choisi par `files::start_folder`, pas par l'utilisateur : recalculé à chaque relecture, il suit la clé USB.
    files_auto: bool,
    /// Fichier ou dossier à renommer ou à déplacer, retenu à l'ouverture de la fenêtre : la liste peut changer dessous.
    files_target: Option<PathBuf>,
    job: Option<(String, Vec<String>)>,
    /// Ligne du fichier (à partir de 1) de chaque ligne de `job` : ce que l'utilisateur lit et saisit.
    file_lines: Vec<u32>,
    job_running: bool,
    job_start: Option<Instant>,
    job_end: Option<Instant>,
    /// Temps passé en pause ou en changement d'outil pendant l'usinage, et début de l'arrêt en cours.
    job_held: Duration,
    held_since: Option<Instant>,
    progress: (usize, usize),
    console: Rc<VecModel<ConsoleLine>>,
    settings: Settings,
    macros: Vec<(String, Vec<String>)>,
    /// Champ en cours d'édition au pavé (voir `edit_title`) et saisie en cours.
    keypad_target: i32,
    keypad_value: String,
    /// Premier appui après ouverture : remplace la valeur affichée au lieu de la compléter.
    keypad_fresh: bool,
    /// Reprise à une ligne : premier OK fait, la question « la défonceuse tourne ? » est affichée.
    keypad_armed: bool,
    /// Vue 3D du parcours.
    tp: Toolpath,
    view: View,
    renderer: Renderer,
    path_px: (u32, u32),
    path_dirty: bool,
    path_fit: bool,
    path_last: (Option<usize>, Option<[f32; 3]>),
    /// Vitesses, accélérations et déviation lues avec `$$`, pour l'estimation de durée.
    kin: Kinematics,
    /// Temps restant estimé depuis chaque segment du programme chargé.
    est: Vec<f32>,
    /// Résumé du fichier chargé (sans la durée) et ses bornes détaillées.
    job_summary: String,
    job_bounds: String,
    job_path: Option<PathBuf>,
    /// Usinage en cours : première ligne du programme exécutée (reprise), et lignes du programme acquittées.
    job_first: usize,
    /// Lignes du programme d'origine déjà envoyées (tient compte d'une reprise et de l'autonivelage).
    sent_line: usize,
    /// Carte de hauteurs du PCB (autonivelage), appliquée seulement si `level_on`.
    map: Option<heightmap::Map>,
    level_on: bool,
    /// Palpage de grille ou contrôle de planéité en cours (envoyé comme un usinage).
    probe_run: Option<autolevel::ProbeRun>,
    /// Usinage lancé en mode test ($C) : rien n'est coupé, ni reprise ni historique.
    job_test: bool,
    /// Résultat du dernier contrôle de planéité.
    flat_text: String,
    /// Zone X/Y des coupes (sous Z0) du programme chargé, calculée au chargement.
    cut_zone: Option<([f64; 2], [f64; 2])>,
    /// Repères (G54…G59) choisis par le programme chargé.
    prog_wcs: Vec<String>,
    /// Déplacements en cotes machine (G53, G28, G30) du programme chargé, `line` : index dans `job` (voir `file_lines`).
    prog_machine: Vec<gcode::MachineMove>,
    /// Le programme chargé bouge avant de choisir ses unités, son mode absolu/relatif (`gcode::open_modes`).
    prog_open_modes: (bool, bool),
    /// GRBL en G20, en G91, lu avec `$G` (G21 et G90 tant qu'il n'est pas lu, comme après un reset).
    grbl_inches: bool,
    grbl_relative: bool,
    /// Envoi de la dernière ligne qui peut déplacer l'origine pièce (voir `perform::origin_settling`).
    origin_sent: Option<Instant>,
    /// Envoi du dernier déplacement hors jog (aller à, palpage, console, macro) : voir `perform::gate_state`.
    motion_sent: Option<Instant>,
    /// Repère actif lu avec `$G` ; vide tant qu'il n'est pas connu.
    wcs: String,
    /// Repère actif avant un redémarrage de GRBL, quand ce n'était pas G54 ; vidé quand l'utilisateur choisit un repère.
    wcs_lost: String,
    /// Ligne du fichier proposée pour une reprise (à partir de 1).
    resume_hint: Option<usize>,
    /// Reprise mémorisée au démarrage (fichier, ligne du fichier à partir de 1) après une coupure.
    pending_resume: Option<(PathBuf, usize)>,
    /// Empreinte du fichier de `pending_resume` ; `None` pour un point enregistré avant l'empreinte.
    resume_hash: Option<u64>,
    /// Empreinte du programme chargé (`job::text_hash`).
    job_hash: u64,
    last_resume_save: (Instant, usize),
    /// Ligne du M6 en attente (index à partir de 0) : point de reprise tant que l'usinage est suspendu.
    tool_change_line: Option<usize>,
    /// Z machine de la fraise quand le M6 a suspendu l'usinage : le programme était dégagé à cette hauteur.
    tool_change_z: Option<f32>,
    /// Avertissement « hors limites » affiché sur la page Usinage.
    job_warning: String,
    /// Segment du parcours où se trouve la fraise pendant l'usinage, et celui où il a commencé (reprise).
    exec_seg: usize,
    start_seg: usize,
    path_env: Option<([f32; 3], [f32; 3])>,
    wpos: Option<[f32; 3]>,
    has_wco: bool,
    /// Course machine ($130, $131, $132), lue avec `$$` à la connexion.
    travel: [Option<f32>; 3],
    /// $23 : axes dont l'origine est côté négatif (bit à 1).
    homing_dir: u32,
    /// Dernière position machine connue.
    mpos: [f32; 3],
    /// État publié pour l'interface web.
    shared: SharedRef,
    /// Change à chaque chargement de programme (le navigateur recharge le parcours).
    job_id: u64,
    /// Serveur web absent (port occupé) : rappelé à chaque connexion.
    web_error: Option<String>,
    /// Change à chaque chargement seulement : LANCER et la reprise refusent un programme chargé entre-temps.
    load_id: u64,
    /// `load_id` à l'ouverture du pavé, pour la reprise à une ligne.
    keypad_load: u64,
    files_rev: u64,
    history_rev: u64,
    /// Coupe-circuit des déplacements continus lancés depuis le web.
    jog_guard: JogGuard,
    /// Dernier jog envoyé : quand, et sa cible en repère pièce (un jog suivant part de là, voir `jog_from`).
    jog_target: Option<(Instant, [f64; 3])>,
    /// Un `$J=` attend dans la liaison (`Ev::JogQueued`).
    jog_in_link: bool,
    /// Une ligne G-code manuelle attend dans la liaison (`Ev::ManualQueued`).
    manual_in_link: bool,
    /// Jog annulé, pas encore vu à l'arrêt : la position lue est périmée (voir `jog_report`).
    jog_cancel: Option<Instant>,
    /// Usinage en cours : début (secondes Unix) et STOP demandé, pour l'historique.
    job_started_at: u64,
    stop_requested: bool,
    /// Lignes envoyées à la liaison, `JobStarted` pas encore reçu : compte comme un usinage pour les garde-fous.
    job_starting: bool,
    /// Message à afficher à `JobStarted` (avertissement de lancement), qui sinon remplacerait celui de `perform`.
    start_notice: Option<(String, bool)>,
    /// Parcours du programme nivelé lancé, numéroté par ligne du fichier : pris par `JobStarted` pour le suivi.
    level_tp: Option<Toolpath>,
    /// Broches actives du dernier rapport (`Pn:` : X Y Z fins de course, P sonde, D porte…).
    pins: String,
    /// Historique affiché sur l'écran, le plus récent d'abord.
    history: Vec<history::Record>,
    probe: Option<ProbeOutcome>,
    /// PALPER Z envoyé et pas encore conclu : sa descente (coupée au bas de la course) et la hauteur de carte ajoutée
    /// au zéro. Seul lui règle un zéro ; un G38 tapé en console ou dans une macro ne fait que toucher.
    probe_zero: Option<(f64, f64)>,
    /// Dernier décalage Z du repère rapporté, et sa valeur avant le dernier redémarrage de GRBL, jusqu'au premier
    /// rapport qui suit (`autolevel::on_wco`).
    last_wco_z: Option<f64>,
    wco_z_at_reset: Option<f64>,
    /// Réglages GRBL lus avec `$$` (numéro → valeur), affichés en lecture sur la page Machine.
    grbl_settings: std::collections::BTreeMap<u32, String>,
    /// Axes dont la prise d'origine a été faite depuis la connexion : sans elle, les cotes machine (G53, course)
    /// ne veulent rien dire.
    homed: [bool; 3],
    /// Un `$H` est en file ou en cours (GRBL ne répond pas à `?` pendant l'origine : l'état affiché est figé).
    homing: bool,
    /// ALARM:1/2 depuis le dernier démarrage de GRBL : il ignore toute ligne jusqu'au reset.
    limit_alarm: bool,
    /// Message d'accueil reçu, premier état pas encore lu : une carte qui démarre en alarme a perdu sa position.
    after_boot: bool,
    /// Options de compilation lues avec `$I` (`H` : `$HZ` possible, `Z` : origine forcée à 0) ; `None` avant.
    build_opts: Option<String>,
}

/// Ce que l'écran sait de la course machine, en repère pièce.
#[derive(Debug, PartialEq)]
pub(super) enum Travel {
    /// Course ($130 à $132) pas encore reçue.
    NoRange,
    /// Réglage de prise d'origine ($22) pas encore reçu.
    NoHomingSetting,
    /// Décalage pièce (WCO d'un rapport d'état) pas encore reçu.
    NoOffset,
    /// Prise d'origine active mais pas faite depuis la connexion.
    NotHomed,
    /// Prise d'origine désactivée ($22=0) : les cotes machine dépendent de la position à l'allumage.
    NoHoming,
    Known([f32; 3], [f32; 3]),
}

impl App {
    pub fn new(tx: Sender<Cmd>, console: Rc<VecModel<ConsoleLine>>) -> Self {
        let saved = load_resume();
        App {
            tx,
            connected: false,
            auto_connect: true,
            last_scan: Instant::now() - Duration::from_secs(60),
            wco: Pos::default(),
            state: String::new(),
            ports: Vec::new(),
            roots: files::Roots::from_env(),
            files: Vec::new(),
            files_root: 0,
            files_sub: String::new(),
            files_auto: true,
            files_target: None,
            job: None,
            file_lines: Vec::new(),
            job_running: false,
            job_start: None,
            job_end: None,
            job_held: Duration::ZERO,
            held_since: None,
            progress: (0, 0),
            console,
            settings: Settings::load(),
            macros: settings::load_macros(),
            keypad_target: 0,
            keypad_value: String::new(),
            keypad_fresh: false,
            keypad_armed: false,
            tp: Toolpath::default(),
            view: View::default(),
            renderer: Renderer::default(),
            path_px: (0, 0),
            path_dirty: true,
            path_fit: true,
            path_last: (None, None),
            path_env: None,
            exec_seg: 0,
            start_seg: 0,
            job_warning: String::new(),
            kin: Kinematics::default(),
            est: Vec::new(),
            job_summary: String::new(),
            job_bounds: String::new(),
            job_path: None,
            job_first: 0,
            sent_line: 0,
            map: heightmap::Map::load(&autolevel::map_path()),
            level_on: false,
            probe_run: None,
            job_test: false,
            flat_text: String::new(),
            cut_zone: None,
            prog_wcs: Vec::new(),
            prog_machine: Vec::new(),
            prog_open_modes: (false, false),
            grbl_inches: false,
            grbl_relative: false,
            origin_sent: None,
            motion_sent: None,
            wcs: String::new(),
            wcs_lost: String::new(),
            resume_hint: None,
            pending_resume: saved
                .as_ref()
                .map(|(p, l, _)| (p.canonicalize().unwrap_or_else(|_| p.clone()), *l)),
            resume_hash: saved.and_then(|(_, _, h)| h),
            job_hash: 0,
            last_resume_save: (Instant::now(), usize::MAX),
            tool_change_line: None,
            tool_change_z: None,
            wpos: None,
            has_wco: false,
            travel: [None; 3],
            homing_dir: 0,
            mpos: [0.0; 3],
            shared: SharedRef::default(),
            job_id: 0,
            web_error: None,
            load_id: 0,
            keypad_load: 0,
            files_rev: 0,
            history_rev: 0,
            jog_guard: JogGuard::default(),
            jog_target: None,
            jog_in_link: false,
            manual_in_link: false,
            jog_cancel: None,
            job_started_at: 0,
            stop_requested: false,
            job_starting: false,
            start_notice: None,
            level_tp: None,
            pins: String::new(),
            history: Vec::new(),
            probe: None,
            probe_zero: None,
            last_wco_z: None,
            wco_z_at_reset: None,
            grbl_settings: std::collections::BTreeMap::new(),
            homed: [false; 3],
            homing: false,
            limit_alarm: false,
            after_boot: false,
            build_opts: None,
        }
    }

    /// Option de compilation listée par `$I` ; faux tant qu'elle n'est pas lue.
    pub(super) fn build_opt(&self, letter: char) -> bool {
        self.build_opts.as_deref().is_some_and(|o| o.contains(letter))
    }

    /// Lance le serveur web, affiche l'usinage interrompu et les réglages enregistrés.
    pub fn init(ui: &AppWindow, app: &AppRef, web_tx: Sender<WebReq>) {
        let mut a = app.borrow_mut();
        let port = web::port();
        if let Err(e) = web::spawn(port, a.shared.clone(), web_tx) {
            eprintln!("serveur web : {e}");
            let text = format!("Interface web indisponible : port {port} occupé");
            set_msg(ui, &text, true);
            a.web_error = Some(text);
        }
        if let Some((p, l)) = &a.pending_resume {
            ui.set_message(publish::interrupted_msg(p, *l).into());
        }
        apply_settings(ui, &a.settings, &a.kin);
        show_macros(ui, &a.macros);
    }
}
