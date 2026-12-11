use super::*;

fn drain(s: &mut Sim) -> String {
    let mut out = String::new();
    let mut buf = [0u8; 256];
    while let Ok(n) = s.read(&mut buf) {
        out.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    out
}

fn logged(opts: SimOptions) -> (Sim, SimLogRef) {
    let log = SimLogRef::default();
    let mut s = Sim::with(opts, Some(log.clone()));
    drain(&mut s);
    (s, log)
}

#[test]
fn jog_moves_and_zero() {
    let mut s = Sim::new();
    drain(&mut s);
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

#[test]
fn probe_sets_z_zero_on_plate() {
    let mut s = Sim::new();
    drain(&mut s);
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
    let mut s = Sim::with(
        SimOptions {
            speed: 1000.0,
            soft_limits,
            hard_limits,
            ..Default::default()
        },
        None,
    );
    drain(&mut s);
    s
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

/// The screen's spindle state comes from `$G`: always answering M5 hid it on the PC.
#[test]
fn modal_report_follows_the_spindle() {
    let mut s = Sim::new();
    drain(&mut s);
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
    let mut s = Sim::new();
    drain(&mut s);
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
    let mut s = Sim::new();
    drain(&mut s);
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
