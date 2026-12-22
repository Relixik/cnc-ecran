//! Messages à l'écran et état publié pour le web.

use std::path::{Path, PathBuf};

use slint::SharedString;

use super::autolevel;
use crate::AppWindow;
use crate::shared::{self, Snapshot};

use super::App;
use super::format::{fmt_ago, parse_num};
use super::job::envelope;
use super::settings_view::surf_values;

pub(super) fn set_msg(ui: &AppWindow, text: &str, error: bool) {
    ui.set_message(text.into());
    ui.set_message_error(error);
}

/// Message à la connexion : l'usinage interrompu d'abord, puis la panne du serveur web, qui ne doit pas
/// disparaître derrière « Connecté à … » (la connexion automatique suit le démarrage de près).
pub(super) fn connected_msg(
    pending: Option<&(PathBuf, usize)>,
    job_loaded: bool,
    web_error: Option<&str>,
    port: &str,
) -> (String, bool) {
    match (pending, web_error) {
        (Some((f, l)), _) if !job_loaded => (interrupted_msg(f, *l), true),
        (_, Some(e)) => (e.to_string(), true),
        _ => (format!("Connecté à {port}"), false),
    }
}

/// Rappel d'un usinage interrompu (`line` à partir de 0), au démarrage puis à la connexion.
pub(super) fn interrupted_msg(file: &Path, line: usize) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    format!(
        "Usinage de {name} interrompu à la ligne {}. Recharge-le puis Reprendre à une ligne.",
        line + 1
    )
}

/// Encadré « Dernier palpage » : texte, et 0 aucun, 1 réussi, 2 échec.
pub(super) fn probe_summary(probe: Option<&super::ProbeOutcome>) -> (String, i32) {
    match probe {
        None => ("Aucun palpage depuis le démarrage".into(), 0),
        Some((at, r)) => {
            let ago = fmt_ago(at.elapsed().as_secs());
            match r {
                Ok((z, true)) => (
                    format!("Réussi {ago} : contact à Z machine {z:.3}, Z0 réglé sur le dessus de la pièce"),
                    1,
                ),
                Ok((z, false)) => (
                    format!("Contact {ago} à Z machine {z:.3} (palpage manuel) : le zéro Z n'a pas changé"),
                    1,
                ),
                Err(why) => (format!("Échec {ago} : {why}. Le zéro Z n'a pas changé."), 2),
            }
        }
    }
}

/// Copie pour le web de ce que l'écran affiche (positions en nombres, pas en texte). `level` et `badge` : ceux que
/// l'écran vient de calculer.
pub(super) fn publish(ui: &AppWindow, a: &App, level: autolevel::Panel, badge: String) {
    let pct = |s: SharedString| parse_num(s.trim_end_matches('%')).map_or(100, |v| v as u32);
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
        feed: parse_num(&ui.get_feed_text()).unwrap_or(0.0),
        spindle: ui.get_spindle_text().parse().unwrap_or(0.0),
        spindle_running: ui.get_spindle_running(),
        spindle_relay: a.settings.spindle_relay,
        ov: [pct(ui.get_ov_feed()), pct(ui.get_ov_rapid()), pct(ui.get_ov_spindle())],
        probe_contact: ui.get_probe_contact(),
        check_mode: ui.get_check_mode(),
        home_z: ui.get_home_z(),
        soft_limits_warning: ui.get_soft_limits_warning().into(),
        settings: [
            a.settings.plate,
            a.settings.depth,
            a.settings.feed,
            a.settings.retract,
            a.settings.spindle,
        ],
        macros: a.macros.iter().map(|(n, _)| n.clone()).collect(),
        macro_commands: a.macros.iter().map(|(_, c)| c.join(" ; ")).collect(),
        rates: a.kin.rates,
        accel: a.kin.accel,
        junction: [a.kin.junction, a.kin.arc],
        pins: a.pins.clone(),
        envelope: envelope(a),
        resume_path: a.pending_resume.as_ref().map(|(p, _)| p.clone()),
        resume_line: a.pending_resume.as_ref().map(|(_, l)| *l),
        job_name: ui.get_loaded_name().into(),
        job_info: ui.get_loaded_info().into(),
        job_bounds: a.job_bounds.clone(),
        job_loaded: ui.get_job_loaded(),
        job_running: a.job_running,
        homing: a.homing,
        closing_refused: super::callbacks::closing_refusal(ui, a).is_some(),
        job_suspended: ui.get_job_suspended(),
        tool_change_text: ui.get_tool_change_text().into(),
        job_warning: a.job_warning.clone(),
        progress: ui.get_progress(),
        lines_done: a.sent_line,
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
        surfacing_info: a.settings.surfacing().summary(&a.kin),
        level: shared::LevelSnap {
            zone: level.zone,
            map: level.map,
            map_kind: level.kind,
            on: a.level_on,
            run: level.run,
            flat: a.flat_text.clone(),
            badge,
            step: a.settings.grid_step,
            margin: a.settings.grid_margin,
        },
    };
    if let Ok(mut s) = a.shared.lock() {
        s.update(|n| *n = snap);
    }
}
