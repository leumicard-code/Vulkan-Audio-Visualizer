// ============================================================================
// ui.rs — Modern Translucent Studio HUD, Virtualized Preset Browser & Modals
// ============================================================================

use egui::{
    Align, Color32, Context, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Sense,
    SidePanel, Stroke, TextureHandle, TextureOptions, TopBottomPanel, Ui, Vec2, Window,
};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use crate::audio::{spawn_list_monitor_sources, AudioStatus};
use crate::config::{FpsLimit, UserConfig};
use crate::dsp_fft::AudioFeatures;
use crate::presets::{PresetFilter, PresetKind, PresetManager};
use crate::theme::{Theme, ThemeMode, ALL_THEMES};

const VULKAN_ABOUT_PNG: &[u8] = include_bytes!("../assets/vulkan_logo_about.png");
const HUD_IDLE_HIDE_SECS: f32 = 3.0;

#[derive(Clone, Debug)]
pub enum UiAction {
    ActivatePreset(usize),
    PrevPreset,
    NextPreset,
    RandomPreset(Option<PresetKind>),
    ReloadActive,
    ToggleFullscreen,
    SwitchAudioSource(Option<String>),
    SetAudioEnabled(bool),
    SetAutoCycle(u32),
    SetFpsMode(FpsLimit),
    SetRenderScale(f32),
    SetOverlayEnabled(bool),
    TriggerOverlay,
    SetTheme(ThemeMode),
    ImportMilkDropDir(String),
    RescanAllPresets,
    Quit,
}

pub struct UiSnapshot<'a> {
    pub presets: &'a PresetManager,
    pub config: &'a UserConfig,
    pub theme: &'a Theme,
    pub features: &'a AudioFeatures,
    pub audio_status: &'a AudioStatus,
    pub audio_paused: bool,
    pub is_fullscreen: bool,
    pub fps: f32,
    pub gpu_adapter: &'a str,
    pub gpu_backend: &'a str,
    pub last_shader_error: Option<&'a str>,
}

pub struct UiState {
    // Auto-hiding top studio bar
    last_pointer_activity: Instant,
    hud_alpha: f32,

    // Panels & modals
    pub browser_open: bool,
    pub settings_open: bool,
    pub about_open: bool,
    focus_search_next_frame: bool,

    // Preset browser filter state & cached virtualized results
    search_query: String,
    kind_filter: PresetFilter,
    selected_category: Option<String>,
    highlighted_row: Option<usize>,
    filtered_indices: Vec<usize>,
    cached_query: String,
    cached_kind: PresetFilter,
    cached_category: Option<String>,
    cached_generation: u64,
    preset_generation: u64,

    // Async background tasks (never block Vulkan render thread)
    monitor_sources: Vec<String>,
    sources_rx: Option<mpsc::Receiver<Vec<String>>>,
    folder_picker_rx: Option<mpsc::Receiver<Option<String>>>,

    // Cached About modal Vulkan logo texture (uploaded once)
    about_logo: Option<TextureHandle>,
    about_logo_attempted: bool,
}

impl UiState {
    pub fn new() -> Self {
        let mut s = Self {
            last_pointer_activity: Instant::now(),
            hud_alpha: 1.0,
            browser_open: false,
            settings_open: false,
            about_open: false,
            focus_search_next_frame: false,
            search_query: String::new(),
            kind_filter: PresetFilter::All,
            selected_category: None,
            highlighted_row: None,
            filtered_indices: Vec::new(),
            cached_query: String::new(),
            cached_kind: PresetFilter::All,
            cached_category: None,
            cached_generation: u64::MAX,
            preset_generation: 1,
            monitor_sources: Vec::new(),
            sources_rx: None,
            folder_picker_rx: None,
            about_logo: None,
            about_logo_attempted: false,
        };
        s.request_monitor_rescan();
        s
    }

    pub fn notify_pointer_activity(&mut self) {
        self.last_pointer_activity = Instant::now();
    }

    pub fn bump_presets_generation(&mut self) {
        self.preset_generation = self.preset_generation.wrapping_add(1);
    }

    pub fn open_browser(&mut self) {
        self.browser_open = true;
        self.focus_search_next_frame = true;
        self.notify_pointer_activity();
    }

    pub fn toggle_browser(&mut self) {
        if self.browser_open {
            self.browser_open = false;
        } else {
            self.open_browser();
        }
    }

    pub fn has_open_overlay(&self) -> bool {
        self.browser_open || self.settings_open || self.about_open
    }

    /// Handles `Esc`: closes topmost modal/drawer and returns `true` if something was closed.
    pub fn close_topmost(&mut self) -> bool {
        if self.about_open {
            self.about_open = false;
            return true;
        }
        if self.settings_open {
            self.settings_open = false;
            return true;
        }
        if self.browser_open {
            self.browser_open = false;
            return true;
        }
        false
    }

    pub fn request_monitor_rescan(&mut self) {
        self.sources_rx = Some(spawn_list_monitor_sources());
    }

    pub fn spawn_folder_picker(&mut self) {
        if self.folder_picker_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let picked = pick_milkdrop_directory_blocking();
            let _ = tx.send(picked);
        });
        self.folder_picker_rx = Some(rx);
    }

    pub fn poll_background_tasks(&mut self, actions: &mut Vec<UiAction>) {
        if let Some(ref rx) = self.sources_rx {
            match rx.try_recv() {
                Ok(list) => {
                    self.monitor_sources = list;
                    self.sources_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.sources_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(ref rx) = self.folder_picker_rx {
            match rx.try_recv() {
                Ok(maybe_dir) => {
                    self.folder_picker_rx = None;
                    if let Some(dir) = maybe_dir {
                        actions.push(UiAction::ImportMilkDropDir(dir));
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.folder_picker_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    pub fn draw(&mut self, ctx: &Context, snap: &UiSnapshot<'_>, dt: f32) -> Vec<UiAction> {
        let mut actions = Vec::new();
        self.poll_background_tasks(&mut actions);

        // Keep HUD visible whenever pointer moved recently or any drawer/modal is open
        let keep_visible = self.has_open_overlay()
            || self.last_pointer_activity.elapsed().as_secs_f32() < HUD_IDLE_HIDE_SECS
            || ctx.is_pointer_over_area();

        let target_alpha = if keep_visible { 1.0 } else { 0.0 };
        let speed = if target_alpha > self.hud_alpha { 12.0 } else { 3.2 };
        self.hud_alpha += (target_alpha - self.hud_alpha) * (1.0 - (-dt * speed).exp());
        if self.hud_alpha < 0.008 && target_alpha == 0.0 {
            self.hud_alpha = 0.0;
        }

        if self.hud_alpha > 0.01 {
            self.draw_top_bar(ctx, snap, &mut actions);
        }

        if self.browser_open {
            self.draw_preset_browser(ctx, snap, &mut actions);
        }

        if self.settings_open {
            self.draw_settings_modal(ctx, snap, &mut actions);
        }

        if self.about_open {
            self.draw_about_modal(ctx, snap);
        }

        actions
    }

    fn draw_top_bar(&mut self, ctx: &Context, snap: &UiSnapshot<'_>, actions: &mut Vec<UiAction>) {
        let a = self.hud_alpha.clamp(0.0, 1.0);
        let bg_alpha = (218.0 * a) as u8;
        let border_alpha = (165.0 * a) as u8;
        let t = snap.theme;

        let frame = Frame::new()
            .fill(t.toolbar_bg.to_egui_alpha(bg_alpha))
            .stroke(Stroke::new(1.0_f32, t.border.to_egui_alpha(border_alpha)))
            .inner_margin(Margin::symmetric(10, 6));

        TopBottomPanel::top("studio_top_bar")
            .frame(frame)
            .show_separator_line(false)
            .show(ctx, |ui| {
                ui.multiply_opacity(a);
                ui.horizontal(|ui| {
                    // Left: Format badge + active preset title
                    if let Some(active) = snap.presets.active_preset() {
                        let (badge_txt, badge_bg) = match active.kind {
                            PresetKind::MilkDrop => ("MILK", Color32::from_rgb(190, 28, 58)),
                            PresetKind::Wgsl => ("WGSL", Color32::from_rgb(14, 116, 168)),
                        };
                        Frame::new()
                            .fill(badge_bg)
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(badge_txt)
                                        .size(10.5)
                                        .strong()
                                        .color(Color32::WHITE),
                                );
                            });

                        let title = truncate_chars(&active.name, 34);
                        ui.label(
                            RichText::new(title)
                                .strong()
                                .size(13.5)
                                .color(t.text_main.to_egui_color32()),
                        );
                    }

                    ui.separator();

                    // Quick navigation controls
                    if ui
                        .button("◀")
                        .on_hover_text("Previous Preset (Left / P)")
                        .clicked()
                    {
                        actions.push(UiAction::PrevPreset);
                    }
                    if ui
                        .button("▶")
                        .on_hover_text("Next Preset (Right / N)")
                        .clicked()
                    {
                        actions.push(UiAction::NextPreset);
                    }
                    if ui
                        .button("🎲")
                        .on_hover_text("Random Preset — Any (Space / R)")
                        .clicked()
                    {
                        actions.push(UiAction::RandomPreset(None));
                    }
                    if ui
                        .button("Milk")
                        .on_hover_text("Random MilkDrop Preset (M)")
                        .clicked()
                    {
                        actions.push(UiAction::RandomPreset(Some(PresetKind::MilkDrop)));
                    }

                    ui.separator();

                    // Compact real-time Bass / Mid / Treble / Beat meters + FPS pill
                    draw_audio_meters(ui, snap.features, t);

                    Frame::new()
                        .fill(t.card_bg.to_egui_alpha(200))
                        .stroke(Stroke::new(1.0_f32, t.border.to_egui_alpha(120)))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("{:.0} FPS", snap.fps))
                                    .monospace()
                                    .size(11.0)
                                    .color(t.text_muted.to_egui_color32()),
                            );
                        });

                    // Right-aligned Studio actions
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let fs_lbl = if snap.is_fullscreen { "Exit FS" } else { "Fullscreen" };
                        if ui
                            .button(fs_lbl)
                            .on_hover_text("Toggle Fullscreen (F11 / F)")
                            .clicked()
                        {
                            actions.push(UiAction::ToggleFullscreen);
                        }

                        if ui
                            .selectable_label(self.about_open, "About")
                            .on_hover_text("About & Hotkeys")
                            .clicked()
                        {
                            self.about_open = !self.about_open;
                            if self.about_open {
                                self.settings_open = false;
                            }
                        }

                        if ui
                            .selectable_label(self.settings_open, "Settings")
                            .on_hover_text("Audio Monitor, Frame Rate, Auto-Cycle, Themes & Import")
                            .clicked()
                        {
                            self.settings_open = !self.settings_open;
                            if self.settings_open {
                                self.about_open = false;
                                self.request_monitor_rescan();
                            }
                        }

                        if ui
                            .selectable_label(self.browser_open, "Presets")
                            .on_hover_text("Browse & Search All Presets (Ctrl+P or /)")
                            .clicked()
                        {
                            self.toggle_browser();
                        }
                    });
                });
            });
    }

    fn ensure_filtered_cache(&mut self, presets: &PresetManager) {
        if self.cached_generation == self.preset_generation
            && self.cached_query == self.search_query
            && self.cached_kind == self.kind_filter
            && self.cached_category == self.selected_category
        {
            return;
        }
        self.filtered_indices = presets.filter_indices_with(
            &self.search_query,
            self.kind_filter,
            self.selected_category.as_deref(),
        );
        self.cached_query = self.search_query.clone();
        self.cached_kind = self.kind_filter;
        self.cached_category = self.selected_category.clone();
        self.cached_generation = self.preset_generation;

        // Keep highlight valid inside filtered bounds
        let active_idx = presets.active_idx();
        self.highlighted_row = self
            .filtered_indices
            .iter()
            .position(|&i| i == active_idx)
            .or(if self.filtered_indices.is_empty() { None } else { Some(0) });
    }

    fn draw_preset_browser(
        &mut self,
        ctx: &Context,
        snap: &UiSnapshot<'_>,
        actions: &mut Vec<UiAction>,
    ) {
        let t = snap.theme;
        let categories = snap.presets.top_categories();
        if let Some(ref sel_cat) = self.selected_category {
            if !categories.iter().any(|(c, _)| c == sel_cat) {
                self.selected_category = None;
            }
        }
        self.ensure_filtered_cache(snap.presets);

        let (wgsl_n, milk_n) = snap.presets.counts();
        let panel_frame = Frame::new()
            .fill(t.panel_bg.to_egui_alpha(228))
            .stroke(Stroke::new(1.0_f32, t.border.to_egui_alpha(190)))
            .inner_margin(Margin::same(10));

        SidePanel::left("preset_browser_drawer")
            .resizable(true)
            .default_width(412.0)
            .min_width(340.0)
            .max_width(600.0)
            .frame(panel_frame)
            .show(ctx, |ui| {
                // Header
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Preset Browser")
                            .strong()
                            .size(15.0)
                            .color(t.accent.to_egui_color32()),
                    );
                    ui.label(
                        RichText::new(format!("({wgsl_n} WGSL · {milk_n} MilkDrop)"))
                            .size(11.5)
                            .color(t.text_muted.to_egui_color32()),
                    );
                    ui.add_space(16.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("×").on_hover_text("Close (Esc)").clicked() {
                            self.browser_open = false;
                        }
                    });
                });

                ui.add_space(4.0);

                // Search input (auto-focused on open)
                let search_resp = ui.add_sized(
                    [ui.available_width(), 28.0],
                    egui::TextEdit::singleline(&mut self.search_query)
                        .hint_text("Search name, author, category..."),
                );
                if self.focus_search_next_frame {
                    search_resp.request_focus();
                    self.focus_search_next_frame = false;
                }

                // Segmented All | MilkDrop | WGSL filter
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.kind_filter, PresetFilter::All, "All");
                    ui.selectable_value(
                        &mut self.kind_filter,
                        PresetFilter::MilkDropOnly,
                        "MilkDrop",
                    );
                    ui.selectable_value(&mut self.kind_filter, PresetFilter::WgslOnly, "WGSL");

                    if !self.search_query.is_empty() || self.selected_category.is_some() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Clear").clicked() {
                                self.search_query.clear();
                                self.selected_category = None;
                            }
                        });
                    }
                });

                // Dynamic category dropdown (rebuilt live after Import/Rescan)
                let cat_label = self
                    .selected_category
                    .as_deref()
                    .unwrap_or("All Categories")
                    .to_string();
                egui::ComboBox::from_id_salt("preset_category_combo")
                    .selected_text(truncate_chars(&cat_label, 38))
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.selected_category, None, "All Categories");
                        for (cat, count) in &categories {
                            let label = format!("{cat} ({count})");
                            ui.selectable_value(
                                &mut self.selected_category,
                                Some(cat.clone()),
                                label,
                            );
                        }
                    });

                self.ensure_filtered_cache(snap.presets);

                // Handle keyboard Up/Down/Enter inside browser
                let n_rows = self.filtered_indices.len();
                if n_rows > 0 {
                    let (pressed_down, pressed_up, pressed_enter) = ctx.input(|i| {
                        (
                            i.key_pressed(egui::Key::ArrowDown),
                            i.key_pressed(egui::Key::ArrowUp),
                            i.key_pressed(egui::Key::Enter),
                        )
                    });
                    if pressed_down {
                        let next = self
                            .highlighted_row
                            .map(|r| (r + 1).min(n_rows - 1))
                            .unwrap_or(0);
                        self.highlighted_row = Some(next);
                    } else if pressed_up {
                        let prev = self
                            .highlighted_row
                            .map(|r| r.saturating_sub(1))
                            .unwrap_or(0);
                        self.highlighted_row = Some(prev);
                    }
                    if pressed_enter {
                        let row = self.highlighted_row.unwrap_or(0).min(n_rows - 1);
                        if let Some(&preset_idx) = self.filtered_indices.get(row) {
                            actions.push(UiAction::ActivatePreset(preset_idx));
                        }
                    }
                }

                ui.label(
                    RichText::new(format!(
                        "Showing {} presets · Click or Enter to preview live",
                        n_rows
                    ))
                    .size(11.0)
                    .color(t.text_muted.to_egui_color32()),
                );
                ui.separator();

                // Virtualized O(1) list across 10,000+ presets
                let footer_h = 38.0;
                let list_h = (ui.available_height() - footer_h).max(120.0);
                let row_h = 26.0;
                let active_idx = snap.presets.active_idx();

                ScrollArea::vertical()
                    .id_salt("preset_virtual_scroll")
                    .max_height(list_h)
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, n_rows, |ui, row_range| {
                        for row_i in row_range {
                            let Some(&p_idx) = self.filtered_indices.get(row_i) else {
                                continue;
                            };
                            let p = &snap.presets.presets()[p_idx];
                            let is_active = p_idx == active_idx;
                            let is_highlighted = self.highlighted_row == Some(row_i);

                            let fill = if is_active {
                                t.accent.to_egui_alpha(72)
                            } else if is_highlighted {
                                t.btn_bg.to_egui_alpha(150)
                            } else {
                                Color32::TRANSPARENT
                            };
                            let stroke = if is_active {
                                Stroke::new(1.0_f32, t.accent.to_egui_color32())
                            } else {
                                Stroke::NONE
                            };

                            let resp = Frame::new()
                                .fill(fill)
                                .stroke(stroke)
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(Margin::symmetric(6, 3))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let (tag, tag_col) = match p.kind {
                                            PresetKind::MilkDrop => {
                                                ("MILK", Color32::from_rgb(225, 72, 100))
                                            }
                                            PresetKind::Wgsl => {
                                                ("WGSL", Color32::from_rgb(56, 189, 248))
                                            }
                                        };
                                        ui.label(
                                            RichText::new(tag)
                                                .monospace()
                                                .strong()
                                                .size(10.0)
                                                .color(tag_col),
                                        );
                                        ui.label(
                                            RichText::new(truncate_chars(&p.name, 42))
                                                .size(12.5)
                                                .color(if is_active {
                                                    Color32::WHITE
                                                } else {
                                                    t.text_main.to_egui_color32()
                                                }),
                                        );
                                    });
                                })
                                .response
                                .interact(Sense::click());

                            if resp.clicked() {
                                self.highlighted_row = Some(row_i);
                                actions.push(UiAction::ActivatePreset(p_idx));
                            }
                            if resp.hovered() {
                                resp.on_hover_text(format!("{}\n{}", p.name, p.category));
                            }
                        }
                    });

                ui.separator();

                // Footer navigation
                ui.horizontal(|ui| {
                    if ui.button("◀ Prev").clicked() {
                        actions.push(UiAction::PrevPreset);
                    }
                    if ui.button("Next ▶").clicked() {
                        actions.push(UiAction::NextPreset);
                    }
                    if ui.button("Rand Milk").clicked() {
                        actions.push(UiAction::RandomPreset(Some(PresetKind::MilkDrop)));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Import...").clicked() {
                            self.spawn_folder_picker();
                        }
                    });
                });
            });
    }

    fn draw_settings_modal(
        &mut self,
        ctx: &Context,
        snap: &UiSnapshot<'_>,
        actions: &mut Vec<UiAction>,
    ) {
        let t = snap.theme;
        let mut open = self.settings_open;

        Window::new("Studio Settings & Audio")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(470.0)
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-14.0, 50.0))
            .show(ctx, |ui| {
                // ---- Audio Monitor Section ----
                ui.label(
                    RichText::new("System Audio Monitor (PipeWire / PulseAudio)")
                        .strong()
                        .color(t.accent.to_egui_color32()),
                );
                ui.add_space(4.0);

                // Live connection badge
                ui.horizontal(|ui| {
                    let (badge_txt, badge_col) = if snap.audio_paused {
                        ("PAUSED", Color32::from_rgb(234, 179, 8))
                    } else if snap.audio_status.connected {
                        ("LIVE", t.success.to_egui_color32())
                    } else if snap.audio_status.last_error.is_some() {
                        ("RECONNECTING", t.danger.to_egui_color32())
                    } else {
                        ("CONNECTING", t.accent.to_egui_color32())
                    };
                    Frame::new()
                        .fill(badge_col.linear_multiply(0.25))
                        .stroke(Stroke::new(1.0_f32, badge_col))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.label(RichText::new(badge_txt).size(10.5).strong().color(badge_col));
                        });
                    ui.label(
                        RichText::new(truncate_chars(&snap.audio_status.active_source, 46))
                            .size(12.0)
                            .color(t.text_main.to_egui_color32()),
                    );
                });

                if let Some(ref err) = snap.audio_status.last_error {
                    if !snap.audio_paused {
                        ui.label(
                            RichText::new(truncate_chars(err, 72))
                                .size(11.0)
                                .color(t.danger.to_egui_color32()),
                        );
                    }
                }

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let current_sel = snap
                        .config
                        .monitor_source
                        .as_deref()
                        .unwrap_or("Auto-Detect (@DEFAULT_MONITOR@)");
                    egui::ComboBox::from_id_salt("monitor_source_combo")
                        .selected_text(truncate_chars(current_sel, 36))
                        .width(310.0)
                        .show_ui(ui, |ui| {
                            let is_auto = snap.config.monitor_source.is_none();
                            if ui
                                .selectable_label(is_auto, "Auto-Detect (@DEFAULT_MONITOR@)")
                                .clicked()
                            {
                                actions.push(UiAction::SwitchAudioSource(None));
                            }
                            for src in &self.monitor_sources {
                                let selected =
                                    snap.config.monitor_source.as_deref() == Some(src.as_str());
                                if ui.selectable_label(selected, src).clicked() {
                                    actions.push(UiAction::SwitchAudioSource(Some(src.clone())));
                                }
                            }
                        });

                    let scanning = self.sources_rx.is_some();
                    if ui
                        .add_enabled(!scanning, egui::Button::new(if scanning { "..." } else { "Rescan" }))
                        .clicked()
                    {
                        self.request_monitor_rescan();
                    }
                });

                let mut audio_enabled = !snap.audio_paused;
                if ui
                    .checkbox(&mut audio_enabled, "Audio Monitor Enabled")
                    .changed()
                {
                    actions.push(UiAction::SetAudioEnabled(audio_enabled));
                }

                ui.separator();

                // ---- Performance / Power ----
                ui.label(
                    RichText::new("Performance / Power")
                        .strong()
                        .color(t.accent.to_egui_color32()),
                );
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    ui.label("Frame Limit:");
                    for (mode, lbl) in [
                        (FpsLimit::VSync, "VSync"),
                        (FpsLimit::Fps30, "30"),
                        (FpsLimit::Fps60, "60"),
                        (FpsLimit::Fps120, "120"),
                        (FpsLimit::Uncapped, "Uncapped"),
                    ] {
                        if ui
                            .selectable_label(snap.config.fps_mode == mode, lbl)
                            .clicked()
                        {
                            actions.push(UiAction::SetFpsMode(mode));
                        }
                    }
                });

                ui.horizontal(|ui| {
                    ui.label("Render Scale:");
                    for (scale, lbl) in [(1.0_f32, "100%"), (0.75_f32, "75%"), (0.5_f32, "50%")] {
                        let active = (snap.config.render_scale - scale).abs() < 0.05;
                        if ui
                            .selectable_label(active, lbl)
                            .on_hover_text(
                                "Scales internal shader resolution to lower GPU load while keeping HUD sharp",
                            )
                            .clicked()
                        {
                            actions.push(UiAction::SetRenderScale(scale));
                        }
                    }
                });

                ui.separator();

                // ---- Playback & Overlay ----
                ui.label(
                    RichText::new("Visualizer & Overlay")
                        .strong()
                        .color(t.accent.to_egui_color32()),
                );
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    ui.label("Auto-Cycle:");
                    for (sec, lbl) in [(0u32, "Off"), (15, "15s"), (30, "30s"), (60, "60s")] {
                        if ui
                            .selectable_label(snap.config.auto_cycle_sec == sec, lbl)
                            .clicked()
                        {
                            actions.push(UiAction::SetAutoCycle(sec));
                        }
                    }
                });

                ui.horizontal(|ui| {
                    let mut show_ov = snap.config.show_overlay;
                    if ui
                        .checkbox(&mut show_ov, "Auto-Fade Overlay & Vulkan Watermark")
                        .changed()
                    {
                        actions.push(UiAction::SetOverlayEnabled(show_ov));
                    }
                    if ui.small_button("Show (I)").clicked() {
                        actions.push(UiAction::TriggerOverlay);
                    }
                });

                ui.separator();

                // ---- UI Theme ----
                ui.label(
                    RichText::new("Studio UI Theme")
                        .strong()
                        .color(t.accent.to_egui_color32()),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for mode in ALL_THEMES {
                        let th = Theme::get(mode);
                        if ui
                            .selectable_label(snap.config.theme == mode, th.name)
                            .clicked()
                        {
                            actions.push(UiAction::SetTheme(mode));
                        }
                    }
                });

                ui.separator();

                // ---- Presets & MilkDrop Folders ----
                ui.label(
                    RichText::new("Preset Packs & Shaders")
                        .strong()
                        .color(t.accent.to_egui_color32()),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let picking = self.folder_picker_rx.is_some();
                    if ui
                        .add_enabled(
                            !picking,
                            egui::Button::new(if picking {
                                "Choosing Folder..."
                            } else {
                                "Import MilkDrop Folder..."
                            }),
                        )
                        .clicked()
                    {
                        self.spawn_folder_picker();
                    }
                    if ui.button("Rescan All Presets & Textures").clicked() {
                        actions.push(UiAction::RescanAllPresets);
                    }
                    if ui
                        .button("Reload (F5)")
                        .on_hover_text("Hot-reload active preset from disk")
                        .clicked()
                    {
                        actions.push(UiAction::ReloadActive);
                    }
                });

                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "WGSL Dir: {}",
                        snap.presets.shader_dir().display()
                    ))
                    .size(11.0)
                    .color(t.text_muted.to_egui_color32()),
                );
                let milk_dirs_count = snap.presets.milkdrop_dirs().len();
                let tex_dirs_count = snap.presets.texture_dirs().len();
                ui.label(
                    RichText::new(format!(
                        "MilkDrop Roots: {milk_dirs_count}  ·  Texture Roots: {tex_dirs_count}"
                    ))
                    .size(11.0)
                    .color(t.text_muted.to_egui_color32()),
                );

                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .button(
                            RichText::new("Quit (Ctrl+Q)").color(t.danger.to_egui_color32()),
                        )
                        .clicked()
                    {
                        actions.push(UiAction::Quit);
                    }
                });
            });

        self.settings_open = open;
    }

    fn ensure_about_logo(&mut self, ctx: &Context) {
        if self.about_logo_attempted {
            return;
        }
        self.about_logo_attempted = true;
        if let Ok(img) = image::load_from_memory(VULKAN_ABOUT_PNG) {
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let handle =
                ctx.load_texture("vulkan_about_logo", color_img, TextureOptions::LINEAR);
            self.about_logo = Some(handle);
        }
    }

    fn draw_about_modal(&mut self, ctx: &Context, snap: &UiSnapshot<'_>) {
        self.ensure_about_logo(ctx);
        let t = snap.theme;
        let (wgsl_n, milk_n) = snap.presets.counts();
        let tex_n = snap.presets.texture_dirs().len();

        let mut open = self.about_open;
        Window::new("About Vulkan Audio Visualizer")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(500.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                // Crisp light card for Khronos Vulkan logo
                Frame::new()
                    .fill(Color32::from_rgb(245, 247, 251))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            if let Some(ref tex) = self.about_logo {
                                let sz = tex.size_vec2();
                                let scale = (410.0 / sz.x.max(1.0)).min(76.0 / sz.y.max(1.0)).min(1.0);
                                ui.image((tex.id(), sz * scale));
                            } else {
                                ui.label(
                                    RichText::new("VULKAN")
                                        .size(28.0)
                                        .strong()
                                        .color(Color32::from_rgb(172, 22, 44)),
                                );
                            }
                        });
                    });

                ui.vertical_centered(|ui| {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Vulkan™/® Logo: Khronos Group (Public Domain) · Unaffiliated project",
                        )
                        .size(11.0)
                        .color(t.text_muted.to_egui_color32()),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(concat!(
                            "Vulkan Audio Visualizer v",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .strong()
                        .size(17.0)
                        .color(t.text_main.to_egui_color32()),
                    );
                });

                ui.add_space(6.0);
                Frame::new()
                    .fill(t.card_bg.to_egui_alpha(210))
                    .stroke(Stroke::new(1.0_f32, t.border.to_egui_alpha(150)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        egui::Grid::new("about_info_grid")
                            .num_columns(2)
                            .spacing([14.0, 4.0])
                            .show(ui, |ui| {
                                info_row(
                                    ui,
                                    t,
                                    "WGSL Shaders",
                                    &format!("{wgsl_n} built-in + hot-reloadable"),
                                );
                                info_row(
                                    ui,
                                    t,
                                    "MilkDrop (.milk)",
                                    &format!("{milk_n} presets (EEL2 + HLSL→GLSL on wgpu 30)"),
                                );
                                info_row(
                                    ui,
                                    t,
                                    "Texture Packs",
                                    &format!("{tex_n} directory roots"),
                                );
                                info_row(
                                    ui,
                                    t,
                                    "GPU Adapter",
                                    &format!("{} ({})", snap.gpu_adapter, snap.gpu_backend),
                                );
                                let audio_desc = if snap.audio_paused {
                                    "Paused".to_string()
                                } else if let Some(ref e) = snap.audio_status.last_error {
                                    format!("Reconnecting ({})", truncate_chars(e, 38))
                                } else {
                                    truncate_chars(&snap.audio_status.active_source, 44)
                                };
                                info_row(ui, t, "Audio Monitor", &audio_desc);
                                info_row(
                                    ui,
                                    t,
                                    "Audio DSP",
                                    "PipeWire/PulseAudio · 2048-pt Hann FFT · 64 bands",
                                );
                                if let Some(err) = snap.last_shader_error {
                                    info_row(
                                        ui,
                                        t,
                                        "Last Fallback",
                                        &truncate_chars(err, 52),
                                    );
                                }
                            });
                    });

                ui.add_space(6.0);
                ui.label(
                    RichText::new("Keyboard Shortcuts")
                        .strong()
                        .size(12.5)
                        .color(t.accent.to_egui_color32()),
                );
                ui.label(
                    RichText::new(
                        "Ctrl+P or / : Preset Browser   ·   Left/Right or P/N or [/] : Prev/Next\n\
                         Space / R : Random Any   ·   M : Random MilkDrop   ·   G : Random WGSL\n\
                         F11 / F / Dbl-Click : Fullscreen   ·   I : Overlay   ·   F5 : Reload   ·   Ctrl+Q : Quit",
                    )
                    .size(11.0)
                    .color(t.text_muted.to_egui_color32()),
                );
            });
        self.about_open = open;
    }
}

fn info_row(ui: &mut Ui, t: &Theme, key: &str, val: &str) {
    ui.label(
        RichText::new(key)
            .strong()
            .size(11.5)
            .color(t.text_muted.to_egui_color32()),
    );
    ui.label(
        RichText::new(val)
            .size(11.5)
            .color(t.text_main.to_egui_color32()),
    );
    ui.end_row();
}

fn draw_audio_meters(ui: &mut Ui, feat: &AudioFeatures, theme: &Theme) {
    let bars = [
        ("B", feat.bass, theme.accent.to_egui_color32()),
        ("M", feat.mid, theme.accent_alt.to_egui_color32()),
        ("T", feat.treble, theme.success.to_egui_color32()),
        ("★", feat.beat_intensity, Color32::from_rgb(250, 204, 21)),
    ];
    let (rect, _) = ui.allocate_exact_size(Vec2::new(78.0, 20.0), Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(
        rect,
        CornerRadius::same(5),
        theme.card_bg.to_egui_alpha(200),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0_f32, theme.border.to_egui_alpha(120)),
        egui::StrokeKind::Inside,
    );

    let bar_w = 12.0;
    let gap = 5.0;
    let pad_x = 7.0;
    let pad_y = 3.0;
    let max_h = rect.height() - pad_y * 2.0;

    for (idx, (_lbl, val, col)) in bars.iter().enumerate() {
        let x0 = rect.min.x + pad_x + idx as f32 * (bar_w + gap);
        let bg_bar = egui::Rect::from_min_size(
            egui::pos2(x0, rect.min.y + pad_y),
            Vec2::new(bar_w, max_h),
        );
        painter.rect_filled(bg_bar, CornerRadius::same(2), Color32::from_white_alpha(18));

        let fill_h = (val.clamp(0.0, 1.0) * max_h).max(1.5);
        let fg_bar = egui::Rect::from_min_max(
            egui::pos2(x0, bg_bar.max.y - fill_h),
            egui::pos2(x0 + bar_w, bg_bar.max.y),
        );
        painter.rect_filled(fg_bar, CornerRadius::same(2), *col);
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

/// Runs a native folder chooser on a background thread (prefers `zenity` inside Flatpak for XDG Desktop Portal,
/// otherwise tries `kdialog` then `zenity`). Never call synchronously on the render thread.
fn pick_milkdrop_directory_blocking() -> Option<String> {
    let in_flatpak = std::path::Path::new("/.flatpak-info").exists();

    let run_zenity = || -> Option<String> {
        let out = Command::new("zenity")
            .args([
                "--file-selection",
                "--directory",
                "--title=Select MilkDrop (.milk) / Textures Directory",
            ])
            .output()
            .ok()?;
        if out.status.success() {
            let picked = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !picked.is_empty() {
                return Some(picked);
            }
        }
        None
    };

    let run_kdialog = || -> Option<String> {
        let out = Command::new("kdialog")
            .args([
                "--getexistingdirectory",
                ".",
                "--title",
                "Select MilkDrop (.milk) / Textures Directory",
            ])
            .output()
            .ok()?;
        if out.status.success() {
            let picked = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !picked.is_empty() {
                return Some(picked);
            }
        }
        None
    };

    if in_flatpak {
        run_zenity().or_else(run_kdialog)
    } else {
        run_kdialog().or_else(run_zenity)
    }
}
