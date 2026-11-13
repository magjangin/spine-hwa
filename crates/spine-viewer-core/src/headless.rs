//! 창 없이(숨김 창) 스켈레톤을 PNG/시트로 내보내는 헤드리스 CLI.
//! AI/MCP가 `sv-cli.exe` 를 호출해 일괄 렌더할 때 쓴다. 결과는 stdout에 JSON 한 덩어리로 출력한다.
//!
//! 사용법:
//!   sv-cli info   <스켈레톤|폴더> [--atlas <파일>]
//!   sv-cli frame  <스켈레톤|폴더> --out <폴더|파일.png> [--animation A] [--time 초|largest] [--skin 이름|all]
//!                 [--scale 0.5] [--no-crop] [--keep-shadow] [--no-pma] [--atlas <파일>]
//!   sv-cli frames <스켈레톤|폴더> --out <폴더> [--animations a,b] [--samples 5] [--skin 이름|all] [--scale 1.0]
//!                 [--no-crop] [--keep-shadow] [--no-pma] [--atlas <파일>]
//!   sv-cli sheet  <스켈레톤|폴더> --out <폴더> [--animation A] [--skin 이름|all] [--fps 24] [--cols 8]
//!                 [--scale 1.0] [--no-sheet-crop] [--keep-shadow] [--no-json] [--no-pma] [--atlas <파일>]
//!   공통: [--jobs N]  폴더 입력일 때 동시에 돌릴 자식 프로세스 수 (기본: CPU 수, 최대 4)
//!
//! 폴더를 주면 하위 .skel/.json 을 전부 처리한다. 이때 스켈레톤마다 자기 자신을 자식 프로세스로 다시 실행해서
//! 처리한다 (Spine 런타임의 어서션/크래시가 나도 해당 파일만 `skipped` 로 기록하고 나머지는 계속 진행).
//! 자식 프로세스는 `--jobs` 개까지 동시에 돌리고, 결과는 입력 순서대로 합친다.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eframe::{egui, glow};
use serde_json::{json, Value};

use crate::export::{render_pose, render_pose_raw, render_sheet, SheetOptions};
use crate::recorder::Recorder;
use crate::renderer::GlRenderer;
use crate::spine_wrapper::SpineSkeleton;

const BOOL_FLAGS: &[&str] = &["no-crop", "no-pma", "no-sheet-crop", "no-json", "keep-shadow"];
/// 자식 프로세스에 넘기지 않는 (감독 프로세스 전용) 옵션.
const SUPERVISOR_FLAGS: &[&str] = &["root", "jobs"];

#[derive(Clone)]
struct Opts {
    positional: Vec<String>,
    flags: HashMap<String, String>,
    switches: HashSet<String>,
}

impl Opts {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut o = Opts { positional: vec![], flags: HashMap::new(), switches: HashSet::new() };
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.strip_prefix("--") {
                Some(name) if BOOL_FLAGS.contains(&name) => {
                    o.switches.insert(name.to_string());
                }
                Some(name) => {
                    let v = it.next().ok_or_else(|| format!("--{} 값이 없습니다.", name))?;
                    o.flags.insert(name.to_string(), v.clone());
                }
                None => o.positional.push(arg.clone()),
            }
        }
        Ok(o)
    }

    fn num(&self, key: &str, default: f32) -> Result<f32, String> {
        match self.flags.get(key) {
            None => Ok(default),
            Some(v) => v.parse::<f32>().map_err(|_| format!("--{} 는 숫자여야 합니다: {}", key, v)),
        }
    }

    fn has(&self, switch: &str) -> bool {
        self.switches.contains(switch)
    }

    /// 자식 프로세스에 넘길 인자 (입력 경로만 바꾸고 나머지 옵션은 그대로).
    fn child_args(&self, cmd: &str, input: &Path, root: &Path) -> Vec<String> {
        let mut a = vec![cmd.to_string(), input.to_string_lossy().into_owned()];
        for (k, v) in &self.flags {
            if !SUPERVISOR_FLAGS.contains(&k.as_str()) {
                a.push(format!("--{}", k));
                a.push(v.clone());
            }
        }
        for s in &self.switches {
            a.push(format!("--{}", s));
        }
        a.push("--root".to_string());
        a.push(root.to_string_lossy().into_owned());
        a
    }
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn ext_lower(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn stem_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn is_skeleton_file(p: &Path) -> bool {
    matches!(ext_lower(p).as_str(), "skel" | "json")
}

/// 소수 `digits` 자리로 반올림 (JSON 출력용).
fn round_to(v: f32, digits: i32) -> f64 {
    let m = 10f64.powi(digits);
    (v as f64 * m).round() / m
}

/// 파일이면 그대로, 폴더면 하위의 .skel/.json 을 재귀 수집한다 (이름순).
fn collect_inputs(root: &Path) -> Result<Vec<PathBuf>, String> {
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
            if p.is_dir() {
                stack.push(p);
            } else if is_skeleton_file(&p) {
                found.push(p);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// 아틀라스 텍스트에서 리전 이름을 뽑는다 (3.8 형식: 페이지 줄, `key: value` 줄, 이름 줄 + 들여쓴 속성).
fn atlas_region_names(path: &Path) -> Vec<String> {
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
fn skeleton_strings(data: &Path) -> HashSet<String> {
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
fn atlas_candidates(data: &Path) -> Vec<PathBuf> {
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
fn load_skeleton(data: &Path, atlas: Option<&Path>) -> Result<(SpineSkeleton, PathBuf), String> {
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

fn pick_animation(sk: &SpineSkeleton, requested: Option<&str>) -> Result<String, String> {
    let anims = sk.get_animations();
    match requested {
        Some(name) if anims.iter().any(|a| a == name) => Ok(name.to_string()),
        Some(name) => Err(format!("애니메이션 '{}' 없음 (있는 것: {})", name, anims.join(", "))),
        None if anims.iter().any(|a| a == "standby") => Ok("standby".to_string()),
        None => anims.first().cloned().ok_or_else(|| "애니메이션이 없습니다.".to_string()),
    }
}

/// `--skin` 값을 (스킨 이름 또는 None=기본) 목록으로 푼다.
fn skin_variants(sk: &SpineSkeleton, requested: Option<&str>) -> Result<Vec<Option<String>>, String> {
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

fn load_page_textures(gl: &glow::Context, renderer: &mut GlRenderer, sk: &SpineSkeleton) -> Result<(), String> {
    unsafe { renderer.clear_textures(gl) };
    let sizes = unsafe { renderer.load_textures(gl, &sk.page_paths())? };
    for (i, (w, h)) in sizes.iter().enumerate() {
        sk.set_page_texture_size(i as i32, *w, *h);
    }
    Ok(())
}

/// 스킨/애니메이션을 정하고 최대 바운드에 맞춰 FBO와 위치를 맞춘다 (GUI의 `refresh_bounds`와 같은 순서).
fn set_view(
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
struct Cut {
    w: u32,
    h: u32,
    buf: Vec<u8>,
    trimmed: u32,
}

/// FBO 픽셀을 내용 영역으로 자르고(`crop`) `scale` 로 줄인다. 크롭인데 보이는 픽셀이 없으면 None.
fn cut_frame(fw: u32, fh: u32, px: Vec<u8>, crop: bool, trim: bool, scale: f32) -> Result<Option<Cut>, String> {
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

struct Common {
    inputs: Vec<PathBuf>,
    /// 폴더 입력이면 그 폴더 (출력 하위 구조 계산용). 자식 프로세스는 `--root` 로 받는다.
    root: PathBuf,
    out: PathBuf,
    atlas: Option<PathBuf>,
    animation: Option<String>,
    skin: Option<String>,
    pma: bool,
}

impl Common {
    fn from(o: &Opts, need_out: bool) -> Result<Self, String> {
        let input = PathBuf::from(o.positional.get(1).ok_or("입력 경로(스켈레톤 파일 또는 폴더)가 필요합니다.")?);
        let inputs = collect_inputs(&input)?;
        if inputs.is_empty() {
            return Err("스켈레톤(.skel/.json)을 찾지 못했습니다.".to_string());
        }
        let root = o.flags.get("root").map(PathBuf::from).unwrap_or_else(|| input.clone());
        let out = match o.flags.get("out") {
            Some(v) => PathBuf::from(v),
            None if need_out => return Err("--out 이 필요합니다.".to_string()),
            None => PathBuf::new(),
        };
        Ok(Self {
            inputs,
            root,
            out,
            atlas: o.flags.get("atlas").map(PathBuf::from),
            animation: o.flags.get("animation").cloned(),
            skin: o.flags.get("skin").cloned(),
            pma: !o.has("no-pma"),
        })
    }

    /// 입력이 폴더면 하위 구조를 출력 폴더에 그대로 따라간다.
    fn out_dir_for(&self, data: &Path) -> PathBuf {
        if self.root.is_dir() {
            if let Some(rel) = data.parent().and_then(|p| p.strip_prefix(&self.root).ok()) {
                return self.out.join(rel);
            }
        }
        self.out.clone()
    }
}

/// 결과/건너뜀 목록을 모은다.
#[derive(Default)]
struct Report {
    results: Vec<Value>,
    skipped: Vec<Value>,
}

impl Report {
    fn skip(&mut self, input: &Path, reason: &str) {
        self.skipped.push(json!({ "input": path_str(input), "reason": reason }));
    }

    fn into_value(self) -> Value {
        json!({ "ok": true, "count": self.results.len(), "results": self.results, "skipped": self.skipped })
    }
}

fn error_value(msg: &str) -> Value {
    json!({ "ok": false, "error": msg })
}

fn with_skin_prefix(skin: &Option<String>, msg: String) -> String {
    match skin {
        Some(s) => format!("[스킨 {}] {}", s, msg),
        None => msg,
    }
}

fn skin_suffix(stem: &str, skin: &Option<String>) -> String {
    match skin {
        Some(s) => format!("{}__{}", stem, Recorder::sanitize(s)),
        None => stem.to_string(),
    }
}

/// 렌더러를 만들어 `f` 를 돌리고 정리한다. 입력마다 스켈레톤 로드+텍스처 업로드까지 해서 `f` 에 넘긴다.
fn for_each_skeleton(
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

fn info_one(data: &Path, atlas: Option<&Path>) -> Result<Value, String> {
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

fn run_info(c: &Common) -> Value {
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
fn find_largest(gl: &glow::Context, renderer: &GlRenderer, sk: &SpineSkeleton, size: (u32, u32), trim: bool, pma: bool) -> (Vec<u8>, f32) {
    let dur = sk.get_duration();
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
    let (_, tt, mut px) = best.expect("최소 1번은 샘플링한다");
    if pma {
        Recorder::unpremultiply(&mut px);
    }
    (px, tt)
}

fn run_frame(gl: &glow::Context, o: &Opts, c: &Common) -> Value {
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
                    let tt = time.min(sk.get_duration());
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

fn run_sheet(gl: &glow::Context, o: &Opts, c: &Common) -> Value {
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
                    std::fs::write(&json_path, info.json(&format!("{}.png", base)))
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
fn run_frames(gl: &glow::Context, o: &Opts, c: &Common) -> Value {
    let scale = match o.num("scale", 1.0) {
        Ok(v) => v.clamp(0.01, 1.0),
        Err(e) => return error_value(&e),
    };
    let samples = match o.num("samples", 5.0) {
        Ok(v) => (v as u32).clamp(1, 24),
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
                let dur = sk.get_duration();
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

type JobFn = Box<dyn FnOnce(&glow::Context) -> Value>;

/// 숨김 창을 띄워 GL 컨텍스트를 얻고, 첫 프레임에서 작업을 실행한 뒤 창을 닫는다.
struct HeadlessApp {
    job: Option<JobFn>,
    out: Arc<Mutex<Option<Value>>>,
}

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

fn run_with_gl(job: JobFn) -> Value {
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

/// 자식 프로세스 하나의 (results, skipped).
type ChildOutput = (Vec<Value>, Vec<Value>);

/// 자식 프로세스 하나를 돌려 (results, skipped) 를 얻는다.
fn run_child(exe: &Path, args: &[String], data: &Path) -> ChildOutput {
    let mut report = Report::default();
    match Command::new(exe).args(args).output() {
        Err(e) => report.skip(data, &format!("자식 프로세스 실행 실패: {}", e)),
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            // 자식은 마지막 줄에 JSON 한 덩어리를 출력한다.
            let parsed = stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok());
            match parsed {
                Some(v) if v["ok"] == true => {
                    report.results.extend(v["results"].as_array().cloned().unwrap_or_default());
                    report.skipped.extend(v["skipped"].as_array().cloned().unwrap_or_default());
                }
                Some(v) => report.skip(data, v["error"].as_str().unwrap_or("알 수 없는 오류")),
                None => {
                    let err = String::from_utf8_lossy(&out.stderr);
                    let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("출력 없음");
                    report.skip(data, &format!("처리 중 비정상 종료: {}", first.trim()));
                }
            }
        }
    }
    (report.results, report.skipped)
}

/// 폴더 입력: 스켈레톤마다 자식 프로세스로 처리해 크래시를 격리하고, `jobs` 개씩 병렬로 돌려 입력 순서대로 합친다.
fn supervise(cmd: &str, o: &Opts, c: &Common, jobs: usize) -> Value {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return error_value(&format!("실행 파일 경로 오류: {}", e)),
    };
    let slots: Vec<Mutex<Option<ChildOutput>>> = c.inputs.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..jobs.clamp(1, c.inputs.len()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(data) = c.inputs.get(i) else { break };
                let res = run_child(&exe, &o.child_args(cmd, data, &c.root), data);
                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
            });
        }
    });
    let mut report = Report::default();
    for slot in slots {
        if let Some((r, s)) = slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
            report.results.extend(r);
            report.skipped.extend(s);
        }
    }
    report.into_value()
}

fn default_jobs() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 4)
}

const USAGE: &str = "사용법:\n  sv-cli info   <스켈레톤|폴더> [--atlas 파일]\n  sv-cli frame  <스켈레톤|폴더> --out <폴더|파일.png> [--animation A] [--time 초|largest] [--skin 이름|all] [--scale 0.5] [--no-crop] [--keep-shadow] [--no-pma] [--atlas 파일]\n  sv-cli frames <스켈레톤|폴더> --out <폴더> [--animations a,b] [--samples 5] [--skin 이름|all] [--scale 1.0] [--no-crop] [--keep-shadow] [--no-pma] [--atlas 파일]\n  sv-cli sheet  <스켈레톤|폴더> --out <폴더> [--animation A] [--skin 이름|all] [--fps 24] [--cols 8] [--scale 1.0] [--no-sheet-crop] [--keep-shadow] [--no-json] [--no-pma] [--atlas 파일]\n  공통: [--jobs N] 폴더 입력 시 동시 처리 수 (기본 CPU 수, 최대 4)";

/// `args` 는 `std::env::args()` 전체(0번은 실행 파일). 종료 코드를 돌려준다.
pub fn run(args: Vec<String>) -> i32 {
    let rest: Vec<String> = args.into_iter().skip(1).collect();
    let cmd = rest.first().cloned().unwrap_or_default();
    let opts = match Opts::parse(&rest) {
        Ok(o) => o,
        Err(e) => {
            println!("{}", error_value(&e));
            return 1;
        }
    };
    if !matches!(cmd.as_str(), "info" | "frame" | "sheet" | "frames") {
        eprintln!("{}", USAGE);
        println!("{}", error_value("알 수 없는 명령입니다. frame / frames / sheet / info 중 하나를 쓰세요."));
        return 2;
    }
    let jobs = match opts.num("jobs", default_jobs() as f32) {
        Ok(v) => (v as usize).max(1),
        Err(e) => {
            println!("{}", error_value(&e));
            return 1;
        }
    };

    let common = match Common::from(&opts, cmd != "info") {
        Ok(c) => c,
        Err(e) => {
            println!("{}", error_value(&e));
            return 1;
        }
    };

    // 파일이 여럿이면 자식 프로세스로 격리해서 처리한다.
    let value = if common.inputs.len() > 1 {
        supervise(&cmd, &opts, &common, jobs)
    } else {
        match cmd.as_str() {
            "info" => run_info(&common),
            "frame" => run_with_gl(Box::new(move |gl| run_frame(gl, &opts, &common))),
            "frames" => run_with_gl(Box::new(move |gl| run_frames(gl, &opts, &common))),
            _ => run_with_gl(Box::new(move |gl| run_sheet(gl, &opts, &common))),
        }
    };
    println!("{}", value);
    if value["ok"] == true { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn opts_parse_and_child_args_drop_supervisor_flags() {
        let o = Opts::parse(&s(&["frame", "dir", "--out", "o", "--jobs", "3", "--keep-shadow", "--root", "r"])).unwrap();
        assert_eq!(o.positional, s(&["frame", "dir"]));
        assert!(o.has("keep-shadow"));
        assert_eq!(o.num("jobs", 1.0).unwrap(), 3.0);
        let a = o.child_args("frame", Path::new("x.skel"), Path::new("root"));
        assert!(!a.contains(&"--jobs".to_string()));
        assert_eq!(a.iter().filter(|x| *x == "--root").count(), 1);
        assert_eq!(a.last().unwrap(), "root");
        assert!(Opts::parse(&s(&["frame", "--out"])).is_err());
    }

    #[test]
    fn skeleton_strings_include_length_prefixed_names() {
        let dir = std::env::temp_dir().join(format!("sv_strings_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.skel");
        // 길이 바이트 'F'(0x46, 출력 가능) 뒤에 이름이 붙은 경우
        std::fs::write(&p, b"\x00Fbody_01\x01\x02\"x\"\x00\xed\x95\x9c\xea\xb8\x80").unwrap();
        let set = skeleton_strings(&p);
        assert!(set.contains("body_01") && set.contains("Fbody_01") && set.contains("한글"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
