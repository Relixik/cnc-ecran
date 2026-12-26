//! Screen side of the PCB autoleveling: probing runs (grid, flatness check), the height map they produce, and
//! the leveled job. Probing runs go through the link as jobs, so STOP, the alarms and the guards apply.

use std::path::PathBuf;

use crate::job::program;
use crate::job::toolpath::{self, Toolpath};
use crate::leveling::heightmap::{self, DEPTH, Grid, HOP, LEVEL_LIMIT, Map, SAFE, SPREAD_WARN, TOUCHES};
use crate::leveling::level::{self, Leveled};
use crate::settings::{self, fmt_num};

use super::format::{fmt_ago, unix_now};
use super::job::{inch_report_text, limits_text, travel};
use super::{App, Travel};

pub enum RunKind {
    Grid(Grid),
    /// Front left, front right, back right, back left, centre.
    Flatness,
}

pub struct ProbeRun {
    pub kind: RunKind,
    pub contacts: Vec<[f64; 3]>,
    pub points: usize,
}

pub fn map_path() -> PathBuf {
    settings::config_dir().join("carte-hauteurs.json")
}

/// The map, when it was measured under the current X/Y origin.
pub fn valid_map(a: &App) -> Option<&Map> {
    let wco = [a.wco.x, a.wco.y];
    a.map.as_ref().filter(|m| a.has_wco && m.matches(wco))
}

const OUTSIDE_MAP: &str =
    "Fraise hors de la carte de hauteurs : place-la au-dessus du PCB, ou efface la carte (Palpage › Autonivelage)";

/// Work Z the surface under the tool has in the map's frame: a Z zero made here must use it, or the map no longer
/// matches the zero. 0 without a valid map.
pub fn surface_offset(a: &App) -> Result<f64, String> {
    let Some(m) = valid_map(a) else { return Ok(0.0) };
    let w = a.wpos.ok_or("Position de la fraise inconnue")?;
    let (x, y) = (f64::from(w[0]), f64::from(w[1]));
    if !m.contains(x, y) {
        return Err(OUTSIDE_MAP.into());
    }
    Ok(m.at(x, y))
}

/// GRBL (re)started: its first work offset tells whether the reset moved Z0.
pub fn on_reset(a: &mut App) {
    a.wco_z_at_reset = a.last_wco_z;
}

/// Work offset Z reported. A reset clears G92 and G43.1, so a Z that moved across it means the grid zero was made
/// under one of them: Z0 is no longer in the map's frame, while the X/Y origin that validates the map stayed. The
/// map goes; a work system switched back to G54 is told apart by `wcs_lost`.
pub fn on_wco(a: &mut App, z: f64) -> Option<String> {
    a.last_wco_z = Some(z);
    let before = a.wco_z_at_reset.take()?;
    let moved = z - before;
    if moved.abs() <= 0.01 || a.map.is_none() || !a.wcs_lost.is_empty() {
        return None;
    }
    a.map = None;
    a.level_on = false;
    let _ = std::fs::remove_file(map_path());
    Some(format!(
        "Carte d'autonivelage effacée : au redémarrage de GRBL, le zéro Z a bougé de {:.3} mm (décalage G92 ou G43.1 perdu). Refais le zéro Z puis la grille.",
        moved.abs()
    ))
}

/// What a Z zero adds for the map (`surface`, from `surface_offset`): shown at the zero, since a map of another PCB
/// clamped at the same place would shift it unseen. Empty when nothing is added.
pub fn map_note(a: &App, surface: f64) -> String {
    match valid_map(a) {
        Some(m) if surface != 0.0 => format!(
            "carte d'autonivelage : {surface:+.3} mm ici, mesurée {}",
            fmt_ago(unix_now().saturating_sub(m.time))
        ),
        _ => String::new(),
    }
}

/// `surface_offset` for a zero of X (`x`), Y (`y`) and Z here: 0 when zeroing X/Y moves the origin, since the map
/// then no longer holds.
pub fn zero_surface(a: &App, x: bool, y: bool) -> Result<f64, String> {
    let w = a.wpos.unwrap_or_default().map(f64::from);
    let wco = [
        a.wco.x + if x { w[0] } else { 0.0 },
        a.wco.y + if y { w[1] } else { 0.0 },
    ];
    if valid_map(a).is_some_and(|m| m.matches(wco)) {
        surface_offset(a)
    } else {
        Ok(0.0)
    }
}

/// Cutting zone of the loaded program, widened by the margin.
fn zone(a: &App) -> Result<([f64; 2], [f64; 2]), String> {
    if a.job.is_none() {
        return Err(crate::actions::NO_PCB.into());
    }
    let (lo, hi) = a
        .cut_zone
        .ok_or("Le programme ne descend jamais sous Z0 : rien à palper")?;
    let m = a.settings.grid_margin;
    Ok(([lo[0] - m, lo[1] - m], [hi[0] + m, hi[1] + m]))
}

pub fn grid(a: &App) -> Result<Grid, String> {
    let (lo, hi) = zone(a)?;
    Ok(Grid::over(lo, hi, 0.0, a.settings.grid_step))
}

/// Probing program of `points`, checked against the machine travel like a job.
fn program(a: &App, points: &[[f64; 2]], zero_first: bool) -> Result<Vec<String>, String> {
    let inches = inch_report_text(&a.grbl_settings);
    if !inches.is_empty() {
        return Err(inches);
    }
    let w = a.wpos.ok_or("Position de la fraise inconnue")?;
    let lo = points
        .iter()
        .fold([f64::MAX; 2], |m, q| [m[0].min(q[0]), m[1].min(q[1])]);
    let hi = points
        .iter()
        .fold([f64::MIN; 2], |m, q| [m[0].max(q[0]), m[1].max(q[1])]);
    // The grid zero shifts the frame by the first contact, anywhere between the start height and -DEPTH: the points
    // after it go `LEVEL_LIMIT + 0.2` under that, and the end goes `SAFE` above it.
    let start = SAFE.max(f64::from(w[2]));
    let (down, up) = if zero_first {
        (DEPTH + DEPTH.min(LEVEL_LIMIT + 0.2), SAFE)
    } else {
        (DEPTH, HOP)
    };
    if let Travel::Known(_, top) = travel(a)
        && start + up > f64::from(top[2]) + 0.01
    {
        return Err(format!(
            "Fraise trop haute pour palper : la fin peut remonter {} mm au-dessus du départ. Descends-la sous Z{:.1} avant de lancer.",
            fmt_num(up),
            f64::from(top[2]) - up
        ));
    }
    let bounds = (
        [lo[0] as f32, lo[1] as f32, -down as f32],
        [hi[0] as f32, hi[1] as f32, (start + up) as f32],
    );
    let problem = limits_text(&travel(a), Some(bounds));
    if !problem.is_empty() {
        return Err(problem);
    }
    Ok(heightmap::probe_program(points, f64::from(w[2]), zero_first))
}

/// The cutting zone from where the bit is now: a G91 program cuts from there, as the leveling reads it.
fn cut_zone_from_here(a: &mut App) {
    if let (Some((_, lines)), Some(w)) = (&a.job, a.wpos) {
        a.cut_zone = toolpath::parse_from(lines, w).cut_bounds();
    }
}

/// Program of the grid probing. The old map stays until it starts (`on_start`): a refused start moves nothing.
pub fn start_grid(a: &mut App) -> Result<Vec<String>, String> {
    cut_zone_from_here(a);
    let g = grid(a)?;
    // A program the leveling refuses (arcs…) is refused now, not after the probing moved Z0.
    if let (Some((_, lines)), Some(w)) = (&a.job, a.wpos) {
        let flat = Map {
            grid: g,
            h: vec![0.0; g.len()],
            wco: [a.wco.x, a.wco.y],
            time: 0,
        };
        level::apply(lines, &flat, w.map(f64::from)).map_err(|e| refused(a, e))?;
    }
    let points: Vec<[f64; 2]> = g.order().into_iter().map(|(i, j)| g.point(i, j)).collect();
    let prog = program(a, &points, true)?;
    a.probe_run = Some(ProbeRun {
        kind: RunKind::Grid(g),
        contacts: Vec::new(),
        points: points.len(),
    });
    Ok(prog)
}

pub fn start_flatness(a: &mut App) -> Result<Vec<String>, String> {
    cut_zone_from_here(a);
    let (lo, hi) = zone(a)?;
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    let points = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]], mid];
    let prog = program(a, &points, false)?;
    a.flat_text = String::new();
    a.probe_run = Some(ProbeRun {
        kind: RunKind::Flatness,
        contacts: Vec::new(),
        points: points.len(),
    });
    Ok(prog)
}

/// A probing started: a grid sets Z0 on its new reference point, so the old map goes.
pub fn on_start(a: &mut App) {
    if let Some(ProbeRun {
        kind: RunKind::Grid(_), ..
    }) = a.probe_run
    {
        a.map = None;
        a.level_on = false;
        let _ = std::fs::remove_file(map_path());
    }
}

/// Records a contact of the running probing; false when no probing runs.
pub fn on_probe(a: &mut App, p: [f64; 3], touched: bool) -> bool {
    let Some(run) = a.probe_run.as_mut() else { return false };
    if touched {
        run.contacts.push(p);
    }
    true
}

/// End of a probing run (`Err`: aborted); returns the message and whether it is an error.
pub fn finish(a: &mut App, end: Result<(), String>) -> (String, bool) {
    let Some(run) = a.probe_run.take() else {
        return (String::new(), false);
    };
    let what = match run.kind {
        RunKind::Grid(_) => "Palpage de la grille",
        RunKind::Flatness => "Contrôle de planéité",
    };
    if let Err(why) = end {
        let after = match run.kind {
            RunKind::Grid(_) => " Aucune carte : le zéro Z a pu changer, refais-le avant d'usiner.",
            RunKind::Flatness => "",
        };
        return (format!("{what} interrompu : {why}.{after}"), true);
    }
    let per = TOUCHES;
    match run.kind {
        RunKind::Grid(g) => match Map::from_probes(g, &run.contacts, [a.wco.x, a.wco.y], unix_now()) {
            Ok(m) => {
                let saved = m.save(&map_path());
                let warn = m.spread() > SPREAD_WARN;
                let text = format!(
                    "Carte prête : {} points, écart {:.3} mm{}. Active l'autonivelage pour l'appliquer.{}",
                    g.len(),
                    m.spread(),
                    if warn {
                        " (plaque voilée : vérifie sa fixation)"
                    } else {
                        ""
                    },
                    saved
                        .err()
                        .map(|e| format!(" Carte non enregistrée : {e}"))
                        .unwrap_or_default()
                );
                a.map = Some(m);
                (text, warn)
            }
            Err(e) => (format!("{what} : {e}"), true),
        },
        RunKind::Flatness if run.contacts.len() != run.points * per => (
            format!(
                "{what} : {} contacts reçus pour {} points",
                run.contacts.len() / per,
                run.points
            ),
            true,
        ),
        RunKind::Flatness => {
            let z: Vec<f64> = run.contacts.chunks(per).map(|c| c[per - 1][2]).collect();
            let names = [
                "avant gauche",
                "avant droit",
                "arrière droit",
                "arrière gauche",
                "centre",
            ];
            let parts: Vec<String> = names
                .iter()
                .zip(&z)
                .map(|(n, v)| format!("{n} {:+.3}", v - z[0]))
                .collect();
            let (lo, hi) = z.iter().fold((f64::MAX, f64::MIN), |(l, h), &v| (l.min(v), h.max(v)));
            let spread = hi - lo;
            let verdict = if spread > SPREAD_WARN {
                "à surveiller"
            } else {
                "plaque plane"
            };
            a.flat_text = format!("{}\nÉcart {spread:.3} mm : {verdict}", parts.join("  ·  "));
            (
                format!("{what} : écart {spread:.3} mm, {verdict}"),
                spread > SPREAD_WARN,
            )
        }
    }
}

/// A refusal of `level::apply`, with the line numbered as in the file.
fn refused(a: &App, (i, why): (usize, String)) -> String {
    format!(
        "Autonivelage impossible, ligne {} {why}",
        program::file_line(&a.file_lines, i)
    )
}

/// The loaded program corrected by the map, checked against the machine travel.
/// The leveled program and its path (numbered by leveled line), once its travel is checked. The leveled program
/// holds up to ten times more lines: it is walked once.
pub fn leveled(a: &App, lines: &[String]) -> Result<(Leveled, Toolpath), String> {
    let map = valid_map(a).ok_or(
        "Autonivelage : la carte a été faite avec une autre origine X/Y. Refais la grille ou désactive l'autonivelage",
    )?;
    let w = a.wpos.ok_or("Position de la fraise inconnue")?;
    let lv = level::apply(lines, map, w.map(f64::from)).map_err(|e| refused(a, e))?;
    let tp = toolpath::parse_from(&lv.lines, w);
    let problem = limits_text(&travel(a), (!tp.is_empty()).then_some((tp.min, tp.max)));
    if !problem.is_empty() {
        return Err(problem);
    }
    Ok((lv, tp))
}

/// Texts of the autoleveling panel: zone, map, map state (0 none, 1 ok, 2 warning, 3 not usable), probing.
pub struct Panel {
    pub zone: String,
    pub map: String,
    pub kind: i32,
    pub run: String,
}

pub fn panel(a: &App) -> Panel {
    let zone = match grid(a) {
        Ok(g) => {
            let [w, h] = g.size();
            format!(
                "Zone {w:.1} × {h:.1} mm  ·  {} × {} = {} points  ·  ≈ {} min",
                g.nx,
                g.ny,
                g.len(),
                (heightmap::probe_seconds(g.len()) / 60.0).ceil()
            )
        }
        Err(e) => e,
    };
    let (map, kind) = match (&a.map, valid_map(a)) {
        (None, _) => ("Aucune carte".to_string(), 0),
        (Some(_), None) => (
            "Carte faite avec une autre origine X/Y (ou machine pas encore connectée) : inutilisable".to_string(),
            3,
        ),
        (Some(m), Some(_)) => {
            let (lo, hi) = m.range();
            let [w, h] = m.grid.size();
            let age = fmt_ago(unix_now().saturating_sub(m.time));
            let text = format!(
                "{} points sur {w:.0} × {h:.0} mm, {age}\nHauteurs de {lo:+.3} à {hi:+.3} mm, écart {:.3} mm{}",
                m.grid.len(),
                m.spread(),
                if m.spread() > SPREAD_WARN {
                    format!(" : plus de {} mm, vérifie la fixation", fmt_num(SPREAD_WARN))
                } else {
                    String::new()
                }
            );
            (text, if m.spread() > SPREAD_WARN { 2 } else { 1 })
        }
    };
    let run = match &a.probe_run {
        Some(r) => {
            format!(
                "Palpage : point {} / {}",
                (r.contacts.len() / TOUCHES + 1).min(r.points),
                r.points
            )
        }
        None => String::new(),
    };
    Panel { zone, map, kind, run }
}

/// Short line for the job page while the correction is on.
pub fn badge(a: &App) -> String {
    match (a.level_on, valid_map(a)) {
        (true, Some(m)) => format!(
            "Autonivelage actif : carte de {} points, écart {:.3} mm (Z corrigé sous Z{})",
            m.grid.len(),
            m.spread(),
            fmt_num(LEVEL_LIMIT)
        ),
        (true, None) => "Autonivelage actif mais carte inutilisable : le lancement sera refusé".into(),
        _ => String::new(),
    }
}
