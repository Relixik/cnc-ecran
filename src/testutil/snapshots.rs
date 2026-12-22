//! Offscreen renders of the 7" screen, to review the layout without opening a window.
//! `cargo test screen_snapshots -- --ignored` writes one PPM per scene to `target/snapshots/`.

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::{ComponentHandle, Image, ModelRc, PhysicalSize, Rgb8Pixel, SharedString, VecModel};

use super::Offscreen;
use crate::job::toolpath::{self, Renderer, Scene, View};
use crate::machine::grbl;
use crate::{AppWindow, AxisInfo, FileEntry};

const W: u32 = 1024;
const H: u32 = 600;

fn axes(x: &str, y: &str, z: &str) -> ModelRc<AxisInfo> {
    let row = |n: &str, v: &str| AxisInfo {
        name: n.into(),
        work: v.into(),
        // Machine = pièce décalée de -100 mm : un négatif ne double pas son signe.
        machine: v
            .parse::<f64>()
            .map_or_else(|_| v.to_string(), |p| format!("{:.3}", p - 100.0))
            .into(),
    };
    ModelRc::new(VecModel::from(vec![row("X", x), row("Y", y), row("Z", z)]))
}

fn base(ui: &AppWindow) {
    ui.set_connected(true);
    ui.set_port_name("/dev/ttyUSB0".into());
    ui.set_state_kind(1);
    ui.set_state_text("Prêt".into());
    ui.set_axes(axes("12.500", "-3.250", "5.000"));
    let files = [
        ("exemple_poche.nc", "chargé"),
        ("plaque_gravure_logo_v2.gcode", "interrompu L120"),
        ("test.nc", ""),
    ]
    .map(|(n, b)| FileEntry {
        name: n.into(),
        info: "12 ko  ·  modifié il y a 3 h".into(),
        badge: b.into(),
        busy: b == "chargé",
        ..Default::default()
    });
    let folder = FileEntry {
        name: "Boîtes".into(),
        info: "dossier".into(),
        dir: true,
        ..Default::default()
    };
    let files: Vec<FileEntry> = std::iter::once(folder).chain(files).collect();
    ui.set_files(ModelRc::new(VecModel::from(files)));
    let ports: Vec<SharedString> = vec!["/dev/ttyUSB0".into(), "Simulateur".into()];
    ui.set_ports(ModelRc::new(VecModel::from(ports)));
}

fn loaded(ui: &AppWindow) {
    ui.set_job_loaded(true);
    ui.set_loaded_name("exemple_poche.nc".into());
    ui.set_loaded_info("2 450 lignes · 12 min estimées".into());
    ui.set_path_image(path_image(None));
}

/// Rendu réel du parcours de l'exemple de poche, à la taille de la vue de la page Usinage : la palette `path` se
/// voit dans les images. `done` : segments déjà usinés, fraise sur le dernier.
fn path_image(done: Option<usize>) -> Image {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/gcodes/exemple_poche.nc")).unwrap();
    let lines: Vec<String> = text.lines().filter_map(grbl::clean_gcode_line).collect();
    let tp = toolpath::parse_from(&lines, [0.0; 3]);
    let (w, h) = (548, 420);
    let mut view = View::default();
    view.fit(tp.min, tp.max, w as f32, h as f32);
    let tool = done.and_then(|d| tp.segs.get(d)).map(|s| s.b);
    let scene = Scene {
        path: &tp,
        done,
        tool,
        envelope: None,
    };
    Image::from_rgb8(Renderer::default().render(&scene, &view, w, h))
}

fn running(ui: &AppWindow) {
    loaded(ui);
    ui.set_job_running(true);
    ui.set_state_kind(2);
    ui.set_state_text("Usinage".into());
    ui.set_progress(0.42);
    ui.set_progress_lines("1 029 / 2 450".into());
    ui.set_path_image(path_image(Some(400)));
}

#[test]
#[ignore = "writes images for manual review"]
fn screen_snapshots() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    window.set_size(PhysicalSize::new(W, H));
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/snapshots");
    std::fs::create_dir_all(&dir).unwrap();

    type Setup = fn(&AppWindow);
    let scenes: &[(&str, i32, Setup)] = &[
        ("tableau", 0, |_| {}),
        ("tableau-alarme", 0, |ui| {
            ui.set_state_kind(4);
            ui.set_state_text("Alarme".into());
        }),
        ("tableau-z", 0, |ui| ui.set_jog_group(1)),
        ("tableau-usinage", 0, |ui| {
            running(ui);
            ui.set_progress_left("≈ 06m40s".into());
        }),
        ("repere", 0, |ui| ui.set_wcs_open(true)),
        ("tableau-pas-libre", 0, |ui| {
            ui.set_custom_step("2.5".into());
            ui.set_step_index(-1);
        }),
        ("palpage", 5, |_| {}),
        ("palpage-reussi", 5, |ui| {
            ui.set_probe_result(
                "Réussi il y a 2 min : contact à Z machine -42.135, Z0 réglé sur le dessus de la pièce".into(),
            );
            ui.set_probe_result_kind(1);
        }),
        ("fichiers", 1, |ui| {
            ui.set_usb_available(true);
            ui.set_selected_file(2);
            ui.set_selected_detail("40 × 40 × 13 mm  ·  2 450 lignes  ·  durée ≈ 12m30s".into());
        }),
        ("fichiers-supprimer", 1, |ui| {
            ui.set_selected_file(3);
            ui.set_delete_armed(true);
        }),
        ("fichiers-dossier", 1, |ui| {
            ui.set_files_folder("Boîtes 2026/fonds".into());
            ui.set_selected_file(0);
            ui.set_selected_detail("Dossier : 1 dossier, 3 fichiers".into());
        }),
        ("fichiers-nouveau-dossier", 1, |ui| {
            ui.set_keypad_title("Nom du nouveau dossier".into());
            ui.set_keypad_value("Boites 2026".into());
            ui.set_keypad_text(true);
            ui.set_keypad_open(true);
        }),
        ("fichiers-deplacer", 1, |ui| {
            let d: Vec<SharedString> = vec!["".into(), "Boîtes".into(), "Boîtes/fonds".into()];
            ui.set_move_folders(ModelRc::new(VecModel::from(d)));
            ui.set_move_open(true);
        }),
        ("pave-usinage", 2, |ui| {
            running(ui);
            ui.set_keypad_title("Reprendre à la ligne".into());
            ui.set_keypad_integer(true);
            ui.set_keypad_open(true);
        }),
        ("pave-gcode", 3, |ui| {
            ui.set_keypad_title("Commande G-code".into());
            ui.set_keypad_alpha(true);
            ui.set_keypad_open(true);
        }),
        ("macros", 0, |ui| {
            let m: Vec<SharedString> = vec!["Parking".into(), "Au-dessus du zéro".into()];
            ui.set_macros(ModelRc::new(VecModel::from(m)));
            ui.set_macros_open(true);
        }),
        ("reglages-grbl", 4, |ui| {
            let rows = [
                ("$22 = 1", "prise d'origine active"),
                ("$110 = 3000.000", "vitesse max X (mm/min)"),
                ("$112 = 1000.000", "vitesse max Z (mm/min)"),
            ]
            .map(|(n, i)| FileEntry {
                name: n.into(),
                info: i.into(),
                ..Default::default()
            });
            ui.set_grbl_settings(ModelRc::new(VecModel::from(rows.to_vec())));
            ui.set_settings_open(true);
        }),
        ("fichiers-historique", 1, |ui| {
            ui.set_files_root(2);
            let rows = [
                ("boite.nc", "interrompu  ·  10m12s  ·  il y a 2 h", "ligne 120"),
                ("plaque.nc", "terminé  ·  03m05s  ·  il y a 1 j", ""),
            ]
            .map(|(n, i, b)| FileEntry {
                name: n.into(),
                info: i.into(),
                badge: b.into(),
                ..Default::default()
            });
            ui.set_files(ModelRc::new(VecModel::from(rows.to_vec())));
        }),
        ("console", 3, |ui| {
            let lines: Vec<crate::ConsoleLine> = (0..40)
                .map(|i| crate::ConsoleLine {
                    text: format!("ok {i}").into(),
                    kind: i % 3,
                })
                .collect();
            ui.set_console(ModelRc::new(VecModel::from(lines)));
        }),
        // Changement d'outil (M6) : zéro X/Y, repère, origine et commandes $ refusés, donc grisés.
        ("tableau-m6", 0, |ui| {
            running(ui);
            ui.set_job_suspended(true);
            ui.set_state_kind(1);
        }),
        ("machine-m6", 4, |ui| {
            running(ui);
            ui.set_job_suspended(true);
            ui.set_state_kind(1);
        }),
        ("console-m6", 3, |ui| {
            running(ui);
            ui.set_job_suspended(true);
            ui.set_state_kind(1);
        }),
        ("usinage-repos", 2, loaded),
        ("usinage-en-cours", 2, running),
        ("usinage-pause", 2, |ui| {
            running(ui);
            ui.set_state_kind(3);
            ui.set_state_text("Pause".into());
        }),
        ("machine", 4, |_| {}),
        ("machine-deconnecte", 4, |ui| {
            ui.set_connected(false);
            ui.set_state_kind(0);
            ui.set_state_text("Déconnecté".into());
        }),
        ("machine-reset-arme", 4, |ui| ui.set_reset_armed(true)),
        ("machine-extinction-armee", 4, |ui| ui.set_power_armed(true)),
        ("autonivelage", 5, |ui| ui.set_probe_tab(1)),
        ("surfacage", 6, |_| {}),
        ("usinage-vide", 2, |_| {}),
        ("usinage-m6", 2, |ui| {
            running(ui);
            ui.set_job_suspended(true);
            ui.set_state_kind(1);
            ui.set_tool_change_text("Changement d'outil (T2) à la ligne 120. Coupe la défonceuse à son interrupteur, change la fraise, refais le palpage Z, rallume-la, puis Reprendre (en haut).".into());
        }),
        ("usinage-avertissement", 2, |ui| {
            loaded(ui);
            ui.set_job_warning("X va de -5.000 à 420.000 : la course est de 0 à 400.".into());
        }),
        ("tableau-message-refus", 0, |ui| {
            ui.set_message("Broche en marche : arrête-la d'abord (bouton Arrêt du panneau Broche), puis relance la prise d'origine.".into());
            ui.set_message_error(true);
        }),
        ("verrouille", 2, |ui| {
            running(ui);
            ui.set_locked(true);
        }),
    ];
    for (name, page, setup) in scenes {
        let ui = AppWindow::new().unwrap();
        ui.show().unwrap();
        base(&ui);
        ui.set_page(*page);
        setup(&ui);
        slint::platform::update_timers_and_animations();
        let mut buf = vec![Rgb8Pixel::default(); (W * H) as usize];
        window.request_redraw();
        window.draw_if_needed(|r| {
            r.render(&mut buf, W as usize);
        });
        let mut ppm = format!("P6\n{W} {H}\n255\n").into_bytes();
        ppm.extend(buf.iter().flat_map(|p| [p.r, p.g, p.b]));
        std::fs::write(dir.join(format!("{name}.ppm")), ppm).unwrap();
        ui.hide().unwrap();
    }
}
