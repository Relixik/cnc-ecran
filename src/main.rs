mod actions;
mod autolevel;
mod files;
#[cfg(test)]
mod fixtures;
mod gcode;
mod grbl;
mod heightmap;
mod history;
mod level;
mod link;
mod resume;
mod settings;
mod shared;
mod sim;
#[cfg(test)]
mod snapshots;
mod surfacing;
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
use link::{Cmd, Ev, JobLines, SIM_PORT, rt};
use settings::{Settings, fmt_num};
use shared::{SharedRef, Snapshot};
use toolpath::{Renderer, Scene, Toolpath, View};

const CONSOLE_MAX: usize = 300;
const NO_HOMING_NOTICE: &str =
    "Usinage lancé sans contrôle de course : la prise d'origine est désactivée ($22=0). Surveille la machine.";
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
    /// Résumé du fichier chargé (sans la durée) et ses bornes détaillées.
    job_summary: String,
    job_bounds: String,
    job_path: Option<PathBuf>,
    /// Usinage en cours : première ligne du programme exécutée (reprise), et lignes du programme acquittées.
    job_first: usize,
    sent_line: usize,
    /// Carte de hauteurs du PCB (autonivelage), appliquée seulement si `level_on`.
    map: Option<heightmap::Map>,
    level_on: bool,
    /// Palpage de grille ou contrôle de planéité en cours (envoyé comme un usinage).
    probe_run: Option<autolevel::ProbeRun>,
    /// Résultat du dernier contrôle de planéité.
    flat_text: String,
    /// Zone X/Y des coupes (sous Z0) du programme chargé, calculée au chargement.
    cut_zone: Option<([f64; 2], [f64; 2])>,
    /// Repères (G54…G59) choisis par le programme chargé.
    prog_wcs: Vec<String>,
    /// Repère actif lu avec `$G` ; vide tant qu'il n'est pas connu.
    wcs: String,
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
    /// Broches actives du dernier rapport (`Pn:` : X Y Z fins de course, P sonde, D porte…).
    pins: String,
    /// Historique affiché sur l'écran, le plus récent d'abord.
    history: Vec<history::Record>,
    /// Dernier palpage : quand, et Z machine du contact ou la raison de l'échec.
    probe: Option<(Instant, Result<f64, String>)>,
    /// Réglages GRBL lus avec `$$` (numéro → valeur), affichés en lecture sur la page Machine.
    grbl_settings: std::collections::BTreeMap<u32, String>,
    /// Axes dont la prise d'origine a été faite depuis la connexion : sans elle, les cotes machine (G53, course)
    /// ne veulent rien dire.
    homed: [bool; 3],
    /// Un `$H` est en file ou en cours (GRBL ne répond pas à `?` pendant l'origine : l'état affiché est figé).
    homing: bool,
    /// ALARM:1/2 depuis le dernier démarrage de GRBL : il ignore toute ligne jusqu'au reset.
    limit_alarm: bool,
    /// Message d'accueil reçu, premier état pas encore lu : une carte qui démarre en alarme a perdu sa position.
    after_boot: bool,
}

/// Ce que l'écran sait de la course machine, en repère pièce.
#[derive(Debug, PartialEq)]
enum Travel {
    /// Course ($130-$132), prise d'origine ($22) ou décalage pièce pas encore reçus.
    Unknown,
    /// Prise d'origine active mais pas faite depuis la connexion.
    NotHomed,
    /// Prise d'origine désactivée ($22=0) : les cotes machine dépendent de la position à l'allumage.
    NoHoming,
    Known([f32; 3], [f32; 3]),
}

/// Bornes acceptées pour un réglage (affichées sur le pavé, vérifiées à l'enregistrement).
fn setting_range(field: SettingField) -> (f64, f64) {
    match field {
        SettingField::Plate => (0.0, 100.0),
        SettingField::Depth => (0.5, 100.0),
        SettingField::Feed => (1.0, 1000.0),
        SettingField::Retract => (0.0, 50.0),
        SettingField::Spindle => (0.0, 30000.0),
        SettingField::GridStep => (3.0, 10.0),
        SettingField::GridMargin => (0.0, 5.0),
        SettingField::SurfX | SettingField::SurfY => (1.0, 400.0),
        SettingField::SurfTool => (1.0, 50.0),
        SettingField::SurfOverlap => (10.0, 90.0),
        SettingField::SurfDepth => (0.05, 20.0),
        SettingField::SurfPass => (0.05, 5.0),
        SettingField::SurfFeed => (50.0, 5000.0),
    }
}

fn setting_field(target: i32) -> Option<SettingField> {
    Some(match target {
        1 => SettingField::Plate,
        2 => SettingField::Depth,
        3 => SettingField::Feed,
        4 => SettingField::Retract,
        5 => SettingField::Spindle,
        6 => SettingField::GridStep,
        7 => SettingField::GridMargin,
        50 => SettingField::SurfX,
        51 => SettingField::SurfY,
        52 => SettingField::SurfTool,
        53 => SettingField::SurfOverlap,
        54 => SettingField::SurfDepth,
        55 => SettingField::SurfPass,
        56 => SettingField::SurfFeed,
        _ => return None,
    })
}

fn edit_title(target: i32) -> String {
    let base = edit_base_title(target);
    match setting_field(target).map(setting_range) {
        Some((lo, hi)) => format!("{base} — de {} à {}", fmt_num(lo), fmt_num(hi)),
        None => base.to_string(),
    }
}

fn edit_base_title(target: i32) -> &'static str {
    match target {
        1 => "Épaisseur de la plaque de palpage (mm), mesurée au pied à coulisse",
        2 => "Descente maximale du palpage (mm)",
        3 => "Vitesse de palpage (mm/min)",
        4 => "Dégagement après contact (mm)",
        5 => "Vitesse de broche (tr/min)",
        6 => "Pas de la grille d'autonivelage (mm)",
        7 => "Marge autour de la zone de coupe (mm)",
        50 => "Surfaçage : longueur de la zone en X (mm)",
        51 => "Surfaçage : largeur de la zone en Y (mm)",
        52 => "Surfaçage : diamètre de la fraise (mm)",
        53 => "Surfaçage : recouvrement entre deux rangées (% du diamètre)",
        54 => "Surfaçage : profondeur totale à enlever (mm)",
        55 => "Surfaçage : profondeur par passe (mm)",
        56 => "Surfaçage : avance (mm/min)",
        10 => "Position pièce de X à définir ici (mm)",
        11 => "Position pièce de Y à définir ici (mm)",
        12 => "Position pièce de Z à définir ici (mm)",
        30 => {
            "Reprendre à la ligne n° (la fraise remonte, va au point de départ de cette ligne, redescend puis continue)"
        }
        20 => "Commande G-code à envoyer",
        40 => "Pas de déplacement X / Y (mm, de 0.001 à 400)",
        41 => "Pas de déplacement Z (mm, de 0.001 à 400)",
        _ => "",
    }
}

fn apply_settings(ui: &AppWindow, s: &Settings) {
    ui.set_probe_plate(fmt_num(s.plate).into());
    ui.set_probe_depth(fmt_num(s.depth).into());
    ui.set_probe_feed(fmt_num(s.feed).into());
    ui.set_probe_retract(fmt_num(s.retract).into());
    ui.set_grid_step(fmt_num(s.grid_step).into());
    ui.set_grid_margin(fmt_num(s.grid_margin).into());
    ui.set_surf_values(ModelRc::new(VecModel::from(
        surf_values(s).map(|v| SharedString::from(fmt_num(v))).to_vec(),
    )));
    ui.set_surf_summary(s.surfacing().summary().into());
    ui.set_spindle_relay(s.spindle_relay);
}

/// Surfacing fields in screen order (keypad targets 50 to 56).
fn surf_values(s: &Settings) -> [f64; 7] {
    [
        s.surf_x,
        s.surf_y,
        s.surf_tool,
        s.surf_overlap,
        s.surf_depth,
        s.surf_pass,
        s.surf_feed,
    ]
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

/// Liste de l'écran pour l'onglet choisi : 0 dossier gcodes, 1 clé USB (`/media`), 2 historique.
/// Fichiers sur 3 niveaux, les plus récents d'abord, avec les badges « chargé » et « interrompu ».
fn refresh_files(ui: &AppWindow, a: &mut App) {
    let dirs = files::gcode_dirs();
    ui.set_usb_available(dirs.len() > 1);
    let root = ui.get_files_root();
    let now = unix_now();
    let entries: Vec<FileEntry> = if root == 2 {
        a.history = history::read(&settings::config_dir());
        a.history.reverse();
        a.files.clear();
        ui.set_files_dir("Usinages passés, le plus récent en haut".into());
        a.history.iter().map(|r| history_entry(r, now)).collect()
    } else {
        let dir = dirs.get(root as usize).or(dirs.first());
        let mut found = Vec::new();
        if let Some(d) = dir {
            if !d.starts_with("/media") {
                let _ = std::fs::create_dir_all(d);
            }
            scan_files(d, 3, &mut found);
        }
        if ui.get_files_sort() == 1 {
            found.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        } else {
            let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            found.sort_by_key(|p| std::cmp::Reverse(modified(p)));
        }
        ui.set_files_dir(dir.map(|d| d.display().to_string()).unwrap_or_default().into());
        a.files = found;
        a.files.iter().map(|p| file_entry(a, p, now)).collect()
    };
    ui.set_files(ModelRc::new(VecModel::from(entries)));
    ui.set_selected_file(-1);
    ui.set_selected_detail("".into());
    ui.set_preview_image(slint::Image::default());
    a.files_rev += 1;
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

fn file_entry(a: &App, p: &Path, now: u64) -> FileEntry {
    let meta = std::fs::metadata(p).ok();
    let size = meta.as_ref().map(|m| human_size(m.len())).unwrap_or_default();
    let age = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| format!("  ·  modifié {}", fmt_ago(now.saturating_sub(d.as_secs()))))
        .unwrap_or_default();
    let badge = match &a.pending_resume {
        Some((r, line)) if same_file(r, p) => format!("interrompu L{}", line + 1),
        _ if a.job_path.as_deref().is_some_and(|j| same_file(j, p)) => "chargé".into(),
        _ => String::new(),
    };
    FileEntry {
        name: p.file_name().unwrap_or_default().to_string_lossy().to_string().into(),
        info: format!("{size}{age}").into(),
        badge: badge.into(),
    }
}

fn history_entry(r: &history::Record, now: u64) -> FileEntry {
    let dur = fmt_duration(Duration::from_secs(r.seconds));
    FileEntry {
        name: r.file.clone().into(),
        info: format!("{}  ·  {dur}  ·  {}", r.result, fmt_ago(now.saturating_sub(r.start))).into(),
        badge: match r.line {
            Some(l) if r.result != "terminé" => format!("ligne {l}").into(),
            _ => "".into(),
        },
    }
}

/// « il y a 5 min » : l'écran n'a pas le fuseau horaire, une durée relative ne dépend pas de lui.
fn fmt_ago(secs: u64) -> String {
    match secs {
        s if s < 60 => "à l'instant".into(),
        s if s < 3600 => format!("il y a {} min", s / 60),
        s if s < 86_400 => format!("il y a {} h", s / 3600),
        s => format!("il y a {} j", s / 86_400),
    }
}

/// Petit aperçu 3D du parcours d'un fichier de la liste, cadré sur le programme.
fn file_preview(p: &Path, w: u32, h: u32) -> Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>> {
    let text = files::read_for_load(p).ok()?;
    let lines: Vec<String> = text.lines().filter_map(grbl::clean_gcode_line).collect();
    let tp = toolpath::parse_from(&lines, [0.0; 3]);
    if tp.is_empty() {
        return None;
    }
    let mut view = View::default();
    view.fit(tp.min, tp.max, w as f32, h as f32);
    let scene = Scene {
        path: &tp,
        done: None,
        tool: None,
        envelope: None,
    };
    Some(Renderer::default().render(&scene, &view, w, h))
}

/// Fichier de la liste relatif au dossier gcodes (la clé USB est en lecture seule).
fn gcodes_relative(p: &Path) -> Option<String> {
    let root = files::Roots::from_env().gcodes.canonicalize().ok()?;
    let rel = p
        .canonicalize()
        .ok()?
        .strip_prefix(root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    Some(rel)
}

/// Dimensions et durée estimée d'un fichier de la liste (lu à la sélection seulement).
fn file_detail(p: &Path, rates: [f32; 3], accel: [f32; 3]) -> String {
    let Ok(text) = files::read_for_load(p) else {
        return "Fichier illisible".into();
    };
    let lines: Vec<String> = text.lines().filter_map(grbl::clean_gcode_line).collect();
    let tp = toolpath::parse_from(&lines, [0.0; 3]);
    if tp.is_empty() {
        return format!("{} lignes, aucun déplacement", lines.len());
    }
    let d = [0, 1, 2].map(|k| tp.max[k] - tp.min[k]);
    let t = tp.remaining_times(rates, accel).first().copied().unwrap_or(0.0);
    format!(
        "{:.0} × {:.0} × {:.0} mm  ·  {} lignes  ·  durée ≈ {}",
        d[0],
        d[1],
        d[2],
        lines.len(),
        fmt_duration(Duration::from_secs_f32(t))
    )
}

fn human_size(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} Mo", n as f64 / (1 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.0} ko", n as f64 / 1024.0),
        n => format!("{n} o"),
    }
}

/// Résumé court du programme (dimensions, profondeur, lignes) et bornes détaillées (affichées à l'appui), en mm,
/// lus sur le parcours calculé (unités G20/G21, arcs).
fn job_summary(tp: &Toolpath, lines: usize) -> (String, String) {
    if tp.is_empty() {
        let n = format!("{lines} lignes");
        return (n.clone(), n);
    }
    let (min, max) = (tp.min, tp.max);
    let short = format!(
        "{:.0} × {:.0} × {:.0} mm  ·  Z mini {:.1}  ·  {} lignes",
        max[0] - min[0],
        max[1] - min[1],
        max[2] - min[2],
        min[2],
        lines
    );
    let bounds = format!(
        "X {:.1} → {:.1}  ·  Y {:.1} → {:.1}  ·  Z {:.1} → {:.1} mm",
        min[0], max[0], min[1], max[1], min[2], max[2]
    );
    (short, bounds)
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
fn travel(a: &App) -> Travel {
    let homing = a.grbl_settings.get(&22).map(|v| v.trim() != "0");
    let [Some(tx), Some(ty), Some(tz)] = a.travel else {
        return Travel::Unknown;
    };
    match homing {
        _ if !a.has_wco => Travel::Unknown,
        None => Travel::Unknown,
        Some(false) => Travel::NoHoming,
        Some(true) if a.homed != [true; 3] => Travel::NotHomed,
        Some(true) => {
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
            Travel::Known(lo, hi)
        }
    }
}

/// Course machine en repère pièce, quand elle est connue (cadre gris de la vue).
fn envelope(a: &App) -> Option<([f32; 3], [f32; 3])> {
    match (a.connected, travel(a)) {
        (true, Travel::Known(lo, hi)) => Some((lo, hi)),
        _ => None,
    }
}

/// Explication en clair quand le programme chargé ne peut pas être lancé depuis le zéro actuel : il sort de la
/// course, ou la course n'est pas connue. Vide si rien n'empêche le lancement.
fn limits_problem(a: &App) -> String {
    if !a.connected {
        return String::new();
    }
    let bounds = (!a.tp.is_empty()).then_some((a.tp.min, a.tp.max));
    [wcs_text(&a.prog_wcs, &a.wcs), limits_text(&travel(a), bounds)]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Le contrôle de course se fait avec le décalage du repère actif : un programme qui passe dans un autre repère
/// usinerait ailleurs que ce qui a été vérifié.
fn wcs_text(used: &[String], active: &str) -> String {
    let other: Vec<&str> = used.iter().map(String::as_str).filter(|w| *w != active).collect();
    if active.is_empty() || other.is_empty() {
        return String::new();
    }
    format!(
        "Repère : le programme passe en {} alors que le repère actif est {active}. Choisis ce repère en haut de l'écran et fais-y tes zéros, ou retire la ligne du programme.",
        other.join(", ")
    )
}

fn limits_text(travel: &Travel, bounds: Option<([f32; 3], [f32; 3])>) -> String {
    let Some((min, max)) = bounds else {
        return String::new();
    };
    let (lo, hi) = match travel {
        Travel::Unknown => {
            return "Course machine pas encore lue ($130 à $132, $22) : contrôle des limites impossible. Attends quelques secondes après la connexion.".into();
        }
        Travel::NotHomed => {
            return "Prise d'origine pas faite : impossible de vérifier que le programme reste dans la course. Fais l'origine (page Machine) avant de lancer.".into();
        }
        Travel::NoHoming => return String::new(),
        Travel::Known(lo, hi) => (lo, hi),
    };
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

/// Lignes du programme d'origine déjà envoyées (tient compte d'une reprise et de l'autonivelage).
fn sent_lines(a: &App) -> usize {
    a.sent_line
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
        homed: a.homed,
        homing: a.homing,
        limit_alarm: a.limit_alarm,
    }
}

/// Plafonne la vitesse d'un jog à celle de l'axe le plus lent qui bouge ($110 à $112, 0 = inconnue).
fn capped_feed(dx: i8, dy: i8, dz: i8, feed: f64, rates: [f32; 3]) -> f64 {
    [dx, dy, dz]
        .into_iter()
        .zip(rates)
        .filter(|&(d, r)| d != 0 && r > 0.0)
        .fold(feed, |f, (_, r)| f.min(f64::from(r)))
}

/// Pas saisi au pavé : 0.001 mm (résolution de la ligne de jog) à 400 mm (course de la machine).
fn free_step(text: &str) -> Result<f64, String> {
    match text.replace(',', ".").parse::<f64>() {
        Ok(v) if (0.001..=400.0).contains(&v) => Ok(v),
        _ => Err(format!("Pas invalide : « {text} » (0.001 à 400 mm)")),
    }
}

/// La défonceuse de la 4040-PRO MAX a son propre interrupteur : le M5 envoyé au M6 ne l'arrête pas.
fn tool_change_text(tool: Option<u32>, line: usize) -> String {
    let t = tool.map(|t| format!("T{t}")).unwrap_or_else(|| "suivant".into());
    format!(
        "Changement d'outil ({t}) à la ligne {line}. Coupez la défonceuse à son interrupteur : l'écran ne l'arrête pas. Remontez Z, changez la fraise, refaites le palpage Z (onglet Palpage), rallumez la défonceuse, puis REPRENDRE."
    )
}

/// Ligne de jog de `dist` mm dans la direction `dir`, coupée à la course quand elle est connue.
fn jog_line(a: &App, dir: [i8; 3], dist: f64, feed: f64) -> Result<String, String> {
    let delta = match (travel(a), a.wpos) {
        (Travel::Known(lo, hi), Some(w)) => actions::jog_deltas(dir, dist, w.map(f64::from), lo, hi)?,
        _ => dir.map(|d| f64::from(d) * dist),
    };
    let mut s = String::from("$J=G91 G21");
    for (name, d) in ["X", "Y", "Z"].iter().zip(delta) {
        if d != 0.0 {
            s += &format!(" {name}{d:.3}");
        }
    }
    Ok(s + &format!(" F{feed:.0}"))
}

/// Pas et vitesse de jog de l'écran pour XY ou Z ; un index de pas négatif désigne le pas saisi au pavé.
fn jog_params(ui: &AppWindow, z: bool) -> (f64, f64) {
    let (index, custom, feeds, feed_index) = if z {
        (
            ui.get_z_step_index(),
            ui.get_z_custom_step(),
            ui.get_z_feeds(),
            ui.get_z_feed_index(),
        )
    } else {
        (
            ui.get_step_index(),
            ui.get_custom_step(),
            ui.get_feeds(),
            ui.get_feed_index(),
        )
    };
    let step = match usize::try_from(index) {
        Ok(i) => ui.get_steps().row_data(i).and_then(|s| s.parse().ok()),
        Err(_) => custom.parse().ok(),
    };
    let feed = usize::try_from(feed_index)
        .ok()
        .and_then(|i| feeds.row_data(i))
        .and_then(|s| s.parse().ok());
    (step.unwrap_or(1.0), feed.unwrap_or(if z { 300.0 } else { 1000.0 }))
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
        Action::Jog { dx, dy, dz, step, feed } => {
            send(&jog_line(
                a,
                [dx, dy, dz],
                step,
                capped_feed(dx, dy, dz, feed, a.rates),
            )?);
        }
        Action::JogStart { dx, dy, dz, feed } => {
            let feed = capped_feed(dx, dy, dz, feed, a.rates);
            let dist = (feed / 60.0 * JOG_CONT_SECONDS).min(JOG_CONT_MAX_MM);
            send(&jog_line(a, [dx, dy, dz], dist, feed)?);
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
        // Sans attendre `Ev::Homing` : un jog demandé entre-temps passerait le garde-fou.
        Action::Home | Action::HomeZ => {
            a.homing = true;
            send(if matches!(action, Action::Home) { "$H" } else { "$HZ" });
        }
        Action::Unlock => send("$X"),
        Action::Zero { x, y, z } => {
            // Un zéro X/Y rend la carte inutilisable : la surface ne compte plus.
            let surface = if z && !x && !y {
                autolevel::surface_offset(a)?
            } else {
                0.0
            };
            let z0 = format!("Z{}", fmt_num(surface));
            let axes: Vec<&str> = [(x, "X0"), (y, "Y0"), (z, z0.as_str())]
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
            let surface = if axis == 'Z' {
                autolevel::surface_offset(a)?
            } else {
                0.0
            };
            send(&format!("G10 L20 P0 {axis}{}", fmt_num(value + surface)));
        }
        Action::Goto { to } => {
            if let Travel::Known(lo, hi) = travel(a)
                && let Some(e) = actions::goto_refusal(to, lo, hi)
            {
                return Err(e);
            }
            send(match to {
                Goto::Xy0 => "G90 G0 X0 Y0",
                Goto::Z0 => "G90 G0 Z0",
                Goto::ZTop => "G53 G0 Z0",
            })
        }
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
            for l in a.settings.probe_lines_at(autolevel::surface_offset(a)?) {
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
        Action::Macro { index, name } => {
            let Some((known, cmds)) = a.macros.get(index) else {
                return Err("Macro inconnue".into());
            };
            if name.is_some_and(|n| n != *known) {
                return Err("La liste des macros a changé : vérifie avant de relancer".into());
            }
            let g = gate(ui, a);
            if let Some(e) = cmds.iter().find_map(|c| actions::line_refusal(c, &g)) {
                return Err(format!("Macro {known} : {e}"));
            }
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
        // Un 0x18 direct pendant le freinage d'une pause (Hold:1) lève l'alarme 3 : la liaison attend l'arrêt.
        Action::Reset => {
            let _ = tx.send(Cmd::Stop);
        }
        Action::CheckMode => send("$C"),
        Action::LoadFile { path } => load_file(ui, a, path)?,
        Action::ReloadResume => {
            let (path, _) = a.pending_resume.clone().ok_or("Aucun usinage interrompu à reprendre")?;
            load_file(ui, a, path)?;
        }
        Action::StartJob { .. } => {
            let mut note = None;
            let job = match &a.job {
                Some((_, lines)) if a.level_on => {
                    let lv = autolevel::leveled(a, lines)?;
                    if lv.outside > 0 {
                        note = Some(format!(
                            "Autonivelage : {} lignes hors de la carte, hauteur du bord utilisée",
                            lv.outside
                        ));
                    }
                    Some(JobLines {
                        lines: lv.lines,
                        source: lv.source,
                    })
                }
                Some((_, lines)) => Some(lines.clone().into()),
                None => None,
            };
            if let Some(job) = job {
                let _ = tx.send(Cmd::StartJob(job));
                a.job_starting = true;
            }
            a.job_first = 0;
            a.sent_line = 0;
            if travel(a) == Travel::NoHoming {
                set_msg(ui, NO_HOMING_NOTICE, true);
            } else if let Some(n) = note {
                set_msg(ui, &n, true);
            }
        }
        Action::ResumeAt { line, .. } => {
            let n = line + 1;
            let total = a.job.as_ref().map(|(_, l)| l.len()).unwrap_or(0);
            if n < 2 || n > total {
                return Err(format!("Ligne à choisir entre 2 et {total}"));
            }
            let Some((_, lines)) = &a.job else {
                return Err("Aucun programme chargé".into());
            };
            // Autonivelage : la reprise part du programme corrigé, à sa première ligne issue de la ligne choisie.
            let lv = if a.level_on {
                Some(autolevel::leveled(a, lines)?)
            } else {
                None
            };
            let tp_lv = lv
                .as_ref()
                .map(|l| toolpath::parse_from(&l.lines, a.wpos.unwrap_or_default()));
            let (prog, tp) = match (&lv, &tp_lv) {
                (Some(l), Some(t)) => (&l.lines, t),
                _ => (lines, &a.tp),
            };
            let at = match &lv {
                Some(l) => l.source.iter().position(|&s| s as usize >= line),
                None => Some(line),
            };
            // Sans prise d'origine, G53 ne désigne pas le haut de la course : on remonte au plus haut du programme.
            let raise = (!a.homed[2]).then(|| tp.max[2].max(a.wpos.map_or(f32::MIN, |w| w[2])));
            let Some((at, r)) = at.and_then(|at| resume::build(prog, tp, at, raise).map(|r| (at, r))) else {
                return Err(format!("Reprise impossible à la ligne {n} (aucun déplacement avant)"));
            };
            let after: Vec<u32> = match &lv {
                Some(l) => l.source[at..].to_vec(),
                None => (at as u32..prog.len() as u32).collect(),
            };
            let source = std::iter::repeat_n(link::ADDED, r.preamble).chain(after).collect();
            a.job_first = line;
            a.sent_line = line;
            let _ = tx.send(Cmd::StartJob(JobLines { lines: r.lines, source }));
            a.job_starting = true;
            match travel(a) {
                Travel::NoHoming => set_msg(ui, NO_HOMING_NOTICE, true),
                _ => set_msg(ui, &format!("Reprise à la ligne {n}"), false),
            }
        }
        Action::ResumeToolChange => {
            let _ = tx.send(Cmd::ResumeJob);
        }
        Action::ProbeGrid { .. } | Action::CheckFlatness { .. } => {
            let grid = matches!(action, Action::ProbeGrid { .. });
            let prog = if grid {
                autolevel::start_grid(a)?
            } else {
                autolevel::start_flatness(a)?
            };
            let _ = tx.send(Cmd::StartJob(prog.into()));
            a.job_starting = true;
            let what = if grid {
                "Palpage de la grille"
            } else {
                "Contrôle de planéité"
            };
            set_msg(
                ui,
                &format!("{what} en cours : pince sur le cuivre, main près de l'arrêt d'urgence"),
                false,
            );
        }
        Action::SetLeveling { on } => {
            if on && autolevel::valid_map(a).is_none() {
                return Err(match a.map {
                    None => "Aucune carte : palpe d'abord la grille".into(),
                    Some(_) => "Carte faite avec une autre origine X/Y : refais la grille".to_string(),
                });
            }
            a.level_on = on;
        }
        Action::Surfacing => {
            let s = a.settings.surfacing();
            let prog = s.program()?;
            let dir = files::Roots::from_env().gcodes;
            let path = dir.join(s.file_name());
            std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::write(&path, prog.join("\n") + "\n"))
                .map_err(|e| format!("Programme de surfaçage non écrit : {e}"))?;
            a.files_rev += 1;
            load_file(ui, a, path)?;
            refresh_files(ui, a);
            ui.set_page(2);
            set_msg(
                ui,
                &format!(
                    "{} créé et chargé : vérifie la vue 3D, puis zéro X/Y au coin avant gauche et Z0 sur le point le plus haut",
                    s.file_name()
                ),
                false,
            );
        }
        Action::ClearMap => {
            a.map = None;
            a.level_on = false;
            let _ = std::fs::remove_file(autolevel::map_path());
        }
        Action::SetSetting { field, value } => {
            let (lo, hi) = setting_range(field);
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
                SettingField::GridStep => &mut s.grid_step,
                SettingField::GridMargin => &mut s.grid_margin,
                SettingField::SurfX => &mut s.surf_x,
                SettingField::SurfY => &mut s.surf_y,
                SettingField::SurfTool => &mut s.surf_tool,
                SettingField::SurfOverlap => &mut s.surf_overlap,
                SettingField::SurfDepth => &mut s.surf_depth,
                SettingField::SurfPass => &mut s.surf_pass,
                SettingField::SurfFeed => &mut s.surf_feed,
            } = value;
            apply_settings(ui, &a.settings);
            match a.settings.save() {
                Ok(()) => set_msg(ui, "Réglage enregistré", false),
                Err(e) => set_msg(ui, &format!("Réglage non enregistré : {e}"), true),
            }
        }
        Action::SetMacros { macros } => {
            let macros: Vec<(String, Vec<String>)> = macros
                .into_iter()
                .map(|m| {
                    let cmds = m
                        .commands
                        .iter()
                        .map(|c| c.trim().to_string())
                        .filter(|c| !c.is_empty());
                    (m.name.trim().to_string(), cmds.collect())
                })
                .collect();
            settings::save_macros(&macros).map_err(|e| format!("Macros non enregistrées : {e}"))?;
            a.macros = macros;
            show_macros(ui, &a.macros);
        }
    }
    if origin == Origin::Web {
        set_msg(ui, &format!("Depuis le PC : {label}"), false);
    }
    Ok(())
}

fn show_macros(ui: &AppWindow, macros: &[(String, Vec<String>)]) {
    let names: Vec<SharedString> = macros.iter().map(|(n, _)| n.into()).collect();
    ui.set_macros(ModelRc::new(VecModel::from(names)));
}

/// `$110=3000.000` → (110, "3000.000").
/// Libellé des réglages GRBL courants (les autres restent affichés avec leur seul numéro).
fn grbl_setting_label(n: u32) -> &'static str {
    match n {
        0 => "durée d'impulsion pas (µs)",
        1 => "délai avant repos des moteurs (ms)",
        2 => "inversion des impulsions",
        3 => "inversion des sens",
        4 => "inversion de l'activation moteurs",
        5 => "inversion des fins de course",
        6 => "inversion de la sonde",
        10 => "contenu du rapport d'état",
        11 => "déviation de jonction (mm)",
        12 => "tolérance des arcs (mm)",
        13 => "rapport en pouces",
        20 => "limites logicielles",
        21 => "limites matérielles",
        22 => "prise d'origine active",
        23 => "sens de la prise d'origine",
        24 => "vitesse de recherche origine, lente (mm/min)",
        25 => "vitesse de recherche origine (mm/min)",
        26 => "anti-rebond fins de course (ms)",
        27 => "dégagement après origine (mm)",
        30 => "vitesse broche max (tr/min)",
        31 => "vitesse broche min (tr/min)",
        32 => "mode laser",
        100 => "pas par mm X",
        101 => "pas par mm Y",
        102 => "pas par mm Z",
        110 => "vitesse max X (mm/min)",
        111 => "vitesse max Y (mm/min)",
        112 => "vitesse max Z (mm/min)",
        120 => "accélération X (mm/s²)",
        121 => "accélération Y (mm/s²)",
        122 => "accélération Z (mm/s²)",
        130 => "course X (mm)",
        131 => "course Y (mm)",
        132 => "course Z (mm)",
        _ => "",
    }
}

fn settings_rows(map: &std::collections::BTreeMap<u32, String>) -> ModelRc<FileEntry> {
    let rows: Vec<FileEntry> = map
        .iter()
        .map(|(n, v)| FileEntry {
            name: format!("${n} = {v}").into(),
            info: grbl_setting_label(*n).into(),
            badge: "".into(),
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
}

/// Arrêt du système. `deploy/deployer.ps1` autorise cette seule commande sans mot de passe (sudoers).
fn power_off() -> Result<(), String> {
    if cfg!(not(target_os = "linux")) {
        return Err("Extinction possible seulement sur le CB1".into());
    }
    let status = std::process::Command::new("sudo")
        .args(["-n", "/usr/bin/systemctl", "poweroff"])
        .status()
        .map_err(|e| format!("Extinction impossible : {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("Extinction refusée : droit absent sur le CB1 (refaire le déploiement)".into())
    }
}

/// Encadré « Dernier palpage » : texte, et 0 aucun, 1 réussi, 2 échec.
fn probe_summary(probe: Option<&(Instant, Result<f64, String>)>) -> (String, i32) {
    match probe {
        None => ("Aucun palpage depuis le démarrage".into(), 0),
        Some((at, r)) => {
            let ago = fmt_ago(at.elapsed().as_secs());
            match r {
                Ok(z) => (
                    format!("Réussi {ago} : contact à Z machine {z:.3}, Z0 réglé sur le dessus de la pièce"),
                    1,
                ),
                Err(why) => (format!("Échec {ago} : {why}. Le zéro Z n'a pas changé."), 2),
            }
        }
    }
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
        if let Some((n, len)) = grbl::too_long_line(&text) {
            return Err(format!(
                "Ligne {n} du fichier trop longue pour GRBL : {len} caractères utiles, {} au maximum",
                grbl::LINE_MAX
            ));
        }
        if let Some(n) = grbl::forbidden_char_line(&text) {
            return Err(format!(
                "Ligne {n} du fichier : caractère que GRBL prendrait pour une commande temps réel (accent, ! ~ ?) hors commentaire. Fichier abîmé ? Régénère-le en FAO."
            ));
        }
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
    (a.job_summary, a.job_bounds) = job_summary(&a.tp, lines.len());
    a.cut_zone = gcode::cut_bounds(&lines);
    a.prog_wcs = gcode::wcs_used(&lines);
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
        spindle_relay: a.settings.spindle_relay,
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
        macro_commands: a.macros.iter().map(|(_, c)| c.join(" ; ")).collect(),
        rates: a.rates,
        accel: a.accel,
        pins: a.pins.clone(),
        envelope: envelope(a),
        resume_path: a.pending_resume.as_ref().map(|(p, _)| p.clone()),
        resume_line: a.pending_resume.as_ref().map(|(_, l)| *l),
        job_name: ui.get_loaded_name().into(),
        job_info: ui.get_loaded_info().into(),
        job_bounds: a.job_bounds.clone(),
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
        surfacing: surf_values(&a.settings),
        surfacing_info: a.settings.surfacing().summary(),
        level: {
            let p = autolevel::panel(a);
            shared::LevelSnap {
                zone: p.zone,
                map: p.map,
                map_kind: p.kind,
                on: a.level_on,
                run: p.run,
                flat: a.flat_text.clone(),
                badge: autolevel::badge(a),
                step: a.settings.grid_step,
                margin: a.settings.grid_margin,
            }
        },
    };
    if let Ok(mut s) = a.shared.lock() {
        s.update(|n| *n = snap);
    }
}

fn main() -> Result<(), slint::PlatformError> {
    // `cnc-ecran --bench fichier.nc` : mesure le temps de lecture et de rendu du parcours.
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 3 && args[1] == "--bench" {
        let text = match std::fs::read_to_string(&args[2]) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("{} : {e}", args[2]);
                return Ok(());
            }
        };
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
    let (tx, rx) = link::spawn().map_err(|e| slint::PlatformError::Other(format!("thread grbl : {e}")))?;
    let (web_tx, web_rx) = std::sync::mpsc::channel::<web::WebReq>();

    let console = Rc::new(VecModel::<ConsoleLine>::default());
    let hide_ok = Rc::new(std::cell::Cell::new(false));
    let shown = Rc::new(slint::FilterModel::new(console.clone(), {
        let hide_ok = hide_ok.clone();
        move |l: &ConsoleLine| !(hide_ok.get() && l.kind == 0 && l.text == "ok")
    }));
    ui.set_console(ModelRc::from(shown.clone()));
    ui.on_toggle_hide_ok({
        let (weak, hide_ok) = (ui.as_weak(), hide_ok.clone());
        move || {
            hide_ok.set(!hide_ok.get());
            if let Some(ui) = weak.upgrade() {
                ui.set_hide_ok(hide_ok.get());
            }
            shown.reset();
        }
    });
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
        job_bounds: String::new(),
        job_path: None,
        job_first: 0,
        sent_line: 0,
        map: heightmap::Map::load(&autolevel::map_path()),
        level_on: false,
        probe_run: None,
        flat_text: String::new(),
        cut_zone: None,
        prog_wcs: Vec::new(),
        wcs: String::new(),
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
        pins: String::new(),
        history: Vec::new(),
        probe: None,
        grbl_settings: std::collections::BTreeMap::new(),
        homed: [false; 3],
        homing: false,
        limit_alarm: false,
        after_boot: false,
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
        show_macros(&ui, &a.macros);
    }

    // --- Ports ---
    let refresh_ports = {
        let (app, weak) = (app.clone(), ui.as_weak());
        move || {
            let Some(ui) = weak.upgrade() else { return };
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
            act(Action::Macro {
                index: i as usize,
                name: None,
            });
        }
    });

    // --- Pavé de saisie ---
    ui.on_edit({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |target| {
            let Some(ui) = weak.upgrade() else { return };
            let mut a = app.borrow_mut();
            let s = &a.settings;
            let current = match target {
                1 => fmt_num(s.plate),
                2 => fmt_num(s.depth),
                3 => fmt_num(s.feed),
                4 => fmt_num(s.retract),
                5 => fmt_num(s.spindle),
                6 => fmt_num(s.grid_step),
                7 => fmt_num(s.grid_margin),
                50..=56 => fmt_num(surf_values(s)[(target - 50) as usize]),
                30 => (a.resume_hint.unwrap_or(0) + 1).to_string(),
                40 => ui.get_custom_step().to_string(),
                41 => ui.get_z_custom_step().to_string(),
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
            if let Some(ui) = weak.upgrade() {
                ui.set_keypad_value(a.keypad_value.clone().into());
            }
        }
    });
    ui.on_keypad_cancel({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_keypad_open(false);
            }
        }
    });
    ui.on_keypad_ok({
        let (app, weak, act) = (app.clone(), ui.as_weak(), act.clone());
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let (target, text, load) = {
                let a = app.borrow();
                (a.keypad_target, a.keypad_value.trim().to_string(), a.keypad_load)
            };
            if let 40 | 41 = target {
                match free_step(&text) {
                    Ok(v) if target == 40 => {
                        ui.set_custom_step(fmt_num(v).into());
                        ui.set_step_index(-1);
                    }
                    Ok(v) => {
                        ui.set_z_custom_step(fmt_num(v).into());
                        ui.set_z_step_index(-1);
                    }
                    Err(e) => return set_msg(&ui, &e, true),
                }
                return ui.set_keypad_open(false);
            }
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
                    match (target, setting_field(target)) {
                        (_, Some(field)) => Action::SetSetting { field, value },
                        (10..=12, _) => Action::SetWork {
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
            let Some(ui) = weak.upgrade() else { return };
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
            let Some(ui) = weak.upgrade() else { return };
            set_msg(
                &ui,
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
    ui.on_jog({
        let (weak, act) = (ui.as_weak(), act.clone());
        move |dx, dy, dz| {
            let Some(ui) = weak.upgrade() else { return };
            let (step, feed) = jog_params(&ui, dz != 0);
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
            let Some(ui) = weak.upgrade() else { return };
            let (_, feed) = jog_params(&ui, dz != 0);
            act(Action::JogStart {
                dx: dx as i8,
                dy: dy as i8,
                dz: dz as i8,
                feed,
            });
        }
    });
    ui.on_jog_z({
        let (weak, act) = (ui.as_weak(), act.clone());
        move |dz, step| {
            let Some(ui) = weak.upgrade() else { return };
            let (_, feed) = jog_params(&ui, true);
            act(Action::Jog {
                dx: 0,
                dy: 0,
                dz: dz as i8,
                step: f64::from(step),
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
    ui.on_probe_grid({
        let (app, act) = (app.clone(), act.clone());
        move || {
            let load = app.borrow().load_id;
            act(Action::ProbeGrid { load });
        }
    });
    ui.on_check_flatness({
        let (app, act) = (app.clone(), act.clone());
        move || {
            let load = app.borrow().load_id;
            act(Action::CheckFlatness { load });
        }
    });
    ui.on_set_leveling({
        let act = act.clone();
        move |on| {
            act(Action::SetLeveling { on });
        }
    });
    ui.on_make_surfacing({
        let act = act.clone();
        move || {
            act(Action::Surfacing);
        }
    });
    ui.on_clear_map({
        let act = act.clone();
        move || {
            act(Action::ClearMap);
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
        move || {
            if let Some(ui) = weak.upgrade() {
                refresh_files(&ui, &mut app.borrow_mut());
            }
        }
    });

    ui.on_load_file({
        let (app, weak, act) = (app.clone(), ui.as_weak(), act.clone());
        move |i| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_files_root() != 2 {
                let path = app.borrow().files.get(i as usize).cloned();
                if let Some(path) = path {
                    act(Action::LoadFile { path });
                }
                return;
            }
            let Some(record) = app.borrow().history.get(i as usize).cloned() else {
                return;
            };
            // Le chemin vient d'un fichier texte : il doit rester dans les dossiers G-code.
            let Some(path) = files::inside_roots(&files::Roots::from_env(), Path::new(&record.path)) else {
                set_msg(&ui, "Fichier introuvable dans les dossiers G-code", true);
                return;
            };
            if act(Action::LoadFile { path }) && record.result != "terminé" {
                app.borrow_mut().resume_hint = record.line.map(|l| l.saturating_sub(1));
            }
        }
    });
    ui.on_select_file({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |i| {
            let Some(ui) = weak.upgrade() else { return };
            let a = app.borrow();
            let detail = match (ui.get_files_root(), a.files.get(i as usize), a.history.get(i as usize)) {
                (2, _, Some(r)) => {
                    let why = if r.reason.is_empty() {
                        String::new()
                    } else {
                        format!(" : {}", r.reason)
                    };
                    format!("{}{why}", r.path)
                }
                (_, Some(p), _) => file_detail(p, a.rates, a.accel),
                _ => String::new(),
            };
            ui.set_selected_detail(detail.into());
            let path = match ui.get_files_root() {
                2 => a.history.get(i as usize).map(|r| PathBuf::from(&r.path)),
                _ => a.files.get(i as usize).cloned(),
            };
            let img = path.and_then(|p| file_preview(&p, 300, 220));
            ui.set_preview_image(img.map(slint::Image::from_rgb8).unwrap_or_default());
        }
    });
    ui.on_power_off({
        let (app, weak) = (app.clone(), ui.as_weak());
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if app.borrow().job_running {
                set_msg(&ui, "Impossible pendant un usinage", true);
                return;
            }
            match power_off() {
                Ok(()) => set_msg(&ui, "Extinction du CB1… attendez que l'écran s'éteigne", false),
                Err(e) => set_msg(&ui, &e, true),
            }
        }
    });
    ui.on_delete_file({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |i| {
            let Some(ui) = weak.upgrade() else { return };
            let mut a = app.borrow_mut();
            let Some(path) = a.files.get(i as usize).cloned().filter(|_| ui.get_files_root() == 0) else {
                return;
            };
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
            let r = gcodes_relative(&path)
                .ok_or_else(|| "Fichier hors du dossier gcodes".to_string())
                .and_then(|rel| {
                    // Le chargé est protégé : LANCER l'usinerait encore.
                    let busy = a.shared.lock().ok().and_then(|s| s.job_file.clone());
                    files::delete(&files::Roots::from_env(), files::Root::Gcodes, &rel, busy.as_deref())
                });
            match r {
                Ok(()) => {
                    set_msg(&ui, &format!("{name} supprimé"), false);
                    refresh_files(&ui, &mut a);
                }
                Err(e) => set_msg(&ui, &e, true),
            }
        }
    });
    ui.on_show_bounds({
        let (app, weak) = (app.clone(), ui.as_weak());
        move || {
            let a = app.borrow();
            if !a.job_bounds.is_empty()
                && let Some(ui) = weak.upgrade()
            {
                set_msg(&ui, &format!("Bornes du programme : {}", a.job_bounds), false);
            }
        }
    });
    // Sur le CB1, systemd relance l'appli (Restart=always) ; sur le PC, elle se ferme.
    ui.on_restart_app({
        let (app, weak) = (app.clone(), ui.as_weak());
        move || {
            if app.borrow().job_running {
                if let Some(ui) = weak.upgrade() {
                    set_msg(&ui, "Impossible pendant un usinage", true);
                }
                return;
            }
            std::process::exit(0);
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
            let Some(ui) = weak.upgrade() else { return };
            let sf = ui.window().scale_factor();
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
            if let Some(ui) = weak.upgrade() {
                ui.set_path_view(i);
            }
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
            let Some(ui) = weak.upgrade() else { return };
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

            let files_dirty = a
                .shared
                .lock()
                .map(|mut s| std::mem::take(&mut s.files_dirty))
                .unwrap_or(false);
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
                    }
                    Ev::Homing(h) => a.homing = h,
                    Ev::Disconnected(why) => {
                        a.connected = false;
                        a.homed = [false; 3];
                        a.homing = false;
                        a.limit_alarm = false;
                        a.wcs.clear();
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
                        if std::mem::take(&mut a.after_boot) && st.state.starts_with("Alarm") {
                            a.homed = [false; 3];
                        }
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
                        a.pins = st.pins.unwrap_or_default();
                        ui.set_pins(a.pins.clone().into());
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
                    Ev::Welcome => {
                        a.after_boot = true;
                        a.limit_alarm = false;
                    }
                    Ev::Modal(words) => {
                        if let Some(w) = words
                            .iter()
                            .find(|w| ["G54", "G55", "G56", "G57", "G58", "G59"].contains(&w.as_str()))
                        {
                            ui.set_wcs(w.as_str().into());
                            a.wcs = w.clone();
                        }
                        ui.set_spindle_running(words.iter().any(|w| w == "M3" || w == "M4"));
                    }
                    Ev::Setting(n, v) => {
                        let num = v.trim().parse::<f32>().ok();
                        match (n, num) {
                            (23, Some(d)) => {
                                a.homing_dir = d as u32;
                                a.path_dirty = true;
                            }
                            (110..=112 | 120..=122, Some(r)) => {
                                if n < 120 {
                                    a.rates[(n - 110) as usize] = r;
                                } else {
                                    a.accel[(n - 120) as usize] = r;
                                }
                                if !a.tp.is_empty() {
                                    a.est = a.tp.remaining_times(a.rates, a.accel);
                                    ui.set_loaded_info(job_info(&a).into());
                                }
                            }
                            (130..=132, Some(t)) => {
                                a.travel[(n - 130) as usize] = Some(t);
                                a.renderer.invalidate();
                                a.path_dirty = true;
                            }
                            _ => {}
                        }
                        a.grbl_settings.insert(n, v);
                        ui.set_grbl_settings(settings_rows(&a.grbl_settings));
                    }
                    Ev::Probe(p, touched) => {
                        // Palpage de grille : les contacts vont dans la carte, pas dans « Dernier palpage ».
                        if !autolevel::on_probe(&mut a, p, touched) {
                            a.probe = Some((
                                Instant::now(),
                                if touched { Ok(p[2]) } else { Err("aucun contact".into()) },
                            ));
                            if touched {
                                set_msg(&ui, "Palpage réussi : zéro Z réglé sur le dessus de la plaque", false);
                            } else {
                                set_msg(&ui, "Palpage : aucun contact", true);
                            }
                        }
                    }
                    Ev::Console { text, out } => {
                        let kind = if out {
                            1
                        } else if text.starts_with("Erreur") || text.starts_with("Alarme") {
                            2
                        } else {
                            0
                        };
                        if let Ok(mut s) = a.shared.lock() {
                            s.push_console(text.clone(), kind as u8);
                        }
                        a.console.push(ConsoleLine {
                            text: text.into(),
                            kind,
                        });
                        if a.console.row_count() > CONSOLE_MAX {
                            a.console.remove(0);
                        }
                    }
                    Ev::Alarm(n) => {
                        if matches!(n, 1 | 2) {
                            a.limit_alarm = true;
                            // Le reset de l'alarme coupe la broche, et `$G` reste sans réponse jusqu'au RESET.
                            ui.set_spindle_running(false);
                        }
                        // Sauf échec de palpage, une alarme fait perdre la position.
                        if !matches!(n, 4 | 5) {
                            a.homed = [false; 3];
                        }
                        // 4 et 5 : échecs de palpage (sonde déjà en contact, ou rien touché sur la descente).
                        if (n == 4 || n == 5) && a.probe_run.is_none() {
                            let why = if n == 4 {
                                "la sonde touchait déjà au départ".to_string()
                            } else {
                                format!("aucun contact sur {} mm de descente", fmt_num(a.settings.depth))
                            };
                            a.probe = Some((Instant::now(), Err(why)));
                        }
                        set_msg(&ui, &grbl::alarm_text(n), true);
                    }
                    Ev::Error(n) => {
                        if !a.job_running {
                            set_msg(&ui, &grbl::error_text(n), true);
                        }
                    }
                    Ev::JobStarted(_) if a.probe_run.is_some() => {
                        a.job_running = true;
                        a.job_starting = false;
                        ui.set_job_running(true);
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
                        let first = a.job_first;
                        a.exec_seg = a.tp.segs.iter().position(|s| s.line as usize >= first).unwrap_or(0);
                        a.renderer.invalidate();
                        ui.set_locked(true);
                        ui.set_job_running(true);
                        ui.set_page(2);
                        set_msg(&ui, "Usinage en cours", false);
                    }
                    Ev::JobProgress { .. } if a.probe_run.is_some() => {}
                    Ev::JobProgress { acked, total, line } => {
                        a.progress = (acked, total);
                        a.sent_line = line;
                    }
                    Ev::Homed { z_only } => {
                        if z_only {
                            a.homed[2] = true;
                        } else {
                            a.homed = [true; 3];
                        }
                        a.renderer.invalidate();
                        a.path_dirty = true;
                    }
                    Ev::ToolChange { tool, line } => {
                        let t = tool.map(|t| format!("T{t}")).unwrap_or_else(|| "suivant".into());
                        ui.set_job_suspended(true);
                        ui.set_tool_change_text(tool_change_text(tool, line).into());
                        ui.set_page(2);
                        set_msg(&ui, &format!("Changement d'outil : installez l'outil {t}"), false);
                    }
                    Ev::JobResumed => {
                        ui.set_job_suspended(false);
                        set_msg(&ui, "Usinage repris", false);
                    }
                    Ev::JobDone | Ev::JobAborted(_) if a.probe_run.is_some() => {
                        a.job_running = false;
                        ui.set_job_running(false);
                        let end = match ev {
                            Ev::JobAborted(why) => Err(why),
                            _ => Ok(()),
                        };
                        let (text, error) = autolevel::finish(&mut a, end);
                        set_msg(&ui, &text, error);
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
                        let line =
                            a.tp.segs
                                .get(a.exec_seg)
                                .map(|s| s.line as usize)
                                .unwrap_or(a.job_first);
                        a.resume_hint = Some(line);
                        if let Some(p) = a.job_path.clone() {
                            save_resume(&p, line);
                            a.pending_resume = Some((p, line));
                        }
                        ui.set_job_suspended(false);
                        a.job_end = Some(Instant::now());
                        ui.set_job_running(false);
                        set_msg(
                            &ui,
                            &format!("Usinage interrompu : {why} (reprise possible à la ligne {})", line + 1),
                            true,
                        );
                        let result = if a.stop_requested { "arrêté" } else { "interrompu" };
                        record_history(&mut a, result, &why, Some(line + 1));
                    }
                }
            }

            // Où en est la fraise sur le parcours (GRBL accepte les lignes en avance).
            if a.job_running && a.probe_run.is_none() {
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
            if (a.job_running || a.progress.1 > 0) && a.probe_run.is_none() {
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
                } else if !a.job_running && a.job_end.is_some() && !a.tp.is_empty() && a.exec_seg >= a.tp.segs.len() {
                    "terminé".to_string()
                } else if a.job_running && !a.est.is_empty() {
                    // Estimation corrigée par la vitesse réellement observée depuis le début.
                    let start_seg =
                        a.tp.segs
                            .iter()
                            .position(|s| s.line as usize >= a.job_first)
                            .unwrap_or(0);
                    let left = a.est[a.exec_seg.min(a.est.len() - 1)];
                    let done_est = a.est[start_seg] - left;
                    let ratio = if done_est > 5.0 {
                        (elapsed.as_secs_f32() / done_est).clamp(0.5, 3.0)
                    } else {
                        1.0
                    };
                    format!("≈ {}", fmt_duration(Duration::from_secs_f32(left * ratio)))
                } else {
                    "-".to_string()
                };
                ui.set_progress_left(left.into());
            }

            let warn = if a.job_running {
                String::new()
            } else {
                limits_problem(&a)
            };
            if warn != a.job_warning {
                ui.set_job_warning(warn.clone().into());
                a.job_warning = warn;
            }
            if ui.get_page() == 2 {
                render_path(&ui, &mut a);
            }
            if ui.get_page() == 5 {
                let (text, kind) = probe_summary(a.probe.as_ref());
                ui.set_probe_result(text.into());
                ui.set_probe_result_kind(kind);
            }
            let level = autolevel::panel(&a);
            ui.set_level_zone(level.zone.into());
            ui.set_level_map(level.map.into());
            ui.set_level_map_kind(level.kind);
            ui.set_level_run(level.run.into());
            ui.set_level_flat(a.flat_text.clone().into());
            ui.set_level_on(a.level_on);
            ui.set_level_badge(autolevel::badge(&a).into());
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
}
