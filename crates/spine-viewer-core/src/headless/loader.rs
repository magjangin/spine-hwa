use std::collections::HashSet;
use std::path::{Path, PathBuf};

use eframe::glow;
use serde_json::Value;

use crate::recorder::Recorder;
use crate::renderer::GlRenderer;
use crate::spine_wrapper::SpineSkeleton;
use super::cli::{Common, Report, error_value, ext_lower, is_skeleton_file, stem_of};

/// 파일이면 그대로, 폴더면 하위의 .skel/.json 을 재귀 수집한다 (이름순).
pub(super) fn collect_inputs(root: &Path) -> Result<Vec<PathBuf>, String> {
    if root.is_file() {
        return Ok(vec![root.to_path_buf()]);
    }
    if !root.is_dir() {
        return Err(format!("경로가 없습니다: {}", root.display()));
    }
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let rd = std::fs::read_dir(&dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() && is_skeleton_file(&p) {
                found.push(p);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// 아틀라스 텍스트에서 리전 이름을 뽑는다 (3.8 형식: 페이지 줄, `key: value` 줄, 이름 줄 + 들여쓴 속성).
pub(super) fn atlas_region_names(path: &Path) -> Vec<String> {
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(_) => return vec![],
    };
    let mut names = Vec::new();
    let mut expect_page = true;
    for line in text.lines() {
        let l = line.trim_end();
        if l.is_empty() {
            expect_page = true;
        } else if expect_page {
            expect_page = false; // 페이지 이미지 파일 줄
        } else if !l.starts_with(char::is_whitespace) && !l.contains(':') {
            names.push(l.to_string());
        }
    }
    names
}

/// 스켈레톤 파일에서 출력 가능한 문자열 조각(길이 접두 바이트가 붙은 경우까지)을 모은다.
pub(super) fn skeleton_strings(data: &Path) -> HashSet<String> {
    let bytes = std::fs::read(data).unwrap_or_default();
    let mut set = HashSet::new();
    let flush = |run: &[u8], set: &mut HashSet<String>| {
        if run.len() >= 2 {
            let s = String::from_utf8_lossy(run).into_owned();
            // 문자열 앞의 길이 바이트가 출력 가능한 문자일 수 있으므로 첫 글자를 뗀 것도 넣는다.
            if let Some((i, _)) = s.char_indices().nth(1) {
                set.insert(s[i..].to_string());
            }
            set.insert(s);
        }
    };
    // UTF-8 연속 바이트(한글 등)도 문자열의 일부로 취급한다.
    let printable = |b: u8| ((0x20..0x7f).contains(&b) && b != b'"') || b >= 0x80;
    for run in bytes.split(|&b| !printable(b)) {
        flush(run, &mut set);
    }
    set
}

/// 같은 폴더의 아틀라스 후보를 "스켈레톤이 쓰는 리전 이름과 얼마나 겹치는지"로 점수 매겨 정렬한다.
/// 겹침이 0인 아틀라스는 시도하지 않는다 (엉뚱한 짝으로 로드하면 Spine 런타임이 어서션으로 죽는다).
pub(super) fn atlas_candidates(data: &Path) -> Vec<PathBuf> {
    let dir = data.parent().unwrap_or_else(|| Path::new("."));
    let stem = stem_of(data);
    let strings = skeleton_strings(data);
    let entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    // 같은 폴더의 다른 스켈레톤 이름. 그 이름의 아틀라스(예: 0107_air_double.atlas)는 그 스켈레톤 전용일 가능성이 높아
    // 리전 이름이 겹쳐도 뒤로 미룬다 (공용 아틀라스 s01_atlas 같은 것이 우선).
    let other_skeletons: HashSet<String> = entries
        .iter()
        .filter(|p| is_skeleton_file(p))
        .map(|p| stem_of(p))
        .filter(|s| *s != stem)
        .collect();
    let mut scored: Vec<(usize, u8, PathBuf)> = entries
        .into_iter()
        .filter(|p| ext_lower(p) == "atlas")
        .filter_map(|p| {
            let score = atlas_region_names(&p).iter().filter(|r| strings.contains(*r)).count();
            if score == 0 {
                return None;
            }
            let atlas_stem = stem_of(&p);
            let name_rank = if atlas_stem == stem {
                0
            } else if other_skeletons.contains(&atlas_stem) {
                3
            } else if stem.starts_with(&atlas_stem) {
                1
            } else {
                2
            };
            Some((score, name_rank, p))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    scored.into_iter().map(|(_, _, p)| p).collect()
}

/// 스켈레톤을 로드한다. 아틀라스가 지정되지 않으면 리전 겹침이 큰 후보부터 시도해 처음 성공한 짝을 쓴다.
pub(super) fn load_skeleton(data: &Path, atlas: Option<&Path>) -> Result<(SpineSkeleton, PathBuf), String> {
    let is_json = ext_lower(data) == "json";
    if let Some(a) = atlas {
        return SpineSkeleton::load(a, data, is_json).map(|s| (s, a.to_path_buf()));
    }
    let candidates = atlas_candidates(data);
    if candidates.is_empty() {
        return Err("리전 이름이 겹치는 .atlas 를 같은 폴더에서 찾지 못했습니다 (--atlas 로 직접 지정하세요).".to_string());
    }
    let mut last_err = String::new();
    for c in &candidates {
        match SpineSkeleton::load(c, data, is_json) {
            Ok(s) => return Ok((s, c.clone())),
            Err(e) => last_err = e,
        }
    }
    Err(format!("맞는 아틀라스를 찾지 못했습니다 (후보 {}개, 마지막 오류: {})", candidates.len(), last_err))
}

pub(super) fn pick_animation(sk: &SpineSkeleton, requested: Option<&str>) -> Result<String, String> {
    let anims = sk.get_animations();
    match requested {
        Some(name) if anims.iter().any(|a| a == name) => Ok(name.to_string()),
        Some(name) => Err(format!("애니메이션 '{}' 없음 (있는 것: {})", name, anims.join(", "))),
        None if anims.iter().any(|a| a == "standby") => Ok("standby".to_string()),
        None => anims.first().cloned().ok_or_else(|| "애니메이션이 없습니다.".to_string()),
    }
}

/// `--skin` 값을 (스킨 이름 또는 None=기본) 목록으로 푼다.
pub(super) fn skin_variants(sk: &SpineSkeleton, requested: Option<&str>) -> Result<Vec<Option<String>>, String> {
    let skins = sk.get_skins();
    match requested {
        None => Ok(vec![None]),
        Some("all") => {
            let extra: Vec<Option<String>> = skins.into_iter().filter(|s| s != "default").map(Some).collect();
            Ok(if extra.is_empty() { vec![None] } else { extra })
        }
        Some(name) if skins.iter().any(|s| s == name) => Ok(vec![Some(name.to_string())]),
        Some(name) => Err(format!("스킨 '{}' 없음 (있는 것: {})", name, skins.join(", "))),
    }
}

pub(super) fn load_page_textures(gl: &glow::Context, renderer: &mut GlRenderer, sk: &SpineSkeleton) -> Result<(), String> {
    unsafe { renderer.clear_textures(gl) };
    let sizes = unsafe { renderer.load_textures(gl, &sk.page_paths())? };
    for (i, (w, h)) in sizes.iter().enumerate() {
        sk.set_page_texture_size(i as i32, *w, *h);
    }
    Ok(())
}

/// 스킨/애니메이션을 정하고 최대 바운드에 맞춰 FBO와 위치를 맞춘다 (GUI의 `refresh_bounds`와 같은 순서).
pub(super) fn set_view(
    gl: &glow::Context,
    renderer: &mut GlRenderer,
    sk: &SpineSkeleton,
    anim: &str,
    skin: Option<&str>,
) -> Result<(u32, u32), String> {
    if let Some(s) = skin {
        if !sk.set_skin(s) {
            return Err(format!("스킨 '{}' 적용 실패", s));
        }
    }
    let b = sk.compute_max_bounds(anim, 0.016)?;
    if !b.x.is_finite() || !b.y.is_finite() || !b.width.is_finite() || !b.height.is_finite() {
        return Err("바운드 계산 결과가 유효한 숫자가 아닙니다.".to_string());
    }
    let (w, h) = ((b.width.ceil() as i32).max(1), (b.height.ceil() as i32).max(1));
    if w > 16384 || h > 16384 {
        return Err(format!("바운드가 너무 큽니다: {}x{}", w, h));
    }
    sk.set_position(-b.x, -b.y);
    sk.set_animation(anim, false);
    sk.set_time(0.0);
    unsafe { renderer.resize_render_texture(gl, w, h)? };
    Ok((w as u32, h as u32))
}

/// 크롭(선택)과 축소를 적용한 결과 이미지.
pub(super) struct Cut {
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) buf: Vec<u8>,
    pub(super) trimmed: u32,
}

/// FBO 픽셀을 내용 영역으로 자르고(`crop`) `scale` 로 줄인다. 크롭인데 보이는 픽셀이 없으면 None.
pub(super) fn cut_frame(fw: u32, fh: u32, px: Vec<u8>, crop: bool, trim: bool, scale: f32) -> Result<Option<Cut>, String> {
    let (w, h, buf, trimmed) = if crop {
        let Some(info) = Recorder::analyze_content(fw, fh, &px, trim) else { return Ok(None) };
        let r = info.rect;
        (r.2 - r.0 + 1, r.3 - r.1 + 1, Recorder::crop_rect(fw, &px, r), info.trimmed)
    } else {
        (fw, fh, px, 0)
    };
    let (w, h, buf) = Recorder::downscale(w, h, buf, scale)?;
    Ok(Some(Cut { w, h, buf, trimmed }))
}

/// 렌더러를 만들어 `f` 를 돌리고 정리한다. 입력마다 스켈레톤 로드+텍스처 업로드까지 해서 `f` 에 넘긴다.
pub(super) fn for_each_skeleton(
    gl: &glow::Context,
    c: &Common,
    mut f: impl FnMut(&mut GlRenderer, &Path, &SpineSkeleton, &Path, &mut Report),
) -> Value {
    let mut renderer = match unsafe { GlRenderer::new(gl) } {
        Ok(r) => r,
        Err(e) => return error_value(&format!("렌더러 초기화 실패: {}", e)),
    };
    let mut report = Report::default();
    for data in &c.inputs {
        let loaded = load_skeleton(data, c.atlas.as_deref())
            .and_then(|(sk, atlas)| load_page_textures(gl, &mut renderer, &sk).map(|_| (sk, atlas)));
        match loaded {
            Ok((sk, atlas)) => f(&mut renderer, data, &sk, &atlas, &mut report),
            Err(e) => report.skip(data, &e),
        }
    }
    unsafe { renderer.destroy(gl) };
    report.into_value()
}
