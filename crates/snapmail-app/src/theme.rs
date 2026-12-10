use cpui::Color;

pub const HEADLINE_LG: f32 = 20.0;
pub const TITLE_MD: f32 = 15.0;
pub const TITLE_SM: f32 = 13.0;
pub const BODY_MD: f32 = 14.0;
pub const BODY_SM: f32 = 13.0;
pub const LABEL_MD: f32 = 13.0;
pub const LABEL_SM: f32 = 12.0;
pub const MONO_SM: f32 = 12.0;

pub const XS: f32 = 4.0;
pub const SM: f32 = 8.0;
pub const MD: f32 = 12.0;
pub const LG: f32 = 16.0;
pub const XL: f32 = 24.0;
#[allow(dead_code)]
pub const XXL: f32 = 32.0;

pub const RADIUS_SM: f32 = 4.0;
pub const RADIUS_DEFAULT: f32 = 6.0;
pub const RADIUS_MD: f32 = 8.0;
pub const RADIUS_FULL: f32 = 9999.0;

pub const SIDEBAR_WIDTH: f32 = 220.0;
pub const LIST_PANE_WIDTH: f32 = 360.0;
pub const DEFAULT_WINDOW_WIDTH: f32 = 1440.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 900.0;

pub const LABEL_VIP: Color = Color::hex(0x7C3AED);
pub const LABEL_VIP_TINT: Color = Color::hex(0xF5F3FF);
pub const ON_LABEL_VIP_TINT: Color = Color::hex(0x5B21B6);

pub const LABEL_FINANCE: Color = Color::hex(0x059669);
pub const LABEL_FINANCE_TINT: Color = Color::hex(0xECFDF5);
pub const ON_LABEL_FINANCE_TINT: Color = Color::hex(0x065F46);

pub const LABEL_URGENT: Color = Color::hex(0xD97706);
pub const LABEL_URGENT_TINT: Color = Color::hex(0xFFFBEB);
pub const ON_LABEL_URGENT_TINT: Color = Color::hex(0x92400E);

pub const LABEL_PALETTE: [&str; 6] = [
    "#7C3AED",
    "#059669",
    "#D97706",
    "#4F46E5",
    "#DC2626",
    "#0284C7",
];

pub fn parse_hex_color(hex: &str) -> Color {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        if let Ok(rgb) = u32::from_str_radix(clean, 16) {
            return Color::hex(rgb);
        }
    }
    Color::hex(0x4F46E5)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub is_dark: bool,
    pub primary: Color,
    pub on_primary: Color,
    pub primary_hover: Color,
    pub primary_tint: Color,
    pub on_primary_tint: Color,
    pub surface: Color,
    pub on_surface: Color,
    pub surface_sidebar: Color,
    pub surface_hover: Color,
    pub on_surface_muted: Color,
    pub outline: Color,
    pub outline_strong: Color,
    pub error: Color,
}

impl Theme {
    pub fn light() -> Self {
        Self {
            is_dark: false,
            primary: Color::hex(0x4F46E5),
            on_primary: Color::hex(0xFFFFFF),
            primary_hover: Color::hex(0x4338CA),
            primary_tint: Color::hex(0xEEF2FF),
            on_primary_tint: Color::hex(0x312E81),
            surface: Color::hex(0xFFFFFF),
            on_surface: Color::hex(0x0F172A),
            surface_sidebar: Color::hex(0xF8FAFC),
            surface_hover: Color::hex(0xF1F5F9),
            on_surface_muted: Color::hex(0x64748B),
            outline: Color::hex(0xE2E8F0),
            outline_strong: Color::hex(0xCBD5E1),
            error: Color::hex(0xBA1A1A),
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            primary: Color::hex(0x6366F1),
            on_primary: Color::hex(0x070707),
            primary_hover: Color::hex(0x4F46E5),
            primary_tint: Color::hex(0x1E1B4B),
            on_primary_tint: Color::hex(0xE0E7FF),
            surface: Color::hex(0x0F172A),
            on_surface: Color::hex(0xF8FAFC),
            surface_sidebar: Color::hex(0x0B1120),
            surface_hover: Color::hex(0x1E293B),
            on_surface_muted: Color::hex(0x94A3B8),
            outline: Color::hex(0x1E293B),
            outline_strong: Color::hex(0x334155),
            error: Color::hex(0xBA1A1A),
        }
    }

    pub fn label_tint(&self, base: Color) -> (Color, Color) {
        if self.is_dark {
            (
                self.surface.mix(base, 0.22),
                base.mix(Color::hex(0xF8FAFC), 0.45),
            )
        } else if base == LABEL_VIP {
            (LABEL_VIP_TINT, ON_LABEL_VIP_TINT)
        } else if base == LABEL_FINANCE {
            (LABEL_FINANCE_TINT, ON_LABEL_FINANCE_TINT)
        } else if base == LABEL_URGENT {
            (LABEL_URGENT_TINT, ON_LABEL_URGENT_TINT)
        } else {
            (
                self.surface.mix(base, 0.12),
                base.mix(Color::hex(0x0F172A), 0.25),
            )
        }
    }

    pub fn to_cpui_theme(&self) -> cpui::Theme {
        let base = if self.is_dark {
            cpui::Theme::dark()
        } else {
            cpui::Theme::light()
        };
        cpui::Theme {
            background: self.surface,
            foreground: self.on_surface,
            surface: self.surface,
            muted: self.surface_hover,
            muted_foreground: self.on_surface_muted,
            border: self.outline,
            border_strong: self.outline_strong,
            accent: self.primary,
            accent_hover: self.primary_hover,
            accent_active: self.primary_hover,
            accent_foreground: self.on_primary,
            secondary: self.surface_hover,
            secondary_foreground: self.on_surface,
            danger: self.error,
            selection: self.primary_tint,
            font_size: BODY_MD,
            font_size_sm: BODY_SM,
            font_size_heading: HEADLINE_LG,
            font_size_title: TITLE_MD,
            radius_sm: RADIUS_SM,
            radius: RADIUS_DEFAULT,
            radius_lg: RADIUS_MD,
            ..base
        }
    }
}
