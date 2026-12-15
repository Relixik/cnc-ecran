//! Le programme chargé : chargement, résumé, course et contrôle des limites, fichier de reprise.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::AppWindow;
use crate::actions;
use crate::job::toolpath::{self, Toolpath};
use crate::job::{files, gcode};
use crate::machine::grbl;
use crate::settings;

use super::format::fmt_estimate;
use super::publish::set_msg;
use super::{App, Travel};

/// Résumé court du programme (dimensions, profondeur, lignes) et bornes détaillées (affichées à l'appui), en mm,
/// lus sur le parcours calculé (unités G20/G21, arcs).
pub(super) fn job_summary(tp: &Toolpath, lines: usize) -> (String, String) {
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

/// Course d'un axe en cotes machine. `t` : course ($13x) ; `positive` : espace machine positif (origine forcée à 0
/// côté négatif) ; `home_neg` : origine côté négatif ($23) ; `guard` : ce qu'on laisse du côté du contact d'origine.
/// GRBL standard place le contact à 0 (ou à -course) puis recule de `$27` : y revenir le presse à nouveau.
pub(super) fn axis_range(t: f32, positive: bool, home_neg: bool, guard: f32) -> (f32, f32) {
    match (positive, home_neg) {
        (true, _) => (0.0, t),
        (false, false) => (-t, -guard),
        (false, true) => (-t + guard, 0.0),
    }
}

/// Marge côté contact d'origine : le dégagement ($27, 1 mm au moins), sauf avec l'origine forcée à 0 (option Z de
/// `$I`) où le contact est déjà hors de la course. Tant que `$I` n'est pas lu, on garde la marge.
fn switch_guard(a: &App) -> f32 {
    if a.build_opt('Z') {
        return 0.0;
    }
    let pulloff = a.grbl_settings.get(&27).and_then(|v| v.trim().parse::<f32>().ok());
    pulloff.unwrap_or(1.0).max(1.0)
}

/// Espace machine positif pour l'axe `k`, règle de GRBL (`system.c`) : seulement avec l'origine forcée à 0 (option Z
/// de `$I`) et l'origine côté négatif ($23). Tant que `$I` n'est pas lu, espace négatif (GRBL standard).
fn positive_axis(a: &App, k: usize) -> bool {
    a.build_opt('Z') && a.homing_dir & (1 << k) != 0
}

/// Haut de la course Z en cotes machine, sous le contact d'origine (« Z en haut »).
pub(super) fn z_top(a: &App) -> f32 {
    let (positive, home_neg) = (positive_axis(a, 2), a.homing_dir & 4 != 0);
    axis_range(a.travel[2].unwrap_or(0.0), positive, home_neg, switch_guard(a)).1
}

/// Course machine en repère pièce. GRBL standard : cotes machine de -course à 0.
/// Avec l'origine forcée à 0 (cas probable de la 4040-PRO MAX), les axes dont l'origine
/// est côté négatif ($23) vont de 0 à +course (voir `positive_axis`).
pub(super) fn travel(a: &App) -> Travel {
    let homing = a
        .grbl_settings
        .get(&22)
        .and_then(|v| grbl::setting_number(v))
        .map(|v| v != 0.0);
    let [Some(tx), Some(ty), Some(tz)] = a.travel else {
        return Travel::NoRange;
    };
    match homing {
        None => Travel::NoHomingSetting,
        _ if !a.has_wco => Travel::NoOffset,
        Some(false) => Travel::NoHoming,
        Some(true) if a.homed != [true; 3] => Travel::NotHomed,
        Some(true) => {
            let o = [a.wco.x as f32, a.wco.y as f32, a.wco.z as f32];
            let (mut lo, mut hi) = machine_travel(a, [tx, ty, tz]);
            for k in 0..3 {
                lo[k] -= o[k];
                hi[k] -= o[k];
            }
            Travel::Known(lo, hi)
        }
    }
}

/// Course machine en cotes machine, `t` : course de chaque axe ($130 à $132).
fn machine_travel(a: &App, t: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let guard = switch_guard(a);
    let mut lo = [0.0f32; 3];
    let mut hi = [0.0f32; 3];
    for k in 0..3 {
        (lo[k], hi[k]) = axis_range(t[k], positive_axis(a, k), a.homing_dir & (1 << k) != 0, guard);
    }
    (lo, hi)
}

/// Déplacements en cotes machine (G53, G28, G30) qui sortent de la course machine : avec l'origine GRBL standard,
/// le 0 machine est sur un contact d'origine.
pub(super) fn machine_text(moves: &[gcode::MachineMove], lo: [f32; 3], hi: [f32; 3]) -> String {
    let tol = 0.01;
    moves
        .iter()
        .filter_map(|m| {
            let (k, v) = (0..3).find_map(|k| {
                let v = m.target[k]? as f32;
                (v < lo[k] - tol || v > hi[k] + tol).then_some((k, v))
            })?;
            let axis = ["X", "Y", "Z"][k];
            let what = if m.code == 530 {
                format!("G53 va en {axis}{} machine", settings::fmt_num(f64::from(v)))
            } else {
                format!(
                    "{} va à la position mémorisée dans GRBL (0 machine sauf {}.1)",
                    gcode::g_word(m.code),
                    gcode::g_word(m.code)
                )
            };
            Some(format!(
                "ligne {} : {what}, hors de la course machine ({axis} de {:.1} à {:.1}), sur un contact. Retire ou corrige la ligne.",
                m.line + 1,
                lo[k],
                hi[k]
            ))
        })
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Course machine en repère pièce, quand elle est connue (cadre gris de la vue).
pub(super) fn envelope(a: &App) -> Option<([f32; 3], [f32; 3])> {
    match (a.connected, travel(a)) {
        (true, Travel::Known(lo, hi)) => Some((lo, hi)),
        _ => None,
    }
}

/// Parcours du programme chargé recalculé depuis la position actuelle : un programme en G91 part de là où est la
/// fraise au lancement, pas au chargement.
pub(super) fn toolpath_from_here(a: &mut App) {
    if let (Some((_, lines)), Some(w)) = (&a.job, a.wpos) {
        a.tp = toolpath::parse_from(lines, w);
        a.cut_zone = a.tp.cut_bounds();
        a.est = a.tp.remaining_times(a.rates, a.accel);
        a.renderer.invalidate();
        a.path_dirty = true;
    }
}

/// Explication en clair quand le programme chargé ne peut pas être lancé depuis le zéro actuel : il sort de la
/// course, ou la course n'est pas connue. Vide si rien n'empêche le lancement.
pub(super) fn limits_problem(a: &App) -> String {
    if !a.connected {
        return String::new();
    }
    [
        inch_report_text(&a.grbl_settings),
        modes_text(a.prog_open_modes, a.grbl_inches, a.grbl_relative),
        wcs_text(&a.prog_wcs, &a.wcs),
        wcs_reset_text(&a.wcs_lost, &a.wcs),
        travel_problem(a),
    ]
    .into_iter()
    .filter(|t| !t.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

/// La partie de `limits_problem` qui compare le programme à la course depuis le zéro actuel : la seule qui vaut encore
/// en cours de programme (reprise après un changement d'outil, avec un nouveau zéro Z).
pub(super) fn travel_problem(a: &App) -> String {
    if !a.connected {
        return String::new();
    }
    let bounds = (!a.tp.is_empty()).then_some((a.tp.min, a.tp.max));
    let machine = match (travel(a), a.travel) {
        (Travel::Known(..), [Some(x), Some(y), Some(z)]) => {
            let (lo, hi) = machine_travel(a, [x, y, z]);
            machine_text(&a.prog_machine, lo, hi)
        }
        // Même refus que pour une ligne saisie : sans prise d'origine possible, ces cibles ne correspondent à rien.
        (Travel::NoHoming, _) => a
            .prog_machine
            .first()
            .map(|m| format!("ligne {} : {}.", m.line + 1, actions::HOMING_OFF))
            .unwrap_or_default(),
        // Sans parcours pièce (que du G53/G28/G30), `limits_text` ne dit rien : ces lignes demandent la course aussi.
        (t, _) if bounds.is_none() => match (a.prog_machine.first(), unchecked_text(&t)) {
            (Some(m), Some(why)) => format!("ligne {} : {why}", m.line + 1),
            _ => String::new(),
        },
        _ => String::new(),
    };
    [limits_text(&travel(a), bounds), machine]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Unités et mode absolu/relatif de GRBL lus dans une réponse à `$G`.
pub(super) fn grbl_modes(a: &mut App, words: &[String]) {
    for w in words {
        match w.as_str() {
            "G20" => a.grbl_inches = true,
            "G21" => a.grbl_inches = false,
            "G90" => a.grbl_relative = false,
            "G91" => a.grbl_relative = true,
            _ => {}
        }
    }
}

/// Le contrôle de course suppose G21 et G90 au départ : un programme qui bouge avant de les choisir tournerait dans le
/// mode laissé par le programme précédent (G20 reste après M30) ou par la console.
pub(super) fn modes_text((units, distance): (bool, bool), inches: bool, relative: bool) -> String {
    let mut out = Vec::new();
    if units && inches {
        out.push("Unités : GRBL est resté en pouces (G20) et le programme ne choisit pas ses unités avant de bouger. Tape G21 dans la console, ou ajoute G21 en tête du programme.");
    }
    if distance && relative {
        out.push("Mode relatif : GRBL est resté en G91 et le programme ne choisit pas G90 avant de bouger. Tape G90 dans la console, ou ajoute G90 en tête du programme.");
    }
    out.join("\n")
}

/// Avertissement de course affiché et vérifié avant de lancer ou de reprendre. Pendant un changement d'outil aussi :
/// le zéro Z du nouvel outil peut faire sortir le programme de la course.
pub(super) fn travel_warning(a: &App, suspended: bool) -> String {
    match (a.job_running, suspended) {
        (true, true) => travel_problem(a),
        (true, false) => String::new(),
        (false, _) => limits_problem(a),
    }
}

/// Le contrôle de course se fait avec le décalage du repère actif : un programme qui passe dans un autre repère
/// usinerait ailleurs que ce qui a été vérifié.
pub(super) fn wcs_text(used: &[String], active: &str) -> String {
    let other: Vec<&str> = used.iter().map(String::as_str).filter(|w| *w != active).collect();
    if active.is_empty() || other.is_empty() {
        return String::new();
    }
    format!(
        "Repère : le programme passe en {} alors que le repère actif est {active}. Choisis ce repère en haut de l'écran et fais-y tes zéros, ou retire la ligne du programme.",
        other.join(", ")
    )
}

/// Un redémarrage de GRBL (reconnexion, STOP) remet le repère G54 : les zéros faits dans un autre ne valent plus,
/// même pour un programme qui ne nomme aucun repère.
pub(super) fn wcs_reset_text(lost: &str, active: &str) -> String {
    if lost.is_empty() || active.is_empty() || lost == active {
        return String::new();
    }
    format!(
        "Repère : GRBL a redémarré et est revenu en {active} (tu étais en {lost}). Choisis le repère en haut de l'écran avant de lancer."
    )
}

/// Donnée pas encore reçue, ou origine pas faite : le contrôle est impossible pour l'instant.
fn unchecked_text(travel: &Travel) -> Option<&'static str> {
    match travel {
        Travel::NoRange => Some(
            "Course machine pas reçue ($130 à $132) : contrôle des limites impossible. Attends quelques secondes, puis vérifie ces lignes dans Machine, Réglages GRBL ($$).",
        ),
        Travel::NoHomingSetting => Some(
            "Réglage de prise d'origine pas reçu ($22) : contrôle des limites impossible. Attends quelques secondes, puis vérifie cette ligne dans Machine, Réglages GRBL ($$).",
        ),
        Travel::NoOffset => Some(
            "Décalage du zéro pièce pas reçu (WCO) : contrôle des limites impossible. Attends quelques secondes, sinon reconnecte la machine (page Machine).",
        ),
        Travel::NotHomed => Some(
            "Prise d'origine pas faite : impossible de vérifier que le programme reste dans la course. Fais l'origine (page Machine) avant de lancer.",
        ),
        Travel::NoHoming | Travel::Known(..) => None,
    }
}

pub(super) fn limits_text(travel: &Travel, bounds: Option<([f32; 3], [f32; 3])>) -> String {
    let Some((min, max)) = bounds else {
        return String::new();
    };
    if let Some(why) = unchecked_text(travel) {
        return why.into();
    }
    let Travel::Known(lo, hi) = travel else {
        return String::new();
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

/// Les lignes saisies et les macros ne sont pas contrôlées par rapport à la course (décision du 2026-12-11) : seules
/// les limites logicielles de GRBL les arrêtent. Vide tant que `$20` n'est pas lu, ou s'il vaut 1.
pub(super) fn soft_limits_text(settings: &BTreeMap<u32, String>) -> String {
    match settings.get(&20).map(|v| v.trim()) {
        Some("0") => "Limites logicielles de GRBL coupées ($20=0) : les commandes saisies et les macros ne sont pas contrôlées par rapport à la course. Voir le manuel pour les activer.".into(),
        _ => String::new(),
    }
}

/// Avec `$13=1`, GRBL donne les positions en pouces : course, coupe des jogs et palpages les liraient en mm.
pub(super) fn inch_report_text(settings: &BTreeMap<u32, String>) -> String {
    match settings.get(&13).map(|v| v.trim()) {
        Some("1") => "Positions rapportées en pouces ($13=1) : l'écran travaille en mm. Remets $13=0 (console : $13=0) avant de lancer.".into(),
        _ => String::new(),
    }
}

pub(super) fn job_info(a: &App) -> String {
    match a.est.first() {
        Some(&t) if t > 0.0 => format!("{}  ·  durée ≈ {}", a.job_summary, fmt_estimate(t)),
        _ => a.job_summary.clone(),
    }
}

pub(super) fn resume_file() -> PathBuf {
    settings::config_dir().join("reprise.txt")
}

pub(super) use crate::job::files::text_hash;

/// `hash` : empreinte du fichier, pour ne pas proposer la ligne dans un fichier régénéré sous le même nom.
pub(super) fn save_resume(path: &Path, line: usize, hash: u64) {
    let _ = std::fs::create_dir_all(settings::config_dir());
    let text = format!("fichier={}\nligne={line}\nempreinte={hash:016x}\n", path.display());
    let _ = settings::write_atomic(&resume_file(), &text);
}

pub(super) fn clear_resume() {
    let _ = std::fs::remove_file(resume_file());
}

pub(super) fn load_resume() -> Option<(PathBuf, usize, Option<u64>)> {
    parse_resume(&std::fs::read_to_string(resume_file()).ok()?)
}

/// Fichier, ligne et empreinte ; un point enregistré avant l'empreinte n'en a pas.
pub(super) fn parse_resume(text: &str) -> Option<(PathBuf, usize, Option<u64>)> {
    let mut file = None;
    let mut line = None;
    let mut hash = None;
    for l in text.lines() {
        if let Some(v) = l.strip_prefix("fichier=") {
            file = Some(PathBuf::from(v));
        }
        if let Some(v) = l.strip_prefix("ligne=") {
            line = v.trim().parse().ok();
        }
        if let Some(v) = l.strip_prefix("empreinte=") {
            hash = u64::from_str_radix(v.trim(), 16).ok();
        }
    }
    Some((file?, line?, hash))
}

#[derive(Debug, PartialEq)]
pub(super) enum ResumeOffer {
    None,
    Line(usize),
    /// Même chemin, contenu différent.
    Changed,
}

/// Reprise proposée au chargement du fichier `path` d'empreinte `hash`.
pub(super) fn resume_offer(
    pending: Option<&(PathBuf, usize)>,
    saved_hash: Option<u64>,
    path: &Path,
    hash: u64,
) -> ResumeOffer {
    // Chemin relatif depuis la liste de l'écran, canonique depuis le web ou l'historique : même fichier.
    match pending {
        Some((p, l)) if super::file_list::same_file(p, path) => match saved_hash {
            Some(h) if h != hash => ResumeOffer::Changed,
            _ => ResumeOffer::Line(*l),
        },
        _ => ResumeOffer::None,
    }
}

pub(super) fn load_file(ui: &AppWindow, a: &mut App, path: PathBuf) -> Result<(), String> {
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
        if let Some(n) = grbl::system_command_line(&text) {
            return Err(format!(
                "Ligne {n} du fichier : commande $ (origine, déverrouillage…) interdite dans un programme. Retire-la et fais-la depuis l'écran."
            ));
        }
        if let Some((n, g)) = gcode::origin_change_line(&text) {
            return Err(format!(
                "Ligne {n} du fichier : {} déplace l'origine pièce en cours de programme, le contrôle de course ne peut pas le suivre. Retire-la et fais le zéro depuis l'écran.",
                gcode::g_word(g)
            ));
        }
        if let Some(n) = gcode::relative_tool_change_line(&text) {
            return Err(format!(
                "Ligne {n} du fichier : changement d'outil (M6) dans un programme en relatif (G91), la reprise ne saurait pas où repartir. Régénère le fichier en absolu (G90) en FAO."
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
    a.cut_zone = a.tp.cut_bounds();
    a.prog_wcs = gcode::wcs_used(&lines);
    a.prog_machine = gcode::machine_moves(&lines);
    a.prog_open_modes = gcode::open_modes(&lines);
    ui.set_loaded_info(job_info(a).into());
    ui.set_progress_left(format!("≈ {}", fmt_estimate(a.est[0])).into());
    a.job_hash = text_hash(&text);
    a.resume_hint = match resume_offer(a.pending_resume.as_ref(), a.resume_hash, &path, a.job_hash) {
        ResumeOffer::Line(l) => Some(l),
        ResumeOffer::Changed => {
            set_msg(
                ui,
                &format!("{name} a changé depuis l'interruption : choisis toi-même la ligne de reprise"),
                true,
            );
            None
        }
        ResumeOffer::None => None,
    };
    // Canonique : le web compare ce chemin à celui du dossier qu'il affiche.
    a.job_path = Some(path.canonicalize().unwrap_or(path));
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

/// La défonceuse de la 4040-PRO MAX a son propre interrupteur : le M5 envoyé au M6 ne l'arrête pas.
pub(super) fn tool_change_text(tool: Option<u32>, line: usize) -> String {
    let t = tool.map(|t| format!("T{t}")).unwrap_or_else(|| "suivant".into());
    format!(
        "Changement d'outil ({t}) à la ligne {line}. Coupe la défonceuse à son interrupteur : l'écran ne l'arrête pas. Remonte Z, change la fraise, refais le palpage Z (onglet Palpage), rallume la défonceuse, puis Reprendre (en haut)."
    )
}
