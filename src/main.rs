// ============================================================================
// main.rs — Vulkan System-Audio Visualizer (winit 0.30 + wgpu 30 + egui 0.31)
// ============================================================================

mod audio;
mod config;
mod dsp_fft;
mod egui_renderer;
mod milkdrop;
mod overlay;
mod presets;
mod theme;
mod ui;
mod visualizer;

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Fullscreen, Icon, Window, WindowAttributes, WindowId};

#[cfg(target_os = "linux")]
use winit::platform::wayland::WindowAttributesExtWayland;
#[cfg(target_os = "linux")]
use winit::platform::x11::WindowAttributesExtX11;

use crate::audio::SystemAudioTap;
use crate::config::{snap_render_scale, FpsLimit, UserConfig};
use crate::dsp_fft::{new_shared_pcm_ring, FftAnalyzer, SharedPcmRing};
use crate::egui_renderer::EguiWgpuRenderer;
use crate::presets::{PresetKind, PresetManager, ShaderPreset};
use crate::theme::Theme;
use crate::ui::{UiAction, UiSnapshot, UiState};
use crate::visualizer::VisualizerEngine;

const APP_ID: &str = "io.github.leumicard_code.Vulkan-Audio-Visualizer";
const WIN_INIT_W: f64 = 1280.0;
const WIN_INIT_H: f64 = 800.0;
const WIN_MIN_W: f64 = 640.0;
const WIN_MIN_H: f64 = 420.0;

const APP_ICON_PNG: &[u8] = include_bytes!("../assets/app_icon_128.png");

fn load_window_icon() -> Option<Icon> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

struct RunningApp {
    // Field drop order matters: GPU resources & wgpu::Surface MUST drop BEFORE `window`!
    egui_renderer: Option<EguiWgpuRenderer>,
    viz: Option<VisualizerEngine>,
    egui_state: egui_winit::State,
    egui_ctx: egui::Context,
    window: Arc<Window>,

    config: UserConfig,
    theme: Theme,
    pcm_ring: SharedPcmRing,
    audio_tap: SystemAudioTap,
    audio_paused: bool,
    fft: FftAnalyzer,
    presets: PresetManager,
    ui_state: UiState,

    is_fullscreen: bool,
    is_occluded: bool,
    modifiers: ModifiersState,
    cursor_pos: PhysicalPosition<f64>,
    last_canvas_click: Option<(Instant, PhysicalPosition<f64>)>,

    start_time: Instant,
    last_frame: Instant,
    next_frame_at: Instant,
    last_auto_cycle: Instant,
    fps_smooth: f32,
    rng_seq: u64,
    exiting: bool,
}

impl RunningApp {
    fn new(event_loop: &ActiveEventLoop) -> Self {
        let config = UserConfig::load();
        let theme = Theme::get(config.theme);
        let pcm_ring = new_shared_pcm_ring();
        let audio_tap = SystemAudioTap::start(pcm_ring.clone(), config.monitor_source.as_deref());
        let presets = PresetManager::with_milkdrop_dirs(
            Some(&config.active_shader_id),
            &config.milkdrop_dirs,
        );

        let mut attrs = WindowAttributes::default()
            .with_title("Vulkan Audio Visualizer")
            .with_inner_size(LogicalSize::new(WIN_INIT_W, WIN_INIT_H))
            .with_min_inner_size(LogicalSize::new(WIN_MIN_W, WIN_MIN_H))
            .with_resizable(true);
        if let Some(icon) = load_window_icon() {
            attrs = attrs.with_window_icon(Some(icon));
        }
        #[cfg(target_os = "linux")]
        {
            attrs = WindowAttributesExtWayland::with_name(attrs, APP_ID, APP_ID);
            attrs = WindowAttributesExtX11::with_name(attrs, APP_ID, APP_ID);
        }

        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("Failed to create native window"),
        );

        let phys = window.inner_size();
        let init_w = phys.width.max(1);
        let init_h = phys.height.max(1);

        let init_wgsl = presets
            .presets()
            .iter()
            .find(|p| p.kind == PresetKind::Wgsl)
            .map(|p| (p.source.clone(), p.name.clone()))
            .unwrap_or_else(|| (String::new(), "Default".to_string()));

        // Safety: `viz` and `egui_renderer` are declared before `window` and explicitly
        // dropped before `window` in `shutdown()`.
        let mut viz = match unsafe {
            VisualizerEngine::new(
                window.as_ref(),
                init_w,
                init_h,
                &init_wgsl.0,
                &init_wgsl.1,
                presets.texture_dirs(),
                config.show_overlay,
            )
        } {
            Ok(engine) => Some(engine),
            Err(err) => {
                eprintln!("Vulkan initialization error: {err}");
                None
            }
        };

        if let Some(v) = viz.as_mut() {
            v.set_fps_mode(config.fps_mode);
            v.set_render_scale(config.render_scale);
        }

        let egui_ctx = egui::Context::default();
        theme.apply_to_egui(&egui_ctx);

        let max_tex_side = viz
            .as_ref()
            .map(|v| v.device().limits().max_texture_dimension_2d as usize);

        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            window.theme(),
            max_tex_side,
        );

        let egui_renderer = viz
            .as_ref()
            .map(|v| EguiWgpuRenderer::new(v.device(), v.surface_format()));

        let now = Instant::now();
        let mut app = Self {
            egui_renderer,
            viz,
            egui_state,
            egui_ctx,
            window,
            config,
            theme,
            pcm_ring,
            audio_tap,
            audio_paused: false,
            fft: FftAnalyzer::new(),
            presets,
            ui_state: UiState::new(),
            is_fullscreen: false,
            is_occluded: false,
            modifiers: ModifiersState::empty(),
            cursor_pos: PhysicalPosition::new(0.0, 0.0),
            last_canvas_click: None,
            start_time: now,
            last_frame: now,
            next_frame_at: now,
            last_auto_cycle: now,
            fps_smooth: 60.0,
            rng_seq: 1,
            exiting: false,
        };

        let initial_idx = app.presets.active_idx();
        app.activate_preset(initial_idx);
        app
    }

    fn shutdown(&mut self, event_loop: &ActiveEventLoop) {
        if self.exiting {
            return;
        }
        self.exiting = true;
        self.audio_tap.stop();
        self.config.save();
        // Drop GPU resources cleanly before window closes
        self.egui_renderer = None;
        self.viz = None;
        event_loop.exit();
    }

    fn toggle_fullscreen(&mut self) {
        self.is_fullscreen = !self.is_fullscreen;
        if self.is_fullscreen {
            self.window
                .set_fullscreen(Some(Fullscreen::Borderless(None)));
        } else {
            self.window.set_fullscreen(None);
        }
        if let Some(viz) = self.viz.as_mut() {
            viz.trigger_overlay();
        }
    }

    fn load_preset_into_viz(
        viz: &mut VisualizerEngine,
        preset: &ShaderPreset,
        preset_idx: usize,
        total: usize,
        elapsed: f32,
    ) {
        let is_milk = preset.kind == PresetKind::MilkDrop;
        let res = if is_milk {
            viz.load_milkdrop(&preset.file_path, preset_idx as u32 + 1, elapsed)
        } else {
            viz.load_shader(&preset.source, &preset.name)
        };
        if let Err(err) = res {
            eprintln!("Preset '{}' load warning: {err}", preset.name);
        }
        viz.set_overlay_info(
            preset_idx + 1,
            total,
            &preset.name,
            &preset.category,
            is_milk,
        );
    }

    fn activate_preset(&mut self, preset_idx: usize) {
        let Some(preset) = self.presets.set_active_idx(preset_idx).cloned() else {
            return;
        };
        let total = self.presets.presets().len();
        let elapsed = (Instant::now() - self.start_time).as_secs_f32();
        self.config.active_shader_id = preset.id.clone();
        self.config.save();

        if let Some(viz) = self.viz.as_mut() {
            Self::load_preset_into_viz(viz, &preset, preset_idx, total, elapsed);
        }
    }

    fn select_next_preset(&mut self) {
        if self.presets.next_preset().is_some() {
            let idx = self.presets.active_idx();
            self.activate_preset(idx);
        }
    }

    fn select_prev_preset(&mut self) {
        if self.presets.prev_preset().is_some() {
            let idx = self.presets.active_idx();
            self.activate_preset(idx);
        }
    }

    fn select_random_preset(&mut self, kind: Option<PresetKind>) {
        let candidates: Vec<usize> = self
            .presets
            .presets()
            .iter()
            .enumerate()
            .filter(|(_, p)| kind.is_none_or(|k| p.kind == k))
            .map(|(i, _)| i)
            .collect();
        if candidates.is_empty() {
            return;
        }
        self.rng_seq = self.rng_seq.wrapping_add(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64)
            .unwrap_or(17);
        let mixed = (nanos ^ self.rng_seq.wrapping_mul(0x9E37_79B9_7F4A_7C15)) as usize;
        let mut pick = candidates[mixed % candidates.len()];
        if candidates.len() > 1 && pick == self.presets.active_idx() {
            pick = candidates[(mixed + 1) % candidates.len()];
        }
        self.activate_preset(pick);
    }

    fn reload_active_preset(&mut self) {
        let _ = self.presets.poll_hot_reload(true);
        let idx = self.presets.active_idx();
        let total = self.presets.presets().len();
        let elapsed = (Instant::now() - self.start_time).as_secs_f32();
        if let Some(p) = self.presets.active_preset().cloned() {
            if let Some(viz) = self.viz.as_mut() {
                Self::load_preset_into_viz(viz, &p, idx, total, elapsed);
            }
        }
    }

    fn rescan_all_presets(&mut self) {
        let extra = self.config.milkdrop_dirs.clone();
        self.presets.rescan(&extra);
        self.ui_state.bump_presets_generation();
        let tex_dirs = self.presets.texture_dirs().to_vec();
        if let Some(viz) = self.viz.as_mut() {
            viz.update_texture_dirs(&tex_dirs);
        }
        let idx = self.presets.active_idx();
        self.activate_preset(idx);
    }

    fn handle_ui_actions(&mut self, actions: Vec<UiAction>, event_loop: &ActiveEventLoop) {
        for action in actions {
            match action {
                UiAction::ActivatePreset(idx) => {
                    self.last_auto_cycle = Instant::now();
                    self.activate_preset(idx);
                }
                UiAction::PrevPreset => {
                    self.last_auto_cycle = Instant::now();
                    self.select_prev_preset();
                }
                UiAction::NextPreset => {
                    self.last_auto_cycle = Instant::now();
                    self.select_next_preset();
                }
                UiAction::RandomPreset(kind) => {
                    self.last_auto_cycle = Instant::now();
                    self.select_random_preset(kind);
                }
                UiAction::ReloadActive => self.reload_active_preset(),
                UiAction::ToggleFullscreen => self.toggle_fullscreen(),
                UiAction::SwitchAudioSource(src) => {
                    self.config.monitor_source = src.clone();
                    self.config.save();
                    self.audio_paused = false;
                    let ring = self.pcm_ring.clone();
                    self.audio_tap.restart(ring, src.as_deref());
                }
                UiAction::SetAudioEnabled(enabled) => {
                    self.audio_paused = !enabled;
                    if enabled {
                        let ring = self.pcm_ring.clone();
                        let src = self.config.monitor_source.clone();
                        self.audio_tap.restart(ring, src.as_deref());
                    } else {
                        self.audio_tap.stop();
                    }
                }
                UiAction::SetAutoCycle(sec) => {
                    self.config.auto_cycle_sec = sec;
                    self.last_auto_cycle = Instant::now();
                    self.config.save();
                }
                UiAction::SetFpsMode(mode) => {
                    self.config.fps_mode = mode;
                    self.config.save();
                    self.next_frame_at = Instant::now();
                    if let Some(viz) = self.viz.as_mut() {
                        viz.set_fps_mode(mode);
                    }
                }
                UiAction::SetRenderScale(scale) => {
                    let snapped = snap_render_scale(scale);
                    self.config.render_scale = snapped;
                    self.config.save();
                    if let Some(viz) = self.viz.as_mut() {
                        viz.set_render_scale(snapped);
                    }
                }
                UiAction::SetOverlayEnabled(enabled) => {
                    self.config.show_overlay = enabled;
                    self.config.save();
                    if let Some(viz) = self.viz.as_mut() {
                        viz.set_overlay_enabled(enabled);
                    }
                }
                UiAction::TriggerOverlay => {
                    if let Some(viz) = self.viz.as_mut() {
                        viz.trigger_overlay();
                    }
                }
                UiAction::SetTheme(mode) => {
                    self.theme = Theme::get(mode);
                    self.config.theme = mode;
                    self.config.save();
                    self.theme.apply_to_egui(&self.egui_ctx);
                }
                UiAction::ImportMilkDropDir(dir) => {
                    if !self.config.milkdrop_dirs.iter().any(|d| d == &dir) {
                        self.config.milkdrop_dirs.push(dir);
                        self.config.save();
                    }
                    self.rescan_all_presets();
                    self.ui_state.open_browser();
                }
                UiAction::RescanAllPresets => self.rescan_all_presets(),
                UiAction::Quit => self.shutdown(event_loop),
            }
        }
    }

    fn handle_key_press(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        if event.state != ElementState::Pressed {
            return;
        }
        let ctrl = self.modifiers.control_key();

        // Global shortcuts that always apply regardless of focus
        if ctrl {
            if let Key::Character(ref s) = event.logical_key {
                match s.to_ascii_lowercase().as_str() {
                    "q" => {
                        self.shutdown(event_loop);
                        return;
                    }
                    "p" => {
                        self.ui_state.toggle_browser();
                        return;
                    }
                    _ => {}
                }
            }
        }

        // Escape NEVER quits: closes active modal/drawer OR exits fullscreen
        if event.logical_key == Key::Named(NamedKey::Escape) {
            if !self.ui_state.close_topmost() && self.is_fullscreen {
                self.toggle_fullscreen();
            }
            return;
        }

        if event.logical_key == Key::Named(NamedKey::F11) {
            self.toggle_fullscreen();
            return;
        }
        if event.logical_key == Key::Named(NamedKey::F5) {
            self.reload_active_preset();
            return;
        }

        // Guard single-key shortcuts while typing inside egui inputs (e.g. search bar)
        if self.egui_ctx.wants_keyboard_input() || ctrl {
            return;
        }

        match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) => {
                self.last_auto_cycle = Instant::now();
                self.select_prev_preset();
            }
            Key::Named(NamedKey::ArrowRight) => {
                self.last_auto_cycle = Instant::now();
                self.select_next_preset();
            }
            Key::Named(NamedKey::Space) => {
                self.last_auto_cycle = Instant::now();
                self.select_random_preset(None);
            }
            Key::Character(s) => match s.to_ascii_lowercase().as_str() {
                "/" => self.ui_state.open_browser(),
                "f" => self.toggle_fullscreen(),
                "[" | "p" => {
                    self.last_auto_cycle = Instant::now();
                    self.select_prev_preset();
                }
                "]" | "n" => {
                    self.last_auto_cycle = Instant::now();
                    self.select_next_preset();
                }
                " " | "r" => {
                    self.last_auto_cycle = Instant::now();
                    self.select_random_preset(None);
                }
                "m" => {
                    self.last_auto_cycle = Instant::now();
                    self.select_random_preset(Some(PresetKind::MilkDrop));
                }
                "g" => {
                    self.last_auto_cycle = Instant::now();
                    self.select_random_preset(Some(PresetKind::Wgsl));
                }
                "i" => {
                    if let Some(viz) = self.viz.as_mut() {
                        viz.trigger_overlay();
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn is_paused_hidden(&self) -> bool {
        if self.is_occluded || self.window.is_minimized().unwrap_or(false) {
            return true;
        }
        let sz = self.window.inner_size();
        sz.width == 0 || sz.height == 0
    }

    fn target_frame_period(&self) -> Option<Duration> {
        match self.config.fps_mode {
            FpsLimit::Uncapped => None,
            FpsLimit::Fps30 => Some(Duration::from_secs_f64(1.0 / 30.0)),
            FpsLimit::Fps60 => Some(Duration::from_secs_f64(1.0 / 60.0)),
            FpsLimit::Fps120 => Some(Duration::from_secs_f64(1.0 / 120.0)),
            FpsLimit::VSync => {
                // Pace to the current monitor's refresh rate (fallback 60 Hz) as a safety cap
                // even when a Wayland compositor/virtual display doesn't block vkQueuePresentKHR.
                let mhz = self
                    .window
                    .current_monitor()
                    .and_then(|m| m.refresh_rate_millihertz())
                    .filter(|&r| r >= 24_000)
                    .unwrap_or(60_000);
                let hz = mhz as f64 / 1000.0;
                // 1% headroom prevents missing a hardware VSync blank due to timer wakeup jitter
                Some(Duration::from_secs_f64(1.0 / (hz * 1.01)))
            }
        }
    }

    fn render_frame(&mut self, event_loop: &ActiveEventLoop) {
        if self.exiting || self.is_paused_hidden() {
            return;
        }

        let phys = self.window.inner_size();

        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().clamp(0.001, 0.1);
        self.last_frame = now;
        let elapsed = (now - self.start_time).as_secs_f32();
        self.fps_smooth = self.fps_smooth * 0.92 + (1.0 / dt) * 0.08;

        // Active-only hot-reload check (~250ms cadence)
        if self.presets.poll_hot_reload(false) {
            let idx = self.presets.active_idx();
            let total = self.presets.presets().len();
            if let Some(p) = self.presets.active_preset().cloned() {
                if let Some(viz) = self.viz.as_mut() {
                    Self::load_preset_into_viz(viz, &p, idx, total, elapsed);
                }
            }
        }

        // Auto-cycle presets
        let auto_sec = self.config.auto_cycle_sec;
        if auto_sec > 0
            && now.duration_since(self.last_auto_cycle) >= Duration::from_secs(auto_sec as u64)
        {
            self.last_auto_cycle = now;
            self.select_next_preset();
        }

        // Real-time FFT & beat detection
        let audio_status = self.audio_tap.status();
        let is_capturing = !self.audio_paused && audio_status.connected;
        let ring = self.pcm_ring.clone();
        let features = self.fft.update(&ring, dt, is_capturing).clone();

        // Build egui frame
        let raw_input = self.egui_state.take_egui_input(self.window.as_ref());
        let (gpu_adapter, gpu_backend, last_err) = match self.viz.as_ref() {
            Some(v) => (
                v.adapter_name().to_string(),
                v.backend_name().to_string(),
                v.last_error().map(str::to_string),
            ),
            None => ("Unavailable".to_string(), "None".to_string(), None),
        };

        let mut ui_actions = Vec::new();
        let full_output = self.egui_ctx.run(raw_input, |ctx| {
            let snap = UiSnapshot {
                presets: &self.presets,
                config: &self.config,
                theme: &self.theme,
                features: &features,
                audio_status: &audio_status,
                audio_paused: self.audio_paused,
                is_fullscreen: self.is_fullscreen,
                fps: self.fps_smooth,
                gpu_adapter: &gpu_adapter,
                gpu_backend: &gpu_backend,
                last_shader_error: last_err.as_deref(),
            };
            ui_actions = self.ui_state.draw(ctx, &snap, dt);
        });

        self.egui_state
            .handle_platform_output(self.window.as_ref(), full_output.platform_output);

        let pixels_per_point = full_output.pixels_per_point;
        let primitives = self
            .egui_ctx
            .tessellate(full_output.shapes, pixels_per_point);
        let textures_delta = full_output.textures_delta;

        // Render Vulkan visualizer + fade-out overlay + egui HUD in one CommandEncoder
        if let Some(viz) = self.viz.as_mut() {
            viz.resize(phys.width, phys.height);
            if let Some(renderer) = self.egui_renderer.as_mut() {
                if !textures_delta.set.is_empty() {
                    renderer.update_textures(viz.device(), viz.queue(), &textures_delta.set);
                }
                viz.render_with_ui(elapsed, dt, &features, |device, queue, encoder, view, w, h| {
                    renderer.render(
                        device,
                        queue,
                        encoder,
                        view,
                        w,
                        h,
                        pixels_per_point,
                        &primitives,
                    );
                });
                if !textures_delta.free.is_empty() {
                    renderer.free_textures(&textures_delta.free);
                }
            } else {
                viz.render(elapsed, dt, &features);
            }
        }

        if !ui_actions.is_empty() {
            self.handle_ui_actions(ui_actions, event_loop);
        }
    }
}

struct StudioApp {
    running: Option<RunningApp>,
}

impl ApplicationHandler for StudioApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_none() {
            self.running = Some(RunningApp::new(event_loop));
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(app) = self.running.as_mut() else {
            return;
        };

        if matches!(event, WindowEvent::CloseRequested) {
            app.shutdown(event_loop);
            return;
        }

        let resp = app.egui_state.on_window_event(app.window.as_ref(), &event);

        match event {
            WindowEvent::ModifiersChanged(mods) => {
                app.modifiers = mods.state();
            }
            WindowEvent::Occluded(occluded) => {
                app.is_occluded = occluded;
                if !occluded {
                    let now = Instant::now();
                    app.last_frame = now;
                    app.next_frame_at = now;
                    app.window.request_redraw();
                }
            }
            WindowEvent::Resized(new_size) => {
                if new_size.width > 0 && new_size.height > 0 {
                    if let Some(viz) = app.viz.as_mut() {
                        viz.resize(new_size.width, new_size.height);
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                app.cursor_pos = position;
                app.ui_state.notify_pointer_activity();
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                app.ui_state.notify_pointer_activity();
                if !resp.consumed && !app.egui_ctx.is_pointer_over_area() {
                    let now = Instant::now();
                    let is_double = app.last_canvas_click.is_some_and(|(prev_t, prev_p)| {
                        let dt_ok = now.duration_since(prev_t) <= Duration::from_millis(360);
                        let dx = app.cursor_pos.x - prev_p.x;
                        let dy = app.cursor_pos.y - prev_p.y;
                        dt_ok && (dx * dx + dy * dy) <= 64.0
                    });
                    if is_double {
                        app.last_canvas_click = None;
                        app.toggle_fullscreen();
                    } else {
                        app.last_canvas_click = Some((now, app.cursor_pos));
                    }
                }
            }
            WindowEvent::KeyboardInput { event: key_ev, .. } => {
                app.handle_key_press(&key_ev, event_loop);
            }
            WindowEvent::RedrawRequested => {
                app.render_frame(event_loop);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(app) = self.running.as_mut() else {
            return;
        };
        if app.exiting {
            return;
        }
        // Pause rendering completely when minimized or occluded (~0% GPU),
        // but NEVER pause when merely unfocused (for second-monitor/projector use).
        if app.is_paused_hidden() {
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }

        if let Some(frame_period) = app.target_frame_period() {
            let now = Instant::now();
            if now >= app.next_frame_at {
                app.window.request_redraw();
                let next = app.next_frame_at + frame_period;
                app.next_frame_at = if next <= now { now + frame_period } else { next };
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(app.next_frame_at));
        } else {
            // Uncapped benchmark mode
            event_loop.set_control_flow(ControlFlow::Poll);
            app.window.request_redraw();
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(mut app) = self.running.take() {
            app.audio_tap.stop();
            app.config.save();
            app.egui_renderer = None;
            app.viz = None;
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("Failed to create winit event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = StudioApp { running: None };
    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("Application event loop error: {err}");
    }
}
