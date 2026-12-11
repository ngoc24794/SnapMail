mod compose_modal;
mod contacts_modal;
mod i18n;
mod icons;
mod settings_modal;
mod sig_preview;
mod theme;
mod threading;
mod ui;
mod worker;

use cpui::{Bitmap, Options};

use crate::theme::{DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH};
use crate::ui::SnapMailApp;

fn load_window_icon() -> Option<Bitmap> {
    let dyn_img = image::load_from_memory(include_bytes!("../assets/snapmail-icon-256.png")).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Bitmap::from_rgba(w, h, rgba.into_raw())
}

fn main() {
    let mut options = Options::new("SnapMail")
        .size(DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT)
        .decorations(false)
        .resizable(true);
    if let Some(icon) = load_window_icon() {
        options = options.icon(icon);
    }

    if let Err(err) = cpui::run(options, SnapMailApp::new()) {
        eprintln!("SnapMail failed to start: {err}");
        std::process::exit(1);
    }
}
