//! Machine actions shared by the touchscreen and the web UI, and the guard rules that decide
//! whether an action is allowed in the current machine state.
//!
//! The rules mirror the `enabled:` conditions of the screen buttons (`ui/main.slint`), so both
//! interfaces obey the same guards. User-facing messages are French.

use std::path::PathBuf;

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
    Macro {
        index: usize,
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
    StartJob,
    /// Line index, 0-based.
    ResumeAt {
        line: usize,
    },
    ResumeToolChange,
    SetSetting {
        field: SettingField,
        value: f64,
    },
}

/// Machine and job state the guards look at.
#[derive(Clone, Copy, Default, Debug)]
pub struct Gate {
    pub connected: bool,
    pub job_running: bool,
    pub job_suspended: bool,
    pub job_loaded: bool,
    pub state: Kind,
    pub check_mode: bool,
    pub probe_contact: bool,
    pub out_of_limits: bool,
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
        // GRBL accepte la prise d'origine en alarme ; l'écran propose $HZ dans cet état.
        Home | HomeZ => ok(manual && matches!(g.state, Kind::Idle | Kind::Alarm)),
        Unlock => ok(manual && g.state == Kind::Alarm),
        Zero { .. } | SetWork { .. } | Goto { .. } | Wcs { .. } | SpindleOn { .. } | Macro { .. } => ok(manual && idle),
        Probe if g.probe_contact => Err("La sonde touche déjà : vérifie la pince".into()),
        Probe => ok(manual && idle),
        SpindleOff | Mdi { .. } => ok(manual),
        Pause | Resume => ok(g.connected && matches!(g.state, Kind::Run | Kind::Hold | Kind::Moving)),
        CheckMode => ok(g.connected && !g.job_running && (idle || g.check_mode)),
        LoadFile { .. } => ok(!g.job_running),
        StartJob | ResumeAt { .. } if !g.job_loaded => Err("Aucun programme chargé".into()),
        StartJob | ResumeAt { .. } if g.out_of_limits => Err(OUT_OF_LIMITS.into()),
        StartJob => ok(g.connected && (idle || g.check_mode) && !g.job_running),
        ResumeAt { .. } => ok(g.connected && idle && !g.job_running && !g.check_mode),
        ResumeToolChange => ok(g.job_suspended && idle),
        SetSetting { .. } => Ok(()),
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
        Macro { index } => format!("macro n° {}", index + 1),
        Override { .. } => "correction de vitesse".into(),
        Pause => "PAUSE".into(),
        Resume => "REPRISE".into(),
        Stop => "STOP".into(),
        Reset => "réinitialisation".into(),
        CheckMode => "mode test".into(),
        LoadFile { path } => format!("{} chargé", path.file_name().unwrap_or_default().to_string_lossy()),
        StartJob => "lancement de l'usinage".into(),
        ResumeAt { line } => format!("reprise à la ligne {}", line + 1),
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
    fn check_stop_pause_always_allowed_while_running() {
        for a in [Action::Stop, Action::Pause, Action::Override { byte: 0x91 }] {
            assert!(check(&a, &running()).is_ok(), "{a:?}");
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
            Action::StartJob,
            Action::Macro { index: 0 },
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
        assert!(check(&Action::StartJob, &g).is_err());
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
    fn check_out_of_limits_blocks_start() {
        let e = check(
            &Action::StartJob,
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
