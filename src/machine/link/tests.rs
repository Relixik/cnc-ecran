use super::*;
use crate::machine::sim::{SimLogRef, SimMove, SimOptions};
use crate::testutil::fixtures;

fn worker() -> (Worker, Receiver<Ev>) {
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    w.open(SIM_PORT);
    (w, rx)
}

/// Worker on the simulator once connected, past its power-up alarm (`$X`) and at rest.
fn unlocked_worker() -> (Worker, Receiver<Ev>) {
    let (mut w, rx) = worker();
    run_for(&mut w, Duration::from_millis(100));
    w.handle_cmd(Cmd::Send("$X".into()));
    let t = Instant::now();
    while w.last_status.as_ref().is_none_or(|s| s.state != "Idle") || !w.pending.is_empty() {
        assert!(t.elapsed() < Duration::from_secs(5), "board still locked");
        w.pump().unwrap();
    }
    rx.try_iter().for_each(drop);
    (w, rx)
}

/// Surface of the stock, in machine Z; the work zero is set on it at X100 Y100 by `sim_worker`.
const STOCK_TOP: f64 = -40.0;

/// Worker on a simulator built with `opts`, work zero set on the stock; the test reads the simulator's log.
fn sim_worker(opts: SimOptions) -> (Worker, Receiver<Ev>, SimLogRef) {
    let (tx, rx) = mpsc::channel();
    let log = SimLogRef::default();
    let mut w = Worker::new(tx);
    w.port = Some(Box::new(Sim::with(opts, Some(log.clone()))));
    w.write_rt(b'\n');
    run_for(&mut w, Duration::from_millis(50));
    // The simulator powers up in Alarm, like the board with `$22=1`.
    w.handle_cmd(Cmd::Send("$X".into()));
    w.handle_cmd(Cmd::Send(format!("G53G0X100Y100Z{STOCK_TOP}")));
    w.handle_cmd(Cmd::Send("G10L20P1X0Y0Z0".into()));
    // GRBL refuses `$` commands while moving: the test starts with the machine at rest.
    let t = Instant::now();
    while w.last_status.as_ref().is_none_or(|s| s.state != "Idle") || !w.pending.is_empty() {
        assert!(t.elapsed() < Duration::from_secs(5), "setup move never ended");
        w.pump().unwrap();
    }
    *log.lock().unwrap() = Default::default();
    rx.try_iter().for_each(drop);
    (w, rx, log)
}

fn fast() -> SimOptions {
    SimOptions {
        speed: 1000.0,
        surface: Box::new(|_, _| STOCK_TOP),
        ..Default::default()
    }
}

/// Runs until the job ends (done or aborted) and returns every event.
fn run_job(w: &mut Worker, rx: &Receiver<Ev>, limit: Duration) -> Vec<Ev> {
    let t = Instant::now();
    let mut evs = Vec::new();
    while t.elapsed() < limit {
        w.pump().unwrap();
        evs.extend(rx.try_iter());
        if evs.iter().any(|e| matches!(e, Ev::JobDone | Ev::JobAborted(_))) {
            break;
        }
    }
    evs
}

fn aborts(evs: &[Ev]) -> Vec<&str> {
    evs.iter()
        .filter_map(|e| match e {
            Ev::JobAborted(m) => Some(m.as_str()),
            _ => None,
        })
        .collect()
}

/// Real-size files through the link: every line reaches GRBL once, in order, without overflowing its
/// 128-byte receive buffer.
#[test]
fn real_files_stream_without_loss_or_overflow() {
    for (name, text) in [
        ("isolation", fixtures::pcb_isolation()),
        ("perçage", fixtures::drilling()),
        ("détourage", fixtures::contour()),
    ] {
        let (mut w, rx, log) = sim_worker(fast());
        let lines = fixtures::cleaned(&text);
        w.handle_cmd(Cmd::StartJob(lines.clone().into()));
        let evs = run_job(&mut w, &rx, Duration::from_secs(30));
        let done = evs.iter().any(|e| matches!(e, Ev::JobDone));
        assert!(done, "{name} : usinage non terminé {:?}", aborts(&evs));
        let l = log.lock().unwrap();
        assert_eq!(l.lines, lines, "{name} : lignes perdues, doublées ou modifiées");
        assert!(
            !l.overflow && l.max_rx <= 127,
            "{name} : tampon dépassé ({} octets)",
            l.max_rx
        );
        assert!(l.max_rx > 100, "{name} : tampon sous-utilisé ({} octets)", l.max_rx);
    }
}

fn run_for(w: &mut Worker, d: Duration) {
    let t = Instant::now();
    while t.elapsed() < d {
        w.pump().unwrap();
    }
}

/// Une erreur en cours d'usinage, alors que les lignes suivantes sont déjà
/// dans le buffer et font bouger la machine, ne doit pas provoquer de reset
/// pendant le mouvement (alarme 3).
#[test]
fn error_mid_job_stops_without_alarm() {
    let (mut w, rx) = unlocked_worker();
    // G1 before any F: error:22.
    let job = ["G21G90", "G0X1", "G1X5", "G1X100F3000", "G1Y100", "G1X0"];
    w.handle_cmd(Cmd::StartJob(
        job.iter().map(|s| s.to_string()).collect::<Vec<_>>().into(),
    ));
    run_for(&mut w, Duration::from_millis(3000));
    let evs: Vec<Ev> = rx.try_iter().collect();
    assert!(
        evs.iter()
            .any(|e| matches!(e, Ev::JobAborted(m) if m.contains("Erreur 22")))
    );
    assert!(!evs.iter().any(|e| matches!(e, Ev::Alarm(_))), "alarme pendant l'arrêt");
    assert!(w.stopping.is_none(), "le reset final n'a pas été envoyé");
}

/// La fin d'usinage n'est annoncée qu'une fois les mouvements terminés.
#[test]
fn job_done_only_when_motion_finished() {
    let (mut w, rx) = unlocked_worker();
    w.handle_cmd(Cmd::StartJob(vec!["G1X20F1200".to_string()].into())); // 1 s de mouvement
    run_for(&mut w, Duration::from_millis(500));
    assert!(
        !rx.try_iter().any(|e| matches!(e, Ev::JobDone)),
        "fin annoncée trop tôt"
    );
    run_for(&mut w, Duration::from_millis(1000));
    assert!(rx.try_iter().any(|e| matches!(e, Ev::JobDone)));
}

#[test]
fn m6_detection() {
    assert_eq!(strip_m6("T2M6"), Some("T2".into()));
    assert_eq!(strip_m6("M06T3"), Some("T3".into()));
    assert_eq!(strip_m6("G0Z10M6"), Some("G0Z10".into()));
    assert_eq!(strip_m6("M6.0"), Some(String::new()));
    assert_eq!(strip_m6("M3S1000"), None);
    assert_eq!(strip_m6("G1X60Y6"), None);
    assert_eq!(strip_m6("M60"), None);
}

/// M6 : arrêt de l'envoi, suspension une fois immobile, commandes manuelles
/// possibles, puis reprise avec relance de la broche.
#[test]
fn tool_change_suspends_and_resumes() {
    let (mut w, rx) = unlocked_worker();
    let job = ["G21G90", "M3S12000", "G1X10F3000", "T2M6", "G1X20F3000", "M5"];
    w.handle_cmd(Cmd::StartJob(
        job.iter().map(|s| s.to_string()).collect::<Vec<_>>().into(),
    ));
    run_for(&mut w, Duration::from_millis(800));
    let evs: Vec<Ev> = rx.try_iter().collect();
    assert!(
        evs.iter()
            .any(|e| matches!(e, Ev::ToolChange { tool: Some(2), line: 4 }))
    );
    assert!(w.job.as_ref().unwrap().suspended);
    // Pendant la suspension, une commande manuelle passe (ex. palpage / jog).
    w.handle_cmd(Cmd::Send("$J=G91X1F3000".into()));
    run_for(&mut w, Duration::from_millis(300));
    assert!(w.user_q.is_empty());
    w.handle_cmd(Cmd::ResumeJob {
        raise: "G53 G0 Z-1".into(),
    });
    run_for(&mut w, Duration::from_millis(5000));
    let evs: Vec<Ev> = rx.try_iter().collect();
    assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "usinage non terminé");
    let sent: Vec<String> = evs
        .iter()
        .filter_map(|e| match e {
            Ev::Console { text, out: true } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        sent.contains(&"M3 S12000".to_string()),
        "broche non relancée : {sent:?}"
    );
}

/// Many posts write `T2` on its own line before `M6`: the banner still names the tool.
#[test]
fn tool_number_on_its_own_line_is_shown() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::StartJob(
        vec!["T2".to_string(), "M6".to_string(), "G0X1".to_string()].into(),
    ));
    w.pump().unwrap();
    port.answer("ok\r\nok\r\n");
    port.answer(IDLE);
    w.pump().unwrap();
    port.answer(IDLE);
    w.pump().unwrap();
    assert!(
        rx.try_iter()
            .any(|e| matches!(e, Ev::ToolChange { tool: Some(2), line: 2 }))
    );
}

/// Manual lines and macros during a tool change are written in mm and absolute: the suspension leaves the
/// program's G20/G91/G93 behind; the resume restores them.
#[test]
fn a_tool_change_leaves_the_program_units_and_distance_behind() {
    let (mut w, rx, _) = sim_worker(fast());
    w.handle_cmd(Cmd::StartJob(
        ["G20G91", "G0X0.1Y0.1", "T2M6", "G0X0.1"]
            .map(String::from)
            .to_vec()
            .into(),
    ));
    run_for(&mut w, Duration::from_secs(2));
    let evs: Vec<Ev> = rx.try_iter().collect();
    assert!(evs.iter().any(|e| matches!(e, Ev::ToolChange { .. })));
    let sent: Vec<String> = evs
        .iter()
        .filter_map(|e| match e {
            Ev::Console { text, out: true } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        sent.iter().any(|t| t.starts_with("M5") && t.contains("G21 G90 G94")),
        "{sent:?}"
    );
}

/// In check mode ($C) there is no tool to change: an M6 neither suspends the job nor stops the spindle.
#[test]
fn check_mode_runs_through_a_tool_change() {
    let (mut w, rx, _) = sim_worker(fast());
    w.handle_cmd(Cmd::Send("$C".into()));
    run_for(&mut w, Duration::from_millis(100));
    w.handle_cmd(Cmd::StartJob(
        ["G21G90", "M3S1000", "T2M6", "G0X1"].map(String::from).to_vec().into(),
    ));
    let evs = run_job(&mut w, &rx, Duration::from_secs(5));
    assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
    assert!(
        !evs.iter().any(|e| matches!(e, Ev::ToolChange { .. })),
        "suspendu en mode test"
    );
    let sent = evs
        .iter()
        .any(|e| matches!(e, Ev::Console { text, out: true } if text.starts_with("M5")));
    assert!(!sent, "M5 envoyé en mode test");
}

/// STOP pendant un mouvement : pause, puis reset une fois arrêté, sans alarme.
#[test]
fn stop_while_moving_has_no_alarm() {
    let (mut w, rx) = unlocked_worker();
    w.handle_cmd(Cmd::StartJob(vec!["G1X200F600".to_string()].into()));
    run_for(&mut w, Duration::from_millis(600));
    w.handle_cmd(Cmd::Stop);
    run_for(&mut w, Duration::from_millis(1500));
    let evs: Vec<Ev> = rx.try_iter().collect();
    assert!(!evs.iter().any(|e| matches!(e, Ev::Alarm(_))), "alarme pendant l'arrêt");
    assert!(w.stopping.is_none());
}

/// Attend le premier événement de connexion ou de déconnexion ; `None` si le thread grbl est mort.
fn next_link_event(rx: &Receiver<Ev>) -> Option<Ev> {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(e @ (Ev::Connected(_) | Ev::Disconnected(_))) => return Some(e),
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

/// Le bouton DÉCONNECTER (écran ou web), puis CONNECTER : le thread grbl doit survivre.
#[test]
fn reconnect_after_disconnect() {
    let (tx, rx) = spawn().unwrap();
    let _ = tx.send(Cmd::Connect(SIM_PORT.into()));
    assert!(matches!(next_link_event(&rx), Some(Ev::Connected(_))));
    let _ = tx.send(Cmd::Disconnect);
    assert!(matches!(next_link_event(&rx), Some(Ev::Disconnected(None))));
    let _ = tx.send(Cmd::Connect(SIM_PORT.into()));
    assert!(
        matches!(next_link_event(&rx), Some(Ev::Connected(_))),
        "thread grbl arrêté après la déconnexion"
    );
}

/// Connexion à un port absent alors qu'on est connecté : refus, puis le thread grbl doit survivre.
#[test]
fn reconnect_after_failed_connect() {
    let (tx, rx) = spawn().unwrap();
    let _ = tx.send(Cmd::Connect(SIM_PORT.into()));
    assert!(matches!(next_link_event(&rx), Some(Ev::Connected(_))));
    let _ = tx.send(Cmd::Connect("PORT_ABSENT".into()));
    assert!(matches!(next_link_event(&rx), Some(Ev::Disconnected(None))));
    assert!(matches!(next_link_event(&rx), Some(Ev::Disconnected(Some(_)))));
    // Le temps de recliquer : envoyée trop tôt, la commande serait lue avant `pump` et masquerait le bug.
    thread::sleep(Duration::from_millis(200));
    let _ = tx.send(Cmd::Connect(SIM_PORT.into()));
    assert!(
        matches!(next_link_event(&rx), Some(Ev::Connected(_))),
        "thread grbl arrêté après l'échec de connexion"
    );
}

/// $C validation: a job run in check mode must end (GRBL reports `Check`, never `Idle`).
#[test]
fn check_mode_job_finishes() {
    let (mut w, rx, _) = sim_worker(fast());
    w.handle_cmd(Cmd::Send("$C".into()));
    run_for(&mut w, Duration::from_millis(100));
    w.handle_cmd(Cmd::StartJob(fixtures::cleaned(&fixtures::drilling()).into()));
    let evs = run_job(&mut w, &rx, Duration::from_secs(5));
    assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
}

/// With `$20=1`, a check (`$C`) of a file that leaves the travel ends in ALARM:2 like on the board, not « done ».
#[test]
fn check_mode_fails_on_a_move_past_the_soft_limits() {
    let (mut w, rx, _) = sim_worker(SimOptions {
        soft_limits: true,
        ..fast()
    });
    w.handle_cmd(Cmd::Send("$C".into()));
    run_for(&mut w, Duration::from_millis(100));
    w.handle_cmd(Cmd::StartJob(vec!["G53G0Z-100".to_string()].into()));
    let evs = run_job(&mut w, &rx, Duration::from_secs(2));
    assert!(evs.iter().any(|e| matches!(e, Ev::Alarm(2))), "{:?}", aborts(&evs));
    assert!(!aborts(&evs).is_empty());
    assert!(w.limit_lock);
}

/// A board that resets when the port opens loses what was sent before its welcome message: `$$` must still
/// be read (travel for the limits check, rates for the estimate).
#[test]
fn settings_are_read_from_a_board_that_resets_on_open() {
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let opts = SimOptions {
        boot: Duration::from_millis(300),
        ..Default::default()
    };
    w.port = Some(Box::new(Sim::with(opts, None)));
    w.write_rt(b'\n');
    // What the screen sends on `Connected`.
    w.handle_cmd(Cmd::Send("$G".into()));
    w.handle_cmd(Cmd::Send("$$".into()));
    run_for(&mut w, Duration::from_millis(800));
    let got = rx
        .try_iter()
        .any(|e| matches!(e, Ev::Console { text, .. } if text.starts_with("$130=")));
    assert!(got, "$$ perdu pendant le démarrage de la carte");
}

/// After M6 the user probes (G0 retract, probe feed) before resuming: the program must go on with its own
/// modal state. Here `Z-0.1` after the change is a G1 plunge at F100, not a rapid.
#[test]
fn tool_change_restores_the_program_modal_state() {
    let (mut w, rx, log) = sim_worker(fast());
    let job = ["G21G90", "G0Z2", "G1Z-0.1F100", "X5", "Z2", "T2M6", "Z-0.1", "X10"];
    w.handle_cmd(Cmd::StartJob(
        job.iter().map(|s| s.to_string()).collect::<Vec<_>>().into(),
    ));
    run_for(&mut w, Duration::from_millis(500));
    assert!(rx.try_iter().any(|e| matches!(e, Ev::ToolChange { .. })));
    for l in ["G21G91", "G38.2Z-10F20", "G90", "G10L20P0Z0", "G91", "G0Z4", "G90"] {
        w.handle_cmd(Cmd::Send(l.into()));
    }
    run_for(&mut w, Duration::from_millis(300));
    w.handle_cmd(Cmd::ResumeJob {
        raise: "G53 G0 Z-1".into(),
    });
    let evs = run_job(&mut w, &rx, Duration::from_secs(5));
    assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
    let l = log.lock().unwrap();
    let after: Vec<&SimMove> = l.moves.iter().rev().take(2).collect();
    assert!(
        after.iter().all(|m| !m.rapid && m.feed == 100.0),
        "après le changement d'outil : {after:?}"
    );
}

/// A resume on a G28 line right after an arc: the restore line must leave GRBL in a motion mode that accepts the
/// line's axis word (G80 refuses it with error:31, even on G28).
#[test]
fn a_resume_on_a_retract_after_an_arc_runs() {
    use crate::job::{resume, toolpath};
    let (mut w, rx, _) = sim_worker(fast());
    let lines: Vec<String> = [
        "G21G90",
        "G0X0Y0Z1",
        "G1Z-1F100",
        "G2X10Y0I5J0",
        "G91G28Z0",
        "G90",
        "G0X20Y20",
    ]
    .map(String::from)
    .to_vec();
    let tp = toolpath::parse_from(&lines, [0.0; 3]);
    let r = resume::build(&lines, &tp, 4, resume::Raise::Machine(-1.0)).unwrap();
    w.handle_cmd(Cmd::StartJob(r.lines.into()));
    let evs = run_job(&mut w, &rx, Duration::from_secs(5));
    assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
}

/// The user moves the machine to reach the collet or lay the plate; a plunge right after the M6 must land where the
/// program left the bit, not where the user did.
#[test]
fn resume_after_tool_change_goes_back_to_the_m6_point() {
    let (mut w, rx, log) = sim_worker(fast());
    let job = ["G21G90", "G0X5Y5Z2", "T2M6", "G1Z-0.1F100"];
    w.handle_cmd(Cmd::StartJob(job.map(String::from).to_vec().into()));
    run_for(&mut w, Duration::from_millis(500));
    assert!(rx.try_iter().any(|e| matches!(e, Ev::ToolChange { .. })));
    w.handle_cmd(Cmd::Send("$J=G91X50Y20F3000".into()));
    run_for(&mut w, Duration::from_millis(300));
    w.handle_cmd(Cmd::ResumeJob {
        raise: "G53 G0 Z-1".into(),
    });
    let evs = run_job(&mut w, &rx, Duration::from_secs(5));
    assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
    let l = log.lock().unwrap();
    let plunge = l.moves.last().unwrap();
    assert_eq!(plunge.target, [105.0, 105.0, STOCK_TOP - 0.1], "{:?}", l.lines);
}

/// After the probe the tool sits a few mm above the stock where the user probed; the next program line is often
/// a rapid X/Y move. REPRENDRE raises Z first, before the modal state and the spindle.
#[test]
fn resume_after_tool_change_raises_z_first() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::StartJob(
        ["G21G90", "T2M6", "G0X50Y50"].map(String::from).to_vec().into(),
    ));
    w.pump().unwrap();
    port.answer("ok\r\n");
    port.answer(IDLE);
    w.pump().unwrap();
    port.answer(IDLE);
    w.pump().unwrap();
    assert!(w.job.as_ref().unwrap().suspended);
    // The M5 of the suspension.
    port.answer("ok\r\n");
    w.pump().unwrap();
    let before = port.lines().len();
    w.handle_cmd(Cmd::ResumeJob {
        raise: "G53 G0 Z-1".into(),
    });
    w.pump().unwrap();
    let sent = port.lines();
    assert_eq!(sent.get(before).map(String::as_str), Some("G53 G0 Z-1"), "{sent:?}");
}

/// A program without G54…G59, started in G55: REPRENDRE after M6 must not switch to G54.
#[test]
fn resume_after_tool_change_keeps_the_work_system() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::StartJob(
        ["G21G90", "G1Z-1F100", "T2M6", "G1X50"]
            .map(String::from)
            .to_vec()
            .into(),
    ));
    w.pump().unwrap();
    port.answer("ok\r\nok\r\n");
    port.answer(IDLE);
    w.pump().unwrap();
    port.answer(IDLE);
    w.pump().unwrap();
    assert!(w.job.as_ref().unwrap().suspended);
    w.handle_cmd(Cmd::ResumeJob {
        raise: "G53 G0 Z-1".into(),
    });
    // The M5 of the suspension, then the raise.
    for _ in 0..3 {
        port.answer("ok\r\n");
        w.pump().unwrap();
    }
    let sent = port.lines();
    assert!(sent.iter().any(|l| l == "G21 G90 G17 G94 G1 F100"), "{sent:?}");
    assert!(!sent.iter().any(|l| l.contains("G54")), "{sent:?}");
}

/// An error after a resume names the program's line, not the index in the resume list.
#[test]
fn error_after_resume_names_the_program_line() {
    let (mut w, rx, _) = sim_worker(fast());
    // G1 before any F: error:22.
    let lines = ["G21G90", "G0Z2", "G0X1", "G1X5"].map(String::from).to_vec();
    w.handle_cmd(Cmd::StartJob(JobLines {
        lines,
        source: vec![ADDED, ADDED, 10, 11],
        file_lines: Vec::new(),
    }));
    let evs = run_job(&mut w, &rx, Duration::from_secs(5));
    let why = aborts(&evs);
    assert!(why.first().is_some_and(|m| m.contains("ligne 12 ")), "{why:?}");
}

/// Comments and blank lines are not sent, but the error names the line of the file the user opens.
#[test]
fn an_error_names_the_line_of_the_file() {
    let (mut w, rx, _) = sim_worker(fast());
    let lines = ["G21G90", "G0Z2", "G1X5"].map(String::from).to_vec();
    w.handle_cmd(Cmd::StartJob(JobLines {
        lines,
        source: vec![0, 1, 2],
        file_lines: vec![3, 7, 40],
    }));
    let evs = run_job(&mut w, &rx, Duration::from_secs(5));
    let why = aborts(&evs);
    assert!(why.first().is_some_and(|m| m.contains("ligne 40 ")), "{why:?}");
}

/// A board that stops answering while the USB port stays open: the link is declared lost.
#[test]
fn silent_grbl_closes_the_link() {
    let (mut w, _rx, log) = sim_worker(fast());
    w.silence_limit = Duration::from_millis(300);
    // Watching starts with the first status report.
    run_for(&mut w, Duration::from_millis(300));
    assert!(w.watched);
    log.lock().unwrap().frozen = true;
    let t = Instant::now();
    let err = loop {
        if let Err(e) = w.pump() {
            break e;
        }
        assert!(t.elapsed() < Duration::from_secs(2), "GRBL muet non détecté");
    };
    assert!(err.to_string().contains("ne répond plus"), "{err}");
}

/// GRBL does not answer `?` while homing: a long homing cycle is not taken for a dead board, and its end is
/// reported.
#[test]
fn homing_silence_is_not_a_lost_link() {
    let (mut w, rx, _) = sim_worker(SimOptions {
        speed: 10.0,
        ..Default::default()
    });
    w.silence_limit = Duration::from_millis(300);
    w.handle_cmd(Cmd::Send("$H".into()));
    let t = Instant::now();
    let mut homed = false;
    while t.elapsed() < Duration::from_secs(2) && !homed {
        w.pump().expect("liaison coupée pendant la prise d'origine");
        homed = rx.try_iter().any(|e| matches!(e, Ev::Homed { z_only: false }));
    }
    assert!(homed);
}

/// Machine Z of a warped PCB: a bowl along X and a slope along Y, below the stock top at the setup point.
fn warped(x: f64, y: f64) -> f64 {
    STOCK_TOP - 0.2 + 0.0004 * (x - 120.0).powi(2) + 0.003 * (y - 100.0)
}

/// Probes the grid through the link and returns the `[PRB]` contacts, and the events.
fn probe_grid(w: &mut Worker, rx: &Receiver<Ev>, points: &[[f64; 2]]) -> (Vec<[f64; 3]>, Vec<Ev>) {
    let prog = crate::leveling::heightmap::probe_program(points, 0.0, true);
    w.handle_cmd(Cmd::StartJob(prog.into()));
    let evs = run_job(w, rx, Duration::from_secs(20));
    let contacts = evs
        .iter()
        .filter_map(|e| match e {
            Ev::Probe(p, true) => Some(*p),
            _ => None,
        })
        .collect();
    (contacts, evs)
}

/// The whole autoleveling on the simulator: the grid probed through the link gives the surface, and the
/// leveled PCB program cuts 0.1 mm into the copper everywhere, though the board is 0.4 mm out of flat.
#[test]
fn autoleveled_pcb_cuts_at_constant_depth_on_a_warped_board() {
    use crate::leveling::heightmap::{Grid, Map};
    let (mut w, rx, log) = sim_worker(SimOptions {
        speed: 1000.0,
        surface: Box::new(warped),
        ..Default::default()
    });
    let mut prog = vec![
        "G21G90".to_string(),
        "G0Z1".into(),
        "G0X2Y2".into(),
        "G1Z-0.1F100".into(),
    ];
    for i in 1..=28 {
        prog.push(format!("G1X{}Y2F300", 2 + i));
    }
    for i in 1..=18 {
        prog.push(format!("G1X30Y{}", 2 + i));
    }
    prog.extend(["G0Z5".to_string(), "G0X0Y0".into()]);
    let (lo, hi) = crate::job::toolpath::parse_from(&prog, [0.0; 3]).cut_bounds().unwrap();
    let grid = Grid::over(lo, hi, 0.5, 5.0);
    let points: Vec<[f64; 2]> = grid.order().into_iter().map(|(i, j)| grid.point(i, j)).collect();
    let (contacts, evs) = probe_grid(&mut w, &rx, &points);
    assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
    let map = Map::from_probes(grid, &contacts, [100.0, 100.0], 0).unwrap();
    let reference = warped(100.0 + grid.origin[0], 100.0 + grid.origin[1]);
    for (x, y) in [(2.0, 2.0), (16.0, 11.0), (30.0, 20.0)] {
        let want = warped(100.0 + x, 100.0 + y) - reference;
        assert!(
            (map.at(x, y) - want).abs() < 0.003,
            "({x}, {y}) : {} au lieu de {want}",
            map.at(x, y)
        );
    }
    assert!(map.spread() > 0.1, "the test board must be warped");

    let lv = crate::leveling::level::apply(&prog, &map, [0.0, 0.0, 5.0]).unwrap();
    log.lock().unwrap().moves.clear();
    w.handle_cmd(Cmd::StartJob(JobLines {
        lines: lv.lines,
        source: lv.source,
        file_lines: Vec::new(),
    }));
    let evs = run_job(&mut w, &rx, Duration::from_secs(20));
    assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
    let l = log.lock().unwrap();
    let cuts: Vec<&SimMove> = l.moves.iter().filter(|m| m.feed == 300.0).collect();
    assert_eq!(cuts.len(), 46);
    for m in cuts {
        let depth = m.target[2] - warped(m.target[0], m.target[1]);
        assert!((depth + 0.1).abs() < 0.005, "{m:?} : profondeur {depth:.4}");
    }
}

/// No contact on a point (ALARM:5): the probing stops there, and the contacts do not make a map.
#[test]
fn a_missed_contact_stops_the_grid_and_gives_no_map() {
    use crate::leveling::heightmap::{Grid, Map};
    let (mut w, rx, _) = sim_worker(SimOptions {
        speed: 1000.0,
        surface: Box::new(|x, _| if x > 110.0 { STOCK_TOP - 5.0 } else { STOCK_TOP - 0.1 }),
        ..Default::default()
    });
    let grid = Grid::over([0.0, 0.0], [20.0, 10.0], 0.0, 5.0);
    let points: Vec<[f64; 2]> = grid.order().into_iter().map(|(i, j)| grid.point(i, j)).collect();
    let (contacts, evs) = probe_grid(&mut w, &rx, &points);
    assert!(evs.iter().any(|e| matches!(e, Ev::Alarm(5))), "{:?}", aborts(&evs));
    assert!(!aborts(&evs).is_empty());
    let err = Map::from_probes(grid, &contacts, [100.0, 100.0], 0).unwrap_err();
    assert!(err.contains("incomplète"), "{err}");
}

/// A port whose answers the test writes by hand; it records what the link sends.
#[derive(Clone, Default)]
struct ScriptPort {
    sent: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    answers: std::sync::Arc<std::sync::Mutex<VecDeque<u8>>>,
}

impl Read for ScriptPort {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut a = self.answers.lock().unwrap();
        let n = a.len().min(buf.len());
        if n == 0 {
            return Err(io::ErrorKind::TimedOut.into());
        }
        for b in buf.iter_mut().take(n) {
            *b = a.pop_front().unwrap();
        }
        Ok(n)
    }
}

impl Write for ScriptPort {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sent.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ScriptPort {
    /// Lines received so far, real-time bytes left out.
    fn lines(&self) -> Vec<String> {
        let sent = self.sent.lock().unwrap();
        let text: String = sent
            .iter()
            .filter(|&&b| !matches!(b, b'?' | b'!' | b'~' | rt::RESET) && b < 0x80)
            .map(|&b| b as char)
            .collect();
        text.split('\n').filter(|l| !l.is_empty()).map(str::to_string).collect()
    }

    fn answer(&self, s: &str) {
        self.answers.lock().unwrap().extend(s.bytes());
    }
}

fn script_worker() -> (Worker, Receiver<Ev>, ScriptPort) {
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let port = ScriptPort::default();
    w.port = Some(Box::new(port.clone()));
    // An established link: the settings were read, an Idle report does not ask for them.
    w.config_missing.clear();
    (w, rx, port)
}

/// GRBL's AVR drops serial bytes while it writes the EEPROM (G10 L2/L20, G28.1, G30.1, `$x=`): such a line goes
/// alone into an empty buffer, and nothing follows it before its `ok`.
#[test]
fn eeprom_writes_are_sent_alone() {
    let (mut w, _rx, port) = script_worker();
    let job = ["G0X1", "G10L20P0Z0", "G0X2", "G0X3"].map(String::from).to_vec();
    w.handle_cmd(Cmd::StartJob(job.into()));
    w.pump().unwrap();
    assert_eq!(port.lines(), ["G0X1"], "G10 envoyé derrière une autre ligne");
    port.answer("ok\r\n");
    w.pump().unwrap();
    assert_eq!(
        port.lines(),
        ["G0X1", "G10L20P0Z0"],
        "ligne envoyée pendant l'écriture EEPROM"
    );
    port.answer("ok\r\n");
    w.pump().unwrap();
    assert_eq!(port.lines(), ["G0X1", "G10L20P0Z0", "G0X2", "G0X3"]);
}

/// After ALARM:1/2 GRBL answers nothing until a reset, and the motion is already killed: STOP resets at once
/// instead of waiting for a status report that never comes.
#[test]
fn stop_after_an_alarm_resets_at_once() {
    let (mut w, _rx, port) = script_worker();
    port.answer("ALARM:1\r\n");
    w.pump().unwrap();
    w.handle_cmd(Cmd::Stop);
    assert!(
        port.sent.lock().unwrap().contains(&rt::RESET),
        "reset attendu sans rapport d'état"
    );
    assert!(w.stopping.is_none());
}

/// GRBL ignores `!` and `?` during a homing cycle: STOP resets at once instead of after the 5 s fallback. The
/// position is not known yet, so the reset loses nothing.
#[test]
fn stop_during_homing_resets_at_once() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$H".into()));
    w.pump().unwrap();
    w.handle_cmd(Cmd::Stop);
    assert!(
        port.sent.lock().unwrap().contains(&rt::RESET),
        "reset attendu pendant la prise d'origine"
    );
    assert!(w.stopping.is_none());
}

/// A press and a release handled in the same loop turn: the jog cancel byte would reach GRBL before the queued
/// `$J=` line, be ignored (not in the Jog state yet), and the full jog would then run with nobody holding it.
#[test]
fn jog_cancel_drops_queued_jogs() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$J=G91 G21 X266 F2000".into()));
    w.handle_cmd(Cmd::Realtime(rt::JOG_CANCEL));
    w.pump().unwrap();
    assert!(
        !port.lines().iter().any(|l| l.starts_with("$J=")),
        "jog envoyé après son annulation : {:?}",
        port.lines()
    );
}

/// The release comes while the `$J=` is written but not read yet (GRBL busy printing `$$`): GRBL ignores 0x85 outside
/// the Jog state, then runs the whole jog with nobody holding it. The cancel goes again once the jog is planned.
#[test]
fn jog_cancel_waits_for_a_jog_not_read_yet() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$J=G91X100F1000".into()));
    w.pump().unwrap();
    w.handle_cmd(Cmd::Realtime(rt::JOG_CANCEL));
    w.pump().unwrap();
    let before = port.sent.lock().unwrap().len();
    port.answer("ok\r\n");
    w.pump().unwrap();
    let sent = port.sent.lock().unwrap().clone();
    assert!(sent[before..].contains(&rt::JOG_CANCEL), "no cancel after the jog's ok");
}

/// A macro `G4 P5` then `G0 X0 Y0`: GRBL says Idle during the dwell, and the G0 waits in the link for its answer.
/// The app is told, or it would accept a probe or a start from a position the G0 is about to leave. Reads do not
/// count.
#[test]
fn a_manual_line_waiting_in_the_link_is_published() {
    let queued = |rx: &Receiver<Ev>| {
        rx.try_iter()
            .filter_map(|e| match e {
                Ev::ManualQueued(q) => Some(q),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$G".into()));
    w.pump().unwrap();
    assert_eq!(queued(&rx), Vec::<bool>::new());
    port.answer("ok\r\n");
    w.pump().unwrap();
    w.handle_cmd(Cmd::Send("G4 P5".into()));
    w.handle_cmd(Cmd::Send("G0 X0 Y0".into()));
    w.pump().unwrap();
    assert_eq!(queued(&rx), [true]);
    for _ in 0..2 {
        port.answer("ok\r\n");
        w.pump().unwrap();
    }
    assert_eq!(queued(&rx), [false]);
    // Port lost with a line waiting: the screen forgets it on `Disconnected`, the next session publishes again.
    w.handle_cmd(Cmd::Send("G4 P5".into()));
    w.pump().unwrap();
    w.close(None);
    w.attach(Box::new(port.clone()), "test");
    port.answer(WELCOME);
    w.pump().unwrap();
    w.handle_cmd(Cmd::Send("G4 P5".into()));
    w.pump().unwrap();
    assert_eq!(queued(&rx), [true, true]);
}

/// A `$J=` waits behind a dwell (`G4 P2`): GRBL stays Idle, then adds the jog to the ones queued after it. The app
/// is told the jog waits until its answer, whatever the reports say.
#[test]
fn a_jog_waiting_in_the_link_is_published() {
    let queued = |rx: &Receiver<Ev>| {
        rx.try_iter()
            .filter_map(|e| match e {
                Ev::JogQueued(q) => Some(q),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("G4 P2".into()));
    w.pump().unwrap();
    w.handle_cmd(Cmd::Send("$J=G91 G21 X99.990 F2000".into()));
    w.pump().unwrap();
    assert_eq!(queued(&rx), [true]);
    assert!(!port.lines().iter().any(|l| l.starts_with("$J=")), "{:?}", port.lines());
    port.answer("ok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    assert!(port.lines().iter().any(|l| l.starts_with("$J=")), "{:?}", port.lines());
    assert_eq!(queued(&rx), Vec::<bool>::new(), "still waiting for its ok");
    port.answer("ok\r\n");
    w.pump().unwrap();
    assert_eq!(queued(&rx), [false]);
}

/// DÉCONNECTER while someone holds a continuous jog: once the port is closed, the release goes nowhere and GRBL
/// would run the whole jog. The link cancels it before letting go.
#[test]
fn disconnect_cancels_a_running_jog() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$J=G91X266F2000".into()));
    w.pump().unwrap();
    port.answer("ok\r\n");
    w.pump().unwrap();
    let before = port.sent.lock().unwrap().len();
    w.handle_cmd(Cmd::Disconnect);
    assert!(w.port.is_none());
    let sent = port.sent.lock().unwrap().clone();
    assert!(sent[before..].contains(&rt::JOG_CANCEL), "no jog cancel on disconnect");
}

/// A link declared lost mid-job asks for a feed hold before letting go: a board that does not reset on port open
/// would otherwise run its buffered lines with nobody watching. Outside a job, nothing is sent (a hold in Idle
/// would leave GRBL paused).
#[test]
fn lost_link_holds_a_running_job() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::StartJob(vec!["G1X100F1000".to_string()].into()));
    w.pump().unwrap();
    w.close(Some("GRBL ne répond plus".into()));
    assert!(port.sent.lock().unwrap().contains(&rt::HOLD), "pause attendue");

    let (mut w, _rx, port) = script_worker();
    w.close(Some("GRBL ne répond plus".into()));
    assert!(!port.sent.lock().unwrap().contains(&rt::HOLD), "pause hors usinage");
}

/// `$#` ends with the last probe since power-up (`[PRB:…]`): only a G38 line in flight makes it a probe result.
#[test]
fn probe_line_of_a_parameter_report_is_not_a_probe() {
    let probes = |rx: &Receiver<Ev>| rx.try_iter().filter(|e| matches!(e, Ev::Probe(..))).count();
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$#".into()));
    w.pump().unwrap();
    port.answer("[G54:0.000,0.000,0.000]\r\n[PRB:1.000,2.000,-3.000:1]\r\nok\r\n");
    w.pump().unwrap();
    assert_eq!(probes(&rx), 0, "$# pris pour un palpage");

    w.handle_cmd(Cmd::Send("G91".into()));
    w.handle_cmd(Cmd::Send("G38.2 Z-10 F100".into()));
    w.pump().unwrap();
    port.answer("ok\r\n");
    w.pump().unwrap();
    port.answer("[PRB:1.000,2.000,-3.000:1]\r\nok\r\n");
    w.pump().unwrap();
    assert_eq!(probes(&rx), 1);
}

/// RESET right after PAUSE (the machine still braking, Hold:1) would raise ALARM:3: the reset waits for Hold:0.
#[test]
fn stop_while_braking_waits_for_the_hold_to_complete() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    settle_stop(&mut w);
    port.answer("<Hold:1|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(
        !port.sent.lock().unwrap().contains(&rt::RESET),
        "reset pendant le freinage"
    );
    port.answer("<Hold:0|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(port.sent.lock().unwrap().contains(&rt::RESET));
}

fn homing_events(rx: &Receiver<Ev>) -> Vec<bool> {
    rx.try_iter()
        .filter_map(|e| match e {
            Ev::Homing(h) => Some(h),
            _ => None,
        })
        .collect()
}

/// The link says when a `$H` is queued or running, and when it is over (done, refused or dropped).
#[test]
fn homing_in_progress_is_published() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$H".into()));
    assert_eq!(homing_events(&rx), [true]);
    w.pump().unwrap();
    port.answer("ok\r\n");
    w.pump().unwrap();
    assert_eq!(homing_events(&rx), [false]);
    // The `$G` read after a homing.
    w.pump().unwrap();
    port.answer("[GC:G0 G54 G17 G21 G90 G94 M5 M9 T0 F0 S0]\r\nok\r\n");
    w.pump().unwrap();
    // Refused by GRBL.
    w.handle_cmd(Cmd::Send("$HZ".into()));
    w.pump().unwrap();
    port.answer("error:5\r\n");
    w.pump().unwrap();
    assert_eq!(homing_events(&rx), [true, false]);
    // Dropped by the link during a stop: the screen must not stay locked.
    w.handle_cmd(Cmd::Stop);
    w.handle_cmd(Cmd::Send("$H".into()));
    assert_eq!(homing_events(&rx), [false]);
}

/// After ALARM:1/2 GRBL loops without answering `?` until a reset: that silence is not a lost link, else the
/// RESET button disappears exactly when it is needed.
#[test]
fn limit_alarm_silence_is_not_a_lost_link() {
    let (mut w, _rx, port) = script_worker();
    w.silence_limit = Duration::from_millis(50);
    port.answer("<Idle|MPos:0.000,0.000,0.000|FS:0,0>\r\nALARM:1\r\n[MSG:Reset to continue]\r\n");
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(200) {
        w.pump().expect("liaison coupée après une alarme de fin de course");
    }
    // The reset brings GRBL back: watching starts again with its first status report.
    w.handle_cmd(Cmd::Stop);
    port.answer("\r\nGrbl 1.1h ['$' for help]\r\n<Alarm|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(w.watched);
    let t = Instant::now();
    while w.pump().is_ok() {
        assert!(
            t.elapsed() < Duration::from_secs(1),
            "surveillance pas réactivée après le reset"
        );
    }
}

/// After ALARM:1/2 no status report comes until the reset, so the last one (Run, Jog) would stay the
/// machine state: the screen shows it moving and refuses RESET and unlock exactly when they are needed.
#[test]
fn limit_alarm_is_published_as_the_alarm_state() {
    let (mut w, rx, port) = script_worker();
    port.answer("<Run|MPos:5.000,0.000,0.000|FS:1000,12000>\r\n");
    w.pump().unwrap();
    port.answer("ALARM:1\r\n[MSG:Reset to continue]\r\n");
    w.pump().unwrap();
    let last = rx
        .try_iter()
        .filter_map(|e| match e {
            Ev::Status(st) => Some((st.state, st.feed, st.spindle)),
            _ => None,
        })
        .last();
    // The alarm's reset (`mc_reset`) also stops the spindle.
    assert_eq!(last, Some(("Alarm".into(), Some(0.0), Some(0.0))));
}

/// A failed probe (ALARM:5): the rest of the probe sequence is dropped, not sent to be refused with error:9,
/// and the alarm stays the message shown.
#[test]
fn lines_queued_behind_an_alarm_are_dropped() {
    let (mut w, rx, port) = script_worker();
    for l in ["G38.2Z-10F20", "G10L20P0Z0", "G0Z5"] {
        w.handle_cmd(Cmd::Send(l.into()));
    }
    w.pump().unwrap();
    port.answer("ALARM:5\r\nok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    assert_eq!(port.lines(), ["G38.2Z-10F20", "$G"]);
    assert!(!rx.try_iter().any(|e| matches!(e, Ev::Error(_))));
}

/// The probe sequence sets G91 and its closing G90 is dropped by a failed probe: GRBL stays in G91 (no reset after
/// ALARM:4/5). The modal state is read again for the next program's check.
#[test]
fn a_failed_probe_reads_the_modal_state_again() {
    let (mut w, _rx, port) = script_worker();
    for l in ["G21 G91", "G38.2Z-10F20", "G90"] {
        w.handle_cmd(Cmd::Send(l.into()));
    }
    w.pump().unwrap();
    port.answer("ok\r\n");
    w.pump().unwrap();
    port.answer("ALARM:5\r\nok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    assert_eq!(port.lines(), ["G21G91", "G38.2Z-10F20", "$G"]);
}

/// A macro sends its lines as written: `$h` is cleaned to `$H` like GRBL does, and its homing is seen.
#[test]
fn a_lowercase_homing_line_is_seen_done() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send(" $h ".into()));
    w.pump().unwrap();
    assert_eq!(port.lines(), ["$H"]);
    port.answer("ok\r\n");
    w.pump().unwrap();
    assert!(rx.try_iter().any(|e| matches!(e, Ev::Homed { z_only: false })));
}

/// GRBL runs the startup lines (`$N`) after a full `$H`: one may set G20, G91 or G55. The modal state is read again.
#[test]
fn homing_reads_the_modal_state_again() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$H".into()));
    w.pump().unwrap();
    port.answer("ok\r\n");
    w.pump().unwrap();
    assert!(rx.try_iter().any(|e| matches!(e, Ev::Homed { z_only: false })));
    w.pump().unwrap();
    assert_eq!(port.lines(), ["$H", "$G"]);
}

/// The dropped lines held the `G90` that ends the probe sequence: after ALARM:4/5 GRBL stays in G91 and G38.2
/// (`gcode.c`), so the next program without its own G90 would run relative. The unlock puts G90 G80 back.
#[test]
fn unlock_after_a_probe_alarm_restores_absolute_mode() {
    let (mut w, _rx, port) = script_worker();
    for l in ["G21G91", "G38.2Z-10F20", "G90"] {
        w.handle_cmd(Cmd::Send(l.into()));
    }
    w.pump().unwrap();
    port.answer("ok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    port.answer("ALARM:5\r\n[PRB:0.000,0.000,-10.000:0]\r\nok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    port.answer("[GC:G38.2 G54 G17 G21 G91 G94 M5 M9 T0 F20 S0]\r\nok\r\n");
    w.pump().unwrap();
    w.handle_cmd(Cmd::Send("$X".into()));
    w.pump().unwrap();
    port.answer("[MSG:Caution: Unlocked]\r\nok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    assert_eq!(port.lines(), ["G21G91", "G38.2Z-10F20", "$G", "$X", "G90G80"]);
    // The modal state read at the alarm showed G91: it is read again once G90 G80 is through.
    port.answer("ok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    assert_eq!(port.lines().last().map(String::as_str), Some("$G"));
    // Only once, and not after other alarms: a reset already restores the defaults.
    port.answer("[GC:G80 G54 G17 G21 G90 G94 M5 M9 T0 F20 S0]\r\nok\r\n");
    w.pump().unwrap();
    w.handle_cmd(Cmd::Send("$X".into()));
    w.pump().unwrap();
    assert_eq!(port.lines().last().map(String::as_str), Some("$X"));
}

/// `$H` also clears the alarm, and keeps the modal state like `$X` (`mc_homing_cycle` only syncs the position).
#[test]
fn homing_after_a_probe_alarm_restores_absolute_mode() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("G38.2Z-10F20".into()));
    w.pump().unwrap();
    port.answer("ALARM:5\r\n[PRB:0.000,0.000,-10.000:0]\r\nok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    port.answer("[GC:G38.2 G54 G17 G21 G91 G94 M5 M9 T0 F20 S0]\r\nok\r\n");
    w.pump().unwrap();
    w.handle_cmd(Cmd::Send("$HZ".into()));
    w.pump().unwrap();
    port.answer("ok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    port.answer("ok\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    assert_eq!(port.lines(), ["G38.2Z-10F20", "$G", "$HZ", "G90G80", "$G"]);
}

/// A missed contact: GRBL sends ALARM:5, then `[PRB:…:0]`, then `ok` (`mc_probe_cycle`). That report comes after
/// the alarm and the aborted job: it must not reach the screen as a new probe result over their message.
#[test]
fn the_probe_report_after_alarm_5_is_not_a_probe_result() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::StartJob(
        ["G21G90", "G38.2Z-2F50", "G10L20P0Z0"]
            .map(String::from)
            .to_vec()
            .into(),
    ));
    w.pump().unwrap();
    port.answer("ok\r\nALARM:5\r\n[PRB:0.000,0.000,0.000:0]\r\nok\r\n");
    w.pump().unwrap();
    let evs: Vec<Ev> = rx.try_iter().collect();
    let alarm = evs.iter().position(|e| matches!(e, Ev::Alarm(5)));
    assert!(alarm.is_some(), "{:?}", aborts(&evs));
    assert!(
        !evs[alarm.unwrap()..].iter().any(|e| matches!(e, Ev::Probe(..))),
        "[PRB] after the alarm taken for a probe"
    );
}

/// Lines already in GRBL's buffer when the alarm comes all get error:9: the screen keeps the alarm (and the
/// aborted job's reason) instead of « Erreur 9 ».
#[test]
fn error_9_after_an_alarm_is_not_reported() {
    let (mut w, rx, port) = script_worker();
    let job = ["G0X1", "G0X2", "G0X3"].map(String::from).to_vec();
    w.handle_cmd(Cmd::StartJob(job.into()));
    w.pump().unwrap();
    port.answer("ALARM:5\r\nerror:9\r\nerror:9\r\nerror:9\r\n");
    w.pump().unwrap();
    let evs: Vec<Ev> = rx.try_iter().collect();
    assert!(!evs.iter().any(|e| matches!(e, Ev::Error(_))), "{:?}", aborts(&evs));
    let alarm = evs.iter().position(|e| matches!(e, Ev::Alarm(5)));
    let aborted = evs.iter().position(|e| matches!(e, Ev::JobAborted(_)));
    assert!(alarm < aborted, "l'abandon doit être le dernier message affiché");
}

/// The link hands over what GRBL said already parsed, so the screen never reads console text again.
#[test]
fn grbl_answers_come_as_typed_events() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("G38.2Z-10F20".into()));
    w.pump().unwrap();
    port.answer("$130=400.000\r\n[PRB:1.000,2.000,-3.000:1]\r\n[GC:G0 G55 M3]\r\nGrbl 1.1h ['$' for help]\r\n");
    w.pump().unwrap();
    let evs: Vec<Ev> = rx.try_iter().collect();
    assert!(evs.iter().any(|e| matches!(e, Ev::Setting(130, v) if v == "400.000")));
    assert!(
        evs.iter()
            .any(|e| matches!(e, Ev::Probe(p, true) if *p == [1.0, 2.0, -3.0]))
    );
    assert!(
        evs.iter()
            .any(|e| matches!(e, Ev::Modal(m) if m.contains(&"G55".to_string())))
    );
    assert!(evs.iter().any(|e| matches!(e, Ev::Welcome)));
    // The console still shows every line as GRBL wrote it.
    let console: Vec<&str> = evs
        .iter()
        .filter_map(|e| match e {
            Ev::Console { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        console.contains(&"$130=400.000") && console.contains(&"[GC:G0 G55 M3]"),
        "{console:?}"
    );
    assert!(console.contains(&"[PRB:1.000,2.000,-3.000:1]"), "{console:?}");
}

/// The build options (`$I`) are asked on connect with the settings: they tell whether `$HZ` exists and where
/// the homing switches sit in machine coordinates.
#[test]
fn build_options_are_asked_on_connect_and_published() {
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let port = ScriptPort::default();
    w.attach(Box::new(port.clone()), "test");
    for answer in [WELCOME, "ok\r\n", "ok\r\n"] {
        port.answer(answer);
        w.pump().unwrap();
    }
    assert!(port.lines().contains(&"$I".to_string()), "{:?}", port.lines());
    port.answer("[VER:1.1h.20190825:]\r\n[OPT:VZ,15,128]\r\nok\r\n");
    w.pump().unwrap();
    assert!(rx.try_iter().any(|e| matches!(e, Ev::Options(o) if o == "VZ")));
}

const WELCOME: &str = "\r\nGrbl 1.1h ['$' for help]\r\n";

/// A board busy right after its welcome (startup lines `$N` moving it) answers error:8 to `$$` and `$I`. They are
/// asked again once it is Idle, else the travel stays unknown and START is refused.
#[test]
fn settings_refused_by_a_busy_board_are_asked_again_once_idle() {
    let (tx, _rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let port = ScriptPort::default();
    w.attach(Box::new(port.clone()), "test");
    for answer in [
        WELCOME,
        "[GC:G0 G54 G17 G21 G90 G94 M5 M9 T0 F0 S0]\r\nok\r\n",
        "error:8\r\n",
        "error:8\r\n",
        "error:8\r\n",
        "<Run|MPos:0.000,0.000,0.000|FS:500,0>\r\n",
    ] {
        port.answer(answer);
        w.pump().unwrap();
    }
    assert_eq!(port.lines(), ["$G", "$$", "$I", "$N"], "réglages redemandés en Run");
    for answer in [IDLE, "ok\r\n", "ok\r\n", "ok\r\n", "ok\r\n"] {
        port.answer(answer);
        w.pump().unwrap();
    }
    let asked = |q: &str| port.lines().iter().filter(|l| *l == q).count();
    assert_eq!((asked("$$"), asked("$I")), (2, 2), "{:?}", port.lines());
}

/// The travel check needs $22 and $130 to $132: the first `$n=` line is not enough, nor is an unreadable value. `$$`
/// is asked again at rest, but not at every report: a board that never sends one of them would flood the link.
#[test]
fn incomplete_settings_are_asked_again_at_rest() {
    let (mut w, _rx, port) = script_worker();
    w.forget_config();
    let asked = |p: &ScriptPort| p.lines().iter().filter(|l| *l == "$$").count();
    port.answer("$10=3\r\n$22=1\r\n$130=400.000\r\n$131=nan\r\n$132=abc\r\n");
    w.pump().unwrap();
    assert_eq!(w.config_missing, [131, 132]);
    for _ in 0..3 {
        port.answer(IDLE);
        w.pump().unwrap();
        // `$G`, `$$`, `$I`, `$N`.
        for _ in 0..4 {
            port.answer("ok\r\n");
            w.pump().unwrap();
        }
    }
    assert_eq!(asked(&port), 1, "{:?}", port.lines());
    w.config_retry = Instant::now().checked_sub(CONFIG_RETRY * 2);
    port.answer(IDLE);
    w.pump().unwrap();
    for _ in 0..2 {
        port.answer("ok\r\n");
        w.pump().unwrap();
    }
    assert_eq!(asked(&port), 2, "{:?}", port.lines());
    port.answer("$131=400.000\r\n$132=80.000\r\n");
    w.pump().unwrap();
    assert!(w.config_seen());
}

/// The real board describes each setting (`$130=400.000 (X aixs max travel:mm)`): the link still gets the numbers.
#[test]
fn described_settings_reach_the_screen_as_numbers() {
    let (mut w, rx, _log) = sim_worker(SimOptions {
        described_settings: true,
        ..fast()
    });
    w.forget_config();
    w.handle_cmd(Cmd::Send("$$".into()));
    run_for(&mut w, Duration::from_millis(300));
    assert!(w.config_seen(), "missing {:?}", w.config_missing);
    let got: Vec<(u32, String)> = rx
        .try_iter()
        .filter_map(|e| match e {
            Ev::Setting(n, v) => Some((n, v)),
            _ => None,
        })
        .collect();
    for (n, v) in [(22, "1"), (23, "3"), (130, "400.000")] {
        assert!(got.contains(&(n, v.to_string())), "{got:?}");
    }
}

/// `$$` refused by a busy board (error:8) is asked again once it is at rest: no red « Erreur 8 » for a read the
/// link made itself. An EEPROM read error inside `$N` (error:7) is still shown.
#[test]
fn a_busy_board_refusing_a_settings_read_shows_no_error() {
    let errors = |rx: &Receiver<Ev>| rx.try_iter().filter(|e| matches!(e, Ev::Error(_))).count();
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$$".into()));
    w.pump().unwrap();
    port.answer("error:8\r\n");
    w.pump().unwrap();
    assert_eq!(errors(&rx), 0);
    w.handle_cmd(Cmd::Send("$N".into()));
    w.pump().unwrap();
    port.answer("error:7\r\n");
    w.pump().unwrap();
    assert_eq!(errors(&rx), 1);
}

/// The board reboots on its own (brown-out, USB) while a macro still has lines queued: they were meant for the
/// state before the reboot and are not sent to the fresh board.
#[test]
fn queued_manual_lines_are_dropped_on_a_reboot() {
    let (mut w, _rx, port) = script_worker();
    for l in ["G1X1F100", "G0Y2", "G91G0Z5"] {
        w.handle_cmd(Cmd::Send(l.into()));
    }
    w.pump().unwrap();
    assert_eq!(port.lines(), ["G1X1F100"], "one manual line at a time");
    port.answer("\r\nGrbl 1.1h ['$' for help]\r\n");
    w.pump().unwrap();
    assert!(
        !port.lines().iter().any(|l| l == "G0Y2" || l == "G91G0Z5"),
        "ligne de la macro envoyée après le redémarrage"
    );
    assert!(port.lines().contains(&"$G".to_string()), "état modal pas relu");
}

/// STOP then START at once (both hands, or the screen and the web): the new job would leave right behind the
/// reset, run on the board, and be dropped by the link on the welcome. The start is refused until the stop is over.
#[test]
fn start_during_a_stop_is_refused() {
    let (mut w, rx, log) = sim_worker(fast());
    let job = ["G0X10", "T2M6", "G0X20"].map(String::from).to_vec();
    w.handle_cmd(Cmd::StartJob(job.into()));
    let t = Instant::now();
    while !rx.try_iter().any(|e| matches!(e, Ev::ToolChange { .. })) {
        assert!(t.elapsed() < Duration::from_secs(2), "no tool change");
        w.pump().unwrap();
    }
    w.handle_cmd(Cmd::Stop);
    log.lock().unwrap().moves.clear();
    w.handle_cmd(Cmd::StartJob(vec!["G0X80".to_string()].into()));
    run_for(&mut w, Duration::from_millis(500));
    assert_eq!(log.lock().unwrap().moves, [], "the board moved after STOP");
    assert!(rx.try_iter().any(|e| matches!(e, Ev::JobRefused(_))));
}

/// GRBL empties its receive buffer when the reset starts, then runs whatever comes next: until its welcome, a line
/// would run on a board the link already forgot about.
#[test]
fn no_line_leaves_between_a_reset_and_the_welcome() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    settle_stop(&mut w);
    port.answer("<Hold:0|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(port.sent.lock().unwrap().contains(&rt::RESET));
    // The first Idle report asks for the settings, not yet read.
    port.answer("<Idle|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert_eq!(port.lines(), Vec::<String>::new(), "line sent before the welcome");
    port.answer("\r\nGrbl 1.1h ['$' for help]\r\n");
    w.pump().unwrap();
    assert!(port.lines().contains(&"$G".to_string()), "{:?}", port.lines());
}

/// The cable is pulled while `G1X10F500` is half written, on a board that does not reset when the port opens: GRBL
/// keeps the half line. A newline from the link would end it, and the board would cut to X10 through the stock.
#[test]
fn half_line_left_by_a_lost_link_is_not_run() {
    let log = SimLogRef::default();
    let mut sim = Sim::with(fast(), Some(log.clone()));
    // Its welcome went to the previous connection.
    let mut buf = [0u8; 256];
    while sim.read(&mut buf).is_ok() {}
    sim.write_all(b"G1X10F500").unwrap();
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    w.attach(Box::new(sim), "test");
    run_for(&mut w, Duration::from_millis(300));
    assert_eq!(log.lock().unwrap().moves, [], "half line run");
    assert!(rx.try_iter().any(|e| matches!(e, Ev::Setting(..))), "settings not read");
}

/// A board found in Hold after a lost link still holds the old job's lines (GRBL reads none in Hold): `~` would run
/// them, and their `ok`s would be taken for the answers to new lines (a `$H` reported done before it starts).
#[test]
fn board_found_in_hold_is_reset_before_any_line() {
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let port = ScriptPort::default();
    w.attach(Box::new(port.clone()), "test");
    port.answer("<Hold:0|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    w.handle_cmd(Cmd::Send("$H".into()));
    w.handle_cmd(Cmd::Resume);
    w.pump().unwrap();
    port.answer("ok\r\nok\r\nok\r\nok\r\nok\r\n");
    w.pump().unwrap();
    assert!(
        !rx.try_iter().any(|e| matches!(e, Ev::Homed { .. })),
        "old ok taken for $H"
    );
    let sent = port.sent.lock().unwrap().clone();
    assert!(sent.contains(&rt::RESET), "board in Hold not reset");
    assert!(!sent.contains(&rt::RESUME), "old lines resumed");
}

/// A board found running (link lost mid-job, buffer still draining) must not be reset in motion (ALARM:3, position
/// lost): the link waits for it to stop.
#[test]
fn board_found_running_is_reset_once_at_rest() {
    let (tx, _rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let port = ScriptPort::default();
    w.attach(Box::new(port.clone()), "test");
    port.answer("<Run|MPos:5.000,0.000,0.000|FS:1000,0>\r\n");
    w.pump().unwrap();
    assert!(!port.sent.lock().unwrap().contains(&rt::RESET), "reset in motion");
    assert_eq!(port.lines(), Vec::<String>::new());
    port.answer("<Idle|MPos:9.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(port.sent.lock().unwrap().contains(&rt::RESET));
}

/// Door:0 (closed, waiting for a resume) and Door:1 (open, parked) are at rest: a board found there is reset like at
/// Idle, or the link waits for a welcome that never comes, and a STOP waits its 5 s fallback.
#[test]
fn board_found_at_the_door_is_reset() {
    for door in ["Door:0", "Door:1"] {
        let (tx, _rx) = mpsc::channel();
        let mut w = Worker::new(tx);
        let port = ScriptPort::default();
        w.attach(Box::new(port.clone()), "test");
        port.answer(&format!("<{door}|MPos:0.000,0.000,0.000|FS:0,0>\r\n"));
        w.pump().unwrap();
        assert!(port.sent.lock().unwrap().contains(&rt::RESET), "{door}: not reset");
    }
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    w.stopping = w.stopping.map(|t| t - Duration::from_millis(200));
    port.answer("<Door:1|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(
        port.sent.lock().unwrap().contains(&rt::RESET),
        "STOP waits at an open door"
    );
}

/// A link lost mid-job cannot send its hold through a dead port: a board that does not reset on port open still
/// runs its buffered blocks, or a jog whose release was lost. The link holds it on connect, before anything else;
/// `!` does nothing in Alarm, Check or `$H`, and a board at rest goes to Hold:0, which the reset then clears.
#[test]
fn board_found_moving_is_held_on_connect() {
    let (tx, _rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let port = ScriptPort::default();
    w.attach(Box::new(port.clone()), "test");
    assert_eq!(port.sent.lock().unwrap().first(), Some(&rt::HOLD));
}

/// GRBL answers `ok` to a `$H` that failed (ALARM:9, no switch found) or was stopped (ALARM:6): the alarm comes
/// first, and the homing is not done.
#[test]
fn failed_homing_is_not_reported_done() {
    let homed = |rx: &Receiver<Ev>| rx.try_iter().any(|e| matches!(e, Ev::Homed { .. }));
    let (mut w, rx, _) = sim_worker(SimOptions {
        homing_fails: true,
        ..fast()
    });
    w.handle_cmd(Cmd::Send("$H".into()));
    run_for(&mut w, Duration::from_millis(300));
    assert!(!homed(&rx), "homing reported done after ALARM:9");

    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$H".into()));
    w.pump().unwrap();
    w.handle_cmd(Cmd::Stop);
    port.answer("ALARM:6\r\nok\r\n");
    w.pump().unwrap();
    assert!(!homed(&rx), "homing reported done after ALARM:6");
}

/// `[OPT:…,64]`: a board with a smaller receive buffer than GRBL's 128 bytes would lose bytes without a word. The
/// link never keeps more in flight than the board says it holds.
#[test]
fn announced_receive_buffer_is_honoured() {
    let (mut w, _rx, port) = script_worker();
    port.answer("[OPT:V,15,64]\r\n");
    w.pump().unwrap();
    let job: Vec<String> = (1..=20).map(|i| format!("G1X{i}.00000F1000")).collect();
    w.handle_cmd(Cmd::StartJob(job.into()));
    w.pump().unwrap();
    let sent: usize = port.lines().iter().map(|l| l.len() + 1).sum();
    assert!(sent <= 63, "{sent} bytes in flight for a 64-byte buffer");
}

/// REPRISE right after STOP (both hands, or the other interface): a `~` reaching GRBL in Hold:0 before the reset
/// restarts the aborted job's blocks, then the reset lands in motion (ALARM:3).
#[test]
fn resume_is_ignored_during_a_stop() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    w.handle_cmd(Cmd::Resume);
    assert!(
        !port.sent.lock().unwrap().contains(&rt::RESUME),
        "~ sent during the stop"
    );
}

/// A report already on its way when STOP sends `!` tells the state from before it: REPRISE then STOP within a poll,
/// and a stale « Hold:0 » would reset a machine that restarted (ALARM:3). Only a report 150 ms after `!` counts.
#[test]
fn stop_waits_for_a_report_newer_than_its_hold() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    port.answer("<Hold:0|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(
        !port.sent.lock().unwrap().contains(&rt::RESET),
        "reset on a stale report"
    );
    settle_stop(&mut w);
    port.answer("<Hold:0|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(port.sent.lock().unwrap().contains(&rt::RESET));
}

/// GRBL ignores `!` in Sleep (`$SLP`) and stays there until a reset: STOP resets on the first fresh report instead
/// of waiting for the 5 s fallback. Nothing moves in Sleep.
#[test]
fn stop_in_sleep_resets_at_once() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    settle_stop(&mut w);
    port.answer("<Sleep|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(port.sent.lock().unwrap().contains(&rt::RESET));
}

/// `$X` then a manual move, then STOP before the next report: the last report still says Alarm, but the machine
/// moves. Outside ALARM:1/2 GRBL answers `?`, so STOP goes through the hold like anywhere else.
#[test]
fn stop_after_an_ordinary_alarm_still_holds_first() {
    let (mut w, _rx, port) = script_worker();
    port.answer("<Alarm|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    w.handle_cmd(Cmd::Send("$X".into()));
    w.handle_cmd(Cmd::Send("G0X100".into()));
    w.pump().unwrap();
    w.handle_cmd(Cmd::Stop);
    let sent = port.sent.lock().unwrap().clone();
    let stop = sent.iter().rposition(|&b| b == b'\n').unwrap_or(0);
    assert!(!sent[stop..].contains(&rt::RESET), "reset at once on a stale Alarm");
    assert!(sent[stop..].contains(&rt::HOLD));
}

/// A board left in the ALARM:1/2 loop by a lost link answers nothing, not even `?`: without a reset the screen
/// stays « connected » with no state at all.
#[test]
fn silent_board_on_connect_is_reset() {
    let (tx, _rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let port = ScriptPort::default();
    w.attach(Box::new(port.clone()), "test");
    let t = Instant::now();
    while t.elapsed() < CONNECT_SILENCE + Duration::from_millis(100) {
        w.pump().unwrap();
    }
    assert!(port.sent.lock().unwrap().contains(&rt::RESET), "silent board not reset");
}

/// A manual line during a stop or before the welcome cannot go out: the screen says so, else the user believes
/// a zero was set.
#[test]
fn manual_line_during_a_stop_is_refused_aloud() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    w.handle_cmd(Cmd::Send("G10 L20 P0 Z0".into()));
    let refused = rx
        .try_iter()
        .any(|e| matches!(e, Ev::LineRefused(m) if m.contains("G10 L20 P0 Z0")));
    assert!(refused, "line dropped without a word");
    w.pump().unwrap();
    assert!(!port.lines().iter().any(|l| l.starts_with("G10")));
}

/// `$130=300` typed in MDI changes the travel the guards use: the settings are read again once GRBL took it.
#[test]
fn settings_are_read_again_after_a_write() {
    let (mut w, _rx, port) = script_worker();
    port.answer("$130=400.000\r\n");
    w.pump().unwrap();
    let asked = |p: &ScriptPort| p.lines().iter().filter(|l| *l == "$$").count();
    w.handle_cmd(Cmd::Send("$130=300".into()));
    w.pump().unwrap();
    assert_eq!(asked(&port), 0);
    // `$130=300`, then `$G`.
    for _ in 0..2 {
        port.answer("ok\r\n");
        w.pump().unwrap();
    }
    assert_eq!(asked(&port), 1, "{:?}", port.lines());
}

/// A manual line with a long comment fits GRBL once cleaned, but its raw text does not fit the 128-byte buffer: in
/// Hold GRBL reads nothing, the newline is lost, and the next line merges with it (one answer for two lines).
#[test]
fn manual_lines_go_out_cleaned() {
    let (mut w, _rx, log) = sim_worker(fast());
    w.handle_cmd(Cmd::Pause);
    run_for(&mut w, Duration::from_millis(50));
    w.handle_cmd(Cmd::Send(format!("G0 X1 ({})", "x".repeat(140))));
    run_for(&mut w, Duration::from_millis(100));
    assert!(!log.lock().unwrap().overflow, "receive buffer overflowed");
    w.handle_cmd(Cmd::Resume);
    run_for(&mut w, Duration::from_millis(100));
    assert_eq!(log.lock().unwrap().lines, ["G0X1"]);
}

/// A macro typed with a letter O for a zero: GRBL refuses its first line, and the rapid move written for after it
/// must not run at the wrong height.
#[test]
fn a_refused_manual_line_cancels_the_rest_of_its_sequence() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("G0 Z1O".into()));
    w.handle_cmd(Cmd::Send("G0 X0 Y0".into()));
    w.pump().unwrap();
    assert_eq!(port.lines(), ["G0Z1O"], "next line sent before the answer");
    port.answer("error:20\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    assert_eq!(port.lines(), ["G0Z1O"]);
    assert!(
        rx.try_iter()
            .any(|e| matches!(e, Ev::LineRefused(m) if m.contains("G0Z1O")))
    );
}

/// Leaving check mode (`$C`), restoring defaults (`$RST=`) and a failed homing make GRBL reset itself: a line
/// written before its welcome would run on the fresh board, and its answer be counted for another line.
#[test]
fn resets_made_by_grbl_are_waited_for() {
    for (line, answer) in [
        ("$C", "[MSG:Disabled]\r\nok\r\n"),
        ("$RST=$", "[MSG:Restoring defaults]\r\nok\r\n"),
        ("$H", "ALARM:9\r\nok\r\n"),
        ("$H", "ALARM:10\r\nok\r\n"),
    ] {
        let (mut w, _rx, port) = script_worker();
        port.answer("<Check|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
        w.pump().unwrap();
        w.handle_cmd(Cmd::Send(line.into()));
        w.pump().unwrap();
        port.answer(answer);
        w.pump().unwrap();
        w.handle_cmd(Cmd::Send("G0X1".into()));
        w.pump().unwrap();
        assert_eq!(port.lines(), [line], "line sent before the welcome");
        port.answer(WELCOME);
        w.pump().unwrap();
        assert!(!w.restarting(), "{line}: welcome not taken");
    }
}

/// The board reboots mid-job (brown-out, reset button): the lines in flight are lost with GRBL's buffer. The job is
/// aborted and the byte count starts again from zero, else the link would wait for answers that never come.
#[test]
fn a_welcome_mid_job_aborts_it_and_clears_the_byte_count() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::StartJob(
        ["G0X1", "G0X2", "G0X3"].map(String::from).to_vec().into(),
    ));
    w.pump().unwrap();
    assert!(w.inflight > 0);
    port.answer(WELCOME);
    w.pump().unwrap();
    assert!(
        rx.try_iter()
            .any(|e| matches!(e, Ev::JobAborted(m) if m.contains("redémarré")))
    );
    assert!(w.job.is_none());
    // Only the settings asked again after the welcome are in flight.
    assert!(w.pending.iter().all(|e| e.1 == Origin::User));
    assert_eq!(w.inflight, w.pending.iter().map(|e| e.0).sum::<usize>());
    port.answer("ok\r\n");
    w.pump().unwrap();
    assert!(!rx.try_iter().any(|e| matches!(e, Ev::JobProgress { .. })));
}

/// A failed EEPROM read makes GRBL write `error:7` inside the `$N` or `$#` report (once per startup line or
/// coordinate set), then still answer `ok` to the line (`system.c`, `report.c`): that `ok` is not the answer of the
/// next line.
#[test]
fn an_eeprom_read_error_inside_a_report_is_not_its_answer() {
    for (q, errors) in [("$N", "error:7\r\nerror:7\r\n"), ("$#", "error:7\r\n")] {
        let (mut w, _rx, port) = script_worker();
        w.handle_cmd(Cmd::Send(q.into()));
        w.handle_cmd(Cmd::Send("G0X10".into()));
        w.pump().unwrap();
        port.answer(errors);
        w.pump().unwrap();
        assert_eq!(port.lines(), [q], "{q}: next line sent before the report's ok");
        port.answer("ok\r\n");
        w.pump().unwrap();
        assert_eq!(port.lines(), [q, "G0X10"], "{q}: next line cancelled");
        assert_eq!(w.pending.len(), 1, "{q}: G0X10 counted as answered");
    }
}

/// M0 pauses like GRBL: the moves before it end, the board holds (Hold:0) and answers M0 only after `~`.
#[test]
fn m0_holds_the_job_until_resume() {
    let (mut w, rx, _log) = sim_worker(fast());
    w.handle_cmd(Cmd::StartJob(
        ["G1X10F1000", "M0", "G0X0"].map(String::from).to_vec().into(),
    ));
    run_for(&mut w, Duration::from_millis(500));
    assert!(
        !rx.try_iter().any(|e| matches!(e, Ev::JobDone)),
        "M0 did not pause the job"
    );
    assert_eq!(w.last_status.as_ref().map(|s| s.state.as_str()), Some("Hold:0"));
    w.handle_cmd(Cmd::Resume);
    let evs = run_job(&mut w, &rx, Duration::from_secs(5));
    assert!(evs.iter().any(|e| matches!(e, Ev::JobDone)), "{:?}", aborts(&evs));
}

/// GRBL answers `?` between the `ok` of a move and the start of its cycle: that one « Idle » comes while the rapid
/// is about to leave. The end of the job waits for a second one.
#[test]
fn one_idle_report_right_after_the_last_ok_does_not_end_the_job() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::StartJob(vec!["G0X1".to_string()].into()));
    w.pump().unwrap();
    port.answer("ok\r\n");
    port.answer(IDLE);
    w.pump().unwrap();
    assert!(!rx.try_iter().any(|e| matches!(e, Ev::JobDone)), "done before the move");
    port.answer(IDLE);
    w.pump().unwrap();
    assert!(rx.try_iter().any(|e| matches!(e, Ev::JobDone)));
}

/// M2/M30 leave G20 active: the next program's travel check needs the units GRBL is really in.
#[test]
fn the_modal_state_is_read_again_at_the_end_of_a_job() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::StartJob(vec!["G20G0X1".to_string(), "M30".to_string()].into()));
    w.pump().unwrap();
    port.answer("ok\r\nok\r\n");
    port.answer(IDLE);
    port.answer(IDLE);
    w.pump().unwrap();
    assert!(rx.try_iter().any(|e| matches!(e, Ev::JobDone)));
    w.pump().unwrap();
    assert!(port.lines().contains(&"$G".to_string()), "{:?}", port.lines());
}

/// DÉCONNECTER right after STOP: closing the port before the reset leaves the board in Hold with the aborted job's
/// lines, which any `~` would run. The link finishes the stop, then closes.
#[test]
fn disconnect_during_a_stop_waits_for_the_reset() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    w.handle_cmd(Cmd::Disconnect);
    assert!(w.port.is_some(), "port closed before the reset");
    settle_stop(&mut w);
    port.answer("<Hold:0|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(port.sent.lock().unwrap().contains(&rt::RESET));
    assert!(w.port.is_none());
    let evs: Vec<Ev> = rx.try_iter().collect();
    let closed = evs.iter().position(|e| matches!(e, Ev::Disconnected(None)));
    let closed = closed.expect("no Disconnected event");
    assert!(
        !evs[closed..].iter().any(|e| matches!(e, Ev::Status(_))),
        "the old board's report followed the disconnection"
    );
}

/// CONNECTER right after STOP: the report that ends the stop belongs to the old board. It must not be published
/// after the connection, nor make the link reset a new board it has not heard yet.
#[test]
fn connect_during_a_stop_ignores_the_old_report() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    w.handle_cmd(Cmd::Connect(SIM_PORT.into()));
    settle_stop(&mut w);
    port.answer("<Hold:0|MPos:0.000,0.000,0.000|FS:0,0>\r\n");
    w.pump().unwrap();
    assert!(port.sent.lock().unwrap().contains(&rt::RESET), "old board not reset");
    assert!(w.reset_at.is_none(), "new board reset before it was heard");
    let evs: Vec<Ev> = rx.try_iter().collect();
    let opened = evs.iter().position(|e| matches!(e, Ev::Connected(_)));
    let opened = opened.expect("no Connected event");
    assert!(
        !evs[opened..].iter().any(|e| matches!(e, Ev::Status(_))),
        "old report published"
    );
}

/// Wrong port or wrong speed: bytes come, but never a status report nor a welcome. The link gives up with a
/// message instead of staying « connected » with no state.
#[test]
fn a_board_that_never_answers_closes_the_link() {
    let (tx, _rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let port = ScriptPort::default();
    w.connect_limit = Duration::from_millis(100);
    w.attach(Box::new(port.clone()), "test");
    let t = Instant::now();
    let err = loop {
        port.answer("\u{7f}\u{1}x\r\n");
        if let Err(e) = w.pump() {
            break e;
        }
        assert!(t.elapsed() < Duration::from_secs(2), "link kept open");
    };
    assert!(err.to_string().contains("ne répond pas"), "{err}");
}

/// A board that welcomes, then goes silent before its first status report, is watched too.
#[test]
fn silence_right_after_the_welcome_closes_the_link() {
    let (mut w, _rx, port) = script_worker();
    w.silence_limit = Duration::from_millis(50);
    port.answer(WELCOME);
    w.pump().unwrap();
    let t = Instant::now();
    while w.pump().is_ok() {
        assert!(t.elapsed() < Duration::from_secs(1), "silence not seen");
    }
}

/// Before the first welcome nothing is being stopped: the refusal says what is really going on.
#[test]
fn refusal_before_the_welcome_does_not_speak_of_a_stop() {
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    w.attach(Box::new(ScriptPort::default()), "test");
    w.handle_cmd(Cmd::Send("G0X1".into()));
    let why = rx.try_iter().find_map(|e| match e {
        Ev::LineRefused(m) => Some(m),
        _ => None,
    });
    assert!(why.as_deref().is_some_and(|m| !m.contains("arrêt")), "{why:?}");
}

/// Commands the link cannot carry out say so: a manual line during a job (REPRENDRE on the screen, then a zero
/// from the web judged on the suspended state), a second start, an empty job, REPRISE during a stop.
#[test]
fn commands_dropped_by_the_link_are_reported() {
    let refusals = |rx: &Receiver<Ev>| {
        rx.try_iter()
            .filter(|e| matches!(e, Ev::LineRefused(_) | Ev::JobRefused(_)))
            .count()
    };
    let (mut w, rx, _port) = script_worker();
    w.handle_cmd(Cmd::StartJob(vec!["G0X1".to_string()].into()));
    rx.try_iter().for_each(drop);
    w.handle_cmd(Cmd::Send("G10L20P0Z0".into()));
    assert_eq!(refusals(&rx), 1, "manual line during a job");
    w.handle_cmd(Cmd::StartJob(vec!["G0X2".to_string()].into()));
    assert_eq!(refusals(&rx), 1, "second start");

    let (mut w, rx, _port) = script_worker();
    w.handle_cmd(Cmd::StartJob(Vec::new().into()));
    assert_eq!(refusals(&rx), 1, "empty job");
    w.handle_cmd(Cmd::Stop);
    w.handle_cmd(Cmd::Resume);
    assert_eq!(refusals(&rx), 1, "resume during a stop");
}

/// GRBL answers lines in order: a `[PRB]` belongs to the line it is executing, the oldest in flight, not to a
/// probe further down the buffer.
#[test]
fn a_probe_report_belongs_to_the_oldest_line_in_flight() {
    let (mut w, rx, port) = script_worker();
    w.handle_cmd(Cmd::StartJob(
        ["G0X1", "G38.2Z-10F20"].map(String::from).to_vec().into(),
    ));
    w.pump().unwrap();
    port.answer("[PRB:1.000,2.000,-3.000:1]\r\n");
    w.pump().unwrap();
    assert!(!rx.try_iter().any(|e| matches!(e, Ev::Probe(..))));
}

/// Door opened during a STOP: GRBL parks (Door:2) or comes back (Door:3), both moves. The 5 s fallback reset would
/// land in motion (ALARM:3); it waits for the door states at rest.
#[test]
fn stop_fallback_does_not_reset_a_parking_move() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Stop);
    w.stopping = w.stopping.map(|t| t - Duration::from_secs(6));
    port.answer("<Door:2|MPos:0.000,0.000,0.000|FS:500,0>\r\n");
    w.pump().unwrap();
    assert!(!port.sent.lock().unwrap().contains(&rt::RESET), "reset while parking");
}

/// GRBL runs its startup lines (`$N0`, `$N1`) after every reset outside alarm: on each reconnect and each STOP.
/// One that moves the machine is read on connect and reported.
#[test]
fn a_startup_line_that_moves_is_reported() {
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(tx);
    let port = ScriptPort::default();
    w.attach(Box::new(port.clone()), "test");
    for answer in [WELCOME, "ok\r\n", "ok\r\n", "ok\r\n"] {
        port.answer(answer);
        w.pump().unwrap();
    }
    assert_eq!(port.lines().last().map(String::as_str), Some("$N"));
    // A startup line that starts the spindle is as dangerous after a STOP as one that moves.
    port.answer("$N0=G54G21\r\n$N1=G0X10\r\n$N2=M3S1000\r\nok\r\n");
    w.pump().unwrap();
    let notes: Vec<String> = rx
        .try_iter()
        .filter_map(|e| match e {
            Ev::Notice(m) => Some(m),
            _ => None,
        })
        .collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes[0].contains("$N1=G0X10"), "{notes:?}");
    assert!(notes[1].contains("$N2=M3S1000"), "{notes:?}");
}

/// A startup line written during the session runs at the next STOP: it is read back like any other setting write.
#[test]
fn a_startup_line_written_now_is_read_back() {
    let (mut w, _rx, port) = script_worker();
    w.handle_cmd(Cmd::Send("$N0=M3S1000".into()));
    w.pump().unwrap();
    port.answer("ok\r\n");
    w.pump().unwrap();
    assert!(!w.config_seen(), "$N not read back after a write");
}

/// Suspends a scripted job on its M6 and resumes it: returns the lines sent before the resume.
fn suspend_and_resume(w: &mut Worker, port: &ScriptPort) -> usize {
    w.handle_cmd(Cmd::StartJob(["T2M6", "G1X5F100"].map(String::from).to_vec().into()));
    w.pump().unwrap();
    for answer in [IDLE, IDLE, "ok\r\n"] {
        port.answer(answer);
        w.pump().unwrap();
    }
    assert!(w.job.as_ref().is_some_and(|j| j.suspended), "{:?}", port.lines());
    let before = port.lines().len();
    w.handle_cmd(Cmd::ResumeJob {
        raise: "G53G0Z-1".into(),
    });
    w.pump().unwrap();
    before
}

const IDLE: &str = "<Idle|MPos:0.000,0.000,0.000|FS:0,0>\r\n";

/// REPRENDRE after an M6: the raise refused (a jog from the other interface still running) must not let the job go
/// on from the probing height.
#[test]
fn a_refused_resume_raise_aborts_the_job() {
    let (mut w, rx, port) = script_worker();
    let before = suspend_and_resume(&mut w, &port);
    assert_eq!(port.lines()[before..], ["G53G0Z-1"], "preamble not sent line by line");
    port.answer("error:9\r\n");
    w.pump().unwrap();
    w.pump().unwrap();
    assert_eq!(port.lines().len(), before + 1, "{:?}", port.lines());
    assert!(rx.try_iter().any(|e| matches!(e, Ev::JobAborted(_))));
}

/// Makes the current stop old enough for its next report to count.
fn settle_stop(w: &mut Worker) {
    w.stopping = w.stopping.map(|t| t - Duration::from_millis(200));
}

#[test]
fn eeprom_writers_are_recognized() {
    for l in [
        "G10L20P0Z0",
        "G10 L2 P1 X0",
        "G28.1",
        "G30.1",
        "$110=3000",
        "$N0=G54",
        "$I=x",
        "$RST=$",
        "g10l20p0z0",
    ] {
        assert!(writes_eeprom(l), "{l}");
    }
    for l in [
        "G0X1",
        "$J=G91X1F100",
        "$H",
        "$$",
        "$G",
        "G28",
        "G10L1P1Z5",
        "G38.2Z-10F20",
    ] {
        assert!(!writes_eeprom(l), "{l}");
    }
}
