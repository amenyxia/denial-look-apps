//! libmpv on the UI thread, rendering through the OpenGL render API into the
//! EGL subsurface GPUI created.
//!
//! This is the full GPU path: mpv decodes (hardware decoding when available)
//! and draws straight into the GL surface; the compositor puts it under
//! GPUI's UI. No frame ever goes through the CPU.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;

#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvOpenglInitParams {
    get_proc_address:
        Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void>,
    get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
struct MpvOpenglFbo {
    fbo: c_int,
    w: c_int,
    h: c_int,
    internal_format: c_int,
}

#[repr(C)]
struct MpvRenderParam {
    type_: c_int,
    data: *mut c_void,
}

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
const MPV_RENDER_PARAM_INVALID: c_int = 0;

#[link(name = "mpv")]
unsafe extern "C" {
    fn mpv_create() -> *mut MpvHandle;
    fn mpv_initialize(ctx: *mut MpvHandle) -> c_int;
    fn mpv_terminate_destroy(ctx: *mut MpvHandle);
    fn mpv_set_option_string(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
    fn mpv_set_property(ctx: *mut MpvHandle, name: *const c_char, format: c_int, data: *mut c_void) -> c_int;
    fn mpv_set_property_string(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int;
    fn mpv_get_property(ctx: *mut MpvHandle, name: *const c_char, format: c_int, data: *mut c_void) -> c_int;
    fn mpv_get_property_string(ctx: *mut MpvHandle, name: *const c_char) -> *mut c_char;
    fn mpv_free(data: *mut c_void);
    fn mpv_command(ctx: *mut MpvHandle, args: *const *const c_char) -> c_int;
    fn mpv_command_string(ctx: *mut MpvHandle, args: *const c_char) -> c_int;
    fn mpv_render_context_create(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut MpvRenderParam,
    ) -> c_int;
    fn mpv_render_context_render(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam) -> c_int;
    fn mpv_render_context_update(ctx: *mut MpvRenderContext) -> u64;
    fn mpv_render_context_report_swap(ctx: *mut MpvRenderContext);
    fn mpv_render_context_free(ctx: *mut MpvRenderContext);
}

#[derive(Clone, Default, PartialEq)]
pub struct PlaybackState {
    pub title: String,
    pub time: f64,
    pub duration: f64,
    pub paused: bool,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub width: i64,
    pub height: i64,
    pub hwdec: String,
    pub idle: bool,
}

pub enum Command {
    Load(String),
    TogglePause,
    Seek(f64),
    SeekBy(f64),
    SetVolume(f64),
    ToggleMute,
    CycleAudio,
    CycleSubtitle,
    SetSpeed(f64),
    SetHwdec(bool),
    SetScale(ScaleMode),
    ZoomBy(f64),
    SetZoom(f64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ScaleMode {
    /// Whole picture, letterboxed.
    Fit,
    /// Whole screen, cropping the overflow.
    Fill,
    /// Whole screen, ignoring the aspect ratio.
    Stretch,
}

pub struct Mpv {
    handle: *mut MpvHandle,
    render: *mut MpvRenderContext,
    pub state: PlaybackState,
}

impl Mpv {
    pub fn new() -> Self {
        unsafe {
            let handle = mpv_create();
            let mut state = PlaybackState {
                volume: 100.0,
                speed: 1.0,
                idle: true,
                ..PlaybackState::default()
            };

            if !handle.is_null() {
                for (name, value) in [
                    ("vo", "libmpv"),
                    ("hwdec", "auto"),
                    ("config", "no"),
                    ("terminal", "no"),
                    ("idle", "yes"),
                    ("keep-open", "yes"),
                    ("audio-client-name", "Audio Share Video"),
                    // Draw the UI in GPUI, never in mpv: no on-screen
                    // controls, messages or key bindings on the video plane.
                    ("osc", "no"),
                    ("osd-level", "0"),
                    ("osd-bar", "no"),
                    ("osd-msg1", ""),
                    ("osd-msg2", ""),
                    ("osd-msg3", ""),
                    ("input-default-bindings", "no"),
                    ("input-vo-keyboard", "no"),
                    ("load-scripts", "no"),
                ] {
                    let name = CString::new(name).unwrap();
                    let value = CString::new(value).unwrap();
                    mpv_set_option_string(handle, name.as_ptr(), value.as_ptr());
                }
                if mpv_initialize(handle) < 0 {
                    mpv_terminate_destroy(handle);
                    return Self {
                        handle: ptr::null_mut(),
                        render: ptr::null_mut(),
                        state,
                    };
                }
                state.hwdec = get_string(handle, "hwdec-current").unwrap_or_default();
            }

            Self {
                handle,
                render: ptr::null_mut(),
                state,
            }
        }
    }

    /// Creates the GL render context on the current EGL context.
    pub fn attach_gl(&mut self) -> bool {
        if self.handle.is_null() || !self.render.is_null() {
            return false;
        }
        unsafe {
            let mut init = MpvOpenglInitParams {
                get_proc_address: Some(gl_proc_address),
                get_proc_address_ctx: ptr::null_mut(),
            };
            let api = CString::new("opengl").unwrap();
            let mut params = [
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_API_TYPE,
                    data: api.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                    data: &mut init as *mut MpvOpenglInitParams as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_INVALID,
                    data: ptr::null_mut(),
                },
            ];
            mpv_render_context_create(&mut self.render, self.handle, params.as_mut_ptr()) >= 0
        }
    }

    pub fn send(&mut self, command: Command) {
        if self.handle.is_null() {
            return;
        }
        match command {
            Command::Load(url) => unsafe {
                let name = CString::new("loadfile").unwrap();
                let value = CString::new(url).unwrap();
                let replace = CString::new("replace").unwrap();
                let args = [name.as_ptr(), value.as_ptr(), replace.as_ptr(), ptr::null()];
                mpv_command(self.handle, args.as_ptr());
            },
            Command::TogglePause => command_string(self.handle, "cycle pause"),
            Command::Seek(seconds) => seek(self.handle, seconds, "absolute"),
            Command::SeekBy(seconds) => seek(self.handle, seconds, "relative"),
            Command::SetVolume(volume) => set_double(self.handle, "volume", volume),
            Command::ToggleMute => command_string(self.handle, "cycle mute"),
            Command::CycleAudio => command_string(self.handle, "cycle audio"),
            Command::CycleSubtitle => command_string(self.handle, "cycle sub"),
            Command::SetSpeed(speed) => set_double(self.handle, "speed", speed),
            Command::SetScale(mode) => {
                let command = match mode {
                    ScaleMode::Fit => "set panscan 0; set keepaspect yes",
                    ScaleMode::Fill => "set keepaspect yes; set panscan 1",
                    ScaleMode::Stretch => "set keepaspect no; set panscan 0",
                };
                command_string(self.handle, command);
            }
            Command::ZoomBy(delta) => {
                command_string(self.handle, &format!("add video-zoom {delta:.2}"));
            }
            Command::SetZoom(zoom) => {
                command_string(self.handle, &format!("set video-zoom {zoom:.2}"));
            }
            Command::SetHwdec(enabled) => unsafe {
                let name = CString::new("hwdec").unwrap();
                let value = CString::new(if enabled { "auto" } else { "no" }).unwrap();
                mpv_set_property_string(self.handle, name.as_ptr(), value.as_ptr());
            },
        }
    }

    pub fn update(&mut self) {
        if self.handle.is_null() {
            return;
        }
        unsafe {
            self.state.time = get_f64(self.handle, "time-pos").unwrap_or(0.0);
            self.state.duration = get_f64(self.handle, "duration").unwrap_or(0.0);
            self.state.paused = get_flag(self.handle, "pause").unwrap_or(true);
            self.state.volume = get_f64(self.handle, "volume").unwrap_or(100.0);
            self.state.muted = get_flag(self.handle, "mute").unwrap_or(false);
            self.state.speed = get_f64(self.handle, "speed").unwrap_or(1.0);
            self.state.width = get_i64(self.handle, "dwidth").unwrap_or(0);
            self.state.height = get_i64(self.handle, "dheight").unwrap_or(0);
            self.state.title = get_string(self.handle, "media-title").unwrap_or_default();
            self.state.hwdec = get_string(self.handle, "hwdec-current").unwrap_or_default();
            self.state.idle = get_flag(self.handle, "idle-active").unwrap_or(true);
        }
    }

    /// Renders the next video frame into the current default framebuffer.
    /// Returns whether a frame was drawn.
    pub fn render(&mut self, width: i32, height: i32, force: bool) -> bool {
        if self.render.is_null() || width <= 0 || height <= 0 {
            return false;
        }
        unsafe {
            // Forced renders redraw the previous frame (mpv documents this),
            // which is what a resize needs while paused or at end of file.
            if !force && mpv_render_context_update(self.render) & 1 == 0 {
                return false;
            }
            let mut fbo = MpvOpenglFbo {
                fbo: 0,
                w: width,
                h: height,
                internal_format: 0,
            };
            let mut block_for_target: c_int = 0;
            let mut flip_y: c_int = 1;
            let mut params = [
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_OPENGL_FBO,
                    data: &mut fbo as *mut MpvOpenglFbo as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_FLIP_Y,
                    data: &mut flip_y as *mut c_int as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                    data: &mut block_for_target as *mut c_int as *mut c_void,
                },
                MpvRenderParam {
                    type_: MPV_RENDER_PARAM_INVALID,
                    data: ptr::null_mut(),
                },
            ];
            mpv_render_context_render(self.render, params.as_mut_ptr()) >= 0
        }
    }

    pub fn report_swap(&self) {
        if !self.render.is_null() {
            unsafe { mpv_render_context_report_swap(self.render) };
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        unsafe {
            if !self.render.is_null() {
                mpv_render_context_free(self.render);
            }
            if !self.handle.is_null() {
                mpv_terminate_destroy(self.handle);
            }
        }
    }
}

unsafe extern "C" fn gl_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    unsafe { crate::egl::proc_address(name) }
}

fn command_string(mpv: *mut MpvHandle, command: &str) {
    let command = CString::new(command).unwrap();
    unsafe {
        mpv_command_string(mpv, command.as_ptr());
    }
}

fn seek(mpv: *mut MpvHandle, seconds: f64, mode: &str) {
    let name = CString::new("seek").unwrap();
    let value = CString::new(format!("{seconds:.3}")).unwrap();
    let mode = CString::new(mode).unwrap();
    let args = [name.as_ptr(), value.as_ptr(), mode.as_ptr(), ptr::null()];
    unsafe {
        mpv_command(mpv, args.as_ptr());
    }
}

fn set_double(mpv: *mut MpvHandle, name: &str, value: f64) {
    let name = CString::new(name).unwrap();
    let mut value = value;
    unsafe {
        mpv_set_property(mpv, name.as_ptr(), MPV_FORMAT_DOUBLE, &mut value as *mut f64 as *mut c_void);
    }
}

fn get_f64(mpv: *mut MpvHandle, name: &str) -> Option<f64> {
    let name = CString::new(name).unwrap();
    let mut value = 0f64;
    let rc = unsafe { mpv_get_property(mpv, name.as_ptr(), MPV_FORMAT_DOUBLE, &mut value as *mut f64 as *mut c_void) };
    (rc >= 0).then_some(value)
}

fn get_i64(mpv: *mut MpvHandle, name: &str) -> Option<i64> {
    let name = CString::new(name).unwrap();
    let mut value = 0i64;
    let rc = unsafe { mpv_get_property(mpv, name.as_ptr(), MPV_FORMAT_INT64, &mut value as *mut i64 as *mut c_void) };
    (rc >= 0).then_some(value)
}

fn get_flag(mpv: *mut MpvHandle, name: &str) -> Option<bool> {
    let name = CString::new(name).unwrap();
    let mut value = 0 as c_int;
    let rc = unsafe { mpv_get_property(mpv, name.as_ptr(), MPV_FORMAT_FLAG, &mut value as *mut c_int as *mut c_void) };
    (rc >= 0).then_some(value != 0)
}

fn get_string(mpv: *mut MpvHandle, name: &str) -> Option<String> {
    let name = CString::new(name).unwrap();
    unsafe {
        let value = mpv_get_property_string(mpv, name.as_ptr());
        if value.is_null() {
            return None;
        }
        let text = CStr::from_ptr(value).to_string_lossy().into_owned();
        mpv_free(value as *mut c_void);
        Some(text)
    }
}
