use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::recorder::Recorder;
use super::loader::collect_inputs;

const BOOL_FLAGS: &[&str] = &["no-crop", "no-pma", "no-sheet-crop", "no-json", "keep-shadow", "batch"];
/// 자식 프로세스에 넘기지 않는 (감독 프로세스 전용) 옵션.
const SUPERVISOR_FLAGS: &[&str] = &["root", "jobs"];

#[derive(Clone)]
pub(super) struct Opts {
    pub(super) positional: Vec<String>,
    pub(super) flags: HashMap<String, String>,
    pub(super) switches: HashSet<String>,
}

impl Opts {
    pub(super) fn parse(args: &[String]) -> Result<Self, String> {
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

    pub(super) fn num(&self, key: &str, default: f32) -> Result<f32, String> {
        match self.flags.get(key) {
            None => Ok(default),
            Some(v) => {
                let parsed = v
                    .parse::<f32>()
                    .map_err(|_| format!("--{} 는 숫자여야 합니다: {}", key, v))?;
                if !parsed.is_finite() {
                    return Err(format!("--{} 는 유한한 숫자여야 합니다: {}", key, v));
                }
                Ok(parsed)
            }
        }
    }

    pub(super) fn has(&self, switch: &str) -> bool {
        self.switches.contains(switch)
    }

    /// 자식 프로세스에 넘길 인자 (입력 경로만 바꾸고 나머지 옵션은 그대로).
    pub(super) fn child_args(&self, cmd: &str, input: &Path, root: &Path) -> Vec<String> {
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

pub(super) fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

pub(super) fn ext_lower(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

pub(super) fn stem_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub(super) fn is_skeleton_file(p: &Path) -> bool {
    matches!(ext_lower(p).as_str(), "skel" | "json")
}

/// 소수 `digits` 자리로 반올림 (JSON 출력용).
pub(super) fn round_to(v: f32, digits: i32) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let m = 10f64.powi(digits);
    (v as f64 * m).round() / m
}

#[derive(Clone)]
pub(super) struct Common {
    pub(super) inputs: Vec<PathBuf>,
    /// 폴더 입력이면 그 폴더 (출력 하위 구조 계산용). 자식 프로세스는 `--root` 로 받는다.
    pub(super) root: PathBuf,
    pub(super) out: PathBuf,
    pub(super) atlas: Option<PathBuf>,
    pub(super) animation: Option<String>,
    pub(super) skin: Option<String>,
    pub(super) pma: bool,
}

impl Common {
    pub(super) fn from(o: &Opts, need_out: bool) -> Result<Self, String> {
        let input = PathBuf::from(o.positional.get(1).ok_or("입력 경로(스켈레톤 파일 또는 폴더)가 필요합니다.")?);
        let inputs = collect_inputs(&input)?;
        Self::with_inputs(o, need_out, input, inputs)
    }

    /// 입력 목록을 직접 준다 (`--batch` 자식: 감독 프로세스가 stdin으로 넘긴 목록).
    pub(super) fn with_inputs(o: &Opts, need_out: bool, input: PathBuf, inputs: Vec<PathBuf>) -> Result<Self, String> {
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
    pub(super) fn out_dir_for(&self, data: &Path) -> PathBuf {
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
pub(super) struct Report {
    pub(super) results: Vec<Value>,
    pub(super) skipped: Vec<Value>,
}

impl Report {
    pub(super) fn skip(&mut self, input: &Path, reason: &str) {
        self.skipped.push(json!({ "input": path_str(input), "reason": reason }));
    }

    pub(super) fn into_value(self) -> Value {
        json!({ "ok": true, "count": self.results.len(), "results": self.results, "skipped": self.skipped })
    }
}

pub(super) fn error_value(msg: &str) -> Value {
    json!({ "ok": false, "error": msg })
}

pub(super) fn with_skin_prefix(skin: &Option<String>, msg: String) -> String {
    match skin {
        Some(s) => format!("[스킨 {}] {}", s, msg),
        None => msg,
    }
}

pub(super) fn skin_suffix(stem: &str, skin: &Option<String>) -> String {
    match skin {
        Some(s) => format!("{}__{}", stem, Recorder::sanitize(s)),
        None => stem.to_string(),
    }
}
