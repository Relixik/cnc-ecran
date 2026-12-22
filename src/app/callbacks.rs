//! Rappels de l'écran, une fonction par page ou zone.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::actions::{self, Action};
use crate::job::files;
use crate::job::toolpath;
use crate::machine::link::{self, SIM_PORT, rt};
use crate::settings::fmt_num;
use crate::{AppWindow, ConsoleLine};

use super::file_list::{file_detail, file_preview, folder_detail, gcodes_relative, read_program, refresh_files};
use super::perform::{free_step, gate, jog_params, power_off, screen_act, screen_command};
use super::publish::set_msg;
use super::settings_view::{NEW_FOLDER, RENAME, edit_title, setting_field, surf_values};
use super::{App, AppRef};

/// Modèle de la console de l'écran, avec le filtre « masquer ok ».
pub fn console(ui: &AppWindow) -> Rc<VecModel<ConsoleLine>> {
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
    console
}

/// Chaque bouton de l'écran passe par `perform` (mêmes garde-fous que le web).
fn actor(ui: &AppWindow, app: &AppRef) -> impl Fn(Action) -> bool + Clone + 'static {
    let (app, weak) = (app.clone(), ui.as_weak());
    move |action: Action| -> bool { weak.upgrade().is_some_and(|ui| screen_act(&ui, &app, action)) }
}

/// Branche tous les rappels de l'écran ; renvoie le rafraîchissement des ports, utilisé aussi par la connexion
/// automatique.
pub fn wire(ui: &AppWindow, app: &AppRef) -> impl Fn() + Clone + 'static {
    let refresh_ports = ports(ui, app);
    commands(ui, app);
    keypad(ui, app);
    jog(ui, app);
    probing(ui, app);
    file_pages(ui, app);
    path_view(ui, app);
    refresh_ports
}

fn ports(ui: &AppWindow, app: &AppRef) -> impl Fn() + Clone + 'static {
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
    let act = actor(ui, app);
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
    refresh_ports
}

fn commands(ui: &AppWindow, app: &AppRef) {
    let act = actor(ui, app);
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
    // STOP arrête, écran verrouillé ou non : PAUSE est le bouton de la pause.
    ui.on_stop({
        let act = act.clone();
        move || {
            act(Action::Stop);
        }
    });
    ui.on_locked_touch({
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            set_msg(
                &ui,
                "Écran verrouillé : maintiens Libérer l'écran (en haut). Pause et STOP restent actifs.",
                false,
            )
        }
    });
    ui.on_clear_console({
        let app = app.clone();
        move || app.borrow().console.set_vec(Vec::new())
    });
}

fn keypad(ui: &AppWindow, app: &AppRef) {
    let act = actor(ui, app);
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
                RENAME => {
                    let i = ui.get_selected_file() as usize;
                    a.files_target = a.files.get(i).cloned();
                    a.files_target.as_deref().map(editable_name).unwrap_or_default()
                }
                _ => String::new(),
            };
            a.keypad_target = target;
            a.keypad_load = a.load_id;
            a.keypad_value = current.clone();
            // Un nom se corrige : la première touche ne l'efface pas.
            a.keypad_fresh = target != RENAME;
            a.keypad_armed = false;
            ui.set_keypad_title(edit_title(target).into());
            ui.set_keypad_value(current.into());
            ui.set_keypad_alpha(target == 20);
            ui.set_keypad_integer(target == 30);
            ui.set_keypad_text(is_name(target));
            ui.set_keypad_shift(false);
            ui.set_keypad_open(true);
        }
    });
    ui.on_keypad_key({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |k| {
            let mut a = app.borrow_mut();
            let fresh = std::mem::replace(&mut a.keypad_fresh, false);
            if fresh && !matches!(k.as_str(), "⌫" | "⌧") {
                a.keypad_value.clear();
            }
            match k.as_str() {
                "⌫" => {
                    a.keypad_value.pop();
                }
                "⌧" => a.keypad_value.clear(),
                "␣" => a.keypad_value.push(' '),
                k => {
                    let max = match a.keypad_target {
                        20 => 70,
                        t if is_name(t) => 60,
                        _ => 12,
                    };
                    if a.keypad_value.len() < max {
                        a.keypad_value.push_str(k);
                    }
                }
            }
            if let Some(ui) = weak.upgrade() {
                if std::mem::replace(&mut a.keypad_armed, false) {
                    ui.set_keypad_title(edit_title(a.keypad_target).into());
                }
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
            if is_name(target) {
                let mut a = app.borrow_mut();
                let r = if target == RENAME {
                    rename_target(&a, &text).map(|()| format!("Renommé en {text}"))
                } else {
                    files::mkdir(&a.roots, &a.files_sub, &text)
                        .map(|()| format!("Dossier {text} créé"))
                };
                if files_done(&ui, &mut a, r) {
                    ui.set_keypad_open(false);
                }
                return;
            }
            // La défonceuse a son propre interrupteur : sans ce second appui, la fraise plongerait à l'arrêt.
            if target == 30 && !std::mem::replace(&mut app.borrow_mut().keypad_armed, true) {
                return ui.set_keypad_title(
                    format!(
                        "Ligne {text} : la défonceuse tourne ? Rallume-la à son interrupteur, puis appuie encore sur OK."
                    )
                    .into(),
                );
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
}

fn jog(ui: &AppWindow, app: &AppRef) {
    let act = actor(ui, app);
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
            // L'écran n'arme pas l'homme mort du web.
            act(Action::JogStart {
                dx: dx as i8,
                dy: dy as i8,
                dz: dz as i8,
                feed,
                hold: 0,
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
    ui.on_jog_stop({
        let act = act.clone();
        move || {
            act(Action::JogStop);
        }
    });
}

fn probing(ui: &AppWindow, app: &AppRef) {
    let act = actor(ui, app);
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
}

fn is_name(target: i32) -> bool {
    matches!(target, NEW_FOLDER | RENAME)
}

/// Nom d'un fichier sans son extension, remise par `rename_target` ; nom entier d'un dossier.
fn editable_name(p: &Path) -> String {
    let name = if p.is_dir() { p.file_name() } else { p.file_stem() };
    name.unwrap_or_default().to_string_lossy().into_owned()
}

/// Déplace ou renomme le fichier ou dossier retenu (`files_target`) vers le chemin que `to` tire de l'ancien.
fn rename_to(a: &App, to: impl Fn(&Path, &str) -> String) -> Result<(), String> {
    let src = a.files_target.as_deref().ok_or("Choisis d'abord un fichier")?;
    let from = gcodes_relative(&a.roots, src).ok_or("Fichier hors du dossier gcodes")?;
    let busy = a.shared.lock().ok().and_then(|s| s.job_file.clone());
    files::rename(&a.roots, &from, &to(src, &from), busy.as_deref())
}

fn rename_target(a: &App, name: &str) -> Result<(), String> {
    // Vide, `with_extension` donnerait « .nc », refusé par un message obscur.
    if name.is_empty() {
        return Err("Donne un nom".into());
    }
    rename_to(a, |src, from| {
        files::join(files::split(from).0, &with_extension(name, src))
    })
}

/// Nom tapé, suivi de l'extension de `src` sauf si une extension G-code est tapée ; un dossier n'en a pas.
/// Le nom proposé inchangé (`piece.nc` pour `piece.nc.gcode`) reprend toujours son extension.
pub(super) fn with_extension(name: &str, src: &Path) -> String {
    let proposed = src.file_stem().is_some_and(|s| s == name);
    match src.extension() {
        Some(e) if !src.is_dir() && (proposed || !files::is_gcode(Path::new(name))) => {
            format!("{name}.{}", e.to_string_lossy())
        }
        _ => name.to_string(),
    }
}

/// Résultat d'une opération sur les fichiers : message, et liste relue si elle a réussi.
fn files_done(ui: &AppWindow, a: &mut App, r: Result<String, String>) -> bool {
    match r {
        Ok(text) => {
            set_msg(ui, &text, false);
            refresh_files(ui, a);
            true
        }
        Err(e) => {
            set_msg(ui, &e, true);
            false
        }
    }
}

fn file_pages(ui: &AppWindow, app: &AppRef) {
    let act = actor(ui, app);
    refresh_files(ui, &mut app.borrow_mut());
    ui.on_refresh_files({
        let (app, weak) = (app.clone(), ui.as_weak());
        move || {
            if let Some(ui) = weak.upgrade() {
                refresh_files(&ui, &mut app.borrow_mut());
            }
        }
    });

    ui.on_folder_up({
        let (app, weak) = (app.clone(), ui.as_weak());
        move || {
            if let Some(ui) = weak.upgrade() {
                let mut a = app.borrow_mut();
                a.files_sub = files::split(&a.files_sub).0.to_string();
                a.files_auto = false;
                refresh_files(&ui, &mut a);
            }
        }
    });
    // Destinations d'un déplacement : tous les dossiers, sauf celui où il est et, pour un dossier, lui-même et son contenu.
    ui.on_choose_move({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |i| {
            let Some(ui) = weak.upgrade() else { return };
            let mut a = app.borrow_mut();
            let Some(path) = a.files.get(i as usize).cloned() else {
                return;
            };
            let Some(from) = gcodes_relative(&a.roots, &path) else {
                return;
            };
            let inside = format!("{from}/");
            let names: Vec<SharedString> = std::iter::once(String::new())
                .chain(files::folders(&a.roots))
                .filter(|d| d != files::split(&from).0 && *d != from && !d.starts_with(&inside))
                .map(Into::into)
                .collect();
            a.files_target = Some(path);
            ui.set_move_folders(ModelRc::new(VecModel::from(names)));
            ui.set_move_open(true);
        }
    });
    ui.on_move_to({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |folder| {
            let Some(ui) = weak.upgrade() else { return };
            let mut a = app.borrow_mut();
            let r = rename_to(&a, |_, from| {
                files::join(&folder, from.rsplit('/').next().unwrap_or(from))
            });
            let place = if folder.is_empty() { "gcodes" } else { folder.as_str() };
            files_done(&ui, &mut a, r.map(|()| format!("Déplacé dans {place}")));
        }
    });

    // Page Usinage seulement si le chargement réussit : refusé, l'ancien programme reste chargé.
    ui.on_load_file({
        let (app, weak, act) = (app.clone(), ui.as_weak(), act.clone());
        move |i| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_files_root() != 2 {
                let path = app.borrow().files.get(i as usize).cloned();
                if let Some(dir) = path.as_deref().filter(|p| p.is_dir()) {
                    let mut a = app.borrow_mut();
                    let name = dir.file_name().unwrap_or_default().to_string_lossy();
                    a.files_sub = files::join(&a.files_sub, &name);
                    a.files_auto = false;
                    return refresh_files(&ui, &mut a);
                }
                if let Some(path) = path
                    && act(Action::LoadFile { path })
                {
                    ui.set_page(2);
                }
                return;
            }
            let Some(record) = app.borrow().history.get(i as usize).cloned() else {
                return;
            };
            // Le chemin vient d'un fichier texte : il doit rester dans les dossiers G-code.
            let Some(path) = files::inside_roots(&app.borrow().roots, Path::new(&record.path)) else {
                set_msg(&ui, "Fichier introuvable dans les dossiers G-code", true);
                return;
            };
            // Ligne de l'historique seulement dans le même contenu ; sinon, celle que `load_file` a contrôlée.
            if act(Action::LoadFile { path }) {
                {
                    let mut a = app.borrow_mut();
                    if let Some(l) = record.resume_line(a.job_hash) {
                        a.resume_hint = Some(l.saturating_sub(1));
                    }
                }
                ui.set_page(2);
            }
        }
    });
    ui.on_select_file({
        let (app, weak) = (app.clone(), ui.as_weak());
        move |i| {
            let Some(ui) = weak.upgrade() else { return };
            let a = app.borrow();
            // Lire et analyser le fichier bloque ce thread, qui traite le STOP et l'homme mort du jog web.
            let g = gate(&ui, &a);
            if g.job_running || actions::moving(&g) {
                ui.set_selected_detail("Aperçu indisponible pendant un mouvement".into());
                ui.set_preview_image(slint::Image::default());
                return;
            }
            let history = ui.get_files_root() == 2;
            let path = match history {
                true => a.history.get(i as usize).map(|r| PathBuf::from(&r.path)),
                false => a.files.get(i as usize).cloned(),
            };
            if let Some(dir) = path.as_deref().filter(|p| !history && p.is_dir()) {
                ui.set_selected_detail(folder_detail(dir).into());
                ui.set_preview_image(slint::Image::default());
                return;
            }
            let prog = path.as_deref().and_then(read_program);
            let detail = match (history, a.history.get(i as usize)) {
                (true, Some(r)) => {
                    let why = if r.reason.is_empty() {
                        String::new()
                    } else {
                        format!(" : {}", r.reason)
                    };
                    format!("{}{why}", r.path)
                }
                (false, _) if path.is_some() => file_detail(prog.as_ref(), &a.kin),
                _ => String::new(),
            };
            ui.set_selected_detail(detail.into());
            let img = prog.as_ref().and_then(|(_, tp)| file_preview(tp, 300, 220));
            ui.set_preview_image(img.map(slint::Image::from_rgb8).unwrap_or_default());
        }
    });
    ui.on_power_off({
        let (app, weak) = (app.clone(), ui.as_weak());
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if let Some(e) = closing_refusal(&ui, &app.borrow()) {
                set_msg(&ui, e, true);
                return;
            }
            match power_off() {
                Ok(()) => set_msg(&ui, "Extinction du CB1… attends que l'écran s'éteigne", false),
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
            let r = gcodes_relative(&a.roots, &path)
                .ok_or_else(|| "Fichier hors du dossier gcodes".to_string())
                .and_then(|rel| {
                    // Le chargé est protégé : LANCER l'usinerait encore.
                    let busy = a.shared.lock().ok().and_then(|s| s.job_file.clone());
                    files::delete(&a.roots, files::Root::Gcodes, &rel, busy.as_deref())
                });
            files_done(&ui, &mut a, r.map(|()| format!("{name} supprimé")));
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
            let Some(ui) = weak.upgrade() else { return };
            if let Some(e) = closing_refusal(&ui, &app.borrow()) {
                set_msg(&ui, e, true);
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
}

/// Why the app must not close the serial port now (restart, power-off).
pub(super) fn closing_refusal(ui: &AppWindow, a: &super::App) -> Option<&'static str> {
    let g = gate(ui, a);
    if g.job_running {
        Some("Impossible pendant un usinage")
    } else if actions::moving(&g) {
        Some(actions::DISCONNECT_WHILE_MOVING)
    } else if g.connected && g.spindle_on {
        Some(actions::SPINDLE_BEFORE_CLOSING)
    } else {
        None
    }
}

fn path_view(ui: &AppWindow, app: &AppRef) {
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
}
