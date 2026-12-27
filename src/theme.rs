// ============================================================================
// theme.rs — Translucent Studio Glass Color Palettes & egui Skin System
// ============================================================================

use egui::{Color32, CornerRadius, Shadow, Stroke, Visuals};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn to_egui_color32(self) -> Color32 {
        Color32::from_rgb(self.0, self.1, self.2)
    }

    pub fn to_egui_alpha(self, alpha: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(self.0, self.1, self.2, alpha)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    StudioObsidian,
    CyberpunkNeon,
    WarmAnalog,
    MatrixEmerald,
}

pub const ALL_THEMES: [ThemeMode; 4] = [
    ThemeMode::StudioObsidian,
    ThemeMode::CyberpunkNeon,
    ThemeMode::WarmAnalog,
    ThemeMode::MatrixEmerald,
];

#[derive(Clone, Debug)]
pub struct Theme {
    #[allow(dead_code)]
    pub mode: ThemeMode,
    pub name: &'static str,
    pub panel_bg: Rgb,
    pub card_bg: Rgb,
    pub toolbar_bg: Rgb,
    pub btn_bg: Rgb,
    pub border: Rgb,
    pub accent: Rgb,
    pub accent_alt: Rgb,
    pub accent_fg: Rgb,
    pub text_main: Rgb,
    pub text_muted: Rgb,
    pub danger: Rgb,
    pub success: Rgb,
}

impl Theme {
    pub fn get(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::StudioObsidian => Self {
                mode,
                name: "Studio Obsidian",
                panel_bg: Rgb(14, 18, 28),
                card_bg: Rgb(22, 28, 42),
                toolbar_bg: Rgb(11, 14, 22),
                btn_bg: Rgb(34, 44, 66),
                border: Rgb(56, 72, 106),
                accent: Rgb(56, 189, 248),
                accent_alt: Rgb(168, 85, 247),
                accent_fg: Rgb(10, 14, 22),
                text_main: Rgb(241, 245, 249),
                text_muted: Rgb(148, 163, 184),
                danger: Rgb(244, 63, 94),
                success: Rgb(34, 197, 94),
            },
            ThemeMode::CyberpunkNeon => Self {
                mode,
                name: "Cyberpunk Neon",
                panel_bg: Rgb(10, 10, 18),
                card_bg: Rgb(18, 16, 34),
                toolbar_bg: Rgb(7, 7, 14),
                btn_bg: Rgb(32, 24, 56),
                border: Rgb(84, 54, 138),
                accent: Rgb(0, 242, 255),
                accent_alt: Rgb(255, 42, 165),
                accent_fg: Rgb(8, 8, 14),
                text_main: Rgb(248, 250, 255),
                text_muted: Rgb(192, 132, 252),
                danger: Rgb(255, 56, 100),
                success: Rgb(0, 255, 170),
            },
            ThemeMode::WarmAnalog => Self {
                mode,
                name: "Warm Analog",
                panel_bg: Rgb(24, 19, 16),
                card_bg: Rgb(35, 28, 23),
                toolbar_bg: Rgb(18, 14, 12),
                btn_bg: Rgb(54, 42, 34),
                border: Rgb(96, 75, 58),
                accent: Rgb(245, 158, 11),
                accent_alt: Rgb(239, 68, 68),
                accent_fg: Rgb(22, 16, 10),
                text_main: Rgb(254, 243, 199),
                text_muted: Rgb(196, 160, 126),
                danger: Rgb(239, 68, 68),
                success: Rgb(132, 204, 22),
            },
            ThemeMode::MatrixEmerald => Self {
                mode,
                name: "Matrix Emerald",
                panel_bg: Rgb(9, 16, 12),
                card_bg: Rgb(15, 26, 20),
                toolbar_bg: Rgb(7, 12, 9),
                btn_bg: Rgb(24, 42, 32),
                border: Rgb(44, 86, 64),
                accent: Rgb(16, 185, 129),
                accent_alt: Rgb(52, 211, 153),
                accent_fg: Rgb(7, 14, 10),
                text_main: Rgb(220, 252, 231),
                text_muted: Rgb(110, 231, 183),
                danger: Rgb(248, 113, 113),
                success: Rgb(74, 222, 128),
            },
        }
    }

    pub fn apply_to_egui(&self, ctx: &egui::Context) {
        let mut visuals = Visuals::dark();

        let glass_panel = self.panel_bg.to_egui_alpha(228);
        let glass_window = self.panel_bg.to_egui_alpha(238);
        let card_fill = self.card_bg.to_egui_alpha(220);
        let btn_idle = self.btn_bg.to_egui_alpha(195);
        let btn_hover = self.btn_bg.to_egui_alpha(245);
        let border_col = self.border.to_egui_alpha(185);
        let accent = self.accent.to_egui_color32();
        let text_main = self.text_main.to_egui_color32();
        let text_muted = self.text_muted.to_egui_color32();

        visuals.override_text_color = Some(text_main);
        visuals.panel_fill = glass_panel;
        visuals.window_fill = glass_window;
        visuals.window_stroke = Stroke::new(1.0_f32, border_col);
        visuals.window_corner_radius = CornerRadius::same(12);
        visuals.window_shadow = Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(130),
        };
        visuals.popup_shadow = Shadow {
            offset: [0, 6],
            blur: 16,
            spread: 0,
            color: Color32::from_black_alpha(120),
        };
        visuals.faint_bg_color = self.card_bg.to_egui_alpha(140);
        visuals.extreme_bg_color = self.toolbar_bg.to_egui_alpha(235);
        visuals.hyperlink_color = accent;
        visuals.warn_fg_color = Rgb(250, 204, 21).to_egui_color32();
        visuals.error_fg_color = self.danger.to_egui_color32();

        visuals.selection.bg_fill = self.accent.to_egui_alpha(80);
        visuals.selection.stroke = Stroke::new(1.2_f32, accent);

        visuals.widgets.noninteractive.bg_fill = card_fill;
        visuals.widgets.noninteractive.weak_bg_fill = card_fill;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border_col);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text_muted);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(7);

        visuals.widgets.inactive.bg_fill = btn_idle;
        visuals.widgets.inactive.weak_bg_fill = btn_idle;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, self.border.to_egui_alpha(130));
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text_main);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(7);

        visuals.widgets.hovered.bg_fill = btn_hover;
        visuals.widgets.hovered.weak_bg_fill = btn_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.2_f32, accent);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, text_main);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(7);

        visuals.widgets.active.bg_fill = self.accent.to_egui_alpha(190);
        visuals.widgets.active.weak_bg_fill = self.accent.to_egui_alpha(190);
        visuals.widgets.active.bg_stroke = Stroke::new(1.4_f32, accent);
        visuals.widgets.active.fg_stroke = Stroke::new(1.2_f32, self.accent_fg.to_egui_color32());
        visuals.widgets.active.corner_radius = CornerRadius::same(7);

        visuals.widgets.open.bg_fill = btn_hover;
        visuals.widgets.open.weak_bg_fill = btn_hover;
        visuals.widgets.open.bg_stroke = Stroke::new(1.2_f32, accent);
        visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, text_main);
        visuals.widgets.open.corner_radius = CornerRadius::same(7);

        let mut style = (*ctx.style()).clone();
        style.visuals = visuals;
        style.spacing.item_spacing = egui::vec2(7.0, 6.0);
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        style.spacing.window_margin = egui::Margin::same(12);
        ctx.set_style(style);
    }
}
