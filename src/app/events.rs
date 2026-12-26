//! Boucle d'événements GRBL sur le thread de l'interface : événements de la liaison, demandes du web, avancement
//! de l'usinage, connexion automatique.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};

use super::autolevel;
use crate::actions::{Action, Origin};
use crate::job::gcode;
use crate::job::program::{file_line, index_at};
use crate::machine::grbl::{self, Kind};
use crate::machine::link::{self, Cmd, Ev, SIM_PORT};
use crate::settings::fmt_num;
use crate::web::WebReq;
use crate::{AppWindow, AxisInfo, ConsoleLine};

use super::file_list::{record_history, refresh_files};
use super::format::{fmt_duration, fmt_estimate, group_thousands, percent, unix_now};
use super::job::{clear_resume, grbl_modes, job_info, save_resume, soft_limits_text, tool_change_text, travel_warning};
use super::path_view::render_path;
use super::perform::{cancel_jog, jog_queued, jog_report, manual_queued, perform};
use super::publish::{connected_msg, probe_summary, publish, set_msg};
use super::settings_view::settings_rows;
use super::{App, AppRef};

const CONSOLE_MAX: usize = 300;

/// Lance le minuteur qui vide les canaux GRBL et web sur le thread de l'interface. Garder le minuteur renvoyé.
pub fn start(
    ui: &AppWindow,
    app: &AppRef,
    rx: Receiver<Ev>,
    web_rx: Receiver<WebReq>,
    refresh_ports: impl Fn() + 'static,
) -> Timer {
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(30), {
        let (app, weak) = (app.clone(), ui.as_weak());
        move || {
            let Some(ui) = weak.upgrade() else { return };
            tick(&ui, &app, &rx, &web_rx, &refresh_ports);
        }
    });
    timer
}

/// Demande du navigateur. Arrivée après son délai, le navigateur a déjà lu « L'écran ne répond pas » : seuls les
/// arrêts partent encore, sinon trois appuis sur Z− « en échec » feraient trois descentes une fois l'écran libre.
pub(super) fn web_request(ui: &AppWindow, a: &mut App, r: WebReq) {
    let stops = matches!(
        r.action,
        Action::Stop | Action::JogStop | Action::Pause | Action::SpindleOff
    );
    let res = if Instant::now() > r.deadline && !stops {
        Err("Demande arrivée trop tard, l'écran était occupé : rien n'a été fait".into())
    } else {
        perform(ui, a, r.action, Origin::Web).map(|()| a.load_id)
    };
    let _ = r.reply.send(res);
}

fn tick(ui: &AppWindow, app: &AppRef, rx: &Receiver<Ev>, web_rx: &Receiver<WebReq>, refresh_ports: &dyn Fn()) {
    let mut a = app.borrow_mut();
    let files_dirty = a
        .shared
        .lock()
        .map(|mut s| std::mem::take(&mut s.files_dirty))
        .unwrap_or(false);
    if files_dirty {
        refresh_files(ui, &mut a);
    }
    // Demandes du navigateur : mêmes garde-fous que l'écran.
    while let Ok(r) = web_rx.try_recv() {
        web_request(ui, &mut a, r);
    }

    if a.jog_guard.expired(Instant::now()) {
        cancel_jog(&mut a, Instant::now());
        set_msg(ui, "Déplacement arrêté : le navigateur ne répond plus", true);
    }

    while let Ok(ev) = rx.try_recv() {
        on_event(ui, &mut a, ev);
    }
    track_job(ui, &mut a);
    refresh_panels(ui, &mut a);

    // Machine branchée après le démarrage : connexion à l'unique port USB détecté.
    let due = !a.connected && a.auto_connect && a.last_scan.elapsed() > Duration::from_secs(3);
    if due {
        a.last_scan = Instant::now();
    }
    drop(a);
    if due {
        auto_connect(ui, app, refresh_ports);
    }
}

/// Premier rapport après un message d'accueil : la position est-elle perdue ? Un reset au repos la garde ; une carte
/// qui redémarre vraiment repart de 0 machine, en Alarm si elle a le verrou d'origine, en Idle sinon.
pub(super) fn lost_at_boot(state: &str, before: [f32; 3], now: [f32; 3]) -> bool {
    state.starts_with("Alarm") || (now == [0.0; 3] && before != [0.0; 3])
}

/// GRBL vient de redémarrer : un reset remet G21, G90 et G54, et efface G92 et l'offset d'outil. Le décalage (WCO)
/// connu n'est plus sûr avant le premier rapport, qui donne le nouveau.
pub(super) fn after_welcome(a: &mut App) {
    a.after_boot = true;
    a.limit_alarm = false;
    (a.grbl_inches, a.grbl_relative) = (false, false);
    a.has_wco = false;
    remember_lost_wcs(a);
    autolevel::on_reset(a);
}

/// Réglage `$n` passé de `before` à `after` : côté d'origine ($23), sens d'un axe ($3), pas par mm ($100 à $102) ou
/// course ($130 à $132 : GRBL standard, origine côté négatif, place le contact à -course). La position machine reste
/// celle de l'ancienne prise d'origine : il faut la refaire.
pub(super) fn drops_origin(n: u32, before: Option<&str>, after: &str) -> bool {
    let num = |v: &str| v.trim().parse::<f64>().ok();
    matches!(n, 3 | 23 | 100..=102 | 130..=132) && before.is_some_and(|b| num(b) != num(after))
}

/// Fin d'un PALPER Z sans `[PRB]` : un reset (STOP) sort GRBL du palpage sans rien rapporter, et une ligne refusée,
/// une alarme ou une déconnexion empêchent le G10. Le prochain `[PRB]` ne vient alors pas du bouton.
pub(super) fn ends_probe(ev: &Ev) -> bool {
    matches!(
        ev,
        Ev::Welcome | Ev::Disconnected(_) | Ev::LineRefused(_) | Ev::Error(_) | Ev::Alarm(_)
    )
}

pub(super) fn on_event(ui: &AppWindow, a: &mut App, ev: Ev) {
    // Après le traitement : ALARM:4/5 lit encore la descente du bouton.
    let ends = ends_probe(&ev);
    on_event_inner(ui, a, ev);
    if ends {
        a.probe_zero = None;
    }
}

fn on_event_inner(ui: &AppWindow, a: &mut App, ev: Ev) {
    match ev {
        Ev::Connected(p) => {
            a.connected = true;
            ui.set_connected(true);
            ui.set_port_name(p.clone().into());
            let (text, error) = connected_msg(a.pending_resume.as_ref(), a.job.is_some(), a.web_error.as_deref(), &p);
            set_msg(ui, &text, error);
        }
        Ev::Homing(h) => a.homing = h,
        Ev::JogQueued(q) => jog_queued(a, q, Instant::now()),
        Ev::ManualQueued(q) => manual_queued(a, q, Instant::now()),
        Ev::Options(o) => {
            a.build_opts = Some(o);
            ui.set_home_z(a.build_opt('H'));
            a.renderer.invalidate();
            a.path_dirty = true;
        }
        Ev::Disconnected(why) => {
            a.connected = false;
            a.homed = [false; 3];
            a.homing = false;
            a.limit_alarm = false;
            a.build_opts = None;
            ui.set_home_z(false);
            ui.set_soft_limits_warning("".into());
            remember_lost_wcs(a);
            a.wcs.clear();
            a.job_starting = false;
            // Un palpage encore attendu ici n'est jamais parti : la liaison l'a jeté, port fermé.
            a.probe_run = None;
            a.jog_guard.stop();
            a.jog_in_link = false;
            a.manual_in_link = false;
            a.jog_cancel = None;
            a.wpos = None;
            a.has_wco = false;
            a.path_dirty = true;
            a.state.clear();
            ui.set_connected(false);
            ui.set_state_kind(Kind::Disconnected as i32);
            ui.set_state_text("Déconnecté".into());
            match why {
                Some(e) => set_msg(ui, &e, true),
                None => set_msg(ui, "Déconnecté", false),
            }
        }
        Ev::Status(st) => {
            let boot = std::mem::take(&mut a.after_boot);
            if let Some(w) = st.wco {
                a.wco = w;
                a.has_wco = true;
                if let Some(msg) = autolevel::on_wco(a, w.z) {
                    set_msg(ui, &msg, true);
                }
            }
            let (m, w) = match (st.mpos, st.wpos) {
                (Some(m), _) => (m, m.sub(a.wco)),
                (None, Some(w)) => (w.add(a.wco), w),
                _ => return,
            };
            let axes: Vec<AxisInfo> = [("X", m.x, w.x), ("Y", m.y, w.y), ("Z", m.z, w.z)]
                .into_iter()
                .map(|(n, mv, wv)| AxisInfo {
                    name: n.into(),
                    work: format!("{wv:.3}").into(),
                    machine: format!("{mv:.3}").into(),
                })
                .collect();
            // Lignes mises à jour sur place : un modèle neuf recréerait les boutons « 0 », et un appui à cheval sur
            // un rapport perdrait son clic.
            let model = ui.get_axes();
            if model.row_count() == axes.len() {
                for (i, ax) in axes.into_iter().enumerate() {
                    model.set_row_data(i, ax);
                }
            } else {
                ui.set_axes(ModelRc::new(VecModel::from(axes)));
            }
            let mpos = [m.x as f32, m.y as f32, m.z as f32];
            if boot && lost_at_boot(&st.state, a.mpos, mpos) {
                a.homed = [false; 3];
            }
            a.wpos = Some([w.x as f32, w.y as f32, w.z as f32]);
            a.mpos = mpos;
            ui.set_state_kind(grbl::state_kind(&st.state) as i32);
            ui.set_state_text(grbl::state_label(&st.state).into());
            ui.set_feed_text(group_thousands(&format!("{:.0}", st.feed.unwrap_or(0.0))).into());
            ui.set_spindle_text(format!("{:.0}", st.spindle.unwrap_or(0.0)).into());
            ui.set_probe_contact(st.pins.as_deref().is_some_and(|p| p.contains('P')));
            a.pins = st.pins.unwrap_or_default();
            ui.set_check_mode(st.state == "Check");
            if let Some((f, r, s)) = st.ov {
                ui.set_ov_rapid(percent(r).into());
                ui.set_ov_feed(percent(f).into());
                ui.set_ov_spindle(percent(s).into());
            }
            if a.state.starts_with("Alarm") && !st.state.starts_with("Alarm") {
                set_msg(ui, "Alarme levée", false);
            }
            jog_report(a, &st.state, Instant::now());
            a.state = st.state;
        }
        Ev::Welcome => after_welcome(a),
        Ev::Modal(words) => {
            grbl_modes(a, &words);
            if let Some(w) = words.iter().find(|w| gcode::WCS.contains(&w.as_str())) {
                if *w == a.wcs_lost {
                    a.wcs_lost.clear();
                }
                ui.set_wcs(w.as_str().into());
                a.wcs = w.clone();
            }
            ui.set_spindle_running(words.iter().any(|w| w == "M3" || w == "M4"));
        }
        Ev::Setting(n, v) => {
            if a.homed != [false; 3] && drops_origin(n, a.grbl_settings.get(&n).map(String::as_str), &v) {
                a.homed = [false; 3];
                set_msg(ui, &format!("${n} changé : refais la prise d'origine"), true);
            }
            let num = grbl::setting_number(&v).map(|x| x as f32);
            match (n, num) {
                (23, Some(d)) => {
                    a.homing_dir = d as u32;
                    a.path_dirty = true;
                }
                (11 | 12 | 110..=112 | 120..=122, Some(r)) => {
                    let mut kin = a.kin;
                    match n {
                        11 => kin.junction = r,
                        12 => kin.arc = r,
                        110..=112 => kin.rates[(n - 110) as usize] = r,
                        _ => kin.accel[(n - 120) as usize] = r,
                    }
                    if kin != a.kin {
                        a.kin = kin;
                        ui.set_surf_summary(a.settings.surfacing().summary(&kin).into());
                        if !a.tp.is_empty() {
                            a.est = a.tp.remaining_times(&kin);
                            ui.set_loaded_info(job_info(a).into());
                        }
                    }
                }
                // Illisible : la course redevient inconnue, l'ancienne ne vaut plus.
                (130..=132, t) => {
                    a.travel[(n - 130) as usize] = t;
                    a.renderer.invalidate();
                    a.path_dirty = true;
                }
                _ => {}
            }
            a.grbl_settings.insert(n, v);
            ui.set_grbl_settings(settings_rows(&a.grbl_settings));
            ui.set_soft_limits_warning(soft_limits_text(&a.grbl_settings).into());
        }
        Ev::Probe(p, touched) => {
            if let Some((text, err)) = probe_result(a, p, touched) {
                set_msg(ui, &text, err);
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
                let why = probe_alarm(a, n);
                a.probe = Some((Instant::now(), Err(why)));
            }
            set_msg(ui, &grbl::alarm_text(n), true);
        }
        Ev::Error(n) => {
            if !a.job_running {
                set_msg(ui, &grbl::error_text(n), true);
            }
        }
        Ev::JobStarted(_) if a.probe_run.is_some() => {
            autolevel::on_start(a);
            a.start_notice = None;
            a.level_tp = None;
            a.job_running = true;
            a.job_starting = false;
            ui.set_job_running(true);
        }
        Ev::JobStarted(total) => {
            a.job_running = true;
            // Relu maintenant : à la fin, un arrêt aura déjà réinitialisé GRBL.
            a.job_test = ui.get_check_mode();
            a.job_starting = false;
            a.stop_requested = false;
            a.tool_change_line = None;
            a.tool_change_z = None;
            a.job_started_at = unix_now();
            a.job_id += 1;
            a.job_start = Some(Instant::now());
            a.job_end = None;
            a.job_held = Duration::ZERO;
            a.held_since = None;
            a.progress = (0, total);
            // `perform` a déjà parcouru le programme depuis la position de départ ; avec l'autonivelage, la fraise suit
            // le parcours corrigé.
            if let Some(tp) = a.level_tp.take() {
                a.tp = tp;
                a.est = a.tp.remaining_times(&a.kin);
            }
            // Reprise : tout ce qui précède la ligne de départ est déjà usiné.
            let first = a.job_first;
            a.exec_seg = a.tp.segs.iter().position(|s| s.line as usize >= first).unwrap_or(0);
            a.start_seg = a.exec_seg;
            a.renderer.invalidate();
            ui.set_locked(true);
            ui.set_job_running(true);
            ui.set_page(2);
            let (msg, error) = a
                .start_notice
                .take()
                .unwrap_or_else(|| ("Usinage en cours".into(), false));
            set_msg(ui, &msg, error);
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
            // Un arrêt pendant le changement reprend au M6, pas à la dernière coupe vue. `line` : ligne du fichier.
            let at = index_at(&a.file_lines, line).unwrap_or(0);
            a.tool_change_line = Some(at);
            a.tool_change_z = Some(a.mpos[2]);
            if let Some(p) = a.job_path.clone() {
                save_resume(&p, line, a.job_hash);
            }
            a.last_resume_save = (Instant::now(), at);
            ui.set_job_suspended(true);
            ui.set_tool_change_text(tool_change_text(tool, line).into());
            ui.set_page(2);
            set_msg(ui, &format!("Changement d'outil : installe l'outil {t}"), false);
        }
        Ev::JobResumed => {
            a.tool_change_line = None;
            a.tool_change_z = None;
            ui.set_job_suspended(false);
            // Déverrouillé pour la bannière du M6 : la suite du programme est protégée comme son début.
            ui.set_locked(true);
            set_msg(ui, "Usinage repris", false);
        }
        Ev::LineRefused(why) | Ev::Notice(why) => set_msg(ui, &why, true),
        // Rien n'a été envoyé : ni le zéro Z ni la carte n'ont bougé.
        Ev::JobRefused(why) => {
            a.job_starting = false;
            a.probe_run = None;
            set_msg(ui, &why, true);
        }
        Ev::JobDone | Ev::JobAborted(_) if a.probe_run.is_some() => {
            a.job_running = false;
            ui.set_locked(false);
            ui.set_job_running(false);
            let end = match ev {
                Ev::JobAborted(why) => Err(why),
                _ => Ok(()),
            };
            let (text, error) = autolevel::finish(a, end);
            set_msg(ui, &text, error);
        }
        Ev::JobDone => {
            a.job_running = false;
            a.exec_seg = a.tp.segs.len();
            ui.set_locked(false);
            ui.set_job_suspended(false);
            a.job_end = Some(Instant::now());
            ui.set_job_running(false);
            let t = a.job_start.map(|s| fmt_duration(s.elapsed())).unwrap_or_default();
            if a.job_test {
                set_msg(ui, &format!("Test terminé en {t} : aucune erreur"), false);
                return;
            }
            a.resume_hint = None;
            a.pending_resume = None;
            clear_resume();
            set_msg(ui, &format!("Usinage terminé en {t}"), false);
            record_history(a, "terminé", "", None);
        }
        Ev::JobAborted(why) => {
            a.job_running = false;
            ui.set_locked(false);
            let line = file_line(&a.file_lines, resume_line(a));
            a.tool_change_line = None;
            a.tool_change_z = None;
            ui.set_job_suspended(false);
            a.job_end = Some(Instant::now());
            ui.set_job_running(false);
            if a.job_test {
                set_msg(ui, &format!("Test interrompu à la ligne {line} : {why}"), true);
                return;
            }
            a.resume_hint = Some(line);
            if let Some(p) = a.job_path.clone() {
                save_resume(&p, line, a.job_hash);
                a.pending_resume = Some((p, line));
                a.resume_hash = Some(a.job_hash);
            }
            set_msg(
                ui,
                &format!("Usinage interrompu : {why} (reprise possible à la ligne {line})"),
                true,
            );
            let result = if a.stop_requested { "arrêté" } else { "interrompu" };
            record_history(a, result, &why, Some(line));
        }
    }
}

/// Résultat d'un `[PRB]` hors palpage de grille (dont les contacts vont dans la carte) : message et erreur. « Zéro Z
/// réglé » seulement pour PALPER Z, qui seul envoie le G10 L20.
pub(super) fn probe_result(a: &mut App, p: [f64; 3], touched: bool) -> Option<(String, bool)> {
    if autolevel::on_probe(a, p, touched) {
        return None;
    }
    let zero = a.probe_zero.take();
    a.probe = Some((
        Instant::now(),
        if touched {
            Ok((p[2], zero.is_some()))
        } else {
            Err("aucun contact".into())
        },
    ));
    Some(match (touched, zero) {
        (true, Some((_, surface))) => {
            let note = autolevel::map_note(a, surface);
            (
                format!(
                    "Palpage réussi : zéro Z réglé sur le dessus de la plaque{}{note}",
                    if note.is_empty() { "" } else { " ; " }
                ),
                false,
            )
        }
        (true, None) => (
            format!("Palpage : contact à Z machine {:.3}, zéro Z inchangé", p[2]),
            false,
        ),
        (false, _) => ("Palpage : aucun contact".into(), true),
    })
}

/// Raison d'un ALARM:4/5 hors grille ; la descente n'est connue que pour PALPER Z.
pub(super) fn probe_alarm(a: &mut App, n: u32) -> String {
    match (n, a.probe_zero.take()) {
        (4, _) => "la sonde touchait déjà au départ".into(),
        (_, Some((d, _))) => format!("aucun contact sur {} mm de descente", fmt_num(d)),
        _ => "aucun contact sur la descente".into(),
    }
}

/// GRBL redémarre en G54 : le repère d'avant est gardé pour l'avertissement (`wcs_reset_text`).
fn remember_lost_wcs(a: &mut App) {
    if !a.wcs.is_empty() && a.wcs != "G54" {
        a.wcs_lost = a.wcs.clone();
    }
}

/// Ligne de reprise (index des lignes nettoyées) si l'usinage s'arrête maintenant.
pub(super) fn resume_line(a: &App) -> usize {
    a.tool_change_line.unwrap_or_else(|| {
        a.tp.segs
            .get(a.exec_seg)
            .map(|s| s.line as usize)
            .unwrap_or(a.job_first)
    })
}

/// Avancement en lignes du fichier : dernière ligne du programme envoyée, et dernière ligne du programme. Les
/// commentaires de fin de fichier ne comptent pas : la fin du programme affiche « N / N ».
pub(super) fn file_progress(a: &App) -> (usize, usize) {
    let total = a.job.as_ref().map_or(0, |(_, l)| l.len());
    let at = |n: usize| if n == 0 { 0 } else { file_line(&a.file_lines, n - 1) };
    (at(a.sent_line.min(total)), at(total))
}

/// Temps passé à usiner : `elapsed` sans les pauses ni les changements d'outil, qui ne disent rien de la vitesse.
pub(super) fn cutting_time(a: &mut App, suspended: bool, elapsed: Duration) -> Duration {
    let held = a.job_running && (suspended || a.state.starts_with("Hold") || a.state.starts_with("Door"));
    match a.held_since {
        None if held => a.held_since = Some(Instant::now()),
        Some(since) if !held => {
            a.job_held += since.elapsed();
            a.held_since = None;
        }
        _ => {}
    }
    let current = a.held_since.map_or(Duration::ZERO, |s| s.elapsed());
    elapsed.saturating_sub(a.job_held + current)
}

/// Où en est la fraise sur le parcours (GRBL accepte les lignes en avance), point de reprise et avancement affiché.
fn track_job(ui: &AppWindow, a: &mut App) {
    if a.job_running && a.probe_run.is_none() && !a.job_test {
        let sent = a.sent_line;
        if let Some(t) = a.wpos
            && let Some(i) = a.tp.locate(t, a.exec_seg, sent)
        {
            a.exec_seg = i;
        }
        // Pour reprendre après une coupure de courant.
        let line = resume_line(a);
        if a.last_resume_save.0.elapsed() > Duration::from_secs(2) && a.last_resume_save.1 != line {
            if let Some(p) = a.job_path.clone() {
                save_resume(&p, file_line(&a.file_lines, line), a.job_hash);
            }
            a.last_resume_save = (Instant::now(), line);
        }
    }
    if (a.job_running || a.progress.1 > 0) && a.probe_run.is_none() {
        let done = a.sent_line;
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
        let (shown, last) = file_progress(a);
        ui.set_progress_lines(
            format!(
                "{} / {}",
                group_thousands(&shown.to_string()),
                group_thousands(&last.to_string())
            )
            .into(),
        );
        ui.set_progress_elapsed(fmt_duration(elapsed).into());
        let cutting = cutting_time(a, ui.get_job_suspended(), elapsed);
        let left = if a.job_running && done >= total && frac >= 0.99 {
            "fin des mouvements…".to_string()
        } else if !a.job_running && a.job_end.is_some() && !a.tp.is_empty() && a.exec_seg >= a.tp.segs.len() {
            "terminé".to_string()
        } else if a.job_running && !a.est.is_empty() {
            // Corrigée par la vitesse observée : la surcharge d'avance change la vitesse réelle.
            let left = a.est[a.exec_seg.min(a.est.len() - 1)];
            let done_est = a.est[a.start_seg.min(a.est.len() - 1)] - left;
            let ratio = if done_est > 5.0 {
                (cutting.as_secs_f32() / done_est).clamp(0.5, 3.0)
            } else {
                1.0
            };
            format!("≈ {}", fmt_estimate(left * ratio))
        } else {
            "-".to_string()
        };
        ui.set_progress_left(left.into());
    }
}

fn refresh_panels(ui: &AppWindow, a: &mut App) {
    let warn = travel_warning(a, ui.get_job_suspended());
    if warn != a.job_warning {
        ui.set_job_warning(warn.clone().into());
        a.job_warning = warn;
    }
    if ui.get_page() == 2 {
        render_path(ui, a);
    }
    if ui.get_page() == 5 {
        let (text, kind) = probe_summary(a.probe.as_ref());
        ui.set_probe_result(text.into());
        ui.set_probe_result_kind(kind);
    }
    let level = autolevel::panel(a);
    let badge = autolevel::badge(a);
    ui.set_level_zone(level.zone.as_str().into());
    ui.set_level_map(level.map.as_str().into());
    ui.set_level_map_kind(level.kind);
    ui.set_level_run(level.run.as_str().into());
    ui.set_level_flat(a.flat_text.clone().into());
    ui.set_level_on(a.level_on);
    ui.set_level_badge(badge.as_str().into());
    publish(ui, a, level, badge);
}

fn auto_connect(ui: &AppWindow, app: &AppRef, refresh_ports: &dyn Fn()) {
    let real = link::list_ports();
    let target = std::env::var("CNC_PORT").ok().or_else(|| match real.len() {
        1 => Some(real[0].clone()),
        0 if cfg!(not(target_os = "linux")) => Some(SIM_PORT.to_string()),
        _ => None,
    });
    refresh_ports();
    let a = app.borrow();
    match target {
        Some(p) => {
            let _ = a.tx.send(Cmd::Connect(p));
        }
        // Repassé toutes les 3 s : une erreur affichée reste.
        None if ui.get_message_error() => {}
        None if real.is_empty() => set_msg(ui, "Branche la CNC en USB : connexion automatique", false),
        None => set_msg(ui, "Plusieurs ports USB : choisis-en un dans l'onglet Machine", false),
    }
}
