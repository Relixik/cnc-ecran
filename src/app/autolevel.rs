//! Screen side of the PCB autoleveling: probing runs (grid, flatness check), the height map they produce, and
//! the leveled job. Probing runs go through the link as jobs, so STOP, the alarms and the guards apply.

use std::path::PathBuf;

use crate::job::toolpath;
use crate::leveling::heightmap::{self, Grid, LEVEL_LIMIT, Map, ProbeParams, SPREAD_WARN, TOUCHES};
use crate::leveling::level::{self, Leveled};
use crate::settings::{self, fmt_num};

use super::App;
use super::format::{fmt_ago, unix_now};
use super::job::{limits_text, travel};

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
fn program(a: &App, points: &[[f64; 2]], p: &ProbeParams, zero_first: bool) -> Result<Vec<String>, String> {
    let w = a.wpos.ok_or("Position de la fraise inconnue")?;
    let lo = points
        .iter()
        .fold([f64::MAX; 2], |m, q| [m[0].min(q[0]), m[1].min(q[1])]);
    let hi = points
        .iter()
        .fold([f64::MIN; 2], |m, q| [m[0].max(q[0]), m[1].max(q[1])]);
    let bounds = (
        [lo[0] as f32, lo[1] as f32, -p.depth as f32],
        [hi[0] as f32, hi[1] as f32, (p.safe as f32).max(w[2])],
    );
    let problem = limits_text(&travel(a), Some(bounds));
    if !problem.is_empty() {
        return Err(problem);
    }
    Ok(heightmap::probe_program(points, p, f64::from(w[2]), zero_first))
}

/// Starts the grid probing: the old map goes, since the probing sets Z0 on the new reference point.
pub fn start_grid(a: &mut App) -> Result<Vec<String>, String> {
    let g = grid(a)?;
    let points: Vec<[f64; 2]> = g.order().into_iter().map(|(i, j)| g.point(i, j)).collect();
    let prog = program(a, &points, &ProbeParams::default(), true)?;
    a.map = None;
    a.level_on = false;
    let _ = std::fs::remove_file(map_path());
    a.probe_run = Some(ProbeRun {
        kind: RunKind::Grid(g),
        contacts: Vec::new(),
        points: points.len(),
    });
    Ok(prog)
}

pub fn start_flatness(a: &mut App) -> Result<Vec<String>, String> {
    let (lo, hi) = zone(a)?;
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    let points = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]], mid];
    let prog = program(a, &points, &ProbeParams::default(), false)?;
    a.flat_text = String::new();
    a.probe_run = Some(ProbeRun {
        kind: RunKind::Flatness,
        contacts: Vec::new(),
        points: points.len(),
    });
    Ok(prog)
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

/// The loaded program corrected by the map, checked against the machine travel.
pub fn leveled(a: &App, lines: &[String]) -> Result<Leveled, String> {
    let map = valid_map(a).ok_or(
        "Autonivelage : la carte a été faite avec une autre origine X/Y. Refais la grille ou désactive l'autonivelage",
    )?;
    let w = a.wpos.ok_or("Position de la fraise inconnue")?;
    let lv = level::apply(lines, map, w.map(f64::from)).map_err(|e| format!("Autonivelage impossible, {e}"))?;
    let tp = toolpath::parse_from(&lv.lines, w);
    let problem = limits_text(&travel(a), (!tp.is_empty()).then_some((tp.min, tp.max)));
    if !problem.is_empty() {
        return Err(problem);
    }
    Ok(lv)
}

/// Texts of the autoleveling panel: zone, map, map state (0 none, 1 ok, 2 warning, 3 not usable), probing.
pub struct Panel {
    pub zone: String,
    pub map: String,
    pub kind: i32,
    pub run: String,
}

pub fn panel(a: &App) -> Panel {
    let params = ProbeParams::default();
    let zone = match grid(a) {
        Ok(g) => {
            let [w, h] = g.size();
            format!(
                "Zone {w:.1} × {h:.1} mm  ·  {} × {} = {} points  ·  ≈ {} min",
                g.nx,
                g.ny,
                g.len(),
                (heightmap::probe_seconds(g.len(), &params) / 60.0).ceil()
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
