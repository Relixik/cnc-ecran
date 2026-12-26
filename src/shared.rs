//! State published by the UI thread for the web threads: a snapshot of what the screen shows,
//! the console tail, and the path of the loaded program.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::Serialize;

const CONSOLE_KEEP: usize = 500;

#[derive(Clone, Default, PartialEq, Serialize)]
pub struct Snapshot {
    pub connected: bool,
    pub port: String,
    pub ports: Vec<String>,
    pub state: String,
    pub state_label: String,
    pub state_kind: i32,
    pub wpos: [f64; 3],
    pub mpos: [f64; 3],
    pub wcs: String,
    pub feed: f64,
    pub spindle: f64,
    pub spindle_running: bool,
    /// A relay on GRBL's spindle output drives the router: without it the spindle panel is hidden.
    pub spindle_relay: bool,
    /// Feed, rapid, spindle overrides (%).
    pub ov: [u32; 3],
    pub probe_contact: bool,
    pub check_mode: bool,
    /// `$I` lists single-axis homing: the « Prise d'origine Z » button is shown.
    pub home_z: bool,
    /// Why MDI lines and macros are not checked against the travel (`$20=0`), or empty.
    pub soft_limits_warning: String,
    /// Probe plate, max depth, probe feed, retract (mm, mm/min), spindle speed (rpm).
    pub settings: [f64; 5],
    pub macros: Vec<String>,
    /// Commands of each macro, joined with ` ; ` as in `macros.txt` (the web page edits them).
    pub macro_commands: Vec<String>,
    /// Max rates ($110-$112, mm/min) and accelerations ($120-$122, mm/s²) read from GRBL: the browser's file
    /// durations use them, like the screen's estimate.
    pub rates: [f32; 3],
    pub accel: [f32; 3],
    /// Junction deviation ($11) and arc tolerance ($12), mm: the other two inputs of the duration.
    pub junction: [f32; 2],
    /// Active pins of the last status report (`Pn:`): X Y Z limit switches, P probe, D door, H hold, R reset, S start.
    pub pins: String,
    /// Machine travel in work coordinates (min, max), once `$130-$132` and the work offset are known.
    pub envelope: Option<([f32; 3], [f32; 3])>,
    pub job_name: String,
    pub job_info: String,
    /// X / Y / Z ranges of the loaded program (`job_info` keeps the short summary).
    pub job_bounds: String,
    pub job_loaded: bool,
    pub job_running: bool,
    /// A `$H` is running: GRBL sends no status meanwhile, the state stays the last one read.
    pub homing: bool,
    /// The app refuses to close the serial port now (job, move, router on the relay): the deploy script does not
    /// restart it then either.
    pub closing_refused: bool,
    pub job_suspended: bool,
    pub tool_change_text: String,
    pub job_warning: String,
    pub progress: f32,
    /// Last program line sent and last program line, numbered as in the file.
    pub lines_done: usize,
    pub lines_total: usize,
    pub elapsed: String,
    pub left: String,
    /// Cleaned-line index (as `grbl::clean_line` keeps them) being executed; the browser draws
    /// every move of earlier lines as done.
    pub exec_line: usize,
    /// File line (1-based) offered for a resume.
    pub resume_hint: Option<usize>,
    /// Name of the last interrupted program (`reload_resume` loads it again), until a job ends normally.
    pub resume_file: Option<String>,
    /// Full path and file line (1-based) of that interrupted program, for the « interrompu » badge of the file list.
    pub resume_path: Option<PathBuf>,
    pub resume_line: Option<usize>,
    /// Loaded program (what LANCER machines): the web refuses to delete, rename or overwrite it.
    pub busy_path: Option<PathBuf>,
    pub message: String,
    pub message_error: bool,
    /// Changes on every program load, so the browser reloads the toolpath.
    pub job_id: u64,
    /// Changes on program loads only; the browser sends it back with `start_job` and `resume_at`.
    pub load_id: u64,
    /// Changes when the G-code folder changes, so the browser reloads the file list.
    pub files_rev: u64,
    pub history_rev: u64,
    /// Surfacing settings: X, Y, tool, overlap (%), depth, pass (mm), feed (mm/min), and what they give.
    pub surfacing: [f64; 7],
    pub surfacing_info: String,
    pub level: LevelSnap,
}

/// PCB autoleveling panel, as the screen shows it.
#[derive(Clone, Default, PartialEq, Serialize)]
pub struct LevelSnap {
    /// Grid over the loaded program (size, points, duration), or why there is none.
    pub zone: String,
    pub map: String,
    /// 0 no map, 1 usable, 2 usable but warped, 3 not usable (other X/Y origin).
    pub map_kind: i32,
    pub on: bool,
    /// Probing progress, empty when none runs.
    pub run: String,
    pub flat: String,
    /// Shown with the job while the correction is on.
    pub badge: String,
    pub step: f64,
    pub margin: f64,
}

#[derive(Clone, Serialize)]
pub struct ConsoleLine {
    pub seq: u64,
    pub text: String,
    /// 0 received, 1 sent, 2 error.
    pub kind: u8,
}

#[derive(Default)]
pub struct Shared {
    pub snap: Snapshot,
    pub version: u64,
    console: VecDeque<ConsoleLine>,
    next_seq: u64,
    /// Loaded program, sent as is: the browser parses it, the CB1 does not.
    pub job_file: Option<PathBuf>,
    /// Set by the web after a file change: the UI thread refreshes the screen's file list.
    pub files_dirty: bool,
}

pub type SharedRef = Arc<Mutex<Shared>>;

impl Shared {
    pub fn update(&mut self, f: impl FnOnce(&mut Snapshot)) {
        let before = self.snap.clone();
        f(&mut self.snap);
        if self.snap != before {
            self.version += 1;
        }
    }

    pub fn push_console(&mut self, text: String, kind: u8) {
        self.next_seq += 1;
        self.console.push_back(ConsoleLine {
            seq: self.next_seq,
            text,
            kind,
        });
        if self.console.len() > CONSOLE_KEEP {
            self.console.pop_front();
        }
    }

    pub fn console_since(&self, seq: u64) -> Vec<ConsoleLine> {
        self.console.iter().filter(|l| l.seq > seq).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_keeps_500_and_numbers_lines() {
        let mut s = Shared::default();
        for i in 0..600 {
            s.push_console(format!("l{i}"), 0);
        }
        let all = s.console_since(0);
        assert_eq!(all.len(), 500);
        assert_eq!(all[0].text, "l100");
        assert_eq!(s.console_since(all[498].seq).len(), 1);
    }

    #[test]
    fn snapshot_carries_the_machine_rates_for_file_durations() {
        let snap = Snapshot {
            rates: [5000.0, 5000.0, 800.0],
            accel: [200.0, 200.0, 50.0],
            ..Default::default()
        };
        let json = serde_json::to_value(&snap).unwrap();
        assert_eq!(json["rates"], serde_json::json!([5000.0, 5000.0, 800.0]));
        assert_eq!(json["accel"], serde_json::json!([200.0, 200.0, 50.0]));
    }

    #[test]
    fn version_moves_only_on_change() {
        let mut s = Shared::default();
        s.update(|n| n.state = "Idle".into());
        let v = s.version;
        s.update(|n| n.state = "Idle".into());
        assert_eq!(s.version, v);
        s.update(|n| n.state = "Run".into());
        assert_eq!(s.version, v + 1);
    }
}
