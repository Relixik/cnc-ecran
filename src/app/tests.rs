use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::actions::{self, Action};
use crate::job::gcode::MachineMove;
use crate::job::toolpath;

use super::Travel;
use super::format::fmt_ago;
use super::job::{
    axis_range, inch_report_text, job_summary, limits_text, machine_text, soft_limits_text, tool_change_text,
    wcs_reset_text, wcs_text,
};
use super::perform::{capped_feed, free_step, jog_from, screen_command};
use super::publish::{connected_msg, probe_summary};
use super::settings_view::edit_title;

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

#[test]
fn probe_summary_tells_contact_from_miss() {
    let at = Instant::now();
    assert_eq!(probe_summary(None).1, 0);
    assert_eq!(probe_summary(Some(&(at, Ok(-42.135)))).1, 1);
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
    let pending = (PathBuf::from("/g/boite.nc"), 41);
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
                // Variable de boucle : ses valeurs sont dans le `for … in [...]` au-dessus.
                let list = slint
                    .lines()
                    .take(i)
                    .filter(|f| f.contains(&format!("for {arg} in [")))
                    .last();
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

/// The limits check blocks a start when it cannot be done, except when homing is off ($22=0), where it is
/// impossible for good: a notice is shown at start instead.
#[test]
fn limits_check_blocks_when_the_travel_is_unknown() {
    let prog = Some(([0.0, 0.0, -1.0], [50.0, 40.0, 5.0]));
    assert!(limits_text(&Travel::Unknown, prog).contains("pas encore lue"));
    assert!(limits_text(&Travel::NotHomed, prog).contains("Prise d'origine pas faite"));
    assert_eq!(limits_text(&Travel::NoHoming, prog), "");
    assert_eq!(limits_text(&Travel::Unknown, None), "", "aucun programme chargé");
    let inside = Travel::Known([-100.0, -100.0, -30.0], [300.0, 300.0, 20.0]);
    assert_eq!(limits_text(&inside, prog), "");
    let low = Travel::Known([-100.0, -100.0, -0.5], [300.0, 300.0, 20.0]);
    assert!(limits_text(&low, prog).starts_with("Z : le programme descend"));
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
    assert_eq!(machine_text(&[mv(9, 530, -1.0)], lo, hi), "");
    let t = machine_text(&[mv(41, 280, 0.0)], lo, hi);
    assert!(t.contains("ligne 42") && t.contains("G28"), "{t}");
    let t = machine_text(&[mv(3, 530, 0.0)], lo, hi);
    assert!(t.contains("ligne 4") && t.contains("Z0"), "{t}");
    // Origin forced to 0: machine 0 is the pulled-off position, inside the travel.
    assert_eq!(machine_text(&[mv(41, 280, 0.0)], [0.0; 3], [400.0, 400.0, 78.0]), "");
}
