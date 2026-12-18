//! libmpv backend: decode, audio output and video frames.
//!
//! Video frames come out of mpv's software render API (the only render API
//! that can hand pixels to GPUI, which takes CPU image buffers). Hardware
//! decoding is left enabled with `hwdec=auto`, so the decoder uses V4L2/VA-API
//! when the device offers it; the frame is then converted to RGB for GPUI.
//!
//! Everything mpv-related (handle, render context, rendering) runs on one
//! worker thread. The UI sends commands and receives frames over channels.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gpui::RenderImage;

#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvRenderParam {
    type_: c_int,
    data: *mut c_void,
}

const MPV_EVENT_SHUTDOWN: c_int = 1;

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

// mpv_render_param_type
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;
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
    fn mpv_wait_event(ctx: *mut MpvHandle, timeout: f64) -> *const MpvEvent;
    fn mpv_render_context_create(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut MpvRenderParam,
    ) -> c_int;
    fn mpv_render_context_render(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam) -> c_int;
    fn mpv_render_context_update(ctx: *mut MpvRenderContext) -> u64;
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
    SetMaxWidth(u32),
    SetHwdec(bool),
    Quit,
}

pub struct Mpv {
    commands: Sender<Command>,
    frames: Receiver<Arc<RenderImage>>,
    state: Arc<Mutex<PlaybackState>>,
    join: Option<JoinHandle<()>>,
}

impl Mpv {
    pub fn new() -> Self {
        let (command_tx, command_rx) = mpsc::channel();
        let (frame_tx, frame_rx) = mpsc::sync_channel(2);
        let state = Arc::new(Mutex::new(PlaybackState {
            volume: 100.0,
            speed: 1.0,
            idle: true,
            ..PlaybackState::default()
        }));

        let worker_state = state.clone();
        let join = std::thread::Builder::new()
            .name("mpv".into())
            .spawn(move || worker(command_rx, frame_tx, worker_state))
            .ok();

        Self {
            commands: command_tx,
            frames: frame_rx,
            state,
            join,
        }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// The newest rendered frame, if one arrived since the last call.
    pub fn poll_frame(&self) -> Option<Arc<RenderImage>> {
        let mut latest = None;
        while let Ok(frame) = self.frames.try_recv() {
            latest = Some(frame);
        }
        latest
    }

    pub fn state(&self) -> PlaybackState {
        self.state.lock().unwrap().clone()
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn set_option(mpv: *mut MpvHandle, name: &str, value: &str) {
    let name = CString::new(name).unwrap();
    let value = CString::new(value).unwrap();
    unsafe {
        mpv_set_option_string(mpv, name.as_ptr(), value.as_ptr());
    }
}

fn command_string(mpv: *mut MpvHandle, command: &str) {
    let command = CString::new(command).unwrap();
    unsafe {
        mpv_command_string(mpv, command.as_ptr());
    }
}

fn load_file(mpv: *mut MpvHandle, url: &str) {
    let name = CString::new("loadfile").unwrap();
    let value = CString::new(url).unwrap();
    let replace = CString::new("replace").unwrap();
    let args = [name.as_ptr(), value.as_ptr(), replace.as_ptr(), ptr::null()];
    unsafe {
        mpv_command(mpv, args.as_ptr());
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

fn set_double(mpv: *mut MpvHandle, name: &str, value: f64) {
    let name = CString::new(name).unwrap();
    let mut value = value;
    unsafe {
        mpv_set_property(mpv, name.as_ptr(), MPV_FORMAT_DOUBLE, &mut value as *mut f64 as *mut c_void);
    }
}

fn worker(commands: Receiver<Command>, frames: SyncSender<Arc<RenderImage>>, state: Arc<Mutex<PlaybackState>>) {
    unsafe {
        let mpv = mpv_create();
        if mpv.is_null() {
            return;
        }

        for (name, value) in [
            ("vo", "libmpv"),
            ("hwdec", "auto"),
            ("config", "no"),
            ("terminal", "no"),
            ("idle", "yes"),
            ("keep-open", "yes"),
            ("audio-client-name", "Audio Share Video"),
            ("force-window", "no"),
        ] {
            set_option(mpv, name, value);
        }

        if mpv_initialize(mpv) < 0 {
            mpv_terminate_destroy(mpv);
            return;
        }

        let api = CString::new("sw").unwrap();
        let mut create_params = [
            MpvRenderParam { type_: MPV_RENDER_PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
            MpvRenderParam { type_: MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
        ];
        let mut render: *mut MpvRenderContext = ptr::null_mut();
        if mpv_render_context_create(&mut render, mpv, create_params.as_mut_ptr()) < 0 {
            mpv_terminate_destroy(mpv);
            return;
        }

        let format = CString::new("bgr0").unwrap();
        let mut max_width: u32 = 1024;
        let mut buffer: Vec<u8> = Vec::new();
        let mut running = true;
        let mut last_state = Instant::now() - Duration::from_secs(1);

        while running {
            loop {
                match commands.try_recv() {
                    Ok(Command::Load(url)) => load_file(mpv, &url),
                    Ok(Command::TogglePause) => command_string(mpv, "cycle pause"),
                    Ok(Command::Seek(position)) => seek(mpv, position, "absolute"),
                    Ok(Command::SeekBy(delta)) => seek(mpv, delta, "relative"),
                    Ok(Command::SetVolume(volume)) => set_double(mpv, "volume", volume),
                    Ok(Command::ToggleMute) => command_string(mpv, "cycle mute"),
                    Ok(Command::CycleAudio) => command_string(mpv, "cycle audio"),
                    Ok(Command::CycleSubtitle) => command_string(mpv, "cycle sub"),
                    Ok(Command::SetSpeed(speed)) => set_double(mpv, "speed", speed),
                    Ok(Command::SetMaxWidth(width)) => max_width = width.clamp(320, 1920),
                    Ok(Command::SetHwdec(enabled)) => {
                        let value = CString::new(if enabled { "auto" } else { "no" }).unwrap();
                        let name = CString::new("hwdec").unwrap();
                        mpv_set_property_string(mpv, name.as_ptr(), value.as_ptr());
                    }
                    Ok(Command::Quit) => {
                        running = false;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        running = false;
                        break;
                    }
                }
            }
            if !running {
                break;
            }

            let paused = get_flag(mpv, "pause").unwrap_or(true);
            let timeout = if paused { 0.05 } else { 0.005 };
            let event = mpv_wait_event(mpv, timeout);
            if !event.is_null() && (*event).event_id == MPV_EVENT_SHUTDOWN {
                break;
            }

            if last_state.elapsed() >= Duration::from_millis(200) {
                last_state = Instant::now();
                let mut snapshot = state.lock().unwrap();
                snapshot.time = get_f64(mpv, "time-pos").unwrap_or(0.0);
                snapshot.duration = get_f64(mpv, "duration").unwrap_or(0.0);
                snapshot.paused = paused;
                snapshot.volume = get_f64(mpv, "volume").unwrap_or(100.0);
                snapshot.muted = get_flag(mpv, "mute").unwrap_or(false);
                snapshot.speed = get_f64(mpv, "speed").unwrap_or(1.0);
                snapshot.width = get_i64(mpv, "dwidth").unwrap_or(0);
                snapshot.height = get_i64(mpv, "dheight").unwrap_or(0);
                snapshot.title = get_string(mpv, "media-title").unwrap_or_default();
                snapshot.hwdec = get_string(mpv, "hwdec-current").unwrap_or_default();
                snapshot.idle = get_flag(mpv, "idle-active").unwrap_or(true);
            }

            if mpv_render_context_update(render) & 1 != 0 {
                let width = get_i64(mpv, "dwidth").unwrap_or(0);
                let height = get_i64(mpv, "dheight").unwrap_or(0);
                if width > 0 && height > 0 {
                    let out_width = (width as u32).min(max_width) as usize;
                    let out_height = ((height as f64) * (out_width as f64 / width as f64)).round().max(1.0) as usize;
                    let stride = out_width * 4;
                    let needed = stride * out_height;
                    if buffer.len() != needed {
                        buffer.resize(needed, 0);
                    }

                    let mut size: [c_int; 2] = [out_width as c_int, out_height as c_int];
                    let mut stride_value = stride;
                    let mut block_for_target: c_int = 0;
                    let mut render_params = [
                        MpvRenderParam { type_: MPV_RENDER_PARAM_SW_SIZE, data: size.as_mut_ptr() as *mut c_void },
                        MpvRenderParam { type_: MPV_RENDER_PARAM_SW_FORMAT, data: format.as_ptr() as *mut c_void },
                        MpvRenderParam { type_: MPV_RENDER_PARAM_SW_STRIDE, data: &mut stride_value as *mut usize as *mut c_void },
                        MpvRenderParam { type_: MPV_RENDER_PARAM_SW_POINTER, data: buffer.as_mut_ptr() as *mut c_void },
                        MpvRenderParam { type_: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, data: &mut block_for_target as *mut c_int as *mut c_void },
                        MpvRenderParam { type_: MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
                    ];

                    if mpv_render_context_render(render, render_params.as_mut_ptr()) >= 0 {
                        // bgr0 leaves the fourth byte as garbage; GPUI reads it as alpha.
                        for pixel in buffer.chunks_exact_mut(4) {
                            pixel[3] = 255;
                        }
                        let pixels = std::mem::take(&mut buffer);
                        if let Some(image) = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
                            out_width as u32,
                            out_height as u32,
                            pixels,
                        ) {
                            let frame = image::Frame::new(image);
                            match frames.try_send(Arc::new(RenderImage::new(vec![frame]))) {
                                Ok(()) | Err(TrySendError::Full(_)) => {}
                                Err(TrySendError::Disconnected(_)) => running = false,
                            }
                        }
                    }
                }
            }
        }

        mpv_render_context_free(render);
        mpv_terminate_destroy(mpv);

        let mut snapshot = state.lock().unwrap();
        snapshot.idle = true;
        snapshot.title.clear();
    }
}
