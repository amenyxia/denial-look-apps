//! An EGL/GLES surface on a Wayland subsurface, for GPU rendering that GPUI
//! composites under its own UI (used for mpv video).
//!
//! Raw FFI on purpose: EGL is a small stable C API, and this keeps the app
//! free of extra crates.

use std::ffi::{c_char, c_int, c_void};
use std::ptr;

type EglDisplay = *mut c_void;
type EglConfig = *mut c_void;
type EglSurface = *mut c_void;
type EglContext = *mut c_void;
type EglInt = i32;

const EGL_NONE: EglInt = 0x3038;
const EGL_SURFACE_TYPE: EglInt = 0x3033;
const EGL_WINDOW_BIT: EglInt = 0x0004;
const EGL_RENDERABLE_TYPE: EglInt = 0x3040;
const EGL_OPENGL_ES2_BIT: EglInt = 0x0004;
const EGL_RED_SIZE: EglInt = 0x3024;
const EGL_GREEN_SIZE: EglInt = 0x3023;
const EGL_BLUE_SIZE: EglInt = 0x3022;
const EGL_ALPHA_SIZE: EglInt = 0x3021;
const EGL_CONTEXT_CLIENT_VERSION: EglInt = 0x3098;
const EGL_OPENGL_ES_API: u32 = 0x30A0;

#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetDisplay(display_id: *mut c_void) -> EglDisplay;
    fn eglInitialize(display: EglDisplay, major: *mut EglInt, minor: *mut EglInt) -> u32;
    fn eglBindAPI(api: u32) -> u32;
    fn eglChooseConfig(
        display: EglDisplay,
        attributes: *const EglInt,
        configs: *mut EglConfig,
        config_size: EglInt,
        count: *mut EglInt,
    ) -> u32;
    fn eglCreateWindowSurface(
        display: EglDisplay,
        config: EglConfig,
        window: *mut c_void,
        attributes: *const EglInt,
    ) -> EglSurface;
    fn eglCreateContext(
        display: EglDisplay,
        config: EglConfig,
        share: EglContext,
        attributes: *const EglInt,
    ) -> EglContext;
    fn eglMakeCurrent(
        display: EglDisplay,
        draw: EglSurface,
        read: EglSurface,
        context: EglContext,
    ) -> u32;
    fn eglSwapBuffers(display: EglDisplay, surface: EglSurface) -> u32;
    fn eglGetProcAddress(name: *const c_char) -> *mut c_void;
    fn eglDestroySurface(display: EglDisplay, surface: EglSurface) -> u32;
    fn eglDestroyContext(display: EglDisplay, context: EglContext) -> u32;
    fn eglTerminate(display: EglDisplay) -> u32;
    fn eglGetError() -> EglInt;
}

#[link(name = "wayland-egl")]
unsafe extern "C" {
    fn wl_egl_window_create(surface: *mut c_void, width: c_int, height: c_int) -> *mut c_void;
    fn wl_egl_window_resize(window: *mut c_void, width: c_int, height: c_int, dx: c_int, dy: c_int);
    fn wl_egl_window_destroy(window: *mut c_void);
}

/// Looks a GL entry point up. EGL covers extensions; core symbols may need the
/// driver's exported table.
pub unsafe fn proc_address(name: *const c_char) -> *mut c_void {
    let pointer = unsafe { eglGetProcAddress(name) };
    if pointer.is_null() {
        unsafe { libc::dlsym(libc::RTLD_DEFAULT, name) }
    } else {
        pointer
    }
}

pub struct GpuSurface {
    display: EglDisplay,
    surface: EglSurface,
    context: EglContext,
    window: *mut c_void,
    width: i32,
    height: i32,
}

impl GpuSurface {
    /// `wl_display` and `wl_surface` are the raw Wayland objects; the surface
    /// is a subsurface owned by GPUI.
    pub fn new(
        wl_display: *mut c_void,
        wl_surface: *mut c_void,
        width: i32,
        height: i32,
    ) -> Result<Self, String> {
        if wl_display.is_null() || wl_surface.is_null() {
            return Err("no Wayland display or surface".into());
        }
        let (width, height) = (width.max(1), height.max(1));

        unsafe {
            let display = eglGetDisplay(wl_display);
            if display.is_null() {
                return Err(format!("eglGetDisplay failed ({:#x})", eglGetError()));
            }
            let (mut major, mut minor) = (0, 0);
            if eglInitialize(display, &mut major, &mut minor) == 0 {
                return Err(format!("eglInitialize failed ({:#x})", eglGetError()));
            }
            eglBindAPI(EGL_OPENGL_ES_API);

            let config_attributes = [
                EGL_SURFACE_TYPE,
                EGL_WINDOW_BIT,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES2_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];
            let mut config: EglConfig = ptr::null_mut();
            let mut count = 0;
            if eglChooseConfig(display, config_attributes.as_ptr(), &mut config, 1, &mut count) == 0
                || count == 0
            {
                eglTerminate(display);
                return Err(format!("no EGL config ({:#x})", eglGetError()));
            }

            let window = wl_egl_window_create(wl_surface, width, height);
            if window.is_null() {
                eglTerminate(display);
                return Err("wl_egl_window_create failed".into());
            }

            let surface = eglCreateWindowSurface(display, config, window, ptr::null());
            if surface.is_null() {
                wl_egl_window_destroy(window);
                eglTerminate(display);
                return Err(format!("eglCreateWindowSurface failed ({:#x})", eglGetError()));
            }

            let context_attributes = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
            let context = eglCreateContext(display, config, ptr::null_mut(), context_attributes.as_ptr());
            if context.is_null() {
                eglDestroySurface(display, surface);
                wl_egl_window_destroy(window);
                eglTerminate(display);
                return Err(format!("eglCreateContext failed ({:#x})", eglGetError()));
            }

            if eglMakeCurrent(display, surface, surface, context) == 0 {
                eglDestroyContext(display, context);
                eglDestroySurface(display, surface);
                wl_egl_window_destroy(window);
                eglTerminate(display);
                return Err(format!("eglMakeCurrent failed ({:#x})", eglGetError()));
            }

            Ok(Self {
                display,
                surface,
                context,
                window,
                width,
                height,
            })
        }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    pub fn resize(&mut self, width: i32, height: i32) {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == (self.width, self.height) {
            return;
        }
        self.width = width;
        self.height = height;
        unsafe {
            wl_egl_window_resize(self.window, width, height, 0, 0);
        }
    }

    pub fn make_current(&self) {
        unsafe {
            eglMakeCurrent(self.display, self.surface, self.surface, self.context);
        }
    }

    pub fn swap(&self) {
        unsafe {
            eglSwapBuffers(self.display, self.surface);
        }
    }

    /// Fills the surface with a colour, as a first test that the whole
    /// subsurface/EGL path is alive.
    pub fn clear(&self, red: f32, green: f32, blue: f32) {
        type ClearColor = unsafe extern "C" fn(f32, f32, f32, f32);
        type Clear = unsafe extern "C" fn(u32);
        type Viewport = unsafe extern "C" fn(i32, i32, i32, i32);

        unsafe {
            let name = c"glClearColor";
            let clear_color: Option<ClearColor> = std::mem::transmute(proc_address(name.as_ptr()));
            let name = c"glClear";
            let clear: Option<Clear> = std::mem::transmute(proc_address(name.as_ptr()));
            let name = c"glViewport";
            let viewport: Option<Viewport> = std::mem::transmute(proc_address(name.as_ptr()));

            if let Some(viewport) = viewport {
                viewport(0, 0, self.width, self.height);
            }
            if let (Some(clear_color), Some(clear)) = (clear_color, clear) {
                clear_color(red, green, blue, 1.0);
                clear(0x4000); // GL_COLOR_BUFFER_BIT
            }
        }
    }
}

impl Drop for GpuSurface {
    fn drop(&mut self) {
        unsafe {
            eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            eglDestroySurface(self.display, self.surface);
            eglDestroyContext(self.display, self.context);
            eglTerminate(self.display);
            wl_egl_window_destroy(self.window);
        }
    }
}
