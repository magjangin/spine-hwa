[한국어](README.md) · [English](README.en.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

> This is a translation of the Korean README.

# Spine 3.8.99 Viewer & Headless CLI (`spine-hwa`)

> **A fast Spine viewer, batch renderer CLI and AI MCP server built on Rust and the official Spine 3.8.99 C++ runtime**

[![Release](https://img.shields.io/github/v/release/magjangin/spine-hwa?color=purple)](https://github.com/magjangin/spine-hwa/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows_x64-blue.svg)](https://github.com/magjangin/spine-hwa)
[![Spine Version](https://img.shields.io/badge/Spine-3.8.x_%2F_3.8.99-orange.svg)](http://esotericsoftware.com/)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-red.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

---

## 📌 Overview

`spine-hwa` is a tool for previewing 2D skeletal animation assets made with **Spine 3.8.x / 3.8.99** (such as Muse Dash game assets) lightly and accurately, and for exporting them as high-quality transparent PNG sequences or sprite sheets.

It completely removes the original C++ version's dependency on the SFML 2.6 DLLs and has been redesigned on **Rust (`eframe` + `glow` OpenGL)**, so it runs as a **single self-contained executable binary**. It also ships with a **headless CLI (`sv-cli`)** that can render large numbers of assets automatically, and an **MCP (Model Context Protocol) server** that Claude Code and other AI agents can control directly.

---

## ✨ Key features

### 1. Full compatibility dedicated to Spine 3.8.99
- Connects the official Spine C++ 3.8.99 runtime directly through a C ABI bridge to parse the binary (`.skel`) and `.json` formats with 100% fidelity.
- Faithfully reproduces complex clipping, mesh deform, blend modes (Normal, Add, Multiply, Screen) and PMA (Premultiplied Alpha).
- **Full Unicode and Korean path support (`_wfopen`)**: files load without errors even if the path contains Korean characters or spaces.

### 2. Light, clean GUI viewer (`SpineViewer.exe`)
- **Layout that never covers the central canvas**: a docked sidebar UI on the left keeps the character from being hidden behind the UI.
- **Animation controls**: play/pause, go to start, precise single-frame stepping (-1 / +1 frame), timeline slider, speed control (1.0x / 0.5x), loop playback.
- **Convenience features**: skeleton outline (Border) toggle, skin/animation combo boxes, zoom/pan, center on canvas.
- **Transparent-background snapshot**: instantly saves the pose at the current timeline position as a single alpha-transparent PNG (with automatic cropping to the content).
- **Fast PNG sequence recording**: FBO pixel reads (`glReadPixels`) plus multi-threaded background PNG compression export sequences without freezing the UI (including PMA alpha restoration, with resolution scaling support).
- **One-click sprite sheet (animation sheet) generation**:
  - Computes the union of the alpha regions of all frames in two passes and renders a grid PNG sheet (`<name>_sheet.png`) with a tight cell size that does not jitter.
  - Also outputs `.json` metadata containing the frame size, offset, scale and row/column information.
- **Standalone use**: double-clicking it without arguments shows a friendly Korean start screen, and you can open a skeleton file right away by dragging and dropping it from File Explorer.

### 3. Headless batch CLI (`sv-cli.exe`)
- Batch-renders hundreds of skeleton files in a folder automatically with a single console command, even without the Spine Pro editor.
- **Smart atlas pairing (Heuristic Atlas Matching)**: cross-analyzes the region names inside the skeleton against the texture region names of the atlases in the same folder, then automatically finds and links the most suitable `.atlas`.
- Runs in isolated processes, so bad data is skipped without stopping the whole batch.
- Folder input is split across `--jobs N` child processes (default: CPU count, up to 4) for parallel processing, and the results are merged in input order. Each child initializes GL only once, so it is fast (about 25 s → 1.4 s for one Muse Dash scene of 52 images).
- Uses an offscreen OpenGL context that never opens a window on screen, so windows do not flicker or steal focus even during batch jobs.

### 4. Built-in MCP server for AI agent integration
- Provides MCP tools that can connect to next-generation coding assistants such as Anthropic Claude Code and Antigravity (`mcp/spine_mcp.py`):
  - `spine_info`: queries the animation list, skin list and bounds information in a skeleton
  - `spine_render_frame`: renders a high-quality cropped frame of a given animation at a given time
  - `spine_render_sheet`: batch-exports sprite sheets and JSON metadata
  - `spine_contact_sheet`: automatically generates a timetable contact sheet of animations × time points
  - `spine_render_recipe`: precise conditional batch rendering driven by a recipe JSON

---

## 🏗️ Project structure

```
spine-hwa/
├── bin/                       # Built standalone executable binaries
│   ├── SpineViewer.exe        # GUI Spine viewer (standalone)
│   ├── sv-3.8.exe             # GUI Spine viewer (console/distribution compatible)
│   └── sv-cli.exe             # Headless batch renderer CLI
├── c_src/                     # C ABI bridge (Spine 3.8 C++ runtime ↔ Rust)
│   ├── spine_bridge.h
│   └── spine_bridge.cpp
├── vendor/spine-runtimes/3.8/ # Official Spine 3.8.99 C++ runtime (include/, src/)
├── crates/
│   ├── spine-sys-38/          # Spine C++ runtime compilation (cc-rs) and Rust FFI bindings
│   ├── spine-viewer-core/     # Renderer (glow), GUI (eframe), recorder, headless render engine
│   └── sv-38/                 # Entry-point binaries (GUI & CLI)
├── mcp/
│   └── spine_mcp.py           # MCP stdio server built on the standard library
├── dist.ps1                   # One-click release build & distribution script
├── Cargo.toml
└── AGENTS.md                  # Detailed architecture and development handover document
```

---

## 🚀 Getting started

### Prerequisites
- **OS**: Windows 10/11 x64
- **Rust Toolchain**: 1.75 or later (`rustup default stable-msvc`)
- **C++ build tools**: Visual Studio 2019/2022 C++ Build Tools (MSVC)
- **Python**: 3.10+ (for running the MCP server; `pip install Pillow` is recommended for compositing contact sheets)

### Build and distribution

```powershell
# 1. Clone the repository
git clone https://github.com/magjangin/spine-hwa.git
cd spine-hwa

# 2. Run the full release build and bin/ distribution script
powershell -ExecutionPolicy Bypass -File .\dist.ps1
```

When the build finishes, `SpineViewer.exe`, `sv-3.8.exe` and `sv-cli.exe` are created in the `bin/` folder.

---

## 🎮 Usage

### 1. Running the GUI viewer
- Double-click `bin/SpineViewer.exe` to run it.
- Press the **[스켈레톤 파일 열기...]** (Open skeleton file...) button on the start screen, or drag and drop a `.skel` / `.json` file onto the window.
- If an `.atlas` file with the same name is in the same folder, it is loaded automatically along with it.

### 2. Using the headless CLI (`sv-cli`)
Run commands directly in a terminal to view information or export images.

```powershell
# Print the skeleton's internal information (animations, skins, size) as JSON
.\bin\sv-cli.exe info path\to\character.skel

# Render the pose of a specific animation at a specific time (seconds)
.\bin\sv-cli.exe frame path\to\character.skel --animation idle --time 0.5 --out output.png

# Automatically detect the frame with the largest area and render it at 0.5 scale (shadow removed automatically)
.\bin\sv-cli.exe frame path\to\character.skel --animation attack --time largest --scale 0.5 --out output.png

# Batch-render every skeleton in a folder (all skins included, 4 in parallel)
.\bin\sv-cli.exe frame path\to\monsters_dir --skin all --scale 0.5 --out rendered_frames --jobs 4

# Export 5 candidate frames per animation (for picking a time point)
.\bin\sv-cli.exe frames path\to\character.skel --samples 5 --scale 0.5 --out candidates

# Generate a sprite sheet (30 FPS, output is a folder)
.\bin\sv-cli.exe sheet path\to\character.skel --animation run --fps 30 --out sheets
```

### 3. Claude Code / AI MCP integration
Register it in your Claude Code project settings (`.mcp.json`) as shown below so the AI can visualize Spine assets directly and export them in bulk:

```json
{
  "mcpServers": {
    "spine-viewer": {
      "command": "python",
      "args": ["H:/source/repos/spine hwa/mcp/spine_mcp.py"]
    }
  }
}
```

---

## 📄 License

- This project's own source code is licensed under the [MIT License](LICENSE).
- The included **Spine Runtimes** may be used by Spine license holders under Esoteric Software's Spine Runtimes License. For details, see the license notice in the `c_src/` directory.
