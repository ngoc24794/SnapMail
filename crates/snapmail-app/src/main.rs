#[allow(dead_code)]
mod settings_modal;
mod theme;
mod threading;
mod ui;
mod worker;

use cpui::Options;

use crate::theme::{DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH};
use crate::ui::SnapMailApp;

fn main() {
    let options = Options::new("SnapMail")
        .size(DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT)
        .decorations(false)
        .resizable(true);

    if let Err(err) = cpui::run(options, SnapMailApp::new()) {
        eprintln!("SnapMail failed to start: {err}");
        std::process::exit(1);
    }
}
