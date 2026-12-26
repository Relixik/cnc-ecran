mod actions;
mod app;
mod job;
mod leveling;
mod machine;
mod settings;
mod shared;
mod surfacing;
#[cfg(test)]
mod testutil;
mod web;

slint::include_modules!();

use std::time::Instant;

use job::toolpath::{self, Renderer, Scene, View};
use machine::link;

fn main() -> Result<(), slint::PlatformError> {
    // `cnc-ecran --bench fichier.nc` : mesure le temps de lecture et de rendu du parcours.
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 3 && args[1] == "--bench" {
        bench(&args[2]);
        return Ok(());
    }
    let ui = AppWindow::new()?;
    let (tx, rx) = link::spawn().map_err(|e| slint::PlatformError::Other(format!("thread grbl : {e}")))?;
    let (web_tx, web_rx) = std::sync::mpsc::channel::<web::WebReq>();
    let app: app::AppRef = std::rc::Rc::new(std::cell::RefCell::new(app::App::new(tx, app::console(&ui))));
    app::App::init(&ui, &app, web_tx);
    let refresh_ports = app::wire(&ui, &app);
    let _timer = app::start(&ui, &app, rx, web_rx, refresh_ports);
    ui.run()
}

/// Lit et dessine un fichier pour chronométrer le code du parcours.
fn bench(path: &str) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{path} : {e}");
            return;
        }
    };
    let t0 = Instant::now();
    let lines = match crate::job::program::Program::clean(&text) {
        Ok(p) => p.lines,
        Err(e) => {
            eprintln!("{path} : {e}");
            return;
        }
    };
    let tp = toolpath::parse_from(&lines, [0.0; 3]);
    println!(
        "{} lignes, {} segments, lecture {:?}",
        lines.len(),
        tp.segs.len(),
        t0.elapsed()
    );
    let (w, h) = (608, 420);
    let mut view = View::default();
    view.fit(tp.min, tp.max, w as f32, h as f32);
    let mut r = Renderer::default();
    for i in 0..5 {
        view.yaw += 3.0;
        let t = Instant::now();
        let scene = Scene {
            path: &tp,
            done: Some(tp.segs.len() / 2),
            tool: Some([0.0; 3]),
            envelope: None,
        };
        let _ = r.render(&scene, &view, w, h);
        println!("rendu complet {i} : {:?}", t.elapsed());
    }
    let t = Instant::now();
    for k in 0..10 {
        let scene = Scene {
            path: &tp,
            done: Some(tp.segs.len() / 2 + k * 10),
            tool: Some([1.0; 3]),
            envelope: None,
        };
        let _ = r.render(&scene, &view, w, h);
    }
    println!("mise à jour pendant l'usinage : {:?} par image", t.elapsed() / 10);
}
