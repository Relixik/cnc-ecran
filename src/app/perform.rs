//! Actions de l'écran et du web, après les garde-fous communs.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use slint::Model;

use super::autolevel;
use crate::AppWindow;
use crate::actions::{self, Action, Gate, Goto, Origin};
use crate::job::program::{file_line, index_at};
use crate::job::{gcode, resume};
use crate::machine::grbl::{self, Kind};
use crate::machine::link::{self, Cmd, JobLines, rt};
use crate::settings::{self, fmt_num};

use super::file_list::refresh_files;
use super::format::parse_num;
use super::job::{inch_report_text, load_file, toolpath_from_here, travel, travel_warning, z_top};
use super::publish::set_msg;
use super::settings_view::{apply_settings, show_macros};
use super::{App, Travel};

pub(super) const NO_HOMING_NOTICE: &str =
    "Usinage lancé sans contrôle de course : la prise d'origine est désactivée ($22=0). Surveille la machine.";

/// Durée max d'un jog continu si le relâchement du doigt n'est jamais reçu.
pub(super) const JOG_CONT_SECONDS: f64 = 8.0;

pub(super) const JOG_CONT_MAX_MM: f64 = 500.0;

/// Distance par axe d'un jog continu dans la direction `dir`. F est la vitesse sur la trajectoire : une diagonale
/// sur `n` axes est √n fois plus longue que le déplacement de chaque axe.
pub(super) fn cont_dist(dir: [i8; 3], feed: f64) -> f64 {
    let axes = dir.iter().filter(|&&d| d != 0).count().max(1) as f64;
    (feed / 60.0 * JOG_CONT_SECONDS / axes.sqrt()).min(JOG_CONT_MAX_MM)
}

pub(super) fn gate(ui: &AppWindow, a: &App) -> Gate {
    Gate {
        connected: a.connected,
        job_running: a.job_running || a.job_starting,
        job_suspended: ui.get_job_suspended(),
        job_loaded: ui.get_job_loaded(),
        load_id: a.load_id,
        state: if a.connected {
            gate_state(a, Instant::now())
        } else {
            Kind::Disconnected
        },
        check_mode: ui.get_check_mode(),
        probe_contact: ui.get_probe_contact(),
        // Recalculé ici : l'avertissement affiché n'est rafraîchi qu'en fin de tick, après les demandes du web.
        out_of_limits: out_of_limits(a, ui.get_job_suspended()),
        homed: a.homed,
        homing: a.homing,
        limit_alarm: a.limit_alarm,
        home_z: a.build_opt('H'),
        homing_off: a.grbl_settings.get(&22).is_some_and(|v| v.trim() == "0"),
        map_valid: autolevel::valid_map(a).is_some(),
        origin_settling: origin_settling(a, Instant::now()),
        spindle_on: a.settings.spindle_relay && ui.get_spindle_running(),
    }
}

/// Plafonne la vitesse d'un jog à celle de l'axe le plus lent qui bouge ($110 à $112, 0 = inconnue).
pub(super) fn capped_feed(dx: i8, dy: i8, dz: i8, feed: f64, rates: [f32; 3]) -> f64 {
    [dx, dy, dz]
        .into_iter()
        .zip(rates)
        .filter(|&(d, r)| d != 0 && r > 0.0)
        .fold(feed, |f, (_, r)| f.min(f64::from(r)))
}

/// Pas saisi au pavé : 0.001 mm (résolution de la ligne de jog) à 400 mm (course de la machine).
pub(super) fn free_step(text: &str) -> Result<f64, String> {
    match text.replace(',', ".").parse::<f64>() {
        Ok(v) if actions::JOG_STEPS.contains(&v) => Ok(v),
        _ => Err(format!("Pas invalide : « {text} » (0.001 à 400 mm)")),
    }
}

/// Une ligne G-code saisie peut changer le repère, la broche, les unités (G20) ou le mode relatif (G91) : l'état
/// modal est relu après, pour l'affichage et le contrôle du programme chargé.
pub(super) fn rereads_modal(line: &str) -> bool {
    !line.trim_start().starts_with('$')
}

/// « Aller à », « Z en haut », les zéros et PALPER Z envoient G90 ou G21 : l'état modal est relu après, sinon un G91
/// ou un G20 cru à tort refuserait le lancement suivant.
pub(super) fn action_rereads_modal(action: &Action) -> bool {
    matches!(
        action,
        Action::Goto { .. } | Action::Zero { .. } | Action::SetWork { .. } | Action::Probe
    )
}

/// Un rapport d'état a jusqu'à 200 ms de retard : un jog envoyé depuis moins longtemps peut ne pas y paraître.
const JOG_REPORT_LAG: Duration = Duration::from_millis(500);

/// Départ d'un nouveau jog (repère pièce) : GRBL l'ajoute à la fin de celui qui tourne encore, pas à la dernière
/// position lue. `last` : envoi et cible du jog précédent.
pub(super) fn jog_from(wpos: [f64; 3], last: Option<(Instant, [f64; 3])>, jogging: bool, now: Instant) -> [f64; 3] {
    match last {
        Some((sent, target)) if jogging || now.saturating_duration_since(sent) < JOG_REPORT_LAG => target,
        _ => wpos,
    }
}

/// Un rapport reçu moins longtemps après une annulation peut dire l'état d'avant (même règle que STOP).
const CANCEL_SETTLE: Duration = Duration::from_millis(150);

pub(super) const JOG_SETTLING: &str = "Attends l'arrêt du déplacement précédent";

/// Annule le jog en cours (0x85). Jusqu'au rapport à l'arrêt suivant, la position lue est celle d'avant le freinage.
pub(super) fn cancel_jog(a: &mut App, now: Instant) {
    a.jog_guard.stop();
    a.jog_target = None;
    a.jog_cancel = Some(now);
    let _ = a.tx.send(Cmd::Realtime(rt::JOG_CANCEL));
}

/// Bouton ARRÊT du pavé, relâchement d'un jog continu. GRBL ignore 0x85 hors d'un jog : un « ALLER À… » (G0, état
/// Run, ou parti depuis le dernier rapport) s'arrête par l'arrêt sûr. Un usinage, même suspendu, ne s'arrête que par
/// STOP.
pub(super) fn jog_stop(a: &mut App, now: Instant) {
    cancel_jog(a, now);
    if (a.state == "Run" || a.manual_in_link || motion_recent(a, now)) && !a.job_running && !a.job_starting {
        let _ = a.tx.send(Cmd::Stop);
    }
}

/// Bouton PAUSE, touche Espace du web. GRBL prend `!` pendant un jog pour une annulation : 0x85 garde la position
/// suivie et retire les jogs en file. Hors d'un jog sûr, `!` part aussi : un rapport d'état a jusqu'à 200 ms de
/// retard, et un G0 parti après un jog court ignorerait 0x85. Au pire, un Hold:0 à reprendre.
pub(super) fn pause(a: &mut App, now: Instant) {
    if a.state == "Jog" || jog_recent(a, now) {
        cancel_jog(a, now);
    }
    if a.state != "Jog" {
        let _ = a.tx.send(Cmd::Pause);
    }
}

/// Ligne de la console ou d'une macro : un `$J=` vise une cible que le pavé ne connaît pas (voir `jog_line`).
pub(super) fn forget_pad_jog(a: &mut App, line: &str) {
    if line.trim().to_ascii_uppercase().starts_with("$J=") {
        a.jog_target = None;
    }
}

/// `Ev::ManualQueued` reçu à `now` : la dernière ligne lâchée par la liaison n'apparaît qu'au rapport suivant.
pub(super) fn manual_queued(a: &mut App, queued: bool, now: Instant) {
    a.manual_in_link = queued;
    if !queued {
        a.motion_sent = Some(now);
    }
}

/// `Ev::JogQueued` reçu à `now`. Un jog retenu dans la liaison part quand elle le lâche : le retard des rapports
/// compte à partir de là.
pub(super) fn jog_queued(a: &mut App, queued: bool, now: Instant) {
    a.jog_in_link = queued;
    if !queued && let Some((_, target)) = a.jog_target {
        a.jog_target = Some((now, target));
    }
}

/// Jog en attente dans la liaison, ou envoyé depuis trop peu de temps pour paraître dans le dernier rapport.
fn jog_recent(a: &App, now: Instant) -> bool {
    a.jog_in_link
        || a.jog_target
            .is_some_and(|(sent, _)| now.saturating_duration_since(sent) < JOG_REPORT_LAG)
}

/// Rapport d'état `state` reçu à `now` : Idle, assez longtemps après une annulation, la position est de nouveau sûre.
pub(super) fn jog_report(a: &mut App, state: &str, now: Instant) {
    let late = a
        .jog_cancel
        .is_some_and(|t| now.saturating_duration_since(t) >= CANCEL_SETTLE);
    if state == "Idle" && late {
        a.jog_cancel = None;
    }
}

/// Le programme sort de la course depuis le zéro actuel. Recalculé ici : l'avertissement affiché n'est rafraîchi
/// qu'en fin de tick, après les demandes du web. En cours d'usinage, seule la reprise après un changement d'outil
/// (`suspended`, nouveau zéro Z possible) en dépend, et seulement par la course.
pub(super) fn out_of_limits(a: &App, suspended: bool) -> bool {
    !travel_warning(a, suspended).is_empty()
}

/// Une ligne qui peut déplacer l'origine pièce (zéro, repère, console, macro) est partie il y a moins d'un rapport :
/// le décalage (WCO) lu est peut-être encore l'ancien.
pub(super) fn origin_settling(a: &App, now: Instant) -> bool {
    a.origin_sent
        .is_some_and(|sent| now.saturating_duration_since(sent) < JOG_REPORT_LAG)
}

/// Déplacement hors jog envoyé depuis trop peu de temps pour paraître dans le dernier rapport.
fn motion_recent(a: &App, now: Instant) -> bool {
    a.motion_sent
        .is_some_and(|sent| now.saturating_duration_since(sent) < JOG_REPORT_LAG)
}

/// État vu par les garde-fous : un jog ou un déplacement parti, ou un jog annulé, depuis le dernier rapport compte
/// comme un mouvement.
pub(super) fn gate_state(a: &App, now: Instant) -> Kind {
    let kind = grbl::state_kind(&a.state);
    let busy = jog_recent(a, now) || a.manual_in_link || motion_recent(a, now) || a.jog_cancel.is_some();
    if kind == Kind::Idle && busy { Kind::Moving } else { kind }
}

/// Remontée avant de reprendre un programme : en haut de la course, ou sans prise d'origine (G53 ne désigne alors
/// rien) au plus haut du programme `prog_top` (Z pièce), sans jamais descendre.
fn raise_z(a: &App, prog_top: f32) -> resume::Raise {
    if a.homed[2] {
        resume::Raise::Machine(z_top(a))
    } else {
        resume::Raise::Work(prog_top.max(a.wpos.map_or(f32::MIN, |w| w[2])))
    }
}

/// Remontée de la reprise du programme chargé. Sans origine Z, le plus haut du programme n'est pas sûr s'il se dégage
/// en cotes machine : il passait au-dessus des brides à une hauteur que l'écran ne connaît pas. Le programme nivelé
/// n'a pas de cotes machine (l'autonivelage les refuse) : celles du programme chargé valent pour lui.
pub(super) fn resume_raise(a: &App, prog_top: f32) -> Result<resume::Raise, String> {
    if !a.homed[2]
        && let Some(m) = a.prog_machine.iter().find(|m| m.target[2].is_some())
    {
        return Err(format!(
            "ligne {} : le programme se dégage en cotes machine ({}), hauteur sûre inconnue sans prise d'origine. Active et fais la prise d'origine.",
            file_line(&a.file_lines, m.line),
            gcode::g_word(m.code)
        ));
    }
    Ok(raise_z(a, prog_top))
}

/// Remontée de REPRENDRE après un changement d'outil. Sans origine Z, jamais sous la hauteur machine du M6 : le
/// programme a pu s'y dégager en G53/G28, au-dessus du plus haut du programme. Le palpage du nouvel outil a pu
/// déplacer le zéro pièce : les deux hauteurs se comparent en cotes machine, valables tant que GRBL n'a pas perdu sa
/// position.
pub(super) fn tool_change_raise(a: &App) -> resume::Raise {
    match (raise_z(a, a.tp.max[2]), a.tool_change_z, a.wpos) {
        (resume::Raise::Work(z), Some(m6_z), Some(w)) => resume::Raise::Machine((z + a.mpos[2] - w[2]).max(m6_z)),
        (r, ..) => r,
    }
}

/// Fixe l'origine pièce sur `axes` (« X0 Z1.5 »), en mm : un programme en pouces laisse GRBL en G20.
pub(super) fn set_origin_line(axes: &str) -> String {
    format!("G21 G10 L20 P0 {axes}")
}

/// Ligne du bouton ZÉRO sur les axes demandés, et la hauteur de carte prise pour Z (0 sans carte).
pub(super) fn zero_line(a: &App, x: bool, y: bool, z: bool) -> Result<(String, f64), String> {
    let surface = if z { autolevel::zero_surface(a, x, y)? } else { 0.0 };
    let z0 = format!("Z{}", fmt_num(surface));
    let axes: Vec<&str> = [(x, "X0"), (y, "Y0"), (z, z0.as_str())]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, w)| *w)
        .collect();
    Ok((set_origin_line(&axes.join(" ")), surface))
}

/// Ligne de jog de `dist` mm dans la direction `dir`, coupée à la course quand elle est connue.
pub(super) fn jog_line(a: &mut App, dir: [i8; 3], dist: f64, feed: f64) -> Result<String, String> {
    // Un jog part du dernier rapport ou de la cible du jog d'avant, jamais d'où une ligne manuelle encore en vol
    // (aller à, macro, console) laissera la machine.
    if a.jog_cancel.is_some() || a.manual_in_link || motion_recent(a, Instant::now()) {
        return Err(JOG_SETTLING.into());
    }
    // La coupe à la course lirait les pouces comme des mm.
    if !inch_report_text(&a.grbl_settings).is_empty() {
        return Err(INCH_MOVE.into());
    }
    let jogging = a.state == "Jog" || a.jog_in_link;
    if jogging && a.jog_target.is_none() {
        return Err(OTHER_JOG.into());
    }
    let now = Instant::now();
    let from = a.wpos.map(|w| jog_from(w.map(f64::from), a.jog_target, jogging, now));
    let (delta, absolute) = match (travel(a), from) {
        (Travel::Known(lo, hi), Some(f)) => (actions::jog_deltas(dir, dist, f, lo, hi)?, true),
        _ => (dir.map(|d| f64::from(d) * dist), false),
    };
    a.jog_target = from.map(|f| (now, [0, 1, 2].map(|k| f[k] + delta[k])));
    // Course connue : cible machine dans la course (G53), juste quel que soit le point d'où GRBL part. La course en
    // repère pièce vient du même décalage : il s'annule.
    let target = match (absolute, a.jog_target) {
        (true, Some((_, t))) => Some([t[0] + a.wco.x, t[1] + a.wco.y, t[2] + a.wco.z]),
        _ => None,
    };
    let mut s = String::from(if target.is_some() {
        "$J=G53 G90 G21"
    } else {
        "$J=G91 G21"
    });
    for (k, name) in ["X", "Y", "Z"].iter().enumerate() {
        if delta[k] != 0.0 {
            let v = target.map_or(delta[k], |t| t[k]);
            s += &format!(" {name}{v:.3}");
        }
    }
    Ok(s + &format!(" F{feed:.0}"))
}

const OTHER_JOG: &str = "Déplacement lancé depuis la console ou une macro en cours : attends sa fin";

/// Un zéro Z qui ajoute la hauteur de la carte le dit.
fn zero_note(ui: &AppWindow, a: &App, surface: f64) {
    let note = autolevel::map_note(a, surface);
    if !note.is_empty() {
        set_msg(ui, &format!("Zéro Z réglé avec la {note}"), false);
    }
}

/// Descente de PALPER Z, coupée au bas de la course : GRBL vérifie la cible du G38.2 avant de bouger, et une cible
/// hors course donne ALARM:2 (reset et nouvelle prise d'origine).
pub(super) fn probe_depth(a: &App) -> Result<f64, String> {
    let depth = a.settings.depth;
    let (Travel::Known(lo, _), Some(w)) = (travel(a), a.wpos) else {
        return Ok(depth);
    };
    if !inch_report_text(&a.grbl_settings).is_empty() {
        return Err(INCH_MOVE.into());
    }
    let room = (f64::from(w[2] - lo[2]) * 100.0).floor() / 100.0 - 0.01;
    if room < 0.1 {
        return Err("Fraise au bas de la course Z : remonte-la avant de palper".into());
    }
    Ok(depth.min(room))
}

/// Dégagement de PALPER Z, sous le haut de la course même si le contact a lieu dès le départ (le point de contact
/// n'est connu qu'après l'envoi). Les pouces de `$13` sont refusés par `probe_depth`.
pub(super) fn probe_retract(a: &App) -> f64 {
    let retract = a.settings.retract;
    let (Travel::Known(_, hi), Some(w)) = (travel(a), a.wpos) else {
        return retract;
    };
    let room = (f64::from(hi[2] - w[2]) * 100.0).floor() / 100.0 - 0.01;
    retract.min(room).max(0.0)
}

const INCH_MOVE: &str = "Positions rapportées en pouces ($13=1) : déplacement refusé. Remets $13=0 (console : $13=0).";

/// Ligne d'un « ALLER À… », refusée quand le zéro pièce est hors de la course. « Z en haut » vise une cote machine
/// en mm tirée des réglages : les pouces de `$13` ne la touchent pas.
pub(super) fn goto_line(a: &App, to: Goto) -> Result<String, String> {
    if to != Goto::ZTop && !inch_report_text(&a.grbl_settings).is_empty() {
        return Err(INCH_MOVE.into());
    }
    if let Travel::Known(lo, hi) = travel(a)
        && let Some(e) = actions::goto_refusal(to, lo, hi)
    {
        return Err(e);
    }
    Ok(match to {
        Goto::Xy0 => "G90 G0 X0 Y0".to_string(),
        Goto::Z0 => "G90 G0 Z0".to_string(),
        Goto::ZTop => resume::Raise::Machine(z_top(a)).line(),
    })
}

/// Pas et vitesse de jog de l'écran pour XY ou Z ; un index de pas négatif désigne le pas saisi au pavé.
pub(super) fn jog_params(ui: &AppWindow, z: bool) -> (f64, f64) {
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
        Ok(i) => ui.get_steps().row_data(i).and_then(|s| parse_num(&s)),
        Err(_) => parse_num(&custom),
    };
    let feed = usize::try_from(feed_index)
        .ok()
        .and_then(|i| feeds.row_data(i))
        .and_then(|s| parse_num(&s));
    (step.unwrap_or(1.0), feed.unwrap_or(if z { 300.0 } else { 1000.0 }))
}

/// Les boutons de l'écran envoient du G-code brut ; ceux qu'on reconnaît deviennent des actions avec leur garde-fou.
pub(super) fn screen_command(s: &str) -> Action {
    match s {
        "$H" => Action::Home,
        "$HZ" => Action::HomeZ,
        "$X" => Action::Unlock,
        "$C" => Action::CheckMode,
        "M5" => Action::SpindleOff,
        "G90 G0 X0 Y0" => Action::Goto { to: Goto::Xy0 },
        "G90 G0 Z0" => Action::Goto { to: Goto::Z0 },
        "G53 G0 Z0" => Action::Goto { to: Goto::ZTop },
        s if gcode::WCS.contains(&s) => Action::Wcs { name: s.into() },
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
pub(super) fn screen_act(ui: &AppWindow, app: &RefCell<App>, action: Action) -> bool {
    let r = perform(ui, &mut app.borrow_mut(), action, Origin::Screen);
    if let Err(e) = &r {
        set_msg(ui, e, true);
    }
    r.is_ok()
}

/// Chemin unique d'une action (écran ou web) vers la liaison série : garde-fou, puis exécution.
pub(super) fn perform(ui: &AppWindow, a: &mut App, action: Action, origin: Origin) -> Result<(), String> {
    if matches!(action, Action::StartJob { .. } | Action::ResumeAt { .. }) && !a.job_running {
        // Le parcours se recalcule sur tout le programme, sur le thread de l'écran : pas pour un lancement déjà refusé
        // (sans la course, qui dépend de ce parcours, il ne refuse que ce que le contrôle complet refuse aussi).
        let g = gate(ui, a);
        actions::check(
            &action,
            &actions::Gate {
                out_of_limits: false,
                ..g
            },
        )?;
        toolpath_from_here(a);
    }
    actions::check(&action, &gate(ui, a))?;
    let label = actions::label(&action);
    let moves_origin = matches!(
        action,
        Action::Zero { .. }
            | Action::SetWork { .. }
            | Action::Wcs { .. }
            | Action::Mdi { .. }
            | Action::Macro { .. }
            | Action::Probe
    );
    // Ce que le prochain rapport seul montrera : un déplacement, ou le mode test (`$C`).
    let moves = matches!(
        action,
        Action::Goto { .. } | Action::Probe | Action::Mdi { .. } | Action::Macro { .. } | Action::CheckMode
    );
    let rereads = action_rereads_modal(&action);
    let msg_before = ui.get_message();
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
                capped_feed(dx, dy, dz, feed, a.kin.rates),
            )?);
        }
        Action::JogStart { dx, dy, dz, feed, hold } => {
            let feed = capped_feed(dx, dy, dz, feed, a.kin.rates);
            let dist = cont_dist([dx, dy, dz], feed);
            send(&jog_line(a, [dx, dy, dz], dist, feed)?);
            if origin == Origin::Web {
                a.jog_guard.start(Instant::now(), hold);
            }
        }
        Action::JogKeep { hold } => {
            a.jog_guard.keep(Instant::now(), hold);
            return Ok(());
        }
        Action::JogStop => jog_stop(a, Instant::now()),
        // Sans attendre `Ev::Homing` : un jog demandé entre-temps passerait le garde-fou.
        Action::Home | Action::HomeZ => {
            a.homing = true;
            send(if matches!(action, Action::Home) { "$H" } else { "$HZ" });
        }
        Action::Unlock => send("$X"),
        Action::Zero { x, y, z } => {
            let (line, surface) = zero_line(a, x, y, z)?;
            send(&line);
            if z {
                zero_note(ui, a, surface);
            }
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
            send(&set_origin_line(&format!("{axis}{}", fmt_num(value + surface))));
            zero_note(ui, a, surface);
        }
        Action::Goto { to } => send(&goto_line(a, to)?),
        Action::Wcs { name } => {
            if !gcode::WCS.contains(&name.as_str()) {
                return Err(format!("Repère inconnu : {name}"));
            }
            a.wcs_lost.clear();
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
            if !inch_report_text(&a.grbl_settings).is_empty() {
                return Err(INCH_MOVE.into());
            }
            let z = a.wpos.ok_or("Position de la fraise inconnue")?[2];
            let depth = probe_depth(a)?;
            let surface = autolevel::surface_offset(a)?;
            a.probe_zero = Some((depth, surface));
            for l in a
                .settings
                .probe_lines_at(surface, f64::from(z), depth, probe_retract(a))
            {
                send(&l);
            }
            let note = autolevel::map_note(a, surface);
            set_msg(
                ui,
                &format!(
                    "Palpage Z en cours (plaque {} mm{}{note})…",
                    fmt_num(a.settings.plate),
                    if note.is_empty() { "" } else { " ; " }
                ),
                false,
            );
        }
        Action::Mdi { line } => {
            let line = line.trim().to_ascii_uppercase();
            if line.is_empty() {
                return Ok(());
            }
            // Comme le bouton : sans attendre `Ev::Homing`.
            a.homing |= actions::starts_homing(&line);
            forget_pad_jog(a, &line);
            send(&line);
            if rereads_modal(&line) {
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
            let homes = cmds.iter().any(|c| actions::starts_homing(c));
            let cmds = cmds.clone();
            for c in &cmds {
                forget_pad_jog(a, c);
                send(c);
            }
            if cmds.iter().any(|c| rereads_modal(c)) {
                send("$G");
            }
            a.homing |= homes;
        }
        Action::Override { byte } => {
            let _ = tx.send(Cmd::Realtime(byte));
        }
        Action::Pause => pause(a, Instant::now()),
        Action::Resume => {
            let _ = tx.send(Cmd::Resume);
        }
        Action::Stop => {
            a.jog_guard.stop();
            a.jog_target = None;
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
            if ui.get_check_mode()
                && let Some(e) = a.job.as_ref().and_then(|(_, l)| actions::check_mode_job_refusal(l))
            {
                return Err(e);
            }
            let mut note = None;
            let mut level_tp = None;
            let job = match &a.job {
                Some((_, lines)) if a.level_on => {
                    let (lv, tp) = autolevel::leveled(a, lines)?;
                    level_tp = Some(lv.track(tp));
                    if lv.outside > 0 {
                        note = Some(format!(
                            "Autonivelage : {} lignes hors de la carte, hauteur du bord utilisée",
                            lv.outside
                        ));
                    }
                    Some(JobLines {
                        lines: lv.lines,
                        source: lv.source,
                        file_lines: a.file_lines.clone(),
                    })
                }
                Some((_, lines)) => Some(JobLines {
                    file_lines: a.file_lines.clone(),
                    ..lines.clone().into()
                }),
                None => None,
            };
            if let Some(job) = job {
                let _ = tx.send(Cmd::StartJob(job));
                a.job_starting = true;
            }
            a.level_tp = level_tp;
            a.job_first = 0;
            a.sent_line = 0;
            a.start_notice = if travel(a) == Travel::NoHoming {
                Some((NO_HOMING_NOTICE.into(), true))
            } else {
                note.map(|n| (n, true))
            };
        }
        Action::ResumeAt { line, .. } => {
            let Some((_, lines)) = &a.job else {
                return Err("Aucun programme chargé".into());
            };
            // `line` : ligne du fichier. Sur un commentaire ou une ligne vide, la reprise part de la ligne du programme
            // qui suit ; la première ligne du programme n'a rien avant elle.
            let total = lines.len();
            let Some(start) = index_at(&a.file_lines, line).filter(|&i| i >= 1 && i < total) else {
                return Err(format!(
                    "Ligne à choisir entre {} et {}",
                    file_line(&a.file_lines, 1),
                    file_line(&a.file_lines, total.saturating_sub(1))
                ));
            };
            let n = file_line(&a.file_lines, start);
            // Autonivelage : la reprise part du programme corrigé, à sa première ligne issue de la ligne choisie.
            let (lv, tp_lv) = if a.level_on {
                let (l, t) = autolevel::leveled(a, lines)?;
                (Some(l), Some(t))
            } else {
                (None, None)
            };
            let (prog, tp) = match (&lv, &tp_lv) {
                (Some(l), Some(t)) => (&l.lines, t),
                _ => (lines, &a.tp),
            };
            let at = match &lv {
                Some(l) => l.source.iter().position(|&s| s as usize >= start),
                None => Some(start),
            };
            let (at, r) = resume_raise(a, tp.max[2])
                .and_then(|raise| {
                    at.ok_or_else(|| "aucun déplacement avant".to_string())
                        .map(|at| (at, raise))
                })
                .and_then(|(at, raise)| resume::build(prog, tp, at, raise).map(|r| (at, r)))
                .map_err(|e| format!("Reprise impossible à la ligne {n} : {e}"))?;
            let after: Vec<u32> = match &lv {
                Some(l) => l.source[at..].to_vec(),
                None => (at as u32..prog.len() as u32).collect(),
            };
            let source = std::iter::repeat_n(link::ADDED, r.preamble).chain(after).collect();
            a.level_tp = lv.as_ref().zip(tp_lv).map(|(l, t)| l.track(t));
            a.job_first = start;
            a.sent_line = start;
            let file_lines = a.file_lines.clone();
            let _ = tx.send(Cmd::StartJob(JobLines {
                lines: r.lines,
                source,
                file_lines,
            }));
            a.job_starting = true;
            a.start_notice = Some(match travel(a) {
                Travel::NoHoming => (NO_HOMING_NOTICE.into(), true),
                _ => (format!("Reprise à la ligne {n}"), false),
            });
        }
        Action::ResumeToolChange => {
            let raise = tool_change_raise(a).line();
            let _ = tx.send(Cmd::ResumeJob { raise });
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
            let dir = a.roots.gcodes.clone();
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
            let (lo, hi) = settings::range(field);
            if !(lo..=hi).contains(&value) {
                return Err(format!("Valeur hors limites ({} à {})", fmt_num(lo), fmt_num(hi)));
            }
            *a.settings.field_mut(field) = value;
            apply_settings(ui, &a.settings, &a.kin);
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
    if moves_origin {
        a.origin_sent = Some(Instant::now());
    }
    if moves {
        a.motion_sent = Some(Instant::now());
    }
    if rereads {
        let _ = a.tx.send(Cmd::Send("$G".into()));
    }
    // Un message posé par l'action (avertissement de chargement, palpage…) passe avant l'origine de la demande.
    if origin == Origin::Web && ui.get_message() == msg_before {
        set_msg(ui, &format!("Depuis le PC : {label}"), false);
    }
    Ok(())
}

/// Arrêt du système. `deploy/deployer.ps1` autorise cette seule commande sans mot de passe (sudoers).
pub(super) fn power_off() -> Result<(), String> {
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
