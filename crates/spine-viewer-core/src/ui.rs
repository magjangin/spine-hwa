use egui::{Ui, Slider, DragValue, ProgressBar, Button, ComboBox, ScrollArea};
use crate::state::AppState;

/// 사이드바에서 이번 프레임에 일어난 조작. 앱이 프레임마다 한 번 반영한다.
#[derive(Default)]
pub struct UiAction {
    pub animation_changed: Option<String>,
    pub skin_changed: Option<String>,
    pub start_recording: bool,
    pub stop_recording: bool,
    pub time_changed: Option<f32>,
    pub open_requested: bool,
    pub reset_view: bool,
    pub save_frame: bool,
    pub save_sheet: bool,
}

/// NFC 정규화 후 소문자 변환 (NFD 한글/일본어 파일명·애니메이션 이름 검색 일치 보장).
pub fn normalize_nfc_lower(s: &str) -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{NormalizeString, NormalizationC};
        let utf16: Vec<u16> = s.encode_utf16().collect();
        if utf16.is_empty() {
            return String::new();
        }
        let est = unsafe {
            NormalizeString(
                NormalizationC,
                utf16.as_ptr(),
                utf16.len() as i32,
                std::ptr::null_mut(),
                0,
            )
        };
        if est > 0 {
            let mut buf = vec![0u16; est as usize];
            let len = unsafe {
                NormalizeString(
                    NormalizationC,
                    utf16.as_ptr(),
                    utf16.len() as i32,
                    buf.as_mut_ptr(),
                    buf.len() as i32,
                )
            };
            if len > 0 {
                buf.truncate(len as usize);
                return String::from_utf16_lossy(&buf).to_lowercase();
            }
        }
    }
    s.to_lowercase()
}

/// 검색어(`query`)가 NFC 정규화·대소문자 무시 기준으로 `candidate`에 포함되는지 판별한다.
/// 매 프레임 Windows `NormalizeString` FFI를 반복 호출하지 않도록 후보 문자열의 정규화 결과를 캐시한다.
fn matches_filter(candidate: &str, normalized_query: &str) -> bool {
    if normalized_query.is_empty() {
        return true;
    }
    use std::cell::RefCell;
    use std::collections::HashMap;
    const MAX_CACHE_ENTRIES: usize = 4096;
    thread_local! {
        static NORM_CACHE: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    }
    NORM_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(norm) = map.get(candidate) {
            return norm.contains(normalized_query);
        }
        let norm = normalize_nfc_lower(candidate);
        let hit = norm.contains(normalized_query);
        if map.len() >= MAX_CACHE_ENTRIES {
            map.clear();
        }
        map.insert(candidate.to_owned(), norm);
        hit
    })
}

pub fn render_sidebar_ui(ui: &mut Ui, state: &mut AppState, duration: f32) -> UiAction {
    let mut action = UiAction::default();

    ScrollArea::vertical().show(ui, |ui| {
        ui.add_space(4.0);

        // 1. 파일 열기 버튼
        if !state.is_recording {
            let open_btn = Button::new("스켈레톤 파일 열기...").min_size(egui::vec2(ui.available_width(), 32.0));
            if ui.add(open_btn).clicked() {
                action.open_requested = true;
            }
            ui.add_space(8.0);
            ui.separator();
        }

        // 2. 애니메이션 제어 섹션
        ui.heading("애니메이션 제어");
        ui.add_space(4.0);

        if !state.is_recording {
            // 재생 / 정지 버튼 모음
            ui.horizontal_wrapped(|ui| {
                let play_pause_text = if state.paused { "재생" } else { "일시정지" };
                if ui.button(play_pause_text).clicked() {
                    state.paused = !state.paused;
                }
                if ui.button("정지").clicked() {
                    state.paused = true;
                    state.time = 0.0;
                    action.time_changed = Some(0.0);
                }
                if ui.button("처음으로").clicked() {
                    state.time = 0.0;
                    action.time_changed = Some(0.0);
                }
                if ui.button("-1프레임").clicked() {
                    state.paused = true;
                    let new_t = (state.time - 1.0 / 60.0).max(0.0);
                    state.time = new_t;
                    action.time_changed = Some(new_t);
                }
                if ui.button("+1프레임").clicked() {
                    state.paused = true;
                    let max_dur = duration.max(0.001);
                    let new_t = (state.time + 1.0 / 60.0).min(max_dur);
                    state.time = new_t;
                    action.time_changed = Some(new_t);
                }
            });

            ui.add_space(6.0);

            // 시간 슬라이더
            let max_dur = duration.max(0.001);
            ui.horizontal(|ui| {
                let slider_resp = ui.add(
                    Slider::new(&mut state.time, 0.0..=max_dur)
                        .text("시간")
                        .clamping(egui::SliderClamping::Always)
                        .max_decimals(2),
                );
                if slider_resp.changed() {
                    action.time_changed = Some(state.time);
                }
            });
            ui.label(format!("현재: {:.2}s / 전체: {:.2}s", state.time, duration));

            // 재생 속도
            ui.horizontal(|ui| {
                ui.label("속도");
                ui.add(
                    DragValue::new(&mut state.timescale)
                        .speed(0.05)
                        .range(0.0..=3.0)
                        .max_decimals(2),
                );
                if ui.button("1.0x").clicked() {
                    state.timescale = 1.0;
                }
                if ui.button("0.5x").clicked() {
                    state.timescale = 0.5;
                }
            });

            ui.checkbox(&mut state.loop_, "반복 재생 (Loop)");

            ui.add_space(8.0);
            ui.separator();

            // 3. 모델 및 뷰 설정 섹션
            ui.heading("모델 및 뷰 설정");
            ui.add_space(4.0);

            // 애니메이션 선택
            ui.label("애니메이션");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.anim_filter)
                        .hint_text("애니메이션 검색...")
                        .desired_width(ui.available_width() - 28.0),
                );
                if ui.add_enabled(!state.anim_filter.is_empty(), Button::new("×")).clicked() {
                    state.anim_filter.clear();
                }
            });
            let anim_query = normalize_nfc_lower(state.anim_filter.trim());
            let mut anim_matches = 0usize;
            ComboBox::from_id_salt("anim_combo")
                .selected_text(&state.current_animation)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for anim in &state.animations {
                        if !matches_filter(anim, &anim_query) {
                            continue;
                        }
                        anim_matches += 1;
                        let is_selected = state.current_animation == *anim;
                        if ui.selectable_value(&mut state.current_animation, anim.clone(), anim).clicked() && !is_selected {
                            action.animation_changed = Some(anim.clone());
                        }
                    }
                    if anim_matches == 0 {
                        ui.label("일치하는 애니메이션 없음");
                    }
                });

            // 스킨 선택
            ui.add_space(4.0);
            ui.label("스킨");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.skin_filter)
                        .hint_text("스킨 검색...")
                        .desired_width(ui.available_width() - 28.0),
                );
                if ui.add_enabled(!state.skin_filter.is_empty(), Button::new("×")).clicked() {
                    state.skin_filter.clear();
                }
            });
            let skin_query = normalize_nfc_lower(state.skin_filter.trim());
            let mut skin_matches = 0usize;
            ComboBox::from_id_salt("skin_combo")
                .selected_text(&state.current_skin)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for skin in &state.skins {
                        if !matches_filter(skin, &skin_query) {
                            continue;
                        }
                        skin_matches += 1;
                        let is_selected = state.current_skin == *skin;
                        if ui.selectable_value(&mut state.current_skin, skin.clone(), skin).clicked() && !is_selected {
                            action.skin_changed = Some(skin.clone());
                        }
                    }
                    if skin_matches == 0 {
                        ui.label("일치하는 스킨 없음");
                    }
                });

            ui.add_space(6.0);
            ui.checkbox(&mut state.draw_border, "외곽 테두리 표시 (Border)");
            ui.checkbox(&mut state.use_premultiply_alpha, "PMA (알파 미리 곱하기)");

            ui.add_space(4.0);
            let tex_w = state.texture_size.0;
            let tex_h = state.texture_size.1;
            let (bx, by) = state.base_position;
            let min_x = (-0.5 * tex_w).min(bx - 0.5 * tex_w);
            let max_x = (1.5 * tex_w).max(bx + 1.5 * tex_w);
            let min_y = (-0.5 * tex_h).min(by - 0.5 * tex_h);
            let max_y = (1.5 * tex_h).max(by + 1.5 * tex_h);

            ui.add(
                Slider::new(&mut state.position.0, min_x..=max_x)
                    .text("위치 X")
                    .clamping(egui::SliderClamping::Always),
            );
            ui.add(
                Slider::new(&mut state.position.1, min_y..=max_y)
                    .text("위치 Y")
                    .clamping(egui::SliderClamping::Always),
            );

            ui.horizontal(|ui| {
                ui.label("배율(줌)");
                ui.add(
                    DragValue::new(&mut state.zoom)
                        .speed(0.05)
                        .range(0.05..=3.0)
                        .max_decimals(2),
                );
                if ui.button("100%").clicked() {
                    state.zoom = 1.0;
                }
                if ui.button("중앙 정렬").clicked() {
                    action.reset_view = true;
                }
            });

            ui.add_space(8.0);
            ui.separator();

            // 3-1. 현재 프레임 저장 섹션 (저장 폴더는 아래 녹화 섹션과 공유)
            ui.heading("현재 프레임 저장");
            ui.add_space(4.0);
            ui.checkbox(&mut state.export_crop, "내용에 맞춰 자르기 (해제 시 최대 바운드 크기)");
            let save_label = if state.is_exporting {
                "저장 중...".to_string()
            } else {
                format!("{:.2}s 시점 PNG로 저장", state.time)
            };
            let save_btn = Button::new(save_label)
                .min_size(egui::vec2(ui.available_width(), 30.0));
            if ui.add_enabled(!state.is_exporting, save_btn).clicked() {
                action.save_frame = true;
            }
            if let Some(msg) = &state.export_status {
                ui.label(msg);
            }

            ui.add_space(8.0);
            ui.separator();

            // 3-2. 애니메이션 시트 (현재 애니메이션 전 구간을 격자 PNG 한 장으로)
            ui.heading("애니메이션 시트");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("FPS");
                ui.add(DragValue::new(&mut state.sheet_fps).speed(1.0).range(1.0..=60.0).max_decimals(2));
                ui.label("열 수");
                ui.add(DragValue::new(&mut state.sheet_cols).speed(0.2).range(1..=64));
            });
            ui.horizontal(|ui| {
                ui.label("배율");
                ui.add(DragValue::new(&mut state.sheet_scale).speed(0.02).range(0.05..=1.0).max_decimals(2));
                ui.label("(한계 초과 시 자동 축소)");
            });
            ui.checkbox(&mut state.sheet_crop, "셀을 내용에 맞춰 줄이기 (전 프레임 합집합)");
            ui.checkbox(&mut state.sheet_json, "메타데이터(.json) 함께 저장");
            let sheet_label = if state.is_exporting { "저장 중..." } else { "시트 PNG로 저장" };
            let sheet_btn = Button::new(sheet_label)
                .min_size(egui::vec2(ui.available_width(), 30.0));
            if ui.add_enabled(!state.is_exporting, sheet_btn).clicked() {
                action.save_sheet = true;
            }
            if let Some(msg) = &state.sheet_status {
                ui.label(msg);
            }

            ui.add_space(8.0);
            ui.separator();
        }

        // 4. PNG 시퀀스 녹화 섹션
        ui.heading("PNG 시퀀스 녹화");
        ui.add_space(4.0);

        if !state.is_recording {
            let btn = Button::new("녹화 시작").min_size(egui::vec2(ui.available_width(), 30.0));
            if ui.add(btn).clicked() {
                action.start_recording = true;
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("FPS");
                ui.add(
                    DragValue::new(&mut state.recording_fps)
                        .speed(1.0)
                        .range(0.01..=60.0)
                        .max_decimals(2),
                );
            });

            ui.horizontal(|ui| {
                ui.label("해상도 배율");
                ui.add(
                    DragValue::new(&mut state.render_scale)
                        .speed(0.05)
                        .range(0.01..=3.0)
                        .max_decimals(2),
                );
            });

            ui.add_space(2.0);
            ui.label("저장 폴더");
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut state.recording_path);
                if ui.button("찾기...").clicked() {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        state.recording_path = folder.to_string_lossy().into_owned();
                    }
                }
            });
        } else {
            let btn = Button::new("녹화 중지").min_size(egui::vec2(ui.available_width(), 30.0));
            if ui.add(btn).clicked() {
                action.stop_recording = true;
            }

            let progress = if duration > 0.0 {
                (state.time / duration).clamp(0.0, 1.0)
            } else {
                0.0
            };
            ui.add_space(4.0);
            ui.add(ProgressBar::new(progress).show_percentage());
            ui.label(format!("저장된 프레임: {}", state.current_recording_frame));
        }

        ui.add_space(10.0);
    });

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_matches_case_insensitively_and_nfc_on_windows() {
        assert!(matches_filter("Idle_Main", &normalize_nfc_lower("idle")));
        assert!(matches_filter("Walk", ""));
        assert!(!matches_filter("Walk", &normalize_nfc_lower("jump")));
        #[cfg(windows)]
        {
            // NFD "가나" -> NFC "가나"
            let nfd = "\u{1100}\u{1161}\u{1102}\u{1161}";
            assert!(matches_filter(nfd, &normalize_nfc_lower("가나")));
            assert!(matches_filter("가나", &normalize_nfc_lower(nfd)));
        }
    }
}
