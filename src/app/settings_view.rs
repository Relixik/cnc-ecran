//! Réglages affichés : cibles du pavé, bornes et titres, macros, lignes `$$` de GRBL.

use slint::{ModelRc, SharedString, VecModel};

use super::format::group_thousands;
use crate::actions::SettingField;
use crate::job::toolpath::Kinematics;
use crate::settings::{self, Settings, fmt_num};
use crate::{AppWindow, FileEntry};

/// Cibles du pavé de la page Fichiers : des noms, saisis au clavier complet.
pub(super) const NEW_FOLDER: i32 = 60;
pub(super) const RENAME: i32 = 61;

pub(super) fn setting_field(target: i32) -> Option<SettingField> {
    Some(match target {
        1 => SettingField::Plate,
        2 => SettingField::Depth,
        3 => SettingField::Feed,
        4 => SettingField::Retract,
        5 => SettingField::Spindle,
        6 => SettingField::GridStep,
        7 => SettingField::GridMargin,
        50 => SettingField::SurfX,
        51 => SettingField::SurfY,
        52 => SettingField::SurfTool,
        53 => SettingField::SurfOverlap,
        54 => SettingField::SurfDepth,
        55 => SettingField::SurfPass,
        56 => SettingField::SurfFeed,
        _ => return None,
    })
}

pub(super) fn edit_title(target: i32) -> String {
    let base = edit_base_title(target);
    match setting_field(target).map(settings::range) {
        Some((lo, hi)) => format!("{base} — de {} à {}", fmt_num(lo), fmt_num(hi)),
        None => base.to_string(),
    }
}

pub(super) fn edit_base_title(target: i32) -> &'static str {
    match target {
        1 => "Épaisseur de la plaque de palpage (mm), mesurée au pied à coulisse",
        2 => "Descente maximale du palpage (mm)",
        3 => "Vitesse de palpage (mm/min)",
        4 => "Dégagement après contact (mm)",
        5 => "Vitesse de broche (tr/min)",
        6 => "Pas de la grille d'autonivelage (mm)",
        7 => "Marge autour de la zone de coupe (mm)",
        50 => "Surfaçage : longueur de la zone en X (mm)",
        51 => "Surfaçage : largeur de la zone en Y (mm)",
        52 => "Surfaçage : diamètre de la fraise (mm)",
        53 => "Surfaçage : recouvrement entre deux rangées (% du diamètre)",
        54 => "Surfaçage : profondeur totale à enlever (mm)",
        55 => "Surfaçage : profondeur par passe (mm)",
        56 => "Surfaçage : avance (mm/min)",
        10 => "Position pièce de X à définir ici (mm)",
        11 => "Position pièce de Y à définir ici (mm)",
        12 => "Position pièce de Z à définir ici (mm)",
        30 => {
            "Reprendre à la ligne n° (la fraise remonte, va au point de départ de cette ligne, redescend puis continue)"
        }
        20 => "Commande G-code à envoyer",
        40 => "Pas de déplacement X / Y (mm, de 0.001 à 400)",
        41 => "Pas de déplacement Z (mm, de 0.001 à 400)",
        NEW_FOLDER => "Nom du nouveau dossier",
        RENAME => "Nouveau nom",
        _ => "",
    }
}

pub(super) fn apply_settings(ui: &AppWindow, s: &Settings, kin: &Kinematics) {
    ui.set_probe_plate(fmt_num(s.plate).into());
    ui.set_probe_depth(fmt_num(s.depth).into());
    ui.set_probe_feed(fmt_num(s.feed).into());
    ui.set_probe_retract(fmt_num(s.retract).into());
    ui.set_grid_step(fmt_num(s.grid_step).into());
    ui.set_grid_margin(fmt_num(s.grid_margin).into());
    ui.set_surf_values(ModelRc::new(VecModel::from(
        surf_values(s)
            .map(|v| SharedString::from(group_thousands(&fmt_num(v))))
            .to_vec(),
    )));
    ui.set_surf_summary(s.surfacing().summary(kin).into());
    ui.set_spindle_relay(s.spindle_relay);
}

/// Surfacing fields in screen order (keypad targets 50 to 56).
pub(super) fn surf_values(s: &Settings) -> [f64; 7] {
    [
        s.surf_x,
        s.surf_y,
        s.surf_tool,
        s.surf_overlap,
        s.surf_depth,
        s.surf_pass,
        s.surf_feed,
    ]
}

pub(super) fn show_macros(ui: &AppWindow, macros: &[(String, Vec<String>)]) {
    let names: Vec<SharedString> = macros.iter().map(|(n, _)| n.into()).collect();
    ui.set_macros(ModelRc::new(VecModel::from(names)));
}

/// Libellé des réglages GRBL courants (les autres restent affichés avec leur seul numéro).
pub(super) fn grbl_setting_label(n: u32) -> &'static str {
    match n {
        0 => "durée d'impulsion pas (µs)",
        1 => "délai avant repos des moteurs (ms)",
        2 => "inversion des impulsions",
        3 => "inversion des sens",
        4 => "inversion de l'activation moteurs",
        5 => "inversion des fins de course",
        6 => "inversion de la sonde",
        10 => "contenu du rapport d'état",
        11 => "déviation de jonction (mm)",
        12 => "tolérance des arcs (mm)",
        13 => "rapport en pouces",
        20 => "limites logicielles",
        21 => "limites matérielles",
        22 => "prise d'origine active",
        23 => "sens de la prise d'origine",
        24 => "vitesse de recherche origine, lente (mm/min)",
        25 => "vitesse de recherche origine (mm/min)",
        26 => "anti-rebond fins de course (ms)",
        27 => "dégagement après origine (mm)",
        30 => "vitesse broche max (tr/min)",
        31 => "vitesse broche min (tr/min)",
        32 => "mode laser",
        100 => "pas par mm X",
        101 => "pas par mm Y",
        102 => "pas par mm Z",
        110 => "vitesse max X (mm/min)",
        111 => "vitesse max Y (mm/min)",
        112 => "vitesse max Z (mm/min)",
        120 => "accélération X (mm/s²)",
        121 => "accélération Y (mm/s²)",
        122 => "accélération Z (mm/s²)",
        130 => "course X (mm)",
        131 => "course Y (mm)",
        132 => "course Z (mm)",
        _ => "",
    }
}

pub(super) fn settings_rows(map: &std::collections::BTreeMap<u32, String>) -> ModelRc<FileEntry> {
    let rows: Vec<FileEntry> = map
        .iter()
        .map(|(n, v)| FileEntry {
            name: format!("${n} = {v}").into(),
            info: grbl_setting_label(*n).into(),
            ..Default::default()
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
}
