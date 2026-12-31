use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};
use eframe::glow;

use crate::cli::{resolve_paths, CliArgs};
use crate::export::{render_sheet, SheetOptions};
use crate::recorder::{PngWriter, Recorder};
use crate::renderer::GlRenderer;
use crate::spine_wrapper::SpineSkeleton;
use crate::state::AppState;
use crate::ui::{render_sidebar_ui, UiAction};

const BACKGROUND: Color32 = Color32::from_rgb(28, 30, 36);
/// 최대 바운드 계산 간격(초).
const BOUNDS_PRECISION: f32 = 0.016;

enum ExportKind {
    Frame,
    Sheet,
}

struct ExportTask {
    kind: ExportKind,
    rx: Receiver<Result<String, String>>,
    handle: Option<JoinHandle<()>>,
}

pub struct SpineViewerApp {
    skeleton: Option<SpineSkeleton>,
    error: Option<String>,
    fbo_tex_id: Option<egui::TextureId>,
    renderer: Option<GlRenderer>,
    state: AppState,
    /// 현재 애니메이션 최대 바운드 기준 FBO 크기 (px)
    fbo_size: (i32, i32),
    gl_context: Option<Arc<glow::Context>>,
    last_frame_time: std::time::Instant,
    /// 녹화 중일 때만 존재하는 백그라운드 PNG 저장기
    recording_writer: Option<PngWriter>,
    /// 단일 프레임/시트 PNG 인코딩 및 디스크 저장 백그라운드 작업
    export_task: Option<ExportTask>,
    /// 마지막으로 FBO에 그린 상태 키 (일시정지 중 UI 상호작용 시 불필요한 메시/FBO 재렌더 방지)
    last_render_key: Option<(u32, u32, u32, bool, i32, i32)>,
    render_dirty: bool,
}

impl SpineViewerApp {
    pub fn new(args: Option<CliArgs>) -> Result<Self, String> {
        let mut app = Self {
            skeleton: None,
            error: None,
            fbo_tex_id: None,
            renderer: None,
            state: AppState::default(),
            fbo_size: (100, 100),
            gl_context: None,
            last_frame_time: std::time::Instant::now(),
            recording_writer: None,
            export_task: None,
            last_render_key: None,
            render_dirty: true,
        };
        if let Some(args) = args {
            let skeleton = SpineSkeleton::load(&args.atlas_path, &args.data_path, args.is_json)?;
            app.set_skeleton(skeleton)?;
        }
        Ok(app)
    }

    /// 실행 인자(실행 파일 위에 끌어다 놓은 파일 포함)로 앱을 만든다. 열지 못하면 빈 화면으로 시작해 까닭을 창에 띄운다.
    /// 배포본은 콘솔이 없어서, 오류를 출력하고 끝내면 아무 일도 없었던 것처럼 보인다.
    pub fn from_argv(argv: &[String]) -> Self {
        let error = match CliArgs::parse(argv).and_then(Self::new) {
            Ok(app) => return app,
            Err(e) => format!("스켈레톤 로드 실패:\n{}", e),
        };
        let mut app = Self::new(None).expect("빈 앱 생성은 실패하지 않는다");
        if argv.len() > 1 {
            eprintln!("{}", error);
            app.error = Some(error);
        }
        app
    }

    fn sk(&self) -> &SpineSkeleton {
        self.skeleton.as_ref().expect("skeleton not loaded")
    }

    /// 새 스켈레톤으로 교체한다. 실패하면 이전 상태를 그대로 복원하고, 성공하면 이전 스켈레톤을 돌려준다.
    fn set_skeleton(&mut self, skeleton: SpineSkeleton) -> Result<Option<SpineSkeleton>, String> {
        let anims = skeleton.get_animations();
        if anims.is_empty() {
            return Err("스켈레톤 데이터에 애니메이션이 없습니다.".to_string());
        }
        let skins = skeleton.get_skins();

        let prev_state = self.state.clone();
        let prev_size = self.fbo_size;
        let prev = self.skeleton.replace(skeleton);

        self.state.current_animation = anims[0].clone();
        self.state.animations = anims;
        self.state.current_skin = skins.first().cloned().unwrap_or_default();
        self.state.skins = skins;
        self.state.anim_filter.clear();
        self.state.skin_filter.clear();
        self.state.loop_ = true;
        self.state.paused = true; // 기본 정지 상태로 로드
        self.state.time = 0.0;
        self.state.zoom = 1.0;
        self.state.pan_offset = (0.0, 0.0);

        if let Err(e) = self.compute_bounds() {
            self.skeleton = prev;
            self.state = prev_state;
            self.fbo_size = prev_size;
            return Err(e);
        }
        Ok(prev)
    }

    /// 선택/드롭된 파일로 모델을 연다. 실패 시 기존 모델을 유지하고 오류를 표시한다.
    fn open_files(&mut self, paths: Vec<PathBuf>) {
        if self.state.is_recording {
            return;
        }
        let result = resolve_paths(&paths).and_then(|a| {
            let skeleton = SpineSkeleton::load(&a.atlas_path, &a.data_path, a.is_json)?;
            let prev_state = self.state.clone();
            let prev_size = self.fbo_size;
            let prev = self.set_skeleton(skeleton)?;
            if let (Some(gl), true) = (self.gl_context.clone(), self.renderer.is_some()) {
                if let Err(e) = self.setup_textures(&gl) {
                    self.skeleton = prev;
                    self.state = prev_state;
                    self.fbo_size = prev_size;
                    if self.skeleton.is_some() {
                        let _ = self.setup_textures(&gl);
                    }
                    return Err(e);
                }
            }
            Ok(())
        });
        self.error = result.err().map(|e| format!("스켈레톤 로드 실패:\n{}", e));
    }

    fn pick_files(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .set_title("Spine 스켈레톤 파일 열기")
            .add_filter("Spine 에셋 (*.skel, *.json, *.atlas)", &["skel", "json", "atlas"])
            .pick_files()
        {
            self.open_files(files);
        }
    }

    fn show_error(&mut self, ctx: &egui::Context) {
        let Some(msg) = &self.error else { return };
        let mut close_error = false;
        egui::Window::new("오류")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(msg.as_str());
                ui.add_space(8.0);
                if ui.button("확인").clicked() {
                    close_error = true;
                }
            });
        if close_error {
            self.error = None;
        }
    }

    /// 현재 애니메이션의 최대 바운드로 FBO 크기와 스켈레톤 위치를 정하고 시간을 0으로 되돌린다.
    /// 스켈레톤 배율(녹화 해상도 배율)은 이미 메시에 반영돼 있으므로 바운드에 다시 곱하지 않는다.
    fn compute_bounds(&mut self) -> Result<(), String> {
        let anim_name = self.state.current_animation.clone();
        let bounds = self.sk().compute_max_bounds(&anim_name, BOUNDS_PRECISION)?;

        if !bounds.x.is_finite() || !bounds.y.is_finite() || !bounds.width.is_finite() || !bounds.height.is_finite() {
            return Err("바운드 계산 결과가 유효한 숫자가 아닙니다.".to_string());
        }
        let w = bounds.width.max(1.0);
        let h = bounds.height.max(1.0);
        if w > 16384.0 || h > 16384.0 {
            return Err(format!("바운드가 너무 큽니다: {:.0}x{:.0}", w, h));
        }
        self.fbo_size = (w as i32, h as i32);
        self.state.texture_size = (w, h);

        // 스켈레톤 위치 = -(최대 바운드 좌상단)
        self.state.position = (-bounds.x, -bounds.y);
        self.state.base_position = self.state.position;
        self.sk().set_position(self.state.position.0, self.state.position.1);

        // compute_max_bounds 가 트랙을 비반복으로 바꿔 두므로 현재 루프 설정으로 되돌린다.
        self.sk().set_animation(&anim_name, self.state.loop_);
        self.sk().set_loop(self.state.loop_);
        self.sk().set_time(0.0);
        self.render_dirty = true;
        Ok(())
    }

    /// 바운드를 다시 계산하고 FBO 크기를 맞춘다 (애니메이션/스킨/배율 변경 시).
    fn refresh_bounds(&mut self) {
        let result = self.compute_bounds().and_then(|_| match (&self.gl_context, &mut self.renderer) {
            (Some(gl), Some(renderer)) => unsafe { renderer.resize_render_texture(gl, self.fbo_size.0, self.fbo_size.1) },
            _ => Ok(()),
        });
        if let Err(e) = result {
            self.error = Some(format!("렌더 영역 계산 실패: {}", e));
        }
    }

    fn poll_export_task(&mut self, ctx: &egui::Context) {
        let Some(mut task) = self.export_task.take() else {
            return;
        };
        match task.rx.try_recv() {
            Ok(result) => {
                if let Some(h) = task.handle.take() {
                    let _ = h.join();
                }
                self.state.is_exporting = false;
                let msg = match result {
                    Ok(s) => s,
                    Err(e) => format!("저장 실패: {}", e),
                };
                match task.kind {
                    ExportKind::Frame => self.state.export_status = Some(msg),
                    ExportKind::Sheet => self.state.sheet_status = Some(msg),
                }
            }
            Err(TryRecvError::Empty) => {
                self.export_task = Some(task);
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            Err(TryRecvError::Disconnected) => {
                if let Some(h) = task.handle.take() {
                    let _ = h.join();
                }
                self.state.is_exporting = false;
                let msg = "저장 작업이 예기치 않게 중단되었습니다.".to_string();
                match task.kind {
                    ExportKind::Frame => self.state.export_status = Some(msg),
                    ExportKind::Sheet => self.state.sheet_status = Some(msg),
                }
            }
        }
    }

    /// 현재 애니메이션 전 구간을 `sheet_fps` 간격으로 렌더하고, PNG/JSON 저장은 백그라운드에서 수행한다.
    fn export_sheet(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let dir = Recorder::validate_path(&self.state.recording_path)?;
        let gl = self.gl_context.clone().ok_or("GL 컨텍스트가 없습니다.")?;
        let renderer = self.renderer.as_ref().ok_or("렌더러가 초기화되지 않았습니다.")?;
        let opts = SheetOptions {
            fps: self.state.sheet_fps,
            cols: self.state.sheet_cols,
            scale: self.state.sheet_scale,
            crop: self.state.sheet_crop,
            trim_shadow: false,
            pma: self.state.use_premultiply_alpha,
        };
        let (sheet, info) = render_sheet(&gl, renderer, self.sk(), &opts, self.state.time)?;

        let stem = format!("{}_sheet", Recorder::sanitize(&self.state.current_animation));
        let png_path = dir.join(format!("{}.png", stem));
        let save_json = self.state.sheet_json;
        let json_path = dir.join(format!("{}.json", stem));
        let json_name = format!("{}.png", stem);

        let (tx, rx) = mpsc::channel();
        let repaint_ctx = ctx.clone();
        self.state.is_exporting = true;
        self.state.sheet_status = Some("시트 PNG 저장 중...".to_string());
        let handle = thread::spawn(move || {
            let res = (|| -> Result<String, String> {
                sheet.save(&png_path)?;
                if save_json {
                    Recorder::write_bytes_atomic(&json_path, info.json(&json_name).as_bytes())
                        .map_err(|e| format!("json 저장 실패: {}", e))?;
                }
                Ok(format!(
                    "저장됨: {} ({}프레임, 셀 {}x{}, 시트 {}x{}, 배율 {:.0}%)",
                    png_path.display(),
                    info.count,
                    info.cell_w,
                    info.cell_h,
                    sheet.width(),
                    sheet.height(),
                    info.scale * 100.0
                ))
            })();
            let _ = tx.send(res);
            repaint_ctx.request_repaint();
        });
        self.export_task = Some(ExportTask {
            kind: ExportKind::Sheet,
            rx,
            handle: Some(handle),
        });
        Ok(())
    }

    /// 방금 그린 FBO 픽셀을 읽은 뒤 PNG 압축/저장은 백그라운드 스레드에서 수행한다.
    fn save_current_frame(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let dir = Recorder::validate_path(&self.state.recording_path)?;
        let renderer = self.renderer.as_ref().ok_or("렌더러가 초기화되지 않았습니다.")?;
        if renderer.fbo_width <= 0 || renderer.fbo_height <= 0 {
            return Err("렌더 영역이 비어 있습니다.".to_string());
        }
        let gl = self.gl_context.as_ref().ok_or("GL 컨텍스트가 없습니다.")?;
        let pixels = unsafe { renderer.read_fbo_pixels(gl) };
        let anim = self.state.current_animation.clone();
        let time = self.state.time;
        let crop = self.state.export_crop;
        let pma = self.state.use_premultiply_alpha;
        let w = renderer.fbo_width as u32;
        let h = renderer.fbo_height as u32;

        let (tx, rx) = mpsc::channel();
        let repaint_ctx = ctx.clone();
        self.state.is_exporting = true;
        self.state.export_status = Some("PNG 저장 중...".to_string());
        let handle = thread::spawn(move || {
            let mut pixels = pixels;
            if pma {
                Recorder::unpremultiply(&mut pixels);
            }
            let res = Recorder::save_snapshot(&dir, &anim, time, crop, w, h, &pixels)
                .map(|path| format!("저장됨: {}", path.display()));
            let _ = tx.send(res);
            repaint_ctx.request_repaint();
        });
        self.export_task = Some(ExportTask {
            kind: ExportKind::Frame,
            rx,
            handle: Some(handle),
        });
        Ok(())
    }

    fn init_gl(&mut self, gl: &glow::Context) -> Result<(), String> {
        self.renderer = Some(unsafe { GlRenderer::new(gl)? });
        if self.skeleton.is_some() {
            self.setup_textures(gl)?;
        }
        Ok(())
    }

    /// 현재 스켈레톤의 아틀라스 텍스처를 올리고 FBO 크기를 맞춘다.
    fn setup_textures(&mut self, gl: &glow::Context) -> Result<(), String> {
        let tex_paths = self.sk().page_paths();
        let (w, h) = self.fbo_size;
        let renderer = self.renderer.as_mut().ok_or("renderer not initialized")?;
        unsafe { renderer.clear_textures(gl) };
        let sizes = unsafe { renderer.load_textures(gl, &tex_paths)? };
        unsafe { renderer.resize_render_texture(gl, w, h)? };
        for (i, (tw, th)) in sizes.iter().enumerate() {
            self.sk().set_page_texture_size(i as i32, *tw, *th);
        }
        Ok(())
    }

    fn uses_render_scale(&self) -> bool {
        (self.state.render_scale - 1.0).abs() > 0.001
    }

    fn start_recording(&mut self) {
        let dir = match Recorder::validate_path(&self.state.recording_path) {
            Ok(d) => d,
            Err(e) => {
                self.error = Some(format!("녹화 경로 오류: {}", e));
                return;
            }
        };
        if !self.state.recording_fps.is_finite() || self.state.recording_fps <= 0.0 {
            self.error = Some("녹화 FPS는 0보다 큰 유한한 숫자여야 합니다.".to_string());
            return;
        }
        if !self.state.render_scale.is_finite() || self.state.render_scale <= 0.0 {
            self.error = Some("해상도 배율은 0보다 큰 유한한 숫자여야 합니다.".to_string());
            return;
        }
        self.state.recording_path = dir.to_string_lossy().into_owned();
        self.state.is_recording = true;
        self.state.current_recording_frame = 0;
        self.state.saved_timescale = self.sk().get_timescale();
        self.recording_writer = Some(PngWriter::new());

        if self.uses_render_scale() {
            self.sk().set_scale(self.state.render_scale, self.state.render_scale);
            self.refresh_bounds();
        }
        self.sk().set_time(0.0);
        self.sk().set_timescale(1.0);
        self.sk().set_loop(false);
        self.sk().update(0.0);
    }

    /// 녹화를 끝내고 남은 PNG 저장을 기다린 뒤 배율/속도를 원래대로 돌린다.
    fn finish_recording(&mut self) {
        self.state.is_recording = false;
        if let Some(writer) = self.recording_writer.take() {
            let errors = writer.finish();
            if let Some(first) = errors.first() {
                self.error = Some(format!("녹화 프레임 {}개 저장 실패:\n{}", errors.len(), first));
            }
        }
        if self.uses_render_scale() {
            self.sk().set_scale(1.0, 1.0);
            self.refresh_bounds();
        }
        self.sk().set_timescale(self.state.saved_timescale);
        // 바운드 재계산이 시간을 0으로 돌릴 수 있으므로 슬라이더를 실제 포즈 시간에 맞춘다.
        self.sk().update(0.0);
        self.state.time = self.sk().get_time();
        self.render_dirty = true;
    }

    /// 방금 그린 FBO를 녹화 프레임으로 넘기고 다음 프레임 시점으로 진행한다. 끝까지 가면 녹화를 마친다.
    fn record_current_frame(&mut self) {
        if let (Some(gl), Some(renderer), Some(writer)) = (&self.gl_context, &self.renderer, &self.recording_writer) {
            if renderer.fbo_width > 0 && renderer.fbo_height > 0 {
                let pixels = unsafe { renderer.read_fbo_pixels(gl) };
                let path = Recorder::frame_path(
                    Path::new(&self.state.recording_path),
                    &self.state.current_animation,
                    self.state.current_recording_frame,
                );
                // PMA 복원과 PNG 압축은 저장 스레드에서 한다.
                writer.submit(
                    path,
                    renderer.fbo_width as u32,
                    renderer.fbo_height as u32,
                    pixels,
                    self.state.use_premultiply_alpha,
                );
            }
        }
        self.state.current_recording_frame = self.state.current_recording_frame.saturating_add(1);
        let fps = if self.state.recording_fps.is_finite() {
            self.state.recording_fps.max(0.01)
        } else {
            30.0
        };
        self.sk().update(1.0 / fps);
        self.state.time = self.sk().get_time();
        let dur = self.sk().get_duration();
        if !dur.is_finite() || self.state.time >= dur {
            self.finish_recording();
        }
    }

    /// 사이드바에서 들어온 조작을 반영한다.
    fn apply_ui_action(&mut self, action: UiAction) {
        if action.open_requested {
            self.pick_files();
        }
        if action.reset_view {
            self.state.zoom = 1.0;
            self.state.pan_offset = (0.0, 0.0);
        }
        if let Some(new_anim) = action.animation_changed {
            let current_loop = self.sk().get_loop();
            if self.sk().set_animation(&new_anim, current_loop) {
                self.refresh_bounds();
            }
        }
        if let Some(new_skin) = action.skin_changed {
            if self.sk().set_skin(&new_skin) {
                self.refresh_bounds();
            }
        }
        if let Some(new_time) = action.time_changed {
            self.sk().set_time(new_time);
            self.sk().update(0.0);
            self.render_dirty = true;
        }
        if action.start_recording && !self.state.is_recording {
            self.start_recording();
        }
        if action.stop_recording && self.state.is_recording {
            self.finish_recording();
        }
    }

    /// 캔버스 위에서의 휠 줌/드래그 팬.
    fn handle_canvas_input(&mut self, ctx: &egui::Context) {
        let over_ui = ctx.is_pointer_over_egui();
        ctx.input(|i| {
            if !over_ui && i.smooth_scroll_delta.y != 0.0 {
                let delta = i.smooth_scroll_delta.y.signum();
                self.state.zoom = (self.state.zoom + delta * 0.02).clamp(0.05, 3.0);
            }
            if !i.pointer.primary_down() {
                self.state.is_panning = false;
                self.state.last_mouse_pos = None;
            } else if !over_ui {
                if let Some(pos) = i.pointer.interact_pos() {
                    if let Some((lx, ly)) = self.state.last_mouse_pos {
                        self.state.pan_offset.0 += pos.x - lx;
                        self.state.pan_offset.1 += pos.y - ly;
                    }
                    self.state.last_mouse_pos = Some((pos.x, pos.y));
                    self.state.is_panning = true;
                }
            }
        });
    }

    fn draw_welcome(&mut self, ui: &mut Ui) {
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, 0.0, BACKGROUND);
        ui.vertical_centered(|ui| {
            ui.add_space(rect.height() * 0.3);
            ui.heading("Spine 3.8.99 뷰어 (Rust)");
            ui.add_space(10.0);
            ui.label("스켈레톤 파일(.skel, .json) 또는 아틀라스(.atlas)를 열어주세요.");
            ui.label("(뮤즈대쉬 등 Spine 3.8.99 바이너리 및 JSON 완벽 지원)");
            ui.add_space(16.0);
            let open_btn = egui::Button::new("스켈레톤 파일 열기...").min_size(egui::vec2(220.0, 36.0));
            if ui.add(open_btn).clicked() {
                self.pick_files();
            }
            ui.add_space(12.0);
            ui.label("팁: 탐색기에서 파일을 이 창 안으로 직접 드래그 앤 드롭해도 열립니다.");
        });
    }

    fn draw_canvas(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let rect = ui.available_rect_before_wrap();
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, BACKGROUND);

        if self.fbo_tex_id.is_none() {
            if let Some(renderer) = &self.renderer {
                self.fbo_tex_id = Some(frame.register_native_glow_texture(renderer.fbo_texture()));
            }
        }
        let (Some(renderer), Some(tex_id)) = (&self.renderer, self.fbo_tex_id) else { return };
        let size = Vec2::new(renderer.fbo_width as f32, renderer.fbo_height as f32) * self.state.zoom;
        let min = Pos2::new(
            rect.min.x + (rect.width() - size.x) * 0.5 + self.state.pan_offset.0,
            rect.min.y + (rect.height() - size.y) * 0.5 + self.state.pan_offset.1,
        );
        let sprite_rect = Rect::from_min_size(min, size);
        // FBO는 아래가 첫 행이므로 v를 뒤집어 그린다.
        let uv_rect = Rect::from_min_max(Pos2::new(0.0, 1.0), Pos2::new(1.0, 0.0));
        painter.image(tex_id, sprite_rect, uv_rect, Color32::WHITE);

        if self.state.draw_border {
            painter.rect_stroke(
                sprite_rect,
                0.0,
                Stroke::new(2.0, Color32::from_rgb(255, 60, 60)),
                StrokeKind::Outside,
            );
        }
    }

    fn draw_menu_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        egui::Panel::top("top_menu_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.menu_button("파일", |ui| {
                    if ui.button("스켈레톤 열기...").clicked() {
                        self.pick_files();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("종료").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("보기", |ui| {
                    if ui.button("화면 위치/배율 리셋").clicked() {
                        self.state.zoom = 1.0;
                        self.state.pan_offset = (0.0, 0.0);
                        ui.close();
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label("Spine 3.8.99 Viewer");
                });
            });
        });
    }
}

impl eframe::App for SpineViewerApp {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_export_task(&ctx);
        self.draw_menu_bar(ui, &ctx);

        // GL 렌더러 1회 초기화
        if self.renderer.is_none() && self.gl_context.is_none() {
            if let Some(gl) = frame.gl() {
                self.gl_context = Some(gl.clone());
                if let Err(e) = self.init_gl(gl) {
                    eprintln!("Failed to initialize GL renderer: {}", e);
                    self.error = Some(e);
                }
            }
        }

        let now = std::time::Instant::now();
        let dt = (now - self.last_frame_time).as_secs_f32().min(0.1);
        self.last_frame_time = now;

        // 드래그 앤 드롭 파일 로드
        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() {
            self.open_files(dropped);
        }

        // 스켈레톤이 아직 없으면 환영 안내 및 파일 열기 대시보드
        if self.skeleton.is_none() {
            self.draw_welcome(ui);
            self.show_error(&ctx);
            return;
        }

        // 1. 좌측 사이드바 (모든 조작 UI -> 중앙 캐릭터를 가리지 않음)
        let duration = self.sk().get_duration();
        let mut ui_action = UiAction::default();
        egui::Panel::left("left_control_sidebar")
            .resizable(true)
            .default_size(300.0)
            .min_size(240.0)
            .max_size(480.0)
            .show(ui, |ui| {
                ui_action = render_sidebar_ui(ui, &mut self.state, duration);
            });
        self.show_error(&ctx);

        // 2. 캔버스 입력, 3. UI 액션 반영
        self.handle_canvas_input(&ctx);
        let save_frame = ui_action.save_frame;
        let save_sheet = ui_action.save_sheet;
        self.apply_ui_action(ui_action);

        if !self.state.is_recording {
            // 녹화 중에는 timescale=1, loop=off 를 유지해야 하므로 동기화하지 않는다.
            self.sk().set_timescale(self.state.timescale);
            self.sk().set_loop(self.state.loop_);
        }
        self.sk().set_position(self.state.position.0, self.state.position.1);

        // 4. 포즈 갱신 (녹화 중이면 직전 녹화 프레임에서 이미 다음 시점으로 진행해 둠)
        let active_anim = !self.state.paused || self.state.is_recording;
        if !self.state.is_recording {
            if !self.state.paused {
                self.sk().update(dt);
                self.state.time = self.sk().get_time();
            }
        }

        // 5. FBO 렌더 (화면 표시와 녹화/저장이 같은 결과를 공유한다)
        let pma = self.state.use_premultiply_alpha;
        if let (Some(gl), Some(renderer)) = (&self.gl_context, &self.renderer) {
            let render_key = (
                self.state.time.to_bits(),
                self.state.position.0.to_bits(),
                self.state.position.1.to_bits(),
                pma,
                renderer.fbo_width,
                renderer.fbo_height,
            );
            let need_render = active_anim
                || self.render_dirty
                || self.last_render_key != Some(render_key)
                || save_frame;
            if need_render {
                if self.state.paused && !self.state.is_recording {
                    self.sk().update(0.0);
                }
                let mesh = self.sk().generate_mesh(pma);
                unsafe { renderer.render_mesh(gl, &mesh, pma) };
                self.last_render_key = Some(render_key);
                self.render_dirty = false;
            }
        }

        if self.state.is_recording {
            self.record_current_frame();
        } else if !self.state.is_exporting {
            if save_frame {
                if let Err(e) = self.save_current_frame(&ctx) {
                    self.state.export_status = Some(format!("저장 실패: {}", e));
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                }
            } else if save_sheet {
                if let Err(e) = self.export_sheet(&ctx) {
                    self.state.sheet_status = Some(format!("저장 실패: {}", e));
                }
                // 시트 렌더가 FBO에 마지막 프레임을 남기므로 다음 프레임에 원래 포즈로 다시 그린다.
                self.render_dirty = true;
                ctx.request_repaint();
            }
        }

        // 6. 메인 뷰포트 (사이드바 우측 전체 캔버스)
        self.draw_canvas(ui, frame);

        if !self.state.paused || self.state.is_recording {
            ctx.request_repaint();
        }
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        // 녹화/저장 중 창을 닫아도 대기 중인 파일 쓰기는 끝까지 완료한다.
        if let Some(writer) = self.recording_writer.take() {
            let _ = writer.finish();
        }
        if let Some(mut task) = self.export_task.take() {
            if let Some(h) = task.handle.take() {
                let _ = h.join();
            }
        }
        if let (Some(gl), Some(renderer)) = (gl, self.renderer.as_mut()) {
            unsafe { renderer.destroy(gl) };
        }
        self.renderer = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().copied().map(String::from).collect()
    }

    #[test]
    fn failed_open_from_argv_is_shown_in_the_window() {
        let app = SpineViewerApp::from_argv(&argv(&["sv", "없는 폴더/없는 모델.skel"]));
        assert!(app.skeleton.is_none());
        assert!(app.error.as_deref().is_some_and(|e| e.contains(".atlas")));
        assert!(SpineViewerApp::from_argv(&argv(&["sv"])).error.is_none());
    }
}
