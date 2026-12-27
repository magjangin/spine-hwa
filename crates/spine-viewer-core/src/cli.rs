use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct CliArgs {
    pub atlas_path: PathBuf,
    pub data_path: PathBuf,
    pub is_json: bool,
}

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn is_data_ext(ext: &str) -> bool {
    ext == "skel" || ext == "json"
}

/// 선택/드롭된 파일들로부터 atlas + 데이터(.skel/.json) 쌍을 결정한다.
/// 한쪽만 주어지면 같은 폴더의 같은 이름(확장자만 다른) 파일을 찾는다.
pub fn resolve_paths(paths: &[PathBuf]) -> Result<CliArgs, String> {
    let mut atlas = paths.iter().find(|p| ext_of(p) == "atlas").cloned();
    let mut data = paths.iter().find(|p| is_data_ext(&ext_of(p))).cloned();

    if atlas.is_none() {
        if let Some(d) = &data {
            let cand = d.with_extension("atlas");
            if cand.is_file() {
                atlas = Some(cand);
            }
        }
    }
    if data.is_none() {
        if let Some(a) = &atlas {
            data = ["skel", "json"]
                .iter()
                .map(|e| a.with_extension(e))
                .find(|c| c.is_file());
        }
    }

    match (atlas, data) {
        (Some(atlas_path), Some(data_path)) => {
            let is_json = ext_of(&data_path) == "json";
            Ok(CliArgs { atlas_path, data_path, is_json })
        }
        (None, Some(_)) => Err("아틀라스(.atlas) 파일을 찾지 못했습니다. .skel/.json 과 함께 .atlas 를 선택하세요.".to_string()),
        (Some(_), None) => Err("스켈레톤 데이터(.skel/.json)를 찾지 못했습니다. .atlas 와 함께 .skel/.json 을 선택하세요.".to_string()),
        (None, None) => Err(".skel/.json 파일과 짝 .atlas 파일을 선택하세요.".to_string()),
    }
}

impl CliArgs {
    /// 인자가 없으면 `Ok(None)` (빈 창으로 시작해 앱 안에서 파일을 연다).
    pub fn parse(args: &[String]) -> Result<Option<Self>, String> {
        let bin_name = args.first().map(String::as_str).unwrap_or("sv-3.8.exe");

        if args.len() == 1 {
            return Ok(None);
        }

        if args.len() == 2 {
            // exe 위에 파일 하나를 드롭한 경우: 같은 이름의 짝 파일을 찾는다
            return resolve_paths(&[PathBuf::from(&args[1])]).map(Some);
        }

        if args.len() == 3 {
            // 두 파일을 함께 exe 위에 드롭하면 탐색기가 순서를 정하므로, 확장자로 짝을 알 수 있으면 그것을 따른다.
            let pair = [PathBuf::from(&args[1]), PathBuf::from(&args[2])];
            let is_pair = pair.iter().any(|p| ext_of(p) == "atlas") && pair.iter().any(|p| is_data_ext(&ext_of(p)));
            if is_pair {
                return resolve_paths(&pair).map(Some);
            }
            // Binary mode: argv[1] = atlas, argv[2] = skel
            return Ok(Some(Self {
                atlas_path: PathBuf::from(&args[1]),
                data_path: PathBuf::from(&args[2]),
                is_json: false,
            }));
        }

        if args.len() == 4 {
            let flag = &args[2];
            if flag == "--json" || flag == "-j" {
                return Ok(Some(Self {
                    atlas_path: PathBuf::from(&args[1]),
                    data_path: PathBuf::from(&args[3]),
                    is_json: true,
                }));
            } else {
                return Err(format!("사용법: {} [<atlas 경로> [--json|-j] <skel 경로>]", bin_name));
            }
        }

        // argc > 4: Original spec §2 (binary mode with argv[1], argv[2])
        Ok(Some(Self {
            atlas_path: PathBuf::from(&args[1]),
            data_path: PathBuf::from(&args[2]),
            is_json: false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> CliArgs {
        let argv: Vec<String> = std::iter::once("sv").chain(args.iter().copied()).map(String::from).collect();
        CliArgs::parse(&argv).unwrap().unwrap()
    }

    #[test]
    fn two_files_are_paired_by_extension_in_any_order() {
        for args in [["모델/a.atlas", "모델/a.skel"], ["모델/a.skel", "모델/a.atlas"]] {
            let a = parse(&args);
            assert_eq!((a.atlas_path, a.data_path, a.is_json), ("모델/a.atlas".into(), "모델/a.skel".into(), false));
        }
        assert!(parse(&["a.json", "a.atlas"]).is_json);
    }

    #[test]
    fn unknown_extensions_keep_the_documented_order() {
        let a = parse(&["a.atlas.txt", "a.skel.bytes"]);
        assert_eq!((a.atlas_path, a.data_path, a.is_json), ("a.atlas.txt".into(), "a.skel.bytes".into(), false));
    }
}
