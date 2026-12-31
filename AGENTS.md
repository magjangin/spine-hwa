# spine hwa (AGENTS.md)

> 최종 갱신일 2026-12-31. 배치 자식 프로세스 `CREATE_NO_WINDOW` 강화, `SidePanel` NFC 필터 검색, 비동기 내보내기 및 `bin/` 재배포를 반영했다.

**Spine 3.8.99 전용 Rust 뷰어 · 헤드리스 배치 CLI · AI MCP 서버** (`crates/spine-sys-38`, `crates/spine-viewer-core`, `crates/sv-38`).
Rust 2021(`eframe` 0.37 + `glow` OpenGL) + C++17(`cc-rs`)로 공식 Spine 3.8.99 C++ 런타임을 직결해 `.skel`/`.json`/`.atlas`(뮤즈대쉬 등)를 단일 실행 파일(`bin/SpineViewer.exe`, `bin/sv-3.8.exe`, `bin/sv-cli.exe`)로 렌더·추출한다.

## 핵심 불변 규칙 (Always-On Invariants)

1. **Spine 3.8.99 단일 타겟 유지**: `37/40/41` 다중 버전 분기를 두지 않고 `c_src/spine_bridge.h` / `c_src/spine_bridge.cpp`에서 Spine 3.8.99 공식 C++ API만 사용한다.
2. **DLL 무의존 단독 배포 & 한글 경로**: SFML DLL 없이 `opengl32.lib` + 순수 Rust UI(`egui`)로 빌드하며, `_wfopen`으로 유니코드 한글 경로를 지원한다.
3. **인덱스·PMA·GL 상태 불변**: 정점 인덱스는 32비트(`uint32_t` / `GL_UNSIGNED_INT`)를 유지하고, PMA ON 저장 시 `Recorder::unpremultiply`로 알파를 복원한다. `glPixelStorei` 및 `compute_max_bounds`의 `t += precision` 루프는 픽셀 일치 회귀 방지를 위해 임의 수정하지 않는다.
4. **해상도 배율 & 바운드 단일 경로**: `set_scale(render_scale)` 후 `refresh_bounds()` 하나로 바운드와 FBO 크기를 갱신한다(바운드에 배율 이중 곱셈 금지).
5. **시트 캐시·한계·파일명 정제**: 애니메이션 시트는 2패스 `sheet_crop`(256MB 이하 프레임 캐시)으로 셀 크기를 통일하고 `MAX_SIDE`(16384px)/`MAX_PIXELS`(1억) 초과 시 자동 축소하며, 파일명은 `Recorder::sanitize`로 금지 문자를 `_`로 치환한다.
6. **헤드리스 GL & 배치 크래시 격리**: `sv-cli`는 `offscreen_gl.rs`의 비노출 1x1 Win32 GL 컨텍스트를 쓰고, 폴더 배치는 `--batch` 자식 프로세스 격리로 아틀라스 불일치 `assert` 크래시 시 해당 입력만 건너뛴다.
7. **좌측 비가림 UI & 초기 일시정지**: 모든 GUI 조작은 좌측 `SidePanel`에 배치해 중앙 캐릭터를 가리지 않으며, 모델 로드 시 0번 프레임 일시정지(`paused: true`)로 대기한다.

## 2026-12-31 감사·보강 요약
- **배치 자식 프로세스 `CREATE_NO_WINDOW` 강화 (`headless/batch.rs`):** 모든 파이프 입출력을 리디렉션하는 `--batch` 자식에 부모 콘솔 유무(`GetConsoleCP`)와 무관하게 항상 `CREATE_NO_WINDOW`(`0x0800_0000`)를 적용해 콘솔 팝업 및 Windows Terminal `0x800700e8` 오류 가능성을 제거했다. 미사용 `Win32_System_Console` feature를 `Win32_Globalization`으로 교체했다.
- **`SidePanel` NFC 정규화 필터 (`state.rs`, `ui.rs`):** 애니메이션·스킨 선택 콤보박스 상단에 검색 입력창과 초기화(`×`) 버튼을 추가하고, Windows `NormalizeString(NormalizationC)` 기반 NFC 정규화·대소문자 무시 매칭으로 NFD 한글/일본어 이름도 검색되게 했다(단위 테스트 포함).
- **반복 내보내기 UI 응답성 보강 (`app.rs`, `state.rs`, `ui.rs`):** 단일 프레임/시트 내보내기의 GL FBO 캡처는 메인 스레드에서 유지하고, PNG 인코딩·JSON 원자적 저장을 백그라운드 `ExportTask`로 분리했다. 저장 중 버튼 비활성화(`is_exporting`)로 중복 클릭/정지를 막고 `on_exit`에서 진행 중인 저장 완료를 대기한다.

## 빌드 · 테스트 · 실행

- **전체 릴리즈 빌드 & `bin/` 배포**: `powershell -ExecutionPolicy Bypass -File .\dist.ps1`
- **개별 릴리즈 빌드**: `cargo build --release -p sv-38`
- **산출물 위치 (`bin/`)**:
  - `bin/SpineViewer.exe`: 더블클릭 단독 실행 GUI 뷰어
  - `bin/sv-3.8.exe`: GUI 뷰어
  - `bin/sv-cli.exe`: 헤드리스 CLI (`sv-cli info|frame|frames|sheet <스켈레톤|폴더> ...`)
- **MCP 등록 (`.mcp.json`)**: `claude mcp add spine-viewer -- python "H:\source\repos\spine hwa\mcp\spine_mcp.py"`
- **단위 테스트**: `recorder.rs` 스냅샷·크롭·원자적 저장, `export.rs` JSON 이스케이프·비유한수 가드, `headless` 옵션·문자열 추출 단위 테스트 (`cargo test`)

## 상세 문서 라우팅 (docs/handover/)

> 아래 문서는 매 세션 자동 로드되지 않습니다. 해당 작업 전에 직접 읽으세요.

| 문서 | 내용 | 언제 읽는가 |
|---|---|---|
| [architecture-and-pipeline.md](docs/handover/architecture-and-pipeline.md) | 3.8.99 단일 타겟 Rationale, FBO/32비트 인덱스/백그라운드 PNG 저장, C ABI 브리지, GUI·시트·스냅샷 파이프라인, 빌드 산출물 원문 | C++/Rust 브리지, 렌더러, GUI, 녹화/시트 추출을 수정할 때 |
| [cli-and-mcp.md](docs/handover/cli-and-mcp.md) | 헤드리스 CLI(`sv-cli`), `mcp/spine_mcp.py`, 뮤즈대쉬 재렌더 기준값·크롭 알파(`EDGE_ALPHA=1`), 오프스크린 GL, `--batch` 격리, Dead Ends & 회귀 검증 | `sv-cli`나 MCP 서버를 쓰거나 고칠 때 |
| [README.md](README.md) | 프로젝트 개요, 주요 기능, 디렉터리 구조, 사전 요구사항 | 외부 소개·설치 가이드 확인 시 |
