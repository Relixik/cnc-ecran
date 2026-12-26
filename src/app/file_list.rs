//! Page Fichiers : dossiers G-code, clé USB, historique et aperçus.

use std::path::Path;
use std::time::Duration;

use slint::{ModelRc, VecModel};

use crate::job::program::Program;
use crate::job::toolpath::{self, Kinematics, Renderer, Scene, Toolpath, View};
use crate::job::{files, history};
use crate::settings;
use crate::{AppWindow, FileEntry};

use super::App;
use super::format::{fmt_ago, fmt_duration, fmt_estimate, human_size, unix_now};
use super::publish::set_msg;

/// Dossier affiché par l'onglet Fichiers ou Clé USB.
fn shown_root(root: i32) -> files::Root {
    if root == 1 {
        files::Root::Usb
    } else {
        files::Root::Gcodes
    }
}

/// Liste de l'écran pour l'onglet choisi : 0 dossier gcodes, 1 clé USB (`/media`), 2 historique.
/// Un dossier à la fois, les sous-dossiers d'abord, avec les badges « chargé » et « interrompu ».
pub(super) fn refresh_files(ui: &AppWindow, a: &mut App) {
    let roots = &a.roots;
    ui.set_usb_available(roots.usb.is_some());
    // Clé retirée : l'onglet revient sur le dossier gcodes qu'affiche la liste (SUPPRIMER n'y est qu'en 0).
    if ui.get_files_root() == 1 && roots.usb.is_none() {
        ui.set_files_root(0);
    }
    let root = ui.get_files_root();
    if root != a.files_root || a.files_auto {
        a.files_root = root;
        a.files_auto = true;
        a.files_sub = files::start_folder(roots, shown_root(root));
    }
    let now = unix_now();
    let entries: Vec<FileEntry> = if root == 2 {
        a.history = history::read(&settings::config_dir()).unwrap_or_else(|e| {
            set_msg(ui, &format!("Historique illisible : {e}"), true);
            Vec::new()
        });
        a.history.reverse();
        a.files.clear();
        a.history.iter().map(|r| history_entry(r, now)).collect()
    } else {
        let root = shown_root(root);
        // Dossier supprimé ou renommé depuis le web, clé retirée : retour au dossier d'ouverture de l'onglet.
        let mut found = files::list(roots, root, &a.files_sub).unwrap_or_else(|_| {
            a.files_auto = true;
            a.files_sub = files::start_folder(roots, root);
            files::list(roots, root, &a.files_sub).unwrap_or_default()
        });
        let by_name = ui.get_files_sort() == 1;
        found.sort_by_key(|e| {
            let date = if by_name { 0 } else { e.modified };
            (!e.dir, std::cmp::Reverse(date), e.name.to_lowercase())
        });
        let dir = files::folder(roots, root, &a.files_sub).unwrap_or_default();
        a.files = found.iter().map(|e| dir.join(&e.name)).collect();
        a.files
            .iter()
            .zip(&found)
            .map(|(p, e)| {
                if e.dir {
                    folder_entry(a, e, p)
                } else {
                    file_entry(a, p, now)
                }
            })
            .collect()
    };
    ui.set_files_folder(if root == 2 {
        "".into()
    } else {
        a.files_sub.as_str().into()
    });
    ui.set_files(ModelRc::new(VecModel::from(entries)));
    ui.set_selected_file(-1);
    ui.set_selected_detail("".into());
    ui.set_preview_image(slint::Image::default());
    ui.set_delete_armed(false);
    a.files_rev += 1;
}

fn folder_entry(a: &App, e: &files::Entry, p: &Path) -> FileEntry {
    FileEntry {
        name: e.name.as_str().into(),
        info: "dossier".into(),
        dir: true,
        busy: holds_job(a, p),
        ..Default::default()
    }
}

/// Programme chargé, ou dossier qui le contient : ce que `files::rename` et `files::delete` refusent.
fn holds_job(a: &App, p: &Path) -> bool {
    // `job_path` est déjà canonique (`load_file`).
    a.job_path
        .as_deref()
        .is_some_and(|j| p.canonicalize().is_ok_and(|p| j.starts_with(p)))
}

pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

pub(super) fn file_entry(a: &App, p: &Path, now: u64) -> FileEntry {
    let meta = std::fs::metadata(p).ok();
    let size = meta.as_ref().map(|m| human_size(m.len())).unwrap_or_default();
    let age = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| format!("  ·  modifié {}", fmt_ago(now.saturating_sub(d.as_secs()))))
        .unwrap_or_default();
    let badge = match &a.pending_resume {
        Some((r, line)) if same_file(r, p) => format!("interrompu L{line}"),
        _ if a.job_path.as_deref().is_some_and(|j| same_file(j, p)) => "chargé".into(),
        _ => String::new(),
    };
    FileEntry {
        name: p.file_name().unwrap_or_default().to_string_lossy().to_string().into(),
        info: format!("{size}{age}").into(),
        badge: badge.into(),
        dir: false,
        busy: holds_job(a, p),
    }
}

pub(super) fn history_entry(r: &history::Record, now: u64) -> FileEntry {
    let dur = fmt_duration(Duration::from_secs(r.seconds));
    FileEntry {
        name: r.file.clone().into(),
        info: format!("{}  ·  {dur}  ·  {}", r.result, fmt_ago(now.saturating_sub(r.start))).into(),
        badge: match r.line {
            Some(l) if r.result != "terminé" => format!("ligne {l}").into(),
            _ => "".into(),
        },
        ..Default::default()
    }
}

/// Nombre de lignes (jusqu'à la dernière ligne du programme, comme l'avancement) et parcours d'un fichier de la
/// liste, lus une fois pour le détail et l'aperçu.
pub(super) fn read_program(p: &Path) -> Option<(usize, Toolpath)> {
    let text = files::read_for_load(p).ok()?;
    let prog = Program::clean(&text).ok()?;
    let n = prog.file_lines.last().map_or(0, |&n| n as usize);
    Some((n, toolpath::parse_from(&prog.lines, [0.0; 3])))
}

/// Petit aperçu 3D du parcours d'un fichier de la liste, cadré sur le programme.
pub(super) fn file_preview(tp: &Toolpath, w: u32, h: u32) -> Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>> {
    if tp.is_empty() {
        return None;
    }
    let mut view = View::default();
    view.fit(tp.min, tp.max, w as f32, h as f32);
    let scene = Scene {
        path: tp,
        done: None,
        tool: None,
        envelope: None,
    };
    Some(Renderer::default().render(&scene, &view, w, h))
}

/// Fichier de la liste relatif au dossier gcodes (la clé USB est en lecture seule).
pub(super) fn gcodes_relative(roots: &files::Roots, p: &Path) -> Option<String> {
    let root = roots.gcodes.canonicalize().ok()?;
    let rel = p
        .canonicalize()
        .ok()?
        .strip_prefix(root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    Some(rel)
}

/// Contenu d'un dossier de la liste, dit avant de l'ouvrir ou de le supprimer : tout ce que la suppression efface,
/// y compris ce que la liste masque (dossiers cachés, fichiers qui ne sont pas du G-code).
pub(super) fn folder_detail(p: &Path) -> String {
    let Ok(rd) = std::fs::read_dir(p) else {
        return "Dossier illisible".into();
    };
    let (mut folders, mut programs, mut others) = (0, 0, 0);
    for e in rd.flatten() {
        let (path, hidden) = (e.path(), e.file_name().to_string_lossy().starts_with('.'));
        if path.is_dir() && !hidden {
            folders += 1;
        } else if !path.is_dir() && files::is_gcode(&path) {
            programs += 1;
        } else {
            others += 1;
        }
    }
    let count = |n: i32, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    let parts: Vec<String> = [
        count(folders, "dossier", "dossiers"),
        count(programs, "fichier", "fichiers"),
        count(others, "autre élément", "autres éléments"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        "Dossier vide".into()
    } else {
        format!("Dossier : {}", parts.join(", "))
    }
}

/// Dimensions et durée estimée d'un fichier de la liste (lu à la sélection seulement).
pub(super) fn file_detail(prog: Option<&(usize, Toolpath)>, kin: &Kinematics) -> String {
    let Some((lines, tp)) = prog else {
        return "Fichier illisible".into();
    };
    if tp.is_empty() {
        return format!("{lines} lignes, aucun déplacement");
    }
    let d = [0, 1, 2].map(|k| tp.max[k] - tp.min[k]);
    let t = tp.remaining_times(kin).first().copied().unwrap_or(0.0);
    format!(
        "{:.0} × {:.0} × {:.0} mm  ·  {} lignes  ·  durée ≈ {}",
        d[0],
        d[1],
        d[2],
        lines,
        fmt_estimate(t)
    )
}

pub(super) fn record_history(a: &mut App, result: &str, reason: &str, line: Option<usize>) {
    let r = history::Record {
        start: a.job_started_at,
        file: a.job.as_ref().map(|(n, _)| n.clone()).unwrap_or_default(),
        path: a.job_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
        seconds: a.job_start.map(|s| s.elapsed().as_secs()).unwrap_or(0),
        result: result.into(),
        reason: reason.into(),
        line,
        hash: Some(a.job_hash),
    };
    if let Err(e) = history::append(&settings::config_dir(), &r) {
        eprintln!("historique : {e}");
    }
    a.history_rev += 1;
}
