//! Machine actions shared by the touchscreen and the web UI, and the guard rules that decide
//! whether an action is allowed in the current machine state.
//!
//! The rules mirror the `enabled:` conditions of the screen buttons (`ui/`), so both
//! interfaces obey the same guards. User-facing messages are French.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::job::gcode::{code, words};
use crate::machine::grbl::{Kind, LINE_MAX, clean_line, forbidden_char};
use crate::machine::link::writes_eeprom;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Origin {
    Screen,
    Web,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Goto {
    Xy0,
    Z0,
    ZTop,
}

#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingField {
    Plate,
    Depth,
    Feed,
    Retract,
    Spindle,
    GridStep,
    GridMargin,
    SurfX,
    SurfY,
    SurfTool,
    SurfOverlap,
    SurfDepth,
    SurfPass,
    SurfFeed,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Connect {
        port: String,
    },
    Disconnect,
    Jog {
        dx: i8,
        dy: i8,
        dz: i8,
        step: f64,
        feed: f64,
    },
    /// `hold`: drawn by the web page for each press, sent again with every renewal (see `JogGuard`).
    JogStart {
        dx: i8,
        dy: i8,
        dz: i8,
        feed: f64,
        #[serde(default)]
        hold: u64,
    },
    JogKeep {
        #[serde(default)]
        hold: u64,
    },
    JogStop,
    Home,
    HomeZ,
    Unlock,
    Zero {
        x: bool,
        y: bool,
        z: bool,
    },
    SetWork {
        axis: char,
        value: f64,
    },
    Goto {
        to: Goto,
    },
    Wcs {
        name: String,
    },
    SpindleOn {
        cw: bool,
    },
    SpindleOff,
    Probe,
    Mdi {
        line: String,
    },
    /// `name`: the macro the web page showed, so an edit meanwhile is refused instead of running another one.
    Macro {
        index: usize,
        #[serde(default)]
        name: Option<String>,
    },
    SetMacros {
        macros: Vec<MacroDef>,
    },
    Override {
        byte: u8,
    },
    Pause,
    Resume,
    Stop,
    Reset,
    CheckMode,
    /// From the web, `path` is already resolved inside an allowed root.
    LoadFile {
        path: PathBuf,
    },
    /// Loads the program of the last interrupted job again (the path stays on the CB1).
    ReloadResume,
    /// `load`: the `load_id` of the program the user saw, so a load from elsewhere meanwhile is refused.
    StartJob {
        load: u64,
    },
    /// Line of the file, 1-based (comments and blank lines count); `load` as for `StartJob`. Sent as `file_line`:
    /// a page loaded under 0.1.2 sent a 0-based cleaned index as `line`, refused rather than resumed one line early.
    ResumeAt {
        #[serde(rename = "file_line")]
        line: usize,
        load: u64,
    },
    ResumeToolChange,
    /// PCB autoleveling: probes the grid over the cutting zone of the loaded program (`load` as for `StartJob`).
    ProbeGrid {
        load: u64,
    },
    /// Probes the four corners and the centre of the zone, without touching the zero or the map.
    CheckFlatness {
        load: u64,
    },
    SetLeveling {
        on: bool,
    },
    ClearMap,
    /// Writes the surfacing program of the current settings into the G-code folder and loads it.
    Surfacing,
    SetSetting {
        field: SettingField,
        value: f64,
    },
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct MacroDef {
    pub name: String,
    pub commands: Vec<String>,
}

pub const FORBIDDEN_CHAR: &str = "Caractère interdit dans la commande : pas d'accent, ni ! ~ ?";

/// Why a macro list cannot be saved to `macros.txt` (`Nom | cmd ; cmd`).
fn macros_refusal(macros: &[MacroDef]) -> Option<String> {
    if macros.len() > crate::settings::MACROS_MAX {
        return Some(format!("{} macros au maximum", crate::settings::MACROS_MAX));
    }
    for m in macros {
        let name = m.name.trim();
        if name.is_empty() || name.starts_with('#') || name.contains('|') || name.chars().any(char::is_control) {
            return Some("Nom de macro invalide : non vide, sans | ni # au début".into());
        }
        if name.chars().count() > 30 {
            return Some(format!("Nom trop long : {name}"));
        }
        if m.commands.iter().all(|c| c.trim().is_empty()) {
            return Some(format!("La macro {name} n'a aucune commande"));
        }
        if m.commands.iter().any(|c| c.contains(';') || forbidden_char(c)) {
            return Some(format!("{name} : {FORBIDDEN_CHAR}, ni ;"));
        }
        // Mesurée comme à la console : GRBL reçoit la ligne sans commentaire ni espace.
        let clean: Vec<String> = match m.commands.iter().map(|c| clean_line(c)).collect::<Result<Vec<_>, _>>() {
            Ok(c) => c.into_iter().flatten().collect(),
            Err(e) => return Some(format!("{name} : {e}")),
        };
        if clean.iter().any(|c| c.len() > LINE_MAX) {
            return Some(format!("{name} : commande de plus de {LINE_MAX} caractères utiles"));
        }
        if clean.iter().any(|c| sets_volatile_offset(c)) {
            return Some(format!("{name} : {VOLATILE_OFFSET}"));
        }
    }
    None
}

/// Machine and job state the guards look at.
#[derive(Clone, Copy, Default, Debug)]
pub struct Gate {
    pub connected: bool,
    pub job_running: bool,
    pub job_suspended: bool,
    pub job_loaded: bool,
    /// Changes on every program load.
    pub load_id: u64,
    pub state: Kind,
    pub check_mode: bool,
    pub probe_contact: bool,
    pub out_of_limits: bool,
    /// Axes dont la prise d'origine est faite (X, Y, Z).
    pub homed: [bool; 3],
    /// A `$H` is queued or running.
    pub homing: bool,
    /// ALARM:1/2 since the last GRBL start: it ignores every line until a reset.
    pub limit_alarm: bool,
    /// `$I` lists single-axis homing (`H`): `$HZ` exists.
    pub home_z: bool,
    /// Homing disabled (`$22=0`): machine coordinates never mean anything.
    pub homing_off: bool,
    /// A height map holds for the current X/Y origin.
    pub map_valid: bool,
    /// A line that may move the work origin left less than a report ago: the offset checked is maybe the old one.
    pub origin_settling: bool,
    /// The router runs on GRBL's spindle output (relay and M3/M4).
    pub spindle_on: bool,
}

/// A browser holding a continuous-jog button renews it every 250 ms; past this, the jog is cancelled.
pub const JOG_KEEP_TIMEOUT: Duration = Duration::from_millis(500);

/// Dead-man switch for continuous jogs started from the web: a closed tab or a lost Wi-Fi
/// stops the machine instead of letting it run to the 8 s cap.
#[derive(Default)]
pub struct JogGuard {
    /// Last renewal, and the press (`hold`) it belongs to.
    last: Option<(Instant, u64)>,
}

impl JogGuard {
    pub fn start(&mut self, now: Instant, hold: u64) {
        self.last = Some((now, hold));
    }

    /// Only the press that armed the guard renews it: another browser still holding a finished jog would keep this
    /// one alive.
    pub fn keep(&mut self, now: Instant, hold: u64) {
        if let Some((_, h)) = self.last
            && h == hold
        {
            self.last = Some((now, h));
        }
    }

    pub fn stop(&mut self) {
        self.last = None;
    }

    /// True once when the renewals stopped; the guard is then disarmed.
    pub fn expired(&mut self, now: Instant) -> bool {
        let late = self
            .last
            .is_some_and(|(t, _)| now.saturating_duration_since(t) > JOG_KEEP_TIMEOUT);
        if late {
            self.last = None;
        }
        late
    }
}

pub const ORIGIN_SETTLING: &str =
    "Zéro ou commande tout juste envoyé : relance dans un instant, le contrôle de course attend le nouveau zéro";
pub const RESUME_OUT_OF_LIMITS: &str = "Reprise impossible : depuis ce zéro Z, le programme sort de la course machine (outil plus long ?). Refais le zéro Z plus bas, sur la pièce";
pub const OUT_OF_LIMITS: &str =
    "Lancement impossible : voir l'avertissement jaune au-dessus de la vue (course machine ou repère)";
pub const DURING_TOOL_CHANGE: &str = "Pendant un changement d'outil : déplacement, zéro Z et palpage seulement (ni commande $, ni zéro X/Y, ni changement de repère)";
pub const NOT_HOMED: &str = "Prise d'origine pas faite : les coordonnées machine (G53, G28, G30) ne correspondent à rien. Fais l'origine d'abord";
pub const GOTO_NOT_HOMED: &str = "Prise d'origine pas faite : à la mise sous tension, GRBL reprend le zéro pièce de la dernière fois depuis un point quelconque. Fais l'origine d'abord";
pub const HOMING_OFF: &str = "Prise d'origine désactivée ($22=0) : les coordonnées machine (G53, G28, G30) ne correspondent à rien. Active-la ($22=1) et fais l'origine";
pub const NO_PCB: &str = "Charge d'abord le programme du PCB : la grille couvre sa zone de coupe";
pub const HOMING: &str = "Prise d'origine en cours : attends qu'elle se termine (STOP reste possible)";
pub const CHECK_MODE: &str = "Impossible en mode test : quitte-le d'abord";
pub const RESET_FIRST: &str = "Fin de course : GRBL n'accepte plus rien avant un reset du contrôleur (ou STOP)";
pub const NO_HOME_Z: &str =
    "Prise d'origine de Z seul absente de ce firmware ($I sans l'option H) : utilise la prise d'origine complète";
pub const RESET_WHILE_MOVING: &str =
    "Machine en mouvement : utilise STOP. Un reset pendant un déplacement fait perdre la position";
pub const DISCONNECT_WHILE_MOVING: &str =
    "Machine en mouvement : utilise STOP d'abord. Une fois déconnecté, plus rien n'arrêterait le déplacement";
pub const SPINDLE_BEFORE_CLOSING: &str =
    "Broche en marche : arrête-la d'abord. Une fois déconnecté, plus rien ne l'arrêterait";

/// The machine may be moving: closing the port now leaves nothing to stop it. During `$H`, the state is the last one
/// read.
pub fn moving(g: &Gate) -> bool {
    g.connected && (g.homing || matches!(g.state, Kind::Run | Kind::Moving))
}

/// Jog step typed on the keypad or sent by the web: the jog line's resolution up to the machine's travel.
pub const JOG_STEPS: std::ops::RangeInclusive<f64> = 0.001..=400.0;

/// Why jog values are refused: the web sends them as plain numbers.
fn jog_refusal(dir: [i8; 3], step: Option<f64>, feed: f64) -> Option<String> {
    if dir.iter().any(|d| !(-1..=1).contains(d)) || dir == [0; 3] {
        return Some("Direction de déplacement invalide".into());
    }
    if step.is_some_and(|s| !JOG_STEPS.contains(&s)) {
        return Some("Pas de déplacement invalide (0.001 à 400 mm)".into());
    }
    // La ligne de jog écrit F en entier : sous 1 mm/min, elle deviendrait F0 (error:22).
    (!(feed.is_finite() && feed >= 1.0)).then(|| "Vitesse de déplacement invalide (1 mm/min au moins)".into())
}

/// Stays this far inside the travel: GRBL rounds the jog target and refuses (error:15) one a hair outside.
const TRAVEL_MARGIN: f64 = 0.01;

/// Signed jog distance per axis, cut so the target stays inside the travel `lo..hi` (work coordinates). Each axis
/// is cut on its own: a diagonal along an edge slides on it.
pub fn jog_deltas(dir: [i8; 3], dist: f64, pos: [f64; 3], lo: [f32; 3], hi: [f32; 3]) -> Result<[f64; 3], String> {
    let mut d = [0.0; 3];
    for k in 0..3 {
        let room = match dir[k].signum() {
            1 => f64::from(hi[k]) - TRAVEL_MARGIN - pos[k],
            -1 => pos[k] - f64::from(lo[k]) - TRAVEL_MARGIN,
            _ => continue,
        };
        let step = dist.min(room);
        if step >= 0.001 {
            d[k] = f64::from(dir[k].signum()) * step;
        }
    }
    if d.iter().all(|&v| v == 0.0) {
        let axes: Vec<String> = ["X", "Y", "Z"]
            .iter()
            .zip(dir)
            .filter(|(_, s)| *s != 0)
            .map(|(n, s)| format!("{n}{}", if s > 0 { "+" } else { "-" }))
            .collect();
        return Err(format!(
            "Bout de course : {} ne peut pas aller plus loin",
            axes.join(" ")
        ));
    }
    Ok(d)
}

/// Why going to the work zero is refused: it lies outside the travel.
pub fn goto_refusal(to: Goto, lo: [f32; 3], hi: [f32; 3]) -> Option<String> {
    let axes: &[usize] = match to {
        Goto::Xy0 => &[0, 1],
        Goto::Z0 => &[2],
        Goto::ZTop => return None,
    };
    axes.iter()
        .any(|&k| !(lo[k]..=hi[k]).contains(&0.0))
        .then(|| "Le zéro pièce est hors de la course machine : refais le zéro avant d'y aller".into())
}

/// Sets the X or Y work origin (G10, G92, G92.1 without an axis word), which would shift the rest of a suspended
/// job.
fn sets_xy_origin(w: &[(u8, f64)]) -> bool {
    let g = |n: i32| w.iter().any(|&(c, v)| c == b'G' && code(v) == n);
    g(921) || ((g(100) || g(920)) && w.iter().any(|&(c, _)| matches!(c, b'X' | b'Y')))
}

/// Moves the work Z origin: G10 or G92 with Z, G92.1, or a tool offset (G43.1).
fn sets_z_origin(w: &[(u8, f64)]) -> bool {
    let g = |n: i32| w.iter().any(|&(c, v)| c == b'G' && code(v) == n);
    g(921) || g(431) || ((g(100) || g(920)) && w.iter().any(|&(c, _)| c == b'Z'))
}

/// Sets an offset a GRBL reset clears (G92, G43.1); `$` lines are left to their own checks, except startup lines
/// (`$N0=G92…`), which GRBL runs again after every reset.
fn sets_volatile_offset(clean: &str) -> bool {
    (!clean.starts_with('$') || clean.starts_with("$N"))
        && words(clean)
            .iter()
            .any(|&(c, v)| c == b'G' && matches!(code(v), 920 | 431))
}

pub const VOLATILE_OFFSET: &str = "G92 et G43.1 sont refusés : GRBL les efface sans prévenir à chaque redémarrage (STOP, reconnexion) et l'usinage suivant partirait d'un autre zéro ; un G49 dans un programme annulerait aussi G43.1 sans que le contrôle de course le voie. Fais tes zéros avec les boutons Zéro (G10 L20), gardés en mémoire.";

pub const MAP_Z_ORIGIN: &str = "Carte de hauteurs active : fais le zéro Z avec le bouton 0 de Z ou Palper Z, qui tiennent compte de la carte, ou efface la carte (Palpage › Autonivelage)";

/// Ends a program (M2, M30): GRBL goes back to G54 and G1, which the rest of a suspended job does not expect.
fn ends_program(w: &[(u8, f64)]) -> bool {
    w.iter().any(|&(c, v)| c == b'M' && matches!(code(v), 20 | 300))
}

/// Selects a work system (G54…G59): the rest of a suspended job would run against other zeros.
fn sets_wcs(w: &[(u8, f64)]) -> bool {
    w.iter()
        .any(|&(c, v)| c == b'G' && (540..=590).contains(&code(v)) && code(v) % 10 == 0)
}

/// Moves an axis in machine coordinates (G53, or G28/G30 to their stored position) before that axis was homed.
/// G28/G30 without an axis word move all three.
fn machine_unhomed(w: &[(u8, f64)], homed: [bool; 3]) -> bool {
    let g = |n: i32| w.iter().any(|&(c, v)| c == b'G' && code(v) == n);
    let axes: Vec<usize> = w
        .iter()
        .filter(|&&(c, _)| matches!(c, b'X' | b'Y' | b'Z'))
        .map(|&(c, _)| (c - b'X') as usize)
        .collect();
    let moved = if g(530) {
        axes
    } else if g(280) || g(300) {
        if axes.is_empty() { vec![0, 1, 2] } else { axes }
    } else {
        return false;
    };
    moved.iter().any(|&k| !homed[k])
}

/// A manual line that starts a homing cycle (`$H`, `$HZ`…).
pub fn starts_homing(line: &str) -> bool {
    clean_line(line).ok().flatten().is_some_and(|c| c.starts_with("$H"))
}

/// Refusal of a machine-coordinate move before homing: with `$22=0`, homing cannot be done at all.
fn not_homed(g: &Gate) -> &'static str {
    if g.homing_off { HOMING_OFF } else { NOT_HOMED }
}

pub const CHECK_MODE_EEPROM: &str = "Mode test : GRBL enregistre quand même G10, G28.1 et G30.1, sans avoir bougé (zéro faux ensuite). Quitte le mode test pour cette commande";

/// G-code that writes the EEPROM even in check mode ($C), where GRBL does not move (`gcode.c`). `$n=` is left to
/// GRBL, which refuses it in that state (error:8).
fn writes_eeprom_in_check(line: &str) -> bool {
    !line.trim_start().starts_with('$') && writes_eeprom(line)
}

/// Why a program is refused in check mode: a line that writes the EEPROM.
pub fn check_mode_job_refusal(lines: &[String]) -> Option<String> {
    lines
        .iter()
        .any(|l| writes_eeprom_in_check(l))
        .then(|| CHECK_MODE_EEPROM.into())
}

/// Why a manual G-code line (MDI or macro) is refused in this state.
pub fn line_refusal(line: &str, g: &Gate) -> Option<String> {
    if forbidden_char(line) {
        return Some(FORBIDDEN_CHAR.into());
    }
    let clean = match clean_line(line) {
        Ok(c) => c.unwrap_or_default(),
        Err(e) => return Some(format!("Commande refusée : {e}")),
    };
    if clean.len() > LINE_MAX {
        return Some(format!(
            "Commande trop longue pour GRBL ({LINE_MAX} caractères utiles au maximum)"
        ));
    }
    let w = words(&clean);
    if g.job_suspended && (clean.starts_with('$') || sets_xy_origin(&w) || sets_wcs(&w) || ends_program(&w)) {
        return Some(DURING_TOOL_CHANGE.into());
    }
    // Sans l'option H, GRBL reste bloqué en « Home » après `$HZ` (`system.c`).
    if clean.len() > 2 && starts_homing(&clean) && !g.home_z {
        return Some(NO_HOME_Z.into());
    }
    if machine_unhomed(&w, g.homed) {
        return Some(not_homed(g).into());
    }
    if g.map_valid && sets_z_origin(&w) {
        return Some(MAP_Z_ORIGIN.into());
    }
    if g.check_mode && writes_eeprom_in_check(&clean) {
        return Some(CHECK_MODE_EEPROM.into());
    }
    if sets_volatile_offset(&clean) {
        return Some(VOLATILE_OFFSET.into());
    }
    None
}

pub fn check(action: &Action, g: &Gate) -> Result<(), String> {
    use Action::*;
    let manual = g.connected && (!g.job_running || g.job_suspended);
    let idle = g.state == Kind::Idle;
    let busy = || {
        Err(if !g.connected {
            "Machine déconnectée".to_string()
        } else if g.job_running && !g.job_suspended {
            "Impossible pendant un usinage".to_string()
        } else if g.check_mode {
            CHECK_MODE.to_string()
        } else {
            "Machine occupée, attends qu'elle soit à l'arrêt".to_string()
        })
    };
    let ok = |cond: bool| if cond { Ok(()) } else { busy() };
    match action {
        Jog { .. }
        | JogStart { .. }
        | Home
        | HomeZ
        | Unlock
        | Zero { .. }
        | SetWork { .. }
        | Goto { .. }
        | Wcs { .. }
        | SpindleOn { .. }
        | Probe
        | Mdi { .. }
        | Macro { .. }
        | CheckMode
        | StartJob { .. }
        | ResumeAt { .. }
        | ResumeToolChange
        | ProbeGrid { .. }
        | CheckFlatness { .. }
            if g.homing || g.limit_alarm =>
        {
            Err(if g.limit_alarm { RESET_FIRST } else { HOMING }.into())
        }
        Reset if g.connected && matches!(g.state, Kind::Run | Kind::Moving) => Err(RESET_WHILE_MOVING.into()),
        // Port fermé, plus de STOP : GRBL finirait le déplacement seul. Pendant `$H`, l'état reste le dernier lu.
        Disconnect | Connect { .. } if moving(g) => Err(DISCONNECT_WHILE_MOVING.into()),
        Disconnect | Connect { .. } if g.connected && g.spindle_on => Err(SPINDLE_BEFORE_CLOSING.into()),
        Connect { .. } => ok(!g.job_running),
        Disconnect | Reset => ok(g.connected && !g.job_running),
        Jog { dx, dy, dz, step, feed } if let Some(e) = jog_refusal([*dx, *dy, *dz], Some(*step), *feed) => Err(e),
        JogStart { dx, dy, dz, feed, .. } if let Some(e) = jog_refusal([*dx, *dy, *dz], None, *feed) => Err(e),
        Jog { .. } => ok(manual && matches!(g.state, Kind::Idle | Kind::Moving)),
        // Un seul homme mort pour tous les navigateurs : un 2e jog continu en file prolongerait le 1er.
        JogStart { .. } => ok(manual && idle),
        JogKeep { .. } | JogStop | Stop => ok(g.connected),
        Override { byte } if !(0x90..=0x9D).contains(byte) => Err("Commande temps réel refusée".into()),
        Override { .. } => ok(g.connected),
        // GRBL accepts homing in alarm; the screen offers $HZ in that state.
        Home | HomeZ if g.job_suspended => Err(DURING_TOOL_CHANGE.into()),
        HomeZ if !g.home_z => Err(NO_HOME_Z.into()),
        Home | HomeZ => ok(manual && matches!(g.state, Kind::Idle | Kind::Alarm)),
        Unlock => ok(manual && g.state == Kind::Alarm),
        Zero { x, y, .. } if g.job_suspended && (*x || *y) => Err(DURING_TOOL_CHANGE.into()),
        SetWork { axis, .. } if g.job_suspended && !axis.eq_ignore_ascii_case(&'z') => Err(DURING_TOOL_CHANGE.into()),
        Wcs { .. } if g.job_suspended => Err(DURING_TOOL_CHANGE.into()),
        // Cibles et contrôle de course calculés avec la position et le WCO du dernier rapport.
        Goto { .. } | Probe | ProbeGrid { .. } | CheckFlatness { .. } if g.origin_settling => {
            Err(ORIGIN_SETTLING.into())
        }
        // Avec une carte, le zéro Z ajoute la hauteur trouvée avec ce même WCO.
        Zero { z: true, .. } if g.origin_settling && g.map_valid => Err(ORIGIN_SETTLING.into()),
        SetWork { axis, .. } if axis.eq_ignore_ascii_case(&'z') && g.origin_settling && g.map_valid => {
            Err(ORIGIN_SETTLING.into())
        }
        Goto { to: self::Goto::ZTop } if !g.homed[2] => Err(not_homed(g).into()),
        Goto { to: self::Goto::Xy0 } if !g.homing_off && !(g.homed[0] && g.homed[1]) => Err(GOTO_NOT_HOMED.into()),
        Goto { to: self::Goto::Z0 } if !g.homing_off && !g.homed[2] => Err(GOTO_NOT_HOMED.into()),
        Zero { .. } | SetWork { .. } | Goto { .. } | Wcs { .. } | SpindleOn { .. } | Macro { .. } => ok(manual && idle),
        Probe if g.probe_contact => Err("La sonde touche déjà : vérifie la pince".into()),
        // Juste après `$C`, l'état lu peut encore être Idle.
        Probe | ProbeGrid { .. } | CheckFlatness { .. } if g.check_mode => Err(CHECK_MODE.into()),
        Probe => ok(manual && idle),
        Mdi { line } if let Some(e) = line_refusal(line, g) => Err(e),
        SpindleOff | Mdi { .. } => ok(manual),
        Pause | Resume => ok(g.connected),
        CheckMode => ok(g.connected && !g.job_running && (idle || g.check_mode)),
        // Le chargement bloque le thread qui traite le relâchement d'un jog et l'homme mort du web.
        LoadFile { .. } | ReloadResume | Surfacing => ok(!g.job_running && !moving(g)),
        StartJob { .. } | ResumeAt { .. } if !g.job_loaded => Err("Aucun programme chargé".into()),
        StartJob { load } | ResumeAt { load, .. } if *load != g.load_id => {
            Err("Le programme chargé a changé : vérifie-le avant de lancer".into())
        }
        StartJob { .. } | ResumeAt { .. } if g.origin_settling => Err(ORIGIN_SETTLING.into()),
        StartJob { .. } | ResumeAt { .. } if g.out_of_limits => Err(OUT_OF_LIMITS.into()),
        StartJob { .. } | ResumeAt { .. } if g.job_running => Err("Impossible pendant un usinage".into()),
        StartJob { .. } => ok(g.connected && (idle || g.check_mode) && !g.job_running),
        ResumeAt { .. } => ok(g.connected && idle && !g.job_running && !g.check_mode),
        ResumeToolChange if g.origin_settling => Err(ORIGIN_SETTLING.into()),
        ResumeToolChange if g.out_of_limits => Err(RESUME_OUT_OF_LIMITS.into()),
        ResumeToolChange => ok(g.job_suspended && idle),
        ProbeGrid { .. } | CheckFlatness { .. } if !g.job_loaded => Err(NO_PCB.into()),
        ProbeGrid { load } | CheckFlatness { load } if *load != g.load_id => {
            Err("Le programme chargé a changé : vérifie-le avant de palper".into())
        }
        ProbeGrid { .. } | CheckFlatness { .. } if g.probe_contact => {
            Err("La sonde touche déjà : vérifie la pince".into())
        }
        ProbeGrid { .. } | CheckFlatness { .. } => ok(g.connected && idle && !g.job_running),
        SetLeveling { .. } | ClearMap => ok(!g.job_running),
        SetSetting { .. } => Ok(()),
        SetMacros { macros } => macros_refusal(macros).map_or(Ok(()), Err),
    }
}

/// Short French description, shown on the screen as « Depuis le PC : … ».
pub fn label(action: &Action) -> String {
    use Action::*;
    let axes = |dx: i8, dy: i8, dz: i8| {
        [("X", dx), ("Y", dy), ("Z", dz)]
            .iter()
            .filter(|(_, d)| *d != 0)
            .map(|(n, d)| format!("{n}{}", if *d > 0 { "+" } else { "-" }))
            .collect::<Vec<_>>()
            .join(" ")
    };
    match action {
        Connect { port } => format!("connexion à {port}"),
        Disconnect => "déconnexion".into(),
        Jog { dx, dy, dz, step, .. } => format!("déplacement {} de {step} mm", axes(*dx, *dy, *dz)),
        JogStart { dx, dy, dz, .. } => format!("déplacement continu {}", axes(*dx, *dy, *dz)),
        JogKeep { .. } | JogStop => "fin du déplacement".into(),
        Home => "origine machine".into(),
        HomeZ => "origine Z".into(),
        Unlock => "déverrouillage".into(),
        Zero { x, y, z } => {
            let n: String = [(*x, 'X'), (*y, 'Y'), (*z, 'Z')]
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, c)| c)
                .collect();
            format!("zéro {n}")
        }
        SetWork { axis, value } => format!("position {axis} = {value}"),
        Goto { to } => match to {
            self::Goto::Xy0 => "aller à X0 Y0",
            self::Goto::Z0 => "aller à Z0",
            self::Goto::ZTop => "Z en haut",
        }
        .into(),
        Wcs { name } => format!("repère {name}"),
        SpindleOn { .. } => "broche en marche".into(),
        SpindleOff => "broche arrêtée".into(),
        Probe => "palpage Z".into(),
        Mdi { line } => line.clone(),
        Macro { name: Some(name), .. } => format!("macro {name}"),
        Macro { index, .. } => format!("macro n° {}", index.saturating_add(1)),
        SetMacros { .. } => "macros modifiées".into(),
        Override { .. } => "correction de vitesse".into(),
        Pause => "pause".into(),
        Resume => "reprise".into(),
        Stop => "STOP".into(),
        Reset => "réinitialisation".into(),
        CheckMode => "mode test".into(),
        LoadFile { path } => format!("{} chargé", path.file_name().unwrap_or_default().to_string_lossy()),
        ReloadResume => "programme interrompu rechargé".into(),
        StartJob { .. } => "lancement de l'usinage".into(),
        ResumeAt { line, .. } => format!("reprise à la ligne {line}"),
        ResumeToolChange => "reprise après changement d'outil".into(),
        ProbeGrid { .. } => "palpage de la grille".into(),
        CheckFlatness { .. } => "contrôle de planéité".into(),
        SetLeveling { on: true } => "autonivelage activé".into(),
        SetLeveling { on: false } => "autonivelage désactivé".into(),
        ClearMap => "carte de hauteurs effacée".into(),
        Surfacing => "programme de surfaçage créé".into(),
        SetSetting { .. } => "réglage modifié".into(),
    }
}

#[cfg(test)]
mod tests;
