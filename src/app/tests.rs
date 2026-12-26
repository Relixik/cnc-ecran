use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::VecModel;

use crate::actions::{self, Action, Goto};
use crate::job::gcode::MachineMove;
use crate::job::toolpath::{self, Kinematics};

use super::format::fmt_ago;
use super::job::{
    ResumeOffer, axis_range, inch_report_text, job_summary, limits_text, machine_text, resume_offer, soft_limits_text,
    text_hash, tool_change_text, travel_warning, wcs_reset_text, wcs_text,
};
use super::perform::{
    JOG_SETTLING, cancel_jog, capped_feed, cont_dist, forget_pad_jog, free_step, gate_state, goto_line, jog_from,
    jog_line, jog_queued, jog_report, jog_stop, pause, probe_depth, probe_retract, resume_raise, screen_command,
    set_origin_line, tool_change_raise, zero_line,
};
use super::publish::{connected_msg, probe_summary};
use super::settings_view::edit_title;
use super::{App, Travel};
use crate::leveling::heightmap::{Grid, Map};

/// A program in inches (G20): the dimensions shown are in mm, like the toolpath.
#[test]
fn job_summary_follows_program_units() {
    let lines: Vec<String> = ["G20 G90", "G0 X0 Y0 Z0.2", "G1 Z-0.1 F10", "X2 Y1"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (short, bounds) = job_summary(&toolpath::parse_from(&lines, [0.0; 3]), lines.len());
    assert!(
        short.starts_with("51 × 25 × 8 mm") && short.contains("Z mini -2.5"),
        "{short}"
    );
    assert!(bounds.contains("X 0.0 → 50.8"), "{bounds}");
    let (short, _) = job_summary(&toolpath::parse_from(&[], [0.0; 3]), 0);
    assert_eq!(short, "0 lignes");
}

/// The limits check uses the active work offset: a program that switches to another one would be checked
/// against the wrong origin.
#[test]
fn program_in_another_work_system_is_flagged() {
    let used = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let t = wcs_text(&used(&["G54"]), "G55");
    assert!(t.contains("G54") && t.contains("G55"), "{t}");
    assert!(wcs_text(&used(&["G55"]), "G55").is_empty());
    assert!(wcs_text(&[], "G55").is_empty());
    assert!(!wcs_text(&used(&["G55", "G56"]), "G55").is_empty());
    // Active system not read yet ($G): nothing to compare.
    assert!(wcs_text(&used(&["G54"]), "").is_empty());
}

/// Every GRBL restart (reconnect, STOP) brings the work system back to G54: zeros set in G55 no longer apply, even
/// for a program that names no work system.
#[test]
fn work_system_lost_on_a_restart_is_flagged() {
    let t = wcs_reset_text("G55", "G54");
    assert!(t.contains("G55") && t.contains("G54"), "{t}");
    assert!(wcs_reset_text("", "G54").is_empty());
    assert!(wcs_reset_text("G55", "G55").is_empty());
    // Active system not read yet ($G).
    assert!(wcs_reset_text("G55", "").is_empty());
}

/// The 4040-PRO MAX router has its own power switch: M5 does not stop it, so the banner must not say it stopped.
#[test]
fn tool_change_banner_asks_to_switch_the_router_off() {
    let t = tool_change_text(Some(2), 120);
    assert!(t.contains("T2") && t.contains("ligne 120"), "{t}");
    assert!(t.contains("interrupteur"), "{t}");
    assert!(!t.contains("Broche arrêtée"), "{t}");
}

#[test]
fn jog_feed_is_capped_by_the_slowest_moving_axis() {
    let rates = [3000.0, 2500.0, 1000.0];
    assert_eq!(capped_feed(1, 0, 0, 3000.0, rates), 3000.0);
    assert_eq!(capped_feed(0, 1, 0, 3000.0, rates), 2500.0);
    assert_eq!(capped_feed(0, 0, -1, 3000.0, rates), 1000.0);
    assert_eq!(capped_feed(1, 1, 1, 500.0, rates), 500.0);
    assert_eq!(
        capped_feed(0, 0, 1, 3000.0, [3000.0, 3000.0, 0.0]),
        3000.0,
        "rate unknown"
    );
}

/// Only PALPER Z sets a zero: a G38.2 typed in the console or in a macro just touches. Telling « zéro Z réglé »
/// there would start the job on the old Z0.
#[test]
fn only_the_probe_button_reports_a_zero() {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let (text, err) = super::events::probe_result(&mut a, [100.0, 100.0, -15.0], true).unwrap();
    assert!(!text.contains("zéro Z réglé") && !err, "{text}");
    assert!(!probe_summary(a.probe.as_ref()).0.contains("Z0 réglé"));
    a.probe_zero = Some((6.0, 0.0));
    let (text, _) = super::events::probe_result(&mut a, [100.0, 100.0, -15.0], true).unwrap();
    assert!(text.contains("zéro Z réglé"), "{text}");
    assert!(probe_summary(a.probe.as_ref()).0.contains("Z0 réglé"));
    // The descent of the miss message is the button's, and only for the button.
    a.probe_zero = Some((6.0, 0.0));
    assert!(super::events::probe_alarm(&mut a, 5).contains("6 mm"));
    assert!(!super::events::probe_alarm(&mut a, 5).contains("mm"));
}

/// A STOP during the descent resets GRBL out of the probe without `[PRB]`: the button's run must end there too, or
/// a later G38.2 typed in the console would report « zéro Z réglé » with no G10 sent.
#[test]
fn a_probe_run_ends_on_reset_alarm_refusal_or_disconnect() {
    use crate::machine::link::Ev;
    for ev in [
        Ev::Welcome,
        Ev::Disconnected(None),
        Ev::LineRefused(String::new()),
        Ev::Error(9),
        Ev::Alarm(3),
    ] {
        assert!(super::events::ends_probe(&ev));
    }
    assert!(!super::events::ends_probe(&Ev::Probe([0.0; 3], true)));
    assert!(!super::events::ends_probe(&Ev::Homing(false)));
}

#[test]
fn probe_summary_tells_contact_from_miss() {
    let at = Instant::now();
    assert_eq!(probe_summary(None).1, 0);
    assert_eq!(probe_summary(Some(&(at, Ok((-42.135, true))))).1, 1);
    let (text, kind) = probe_summary(Some(&(at, Err("aucun contact sur 10 mm de descente".into()))));
    assert_eq!(kind, 2);
    assert!(
        text.contains("aucun contact") && text.contains("n'a pas changé"),
        "{text}"
    );
}

#[test]
fn ages_are_relative_and_keypad_titles_show_the_range() {
    assert_eq!(fmt_ago(30), "à l'instant");
    assert_eq!(fmt_ago(5 * 60), "il y a 5 min");
    assert_eq!(fmt_ago(3 * 3600 + 59), "il y a 3 h");
    assert_eq!(fmt_ago(2 * 86_400), "il y a 2 j");
    assert!(edit_title(2).ends_with("de 0.5 à 100"), "{}", edit_title(2));
    assert_eq!(edit_title(20), "Commande G-code à envoyer");
}

/// « Fixer Z » during an M6 of a program in inches: GRBL is still in G20 and would read the value in inches.
#[test]
fn origin_lines_are_in_millimetres() {
    assert_eq!(set_origin_line("Z1.5"), "G21 G10 L20 P0 Z1.5");
}

#[test]
fn free_step_accepts_a_comma_and_rejects_out_of_range() {
    assert_eq!(free_step("2.5"), Ok(2.5));
    assert_eq!(free_step("0,05"), Ok(0.05));
    assert_eq!(free_step("400"), Ok(400.0));
    for bad in ["0", "-1", "0.0001", "401", "", "abc"] {
        assert!(free_step(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn connection_keeps_the_web_server_error_visible() {
    let msg = "Interface web indisponible : port 80 occupé";
    let web = Some(msg);
    assert_eq!(connected_msg(None, false, web, "COM3"), (msg.to_string(), true));
    assert_eq!(
        connected_msg(None, false, None, "COM3"),
        ("Connecté à COM3".to_string(), false)
    );
    let pending = (PathBuf::from("/g/boite.nc"), 42);
    let (text, error) = connected_msg(Some(&pending), false, web, "COM3");
    assert!(
        text.starts_with("Usinage de boite.nc interrompu à la ligne 42") && error,
        "{text}"
    );
}

/// Chaque bouton de l'écran doit tomber sur l'action qui porte son garde-fou : un texte de `ui/` non reconnu
/// deviendrait `Mdi`, permis pendant un déplacement.
#[test]
fn screen_buttons_map_to_guarded_actions() {
    let sources = [
        include_str!("../../ui/main.slint"),
        include_str!("../../ui/pages/console.slint"),
        include_str!("../../ui/pages/dashboard.slint"),
        include_str!("../../ui/pages/files.slint"),
        include_str!("../../ui/pages/job.slint"),
        include_str!("../../ui/pages/leveling.slint"),
        include_str!("../../ui/pages/machine.slint"),
        include_str!("../../ui/pages/probe.slint"),
        include_str!("../../ui/pages/surfacing.slint"),
    ];
    let widgets = include_str!("../../ui/widgets.slint");
    let quoted = |s: &str| s.split('"').skip(1).step_by(2).map(str::to_string).collect::<Vec<_>>();
    let mut commands = Vec::new();
    for slint in sources {
        for (i, l) in slint.lines().enumerate() {
            // `main.slint` relaie le rappel d'une page vers la fenêtre : ce n'est pas un bouton.
            if l.trim_start().starts_with("command(") {
                continue;
            }
            let Some(arg) = l
                .split("root.command(")
                .nth(1)
                .and_then(|r| r.rsplit_once(')'))
                .map(|(a, _)| a)
            else {
                continue;
            };
            if arg.contains("a.name") {
                commands.extend(["X", "Y", "Z"].map(|a| arg.replace("\" + a.name + \"", a).replace('"', "")));
            } else if arg.contains('"') {
                commands.extend(quoted(arg));
            } else {
                // Variable de boucle : ses valeurs sont dans le `for … in [...]` au-dessus, ou dans la liste du
                // widget dont le rappel la transmet (`WcsRow`, propriété `all`).
                let looped = |f: &&str| f.contains(&format!("for {arg} in ["));
                let list = slint
                    .lines()
                    .take(i)
                    .filter(looped)
                    .last()
                    .or_else(|| widgets.lines().find(|f| f.contains("property <[string]> all: [")));
                commands.extend(quoted(list.expect("valeurs de la boucle")));
            }
        }
    }
    assert!(commands.len() > 15, "{commands:?}");
    for c in &commands {
        if let Action::Mdi { .. } = screen_command(c) {
            assert!(["$$", "$#", "$G", "$I"].contains(&c.as_str()), "{c:?} devient Mdi");
        }
    }
}

/// GRBL queues a jog behind the one running: two quick presses near the end of travel must be cut from the
/// first one's target, not from the last status report (up to 200 ms old).
#[test]
fn a_jog_queued_behind_another_starts_at_its_target() {
    let now = Instant::now();
    let pos = [385.0, 0.0, 0.0];
    let first = [395.0, 0.0, 0.0];
    let lo = [0.0f32; 3];
    let hi = [400.0f32, 400.0, 0.0];
    // Sent 50 ms ago, the status still says Idle at 385: the jog is queued behind the first one.
    let from = jog_from(pos, Some((now - Duration::from_millis(50), first)), false, now);
    let d = actions::jog_deltas([1, 0, 0], 10.0, from, lo, hi).unwrap();
    assert!(from[0] + d[0] <= 400.0, "{from:?} + {d:?}");
    // Still jogging, long after the send.
    assert_eq!(
        jog_from(pos, Some((now - Duration::from_secs(3), first)), true, now),
        first
    );
    // Done: the report is the truth again.
    assert_eq!(
        jog_from(pos, Some((now - Duration::from_secs(3), first)), false, now),
        pos
    );
    assert_eq!(jog_from(pos, None, true, now), pos);
}

/// A jog held in the link (behind a `G4 P2`, a long `$$`) runs later, after the 500 ms window and with the reports
/// still saying Idle: the next jog starts from its target too, or both would add up 100 mm past the travel.
#[test]
fn a_jog_held_in_the_link_is_the_start_of_the_next() {
    let mut a = homed_app("VZH", 3, [300.0, 200.0, -10.0]);
    assert!(jog_line(&mut a, [1, 0, 0], 100.0, 2000.0).is_ok());
    let t = Instant::now();
    jog_queued(&mut a, true, t);
    // 0.6 s later, still in the link, still Idle.
    a.jog_target = a.jog_target.map(|(sent, p)| (sent - Duration::from_millis(600), p));
    assert!(jog_line(&mut a, [1, 0, 0], 100.0, 2000.0).is_err());
    // Its `ok` comes 2 s late: GRBL now runs it, the reports take up to 230 ms to show it.
    jog_queued(&mut a, false, Instant::now());
    assert!(jog_line(&mut a, [1, 0, 0], 100.0, 2000.0).is_err());
}

/// GRBL adds a G91 jog to where its own parser stands, which the app only guesses. With the travel known, the pad
/// aims at a machine point inside it (G53): wherever GRBL starts from inside the travel, the move stays inside.
#[test]
fn pad_jogs_aim_at_a_machine_point_inside_the_travel() {
    use crate::machine::grbl::Pos;
    let mut a = homed_app("VZH", 3, [250.0, 200.0, -10.0]);
    a.wco = Pos {
        x: 100.0,
        y: 0.0,
        z: 0.0,
    };
    a.wpos = Some([150.0, 200.0, -10.0]);
    let line = jog_line(&mut a, [1, 0, 0], 100.0, 2000.0).unwrap();
    assert_eq!(line, "$J=G53 G90 G21 X350.000 F2000");
    // A ghost target (a pad jog GRBL refused) 50 mm ahead: the cut from it stays inside the machine travel.
    let mut a = homed_app("VZH", 3, [250.0, 200.0, -10.0]);
    a.jog_target = Some((Instant::now(), [399.99, 200.0, -10.0]));
    let line = jog_line(&mut a, [-1, 0, 0], 400.0, 2000.0).unwrap();
    assert_eq!(line, "$J=G53 G90 G21 X0.010 F2000");
    // Travel unknown: nothing to aim at, the jog stays relative.
    a.homed = [false; 3];
    a.jog_target = None;
    let line = jog_line(&mut a, [-1, 0, 0], 5.0, 2000.0).unwrap();
    assert_eq!(line, "$J=G91 G21 X-5.000 F2000");
}

/// A `$J=` typed in the console or run by a macro has a target the pad does not know: a pad press meanwhile could
/// turn back from where GRBL will be. It waits for the end of that jog.
#[test]
fn a_pad_jog_waits_for_a_jog_it_did_not_send() {
    let mut a = homed_app("VZH", 3, [250.0, 200.0, -10.0]);
    assert!(jog_line(&mut a, [1, 0, 0], 1.0, 2000.0).is_ok());
    forget_pad_jog(&mut a, "G0 X10");
    assert!(a.jog_target.is_some());
    forget_pad_jog(&mut a, "$J=G91X100F500");
    assert!(a.jog_target.is_none());
    a.state = "Jog".into();
    assert!(jog_line(&mut a, [1, 0, 0], 100.0, 2000.0).is_err());
    a.state = "Idle".into();
    assert!(jog_line(&mut a, [1, 0, 0], 100.0, 2000.0).is_ok());
}

/// MDI lines and macros are not checked against the travel: only GRBL's soft limits stop them, and the 4040-PRO
/// ships with `$20=0`. The console says so while they are off.
#[test]
fn console_warns_while_soft_limits_are_off() {
    let mut s = std::collections::BTreeMap::new();
    assert_eq!(soft_limits_text(&s), "", "réglages pas encore lus");
    s.insert(20, "0".to_string());
    let t = soft_limits_text(&s);
    assert!(t.contains("$20=0") && t.contains("macros"), "{t}");
    s.insert(20, "1".to_string());
    assert_eq!(soft_limits_text(&s), "");
}

/// With `$13=1` GRBL reports positions in inches: travel checks, jog clipping and probing read them as mm.
#[test]
fn inch_reports_block_the_start() {
    let mut s = std::collections::BTreeMap::new();
    assert_eq!(inch_report_text(&s), "", "réglages pas encore lus");
    s.insert(13, "1".to_string());
    assert!(inch_report_text(&s).contains("$13=0"));
    s.insert(13, "0".to_string());
    assert_eq!(inch_report_text(&s), "");
}

/// Stock GRBL sets the homing switch at machine 0 and backs off by the pull-off ($27): the travel stops short of
/// the switch on the homing side, else a jog to the end or `G53 G0 Z0` presses it again (ALARM:1 with $21=1).
/// With the origin forced to 0 (`$I` option Z), the switch is already outside the travel.
#[test]
fn travel_stays_off_the_homing_switch() {
    // Z homes up (bit 0 of $23 clear), standard negative space.
    assert_eq!(axis_range(75.0, false, false, 1.0), (-75.0, -1.0));
    // X homes to the negative side: the switch is at -travel.
    assert_eq!(axis_range(400.0, false, true, 1.0), (-399.0, 0.0));
    // Origin forced to 0: positive space on that side, nothing to remove.
    assert_eq!(axis_range(400.0, true, true, 0.0), (0.0, 400.0));
    assert_eq!(axis_range(75.0, false, false, 0.0), (-75.0, 0.0));
}

/// A 4040-PRO MAX connected, 400 × 400 × 78 mm, homed, work offset 0. `opts`: the `$I` build options.
fn homed_app(opts: &str, homing_dir: u32, mpos: [f32; 3]) -> App {
    let (tx, _) = std::sync::mpsc::channel();
    let mut a = App::new(tx, Rc::new(VecModel::default()));
    a.connected = true;
    a.state = "Idle".into();
    a.build_opts = Some(opts.into());
    a.homing_dir = homing_dir;
    a.travel = [Some(400.0), Some(400.0), Some(78.0)];
    a.grbl_settings.insert(22, "1".into());
    a.homed = [true; 3];
    a.has_wco = true;
    a.mpos = mpos;
    a.wpos = Some(mpos);
    a
}

/// Stock GRBL (no `Z` in `$I`) keeps every axis in negative space, whatever `$23`: an axis jogged to its far end
/// (machine 0) must not be taken for a positive one.
#[test]
fn stock_origin_travel_stays_negative_at_machine_zero() {
    let a = homed_app("VH", 3, [-0.01, -200.0, -10.0]);
    let Travel::Known(lo, hi) = super::job::travel(&a) else {
        panic!("travel unknown");
    };
    assert_eq!((lo[0], hi[0]), (-399.0, 0.0));
    // Origin forced to 0: the axes homed to the negative side ($23) are positive.
    let a = homed_app("VZH", 3, [0.01, 200.0, -10.0]);
    let Travel::Known(lo, hi) = super::job::travel(&a) else {
        panic!("travel unknown");
    };
    assert_eq!((lo[0], hi[0], lo[2], hi[2]), (0.0, 400.0, -78.0, 0.0));
}

/// Before `$I` is read, the side of the travel is not guessed from the position: stock GRBL at the far end of an
/// axis (machine 0) would look positive and let a jog run 400 mm into the stop.
#[test]
fn travel_side_before_build_options_ignores_the_position() {
    let mut a = homed_app("VH", 3, [-0.01, -200.0, -10.0]);
    a.build_opts = None;
    let Travel::Known(lo, hi) = super::job::travel(&a) else {
        panic!("travel unknown");
    };
    assert_eq!((lo[0], hi[0]), (-399.0, 0.0));
}

/// During an M6 the resume point is the M6 line: the last segment seen is often a cut before a G53 retract (no
/// segment), and resuming there would cut it again with the new tool.
#[test]
fn the_resume_point_is_the_m6_line_during_a_tool_change() {
    let mut a = homed_app("VZH", 3, [0.0, 0.0, -10.0]);
    let lines: Vec<String> = [
        "G21G90",
        "G0X0Y0Z5",
        "G1Z-1F100",
        "G1X10",
        "G53G0Z-1",
        "M5",
        "T2M6",
        "G0X20",
    ]
    .map(String::from)
    .to_vec();
    a.tp = toolpath::parse_from(&lines, [0.0; 3]);
    a.exec_seg = a.tp.segs.iter().position(|s| s.line == 3).unwrap();
    assert_eq!(super::events::resume_line(&a), 3);
    a.tool_change_line = Some(6);
    assert_eq!(super::events::resume_line(&a), 6);
}

/// The travel check runs again during an M6: the new tool's Z zero can push the program's top past the travel.
/// While the job runs it stays quiet (the zero cannot change then).
#[test]
fn the_travel_is_checked_again_during_a_tool_change() {
    let mut a = homed_app("VZH", 3, [0.0, 0.0, -10.0]);
    let lines: Vec<String> = ["G21G90", "G0Z15", "G1Z-1F100"].map(String::from).to_vec();
    a.tp = toolpath::parse_from(&lines, [0.0, 0.0, -10.0]);
    a.job = Some(("t.nc".into(), lines));
    a.job_running = true;
    a.wco.z = -40.0;
    assert_eq!(travel_warning(&a, true), "");
    // Longer tool: the zero set by the probe is 30 mm higher, Z15 is now past the top of the travel.
    a.wco.z = -10.0;
    assert!(
        travel_warning(&a, true).starts_with("Z :"),
        "{}",
        travel_warning(&a, true)
    );
    assert_eq!(travel_warning(&a, false), "", "running, not suspended");
}

/// A file regenerated in CAM under the same name: the saved line now points into another part of the program, and
/// offering it would skip part of the job without a word.
#[test]
fn the_resume_line_is_offered_only_for_the_same_content() {
    let saved = super::job::parse_resume(&format!(
        "fichier=/g/plaque.nc\nligne_fichier=5000\nempreinte={:016x}\n",
        text_hash("G0X1\nG1Z-1\n")
    ));
    let (path, line, hash) = saved.clone().unwrap();
    assert_eq!((path.to_str(), line), (Some("/g/plaque.nc"), 5000));
    let pending = Some((path.clone(), line));
    let offer = |p: &str, text: &str| resume_offer(pending.as_ref(), hash, std::path::Path::new(p), text_hash(text));
    assert_eq!(offer("/g/plaque.nc", "G0X1\nG1Z-1\n"), ResumeOffer::Line(5000));
    assert_eq!(offer("/g/plaque.nc", "G0X2\nG1Z-1\n"), ResumeOffer::Changed);
    assert_eq!(offer("/g/autre.nc", "G0X1\nG1Z-1\n"), ResumeOffer::None);
    // Without a fingerprint, the line is offered.
    let bare = super::job::parse_resume("fichier=/g/plaque.nc\nligne_fichier=7\n").unwrap();
    assert_eq!(bare.2, None);
    assert_eq!(
        resume_offer(Some(&(bare.0, bare.1)), None, std::path::Path::new("/g/plaque.nc"), 1),
        ResumeOffer::Line(7)
    );
    // `ligne=` (0.1.2 and older) counted the lines without comments: read as a file line, it would shift the resume.
    let old = format!(
        "fichier=/g/plaque.nc\nligne=7\nempreinte={:016x}\n",
        text_hash("G0X1\n")
    );
    assert_eq!(super::job::parse_resume(&old), None);
}

/// The screen's list gives relative paths, the web and the history canonical ones: the same file must get its
/// resume line, and its fingerprint check, whichever way it was opened.
#[test]
fn the_resume_line_follows_the_file_not_the_spelling_of_its_path() {
    let dir = std::path::PathBuf::from(format!("target/cnc-resume-path-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rel = dir.join("plaque.nc");
    std::fs::write(&rel, "G0X1\n").unwrap();
    let canon = rel.canonicalize().unwrap();
    assert_ne!(rel, canon);
    let hash = Some(text_hash("G0X1\n"));
    let pending = Some((rel.clone(), 121));
    assert_eq!(
        resume_offer(pending.as_ref(), hash, &canon, text_hash("G0X1\n")),
        ResumeOffer::Line(121)
    );
    assert_eq!(
        resume_offer(pending.as_ref(), hash, &canon, text_hash("G0X2\n")),
        ResumeOffer::Changed
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Without homing (`$22=0`) the resume raises to the program's top in work Z. A program that clears its clamps with
/// G53/G28/G30 never climbs that high in work Z: the approach would skim the clamps.
#[test]
fn resume_without_homing_refuses_a_program_that_clears_in_machine_z() {
    let mut a = homed_app("VZH", 3, [0.0, 0.0, -1.0]);
    a.grbl_settings.insert(22, "0".into());
    a.homed = [false; 3];
    let prog: Vec<String> = [
        "G21G90",
        "G0X0Y0Z1",
        "G1Z-1F100",
        "G1X10",
        "G53G0Z0",
        "G0X100Y0",
        "G0Z1",
    ]
    .map(String::from)
    .to_vec();
    a.prog_machine = crate::job::gcode::machine_moves(&prog);
    // The G53 sits at line 9 of the file, under comments.
    a.file_lines = vec![1, 2, 3, 4, 9, 10, 11];
    let e = resume_raise(&a, 1.0).unwrap_err();
    assert!(e.contains("ligne 9"), "{e}");
    a.prog_machine = crate::job::gcode::machine_moves(&prog[..4]);
    assert_eq!(resume_raise(&a, 1.0).map(|r| r.line()).as_deref(), Ok("G21 G90 G0 Z1"));
    a.prog_machine = crate::job::gcode::machine_moves(&prog);
    a.homed = [true; 3];
    assert!(resume_raise(&a, 1.0).is_ok(), "homed: G53 to the top");
}

/// Without Z homing, REPRENDRE after an M6 goes back over the clamps at least as high as the program had cleared in
/// machine Z before the M6, not at the work height left by the probe of the new tool.
#[test]
fn tool_change_resume_without_homing_stays_as_high_as_the_m6() {
    let mut a = homed_app("VZH", 3, [0.0, 0.0, -2.0]);
    a.grbl_settings.insert(22, "0".into());
    a.homed = [false; 3];
    let lines: Vec<String> = ["G21G90", "G0Z1", "G1Z-1F100", "G1X10", "G53G0Z-2", "T2M6", "G0X20"]
        .map(String::from)
        .to_vec();
    a.tp = toolpath::parse_from(&lines, [0.0; 3]);
    a.tool_change_z = Some(-2.0);
    // New tool probed lower down: work Z 10 is machine Z -30.
    a.mpos = [0.0, 0.0, -30.0];
    a.wpos = Some([0.0, 0.0, 10.0]);
    assert_eq!(tool_change_raise(&a).line(), "G21 G53 G0 Z-2");
    // The program's top is higher than the M6 point: that one wins, in machine Z.
    a.wpos = Some([0.0, 0.0, -10.0]);
    a.tp = toolpath::parse_from(&["G0Z45".to_string()], [0.0; 3]);
    assert_eq!(tool_change_raise(&a).line(), "G21 G53 G0 Z25");
    a.homed = [true; 3];
    let top = resume_raise(&a, a.tp.max[2]).map(|r| r.line());
    assert_eq!(Ok(tool_change_raise(&a).line()), top, "homed: top of the travel");
}

/// A relative program (G91) moves from where the bit is at start, not where it was at load.
#[test]
fn a_relative_program_is_checked_from_the_position_at_start() {
    let mut a = homed_app("VZH", 3, [0.0, 0.0, -10.0]);
    let lines: Vec<String> = ["G21", "G91", "G1X300F500"].iter().map(|s| s.to_string()).collect();
    a.tp = toolpath::parse_from(&lines, [0.0, 0.0, -10.0]);
    a.job = Some(("rel.nc".into(), lines));
    assert_eq!(super::job::limits_problem(&a), "");
    a.mpos = [200.0, 0.0, -10.0];
    a.wpos = Some(a.mpos);
    super::job::toolpath_from_here(&mut a);
    assert!(
        super::job::limits_problem(&a).starts_with("X :"),
        "{}",
        super::job::limits_problem(&a)
    );
}

/// A program in inches ends with M30: GRBL stays in G20. A hand-written file without G21 is then run in inches, 25.4
/// times larger than checked. Same with a G91 typed in the console. The start is blocked until the mode is set.
#[test]
fn a_program_that_relies_on_the_units_left_by_grbl_is_blocked() {
    let mut a = homed_app("VZH", 3, [200.0, 200.0, -10.0]);
    let load = |a: &mut App, l: &[&str]| {
        let lines: Vec<String> = l.iter().map(|s| s.to_string()).collect();
        a.tp = toolpath::parse_from(&lines, [200.0, 200.0, -10.0]);
        a.prog_open_modes = crate::job::gcode::open_modes(&lines);
        a.job = Some(("main.nc".into(), lines));
    };
    load(&mut a, &["G0X10Y10", "G1Z-1F100"]);
    assert_eq!(super::job::limits_problem(&a), "", "GRBL en mm et en absolu");
    super::job::grbl_modes(&mut a, &["G0", "G54", "G20", "G90"].map(String::from));
    assert!(
        super::job::limits_problem(&a).contains("G21"),
        "{}",
        super::job::limits_problem(&a)
    );
    load(&mut a, &["G21", "G0X10Y10"]);
    assert_eq!(super::job::limits_problem(&a), "", "le programme choisit ses unités");
    super::job::grbl_modes(&mut a, &["G21", "G91"].map(String::from));
    load(&mut a, &["G0X10Y10"]);
    assert!(
        super::job::limits_problem(&a).contains("G90"),
        "{}",
        super::job::limits_problem(&a)
    );
}

/// The modal state is read again after any G-code typed or sent by a macro: a G20 or G91 there changes how the next
/// program runs.
#[test]
fn typed_g_code_reads_the_modal_state_again() {
    use super::perform::rereads_modal;
    for l in ["G91", "G20 G0 X1", "G55", "M3 S1000"] {
        assert!(rereads_modal(l), "{l}");
    }
    for l in ["$H", "$J=G91X1F100", "$X"] {
        assert!(!rereads_modal(l), "{l}");
    }
}

/// « Aller à », « Z en haut » and the zeros send G90 or G21: a G91 or G20 the screen still believed in would
/// refuse the next start for nothing. The modal state is read again after them.
#[test]
fn screen_moves_and_zeros_read_the_modal_state_again() {
    use super::perform::action_rereads_modal;
    for act in [
        Action::Goto { to: Goto::Xy0 },
        Action::Goto { to: Goto::ZTop },
        Action::Zero {
            x: false,
            y: false,
            z: true,
        },
        Action::SetWork { axis: 'Z', value: 1.0 },
        // PALPER Z sends G21 G90 G94.
        Action::Probe,
    ] {
        assert!(action_rereads_modal(&act), "{act:?}");
    }
    assert!(!action_rereads_modal(&Action::Home));
}

/// With `$13=1` the work zero check would compare inches with mm: going to it is refused, « Z en haut » (G53 in mm,
/// travel from the settings) is not.
#[test]
fn going_to_the_work_zero_is_refused_while_grbl_reports_inches() {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    assert_eq!(goto_line(&a, Goto::Xy0).as_deref(), Ok("G90 G0 X0 Y0"));
    a.grbl_settings.insert(13, "1".into());
    for to in [Goto::Xy0, Goto::Z0] {
        assert!(goto_line(&a, to).is_err_and(|e| e.contains("$13=0")), "{to:?}");
    }
    assert!(goto_line(&a, Goto::ZTop).is_ok());
}

/// A board that restarts on its own (no reset from the link) without the homing lock comes back in Idle at machine
/// 0: the origin is lost. A reset at rest keeps the position, and a board locked at start reports Alarm.
#[test]
fn a_restart_that_zeroes_the_position_loses_the_origin() {
    let here = [-120.0, -80.0, -5.0];
    assert!(super::events::lost_at_boot("Idle", here, [0.0; 3]));
    assert!(super::events::lost_at_boot("Alarm", here, here));
    assert!(!super::events::lost_at_boot("Idle", here, here));
    // Homed with the origin forced to 0 and still there: nothing moved.
    assert!(!super::events::lost_at_boot("Idle", [0.0; 3], [0.0; 3]));
}

/// The machine position comes from the last homing: changing the homing side ($23), an axis direction ($3), the
/// steps per mm ($100 to $102) or the travel ($130 to $132: stock GRBL homed to the negative side puts the switch at
/// -travel) leaves it on the old frame. The origin has to be done again.
#[test]
fn a_setting_that_moves_the_frame_drops_the_origin() {
    use super::events::drops_origin;
    assert!(drops_origin(23, Some("0"), "3"));
    assert!(drops_origin(3, Some("0"), "1"));
    assert!(drops_origin(100, Some("800.000"), "400"));
    assert!(drops_origin(130, Some("400"), "420"));
    // Read again after any `$n=`: same value.
    assert!(!drops_origin(23, Some("3"), "3"));
    assert!(!drops_origin(100, Some("800.000"), "800"));
    // First read at connection.
    assert!(!drops_origin(23, None, "3"));
    // Pull-off, speeds: the position stays right.
    assert!(!drops_origin(27, Some("1"), "2"));
    assert!(!drops_origin(110, Some("3000"), "2000"));
}

/// After a cancel the last report was taken in motion, up to 230 ms before: the machine is further on. A jog is cut
/// from a known position only, a report at rest taken after GRBL stopped (the wiki's advice after a cancel).
#[test]
fn a_jog_right_after_a_cancel_waits_for_a_report_at_rest() {
    let mut a = homed_app("VZH", 3, [390.0, 200.0, -10.0]);
    a.state = "Jog".into();
    let t = Instant::now();
    cancel_jog(&mut a, t);
    // Braking report, then an Idle one taken before GRBL could stop.
    jog_report(&mut a, "Jog", t + Duration::from_millis(40));
    jog_report(&mut a, "Idle", t + Duration::from_millis(100));
    assert!(jog_line(&mut a, [1, 0, 0], 5.0, 1000.0).is_err());
    // `events` sets the state from the same report.
    jog_report(&mut a, "Idle", t + Duration::from_millis(200));
    a.state = "Idle".into();
    assert!(jog_line(&mut a, [1, 0, 0], 5.0, 1000.0).is_ok());
}

/// F is the speed along the path: a diagonal moving each axis by the straight distance lasts √2 times longer.
#[test]
fn a_continuous_jog_lasts_8_s_at_most_even_in_diagonal() {
    let feed = 1500.0;
    for dir in [[1, 0, 0], [1, 1, 0], [1, -1, 1]] {
        let d = cont_dist(dir, feed);
        let n = dir.iter().filter(|&&s| s != 0).count() as f64;
        let seconds = d * n.sqrt() / (feed / 60.0);
        assert!((seconds - 8.0).abs() < 1e-9, "{dir:?}: {seconds} s");
    }
}

/// The pad's ARRÊT sits next to « ALLER À… », which are G0 moves (Run): GRBL ignores 0x85 outside a jog, so the
/// button must stop them the safe way. In a jog, 0x85 alone keeps the work offsets a reset would clear.
#[test]
fn pad_stop_also_stops_a_go_to() {
    use crate::machine::link::Cmd;
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let sent = |a: &mut App, state: &str, job: bool| {
        let (tx, rx) = std::sync::mpsc::channel();
        a.tx = tx;
        a.state = state.into();
        a.job_running = job;
        jog_stop(a, Instant::now());
        rx.try_iter().filter(|c| matches!(c, Cmd::Stop)).count()
    };
    assert_eq!(sent(&mut a, "Run", false), 1);
    assert_eq!(sent(&mut a, "Jog", false), 0);
    // A job (or its tool-change pause) is stopped with STOP, not by a jog release.
    assert_eq!(sent(&mut a, "Run", true), 0);
    // Right after « ALLER À », the last report may still say Idle: the G0 must stop all the same.
    a.motion_sent = Some(Instant::now());
    assert_eq!(sent(&mut a, "Idle", false), 1);
    a.motion_sent = None;
    assert_eq!(sent(&mut a, "Idle", false), 0);
}

/// GRBL takes `!` during a jog as a cancel, not a hold: the next jog must not start from the target the cancelled
/// one never reached. Here X stops near 40 on the way to 130; a jog back 100 mm cut from 130 would aim at X -60.
#[test]
fn a_pause_during_a_jog_is_a_cancel() {
    use crate::machine::link::{Cmd, rt};
    let paused = |a: &mut App, t: Instant| {
        let (tx, rx) = std::sync::mpsc::channel();
        a.tx = tx;
        pause(a, t);
        rx.try_iter()
            .map(|c| match c {
                Cmd::Realtime(rt::JOG_CANCEL) => "0x85",
                Cmd::Pause => "!",
                _ => "other",
            })
            .collect::<Vec<_>>()
    };
    let mut a = homed_app("VZH", 3, [30.0, 200.0, -10.0]);
    assert!(jog_line(&mut a, [1, 0, 0], 100.0, 2000.0).is_ok());
    a.state = "Jog".into();
    let t = Instant::now();
    assert_eq!(paused(&mut a, t), ["0x85"]);
    assert_eq!(jog_line(&mut a, [-1, 0, 0], 100.0, 2000.0), Err(JOG_SETTLING.into()));
    a.state = "Idle".into();
    a.wpos = Some([40.0, 200.0, -10.0]);
    jog_report(&mut a, "Idle", t + Duration::from_millis(200));
    let line = jog_line(&mut a, [-1, 0, 0], 100.0, 2000.0).unwrap();
    // 39.99 mm back from 40, at machine X 0.01 (work offset 0).
    assert!(line.contains("X0.010"), "{line}");

    // Just sent, the last report still says Idle: the jog may run, or be over with a G0 typed in the console
    // running after it (GRBL ignores 0x85 outside a jog). Both bytes go.
    assert!(jog_line(&mut a, [1, 0, 0], 5.0, 2000.0).is_ok());
    assert_eq!(paused(&mut a, Instant::now()), ["0x85", "!"]);
    // A fresh report shows that G0.
    let mut a = homed_app("VZH", 3, [30.0, 200.0, -10.0]);
    assert!(jog_line(&mut a, [1, 0, 0], 0.1, 2000.0).is_ok());
    a.state = "Run".into();
    assert_eq!(paused(&mut a, Instant::now()), ["0x85", "!"]);

    // No jog: a « ALLER À… » (Run) or a job is held as before.
    let mut a = homed_app("VZH", 3, [30.0, 200.0, -10.0]);
    a.state = "Run".into();
    assert_eq!(paused(&mut a, Instant::now()), ["!"]);
}

/// With `$13=1` the positions come in inches: the travel cut would read 300 mm as 11.8 and allow 388 mm.
#[test]
fn jogs_are_refused_while_positions_come_in_inches() {
    let mut a = homed_app("VZH", 3, [11.8, 200.0, -10.0]);
    assert!(jog_line(&mut a, [1, 0, 0], 5.0, 1000.0).is_ok());
    a.grbl_settings.insert(13, "1".into());
    let e = jog_line(&mut a, [1, 0, 0], 5.0, 1000.0).unwrap_err();
    assert!(e.contains("$13=0"), "{e}");
}

/// GRBL checks the G38.2 target against the soft limits before moving: past the bottom of the travel it raises
/// ALARM:2 (reset, homing again) even with the plate 5 mm under the bit. The descent stops at the travel.
#[test]
fn probe_descent_stops_at_the_bottom_of_the_travel() {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    assert_eq!(probe_depth(&a), Ok(a.settings.depth));
    let Travel::Known(lo, _) = super::job::travel(&a) else {
        panic!("travel unknown");
    };
    a.wpos = Some([100.0, 100.0, lo[2] + 6.0]);
    let d = probe_depth(&a).unwrap();
    assert!(d < 6.0 && d > 5.9, "{d}");
    a.wpos = Some([100.0, 100.0, lo[2]]);
    assert!(probe_depth(&a).is_err());
    // The cut reads the position: in inches it would be wrong.
    a.wpos = Some([100.0, 100.0, -10.0]);
    a.grbl_settings.insert(13, "1".into());
    assert!(probe_depth(&a).is_err_and(|e| e.contains("$13=0")));
}

/// The retract after the contact goes up from a point under the start: capped so that even a contact right at the
/// start stays under the top of the travel (ALARM:2, or the Z motor against its stop).
#[test]
fn probe_retract_stays_under_the_top_of_the_travel() {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    assert_eq!(probe_retract(&a), a.settings.retract);
    let Travel::Known(_, hi) = super::job::travel(&a) else {
        panic!("travel unknown");
    };
    a.wpos = Some([100.0, 100.0, hi[2] - 1.0]);
    let r = probe_retract(&a);
    assert!(r < 1.0 && r > 0.9, "{r}");
    a.wpos = Some([100.0, 100.0, hi[2]]);
    assert_eq!(probe_retract(&a), 0.0);
}

/// The last report can still say Idle up to 230 ms after a jog left: an action that needs the machine at rest
/// (a tool-change resume, a zero) waits for it.
#[test]
fn a_jog_just_sent_counts_as_moving() {
    use crate::machine::grbl::Kind;
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let now = Instant::now();
    assert_eq!(gate_state(&a, now), Kind::Idle);
    a.jog_target = Some((now - Duration::from_millis(50), [101.0, 100.0, -10.0]));
    assert_eq!(gate_state(&a, now), Kind::Moving);
    let g = actions::Gate {
        connected: true,
        job_running: true,
        job_suspended: true,
        state: gate_state(&a, now),
        homed: [true; 3],
        ..Default::default()
    };
    assert!(actions::check(&Action::ResumeToolChange, &g).is_err());
    assert_eq!(gate_state(&a, now + Duration::from_secs(1)), Kind::Idle);
    // Cancelled and not yet seen at rest.
    cancel_jog(&mut a, now);
    assert_eq!(gate_state(&a, now + Duration::from_secs(1)), Kind::Moving);
}

/// A zero (here from the web) changes the work offset GRBL reports in the next status, up to 200 ms later: a START
/// right after would check the program against the old zero, and run it on the new one. It waits for that report.
#[test]
fn a_start_right_after_a_zero_waits_for_the_new_offset() {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let now = Instant::now();
    assert!(!super::perform::origin_settling(&a, now));
    a.origin_sent = Some(now - Duration::from_millis(100));
    assert!(super::perform::origin_settling(&a, now));
    let g = actions::Gate {
        connected: true,
        job_loaded: true,
        state: crate::machine::grbl::Kind::Idle,
        homed: [true; 3],
        origin_settling: super::perform::origin_settling(&a, now),
        ..Default::default()
    };
    assert!(actions::check(&Action::StartJob { load: 0 }, &g).is_err());
    assert!(actions::check(&Action::ResumeAt { line: 5, load: 0 }, &g).is_err());
    assert!(!super::perform::origin_settling(&a, now + Duration::from_secs(1)));
}

/// The limits check blocks a start when it cannot be done, except when homing is off ($22=0), where it is
/// impossible for good: a notice is shown at start instead.
#[test]
fn limits_check_blocks_when_the_travel_is_unknown() {
    let prog = Some(([0.0, 0.0, -1.0], [50.0, 40.0, 5.0]));
    let missing = [
        (Travel::NoRange, "$130 à $132"),
        (Travel::NoHomingSetting, "$22"),
        (Travel::NoOffset, "WCO"),
    ];
    for (travel, what) in &missing {
        let t = limits_text(travel, prog);
        assert!(t.contains(what), "{t}");
        let others = missing.iter().filter(|(_, w)| w != what);
        assert!(others.into_iter().all(|(_, w)| !t.contains(w)), "{t}");
    }
    assert!(limits_text(&Travel::NotHomed, prog).contains("Prise d'origine pas faite"));
    assert_eq!(limits_text(&Travel::NoHoming, prog), "");
    assert_eq!(limits_text(&Travel::NoRange, None), "", "aucun programme chargé");
    let inside = Travel::Known([-100.0, -100.0, -30.0], [300.0, 300.0, 20.0]);
    assert_eq!(limits_text(&inside, prog), "");
    let low = Travel::Known([-100.0, -100.0, -0.5], [300.0, 300.0, 20.0]);
    assert!(limits_text(&low, prog).starts_with("Z : le programme descend"));
}

/// `$$` of the real board (Genmitsu 4040-PRO MAX, ARM32 V3.8), from the raw lines to the START check: each missing
/// piece is named, and the travel is known once they are all there.
#[test]
fn described_settings_unlock_the_start() {
    use crate::machine::grbl::{Line, parse_line};
    use crate::machine::link::Ev;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZL", 0, [100.0, 100.0, -10.0]);
    a.travel = [None; 3];
    a.grbl_settings.clear();
    a.has_wco = false;
    let receive = |a: &mut App, raw: &str| {
        let Line::Setting(n, v) = parse_line(raw) else {
            panic!("{raw} is not a setting");
        };
        super::events::on_event(&ui, a, Ev::Setting(n, v));
    };
    receive(&mut a, "$23=3 (homing dir invert mask)");
    receive(&mut a, "$130=400.000 (X aixs max travel:mm)");
    receive(&mut a, "$131=400.000 (Y aixs max travel:mm)");
    assert_eq!(super::job::travel(&a), Travel::NoRange);
    receive(&mut a, "$132=80.000 (Z aixs max travel:mm)");
    assert_eq!(super::job::travel(&a), Travel::NoHomingSetting);
    receive(&mut a, "$22=1 (home cycle,bool)");
    assert_eq!(super::job::travel(&a), Travel::NoOffset);
    a.has_wco = true;
    a.homed = [true; 3];
    assert_eq!(
        super::job::travel(&a),
        Travel::Known([0.0, 0.0, -80.0], [400.0, 400.0, 0.0])
    );
    // An unreadable value does not leave the old travel in use.
    receive(&mut a, "$130=nan");
    assert_eq!(super::job::travel(&a), Travel::NoRange);
}

/// G53 targets are machine coordinates, and G28/G30 go to a position stored in GRBL (machine 0 unless G28.1 set
/// it): with stock GRBL, machine 0 is on the homing switch. Checked against the machine travel.
#[test]
fn machine_moves_outside_the_travel_are_flagged() {
    let mv = |line, code, z| MachineMove {
        line,
        code,
        target: [None, None, Some(z)],
    };
    let (lo, hi) = ([-400.0, -400.0, -78.0], [-1.0, -1.0, -1.0]);
    assert_eq!(machine_text(&[mv(9, 530, -1.0)], &[], lo, hi), "");
    let t = machine_text(&[mv(41, 280, 0.0)], &[], lo, hi);
    assert!(t.contains("ligne 42") && t.contains("G28"), "{t}");
    // Numbered as in the file: cleaned line 1 is file line 7.
    let t = machine_text(&[mv(1, 530, 0.0)], &[3, 7], lo, hi);
    assert!(t.contains("ligne 7") && t.contains("Z0"), "{t}");
    // Origin forced to 0: machine 0 is the pulled-off position, inside the travel.
    assert_eq!(
        machine_text(&[mv(41, 280, 0.0)], &[], [0.0; 3], [400.0, 400.0, 78.0]),
        ""
    );
}

/// With `$22=0` GRBL sets machine 0 where the bit was at power-up: G53, G28 and G30 go to a point that means
/// nothing. The console refuses these lines; a program that holds one is refused too.
#[test]
fn machine_moves_block_the_start_when_homing_is_off() {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.grbl_settings.insert(22, "0".into());
    let lines: Vec<String> = ["G21 G90", "G0X10", "G28G91Z0"].iter().map(|s| s.to_string()).collect();
    a.tp = toolpath::parse_from(&lines, [100.0, 100.0, -10.0]);
    a.prog_machine = crate::job::gcode::machine_moves(&lines);
    a.job = Some(("fin.nc".into(), lines));
    let t = super::job::limits_problem(&a);
    assert!(t.contains("$22=0") && t.contains("ligne 3"), "{t}");
    a.prog_machine.clear();
    assert_eq!(
        super::job::limits_problem(&a),
        "",
        "sans G53/G28/G30 : avertissement au lancement seulement"
    );
}

/// A program made of G53/G28/G30 only has no work path to check: before homing it would still start, while the
/// same line typed in the console is refused.
#[test]
fn a_machine_moves_only_program_needs_homing() {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.homed = [false; 3];
    let lines: Vec<String> = ["G21 G90", "G53G0Z-5", "G53G0X380Y380"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    a.tp = toolpath::parse_from(&lines, [100.0, 100.0, -10.0]);
    a.prog_machine = crate::job::gcode::machine_moves(&lines);
    a.job = Some(("parking.nc".into(), lines));
    assert!(a.tp.is_empty());
    let t = super::job::limits_problem(&a);
    assert!(t.contains("ligne 2") && t.contains("Prise d'origine pas faite"), "{t}");
    // Work offset not received yet.
    a.homed = [true; 3];
    a.has_wco = false;
    assert!(super::job::limits_problem(&a).contains("WCO"));
}

/// A reset clears G92 and the tool offset: the work offset known before it is stale until the first report after
/// the welcome, which carries the new one. A START in between would be checked against the old zero.
#[test]
fn a_reset_forgets_the_work_offset_until_the_next_report() {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let lines: Vec<String> = ["G21 G90", "G0X10Y10"].iter().map(|s| s.to_string()).collect();
    a.tp = toolpath::parse_from(&lines, [100.0, 100.0, -10.0]);
    a.job = Some(("main.nc".into(), lines));
    assert_eq!(super::job::limits_problem(&a), "");
    super::events::after_welcome(&mut a);
    assert!(
        super::job::limits_problem(&a).contains("WCO"),
        "{}",
        super::job::limits_problem(&a)
    );
}

/// During an M6 the new tool gets a new Z zero: a longer tool puts the program's top above the Z switch. REPRENDRE
/// checks the program against the travel from that zero (only the travel: the start-time checks of work system
/// and modes no longer apply mid-program).
#[test]
fn resume_after_a_tool_change_checks_the_new_z_zero() {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -20.0]);
    let lines: Vec<String> = ["G21 G90", "G0Z15", "G1Z-1F100", "M6 T2", "G0Z15"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    a.wco = crate::machine::grbl::Pos {
        x: 0.0,
        y: 0.0,
        z: -20.0,
    };
    a.tp = toolpath::parse_from(&lines, [100.0, 100.0, 0.0]);
    a.job = Some(("outils.nc".into(), lines));
    a.job_running = true;
    assert!(!super::perform::out_of_limits(&a, true), "outil 1 : Z15 = machine -5");
    // Tool 2 sticks out 12 mm more: Z0 is now at machine -8, Z15 at +7.
    a.wco.z = -8.0;
    assert!(super::perform::out_of_limits(&a, true));
    assert!(
        !super::perform::out_of_limits(&a, false),
        "en cours d'usinage : rien à décider"
    );
    let g = actions::Gate {
        connected: true,
        job_running: true,
        job_suspended: true,
        state: crate::machine::grbl::Kind::Idle,
        homed: [true; 3],
        out_of_limits: super::perform::out_of_limits(&a, true),
        ..Default::default()
    };
    assert_eq!(
        actions::check(&Action::ResumeToolChange, &g).unwrap_err(),
        actions::RESUME_OUT_OF_LIMITS
    );
    // A Z zero just sent: the offset read may still be the old one.
    let settling = actions::Gate {
        out_of_limits: false,
        origin_settling: true,
        ..g
    };
    assert!(actions::check(&Action::ResumeToolChange, &settling).is_err());
}

/// A height map measured under the work offset (100, 50), its reference point at X-1 Y-1 (the grid margin), the
/// surface rising 0.01 mm per mm along X: h(0, 0) = 0.01, h(6, 0) = 0.07.
fn mapped_app(wpos: [f32; 3]) -> App {
    let mut a = homed_app("VH", 3, [0.0; 3]);
    a.wco = crate::machine::grbl::Pos {
        x: 100.0,
        y: 50.0,
        z: -40.0,
    };
    a.wpos = Some(wpos);
    let g = Grid::over([-1.0, -1.0], [9.0, 9.0], 0.0, 5.0);
    let mut h = vec![0.0; g.len()];
    for j in 0..g.ny {
        for i in 0..g.nx {
            h[j * g.nx + i] = 0.01 * (g.point(i, j)[0] + 1.0);
        }
    }
    a.map = Some(Map {
        grid: g,
        h,
        wco: [100.0, 50.0],
        time: 0,
    });
    a
}

/// A Z zero under a map adds h: the message says so, with the map's age, or an old map of another PCB clamped at
/// the same place shifts the zero unseen.
#[test]
fn a_z_zero_under_a_map_shows_the_height_added() {
    let a = mapped_app([6.0, 0.0, 0.0]);
    let note = super::autolevel::map_note(&a, 0.07);
    assert!(note.contains("+0.070 mm") && note.contains("carte"), "{note}");
    assert_eq!(super::autolevel::map_note(&a, 0.0), "");
    // PALPER Z: the result replaces the « en cours » message, so it says it too.
    let mut a = mapped_app([6.0, 0.0, 0.0]);
    a.probe_zero = Some((6.0, 0.07));
    let (text, _) = super::events::probe_result(&mut a, [106.0, 50.0, -30.0], true).unwrap();
    assert!(text.contains("+0.070 mm"), "{text}");
    let mut a = mapped_app([6.0, 0.0, 0.0]);
    a.map = None;
    assert_eq!(super::autolevel::map_note(&a, 0.07), "");
}

/// A reset clears G92 and G43.1: a grid zeroed under them leaves Z0 off the map's frame by their value, with the
/// X/Y origin unchanged. A work offset Z that moved across a reset drops the map.
#[test]
fn a_z_offset_lost_in_a_reset_drops_the_map() {
    let mut a = mapped_app([6.0, 0.0, 0.0]);
    assert!(super::autolevel::on_wco(&mut a, -40.0).is_none());
    super::autolevel::on_reset(&mut a);
    assert!(super::autolevel::on_wco(&mut a, -40.0).is_none(), "same offset");
    assert!(a.map.is_some());
    super::autolevel::on_reset(&mut a);
    let msg = super::autolevel::on_wco(&mut a, -25.0).unwrap();
    assert!(msg.contains("15.000"), "{msg}");
    assert!(a.map.is_none() && !a.level_on);
    // Only right after a reset: a Z zero moves the offset on purpose.
    let mut a = mapped_app([6.0, 0.0, 0.0]);
    super::autolevel::on_wco(&mut a, -40.0);
    assert!(super::autolevel::on_wco(&mut a, -25.0).is_none());
    assert!(a.map.is_some());
}

/// Off the map, h is unknown: a Z zero there would put Z0 off the map's frame by h, so it is refused.
#[test]
fn a_z_zero_off_the_map_is_refused() {
    let a = mapped_app([50.0, 50.0, 0.0]);
    assert!(super::autolevel::surface_offset(&a).is_err_and(|e| e.contains("hors de la carte")));
    assert!(zero_line(&a, false, false, true).is_err());
    // A zero of X/Y moves the origin: the map no longer holds, nothing to refuse.
    assert!(zero_line(&a, true, true, true).is_ok());
}

/// A PCB program loaded, its work zero at machine X100 Y100 Z-60, the bit at work X0 Y0 Z10.
fn pcb_app(lines: &[&str]) -> App {
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -50.0]);
    a.wco = crate::machine::grbl::Pos {
        x: 100.0,
        y: 100.0,
        z: -60.0,
    };
    a.wpos = Some([0.0, 0.0, 10.0]);
    let lines: Vec<String> = lines.iter().map(|s| s.to_string()).collect();
    a.cut_zone = crate::job::toolpath::parse_from(&lines, [0.0, 0.0, 10.0]).cut_bounds();
    a.job = Some(("pcb.nc".into(), lines));
    a
}

const PCB: [&str; 4] = ["G21G90", "G0Z1", "G1Z-0.1F50", "G1X10Y10"];

/// With `$13=1` the bit height comes in inches: 50 mm reads 1.97, under the safe height, and the program would
/// start with a rapid down to Z5.
#[test]
fn probing_is_refused_while_grbl_reports_inches() {
    let mut a = pcb_app(&PCB);
    assert!(super::autolevel::start_grid(&mut a).is_ok());
    a.grbl_settings.insert(13, "1".into());
    assert!(super::autolevel::start_grid(&mut a).is_err_and(|e| e.contains("$13=0")));
    assert!(super::autolevel::start_flatness(&mut a).is_err_and(|e| e.contains("$13=0")));
}

/// A relative program cuts from where the bit is, like the leveling reads it: the grid must cover that zone, not
/// the one it would cut from X0 Y0.
#[test]
fn grid_of_a_relative_program_starts_at_the_bit() {
    let mut a = pcb_app(&["G21G91", "G0Z-4", "G1Z-1.1F50", "G1X30"]);
    a.wpos = Some([20.0, 20.0, 5.0]);
    super::autolevel::start_grid(&mut a).unwrap();
    let Some(super::autolevel::RunKind::Grid(g)) = a.probe_run.as_ref().map(|r| &r.kind) else {
        panic!("no grid");
    };
    let m = a.settings.grid_margin;
    assert!((g.origin[0] - (20.0 - m)).abs() < 1e-9, "{:?}", g.origin);
    assert!(g.origin[1] < 20.0 && g.origin[1] > 19.0, "{:?}", g.origin);
}

/// The grid zero moves the frame by the first contact, which can be anywhere on the first descent: the end
/// (`G0Z5` in the new frame) can go 5 mm over the start height, and the points 1.2 mm under the old -2. GRBL checks
/// each target (ALARM:2), so the whole range is checked before the probing.
#[test]
fn grid_travel_check_covers_the_new_zero() {
    // Work Z travel -18 .. 60.
    let mut a = pcb_app(&PCB);
    a.wpos = Some([0.0, 0.0, 57.0]);
    let e = super::autolevel::start_grid(&mut a).unwrap_err();
    assert!(e.contains("trop haute") && e.contains("Z55.0"), "{e}");
    // Work Z travel -2.5 .. 75.5.
    let mut a = pcb_app(&PCB);
    a.wco.z = -75.5;
    a.mpos = [100.0, 100.0, -65.5];
    let e = super::autolevel::start_grid(&mut a).unwrap_err();
    assert!(e.contains("Z"), "{e}");
    // The flatness check sets no zero: its points stay above -2.
    assert!(super::autolevel::start_flatness(&mut a).is_ok());
}

/// A program the leveling refuses (an arc) is refused before the probing: 10 minutes of grid, Z0 moved, then
/// « Autonivelage impossible » at start.
#[test]
fn grid_is_refused_for_a_program_the_leveling_refuses() {
    let mut a = pcb_app(&["G21G90", "G0Z1", "G1Z-0.1F50", "G2X10Y0I5J0"]);
    let e = super::autolevel::start_grid(&mut a).unwrap_err();
    assert!(e.contains("arc"), "{e}");
    assert!(a.probe_run.is_none());
}

/// The map holds while the X/Y origin stays: a Z zero made with it must put Z0 at the reference surface, not on
/// the copper under the bit, or every depth of the leveled job is off by h(x, y).
#[test]
fn a_z_zero_keeps_the_map_frame_while_the_map_holds() {
    let a = mapped_app([6.0, 0.0, 0.0]);
    assert_eq!(zero_line(&a, false, false, true).unwrap().0, "G21 G10 L20 P0 Z0.07");
    // Zeroing X here moves the origin: the map no longer holds.
    assert_eq!(zero_line(&a, true, true, true).unwrap().0, "G21 G10 L20 P0 X0 Y0 Z0");
    // ZÉRO XYZ right after « aller à X0 Y0 »: the origin stays, the map holds.
    let a = mapped_app([0.0, 0.0, 0.0]);
    assert_eq!(zero_line(&a, true, true, true).unwrap().0, "G21 G10 L20 P0 X0 Y0 Z0.01");
}

fn grid_run(a: &App) -> super::autolevel::ProbeRun {
    let g = a
        .map
        .as_ref()
        .map(|m| m.grid)
        .unwrap_or_else(|| Grid::over([0.0; 2], [9.0; 2], 0.0, 5.0));
    super::autolevel::ProbeRun {
        kind: super::autolevel::RunKind::Grid(g),
        contacts: Vec::new(),
        points: g.len(),
    }
}

/// STOP is a full stop, locked screen included: PAUSE is the pause.
#[test]
fn stop_stops_even_on_a_locked_screen() {
    use crate::machine::link::Cmd;
    let ui = crate::testutil::window();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::new(tx, Rc::new(VecModel::default()));
    a.connected = true;
    a.job_running = true;
    let app = Rc::new(std::cell::RefCell::new(a));
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    ui.set_connected(true);
    ui.set_locked(true);
    ui.invoke_stop();
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(sent.iter().any(|c| matches!(c, Cmd::Stop)), "no stop sent");
    assert!(!sent.iter().any(|c| matches!(c, Cmd::Pause)), "pause sent");
}

/// CHARGER opens the job page only on success: a refused file leaves the previous program loaded, and the page would
/// offer to start it as if it were the new one.
#[test]
fn a_refused_load_stays_on_the_files_page() {
    let ui = crate::testutil::window();
    let (tx, _rx) = std::sync::mpsc::channel();
    let dir = std::env::temp_dir().join(format!("cnc-load-page-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (bad, good) = (dir.join("bad.nc"), dir.join("good.nc"));
    std::fs::write(&bad, "G21\n$H\n").unwrap();
    std::fs::write(&good, "G21 G90\nG0 X1\n").unwrap();
    let app = Rc::new(std::cell::RefCell::new(App::new(tx, Rc::new(VecModel::default()))));
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    app.borrow_mut().files = vec![bad, good];
    ui.set_page(3);
    ui.invoke_load_file(0);
    assert_eq!(ui.get_page(), 3, "{}", ui.get_message());
    ui.invoke_load_file(1);
    assert_eq!(ui.get_page(), 2, "{}", ui.get_message());
    let _ = std::fs::remove_dir_all(dir);
}

/// A dry run ($C) cuts nothing: it must neither replace the resume point of a real job nor leave one.
#[test]
fn a_check_mode_run_keeps_the_resume_point() {
    use crate::machine::link::Ev;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.job = Some(("a.nc".into(), vec!["G1X1F100".into(); 900]));
    a.job_path = Some(PathBuf::from("a.nc"));
    let before = Some((PathBuf::from("a.nc"), 500));
    a.pending_resume = before.clone();
    a.resume_hint = Some(500);
    ui.set_check_mode(true);
    for end in [Ev::JobAborted("error:15".into()), Ev::JobDone] {
        super::events::on_event(&ui, &mut a, Ev::JobStarted(900));
        a.sent_line = 800;
        super::events::on_event(&ui, &mut a, end);
        assert_eq!(a.pending_resume, before);
        assert_eq!(a.resume_hint, Some(500));
    }
}

/// A grid whose start the link dropped (port closed under it) must not turn the next job into a probing.
#[test]
fn a_disconnection_ends_a_probing_never_started() {
    use crate::machine::link::Ev;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.probe_run = Some(grid_run(&a));
    super::events::on_event(&ui, &mut a, Ev::Disconnected(None));
    assert!(a.probe_run.is_none());
}

/// A refused start sent nothing: Z0 did not move, so the map stays and the message says only why.
#[test]
fn a_refused_grid_keeps_the_map() {
    use crate::machine::link::Ev;
    let ui = crate::testutil::window();
    let mut a = mapped_app([6.0, 0.0, 0.0]);
    a.level_on = true;
    a.probe_run = Some(grid_run(&a));
    super::events::on_event(&ui, &mut a, Ev::JobRefused("arrêt en cours".into()));
    assert!(a.probe_run.is_none() && a.map.is_some() && a.level_on);
    assert_eq!(ui.get_message(), "arrêt en cours");
    // Once started, the probing moves Z0: the old map goes.
    a.probe_run = Some(grid_run(&a));
    super::events::on_event(&ui, &mut a, Ev::JobStarted(10));
    assert!(a.map.is_none() && !a.level_on);
}

/// Touches the screen at `(x, y)` without lifting the finger.
fn press(ui: &crate::AppWindow, x: f32, y: f32) {
    use slint::ComponentHandle;
    use slint::platform::{PointerEventButton, WindowEvent};
    ui.window().set_size(slint::PhysicalSize::new(1024, 600));
    let position = slint::LogicalPosition::new(x, y);
    ui.window().dispatch_event(WindowEvent::PointerMoved { position });
    ui.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
}

fn release(ui: &crate::AppWindow, x: f32, y: f32) {
    use slint::ComponentHandle;
    use slint::platform::{PointerEventButton, WindowEvent};
    ui.window().dispatch_event(WindowEvent::PointerReleased {
        position: slint::LogicalPosition::new(x, y),
        button: PointerEventButton::Left,
    });
}

/// « Fermer » and a tap on the veil close the windows that only show or choose something.
#[test]
fn settings_and_work_system_windows_close() {
    let ui = crate::testutil::window();
    let tap = |x: f32, y: f32| {
        press(&ui, x, y);
        release(&ui, x, y);
    };
    ui.set_settings_open(true);
    // « Fermer », top right of the 760 × 520 card.
    tap(850.0, 98.0);
    assert!(!ui.get_settings_open(), "Fermer does not close the settings");
    ui.set_settings_open(true);
    tap(10.0, 590.0);
    assert!(!ui.get_settings_open(), "the veil does not close the settings");
    ui.set_wcs_open(true);
    tap(10.0, 590.0);
    assert!(!ui.get_wcs_open(), "the veil does not close the work systems");
}

/// STOP fires on the press: a panicked finger that slides off the button before lifting must still stop.
#[test]
fn stop_fires_on_the_press() {
    use crate::machine::link::Cmd;
    let ui = crate::testutil::window();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::new(tx, Rc::new(VecModel::default()));
    a.connected = true;
    let app = Rc::new(std::cell::RefCell::new(a));
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    ui.set_connected(true);
    press(&ui, 1024.0 - 64.0, 30.0);
    assert!(rx.try_iter().any(|c| matches!(c, Cmd::Stop)), "no stop on press");
}

/// PAUSE fires on the press like STOP. REPRISE stays on the release, and only from a press that began on it: a Hold
/// reached during the press (M0, door, the web) does not turn a PAUSE into a resume.
#[test]
fn pause_fires_on_the_press() {
    use crate::machine::link::Cmd;
    let ui = crate::testutil::window();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::new(tx, Rc::new(VecModel::default()));
    a.connected = true;
    a.state = "Run".into();
    let app = Rc::new(std::cell::RefCell::new(a));
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    ui.set_connected(true);
    ui.set_state_kind(2);
    press(&ui, 1024.0 - 196.0, 30.0);
    assert!(rx.try_iter().any(|c| matches!(c, Cmd::Pause)), "no pause on press");
    ui.set_state_kind(3);
    release(&ui, 1024.0 - 196.0, 30.0);
    assert!(
        !rx.try_iter().any(|c| matches!(c, Cmd::Resume)),
        "a PAUSE press resumed"
    );
    press(&ui, 1024.0 - 196.0, 30.0);
    release(&ui, 1024.0 - 196.0, 30.0);
    assert!(
        rx.try_iter().any(|c| matches!(c, Cmd::Resume)),
        "REPRISE does not resume"
    );
}

/// GRBL says Idle during a G4, and the app puts G4 P3 before every return to the cut (surfacing, resume, M6): the
/// operator must still be able to hold the job there.
#[test]
fn pause_works_during_a_job_dwell() {
    use crate::machine::link::Cmd;
    let ui = crate::testutil::window();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::new(tx, Rc::new(VecModel::default()));
    a.connected = true;
    a.state = "Idle".into();
    a.job_running = true;
    let app = Rc::new(std::cell::RefCell::new(a));
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    ui.set_connected(true);
    ui.set_job_running(true);
    ui.set_state_kind(1);
    press(&ui, 1024.0 - 196.0, 30.0);
    assert!(
        rx.try_iter().any(|c| matches!(c, Cmd::Pause)),
        "PAUSE greyed during a dwell"
    );
    // Same for a dwell in a macro, or a move still reported Idle: GRBL takes `!` in any state.
    ui.set_job_running(false);
    press(&ui, 1024.0 - 196.0, 30.0);
    assert!(
        rx.try_iter().any(|c| matches!(c, Cmd::Pause)),
        "PAUSE greyed outside a job"
    );
}

/// Power-off and restart close the port: while the machine moves, nothing could stop it any more.
#[test]
fn power_off_waits_for_the_machine_to_stop() {
    let ui = crate::testutil::window();
    let app = Rc::new(std::cell::RefCell::new(homed_app("VZH", 3, [100.0, 100.0, -10.0])));
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    for (state, homing) in [("Jog", false), ("Run", false), ("Idle", true)] {
        app.borrow_mut().state = state.into();
        app.borrow_mut().homing = homing;
        ui.set_message("".into());
        ui.invoke_power_off();
        assert_eq!(ui.get_message(), actions::DISCONNECT_WHILE_MOVING, "{state} {homing}");
    }
}

/// The preview reads and parses the whole file on the screen thread: not while a job or a move needs that thread.
#[test]
fn no_preview_while_the_machine_moves() {
    let ui = crate::testutil::window();
    let dir = std::env::temp_dir().join(format!("cnc-preview-busy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("a.nc");
    std::fs::write(&f, "G21 G90\nG0 X1\n").unwrap();
    let app = Rc::new(std::cell::RefCell::new(homed_app("VZH", 3, [100.0, 100.0, -10.0])));
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    app.borrow_mut().files = vec![f];
    for (state, running) in [("Jog", false), ("Idle", true)] {
        app.borrow_mut().state = state.into();
        app.borrow_mut().job_running = running;
        ui.invoke_select_file(0);
        assert_eq!(
            ui.get_selected_detail(),
            "Aperçu indisponible pendant un mouvement",
            "{state}"
        );
    }
    app.borrow_mut().job_running = false;
    app.borrow_mut().state = "Idle".into();
    ui.invoke_select_file(0);
    assert!(ui.get_selected_detail().contains("mm"), "{}", ui.get_selected_detail());
    let _ = std::fs::remove_dir_all(dir);
}

/// A damaged file with an absurd coordinate gives an infinite time estimate: shown as unknown, never a panic that
/// would kill the screen mid-job.
#[test]
fn an_absurd_coordinate_does_not_crash_the_estimate() {
    let lines = vec!["G21G90".to_string(), "G1X100000000000000000000F100".to_string()];
    let tp = toolpath::parse_from(&lines, [0.0; 3]);
    let detail = super::file_list::file_detail(Some(&(lines.len(), tp)), &Kinematics::default());
    assert!(detail.ends_with("durée ≈ ?"), "{detail}");
}

/// GRBL sends no status during `$H`: the state stays the last one read, so the web needs the homing flag itself to
/// let Escape stop it.
#[test]
fn the_web_knows_a_homing_is_running() {
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.homing = true;
    let panel = || super::autolevel::Panel {
        zone: String::new(),
        map: String::new(),
        kind: 0,
        run: String::new(),
    };
    super::publish::publish(&ui, &a, panel(), String::new());
    let json = serde_json::to_value(&a.shared.lock().unwrap().snap).unwrap();
    assert_eq!(json["homing"], true);
    // The app's own closing rule, for the deploy script: no restart while the machine moves.
    assert_eq!(json["closing_refused"], true);
    // Nor while the router runs on the relay; once the port is gone, nothing is left to refuse.
    a.homing = false;
    a.settings.spindle_relay = true;
    ui.set_spindle_running(true);
    super::publish::publish(&ui, &a, panel(), String::new());
    assert!(a.shared.lock().unwrap().snap.closing_refused);
    a.connected = false;
    super::publish::publish(&ui, &a, panel(), String::new());
    assert!(!a.shared.lock().unwrap().snap.closing_refused);
}

/// The screen locks itself for the job; the M6 banner needs it unlocked, so resuming locks it again.
#[test]
fn resuming_after_a_tool_change_locks_the_screen_again() {
    use crate::machine::link::Ev;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.job = Some(("a.nc".into(), vec!["G1X1F100".into(); 10]));
    super::events::on_event(&ui, &mut a, Ev::JobStarted(10));
    assert!(ui.get_locked());
    super::events::on_event(&ui, &mut a, Ev::ToolChange { tool: Some(2), line: 5 });
    ui.set_locked(false);
    super::events::on_event(&ui, &mut a, Ev::JobResumed);
    assert!(ui.get_locked());
}

/// A screen locked during a grid probing is not left locked once it ends.
#[test]
fn the_end_of_a_probing_unlocks_the_screen() {
    use crate::machine::link::Ev;
    let ui = crate::testutil::window();
    for end in [Ev::JobDone, Ev::JobAborted("STOP".into())] {
        let mut a = mapped_app([6.0, 0.0, 0.0]);
        // A flatness check: a grid's start would delete the simulator's map file.
        a.probe_run = Some(super::autolevel::ProbeRun {
            kind: super::autolevel::RunKind::Flatness,
            contacts: Vec::new(),
            points: 5,
        });
        super::events::on_event(&ui, &mut a, Ev::JobStarted(10));
        ui.set_locked(true);
        super::events::on_event(&ui, &mut a, end);
        assert!(!ui.get_locked());
    }
}

/// A resume with autoleveling starts in the leveled program at the first line made from the chosen one: the link's
/// line numbers (`source`) must match the lines sent one for one, or the progress and the next resume point drift.
#[test]
fn a_leveled_resume_starts_at_the_chosen_line() {
    use crate::actions::Origin;
    use crate::machine::link::{ADDED, Cmd};
    let ui = crate::testutil::window();
    let mut a = mapped_app([6.0, 0.0, 1.0]);
    // Machine X/Y go negative from the homing corner: the work zero inside the travel, the map made under it.
    a.wco = crate::machine::grbl::Pos {
        x: -200.0,
        y: -200.0,
        z: -40.0,
    };
    a.map.as_mut().unwrap().wco = [-200.0, -200.0];
    a.mpos = [-194.0, -200.0, -39.0];
    let (tx, rx) = std::sync::mpsc::channel();
    a.tx = tx;
    a.level_on = true;
    let prog = [
        "G21G90",
        "G0Z1",
        "G0X0Y0",
        "G1Z-0.1F100",
        "G1X8",
        "G1Y8",
        "G1X0",
        "G0Z1",
    ];
    a.job = Some(("a.nc".into(), prog.iter().map(|s| s.to_string()).collect()));
    ui.set_job_loaded(true);
    let load = a.load_id;
    // File line 6: no comments, so cleaned line 5.
    let r = super::perform::perform(&ui, &mut a, Action::ResumeAt { load, line: 6 }, Origin::Screen);
    assert_eq!(r, Ok(()), "{}", travel_warning(&a, false));
    let Some(Cmd::StartJob(job)) = rx.try_iter().find(|c| matches!(c, Cmd::StartJob(_))) else {
        panic!("no job sent");
    };
    assert_eq!(job.lines.len(), job.source.len());
    let first = job.source.iter().position(|&s| s != ADDED).unwrap();
    assert!(job.source[..first].iter().all(|&s| s == ADDED));
    assert_eq!(job.source[first], 5, "{:?}", job.lines);
    assert!(
        job.lines[first].starts_with("G1") && job.lines[first].contains("Y"),
        "{}",
        job.lines[first]
    );
    // Every later line comes from the program, in order.
    assert!(job.source[first..].windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(*job.source.last().unwrap(), 7);
    assert_eq!((a.job_first, a.sent_line), (5, 5));
    assert!(a.level_tp.is_some());
}

/// A load blocks the UI thread: a load arriving in the same tick as a continuous jog, before any status report,
/// is refused, or the jog would run without its release nor the web's dead-man switch.
#[test]
fn a_load_right_after_a_jog_start_is_refused() {
    use crate::actions::Origin;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let jog = Action::JogStart {
        dx: 1,
        dy: 0,
        dz: 0,
        feed: 1000.0,
        hold: 1,
    };
    assert_eq!(super::perform::perform(&ui, &mut a, jog, Origin::Web), Ok(()));
    let load = Action::LoadFile {
        path: PathBuf::from("a.nc"),
    };
    let r = super::perform::perform(&ui, &mut a, load, Origin::Web);
    assert_eq!(r.unwrap_err(), "Machine occupée, attends qu'elle soit à l'arrêt");
}

/// GRBL reports every 200 ms: a second PALPER Z in that time would still see Idle, and its target, computed in the
/// old frame, would run after the first one's G10 L20. Any move just sent counts as one, like a jog.
#[test]
fn a_move_just_sent_counts_as_moving() {
    use crate::actions::Origin;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    assert_eq!(super::perform::perform(&ui, &mut a, Action::Probe, Origin::Web), Ok(()));
    assert!(super::perform::perform(&ui, &mut a, Action::Probe, Origin::Web).is_err());
    // Check mode is read from the reports too: a probe right after `$C` would write a G10 L20 from a target GRBL
    // only pretended to reach.
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    assert_eq!(
        super::perform::perform(&ui, &mut a, Action::CheckMode, Origin::Web),
        Ok(())
    );
    assert!(super::perform::perform(&ui, &mut a, Action::Probe, Origin::Web).is_err());
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let goto = Action::Goto { to: Goto::ZTop };
    assert_eq!(super::perform::perform(&ui, &mut a, goto, Origin::Web), Ok(()));
    let load = Action::LoadFile {
        path: PathBuf::from("a.nc"),
    };
    let r = super::perform::perform(&ui, &mut a, load, Origin::Web);
    assert_eq!(r.unwrap_err(), "Machine occupée, attends qu'elle soit à l'arrêt");
}

/// The toolpath is rebuilt from the whole program on the UI thread, which also runs the jog's dead-man switch: not
/// for a start the machine refuses anyway.
#[test]
fn a_refused_start_does_not_walk_the_program() {
    use crate::actions::Origin;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.job = Some(("t.nc".into(), vec!["G0X1".into()]));
    let goto = Action::Goto { to: Goto::ZTop };
    assert_eq!(super::perform::perform(&ui, &mut a, goto, Origin::Web), Ok(()));
    let start = Action::StartJob { load: a.load_id };
    assert!(super::perform::perform(&ui, &mut a, start, Origin::Web).is_err());
    assert!(a.tp.segs.is_empty(), "toolpath rebuilt for a refused start");
}

/// A new axes model at each report makes Slint rebuild the rows: a tap on an axis « 0 » spanning a report (every
/// 200 ms) lands its release on a new button that never saw the press, and the zero is lost without a word.
#[test]
fn status_reports_keep_the_axis_rows() {
    use crate::machine::grbl::parse_status;
    use crate::machine::link::Ev;
    use slint::Model;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let report = |z: &str| Ev::Status(parse_status(&format!("<Idle|MPos:1.000,2.000,{z}|FS:0,0>")).unwrap());
    super::events::on_event(&ui, &mut a, report("-3.000"));
    let first = ui.get_axes();
    super::events::on_event(&ui, &mut a, report("-4.000"));
    assert!(first == ui.get_axes(), "axes model replaced");
    assert_eq!(first.row_data(2).unwrap().machine, "-4.000");
}

/// A request whose browser stopped waiting (504 « L'écran ne répond pas ») must not run once the screen is free:
/// three Z- taps answered as failed would plunge 30 mm. Stopping actions still run.
#[test]
fn a_web_request_answered_as_failed_does_nothing() {
    use crate::machine::link::Cmd;
    let ui = crate::testutil::window();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.tx = tx;
    let late = std::time::Instant::now() - std::time::Duration::from_secs(1);
    let req = |action| {
        let (reply, answer) = std::sync::mpsc::channel();
        (
            crate::web::WebReq {
                action,
                reply,
                deadline: late,
            },
            answer,
        )
    };
    let jog = Action::Jog {
        dx: 0,
        dy: 0,
        dz: -1,
        step: 10.0,
        feed: 500.0,
    };
    let (r, answer) = req(jog);
    super::events::web_request(&ui, &mut a, r);
    assert!(answer.recv().unwrap().is_err());
    assert!(rx.try_iter().next().is_none(), "late jog sent");
    let (r, _answer) = req(Action::Stop);
    super::events::web_request(&ui, &mut a, r);
    assert!(rx.try_iter().any(|c| matches!(c, Cmd::Stop)), "late STOP dropped");
}

/// Lines waiting in the link (behind a dwell, GRBL Idle) count as a move, and so does the report lag after the last
/// one left.
#[test]
fn manual_lines_in_the_link_count_as_moving() {
    use crate::machine::link::Ev;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let now = Instant::now();
    use crate::machine::grbl::Kind;
    super::events::on_event(&ui, &mut a, Ev::ManualQueued(true));
    assert_eq!(
        super::perform::gate_state(&a, now + Duration::from_secs(5)),
        Kind::Moving
    );
    super::events::on_event(&ui, &mut a, Ev::ManualQueued(false));
    assert_eq!(super::perform::gate_state(&a, Instant::now()), Kind::Moving);
}

/// `perform` walks the program from the start position before sending it: `JobStarted` arrives with the machine on
/// its way, and walking it again there would hold STOP's thread for nothing.
#[test]
fn job_started_does_not_walk_the_program_again() {
    use crate::machine::link::Ev;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.job = Some(("t.nc".into(), vec!["G0X1".into()]));
    super::events::on_event(&ui, &mut a, Ev::JobStarted(1));
    assert!(a.tp.segs.is_empty(), "toolpath walked again at JobStarted");
}

/// A step jog starts from the last report, or from the previous jog's target: never from where a macro, a goto or a
/// console line still in the link will leave the machine. GRBL would take it once that line's dwell or M5 ends.
#[test]
fn a_step_jog_waits_for_a_manual_move() {
    use crate::actions::Origin;
    use crate::machine::link::{Cmd, Ev};
    let ui = crate::testutil::window();
    let jog = || Action::Jog {
        dx: 0,
        dy: 0,
        dz: -1,
        step: 10.0,
        feed: 500.0,
    };
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let (tx, rx) = std::sync::mpsc::channel();
    a.tx = tx;
    super::events::on_event(&ui, &mut a, Ev::ManualQueued(true));
    assert!(super::perform::perform(&ui, &mut a, jog(), Origin::Screen).is_err());
    assert!(
        !rx.try_iter().any(|c| matches!(c, Cmd::Send(_))),
        "jog sent behind a manual line"
    );
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let goto = Action::Goto { to: Goto::ZTop };
    assert_eq!(super::perform::perform(&ui, &mut a, goto, Origin::Screen), Ok(()));
    assert!(super::perform::perform(&ui, &mut a, jog(), Origin::Screen).is_err());
}

/// Power-off and restart close the port too: not with the router running on its relay.
#[test]
fn power_off_waits_for_the_spindle_to_stop() {
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.settings.spindle_relay = true;
    let app = Rc::new(std::cell::RefCell::new(a));
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    ui.set_spindle_running(true);
    ui.set_message("".into());
    ui.invoke_power_off();
    assert_eq!(ui.get_message(), actions::SPINDLE_BEFORE_CLOSING);
}

/// The line comes straight from the web's JSON: an absurd one is refused, not a debug overflow panic.
#[test]
fn resume_at_takes_any_line() {
    use crate::actions::Origin;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    a.job = Some(("t.nc".into(), vec!["G0X1".into(), "G1X2F100".into()]));
    ui.set_job_loaded(true);
    let r = Action::ResumeAt {
        line: usize::MAX,
        load: a.load_id,
    };
    assert!(super::perform::perform(&ui, &mut a, r, Origin::Web).is_err());
}

/// The remaining time is corrected by the speed seen so far: a pause says nothing about the speed.
#[test]
fn a_pause_is_not_cutting_time() {
    let mut a = homed_app("VZH", 3, [0.0; 3]);
    let s = Duration::from_secs;
    a.job_running = true;
    a.state = "Run".into();
    assert_eq!(super::events::cutting_time(&mut a, false, s(10)), s(10));
    a.state = "Hold:0".into();
    super::events::cutting_time(&mut a, false, s(10));
    a.held_since = a.held_since.map(|t| t - s(60));
    assert_eq!(
        super::events::cutting_time(&mut a, false, s(70)).as_secs_f32().round(),
        10.0
    );
    a.state = "Run".into();
    assert_eq!(
        super::events::cutting_time(&mut a, false, s(75)).as_secs_f32().round(),
        15.0
    );
    assert!(a.held_since.is_none());
    // A tool change: GRBL says Idle, the job waits.
    super::events::cutting_time(&mut a, true, s(75));
    assert!(a.held_since.is_some());
}

/// Names are typed on the full keyboard: an upper-case C is a letter, not the Clear key.
#[test]
fn a_folder_name_takes_every_letter() {
    let ui = crate::testutil::window();
    let (tx, _rx) = std::sync::mpsc::channel();
    let app = Rc::new(std::cell::RefCell::new(App::new(tx, Rc::new(VecModel::default()))));
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    ui.invoke_edit(super::settings_view::NEW_FOLDER);
    assert!(ui.get_keypad_text() && ui.get_keypad_open());
    for k in ["B", "C", "␣", "2"] {
        ui.invoke_keypad_key(k.into());
    }
    assert_eq!(ui.get_keypad_value(), "BC 2");
    ui.invoke_keypad_key("⌧".into());
    assert_eq!(ui.get_keypad_value(), "");
    // Refused: the keyboard stays open on the name.
    ui.invoke_keypad_ok();
    assert!(ui.get_keypad_open() && ui.get_message_error());
}

/// The extension is put back on a typed name, unless the name already ends with a G-code one.
#[test]
fn a_rename_keeps_a_typed_gcode_extension() {
    use super::callbacks::with_extension;
    let src = std::path::Path::new("a.nc");
    assert_eq!(with_extension("piece", src), "piece.nc");
    assert_eq!(with_extension("piece.gcode", src), "piece.gcode");
    assert_eq!(with_extension("v1.2", src), "v1.2.nc");
    // The proposed name, validated unchanged, gives the file its own name back.
    let double = std::path::Path::new("piece.nc.gcode");
    assert_eq!(with_extension("piece.nc", double), "piece.nc.gcode");
    assert_eq!(with_extension("autre.nc", double), "autre.nc");
}

/// The detail of a folder names everything its deletion would remove, not only what the list shows.
#[test]
fn folder_detail_counts_what_delete_removes() {
    let dir = std::env::temp_dir().join(format!("cnc-folder-detail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".cache")).unwrap();
    std::fs::write(dir.join("piece.stl"), "").unwrap();
    std::fs::write(dir.join("plan.pdf"), "").unwrap();
    assert_eq!(super::file_list::folder_detail(&dir), "Dossier : 3 autres éléments");
    std::fs::create_dir(dir.join("sous")).unwrap();
    std::fs::write(dir.join("x.nc"), "").unwrap();
    assert_eq!(
        super::file_list::folder_detail(&dir),
        "Dossier : 1 dossier, 1 fichier, 3 autres éléments"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Fresh `gcodes` tree with `a/b/x.nc`, `c/` and `y.nc`, wired to a window.
fn files_window(name: &str) -> (crate::AppWindow, super::AppRef, PathBuf) {
    let ui = crate::testutil::window();
    let (tx, _rx) = std::sync::mpsc::channel();
    let dir = std::env::temp_dir().join(format!("cnc-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a/b")).unwrap();
    std::fs::create_dir_all(dir.join("c")).unwrap();
    std::fs::write(dir.join("a/b/x.nc"), "G0 X1\n").unwrap();
    std::fs::write(dir.join("y.nc"), "G0 X1\n").unwrap();
    let app = Rc::new(std::cell::RefCell::new(App::new(tx, Rc::new(VecModel::default()))));
    app.borrow_mut().roots = crate::job::files::Roots {
        gcodes: dir.clone(),
        usb: None,
    };
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    // By name: folders created in the same second have no date order.
    ui.set_files_sort(1);
    super::file_list::refresh_files(&ui, &mut app.borrow_mut());
    (ui, app, dir)
}

/// Same destinations as the web's Déplacer… (`web/app.js` `move`): neither the folder the entry is in, nor the folder
/// itself or its content.
#[test]
fn move_offers_every_other_folder() {
    use slint::Model;
    let (ui, _app, dir) = files_window("move-dest");
    let offered = |ui: &crate::AppWindow| {
        let m = ui.get_move_folders();
        (0..m.row_count())
            .filter_map(|i| m.row_data(i))
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
    };
    // Rows: a, c, y.nc.
    ui.invoke_choose_move(0);
    assert_eq!(offered(&ui), ["c"]);
    ui.invoke_choose_move(2);
    assert_eq!(offered(&ui), ["a", "a/b", "c"]);
    ui.invoke_load_file(0);
    ui.invoke_choose_move(0);
    assert_eq!(offered(&ui), ["", "c"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A file renamed from the screen stays in its folder and keeps its extension; a move puts it in the chosen folder.
#[test]
fn rename_and_move_from_the_screen() {
    let (ui, _app, dir) = files_window("rename-move");
    // Rows: a, c, y.nc; then b; then x.nc.
    ui.invoke_load_file(0);
    ui.invoke_load_file(0);
    ui.set_selected_file(0);
    ui.invoke_edit(super::settings_view::RENAME);
    assert_eq!(ui.get_keypad_value(), "x");
    ui.invoke_keypad_key("⌧".into());
    ui.invoke_keypad_ok();
    assert_eq!(ui.get_message(), "Donne un nom");
    for k in ["x", "2"] {
        ui.invoke_keypad_key(k.into());
    }
    ui.invoke_keypad_ok();
    assert!(dir.join("a/b/x2.nc").is_file(), "{}", ui.get_message());
    ui.invoke_choose_move(0);
    ui.invoke_move_to("c".into());
    assert!(dir.join("c/x2.nc").is_file(), "{}", ui.get_message());
    assert!(!dir.join("a/b/x2.nc").exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// The loaded file and the folders holding it are marked busy, as the web greys their Renommer, Déplacer, Supprimer.
#[test]
fn the_loaded_file_and_its_folders_are_busy() {
    use slint::Model;
    let (ui, app, dir) = files_window("busy-rows");
    app.borrow_mut().job_path = Some(dir.join("a/b/x.nc").canonicalize().unwrap());
    super::file_list::refresh_files(&ui, &mut app.borrow_mut());
    let busy = |ui: &crate::AppWindow| {
        let f = ui.get_files();
        (0..f.row_count())
            .filter_map(|i| f.row_data(i))
            .map(|f| f.busy)
            .collect::<Vec<_>>()
    };
    assert_eq!(busy(&ui), [true, false, false]);
    ui.invoke_load_file(0);
    ui.invoke_load_file(0);
    assert_eq!(busy(&ui), [true]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A key pulled out then plugged back opens on its files again, not on `/media`; a folder the user went up to stays.
#[test]
fn the_usb_tab_reopens_on_the_key() {
    use slint::Model;
    let ui = crate::testutil::window();
    let (tx, _rx) = std::sync::mpsc::channel();
    let dir = std::env::temp_dir().join(format!("cnc-usb-replug-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let key = dir.join("media/cnc/CLE");
    std::fs::create_dir_all(&key).unwrap();
    std::fs::write(key.join("k.nc"), "G0 X1\n").unwrap();
    let app = Rc::new(std::cell::RefCell::new(App::new(tx, Rc::new(VecModel::default()))));
    app.borrow_mut().roots = crate::job::files::Roots {
        gcodes: dir.join("gcodes"),
        usb: Some(dir.join("media")),
    };
    std::fs::create_dir_all(dir.join("gcodes")).unwrap();
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    let shown = |ui: &crate::AppWindow| {
        let files = ui.get_files();
        (
            ui.get_files_folder().to_string(),
            (0..files.row_count())
                .filter_map(|i| files.row_data(i))
                .map(|f| f.name.to_string())
                .collect::<Vec<_>>(),
        )
    };
    let refresh = |ui: &crate::AppWindow| super::file_list::refresh_files(ui, &mut app.borrow_mut());
    ui.set_files_root(1);
    refresh(&ui);
    assert_eq!(shown(&ui), ("cnc/CLE".into(), vec!["k.nc".into()]));
    std::fs::remove_dir_all(&key).unwrap();
    refresh(&ui);
    assert_eq!(shown(&ui), ("cnc".into(), vec![]));
    std::fs::create_dir_all(&key).unwrap();
    std::fs::write(key.join("k.nc"), "G0 X1\n").unwrap();
    refresh(&ui);
    assert_eq!(shown(&ui), ("cnc/CLE".into(), vec!["k.nc".into()]));
    ui.invoke_folder_up();
    refresh(&ui);
    assert_eq!(shown(&ui), ("cnc".into(), vec!["CLE".into()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// One folder at a time: a tap enters a folder, the arrow goes back up, and a folder deleted meanwhile (from the web)
/// brings the list back to the top level.
#[test]
fn the_files_page_walks_folders() {
    let ui = crate::testutil::window();
    let (tx, _rx) = std::sync::mpsc::channel();
    let dir = std::env::temp_dir().join(format!("cnc-walk-folders-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a/b")).unwrap();
    std::fs::write(dir.join("a/x.nc"), "G0 X1\n").unwrap();
    std::fs::write(dir.join("y.nc"), "G0 X1\n").unwrap();
    let app = Rc::new(std::cell::RefCell::new(App::new(tx, Rc::new(VecModel::default()))));
    app.borrow_mut().roots = crate::job::files::Roots {
        gcodes: dir.clone(),
        usb: None,
    };
    let _refresh_ports = super::callbacks::wire(&ui, &app);
    let shown = |ui: &crate::AppWindow| {
        use slint::Model;
        let files = ui.get_files();
        (
            ui.get_files_folder().to_string(),
            (0..files.row_count())
                .filter_map(|i| files.row_data(i))
                .map(|f| f.name.to_string())
                .collect::<Vec<_>>(),
        )
    };
    super::file_list::refresh_files(&ui, &mut app.borrow_mut());
    assert_eq!(shown(&ui), ("".into(), vec!["a".into(), "y.nc".into()]));
    ui.invoke_load_file(0);
    assert_eq!(shown(&ui), ("a".into(), vec!["b".into(), "x.nc".into()]));
    ui.invoke_load_file(0);
    assert_eq!(shown(&ui), ("a/b".into(), vec![]));
    ui.invoke_folder_up();
    assert_eq!(shown(&ui).0, "a");
    std::fs::remove_dir_all(dir.join("a")).unwrap();
    super::file_list::refresh_files(&ui, &mut app.borrow_mut());
    assert_eq!(shown(&ui), ("".into(), vec!["y.nc".into()]));
    let _ = std::fs::remove_dir_all(dir);
}

/// Comments and blank lines are never sent, but every number the user reads or types is the file's: the resume at a
/// comment starts at the next program line, and the progress and the stop name file lines.
#[test]
fn a_resume_after_comments_uses_the_lines_of_the_file() {
    use crate::actions::Origin;
    use crate::machine::link::{ADDED, Cmd, Ev};
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    // This machine's travel is positive from the homing corner: the work zero inside it.
    a.wco = crate::machine::grbl::Pos {
        x: 100.0,
        y: 100.0,
        z: -40.0,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    a.tx = tx;
    let dir = std::env::temp_dir().join(format!("cnc-file-lines-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("commentaires.nc");
    let easyshape = r#"(easycam op n=1 type=profile tool=1 file="Trace 2" feed=1200 plunge=150 spindle=8000 depth=3 step=1 zmin=-3)"#;
    std::fs::write(
        &path,
        format!("{easyshape}\r\nG21 G90\r\n(approche)\r\nG0 Z5\r\nG0 X10 Y10\r\nG1 Z-1 F150\r\n(passe 1)\r\n; fin de l'approche\r\nG1 X30\r\nG1 Y30\r\nG0 Z5\r\n"),
    )
    .unwrap();
    super::job::load_file(&ui, &mut a, path).unwrap();
    assert_eq!(a.file_lines, [2, 4, 5, 6, 9, 10, 11]);
    // No resume file written into the directory every test App reads.
    a.job_path = None;
    let load = a.load_id;
    let refused = |a: &mut App, line| super::perform::perform(&ui, a, Action::ResumeAt { load, line }, Origin::Screen);
    // The first program line (file line 2) has nothing before it; past file line 11 there is nothing left to run.
    for line in [0, 2, 12] {
        assert_eq!(
            refused(&mut a, line),
            Err("Ligne à choisir entre 4 et 11".into()),
            "{line}"
        );
    }
    // File line 7 is a comment: the resume starts at « G1 X30 », file line 9, cleaned line 4.
    let r = super::perform::perform(&ui, &mut a, Action::ResumeAt { load, line: 7 }, Origin::Screen);
    assert_eq!(r, Ok(()), "{}", travel_warning(&a, false));
    let Some(Cmd::StartJob(job)) = rx.try_iter().find(|c| matches!(c, Cmd::StartJob(_))) else {
        panic!("no job sent");
    };
    let first = job.source.iter().position(|&s| s != ADDED).unwrap();
    assert_eq!((job.source[first], job.lines[first].as_str()), (4, "G1X30"));
    assert_eq!(job.file_lines, a.file_lines);
    assert_eq!(a.job_first, 4);
    assert_eq!(
        a.start_notice.as_ref().map(|n| n.0.as_str()),
        Some("Reprise à la ligne 9")
    );
    super::events::on_event(&ui, &mut a, Ev::JobStarted(job.lines.len()));
    super::events::on_event(
        &ui,
        &mut a,
        Ev::JobProgress {
            acked: 8,
            total: job.lines.len(),
            line: 5,
        },
    );
    assert_eq!(super::events::file_progress(&a), (9, 11));
    super::events::on_event(&ui, &mut a, Ev::JobAborted("STOP".into()));
    assert_eq!(a.resume_hint, Some(9));
    assert!(
        ui.get_message().contains("reprise possible à la ligne 9"),
        "{}",
        ui.get_message()
    );
}

/// A stop during a tool change resumes at the M6, in file lines, even with comments before it: the link reports the
/// M6 by its file line, and the App keeps both numberings apart.
#[test]
fn a_stop_during_a_tool_change_after_comments_resumes_at_the_m6() {
    use crate::machine::link::Ev;
    let ui = crate::testutil::window();
    let mut a = homed_app("VZH", 3, [100.0, 100.0, -10.0]);
    let dir = std::env::temp_dir().join(format!("cnc-m6-lines-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("m6.nc");
    std::fs::write(
        &path,
        "(outil 1)\nG21 G90\n\n(passe)\nG0 Z5\nG1 Z-1 F150\n(changement)\nT2 M6\nG1 X10\n",
    )
    .unwrap();
    super::job::load_file(&ui, &mut a, path).unwrap();
    assert_eq!(a.file_lines, [2, 5, 6, 8, 9]);
    a.job_path = None;
    super::events::on_event(&ui, &mut a, Ev::JobStarted(5));
    super::events::on_event(&ui, &mut a, Ev::ToolChange { tool: Some(2), line: 8 });
    assert_eq!(a.tool_change_line, Some(3), "cleaned index of « T2M6 »");
    super::events::on_event(&ui, &mut a, Ev::JobAborted("STOP".into()));
    assert_eq!(a.resume_hint, Some(8));
    let _ = std::fs::remove_dir_all(&dir);
}
