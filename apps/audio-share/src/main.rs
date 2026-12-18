//! Audio Share for Linux phones, drawn with Denial's own materials
//! (denial-look / denial-look-gpui) in Rust with GPUI.
//!
//! The playback engine lives in `client.rs` and `audio.rs`; this file is the
//! window: the server fields, the play button, and the audio settings.

mod audio;
mod client;
mod config;
mod mpris;

use std::sync::mpsc;
use std::time::Duration;

use denial_look::mobile::{
    CONTENT_EDGE, GROUP_HEIGHT, ISLAND_GAP, TOUCH, content_bottom, content_top,
};
use denial_look::{INSET, Look};
use denial_look_gpui::input::TextInput;
use denial_look_gpui::{
    Icon, backing, chip, control_fill, glass_group, icon, island, island_run, say, solid,
};
use gpui::{
    AnyElement, App, AsyncApp, Bounds, Context, Div, ElementId, Entity, Focusable, Font,
    FontWeight, Hsla, PathBuilder, Render, SharedString, Stateful, Task, TitlebarOptions,
    WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowOptions, canvas, div,
    point, prelude::*, px, relative, size,
};
use gpui_platform::application;

use crate::client::{Controller, Status};
use crate::config::Saved;
use crate::mpris::{Command, Mpris};

const PAD: f32 = 14.0;
const COLUMN: f32 = 560.0;

pub struct AudioShare {
    look: Look,
    font: Font,
    focus_handle: gpui::FocusHandle,
    /// Where the status bar leaves the window, lp.
    status_top: f32,

    host: Entity<TextInput>,
    port: Entity<TextInput>,
    device: Entity<TextInput>,

    controller: Controller,
    status: Status,
    active: bool,

    mpris: Option<Mpris>,
    mpris_commands: mpsc::Receiver<Command>,

    volume: f32,
    muted: bool,
    latency: u32,
    retry_delay: u32,
    auto_reconnect: bool,
    saved: Saved,

    _ticker: Task<()>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Focusable for AudioShare {
    fn focus_handle(&self, _: &App) -> gpui::FocusHandle {
        self.focus_handle.clone()
    }
}

impl AudioShare {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, autoplay: bool) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let saved = Saved::load();

        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);

        let host = cx.new(|cx| {
            let mut input = TextInput::new(say("192.168.1.50"), &look, 1, cx);
            input.set_text(saved.host.clone(), cx);
            input
        });
        let port = cx.new(|cx| {
            let mut input = TextInput::new(say("65530"), &look, 1, cx);
            input.set_text(saved.port.clone(), cx);
            input
        });
        let device = cx.new(|cx| {
            let mut input = TextInput::new(say("default"), &look, 1, cx);
            input.set_text(saved.device.clone(), cx);
            input
        });

        let controller = Controller::new();
        controller.set_gain_linear(saved.volume);
        controller.set_muted(saved.muted);
        controller.set_auto_reconnect(saved.auto_reconnect);
        controller.set_retry_delay(saved.retry_delay);

        let (mpris_commands, mpris_receiver) = mpsc::channel();
        let mpris = Mpris::start(mpris_commands);

        let mut view = Self {
            look,            font,
            focus_handle: cx.focus_handle(),
            status_top,
            host,
            port,
            device,
            controller,
            status: Status {
                state: "Stopped".into(),
                detail: String::new(),
            },
            active: false,
            mpris,
            mpris_commands: mpris_receiver,
            volume: saved.volume,
            muted: saved.muted,
            latency: saved.latency,
            retry_delay: saved.retry_delay,
            auto_reconnect: saved.auto_reconnect,
            saved,
            _ticker: cx.spawn(async move |this, cx| Self::tick_forever(this, cx).await),
            _subscriptions: insets.into_iter().collect(),
        };

        let focus = view.host.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        if autoplay {
            view.toggle_play(cx);
        }
        view
    }

    // ---------------------------------------------------------- state

    async fn tick_forever(this: WeakEntity<Self>, cx: &mut AsyncApp) {
        loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            if this.update(cx, |view, cx| view.tick(cx)).is_err() {
                return;
            }
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        while let Ok(command) = self.mpris_commands.try_recv() {
            match command {
                Command::Play => {
                    if !self.active {
                        self.toggle_play(cx);
                    }
                }
                Command::Pause => {
                    if self.active {
                        self.controller.stop();
                        self.active = false;
                    }
                }
                Command::PlayPause => self.toggle_play(cx),
                Command::Stop => {
                    self.controller.stop();
                    self.active = false;
                }
                Command::SetVolume(volume) => {
                    self.volume = (volume as f32).clamp(0.0, 2.0);
                    self.controller.set_gain_linear(self.volume);
                }
                Command::Quit => {
                    cx.quit();
                    return;
                }
            }
        }

        let (status, active) = self.controller.snapshot();
        let mut changed = false;
        if status.state != self.status.state || status.detail != self.status.detail {
            self.status = status;
            changed = true;
        }
        if active != self.active {
            self.active = active;
            changed = true;
        }

        if let Some(mpris) = &self.mpris {
            mpris.set_playback(if self.active { "Playing" } else { "Stopped" });
            mpris.set_volume(self.volume as f64);
            if self.active {
                let host = self.host.read(cx).text().to_owned();
                let port = self.port.read(cx).text().to_owned();
                mpris.set_metadata("Audio Share", &format!("{host}:{port}"));
            }
        }

        self.persist(cx);
        if changed {
            cx.notify();
        }
    }

    /// Reads the fields and settings and writes the config when anything moved.
    fn persist(&mut self, cx: &mut Context<Self>) {
        let host = self.host.read(cx).text().to_owned();
        let port = self.port.read(cx).text().to_owned();
        let mut device = self.device.read(cx).text().to_owned();
        if device.is_empty() {
            device = "default".into();
        }

        let changed = host != self.saved.host
            || port != self.saved.port
            || device != self.saved.device
            || self.volume != self.saved.volume
            || self.muted != self.saved.muted
            || self.latency != self.saved.latency
            || self.retry_delay != self.saved.retry_delay
            || self.auto_reconnect != self.saved.auto_reconnect;

        if changed {
            self.saved = Saved {
                host,
                port,
                device,
                volume: self.volume,
                muted: self.muted,
                latency: self.latency,
                retry_delay: self.retry_delay,
                auto_reconnect: self.auto_reconnect,
                wallpaper_background: self.saved.wallpaper_background,
            };
            self.saved.save();
        }
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.active {
            self.controller.stop();
        } else {
            let host = self.host.read(cx).text().trim().to_owned();
            let port: u16 = self.port.read(cx).text().trim().parse().unwrap_or(0);
            if host.is_empty() || port == 0 {
                self.status.state = "Enter a server address".into();
                self.status.detail = "Host and port are required".into();
                cx.notify();
                return;
            }
            let mut device = self.device.read(cx).text().trim().to_owned();
            if device.is_empty() {
                device = "default".into();
            }
            self.controller.start(host, port, device, self.latency);
        }
        cx.notify();
    }

    fn change_volume(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.volume = (self.volume + delta).clamp(0.0, 2.0);
        self.controller.set_gain_linear(self.volume);
        self.persist(cx);
        cx.notify();
    }

    fn flip_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.controller.set_muted(self.muted);
        self.persist(cx);
        cx.notify();
    }

    fn change_latency(&mut self, delta: i64, cx: &mut Context<Self>) {
        self.latency = (self.latency as i64 + delta).clamp(20, 2000) as u32;
        self.persist(cx);
        cx.notify();
    }

    fn change_retry(&mut self, delta: i64, cx: &mut Context<Self>) {
        self.retry_delay = (self.retry_delay as i64 + delta).clamp(1, 60) as u32;
        self.controller.set_retry_delay(self.retry_delay);
        self.persist(cx);
        cx.notify();
    }

    fn flip_reconnect(&mut self, cx: &mut Context<Self>) {
        self.auto_reconnect = !self.auto_reconnect;
        self.controller.set_auto_reconnect(self.auto_reconnect);
        self.persist(cx);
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

    fn reading(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(22.))
            .line_height(relative(1.2))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text.into())
    }

    fn secondary(&self, text: impl Into<SharedString>, size: f32) -> Div {
        div()
            .text_size(px(size))
            .text_color(self.secondary_color())
            .child(text.into())
    }

    fn section(&self, title: &'static str, body: Div) -> Div {
        island(&self.look)
            .p(px(PAD))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(self.label(title))
            .child(body)
    }

    fn field(&self, input: &Entity<TextInput>, width: Option<f32>) -> Div {
        let shell = island_run(&self.look)
            .h(px(TOUCH))
            .px(px(12.))
            .flex()
            .items_center();
        let shell = match width {
            Some(width) => shell.w(px(width)),
            None => shell.flex_1(),
        };
        shell.child(input.clone())
    }

    fn play_glyph(&self, playing: bool, ink: Hsla) -> AnyElement {
        if playing {
            div()
                .flex()
                .gap(px(6.))
                .child(div().w(px(7.)).h(px(24.)).rounded(px(2.)).bg(ink))
                .child(div().w(px(7.)).h(px(24.)).rounded(px(2.)).bg(ink))
                .into_any_element()
        } else {
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let center = bounds.center();
                    let side = f32::from(bounds.size.width.min(bounds.size.height));
                    let mut path = PathBuilder::fill();
                    path.move_to(point(center.x - px(side * 0.16), center.y - px(side * 0.24)));
                    path.line_to(point(center.x + px(side * 0.24), center.y));
                    path.line_to(point(center.x - px(side * 0.16), center.y + px(side * 0.24)));
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, ink);
                    }
                },
            )
            .size(px(28.))
            .into_any_element()
        }
    }

    fn play_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let playing = self.active;
        let ink = solid(self.look.on_accent);
        div()
            .id("play")
            .flex_none()
            .size(px(64.))
            .rounded_full()
            .bg(solid(self.look.accent))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(|style| style.opacity(0.85))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx)))
            .child(self.play_glyph(playing, ink))
    }

    fn round_button(
        &self,
        id: &'static str,
        glyph: Icon,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(36.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(control_fill(&self.look))
            .cursor_pointer()
            .hover(|style| style.opacity(0.8))
            .on_click(cx.listener(move |this, _, _, cx| {
                on(this, cx);
                cx.notify();
            }))
            .child(icon(glyph, px(18.), solid(self.look.palette.foreground)))
    }

    fn stepper(
        &self,
        title: &'static str,
        value: String,
        glyph: Icon,
        minus_id: &'static str,
        plus_id: &'static str,
        cx: &mut Context<Self>,
        minus: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        plus: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icon(glyph, px(20.), self.secondary_color()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(div().text_size(px(15.)).child(say(title)))
                    .child(self.secondary(value, 13.)),
            )
            .child(self.round_button(minus_id, Icon::Minus, cx, minus))
            .child(self.round_button(plus_id, Icon::Plus, cx, plus))
    }

    fn toggle(
        &self,
        id: impl Into<ElementId>,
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

    // ---------------------------------------------------------- islands

    fn connection(&self, cx: &mut Context<Self>) -> Div {
        self.section(
            "Server",
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(self.field(&self.host, None))
                        .child(self.field(&self.port, Some(88.))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .child(self.play_button(cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(self.reading(self.status.state.clone()))
                                .child(self.secondary(self.status.detail.clone(), 13.)),
                        ),
                ),
        )
    }

    fn audio(&self, cx: &mut Context<Self>) -> Div {
        self.section(
            "Audio",
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(self.stepper(
                    "Volume",
                    format!("{:.2}", self.volume),
                    Icon::Speaker,
                    "volume-minus",
                    "volume-plus",
                    cx,
                    |this, cx| this.change_volume(-0.05, cx),
                    |this, cx| this.change_volume(0.05, cx),
                ))
                .child(self.toggle_row("Mute", "mute-toggle", self.muted, cx, |this, cx| {
                    this.flip_mute(cx)
                }))
                .child(self.stepper(
                    "Buffer Latency",
                    format!("{} ms", self.latency),
                    Icon::Timer,
                    "latency-minus",
                    "latency-plus",
                    cx,
                    |this, cx| this.change_latency(-50, cx),
                    |this, cx| this.change_latency(50, cx),
                )),
        )
    }

    fn settings(&self, cx: &mut Context<Self>) -> Div {
        self.section(
            "Settings",
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(self.secondary("ALSA Device", 13.))
                        .child(self.field(&self.device, None)),
                )
                .child(self.toggle_row(
                    "Auto Reconnect",
                    "reconnect-toggle",
                    self.auto_reconnect,
                    cx,
                    |this, cx| this.flip_reconnect(cx),
                ))
                .child(self.toggle_row(
                    "Use wallpaper background",
                    "background-toggle",
                    self.saved.wallpaper_background,
                    cx,
                    |this, cx| {
                        this.saved.wallpaper_background = !this.saved.wallpaper_background;
                        this.saved.save();
                        cx.notify();
                    },
                ))
                .child(self.stepper(
                    "Retry Delay",
                    format!("{} s", self.retry_delay),
                    Icon::Retry,
                    "retry-minus",
                    "retry-plus",
                    cx,
                    |this, cx| this.change_retry(-1, cx),
                    |this, cx| this.change_retry(1, cx),
                ))
                .child(self.secondary("Version 0.1.0 · protocol from mkckr0/audio-share", 12.)),
        )
    }

    fn top_group(&self) -> Div {
        div()
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .child(
                glass_group(&self.look)
                    .size_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(17.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(say("Audio Share")),
                    )
                    .child(chip(&self.look).child(say(if self.active {
                        "Playing"
                    } else {
                        "Idle"
                    }))),
            )
    }
}

impl Render for AudioShare {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = div()
            .id("content")
            .size_full()
            .overflow_y_scroll()
            .px(px(CONTENT_EDGE))
            .pt(px(self.status_top + INSET + content_top()))
            .pb(px(content_bottom(0.0, 0.0, 0.0)))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(ISLAND_GAP))
            .child(
                div()
                    .w_full()
                    .max_w(px(COLUMN))
                    .flex()
                    .flex_col()
                    .gap(px(ISLAND_GAP))
                    .child(self.connection(cx))
                    .child(self.audio(cx))
                    .child(self.settings(cx)),
            );

        div()
            .size_full()
            .relative()
            .key_context("AudioShare")
            .track_focus(&self.focus_handle)
            .bg(if self.saved.wallpaper_background {
                backing(&self.look)
            } else {
                solid(0x000000)
            })
            .font(self.font.clone())
            .text_color(solid(self.look.palette.foreground))
            .child(content)
            .child(self.top_group())
    }
}

fn main() {
    // Opens a connection as soon as the window is up; handy for testing and
    // for autostarting on a headless phone.
    let autoplay = std::env::args().any(|arg| arg == "--autoplay");

    application()
        .with_assets(denial_look_gpui::Assets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            denial_look_gpui::input::bind_keys(cx);

            let bounds = Bounds::centered(None, size(px(540.), px(1100.)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background: WindowBackgroundAppearance::Transparent,
                    titlebar: Some(TitlebarOptions {
                        title: Some("Audio Share".into()),
                        ..Default::default()
                    }),
                    app_id: Some("io.github.mkckr0.AudioShare".into()),
                    ..Default::default()
                },
                move |window, cx| cx.new(|cx| AudioShare::new(window, cx, autoplay)),
            );
            opened.detach();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
        });
}
