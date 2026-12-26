//! 화면에 아무 창도 띄우지 않고 OpenGL 컨텍스트를 만든다 (헤드리스 CLI 전용).
//!
//! 예전에는 eframe의 숨김 창(`with_visible(false)`)을 썼는데, eframe이 첫 프레임을 그린 뒤
//! `window.set_visible(true)`를 강제로 호출해서 `sv-cli`를 돌릴 때마다 작은 검은 창이 떴다 사라지며
//! 포커스를 가져갔다. 여기서는 `ShowWindow`를 한 번도 부르지 않는 1x1 Win32 창에 WGL 컨텍스트만 붙인다.
//! 실제 렌더는 FBO로 하므로 창 표면은 쓰지 않는다.

use eframe::glow;

#[cfg(windows)]
mod imp {
    use super::glow;
    use std::ffi::{c_void, CStr};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Gdi::{GetDC, ReleaseDC, HDC};
    use windows_sys::Win32::Graphics::OpenGL::{
        wglCreateContext, wglDeleteContext, wglGetProcAddress, wglMakeCurrent, ChoosePixelFormat, SetPixelFormat,
        HGLRC, PFD_DRAW_TO_WINDOW, PFD_MAIN_PLANE, PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryA};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_POPUP,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 보이지 않는 창 + WGL 컨텍스트. Drop 시 정리한다.
    pub struct OffscreenGl {
        hwnd: HWND,
        hdc: HDC,
        hglrc: HGLRC,
    }

    impl OffscreenGl {
        pub fn new() -> Result<(Self, glow::Context), String> {
            unsafe {
                let hinstance = GetModuleHandleW(std::ptr::null());
                let class = wide("SpineViewerOffscreenGL");
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(DefWindowProcW),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: std::ptr::null_mut(),
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: class.as_ptr(),
                };
                // 이미 등록돼 있으면 실패하지만 창 생성에는 문제 없다.
                RegisterClassW(&wc);
                let title = wide("sv-cli");
                // ShowWindow 를 부르지 않으므로 화면/작업 표시줄에 나타나지 않고 포커스도 가져가지 않는다.
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    hinstance,
                    std::ptr::null(),
                );
                if hwnd.is_null() {
                    return Err("오프스크린 창 생성 실패".to_string());
                }
                let mut this = Self { hwnd, hdc: GetDC(hwnd), hglrc: std::ptr::null_mut() };
                if this.hdc.is_null() {
                    return Err("오프스크린 DC 획득 실패".to_string());
                }

                let mut pfd: PIXELFORMATDESCRIPTOR = std::mem::zeroed();
                pfd.nSize = std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16;
                pfd.nVersion = 1;
                pfd.dwFlags = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL;
                pfd.iPixelType = PFD_TYPE_RGBA;
                pfd.cColorBits = 32;
                pfd.cAlphaBits = 8;
                pfd.iLayerType = PFD_MAIN_PLANE as u8;
                let format = ChoosePixelFormat(this.hdc, &pfd);
                if format == 0 || SetPixelFormat(this.hdc, format, &pfd) == 0 {
                    return Err("OpenGL 픽셀 포맷 설정 실패".to_string());
                }
                // 레거시 컨텍스트는 드라이버가 지원하는 최고 버전의 호환 프로필로 만들어진다 (GLSL 330 사용 가능).
                this.hglrc = wglCreateContext(this.hdc);
                if this.hglrc.is_null() || wglMakeCurrent(this.hdc, this.hglrc) == 0 {
                    return Err("OpenGL 컨텍스트 생성 실패".to_string());
                }

                let opengl32 = LoadLibraryA(c"opengl32.dll".as_ptr() as *const u8);
                let gl = glow::Context::from_loader_function_cstr(|name: &CStr| {
                    let p = wglGetProcAddress(name.as_ptr() as *const u8).map_or(0, |f| f as usize);
                    // wglGetProcAddress 는 GL 1.1 함수에 대해 null(또는 1/2/3/-1)을 돌려주므로 opengl32.dll 에서 찾는다.
                    if matches!(p, 0 | 1 | 2 | 3 | usize::MAX) {
                        if opengl32.is_null() {
                            std::ptr::null()
                        } else {
                            GetProcAddress(opengl32, name.as_ptr() as *const u8).map_or(std::ptr::null(), |f| f as *const c_void)
                        }
                    } else {
                        p as *const c_void
                    }
                });
                Ok((this, gl))
            }
        }
    }

    impl Drop for OffscreenGl {
        fn drop(&mut self) {
            unsafe {
                if !self.hglrc.is_null() {
                    wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
                    wglDeleteContext(self.hglrc);
                }
                if !self.hdc.is_null() {
                    ReleaseDC(self.hwnd, self.hdc);
                }
                DestroyWindow(self.hwnd);
            }
        }
    }
}

/// 창을 띄우지 않는 GL 컨텍스트에서 `job` 을 실행한다.
#[cfg(windows)]
pub fn run_offscreen<T>(job: impl FnOnce(&glow::Context) -> T) -> Result<T, String> {
    let (ctx, gl) = imp::OffscreenGl::new()?;
    let version = {
        use glow::HasContext;
        gl.version().clone()
    };
    if (version.major, version.minor) < (3, 3) {
        return Err(format!("OpenGL 3.3 이상이 필요합니다 (현재 {}.{})", version.major, version.minor));
    }
    let out = job(&gl);
    drop(gl);
    drop(ctx);
    Ok(out)
}

/// Windows 외에서는 오프스크린 경로가 없다 (호출 측이 eframe 숨김 창으로 대신한다).
#[cfg(not(windows))]
pub fn run_offscreen<T>(_job: impl FnOnce(&glow::Context) -> T) -> Result<T, String> {
    Err("오프스크린 GL은 Windows 전용입니다.".to_string())
}
