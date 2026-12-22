//! Parcours d'outil : lecture du G-code en segments 3D et rendu fil de fer
//! (projection orthographique, tracé anti-crénelé) dans une image RGB.
//! Pas de GPU : tout est calculé au processeur, assez vite pour le CB1.

use crate::job::gcode::{Tracker, code, words};
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seg {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub rapid: bool,
    /// Index de la ligne du programme (même numérotation que l'envoi du job).
    pub line: u32,
    /// Vitesse d'avance programmée (mm/min), 0 pour un déplacement rapide.
    pub feed: f32,
}

/// Réglages GRBL dont dépend la durée d'un parcours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kinematics {
    /// Vitesses max par axe ($110-$112, mm/min).
    pub rates: [f32; 3],
    /// Accélérations par axe ($120-$122, mm/s²).
    pub accel: [f32; 3],
    /// Déviation de jonction ($11, mm) : fixe la vitesse de passage dans un angle.
    pub junction: f32,
    /// Tolérance d'arc ($12, mm) : longueur des cordes qui remplacent un G2/G3.
    pub arc: f32,
}

impl Default for Kinematics {
    /// Valeurs lues sur une 4040-PRO MAX, en attendant `$$`.
    fn default() -> Self {
        Kinematics {
            rates: [2000.0; 3],
            accel: [20.0; 3],
            junction: 0.01,
            arc: 0.002,
        }
    }
}

/// Limite par axe ramenée sur la direction `u` (`limit_value_by_axis_maximum` de GRBL).
fn along(u: [f32; 3], limits: [f32; 3]) -> f32 {
    (0..3)
        .filter(|&k| u[k].abs() > 1e-6)
        .map(|k| limits[k] / u[k].abs())
        .fold(f32::MAX, f32::min)
}

/// Segment non nul vu par le planificateur de GRBL : index, direction, longueur (mm), vitesse visée (mm/s) et
/// accélération (mm/s²).
struct Block {
    i: usize,
    u: [f32; 3],
    len: f32,
    v: f32,
    a: f32,
}

impl Block {
    fn new(i: usize, s: &Seg, kin: &Kinematics) -> Option<Block> {
        let d = [s.b[0] - s.a[0], s.b[1] - s.a[1], s.b[2] - s.a[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len < 1e-6 {
            return None;
        }
        let u = d.map(|x| x / len);
        let vmax = along(u, kin.rates) / 60.0;
        let v = if s.rapid || s.feed <= 0.0 {
            vmax
        } else {
            (s.feed / 60.0).min(vmax)
        };
        Some(Block {
            i,
            u,
            len,
            v: v.max(0.01),
            a: along(u, kin.accel).max(1.0),
        })
    }
}

/// Carré de la vitesse permise dans l'angle entre deux segments (`plan_buffer_line` de GRBL 1.1). `same_arc` : les
/// deux sont des cordes du même G2/G3, que GRBL redécoupe selon `$12`, plus finement que l'affichage.
fn corner_speed2(p: &Block, c: &Block, same_arc: bool, kin: &Kinematics) -> f32 {
    let cos = -(p.u[0] * c.u[0] + p.u[1] * c.u[1] + p.u[2] * c.u[2]);
    if cos > 0.999_999 {
        return 0.0;
    }
    if cos < -0.999_999 {
        return f32::MAX;
    }
    let j = [c.u[0] - p.u[0], c.u[1] - p.u[1], c.u[2] - p.u[2]];
    let jl = (j[0] * j[0] + j[1] * j[1] + j[2] * j[2]).sqrt();
    let acc = along(j.map(|x| x / jl), kin.accel).max(1.0);
    if same_arc {
        // Rayon = corde / angle ; la formule de GRBL se réduit à a·r·$11/$12 pour des cordes de flèche $12.
        let radius = p.len.min(c.len) / (-cos).acos();
        return acc * radius * kin.junction / kin.arc.max(1e-4);
    }
    let sin_half = (0.5 * (1.0 - cos)).sqrt();
    acc * kin.junction * sin_half / (1.0 - sin_half)
}

#[derive(Default)]
pub struct Toolpath {
    pub segs: Vec<Seg>,
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// Longueur cumulée au début de chaque segment (pour l'avancement en %).
    pub cum: Vec<f32>,
    /// Temporisations G4 : segment qui suit l'arrêt, et secondes.
    pub dwells: Vec<(usize, f32)>,
}

impl Toolpath {
    pub fn is_empty(&self) -> bool {
        self.segs.is_empty()
    }

    /// Bornes X/Y (min, max) des trajets de coupe (sous Z0), arcs compris par leurs segments. Un segment qui
    /// traverse Z0 (plongée ou dégagement en diagonale) ne compte que jusqu'à son passage à Z0.
    pub fn cut_bounds(&self) -> Option<([f64; 2], [f64; 2])> {
        let mut b: Option<([f64; 2], [f64; 2])> = None;
        for s in self.segs.iter().filter(|s| s.a[2] < 0.0 || s.b[2] < 0.0) {
            for (p, q) in [(s.a, s.b), (s.b, s.a)] {
                let p = p.map(f64::from);
                let q = q.map(f64::from);
                let t = if p[2] < 0.0 { 0.0 } else { p[2] / (p[2] - q[2]) };
                let p = [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])];
                let (lo, hi) = b.get_or_insert((p, p));
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        b
    }

    /// Fraction du trajet total parcourue au début du segment `i`.
    pub fn fraction(&self, i: usize) -> f32 {
        let total = self.cum.last().copied().unwrap_or(0.0);
        if total <= 0.0 {
            0.0
        } else {
            self.cum[i.min(self.cum.len() - 1)] / total
        }
    }

    /// Durée estimée (secondes) du segment `from` jusqu'à la fin.
    #[cfg(test)]
    pub fn estimate(&self, from: usize, kin: &Kinematics) -> f32 {
        self.remaining_times(kin)[from.min(self.segs.len())]
    }

    /// Temps restant estimé (s) à partir de chaque segment ; `len() == segs.len() + 1`.
    /// Même calcul que le planificateur de GRBL : vitesse limitée dans chaque angle, puis par la distance qu'il faut
    /// pour freiner et pour accélérer, sur tout le parcours. À garder identique à `duration` de `web/gcode.js`.
    pub fn remaining_times(&self, kin: &Kinematics) -> Vec<f32> {
        let n = self.segs.len();
        let blocks: Vec<Block> = self
            .segs
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Block::new(i, s, kin))
            .collect();
        // Carré de la vitesse à l'entrée de chaque bloc ; nulle au départ, à la fin et après un G4.
        let mut v2 = vec![0.0f32; blocks.len() + 1];
        let mut dwells = self.dwells.iter().peekable();
        for k in 1..blocks.len() {
            let (p, c) = (&blocks[k - 1], &blocks[k]);
            let mut stop = false;
            while let Some(d) = dwells.next_if(|d| d.0 <= c.i) {
                stop |= d.0 > p.i;
            }
            if !stop {
                let same_arc = self.segs[p.i].line == self.segs[c.i].line;
                v2[k] = corner_speed2(p, c, same_arc, kin).min(p.v * p.v).min(c.v * c.v);
            }
        }
        for k in (0..blocks.len()).rev() {
            v2[k] = v2[k].min(v2[k + 1] + 2.0 * blocks[k].a * blocks[k].len);
        }
        // Temps propre à chaque segment, G4 qui le précède compris.
        let mut t = vec![0.0f64; n + 1];
        for (k, b) in blocks.iter().enumerate() {
            let reach = 2.0 * b.a * b.len;
            v2[k + 1] = v2[k + 1].min(v2[k] + reach);
            let top = b.v.min(((reach + v2[k] + v2[k + 1]) / 2.0).sqrt());
            let ramps = (2.0 * top - v2[k].sqrt() - v2[k + 1].sqrt()) / b.a;
            let cruise = b.len - (2.0 * top * top - v2[k] - v2[k + 1]) / (2.0 * b.a);
            t[b.i] = f64::from(ramps + cruise.max(0.0) / top);
        }
        for &(i, s) in &self.dwells {
            t[i.min(n)] += f64::from(s);
        }
        let mut left = 0.0;
        let mut out = vec![0.0f32; n + 1];
        for i in (0..=n).rev() {
            left += t[i];
            out[i] = left as f32;
        }
        out
    }

    /// Segment en cours d'exécution : le premier, à partir de `from`, qui passe par la
    /// position de la fraise, parmi les lignes déjà envoyées (`< sent`).
    pub fn locate(&self, p: [f32; 3], from: usize, sent: usize) -> Option<usize> {
        self.segs
            .iter()
            .enumerate()
            .skip(from)
            .take_while(|(_, s)| (s.line as usize) < sent)
            .find(|(_, s)| dist_to_seg(p, s.a, s.b) < 0.05)
            .map(|(i, _)| i)
    }
}

fn dist_to_seg(p: [f32; 3], a: [f32; 3], b: [f32; 3]) -> f32 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let l2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    let t = if l2 > 0.0 {
        ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let d = [ap[0] - ab[0] * t, ap[1] - ab[1] * t, ap[2] - ab[2] * t];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Lit des lignes déjà nettoyées (`grbl::clean_gcode_line`).
#[cfg(test)]
pub fn parse(lines: &[String]) -> Toolpath {
    parse_from(lines, [0.0; 3])
}

/// Comme `parse`, en partant de la position actuelle de la fraise (repère pièce).
pub fn parse_from(lines: &[String], start: [f32; 3]) -> Toolpath {
    let mut segs = Vec::new();
    let mut dwells = Vec::new();
    let mut t = Tracker::new(start.map(f64::from));
    // Étendue calculée seulement sur les axes déjà programmés : la position de départ
    // (fraise garée loin de la pièce) ne doit pas fausser le cadrage.
    let mut known = [false; 3];
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];

    for (n, l) in lines.iter().enumerate() {
        let before = t.pos;
        if let Some(s) = dwell(l) {
            dwells.push((segs.len(), s));
        }
        // G10/G28/G30/G53/G92 et G80 ne font pas de trajet pièce (voir `Tracker::step`).
        let Some(m) = t.step(l) else { continue };
        if (382..=385).contains(&m.motion) {
            // Palpage : la fraise s'arrête au contact, inconnu ici. Sans contact, elle va jusqu'à la cible : les
            // bornes (contrôle de course) la comptent.
            for (c, _) in words(l) {
                if matches!(c, b'X' | b'Y' | b'Z') {
                    known[(c - b'X') as usize] = true;
                }
            }
            for k in (0..3).filter(|&k| known[k]) {
                min[k] = min[k].min(m.to[k] as f32);
                max[k] = max[k].max(m.to[k] as f32);
            }
            t.pos = before;
            continue;
        }
        let scale = if t.modal.inches { 25.4 } else { 1.0 };
        let mut off = [0.0f64; 3];
        let mut r = None;
        for (c, v) in words(l) {
            match c {
                b'X' | b'Y' | b'Z' => known[(c - b'X') as usize] = true,
                b'I' | b'J' | b'K' => off[(c - b'I') as usize] = v * scale,
                b'R' => r = Some(v * scale),
                _ => {}
            }
        }
        let feed = t.modal.feed.unwrap_or(0.0) as f32;
        // Plan d'arc (G17/G18/G19) : axes du plan puis axe linéaire, comme GRBL.
        let plane = match t.modal.plane {
            180 => (2, 0, 1),
            190 => (1, 2, 0),
            _ => (0, 1, 2),
        };
        let line = n as u32;
        let first = segs.len();
        match m.motion {
            20 | 30 => arc(&mut segs, m.from, m.to, off, r, m.motion == 20, plane, line, feed),
            mo => segs.push(Seg {
                a: f3(m.from),
                b: f3(m.to),
                rapid: mo == 0,
                line,
                feed: if mo == 0 { 0.0 } else { feed },
            }),
        }
        for s in &segs[first..] {
            for k in (0..3).filter(|&k| known[k]) {
                min[k] = min[k].min(s.b[k]);
                max[k] = max[k].max(s.b[k]);
            }
        }
    }

    let mut cum = Vec::with_capacity(segs.len() + 1);
    let mut acc = 0.0f32;
    for s in &segs {
        cum.push(acc);
        acc += ((s.b[0] - s.a[0]).powi(2) + (s.b[1] - s.a[1]).powi(2) + (s.b[2] - s.a[2]).powi(2)).sqrt();
    }
    cum.push(acc);
    let mut tp = Toolpath {
        segs,
        cum,
        dwells,
        ..Default::default()
    };
    if !tp.segs.is_empty() {
        for k in 0..3 {
            if min[k] > max[k] {
                min[k] = start[k];
                max[k] = start[k];
            }
        }
        tp.min = min;
        tp.max = max;
    }
    tp
}

/// Secondes d'une ligne `G4 P…`.
fn dwell(line: &str) -> Option<f32> {
    let w = words(line);
    w.iter().find(|(c, v)| *c == b'G' && code(*v) == 40)?;
    let s = w.iter().find(|(c, _)| *c == b'P')?.1 as f32;
    (s > 0.0).then_some(s)
}

fn f3(p: [f64; 3]) -> [f32; 3] {
    [p[0] as f32, p[1] as f32, p[2] as f32]
}

/// Arc G2/G3 découpé en petits segments (même calcul que GRBL, y compris le format R).
#[allow(
    clippy::too_many_arguments,
    reason = "mêmes paramètres que mc_arc de GRBL ; une structure ne ferait que les renommer"
)]
fn arc(
    segs: &mut Vec<Seg>,
    start: [f64; 3],
    end: [f64; 3],
    off: [f64; 3],
    r: Option<f64>,
    cw: bool,
    plane: (usize, usize, usize),
    line: u32,
    feed: f32,
) {
    let (a0, a1, lin) = plane;
    let mut o = [off[a0], off[a1]];
    if let Some(r) = r {
        let x = end[a0] - start[a0];
        let y = end[a1] - start[a1];
        let d = x.hypot(y);
        let h = 4.0 * r * r - x * x - y * y;
        if d == 0.0 || h < 0.0 {
            segs.push(Seg {
                a: f3(start),
                b: f3(end),
                rapid: false,
                line,
                feed,
            });
            return;
        }
        let mut k = -h.sqrt() / d;
        if !cw {
            k = -k;
        }
        // R négatif : l'arc de plus de 180°, comme GRBL.
        if r < 0.0 {
            k = -k;
        }
        o = [0.5 * (x - y * k), 0.5 * (y + x * k)];
    }
    let c = [start[a0] + o[0], start[a1] + o[1]];
    let (ru, rv) = (-o[0], -o[1]);
    let (tu, tv) = (end[a0] - c[0], end[a1] - c[1]);
    let mut sweep = (ru * tv - rv * tu).atan2(ru * tu + rv * tv);
    if cw {
        if sweep >= -1e-6 {
            sweep -= 2.0 * std::f64::consts::PI;
        }
    } else if sweep <= 1e-6 {
        sweep += 2.0 * std::f64::consts::PI;
    }
    let radius = ru.hypot(rv);
    let n = ((sweep.abs() * 36.0 / std::f64::consts::PI)
        .ceil()
        .max((sweep.abs() * radius / 1.0).ceil()) as usize)
        .clamp(1, 720);
    let ang0 = rv.atan2(ru);
    let mut prev = start;
    for i in 1..=n {
        let t = i as f64 / n as f64;
        let mut p = [0.0; 3];
        if i == n {
            p = end;
        } else {
            let a = ang0 + sweep * t;
            p[a0] = c[0] + radius * a.cos();
            p[a1] = c[1] + radius * a.sin();
            p[lin] = start[lin] + (end[lin] - start[lin]) * t;
        }
        segs.push(Seg {
            a: f3(prev),
            b: f3(p),
            rapid: false,
            line,
            feed,
        });
        prev = p;
    }
}

// ---------------------------------------------------------------------------
// Vue et rendu

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Rotation autour de Z (degrés).
    pub yaw: f32,
    /// 0 = vu de dessus, 90 = vu de face.
    pub pitch: f32,
    /// Pixels par millimètre.
    pub scale: f32,
    /// Point (mm, repère pièce) au centre de l'image.
    pub center: [f32; 3],
    /// Décalage écran en pixels.
    pub pan: [f32; 2],
}

impl Default for View {
    fn default() -> Self {
        View {
            yaw: -30.0,
            pitch: 55.0,
            scale: 1.0,
            center: [0.0; 3],
            pan: [0.0; 2],
        }
    }
}

pub const PRESETS: [(f32, f32); 3] = [(0.0, 0.0), (-30.0, 55.0), (0.0, 90.0)];

impl View {
    fn rot(&self) -> (f32, f32, f32, f32) {
        let (sy, cy) = (self.yaw * PI / 180.0).sin_cos();
        let (sp, cp) = (self.pitch * PI / 180.0).sin_cos();
        (sy, cy, sp, cp)
    }

    /// Coordonnées écran (avant mise à l'échelle) d'un point relatif au centre.
    fn project_raw(r: (f32, f32, f32, f32), p: [f32; 3]) -> (f32, f32) {
        let (sy, cy, sp, cp) = r;
        let x1 = p[0] * cy - p[1] * sy;
        let y1 = p[0] * sy + p[1] * cy;
        (x1, y1 * cp + p[2] * sp)
    }

    /// Cadre l'étendue donnée dans une image `w`×`h` avec l'orientation actuelle.
    pub fn fit(&mut self, min: [f32; 3], max: [f32; 3], w: f32, h: f32) {
        let c = [
            (min[0] + max[0]) / 2.0,
            (min[1] + max[1]) / 2.0,
            (min[2] + max[2]) / 2.0,
        ];
        let r = self.rot();
        let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for i in 0..8 {
            let p = [
                if i & 1 == 0 { min[0] } else { max[0] } - c[0],
                if i & 2 == 0 { min[1] } else { max[1] } - c[1],
                if i & 4 == 0 { min[2] } else { max[2] } - c[2],
            ];
            let (x, y) = Self::project_raw(r, p);
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x), hi.1.max(y));
        }
        let ex = (hi.0 - lo.0).max(1.0);
        let ey = (hi.1 - lo.1).max(1.0);
        self.scale = 0.88 * (w / ex).min(h / ey);
        // Centre exact de la projection (pas seulement du volume).
        let (mx, my) = ((lo.0 + hi.0) / 2.0, (lo.1 + hi.1) / 2.0);
        self.center = c;
        self.pan = [-mx * self.scale, my * self.scale];
    }
}

pub struct Scene<'a> {
    pub path: &'a Toolpath,
    /// Nombre de segments entièrement usinés (None : aucun usinage en cours ou fait).
    pub done: Option<usize>,
    pub tool: Option<[f32; 3]>,
    /// Course de la machine en repère pièce (min, max), si connue.
    pub envelope: Option<([f32; 3], [f32; 3])>,
}

// Jetons `path` et `ax-*` de DESIGN.md, recopiés à la main (mêmes valeurs que `Pal` et `web/app.css`).
const BG: [u8; 3] = [0x12, 0x14, 0x16];
const GRID: [u8; 3] = [0x4a, 0x50, 0x57];
const RAPID: [u8; 3] = [0x7a, 0x80, 0x87];
/// Vert : la partie déjà usinée est sûre ; les coupes à venir restent dans le bleu « en marche ».
const DONE: [u8; 3] = [0x7f, 0xd8, 0xa4];
const CUT_LOW: [u8; 3] = [0x1d, 0x5f, 0xbf];
const CUT_HIGH: [u8; 3] = [0x94, 0xbf, 0xff];
const TOOL: [u8; 3] = [0xff, 0xff, 0xff];
const AX: [[u8; 3]; 3] = [[0xe5, 0x48, 0x4d], [0x3d, 0xb4, 0x6d], [0x3b, 0x8b, 0xeb]];

struct Canvas {
    buf: SharedPixelBuffer<Rgb8Pixel>,
    w: i32,
    h: i32,
}

impl Canvas {
    fn new(w: u32, h: u32) -> Self {
        let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
        for p in buf.make_mut_slice() {
            *p = Rgb8Pixel {
                r: BG[0],
                g: BG[1],
                b: BG[2],
            };
        }
        Canvas {
            buf,
            w: w as i32,
            h: h as i32,
        }
    }

    #[inline]
    fn plot(&mut self, x: i32, y: i32, c: [u8; 3], a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.0 {
            return;
        }
        let px = &mut self.buf.make_mut_slice()[(y * self.w + x) as usize];
        let a = a.min(1.0);
        let mix = |o: u8, n: u8| (o as f32 + (n as f32 - o as f32) * a) as u8;
        *px = Rgb8Pixel {
            r: mix(px.r, c[0]),
            g: mix(px.g, c[1]),
            b: mix(px.b, c[2]),
        };
    }

    /// Ligne anti-crénelée (algorithme de Wu). `dash` > 0 : pointillés de cette longueur. Un segment entièrement
    /// hors de l'image est ignoré, et seule sa partie visible est parcourue.
    fn line(&mut self, (mut x0, mut y0): (f32, f32), (mut x1, mut y1): (f32, f32), c: [u8; 3], alpha: f32, dash: i32) {
        let (w, h) = (self.w as f32, self.h as f32);
        if (x0 < 0.0 && x1 < 0.0) || (y0 < 0.0 && y1 < 0.0) || (x0 >= w && x1 >= w) || (y0 >= h && y1 >= h) {
            return;
        }
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
            return;
        }
        let steep = (y1 - y0).abs() > (x1 - x0).abs();
        if steep {
            std::mem::swap(&mut x0, &mut y0);
            std::mem::swap(&mut x1, &mut y1);
        }
        if x0 > x1 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut y0, &mut y1);
        }
        let dx = x1 - x0;
        let grad = if dx < 1e-4 { 0.0 } else { (y1 - y0) / dx };
        let lim = if steep { h } else { w };
        let xs = x0.round().max(-1.0) as i32;
        let xe = x1.round().min(lim) as i32;
        let mut put = |a: i32, b: i32, v: f32| {
            if steep {
                self.plot(b, a, c, v * alpha)
            } else {
                self.plot(a, b, c, v * alpha)
            }
        };
        if xs == xe {
            let y = y0.round() as i32;
            put(xs, y, 1.0);
            return;
        }
        for x in xs..=xe {
            if dash > 0 && ((x - xs) / dash) % 2 == 1 {
                continue;
            }
            let y = y0 + grad * (x as f32 - x0);
            let yf = y.floor();
            let f = y - yf;
            put(x, yf as i32, 1.0 - f);
            put(x, yf as i32 + 1, f);
        }
    }

    fn disc(&mut self, cx: f32, cy: f32, r: f32, c: [u8; 3]) {
        let ri = r.ceil() as i32 + 1;
        for dy in -ri..=ri {
            for dx in -ri..=ri {
                let d = ((dx as f32).powi(2) + (dy as f32).powi(2)).sqrt();
                let a = (r + 0.5 - d).clamp(0.0, 1.0);
                self.plot(cx.round() as i32 + dx, cy.round() as i32 + dy, c, a);
            }
        }
    }
}

fn lerp(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|k| (a[k] as f32 + (b[k] as f32 - a[k] as f32) * t) as u8)
}

/// Rendu incrémental : l'image du parcours est gardée tant que la vue ne change pas,
/// et seuls les segments nouvellement usinés sont repeints pendant le job.
#[derive(Default)]
pub struct Renderer {
    base: Option<(View, u32, u32, SharedPixelBuffer<Rgb8Pixel>)>,
    painted_done: usize,
}

impl Renderer {
    pub fn invalidate(&mut self) {
        self.base = None;
    }

    /// Image de la scène. Le fond gardé contient la course machine (cadre au sol et montants en pointillés
    /// discrets, pas une ligne d'horizon), le parcours et le trièdre de l'origine pièce (longueur fixe à l'écran).
    /// Par-dessus, à chaque image : le segment en cours usiné jusqu'à la fraise, puis la fraise (tige vers +Z et
    /// pointe).
    pub fn render(&mut self, scene: &Scene, view: &View, w: u32, h: u32) -> SharedPixelBuffer<Rgb8Pixel> {
        let w = w.max(1);
        let h = h.max(1);
        let done = scene.done.unwrap_or(0);
        let r = view.rot();
        let (cx, cy) = (w as f32 / 2.0 + view.pan[0], h as f32 / 2.0 + view.pan[1]);
        let proj = |p: [f32; 3]| {
            let q = [p[0] - view.center[0], p[1] - view.center[1], p[2] - view.center[2]];
            let (x, y) = View::project_raw(r, q);
            (cx + x * view.scale, cy - y * view.scale)
        };

        let reuse = matches!(&self.base, Some((v, bw, bh, _)) if v == view && *bw == w && *bh == h)
            && done >= self.painted_done;
        if !reuse {
            let mut cv = Canvas::new(w, h);
            if let Some((lo, hi)) = scene.envelope {
                let z0 = lo[2];
                let c = |x: f32, y: f32, z: f32| proj([x, y, z]);
                let corners = [(lo[0], lo[1]), (hi[0], lo[1]), (hi[0], hi[1]), (lo[0], hi[1])];
                for i in 0..4 {
                    let (a, b) = (corners[i], corners[(i + 1) % 4]);
                    cv.line(c(a.0, a.1, z0), c(b.0, b.1, z0), GRID, 0.7, 6);
                    cv.line(c(a.0, a.1, hi[2]), c(b.0, b.1, hi[2]), GRID, 0.35, 6);
                    cv.line(c(a.0, a.1, z0), c(a.0, a.1, hi[2]), GRID, 0.35, 6);
                }
            }
            let segs = &scene.path.segs;
            for s in segs.iter().filter(|s| s.rapid) {
                cv.line(proj(s.a), proj(s.b), RAPID, 0.55, 4);
            }
            let (zlo, zhi) = (scene.path.min[2], scene.path.max[2]);
            let span = (zhi - zlo).max(0.001);
            for (i, s) in segs.iter().enumerate().filter(|(_, s)| !s.rapid) {
                let col = if i < done {
                    DONE
                } else {
                    lerp(CUT_LOW, CUT_HIGH, ((s.a[2] + s.b[2]) / 2.0 - zlo) / span)
                };
                cv.line(proj(s.a), proj(s.b), col, 1.0, 0);
            }
            let o = proj([0.0; 3]);
            for k in 0..3 {
                let mut e = [0.0f32; 3];
                e[k] = 1.0;
                let t = proj(e);
                let (dx, dy) = (t.0 - o.0, t.1 - o.1);
                let len = dx.hypot(dy);
                if len > 1e-3 {
                    let f = 34.0 / len;
                    let end = (o.0 + dx * f, o.1 + dy * f);
                    cv.line(o, end, AX[k], 1.0, 0);
                    cv.line((o.0 + 1.0, o.1), (end.0 + 1.0, end.1), AX[k], 0.6, 0);
                }
            }
            self.base = Some((*view, w, h, cv.buf));
            self.painted_done = done;
        } else if done > self.painted_done
            && let Some((_, _, _, buf)) = self.base.as_mut()
        {
            let mut cv = Canvas {
                buf: buf.clone(),
                w: w as i32,
                h: h as i32,
            };
            for s in scene.path.segs[self.painted_done..done.min(scene.path.segs.len())]
                .iter()
                .filter(|s| !s.rapid)
            {
                cv.line(proj(s.a), proj(s.b), DONE, 1.0, 0);
            }
            *buf = cv.buf;
            self.painted_done = done;
        }

        let mut out = Canvas {
            // Infaillible : `base` vient d'être posé s'il n'était pas réutilisable, et la réutilisation l'exige.
            buf: self.base.as_ref().expect("base drawn above").3.clone(),
            w: w as i32,
            h: h as i32,
        };
        if let (Some(d), Some(t)) = (scene.done, scene.tool)
            && let Some(s) = scene.path.segs.get(d).filter(|s| !s.rapid)
        {
            out.line(proj(s.a), proj(t), DONE, 1.0, 0);
        }
        if let Some(t) = scene.tool {
            let tip = proj(t);
            let top = proj([t[0], t[1], t[2] + 1.0]);
            let (dx, dy) = (top.0 - tip.0, top.1 - tip.1);
            let len = dx.hypot(dy);
            if len > 1e-3 {
                let f = 40.0 / len * (view.pitch * PI / 180.0).sin().max(0.0);
                for o in [-2.0f32, -1.0, 0.0, 1.0, 2.0] {
                    out.line((tip.0 + o, tip.1), (tip.0 + o + dx * f, tip.1 + dy * f), TOOL, 0.9, 0);
                }
            }
            out.disc(tip.0, tip.1, 6.0, TOOL);
            out.disc(tip.0, tip.1, 3.5, BG);
        }
        out.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tp(src: &[&str]) -> Toolpath {
        parse(&src.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn cut_bounds_keep_only_moves_below_zero() {
        let t = tp(&[
            "G0Z5",
            "G0X-20Y-20",
            "X10Y10",
            "G1Z-0.1",
            "X30",
            "Y20",
            "G0Z5",
            "X90Y90",
        ]);
        assert_eq!(t.cut_bounds(), Some(([10.0, 10.0], [30.0, 20.0])));
        assert_eq!(tp(&["G0Z5", "X10"]).cut_bounds(), None);
        // Entrée et sortie en diagonale : seule la partie sous Z0 compte.
        let t = tp(&["G0X0Y0Z1", "G1X10Y10Z-1F100", "X30", "G0X90Y90Z3"]);
        assert_eq!(t.cut_bounds(), Some(([5.0, 5.0], [45.0, 30.0])));
        let (lo, hi) = tp(&["G0X20Y20Z1", "G1Z-1F100", "G2X20Y20I5J0"]).cut_bounds().unwrap();
        for (got, want) in lo.into_iter().chain(hi).zip([20.0, 15.0, 30.0, 25.0]) {
            assert!((got - want).abs() < 0.05, "{lo:?} {hi:?}");
        }
    }

    #[test]
    fn lines_and_modes() {
        let t = tp(&["G21G90", "G0X10Y0Z5", "G1Z-1F100", "X20", "G91X5", "G90G20X1"]);
        assert_eq!(t.segs.len(), 5);
        assert!(t.segs[0].rapid);
        assert_eq!(t.segs[3].b, [25.0, 0.0, -1.0]);
        assert_eq!(t.segs[4].b, [25.4, 0.0, -1.0]);
        assert_eq!(t.segs[2].line, 3);
        assert_eq!(t.min, [10.0, 0.0, -1.0]);
    }

    /// Le point de contact d'un palpage est inconnu, mais sans contact la fraise va jusqu'à la cible : les bornes
    /// que lit le contrôle de course l'incluent. Le parcours reprend, lui, du point de départ du palpage.
    #[test]
    fn a_probe_target_counts_in_the_bounds() {
        let t = tp(&["G21G90", "G0X10Z5", "G38.2Z-90F100", "G0Z5"]);
        assert_eq!(t.min[2], -90.0);
        assert_eq!(t.segs.last().map(|s| s.a), Some([10.0, 0.0, 5.0]));
    }

    fn kin(rates: [f32; 3], accel: f32) -> Kinematics {
        Kinematics {
            rates,
            accel: [accel; 3],
            ..Default::default()
        }
    }

    #[test]
    fn estimate_is_reasonable() {
        // 100 mm à 600 mm/min = 10 s, plus un peu d'accélération.
        let t = tp(&["G1X100F600"]);
        let e = t.estimate(0, &kin([3000.0; 3], 500.0));
        assert!(e > 10.0 && e < 10.5, "{e}");
        // Rapide limité par l'axe le plus lent (Z à 600 mm/min : 30 mm = 3 s).
        let t = tp(&["G0Z-30"]);
        let e = t.estimate(0, &kin([3000.0, 3000.0, 600.0], 500.0));
        assert!(e > 3.0 && e < 3.2, "{e}");
        // Aller-retour : arrêt complet au demi-tour.
        let t = tp(&["G1X10F6000", "X0"]);
        let e = t.estimate(0, &kin([6000.0; 3], 100.0));
        assert!(e > 1.2, "{e}");
    }

    /// À 20 mm/s², GRBL s'arrête presque dans un angle droit : 100 côtés de 2 mm à F560 durent environ 56 s, pas 21 s.
    #[test]
    fn corners_slow_a_low_acceleration_machine() {
        let mut l = vec!["G91".to_string(), "G1F560".to_string()];
        for i in 0..100 {
            l.push(if i % 2 == 0 { "X2" } else { "Y2" }.into());
        }
        let e = parse(&l).estimate(0, &Kinematics::default());
        assert!(e > 52.0 && e < 60.0, "{e}");
    }

    /// Une ligne droite coupée en petits segments dure autant que d'un trait.
    #[test]
    fn a_split_line_takes_the_same_time() {
        let mut l = vec!["G91".to_string(), "G1F1500".to_string()];
        l.extend((0..200).map(|_| "X0.5".to_string()));
        let split = parse(&l).estimate(0, &Kinematics::default());
        let whole = tp(&["G1X100F1500"]).estimate(0, &Kinematics::default());
        assert!((split - whole).abs() < 0.1, "{split} {whole}");
    }

    /// GRBL découpe un arc plus finement que l'affichage : un grand cercle se fait à l'avance programmée.
    #[test]
    fn a_wide_arc_keeps_its_feed() {
        let e = tp(&["G2X0Y0I20F1000"]).estimate(0, &Kinematics::default());
        let len = 2.0 * PI * 20.0;
        let v = 1000.0 / 60.0;
        assert!((e - (len / v + v / 20.0)).abs() < 0.2, "{e}");
    }

    #[test]
    fn dwells_count_and_stop_the_bit() {
        let kin = Kinematics::default();
        let plain = tp(&["G1X50F600", "X100"]).estimate(0, &kin);
        let t = tp(&["G4P2", "G1X50F600", "G4P3", "X100", "G4P1"]);
        let e = t.estimate(0, &kin);
        assert!((e - plain - 6.5).abs() < 0.05, "{e} {plain}");
        assert_eq!(t.estimate(2, &kin), 1.0);
    }

    #[test]
    fn bounds_ignore_parked_start() {
        let l: Vec<String> = ["G0Z5", "G0X10Y10", "G1Z-1F100", "X20"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let t = parse_from(&l, [-200.0, -150.0, 30.0]);
        assert_eq!(t.segs[0].a, [-200.0, -150.0, 30.0]);
        assert_eq!(t.min, [10.0, 10.0, -1.0]);
        assert_eq!(t.max, [20.0, 10.0, 5.0]);
    }

    #[test]
    fn full_circle_ij_and_r_arc() {
        let t = tp(&["G1X10Y0F100", "G2X10Y0I-10J0"]);
        let arc: Vec<_> = t.segs.iter().filter(|s| s.line == 1).collect();
        assert!(arc.len() > 30);
        for s in &arc {
            let r = (s.b[0].powi(2) + s.b[1].powi(2)).sqrt();
            assert!((r - 10.0).abs() < 1e-3);
        }
        assert!((t.min[0] + 10.0).abs() < 0.1 && (t.min[1] + 10.0).abs() < 0.1);
        // Demi-cercle par le haut en G3 au format R : passe par (0, 10).
        let t = tp(&["G1X10Y0F100", "G3X-10Y0R10"]);
        assert!((t.max[1] - 10.0).abs() < 0.05);
    }

    #[test]
    fn skips_machine_moves_and_renders() {
        let t = tp(&["G53G0Z-1", "G10L20P0Z0", "G0X5", "G1Y5F100"]);
        assert_eq!(t.segs.len(), 2);
        let mut v = View {
            yaw: 0.0,
            pitch: 0.0,
            ..View::default()
        };
        v.fit(t.min, t.max, 200.0, 100.0);
        assert_eq!(t.locate([5.0, 2.0, 0.0], 0, 4), Some(1));
        assert_eq!(t.locate([5.0, 2.0, 0.0], 0, 3), None);
        let img = Renderer::default().render(
            &Scene {
                path: &t,
                done: Some(2),
                tool: Some([5.0, 5.0, 0.0]),
                envelope: None,
            },
            &v,
            200,
            100,
        );
        assert!(
            img.as_slice()
                .iter()
                .any(|p| p.r == TOOL[0] && p.g == TOOL[1] && p.b == TOOL[2])
        );
    }
}
