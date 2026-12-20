//! Gallery for Linux phones: the pictures in `~/Pictures` as a grid of
//! albums, and a full-screen viewer with pinch zoom, swipes between photos
//! and the details of each one, drawn with GPUI and Denial's mobile
//! materials.

mod config;
mod icons;
mod photos;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use config::Settings;
use denial_look::mobile::{CONTENT_EDGE, GESTURE_INSET, GROUP_HEIGHT, ISLAND_GAP};
use denial_look::{INSET, Look, Spring, Tween, ease_in, ease_out_cubic, lerp, motion, springs};
use denial_look_gpui::{
    Icon, Item, backing, chip, control_fill, glass_group, grid_row, grid_rows, icon, island,
    island_list, list_state, modal_layer, modal_sheet, say, solid,
};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, DispatchPhase, Div, ElementId, Focusable, Font,
    FontWeight, Hsla, KeyBinding, ListState, ObjectFit, Pixels, Render, SharedString,
    Stateful, Subscription, TitlebarOptions, TouchDragEvent, TouchPhase, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, actions, canvas, div, img, point,
    prelude::*, px, size,
};
use gpui_platform::application;
use photos::{Album, Photo};

use crate::icons::AppIcon;

const PAD: f32 = 14.0;
/// The album chips' row under the top group.
const CHIP_ROW: f32 = 34.0;
/// Between tiles.
const TILE_GAP: f32 = 6.0;
const TILE_RADIUS: f32 = 14.0;
/// How far a photo zooms on a double tap, and the most a pinch may go.
const ZOOM: f32 = 2.5;
const ZOOM_MAX: f32 = 4.0;
/// A swipe this share of the window's width commits to the next photo.
const SWIPE: f32 = 0.22;

actions!(gallery, [Back]);

/// A glyph to draw: one of the app's own, or one of Denial's.
#[derive(Clone, Copy)]
enum Glyph {
    App(AppIcon),
    Builtin(Icon),
}

/// The photo the details sheet is about, and the size its header gave.
#[derive(Clone)]
struct Info {
    photo: Photo,
    dimensions: Option<(u32, u32)>,
}

/// A touch dragging the photo in the viewer.
#[derive(Clone, Copy)]
struct Drag {
    start: (f32, f32),
    pan: (f32, f32),
}

/// A committed swipe: `slide` travels from `from` to `to` over `tween`,
/// then the viewer moves `dir` photos (1 previous, -1 next).
#[derive(Clone, Copy)]
struct Fling {
    from: f32,
    to: f32,
    tween: Tween,
    dir: i32,
}

/// The full-screen photo viewer.
struct Viewer {
    /// The photo's place among the visible ones.
    index: usize,
    /// Where the tile was when it opened, for the zoom-open.
    source: Option<Bounds<Pixels>>,
    /// 1 is fit to the window; more is zoomed in.
    zoom: Spring,
    /// Pan while zoomed, in lp from the centre.
    pan: (f32, f32),
    /// Sideways travel in lp: the photo under the finger, and the swipes.
    slide: Spring,
    fling: Option<Fling>,
    drag: Option<Drag>,
    /// Whether the chrome should show, and its fade.
    controls: bool,
    controls_fade: Spring,
    /// When a single tap toggled the chrome, and whether it was showing
    /// before, so the first tap of a double tap can be undone.
    tap: Option<(Instant, bool)>,
}

impl Viewer {
    fn new(look: &Look, index: usize, source: Option<Bounds<Pixels>>) -> Self {
        Self {
            index,
            source,
            zoom: look.spring(springs::SETTLE, 1.0),
            pan: (0.0, 0.0),
            slide: look.spring(springs::SNAPPY, 0.0).pixels(),
            fling: None,
            drag: None,
            controls: true,
            controls_fade: look.spring(springs::SNAPPY, 1.0),
            tap: None,
        }
    }
}

pub struct GalleryApp {
    look: Look,
    font: Font,
    focus_handle: gpui::FocusHandle,
    status_top: f32,
    /// The window's size this frame, for gestures and the viewer.
    viewport: (f32, f32),

    settings: Settings,
    root: PathBuf,
    pictures: PathBuf,
    photos: Vec<Photo>,
    albums: Vec<Album>,
    visible: Vec<usize>,
    loading: bool,
    error: Option<String>,
    generation: u64,

    /// `None` shows every album.
    album: Option<String>,
    favorites_only: bool,

    list: ListState,
    /// Thumbnails made so far, by photo id, and the ones being made.
    thumbs: HashMap<String, PathBuf>,
    pending: HashSet<String>,
    /// Where each tile was painted this frame, for the viewer's opening.
    cell_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,

    viewer: Option<Viewer>,
    viewer_open: Option<Tween>,
    viewer_close: Option<Tween>,
    info: Option<Info>,
    overlay: Option<Tween>,
    closing: Option<Tween>,

    /// A photo named on the command line, opened once the scan finds it.
    pending_open: Option<PathBuf>,
    page_spring: Spring,

    _subscriptions: Vec<Subscription>,
}

impl Focusable for GalleryApp {
    fn focus_handle(&self, _: &App) -> gpui::FocusHandle {
        self.focus_handle.clone()
    }
}

impl GalleryApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, initial: Option<String>) -> Self {
        let look = Look::load();
        let font = gpui::font(look.font_family(&cx.text_system().all_font_names()));
        let (status_top, insets) =
            denial_look_gpui::under_status_bar(window, cx, |this: &mut Self| &mut this.status_top);
        let subscriptions: Vec<Subscription> = insets.into_iter().collect();

        let mut root = photos::pictures_dir();
        let mut pending_open = None;
        if let Some(arg) = initial {
            let path = PathBuf::from(arg);
            if path.is_dir() {
                root = path;
            } else if path.is_file() {
                root = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| root.clone());
                pending_open = Some(path);
            }
        }

        let page_spring = look.spring(springs::GENTLE, 0.0);
        let mut view = Self {
            look,
            font,
            focus_handle: cx.focus_handle(),
            status_top,
            viewport: (0.0, 0.0),
            settings: Settings::load(),
            pictures: root.clone(),
            root,
            photos: Vec::new(),
            albums: Vec::new(),
            visible: Vec::new(),
            loading: true,
            error: None,
            generation: 0,
            album: None,
            favorites_only: false,
            list: list_state(0),
            thumbs: HashMap::new(),
            pending: HashSet::new(),
            cell_bounds: Rc::new(RefCell::new(HashMap::new())),
            viewer: None,
            viewer_open: None,
            viewer_close: None,
            info: None,
            overlay: None,
            closing: None,
            pending_open,
            page_spring,
            _subscriptions: subscriptions,
        };
        window.focus(&view.focus_handle, cx);
        view.scan(cx);
        view.page_spring.set_target(1.0, Instant::now());
        view
    }

    // ------------------------------------------------------------ state

    fn ink(&self) -> Hsla {
        solid(self.look.palette.foreground)
    }

    fn secondary(&self) -> Hsla {
        solid(self.look.palette.secondary)
    }

    fn accent(&self) -> Hsla {
        solid(self.look.accent)
    }

    fn error_color(&self) -> Hsla {
        solid(self.look.palette.error)
    }

    /// Where content starts under the top group.
    fn triple(&self) -> f32 {
        self.status_top + INSET + GROUP_HEIGHT + ISLAND_GAP
    }

    fn columns(&self) -> usize {
        3
    }

    fn photo_at(&self, visible_ix: usize) -> Option<&Photo> {
        self.visible
            .get(visible_ix)
            .and_then(|&index| self.photos.get(index))
    }

    /// Reads `~/Pictures` (or the folder given on the command line) in the
    /// background, then shows what it found.
    fn scan(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let root = self.root.clone();
        self.loading = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let library = cx.background_spawn(async move { photos::scan(&root) }).await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let photos::Library {
                    photos,
                    albums,
                    pictures,
                    error,
                } = library;
                this.loading = false;
                this.error = error;
                this.photos = photos;
                this.albums = albums;
                this.pictures = pictures;
                this.refresh_visible();
                if let Some(path) = this.pending_open.take()
                    && let Some(index) = this
                        .visible
                        .iter()
                        .position(|&ix| this.photos[ix].path == path)
                {
                    this.open_viewer(index, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Rebuilds what the grid shows from the album and favorites filters.
    fn refresh_visible(&mut self) {
        let album = self.album.clone();
        let favorites_only = self.favorites_only;
        let favorites = &self.settings.favorites;
        self.visible = self
            .photos
            .iter()
            .enumerate()
            .filter(|(_, photo)| album.as_deref().is_none_or(|name| photo.album == name))
            .filter(|(_, photo)| !favorites_only || favorites.contains(&photo.id()))
            .map(|(index, _)| index)
            .collect();
        let rows = grid_rows(self.visible.len(), self.columns());
        self.list.reset(rows.max(1));
    }

    fn select_album(&mut self, album: Option<String>, favorites: bool, cx: &mut Context<Self>) {
        self.album = album;
        self.favorites_only = favorites;
        self.refresh_visible();
        cx.notify();
    }

    fn toggle_favorites(&mut self, cx: &mut Context<Self>) {
        self.favorites_only = !self.favorites_only;
        self.refresh_visible();
        cx.notify();
    }

    fn toggle_favorite(&mut self, photo: &Photo, cx: &mut Context<Self>) {
        let id = photo.id();
        if !self.settings.favorites.remove(&id) {
            self.settings.favorites.insert(id);
        }
        self.settings.save();
        if self.viewer.is_none() {
            self.refresh_visible();
        }
        cx.notify();
    }

    /// Makes a tile's thumbnail if it is missing, once, in the background.
    fn ensure_thumb(&mut self, photo: &Photo, cx: &mut Context<Self>) {
        let id = photo.id();
        if self.thumbs.contains_key(&id) || self.pending.contains(&id) {
            return;
        }
        let Some(path) = photos::thumb_path(photo) else {
            return;
        };
        if path.is_file() {
            self.thumbs.insert(id, path);
            return;
        }
        self.pending.insert(id.clone());
        let photo = photo.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { photos::generate_thumb(&photo) })
                .await;
            this.update(cx, |this, cx| {
                this.pending.remove(&id);
                if let Ok(path) = result {
                    this.thumbs.insert(id, path);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // ----------------------------------------------------------- viewer

    fn viewer_appear(&self, now: Instant) -> f32 {
        if let Some(closing) = self.viewer_close {
            1.0 - ease_in(closing.progress(now))
        } else {
            self.viewer_open
                .map_or(1.0, |tween| ease_out_cubic(tween.progress(now)))
        }
    }

    fn open_viewer(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(photo) = self.photo_at(index) else {
            return;
        };
        let source = self.cell_bounds.borrow().get(&photo.id()).copied();
        self.viewer = Some(Viewer::new(&self.look, index, source));
        self.viewer_open = Some(self.look.tween(motion::IN));
        self.viewer_close = None;
        self.info = None;
        self.overlay = None;
        self.closing = None;
        cx.notify();
    }

    fn close_viewer(&mut self, cx: &mut Context<Self>) {
        if self.viewer.is_none() || self.viewer_close.is_some() {
            return;
        }
        self.viewer_close = Some(self.look.tween(motion::OUT));
        self.viewer_open = None;
        self.info = None;
        cx.notify();
    }

    /// Moves one photo over: -1 previous, 1 next, on the same slide a swipe
    /// makes.
    fn step(&mut self, delta: i32, cx: &mut Context<Self>) {
        let width = self.viewport.0.max(1.0);
        let count = self.visible.len();
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let allowed = if delta < 0 {
            viewer.index > 0
        } else {
            viewer.index + 1 < count
        };
        if !allowed || viewer.fling.is_some() {
            return;
        }
        let dir = if delta < 0 { 1 } else { -1 };
        viewer.fling = Some(Fling {
            from: 0.0,
            to: dir as f32 * width,
            tween: self.look.tween(200),
            dir,
        });
        cx.notify();
    }

    fn toggle_zoom(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if let Some(viewer) = self.viewer.as_mut() {
            let target = if viewer.zoom.target() > 1.05 {
                1.0
            } else {
                ZOOM
            };
            viewer.zoom.set_target(target, now);
            if target <= 1.05 {
                viewer.pan = (0.0, 0.0);
            }
        }
        cx.notify();
    }

    fn viewer_pinch(&mut self, delta: f32, cx: &mut Context<Self>) {
        if self.sheet_open() {
            return;
        }
        let now = Instant::now();
        if let Some(viewer) = self.viewer.as_mut() {
            let target = (viewer.zoom.target() * (1.0 + delta)).clamp(1.0, ZOOM_MAX);
            viewer.zoom.set_target(target, now);
            if target <= 1.001 {
                viewer.pan = (0.0, 0.0);
            }
        }
        cx.notify();
    }

    fn viewer_tap(&mut self, event: &ClickEvent, cx: &mut Context<Self>) {
        let now = Instant::now();
        if event.click_count() >= 2 {
            // The first tap of the double tap toggled the chrome; put it
            // back the way it was before zooming.
            if let Some(viewer) = self.viewer.as_mut()
                && let Some((at, before)) = viewer.tap.take()
                && now.duration_since(at) < Duration::from_millis(900)
                && viewer.controls != before
            {
                viewer.controls = before;
                let target = if before { 1.0 } else { 0.0 };
                viewer.controls_fade.set_target(target, now);
            }
            self.toggle_zoom(cx);
            return;
        }
        if let Some(viewer) = self.viewer.as_mut() {
            let before = viewer.controls;
            viewer.controls = !before;
            viewer.tap = Some((now, before));
            let target = if viewer.controls { 1.0 } else { 0.0 };
            viewer.controls_fade.set_target(target, now);
            cx.notify();
        }
    }

    /// Claims a touch on the photo, not on the chrome over it.
    fn viewer_touch_start(&mut self, event: &TouchDragEvent) -> bool {
        let now = Instant::now();
        if self.sheet_open() || self.viewer_appear(now) < 0.9 {
            return false;
        }
        let y = f32::from(event.start_position.y);
        let chrome = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.controls && viewer.controls_fade.value() > 0.4);
        if chrome {
            let top = self.status_top + INSET + GROUP_HEIGHT + 6.0;
            let bottom = self.viewport.1 - (GESTURE_INSET + INSET + GROUP_HEIGHT + 6.0);
            if y < top || y > bottom {
                return false;
            }
        }
        let Some(viewer) = self.viewer.as_mut() else {
            return false;
        };
        viewer.fling = None;
        viewer.drag = Some(Drag {
            start: (f32::from(event.start_position.x), y),
            pan: viewer.pan,
        });
        true
    }

    fn viewer_touch_move(&mut self, event: &TouchDragEvent, cx: &mut Context<Self>) {
        let now = Instant::now();
        let width = self.viewport.0.max(1.0);
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let Some(drag) = viewer.drag else {
            return;
        };
        match event.phase {
            TouchPhase::Moved => {
                let dx = f32::from(event.position.x) - drag.start.0;
                let dy = f32::from(event.position.y) - drag.start.1;
                if viewer.zoom.value() > 1.02 {
                    viewer.pan = (drag.pan.0 + dx, drag.pan.1 + dy);
                } else {
                    viewer.slide.jump(dx);
                }
                cx.notify();
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                viewer.drag = None;
                let dx = f32::from(event.position.x) - drag.start.0;
                if viewer.zoom.value() > 1.02 {
                    // The pan stays; the next frame clamps it.
                } else if event.phase == TouchPhase::Ended && dx.abs() > width * SWIPE {
                    let dir = if dx > 0.0 { 1 } else { -1 };
                    let count = self.visible.len();
                    let allowed = if dir > 0 {
                        viewer.index > 0
                    } else {
                        viewer.index + 1 < count
                    };
                    if allowed {
                        viewer.fling = Some(Fling {
                            from: dx,
                            to: dir as f32 * width,
                            tween: self.look.tween(200),
                            dir,
                        });
                    } else {
                        viewer.slide.set_target(0.0, now);
                    }
                } else {
                    viewer.slide.set_target(0.0, now);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    fn open_info(&mut self, photo: Photo, cx: &mut Context<Self>) {
        let dimensions = photos::dimensions(&photo.path);
        self.info = Some(Info { photo, dimensions });
        self.overlay = Some(self.look.tween(motion::IN));
        self.closing = None;
        cx.notify();
    }

    fn sheet_open(&self) -> bool {
        self.info.is_some()
    }

    fn appear(&self, now: Instant) -> f32 {
        if let Some(closing) = self.closing {
            1.0 - closing.progress(now)
        } else {
            self.overlay.map_or(1.0, |tween| tween.progress(now))
        }
    }

    fn close_sheet(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.info.is_none() || self.closing.is_some() {
            return;
        }
        self.closing = Some(self.look.tween(motion::OUT));
        self.overlay = None;
        cx.notify();
    }

    fn back(&mut self, _: &Back, window: &mut Window, cx: &mut Context<Self>) {
        if self.info.is_some() {
            self.close_sheet(window, cx);
        } else if self.viewer.is_some() {
            self.close_viewer(cx);
        } else {
            window.remove_window();
        }
    }

    /// Moves every animation on to `now` and settles the ones that finished.
    fn advance(&mut self, now: Instant) {
        self.page_spring.advance(now);
        if self.closing.is_some_and(|tween| !tween.running(now)) {
            self.closing = None;
            self.overlay = None;
            self.info = None;
        }
        if self.overlay.is_some_and(|tween| !tween.running(now)) {
            self.overlay = None;
        }
        if self.viewer_close.is_some_and(|tween| !tween.running(now)) {
            self.viewer_close = None;
            self.viewer_open = None;
            self.viewer = None;
            self.info = None;
            self.refresh_visible();
        }
        if self.viewer_open.is_some_and(|tween| !tween.running(now)) {
            self.viewer_open = None;
        }

        let count = self.visible.len();
        let (width, height) = self.viewport;
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.controls_fade.advance(now);
        viewer.zoom.advance(now);
        let zoom = viewer.zoom.value().max(1.0);
        let max_x = width * (zoom - 1.0) / 2.0;
        let max_y = height * (zoom - 1.0) / 2.0;
        viewer.pan.0 = viewer.pan.0.clamp(-max_x, max_x);
        viewer.pan.1 = viewer.pan.1.clamp(-max_y, max_y);

        if let Some(fling) = viewer.fling {
            let progress = ease_out_cubic(fling.tween.progress(now));
            viewer.slide.jump(lerp(fling.from, fling.to, progress));
            if !fling.tween.running(now) {
                let next = if fling.dir > 0 {
                    viewer.index.checked_sub(1)
                } else if viewer.index + 1 < count {
                    Some(viewer.index + 1)
                } else {
                    None
                };
                if let Some(next) = next {
                    viewer.index = next;
                }
                viewer.slide.jump(0.0);
                viewer.zoom.jump(1.0);
                viewer.pan = (0.0, 0.0);
                viewer.fling = None;
            }
        } else {
            viewer.slide.advance(now);
        }
    }

    fn animating(&self, now: Instant) -> bool {
        !self.page_spring.at_rest()
            || self.overlay.is_some_and(|tween| tween.running(now))
            || self.closing.is_some_and(|tween| tween.running(now))
            || self.viewer_open.is_some_and(|tween| tween.running(now))
            || self.viewer_close.is_some_and(|tween| tween.running(now))
            || self.viewer.as_ref().is_some_and(|viewer| {
                !viewer.slide.at_rest()
                    || !viewer.zoom.at_rest()
                    || !viewer.controls_fade.at_rest()
                    || viewer.fling.is_some()
            })
    }

    // -------------------------------------------------------------- ui

    fn glyph(&self, glyph: Glyph, size: Pixels, color: Hsla) -> AnyElement {
        match glyph {
            Glyph::App(glyph) => icons::icon(glyph, size, color).into_any_element(),
            Glyph::Builtin(glyph) => icon(glyph, size, color).into_any_element(),
        }
    }

    fn icon_button(
        &self,
        id: impl Into<ElementId>,
        glyph: Glyph,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(40.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(control_fill(&self.look))
            .on_click(cx.listener(move |this, _, window, cx| {
                on(this, window, cx);
                cx.notify();
            }))
            .child(self.glyph(glyph, px(20.), self.ink()))
    }

    fn icon_button_toggled(
        &self,
        id: impl Into<ElementId>,
        glyph: Glyph,
        active: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(40.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(active, |button| button.bg(self.accent()))
            .when(!active, |button| button.bg(control_fill(&self.look)))
            .on_click(cx.listener(move |this, _, _, cx| {
                on(this, cx);
                cx.notify();
            }))
            .child(self.glyph(
                glyph,
                px(20.),
                if active {
                    solid(self.look.on_accent)
                } else {
                    self.ink()
                },
            ))
    }

    fn pill(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        primary: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let (fill, ink) = if primary {
            (self.accent(), solid(self.look.on_accent))
        } else {
            (control_fill(&self.look), self.ink())
        };
        let label = label.into();
        div()
            .id(id)
            .h(px(40.))
            .flex_none()
            .px(px(14.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(fill)
            .text_color(ink)
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                on(this, window, cx);
                cx.notify();
            }))
            .child(say(label))
    }

    fn chip_button(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        selected: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label = label.into();
        chip(&self.look)
            .id(id)
            .h(px(CHIP_ROW))
            .px(px(13.))
            .justify_center()
            .text_size(px(13.))
            .cursor_pointer()
            .when(selected, |chip| {
                chip.bg(self.accent())
                    .border_color(self.accent())
                    .text_color(solid(self.look.on_accent))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                on(this, cx);
                cx.notify();
            }))
            .child(say(label))
    }

    fn top_bar(&self, cx: &mut Context<Self>) -> Div {
        let title: SharedString = if self.favorites_only && self.album.is_none() {
            "Favorites".into()
        } else if let Some(album) = &self.album {
            album.clone().into()
        } else {
            "Gallery".into()
        };
        let subtitle: SharedString = if self.loading {
            "Reading Pictures…".into()
        } else if let Some(error) = &self.error {
            error.clone().into()
        } else {
            format!(
                "{} photo{}",
                self.visible.len(),
                if self.visible.len() == 1 { "" } else { "s" }
            )
            .into()
        };
        let title_color = self.ink();
        let subtitle_color = if self.error.is_some() {
            self.error_color()
        } else {
            self.secondary()
        };
        glass_group(&self.look)
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(self.icon_button("gallery-back", Glyph::Builtin(Icon::Back), cx, |_, window, _| {
                window.remove_window()
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(title_color)
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(subtitle_color)
                            .truncate()
                            .child(subtitle),
                    ),
            )
            .child(self.icon_button_toggled(
                "gallery-favorites",
                Glyph::Builtin(Icon::Heart),
                self.favorites_only,
                cx,
                |this, cx| this.toggle_favorites(cx),
            ))
    }

    fn chips(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut row = div()
            .id("album-chips")
            .absolute()
            .top(px(self.triple()))
            .left_0()
            .right_0()
            .h(px(CHIP_ROW))
            .px(px(CONTENT_EDGE))
            .flex()
            .items_center()
            .gap(px(6.))
            .overflow_x_scroll()
            .overflow_hidden();
        row = row.child(self.chip_button(
            "chip-all",
            "All",
            self.album.is_none() && !self.favorites_only,
            cx,
            |this, cx| this.select_album(None, false, cx),
        ));
        row = row.child(self.chip_button(
            "chip-favorites",
            "Favorites",
            self.favorites_only && self.album.is_none(),
            cx,
            |this, cx| this.select_album(None, true, cx),
        ));
        let albums: Vec<(String, usize)> = self
            .albums
            .iter()
            .map(|album| (album.name.clone(), album.count))
            .collect();
        for (name, count) in albums {
            let selected = self.album.as_deref() == Some(name.as_str()) && !self.favorites_only;
            let chosen = name.clone();
            row = row.child(self.chip_button(
                format!("chip:{name}"),
                format!("{name}  {count}"),
                selected,
                cx,
                move |this, cx| this.select_album(Some(chosen.clone()), false, cx),
            ));
        }
        row
    }

    fn content(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let enter = self.page_spring.value().clamp(0.0, 1.0);
        let top = self.triple() + CHIP_ROW + ISLAND_GAP;
        let area = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(top + (1.0 - enter) * 10.0))
            .bottom(px(GESTURE_INSET + INSET))
            .opacity(0.2 + 0.8 * enter);
        self.cell_bounds.borrow_mut().clear();
        area.child(island_list(
            &self.list,
            &self.look,
            0.0,
            ISLAND_GAP,
            cx,
            |this: &mut Self, row, _window, cx| {
                if this.visible.is_empty() {
                    return Item::apart(this.empty_state(cx));
                }
                Item::apart(this.grid_row(row, cx))
            },
        ))
        .into_any_element()
    }

    fn grid_row(&mut self, row: usize, cx: &mut Context<Self>) -> Div {
        let columns = self.columns();
        let start = row * columns;
        if start >= self.visible.len() {
            return div();
        }
        let end = (start + columns).min(self.visible.len());
        let cells: Vec<AnyElement> = (start..end)
            .map(|index| self.tile(index, cx).into_any_element())
            .collect();
        grid_row(columns, TILE_GAP, cells)
    }

    fn tile(&mut self, index: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(photo) = self.photo_at(index).cloned() else {
            return div().id(("tile-empty", index));
        };
        let id = photo.id();
        self.ensure_thumb(&photo, cx);
        let thumb = self.thumbs.get(&id).cloned();
        let favorite = self.settings.favorites.contains(&id);
        let bounds_map = self.cell_bounds.clone();
        let key = id.clone();
        let fill = control_fill(&self.look);
        let secondary = self.secondary();
        let heart = solid(0xFFFFFF);
        let radius = px(TILE_RADIUS);

        let mut cell = div()
            .id(format!("tile:{id}"))
            .relative()
            .w_full()
            .aspect_ratio(1.0)
            .rounded(radius)
            .overflow_hidden()
            .bg(fill)
            .cursor_pointer()
            .active(|cell| cell.opacity(0.8));
        match thumb {
            Some(path) => {
                cell = cell.child(img(path).object_fit(ObjectFit::Cover).size_full());
            }
            None => {
                cell = cell.child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::Photos, px(28.), secondary)),
                );
            }
        }
        cell = cell.child(
            canvas(
                move |bounds, _, _| {
                    bounds_map.borrow_mut().insert(key.clone(), bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        if favorite {
            cell = cell.child(
                div()
                    .absolute()
                    .left(px(6.))
                    .bottom(px(6.))
                    .size(px(22.))
                    .rounded_full()
                    .bg(denial_look_gpui::color(0x000000, 0.45))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icons::icon(AppIcon::HeartFilled, px(12.), heart)),
            );
        }
        cell.on_click(cx.listener(move |this, _, _, cx| this.open_viewer(index, cx)))
    }

    fn empty_state(&self, cx: &mut Context<Self>) -> Div {
        let (glyph, title, detail, action) = if self.loading {
            (Icon::Photos, "Loading photos…", "Reading Pictures", None)
        } else if let Some(error) = &self.error {
            (
                Icon::Alert,
                "Can't read Pictures",
                error.as_str(),
                Some("Retry"),
            )
        } else if self.favorites_only {
            (
                Icon::Heart,
                "No favorites yet",
                "Tap the heart on a photo to keep it here.",
                None,
            )
        } else if self.album.is_some() {
            (
                Icon::Photos,
                "Nothing in this album",
                "Try another album, or All.",
                None,
            )
        } else {
            (
                Icon::Photos,
                "No photos yet",
                "Pictures in your Pictures folder show up here.",
                Some("Refresh"),
            )
        };
        div()
            .py(px(36.))
            .px(px(20.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .child(icon(glyph, px(32.), self.secondary()))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say(title)),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(self.secondary())
                    .text_center()
                    .child(detail.to_owned()),
            )
            .when_some(action, |card, action| {
                card.child(self.pill("empty-action", action, true, cx, |this, _, cx| {
                    this.scan(cx)
                }))
            })
    }

    // ----------------------------------------------------------- layers

    fn modal(
        &self,
        dim: f32,
        body: impl IntoElement,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let appear = self.appear(Instant::now());
        let layer = modal_layer(dim * appear)
            .id(format!("{id}-layer"))
            .flex()
            .flex_col()
            .justify_end()
            .on_click(cx.listener(|this, _, window, cx| this.close_sheet(window, cx)));
        div().id(id).absolute().inset_0().child(
            layer.child(
                div()
                    .relative()
                    .top(px(motion::BOTTOM_TRAVEL * (1.0 - appear)))
                    .opacity(appear)
                    .child(body),
            ),
        )
    }

    fn sheet_body(&self) -> Stateful<Div> {
        modal_sheet(&self.look)
            .id("sheet-body")
            .max_h(px(760.))
            .px(px(INSET))
            .pt(px(18.))
            .pb(px(GESTURE_INSET + INSET))
            .on_click(|_, _, cx| cx.stop_propagation())
    }

    fn sheet_header(&self, title: impl Into<SharedString>, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(say(title)),
            )
            .child(self.icon_button("sheet-close", Glyph::Builtin(Icon::Close), cx, |this, window, cx| {
                this.close_sheet(window, cx)
            }))
    }

    fn info_row(&self, label: &'static str, value: impl Into<SharedString>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(self.secondary())
                    .child(say(label)),
            )
            .child(div().text_size(px(15.)).child(value.into()))
    }

    fn info_sheet(&self, info: &Info, cx: &mut Context<Self>) -> AnyElement {
        let photo = &info.photo;
        let favorite = self.settings.favorites.contains(&photo.id());
        let dimensions = info
            .dimensions
            .map(|(width, height)| format!("{width} × {height}"))
            .unwrap_or_else(|| "Unknown".to_owned());
        let modified = photo
            .modified
            .map(format_time)
            .unwrap_or_else(|| "Unknown".to_owned());
        let for_toggle = photo.clone();
        let path = photo.path.display().to_string();
        self.sheet_body()
            .flex()
            .flex_col()
            .gap(px(ISLAND_GAP))
            .child(self.sheet_header("Info", cx))
            .child(
                island(&self.look)
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(self.info_row("Name", photo.name.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(24.))
                            .child(self.info_row("Size", format_size(photo.size)))
                            .child(self.info_row("Dimensions", dimensions)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(24.))
                            .child(self.info_row("Album", photo.album.clone()))
                            .child(self.info_row("Modified", modified)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(self.secondary())
                                    .child(say("Location")),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(self.secondary())
                                    .line_clamp(3)
                                    .child(path),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(self.pill(
                        "info-favorite",
                        if favorite {
                            "Remove favorite"
                        } else {
                            "Add to favorites"
                        },
                        !favorite,
                        cx,
                        move |this, _, cx| this.toggle_favorite(&for_toggle, cx),
                    ))
                    .child(self.pill("info-done", "Done", false, cx, |this, window, cx| {
                        this.close_sheet(window, cx)
                    })),
            )
            .into_any_element()
    }

    fn sheet_layer(&mut self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let info = self.info.clone()?;
        let body = self.info_sheet(&info, cx);
        Some(self.modal(motion::DIM_ALPHA, body, "info-sheet", cx))
    }

    fn layer_image(&self, photo: &Photo, full: bool) -> AnyElement {
        let path = if full {
            photo.path.clone()
        } else {
            self.thumbs
                .get(&photo.id())
                .cloned()
                .unwrap_or_else(|| photo.path.clone())
        };
        let fill = control_fill(&self.look);
        let secondary = self.secondary();
        img(path)
            .object_fit(ObjectFit::Contain)
            .size_full()
            .with_loading(move || div().size_full().bg(fill).into_any_element())
            .with_fallback(move || {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Photos, px(32.), secondary))
                    .into_any_element()
            })
            .into_any_element()
    }

    fn viewer_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let now = Instant::now();
        let appear = self.viewer_appear(now);
        let viewer = self.viewer.as_ref()?;
        let index = viewer.index;
        let source = viewer.source;
        let slide = viewer.slide.value();
        let zoom = viewer.zoom.value();
        let pan = viewer.pan;
        let controls = viewer.controls_fade.value();

        let count = self.visible.len();
        let photo = self.photo_at(index)?.clone();
        let previous = index.checked_sub(1).and_then(|ix| self.photo_at(ix)).cloned();
        let next = (index + 1 < count)
            .then(|| self.photo_at(index + 1).cloned())
            .flatten();

        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let height = f32::from(viewport.height);
        let from = source.unwrap_or_else(|| Bounds {
            origin: point(px(width * 0.25), px(height * 0.3)),
            size: size(px(width * 0.5), px(height * 0.4)),
        });
        let left = lerp(f32::from(from.origin.x), 0.0, appear);
        let top = lerp(f32::from(from.origin.y), 0.0, appear);
        let frame_width = lerp(f32::from(from.size.width), width, appear);
        let frame_height = lerp(f32::from(from.size.height), height, appear);
        let radius = lerp(TILE_RADIUS, 0.0, appear);

        let z = zoom.max(1.0);
        let max_x = frame_width * (z - 1.0) / 2.0;
        let max_y = frame_height * (z - 1.0) / 2.0;
        let pan_x = pan.0.clamp(-max_x, max_x);
        let pan_y = pan.1.clamp(-max_y, max_y);
        let zoom_width = frame_width * z;
        let zoom_height = frame_height * z;
        let zoom_left = (frame_width - zoom_width) / 2.0 + pan_x;
        let zoom_top = (frame_height - zoom_height) / 2.0 + pan_y;

        let mut layers = div().absolute().inset_0();
        if let Some(previous) = &previous {
            layers = layers.child(
                div()
                    .absolute()
                    .left(px(slide - frame_width))
                    .top(px(0.))
                    .w(px(frame_width))
                    .h(px(frame_height))
                    .child(self.layer_image(previous, false)),
            );
        }
        layers = layers.child(
            div()
                .absolute()
                .left(px(slide))
                .top(px(0.))
                .w(px(frame_width))
                .h(px(frame_height))
                .child(
                    div()
                        .absolute()
                        .left(px(zoom_left))
                        .top(px(zoom_top))
                        .w(px(zoom_width))
                        .h(px(zoom_height))
                        .child(self.layer_image(&photo, true)),
                ),
        );
        if let Some(next) = &next {
            layers = layers.child(
                div()
                    .absolute()
                    .left(px(slide + frame_width))
                    .top(px(0.))
                    .w(px(frame_width))
                    .h(px(frame_height))
                    .child(self.layer_image(next, false)),
            );
        }

        let entity = cx.entity();
        let frame_entity = entity.clone();
        let frame = div()
            .id("viewer-frame")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(frame_width))
            .h(px(frame_height))
            .rounded(px(radius))
            .overflow_hidden()
            .child(layers)
            .on_click(move |event, _, cx| {
                frame_entity.update(cx, |this, cx| this.viewer_tap(event, cx));
            });

        let gesture = {
            let handle = entity.downgrade();
            canvas(
                |_, _, _| {},
                move |_bounds, _, window, _| {
                    let handle = handle.clone();
                    window.on_mouse_event(
                        move |event: &TouchDragEvent, phase, window, cx| {
                            if phase != DispatchPhase::Bubble {
                                return;
                            }
                            if event.phase == TouchPhase::Started {
                                let claimed = handle
                                    .update(cx, |this, _| this.viewer_touch_start(event))
                                    .unwrap_or(false);
                                if claimed {
                                    window.prevent_default();
                                }
                            } else {
                                let _ = handle
                                    .update(cx, |this, cx| this.viewer_touch_move(event, cx));
                            }
                        },
                    );
                },
            )
            .absolute()
            .inset_0()
        };

        let backdrop = div()
            .absolute()
            .inset_0()
            .bg(denial_look_gpui::color(0x000000, 0.93 * appear));

        let mut layer = div()
            .id("viewer")
            .absolute()
            .inset_0()
            .occlude()
            .child(backdrop)
            .child(gesture)
            .child(frame);

        if controls > 0.001 {
            let chrome = appear * controls;
            layer = layer
                .child(self.viewer_top(&photo, index, count, chrome, cx))
                .child(self.viewer_bottom(&photo, index, count, chrome, cx));
        }

        let entity = cx.entity();
        Some(layer.on_pinch(move |event, _, cx| {
            let delta = event.delta;
            entity.update(cx, |this, cx| this.viewer_pinch(delta, cx));
        }))
    }

    fn viewer_top(
        &self,
        photo: &Photo,
        index: usize,
        count: usize,
        opacity: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let favorite = self.settings.favorites.contains(&photo.id());
        let for_toggle = photo.clone();
        glass_group(&self.look)
            .id("viewer-top")
            .absolute()
            .top(px(self.status_top + INSET))
            .left(px(INSET))
            .right(px(INSET))
            .h(px(GROUP_HEIGHT))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .opacity(opacity)
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(self.icon_button("viewer-back", Glyph::Builtin(Icon::Back), cx, |this, _, cx| {
                this.close_viewer(cx)
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(photo.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(self.secondary())
                            .child(format!("{} of {}", index + 1, count)),
                    ),
            )
            .child(self.icon_button_toggled(
                "viewer-favorite",
                if favorite {
                    Glyph::App(AppIcon::HeartFilled)
                } else {
                    Glyph::Builtin(Icon::Heart)
                },
                favorite,
                cx,
                move |this, cx| this.toggle_favorite(&for_toggle, cx),
            ))
    }

    fn viewer_bottom(
        &self,
        photo: &Photo,
        index: usize,
        count: usize,
        opacity: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let zoomed = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.zoom.target() > 1.05);
        let for_info = photo.clone();
        glass_group(&self.look)
            .id("viewer-bottom")
            .absolute()
            .left(px(INSET))
            .right(px(INSET))
            .bottom(px(GESTURE_INSET + INSET))
            .h(px(GROUP_HEIGHT))
            .px(px(8.))
            .flex()
            .items_center()
            .justify_between()
            .opacity(opacity)
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(self.viewer_button(
                "viewer-previous",
                Glyph::App(AppIcon::ChevronLeft),
                index > 0,
                cx,
                |this, cx| this.step(-1, cx),
            ))
            .child(self.viewer_button(
                "viewer-zoom",
                Glyph::Builtin(if zoomed { Icon::Minus } else { Icon::Plus }),
                true,
                cx,
                |this, cx| this.toggle_zoom(cx),
            ))
            .child(self.viewer_button(
                "viewer-info",
                Glyph::Builtin(Icon::Info),
                true,
                cx,
                move |this, cx| this.open_info(for_info.clone(), cx),
            ))
            .child(self.viewer_button(
                "viewer-next",
                Glyph::Builtin(Icon::Chevron),
                index + 1 < count,
                cx,
                |this, cx| this.step(1, cx),
            ))
    }

    fn viewer_button(
        &self,
        id: impl Into<ElementId>,
        glyph: Glyph,
        enabled: bool,
        cx: &mut Context<Self>,
        on: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(46.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .bg(control_fill(&self.look))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on(this, cx);
                        cx.notify();
                    }))
            })
            .child(self.glyph(
                glyph,
                px(20.),
                if enabled {
                    self.ink()
                } else {
                    self.secondary()
                },
            ))
    }
}

impl Render for GalleryApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.viewport = (f32::from(viewport.width), f32::from(viewport.height));
        let now = Instant::now();
        self.advance(now);
        denial_look_gpui::motion::drive(window, self.animating(now));

        let content = self.content(cx);
        let top = self.top_bar(cx);
        let chips = self.chips(cx);
        let viewer = self.viewer_layer(window, cx);
        let sheet = self.sheet_layer(cx);

        let mut root = div()
            .id("gallery-root")
            .size_full()
            .relative()
            .key_context("Gallery")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::back))
            .bg(backing(&self.look))
            .font(self.font.clone())
            .text_color(solid(self.look.palette.foreground))
            .child(content)
            .child(top)
            .child(chips);
        root = root.when_some(viewer, |root, viewer| root.child(viewer));
        root.when_some(sheet, |root, sheet| root.child(sheet))
    }
}

// ---------------------------------------------------------------- helpers

fn window_options(cx: &App, title: SharedString) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(540.), px(1100.)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: WindowBackgroundAppearance::Transparent,
        titlebar: Some(TitlebarOptions {
            title: Some(title),
            ..Default::default()
        }),
        app_id: Some("io.github.coffeecode3d.Gallery".into()),
        ..Default::default()
    }
}

fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 10.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A date from days since the epoch, in the proleptic Gregorian calendar.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

fn format_time(seconds: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|age| age.as_secs())
        .unwrap_or(seconds);
    let ago = now.saturating_sub(seconds);
    if ago < 60 {
        "just now".to_owned()
    } else if ago < 3600 {
        format!("{} min ago", ago / 60)
    } else if ago < 86_400 {
        format!("{} h ago", ago / 3600)
    } else if ago < 7 * 86_400 {
        format!("{} d ago", ago / 86_400)
    } else {
        let (year, month, day) = civil_from_days((seconds / 86_400) as i64);
        format!("{year}-{month:02}-{day:02}")
    }
}

fn main() {
    let mut initial: Option<String> = None;
    for arg in std::env::args().skip(1) {
        if arg.starts_with('-') {
            // Unknown flags are ignored so a launcher can pass desktop-entry
            // placeholders or debugging switches harmlessly.
        } else if initial.is_none() {
            initial = Some(arg);
        }
    }
    application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            denial_look_gpui::zoom_app(denial_look::Surface::Window);
            cx.bind_keys([
                KeyBinding::new("back", Back, None),
                KeyBinding::new("escape", Back, None),
            ]);
            denial_look_gpui::input::bind_keys(cx);
            cx.set_quit_mode(gpui::QuitMode::LastWindowClosed);

            let initial = initial.clone();
            let opened = cx.open_window(window_options(cx, "Gallery".into()), move |window, cx| {
                let initial = initial.clone();
                cx.new(move |cx| GalleryApp::new(window, cx, initial))
            });
            opened.detach();
            cx.activate(true);
        });
}
