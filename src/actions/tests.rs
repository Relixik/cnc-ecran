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

/// The web sends the jog step and feed as numbers: a negative step would move against the button's direction,
/// a huge one is unbounded when the travel is unknown, and a direction of 5 would multiply the step.
#[test]
fn check_jog_refuses_values_the_screen_cannot_send() {
    let jog = |dx: i8, step: f64, feed: f64| Action::Jog {
        dx,
        dy: 0,
        dz: 0,
        step,
        feed,
    };
    assert!(check(&jog(1, 10.0, 1000.0), &idle()).is_ok());
    assert!(check(&jog(-1, 0.001, 1000.0), &idle()).is_ok());
    assert!(check(&jog(1, 400.0, 1000.0), &idle()).is_ok());
    for bad in [
        jog(1, -10.0, 1000.0),
        jog(1, 0.0, 1000.0),
        jog(1, 401.0, 1000.0),
        jog(1, f64::NAN, 1000.0),
        jog(1, 10.0, 0.0),
        jog(1, 10.0, -100.0),
        jog(1, 10.0, f64::INFINITY),
        jog(5, 10.0, 1000.0),
        jog(0, 10.0, 1000.0),
    ] {
        assert!(check(&bad, &idle()).is_err(), "{bad:?}");
    }
    let start = |dz: i8, feed: f64| Action::JogStart {
        dx: 0,
        dy: 0,
        dz,
        feed,
        hold: 0,
    };
    assert!(check(&start(-1, 300.0), &idle()).is_ok());
    assert!(check(&start(-1, -300.0), &idle()).is_err());
    assert!(check(&start(-2, 300.0), &idle()).is_err());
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
    // 79 useful characters, as at the console: GRBL gets the line without its comment and spaces.
    let long_comment = "G53 G0 Z-1 (remonte tout en haut de la course avant de deplacer X et Y vers le zero)";
    assert!(set(vec![m("Haut", &[long_comment])]).is_ok());
    assert!(set(vec![m("Long", &[&format!("G0 X{}", "1".repeat(80))])]).is_err());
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

/// A new tool gets a new Z zero: the rest of the program may now leave the travel.
#[test]
fn check_out_of_limits_blocks_the_tool_change_resume() {
    let suspended = Gate {
        state: Kind::Idle,
        job_suspended: true,
        ..running()
    };
    assert!(check(&Action::ResumeToolChange, &suspended).is_ok());
    let e = check(
        &Action::ResumeToolChange,
        &Gate {
            out_of_limits: true,
            ..suspended
        },
    )
    .unwrap_err();
    assert_eq!(e, RESUME_OUT_OF_LIMITS);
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
        home_z: true,
        ..idle()
    };
    assert!(check(&Action::HomeZ, &g).is_ok());
    assert!(check(&Action::Unlock, &g).is_ok());
    assert!(check(&Action::Unlock, &idle()).is_err());
}

/// Stock GRBL 1.1h is built without single-axis homing: `$HZ` answers error:3 and leaves GRBL stuck in the
/// homing state. It is sent only when `$I` lists the `H` option.
#[test]
fn check_z_homing_needs_the_firmware_option() {
    let e = check(&Action::HomeZ, &idle()).unwrap_err();
    assert!(e.contains("$I"), "{e}");
    let g = Gate { home_z: true, ..idle() };
    assert!(check(&Action::HomeZ, &g).is_ok());
    assert!(check(&Action::Home, &idle()).is_ok());
}

#[test]
fn jog_guard_expires_after_500ms() {
    let t0 = Instant::now();
    let mut g = JogGuard::default();
    g.start(t0, 1);
    assert!(!g.expired(t0 + Duration::from_millis(400)));
    assert!(g.expired(t0 + Duration::from_millis(501)));
    assert!(!g.expired(t0 + Duration::from_millis(600)));
}

#[test]
fn jog_guard_keep_extends() {
    let t0 = Instant::now();
    let mut g = JogGuard::default();
    g.start(t0, 1);
    g.keep(t0 + Duration::from_millis(400), 1);
    assert!(!g.expired(t0 + Duration::from_millis(800)));
    assert!(g.expired(t0 + Duration::from_millis(901)));
}

#[test]
fn jog_guard_stop_disarms() {
    let t0 = Instant::now();
    let mut g = JogGuard::default();
    g.start(t0, 1);
    g.stop();
    assert!(!g.expired(t0 + Duration::from_secs(5)));
}

#[test]
fn jog_guard_keep_without_start_does_nothing() {
    let t0 = Instant::now();
    let mut g = JogGuard::default();
    g.keep(t0, 1);
    assert!(!g.expired(t0 + Duration::from_secs(5)));
}

/// Browser A still holds a finished jog and renews it; browser B starts another one, then loses the Wi-Fi. A's
/// renewals must not keep B's jog alive.
#[test]
fn jog_guard_ignores_the_renewals_of_another_hold() {
    let t0 = Instant::now();
    let ms = Duration::from_millis;
    let mut g = JogGuard::default();
    g.start(t0, 1);
    g.start(t0 + ms(1000), 2);
    g.keep(t0 + ms(1400), 1);
    assert!(g.expired(t0 + ms(1600)));
}

/// The hold id comes with the start and every renewal; a page cached before it sends none (0).
#[test]
fn jog_hold_id_parses_from_json() {
    let a: Action = serde_json::from_str(r#"{"action":"jog_keep","hold":7}"#).unwrap();
    assert_eq!(a, Action::JogKeep { hold: 7 });
    let a: Action = serde_json::from_str(r#"{"action":"jog_keep"}"#).unwrap();
    assert_eq!(a, Action::JogKeep { hold: 0 });
    let a: Action = serde_json::from_str(r#"{"action":"jog_start","dx":1,"dy":0,"dz":0,"feed":500,"hold":7}"#).unwrap();
    assert!(matches!(a, Action::JogStart { hold: 7, .. }), "{a:?}");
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
    let a: Action = serde_json::from_str(r#"{"action":"jog","dx":1,"dy":0,"dz":-1,"step":0.1,"feed":500}"#).unwrap();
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

/// The jog line writes F as a whole number: a speed under 1 mm/min from the web would become `F0` (error:22).
#[test]
fn jog_speed_under_1_mm_min_is_refused() {
    let jog = |feed| Action::Jog {
        dx: 1,
        dy: 0,
        dz: 0,
        step: 1.0,
        feed,
    };
    let start = |feed| Action::JogStart {
        dx: 1,
        dy: 0,
        dz: 0,
        feed,
        hold: 0,
    };
    for a in [jog(0.4), jog(0.99), start(0.4)] {
        assert!(check(&a, &idle()).is_err(), "{a:?}");
    }
    assert!(check(&jog(1.0), &idle()).is_ok());
}

/// The web dead-man is one for all browsers: a second continuous jog queued behind the first one would let its
/// renewals keep the first alive after that browser lost the Wi-Fi. A step jog may still queue up.
#[test]
fn a_continuous_jog_starts_at_rest_only() {
    let moving = Gate {
        state: Kind::Moving,
        ..idle()
    };
    let start = Action::JogStart {
        dx: 1,
        dy: 0,
        dz: 0,
        feed: 1000.0,
        hold: 0,
    };
    assert!(check(&start, &idle()).is_ok());
    assert!(check(&start, &moving).is_err());
    let step = Action::Jog {
        dx: 1,
        dy: 0,
        dz: 0,
        step: 1.0,
        feed: 1000.0,
    };
    assert!(check(&step, &moving).is_ok());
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
            hold: 0,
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
    // Closing the port would leave homing without STOP; a load would hold the thread STOP runs on.
    for a in [
        Action::Disconnect,
        Action::Connect { port: "COM3".into() },
        Action::LoadFile { path: "a.nc".into() },
        Action::ReloadResume,
        Action::Surfacing,
    ] {
        assert!(check(&a, &g).is_err(), "{a:?}");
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

/// Closing the port during a G0 or a macro leaves the move running with no STOP on the screen.
#[test]
fn check_disconnect_refused_while_moving() {
    let connect = Action::Connect { port: "COM3".into() };
    for state in [Kind::Run, Kind::Moving] {
        let g = Gate { state, ..idle() };
        assert_eq!(check(&Action::Disconnect, &g).unwrap_err(), DISCONNECT_WHILE_MOVING);
        assert_eq!(check(&connect, &g).unwrap_err(), DISCONNECT_WHILE_MOVING);
    }
    for state in [Kind::Idle, Kind::Alarm, Kind::Hold] {
        assert!(
            check(&Action::Disconnect, &Gate { state, ..idle() }).is_ok(),
            "{state:?}"
        );
        assert!(check(&connect, &Gate { state, ..idle() }).is_ok(), "{state:?}");
    }
    let offline = Gate {
        connected: false,
        ..Default::default()
    };
    assert!(check(&connect, &offline).is_ok());
}

/// Right after a zero, the last report still holds the old position and WCO: a probe target or a travel check
/// computed from it is wrong.
#[test]
fn check_probes_and_gotos_wait_for_the_new_origin() {
    let g = Gate {
        origin_settling: true,
        ..idle()
    };
    for a in [
        Action::Probe,
        Action::ProbeGrid { load: 0 },
        Action::CheckFlatness { load: 0 },
        Action::Goto { to: Goto::Xy0 },
        Action::Goto { to: Goto::Z0 },
    ] {
        assert_eq!(check(&a, &g).unwrap_err(), ORIGIN_SETTLING, "{a:?}");
        assert!(
            check(
                &a,
                &Gate {
                    homing_off: true,
                    ..idle()
                }
            )
            .is_ok(),
            "{a:?}"
        );
    }
}

/// With a valid map, a Z zero adds the map height found with the last reported origin: just after an X/Y zero, that
/// origin is the old one and Z0 would be off by the map's height there.
#[test]
fn check_z_zeros_wait_for_the_new_origin_with_a_map() {
    let g = Gate {
        origin_settling: true,
        map_valid: true,
        ..idle()
    };
    for a in [
        Action::Zero {
            x: false,
            y: false,
            z: true,
        },
        Action::Zero {
            x: true,
            y: true,
            z: true,
        },
        Action::SetWork { axis: 'z', value: 0.0 },
    ] {
        assert_eq!(check(&a, &g).unwrap_err(), ORIGIN_SETTLING, "{a:?}");
        let no_map = Gate { map_valid: false, ..g };
        assert!(check(&a, &no_map).is_ok(), "{a:?}");
    }
    let xy = Action::Zero {
        x: true,
        y: true,
        z: false,
    };
    assert!(check(&xy, &g).is_ok());
    assert!(check(&Action::SetWork { axis: 'X', value: 0.0 }, &g).is_ok());
}

#[test]
fn check_tool_change_keeps_the_xy_origin_and_refuses_dollar_commands() {
    let g = Gate {
        job_suspended: true,
        ..running()
    };
    let g = Gate { state: Kind::Idle, ..g };
    let mdi = |l: &str| check(&Action::Mdi { line: l.into() }, &g);
    for bad in [
        "$H",
        "$RST=#",
        "$C",
        "G10 L20 P0 X0",
        "G92 Y5",
        "g10l2p1x0",
        "G55",
        "g59 G0 Z5",
        // G92.1 clears the X/Y offset without an axis word; M2/M30 put GRBL back in G54.
        "G92.1",
        "M2",
        "m30",
    ] {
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
        Action::Wcs { name: "G55".into() },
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

/// At power-up GRBL sets machine 0 where the machine stands but reloads G54 from its EEPROM: before homing, the work
/// zero is yesterday's offset applied to that point. Going to it waits for the homing of the axes it moves. With
/// `$22=0` homing cannot be done: left to the user (start notice, decision of 2026-12-10).
#[test]
fn going_to_the_work_zero_needs_homing() {
    let xy0 = Action::Goto { to: Goto::Xy0 };
    let z0 = Action::Goto { to: Goto::Z0 };
    assert_eq!(check(&xy0, &idle()).unwrap_err(), GOTO_NOT_HOMED);
    assert_eq!(check(&z0, &idle()).unwrap_err(), GOTO_NOT_HOMED);
    let xy_homed = Gate {
        homed: [true, true, false],
        ..idle()
    };
    assert!(check(&xy0, &xy_homed).is_ok());
    assert_eq!(check(&z0, &xy_homed).unwrap_err(), GOTO_NOT_HOMED);
    let off = Gate {
        homing_off: true,
        ..idle()
    };
    assert!(check(&xy0, &off).is_ok());
    assert!(check(&z0, &off).is_ok());
}

/// G28 and G30 go to a position stored in machine coordinates: the named axes, or all three without an axis word.
#[test]
fn check_g28_g30_need_homing_like_g53() {
    let mdi = |l: &str, g: &Gate| check(&Action::Mdi { line: l.into() }, g);
    let z_homed = Gate {
        homed: [false, false, true],
        ..idle()
    };
    assert_eq!(mdi("G28", &z_homed).unwrap_err(), NOT_HOMED);
    assert_eq!(mdi("G30 X0", &z_homed).unwrap_err(), NOT_HOMED);
    assert!(mdi("G28 G91 Z0", &z_homed).is_ok());
    assert!(
        mdi(
            "G28",
            &Gate {
                homed: [true; 3],
                ..idle()
            }
        )
        .is_ok()
    );
    assert!(mdi("G28.1", &idle()).is_ok(), "stores the position, moves nothing");
}

/// With homing off ($22=0), « fais l'origine » cannot be followed: the refusal says why.
#[test]
fn check_machine_coordinates_with_homing_off_say_so() {
    let off = Gate {
        homing_off: true,
        ..idle()
    };
    assert_eq!(check(&Action::Goto { to: Goto::ZTop }, &off).unwrap_err(), HOMING_OFF);
    assert_eq!(
        check(
            &Action::Mdi {
                line: "G53 G0 Z-1".into()
            },
            &off
        )
        .unwrap_err(),
        HOMING_OFF
    );
}

/// Typed in the console, `$HZ` on a firmware without single-axis homing leaves GRBL stuck in the homing state.
#[test]
fn check_single_axis_homing_typed_needs_the_firmware_option() {
    let mdi = |l: &str, g: &Gate| check(&Action::Mdi { line: l.into() }, g);
    for l in ["$HZ", "$hx", " $HY"] {
        assert_eq!(mdi(l, &idle()).unwrap_err(), NO_HOME_Z, "{l}");
    }
    assert!(mdi("$H", &idle()).is_ok());
    assert!(mdi("$HZ", &Gate { home_z: true, ..idle() }).is_ok());
    assert!(starts_homing(" $hz") && starts_homing("$H") && !starts_homing("G0 X0"));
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

/// In check mode ($C) GRBL does not move and takes each probe target as reached, but G10, G28.1 and G30.1 still
/// write the EEPROM (`gcode.c`): a dry run of a probe sequence would leave Z0 where the probe never went.
#[test]
fn check_mode_refuses_lines_that_write_the_eeprom() {
    let test = Gate {
        check_mode: true,
        state: Kind::Other,
        ..idle()
    };
    let mdi = |l: &str| Action::Mdi { line: l.into() };
    for l in ["G10 L20 P0 Z15.35", "g10l2p1x0", "G28.1", "G30.1"] {
        assert!(check(&mdi(l), &test).is_err(), "{l}");
        assert!(check(&mdi(l), &idle()).is_ok(), "{l} hors mode test");
    }
    assert!(check(&mdi("G38.2 Z-10 F20"), &test).is_ok());
    // « Machine occupée » would make the user wait for nothing: the state stays Check.
    assert!(check(&Action::Probe, &test).is_err_and(|e| e.contains("mode test")));
    for a in [
        Action::Jog {
            dx: 1,
            dy: 0,
            dz: 0,
            step: 1.0,
            feed: 500.0,
        },
        Action::Zero {
            x: true,
            y: false,
            z: false,
        },
        Action::Home,
        Action::ProbeGrid { load: 0 },
    ] {
        assert!(check(&a, &test).is_err_and(|e| e.contains("mode test")), "{a:?}");
    }
    let job = ["G21", "G0 X10", "G28.1"].map(String::from);
    assert!(check_mode_job_refusal(&job).is_some());
    assert!(check_mode_job_refusal(&job[..2]).is_none());
}

/// A GRBL reset (STOP, reconnection) clears G92 and G43.1 without a word, and the next job would run from the G54
/// zero: the console and macros refuse them. G10 L20 (kept in EEPROM), G92.1 and G49 (clearing) stay allowed.
#[test]
fn offsets_a_reset_clears_are_refused_by_hand() {
    let mdi = |l: &str| check(&Action::Mdi { line: l.into() }, &idle());
    for bad in ["G92 X0 Y0 Z0", "g92z0", "G43.1 Z0.1", "$N0=G92Z0", "$N1=G43.1Z1"] {
        assert_eq!(mdi(bad).unwrap_err(), VOLATILE_OFFSET, "{bad}");
    }
    for good in ["G10 L20 P0 X0 Y0 Z0", "G92.1", "G49"] {
        assert!(mdi(good).is_ok(), "{good}");
    }
    let macros = vec![MacroDef {
        name: "Zero".into(),
        commands: vec!["G0 Z5".into(), "G92 X0 Y0".into()],
    }];
    let err = check(&Action::SetMacros { macros }, &idle()).unwrap_err();
    assert!(err.contains(VOLATILE_OFFSET), "{err}");
}

/// GRBL clears G92 and G43.1 on every reset (STOP, reconnect): a zero typed that way vanishes before a resume and
/// the rest cuts as deep as the tool length difference. The persistent G10 L20 stays allowed.
#[test]
fn offsets_lost_on_reset_are_refused_by_hand() {
    let suspended = Gate {
        state: Kind::Idle,
        job_suspended: true,
        ..running()
    };
    let mdi = |l: &str| Action::Mdi { line: l.into() };
    for l in ["G92 Z0", "g92x0y0z0", "G43.1 Z5", "G0 G43.1 Z-8"] {
        assert_eq!(check(&mdi(l), &idle()).unwrap_err(), VOLATILE_OFFSET, "{l}");
        assert!(check(&mdi(l), &suspended).is_err(), "{l} pendant M6");
    }
    for l in ["G10 L20 P0 Z0", "G92.1", "G49", "G0 Z5"] {
        assert!(check(&mdi(l), &idle()).is_ok(), "{l}");
    }
}

/// A height map is relative to the Z0 the grid set on its reference point. ZÉRO Z and PALPER Z add the map height
/// under the bit; a Z zero typed in the console or a macro would not, and shift every leveled depth by h(x, y).
#[test]
fn a_valid_map_refuses_z_origin_lines_typed_by_hand() {
    let mapped = Gate {
        map_valid: true,
        ..idle()
    };
    let mdi = |l: &str| Action::Mdi { line: l.into() };
    for l in ["G10 L20 P0 Z0", "G10L2P1Z-40", "G92 Z0", "G92.1", "G43.1 Z0.1"] {
        assert_eq!(check(&mdi(l), &mapped).unwrap_err(), MAP_Z_ORIGIN, "{l}");
    }
    for l in ["G10 L20 P0 Z0", "G10L2P1Z-40", "G92.1"] {
        assert!(check(&mdi(l), &idle()).is_ok(), "{l} sans carte");
    }
    for l in ["G10 L20 P0 X0 Y0", "G0 Z5", "G38.2 Z-2 F20"] {
        assert!(check(&mdi(l), &mapped).is_ok(), "{l}");
    }
}

/// Loading a file parses it on the UI thread, which also handles the jog release and the web dead-man: a big file
/// loaded while the machine moves would delay the stop by the length of the load.
#[test]
fn no_load_while_the_machine_moves() {
    let load = Action::LoadFile { path: "a.nc".into() };
    for state in [Kind::Moving, Kind::Run] {
        let g = Gate { state, ..idle() };
        for a in [&load, &Action::ReloadResume, &Action::Surfacing] {
            assert!(check(a, &g).is_err(), "{a:?} en {state:?}");
        }
    }
    for state in [Kind::Idle, Kind::Hold, Kind::Alarm] {
        assert!(check(&load, &Gate { state, ..idle() }).is_ok(), "{state:?}");
    }
    let off = Gate {
        connected: false,
        state: Kind::Disconnected,
        ..idle()
    };
    assert!(check(&load, &off).is_ok());
}

/// The work offset GRBL reports includes the tool offset: a G43.1 typed by hand, then a G49 in the safety line of
/// a program (allowed in files), would cut lower than the travel check saw. No screen button uses G43.1.
#[test]
fn a_tool_offset_typed_by_hand_is_refused() {
    let mdi = |l: &str| Action::Mdi { line: l.into() };
    for l in ["G43.1 Z5", "G43.1Z-0.2", "G90 G43.1 Z1"] {
        let e = check(&mdi(l), &idle()).unwrap_err();
        assert!(e.contains("G43.1"), "{l}: {e}");
    }
    assert!(check(&mdi("G49"), &idle()).is_ok());
}

/// Indexes come straight from the web's JSON: the label of an accepted action must not overflow (debug panic).
#[test]
fn label_takes_any_index() {
    let m = Action::Macro {
        index: usize::MAX,
        name: None,
    };
    assert!(label(&m).starts_with("macro"));
    let r = Action::ResumeAt {
        line: usize::MAX,
        load: 0,
    };
    assert!(label(&r).starts_with("reprise"));
}

/// With a relay, the router runs on GRBL's M3: once the port is closed, nothing on the screen could stop it.
#[test]
fn check_disconnect_refused_while_the_spindle_runs() {
    let g = Gate {
        spindle_on: true,
        ..idle()
    };
    assert_eq!(check(&Action::Disconnect, &g).unwrap_err(), SPINDLE_BEFORE_CLOSING);
    let connect = Action::Connect { port: "COM3".into() };
    assert_eq!(check(&connect, &g).unwrap_err(), SPINDLE_BEFORE_CLOSING);
    assert!(check(&Action::SpindleOff, &g).is_ok());
}
