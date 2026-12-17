[한국어](README.md) · [English](README.en.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md)

> この文書は韓国語 README の翻訳です。

# Spine 3.8.99 Viewer & Headless CLI (`spine-hwa`)

> **Rust と Spine 3.8.99 公式 C++ ランタイムをベースにした高速 Spine ビューア、バッチレンダラー CLI、AI 向け MCP サーバー**

[![Release](https://img.shields.io/github/v/release/magjangin/spine-hwa?color=purple)](https://github.com/magjangin/spine-hwa/releases)
[![Platform](https://img.shields.io/badge/Platform-Windows_x64-blue.svg)](https://github.com/magjangin/spine-hwa)
[![Spine Version](https://img.shields.io/badge/Spine-3.8.x_%2F_3.8.99-orange.svg)](http://esotericsoftware.com/)
[![Rust](https://img.shields.io/badge/Rust-2021_Edition-red.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

---

## 📌 概要

`spine-hwa` は、**Spine 3.8.x / 3.8.99** で作られた 2D スケルタルアニメーションのアセット（Muse Dash などのゲームアセット）を軽快かつ正確にプレビューし、高品質な透過 PNG シーケンスやスプライトシートとして書き出すために開発されたツールです。

元の C++ 版にあった SFML 2.6 DLL への依存を完全に取り除き、**Rust（`eframe` + `glow` OpenGL）** で再設計したため、**単一の実行バイナリ（Self-Contained）**として動作します。さらに、大量のアセットを自動でレンダリングできる**ヘッドレス CLI（`sv-cli`）**と、Claude Code や AI エージェントが直接操作できる **MCP（Model Context Protocol）サーバー**を標準で備えています。

---

## ✨ 主な機能

### 1. Spine 3.8.99 専用の完全互換
- Spine 公式の C++ 3.8.99 ランタイムを C ABI ブリッジで直結し、バイナリ（`.skel`）と `.json` 形式を 100% 正確にパースします。
- 複雑なクリッピング（Clipping）、メッシュ変形（Deform）、ブレンドモード（Normal、Add、Multiply、Screen）、PMA（Premultiplied Alpha）を完全に再現します。
- **Unicode と韓国語パスの完全サポート（`_wfopen`）**：パスに韓国語や空白が含まれていても、エラーなく読み込めます。

### 2. 軽量でシンプルな GUI ビューア（`SpineViewer.exe`）
- **中央キャンバスを一切隠さない構成**：左側のサイドバーにドッキングした UI を採用しているため、キャラクターが UI に隠れません。
- **アニメーション操作**：再生／一時停止、先頭へ戻る、1 フレーム単位の精密移動（-1 / +1 フレーム）、タイムラインスライダー、速度調整（1.0x / 0.5x）、ループ再生（Loop）。
- **便利機能**：スケルトン外枠（Border）の表示切り替え、スキン／アニメーションのコンボボックス、ズーム／移動、キャンバス中央への配置。
- **透過背景スナップショット**：現在のタイムラインのポーズを、アルファ透過 PNG 1 枚としてすぐに保存します（内容に合わせた自動トリミングに対応）。
- **高速 PNG シーケンス録画**：FBO のピクセル読み取り（`glReadPixels`）とバックグラウンドのマルチスレッド PNG 圧縮により、UI を止めずにシーケンスを書き出します（PMA アルファの復元を含み、解像度倍率にも対応）。
- **ワンクリックでスプライトシート（アニメーションシート）を生成**：
  - 全フレームのアルファ領域の和集合を 2 パスで計算し、ぶれのないぴったりのセルサイズでグリッド状の PNG シート（`<name>_sheet.png`）をレンダリングします。
  - フレームサイズ、オフセット、スケール、行／列の情報を含む `.json` メタデータも一緒に出力します。
- **単体起動**：引数なしでダブルクリックすると、わかりやすい韓国語のスタート画面が表示され、エクスプローラーからスケルトンファイルをドラッグ＆ドロップしてすぐに開けます。

### 3. ヘッドレスバッチ CLI（`sv-cli.exe`）
- Spine Pro エディタがなくても、フォルダ内の数百個のスケルトンファイルをコンソールコマンド 1 行で自動的に一括レンダリングします。
- **スマートなアトラス対応付け（Heuristic Atlas Matching）**：スケルトン内部のリージョン名と、同じフォルダにあるアトラスのテクスチャリージョン名を照合し、最も適した `.atlas` を自動で見つけて関連付けます。
- プロセスを分離して実行する構成のため、不正なデータがあってもバッチ全体は止まらず、そのデータをスキップします。
- フォルダ入力は `--jobs N` 個の子プロセス（既定は CPU 数、最大 4）に分けて並列処理し、結果を入力順にまとめます。子プロセスごとに GL を 1 回だけ初期化するため高速です（Muse Dash のシーン 1 つ、52 枚で約 25 秒 → 1.4 秒）。
- 画面にウィンドウを一切表示しないオフスクリーン OpenGL コンテキストを使うため、バッチ処理中もウィンドウがちらついたりフォーカスを奪ったりしません。

### 4. AI エージェント連携用 MCP サーバーを内蔵
- Anthropic の Claude Code や Antigravity などの次世代コーディングアシスタントと接続できる MCP ツールを提供します（`mcp/spine_mcp.py`）：
  - `spine_info`：スケルトン内のアニメーション、スキンの一覧とバウンド情報を取得
  - `spine_render_frame`：指定したアニメーション・時間の高画質フレームをトリミングしてレンダリング
  - `spine_render_sheet`：スプライトシートと JSON メタデータを一括で書き出し
  - `spine_contact_sheet`：アニメーション×時間帯ごとのタイムテーブル形式のコンタクトシートを自動生成
  - `spine_render_recipe`：レシピ JSON に基づく条件付きの精密な一括レンダリング

---

## 🏗️ プロジェクト構成

```
spine-hwa/
├── bin/                       # ビルド済みの単体実行バイナリ
│   ├── SpineViewer.exe        # GUI Spine ビューア（単体起動）
│   ├── sv-3.8.exe             # GUI Spine ビューア（コンソール／配布互換）
│   └── sv-cli.exe             # ヘッドレスバッチレンダラー CLI
├── c_src/                     # C ABI ブリッジ（Spine 3.8 C++ ランタイム ↔ Rust）
│   ├── spine_bridge.h
│   └── spine_bridge.cpp
├── vendor/spine-runtimes/3.8/ # Spine 公式 3.8.99 C++ ランタイム（include/, src/）
├── crates/
│   ├── spine-sys-38/          # Spine C++ ランタイムのコンパイル（cc-rs）と Rust FFI バインディング
│   ├── spine-viewer-core/     # レンダラー（glow）、GUI（eframe）、レコーダー、ヘッドレスレンダリングエンジン
│   └── sv-38/                 # エントリーポイントのバイナリ（GUI & CLI）
├── mcp/
│   └── spine_mcp.py           # 標準ライブラリベースの MCP stdio サーバー
├── dist.ps1                   # ワンクリックのリリースビルド＆配布スクリプト
├── Cargo.toml
└── AGENTS.md                  # 詳細なアーキテクチャと開発引き継ぎドキュメント
```

---

## 🚀 はじめに

### 必要環境
- **OS**：Windows 10/11 x64
- **Rust Toolchain**：1.75 以上（`rustup default stable-msvc`）
- **C++ ビルドツール**：Visual Studio 2019/2022 C++ Build Tools（MSVC）
- **Python**：3.10+（MCP サーバーを動かす場合。コンタクトシートの合成用に `pip install Pillow` を推奨）

### ビルドと配布

```powershell
# 1. リポジトリをクローン
git clone https://github.com/magjangin/spine-hwa.git
cd spine-hwa

# 2. リリースビルド全体と bin/ への配布スクリプトを実行
powershell -ExecutionPolicy Bypass -File .\dist.ps1
```

ビルドが完了すると、`bin/` フォルダに `SpineViewer.exe`、`sv-3.8.exe`、`sv-cli.exe` が作成されます。

---

## 🎮 使い方

### 1. GUI ビューアの起動
- `bin/SpineViewer.exe` をダブルクリックして起動します。
- スタート画面の **[스켈레톤 파일 열기...]**（スケルトンファイルを開く...）ボタンを押すか、`.skel` / `.json` ファイルをウィンドウにドラッグ＆ドロップします。
- 同じフォルダに同じ名前の `.atlas` ファイルがあれば、自動的に一緒に読み込まれます。

### 2. ヘッドレス CLI（`sv-cli`）の使い方
ターミナルで直接コマンドを実行して、情報を確認したり画像を書き出したりします。

```powershell
# スケルトン内部の情報（アニメーション、スキン、サイズ）を JSON で出力
.\bin\sv-cli.exe info path\to\character.skel

# 特定のアニメーションの特定の時間（秒）のポーズをレンダリング
.\bin\sv-cli.exe frame path\to\character.skel --animation idle --time 0.5 --out output.png

# 面積が最も大きいフレームを自動検出し、0.5 倍でレンダリング（影は自動で除去）
.\bin\sv-cli.exe frame path\to\character.skel --animation attack --time largest --scale 0.5 --out output.png

# フォルダ内のすべてのスケルトンを一括レンダリング（全スキンを含む、4 個ずつ並列）
.\bin\sv-cli.exe frame path\to\monsters_dir --skin all --scale 0.5 --out rendered_frames --jobs 4

# アニメーションごとに候補フレームを 5 枚ずつ書き出し（時点選び用）
.\bin\sv-cli.exe frames path\to\character.skel --samples 5 --scale 0.5 --out candidates

# スプライトシートを生成（30 FPS、出力先はフォルダ）
.\bin\sv-cli.exe sheet path\to\character.skel --animation run --fps 30 --out sheets
```

### 3. Claude Code / AI MCP 連携
Claude Code のプロジェクト設定（`.mcp.json`）に次のように登録すると、AI が Spine アセットを直接可視化し、大量に書き出せるようになります：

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

## 📄 ライセンス

- 本プロジェクト独自のソースコードは [MIT License](LICENSE) に従います。
- 同梱の **Spine Runtimes** は、Esoteric Software の Spine Runtimes License に基づき、Spine ライセンス保有者に使用権が付与されます。詳しくは `c_src/` ディレクトリのライセンス表記を参照してください。
