[한국어](README.md) · [English](README.en.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

> 本文是韩文 README 的翻译。

# Spine 3.8.99 Viewer & Headless CLI (`spine-hwa`)

> **基于 Rust 与 Spine 3.8.99 官方 C++ 运行时的高速 Spine 查看器、批量渲染器 CLI 及 AI MCP 服务器**

[![Release](https://img.shields.io/github/v/release/magjangin/spine-hwa?color=purple)](https://github.com/magjangin/spine-hwa/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows_x64-blue.svg)](https://github.com/magjangin/spine-hwa)
[![Spine Version](https://img.shields.io/badge/Spine-3.8.x_%2F_3.8.99-orange.svg)](http://esotericsoftware.com/)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-red.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

---

## 📌 概述

`spine-hwa` 是一款工具，用于轻量而准确地预览以 **Spine 3.8.x / 3.8.99** 制作的 2D 骨骼动画资源（如 Muse Dash（喵斯快跑）等游戏的资源），并将其导出为高质量透明 PNG 序列或精灵表（sprite sheet）。

它完全移除了原 C++ 版本对 SFML 2.6 DLL 的依赖，并基于 **Rust（`eframe` + `glow` OpenGL）** 重新设计，以**单一可执行二进制文件（Self-Contained）**的形式运行。此外，它还内置了可自动渲染大量资源的**无头（headless）CLI（`sv-cli`）**，以及可由 Claude Code / AI 代理直接控制的 **MCP（Model Context Protocol）服务器**。

---

## ✨ 主要功能

### 1. 专为 Spine 3.8.99 打造的完整兼容
- 通过 C ABI 桥接直接调用 Spine 官方 C++ 3.8.99 运行时，100% 准确地解析二进制（`.skel`）和 `.json` 格式。
- 完整再现复杂的裁剪（Clipping）、网格变形（Deform）、混合模式（Normal、Add、Multiply、Screen）以及 PMA（Premultiplied Alpha）。
- **完整支持 Unicode 及韩文路径（`_wfopen`）**：即使路径中包含韩文或空格，也能正常加载。

### 2. 轻量简洁的 GUI 查看器（`SpineViewer.exe`）
- **中央画布完全不被遮挡的布局**：采用停靠在左侧边栏的 UI，角色不会被 UI 遮住。
- **动画控制**：播放／暂停、回到开头、逐帧精确移动（-1 / +1 帧）、时间轴滑块、速度调节（1.0x / 0.5x）、循环播放（Loop）。
- **便捷功能**：骨骼外框（Border）开关、皮肤／动画下拉框、缩放／平移、画布居中。
- **透明背景快照**：将当前时间轴位置的姿势立即保存为一张 Alpha 透明 PNG（支持按内容自动裁切）。
- **高速 PNG 序列录制**：通过 FBO 像素读取（`glReadPixels`）+ 后台多线程 PNG 压缩，在不卡住 UI 的情况下导出序列（含 PMA Alpha 还原，支持分辨率倍率）。
- **一键生成精灵表（动画表）**：
  - 分两遍计算所有帧 Alpha 区域的并集，以不抖动、恰好合适的单元格尺寸渲染网格 PNG 表（`<name>_sheet.png`）。
  - 同时输出包含帧尺寸、偏移、缩放及行／列信息的 `.json` 元数据。
- **独立运行**：不带参数双击即可显示友好的韩文启动界面，也可以直接从文件资源管理器拖放骨骼文件打开。

### 3. 无头批量 CLI（`sv-cli.exe`）
- 即使没有 Spine Pro 编辑器，也能用一行控制台命令自动批量渲染文件夹内数百个骨骼文件。
- **智能图集匹配（Heuristic Atlas Matching）**：交叉比对骨骼内部的区域名与同一文件夹内图集的纹理区域名，自动找到并关联最合适的 `.atlas`。
- 采用进程隔离的运行结构，即使存在损坏数据，整个批处理也不会中断，而是跳过该数据。
- 文件夹输入会分配给 `--jobs N` 个子进程（默认为 CPU 数，最多 4 个）并行处理，并按输入顺序合并结果。每个子进程只初始化一次 GL，因此速度很快（以 Muse Dash 的一个场景 52 张为例，约 25 秒 → 1.4 秒）。
- 使用完全不在屏幕上显示窗口的离屏 OpenGL 上下文，因此批处理过程中窗口不会闪烁，也不会抢占焦点。

### 4. 内置用于 AI 代理集成的 MCP 服务器
- 提供可与 Anthropic Claude Code、Antigravity 等新一代编程助手连接的 MCP 工具（`mcp/spine_mcp.py`）：
  - `spine_info`：查询骨骼内的动画、皮肤列表及边界信息
  - `spine_render_frame`：裁切渲染指定动画、指定时间的高清帧
  - `spine_render_sheet`：批量导出精灵表及 JSON 元数据
  - `spine_contact_sheet`：自动生成按动画×时间点排列的时间表式缩略总览图（contact sheet）
  - `spine_render_recipe`：基于配方（recipe）JSON 的条件式精确批量渲染

---

## 🏗️ 项目结构

```
spine-hwa/
├── bin/                       # 构建好的独立可执行二进制文件
│   ├── SpineViewer.exe        # GUI Spine 查看器（独立运行）
│   ├── sv-3.8.exe             # GUI Spine 查看器（控制台／发布兼容）
│   └── sv-cli.exe             # 无头批量渲染器 CLI
├── c_src/                     # C ABI 桥接（Spine 3.8 C++ 运行时 ↔ Rust）
│   ├── spine_bridge.h
│   └── spine_bridge.cpp
├── vendor/spine-runtimes/3.8/ # Spine 官方 3.8.99 C++ 运行时（include/, src/）
├── crates/
│   ├── spine-sys-38/          # Spine C++ 运行时编译（cc-rs）及 Rust FFI 绑定
│   ├── spine-viewer-core/     # 渲染器（glow）、GUI（eframe）、录制器、无头渲染引擎
│   └── sv-38/                 # 入口二进制（GUI & CLI）
├── mcp/
│   └── spine_mcp.py           # 基于标准库的 MCP stdio 服务器
├── dist.ps1                   # 一键发布构建 & 分发脚本
├── Cargo.toml
└── AGENTS.md                  # 详细架构及开发交接文档
```

---

## 🚀 快速开始

### 环境要求
- **OS**：Windows 10/11 x64
- **Rust Toolchain**：1.75 及以上（`rustup default stable-msvc`）
- **C++ 构建工具**：Visual Studio 2019/2022 C++ Build Tools（MSVC）
- **Python**：3.10+（运行 MCP 服务器时需要；为合成缩略总览图，建议执行 `pip install Pillow`）

### 构建与分发

```powershell
# 1. 克隆仓库
git clone https://github.com/magjangin/spine-hwa.git
cd spine-hwa

# 2. 运行完整发布构建及 bin/ 分发脚本
powershell -ExecutionPolicy Bypass -File .\dist.ps1
```

构建完成后，`bin/` 文件夹中会生成 `SpineViewer.exe`、`sv-3.8.exe` 和 `sv-cli.exe`。

---

## 🎮 使用方法

### 1. 运行 GUI 查看器
- 双击 `bin/SpineViewer.exe` 运行。
- 点击启动界面上的 **[스켈레톤 파일 열기...]**（打开骨骼文件...）按钮，或将 `.skel` / `.json` 文件拖放到窗口上。
- 如果同一文件夹中有同名的 `.atlas` 文件，会自动一并加载。

### 2. 使用无头 CLI（`sv-cli`）
在终端中直接执行命令，查看信息或导出图像。

```powershell
# 以 JSON 输出骨骼内部信息（动画、皮肤、尺寸）
.\bin\sv-cli.exe info path\to\character.skel

# 渲染特定动画在特定时间（秒）的姿势
.\bin\sv-cli.exe frame path\to\character.skel --animation idle --time 0.5 --out output.png

# 自动检测面积最大的帧并以 0.5 倍渲染（自动去除阴影）
.\bin\sv-cli.exe frame path\to\character.skel --animation attack --time largest --scale 0.5 --out output.png

# 批量渲染文件夹内所有骨骼（包含所有皮肤，每次 4 个并行）
.\bin\sv-cli.exe frame path\to\monsters_dir --skin all --scale 0.5 --out rendered_frames --jobs 4

# 每个动画导出 5 张候选帧（用于挑选时间点）
.\bin\sv-cli.exe frames path\to\character.skel --samples 5 --scale 0.5 --out candidates

# 生成精灵表（30 FPS，输出为文件夹）
.\bin\sv-cli.exe sheet path\to\character.skel --animation run --fps 30 --out sheets
```

### 3. Claude Code / AI MCP 集成
在 Claude Code 项目设置（`.mcp.json`）中按如下方式注册，即可让 AI 直接可视化 Spine 资源并批量导出：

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

## 📄 许可证

- 本项目自身的源代码采用 [MIT License](LICENSE)。
- 所含的 **Spine Runtimes** 依据 Esoteric Software 的 Spine Runtimes License，向 Spine 许可证持有者授予使用权。详情请参阅 `c_src/` 目录中的许可证声明。
