//! Machine actions shared by the touchscreen and the web UI, and the guard rules that decide
//! whether an action is allowed in the current machine state.
//!
//! The rules mirror the `enabled:` conditions of the screen buttons (`ui/main.slint`), so both
//! interfaces obey the same guards. User-facing messages are French.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::grbl::Kind;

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

/// GRBL runs `!`, `~`, `?`, 0x18 and every byte >= 0x80 as real-time commands wherever they appear,
/// and a line break would desync the link's character counting.
fn forbidden_char(line: &str) -> bool {
    line.bytes().any(|b| !(0x20..0x7f).contains(&b) || b"!~?".contains(&b))
}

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

pub const OUT_OF_LIMITS: &str = "Programme hors des limites : voir l'avertissement orange";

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
        Connect { .. } => ok(!g.job_running),
        Disconnect | Reset => ok(g.connected && !g.job_running),
        Jog { .. } | JogStart { .. } => ok(manual && matches!(g.state, Kind::Idle | Kind::Moving)),
        JogKeep | JogStop | Stop => ok(g.connected),
        Override { byte } if !(0x90..=0x9D).contains(byte) => Err("Commande temps réel refusée".into()),
        Override { .. } => ok(g.connected),
        // GRBL accepts homing in alarm; the screen offers $HZ in that state.
        Home | HomeZ => ok(manual && matches!(g.state, Kind::Idle | Kind::Alarm)),
        Unlock => ok(manual && g.state == Kind::Alarm),
        Zero { .. } | SetWork { .. } | Goto { .. } | Wcs { .. } | SpindleOn { .. } | Macro { .. } => ok(manual && idle),
        Probe if g.probe_contact => Err("La sonde touche déjà : vérifie la pince".into()),
        Probe => ok(manual && idle),
        Mdi { line } if forbidden_char(line) => Err(FORBIDDEN_CHAR.into()),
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
        SetSetting { .. } => "réglage modifié".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grbl::Kind;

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
        assert!(e.contains("hors des limites"));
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
}
