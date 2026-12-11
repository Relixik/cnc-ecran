//! Réglages persistants (fichier texte clé=valeur) et macros.
//!
//! Emplacement : `~/.config/cnc-ecran/` sur le CB1, `config/` à côté du projet sur PC.

use std::path::{Path, PathBuf};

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

    fn load_from(dir: &Path) -> Self {
        let mut s = Settings::default();
        let Ok(text) = std::fs::read_to_string(Self::path(dir)) else {
            return s;
        };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let Ok(v) = v.trim().parse::<f64>() else { continue };
            match k.trim() {
                "palpage_epaisseur_plaque" => s.plate = v,
                "palpage_descente_max" => s.depth = v,
                "palpage_vitesse" => s.feed = v,
                "palpage_degagement" => s.retract = v,
                "broche_vitesse" => s.spindle = v,
                "broche_relais" => s.spindle_relay = v != 0.0,
                "nivelage_pas" => s.grid_step = v,
                "nivelage_marge" => s.grid_margin = v,
                "surfacage_x" => s.surf_x = v,
                "surfacage_y" => s.surf_y = v,
                "surfacage_fraise" => s.surf_tool = v,
                "surfacage_recouvrement" => s.surf_overlap = v,
                "surfacage_profondeur" => s.surf_depth = v,
                "surfacage_passe" => s.surf_pass = v,
                "surfacage_avance" => s.surf_feed = v,
                _ => {}
            }
        }
        s
    }

    fn save_in(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let text = format!(
            "# Réglages de l'écran CNC (modifiés depuis l'écran)\n\
             palpage_epaisseur_plaque = {}\n\
             palpage_descente_max = {}\n\
             palpage_vitesse = {}\n\
             palpage_degagement = {}\n\
             broche_vitesse = {}\n\
             # 1 si un relais sur la sortie broche de GRBL commande la défonceuse, 0 sinon\n\
             broche_relais = {}\n\
             nivelage_pas = {}\n\
             nivelage_marge = {}\n\
             surfacage_x = {}\n\
             surfacage_y = {}\n\
             surfacage_fraise = {}\n\
             surfacage_recouvrement = {}\n\
             surfacage_profondeur = {}\n\
             surfacage_passe = {}\n\
             surfacage_avance = {}\n",
            fmt_num(self.plate),
            fmt_num(self.depth),
            fmt_num(self.feed),
            fmt_num(self.retract),
            fmt_num(self.spindle),
            u8::from(self.spindle_relay),
            fmt_num(self.grid_step),
            fmt_num(self.grid_margin),
            fmt_num(self.surf_x),
            fmt_num(self.surf_y),
            fmt_num(self.surf_tool),
            fmt_num(self.surf_overlap),
            fmt_num(self.surf_depth),
            fmt_num(self.surf_pass),
            fmt_num(self.surf_feed)
        );
        std::fs::write(Self::path(dir), text)
    }

    /// Séquence de palpage Z, identique au mode « WCS » de CNCjs :
    /// descente relative jusqu'au contact, le dessus de la plaque devient Z = épaisseur
    /// dans le repère actif, puis dégagement.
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

    /// `surface` : Z pièce de la surface sous la plaque (0, ou la hauteur de la carte d'autonivelage).
    pub fn probe_lines_at(&self, surface: f64) -> Vec<String> {
        vec![
            "G21 G91".into(),
            format!("G38.2 Z-{} F{}", fmt_num(self.depth), fmt_num(self.feed)),
            "G90".into(),
            format!("G10 L20 P0 Z{}", fmt_num(self.plate + surface)),
            "G91".into(),
            format!("G0 Z{}", fmt_num(self.retract)),
            "G90".into(),
        ]
    }
}

const MACROS_HEADER: &str = "# Macros de l'écran CNC : une par ligne, « Nom | commande ; commande ; ... »\n\
                             # Les lignes commençant par # sont ignorées.\n";

/// Macros d'une nouvelle installation. Aucune ne va en X0 ou Y0 machine : avec l'origine GRBL standard, ce sont des
/// contacts d'origine (et les macros ne sont pas contrôlées par rapport à la course).
const DEFAULT_MACROS: &str = "Au-dessus du zéro | G53 G0 Z-1 ; G90 G0 X0 Y0 ; G0 Z5\n";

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
        let _ = std::fs::write(&path, format!("{MACROS_HEADER}{DEFAULT_MACROS}"));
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
    std::fs::write(macros_path(), macros_text(macros))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_sequence_like_cncjs() {
        let s = Settings {
            plate: 15.35,
            depth: 10.0,
            feed: 20.0,
            retract: 4.0,
            spindle: 0.0,
            ..Settings::default()
        };
        assert_eq!(
            s.probe_lines_at(0.0),
            [
                "G21 G91",
                "G38.2 Z-10 F20",
                "G90",
                "G10 L20 P0 Z15.35",
                "G91",
                "G0 Z4",
                "G90"
            ]
        );
        assert_eq!(s.probe_lines_at(-0.05)[3], "G10 L20 P0 Z15.3");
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
        let dir = std::env::temp_dir().join(format!("cnc-ecran-test-{}", std::process::id()));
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
}
