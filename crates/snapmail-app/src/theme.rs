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
#[allow(dead_code)]
pub const RADIUS_LG: f32 = 12.0;
#[allow(dead_code)]
pub const RADIUS_XL: f32 = 16.0;
pub const RADIUS_FULL: f32 = 9999.0;

pub const SIDEBAR_WIDTH: f32 = 230.0;
pub const LIST_PANE_WIDTH: f32 = 360.0;
#[allow(dead_code)]
pub const TITLEBAR_HEIGHT: f32 = 44.0;
#[allow(dead_code)]
pub const WORKSPACE_GAP: f32 = 12.0;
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
#[allow(dead_code)]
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
    pub backdrop: Color,
    pub glass_titlebar: Color,
    pub glass_sidebar: Color,
    pub glass_list_pane: Color,
    pub glass_reading: Color,
    pub glass_pill: Color,
    pub glass_search: Color,
    pub glass_border: Color,
    pub glass_border_subtle: Color,
    pub nav_active_bg: Color,
    pub nav_active_border: Color,
    pub nav_hover_bg: Color,
    pub card_idle_bg: Color,
    pub card_idle_border: Color,
    pub card_hover_bg: Color,
    pub card_selected_bg: Color,
    pub card_selected_border: Color,
    pub toolbar_bg: Color,
    pub toolbar_btn_elevated: Color,
    pub compose_btn_bg: Color,
    pub compose_btn_hover: Color,
    pub compose_kbd_bg: Color,
    pub scrim: Color,
    pub modal_surface: Color,
    pub modal_sidebar: Color,
    pub modal_card_bg: Color,
    pub modal_border: Color,
    pub success_dot: Color,
    pub danger_text: Color,
    pub danger_hover_bg: Color,
    pub traffic_red: Color,
    pub traffic_yellow: Color,
    pub traffic_green: Color,
    pub badge_pdf_bg: Color,
    pub badge_pdf_fg: Color,
    pub badge_xls_bg: Color,
    pub badge_xls_fg: Color,
    pub badge_doc_bg: Color,
    pub badge_doc_fg: Color,
    pub badge_generic_bg: Color,
    pub badge_generic_fg: Color,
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
            backdrop: Color::hex(0xE8EEFF),
            glass_titlebar: Color::hex(0xFFFFFF).alpha(0.62),
            glass_sidebar: Color::hex(0xFFFFFF).alpha(0.64),
            glass_list_pane: Color::hex(0xFFFFFF).alpha(0.78),
            glass_reading: Color::hex(0xFFFFFF).alpha(0.92),
            glass_pill: Color::hex(0xFFFFFF).alpha(0.90),
            glass_search: Color::hex(0xFFFFFF).alpha(0.90),
            glass_border: Color::hex(0xCBD5E1).alpha(0.65),
            glass_border_subtle: Color::hex(0xCBD5E1).alpha(0.55),
            nav_active_bg: Color::hex(0xFFFFFF).alpha(0.94),
            nav_active_border: Color::hex(0xCBD5E1).alpha(0.65),
            nav_hover_bg: Color::hex(0xFFFFFF).alpha(0.55),
            card_idle_bg: Color::hex(0xFFFFFF).alpha(0.76),
            card_idle_border: Color::hex(0xCBD5E1).alpha(0.45),
            card_hover_bg: Color::hex(0xFFFFFF).alpha(0.85),
            card_selected_bg: Color::hex(0x4F46E5).alpha(0.11),
            card_selected_border: Color::hex(0x6366F1),
            toolbar_bg: Color::hex(0xF1F5F9).alpha(0.78),
            toolbar_btn_elevated: Color::hex(0xFFFFFF),
            compose_btn_bg: Color::hex(0x5650EB),
            compose_btn_hover: Color::hex(0x4338CA),
            compose_kbd_bg: Color::hex(0x4338CA),
            scrim: Color::hex(0x0F172A).alpha(95.0 / 255.0),
            modal_surface: Color::hex(0xFAFBFF),
            modal_sidebar: Color::hex(0xF1F5FF),
            modal_card_bg: Color::hex(0xFFFFFF),
            modal_border: Color::hex(0xD6DFF5),
            success_dot: Color::hex(0x10B981),
            danger_text: Color::hex(0xBE123C),
            danger_hover_bg: Color::hex(0xFFF1F2),
            traffic_red: Color::hex(0xFF5F56),
            traffic_yellow: Color::hex(0xFFBD2E),
            traffic_green: Color::hex(0x27C93F),
            badge_pdf_bg: Color::hex(0xFFE4E6),
            badge_pdf_fg: Color::hex(0xBE123C),
            badge_xls_bg: Color::hex(0xD1FAE5),
            badge_xls_fg: Color::hex(0x047857),
            badge_doc_bg: Color::hex(0xDBEAFE),
            badge_doc_fg: Color::hex(0x1D4ED8),
            badge_generic_bg: Color::hex(0xEEF2FF),
            badge_generic_fg: Color::hex(0x4338CA),
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            primary: Color::hex(0x6366F1),
            on_primary: Color::hex(0xFFFFFF),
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
            backdrop: Color::hex(0x070B14),
            glass_titlebar: Color::hex(0x0F172A).alpha(0.72),
            glass_sidebar: Color::hex(0x0F172A).alpha(0.70),
            glass_list_pane: Color::hex(0x0F172A).alpha(0.78),
            glass_reading: Color::hex(0x0F172A).alpha(0.89),
            glass_pill: Color::hex(0x1E293B).alpha(0.58),
            glass_search: Color::hex(0x020617).alpha(0.48),
            glass_border: Color::hex(0xFFFFFF).alpha(0.10),
            glass_border_subtle: Color::hex(0xFFFFFF).alpha(0.08),
            nav_active_bg: Color::hex(0x6366F1).alpha(0.20),
            nav_active_border: Color::hex(0x818CF8).alpha(0.38),
            nav_hover_bg: Color::hex(0x1E293B).alpha(0.55),
            card_idle_bg: Color::hex(0x1E293B).alpha(0.45),
            card_idle_border: Color::hex(0xFFFFFF).alpha(0.07),
            card_hover_bg: Color::hex(0x1E293B).alpha(0.65),
            card_selected_bg: Color::hex(0x4F46E5).alpha(0.22),
            card_selected_border: Color::hex(0x818CF8).alpha(0.55),
            toolbar_bg: Color::hex(0x0F172A).alpha(0.55),
            toolbar_btn_elevated: Color::hex(0x1E293B).alpha(0.92),
            compose_btn_bg: Color::hex(0x5B55EE),
            compose_btn_hover: Color::hex(0x4F46E5),
            compose_kbd_bg: Color::hex(0x4338CA),
            scrim: Color::hex(0x020617).alpha(175.0 / 255.0),
            modal_surface: Color::hex(0x111A2E),
            modal_sidebar: Color::hex(0x0D1426),
            modal_card_bg: Color::hex(0x162138),
            modal_border: Color::hex(0x2A3856),
            success_dot: Color::hex(0x34D399),
            danger_text: Color::hex(0xF87171),
            danger_hover_bg: Color::hex(0x2D1924),
            traffic_red: Color::hex(0xFF5F56),
            traffic_yellow: Color::hex(0xFFBD2E),
            traffic_green: Color::hex(0x27C93F),
            badge_pdf_bg: Color::hex(0x3B1A26),
            badge_pdf_fg: Color::hex(0xFDA4AF),
            badge_xls_bg: Color::hex(0x11322A),
            badge_xls_fg: Color::hex(0x6EE7B7),
            badge_doc_bg: Color::hex(0x172947),
            badge_doc_fg: Color::hex(0x93C5FD),
            badge_generic_bg: Color::hex(0x1F244D),
            badge_generic_fg: Color::hex(0xA5B4FC),
        }
    }

    #[allow(dead_code)]
    pub fn label_pill_colors(&self, base: Color) -> (Color, Color, Color) {
        if self.is_dark {
            (
                self.glass_reading.mix(base, 0.24),
                base.mix(Color::hex(0xF8FAFC), 0.55),
                base.mix(self.glass_border, 0.40),
            )
        } else {
            let (bg, fg) = self.label_tint(base);
            let border = bg.mix(base, 0.28);
            (bg, fg, border)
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
        let selection = if self.is_dark {
            Color::hex(0x6366F1).alpha(0.50)
        } else {
            Color::hex(0x3B82F6).alpha(0.32)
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
            selection,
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
