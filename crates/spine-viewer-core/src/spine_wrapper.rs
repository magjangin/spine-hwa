use spine_sys_38::*;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Spine 3.8 C++ 런타임 인스턴스의 RAII 래퍼 (`Drop` 시 `spine_destroy`).
///
/// 메서드는 `&self`로 C++ 상태를 바꾸므로 여러 스레드에서 동시에 쓰면 안 된다.
/// 그래서 `Send`(소유권 이동)만 허용하고 `Sync`는 구현하지 않는다.
pub struct SpineSkeleton {
    handle: SpineHandle,
}

unsafe impl Send for SpineSkeleton {}

/// C 문자열 포인터를 String으로 (null이면 빈 문자열).
unsafe fn owned_str(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

/// (포인터, 개수)를 슬라이스로 (null 또는 0이면 빈 슬라이스).
unsafe fn slice_or_empty<'a, T>(ptr: *const T, len: u32) -> &'a [T] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len as usize)
    }
}

impl SpineSkeleton {
    pub fn load(atlas_path: &Path, data_path: &Path, is_json: bool) -> Result<Self, String> {
        if !atlas_path.is_file() || !data_path.is_file() {
            return Err("invalid atlas/data file path".to_string());
        }

        let c_atlas = CString::new(atlas_path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let c_data = CString::new(data_path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let mut error_buf = vec![0 as c_char; 512];

        let handle = unsafe {
            spine_create(
                c_atlas.as_ptr(),
                c_data.as_ptr(),
                is_json,
                error_buf.as_mut_ptr(),
                error_buf.len() as i32,
            )
        };

        if handle.is_null() {
            let err = unsafe { owned_str(error_buf.as_ptr()) };
            return Err(if err.is_empty() { "invalid data file".to_string() } else { err });
        }
        Ok(Self { handle })
    }

    pub fn get_page_count(&self) -> i32 {
        unsafe { spine_get_page_count(self.handle) }
    }

    pub fn get_page_path(&self, index: i32) -> String {
        unsafe { owned_str(spine_get_page_path(self.handle, index)) }
    }

    /// 아틀라스 페이지 이미지 경로 전체.
    pub fn page_paths(&self) -> Vec<String> {
        (0..self.get_page_count()).map(|i| self.get_page_path(i)).collect()
    }

    pub fn set_page_texture_size(&self, index: i32, width: i32, height: i32) {
        unsafe { spine_set_page_texture_size(self.handle, index, width, height) }
    }

    pub fn get_animations(&self) -> Vec<String> {
        let count = unsafe { spine_get_animation_count(self.handle) };
        (0..count).map(|i| unsafe { owned_str(spine_get_animation_name(self.handle, i)) }).collect()
    }

    /// 애니메이션 이름과 길이(초). 현재 트랙 상태를 바꾸지 않는다.
    pub fn animations_with_duration(&self) -> Vec<(String, f32)> {
        let count = unsafe { spine_get_animation_count(self.handle) };
        (0..count)
            .map(|i| unsafe {
                (
                    owned_str(spine_get_animation_name(self.handle, i)),
                    spine_get_animation_duration_by_index(self.handle, i),
                )
            })
            .collect()
    }

    pub fn get_skins(&self) -> Vec<String> {
        let count = unsafe { spine_get_skin_count(self.handle) };
        (0..count).map(|i| unsafe { owned_str(spine_get_skin_name(self.handle, i)) }).collect()
    }

    /// 트랙 0에 애니메이션을 건다. 이미 같은 애니메이션이면 아무것도 하지 않고 false.
    pub fn set_animation(&self, name: &str, loop_: bool) -> bool {
        match CString::new(name) {
            Ok(c_name) => unsafe { spine_set_animation(self.handle, c_name.as_ptr(), loop_) },
            Err(_) => false,
        }
    }

    /// 스킨을 바꾼다. 이미 같은 스킨이면 아무것도 하지 않고 false.
    pub fn set_skin(&self, name: &str) -> bool {
        match CString::new(name) {
            Ok(c_name) => unsafe { spine_set_skin(self.handle, c_name.as_ptr()) },
            Err(_) => false,
        }
    }

    pub fn set_time(&self, time: f32) {
        unsafe { spine_set_time(self.handle, time) }
    }

    pub fn get_time(&self) -> f32 {
        unsafe { spine_get_time(self.handle) }
    }

    pub fn get_duration(&self) -> f32 {
        unsafe { spine_get_duration(self.handle) }
    }

    pub fn set_loop(&self, loop_: bool) {
        unsafe { spine_set_loop(self.handle, loop_) }
    }

    pub fn get_loop(&self) -> bool {
        unsafe { spine_get_loop(self.handle) }
    }

    pub fn set_timescale(&self, timescale: f32) {
        unsafe { spine_set_timescale(self.handle, timescale) }
    }

    pub fn get_timescale(&self) -> f32 {
        unsafe { spine_get_timescale(self.handle) }
    }

    pub fn set_position(&self, x: f32, y: f32) {
        unsafe { spine_set_position(self.handle, x, y) }
    }

    pub fn set_scale(&self, scale_x: f32, scale_y: f32) {
        unsafe { spine_set_scale(self.handle, scale_x, scale_y) }
    }

    pub fn update(&self, dt: f32) {
        unsafe { spine_update(self.handle, dt) }
    }

    /// 애니메이션 전 구간을 `precision`초 간격으로 돌며 실제 메시 정점의 합집합 바운드를 구한다.
    /// 부수효과: 위치를 (0,0)으로, 트랙 0을 비반복 `anim_name`으로 바꾼다 (호출자가 위치/시간을 다시 맞춘다).
    pub fn compute_max_bounds(&self, anim_name: &str, precision: f32) -> Result<Rect, String> {
        let c_name = CString::new(anim_name).map_err(|e| e.to_string())?;
        let (mut x, mut y, mut w, mut h) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let ok = unsafe {
            spine_compute_max_bounds(self.handle, c_name.as_ptr(), precision, &mut x, &mut y, &mut w, &mut h)
        };
        if ok {
            Ok(Rect { x, y, width: w, height: h })
        } else {
            Err(format!("최대 바운드 계산 실패 (애니메이션 '{}')", anim_name))
        }
    }

    /// 현재 포즈의 메시를 만든다. 반환된 슬라이스는 다음 `generate_mesh`/`compute_max_bounds` 전까지 유효하다
    /// (빌림 규칙으로 보장).
    pub fn generate_mesh(&self, pma: bool) -> RenderDataView<'_> {
        let ptr = unsafe { spine_generate_mesh(self.handle, pma) };
        if ptr.is_null() {
            return RenderDataView { vertices: &[], indices: &[], batches: &[] };
        }
        unsafe {
            let rd = &*ptr;
            RenderDataView {
                vertices: slice_or_empty(rd.vertices, rd.vertex_count),
                indices: slice_or_empty(rd.indices, rd.index_count),
                batches: slice_or_empty(rd.batches, rd.batch_count),
            }
        }
    }
}

pub struct RenderDataView<'a> {
    pub vertices: &'a [SpineVertex],
    pub indices: &'a [u32],
    pub batches: &'a [SpineDrawBatch],
}

impl Drop for SpineSkeleton {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { spine_destroy(self.handle) }
        }
    }
}
