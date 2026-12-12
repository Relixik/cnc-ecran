//! Test data shared by the unit tests.

use std::rc::Rc;

use slint::PlatformError;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};

use crate::AppWindow;

pub mod fixtures;
pub mod snapshots;

/// Slint platform drawing into memory: no display needed.
pub struct Offscreen(pub Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

/// Screen for the handlers that write to it. Slint keeps its platform per thread, and each test runs on its own.
pub fn window() -> AppWindow {
    let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let _ = slint::platform::set_platform(Box::new(Offscreen(w)));
    AppWindow::new().unwrap()
}
