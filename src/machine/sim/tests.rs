use super::*;

fn drain(s: &mut Sim) -> String {
    let mut out = String::new();
    let mut buf = [0u8; 256];
    while let Ok(n) = s.read(&mut buf) {
        out.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    out
}

/// Simulator past its power-up alarm (`$X`), at rest.
fn idle(opts: SimOptions) -> Sim {
    let mut s = Sim::with(opts, None);
    s.write_all(b"$X\n").unwrap();
    drain(&mut s);
    s
}

fn logged(opts: SimOptions) -> (Sim, SimLogRef) {
    let log = SimLogRef::default();
    let mut s = Sim::with(opts, Some(log.clone()));
    s.write_all(b"$X\n").unwrap();
    drain(&mut s);
    *log.lock().unwrap() = SimLog::default();
    (s, log)
}

#[test]
fn jog_moves_and_zero() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"$J=G91G21X10F6000\n").unwrap();
    assert!(drain(&mut s).contains("ok"));
    std::thread::sleep(Duration::from_millis(150));
    s.write_all(b"?").unwrap();
    let st = drain(&mut s);
    assert!(st.contains("MPos:10.000"), "{st}");
    s.write_all(b"G10L20P1X0\n").unwrap();
    drain(&mut s);
    assert_eq!(s.wco[0], 10.0);
}

/// The pad aims at machine coordinates (`$J=G53 G90`) once the travel is known: the work offset must not apply.
#[test]
fn g53_jog_aims_at_machine_coordinates() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"G10L20P1X-30\n").unwrap();
    drain(&mut s);
    s.write_all(b"$J=G53 G90 G21 X10.000 F6000\n").unwrap();
    assert!(drain(&mut s).contains("ok"));
    std::thread::sleep(Duration::from_millis(150));
    s.write_all(b"?").unwrap();
    let st = drain(&mut s);
    assert!(st.contains("MPos:10.000"), "{st}");
}

#[test]
fn probe_sets_z_zero_on_plate() {
    let mut s = idle(SimOptions::default());
    s.write_all(
        b"G21G91G38.2Z-40F100
G10L20P1Z20
",
    )
    .unwrap();
    let out = drain(&mut s);
    assert!(out.contains("[PRB:0.000,0.000,-10.000:1]"), "{out}");
    // contact à -10 machine, dessus de plaque = Z20 pièce
    assert_eq!(s.wco[2], -30.0);
}

/// GRBL runs `$H` to the end before answering it, and reads no other line meanwhile (`system_execute_line`
/// returns from `mc_homing_cycle` first): an early `ok` tells the link homing is over while `?` still gets no
/// answer, and its watchdog drops the board.
#[test]
fn homing_is_answered_when_the_cycle_ends() {
    let mut s = Sim::with(
        SimOptions {
            speed: 100.0,
            ..Default::default()
        },
        None,
    );
    drain(&mut s);
    s.pos = [100.0, 0.0, 0.0];
    s.planned = s.pos;
    s.write_all(b"$H\nG0X5\n").unwrap();
    let early = drain(&mut s);
    assert!(!early.contains("ok"), "ok before the end of homing: {early:?}");
    let t = Instant::now();
    let mut buf = [0u8; 256];
    loop {
        assert!(t.elapsed() < Duration::from_secs(1), "homing never answered");
        if let Ok(n) = s.read(&mut buf)
            && String::from_utf8_lossy(&buf[..n]).contains("ok")
        {
            break;
        }
    }
    // Read on the answer itself: the next line starts moving right after.
    assert_eq!(s.pos[0], 0.0, "ok while still homing");
}

/// With `$22=1`, grbl 1.1h (`HOMING_INIT_LOCK`, on by default) powers up in Alarm and refuses G-code until `$H` or
/// `$X`. A soft reset keeps the state it had (`main.c`): unlocked, it comes back Idle.
#[test]
fn power_up_with_homing_enabled_is_locked() {
    let mut s = Sim::new();
    let out = drain(&mut s);
    assert!(out.contains("[MSG:'$H'|'$X' to unlock]"), "{out}");
    s.write_all(b"?").unwrap();
    assert!(drain(&mut s).contains("<Alarm|"));
    s.write_all(b"G0X1\n").unwrap();
    assert!(drain(&mut s).contains("error:9"));
    s.write_all(b"$X\n").unwrap();
    drain(&mut s);
    s.write_all(&[0x18]).unwrap();
    let out = drain(&mut s);
    assert!(!out.contains("unlock"), "{out}");
    s.write_all(b"?").unwrap();
    assert!(drain(&mut s).contains("<Idle|"));
}

/// `$HZ` ends Idle like `$H` (`system.c`): it is how the screen clears an ALARM:5 after a missed probe.
#[test]
fn single_axis_homing_clears_the_alarm() {
    let mut s = Sim::with(
        SimOptions {
            speed: 1000.0,
            ..Default::default()
        },
        None,
    );
    drain(&mut s);
    s.write_all(b"$HZ\n").unwrap();
    settle(&mut s);
    s.write_all(b"?").unwrap();
    let st = drain(&mut s);
    assert!(st.contains("<Idle|"), "{st}");
}

/// A `$J=` without G90/G91 or G20/G21 takes the parser's modes (`gcode.c` copies `gc_state.modal`).
#[test]
fn jog_follows_the_modal_distance_and_units() {
    let mut s = idle(SimOptions {
        speed: 1000.0,
        ..Default::default()
    });
    s.write_all(b"G91\n$J=X10F6000\n").unwrap();
    settle(&mut s);
    s.write_all(b"G90G20\n$J=G91X1F100\n").unwrap();
    settle(&mut s);
    s.write_all(b"?").unwrap();
    let st = drain(&mut s);
    assert!(st.contains("MPos:35.400"), "{st}");
}

/// GRBL drops `/` from a line (`protocol.c`), like the link's `clean_gcode_line`.
#[test]
fn slash_is_dropped_from_a_line() {
    let mut s = idle(SimOptions {
        speed: 1000.0,
        ..Default::default()
    });
    s.write_all(b"G0X1/0\n").unwrap();
    let out = settle(&mut s);
    assert!(!out.contains("error"), "{out}");
    s.write_all(b"?").unwrap();
    let st = drain(&mut s);
    assert!(st.contains("MPos:10.000"), "{st}");
}

/// M0 (`gcode.c`): GRBL ends the moves before it, holds (Hold:0) and answers the line only once `~` resumes.
#[test]
fn m0_holds_until_resume() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"M0\nG0X1\n").unwrap();
    assert!(!drain(&mut s).contains("ok"), "M0 answered before the resume");
    s.write_all(b"?").unwrap();
    assert!(drain(&mut s).contains("<Hold:0|"));
    s.write_all(b"~").unwrap();
    assert_eq!(drain(&mut s).matches("ok").count(), 2);
}

/// Runs the simulator long enough for short moves to finish (time sped up).
fn settle(s: &mut Sim) -> String {
    let t = Instant::now();
    let mut out = String::new();
    while t.elapsed() < Duration::from_millis(100) {
        out += &drain(s);
    }
    out
}

fn fast(soft_limits: bool, hard_limits: bool) -> Sim {
    idle(SimOptions {
        speed: 1000.0,
        soft_limits,
        hard_limits,
        ..Default::default()
    })
}

/// `$20=1`: a jog past the travel is refused (error:15); a G-code move raises ALARM:2, then GRBL answers
/// nothing, not even `?`, until a reset.
#[test]
fn soft_limits_refuse_jogs_and_lock_on_gcode() {
    let mut s = fast(true, true);
    s.write_all(b"$J=G91X-5F1000\n").unwrap();
    assert!(settle(&mut s).contains("error:15"));
    s.write_all(b"G0X-5\n").unwrap();
    let out = settle(&mut s);
    assert!(out.contains("ALARM:2") && out.contains("Reset to continue"), "{out}");
    s.write_all(b"?").unwrap();
    assert_eq!(settle(&mut s), "");
    s.write_all(&[0x18]).unwrap();
    s.write_all(b"?").unwrap();
    let out = settle(&mut s);
    assert!(out.contains("Grbl 1.1h") && out.contains("<Alarm"), "{out}");
}

/// `$20=1` still holds in check mode and for a probe (`mc_line` checks the soft limits before leaving check mode,
/// `mc_probe_cycle` goes through `mc_line`): a target past the travel raises ALARM:2 without moving. A probe in check
/// mode returns before `mc_line`.
#[test]
fn soft_limits_hold_in_check_mode_and_for_a_probe() {
    let mut s = fast(true, true);
    s.write_all(b"$C\nG91G0X300\nG38.2Z-100F100\n").unwrap();
    let out = settle(&mut s);
    assert!(!out.contains("ALARM") && !out.contains("[PRB"), "{out}");
    // Nothing moves in check mode, a probe included.
    assert_eq!(s.pos, [0.0; 3]);
    // X600 in program position: past the 400 mm travel.
    s.write_all(b"G0X300\n").unwrap();
    let out = settle(&mut s);
    assert!(out.contains("ALARM:2") && out.contains("Reset to continue"), "{out}");

    let mut s = fast(true, true);
    s.write_all(b"G91G38.2Z-100F100\n").unwrap();
    let out = settle(&mut s);
    assert!(out.contains("ALARM:2") && !out.contains("[PRB"), "{out}");
    assert_eq!(s.pos, [0.0; 3]);
}

/// G10 L2 sets the offset itself (`gcode.c`), L20 sets it so the current position reads the value; a set other
/// than the active G54 leaves the work offset as it is.
#[test]
fn g10_l2_sets_the_offset_and_l20_the_position() {
    let mut s = fast(false, true);
    s.write_all(b"G53G0X100Z-10\n").unwrap();
    settle(&mut s);
    s.write_all(b"G10L2P1X20Z-40\n").unwrap();
    settle(&mut s);
    assert_eq!(s.wco, [20.0, 0.0, -40.0]);
    s.write_all(b"G10L2P2X50\nG10L20P0X0\n").unwrap();
    settle(&mut s);
    assert_eq!(s.wco, [100.0, 0.0, -40.0]);
}

/// `$20`, `$21` and `$130`-`$132` written with `$n=` take effect and are read back by `$$`, like GRBL.
#[test]
fn settings_written_take_effect() {
    let mut s = fast(false, true);
    s.write_all(b"$20=1\n$130=300\n$$\n").unwrap();
    let out = settle(&mut s);
    assert!(out.contains("$20=1") && out.contains("$130=300.000"), "{out}");
    s.write_all(b"G53G0X350\n").unwrap();
    assert!(settle(&mut s).contains("ALARM:2"));
}

/// GRBL stores a startup line only in Idle (`$N…=`, error:8 in Alarm: « Prevents motion during ALARM »).
#[test]
fn startup_lines_are_stored_only_in_idle() {
    let mut s = Sim::new();
    drain(&mut s);
    s.write_all(b"$N0=G0X1\n").unwrap();
    assert!(drain(&mut s).contains("error:8"));
    s.write_all(b"$X\n$N0=G0X1\n").unwrap();
    assert!(!drain(&mut s).contains("error"));
}

/// The line waiting for planner space when a limit switch trips gets its `ok` once the reset ends the alarm loop
/// (`mc_line` returns on abort), before the welcome.
#[test]
fn line_blocked_on_a_full_planner_is_answered_after_a_limit_alarm() {
    let mut s = idle(SimOptions {
        speed: 1000.0,
        ..Default::default()
    });
    s.write_all(b"G53G0X100\n").unwrap();
    settle(&mut s);
    // A 100 mm move into the X switch, then enough short lines to fill the planner and leave one waiting.
    let mut lines = b"G91G1X-150F100\n".to_vec();
    for _ in 0..PLANNER {
        lines.extend_from_slice(b"X1\n");
    }
    s.write_all(&lines).unwrap();
    let out = settle(&mut s);
    assert!(out.contains("ALARM:1"), "{out}");
    s.write_all(&[0x18]).unwrap();
    let out = drain(&mut s);
    let ok = out.find("ok").expect("blocked line not answered");
    assert!(ok < out.find("Grbl").unwrap(), "{out}");
}

/// `$20=0`, `$21=1` (4040-PRO factory settings): a move past the travel runs into the switch, ALARM:1.
#[test]
fn hard_limits_stop_at_the_switch() {
    let mut s = fast(false, true);
    s.write_all(b"$J=G91X-5F1000\n").unwrap();
    let out = settle(&mut s);
    assert!(out.contains("ALARM:1"), "{out}");
    s.write_all(b"?").unwrap();
    assert_eq!(settle(&mut s), "");
}

#[test]
fn without_limits_moves_go_through() {
    let mut s = fast(false, false);
    s.write_all(b"G0X-5\n").unwrap();
    let out = settle(&mut s);
    assert!(!out.contains("ALARM") && !out.contains("error"), "{out}");
    assert_eq!(s.pos[0], -5.0);
}

#[test]
fn settings_report_the_limit_switches() {
    let mut s = fast(true, false);
    s.write_all(b"$$\n").unwrap();
    let out = settle(&mut s);
    assert!(out.contains("$20=1") && out.contains("$21=0"), "{out}");
}

/// Genmitsu 4040-PRO MAX, ARM32 V3.8: every `$$` value is followed by a description.
#[test]
fn described_settings_look_like_the_real_board() {
    let mut s = idle(SimOptions {
        described_settings: true,
        ..Default::default()
    });
    s.write_all(b"$$\n").unwrap();
    let out = settle(&mut s);
    assert!(
        out.contains("$22=1 (home cycle,bool)\r\n") && out.contains("$130=400.000 (X aixs max travel:mm)\r\n"),
        "{out}"
    );
    assert!(
        out.lines().filter(|l| l.starts_with('$')).all(|l| l.ends_with(')')),
        "{out}"
    );
}

/// The screen's spindle state comes from `$G`: always answering M5 hid it on the PC.
#[test]
fn modal_report_follows_the_spindle() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"M3S1000\n$G\n").unwrap();
    let on = drain(&mut s);
    assert!(on.contains(" M3 "), "{on}");
    s.write_all(b"M5\n$G\n").unwrap();
    let mut off = drain(&mut s);
    s.write_all(b"?").unwrap();
    off += &drain(&mut s);
    assert!(off.contains(" M5 ") && off.contains("FS:0,0"), "{off}");
    // GRBL keeps the last S: M3 alone turns the spindle back on.
    s.write_all(b"M3\n$G\n").unwrap();
    let again = drain(&mut s);
    assert!(again.contains(" M3 ") && again.contains("S1000]"), "{again}");
    // A program end stops it.
    s.write_all(b"M30\n$G\n").unwrap();
    let end = drain(&mut s);
    assert!(end.contains(" M5 "), "{end}");
}

/// Plus de 127 octets non lus : GRBL perd les suivants, le journal le signale.
#[test]
fn rx_buffer_overflow_is_detected() {
    let (mut s, log) = logged(SimOptions::default());
    // Planification pleine : les lignes restent dans le tampon de réception.
    for i in 0..PLANNER {
        s.write_all(format!("G1X{}F10\n", i + 1).as_bytes()).unwrap();
        drain(&mut s);
    }
    s.write_all(&[b'G'; RX_USABLE]).unwrap();
    assert!(!log.lock().unwrap().overflow);
    s.write_all(b"\n").unwrap();
    let l = log.lock().unwrap();
    assert!(l.overflow);
    assert_eq!(l.max_rx, RX_USABLE);
}

#[test]
fn grbl_limits_and_unsupported_codes() {
    let mut s = idle(SimOptions::default());
    let long = format!("G1X1{}F100\n", "0".repeat(80));
    s.write_all(long.as_bytes()).unwrap();
    assert!(drain(&mut s).contains("error:11"));
    for (line, code) in [("M6T2\n", "error:20"), ("G41X1\n", "error:20"), ("G1X\n", "error:2")] {
        s.write_all(line.as_bytes()).unwrap();
        assert!(drain(&mut s).contains(code), "{line}");
    }
    s.write_all(b"G0 Z-1 (commentaire) ; fin\n").unwrap();
    assert!(drain(&mut s).contains("ok"));
}

/// Like `gcode.c`: axis words under G80 are refused even on G28 (error:31), an explicit G2/G3 needs an axis word
/// (error:26); G28 moves only the named axes to the stored position.
#[test]
fn motion_mode_errors_like_grbl() {
    let (mut s, log) = logged(SimOptions::default());
    for (line, answer) in [
        ("G80\n", "ok"),
        ("G91G28Z0\n", "error:31"),
        ("G0\n", "ok"),
        ("G2\n", "error:26"),
        ("G0X10Y20Z-5\n", "ok"),
        ("G91G28Z0\n", "ok"),
    ] {
        s.write_all(line.as_bytes()).unwrap();
        assert!(drain(&mut s).contains(answer), "{line}");
    }
    let l = log.lock().unwrap();
    assert_eq!(l.moves.last().map(|m| m.target), Some([10.0, 20.0, 0.0]));
}

/// Octets envoyés pendant le démarrage perdus, puis message d'accueil.
#[test]
fn boot_drops_bytes_then_welcomes() {
    let (mut s, log) = logged(SimOptions {
        boot: Duration::from_millis(100),
        ..Default::default()
    });
    s.write_all(b"$$\n?").unwrap();
    assert_eq!(drain(&mut s), "");
    std::thread::sleep(Duration::from_millis(120));
    let out = drain(&mut s);
    assert!(out.contains("Grbl 1.1h") && !out.contains("$130"), "{out}");
    assert!(log.lock().unwrap().lines.is_empty());
}

#[test]
fn wco_and_ov_are_periodic() {
    let mut s = idle(SimOptions::default());
    let reports: Vec<String> = (0..12)
        .map(|_| {
            s.write_all(b"?").unwrap();
            drain(&mut s)
        })
        .collect();
    assert!(reports[0].contains("WCO:") && !reports[1].contains("WCO:"));
    assert!(reports[1].contains("Ov:"));
    assert_eq!(reports.iter().filter(|r| r.contains("WCO:")).count(), 2);
}

/// Index of each needle in `out`, in order; panics on a missing one.
fn order(out: &str, needles: &[&str]) -> Vec<usize> {
    needles
        .iter()
        .map(|n| out.find(n).unwrap_or_else(|| panic!("{n} missing in {out:?}")))
        .collect()
}

/// In Hold GRBL reads no line (`protocol_exec_rt_suspend` blocks the main loop): the next line waits for `~`.
#[test]
fn hold_reads_no_line_until_resumed() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"G1X100F100\n").unwrap();
    assert!(drain(&mut s).contains("ok"));
    s.write_all(b"!G0X1\n").unwrap();
    assert!(!drain(&mut s).contains("ok"), "line read during the hold");
    std::thread::sleep(BRAKE + Duration::from_millis(50));
    s.write_all(b"~").unwrap();
    assert!(drain(&mut s).contains("ok"));
}

/// `!` in Run brakes first (Hold:1, still moving): a reset then raises ALARM:3, `~` is ignored, and Hold:0 only
/// comes once stopped (wiki « Hold:1 … Reset will throw an alarm », motion_control.c `mc_reset`).
#[test]
fn hold_brakes_before_hold_0() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"G1X100F600\n").unwrap();
    drain(&mut s);
    s.write_all(b"!?").unwrap();
    assert!(drain(&mut s).contains("<Hold:1|"));
    s.write_all(&[0x18]).unwrap();
    assert!(drain(&mut s).contains("ALARM:3"), "reset while braking raised no alarm");

    let mut s = idle(SimOptions::default());
    s.write_all(b"G1X100F600\n").unwrap();
    drain(&mut s);
    s.write_all(b"!~").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    s.write_all(b"?").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("<Hold:0|"), "~ resumed while braking: {out}");
}

/// `!` in Idle gives Hold:0 at once (protocol.c), and lines wait for `~` as in any hold.
#[test]
fn hold_in_idle_is_hold_0() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"!?").unwrap();
    assert!(drain(&mut s).contains("<Hold:0|"));
    s.write_all(b"G0X1\n").unwrap();
    assert!(!drain(&mut s).contains("ok"), "line read during the hold");
    s.write_all(b"~?").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("ok") && !out.contains("Hold"), "{out}");
}

/// `!` during a jog cancels it, as 0x85 does: GRBL never puts a jog in Hold.
#[test]
fn hold_cancels_a_jog() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"$J=G91X100F100\n").unwrap();
    drain(&mut s);
    s.write_all(b"!?").unwrap();
    assert!(drain(&mut s).contains("<Idle|"));
}

/// Fills the planner with slow moves, plus one line left waiting for room; returns the `ok` count.
fn overfill_planner(s: &mut Sim) -> usize {
    (0..=PLANNER)
        .map(|i| {
            s.write_all(format!("G1X{}F10\n", i + 1).as_bytes()).unwrap();
            drain(s).matches("ok").count()
        })
        .sum()
}

/// A reset in motion: GRBL reports the alarm before rebooting, and answers the line stuck on a full planner
/// (`mc_line` returns on the abort, then `ok`). During `$H` the alarm is 6 and the `$H` gets its `ok`.
#[test]
fn reset_reports_the_alarm_then_reboots() {
    let mut s = idle(SimOptions::default());
    assert_eq!(overfill_planner(&mut s), PLANNER);
    s.write_all(&[0x18]).unwrap();
    let out = drain(&mut s);
    let at = order(&out, &["ALARM:3", "ok", "Grbl 1.1h"]);
    assert!(at.is_sorted(), "{out:?}");

    let mut s = idle(SimOptions::default());
    s.pos = [100.0, 0.0, 0.0];
    s.write_all(b"$H\n").unwrap();
    drain(&mut s);
    s.write_all(&[0x18]).unwrap();
    let out = drain(&mut s);
    let at = order(&out, &["ALARM:6", "ok", "Grbl 1.1h"]);
    assert!(at.is_sorted(), "{out:?}");
}

/// A reset in Hold:0 raises no alarm; the line stuck on a full planner still gets its `ok`.
#[test]
fn reset_in_hold_raises_no_alarm() {
    let mut s = idle(SimOptions::default());
    overfill_planner(&mut s);
    s.write_all(b"!").unwrap();
    std::thread::sleep(BRAKE + Duration::from_millis(50));
    s.write_all(&[0x18]).unwrap();
    let out = drain(&mut s);
    assert!(!out.contains("ALARM"), "{out:?}");
    assert!(order(&out, &["ok", "Grbl 1.1h"]).is_sorted(), "{out:?}");
}

/// `$` commands outside the states `system_execute_line` allows get error:8, and G-code during a jog error:9.
#[test]
fn dollar_commands_check_the_state() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"G1X100F100\n").unwrap();
    drain(&mut s);
    for cmd in ["$$", "$H", "$#", "$I", "$C", "$110=3000", "$J=G91X1F100"] {
        s.write_all(format!("{cmd}\n").as_bytes()).unwrap();
        assert!(drain(&mut s).contains("error:8"), "{cmd} accepted in Run");
    }
    assert_eq!(s.state(), "Run", "a refused $H must leave the motion running");
    s.write_all(b"$G\n").unwrap();
    assert!(drain(&mut s).contains("ok"), "$G is allowed in any state");

    let mut s = idle(SimOptions::default());
    s.write_all(b"$J=G91X100F100\nG0X1\n").unwrap();
    assert!(drain(&mut s).contains("error:9"), "G-code accepted during a jog");

    let mut s = idle(SimOptions::default());
    s.alarm = true;
    for (cmd, answer) in [
        ("$C", "error:8"),
        ("$J=G91X1F100", "error:8"),
        ("$$", "ok"),
        ("$#", "ok"),
    ] {
        s.write_all(format!("{cmd}\n").as_bytes()).unwrap();
        assert!(drain(&mut s).contains(answer), "{cmd} in Alarm");
    }
}

/// A homing that finds no switch: ALARM:9, then the `ok` of `$H`, then GRBL reboots, still in alarm.
#[test]
fn failed_homing_alarms_then_reboots() {
    let mut s = Sim::with(
        SimOptions {
            speed: 1000.0,
            homing_fails: true,
            ..Default::default()
        },
        None,
    );
    drain(&mut s);
    s.write_all(b"$H\n").unwrap();
    let out = settle(&mut s);
    assert!(order(&out, &["ALARM:9", "ok", "Grbl 1.1h"]).is_sorted(), "{out:?}");
    s.write_all(b"?").unwrap();
    assert!(drain(&mut s).contains("<Alarm|"));
}

/// Overrides as in grbl 1.1h (wiki « Feed Overrides »): feed and spindle ±10 / ±1 within 10–200 %, rapids
/// 100 / 50 / 25 %. The feed override leaves rapids alone.
#[test]
fn overrides_follow_grbl() {
    let mut s = idle(SimOptions::default());
    s.write_all(&[0x91, 0x93, 0x93, 0x96, 0x9A, 0x9D]).unwrap();
    s.write_all(b"??").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("|Ov:112,50,109"), "{out}");

    let mut s = idle(SimOptions::default());
    s.write_all(&[0x92; 12]).unwrap();
    // 5 mm at 2000 mm/min: 150 ms; 1.5 s if the 10 % feed override slowed it.
    s.write_all(b"G0X5\n").unwrap();
    drain(&mut s);
    std::thread::sleep(Duration::from_millis(300));
    s.write_all(b"?").unwrap();
    assert!(drain(&mut s).contains("MPos:5.000"), "feed override applied to a rapid");
}

/// A reset brings back GRBL's power-up state (`gc_init`, `main.c`): no feed rate, overrides at 100 %, G92 offset
/// cleared. The G54 offset, kept in EEPROM, stays.
#[test]
fn reset_restores_the_power_up_state() {
    let mut s = fast(false, false);
    s.write_all(b"G10L20P1X0\nG1X1F100\nG92X0\n").unwrap();
    s.write_all(&[0x91]).unwrap();
    settle(&mut s);
    s.write_all(&[0x18]).unwrap();
    settle(&mut s);
    s.write_all(b"??").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("|Ov:100,100,100"), "{out}");
    assert!(out.contains("|WCO:0.000,"), "G92 kept: {out}");
    s.write_all(b"G1X2\n").unwrap();
    assert!(drain(&mut s).contains("error:22"), "feed kept across the reset");
}

/// `$RST=` restores the defaults, then GRBL resets itself (`system.c`).
#[test]
fn restoring_defaults_resets_the_board() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"$RST=$\n").unwrap();
    let out = drain(&mut s);
    assert!(
        order(&out, &["[MSG:Restoring defaults]", "ok", "Grbl 1.1h"]).is_sorted(),
        "{out}"
    );
}

/// The line that raised ALARM:2 gets its `ok` once the reset ends the alarm loop, and a board that boots in alarm
/// says how to unlock it.
#[test]
fn soft_limit_line_is_answered_after_the_reset() {
    let mut s = fast(true, true);
    s.write_all(b"G0X-5\n").unwrap();
    settle(&mut s);
    s.write_all(&[0x18]).unwrap();
    let out = settle(&mut s);
    assert!(
        order(&out, &["ok", "Grbl 1.1h", "[MSG:'$H'|'$X' to unlock]"]).is_sorted(),
        "{out}"
    );
}

/// Palpage sur un plan incliné : le contact dépend de X ; sonde déjà en contact : alarme 4.
#[test]
fn probe_follows_the_surface() {
    let (mut s, _) = logged(SimOptions {
        surface: Box::new(|x, _| -10.0 + 0.01 * x),
        ..Default::default()
    });
    s.write_all(b"G0X50\nG91G38.2Z-30F50\n").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("[PRB:50.000,0.000,-9.500:1]"), "{out}");
    s.write_all(b"?").unwrap();
    assert!(drain(&mut s).contains("Pn:P"));
    s.write_all(b"G38.2Z-1F50\n").unwrap();
    assert!(drain(&mut s).contains("ALARM:4"));
    s.write_all(b"$X\nG90G0Z-1\nG91G38.2Z-2F50\n").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("ALARM:5") && out.contains(":0]"), "{out}");
}

/// `gc_execute_line` checks the feed before looking at check mode: a G1 without F is error:22 under `$C` too, or
/// TESTER would pass a file the board refuses at its first cut.
#[test]
fn a_cut_without_feed_is_refused_in_check_mode() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"$C\nG1X10\n").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("error:22"), "{out}");
}

/// M2/M30 put G1 G90 M5 back (`gcode.c`, program flow completed) and say `[MSG:Pgm End]`: a program ending in G91
/// leaves the next one in G90 on the board.
#[test]
fn program_end_resets_the_modal_state() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"G91G0\nM3S1000\nM30\n").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("[MSG:Pgm End]"), "{out}");
    s.write_all(b"$G\n").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("[GC:G1 G54 G17 G21 G90 G94 M5"), "{out}");
}

/// GRBL commits a block to its state only once every check passed: a refused line changes no mode.
#[test]
fn a_refused_line_changes_no_mode() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"G91G1X10S500M3\n").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("error:22"), "{out}");
    s.write_all(b"$G\n").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("[GC:G0 G54 G17 G21 G90 G94 M5"), "{out}");
}

/// GRBL 1.1 (`RESTORE_OVERRIDES_AFTER_PROGRAM_END`) puts the overrides back to 100 % at M2/M30.
#[test]
fn program_end_restores_the_overrides() {
    let mut s = idle(SimOptions::default());
    s.write_all(&[0x91, 0x91]).unwrap();
    s.write_all(b"M30\n").unwrap();
    drain(&mut s);
    // The first report after the line carries the work offset, the next one the overrides.
    let mut out = String::new();
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(250));
        s.write_all(b"?").unwrap();
        out += &drain(&mut s);
    }
    assert!(out.contains("Ov:100,100,100"), "{out}");
}

/// GRBL syncs the planner before M2/M30 (`protocol_buffer_synchronize`): the last moves keep the operator's overrides.
#[test]
fn program_end_waits_for_the_moves() {
    let mut s = idle(SimOptions::default());
    s.write_all(&[0x91, 0x91]).unwrap();
    s.write_all(b"G1X100F100\nM30\n").unwrap();
    let mut out = drain(&mut s);
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(250));
        s.write_all(b"?").unwrap();
        out += &drain(&mut s);
    }
    assert!(out.contains("Ov:120,100,100"), "{out}");
    assert!(!out.contains("Pgm End"), "{out}");
}

/// GRBL refuses any G-code while it jogs (error:9): an M2 after a jog does not wait for the jog's end.
#[test]
fn program_end_during_a_jog_is_refused() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"$J=G91G21X50F500\nM2\n").unwrap();
    let out = drain(&mut s);
    assert!(out.contains("error:9"), "{out}");
}

/// GRBL syncs the planner before a spindle change (`spindle_sync`): an M5 after the last pass stops the spindle
/// when the pass ends, not when the line is read.
#[test]
fn a_spindle_change_waits_for_the_moves() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"M3S1000\nG1X100F100\nM5\n").unwrap();
    let mut out = drain(&mut s);
    std::thread::sleep(Duration::from_millis(250));
    s.write_all(b"?").unwrap();
    out += &drain(&mut s);
    assert!(out.contains(",1000"), "{out}");
}

/// `$Nn=line` runs the block to check it, like GRBL (`system.c`), then `$N` shows it.
#[test]
fn a_startup_line_runs_and_is_stored() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"$N0=G1X5\n").unwrap();
    assert!(drain(&mut s).contains("error:22"), "no feed");
    // `gc_execute_line` checks it: a `$` command is no G-code (error:1), it is neither run nor stored.
    s.write_all(b"$N0=$H\n").unwrap();
    assert!(drain(&mut s).contains("error:1"), "$H run as a startup line");
    // `$N` is refused while the machine moves (error:8): a line that does not move is read back at once.
    s.write_all(b"$N1=G90\n$N\n").unwrap();
    assert!(drain(&mut s).contains("$N1=G90"));
    s.write_all(b"$N0=G0X50\n").unwrap();
    drain(&mut s);
    std::thread::sleep(Duration::from_millis(250));
    s.write_all(b"?").unwrap();
    assert!(!drain(&mut s).contains("MPos:0.000,"), "the startup line did not move");
}

/// GRBL syncs a spindle command only when the spindle state changes (`spindle_sync`): an M3 repeated while it runs
/// does not stop the motion, a new S while it runs does.
#[test]
fn only_a_spindle_change_waits_for_the_moves() {
    let mut s = idle(SimOptions::default());
    s.write_all(b"M3S1000\nG1X100F100\nM3\nG1X0\n").unwrap();
    let mut out = drain(&mut s);
    std::thread::sleep(Duration::from_millis(250));
    s.write_all(b"$G\n").unwrap();
    out += &drain(&mut s);
    assert!(out.matches("ok").count() >= 4, "a repeated M3 waited: {out}");
    let mut s = idle(SimOptions::default());
    s.write_all(b"M3S1000\nG1X100F100\nS5000\n").unwrap();
    let mut out = drain(&mut s);
    std::thread::sleep(Duration::from_millis(250));
    s.write_all(b"?").unwrap();
    out += &drain(&mut s);
    assert!(out.contains(",1000>") || out.contains(",1000|"), "{out}");
}
