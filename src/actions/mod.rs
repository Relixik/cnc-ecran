//! Machine actions shared by the touchscreen and the web UI, and the guard rules that decide
//! whether an action is allowed in the current machine state.
//!
//! The rules mirror the `enabled:` conditions of the screen buttons (`ui/main.slint`), so both
//! interfaces obey the same guards. User-facing messages are French.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::job::gcode::{code, words};
use crate::machine::grbl::{Kind, LINE_MAX, clean_gcode_line, forbidden_char};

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
    JogStart {
        dx: i8,
        dy: i8,
        dz: i8,
        feed: f64,
    },
    JogKeep,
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
    /// Line index, 0-based; `load` as for `StartJob`.
    ResumeAt {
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
        if m.commands.iter().any(|c| c.trim().len() > LINE_MAX) {
            return Some(format!("{name} : commande de plus de {LINE_MAX} caractères"));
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
}

/// A browser holding a continuous-jog button renews it every 250 ms; past this, the jog is cancelled.
pub const JOG_KEEP_TIMEOUT: Duration = Duration::from_millis(500);

/// Dead-man switch for continuous jogs started from the web: a closed tab or a lost Wi-Fi
/// stops the machine instead of letting it run to the 8 s cap.
#[derive(Default)]
pub struct JogGuard {
    last: Option<Instant>,
}

impl JogGuard {
    pub fn start(&mut self, now: Instant) {
        self.last = Some(now);
    }

    pub fn keep(&mut self, now: Instant) {
        if self.last.is_some() {
            self.last = Some(now);
        }
    }

    pub fn stop(&mut self) {
        self.last = None;
    }

    /// True once when the renewals stopped; the guard is then disarmed.
    pub fn expired(&mut self, now: Instant) -> bool {
        let late = self
            .last
            .is_some_and(|t| now.saturating_duration_since(t) > JOG_KEEP_TIMEOUT);
        if late {
            self.last = None;
        }
        late
    }
}

pub const OUT_OF_LIMITS: &str = "Lancement impossible : voir l'avertissement orange (course machine ou repère)";
pub const DURING_TOOL_CHANGE: &str =
    "Pendant un changement d'outil : déplacement, zéro Z et palpage seulement (ni commande $, ni zéro X/Y)";
pub const NOT_HOMED: &str =
    "Prise d'origine pas faite : les coordonnées machine (G53) ne correspondent à rien. Fais l'origine d'abord";
pub const NO_PCB: &str = "Charge d'abord le programme du PCB : la grille couvre sa zone de coupe";
pub const HOMING: &str = "Prise d'origine en cours : attends qu'elle se termine (STOP reste possible)";
pub const RESET_FIRST: &str = "Fin de course : GRBL n'accepte plus rien avant un reset du contrôleur (ou STOP)";
pub const RESET_WHILE_MOVING: &str =
    "Machine en mouvement : utilise STOP. Un reset pendant un déplacement fait perdre la position";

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

/// Sets the X or Y work origin (G10, G92), which would shift the rest of a suspended job.
fn sets_xy_origin(w: &[(u8, f64)]) -> bool {
    w.iter().any(|&(c, v)| c == b'G' && matches!(code(v), 100 | 920..=929))
        && w.iter().any(|&(c, _)| matches!(c, b'X' | b'Y'))
}

/// Moves an axis in machine coordinates (G53) before that axis was homed.
fn g53_unhomed(w: &[(u8, f64)], homed: [bool; 3]) -> bool {
    w.iter().any(|&(c, v)| c == b'G' && code(v) == 530)
        && w.iter()
            .any(|&(c, _)| matches!(c, b'X' | b'Y' | b'Z') && !homed[(c - b'X') as usize])
}

/// Why a manual G-code line (MDI or macro) is refused in this state.
pub fn line_refusal(line: &str, g: &Gate) -> Option<String> {
    if forbidden_char(line) {
        return Some(FORBIDDEN_CHAR.into());
    }
    let clean = clean_gcode_line(line).unwrap_or_default();
    if clean.len() > LINE_MAX {
        return Some(format!(
            "Commande trop longue pour GRBL ({LINE_MAX} caractères utiles au maximum)"
        ));
    }
    let w = words(&clean);
    if g.job_suspended && (clean.starts_with('$') || sets_xy_origin(&w)) {
        return Some(DURING_TOOL_CHANGE.into());
    }
    if g53_unhomed(&w, g.homed) {
        return Some(NOT_HOMED.into());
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
        Connect { .. } => ok(!g.job_running),
        Reset if g.connected && matches!(g.state, Kind::Run | Kind::Moving) => Err(RESET_WHILE_MOVING.into()),
        Disconnect | Reset => ok(g.connected && !g.job_running),
        Jog { .. } | JogStart { .. } => ok(manual && matches!(g.state, Kind::Idle | Kind::Moving)),
        JogKeep | JogStop | Stop => ok(g.connected),
        Override { byte } if !(0x90..=0x9D).contains(byte) => Err("Commande temps réel refusée".into()),
        Override { .. } => ok(g.connected),
        // GRBL accepts homing in alarm; the screen offers $HZ in that state.
        Home | HomeZ if g.job_suspended => Err(DURING_TOOL_CHANGE.into()),
        Home | HomeZ => ok(manual && matches!(g.state, Kind::Idle | Kind::Alarm)),
        Unlock => ok(manual && g.state == Kind::Alarm),
        Zero { x, y, .. } if g.job_suspended && (*x || *y) => Err(DURING_TOOL_CHANGE.into()),
        SetWork { axis, .. } if g.job_suspended && !axis.eq_ignore_ascii_case(&'z') => Err(DURING_TOOL_CHANGE.into()),
        Goto { to: self::Goto::ZTop } if !g.homed[2] => Err(NOT_HOMED.into()),
        Zero { .. } | SetWork { .. } | Goto { .. } | Wcs { .. } | SpindleOn { .. } | Macro { .. } => ok(manual && idle),
        Probe if g.probe_contact => Err("La sonde touche déjà : vérifie la pince".into()),
        Probe => ok(manual && idle),
        Mdi { line } if let Some(e) = line_refusal(line, g) => Err(e),
        SpindleOff | Mdi { .. } => ok(manual),
        Pause | Resume => ok(g.connected),
        CheckMode => ok(g.connected && !g.job_running && (idle || g.check_mode)),
        LoadFile { .. } | ReloadResume => ok(!g.job_running),
        StartJob { .. } | ResumeAt { .. } if !g.job_loaded => Err("Aucun programme chargé".into()),
        StartJob { load } | ResumeAt { load, .. } if *load != g.load_id => {
            Err("Le programme chargé a changé : vérifie-le avant de lancer".into())
        }
        StartJob { .. } | ResumeAt { .. } if g.out_of_limits => Err(OUT_OF_LIMITS.into()),
        StartJob { .. } | ResumeAt { .. } if g.job_running => Err("Impossible pendant un usinage".into()),
        StartJob { .. } => ok(g.connected && (idle || g.check_mode) && !g.job_running),
        ResumeAt { .. } => ok(g.connected && idle && !g.job_running && !g.check_mode),
        ResumeToolChange => ok(g.job_suspended && idle),
        ProbeGrid { .. } | CheckFlatness { .. } if !g.job_loaded => Err(NO_PCB.into()),
        ProbeGrid { load } | CheckFlatness { load } if *load != g.load_id => {
            Err("Le programme chargé a changé : vérifie-le avant de palper".into())
        }
        ProbeGrid { .. } | CheckFlatness { .. } if g.probe_contact => {
            Err("La sonde touche déjà : vérifie la pince".into())
        }
        ProbeGrid { .. } | CheckFlatness { .. } if g.check_mode => {
            Err("Impossible en mode test : GRBL ne palpe pas".into())
        }
        ProbeGrid { .. } | CheckFlatness { .. } => ok(g.connected && idle && !g.job_running),
        SetLeveling { .. } | ClearMap | Surfacing => ok(!g.job_running),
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
        JogKeep | JogStop => "fin du déplacement".into(),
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
        Macro { index, .. } => format!("macro n° {}", index + 1),
        SetMacros { .. } => "macros modifiées".into(),
        Override { .. } => "correction de vitesse".into(),
        Pause => "PAUSE".into(),
        Resume => "REPRISE".into(),
        Stop => "STOP".into(),
        Reset => "réinitialisation".into(),
        CheckMode => "mode test".into(),
        LoadFile { path } => format!("{} chargé", path.file_name().unwrap_or_default().to_string_lossy()),
        ReloadResume => "programme interrompu rechargé".into(),
        StartJob { .. } => "lancement de l'usinage".into(),
        ResumeAt { line, .. } => format!("reprise à la ligne {}", line + 1),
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
mod tests {
    use super::*;
    use crate::machine::grbl::Kind;

    fn idle() -> Gate {
        Gate {
            connected: true,
            state: Kind::Idle,
            job_loaded: true,
            ..Default::default()
        }
    }
    fn running() -> Gate {
        Gate {
            job_running: true,
            state: Kind::Run,
            ..idle()
        }
    }

    #[test]
    fn check_mdi_refuses_realtime_and_control_bytes() {
        for line in ["G0 Z5 (à côté)", "G0 X1!", "~", "$X\u{18}", "G0 X1\nG0 X2", "?"] {
            let a = Action::Mdi { line: line.into() };
            assert!(check(&a, &idle()).is_err(), "{line:?}");
        }
        assert!(
            check(
                &Action::Mdi {
                    line: "G0 X1 (cote)".into()
                },
                &idle()
            )
            .is_ok()
        );
    }

    #[test]
    fn check_set_macros_refuses_what_macros_txt_cannot_hold() {
        let m = |name: &str, cmds: &[&str]| MacroDef {
            name: name.into(),
            commands: cmds.iter().map(|c| c.to_string()).collect(),
        };
        let set = |macros: Vec<MacroDef>| check(&Action::SetMacros { macros }, &idle());
        assert!(set(vec![m("Au-dessus du zéro", &["G53 G0 Z0", "G0 Z5"])]).is_ok());
        assert!(set(vec![]).is_ok());
        for bad in [
            m("", &["G0 Z5"]),
            m("A | B", &["G0 Z5"]),
            m("# note", &["G0 Z5"]),
            m("Vide", &[" "]),
            m("Deux", &["G0 Z5 ; G0 X0"]),
            m("Accent", &["G0 Z5 (dégagement)"]),
            m("Temps réel", &["G0 Z5!"]),
        ] {
            assert!(set(vec![bad.clone()]).is_err(), "{bad:?}");
        }
        assert!(set((0..7).map(|i| m(&format!("M{i}"), &["G0 Z5"])).collect()).is_err());
    }

    #[test]
    fn check_stop_pause_always_allowed_while_running() {
        for a in [Action::Stop, Action::Pause, Action::Override { byte: 0x91 }] {
            assert!(check(&a, &running()).is_ok(), "{a:?}");
        }
        // GRBL reports Idle during a dwell, before the first status report, or during the spindle restart after M6.
        let idle_job = Gate {
            state: Kind::Idle,
            ..running()
        };
        for a in [Action::Stop, Action::Pause, Action::Resume] {
            assert!(check(&a, &idle_job).is_ok(), "{a:?}");
        }
    }

    #[test]
    fn check_manual_refused_while_running() {
        for a in [
            Action::Jog {
                dx: 1,
                dy: 0,
                dz: 0,
                step: 1.0,
                feed: 1000.0,
            },
            Action::Mdi { line: "G0 X0".into() },
            Action::Probe,
            Action::StartJob { load: 0 },
            Action::Macro { index: 0, name: None },
            Action::Home,
        ] {
            assert!(check(&a, &running()).is_err(), "{a:?}");
        }
    }

    #[test]
    fn check_manual_allowed_during_tool_change() {
        let g = Gate {
            job_suspended: true,
            state: Kind::Idle,
            ..running()
        };
        assert!(check(&Action::Probe, &g).is_ok());
        assert!(check(&Action::ResumeToolChange, &g).is_ok());
        assert_eq!(
            check(&Action::StartJob { load: 0 }, &g).unwrap_err(),
            "Impossible pendant un usinage"
        );
    }

    #[test]
    fn check_step_jog_while_jogging_but_zero_needs_idle() {
        let g = Gate {
            state: Kind::Moving,
            ..idle()
        };
        assert!(
            check(
                &Action::Jog {
                    dx: 1,
                    dy: 0,
                    dz: 0,
                    step: 1.0,
                    feed: 1000.0
                },
                &g
            )
            .is_ok()
        );
        assert!(
            check(
                &Action::Zero {
                    x: true,
                    y: true,
                    z: false
                },
                &g
            )
            .is_err()
        );
    }

    #[test]
    fn check_start_refused_when_another_program_was_loaded() {
        let g = Gate { load_id: 2, ..idle() };
        assert!(check(&Action::StartJob { load: 2 }, &g).is_ok());
        for a in [Action::StartJob { load: 1 }, Action::ResumeAt { line: 5, load: 1 }] {
            assert!(check(&a, &g).unwrap_err().contains("a changé"), "{a:?}");
        }
    }

    #[test]
    fn check_out_of_limits_blocks_start() {
        let e = check(
            &Action::StartJob { load: 0 },
            &Gate {
                out_of_limits: true,
                ..idle()
            },
        )
        .unwrap_err();
        assert_eq!(e, OUT_OF_LIMITS);
    }

    #[test]
    fn check_disconnected_refuses_motion() {
        assert!(
            check(
                &Action::Jog {
                    dx: 0,
                    dy: 1,
                    dz: 0,
                    step: 1.0,
                    feed: 500.0
                },
                &Gate::default()
            )
            .is_err()
        );
        assert!(
            check(
                &Action::SetSetting {
                    field: SettingField::Plate,
                    value: 10.0
                },
                &Gate::default()
            )
            .is_ok()
        );
    }

    #[test]
    fn check_override_cannot_send_reset() {
        assert!(check(&Action::Override { byte: 0x18 }, &running()).is_err());
        assert!(check(&Action::Override { byte: b'!' }, &idle()).is_err());
    }

    #[test]
    fn check_homing_allowed_in_alarm_like_the_screen() {
        let g = Gate {
            state: Kind::Alarm,
            ..idle()
        };
        assert!(check(&Action::HomeZ, &g).is_ok());
        assert!(check(&Action::Unlock, &g).is_ok());
        assert!(check(&Action::Unlock, &idle()).is_err());
    }

    #[test]
    fn jog_guard_expires_after_500ms() {
        let t0 = Instant::now();
        let mut g = JogGuard::default();
        g.start(t0);
        assert!(!g.expired(t0 + Duration::from_millis(400)));
        assert!(g.expired(t0 + Duration::from_millis(501)));
        assert!(!g.expired(t0 + Duration::from_millis(600)));
    }

    #[test]
    fn jog_guard_keep_extends() {
        let t0 = Instant::now();
        let mut g = JogGuard::default();
        g.start(t0);
        g.keep(t0 + Duration::from_millis(400));
        assert!(!g.expired(t0 + Duration::from_millis(800)));
        assert!(g.expired(t0 + Duration::from_millis(901)));
    }

    #[test]
    fn jog_guard_stop_disarms() {
        let t0 = Instant::now();
        let mut g = JogGuard::default();
        g.start(t0);
        g.stop();
        assert!(!g.expired(t0 + Duration::from_secs(5)));
    }

    #[test]
    fn jog_guard_keep_without_start_does_nothing() {
        let t0 = Instant::now();
        let mut g = JogGuard::default();
        g.keep(t0);
        assert!(!g.expired(t0 + Duration::from_secs(5)));
    }

    #[test]
    fn reload_resume_is_a_load_refused_during_a_job() {
        let a: Action = serde_json::from_str(r#"{"action":"reload_resume"}"#).unwrap();
        assert_eq!(a, Action::ReloadResume);
        assert!(check(&a, &idle()).is_ok());
        assert!(
            check(
                &a,
                &Gate {
                    connected: false,
                    ..idle()
                }
            )
            .is_ok()
        );
        assert!(check(&a, &running()).is_err());
    }

    #[test]
    fn action_parses_from_json() {
        let a: Action =
            serde_json::from_str(r#"{"action":"jog","dx":1,"dy":0,"dz":-1,"step":0.1,"feed":500}"#).unwrap();
        assert_eq!(
            a,
            Action::Jog {
                dx: 1,
                dy: 0,
                dz: -1,
                step: 0.1,
                feed: 500.0
            }
        );
    }

    /// GRBL answers no `?` while homing, so the state stays the last Idle: a jog queued then would start on its own
    /// when homing ends, and its 0x85 cancel is ignored outside the Jog state.
    #[test]
    fn check_homing_in_progress_refuses_every_line_but_stop_works() {
        let g = Gate { homing: true, ..idle() };
        for a in [
            Action::Jog {
                dx: 1,
                dy: 0,
                dz: 0,
                step: 1.0,
                feed: 500.0,
            },
            Action::JogStart {
                dx: 1,
                dy: 0,
                dz: 0,
                feed: 500.0,
            },
            Action::Home,
            Action::HomeZ,
            Action::Unlock,
            Action::Zero {
                x: true,
                y: false,
                z: false,
            },
            Action::Goto { to: Goto::Xy0 },
            Action::Probe,
            Action::Mdi { line: "G0 X1".into() },
            Action::Macro { index: 0, name: None },
            Action::CheckMode,
            Action::StartJob { load: 0 },
        ] {
            assert_eq!(check(&a, &g).unwrap_err(), HOMING, "{a:?}");
        }
        for a in [Action::Stop, Action::Pause, Action::JogStop, Action::Reset] {
            assert!(check(&a, &g).is_ok(), "{a:?}");
        }
    }

    /// After ALARM:1/2 GRBL takes no line until a reset, which also clears its serial buffer: a `$H` sent then is
    /// lost, yet would keep the homing indicator on and every move refused until the reset.
    #[test]
    fn check_limit_alarm_refuses_every_line_until_a_reset() {
        let g = Gate {
            state: Kind::Alarm,
            limit_alarm: true,
            ..idle()
        };
        for a in [
            Action::Jog {
                dx: 1,
                dy: 0,
                dz: 0,
                step: 1.0,
                feed: 500.0,
            },
            Action::Home,
            Action::HomeZ,
            Action::Unlock,
            Action::Probe,
            Action::Mdi { line: "$X".into() },
            Action::Macro { index: 0, name: None },
            Action::CheckMode,
        ] {
            assert_eq!(check(&a, &g).unwrap_err(), RESET_FIRST, "{a:?}");
        }
        for a in [Action::Reset, Action::Stop, Action::Disconnect] {
            assert!(check(&a, &g).is_ok(), "{a:?}");
        }
    }

    const LO: [f32; 3] = [-100.0, -50.0, -70.0];
    const HI: [f32; 3] = [300.0, 350.0, 8.0];

    /// A continuous jog asks for up to 400 mm: its target is brought back inside the travel, so it neither runs into
    /// a limit switch ($20=0) nor gets refused whole with error:15 ($20=1).
    #[test]
    fn jog_target_stays_inside_the_travel() {
        let d = jog_deltas([1, 0, 0], 133.0, [290.0, 0.0, 0.0], LO, HI).unwrap();
        assert!((d[0] - 9.99).abs() < 1e-6 && d[1] == 0.0 && d[2] == 0.0, "{d:?}");
        let d = jog_deltas([0, 0, -1], 400.0, [0.0, 0.0, 5.0], LO, HI).unwrap();
        assert!((d[2] + 74.99).abs() < 1e-6, "{d:?}");
        // Far from the edges, the step is untouched.
        assert_eq!(
            jog_deltas([-1, 1, 0], 10.0, [0.0, 0.0, 0.0], LO, HI).unwrap(),
            [-10.0, 10.0, 0.0]
        );
        // Diagonal along an edge: the blocked axis stays, the other one moves.
        let d = jog_deltas([1, -1, 0], 20.0, [0.0, -50.0, 0.0], LO, HI).unwrap();
        assert_eq!(d, [20.0, 0.0, 0.0]);
    }

    #[test]
    fn jog_at_the_end_of_travel_is_refused() {
        let e = jog_deltas([1, 0, 0], 10.0, [299.995, 0.0, 0.0], LO, HI).unwrap_err();
        assert!(e.contains("X+"), "{e}");
        assert!(jog_deltas([0, 0, 1], 1.0, [0.0, 0.0, 8.0], LO, HI).is_err());
    }

    #[test]
    fn goto_work_zero_outside_the_travel_is_refused() {
        assert!(goto_refusal(Goto::Xy0, LO, HI).is_none());
        assert!(goto_refusal(Goto::Z0, LO, HI).is_none());
        let far = [10.0, 5.0, 2.0];
        assert!(goto_refusal(Goto::Xy0, far, [300.0, 350.0, 8.0]).is_some());
        assert!(goto_refusal(Goto::Z0, far, [300.0, 350.0, 8.0]).is_some());
        // Machine Z0 is always inside.
        assert!(goto_refusal(Goto::ZTop, far, far).is_none());
    }

    #[test]
    fn check_reset_refused_while_moving() {
        for state in [Kind::Run, Kind::Moving] {
            let g = Gate { state, ..idle() };
            assert_eq!(check(&Action::Reset, &g).unwrap_err(), RESET_WHILE_MOVING);
        }
        for state in [Kind::Idle, Kind::Alarm, Kind::Hold] {
            assert!(check(&Action::Reset, &Gate { state, ..idle() }).is_ok(), "{state:?}");
        }
    }

    #[test]
    fn check_tool_change_keeps_the_xy_origin_and_refuses_dollar_commands() {
        let g = Gate {
            job_suspended: true,
            ..running()
        };
        let g = Gate { state: Kind::Idle, ..g };
        let mdi = |l: &str| check(&Action::Mdi { line: l.into() }, &g);
        for bad in ["$H", "$RST=#", "$C", "G10 L20 P0 X0", "G92 Y5", "g10l2p1x0"] {
            assert_eq!(mdi(bad).unwrap_err(), DURING_TOOL_CHANGE, "{bad}");
        }
        for good in ["G10 L20 P0 Z0", "G0 Z10", "G91 G0 Z5"] {
            assert!(mdi(good).is_ok(), "{good}");
        }
        for a in [
            Action::Home,
            Action::HomeZ,
            Action::Zero {
                x: true,
                y: false,
                z: false,
            },
            Action::SetWork { axis: 'y', value: 0.0 },
        ] {
            assert_eq!(check(&a, &g).unwrap_err(), DURING_TOOL_CHANGE, "{a:?}");
        }
        assert!(
            check(
                &Action::Zero {
                    x: false,
                    y: false,
                    z: true
                },
                &g
            )
            .is_ok()
        );
        assert!(check(&Action::SetWork { axis: 'Z', value: 10.0 }, &g).is_ok());
        assert!(check(&Action::Probe, &g).is_ok());
    }

    #[test]
    fn check_machine_coordinates_need_homing() {
        let ztop = Action::Goto { to: Goto::ZTop };
        assert_eq!(check(&ztop, &idle()).unwrap_err(), NOT_HOMED);
        let z_homed = Gate {
            homed: [false, false, true],
            ..idle()
        };
        assert!(check(&ztop, &z_homed).is_ok());
        let mdi = |l: &str, g: &Gate| check(&Action::Mdi { line: l.into() }, g);
        assert!(mdi("G53 G0 Z0", &z_homed).is_ok());
        assert_eq!(mdi("G53 G0 X0 Y0", &z_homed).unwrap_err(), NOT_HOMED);
        assert!(mdi("G0 X0 Y0", &idle()).is_ok());
    }

    #[test]
    fn check_mdi_refuses_lines_grbl_cannot_hold() {
        let long = format!("G1 X{} F100", "1".repeat(80));
        assert!(
            check(&Action::Mdi { line: long }, &idle())
                .unwrap_err()
                .contains("trop longue")
        );
        let comment = format!("G0 Z5 ({})", "x".repeat(100));
        assert!(check(&Action::Mdi { line: comment }, &idle()).is_ok());
    }

    #[test]
    fn check_grid_probing_needs_the_program_an_idle_machine_and_an_open_probe() {
        let grid = Action::ProbeGrid { load: 0 };
        assert!(check(&grid, &idle()).is_ok());
        assert!(check(&Action::CheckFlatness { load: 0 }, &idle()).is_ok());
        let unloaded = Gate {
            job_loaded: false,
            ..idle()
        };
        assert_eq!(check(&grid, &unloaded).unwrap_err(), NO_PCB);
        assert!(
            check(&Action::ProbeGrid { load: 3 }, &idle())
                .unwrap_err()
                .contains("a changé")
        );
        let touching = Gate {
            probe_contact: true,
            ..idle()
        };
        assert!(check(&grid, &touching).unwrap_err().contains("touche déjà"));
        assert!(
            check(
                &grid,
                &Gate {
                    check_mode: true,
                    ..idle()
                }
            )
            .is_err()
        );
        assert!(check(&grid, &running()).is_err());
        let suspended = Gate {
            job_suspended: true,
            ..running()
        };
        assert!(
            check(
                &grid,
                &Gate {
                    state: Kind::Idle,
                    ..suspended
                }
            )
            .is_err(),
            "pas pendant un M6"
        );
        assert!(check(&Action::SetLeveling { on: true }, &running()).is_err());
        assert!(check(&Action::ClearMap, &idle()).is_ok());
    }
}
