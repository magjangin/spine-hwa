use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct Recorder;

/// 이 값 이하의 알파는 "비어 있음"으로 본다. Spine Pro PNG 내보내기의 크롭과 맞춘 실측값
/// (0708_air: 알파>2 기준 높이 323px ≈ 기존 결과 162×2).
const EDGE_ALPHA: u8 = 1;
/// 본체 덩어리 위아래로 옅은 번짐을 포함할 최대 줄 수.
const HALO_ROWS: u32 = 16;

/// `Recorder::analyze_content` 결과.
pub struct ContentInfo {
    /// (min_x, min_y, max_x, max_y), 끝 포함
    pub rect: (u32, u32, u32, u32),
    /// 본체(그림자 제외)의 불투명 픽셀 수
    pub area: u64,
    /// 그림자로 보고 뺀 덩어리 수
    pub trimmed: u32,
}

/// 같은 크기의 셀을 격자로 배치하는 애니메이션 시트 버퍼.
pub struct SheetBuilder {
    pub cell_w: u32,
    pub cell_h: u32,
    pub cols: u32,
    pub rows: u32,
    pixels: Vec<u8>,
}

impl SheetBuilder {
    pub const MAX_SIDE: u32 = 16384;
    /// 시트 버퍼(RGBA) 메모리를 약 400MB 이하로 묶는 총 픽셀 한계.
    pub const MAX_PIXELS: u64 = 100_000_000;

    pub fn new(cell_w: u32, cell_h: u32, cols: u32, rows: u32) -> Result<Self, String> {
        if cell_w == 0 || cell_h == 0 || cols == 0 || rows == 0 {
            return Err("시트 셀 크기와 행/열 수는 1 이상이어야 합니다.".to_string());
        }
        let w = (cell_w as u64).checked_mul(cols as u64).ok_or("시트 너비 계산 오버플로우")?;
        let h = (cell_h as u64).checked_mul(rows as u64).ok_or("시트 높이 계산 오버플로우")?;
        let pixels_total = w.checked_mul(h).ok_or("시트 픽셀 수 계산 오버플로우")?;
        if w > Self::MAX_SIDE as u64 || h > Self::MAX_SIDE as u64 || pixels_total > Self::MAX_PIXELS + Self::MAX_PIXELS / 50 {
            return Err(format!(
                "시트 크기 {}x{} 가 한계({})를 넘습니다. 열 수/FPS를 조정하세요.",
                w, h, Self::MAX_SIDE
            ));
        }
        let byte_len = pixels_total
            .checked_mul(4)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("시트 버퍼 크기 오버플로우")?;
        Ok(Self {
            cell_w,
            cell_h,
            cols,
            rows,
            pixels: vec![0u8; byte_len],
        })
    }

    pub fn width(&self) -> u32 {
        self.cell_w * self.cols
    }

    pub fn height(&self) -> u32 {
        self.cell_h * self.rows
    }

    /// `index` 번째 셀에 셀 크기의 RGBA 프레임을 복사한다.
    pub fn blit(&mut self, index: u32, frame: &[u8]) {
        if self.cols == 0 || index >= self.cols.saturating_mul(self.rows) {
            return;
        }
        let (cw, ch) = (self.cell_w as usize, self.cell_h as usize);
        let Some(cell_bytes) = cw.checked_mul(ch).and_then(|n| n.checked_mul(4)) else { return };
        if frame.len() < cell_bytes {
            return;
        }
        let sheet_w = self.width() as usize;
        let x0 = (index % self.cols) as usize * cw;
        let y0 = (index / self.cols) as usize * ch;
        for y in 0..ch {
            let dst = ((y0 + y) * sheet_w + x0) * 4;
            let src = y * cw * 4;
            self.pixels[dst..dst + cw * 4].copy_from_slice(&frame[src..src + cw * 4]);
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        Recorder::save_png(path, self.width(), self.height(), &self.pixels)
    }
}

impl Recorder {
    pub fn validate_path(path_str: &str) -> Result<PathBuf, String> {
        let actual_path = if path_str.trim().is_empty() {
            Path::new(".")
        } else {
            Path::new(path_str.trim())
        };

        if !actual_path.is_dir() {
            return Err(format!(
                "저장 폴더 '{}' 가 없거나 폴더가 아닙니다. 경로를 확인하세요.",
                actual_path.display()
            ));
        }

        Ok(actual_path.to_path_buf())
    }

    /// 알파가 `EDGE_ALPHA` 보다 큰 픽셀의 외접 사각형 `(min_x, min_y, max_x, max_y)` (끝 포함). 완전히 투명하면 None.
    pub fn content_bounds(width: u32, height: u32, rgba: &[u8]) -> Option<(u32, u32, u32, u32)> {
        let w = width as usize;
        if w == 0 || height == 0 {
            return None;
        }
        let mut rect: Option<(usize, usize, usize, usize)> = None;
        for (y, row) in rgba.chunks_exact(w * 4).take(height as usize).enumerate() {
            let Some((x0, x1)) = row_extent(row, EDGE_ALPHA) else { continue };
            rect = Some(match rect {
                None => (x0, y, x1, y),
                Some((a, b, c, _)) => (a.min(x0), b, c.max(x1), y),
            });
        }
        rect.map(|(a, b, c, d)| (a as u32, b as u32, c as u32, d as u32))
    }

    /// 내용 영역 분석. `trim_shadow`가 켜져 있으면 본체에서 멀리 떨어진 납작한 덩어리(바닥 그림자 등)를 뺀다.
    /// 세로로 쌓인 덩어리(행 단위 연속 구간)만 다룬다.
    pub fn analyze_content(width: u32, height: u32, rgba: &[u8], trim_shadow: bool) -> Option<ContentInfo> {
        const ALPHA_MIN: u8 = 8; // 덩어리 구분용 (이보다 옅은 번짐은 무시)
        const MERGE_GAP: u32 = 8; // 이 정도 빈 줄은 같은 덩어리로 본다
        const SHADOW_GAP: u32 = 20; // 본체와 최소 이만큼(1x 픽셀) 떨어져야 그림자 후보 (아래 비율과 큰 쪽)
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if width == 0 || height == 0 || rgba.len() < expected {
            return None;
        }
        let (w, h) = (width as usize, height as usize);

        if !trim_shadow {
            let rect = Self::content_bounds(width, height, rgba)?;
            // 면적은 내용 사각형 안에서만 세면 된다 (밖은 알파 ≤ EDGE_ALPHA < ALPHA_MIN).
            let area = (rect.1..=rect.3)
                .map(|y| {
                    let row = &rgba[y as usize * w * 4..(y as usize + 1) * w * 4];
                    row[rect.0 as usize * 4..(rect.2 as usize + 1) * 4]
                        .chunks_exact(4)
                        .filter(|p| p[3] > ALPHA_MIN)
                        .count() as u64
                })
                .sum();
            return Some(ContentInfo { rect, area, trimmed: 0 });
        }

        struct Seg { y0: u32, y1: u32, x0: u32, x1: u32, area: u64 }
        let mut segs: Vec<Seg> = Vec::new();
        let mut gap = u32::MAX;
        for y in 0..h {
            let row = &rgba[y * w * 4..(y + 1) * w * 4];
            let (mut cnt, mut minx, mut maxx) = (0u64, w, 0usize);
            for x in 0..w {
                if row[x * 4 + 3] > ALPHA_MIN {
                    cnt += 1;
                    minx = minx.min(x);
                    maxx = maxx.max(x);
                }
            }
            if cnt == 0 {
                gap = gap.saturating_add(1);
                continue;
            }
            match segs.last_mut() {
                Some(s) if gap <= MERGE_GAP => {
                    s.y1 = y as u32;
                    s.x0 = s.x0.min(minx as u32);
                    s.x1 = s.x1.max(maxx as u32);
                    s.area += cnt;
                }
                _ => segs.push(Seg { y0: y as u32, y1: y as u32, x0: minx as u32, x1: maxx as u32, area: cnt }),
            }
            gap = 0;
        }
        if segs.is_empty() {
            // 옅은(알파 ≤ 8) 픽셀뿐인 경우 등: 알파가 0이 아닌 픽셀 기준으로만 영역을 구한다.
            let rect = Self::content_bounds(width, height, rgba)?;
            return Some(ContentInfo { rect, area: 0, trimmed: 0 });
        }

        let is_flat = |s: &Seg| (s.y1 - s.y0 + 1) as f32 <= 0.5 * (s.x1 - s.x0 + 1) as f32;
        let mut keep: Vec<bool> = vec![true; segs.len()];
        let mut trimmed = 0u32;
        if trim_shadow && segs.len() > 1 {
            // 본체: 납작하지 않은 덩어리 중 가장 큰 것 (없으면 전체에서 가장 큰 것)
            let pick = |only_non_flat: bool| {
                segs.iter()
                    .enumerate()
                    .filter(|(_, s)| !only_non_flat || !is_flat(s))
                    .max_by_key(|(_, s)| s.area)
                    .map(|(i, _)| i)
            };
            let Some(main) = pick(true).or_else(|| pick(false)) else {
                let rect = Self::content_bounds(width, height, rgba)?;
                return Some(ContentInfo { rect, area: 0, trimmed: 0 });
            };
            for (i, s) in segs.iter().enumerate() {
                if i == main {
                    continue;
                }
                let m = &segs[main];
                let dist = if s.y0 > m.y1 { s.y0 - m.y1 } else { m.y0.saturating_sub(s.y1) };
                let need = SHADOW_GAP.max(((m.y1 - m.y0 + 1) as f32 * 0.15) as u32) /* 실측: 본체 높이의 약 15%보다 멀면 뺀다 */;
                if dist >= need && is_flat(s) {
                    keep[i] = false;
                    trimmed += 1;
                }
            }
        }

        let (mut min_x, mut min_y, mut max_x, mut max_y) = (u32::MAX, u32::MAX, 0u32, 0u32);
        let mut area = 0u64;
        let row_has = |y: u32| {
            rgba[y as usize * w * 4..(y as usize + 1) * w * 4].chunks_exact(4).any(|p| p[3] > EDGE_ALPHA)
        };
        for (i, (s, k)) in segs.iter().zip(&keep).enumerate() {
            if !*k {
                continue;
            }
            area += s.area;
            // 옅은 번짐(글로우)까지 포함하도록 위아래로 조금 넓힌다 (다른 덩어리 구간은 침범하지 않음).
            let lo_limit = if i > 0 { segs[i - 1].y1 + 1 } else { 0 };
            let hi_limit = if i + 1 < segs.len() { segs[i + 1].y0 - 1 } else { h as u32 - 1 };
            let mut y0 = s.y0;
            while y0 > lo_limit && s.y0 - y0 < HALO_ROWS && row_has(y0 - 1) {
                y0 -= 1;
            }
            let mut y1 = s.y1;
            while y1 < hi_limit && y1 - s.y1 < HALO_ROWS && row_has(y1 + 1) {
                y1 += 1;
            }
            min_y = min_y.min(y0);
            max_y = max_y.max(y1);
            for y in y0..=y1 {
                let row = &rgba[y as usize * w * 4..(y as usize + 1) * w * 4];
                if let Some((x0, x1)) = row_extent(row, EDGE_ALPHA) {
                    min_x = min_x.min(x0 as u32);
                    max_x = max_x.max(x1 as u32);
                }
            }
        }
        Some(ContentInfo { rect: (min_x, min_y, max_x, max_y), area, trimmed })
    }

    /// `width` 폭의 RGBA 버퍼에서 `rect`(끝 포함) 영역만 복사한다.
    pub fn crop_rect(width: u32, rgba: &[u8], rect: (u32, u32, u32, u32)) -> Vec<u8> {
        let (x0, y0, x1, y1) = (rect.0 as usize, rect.1 as usize, rect.2 as usize, rect.3 as usize);
        let w = width as usize;
        let cw = x1 - x0 + 1;
        let mut out = Vec::with_capacity(cw * (y1 - y0 + 1) * 4);
        for y in y0..=y1 {
            let start = (y * w + x0) * 4;
            out.extend_from_slice(&rgba[start..start + cw * 4]);
        }
        out
    }

    /// 내용(알파 > `EDGE_ALPHA`) 외접 사각형으로 잘라낸다. 완전히 투명하면 None.
    pub fn crop_to_content(width: u32, height: u32, rgba: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
        let rect = Self::content_bounds(width, height, rgba)?;
        let data = Self::crop_rect(width, rgba, rect);
        Some((rect.2 - rect.0 + 1, rect.3 - rect.1 + 1, data))
    }

    /// 현재 프레임 1장을 `<애니메이션>_<시간>s.png` 로 저장하고 저장 경로를 돌려준다.
    pub fn save_snapshot(
        dir: &Path,
        anim_name: &str,
        time: f32,
        crop: bool,
        width: u32,
        height: u32,
        rgba_pixels: &[u8],
    ) -> Result<PathBuf, String> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "이미지 크기 오버플로우".to_string())?;
        if rgba_pixels.is_empty() || rgba_pixels.len() < expected {
            return Err("렌더 결과가 비어 있거나 크기가 올바르지 않습니다.".to_string());
        }
        let (w, h, data) = if crop {
            Self::crop_to_content(width, height, rgba_pixels)
                .ok_or_else(|| "이 시점에는 보이는 픽셀이 없습니다.".to_string())?
        } else {
            (width, height, rgba_pixels[..expected].to_vec())
        };
        let safe_time = if time.is_finite() { time } else { 0.0 };
        let path = dir.join(format!("{}_{:.3}s.png", Self::sanitize(anim_name), safe_time));
        Self::save_png(&path, w, h, &data)?;
        Ok(path)
    }

    /// 알파 미리 곱한(premultiplied) RGBA를 PNG용 일반(straight) 알파로 되돌린다.
    /// 반투명 가장자리/효과가 어둡게 저장되는 것을 막는다.
    pub fn unpremultiply(rgba: &mut [u8]) {
        for px in rgba.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a != 0 && a != 255 {
                for c in &mut px[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }

    /// 파일명에 쓸 수 없는 문자·제어 문자를 `_` 로 바꾸고, Windows 예약명·끝 점/공백을 정제한다.
    pub fn sanitize(name: &str) -> String {
        let mut cleaned: String = name
            .chars()
            .map(|c| {
                if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        cleaned = cleaned.trim_end_matches(['.', ' ']).to_string();
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            return "output".to_string();
        }
        let stem = cleaned
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end_matches(['.', ' '])
            .to_ascii_uppercase();
        let is_reserved = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
                | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
        );
        if is_reserved {
            cleaned.insert(0, '_');
        }
        cleaned
    }

    /// 녹화 프레임 파일 경로 `<dir>/<애니메이션>_<번호>.png`.
    pub fn frame_path(dir: &Path, anim_name: &str, frame_idx: u32) -> PathBuf {
        dir.join(format!("{}_{}.png", Self::sanitize(anim_name), frame_idx))
    }

    /// 동일 디렉터리 임시 파일에 쓰고 동기화한 뒤 원자적으로 교체한다. 실패 시 임시 파일을 삭제한다.
    pub fn write_atomic(path: &Path, write_fn: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>) -> Result<(), String> {
        let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        let stem = path.file_name().and_then(|s| s.to_str()).unwrap_or("out");
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = dir.join(format!(".{}.{}.{}.tmp", stem, std::process::id(), seq));

        let result = (|| -> Result<(), String> {
            let file = File::create(&tmp_path)
                .map_err(|e| format!("임시 파일 생성 실패 ({}): {}", tmp_path.display(), e))?;
            let mut writer = BufWriter::new(file);
            write_fn(&mut writer)?;
            writer.flush().map_err(|e| format!("파일 쓰기 플러시 실패 ({}): {}", path.display(), e))?;
            let file = writer.into_inner().map_err(|e| format!("파일 버퍼 해제 실패 ({}): {}", path.display(), e))?;
            file.sync_all().map_err(|e| format!("파일 동기화 실패 ({}): {}", path.display(), e))?;
            drop(file);
            std::fs::rename(&tmp_path, path)
                .map_err(|e| format!("파일 교체 실패 ({}): {}", path.display(), e))
        })();

        if result.is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
        result
    }

    pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
        Self::write_atomic(path, |w| {
            w.write_all(bytes).map_err(|e| format!("저장 실패 ({}): {}", path.display(), e))
        })
    }

    pub fn save_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| format!("저장 실패 ({}): 이미지 크기 오버플로우", path.display()))?;
        if width == 0 || height == 0 || rgba.len() < expected {
            return Err(format!("저장 실패 ({}): 프레임 버퍼 크기 오류", path.display()));
        }
        Self::write_atomic(path, |w| {
            image::write_buffer_with_format(
                w,
                &rgba[..expected],
                width,
                height,
                image::ExtendedColorType::Rgba8,
                image::ImageFormat::Png,
            )
            .map_err(|e| format!("저장 실패 ({}): {}", path.display(), e))
        })
    }

    /// `scale < 1` 이면 Lanczos3로 줄인다 (각 변 최소 1px). 아니면 그대로 돌려준다.
    pub fn downscale(width: u32, height: u32, rgba: Vec<u8>, scale: f32) -> Result<(u32, u32, Vec<u8>), String> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(format!("배율이 올바르지 않습니다: {}", scale));
        }
        if scale >= 1.0 {
            return Ok((width, height, rgba));
        }
        let nw = ((width as f32 * scale).round() as u32).max(1);
        let nh = ((height as f32 * scale).round() as u32).max(1);
        let img = image::RgbaImage::from_raw(width, height, rgba).ok_or("프레임 버퍼 크기 오류")?;
        let small = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Lanczos3);
        Ok((nw, nh, small.into_raw()))
    }
}

/// 한 행(RGBA)에서 알파가 `threshold` 보다 큰 첫/마지막 x.
fn row_extent(row: &[u8], threshold: u8) -> Option<(usize, usize)> {
    let mut alphas = row.chunks_exact(4).map(|p| p[3]);
    let first = alphas.position(|a| a > threshold)?;
    let last = row.chunks_exact(4).rposition(|p| p[3] > threshold).unwrap_or(first);
    Some((first, last))
}

/// 녹화용 백그라운드 PNG 저장기. PNG 압축(프레임당 수십 ms)을 UI 스레드에서 빼서 여러 스레드로 돌린다.
/// 큐가 가득 차면 `submit` 이 기다리므로(배압) 메모리는 `queue` 프레임 분량으로 묶인다.
pub struct PngWriter {
    tx: Option<SyncSender<PngJob>>,
    workers: Vec<JoinHandle<()>>,
    errors: Arc<Mutex<Vec<String>>>,
}

struct PngJob {
    path: PathBuf,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    unpremultiply: bool,
}

impl PngWriter {
    pub fn new() -> Self {
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
        let (tx, rx) = sync_channel::<PngJob>(threads * 2);
        let rx = Arc::new(Mutex::new(rx));
        let errors = Arc::new(Mutex::new(Vec::new()));
        let workers = (0..threads)
            .map(|_| {
                let rx: Arc<Mutex<Receiver<PngJob>>> = rx.clone();
                let errors = errors.clone();
                std::thread::spawn(move || loop {
                    let job = match rx.lock() {
                        Ok(r) => r.recv(),
                        Err(_) => return,
                    };
                    let Ok(mut job) = job else { return };
                    if job.unpremultiply {
                        Recorder::unpremultiply(&mut job.pixels);
                    }
                    if let Err(e) = Recorder::save_png(&job.path, job.width, job.height, &job.pixels) {
                        if let Ok(mut errs) = errors.lock() {
                            errs.push(e);
                        }
                    }
                })
            })
            .collect();
        Self { tx: Some(tx), workers, errors }
    }

    pub fn submit(&self, path: PathBuf, width: u32, height: u32, pixels: Vec<u8>, unpremultiply: bool) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(PngJob { path, width, height, pixels, unpremultiply });
        }
    }

    /// 남은 프레임을 모두 저장할 때까지 기다리고, 실패한 저장의 오류 목록을 돌려준다.
    pub fn finish(mut self) -> Vec<String> {
        self.join();
        std::mem::take(&mut *self.errors.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn join(&mut self) {
        self.tx.take();
        for w in self.workers.drain(..) {
            let _ = w.join();
        }
    }
}

impl Default for PngWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PngWriter {
    fn drop(&mut self) {
        self.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_places_cells_in_grid() {
        let mut sheet = SheetBuilder::new(2, 2, 2, 2).unwrap();
        for i in 0..3u32 {
            sheet.blit(i, &[(i + 1) as u8; 2 * 2 * 4]);
        }
        let w = sheet.width() as usize;
        let at = |x: usize, y: usize| sheet.pixels[(y * w + x) * 4];
        assert_eq!((at(0, 0), at(2, 0), at(0, 2), at(2, 2)), (1, 2, 3, 0));
        assert!(SheetBuilder::new(9000, 10, 2, 1).is_err());
        assert!(SheetBuilder::new(0, 2, 2, 2).is_err());
        assert!(SheetBuilder::new(2, 2, 0, 2).is_err());
        assert!(SheetBuilder::new(2, 2, 2, 0).is_err());
    }

    fn blocks(w: u32, h: u32, rows: &[(u32, u32)]) -> Vec<u8> {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for &(y0, y1) in rows {
            for y in y0..=y1 {
                for x in 0..w {
                    px[((y * w + x) * 4 + 3) as usize] = 255;
                }
            }
        }
        px
    }

    #[test]
    fn far_flat_shadow_is_trimmed_but_near_one_is_kept() {
        // 본체 0..=99, 납작한 덩어리가 멀리(200..=209) 있으면 뺀다
        let far = blocks(40, 300, &[(0, 99), (200, 209)]);
        let info = Recorder::analyze_content(40, 300, &far, true).unwrap();
        assert_eq!((info.rect.1, info.rect.3, info.trimmed), (0, 99, 1));
        // 가까우면(간격 12) 유지
        let near = blocks(40, 300, &[(0, 99), (112, 121)]);
        let info = Recorder::analyze_content(40, 300, &near, true).unwrap();
        assert_eq!((info.rect.3, info.trimmed), (121, 0));
        // 끄면 항상 전체
        let info = Recorder::analyze_content(40, 300, &far, false).unwrap();
        assert_eq!(info.rect.3, 209);
    }

    #[test]
    fn content_bounds_ignores_faint_alpha_and_handles_empty() {
        let (w, h) = (5u32, 4u32);
        let mut px = vec![0u8; (w * h * 4) as usize];
        px[((w + 3) * 4 + 3) as usize] = 1; // EDGE_ALPHA 이하 -> 무시
        assert!(Recorder::content_bounds(w, h, &px).is_none());
        px[((2 * w + 1) * 4 + 3) as usize] = 200;
        px[((3 * w + 4) * 4 + 3) as usize] = 2;
        assert_eq!(Recorder::content_bounds(w, h, &px), Some((1, 2, 4, 3)));
        let info = Recorder::analyze_content(w, h, &px, false).unwrap();
        assert_eq!((info.rect, info.area), ((1, 2, 4, 3), 1));
    }

    #[test]
    fn png_writer_saves_all_frames() {
        let dir = std::env::temp_dir().join(format!("sv_pngwriter_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let writer = PngWriter::new();
        for i in 0..6 {
            writer.submit(Recorder::frame_path(&dir, "a:b", i), 2, 1, vec![10, 20, 30, 128, 0, 0, 0, 0], true);
        }
        assert!(writer.finish().is_empty());
        let img = image::open(dir.join("a_b_5.png")).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(0, 0).0, [20, 40, 60, 128]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn downscale_keeps_min_one_pixel() {
        let (w, h, buf) = Recorder::downscale(10, 2, vec![255u8; 10 * 2 * 4], 0.1).unwrap();
        assert_eq!((w, h, buf.len()), (1, 1, 4));
        let (w, h, _) = Recorder::downscale(10, 2, vec![0u8; 80], 1.0).unwrap();
        assert!(Recorder::downscale(10, 2, vec![0u8; 3], 0.5).is_err());
        assert!(Recorder::downscale(10, 2, vec![0u8; 80], f32::NAN).is_err());
        assert!(Recorder::downscale(10, 2, vec![0u8; 80], 0.0).is_err());
        assert!(Recorder::downscale(10, 2, vec![0u8; 80], -1.0).is_err());
        assert_eq!((w, h), (10, 2));
    }

    #[test]
    fn unpremultiply_restores_straight_alpha() {
        let mut px = vec![50, 25, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0];
        Recorder::unpremultiply(&mut px);
        assert_eq!(&px[..4], &[100, 50, 0, 128]);
        assert_eq!(&px[4..8], &[10, 20, 30, 255]);
        assert_eq!(&px[8..], &[0, 0, 0, 0]);
    }

    #[test]
    fn crop_finds_content_bounds() {
        // 4x3 투명 이미지, (1,1)~(2,2)에 불투명 픽셀
        let (w, h) = (4u32, 3u32);
        let mut px = vec![0u8; (w * h * 4) as usize];
        for (x, y) in [(1usize, 1usize), (2, 2)] {
            px[(y * w as usize + x) * 4 + 3] = 255;
        }
        let (cw, ch, data) = Recorder::crop_to_content(w, h, &px).unwrap();
        assert_eq!((cw, ch), (2, 2));
        assert_eq!(data[3], 255); // 좌상단 = (1,1)
        assert_eq!(data[(3 * 4) + 3], 255); // 우하단 = (2,2)
        assert!(Recorder::crop_to_content(w, h, &vec![0u8; px.len()]).is_none());
    }

    #[test]
    fn sanitize_handles_windows_reserved_and_edge_cases() {
        assert_eq!(Recorder::sanitize("CON"), "_CON");
        assert_eq!(Recorder::sanitize("conin$"), "_conin$");
        assert_eq!(Recorder::sanitize("CONOUT$.png"), "_CONOUT$.png");
        assert_eq!(Recorder::sanitize("nul.txt"), "_nul.txt");
        assert_eq!(Recorder::sanitize("com1."), "_com1");
        assert_eq!(Recorder::sanitize("a:b*c\x01. "), "a_b_c_");
        assert_eq!(Recorder::sanitize("... "), "output");
        assert_eq!(Recorder::sanitize("standby"), "standby");
    }

    #[test]
    fn analyze_content_handles_short_buffer() {
        assert!(Recorder::analyze_content(10, 10, &[0u8; 4], true).is_none());
        assert!(Recorder::analyze_content(10, 10, &[0u8; 4], false).is_none());
    }

    #[test]
    fn save_png_writes_atomically_without_leftover_tmp() {
        let dir = std::env::temp_dir().join(format!("sv_atomic_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("frame.png");
        Recorder::save_png(&target, 1, 1, &[255, 0, 0, 255]).unwrap();
        Recorder::save_png(&target, 1, 1, &[0, 255, 0, 255]).unwrap();
        let img = image::open(&target).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(0, 0).0, [0, 255, 0, 255]);
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(entries.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }
}
