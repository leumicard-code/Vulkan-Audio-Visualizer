<div align="center">
  <img width="256" height="81" alt="vulkan_logo_watermark" src="https://github.com/user-attachments/assets/f57e3c3f-d728-4c08-86b2-779643820f59" />
  <img width="1235" height="951" alt="image" src="https://github.com/user-attachments/assets/178c957f-27c8-4093-889c-dae4521a273a" />
  <img width="1235" height="951" alt="vulkan" src="https://github.com/user-attachments/assets/67d49427-828a-4200-90e2-24b02a09bdbf" />




<img src="assets/app_icon_128.png" alt="Vulkan Audio Visualizer Icon" width="112" height="112" />

# Vulkan Audio Visualizer

**Real-time Linux desktop system-audio visualizer powered by Rust, Vulkan (`wgpu 30`), native MilkDrop 1/2, and a translucent `winit` + `egui` Studio HUD.**

[![Version](https://img.shields.io/badge/version-0.4.0-38bdf8?style=flat-square)](https://github.com/leumicard-code/Vulkan-Audio-Visualizer/releases)
[![Rust](https://img.shields.io/badge/Rust-2021-orange?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![Vulkan](https://img.shields.io/badge/Vulkan-wgpu%2030.0-ac162c?style=flat-square&logo=vulkan)](https://wgpu.rs/)
[![Display](https://img.shields.io/badge/Linux-Wayland%20%26%20X11-22c55e?style=flat-square&logo=linux)](https://wayland.freedesktop.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-a855f7?style=flat-square)](LICENSE)

</div>

---

**Vulkan Audio Visualizer** captures live desktop audio directly from PipeWire or PulseAudio monitor sources and drives GPU-accelerated visuals at native display refresh rates — reacting smoothly to any music player, browser, DAW, or DJ deck with zero virtual cable setup.

It combines **52 built-in hot-reloadable WGSL shaders** with a **custom native Rust MilkDrop 1/2 engine** (complete with an EEL2 expression VM and HLSL-to-GLSL shader translator capable of running classic `.milk` preset collections of 9,700+ presets), composited beneath a modern translucent floating Studio HUD on **native Wayland and X11**.

---

## Highlights in v0.4.0

- **Native Wayland & X11 Translucent HUD (`winit 0.30` + `egui 0.31`):** Replaced legacy FLTK with a custom zero-copy `egui` renderer composited directly onto the `wgpu 30.0` Vulkan swapchain in a single `CommandEncoder`.
- **Smart Power & Frame Pacing:** Defaults to hardware **VSync (`PresentMode::Fifo`)** with monitor refresh pacing, selectable frame caps (`VSync | 30 | 60 | 120 | Uncapped`), internal **Render Scale (`100% | 75% | 50%`)** keeping the HUD crisp at 100% native resolution, and automatic **~0% GPU pause** when minimized or occluded (while continuing to render unfocused on second monitors/projectors).
- **Virtualized 10,000+ Preset Browser:** O(1) scrolled slide-out glass drawer (`Ctrl+P` or `/`) with instant search, `All | MilkDrop | WGSL` filtering, and live category updates.
- **Rock-Solid Audio & DSP:** Non-blocking teardown (eliminates hangs on silent PipeWire sinks), automatic monitor reconnect with backoff on hot-swap/restart, DC-offset removal, and FPS-independent exponential beat detection.
- **MilkDrop Engine Upgrades:** Bounded VRAM/RAM texture caching with exact `rand*` key eviction, automatic skipping of unused blur passes, MilkDrop 2 instanced shape persistence, and vector `fmod`/`isfinite` HLSL translation fixes.

---

## Features

### Dual GPU Rendering Engine (`wgpu 30.0` Vulkan)
- **52 Built-in Reactive WGSL Shaders** spanning Chaos / 3D attractors, Fractals, Tunnels, Kaleidoscopes, Synthwave grids, Auroras, Cymatics, Particles, and CRT Oscilloscopes — with safe hot-reloading (`F5`) that keeps the active pipeline running if a shader edit has a syntax error.
- **Native Rust MilkDrop (`.milk`) Engine:**
  - Custom **EEL2** expression compiler & VM (per-frame, per-pixel, custom waves, custom shapes, `megabuf`/`gmegabuf`, `reg00..reg99`).
  - **HLSL-to-GLSL** warp & composite shader translator validated via `naga`.
  - Dynamic blur pyramid (only executed when sampled by the active preset) and bounded user/procedural texture catalog.

### Real-Time System Audio DSP
- Captures live desktop audio via **PipeWire / PulseAudio** (`@DEFAULT_MONITOR@` or any selectable monitor source).
- Asynchronous `pactl` device discovery and auto-reconnecting capture thread so switching Bluetooth/HDMI outputs never stalls the UI.
- **2048-point Hann-windowed FFT** (`rustfft`) with DC-offset removal, 64 logarithmic frequency bands, smoothed bass/mid/treble energy, and frame-rate-independent adaptive beat detection.

### Translucent Studio HUD & Themes
- **Auto-Hiding Top Studio Bar:** Fades away smoothly after 3 seconds of mouse inactivity for a 100% unobstructed canvas — ideal for parties, live venues, and external projectors.
- **Live Audio Meters & FPS Pill:** Real-time Bass / Mid / Treble / Beat indicators plus smoothed FPS counter.
- **4 Built-in Studio Themes:** `Studio Obsidian`, `Cyberpunk Neon`, `Warm Analog`, and `Matrix Emerald`.
- **Auto-Cycle & Fade-Out Overlay:** Optional timed preset cycling (`Off / 15s / 30s / 60s`) and clean bottom-corner preset info overlay (`I`).
- **Sandboxed Folder Import:** Import external `.milk` preset and texture packs via native desktop folder picker (`kdialog` / `zenity` / XDG Portal) on a background thread.

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+P` or `/` | Open / toggle **Preset Browser** (auto-focuses search) |
| `Left` / `Right`, `P` / `N`, `[` / `]` | Previous / Next preset |
| `Space` or `R` | Random preset (any type) |
| `M` | Random **MilkDrop** preset |
| `G` | Random **WGSL** shader |
| `F11`, `F`, or **Double-Click Canvas** | Toggle borderless fullscreen |
| `I` | Show preset info overlay |
| `F5` | Hot-reload active preset from disk |
| `Esc` | Close active modal/drawer, or exit fullscreen *(never quits)* |
| `Ctrl+Q` | Quit application cleanly |

---

## Installation

### Option 1: Flatpak Bundle (Recommended)

Requires the Freedesktop `26.08` runtime and a Vulkan-capable GPU driver (Mesa RADV / ANV / NVIDIA).

```bash
flatpak install --user Vulkan-Audio-Visualizer-0.4.0-x86_64.flatpak
flatpak run io.github.leumicard_code.Vulkan-Audio-Visualizer
```

To upgrade or reinstall an existing installation:

```bash
flatpak install --user --reinstall Vulkan-Audio-Visualizer-0.4.0-x86_64.flatpak
```

### Option 2: Build from Source (Cargo)

**Prerequisites:**
- Rust toolchain (Edition 2021, tested with `rustc 1.100+`)
- Vulkan ICD / Mesa drivers
- `libpulse-simple` runtime library (PipeWire's `pipewire-pulse` or PulseAudio)
- Wayland and/or X11 client libraries

```bash
git clone https://github.com/leumicard-code/Vulkan-Audio-Visualizer.git
cd Vulkan-Audio-Visualizer
cargo build --release
./target/release/vulkan_audio_studio
```

### Option 3: Build the Flatpak Locally

```bash
flatpak-builder --force-clean --repo=flatpak-repo build-dir \
  packaging/flatpak/io.github.leumicard_code.Vulkan-Audio-Visualizer.yml

flatpak build-bundle flatpak-repo \
  Vulkan-Audio-Visualizer-0.4.0-x86_64.flatpak \
  io.github.leumicard_code.Vulkan-Audio-Visualizer
```

---

## MilkDrop Packs & Custom WGSL Shaders

### Importing MilkDrop Presets (`.milk`)
1. Open **Settings → Preset Packs & Shaders → Import MilkDrop Folder...** (or click **Import...** in the Preset Browser footer).
2. Or set the optional environment variable before launching:
   ```bash
   VULKAN_AUDIO_PRESETS_DIR=/path/to/milkdrop_presets ./target/release/vulkan_audio_studio
   ```
3. Presets and texture packs placed under `$XDG_DATA_HOME/vulkan_audio_studio/milkdrop_presets` (or `/usr/share/vulkan-audio-studio/milkdrop_presets`) are also discovered automatically.

### Editing & Hot-Reloading WGSL Shaders
- On first launch, the 52 built-in WGSL shaders are extracted to your user config directory:
  - Native install: `~/.config/vulkan_audio_studio/shaders/`
  - Flatpak install: `~/.var/app/io.github.leumicard_code.Vulkan-Audio-Visualizer/config/vulkan_audio_studio/shaders/`
- Edit any `.wgsl` file in your favorite editor — the active preset hot-reloads automatically within ~250ms (or press `F5` to force reload).

---

## Architecture Overview

```text
src/
├── main.rs            # winit 0.30 ApplicationHandler, frame pacing, occlusion pause, hotkeys
├── visualizer.rs      # wgpu 30.0 Vulkan surface, WGSL pipelines, render scaling, upscale blit
├── egui_renderer.rs   # Custom self-contained egui 0.31 renderer directly on wgpu 30.0
├── ui.rs              # Auto-hiding Studio bar, O(1) Preset Browser, Settings & About modals
├── theme.rs           # 4 translucent glass Studio UI palettes
├── overlay.rs         # Hardware-composited auto-fading preset title & Vulkan watermark
├── audio.rs           # Non-blocking PipeWire/PulseAudio monitor capture + auto-reconnect
├── dsp_fft.rs         # 2048-pt Hann FFT, DC removal, 64 log bands, FPS-independent beat detector
├── presets.rs         # WGSL & MilkDrop discovery, search indexing, active-only hot-reload
├── config.rs          # Persistent JSON config (preset, source, theme, FpsLimit, render_scale)
└── milkdrop/
    ├── engine.rs      # Native Rust/Vulkan MilkDrop 1/2 warp/comp/blur/mesh renderer
    ├── eel.rs         # EEL2 parser, compiler & virtual machine
    ├── hlsl.rs        # MilkDrop HLSL-to-GLSL 450 shader translator
    ├── preset.rs      # .milk preset parser
    └── textures.rs    # Texture pack & procedural noise catalog with bounded LRU/rand eviction
```

---

## Verification & Tests

```bash
# Lint with zero warnings
cargo clippy --all-targets -- -D warnings

# Run unit & Vulkan offscreen rendering tests
cargo test

# Optional: verify translation & compilation across an entire 9,795-preset MilkDrop corpus
cargo test corpus_verify_all_9795_presets -- --ignored --nocapture
```

---

## License & Legal

Licensed under the [MIT License](LICENSE) — Copyright (c) 2026 **Shay Kadosh**.

> *Vulkan and the Vulkan logo are registered trademarks of the Khronos Group Inc. This project is an independent open-source application and is not affiliated with or endorsed by the Khronos Group.*
