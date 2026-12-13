use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use serde_json::Value;

use super::cli::{Common, Opts, Report, error_value};

/// 입력 하나의 처리 결과 (results, skipped).
pub(super) type ChildOutput = (Vec<Value>, Vec<Value>);

/// 단일 입력 결과 envelope 를 (results, skipped) 로 푼다.
pub(super) fn split_envelope(v: &Value, data: &Path) -> ChildOutput {
    if v["ok"] == true {
        (
            v["results"].as_array().cloned().unwrap_or_default(),
            v["skipped"].as_array().cloned().unwrap_or_default(),
        )
    } else {
        let mut report = Report::default();
        report.skip(data, v["error"].as_str().unwrap_or("알 수 없는 오류"));
        (report.results, report.skipped)
    }
}

pub(super) fn skipped_only(data: &Path, reason: &str) -> ChildOutput {
    let mut report = Report::default();
    report.skip(data, reason);
    (report.results, report.skipped)
}

pub(super) fn child_command(exe: &Path) -> Command {
    let mut command = Command::new(exe);
    #[cfg(windows)]
    {
        // 부모에 콘솔이 있으면(터미널, MCP의 CREATE_NO_WINDOW 콘솔 등) 자식은 그것을 물려받아 창이 생기지 않는다.
        // 콘솔이 아예 없는 부모(GUI 프로그램 등)에서만 자식마다 콘솔 창이 새로 뜨므로 그때만 막는다.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let has_console = unsafe { windows_sys::Win32::System::Console::GetConsoleCP() } != 0;
        if !has_console {
            command.creation_flags(CREATE_NO_WINDOW);
        }
    }
    command
}

/// 자식 프로세스 하나에 `items` 를 한꺼번에 맡긴다 (GL 초기화는 자식당 한 번).
/// 자식은 입력마다 한 줄씩 결과를 내보내므로, 도중에 죽으면(런타임 어서션 등) 결과가 없는 첫 입력을 원인으로
/// 건너뛰고 나머지는 새 자식으로 이어서 처리한다.
pub(super) fn run_batch_worker(exe: &Path, args: &[String], inputs: &[PathBuf], items: &[usize]) -> Vec<(usize, ChildOutput)> {
    let mut done = Vec::with_capacity(items.len());
    let mut pending: Vec<usize> = items.to_vec();
    while !pending.is_empty() {
        let spawned = child_command(exe)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                let reason = format!("자식 프로세스 실행 실패: {}", e);
                done.extend(pending.iter().map(|&i| (i, skipped_only(&inputs[i], &reason))));
                break;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let list: String = pending.iter().map(|&i| format!("{}\n", inputs[i].to_string_lossy())).collect();
            let _ = stdin.write_all(list.as_bytes());
        }
        let stderr_reader = child.stderr.take().map(|mut e| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = e.read_to_end(&mut buf);
                String::from_utf8_lossy(&buf).into_owned()
            })
        });
        let mut finished = 0usize;
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(line.trim()) else { continue };
                let Some(k) = v["batchIndex"].as_u64().map(|k| k as usize) else { continue };
                if k == finished && k < pending.len() {
                    let i = pending[k];
                    done.push((i, split_envelope(&v["value"], &inputs[i])));
                    finished += 1;
                }
            }
        }
        let _ = child.wait();
        let err = stderr_reader.and_then(|h| h.join().ok()).unwrap_or_default();
        if finished >= pending.len() {
            break;
        }
        let crashed = pending[finished];
        let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("출력 없음");
        done.push((crashed, skipped_only(&inputs[crashed], &format!("처리 중 비정상 종료: {}", first.trim()))));
        pending.drain(..=finished);
    }
    done
}

/// 폴더 입력: 입력을 `jobs` 개 자식 프로세스에 나눠 맡겨(크래시 격리) 병렬로 처리하고 입력 순서대로 합친다.
pub(super) fn supervise(cmd: &str, o: &Opts, c: &Common, jobs: usize) -> Value {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return error_value(&format!("실행 파일 경로 오류: {}", e)),
    };
    let mut args = o.child_args(cmd, &c.root, &c.root);
    args.push("--batch".to_string());
    let workers = jobs.clamp(1, c.inputs.len());
    let slots: Vec<Mutex<Option<ChildOutput>>> = c.inputs.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for w in 0..workers {
            let (exe, args, slots) = (&exe, &args, &slots);
            // 이름순 입력을 번갈아 나눠 각 자식의 작업량을 비슷하게 맞춘다.
            let items: Vec<usize> = (w..c.inputs.len()).step_by(workers).collect();
            scope.spawn(move || {
                for (i, out) in run_batch_worker(exe, args, &c.inputs, &items) {
                    *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(out);
                }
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
