#[cfg(not(windows))]
use std::sync::{Arc, Mutex};

use eframe::glow;
#[cfg(not(windows))]
use eframe::egui;
use serde_json::Value;

use super::cli::error_value;

pub(super) type JobFn = Box<dyn FnOnce(&glow::Context) -> Value>;

/// GL 컨텍스트에서 작업을 실행한다. Windows는 화면에 아무 창도 띄우지 않는 오프스크린 컨텍스트를 쓴다
/// (eframe 숨김 창은 첫 프레임 뒤 강제로 보이게 돼서 실행할 때마다 작은 검은 창이 깜빡였다).
#[cfg(windows)]
pub(super) fn run_with_gl(job: JobFn) -> Value {
    crate::offscreen_gl::run_offscreen(job).unwrap_or_else(|e| error_value(&format!("GL 초기화 실패: {}", e)))
}

/// (Windows 외) 숨김 창을 띄워 GL 컨텍스트를 얻고, 첫 프레임에서 작업을 실행한 뒤 창을 닫는다.
#[cfg(not(windows))]
pub(super) struct HeadlessApp {
    pub(super) job: Option<JobFn>,
    pub(super) out: Arc<Mutex<Option<Value>>>,
}

#[cfg(not(windows))]
impl eframe::App for HeadlessApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Some(job) = self.job.take() {
            let res = match frame.gl() {
                Some(gl) => job(gl),
                None => error_value("GL 컨텍스트를 얻지 못했습니다."),
            };
            *self.out.lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

#[cfg(not(windows))]
pub(super) fn run_with_gl(job: JobFn) -> Value {
    let out = Arc::new(Mutex::new(None));
    let app = HeadlessApp { job: Some(job), out: out.clone() };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_visible(false)
            .with_inner_size([64.0, 64.0])
            .with_title("sv-cli"),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let run = eframe::run_native("sv-cli", options, Box::new(move |_cc| Ok(Box::new(app))));
    let result = out.lock().unwrap_or_else(|e| e.into_inner()).take();
    match (result, run) {
        (Some(r), _) => r,
        (None, Err(e)) => error_value(&format!("창/GL 초기화 실패: {}", e)),
        (None, Ok(())) => error_value("작업이 실행되지 않았습니다 (숨김 창에서 프레임이 그려지지 않음)."),
    }
}
