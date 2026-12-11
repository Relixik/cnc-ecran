//! Vue du parcours de la page Usinage.

use crate::AppWindow;
use crate::job::toolpath::Scene;

use super::App;
use super::job::envelope;

/// Redessine la vue du parcours si quelque chose a changé (vue, avancement, position).
pub(super) fn render_path(ui: &AppWindow, a: &mut App) {
    let (w, h) = a.path_px;
    if w < 8 || h < 8 {
        return;
    }
    let tool = if a.connected { a.wpos } else { None };
    let done = (a.job_running || a.progress.1 > 0).then_some(a.exec_seg);
    let envelope = envelope(a);
    if envelope != a.path_env {
        a.path_env = envelope;
        a.renderer.invalidate();
        a.path_dirty = true;
    }
    render_path_inner(ui, a, done, tool, envelope);
}

pub(super) fn render_path_inner(
    ui: &AppWindow,
    a: &mut App,
    done: Option<usize>,
    tool: Option<[f32; 3]>,
    envelope: Option<([f32; 3], [f32; 3])>,
) {
    let (w, h) = a.path_px;
    if !a.path_dirty && a.path_last == (done, tool) {
        return;
    }
    if a.path_fit {
        let (min, max) = if !a.tp.is_empty() {
            (a.tp.min, a.tp.max)
        } else {
            envelope.unwrap_or(([-50.0, -50.0, -10.0], [50.0, 50.0, 10.0]))
        };
        a.view.fit(min, max, w as f32, h as f32);
        a.path_fit = false;
    }
    let scene = Scene {
        path: &a.tp,
        done,
        tool,
        envelope,
    };
    let img = a.renderer.render(&scene, &a.view, w, h);
    ui.set_path_image(slint::Image::from_rgb8(img));
    ui.set_path_caption(if envelope.is_some() {
        "cadre gris : course machine".into()
    } else {
        "".into()
    });
    a.path_dirty = false;
    a.path_last = (done, tool);
}
