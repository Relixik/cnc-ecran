//! Page Fichiers : dossiers G-code, clé USB, historique et aperçus.

use std::path::{Path, PathBuf};
use std::time::Duration;

use slint::{ModelRc, VecModel};

use crate::job::toolpath::{self, Renderer, Scene, Toolpath, View};
use crate::job::{files, history};
use crate::machine::grbl;
use crate::settings;
use crate::{AppWindow, FileEntry};

use super::App;
use super::format::{fmt_ago, fmt_duration, human_size, unix_now};
use super::publish::set_msg;

pub(super) fn scan_files(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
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
pub(super) fn refresh_files(ui: &AppWindow, a: &mut App) {
    let dirs = files::gcode_dirs();
    ui.set_usb_available(dirs.len() > 1);
    // Clé retirée : l'onglet revient sur le dossier gcodes qu'affiche la liste (SUPPRIMER n'y est qu'en 0).
    if ui.get_files_root() == 1 && dirs.len() <= 1 {
        ui.set_files_root(0);
    }
    let root = ui.get_files_root();
    let now = unix_now();
    let entries: Vec<FileEntry> = if root == 2 {
        a.history = history::read(&settings::config_dir()).unwrap_or_else(|e| {
            set_msg(ui, &format!("Historique illisible : {e}"), true);
            Vec::new()
        });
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

pub(super) fn history_entry(r: &history::Record, now: u64) -> FileEntry {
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

/// Nombre de lignes et parcours d'un fichier de la liste, lus une fois pour le détail et l'aperçu.
pub(super) fn read_program(p: &Path) -> Option<(usize, Toolpath)> {
    let text = files::read_for_load(p).ok()?;
    let lines: Vec<String> = text.lines().filter_map(grbl::clean_gcode_line).collect();
    Some((lines.len(), toolpath::parse_from(&lines, [0.0; 3])))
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
pub(super) fn gcodes_relative(p: &Path) -> Option<String> {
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
pub(super) fn file_detail(prog: Option<&(usize, Toolpath)>, rates: [f32; 3], accel: [f32; 3]) -> String {
    let Some((lines, tp)) = prog else {
        return "Fichier illisible".into();
    };
    if tp.is_empty() {
        return format!("{lines} lignes, aucun déplacement");
    }
    let d = [0, 1, 2].map(|k| tp.max[k] - tp.min[k]);
    let t = tp.remaining_times(rates, accel).first().copied().unwrap_or(0.0);
    format!(
        "{:.0} × {:.0} × {:.0} mm  ·  {} lignes  ·  durée ≈ {}",
        d[0],
        d[1],
        d[2],
        lines,
        fmt_duration(Duration::from_secs_f32(t))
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
