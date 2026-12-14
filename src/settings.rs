//! Réglages persistants (fichier texte clé=valeur) et macros.
//!
//! Emplacement : `~/.config/cnc-ecran/` sur le CB1, `config/` à côté du projet sur PC.

use std::path::{Path, PathBuf};

use crate::actions::SettingField;

/// Writes through a temp file renamed over `path`: a power cut mid-write leaves the old file, never a truncated one.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// Clés numériques de `reglages.txt`.
const KEYS: [(&str, SettingField); 14] = [
    ("palpage_epaisseur_plaque", SettingField::Plate),
    ("palpage_descente_max", SettingField::Depth),
    ("palpage_vitesse", SettingField::Feed),
    ("palpage_degagement", SettingField::Retract),
    ("broche_vitesse", SettingField::Spindle),
    ("nivelage_pas", SettingField::GridStep),
    ("nivelage_marge", SettingField::GridMargin),
    ("surfacage_x", SettingField::SurfX),
    ("surfacage_y", SettingField::SurfY),
    ("surfacage_fraise", SettingField::SurfTool),
    ("surfacage_recouvrement", SettingField::SurfOverlap),
    ("surfacage_profondeur", SettingField::SurfDepth),
    ("surfacage_passe", SettingField::SurfPass),
    ("surfacage_avance", SettingField::SurfFeed),
];

/// Bornes acceptées pour un réglage : au pavé, depuis le web et à la lecture du fichier.
pub fn range(field: SettingField) -> (f64, f64) {
    match field {
        SettingField::Plate => (0.0, 100.0),
        SettingField::Depth => (0.5, 100.0),
        SettingField::Feed => (1.0, 100.0),
        SettingField::Retract => (0.0, 50.0),
        SettingField::Spindle => (0.0, 30000.0),
        SettingField::GridStep => (3.0, 10.0),
        SettingField::GridMargin => (0.0, 5.0),
        SettingField::SurfX | SettingField::SurfY => (1.0, 400.0),
        SettingField::SurfTool => (1.0, 50.0),
        SettingField::SurfOverlap => (10.0, 90.0),
        SettingField::SurfDepth => (0.05, 20.0),
        SettingField::SurfPass => (0.05, 5.0),
        SettingField::SurfFeed => (50.0, 5000.0),
    }
}

/// Valeurs par défaut reprises de CNCjs (widget Probe).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub plate: f64,
    pub depth: f64,
    pub feed: f64,
    pub retract: f64,
    pub spindle: f64,
    /// Un relais sur la sortie broche de GRBL commande la défonceuse ; sans lui, elle n'a que son interrupteur.
    pub spindle_relay: bool,
    /// Autonivelage : pas demandé de la grille et marge autour de la zone de coupe (mm).
    pub grid_step: f64,
    pub grid_margin: f64,
    /// Surfaçage : zone, diamètre de fraise, recouvrement (%), profondeur, passe (mm), avance (mm/min).
    pub surf_x: f64,
    pub surf_y: f64,
    pub surf_tool: f64,
    pub surf_overlap: f64,
    pub surf_depth: f64,
    pub surf_pass: f64,
    pub surf_feed: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            plate: 10.0,
            depth: 10.0,
            feed: 20.0,
            retract: 4.0,
            spindle: 10000.0,
            spindle_relay: false,
            grid_step: 5.0,
            grid_margin: 0.5,
            surf_x: 100.0,
            surf_y: 100.0,
            surf_tool: 22.0,
            surf_overlap: 40.0,
            surf_depth: 0.5,
            surf_pass: 0.5,
            surf_feed: 1500.0,
        }
    }
}

pub fn config_dir() -> PathBuf {
    // Les tests créent de vraies App : dans `config/`, ils liraient la reprise locale et effaceraient la carte.
    if cfg!(test) {
        return std::env::temp_dir().join(format!("cnc-ecran-test-{}", std::process::id()));
    }
    if let Ok(d) = std::env::var("CNC_CONFIG_DIR") {
        return PathBuf::from(d);
    }
    #[cfg(target_os = "linux")]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/cnc".into());
        PathBuf::from(home).join(".config/cnc-ecran")
    }
    #[cfg(not(target_os = "linux"))]
    PathBuf::from("config")
}

/// Nombre court : 15.35 → "15.35", 10.0 → "10"
pub fn fmt_num(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Settings {
    fn path(dir: &Path) -> PathBuf {
        dir.join("reglages.txt")
    }

    pub fn load() -> Self {
        Self::load_from(&config_dir())
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_in(&config_dir())
    }

    /// Le fichier se modifie à la main : une valeur que le pavé refuserait garde sa valeur par défaut.
    fn load_from(dir: &Path) -> Self {
        let mut s = Settings::default();
        let Ok(text) = std::fs::read_to_string(Self::path(dir)) else {
            return s;
        };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            // Virgule décimale française acceptée, comme au pavé.
            let Ok(v) = v.trim().replace(',', ".").parse::<f64>() else {
                continue;
            };
            let k = k.trim();
            if k == "broche_relais" {
                s.spindle_relay = v != 0.0;
            } else if let Some(&(_, field)) = KEYS.iter().find(|(name, _)| *name == k) {
                let (lo, hi) = range(field);
                if (lo..=hi).contains(&v) {
                    *s.field_mut(field) = v;
                }
            }
        }
        s
    }

    pub fn field_mut(&mut self, field: SettingField) -> &mut f64 {
        match field {
            SettingField::Plate => &mut self.plate,
            SettingField::Depth => &mut self.depth,
            SettingField::Feed => &mut self.feed,
            SettingField::Retract => &mut self.retract,
            SettingField::Spindle => &mut self.spindle,
            SettingField::GridStep => &mut self.grid_step,
            SettingField::GridMargin => &mut self.grid_margin,
            SettingField::SurfX => &mut self.surf_x,
            SettingField::SurfY => &mut self.surf_y,
            SettingField::SurfTool => &mut self.surf_tool,
            SettingField::SurfOverlap => &mut self.surf_overlap,
            SettingField::SurfDepth => &mut self.surf_depth,
            SettingField::SurfPass => &mut self.surf_pass,
            SettingField::SurfFeed => &mut self.surf_feed,
        }
    }

    fn save_in(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut s = self.clone();
        let mut text = String::from("# Réglages de l'écran CNC (modifiés depuis l'écran)\n");
        for (name, f) in KEYS {
            text += &format!("{name} = {}\n", fmt_num(*s.field_mut(f)));
        }
        text += &format!(
            "# 1 si un relais sur la sortie broche de GRBL commande la défonceuse, 0 sinon\nbroche_relais = {}\n",
            u8::from(self.spindle_relay)
        );
        write_atomic(&Self::path(dir), &text)
    }

    pub fn surfacing(&self) -> crate::surfacing::Surfacing {
        crate::surfacing::Surfacing {
            x: self.surf_x,
            y: self.surf_y,
            tool: self.surf_tool,
            overlap: self.surf_overlap,
            depth: self.surf_depth,
            pass: self.surf_pass,
            feed: self.surf_feed,
            spindle: self.spindle,
        }
    }

    /// Séquence de palpage Z : descente jusqu'au contact, le dessus de la plaque devient Z = épaisseur dans le repère
    /// actif, puis dégagement.
    /// `surface` : Z pièce de la surface sous la plaque (0, ou la hauteur de la carte d'autonivelage). `z` : Z pièce
    /// actuel de la fraise, en mm. `depth` : descente maximale, coupée au bas de la course ; `retract` : dégagement,
    /// coupé au haut. Cibles absolues : un palpage raté (ALARM:4/5) ne laisse pas GRBL en G91. G94 : en G93 (laissé
    /// par un programme pendant un M6), GRBL lirait F comme un temps inverse et descendrait bien plus vite.
    pub fn probe_lines_at(&self, surface: f64, z: f64, depth: f64, retract: f64) -> Vec<String> {
        let top = self.plate + surface;
        vec![
            "G21 G90 G94".into(),
            format!("G38.2 Z{} F{}", fmt_num(z - depth), fmt_num(self.feed)),
            format!("G10 L20 P0 Z{}", fmt_num(top)),
            format!("G0 Z{}", fmt_num(top + retract)),
        ]
    }
}

const MACROS_HEADER: &str = "# Macros de l'écran CNC : une par ligne, « Nom | commande ; commande ; ... »\n\
                             # Les lignes commençant par # sont ignorées.\n";

/// `macros.txt` d'une nouvelle installation, en-tête compris. Aucune macro ne va en X ou Y machine : ce sont des
/// contacts d'origine (et les macros ne sont pas contrôlées par rapport à la course). `deploy/deployer.ps1` compare
/// celles du CB1 à ce même fichier.
const DEFAULT_MACROS: &str = include_str!("../deploy/macros.txt");

/// Nombre maximum de macros affichées.
pub const MACROS_MAX: usize = 6;

fn macros_path() -> PathBuf {
    config_dir().join("macros.txt")
}

/// Macros : une par ligne, `Nom | ligne1 ; ligne2 ; ...` (maximum 6 affichées).
pub fn load_macros() -> Vec<(String, Vec<String>)> {
    let path = macros_path();
    if !path.exists() {
        let _ = std::fs::create_dir_all(config_dir());
        let _ = std::fs::write(&path, DEFAULT_MACROS);
    }
    std::fs::read_to_string(path)
        .map(|text| parse_macros(&text))
        .unwrap_or_default()
}

fn parse_macros(text: &str) -> Vec<(String, Vec<String>)> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let (name, cmds) = l.split_once('|')?;
            let cmds: Vec<String> = cmds
                .split(';')
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .collect();
            (!name.trim().is_empty() && !cmds.is_empty()).then(|| (name.trim().to_string(), cmds))
        })
        .take(MACROS_MAX)
        .collect()
}

fn macros_text(macros: &[(String, Vec<String>)]) -> String {
    let mut text = MACROS_HEADER.to_string();
    for (name, cmds) in macros {
        text += &format!("{name} | {}\n", cmds.join(" ; "));
    }
    text
}

/// Réécrit `macros.txt` (les commentaires ajoutés à la main sont perdus).
pub fn save_macros(macros: &[(String, Vec<String>)]) -> std::io::Result<()> {
    std::fs::create_dir_all(config_dir())?;
    write_atomic(&macros_path(), &macros_text(macros))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Absolute targets from the bit's Z: a probe that fails (ALARM:4/5) leaves GRBL in G90, not G91, and G94 keeps
    /// a program's G93 from reading F20 as inverse time during an M6.
    #[test]
    fn probe_sequence_is_absolute() {
        let s = Settings {
            plate: 15.35,
            depth: 10.0,
            feed: 20.0,
            retract: 4.0,
            spindle: 0.0,
            ..Settings::default()
        };
        assert_eq!(
            s.probe_lines_at(0.0, 3.2, s.depth, s.retract),
            ["G21 G90 G94", "G38.2 Z-6.8 F20", "G10 L20 P0 Z15.35", "G0 Z19.35"]
        );
        let l = s.probe_lines_at(-0.05, 3.2, s.depth, s.retract);
        assert_eq!(l[2..], ["G10 L20 P0 Z15.3", "G0 Z19.3"]);
        // Descente et dégagement déjà coupés par la course.
        assert_eq!(s.probe_lines_at(0.0, 3.2, 2.0, 1.5)[1], "G38.2 Z1.2 F20");
        assert_eq!(s.probe_lines_at(0.0, 3.2, 2.0, 1.5)[3], "G0 Z16.85");
    }

    /// Tests build real `App`s: on `config/` they would read the local resume point and delete the simulator's map.
    #[test]
    fn tests_never_touch_the_real_config() {
        let d = config_dir();
        assert!(d.starts_with(std::env::temp_dir()), "{}", d.display());
    }

    #[test]
    fn default_macros_stay_off_the_x_y_homing_switches() {
        let macros = parse_macros(DEFAULT_MACROS);
        assert!(!macros.is_empty());
        let lines: Vec<String> = macros.into_iter().flat_map(|(_, c)| c).collect();
        for m in crate::job::gcode::machine_moves(&lines) {
            assert_eq!((m.target[0], m.target[1]), (None, None), "{}", lines[m.line]);
        }
    }

    /// The web editor rewrites `macros.txt` with `MACROS_HEADER`: the installed file starts the same way.
    #[test]
    fn default_macros_file_starts_with_the_header() {
        assert!(DEFAULT_MACROS.starts_with(MACROS_HEADER));
    }

    /// Macros are not checked against the travel, and GRBL keeps G20 after an inch program and G91 after a typed
    /// line: a default macro chooses both before it moves.
    #[test]
    fn default_macros_set_mm_and_absolute_before_moving() {
        for (name, cmds) in parse_macros(DEFAULT_MACROS) {
            assert_eq!(crate::job::gcode::open_modes(&cmds), (false, false), "{name}");
        }
    }

    #[test]
    fn macros_text_round_trips() {
        let m = vec![
            (
                "Parking".to_string(),
                vec!["G53 G0 Z0".to_string(), "G53 G0 X0 Y0".to_string()],
            ),
            ("Au-dessus du zéro".to_string(), vec!["G0 Z5".to_string()]),
        ];
        assert_eq!(parse_macros(&macros_text(&m)), m);
        assert!(parse_macros(&macros_text(&[])).is_empty());
    }

    #[test]
    fn save_and_reload() {
        // Not `config_dir()`: the other tests' apps live there, and this one deletes its folder.
        let dir = std::env::temp_dir().join(format!("cnc-ecran-save-{}", std::process::id()));
        let s = Settings {
            plate: 15.35,
            depth: 12.0,
            feed: 25.0,
            retract: 3.0,
            spindle: 12000.0,
            spindle_relay: true,
            grid_step: 4.0,
            grid_margin: 1.0,
            surf_x: 250.0,
            ..Settings::default()
        };
        s.save_in(&dir).unwrap();
        assert_eq!(Settings::load_from(&dir), s);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every key written comes back: a name mistyped on save would silently fall back to its default.
    #[test]
    fn every_setting_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("cnc-ecran-every-{}", std::process::id()));
        let mut s = Settings::default();
        for (_, f) in KEYS {
            let (lo, hi) = range(f);
            *s.field_mut(f) = lo + (hi - lo) / 3.0;
        }
        let want = s.clone();
        s.save_in(&dir).unwrap();
        let got = Settings::load_from(&dir);
        let _ = std::fs::remove_dir_all(dir);
        for (name, f) in KEYS {
            let (mut got, mut want) = (got.clone(), want.clone());
            let (g, w) = (*got.field_mut(f), *want.field_mut(f));
            assert!((g - w).abs() < 1e-3, "{name}: {g} != {w}");
        }
    }

    /// `reglages.txt` is edited by hand: a value the keypad would refuse keeps its default. A probe feed of 1500
    /// overshoots the plate by millimetres; a zero descent makes GRBL refuse the G38.2 (error:33) and the G10 L20
    /// after it still runs with the bit in the air; a zero grid step gives an endless grid.
    #[test]
    fn hand_edited_values_out_of_range_keep_their_default() {
        let dir = std::env::temp_dir().join(format!("cnc-ecran-ranges-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            Settings::path(&dir),
            "palpage_vitesse = 1500\npalpage_descente_max = 0\nnivelage_pas = 0\npalpage_degagement = NaN\n\
             palpage_epaisseur_plaque = 15,35\n",
        )
        .unwrap();
        let s = Settings::load_from(&dir);
        assert_eq!((s.feed, s.depth, s.grid_step, s.retract), (20.0, 10.0, 5.0, 4.0));
        assert_eq!(s.plate, 15.35);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// GRBL sets the zero where the axis stopped, past the contact by v²/(2·$122): 1.4 mm at 1000 mm/min with
    /// $122=100, 0.014 mm at 100.
    #[test]
    fn probe_feed_stays_slow_enough_for_the_zero() {
        assert_eq!(range(SettingField::Feed), (1.0, 100.0));
    }

    /// The router has its own switch: without a relay on GRBL's spindle output, the spindle panel controls nothing.
    #[test]
    fn spindle_relay_is_off_unless_configured() {
        assert!(!Settings::default().spindle_relay);
        let dir = std::env::temp_dir().join(format!("cnc-ecran-relay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Settings::path(&dir), "broche_relais = 1\n").unwrap();
        assert!(Settings::load_from(&dir).spindle_relay);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A power cut while saving must leave the previous file, not an empty one: the plate would fall back to its
    /// default and every Z zero would be off by the difference. A write that fails leaves the old file whole.
    #[test]
    fn a_failed_save_keeps_the_previous_file() {
        let dir = std::env::temp_dir().join(format!("cnc-ecran-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Settings::path(&dir), "palpage_epaisseur_plaque = 15.35\n").unwrap();
        // The temp file cannot be created: the write is refused before touching the real one.
        std::fs::create_dir_all(dir.join("reglages.txt.tmp")).unwrap();
        assert!(Settings::default().save_in(&dir).is_err());
        assert_eq!(Settings::load_from(&dir).plate, 15.35);
        let _ = std::fs::remove_dir_all(dir);
    }
}
