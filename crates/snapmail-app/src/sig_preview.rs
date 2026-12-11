use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::SystemTime;

use cpui::{Bitmap, Style, Ui};
use snapmail_core::{EmailSignature, SignatureImagePosition, SignatureLayout};

use crate::theme::{Theme, SM};

struct CachedSigImage {
    mtime: Option<SystemTime>,
    bitmap: Option<(Bitmap, u32, u32)>,
}

thread_local! {
    static SIG_IMAGE_CACHE: RefCell<HashMap<String, CachedSigImage>> = RefCell::new(HashMap::new());
}

pub fn load_signature_bitmap(path_str: &str) -> Option<(Bitmap, u32, u32)> {
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mtime = fs::metadata(trimmed).and_then(|m| m.modified()).ok();

    SIG_IMAGE_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some(entry) = cache.get(trimmed) {
            if entry.mtime == mtime {
                return entry.bitmap.clone();
            }
        }
        if cache.len() >= 16 {
            cache.clear();
        }
        let decoded = decode_bitmap_from_path(Path::new(trimmed));
        cache.insert(
            trimmed.to_string(),
            CachedSigImage {
                mtime,
                bitmap: decoded.clone(),
            },
        );
        decoded
    })
}

fn decode_bitmap_from_path(path: &Path) -> Option<(Bitmap, u32, u32)> {
    let dyn_img = image::open(path).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let bmp = Bitmap::from_rgba(w, h, rgba.into_raw())?;
    Some((bmp, w, h))
}

fn scaled_image_size(orig_w: u32, orig_h: u32, target_w: u32) -> (f32, f32) {
    let tw = target_w.clamp(48, 320) as f32;
    let th = if orig_w > 0 {
        (tw * orig_h as f32 / orig_w as f32).clamp(24.0, 220.0)
    } else {
        tw
    };
    (tw, th)
}

fn render_text_lines(ui: &mut Ui<'_>, t: Theme, text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    ui.column().gap(2.0).items_start().children(|ui| {
        for (idx, line) in trimmed.lines().enumerate() {
            let clean = line.trim_end();
            if clean.is_empty() {
                ui.container(Style::row().h(4.0));
                continue;
            }
            let mut txt = ui.text(clean).text_size(12.0).text_color(if idx == 0 {
                t.on_surface
            } else {
                t.on_surface_muted
            });
            if idx == 0 {
                txt = txt.font_semibold();
            }
            let _ = txt;
        }
    });
}

pub fn render_rich_signature_preview(ui: &mut Ui<'_>, t: Theme, sig: &EmailSignature) {
    let img_info = sig
        .image_path
        .as_deref()
        .and_then(load_signature_bitmap)
        .map(|(bmp, ow, oh)| {
            let (dw, dh) = scaled_image_size(ow, oh, sig.clamped_image_width());
            (bmp, dw, dh)
        });

    match sig.layout {
        SignatureLayout::TwoColumn => {
            ui.column().w_fill().gap(SM).items_start().children(|ui| {
                if sig.image_position == SignatureImagePosition::Top {
                    if let Some((ref bmp, dw, dh)) = img_info {
                        ui.image(bmp).size(dw, dh).alt("Signature logo");
                    }
                }

                ui.row().w_fill().gap(12.0).items_start().children(|ui| {
                    let has_left_img =
                        sig.image_position == SignatureImagePosition::Left && img_info.is_some();
                    let has_left_text = !sig.left_column.trim().is_empty();
                    if has_left_img || has_left_text {
                        ui.column().gap(6.0).items_start().children(|ui| {
                            if sig.image_position == SignatureImagePosition::Left {
                                if let Some((ref bmp, dw, dh)) = img_info {
                                    ui.image(bmp).size(dw, dh).alt("Signature logo");
                                }
                            }
                            render_text_lines(ui, t, &sig.left_column);
                        });
                    }

                    if sig.show_divider {
                        ui.container(
                            Style::column()
                                .w(2.0)
                                .min_h(44.0)
                                .h_fill()
                                .bg(t.glass_border),
                        );
                    }

                    let right_text = if sig.right_column.trim().is_empty() {
                        sig.body.as_str()
                    } else {
                        sig.right_column.as_str()
                    };
                    ui.column().w_fill().gap(2.0).items_start().children(|ui| {
                        render_text_lines(ui, t, right_text);
                    });

                    if sig.image_position == SignatureImagePosition::Right {
                        if let Some((ref bmp, dw, dh)) = img_info {
                            ui.image(bmp).size(dw, dh).alt("Signature logo");
                        }
                    }
                });
            });
        }
        SignatureLayout::SingleColumn => {
            let Some((ref bmp, dw, dh)) = img_info else {
                render_text_lines(ui, t, &sig.body);
                return;
            };
            match sig.image_position {
                SignatureImagePosition::Top => {
                    ui.column().w_fill().gap(SM).items_start().children(|ui| {
                        ui.image(bmp).size(dw, dh).alt("Signature logo");
                        render_text_lines(ui, t, &sig.body);
                    });
                }
                SignatureImagePosition::Left => {
                    ui.row().w_fill().gap(12.0).items_start().children(|ui| {
                        ui.image(bmp).size(dw, dh).alt("Signature logo");
                        ui.column().w_fill().items_start().children(|ui| {
                            render_text_lines(ui, t, &sig.body);
                        });
                    });
                }
                SignatureImagePosition::Right => {
                    ui.row().w_fill().gap(12.0).items_start().children(|ui| {
                        ui.column().w_fill().items_start().children(|ui| {
                            render_text_lines(ui, t, &sig.body);
                        });
                        ui.image(bmp).size(dw, dh).alt("Signature logo");
                    });
                }
            }
        }
    }
}
