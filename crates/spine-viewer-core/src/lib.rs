pub mod cli;
pub mod spine_wrapper;
pub mod renderer;
pub mod state;
pub mod recorder;
pub mod export;
pub mod headless;
pub mod offscreen_gl;
pub mod ui;
pub mod app;

use app::SpineViewerApp;

pub fn setup_korean_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    // Windows 표준 맑은 고딕 (Malgun Gothic) 시도
    let font_paths = [
        "C:\\Windows\\Fonts\\malgun.ttf",
        "C:\\Windows\\Fonts\\malgunbd.ttf",
        "C:\\Windows\\Fonts\\gulim.ttc",
    ];

    for path in &font_paths {
        if let Ok(font_data) = std::fs::read(path) {
            fonts.font_data.insert(
                "korean_font".to_owned(),
                std::sync::Arc::new(egui::FontData::from_owned(font_data)),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "korean_font".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("korean_font".to_owned());
            break;
        }
    }

    ctx.set_fonts(fonts);
}

pub fn run() {
    let argv: Vec<String> = std::env::args().collect();
    let app = SpineViewerApp::from_argv(&argv);

    let native_options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 720.0])
            .with_title("Spine 3.8.99 Viewer"),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    let result = eframe::run_native(
        "Spine 3.8.99 Viewer",
        native_options,
        Box::new(move |cc| {
            setup_korean_fonts(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    );
    // 배포본은 콘솔이 없어, 창을 만들지 못하면(OpenGL 드라이버 문제 등) 아무 말 없이 꺼진 것처럼 보인다.
    if let Err(e) = result {
        eprintln!("창을 열지 못했습니다: {}", e);
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Spine 3.8.99 Viewer")
            .set_description(format!("창을 열지 못했습니다. 그래픽 드라이버(OpenGL)를 확인하세요.\n\n{}", e))
            .show();
        std::process::exit(1);
    }
}
