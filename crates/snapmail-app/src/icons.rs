#![allow(dead_code)]

use cpui::Bitmap;

#[derive(Clone)]
pub struct SoftIcons {
    pub compose_plus: Option<Bitmap>,
    pub inbox: Option<Bitmap>,
    pub starred: Option<Bitmap>,
    pub sent: Option<Bitmap>,
    pub drafts: Option<Bitmap>,
    pub archive: Option<Bitmap>,
    pub trash: Option<Bitmap>,
    pub folder_teal: Option<Bitmap>,
    pub folder_sky: Option<Bitmap>,
    pub gem_purple: Option<Bitmap>,
    pub gem_emerald: Option<Bitmap>,
    pub gem_amber: Option<Bitmap>,
    pub gem_indigo: Option<Bitmap>,
    pub gem_rose: Option<Bitmap>,
    pub gem_sky: Option<Bitmap>,
    pub settings: Option<Bitmap>,
    pub mesh_light: Option<Bitmap>,
    pub mesh_dark: Option<Bitmap>,
    pub compose_btn_bg: Option<Bitmap>,
}

fn decode_png(bytes: &[u8]) -> Option<Bitmap> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Bitmap::from_rgba(w, h, rgba.into_raw())
}

fn parse_rgb(hex: &str) -> Option<(i32, i32, i32)> {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() != 6 {
        return None;
    }
    let rgb = u32::from_str_radix(clean, 16).ok()?;
    Some((
        ((rgb >> 16) & 0xff) as i32,
        ((rgb >> 8) & 0xff) as i32,
        (rgb & 0xff) as i32,
    ))
}

impl SoftIcons {
    pub fn load() -> Self {
        Self {
            compose_plus: decode_png(include_bytes!("../assets/icons/compose-plus.png")),
            inbox: decode_png(include_bytes!("../assets/icons/inbox.png")),
            starred: decode_png(include_bytes!("../assets/icons/starred.png")),
            sent: decode_png(include_bytes!("../assets/icons/sent.png")),
            drafts: decode_png(include_bytes!("../assets/icons/drafts.png")),
            archive: decode_png(include_bytes!("../assets/icons/archive.png")),
            trash: decode_png(include_bytes!("../assets/icons/trash.png")),
            folder_teal: decode_png(include_bytes!("../assets/icons/folder-teal.png")),
            folder_sky: decode_png(include_bytes!("../assets/icons/folder-sky.png")),
            gem_purple: decode_png(include_bytes!("../assets/icons/gem-purple.png")),
            gem_emerald: decode_png(include_bytes!("../assets/icons/gem-emerald.png")),
            gem_amber: decode_png(include_bytes!("../assets/icons/gem-amber.png")),
            gem_indigo: decode_png(include_bytes!("../assets/icons/gem-indigo.png")),
            gem_rose: decode_png(include_bytes!("../assets/icons/gem-rose.png")),
            gem_sky: decode_png(include_bytes!("../assets/icons/gem-sky.png")),
            settings: decode_png(include_bytes!("../assets/icons/settings.png")),
            mesh_light: decode_png(include_bytes!("../assets/mesh-light.png")),
            mesh_dark: decode_png(include_bytes!("../assets/mesh-dark.png")),
            compose_btn_bg: decode_png(include_bytes!("../assets/compose-btn-bg.png")),
        }
    }

    pub fn system_folder(&self, slug: &str) -> Option<&Bitmap> {
        match slug.trim().to_ascii_lowercase().as_str() {
            "inbox" => self.inbox.as_ref(),
            "starred" => self.starred.as_ref(),
            "sent" => self.sent.as_ref(),
            "drafts" => self.drafts.as_ref(),
            "archive" => self.archive.as_ref(),
            "trash" => self.trash.as_ref(),
            _ => None,
        }
    }

    pub fn custom_folder(&self, idx: usize) -> Option<&Bitmap> {
        if idx % 2 == 0 {
            self.folder_teal.as_ref()
        } else {
            self.folder_sky.as_ref()
        }
    }

    pub fn label_gem(&self, hex: &str) -> Option<&Bitmap> {
        let normalized = hex.trim().trim_start_matches('#').to_ascii_uppercase();
        match normalized.as_str() {
            "7C3AED" | "9333EA" => return self.gem_purple.as_ref(),
            "059669" | "10B981" => return self.gem_emerald.as_ref(),
            "D97706" | "F59E0B" => return self.gem_amber.as_ref(),
            "4F46E5" | "6366F1" => return self.gem_indigo.as_ref(),
            "DC2626" | "E11D48" => return self.gem_rose.as_ref(),
            "0284C7" | "0EA5E9" => return self.gem_sky.as_ref(),
            _ => {}
        }

        let Some((r, g, b)) = parse_rgb(hex) else {
            return self.gem_indigo.as_ref();
        };

        let candidates: [((i32, i32, i32), Option<&Bitmap>); 6] = [
            ((0x7C, 0x3A, 0xED), self.gem_purple.as_ref()),
            ((0x05, 0x96, 0x69), self.gem_emerald.as_ref()),
            ((0xD9, 0x77, 0x06), self.gem_amber.as_ref()),
            ((0x4F, 0x46, 0xE5), self.gem_indigo.as_ref()),
            ((0xDC, 0x26, 0x26), self.gem_rose.as_ref()),
            ((0x02, 0x84, 0xC7), self.gem_sky.as_ref()),
        ];

        candidates
            .into_iter()
            .min_by_key(|((cr, cg, cb), _)| {
                let dr = r - cr;
                let dg = g - cg;
                let db = b - cb;
                dr * dr + dg * dg + db * db
            })
            .and_then(|(_, bmp)| bmp)
            .or(self.gem_indigo.as_ref())
    }
}
