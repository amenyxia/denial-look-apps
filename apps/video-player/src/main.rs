//! Video for Linux phones: mpv does the decoding and audio, GPUI draws the
//! window, the video surface and all the touch controls.

mod config;
mod egl;
mod mpv;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use denial_look::mobile::{GESTURE_INSET, GROUP_HEIGHT, ISLAND_GAP, TOUCH};
use denial_look::{INSET, Look, Tween, decelerate, lerp, motion};
use denial_look_gpui::input::{Submitted, TextInput};
use denial_look_gpui::{
    Icon, backing, color, control_fill, glass_group, icon, island, island_run, modal_layer, say,
    solid,
};
use gpui::{
    App, AsyncApp, Bounds, Context, DispatchPhase, Div, Entity, Focusable, Font, FontWeight,
    Hsla, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render,
    SharedString, Stateful, Task, TitlebarOptions, TouchDragEvent, TouchPhase, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, canvas, div, point,
    prelude::*, px, size,
};
use gpui_platform::application;

use crate::config::Settings;
use crate::mpv::{Command, Mpv, PlaybackState, ScaleMode};

const PAD: f32 = 14.0;

actions!(video_player, [Back]);

/// A short eased fade, for controls that appear and disappear, on Denial's
/// glass group timing and decelerate curve.
#[derive(Clone, Copy)]
struct Fade {
    from: f32,
    to: f32,
    tween: Option<Tween>,
}

impl Fade {
    fn settled(value: f32) -> Self {
        Self { from: value, to: value, tween: None }
    }

    fn to_value(&mut self, from: f32, to: f32, look: &Look) {
        if (from - to).abs() < 0.001 {
            *self = Self::settled(to);
        } else {
            *self = Self {
                from,
                to,
                tween: Some(look.tween(motion::GROUP_FADE)),
            };
        }
    }

    fn value(&self, now: Instant) -> f32 {
        match self.tween {
            Some(tween) => lerp(self.from, self.to, decelerate(tween.progress(now))),
            None => self.to,
        }
    }

    fn running(&self, now: Instant) -> bool {
        self.tween.is_some_and(|tween| tween.running(now))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Open,
    Prefs,
}

pub struct VideoApp {
    look: Look,
    font: Font,
    focus_handle: gpui::FocusHandle,
    status_top: f32,

    mpv: Mpv,
    state: PlaybackState,

    url: Entity<TextInput>,
    settings: Settings,
    loaded: bool,
    controls: bool,
    panel: Option<Panel>,
    panel_motion: Option<Tween>,
    panel_closing: Option<Tween>,

    scrubbing: Option<f64>,
    seek_bounds: Rc<Cell<Bounds<Pixels>>>,
    video_bounds: Rc<Cell<Bounds<Pixels>>>,
    surface_size: Rc<Cell<(i32, i32)>>,
    window_size: Rc<Cell<(f32, f32)>>,
    surface_scale: Rc<Cell<f32>>,
    video_rect: Rc<Cell<(f32, f32, f32, f32)>>,
    seek_feedback: Option<(f64, Instant)>,
    last_tap: Option<Instant>,
    controls_fade: Fade,
    controls_deadline: Option<Instant>,

    gpu: Option<egl::GpuSurface>,
    subsurface: Option<gpui::WaylandSubsurface>,

    _ticker: Task<()>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Focusable for VideoApp {
    fn focus_handle(&self, _: &App) -> gpui::FocusHandle {
        self.focus_handle.clone()
    }
}

impl VideoApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, initial: Option<String>) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);

        let url = cx.new(|cx| TextInput::new(say("https://… or /path/to/video.mp4"), &look, 1, cx));
        let settings = Settings::load();
        let hwdec = settings.hwdec;

        let mut mpv = Mpv::new();
        let (window_size, scale) = window
            .wayland_surface_metrics()
            .map(|(size, scale)| (size, scale.round().max(1.0)))
            .unwrap_or((window.bounds().size, window.scale_factor().round().max(1.0)));
        let surface_width = (f32::from(window_size.width) * scale) as i32;
        let surface_height = (f32::from(window_size.height) * scale) as i32;
        let mut gpu = None;
        let mut subsurface_handle = None;
        if let Some(handles) = window.wayland_handles() {
            if let Some(subsurface) = window.create_subsurface() {
                match egl::GpuSurface::new(handles.display, subsurface.surface, surface_width, surface_height) {
                    Ok(surface) => {
                        mpv.attach_gl();
                        gpu = Some(surface);
                        subsurface_handle = Some(subsurface);
                    }
                    Err(error) => eprintln!("egl: {error}"),
                }
            } else {
                eprintln!("no subsurface support");
            }
        } else {
            eprintln!("no wayland handles");
        }

        let has_initial = initial.is_some();
        let panel_motion = (!has_initial).then(|| look.tween(motion::IN));
        let mut view = Self {
            look,
            font,
            focus_handle: cx.focus_handle(),
            status_top,
            mpv,
            state: PlaybackState {
                volume: 100.0,
                speed: 1.0,
                idle: true,
                ..PlaybackState::default()
            },
            url,
            settings,
            loaded: false,
            controls: true,
            panel: (!has_initial).then_some(Panel::Open),
            panel_motion,
            panel_closing: None,
            scrubbing: None,
            seek_bounds: Rc::new(Cell::new(Bounds::default())),
            video_bounds: Rc::new(Cell::new(Bounds::default())),
            surface_size: Rc::new(Cell::new((surface_width, surface_height))),
            window_size: Rc::new(Cell::new((0.0, 0.0))),
            surface_scale: Rc::new(Cell::new(1.0)),
            video_rect: Rc::new(Cell::new((0.0, 0.0, 0.0, 0.0))),
            seek_feedback: None,
            last_tap: None,
            controls_fade: Fade::settled(1.0),
            controls_deadline: None,
            gpu,
            subsurface: subsurface_handle,
            _ticker: cx.spawn(async move |this, cx| Self::tick_forever(this, cx).await),
            _subscriptions: insets.into_iter().collect(),
        };

        view._subscriptions.push(cx.subscribe_in(
            &view.url,
            window,
            |this, _, _: &Submitted, window, cx| this.open_media(window, cx),
        ));
        view.mpv.send(Command::SetHwdec(hwdec));
        view.mpv.send(Command::SetScale(match view.settings.scale_mode.as_str() {
            "fill" => ScaleMode::Fill,
            "stretch" => ScaleMode::Stretch,
            _ => ScaleMode::Fit,
        }));
        if let Some(url) = initial {
            view.url.update(cx, |input, cx| input.set_text(url, cx));
            view.open_media(window, cx);
        }
        view
    }

    // ---------------------------------------------------------- state

    async fn tick_forever(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        loop {
            let wait = match this.update(cx, |view, _| view.wait()) {
                Ok(wait) => wait,
                Err(_) => return,
            };
            cx.background_executor().timer(wait).await;
            if this.update(cx, |view, cx| view.tick(cx)).is_err() {
                return;
            }
        }
    }

    fn wait(&self) -> Duration {
        if self.seek_feedback.is_some() {
            return Duration::from_millis(16);
        }
        if self.state.paused || self.state.idle {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(16)
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.mpv.update();
        if let Some(gpu) = &mut self.gpu {
            let (_, _, logical_width, logical_height) = self.video_rect.get();
            let scale = self.surface_scale.get().round().max(1.0);
            let (width, height) = (
                (logical_width * scale).max(1.0) as i32,
                (logical_height * scale).max(1.0) as i32,
            );
            self.surface_size.set((width, height));
            let previous = gpu.size();
            gpu.resize(width, height);
            let resized = gpu.size() != previous;
            gpu.make_current();
            let (width, height) = gpu.size();
            if self.mpv.render(width, height, resized) {
                gpu.swap();
                self.mpv.report_swap();
            }
        }

        let mut changed = false;
        if self.mpv.state != self.state {
            self.state = self.mpv.state.clone();
            changed = true;
        }
        if let Some((_, at)) = self.seek_feedback {
            if at.elapsed() > Duration::from_millis(700) {
                self.seek_feedback = None;
                changed = true;
            }
        }

        // Hide the chrome a few seconds after the last interaction, like any
        // other player, but keep it up while paused, scrubbing or in a panel.
        if self.controls && self.loaded && self.panel.is_none() {
            if self.state.paused || self.scrubbing.is_some() {
                self.controls_deadline = Some(Instant::now() + Duration::from_secs(4));
            } else if self.controls_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                self.conceal_controls();
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn open_media(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url.read(cx).text().trim().to_owned();
        if url.is_empty() {
            return;
        }
        self.mpv.send(Command::Load(url));
        self.loaded = true;
        self.scrubbing = None;
        self.seek_feedback = None;
        self.reveal_controls();
        self.close_panel(window, cx);
        cx.notify();
    }

    fn reveal_controls(&mut self) {
        let now = Instant::now();
        let from = self.controls_fade.value(now);
        self.controls = true;
        self.controls_fade.to_value(from, 1.0, &self.look);
        self.controls_deadline = Some(now + Duration::from_secs(4));
    }

    fn conceal_controls(&mut self) {
        let now = Instant::now();
        let from = self.controls_fade.value(now);
        self.controls = false;
        self.controls_fade.to_value(from, 0.0, &self.look);
        self.controls_deadline = None;
    }

    /// 0 as a panel starts to rise in, 1 once it is in place (or the reverse
    /// while it leaves).
    fn panel_appear(&self, now: Instant) -> f32 {
        if let Some(closing) = self.panel_closing {
            return 1.0 - decelerate(closing.progress(now));
        }
        self.panel_motion
            .map_or(1.0, |motion| decelerate(motion.progress(now)))
    }

    /// Opens a panel, rising in, or closes it when it is already open.
    fn toggle_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel == Some(panel) && self.panel_closing.is_none() {
            // With nothing loaded the open panel is the whole screen, so the
            // archive button keeps it up.
            if panel == Panel::Open && !self.loaded {
                return;
            }
            self.close_panel(window, cx);
        } else {
            self.panel = Some(panel);
            self.panel_motion = Some(self.look.tween(motion::IN));
            self.panel_closing = None;
            if panel != Panel::Open {
                // Leave the URL field's focus behind when switching away, so
                // the keyboard and caret go with it.
                window.focus(&self.focus_handle, cx);
            }
            cx.notify();
        }
    }

    /// Starts a panel leaving; it stays drawn until the tween ends.
    fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.is_some() && self.panel_closing.is_none() {
            // Release the URL field so the on-screen keyboard leaves with
            // the panel.
            window.focus(&self.focus_handle, cx);
            self.panel_closing = Some(self.look.tween(motion::OUT));
            if self.loaded {
                self.reveal_controls();
            }
            cx.notify();
        }
    }

    /// Drops a panel once its leaving tween is done.
    fn settle_panel(&mut self, now: Instant) {
        if self.panel_closing.is_some_and(|closing| !closing.running(now)) {
            self.panel_closing = None;
            self.panel_motion = None;
            self.panel = None;
        }
    }

    fn tap_video(&mut self, window: &mut Window, position: Point<Pixels>) {
        if !self.loaded || self.panel.is_some() {
            return;
        }
        let now = Instant::now();
        let double = self
            .last_tap
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(350));
        self.last_tap = if double { None } else { Some(now) };

        if double {
            // Double tap: sides seek, the middle toggles fullscreen.
            let bounds = self.video_bounds.get();
            let width = f32::from(bounds.size.width);
            let fraction = if width > 0.0 {
                ((f32::from(position.x) - f32::from(bounds.origin.x)) / width).clamp(0.0, 1.0)
            } else {
                0.5
            };
            if fraction < 0.3 || fraction > 0.7 {
                let step = self.settings.seek_step;
                let delta = if fraction < 0.3 { -step } else { step };
                self.mpv.send(Command::SeekBy(delta));
                self.seek_feedback = Some((delta, Instant::now()));
            } else {
                window.toggle_fullscreen();
            }
            // A seek or fullscreen change keeps the controls up.
            self.reveal_controls();
        } else if self.controls {
            self.conceal_controls();
        } else {
            self.reveal_controls();
        }
    }

    fn update_scrub(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let bounds = self.seek_bounds.get();
        let width = f32::from(bounds.size.width);
        if width <= 0.0 {
            return;
        }
        let fraction = ((f32::from(position.x) - f32::from(bounds.origin.x)) / width).clamp(0.0, 1.0);
        self.scrubbing = Some(f64::from(fraction) * self.state.duration.max(0.0));
        cx.notify();
    }

    // ---------------------------------------------------------- pieces

    fn secondary_color(&self) -> Hsla {
        solid(self.look.palette.secondary)
    }

    fn label(&self, text: &'static str) -> Div {
        div()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(solid(self.look.accent_text))
            .child(say(text.to_uppercase()))
    }

    fn secondary(&self, text: impl Into<SharedString>, size: f32) -> Div {
        div()
            .text_size(px(size))
            .text_color(self.secondary_color())
            .child(text.into())
    }

    /// Panels, bars and controls sit over the video plane while a file is
    /// loaded, where smoke glass would let the picture fight the text. Tint
    /// them deep with the palette's canvas so labels stay readable over any
    /// frame, in either appearance.
    fn over_video(&self, surface: Div) -> Div {
        if self.loaded {
            surface.bg(color(self.look.palette.canvas, 0.90))
        } else {
            surface
        }
    }

    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel_closing.is_none()
            && self.panel.is_some_and(|panel| self.loaded || panel != Panel::Open)
        {
            self.close_panel(window, cx);
        } else {
            window.remove_window();
        }
    }

    fn play_glyph(&self, playing: bool, ink: Hsla) -> gpui::AnyElement {
        if playing {
            div()
                .flex()
                .gap(px(5.))
                .child(div().w(px(6.)).h(px(22.)).rounded(px(2.)).bg(ink))
                .child(div().w(px(6.)).h(px(22.)).rounded(px(2.)).bg(ink))
                .into_any_element()
        } else {
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let center = bounds.center();
                    let side = f32::from(bounds.size.width.min(bounds.size.height));
                    let mut path = gpui::PathBuilder::fill();
                    path.move_to(point(center.x - px(side * 0.16), center.y - px(side * 0.24)));
                    path.line_to(point(center.x + px(side * 0.24), center.y));
                    path.line_to(point(center.x - px(side * 0.16), center.y + px(side * 0.24)));
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, ink);
                    }
                },
            )
            .size(px(26.))
            .into_any_element()
        }
    }

    fn round_button(
        &self,
        id: &'static str,
        glyph: Icon,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(40.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(control_fill(&self.look))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                on(this, window, cx);
                cx.notify();
            }))
            .child(icon(glyph, px(20.), solid(self.look.palette.foreground)))
    }

    fn text_button(
        &self,
        id: &'static str,
        text: &'static str,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(40.))
            .px(px(12.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(control_fill(&self.look))
            .cursor_pointer()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .child(say(text))
            .on_click(cx.listener(move |this, _, _, cx| {
                on(this, cx);
                cx.notify();
            }))
    }

    fn format_time(seconds: f64) -> String {
        let seconds = seconds.max(0.0) as u64;
        let hours = seconds / 3600;
        let minutes = (seconds % 3600) / 60;
        let rest = seconds % 60;
        if hours > 0 {
            format!("{hours}:{minutes:02}:{rest:02}")
        } else {
            format!("{minutes}:{rest:02}")
        }
    }

    // ---------------------------------------------------------- video

    fn video_surface(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let video_bounds = self.video_bounds.clone();
        div()
            .id("video-surface")
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, _cx| {
                    this.tap_video(window, event.position);
                }),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        video_bounds.set(bounds);
                    },
                )
                .size_full(),
            )
    }

    // ---------------------------------------------------------- controls

    fn seek_bar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let duration = self.state.duration.max(0.001);
        let position = self.scrubbing.unwrap_or(self.state.time);
        let fraction = (position / duration).clamp(0.0, 1.0) as f32;
        let seek_bounds = self.seek_bounds.clone();
        let scrubbing = self.scrubbing.is_some();
        let handle = cx.entity().downgrade();
        let track_color = control_fill(&self.look);
        let accent = solid(self.look.accent);
        let accent_on = solid(self.look.on_accent);

        div()
            .id("seek-bar")
            .relative()
            .h(px(48.))
            .w_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.update_scrub(event.position, cx);
                }),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        seek_bounds.set(bounds);

                        let handle = handle.clone();
                        window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                            if phase != DispatchPhase::Bubble {
                                return;
                            }
                            let width = f32::from(bounds.size.width);
                            let height = f32::from(bounds.size.height);
                            let from_left =
                                f32::from(event.start_position.x) - f32::from(bounds.origin.x);
                            let from_top =
                                f32::from(event.start_position.y) - f32::from(bounds.origin.y);
                            // Both axes: the bar runs across the screen, so an
                            // x-only check would let a touch anywhere claim it.
                            let started_on_bar = width > 0.0
                                && height > 0.0
                                && from_left >= 0.0
                                && from_left <= width
                                && from_top >= 0.0
                                && from_top <= height;

                            match event.phase {
                                TouchPhase::Started => {
                                    // A panel over the controls owns the touch;
                                    // the bar must not scrub under it.
                                    let blocked = handle
                                        .update(cx, |this, _| this.panel.is_some())
                                        .unwrap_or(true);
                                    if !started_on_bar || blocked {
                                        return;
                                    }
                                    window.prevent_default();
                                    let fraction = (from_left / width.max(1.0)).clamp(0.0, 1.0);
                                    let _ = handle.update(cx, |this, cx| {
                                        this.scrubbing = Some(
                                            f64::from(fraction) * this.state.duration.max(0.0),
                                        );
                                        cx.notify();
                                    });
                                }
                                TouchPhase::Moved => {
                                    let _ = handle.update(cx, |this, cx| {
                                        if this.scrubbing.is_some() {
                                            this.update_scrub(event.position, cx);
                                        }
                                    });
                                }
                                TouchPhase::Ended | TouchPhase::Cancelled => {
                                    let _ = handle.update(cx, |this, cx| {
                                        if let Some(position) = this.scrubbing.take() {
                                            this.mpv.send(Command::Seek(position));
                                        }
                                        cx.notify();
                                    });
                                }
                            }
                        });

                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        if width <= 0.0 || height <= 0.0 {
                            return;
                        }
                        let bar_height = if scrubbing { 12.0 } else { 6.0 };
                        let x = f32::from(bounds.origin.x);
                        let y = f32::from(bounds.origin.y) + (height - bar_height) / 2.0;

                        let mut track = gpui::PathBuilder::fill();
                        rounded_rect(&mut track, x, y, width, bar_height, bar_height / 2.0);
                        if let Ok(path) = track.build() {
                            window.paint_path(path, track_color);
                        }

                        let filled = width * fraction;
                        if filled > 0.5 {
                            let mut fill = gpui::PathBuilder::fill();
                            rounded_rect(&mut fill, x, y, filled, bar_height, bar_height / 2.0);
                            if let Ok(path) = fill.build() {
                                window.paint_path(path, accent);
                            }
                        }

                        let radius = if scrubbing { 11.0 } else { 6.0 };
                        let center = point(px(x + filled), px(y + bar_height / 2.0));
                        let mut thumb = gpui::PathBuilder::fill();
                        circle(&mut thumb, center, radius);
                        if let Ok(path) = thumb.build() {
                            window.paint_path(path, if scrubbing { accent_on } else { accent });
                        }
                        if scrubbing {
                            let mut inner = gpui::PathBuilder::fill();
                            circle(&mut inner, center, radius - 4.0);
                            if let Ok(path) = inner.build() {
                                window.paint_path(path, accent);
                            }
                        }
                    },
                )
                .size_full(),
            )
    }

    fn transport(&self, cx: &mut Context<Self>) -> Div {
        let playing = !self.state.paused;
        let ink = solid(self.look.on_accent);
        let time = self.scrubbing.unwrap_or(self.state.time);

        div()
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(self.secondary_color())
                    .child(say(format!(
                        "{} / {}",
                        Self::format_time(time),
                        Self::format_time(self.state.duration)
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.text_button("rewind", "−10s", cx, move |this, _| {
                        this.reveal_controls();
                        this.mpv.send(Command::SeekBy(-10.0));
                    }))
                    .child(
                        div()
                            .id("play-pause")
                            .size(px(56.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(solid(self.look.accent))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, _| {
                                this.reveal_controls();
                                this.mpv.send(Command::TogglePause);
                            }))
                            .child(self.play_glyph(playing, ink)),
                    )
                    .child(self.text_button("forward", "+10s", cx, move |this, _| {
                        this.reveal_controls();
                        this.mpv.send(Command::SeekBy(10.0));
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap(px(8.))
                    .child(self.round_button(
                        "mute",
                        if self.state.muted { Icon::Mute } else { Icon::Speaker },
                        cx,
                        |this, _, _| {
                            this.reveal_controls();
                            this.mpv.send(Command::ToggleMute);
                        },
                    ))
                    .child(
                        div()
                            .id("fullscreen")
                            .size(px(40.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(control_fill(&self.look))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reveal_controls();
                                window.toggle_fullscreen();
                                cx.notify();
                            }))
                            .child(icon(Icon::FitScreen, px(20.), solid(self.look.palette.foreground))),
                    ),
            )
    }

    fn top_bar(&self, cx: &mut Context<Self>) -> Div {
        let title: SharedString = if self.state.title.is_empty() {
            "Video".into()
        } else {
            self.state.title.clone().into()
        };
        div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(
                self.over_video(glass_group(&self.look))
                    .size_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(14.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(self.round_button("open", Icon::Archive, cx, |this, window, cx| {
                        this.toggle_panel(Panel::Open, window, cx);
                    }))
                    .child(self.round_button("prefs", Icon::Settings, cx, |this, window, cx| {
                        this.toggle_panel(Panel::Prefs, window, cx);
                    })),
            )
    }

    fn toggle_row(
        &self,
        title: &'static str,
        id: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        flip: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .child(div().flex_1().text_size(px(15.)).child(say(title)))
            .child(self.toggle(id, on, cx, flip))
    }

    fn toggle(
        &self,
        id: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        flip: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let (track, knob) = if on {
            (solid(self.look.accent), solid(self.look.on_accent))
        } else {
            (control_fill(&self.look), self.secondary_color())
        };
        div()
            .id(id)
            .w(px(45.))
            .h(px(26.))
            .p(px(3.))
            .flex()
            .when(on, |toggle| toggle.justify_end())
            .rounded_full()
            .bg(track)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                flip(this, cx);
                cx.notify();
            }))
            .child(div().size(px(20.)).rounded_full().bg(knob))
    }

    fn open_panel(&self, appear: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let rise = motion::IN_RISE * (1.0 - appear);
        div()
            .id("open-panel")
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .absolute()
            .top(px(self.status_top + INSET + GROUP_HEIGHT + 12. + rise))
            .left(px(INSET))
            .right(px(INSET))
            .opacity(appear)
            .child(
                self.over_video(island(&self.look))
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(self.label("Open Media"))
                    .child(
                        island_run(&self.look)
                            .h(px(TOUCH))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .child(self.url.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .child(
                                div()
                                    .id("open-button")
                                    .h(px(40.))
                                    .px(px(18.))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(solid(self.look.accent))
                                    .text_color(solid(self.look.on_accent))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .child(say("Open"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_media(window, cx)
                                    })),
                            ),
                    ),
            )
    }

    fn preferences(&self, appear: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let speed = self.state.speed;
        // mpv reports "no" when it falls back to software decoding (no
        // usable hardware decoder on the device, or the toggle is off).
        let hwdec = match self.state.hwdec.as_str() {
            "" | "no" => "Software".to_owned(),
            other => other.to_owned(),
        };
        let rise = motion::IN_RISE * (1.0 - appear);

        div()
            .id("prefs-panel")
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .absolute()
            .top(px(self.status_top + INSET + GROUP_HEIGHT + 12. + rise))
            .left(px(INSET))
            .right(px(INSET))
            .opacity(appear)
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP))
            .child(
                self.over_video(island(&self.look))
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(self.label("Playback"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .children([0.5f64, 1.0, 1.25, 1.5, 2.0].into_iter().map(|value| {
                                let selected = (speed - value).abs() < 0.001;
                                div()
                                    .id(("speed", (value * 100.0) as usize))
                                    .px(px(12.))
                                    .h(px(36.))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .when(selected, |chip| {
                                        chip.bg(solid(self.look.accent))
                                            .text_color(solid(self.look.on_accent))
                                    })
                                    .when(!selected, |chip| chip.bg(control_fill(&self.look)))
                                    .child(say(format!("{value}×")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mpv.send(Command::SetSpeed(value));
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(self.secondary("Double-tap seek", 14.))
                            .child(div().flex_1())
                            .children([5.0f64, 10.0, 15.0, 30.0].into_iter().map(|value| {
                                let selected = (self.settings.seek_step - value).abs() < 0.001;
                                div()
                                    .id(("seek-step", value as usize))
                                    .px(px(10.))
                                    .h(px(32.))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .when(selected, |chip| {
                                        chip.bg(solid(self.look.accent))
                                            .text_color(solid(self.look.on_accent))
                                    })
                                    .when(!selected, |chip| chip.bg(control_fill(&self.look)))
                                    .child(say(format!("{value:.0}s")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.seek_step = value;
                                        this.settings.save();
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(self.text_button("audio-track", "Audio Track", cx, |this, _| {
                                this.mpv.send(Command::CycleAudio)
                            }))
                            .child(self.text_button("subtitle-track", "Subtitle", cx, |this, _| {
                                this.mpv.send(Command::CycleSubtitle)
                            }))
                            .child(self.text_button("volume-down", "Vol −", cx, |this, _| {
                                this.mpv.send(Command::SetVolume((this.state.volume - 5.0).max(0.0)))
                            }))
                            .child(self.text_button("volume-up", "Vol +", cx, |this, _| {
                                this.mpv.send(Command::SetVolume((this.state.volume + 5.0).min(130.0)))
                            })),
                    ),
            )
            .child(
                self.over_video(island(&self.look))
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(self.label("Video"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(self.secondary("Scaling", 14.))
                            .child(div().flex_1())
                            .children(["fit", "fill", "stretch"].into_iter().enumerate().map(|(index, mode)| {
                                let selected = self.settings.scale_mode == mode;
                                let scale_mode = match index {
                                    1 => ScaleMode::Fill,
                                    2 => ScaleMode::Stretch,
                                    _ => ScaleMode::Fit,
                                };
                                div()
                                    .id(("scale-mode", index))
                                    .px(px(10.))
                                    .h(px(32.))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .when(selected, |chip| {
                                        chip.bg(solid(self.look.accent))
                                            .text_color(solid(self.look.on_accent))
                                    })
                                    .when(!selected, |chip| chip.bg(control_fill(&self.look)))
                                    .child(say(match mode {
                                        "fill" => "Fill",
                                        "stretch" => "Stretch",
                                        _ => "Fit",
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.settings.scale_mode = mode.to_owned();
                                        this.settings.save();
                                        this.mpv.send(Command::SetScale(scale_mode));
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(self.secondary("Zoom", 14.))
                            .child(div().flex_1())
                            .child(self.text_button("zoom-out", "−", cx, |this, _| {
                                this.mpv.send(Command::ZoomBy(-0.1))
                            }))
                            .child(self.text_button("zoom-reset", "Reset", cx, |this, _| {
                                this.mpv.send(Command::SetZoom(0.0));
                                this.mpv.send(Command::SetScale(match this.settings.scale_mode.as_str() {
                                    "fill" => ScaleMode::Fill,
                                    "stretch" => ScaleMode::Stretch,
                                    _ => ScaleMode::Fit,
                                }));
                            }))
                            .child(self.text_button("zoom-in", "+", cx, |this, _| {
                                this.mpv.send(Command::ZoomBy(0.1))
                            })),
                    )
                    .child(self.toggle_row("Hardware Decode", "hwdec-toggle", self.settings.hwdec, cx, |this, cx| {
                        this.settings.hwdec = !this.settings.hwdec;
                        this.settings.save();
                        this.mpv.send(Command::SetHwdec(this.settings.hwdec));
                        cx.notify();
                    }))
                    .child(self.secondary(format!("Current decoder: {hwdec}"), 13.)),
            )
            .child(
                self.over_video(island(&self.look))
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(self.label("Appearance"))
                    .child(self.toggle_row("Use wallpaper background", "background-toggle", self.settings.system_background, cx, |this, cx| {
                        this.settings.system_background = !this.settings.system_background;
                        this.settings.save();
                        cx.notify();
                    }))
                    .child(self.secondary(
                        "Fit shows the wallpaper around the picture; off keeps the player black.",
                        12.,
                    )),
            )
            .child(
                self.over_video(island(&self.look))
                    .p(px(PAD))
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(self.secondary("Video 0.1.0 · mpv backend", 12.))
                    .child(self.secondary("GPUI frontend", 12.)),
            )
    }

    fn bottom_controls(&self, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            // Keep the transport clear of the shell's home-gesture zone so a
            // tap on pause is never eaten by the navigation pill.
            .bottom(px(GESTURE_INSET + INSET))
            .child(
                self.over_video(glass_group(&self.look))
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(self.seek_bar(cx))
                    .child(self.transport(cx)),
            )
    }
}

impl Render for VideoApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        self.settle_panel(now);
        if let Some((surface_extent, scale)) = window.wayland_surface_metrics() {
            let (window_width, window_height) =
                (f32::from(surface_extent.width), f32::from(surface_extent.height));
            self.window_size.set((window_width, window_height));
            self.surface_scale.set(scale);

            // In Fit mode the video gets only its own rectangle; everything
            // around it stays the UI's (wallpaper, tint, controls). Fill and
            // Stretch want the whole window.
            let (video_width, video_height) =
                (self.state.width as f32, self.state.height as f32);
            let fit = self.settings.scale_mode == "fit" && self.settings.system_background;
            let rect = if fit {
                fit_rect(window_width, window_height, video_width, video_height)
            } else {
                (0.0, 0.0, window_width, window_height)
            };
            self.video_rect.set(rect);

            if let Some(subsurface) = self.subsurface {
                if self.state.width > 0 || !self.state.idle {
                    window.move_subsurface(subsurface, point(px(rect.0), px(rect.1)));
                    window.set_subsurface_size(subsurface, size(px(rect.2), px(rect.3)));
                } else {
                    // Nothing loaded yet: keep the empty black surface out of
                    // the way so the shell's wallpaper shows through.
                    window.move_subsurface(subsurface, point(px(-100000.), px(-100000.)));
                }
            }
        }

        let controls_opacity = if self.loaded {
            self.controls_fade.value(now)
        } else {
            1.0
        };
        let panel_appear = self.panel_appear(now);
        let panel = self.panel;
        // With nothing loaded the open panel is the screen itself; every
        // other panel dismisses on an outside tap, back to the video or idle.
        let dismissible = panel.is_some_and(|panel| self.loaded || panel != Panel::Open);
        let animating = self.controls_fade.running(now)
            || self
                .panel_motion
                .is_some_and(|motion| motion.running(now))
            || self
                .panel_closing
                .is_some_and(|motion| motion.running(now))
            || self.seek_feedback.is_some();
        denial_look_gpui::motion::drive(window, animating);

        div()
            .size_full()
            .relative()
            .key_context("VideoApp")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            // While a video is loaded the window stays transparent: the
            // tinted backing would sit over the video plane. The idle screen
            // uses the same backing as the other apps.
            .bg(if self.loaded {
                solid(0x000000).opacity(0.0)
            } else if self.settings.system_background {
                backing(&self.look)
            } else {
                solid(0x000000)
            })
            .font(self.font.clone())
            .text_color(solid(self.look.palette.foreground))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.scrubbing.is_some() {
                    this.update_scrub(event.position, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if let Some(position) = this.scrubbing.take() {
                    this.mpv.send(Command::Seek(position));
                }
                cx.notify();
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if let Some(position) = this.scrubbing.take() {
                    this.mpv.send(Command::Seek(position));
                }
                cx.notify();
            }))
            .child(self.video_surface(cx))
            .when(!self.loaded && self.state.idle && self.panel.is_none(), |root| {
                root.child(
                    div()
                        .absolute()
                        .top(px(self.status_top + INSET + GROUP_HEIGHT + 16.))
                        .left(px(INSET + 4.))
                        .right(px(INSET + 4.))
                        .text_size(px(14.))
                        .text_color(solid(self.look.palette.secondary))
                        .child(say("Open a file or stream with the archive button.")),
                )
            })
            .when(!self.loaded || controls_opacity > 0.01, |root| {
                root.child(self.top_bar(cx).opacity(controls_opacity))
            })
            .when(self.loaded && controls_opacity > 0.01, |root| {
                root.child(self.bottom_controls(cx).opacity(controls_opacity))
            })
            .when(dismissible, |root| {
                root.child(
                    modal_layer(motion::DIM_ALPHA * panel_appear)
                        .id("panel-dismiss")
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.panel_closing.is_none() {
                                this.close_panel(window, cx);
                            }
                        })),
                )
            })
            .when_some(panel, |root, panel| {
                root.child(match panel {
                    Panel::Open => self.open_panel(panel_appear, cx),
                    Panel::Prefs => self.preferences(panel_appear, cx),
                })
            })
            .when_some(self.seek_feedback.map(|(delta, at)| (delta, at)), |root, (delta, at)| {
                let elapsed = at.elapsed().as_secs_f32();
                let alpha = (elapsed / 0.08).min(1.0).min(((0.7 - elapsed) / 0.15).clamp(0.0, 1.0));
                root.child(
                    div()
                        .opacity(alpha)
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .when(delta < 0.0, |layer| layer.left_0().pl(px(160.)))
                        .when(delta > 0.0, |layer| layer.right_0().pr(px(160.)))
                        .child(
                            div()
                                .h(px(72.))
                                .px(px(20.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(solid(0x000000).opacity(0.65))
                                .text_size(px(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(say(if delta < 0.0 {
                                    format!("−{:.0}s", delta.abs())
                                } else {
                                    format!("+{delta:.0}s")
                                })),
                        ),
                )
            })
    }
}

/// The rectangle a video of `video_width` x `video_height` takes when fitted
/// inside a window, centered.
fn fit_rect(window_width: f32, window_height: f32, video_width: f32, video_height: f32) -> (f32, f32, f32, f32) {
    if video_width <= 0.0 || video_height <= 0.0 || window_width <= 0.0 || window_height <= 0.0 {
        return (0.0, 0.0, window_width.max(0.0), window_height.max(0.0));
    }
    let video_aspect = video_width / video_height;
    let window_aspect = window_width / window_height;
    let (width, height) = if video_aspect > window_aspect {
        (window_width, window_width / video_aspect)
    } else {
        (window_height * video_aspect, window_height)
    };
    ((window_width - width) / 2.0, (window_height - height) / 2.0, width, height)
}

fn rounded_rect(builder: &mut gpui::PathBuilder, x: f32, y: f32, width: f32, height: f32, radius: f32) {
    let r = radius.min(width / 2.0).min(height / 2.0);
    builder.move_to(point(px(x + r), px(y)));
    builder.line_to(point(px(x + width - r), px(y)));
    builder.arc_to(point(px(r), px(r)), px(0.), false, true, point(px(x + width), px(y + r)));
    builder.line_to(point(px(x + width), px(y + height - r)));
    builder.arc_to(point(px(r), px(r)), px(0.), false, true, point(px(x + width - r), px(y + height)));
    builder.line_to(point(px(x + r), px(y + height)));
    builder.arc_to(point(px(r), px(r)), px(0.), false, true, point(px(x), px(y + height - r)));
    builder.line_to(point(px(x), px(y + r)));
    builder.arc_to(point(px(r), px(r)), px(0.), false, true, point(px(x + r), px(y)));
    builder.close();
}

fn circle(builder: &mut gpui::PathBuilder, center: Point<Pixels>, radius: f32) {
    let radii = point(px(radius), px(radius));
    builder.move_to(point(center.x + px(radius), center.y));
    builder.arc_to(radii, px(0.), false, true, point(center.x - px(radius), center.y));
    builder.arc_to(radii, px(0.), false, true, point(center.x + px(radius), center.y));
    builder.close();
}

fn main() {
    // A media path or URL can be passed on the command line. File managers
    // hand us file:// URIs through the desktop entry, so unwrap those.
    let initial = std::env::args().nth(1).map(|arg| {
        arg.strip_prefix("file://")
            .map(std::string::ToString::to_string)
            .unwrap_or(arg)
    });

    application()
        .with_assets(denial_look_gpui::Assets)
        .run(|cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            cx.bind_keys([
                KeyBinding::new("back", Back, None),
                KeyBinding::new("escape", Back, None),
            ]);
            denial_look_gpui::input::bind_keys(cx);

            let bounds = Bounds::centered(None, size(px(540.), px(1100.)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background: WindowBackgroundAppearance::Transparent,
                    titlebar: Some(TitlebarOptions {
                        title: Some("Video".into()),
                        ..Default::default()
                    }),
                    app_id: Some("io.github.coffeecode3d.Video".into()),
                    ..Default::default()
                },
                move |window, cx| cx.new(move |cx| VideoApp::new(window, cx, initial)),
            );
            opened.detach();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
}
