use std::path::Path;

use eframe::glow;
use serde_json::{json, Value};

use crate::export::{render_pose, render_pose_raw, render_sheet, SheetOptions};
use crate::recorder::Recorder;
use crate::renderer::GlRenderer;
use crate::spine_wrapper::SpineSkeleton;
use super::cli::{Common, Opts, Report, error_value, path_str, round_to, skin_suffix, stem_of, with_skin_prefix};
use super::loader::{cut_frame, for_each_skeleton, load_skeleton, pick_animation, set_view, skin_variants};

pub(super) fn info_one(data: &Path, atlas: Option<&Path>) -> Result<Value, String> {
    let (sk, atlas) = load_skeleton(data, atlas)?;
    let anims: Vec<Value> = sk
        .animations_with_duration()
        .iter()
        .map(|(n, d)| json!({ "name": n, "duration": round_to(*d, 4) }))
        .collect();
    Ok(json!({
        "input": path_str(data),
        "atlas": path_str(&atlas),
        "pages": sk.get_page_count(),
        "skins": sk.get_skins(),
        "animations": anims,
    }))
}

pub(super) fn run_info(c: &Common) -> Value {
    let mut report = Report::default();
    for data in &c.inputs {
        match info_one(data, c.atlas.as_deref()) {
            Ok(v) => report.results.push(v),
            Err(e) => report.skip(data, &e),
        }
    }
    report.into_value()
}

/// 본체 면적이 가장 큰 시점을 찾는다 (최대 150개 시점 샘플링, 1/30초 간격 이상).
/// 샘플은 알파만 보면 되므로 PMA 복원 없이 분석하고, 고른 프레임만 복원한다.
pub(super) fn find_largest(gl: &glow::Context, renderer: &GlRenderer, sk: &SpineSkeleton, size: (u32, u32), trim: bool, pma: bool) -> (Vec<u8>, f32) {
    let raw_dur = sk.get_duration();
    let dur = if raw_dur.is_finite() && raw_dur > 0.0 { raw_dur } else { 0.0 };
    let step = (dur / 150.0).max(1.0 / 30.0);
    let mut best: Option<(u64, f32, Vec<u8>)> = None;
    let mut t = 0.0f32;
    loop {
        let tt = t.min(dur);
        let px = render_pose_raw(gl, renderer, sk, tt, pma);
        let area = Recorder::analyze_content(size.0, size.1, &px, trim).map(|i| i.area).unwrap_or(0);
        if best.as_ref().is_none_or(|b| area > b.0) {
            best = Some((area, tt, px));
        }
        if t >= dur {
            break;
        }
        t += step;
    }
    let Some((_, tt, mut px)) = best else {
        let mut px = render_pose_raw(gl, renderer, sk, 0.0, pma);
        if pma {
            Recorder::unpremultiply(&mut px);
        }
        return (px, 0.0);
    };
    if pma {
        Recorder::unpremultiply(&mut px);
    }
    (px, tt)
}

pub(super) fn run_frame(gl: &glow::Context, o: &Opts, c: &Common) -> Value {
    // --time 은 초 단위 숫자, 또는 `largest` (애니메이션에서 본체가 가장 큰 프레임을 고른다)
    let largest = o.flags.get("time").is_some_and(|s| s == "largest");
    let time_explicit = o.flags.contains_key("time");
    let time = if largest {
        0.0
    } else {
        match o.num("time", 0.0) {
            Ok(v) => v.max(0.0),
            Err(e) => return error_value(&e),
        }
    };
    let scale = match o.num("scale", 1.0) {
        Ok(v) => v.clamp(0.01, 1.0),
        Err(e) => return error_value(&e),
    };
    let trim = !o.has("keep-shadow");
    let crop = !o.has("no-crop");
    let single_png = c.out.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));

    for_each_skeleton(gl, c, |renderer, data, sk, atlas, report| {
        let prep = pick_animation(sk, c.animation.as_deref())
            .and_then(|a| skin_variants(sk, c.skin.as_deref()).map(|s| (a, s)));
        let (anim, skins) = match prep {
            Ok(v) => v,
            Err(e) => return report.skip(data, &e),
        };
        let stem = Recorder::sanitize(&stem_of(data));

        for skin in &skins {
            let mut one = || -> Result<Value, String> {
                let size = set_view(gl, renderer, sk, &anim, skin.as_deref())?;
                let (px, used_time) = if largest {
                    find_largest(gl, renderer, sk, size, trim, c.pma)
                } else {
                    let raw_dur = sk.get_duration();
                    let dur = if raw_dur.is_finite() && raw_dur > 0.0 { raw_dur } else { 0.0 };
                    let tt = time.min(dur);
                    let px = render_pose(gl, renderer, sk, tt, c.pma);
                    // 시간을 따로 지정하지 않았는데 그 시점이 비어 있으면(예: in_/out_ 연출 첫 프레임) 가장 큰 시점으로 대신한다.
                    if !time_explicit && Recorder::analyze_content(size.0, size.1, &px, trim).is_none() {
                        find_largest(gl, renderer, sk, size, trim, c.pma)
                    } else {
                        (px, tt)
                    }
                };
                let cut = cut_frame(size.0, size.1, px, crop, trim, scale)?
                    .ok_or("이 시점에는 보이는 픽셀이 없습니다.")?;
                let path = if single_png && c.inputs.len() == 1 && skins.len() == 1 {
                    c.out.clone()
                } else {
                    c.out_dir_for(data).join(format!("{}.png", skin_suffix(&stem, skin)))
                };
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| format!("폴더 생성 실패: {}", e))?;
                }
                Recorder::save_png(&path, cut.w, cut.h, &cut.buf)?;
                Ok(json!({
                    "input": path_str(data),
                    "atlas": path_str(atlas),
                    "animation": anim,
                    "skin": skin,
                    "time": round_to(used_time, 3),
                    "output": path_str(&path),
                    "width": cut.w,
                    "height": cut.h,
                    "shadowTrimmed": cut.trimmed,
                }))
            };
            match one() {
                Ok(v) => report.results.push(v),
                Err(e) => report.skip(data, &with_skin_prefix(skin, e)),
            }
        }
    })
}

pub(super) fn run_sheet(gl: &glow::Context, o: &Opts, c: &Common) -> Value {
    let (fps, cols, scale) = match (o.num("fps", 24.0), o.num("cols", 8.0), o.num("scale", 1.0)) {
        (Ok(a), Ok(b), Ok(s)) => (a, b.max(1.0) as u32, s),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return error_value(&e),
    };
    let opts = SheetOptions {
        fps,
        cols,
        scale,
        crop: !o.has("no-sheet-crop"),
        trim_shadow: !o.has("keep-shadow"),
        pma: c.pma,
    };
    let write_json = !o.has("no-json");

    for_each_skeleton(gl, c, |renderer, data, sk, atlas, report| {
        let prep = pick_animation(sk, c.animation.as_deref())
            .and_then(|a| skin_variants(sk, c.skin.as_deref()).map(|s| (a, s)));
        let (anim, skins) = match prep {
            Ok(v) => v,
            Err(e) => return report.skip(data, &e),
        };
        let stem = Recorder::sanitize(&stem_of(data));

        for skin in &skins {
            let mut one = || -> Result<Value, String> {
                set_view(gl, renderer, sk, &anim, skin.as_deref())?;
                let (sheet, info) = render_sheet(gl, renderer, sk, &opts, 0.0)?;
                let base = format!("{}_{}_sheet", skin_suffix(&stem, skin), Recorder::sanitize(&anim));
                let dir = c.out_dir_for(data);
                std::fs::create_dir_all(&dir).map_err(|e| format!("폴더 생성 실패: {}", e))?;
                let png = dir.join(format!("{}.png", base));
                sheet.save(&png)?;
                let json_path = dir.join(format!("{}.json", base));
                if write_json {
                    Recorder::write_bytes_atomic(&json_path, info.json(&format!("{}.png", base)).as_bytes())
                        .map_err(|e| format!("json 저장 실패: {}", e))?;
                }
                Ok(json!({
                    "input": path_str(data),
                    "atlas": path_str(atlas),
                    "animation": anim,
                    "skin": skin,
                    "output": path_str(&png),
                    "metadata": if write_json { Value::String(path_str(&json_path)) } else { Value::Null },
                    "sheetWidth": sheet.width(),
                    "sheetHeight": sheet.height(),
                    "frameWidth": info.cell_w,
                    "frameHeight": info.cell_h,
                    "columns": info.cols,
                    "rows": info.rows,
                    "frameCount": info.count,
                    "fps": info.fps,
                    "duration": info.duration,
                    "scale": info.scale,
                }))
            };
            match one() {
                Ok(v) => report.results.push(v),
                Err(e) => report.skip(data, &with_skin_prefix(skin, e)),
            }
        }
    })
}

/// 후보 프레임을 한꺼번에 뽑는다 (컨택트 시트/시점 고르기용).
/// 애니메이션마다 `--samples` 개 시점(0, d/N, 2d/N, ...)을 크롭해서 `<out>/<스켈레톤>/<애니메이션>__<번호>.png` 로 저장한다.
pub(super) fn run_frames(gl: &glow::Context, o: &Opts, c: &Common) -> Value {
    let scale = match o.num("scale", 1.0) {
        Ok(v) => v.clamp(0.01, 1.0),
        Err(e) => return error_value(&e),
    };
    let samples = match o.num("samples", 5.0) {
        Ok(v) => v.clamp(1.0, 24.0) as u32,
        Err(e) => return error_value(&e),
    };
    let wanted: Option<Vec<String>> = o
        .flags
        .get("animations")
        .map(|s| s.split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect());
    let crop = !o.has("no-crop");
    let trim = !o.has("keep-shadow");

    for_each_skeleton(gl, c, |renderer, data, sk, atlas, report| {
        let skins = match skin_variants(sk, c.skin.as_deref()) {
            Ok(s) => s,
            Err(e) => return report.skip(data, &e),
        };
        let mut anims = sk.get_animations();
        if let Some(w) = &wanted {
            anims.retain(|a| w.contains(a));
        }
        if anims.is_empty() {
            return report.skip(data, "요청한 애니메이션이 없습니다.");
        }
        let stem = Recorder::sanitize(&stem_of(data));

        for skin in &skins {
            let dir = c.out_dir_for(data).join(skin_suffix(&stem, skin));
            if let Err(e) = std::fs::create_dir_all(&dir) {
                report.skip(data, &format!("폴더 생성 실패: {}", e));
                continue;
            }
            let mut anim_values = Vec::new();
            for anim in &anims {
                let size = match set_view(gl, renderer, sk, anim, skin.as_deref()) {
                    Ok(s) => s,
                    Err(e) => {
                        report.skip(data, &with_skin_prefix(skin, format!("[{}] {}", anim, e)));
                        continue;
                    }
                };
                let raw_dur = sk.get_duration();
                let dur = if raw_dur.is_finite() && raw_dur > 0.0 { raw_dur } else { 0.0 };
                let mut frames = Vec::new();
                for i in 0..samples {
                    let t = if samples == 1 { 0.0 } else { dur * i as f32 / samples as f32 };
                    let time_v = round_to(t, 3);
                    let px = render_pose(gl, renderer, sk, t, c.pma);
                    let frame = match cut_frame(size.0, size.1, px, crop, trim, scale) {
                        Ok(None) => json!({ "index": i, "time": time_v, "file": Value::Null, "empty": true }),
                        Ok(Some(cut)) => {
                            let file = dir.join(format!("{}__{}.png", Recorder::sanitize(anim), i));
                            match Recorder::save_png(&file, cut.w, cut.h, &cut.buf) {
                                Ok(()) => json!({ "index": i, "time": time_v, "file": path_str(&file), "width": cut.w, "height": cut.h }),
                                Err(e) => json!({ "index": i, "time": time_v, "file": Value::Null, "error": e }),
                            }
                        }
                        Err(e) => json!({ "index": i, "time": time_v, "file": Value::Null, "error": e }),
                    };
                    frames.push(frame);
                }
                anim_values.push(json!({ "name": anim, "duration": round_to(dur, 3), "frames": frames }));
            }
            report.results.push(json!({
                "input": path_str(data),
                "atlas": path_str(atlas),
                "skin": skin,
                "dir": path_str(&dir),
                "animations": anim_values,
            }));
        }
    })
}
