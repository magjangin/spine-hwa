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
//! 폴더를 주면 하위 .skel/.json 을 전부 처리한다. 이때 입력을 `--jobs` 개 자식 프로세스(자기 자신, `--batch`)에
//! 나눠 맡긴다. 자식은 GL 컨텍스트를 한 번만 만들고 맡은 입력을 차례로 처리하며 입력마다 한 줄씩 결과를 낸다.
//! Spine 런타임의 어서션/크래시로 자식이 죽으면 그 입력만 `skipped` 로 기록하고 나머지는 새 자식으로 이어서 처리한다.
//! 결과는 입력 순서대로 합친다. GL은 화면에 창을 띄우지 않는 오프스크린 컨텍스트를 쓴다 (`offscreen_gl`).


mod batch;
mod cli;
mod commands;
mod gl_runner;
mod loader;

use std::io::{Read, Write};
use std::path::PathBuf;

use eframe::glow;
use serde_json::{json, Value};

use batch::supervise;
use cli::{Common, Opts, error_value};
use commands::{run_frame, run_frames, run_info, run_sheet};
use gl_runner::run_with_gl;

/// 단일 입력 처리 (GL이 필요한 명령은 `gl` 사용).
fn run_one(cmd: &str, gl: Option<&glow::Context>, o: &Opts, c: &Common) -> Value {
    match (cmd, gl) {
        ("info", _) => run_info(c),
        ("frame", Some(gl)) => run_frame(gl, o, c),
        ("frames", Some(gl)) => run_frames(gl, o, c),
        ("sheet", Some(gl)) => run_sheet(gl, o, c),
        _ => error_value("GL 컨텍스트가 없습니다."),
    }
}

/// `--batch` 자식: stdin의 입력 목록을 GL 컨텍스트 하나로 차례로 처리하며 입력마다 한 줄씩 결과를 낸다.
fn run_batch_child(cmd: String, o: Opts, c: Common) -> Value {
    let emit = |k: usize, v: Value| {
        println!("{}", json!({ "batchIndex": k, "value": v }));
        let _ = std::io::stdout().flush();
    };
    let is_info = cmd == "info";
    let each = move |gl: Option<&glow::Context>| {
        for (k, data) in c.inputs.iter().enumerate() {
            let one = Common { inputs: vec![data.clone()], ..c.clone() };
            emit(k, run_one(&cmd, gl, &o, &one));
        }
        json!({ "ok": true, "batchDone": true })
    };
    if is_info {
        each(None)
    } else {
        run_with_gl(Box::new(move |gl| each(Some(gl))))
    }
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
        Ok(v) => v.clamp(1.0, 32.0) as usize,
        Err(e) => {
            println!("{}", error_value(&e));
            return 1;
        }
    };

    let need_out = cmd != "info";
    let common = if opts.has("batch") {
        let mut list = String::new();
        let _ = std::io::stdin().read_to_string(&mut list);
        let inputs: Vec<PathBuf> = list.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).collect();
        let root = PathBuf::from(opts.positional.get(1).cloned().unwrap_or_default());
        Common::with_inputs(&opts, need_out, root, inputs)
    } else {
        Common::from(&opts, need_out)
    };
    let common = match common {
        Ok(c) => c,
        Err(e) => {
            println!("{}", error_value(&e));
            return 1;
        }
    };

    // 파일이 여럿이면 자식 프로세스로 격리해서 처리한다.
    let value = if opts.has("batch") {
        run_batch_child(cmd, opts, common)
    } else if common.inputs.len() > 1 {
        supervise(&cmd, &opts, &common, jobs)
    } else if cmd == "info" {
        run_info(&common)
    } else {
        run_with_gl(Box::new(move |gl| run_one(&cmd, Some(gl), &opts, &common)))
    };
    println!("{}", value);
    if value["ok"] == true { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use super::cli::Opts;
    use super::loader::skeleton_strings;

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
        let bad = Opts::parse(&s(&["frame", "dir", "--scale", "NaN", "--fps", "inf"])).unwrap();
        assert!(bad.num("scale", 1.0).is_err());
        assert!(bad.num("fps", 24.0).is_err());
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
