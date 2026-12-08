mod actions;
mod files;
mod grbl;
mod history;
mod link;
mod resume;
mod settings;
mod shared;
mod sim;
mod toolpath;
mod web;

slint::include_modules!();

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use slint::{Model, ModelRc, SharedString, Timer, TimerMode, VecModel};

use actions::{Action, Gate, Goto, JogGuard, Origin, SettingField};
use grbl::{Kind, Pos};
use link::{Cmd, Ev, SIM_PORT, rt};
use settings::{Settings, fmt_num};
use shared::{SharedRef, Snapshot};
use toolpath::{Renderer, Scene, Toolpath, View};

const CONSOLE_MAX: usize = 300;
/// Durée max d'un jog continu si le relâchement du doigt n'est jamais reçu.
const JOG_CONT_SECONDS: f64 = 8.0;
const JOG_CONT_MAX_MM: f64 = 500.0;

struct App {
    tx: Sender<Cmd>,
    connected: bool,
    /// Reconnexion automatique tant que l'utilisateur n'a pas déconnecté à la main.
    auto_connect: bool,
    last_scan: Instant,
    wco: Pos,
    state: String,
    ports: Vec<String>,
    files: Vec<PathBuf>,
    job: Option<(String, Vec<String>)>,
    job_running: bool,
    job_start: Option<Instant>,
    job_end: Option<Instant>,
    progress: (usize, usize),
    console: Rc<VecModel<ConsoleLine>>,
    settings: Settings,
    macros: Vec<(String, Vec<String>)>,
    /// Champ en cours d'édition au pavé (voir `edit_title`) et saisie en cours.
    keypad_target: i32,
    keypad_value: String,
    /// Premier appui après ouverture : remplace la valeur affichée au lieu de la compléter.
    keypad_fresh: bool,
    /// Vue 3D du parcours.
    tp: Toolpath,
    view: View,
    renderer: Renderer,
    path_px: (u32, u32),
    path_dirty: bool,
    path_fit: bool,
    path_last: (Option<usize>, Option<[f32; 3]>),
    /// Vitesses max ($110-$112, mm/min) et accélérations ($120-$122, mm/s²) pour l'estimation.
    rates: [f32; 3],
    accel: [f32; 3],
    /// Temps restant estimé depuis chaque segment du programme chargé.
    est: Vec<f32>,
    /// Résumé du fichier chargé (sans la durée).
    job_summary: String,
    job_path: Option<PathBuf>,
    /// Usinage en cours : (première ligne du programme exécutée, lignes ajoutées avant).
    job_map: (usize, usize),
    /// Ligne proposée pour une reprise (index à partir de 0).
    resume_hint: Option<usize>,
    /// Reprise mémorisée au démarrage (fichier, ligne) après une coupure.
    pending_resume: Option<(PathBuf, usize)>,
    last_resume_save: (Instant, usize),
    /// Avertissement « hors limites » affiché sur la page Usinage.
    job_warning: String,
    /// Segment du parcours où se trouve la fraise pendant l'usinage.
    exec_seg: usize,
    path_env: Option<([f32; 3], [f32; 3])>,
    wpos: Option<[f32; 3]>,
    has_wco: bool,
    /// Course machine ($130, $131, $132), lue avec `$$` à la connexion.
    travel: [Option<f32>; 3],
    /// $23 : axes dont l'origine est côté négatif (bit à 1).
    homing_dir: u32,
    /// Dernière position machine connue.
    mpos: [f32; 3],
    /// État publié pour l'interface web.
    shared: SharedRef,
    /// Change à chaque chargement de programme (le navigateur recharge le parcours).
    job_id: u64,
    /// Serveur web absent (port occupé) : rappelé à chaque connexion.
    web_error: Option<String>,
    /// Change à chaque chargement seulement : LANCER et la reprise refusent un programme chargé entre-temps.
    load_id: u64,
    /// `load_id` à l'ouverture du pavé, pour la reprise à une ligne.
    keypad_load: u64,
    files_rev: u64,
    history_rev: u64,
    /// Coupe-circuit des déplacements continus lancés depuis le web.
    jog_guard: JogGuard,
    /// Usinage en cours : début (secondes Unix) et STOP demandé, pour l'historique.
    job_started_at: u64,
    stop_requested: bool,
    /// Lignes envoyées à la liaison, `JobStarted` pas encore reçu : compte comme un usinage pour les garde-fous.
    job_starting: bool,
}

fn edit_title(target: i32) -> &'static str {
    match target {
        1 => "Épaisseur de la plaque de palpage (mm), mesurée au pied à coulisse",
        2 => "Descente maximale du palpage (mm)",
        3 => "Vitesse de palpage (mm/min)",
        4 => "Dégagement après contact (mm)",
        5 => "Vitesse de broche (tr/min)",
        10 => "Position pièce de X à définir ici (mm)",
        11 => "Position pièce de Y à définir ici (mm)",
        12 => "Position pièce de Z à définir ici (mm)",
        30 => {
            "Reprendre à la ligne n° (la fraise remonte, va au point de départ de cette ligne, redescend puis continue)"
        }
        20 => "Commande G-code à envoyer",
        _ => "",
    }
}

fn apply_settings(ui: &AppWindow, s: &Settings) {
    ui.set_probe_plate(fmt_num(s.plate).into());
    ui.set_probe_depth(fmt_num(s.depth).into());
    ui.set_probe_feed(fmt_num(s.feed).into());
    ui.set_probe_retract(fmt_num(s.retract).into());
}

fn scan_files(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                scan_files(&p, depth - 1, out);
            }
        } else if files::is_gcode(&p) {
            out.push(p);
        }
    }
}

/// Liste de l'écran : tous les G-code des dossiers (3 niveaux), les plus récents d'abord.
fn refresh_files(ui: &AppWindow, a: &mut App) {
    let dirs = files::gcode_dirs();
    let mut files = Vec::new();
    for d in &dirs {
        if !d.starts_with("/media") {
            let _ = std::fs::create_dir_all(d);
        }
        scan_files(d, 3, &mut files);
    }
    files.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    files.reverse();
    let entries: Vec<FileEntry> = files
        .iter()
        .map(|p| FileEntry {
            name: p.file_name().unwrap_or_default().to_string_lossy().to_string().into(),
            info: std::fs::metadata(p)
                .map(|m| human_size(m.len()))
                .unwrap_or_default()
                .into(),
        })
        .collect();
    ui.set_files(ModelRc::new(VecModel::from(entries)));
    ui.set_files_dir(
        dirs.iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join("  +  ")
            .into(),
    );
    ui.set_selected_file(-1);
    a.files = files;
    a.files_rev += 1;
}

fn human_size(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} Mo", n as f64 / (1 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.0} ko", n as f64 / 1024.0),
        n => format!("{n} o"),
    }
}

/// Résumé d'un programme : nombre de lignes et étendue des cotes en coordonnées pièce.
fn analyze(lines: &[String]) -> String {
    let mut abs = true;
    let mut cur = [0.0f64; 3];
    let mut min = [f64::MAX; 3];
    let mut max = [f64::MIN; 3];
    for l in lines {
        let b = l.as_bytes();
        let mut i = 0;
        let mut words: Vec<(u8, f64)> = Vec::new();
        while i < b.len() {
            let c = b[i];
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.' || b[j] == b'-' || b[j] == b'+') {
                j += 1;
            }
            if let Ok(v) = l[i + 1..j].parse::<f64>() {
                words.push((c, v));
            }
            i = j.max(i + 1);
        }
        for &(c, v) in &words {
            if c == b'G' && v == 90.0 {
                abs = true;
            }
            if c == b'G' && v == 91.0 {
                abs = false;
            }
        }
        // G10/G28/G53/G92 ne décrivent pas un trajet en coordonnées pièce.
        if words
            .iter()
            .any(|&(c, v)| c == b'G' && [10.0, 28.0, 30.0, 53.0, 92.0].contains(&v))
        {
            continue;
        }
        let mut moved = false;
        for &(c, v) in &words {
            let k = match c {
                b'X' => 0,
                b'Y' => 1,
                b'Z' => 2,
                _ => continue,
            };
            cur[k] = if abs { v } else { cur[k] + v };
            moved = true;
        }
        if moved {
            for k in 0..3 {
                min[k] = min[k].min(cur[k]);
                max[k] = max[k].max(cur[k]);
            }
        }
    }
    if min[0] > max[0] {
        return format!("{} lignes", lines.len());
    }
    format!(
        "{} lignes  ·  X {:.1} → {:.1}  ·  Y {:.1} → {:.1}  ·  Z {:.1} → {:.1} mm",
        lines.len(),
        min[0],
        max[0],
        min[1],
        max[1],
        min[2],
        max[2]
    )
}

/// Redessine la vue du parcours si quelque chose a changé (vue, avancement, position).
fn render_path(ui: &AppWindow, a: &mut App) {
    let (w, h) = a.path_px;
    if w < 8 || h < 8 {
        return;
    }
    let tool = if a.connected { a.wpos } else { None };
    let done = (a.job_running || a.progress.1 > 0).then_some(a.exec_seg);
    let envelope = envelope(a);
    if envelope != a.path_env {
        a.path_env = envelope;
        a.renderer.invalidate();
        a.path_dirty = true;
    }
    render_path_inner(ui, a, done, tool, envelope);
}

/// Course machine en repère pièce. GRBL standard : cotes machine de -course à 0.
/// Avec l'origine forcée à 0 (cas probable de la 4040-PRO MAX), les axes dont l'origine
/// est côté négatif ($23) vont de 0 à +course. Déduit du signe de la position machine.
fn envelope(a: &App) -> Option<([f32; 3], [f32; 3])> {
    match (a.connected && a.has_wco, a.travel) {
        (true, [Some(tx), Some(ty), Some(tz)]) => {
            let o = [a.wco.x as f32, a.wco.y as f32, a.wco.z as f32];
            let t = [tx, ty, tz];
            let mut lo = [0.0f32; 3];
            let mut hi = [0.0f32; 3];
            for k in 0..3 {
                let m = a.mpos[k];
                let positive = if m > 0.5 {
                    true
                } else if m < -0.5 {
                    false
                } else {
                    a.homing_dir & (1 << k) != 0
                };
                let (l, h) = if positive { (0.0, t[k]) } else { (-t[k], 0.0) };
                lo[k] = l - o[k];
                hi[k] = h - o[k];
            }
            Some((lo, hi))
        }
        _ => None,
    }
}

/// Explication en clair si le programme chargé sort de la course depuis le zéro actuel.
fn limits_problem(a: &App) -> String {
    let Some((lo, hi)) = envelope(a) else {
        return String::new();
    };
    if a.tp.is_empty() {
        return String::new();
    }
    let (min, max) = (a.tp.min, a.tp.max);
    let mut out = Vec::new();
    let tol = 0.01;
    if max[2] > hi[2] + tol {
        out.push(format!(
            "Z : le programme monte jusqu'à Z{:.1}, mais la machine ne peut monter que de {:.1} mm au-dessus de ton zéro Z. Refais le zéro Z plus bas (sur le dessus de la pièce, page Palpage).",
            max[2], hi[2].max(0.0)
        ));
    }
    if min[2] < lo[2] - tol {
        out.push(format!(
            "Z : le programme descend jusqu'à Z{:.1}, mais il ne reste que {:.1} mm sous ton zéro Z.",
            min[2],
            (-lo[2]).max(0.0)
        ));
    }
    for (k, n) in [(0, "X"), (1, "Y")] {
        if max[k] > hi[k] + tol || min[k] < lo[k] - tol {
            out.push(format!(
                "{n} : le programme va de {n}{:.1} à {n}{:.1}, mais depuis ton zéro la machine ne peut aller que de {n}{:.1} à {n}{:.1}. Déplace le zéro {n}.",
                min[k], max[k], lo[k], hi[k]
            ));
        }
    }
    out.join("\n")
}

fn render_path_inner(
    ui: &AppWindow,
    a: &mut App,
    done: Option<usize>,
    tool: Option<[f32; 3]>,
    envelope: Option<([f32; 3], [f32; 3])>,
) {
    let (w, h) = a.path_px;
    if !a.path_dirty && a.path_last == (done, tool) {
        return;
    }
    if a.path_fit {
        let (min, max) = if !a.tp.is_empty() {
            (a.tp.min, a.tp.max)
        } else {
            envelope.unwrap_or(([-50.0, -50.0, -10.0], [50.0, 50.0, 10.0]))
        };
        a.view.fit(min, max, w as f32, h as f32);
        a.path_fit = false;
    }
    let scene = Scene {
        path: &a.tp,
        done,
        tool,
        envelope,
    };
    let img = a.renderer.render(&scene, &a.view, w, h);
    ui.set_path_image(slint::Image::from_rgb8(img));
    ui.set_path_caption(if envelope.is_some() {
        "cadre gris : course machine".into()
    } else {
        "".into()
    });
    a.path_dirty = false;
    a.path_last = (done, tool);
}

/// Lignes du programme d'origine déjà envoyées (tient compte d'une reprise).
fn sent_lines(a: &App) -> usize {
    let (first, pre) = a.job_map;
    let acked = a.progress.0;
    if acked < pre { first } else { first + acked - pre }
}

fn job_info(a: &App) -> String {
    match a.est.first() {
        Some(&t) if t > 0.0 => format!(
            "{}  ·  durée ≈ {}",
            a.job_summary,
            fmt_duration(Duration::from_secs_f32(t))
        ),
        _ => a.job_summary.clone(),
    }
}

fn resume_file() -> PathBuf {
    settings::config_dir().join("reprise.txt")
}

fn save_resume(path: &Path, line: usize) {
    let _ = std::fs::create_dir_all(settings::config_dir());
    let _ = std::fs::write(resume_file(), format!("fichier={}\nligne={}\n", path.display(), line));
}

fn clear_resume() {
    let _ = std::fs::remove_file(resume_file());
}

fn load_resume() -> Option<(PathBuf, usize)> {
    let text = std::fs::read_to_string(resume_file()).ok()?;
    let mut file = None;
    let mut line = None;
    for l in text.lines() {
        if let Some(v) = l.strip_prefix("fichier=") {
            file = Some(PathBuf::from(v));
        }
        if let Some(v) = l.strip_prefix("ligne=") {
            line = v.trim().parse().ok();
        }
    }
    Some((file?, line?))
}

fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}h{:02}m{:02}s", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}m{:02}s", s / 60, s % 60)
    }
}

fn set_msg(ui: &AppWindow, text: &str, error: bool) {
    ui.set_message(text.into());
    ui.set_message_error(error);
}

/// Message à la connexion : l'usinage interrompu d'abord, puis la panne du serveur web, qui ne doit pas
/// disparaître derrière « Connecté à … » (la connexion automatique suit le démarrage de près).
fn connected_msg(
    pending: Option<&(PathBuf, usize)>,
    job_loaded: bool,
    web_error: Option<&str>,
    port: &str,
) -> (String, bool) {
    match (pending, web_error) {
        (Some((f, l)), _) if !job_loaded => {
            let name = f.file_name().unwrap_or_default().to_string_lossy();
            let text = format!(
                "Usinage de {name} interrompu à la ligne {}. Recharge-le puis REPRENDRE À UNE LIGNE.",
                l + 1
            );
            (text, true)
        }
        (_, Some(e)) => (e.to_string(), true),
        _ => (format!("Connecté à {port}"), false),
    }
}

fn gate(ui: &AppWindow, a: &App) -> Gate {
    Gate {
        connected: a.connected,
        job_running: a.job_running || a.job_starting,
        job_suspended: ui.get_job_suspended(),
        job_loaded: ui.get_job_loaded(),
        load_id: a.load_id,
        state: if a.connected {
            grbl::state_kind(&a.state)
        } else {
            Kind::Disconnected
        },
        check_mode: ui.get_check_mode(),
        probe_contact: ui.get_probe_contact(),
        // Recalculé ici : l'avertissement affiché n'est rafraîchi qu'en fin de tick, après les demandes du web.
        out_of_limits: !a.job_running && !limits_problem(a).is_empty(),
    }
}

fn jog_line(dx: i8, dy: i8, dz: i8, dist: f64, feed: f64) -> String {
    let mut s = String::from("$J=G91 G21");
    for (name, d) in [("X", dx), ("Y", dy), ("Z", dz)] {
        if d != 0 {
            s += &format!(" {name}{:.3}", d as f64 * dist);
        }
    }
    s + &format!(" F{feed:.0}")
}

/// Les boutons de l'écran envoient du G-code brut ; ceux qu'on reconnaît deviennent des actions avec leur garde-fou.
fn screen_command(s: &str) -> Action {
    match s {
        "$H" => Action::Home,
        "$HZ" => Action::HomeZ,
        "$X" => Action::Unlock,
        "$C" => Action::CheckMode,
        "M5" => Action::SpindleOff,
        "G90 G0 X0 Y0" => Action::Goto { to: Goto::Xy0 },
        "G90 G0 Z0" => Action::Goto { to: Goto::Z0 },
        "G53 G0 Z0" => Action::Goto { to: Goto::ZTop },
        "G54" | "G55" | "G56" | "G57" | "G58" | "G59" => Action::Wcs { name: s.into() },
        _ => match s.strip_prefix("G10 L20 P0 ") {
            Some(axes) => Action::Zero {
                x: axes.contains('X'),
                y: axes.contains('Y'),
                z: axes.contains('Z'),
            },
            None => Action::Mdi { line: s.into() },
        },
    }
}

/// Exécute une action de l'écran ; un refus s'affiche dans la barre de message.
fn screen_act(ui: &AppWindow, app: &RefCell<App>, action: Action) -> bool {
    let r = perform(ui, &mut app.borrow_mut(), action, Origin::Screen);
    if let Err(e) = &r {
        set_msg(ui, e, true);
    }
    r.is_ok()
}

/// Chemin unique d'une action (écran ou web) vers la liaison série : garde-fou, puis exécution.
fn perform(ui: &AppWindow, a: &mut App, action: Action, origin: Origin) -> Result<(), String> {
    actions::check(&action, &gate(ui, a))?;
    let label = actions::label(&action);
    let tx = a.tx.clone();
    let send = |s: &str| {
        let _ = tx.send(Cmd::Send(s.to_string()));
    };
    match action {
        Action::Connect { port } => {
            a.auto_connect = true;
            let _ = tx.send(Cmd::Connect(port));
        }
        Action::Disconnect => {
            a.auto_connect = false;
            let _ = tx.send(Cmd::Disconnect);
        }
        Action::Jog { dx, dy, dz, step, feed } => send(&jog_line(dx, dy, dz, step, feed)),
        Action::JogStart { dx, dy, dz, feed } => {
            let dist = (feed / 60.0 * JOG_CONT_SECONDS).min(JOG_CONT_MAX_MM);
            send(&jog_line(dx, dy, dz, dist, feed));
            if origin == Origin::Web {
                a.jog_guard.start(Instant::now());
            }
        }
        Action::JogKeep => {
            a.jog_guard.keep(Instant::now());
            return Ok(());
        }
        Action::JogStop => {
            a.jog_guard.stop();
            let _ = tx.send(Cmd::Realtime(rt::JOG_CANCEL));
        }
        Action::Home => send("$H"),
        Action::HomeZ => send("$HZ"),
        Action::Unlock => send("$X"),
        Action::Zero { x, y, z } => {
            let axes: Vec<&str> = [(x, "X0"), (y, "Y0"), (z, "Z0")]
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, w)| *w)
                .collect();
            send(&format!("G10 L20 P0 {}", axes.join(" ")));
        }
        Action::SetWork { axis, value } => {
            let axis = axis.to_ascii_uppercase();
            if !matches!(axis, 'X' | 'Y' | 'Z') || !(-10000.0..=10000.0).contains(&value) {
                return Err("Valeur hors limites (-10000 à 10000)".into());
            }
            send(&format!("G10 L20 P0 {axis}{}", fmt_num(value)));
        }
        Action::Goto { to } => send(match to {
            Goto::Xy0 => "G90 G0 X0 Y0",
            Goto::Z0 => "G90 G0 Z0",
            Goto::ZTop => "G53 G0 Z0",
        }),
        Action::Wcs { name } => {
            if !["G54", "G55", "G56", "G57", "G58", "G59"].contains(&name.as_str()) {
                return Err(format!("Repère inconnu : {name}"));
            }
            send(&name);
            send("$G");
        }
        Action::SpindleOn { cw } => {
            // Vitesse réelle réglée à la molette : S sert seulement à activer la sortie broche.
            send(&format!(
                "{} S{}",
                if cw { "M3" } else { "M4" },
                fmt_num(a.settings.spindle)
            ));
            send("$G");
        }
        Action::SpindleOff => {
            send("M5");
            send("$G");
        }
        Action::Probe => {
            for l in a.settings.probe_lines() {
                send(&l);
            }
            set_msg(
                ui,
                &format!("Palpage Z en cours (plaque {} mm)…", fmt_num(a.settings.plate)),
                false,
            );
        }
        Action::Mdi { line } => {
            let line = line.trim().to_ascii_uppercase();
            if line.is_empty() {
                return Ok(());
            }
            send(&line);
            // Repère changé ou broche : relire l'état modal ($G) pour l'affichage.
            if ["G5", "M3", "M4", "M5"].iter().any(|p| line.starts_with(p)) {
                send("$G");
            }
        }
        Action::Macro { index } => {
            let Some((_, cmds)) = a.macros.get(index) else {
                return Err("Macro inconnue".into());
            };
            for c in cmds {
                send(c);
            }
        }
        Action::Override { byte } => {
            let _ = tx.send(Cmd::Realtime(byte));
        }
        Action::Pause => {
            let _ = tx.send(Cmd::Pause);
        }
        Action::Resume => {
            let _ = tx.send(Cmd::Resume);
        }
        Action::Stop => {
            a.jog_guard.stop();
            a.stop_requested = a.job_running;
            let _ = tx.send(Cmd::Stop);
        }
        Action::Reset => {
            let _ = tx.send(Cmd::Realtime(rt::RESET));
        }
        Action::CheckMode => send("$C"),
        Action::LoadFile { path } => load_file(ui, a, path)?,
        Action::ReloadResume => {
            let (path, _) = a.pending_resume.clone().ok_or("Aucun usinage interrompu à reprendre")?;
            load_file(ui, a, path)?;
        }
        Action::StartJob { .. } => {
            if let Some((_, lines)) = &a.job {
                let _ = tx.send(Cmd::StartJob(lines.clone()));
                a.job_starting = true;
            }
            a.job_map = (0, 0);
        }
        Action::ResumeAt { line, .. } => {
            let n = line + 1;
            let total = a.job.as_ref().map(|(_, l)| l.len()).unwrap_or(0);
            if n < 2 || n > total {
                return Err(format!("Ligne à choisir entre 2 et {total}"));
            }
            let r = a.job.as_ref().and_then(|(_, lines)| resume::build(lines, &a.tp, line));
            let Some(r) = r else {
                return Err(format!("Reprise impossible à la ligne {n} (aucun déplacement avant)"));
            };
            a.job_map = (line, r.preamble);
            let _ = tx.send(Cmd::StartJob(r.lines));
            a.job_starting = true;
            set_msg(ui, &format!("Reprise à la ligne {n}"), false);
        }
        Action::ResumeToolChange => {
            let _ = tx.send(Cmd::ResumeJob);
        }
        Action::SetSetting { field, value } => {
            let (lo, hi) = match field {
                SettingField::Plate => (0.0, 100.0),
                SettingField::Depth => (0.5, 100.0),
                SettingField::Feed => (1.0, 1000.0),
                SettingField::Retract => (0.0, 50.0),
                SettingField::Spindle => (0.0, 30000.0),
            };
            if !(lo..=hi).contains(&value) {
                return Err(format!("Valeur hors limites ({} à {})", fmt_num(lo), fmt_num(hi)));
            }
            let s = &mut a.settings;
            *match field {
                SettingField::Plate => &mut s.plate,
                SettingField::Depth => &mut s.depth,
                SettingField::Feed => &mut s.feed,
                SettingField::Retract => &mut s.retract,
                SettingField::Spindle => &mut s.spindle,
            } = value;
            apply_settings(ui, &a.settings);
            match a.settings.save() {
                Ok(()) => set_msg(ui, "Réglage enregistré", false),
                Err(e) => set_msg(ui, &format!("Réglage non enregistré : {e}"), true),
            }
        }
    }
    if origin == Origin::Web {
        set_msg(ui, &format!("Depuis le PC : {label}"), false);
    }
    Ok(())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn record_history(a: &mut App, result: &str, reason: &str, line: Option<usize>) {
    let r = history::Record {
        start: a.job_started_at,
        file: a.job.as_ref().map(|(n, _)| n.clone()).unwrap_or_default(),
        path: a.job_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
        seconds: a.job_start.map(|s| s.elapsed().as_secs()).unwrap_or(0),
        result: result.into(),
        reason: reason.into(),
        line,
    };
    if let Err(e) = history::append(&settings::config_dir(), &r) {
        eprintln!("historique : {e}");
    }
    a.history_rev += 1;
}

fn load_file(ui: &AppWindow, a: &mut App, path: PathBuf) -> Result<(), String> {
    // Lu et marqué chargé sous le verrou : un envoi depuis le PC ne peut pas le remplacer entre les deux.
    let text = {
        let mut shared = a.shared.lock().ok();
        let text = files::read_for_load(&path)?;
        if let Some(s) = shared.as_mut() {
            s.job_file = Some(path.clone());
        }
        text
    };
    a.job_id += 1;
    a.load_id += 1;
    let lines: Vec<String> = text.lines().filter_map(grbl::clean_gcode_line).collect();
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
    ui.set_loaded_name(name.clone().into());
    ui.set_job_loaded(!lines.is_empty());
    ui.set_progress(0.0);
    ui.set_progress_lines("-".into());
    ui.set_progress_elapsed("-".into());
    set_msg(ui, &format!("{name} chargé"), false);
    a.tp = toolpath::parse_from(&lines, a.wpos.unwrap_or_default());
    a.est = a.tp.remaining_times(a.rates, a.accel);
    a.job_summary = analyze(&lines);
    ui.set_loaded_info(job_info(a).into());
    ui.set_progress_left(format!("≈ {}", fmt_duration(Duration::from_secs_f32(a.est[0]))).into());
    a.resume_hint = match &a.pending_resume {
        Some((p, l)) if *p == path => Some(*l),
        _ => None,
    };
    a.job_path = Some(path);
    a.renderer.invalidate();
    a.path_fit = true;
    a.path_dirty = true;
    a.exec_seg = 0;
    a.progress = (0, 0);
    a.job_start = None;
    a.job_end = None;
    a.job = Some((name, lines));
    Ok(())
}

/// Copie pour le web de ce que l'écran affiche (positions en nombres, pas en texte).
fn publish(ui: &AppWindow, a: &App) {
    let pct = |s: SharedString| s.trim_end_matches('%').parse().unwrap_or(100);
    let f3 = |v: [f32; 3]| v.map(|x| x as f64);
    let snap = Snapshot {
        connected: a.connected,
        port: ui.get_port_name().into(),
        ports: a.ports.clone(),
        state: a.state.clone(),
        state_label: ui.get_state_text().into(),
        state_kind: ui.get_state_kind(),
        wpos: f3(a.wpos.unwrap_or_default()),
        mpos: f3(a.mpos),
        wcs: ui.get_wcs().into(),
        feed: ui.get_feed_text().parse().unwrap_or(0.0),
        spindle: ui.get_spindle_text().parse().unwrap_or(0.0),
        spindle_running: ui.get_spindle_running(),
        ov: [pct(ui.get_ov_feed()), pct(ui.get_ov_rapid()), pct(ui.get_ov_spindle())],
        probe_contact: ui.get_probe_contact(),
        check_mode: ui.get_check_mode(),
        settings: [
            a.settings.plate,
            a.settings.depth,
            a.settings.feed,
            a.settings.retract,
            a.settings.spindle,
        ],
        macros: a.macros.iter().map(|(n, _)| n.clone()).collect(),
        rates: a.rates,
        accel: a.accel,
        job_name: ui.get_loaded_name().into(),
        job_info: ui.get_loaded_info().into(),
        job_loaded: ui.get_job_loaded(),
        job_running: a.job_running,
        job_suspended: ui.get_job_suspended(),
        tool_change_text: ui.get_tool_change_text().into(),
        job_warning: a.job_warning.clone(),
        progress: ui.get_progress(),
        lines_done: sent_lines(a),
        lines_total: a.job.as_ref().map(|(_, l)| l.len()).unwrap_or(0),
        elapsed: ui.get_progress_elapsed().into(),
        left: ui.get_progress_left().into(),
        exec_line: a
            .tp
            .segs
            .get(a.exec_seg)
            .map_or(a.job.as_ref().map_or(0, |(_, l)| l.len()), |s| s.line as usize),
        resume_hint: a.resume_hint,
        resume_file: a
            .pending_resume
            .as_ref()
            .map(|(p, _)| p.file_name().unwrap_or_default().to_string_lossy().to_string()),
        busy_path: a.job_path.clone(),
        message: ui.get_message().into(),
        message_error: ui.get_message_error(),
        job_id: a.job_id,
        load_id: a.load_id,
        files_rev: a.files_rev,
        history_rev: a.history_rev,
    };
    if let Ok(mut s) = a.shared.lock() {
        s.update(|n| *n = snap);
    }
}

fn main() -> Result<(), slint::PlatformError> {
    // `cnc-ecran --bench fichier.nc` : mesure le temps de lecture et de rendu du parcours.
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 3 && args[1] == "--bench" {
        let text = std::fs::read_to_string(&args[2]).expect("lecture");
        let t0 = Instant::now();
        let lines: Vec<String> = text.lines().filter_map(grbl::clean_gcode_line).collect();
        let tp = toolpath::parse_from(&lines, [0.0; 3]);
        println!(
            "{} lignes, {} segments, lecture {:?}",
            lines.len(),
            tp.segs.len(),
            t0.elapsed()
        );
        let (w, h) = (608, 420);
        let mut view = View::default();
        view.fit(tp.min, tp.max, w as f32, h as f32);
        let mut r = Renderer::default();
        for i in 0..5 {
            view.yaw += 3.0;
            let t = Instant::now();
            let scene = Scene {
                path: &tp,
                done: Some(tp.segs.len() / 2),
                tool: Some([0.0; 3]),
                envelope: None,
            };
            let _ = r.render(&scene, &view, w, h);
            println!("rendu complet {i} : {:?}", t.elapsed());
        }
        let t = Instant::now();
        for k in 0..10 {
            let scene = Scene {
                path: &tp,
                done: Some(tp.segs.len() / 2 + k * 10),
                tool: Some([1.0; 3]),
                envelope: None,
            };
            let _ = r.render(&scene, &view, w, h);
        }
        println!("mise à jour pendant l'usinage : {:?} par image", t.elapsed() / 10);
        return Ok(());
    }
    let ui = AppWindow::new()?;
    let (tx, rx) = link::spawn();
    let (web_tx, web_rx) = std::sync::mpsc::channel::<web::WebReq>();

    let console = Rc::new(VecModel::<ConsoleLine>::default());
    ui.set_console(ModelRc::from(console.clone()));
    let app = Rc::new(RefCell::new(App {
        tx,
        connected: false,
        auto_connect: true,
        last_scan: Instant::now() - Duration::from_secs(60),
        wco: Pos::default(),
        state: String::new(),
        ports: Vec::new(),
        files: Vec::new(),
        job: None,
        job_running: false,
        job_start: None,
        job_end: None,
        progress: (0, 0),
        console,
        settings: Settings::load(),
        macros: settings::load_macros(),
        keypad_target: 0,
        keypad_value: String::new(),
        keypad_fresh: false,
        tp: Toolpath::default(),
        view: View::default(),
        renderer: Renderer::default(),
        path_px: (0, 0),
        path_dirty: true,
        path_fit: true,
        path_last: (None, None),
        path_env: None,
        exec_seg: 0,
        job_warning: String::new(),
        rates: [3000.0, 3000.0, 1000.0],
        accel: [300.0, 300.0, 300.0],
        est: Vec::new(),
        job_summary: String::new(),
        job_path: None,
        job_map: (0, 0),
        resume_hint: None,
        pending_resume: load_resume(),
        last_resume_save: (Instant::now(), usize::MAX),
        wpos: None,
        has_wco: false,
        travel: [None; 3],
        homing_dir: 0,
        mpos: [0.0; 3],
        shared: SharedRef::default(),
        job_id: 0,
        web_error: None,
        load_id: 0,
        keypad_load: 0,
        files_rev: 0,
        history_rev: 0,
        jog_guard: JogGuard::default(),
        job_started_at: 0,
        stop_requested: false,
        job_starting: false,
    }));
    {
        let mut a = app.borrow_mut();
        let port = web::port();
        if let Err(e) = web::spawn(port, a.shared.clone(), web_tx) {
            eprintln!("serveur web : {e}");
            let text = format!("Interface web indisponible : port {port} occupé");
            set_msg(&ui, &text, true);
            a.web_error = Some(text);
        }
        if let Some((p, l)) = &a.pending_resume {
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            ui.set_message(
                format!(
                    "Usinage de {name} interrompu à la ligne {}. Recharge-le puis REPRENDRE À UNE LIGNE.",
                    l + 1
                )
                .into(),
            );
        }
        apply_settings(&ui, &a.settings);
        let names: Vec<SharedString> = a.macros.iter().map(|(n, _)| n.into()).collect();
        ui.set_macros(ModelRc::new(VecModel::from(names)));
    }

    // --- Ports ---
    let refresh_ports = {
        let (app, weak) = (app.clone(), ui.as_weak());
        move || {
            let ui = weak.unwrap();
            let mut ports = link::list_ports();
            ports.push(SIM_PORT.to_string());
            let model: Vec<SharedString> = ports.iter().map(|p| p.into()).collect();
            ui.set_ports(ModelRc::new(VecModel::from(model)));
            if ui.get_selected_port() as usize >= ports.len() {
                ui.set_selected_port(0);
            }
            app.borrow_mut().ports = ports;
        }
    };
    refresh_ports();
    ui.on_refresh_ports(refresh_ports.clone());

    // Raccourci : chaque bouton de l'écran passe par `perform` (mêmes garde-fous que le web).
    let act = {
        let (app, weak) = (app.clone(), ui.as_weak());
        move |action: Action| -> bool { weak.upgrade().is_some_and(|ui| screen_act(&ui, &app, action)) }
    };
    ui.on_connect({
        let (app, act) = (app.clone(), act.clone());
        move |i| {
            let port = app.borrow().ports.get(i as usize).cloned();
            if let Some(port) = port {
                act(Action::Connect { port });
            }
        }
    });
    ui.on_disconnect({
        let act = act.clone();
        move || {
            act(Action::Disconnect);
        }
    });

    // --- Commandes ---
    ui.on_command({
        let act = act.clone();
        move |s| {
            act(screen_command(&s));
        }
    });
    ui.on_resume_job({
        let act = act.clone();
        move || {
            act(Action::ResumeToolChange);
        }
    });
    ui.on_spindle_on({
        let act = act.clone();
        move |cw| {
            act(Action::SpindleOn { cw });
        }
    });
    ui.on_run_macro({
        let act = act.clone();
        move |i| {
            act(Action::Macro { index: i as usize });
        }
    });

    // --- Pavé de saisie ---
    ui.on_edit({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |target| {
            let ui = weak.unwrap();
            let mut a = app.borrow_mut();
            let s = &a.settings;
            let current = match target {
                1 => fmt_num(s.plate),
                2 => fmt_num(s.depth),
                3 => fmt_num(s.feed),
                4 => fmt_num(s.retract),
                5 => fmt_num(s.spindle),
                30 => (a.resume_hint.unwrap_or(0) + 1).to_string(),
                _ => String::new(),
            };
            a.keypad_target = target;
            a.keypad_load = a.load_id;
            a.keypad_value = current.clone();
            a.keypad_fresh = true;
            ui.set_keypad_title(edit_title(target).into());
            ui.set_keypad_value(current.into());
            ui.set_keypad_alpha(target == 20);
            ui.set_keypad_open(true);
        }
    });
    ui.on_keypad_key({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |k| {
            let mut a = app.borrow_mut();
            let fresh = std::mem::replace(&mut a.keypad_fresh, false);
            if fresh && !matches!(k.as_str(), "⌫" | "C") {
                a.keypad_value.clear();
            }
            match k.as_str() {
                "⌫" => {
                    a.keypad_value.pop();
                }
                "C" => a.keypad_value.clear(),
                "␣" => a.keypad_value.push(' '),
                k => {
                    let max = if a.keypad_target == 20 { 70 } else { 12 };
                    if a.keypad_value.len() < max {
                        a.keypad_value.push_str(k);
                    }
                }
            }
            weak.unwrap().set_keypad_value(a.keypad_value.clone().into());
        }
    });
    ui.on_keypad_cancel({
        let weak = ui.as_weak();
        move || weak.unwrap().set_keypad_open(false)
    });
    ui.on_keypad_ok({
        let (app, weak, act) = (app.clone(), ui.as_weak(), act.clone());
        move || {
            let ui = weak.unwrap();
            let (target, text, load) = {
                let a = app.borrow();
                (a.keypad_target, a.keypad_value.trim().to_string(), a.keypad_load)
            };
            let action = match target {
                20 => Action::Mdi { line: text },
                30 => Action::ResumeAt {
                    line: text.parse::<usize>().unwrap_or(0).saturating_sub(1),
                    load,
                },
                _ => {
                    let Ok(value) = text.parse::<f64>() else {
                        set_msg(&ui, &format!("Valeur invalide : « {text} »"), true);
                        return;
                    };
                    match target {
                        1 => Action::SetSetting {
                            field: SettingField::Plate,
                            value,
                        },
                        2 => Action::SetSetting {
                            field: SettingField::Depth,
                            value,
                        },
                        3 => Action::SetSetting {
                            field: SettingField::Feed,
                            value,
                        },
                        4 => Action::SetSetting {
                            field: SettingField::Retract,
                            value,
                        },
                        5 => Action::SetSetting {
                            field: SettingField::Spindle,
                            value,
                        },
                        10..=12 => Action::SetWork {
                            axis: ['X', 'Y', 'Z'][(target - 10) as usize],
                            value,
                        },
                        _ => return,
                    }
                }
            };
            if act(action) {
                ui.set_keypad_open(false);
            }
        }
    });
    ui.on_realtime({
        let act = act.clone();
        move |b| {
            act(match b as u8 {
                rt::RESET => Action::Reset,
                rt::JOG_CANCEL => Action::JogStop,
                byte => Action::Override { byte },
            });
        }
    });
    ui.on_pause({
        let act = act.clone();
        move || {
            act(Action::Pause);
        }
    });
    ui.on_resume({
        let act = act.clone();
        move || {
            act(Action::Resume);
        }
    });
    ui.on_stop({
        let (weak, act) = (ui.as_weak(), act.clone());
        move || {
            let ui = weak.unwrap();
            // Écran verrouillé pendant l'usinage : STOP devient PAUSE (le web n'est pas concerné).
            if ui.get_locked() {
                if act(Action::Pause) {
                    set_msg(&ui, "Pause. Maintiens DÉVERROUILLER pour arrêter ou reprendre.", false);
                }
            } else {
                act(Action::Stop);
            }
        }
    });
    ui.on_locked_touch({
        let weak = ui.as_weak();
        move || {
            set_msg(
                &weak.unwrap(),
                "Écran verrouillé : maintiens DÉVERROUILLER (en haut). PAUSE et STOP restent actifs.",
                false,
            )
        }
    });
    ui.on_clear_console({
        let app = app.clone();
        move || app.borrow().console.set_vec(Vec::new())
    });

    // --- Jog ---
    let jog_params = |ui: &AppWindow| -> (f64, f64) {
        let step = ui
            .get_steps()
            .row_data(ui.get_step_index() as usize)
            .and_then(|s| s.parse().ok())
            .unwrap_or(1.0);
        let feed = ui
            .get_feeds()
            .row_data(ui.get_feed_index() as usize)
            .and_then(|s| s.parse().ok())
            .unwrap_or(1000.0);
        (step, feed)
    };
    ui.on_jog({
        let (weak, act) = (ui.as_weak(), act.clone());
        move |dx, dy, dz| {
            let (step, feed) = jog_params(&weak.unwrap());
            act(Action::Jog {
                dx: dx as i8,
                dy: dy as i8,
                dz: dz as i8,
                step,
                feed,
            });
        }
    });
    ui.on_jog_start({
        let (weak, act) = (ui.as_weak(), act.clone());
        move |dx, dy, dz| {
            let (_, feed) = jog_params(&weak.unwrap());
            act(Action::JogStart {
                dx: dx as i8,
                dy: dy as i8,
                dz: dz as i8,
                feed,
            });
        }
    });
    // Palpage Z : séquence de CNCjs avec les réglages mémorisés.
    ui.on_probe_z({
        let act = act.clone();
        move || {
            act(Action::Probe);
        }
    });
    ui.on_jog_stop({
        let act = act.clone();
        move || {
            act(Action::JogStop);
        }
    });

    // --- Fichiers ---
    refresh_files(&ui, &mut app.borrow_mut());
    ui.on_refresh_files({
        let (app, weak) = (app.clone(), ui.as_weak());
        move || refresh_files(&weak.unwrap(), &mut app.borrow_mut())
    });

    ui.on_load_file({
        let (app, act) = (app.clone(), act.clone());
        move |i| {
            let path = app.borrow().files.get(i as usize).cloned();
            if let Some(path) = path {
                act(Action::LoadFile { path });
            }
        }
    });
    ui.on_start_job({
        let (app, act) = (app.clone(), act.clone());
        move || {
            let load = app.borrow().load_id;
            act(Action::StartJob { load });
        }
    });

    // --- Vue du parcours ---
    ui.on_path_size({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |w, h| {
            let sf = weak.unwrap().window().scale_factor();
            let px = ((w * sf).round().max(1.0) as u32, (h * sf).round().max(1.0) as u32);
            let mut a = app.borrow_mut();
            if a.path_px != px {
                a.path_px = px;
                a.path_fit = true;
                a.path_dirty = true;
            }
        }
    });
    ui.on_path_preset({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |i| {
            let (yaw, pitch) = toolpath::PRESETS[i.clamp(0, 2) as usize];
            let mut a = app.borrow_mut();
            a.view.yaw = yaw;
            a.view.pitch = pitch;
            a.path_fit = true;
            a.path_dirty = true;
            weak.unwrap().set_path_view(i);
        }
    });
    ui.on_path_zoom({
        let app = app.clone();
        move |f| {
            let mut a = app.borrow_mut();
            a.view.scale *= f;
            a.view.pan = [a.view.pan[0] * f, a.view.pan[1] * f];
            a.path_dirty = true;
        }
    });
    ui.on_path_drag({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |dx, dy| {
            let ui = weak.unwrap();
            let sf = ui.window().scale_factor();
            let mut a = app.borrow_mut();
            if ui.get_path_pan_mode() == 1 {
                a.view.pan[0] += dx * sf;
                a.view.pan[1] += dy * sf;
            } else {
                a.view.yaw -= dx * 0.4;
                a.view.pitch = (a.view.pitch + dy * 0.4).clamp(0.0, 90.0);
            }
            a.path_dirty = true;
        }
    });

    // --- Boucle d'événements GRBL (thread UI) ---
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(30), {
        let (app, weak) = (app.clone(), ui.as_weak());
        let refresh_ports = refresh_ports.clone();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut a = app.borrow_mut();

            let files_dirty = a.shared.lock().map(|mut s| std::mem::take(&mut s.files_dirty)).unwrap_or(false);
            if files_dirty {
                refresh_files(&ui, &mut a);
            }
            // Demandes du navigateur : mêmes garde-fous que l'écran.
            while let Ok(r) = web_rx.try_recv() {
                let res = perform(&ui, &mut a, r.action, Origin::Web).map(|()| a.load_id);
                let _ = r.reply.send(res);
            }

            if a.jog_guard.expired(Instant::now()) {
                let _ = a.tx.send(Cmd::Realtime(rt::JOG_CANCEL));
                set_msg(&ui, "Déplacement arrêté : le navigateur ne répond plus", true);
            }

            while let Ok(ev) = rx.try_recv() {
                match ev {
                    Ev::Connected(p) => {
                        a.connected = true;
                        ui.set_connected(true);
                        ui.set_port_name(p.clone().into());
                        let (text, error) =
                            connected_msg(a.pending_resume.as_ref(), a.job.is_some(), a.web_error.as_deref(), &p);
                        set_msg(&ui, &text, error);
                        let _ = a.tx.send(Cmd::Send("$G".into()));
                        let _ = a.tx.send(Cmd::Send("$$".into()));
                    }
                    Ev::Disconnected(why) => {
                        a.connected = false;
                        a.job_starting = false;
                        a.jog_guard.stop();
                        a.wpos = None;
                        a.has_wco = false;
                        a.path_dirty = true;
                        a.state.clear();
                        ui.set_connected(false);
                        ui.set_state_kind(Kind::Disconnected as i32);
                        ui.set_state_text("Déconnecté".into());
                        match why {
                            Some(e) => set_msg(&ui, &e, true),
                            None => set_msg(&ui, "Déconnecté", false),
                        }
                    }
                    Ev::Status(st) => {
                        if let Some(w) = st.wco {
                            a.wco = w;
                            a.has_wco = true;
                        }
                        let (m, w) = match (st.mpos, st.wpos) {
                            (Some(m), _) => (m, m.sub(a.wco)),
                            (None, Some(w)) => (w.add(a.wco), w),
                            _ => continue,
                        };
                        let axes: Vec<AxisInfo> = [("X", m.x, w.x), ("Y", m.y, w.y), ("Z", m.z, w.z)]
                            .into_iter()
                            .map(|(n, mv, wv)| AxisInfo {
                                name: n.into(),
                                work: format!("{wv:.3}").into(),
                                machine: format!("{mv:.3}").into(),
                            })
                            .collect();
                        ui.set_axes(ModelRc::new(VecModel::from(axes)));
                        a.wpos = Some([w.x as f32, w.y as f32, w.z as f32]);
                        a.mpos = [m.x as f32, m.y as f32, m.z as f32];
                        ui.set_state_kind(grbl::state_kind(&st.state) as i32);
                        ui.set_state_text(grbl::state_label(&st.state).into());
                        ui.set_feed_text(format!("{:.0}", st.feed.unwrap_or(0.0)).into());
                        ui.set_spindle_text(format!("{:.0}", st.spindle.unwrap_or(0.0)).into());
                        ui.set_probe_contact(st.pins.as_deref().is_some_and(|p| p.contains('P')));
                        ui.set_check_mode(st.state == "Check");
                        if let Some((f, r, s)) = st.ov {
                            ui.set_ov_rapid(format!("{r}%").into());
                            ui.set_ov_feed(format!("{f}%").into());
                            ui.set_ov_spindle(format!("{s}%").into());
                        }
                        if a.state.starts_with("Alarm") && !st.state.starts_with("Alarm") {
                            set_msg(&ui, "Alarme levée", false);
                        }
                        a.state = st.state;
                    }
                    Ev::Console { text, out } => {
                        if let Some(gc) = text.strip_prefix("[GC:") {
                            let words: Vec<&str> = gc.trim_end_matches(']').split_whitespace().collect();
                            if let Some(w) = words.iter().find(|w| ["G54", "G55", "G56", "G57", "G58", "G59"].contains(w)) {
                                ui.set_wcs((*w).into());
                            }
                            ui.set_spindle_running(words.iter().any(|w| *w == "M3" || *w == "M4"));
                        }
                        if let Some(v) = text.strip_prefix("$23=").and_then(|v| v.trim().parse::<u32>().ok()) {
                            a.homing_dir = v;
                            a.path_dirty = true;
                        }
                        for (k, key) in ["$110=", "$111=", "$112=", "$120=", "$121=", "$122="].iter().enumerate() {
                            if let Some(v) = text.strip_prefix(key).and_then(|v| v.trim().parse::<f32>().ok()) {
                                if k < 3 { a.rates[k] = v } else { a.accel[k - 3] = v }
                                if !a.tp.is_empty() {
                                    a.est = a.tp.remaining_times(a.rates, a.accel);
                                    ui.set_loaded_info(job_info(&a).into());
                                }
                            }
                        }
                        for (k, key) in ["$130=", "$131=", "$132="].iter().enumerate() {
                            if let Some(v) = text.strip_prefix(key).and_then(|v| v.parse::<f32>().ok()) {
                                a.travel[k] = Some(v);
                                a.renderer.invalidate();
                                a.path_dirty = true;
                            }
                        }
                        if text.starts_with("[PRB:") {
                            if text.ends_with(":1]") {
                                set_msg(&ui, "Palpage réussi : zéro Z réglé sur le dessus de la plaque", false);
                            } else {
                                set_msg(&ui, "Palpage : aucun contact", true);
                            }
                        }
                        let kind = if out { 1 } else if text.starts_with("Erreur") || text.starts_with("Alarme") { 2 } else { 0 };
                        if let Ok(mut s) = a.shared.lock() {
                            s.push_console(text.clone(), kind as u8);
                        }
                        a.console.push(ConsoleLine { text: text.into(), kind });
                        if a.console.row_count() > CONSOLE_MAX {
                            a.console.remove(0);
                        }
                    }
                    Ev::Alarm(n) => set_msg(&ui, &grbl::alarm_text(n), true),
                    Ev::Error(n) => {
                        if !a.job_running {
                            set_msg(&ui, &grbl::error_text(n), true);
                        }
                    }
                    Ev::JobStarted(total) => {
                        a.job_running = true;
                        a.job_starting = false;
                        a.stop_requested = false;
                        a.job_started_at = unix_now();
                        a.job_id += 1;
                        a.job_start = Some(Instant::now());
                        a.job_end = None;
                        a.progress = (0, total);
                        // Le premier trajet part de la position réelle de la fraise.
                        if let (Some((_, lines)), Some(w)) = (&a.job, a.wpos) {
                            a.tp = toolpath::parse_from(lines, w);
                            a.est = a.tp.remaining_times(a.rates, a.accel);
                        }
                        // Reprise : tout ce qui précède la ligne de départ est déjà usiné.
                        let first = a.job_map.0;
                        a.exec_seg = a.tp.segs.iter().position(|s| s.line as usize >= first).unwrap_or(0);
                        a.renderer.invalidate();
                        ui.set_locked(true);
                        ui.set_job_running(true);
                        ui.set_page(2);
                        set_msg(&ui, "Usinage en cours", false);
                    }
                    Ev::JobProgress { acked, total } => a.progress = (acked, total),
                    Ev::ToolChange { tool, line } => {
                        let t = tool.map(|t| format!("T{t}")).unwrap_or_else(|| "suivant".into());
                        ui.set_job_suspended(true);
                        ui.set_tool_change_text(
                            format!("Changement d'outil ({t}) à la ligne {line}. Broche arrêtée. Remontez Z, changez la fraise, refaites le palpage Z (onglet Palpage), puis reprenez.").into(),
                        );
                        ui.set_page(2);
                        set_msg(&ui, &format!("Changement d'outil : installez l'outil {t}"), false);
                    }
                    Ev::JobResumed => {
                        ui.set_job_suspended(false);
                        set_msg(&ui, "Usinage repris", false);
                    }
                    Ev::JobDone => {
                        a.job_running = false;
                        a.exec_seg = a.tp.segs.len();
                        ui.set_locked(false);
                        a.resume_hint = None;
                        a.pending_resume = None;
                        clear_resume();
                        ui.set_job_suspended(false);
                        a.job_end = Some(Instant::now());
                        ui.set_job_running(false);
                        let t = a.job_start.map(|s| fmt_duration(s.elapsed())).unwrap_or_default();
                        set_msg(&ui, &format!("Usinage terminé en {t}"), false);
                        record_history(&mut a, "terminé", "", None);
                    }
                    Ev::JobAborted(why) => {
                        a.job_running = false;
                        ui.set_locked(false);
                        let line = a.tp.segs.get(a.exec_seg).map(|s| s.line as usize).unwrap_or(a.job_map.0);
                        a.resume_hint = Some(line);
                        if let Some(p) = a.job_path.clone() {
                            save_resume(&p, line);
                            a.pending_resume = Some((p, line));
                        }
                        ui.set_job_suspended(false);
                        a.job_end = Some(Instant::now());
                        ui.set_job_running(false);
                        set_msg(&ui, &format!("Usinage interrompu : {why} (reprise possible à la ligne {})", line + 1), true);
                        let result = if a.stop_requested { "arrêté" } else { "interrompu" };
                        record_history(&mut a, result, &why, Some(line + 1));
                    }
                }
            }

            // Où en est la fraise sur le parcours (GRBL accepte les lignes en avance).
            if a.job_running {
                let sent = sent_lines(&a);
                if let Some(t) = a.wpos
                    && let Some(i) = a.tp.locate(t, a.exec_seg, sent)
                {
                    a.exec_seg = i;
                }
                // Mémorise régulièrement où on en est, pour reprendre après une coupure.
                let line = a.tp.segs.get(a.exec_seg).map(|s| s.line as usize).unwrap_or(0);
                if a.last_resume_save.0.elapsed() > Duration::from_secs(2) && a.last_resume_save.1 != line {
                    if let Some(p) = a.job_path.clone() {
                        save_resume(&p, line);
                    }
                    a.last_resume_save = (Instant::now(), line);
                }
            }
            if a.job_running || a.progress.1 > 0 {
                let done = sent_lines(&a);
                let total = a.job.as_ref().map(|(_, l)| l.len()).unwrap_or(a.progress.1);
                let frac = if !a.tp.is_empty() {
                    a.tp.fraction(a.exec_seg)
                } else if total > 0 {
                    done as f32 / total as f32
                } else {
                    0.0
                };
                ui.set_progress(frac.min(1.0));
                let elapsed = match (a.job_start, a.job_end) {
                    (Some(s), Some(e)) => e - s,
                    (Some(s), None) => s.elapsed(),
                    _ => Duration::ZERO,
                };
                ui.set_progress_lines(format!("{done} / {total}").into());
                ui.set_progress_elapsed(fmt_duration(elapsed).into());
                let left = if a.job_running && done >= total && frac >= 0.99 {
                    "fin des mouvements…".to_string()
                } else if a.job_running && !a.est.is_empty() {
                    // Estimation corrigée par la vitesse réellement observée depuis le début.
                    let start_seg = a.tp.segs.iter().position(|s| s.line as usize >= a.job_map.0).unwrap_or(0);
                    let left = a.est[a.exec_seg.min(a.est.len() - 1)];
                    let done_est = a.est[start_seg] - left;
                    let ratio = if done_est > 5.0 { (elapsed.as_secs_f32() / done_est).clamp(0.5, 3.0) } else { 1.0 };
                    format!("≈ {}", fmt_duration(Duration::from_secs_f32(left * ratio)))
                } else {
                    "-".to_string()
                };
                ui.set_progress_left(left.into());
            }

            let warn = if a.job_running { String::new() } else { limits_problem(&a) };
            if warn != a.job_warning {
                ui.set_job_warning(warn.clone().into());
                a.job_warning = warn;
            }
            if ui.get_page() == 2 {
                render_path(&ui, &mut a);
            }
            publish(&ui, &a);

            // Branchement à chaud : connexion automatique à l'unique port USB détecté.
            if !a.connected && a.auto_connect && a.last_scan.elapsed() > Duration::from_secs(3) {
                a.last_scan = Instant::now();
                let real = link::list_ports();
                let target = std::env::var("CNC_PORT").ok().or_else(|| match real.len() {
                    1 => Some(real[0].clone()),
                    0 if cfg!(not(target_os = "linux")) => Some(SIM_PORT.to_string()),
                    _ => None,
                });
                drop(a);
                refresh_ports();
                let a = app.borrow();
                match target {
                    Some(p) => {
                        let _ = a.tx.send(Cmd::Connect(p));
                    }
                    None if real.is_empty() => {
                        if !ui.get_message_error() {
                            set_msg(&ui, "Branchez la CNC en USB : connexion automatique", false);
                        }
                    }
                    None => set_msg(&ui, "Plusieurs ports USB : choisissez dans l'onglet Machine", false),
                }
            }
        }
    });

    ui.run()
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Chaque bouton de l'écran doit tomber sur l'action qui porte son garde-fou : un texte de `main.slint`
    /// non reconnu deviendrait `Mdi`, permis pendant un déplacement.
    #[test]
    fn screen_buttons_map_to_guarded_actions() {
        let slint = include_str!("../ui/main.slint");
        let quoted = |s: &str| s.split('"').skip(1).step_by(2).map(str::to_string).collect::<Vec<_>>();
        let mut commands = Vec::new();
        for (i, l) in slint.lines().enumerate() {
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
        assert!(commands.len() > 15, "{commands:?}");
        for c in &commands {
            if let Action::Mdi { .. } = screen_command(c) {
                assert!(["$$", "$#", "$G", "$I"].contains(&c.as_str()), "{c:?} devient Mdi");
            }
        }
    }
}
